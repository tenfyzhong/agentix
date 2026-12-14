//! Compose domain writes in the caller's transaction. Only the outer operation
//! owns a receipt. No file or provider access is allowed here.
use super::Store;
use crate::{JobStatus, Snapshot, TaskStatus, WriteOptions, mutations::required, scoped};
use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};
use sqlx::SqliteConnection;
use std::collections::BTreeMap;

fn summary(state: &Snapshot, id: &str, project: &str) -> Result<Value> {
    let job = &state.jobs[state.job_index(id)?];
    ensure!(job.project_id == project, "conflict: wrong Project");
    let mut ready = Vec::new();
    let mut counts = BTreeMap::new();
    let mut tasks = Vec::new();
    for task in state.tasks.iter().filter(|t| t.job_id == job.id) {
        *counts.entry(task.status.to_string()).or_insert(0usize) += 1;
        let blockers = task
            .dependencies
            .iter()
            .filter(|id| {
                !state
                    .tasks
                    .iter()
                    .any(|t| &t.id == *id && t.status == TaskStatus::Done)
            })
            .collect::<Vec<_>>();
        if task.status == TaskStatus::Todo && blockers.is_empty() && job.status == JobStatus::Active
        {
            ready.push(&task.id);
        }
        let owner = state
            .leases
            .iter()
            .find(|l| l.task_id == task.id)
            .map(|l| &l.executor_ref);
        let version = state
            .plans
            .iter()
            .find(|p| p.task_id == task.id)
            .map(|p| p.version);
        tasks.push(json!({"id":task.id,"title":task.title,"revision":task.revision,"status":task.status,
            "phase":task.phase,"owner":owner,"blockers":blockers,"reason":task.reason,"plan_version":version}));
    }
    Ok(
        json!({"job":{"id":job.id,"project_id":job.project_id,"title":job.title,"status":job.status,
        "issue_id":job.issue_id,"revision":job.revision,"review_policy":job.review_policy,"review_reason":job.review_reason},
        "ready":ready,"counts":counts,"tasks":tasks}),
    )
}

impl Store {
    pub async fn workflow_status(&self, id: &str, project: &str) -> Result<Value> {
        let state = self
            .request_snapshot(&json!({"command":"job.status","job":id}))
            .await?;
        summary(&state, id, project)
    }

    async fn workflow_step(
        &self,
        tx: &mut SqliteConnection,
        request: Value,
        options: &WriteOptions,
    ) -> Result<Value> {
        let mut step = options.clone();
        step.idempotency_key = None;
        step.expected_revision = None;
        step.lease_token = None;
        Ok(Box::pin(self.execute_in(tx, request, step, Value::Null))
            .await?
            .result)
    }

    async fn add_graph(
        &self,
        tx: &mut SqliteConnection,
        id: &str,
        workflow: &Value,
        options: &WriteOptions,
    ) -> Result<Map<String, Value>> {
        let mut ids = Map::new();
        if let Some(nodes) = workflow["tasks"].as_array() {
            for node in nodes {
                let dependencies = node["depends_on"]
                    .as_array()
                    .context("invalid dependencies")?
                    .iter()
                    .map(|key| {
                        ids.get(key.as_str().context("invalid key")?)
                            .cloned()
                            .context("unknown dependency")
                    })
                    .collect::<Result<Vec<Value>>>()?;
                let added = self
                    .workflow_step(
                        tx,
                        json!({"command":"task.add","job":id,"title":node["title"],
                    "name":node["name"],"dependencies":dependencies}),
                        options,
                    )
                    .await?;
                ids.insert(required(node, "key")?.into(), added["id"].clone());
            }
        }
        Ok(ids)
    }

    async fn claim_ready(
        &self,
        tx: &mut SqliteConnection,
        job: &str,
        id: &str,
        options: &WriteOptions,
        workflow: &Value,
    ) -> Result<Value> {
        let state =
            scoped::load_request(tx, &json!({"command":"task.start","task":id}), self.now())
                .await?;
        let task = &state.tasks[state.task_index(id)?];
        ensure!(
            task.id == id && task.job_id == job,
            "conflict: Task belongs to another Job"
        );
        ensure!(
            workflow["expect_task_revision"].is_null()
                || workflow["expect_task_revision"] == task.revision,
            "conflict: Task revision changed"
        );
        if task.status == TaskStatus::InProgress {
            ensure!(
                state.leases.iter().any(|l| l.task_id == id
                    && l.executor_ref == options.actor_ref
                    && Some(&l.session_ref) == options.session_ref.as_ref()
                    && l.lease_expires_at > self.now()),
                "conflict: not the current owner"
            );
            return state.task_result(id);
        }
        if workflow["resume"].is_string() {
            ensure!(
                workflow["expect_task_revision"] == task.revision,
                "conflict: expected Task revision required to claim"
            );
        }
        ensure!(
            task.status == TaskStatus::Todo
                || (task.status == TaskStatus::Blocked && task.system_block),
            "conflict: Task requires explicit recovery"
        );
        ensure!(
            state.dependencies_done(task),
            "blocked: dependencies are incomplete"
        );
        self.workflow_step(
            tx,
            json!({"command":"task.claim","task":id,"executor":options.actor_ref,
            "session":options.session_ref,"delegated_by":task.delegated_by}),
            options,
        )
        .await
    }

    pub(super) async fn workflow_result(
        &self,
        tx: &mut SqliteConnection,
        workflow: &Value,
        result: &Value,
        options: &WriteOptions,
    ) -> Result<Value> {
        let id = result["job_id"].as_str().unwrap_or(required(result, "id")?);
        let ids = self.add_graph(tx, id, workflow, options).await?;
        let selected = workflow["resume"].as_str().or_else(|| {
            workflow["claim"]
                .as_str()
                .and_then(|key| ids.get(key)?.as_str())
        });
        let task = if let Some(task) = selected {
            self.claim_ready(tx, id, task, options, workflow).await?
        } else if result["job_id"].is_string() {
            result.clone()
        } else {
            Value::Null
        };
        let state =
            scoped::load_request(tx, &json!({"command":"job.status","job":id}), self.now()).await?;
        let mut output = summary(&state, id, required(workflow, "project")?)?;
        output["status"] = json!("applied");
        output["ids"] = Value::Object(ids);
        output["next"] = json!(match task["phase"].as_str() {
            Some("PLANNING") => "review_plan",
            Some("EXECUTING") => "verify_work",
            _ if output["job"]["status"] == "PENDING_REVIEW" => "human_review",
            _ if output["job"]["status"] == "COMPLETED" => "complete",
            _ => "inspect_tasks",
        });
        output["task"] = task;
        Ok(output)
    }
}
