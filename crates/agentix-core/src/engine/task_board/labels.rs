use agentix_task::{IssueStatus, JobStatus, MilestoneStatus, TaskPhase, TaskStatus};

pub(super) const fn job_status_label(status: JobStatus) -> &'static str {
    match status {
        JobStatus::Active => "Active",
        JobStatus::PendingReview => "Pending review",
        JobStatus::Completed => "Completed",
        JobStatus::Cancelled => "Cancelled",
    }
}

pub(super) const fn issue_status_label(status: IssueStatus) -> &'static str {
    match status {
        IssueStatus::Todo => task_status_label(TaskStatus::Todo),
        IssueStatus::Active => job_status_label(JobStatus::Active),
        IssueStatus::PendingReview => job_status_label(JobStatus::PendingReview),
        IssueStatus::Completed => job_status_label(JobStatus::Completed),
        IssueStatus::Cancelled => job_status_label(JobStatus::Cancelled),
    }
}

pub(super) const fn task_status_label(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Todo => "Todo",
        TaskStatus::InProgress => "In progress",
        TaskStatus::Blocked => "Blocked",
        TaskStatus::WaitingUser => "Waiting user",
        TaskStatus::Done => "Done",
        TaskStatus::Failed => "Failed",
        TaskStatus::Cancelled => job_status_label(JobStatus::Cancelled),
    }
}

pub(super) const fn task_phase_label(phase: TaskPhase) -> &'static str {
    match phase {
        TaskPhase::Planning => "Planning",
        TaskPhase::Executing => "Executing",
    }
}

pub(super) const fn milestone_status_label(status: MilestoneStatus) -> &'static str {
    match status {
        MilestoneStatus::Planned => "Planned",
        MilestoneStatus::Active => job_status_label(JobStatus::Active),
        MilestoneStatus::Completed => job_status_label(JobStatus::Completed),
        MilestoneStatus::Cancelled => job_status_label(JobStatus::Cancelled),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_preserves_words(raw: impl std::fmt::Display, label: &str) {
        assert_eq!(
            label.replace(' ', "_").to_ascii_uppercase(),
            raw.to_string()
        );
        assert!(label.starts_with(|c: char| c.is_ascii_uppercase()));
        assert!(
            label
                .chars()
                .skip(1)
                .all(|c| c.is_ascii_lowercase() || c == ' ')
        );
    }

    #[test]
    fn job_labels_preserve_original_words_with_sentence_case() {
        for status in JobStatus::ALL {
            assert_preserves_words(status, job_status_label(status));
        }
    }

    #[test]
    fn issue_labels_preserve_original_words_with_sentence_case() {
        for status in [
            IssueStatus::Todo,
            IssueStatus::Active,
            IssueStatus::PendingReview,
            IssueStatus::Completed,
            IssueStatus::Cancelled,
        ] {
            assert_preserves_words(status, issue_status_label(status));
        }
    }

    #[test]
    fn task_labels_preserve_original_words_with_sentence_case() {
        for status in TaskStatus::ALL {
            assert_preserves_words(status, task_status_label(status));
        }
        for phase in [TaskPhase::Planning, TaskPhase::Executing] {
            assert_preserves_words(phase, task_phase_label(phase));
        }
    }
}
