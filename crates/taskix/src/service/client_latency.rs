use agentix_metrics::{Operation, Outcome, global};
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::{collections::VecDeque, sync::Mutex, time::Duration};

const MAX_PENDING_READS: usize = 512;
const MAX_DURATION_MS: f64 = 3_600_000.0;

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Client {
    CodexCli,
    CodexApp,
    AntigravityApp,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Activity {
    HookPrompt,
    HookTool,
    HookSession,
    Mcp,
    SkillRead,
}

impl Client {
    fn operation(self, activity: Activity) -> Operation {
        use Activity::{HookPrompt, HookSession, HookTool, Mcp, SkillRead};
        match (self, activity) {
            (Self::CodexCli, HookPrompt) => Operation::CodexCliHookPrompt,
            (Self::CodexCli, HookTool) => Operation::CodexCliHookTool,
            (Self::CodexCli, HookSession) => Operation::CodexCliHookSession,
            (Self::CodexCli, Mcp) => Operation::CodexCliMcp,
            (Self::CodexCli, SkillRead) => Operation::CodexCliSkillRead,
            (Self::CodexApp, HookPrompt) => Operation::CodexAppHookPrompt,
            (Self::CodexApp, HookTool) => Operation::CodexAppHookTool,
            (Self::CodexApp, HookSession) => Operation::CodexAppHookSession,
            (Self::CodexApp, Mcp) => Operation::CodexAppMcp,
            (Self::CodexApp, SkillRead) => Operation::CodexAppSkillRead,
            (Self::AntigravityApp, HookPrompt) => Operation::AntigravityAppHookPrompt,
            (Self::AntigravityApp, HookTool) => Operation::AntigravityAppHookTool,
            (Self::AntigravityApp, HookSession) => Operation::AntigravityAppHookSession,
            (Self::AntigravityApp, Mcp) => Operation::AntigravityAppMcp,
            (Self::AntigravityApp, SkillRead) => Operation::AntigravityAppSkillRead,
        }
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ResultKind {
    Success,
    Error,
}

impl From<ResultKind> for Outcome {
    fn from(result: ResultKind) -> Self {
        match result {
            ResultKind::Success => Self::Success,
            ResultKind::Error => Self::Error,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Start,
    End,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillRead {
    phase: Phase,
    key: String,
    at_ms: f64,
    outcome: ResultKind,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Sample {
    client: Client,
    activity: Activity,
    duration_ms: f64,
    outcome: ResultKind,
    skill: Option<SkillRead>,
}

#[derive(Default)]
pub(super) struct ClientLatency(Mutex<VecDeque<(Client, String, f64)>>);

impl ClientLatency {
    pub(super) fn record(&self, sample: Sample) -> Result<()> {
        let metrics = global();
        if !metrics.enabled() {
            return Ok(());
        }
        let Sample {
            client,
            activity,
            duration_ms,
            outcome,
            skill,
        } = sample;
        let duration = duration(duration_ms).filter(|_| !matches!(activity, Activity::SkillRead));
        let Some(elapsed) = duration else {
            anyhow::bail!("invalid Taskix client latency sample");
        };
        if let Some(read) = skill {
            ensure!(
                matches!(activity, Activity::HookTool),
                "unexpected skill timing"
            );
            if let Some((elapsed, outcome)) = self.pair(client, read)? {
                metrics.observe(client.operation(Activity::SkillRead), outcome, elapsed);
            }
        }
        metrics.observe(client.operation(activity), outcome.into(), elapsed);
        Ok(())
    }

    fn pair(&self, client: Client, read: SkillRead) -> Result<Option<(Duration, Outcome)>> {
        ensure!(
            read.at_ms.is_finite()
                && read.at_ms >= 0.0
                && read.key.len() == 64
                && read.key.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid skill timing"
        );
        let mut starts = self.0.lock().expect("client latency lock");
        let index = starts
            .iter()
            .position(|(owner, key, _)| *owner == client && *key == read.key);
        match read.phase {
            Phase::Start => {
                if index.is_none() {
                    if starts.len() == MAX_PENDING_READS {
                        starts.pop_front();
                    }
                    starts.push_back((client, read.key, read.at_ms));
                }
                Ok(None)
            }
            Phase::End => {
                let started = index.and_then(|i| starts.remove(i)).map(|(_, _, at)| at);
                Ok(started.and_then(|at| {
                    duration(read.at_ms - at).map(|elapsed| (elapsed, read.outcome.into()))
                }))
            }
        }
    }
}

fn duration(ms: f64) -> Option<Duration> {
    (0.0..=MAX_DURATION_MS)
        .contains(&ms)
        .then(|| Duration::from_secs_f64(ms / 1000.0))
}
