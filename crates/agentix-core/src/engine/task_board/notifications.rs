use agentix_task::{IssueStatus, JobStatus, MilestoneStatus, TaskStatus};
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::{
    browse::escape,
    labels::{issue_status_label, job_status_label, milestone_status_label, task_status_label},
};

fn transition<S: DeserializeOwned>(
    payload: &Value,
    event_status: S,
    label: fn(S) -> &'static str,
) -> String {
    let current = label(S::deserialize(&payload["status"]).unwrap_or(event_status));
    match S::deserialize(&payload["previous_status"]) {
        Ok(previous) => format!("{} → {current}", label(previous)),
        Err(_) => current.to_owned(),
    }
}

pub(super) fn body(event_type: &str, payload: &Value) -> Option<String> {
    // Older events only recorded the resulting status. The event kind also
    // identifies that status for historical payloads without a status field.
    let task = |status| ("Task", transition(payload, status, task_status_label));
    let job = |status| ("Job", transition(payload, status, job_status_label));
    let milestone = |status| {
        (
            "Milestone",
            transition(payload, status, milestone_status_label),
        )
    };
    let (entity, status) = match event_type {
        "task.waiting_user" => task(TaskStatus::WaitingUser),
        "task.blocked" => task(TaskStatus::Blocked),
        "task.failed" => task(TaskStatus::Failed),
        "job.pending_review" => job(JobStatus::PendingReview),
        "job.rejected" => job(JobStatus::Active),
        "job.completed" => job(JobStatus::Completed),
        "issue.pending_review" => (
            "Issue",
            transition(payload, IssueStatus::PendingReview, issue_status_label),
        ),
        "milestone.start" => milestone(MilestoneStatus::Active),
        "milestone.complete" => milestone(MilestoneStatus::Completed),
        "milestone.cancel" => milestone(MilestoneStatus::Cancelled),
        "milestone.reopen" => milestone(MilestoneStatus::Planned),
        _ => return None,
    };
    let title = payload["title"]
        .as_str()
        .or_else(|| payload["id"].as_str())
        .unwrap_or("Untitled");
    let mut body = format!("**{entity}:** {}\n**Status:** {status}", escape(title));
    if event_type == "job.rejected" {
        body.push_str("\n**Review:** Rejected");
    }
    if let Some(reason) = ["reason", "review_reason"]
        .iter()
        .filter_map(|key| payload[*key].as_str())
        .find(|reason| !reason.trim().is_empty())
    {
        body.push_str(&format!("\n**Reason:** {}", escape(reason)));
    }
    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn historical_events_show_only_the_known_status() {
        assert_eq!(
            body(
                "task.blocked",
                &json!({"title":"Build", "status":"BLOCKED"})
            )
            .unwrap(),
            "**Task:** Build\n**Status:** Blocked"
        );
        assert_eq!(
            body(
                "job.rejected",
                &json!({"title":"Release", "review_reason":"Missing *tests*"})
            )
            .unwrap(),
            "**Job:** Release\n**Status:** Active\n**Review:** Rejected\n**Reason:** Missing \\*tests\\*"
        );
    }
}
