//! Service-side scenario boundaries for typed adapters.
use crate::{JobStatus, Outcome, Service, TaskPhase, TaskStatus, WriteOptions};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

impl Service {
    /// Replays precede mutable discussion, document, lease and policy checks.
    pub async fn workflow_replay(
        &self,
        source: &Value,
        options: &WriteOptions,
    ) -> Result<Option<Outcome>> {
        ensure!(
            options
                .idempotency_key
                .as_ref()
                .is_some_and(|key| !key.trim().is_empty()),
            "invalid: workflow requires idempotency key"
        );
        self.store().replay(source, options).await
    }

    pub async fn apply_workflow(
        &self,
        request: Value,
        options: WriteOptions,
        source: Value,
    ) -> Result<Outcome> {
        Box::pin(self.execute_sourced(request, options, Some(source))).await
    }

    /// Claim a ready Task in the accepting host session without attaching discussion.
    pub async fn accept_task(
        &self,
        job: &str,
        task: &str,
        project: &str,
        expect_job_revision: i64,
        options: WriteOptions,
        source: Value,
    ) -> Result<Outcome> {
        if let Some(outcome) = self.workflow_replay(&source, &options).await? {
            return Ok(outcome);
        }
        let request = json!({
            "command": "task.claim",
            "task": task,
            "executor": options.actor_ref,
            "session": options.session_ref,
            "delegated_by": format!("job:{job}"),
            "workflow": {
                "accept": job,
                "project": project,
                "expect_job_revision": expect_job_revision
            }
        });
        self.apply_workflow(request, options, source).await
    }

    /// A single snapshot for the decision. Recheck both revisions and the lease on write.
    pub async fn finish_context(
        &self,
        id: &str,
        project: &str,
        revision: i64,
        options: &WriteOptions,
    ) -> Result<Value> {
        let state = self
            .store()
            .request_snapshot(&json!({"command":"job.status","task":id}))
            .await?;
        let task = &state.tasks[state.task_index(id)?];
        let job = &state.jobs[state.job_index(&task.job_id)?];
        ensure!(
            task.id == id
                && job.project_id == project
                && job.status == JobStatus::Active
                && task.phase == Some(TaskPhase::Executing),
            "conflict: expected an EXECUTING Task in this Project"
        );
        ensure!(
            job.revision == revision && options.expected_revision == Some(task.revision),
            "conflict: Job or Task revision changed"
        );
        ensure!(
            state.leases.iter().any(|l| l.task_id == id
                && Some(&l.token) == options.lease_token.as_ref()
                && Some(&l.session_ref) == options.session_ref.as_ref()
                && l.executor_ref == options.actor_ref
                && l.lease_expires_at > self.store().now()),
            "conflict: stale lease"
        );
        let mut last = true;
        let mut scope = Vec::new();
        for sibling in state.tasks.iter().filter(|t| t.job_id == job.id) {
            if sibling.id != id
                && !matches!(sibling.status, TaskStatus::Done | TaskStatus::Cancelled)
            {
                last = false;
            }
            scope.push(json!({"title":sibling.title,"status":sibling.status}));
        }
        let prompts = job
            .conversation
            .iter()
            .filter(|m| m.role == "user")
            .map(|m| &m.text)
            .collect::<Vec<_>>();
        Ok(
            json!({"title":job.title,"goal":job.goal,"prompt":job.prompt,"followups":prompts,
            "review_policy":job.review_policy,"tasks":scope,"task":task.title,"final":last}),
        )
    }

    /// Register and publish before start. A failed publication is resumable
    /// with the same registration receipt.
    pub async fn launch(
        &self,
        mut request: Value,
        mut options: WriteOptions,
        source: Value,
    ) -> Result<Outcome> {
        let plan = &source["params"]["plan"];
        let mode = crate::mutations::required(plan, "mode")?;
        let id = crate::mutations::required(&request, "task")?;
        let mut registration = options.clone();
        if mode != "reuse" {
            options.expected_revision = Some(
                options
                    .expected_revision
                    .and_then(|n| n.checked_add(1))
                    .context("invalid Task revision")?,
            );
        }
        if let Some(outcome) = self.workflow_replay(&source, &options).await? {
            return Ok(outcome);
        }
        let task = self.store().task_result(id).await?;
        ensure!(
            task["id"] == id
                && task["project_id"] == request["workflow"]["project"]
                && task["lease"]["executor_ref"] == options.actor_ref,
            "conflict: wrong Project or owner"
        );
        let review = json!({"version":plan["version"],"hash":plan["hash"]});
        if mode == "reuse" {
            request["workflow"]["plan"] = review;
        } else {
            registration.idempotency_key = registration
                .idempotency_key
                .map(|key| format!("workflow:register:{key}"));
            let mut registered=self.execute(json!({"command":format!("plan.{mode}"),"task":id,"body":plan["body"],"review":review}),registration).await?;
            if registered.projection_pending.is_some() {
                registered.result = json!({"status":"plan_pending","next":"retry_same_key","version":registered.result["version"]});
                return Ok(registered);
            }
            request["workflow"]["plan"] =
                json!({"version":registered.result["version"],"body":plan["body"]});
        }
        self.apply_workflow(request, options, source).await
    }
}
