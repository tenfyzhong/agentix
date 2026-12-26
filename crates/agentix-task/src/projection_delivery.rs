//! Renders Task deliveries separately from authored Plan content.

use std::borrow::Cow;

use anyhow::{Result, bail, ensure};
use serde_json::Value;

use super::{ProjectionIndex, Service, frontmatter, split_properties};
use crate::{Task, TaskDelivery};

pub(super) const DELIVERY_PROPERTY: &str = "taskix-delivery";
const DELIVERY_START: &str = "<!-- taskix:task-delivery:start -->";
const DELIVERY_END: &str = "<!-- taskix:task-delivery:end -->";
const JOB_TEXT_LIMIT: usize = 240;
const JOB_EVIDENCE_LIMIT: usize = 3;

pub(super) fn split_task_document(document: &str) -> Result<(Value, &str)> {
    let (mut properties, body) = split_properties(document)?;
    let body = authored_body(&mut properties, body)?;
    Ok((properties, body))
}

pub(super) fn plan_input(document: &str) -> Result<Cow<'_, str>> {
    let (mut properties, projected) = split_properties(document)?;
    let body = authored_body(&mut properties, projected)?;
    ensure!(!body.trim().is_empty(), "invalid: Plan body is empty");
    if body.len() == projected.len() {
        return Ok(Cow::Borrowed(document));
    }
    let mut source = frontmatter(properties);
    source.push_str(body);
    Ok(Cow::Owned(source))
}

fn authored_body<'a>(properties: &mut Value, body: &'a str) -> Result<&'a str> {
    let projected = properties
        .as_object_mut()
        .expect("split_properties returns an object")
        .remove(DELIVERY_PROPERTY);
    if projected != Some(Value::Bool(true)) {
        return Ok(body);
    }

    let mut lines = body.split_inclusive('\n');
    let first = lines.next().unwrap_or_default();
    ensure!(
        first.trim_end_matches(['\r', '\n']) == DELIVERY_START,
        "Task delivery start marker missing; restore it before sync"
    );
    let mut offset = first.len();
    for line in lines {
        offset += line.len();
        if line.trim_end_matches(['\r', '\n']) == DELIVERY_END {
            let body = &body[offset..];
            let body = body
                .strip_prefix("\r\n")
                .or_else(|| body.strip_prefix('\n'))
                .unwrap_or(body);
            return Ok(body);
        }
    }
    bail!("Task delivery end marker missing; restore it before sync")
}

pub(super) fn append_job_delivery(
    doc: &mut String,
    service: &Service,
    index: &ProjectionIndex<'_>,
    job_id: &str,
) -> Result<()> {
    let mut delivered = index
        .tasks_by_job
        .get(job_id)
        .into_iter()
        .flatten()
        .filter_map(|task| task.delivery.as_ref().map(|delivery| (*task, delivery)))
        .peekable();
    if delivered.peek().is_none() {
        return Ok(());
    }

    doc.push_str("\n## Delivery\n");
    for (task, delivery) in delivered {
        let link = service.link(&index.task_path(task)?, &task.name);
        doc.push_str(&format!("\n### {link} · {}\n\n", task.status));
        append_fields(doc, task, delivery, Some(JOB_TEXT_LIMIT));
        if !delivery.evidence.is_empty() {
            doc.push_str("- **Verification**\n");
            for evidence in delivery.evidence.iter().take(JOB_EVIDENCE_LIMIT) {
                let criterion = delivery_text(&evidence.criterion, Some(JOB_TEXT_LIMIT));
                let observation = delivery_text(&evidence.observation, Some(JOB_TEXT_LIMIT));
                doc.push_str(&format!("  - **{criterion}** — {observation}\n"));
            }
            if delivery.evidence.len() > JOB_EVIDENCE_LIMIT {
                doc.push_str("  - See the Task for the remaining evidence.\n");
            }
        }
    }
    Ok(())
}

pub(super) fn append_task_delivery(doc: &mut String, task: &Task, delivery: &TaskDelivery) {
    doc.push_str(&format!("{DELIVERY_START}\n\n## Delivery\n\n"));
    append_fields(doc, task, delivery, None);
    if !delivery.evidence.is_empty() {
        doc.push_str("\n### Verification\n\n");
        for evidence in &delivery.evidence {
            let criterion = delivery_text(&evidence.criterion, None);
            let observation = delivery_text(&evidence.observation, None);
            doc.push_str(&format!("- **{criterion}** — {observation}\n"));
        }
    }
    if !delivery.artifacts.is_empty() {
        doc.push_str("\n### Artifacts\n\n");
        for artifact in &delivery.artifacts {
            doc.push_str(&format!(
                "- **Artifact** {}\n",
                delivery_text(artifact, None)
            ));
        }
    }
    doc.push_str(&format!("\n{DELIVERY_END}\n\n"));
}

fn append_fields(doc: &mut String, task: &Task, delivery: &TaskDelivery, limit: Option<usize>) {
    for (label, value) in [
        ("Executor", task.last_executor.as_deref()),
        ("Session", task.last_session.as_deref()),
        ("Summary", delivery.summary.as_deref()),
    ] {
        if let Some(value) = value {
            doc.push_str(&format!("- **{label}** {}\n", delivery_text(value, limit)));
        }
    }
    if !delivery.commits.is_empty() {
        let commits = delivery
            .commits
            .iter()
            .map(|commit| delivery_text(commit, limit))
            .collect::<Vec<_>>()
            .join(", ");
        doc.push_str(&format!("- **Commits** {commits}\n"));
    }
}

fn delivery_text(value: &str, limit: Option<usize>) -> String {
    let value = value.replace("\r\n", "\n").replace('\r', "\n");
    let mut chars = value.chars();
    let mut escaped = String::new();
    for ch in chars.by_ref().take(limit.unwrap_or(usize::MAX)) {
        // Render user-provided data as text, including markup and section markers.
        let encoded = match ch {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '[' => "&#91;",
            ']' => "&#93;",
            '|' => "&#124;",
            '\\' => "&#92;",
            '*' => "&#42;",
            '_' => "&#95;",
            '`' => "&#96;",
            '~' => "&#126;",
            '!' => "&#33;",
            '\n' if limit.is_none() => "<br>",
            '\n' | '\t' => " ",
            ch if ch.is_control() => "\u{fffd}",
            ch => {
                escaped.push(ch);
                continue;
            }
        };
        escaped.push_str(encoded);
    }
    if chars.next().is_some() {
        escaped.push('…');
    }
    escaped
}
