//! Reconcile duplicate user inputs without deduplicating replies or comparing
//! unrelated turns by text alone.
use std::collections::HashMap;

use anyhow::{Result, ensure};
use serde_json::Value;
use uuid::Uuid;

use super::JobMessage;
use crate::Store;

const CAPTURE_SKEW_MS: u64 = 300;

// App-server and transcript IDs for one input are allocated separately.
// Require matching session, turn and text as well as nearby UUIDv7 timestamps.
fn codex_input(id: &str) -> Option<(&str, bool, u64)> {
    let (turn, item) = id.split_once(':')?;
    Uuid::parse_str(turn).ok()?;
    let transcript = item.strip_prefix("msg_");
    let uuid = Uuid::parse_str(transcript.unwrap_or(item)).ok()?;
    let (seconds, nanos) = uuid.get_timestamp()?.to_unix();
    (uuid.get_version_num() == 7).then_some((
        turn,
        transcript.is_some(),
        seconds * 1000 + u64::from(nanos / 1_000_000),
    ))
}

fn recovered_turn(id: &str) -> Option<(&str, u64)> {
    let (job, number) = id
        .strip_prefix("vault-recovery:")?
        .strip_suffix(":user")?
        .rsplit_once(':')?;
    Some((job, number.parse().ok()?))
}

// The vault import assigned sequential IDs to both copies. Only collapse a
// neighboring pair when the later copy has a slightly earlier source time.
fn recovered_copy(first: &JobMessage, second: &JobMessage) -> bool {
    first.role == "user"
        && first.session_id == second.session_id
        && first.text == second.text
        && matches!((first.completed_at_ms, second.completed_at_ms),
            (Some(a), Some(b)) if a > b && a.abs_diff(b) <= CAPTURE_SKEW_MS)
        && matches!((recovered_turn(&first.id), recovered_turn(&second.id)),
            (Some((job,a)), Some((other,b))) if job == other && a.checked_add(1) == Some(b))
}

fn step_input(id: &str) -> Option<(&str, bool)> {
    let (_, suffix) = id.split_once(":step:")?;
    let Some((_, extra)) = suffix.split_once(':') else {
        return Some((id, false));
    };
    let step = id.strip_suffix(extra)?.strip_suffix(':')?;
    (extra.strip_suffix(":user") == Some(step)).then_some((step, true))
}

fn duplicate_inputs(messages: &[JobMessage]) -> Vec<bool> {
    let mut skip = vec![false; messages.len()];
    let mut pending = HashMap::new();
    let mut codex = HashMap::new();
    let mut steps = HashMap::new();
    for (index, message) in messages
        .iter()
        .enumerate()
        .filter(|(_, m)| m.role == "user")
    {
        let session = message.session_id.as_str();
        let text = message.text.as_str();
        let id = message.id.as_str();
        let key = (session, message.recorded_at, text.trim());
        if id.starts_with("followup:message_") && message.completed_at_ms.is_none() {
            pending.insert(key, index);
            continue;
        }
        // A single follow-up transaction can attach earlier discussion between
        // its placeholder and the real input. Preserve the latter in place.
        let codex_id = codex_input(id);
        let step_id = step_input(id);
        if let Some(previous) = pending.remove(&key) {
            let prompt = &messages[previous].text;
            if prompt != text
                && (super::matches_followup(prompt, text)
                    || codex_id.is_some()
                    || step_id.is_some())
            {
                skip[previous] = true;
            }
        }

        if let Some((turn, transcript, time)) = codex_id {
            let key = (session, turn, text);
            if let Some((other_source, other_time)) = codex.remove(&key)
                && transcript != other_source
                && time.abs_diff(other_time) <= CAPTURE_SKEW_MS
            {
                // Keep the first position so its replies remain under this input.
                skip[index] = true;
            } else {
                codex.insert(key, (transcript, time));
            }
        } else if let Some((step, alias)) = step_id {
            // Older Antigravity hooks emitted STEP:STEP:user alongside STEP.
            if let Some((other, other_alias)) = steps.insert((session, step, text), (index, alias))
                && alias != other_alias
            {
                skip[if alias { index } else { other }] = true;
            }
        } else if index > 0
            && id.starts_with("vault-recovery:")
            && recovered_copy(&messages[index - 1], message)
        {
            skip[index - 1] = true;
        }
    }
    skip
}

fn retain_inputs<T>(messages: &mut Vec<T>, skip: &[bool]) {
    let mut flags = skip.iter();
    messages.retain(|_| !flags.next().unwrap());
}

pub(super) fn reconcile(messages: &mut Vec<JobMessage>) -> usize {
    let before = messages.len();
    let skip = duplicate_inputs(messages);
    retain_inputs(messages, &skip);
    before - messages.len()
}

impl Store {
    /// Full sync also repairs raw storage for older writers and memory backfill.
    /// Preserve unknown message fields and never overwrite a concurrent capture.
    pub(crate) async fn repair_job_history(&self) -> Result<()> {
        let mut cursor = 0_i64;
        loop {
            let rows: Vec<(i64, String, String)> = sqlx::query_as(
                "SELECT rowid,id,json_extract(data,'$.conversation') FROM jobs
                 WHERE rowid>? AND json_array_length(data,'$.conversation')>1
                 ORDER BY rowid LIMIT 64",
            )
            .bind(cursor)
            .fetch_all(&self.pool)
            .await?;
            if rows.is_empty() {
                return Ok(());
            }
            for (row, id, raw) in rows {
                cursor = row;
                let messages: Vec<JobMessage> = serde_json::from_str(&raw)?;
                let skip = duplicate_inputs(&messages);
                if !skip.contains(&true) {
                    continue;
                }
                let mut original: Vec<Value> = serde_json::from_str(&raw)?;
                retain_inputs(&mut original, &skip);
                let change = sqlx::query(
                    "UPDATE jobs SET data=json_set(data,'$.conversation',json(?))
                     WHERE id=? AND json_extract(data,'$.conversation')=?",
                )
                .bind(serde_json::to_string(&original)?)
                .bind(&id)
                .bind(raw)
                .execute(&self.pool)
                .await?;
                ensure!(
                    change.rows_affected() == 1,
                    "conflict: conversation changed during sync for {id}"
                );
            }
        }
    }
}
