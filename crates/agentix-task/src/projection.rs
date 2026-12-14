use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

use crate::{
    Config, Outcome, Plan, Snapshot, Store, Task, TaskStatus, WriteOptions, mutations::required,
    new_id, store::hash_bytes,
};

#[cfg(test)]
#[path = "projection_tests.rs"]
mod tests;

#[path = "projection_index.rs"]
mod index;
#[path = "issue_content.rs"]
mod issue_content;
#[path = "issue_projection.rs"]
mod issue_documents;
use index::ProjectionIndex;

fn verify_review(plan: &Plan, bytes: &[u8], review: &Value) -> Result<()> {
    ensure!(
        plan.pending_body.is_none() && review["version"] == plan.version,
        "conflict: Plan version changed or publication pending"
    );
    let (properties, body) = split_properties(std::str::from_utf8(bytes)?)?;
    ensure!(
        properties["id"] == plan.task_id,
        "conflict: wrong Plan document"
    );
    if let Some(hash) = review["hash"].as_str() {
        ensure!(
            hash_bytes(bytes) == hash,
            "conflict: reviewed Plan hash changed"
        );
    } else {
        let reviewed = split_properties(required(review, "body")?)?.1;
        ensure!(
            body.trim_end_matches('\n') == reviewed.trim_end_matches('\n'),
            "conflict: reviewed Plan body changed"
        );
    }
    Ok(())
}

#[derive(Clone)]
pub struct Service {
    config: Config,
    store: Store,
    defer_projections: bool,
}

impl Service {
    pub fn new(config: Config, store: Store) -> Result<Self> {
        config.validate()?;
        Ok(Self {
            config,
            store,
            defer_projections: false,
        })
    }
    pub async fn open(config: Config) -> Result<Self> {
        config.validate()?;
        let store = Store::open(&config.storage.path).await?;
        Self::new(config, store)
    }
    #[must_use]
    pub fn config(&self) -> &Config {
        &self.config
    }
    #[must_use]
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// The resident process retries the durable projection queue independently.
    #[must_use]
    pub fn with_deferred_projections(mut self) -> Self {
        self.defer_projections = true;
        self
    }

    #[must_use]
    pub fn defers_projections(&self) -> bool {
        self.defer_projections
    }

    /// One registered note, using indexed entity reads instead of a snapshot.
    pub async fn obsidian_note(&self, id: &str) -> Result<Value> {
        let Some((entity, project_key)) = self.store.obsidian_record(id).await? else {
            return Ok(Value::Null);
        };
        self.obsidian_record_note(&entity, &project_key)
    }

    fn obsidian_record_note(&self, entity: &Value, project_key: &str) -> Result<Value> {
        let id = entity["id"].as_str().context("missing note ID")?;
        let kind = id.split_once('_').context("invalid ID")?.0;
        let relative = match kind {
            "task" => {
                let filename = crate::naming::numbered_name(
                    entity["name"].as_str().context("missing task name")?,
                    entity["created_at"]
                        .as_i64()
                        .context("missing task creation date")?,
                    entity["sequence"]
                        .as_u64()
                        .context("missing task sequence")?,
                )?;
                format!("{project_key}/Tasks/{filename}.md")
            }
            "job" | "issue" | "milestone" => entity["document_path"]
                .as_str()
                .context("missing job path")?
                .to_owned(),
            _ => anyhow::bail!("invalid: unsupported note kind"),
        };
        self.safe_path(&relative)?;
        let path = self
            .config
            .vault_relative_path(Path::new(&relative))
            .to_string_lossy()
            .replace('\\', "/")
            .trim_start_matches("./")
            .to_owned();
        let status = entity["status"].clone();
        let mut properties = json!({"status":status, "revision":entity["revision"]});
        if kind == "task" {
            for key in ["phase", "dependencies"] {
                properties[key] = entity[key].clone();
            }
        } else if kind == "job" {
            properties["issue_id"] = entity["issue_id"].clone();
            properties["issue"] =
                match (entity["issue_path"].as_str(), entity["issue_name"].as_str()) {
                    (Some(path), Some(name)) => json!(self.link(path, name)),
                    _ => Value::Null,
                };
            properties["review_reason"] = entity["review_reason"].clone();
        } else if kind == "issue" {
            properties["issue_type"] = entity["issue_type"].clone();
            properties["review_reason"] = entity["review_reason"].clone();
            properties["milestone_id"] = entity["milestone_id"].clone();
        }
        if kind == "milestone" {
            properties["started_at"] = optional_local_timestamp(entity["started_at"].as_i64())?;
            properties["archived_at"] = optional_local_timestamp(entity["archived_at"].as_i64())?;
            properties["archived"] = json!(entity["archived_at"].is_i64());
        }
        {
            for key in ["created_at", "updated_at", "completed_at"] {
                properties[key] = optional_local_timestamp(entity[key].as_i64())?;
            }
            for key in if kind == "task" {
                &["started_at"][..]
            } else {
                &["cancelled_at", "pending_review_at"][..]
            } {
                properties[*key] = optional_local_timestamp(entity[*key].as_i64())?;
            }
        }
        Ok(
            json!({"kind":kind,"id":entity["id"],"project_id":entity["project_id"],
            "path":path,"status":status,"revision":entity["revision"],"properties":properties}),
        )
    }

    /// Authoritative identities and status properties for the Obsidian bridge.
    /// Paths are relative to the vault; no ownership credentials are exported.
    pub async fn obsidian_snapshot(&self) -> Result<Value> {
        let notes = self
            .store
            .obsidian_records()
            .await?
            .iter()
            .map(|(entity, project_key)| self.obsidian_record_note(entity, project_key))
            .collect::<Result<Vec<_>>>()?;
        Ok(json!({"documents":self.config.documents,"notes":notes}))
    }

    /// Group sibling creations while retaining each mutation's receipt and event.
    /// A rejected item rolls back to its savepoint and ends the successful prefix.
    pub async fn add_tasks(
        &self,
        items: Vec<(Value, WriteOptions)>,
    ) -> Result<(Vec<Outcome>, Option<anyhow::Error>)> {
        ensure!((2..=32).contains(&items.len()), "invalid task group size");
        let job = required(&items[0].0, "job")?;
        for (request, _) in &items {
            ensure!(
                request["command"] == "task.add"
                    && request["job"] == job
                    && request.get("dependencies").is_none(),
                "expected independent task additions to one Job"
            );
        }
        self.store.reap_expired().await?;
        if let Some((mut outcomes, failure)) = self.store.try_add_tasks(job, &items).await? {
            if let Some(last) = outcomes.last_mut() {
                self.sync_mutation_outcome("task.add", last).await?;
            }
            return Ok((outcomes, failure));
        }
        // Linked Issues require document reconciliation. Keep the normal guarded
        // path there, including its receipt check before any vault access.
        let mut outcomes = Vec::with_capacity(items.len());
        for (request, options) in items {
            match self.execute(request, options).await {
                Ok(outcome) => outcomes.push(outcome),
                Err(error) => return Ok((outcomes, Some(error))),
            }
        }
        Ok((outcomes, None))
    }

    pub async fn execute(&self, request: Value, options: WriteOptions) -> Result<Outcome> {
        // Keep the projection and replay state out of every enclosing command
        // future, including offline commands on the Windows main thread.
        Box::pin(self.execute_sourced(request, options, None)).await
    }

    #[allow(clippy::too_many_lines)] // Keep document observation, replay and guarded writes in one boundary.
    pub(crate) async fn execute_sourced(
        &self,
        mut request: Value,
        mut options: WriteOptions,
        source: Option<Value>,
    ) -> Result<Outcome> {
        crate::issue::validate_public_hashes(&request)?;
        self.store.reap_expired().await?;
        let command_name = required(&request, "command")?.to_owned();
        let command = command_name.as_str();
        if matches!(command, "plan.create" | "plan.revise") {
            return self.write_plan(request, options).await;
        }
        if let Some(mut outcome) = self
            .store
            .replay(source.as_ref().unwrap_or(&request), &options)
            .await?
        {
            if outcome.result["staged"] == true
                || (command == "session.record" && outcome.result["unchanged"] == true)
            {
                return Ok(outcome);
            }
            self.sync_mutation_outcome(command, &mut outcome).await?;
            return Ok(outcome);
        }
        let state = self.store.request_snapshot(&request).await?;
        let needs_issues = !state.issues.is_empty()
            || command.starts_with("issue.")
            || command.starts_with("milestone.");
        let lock = if matches!(command, "task.start" | "project.merge") || needs_issues {
            Some(self.lock_output().await?)
        } else {
            None
        };
        if needs_issues
            && !matches!(
                command,
                "project.delete"
                    | "job.delete"
                    | "issue.start"
                    | "issue.submit"
                    | "issue.approve"
                    | "issue.reject"
                    | "issue.cancel"
                    | "issue.reopen"
                    | "issue.archive"
                    | "issue.unarchive"
            )
        {
            let imported = Box::pin(self.reconcile_issue_documents_locked(Some(&state))).await?;
            if let Some((before, after)) = request["issue"]
                .as_str()
                .or_else(|| request["milestone"].as_str())
                .and_then(|id| imported.get(id))
            {
                // Rebase only across our own serialized authoring import.
                // An externally changed revision must still fail its guard.
                let writes_authored_content = match command {
                    "issue.update" => ["requirement", "acceptance", "notes"]
                        .iter()
                        .any(|field| request.get(field).is_some()),
                    "milestone.update" => request.get("goal").is_some(),
                    "issue.approve" => true,
                    _ => false,
                };
                if !writes_authored_content && options.expected_revision == Some(*before) {
                    options.expected_revision = Some(*after);
                }
            }
        }
        // Replays must remain valid even if the Plan file subsequently disappears.
        if command == "task.start"
            && self
                .store
                .replay(source.as_ref().unwrap_or(&request), &options)
                .await?
                .is_none()
        {
            let state = self.store.request_snapshot(&request).await?;
            let mut preview = state.clone();
            crate::mutations::apply(&mut preview, &request, &options, self.store.now())?;
            let task = &state.tasks[state.task_index(required(&request, "task")?)?];
            let plan = state
                .plans
                .iter()
                .find(|p| Some(&p.id) == task.current_plan.as_ref())
                .context("invalid: current Plan is required before start")?;
            let bytes = std::fs::read(self.safe_path(&plan.path)?)
                .context("current Plan file is missing")?;
            if let Some(review) = request["workflow"].get("plan") {
                verify_review(plan, &bytes, review)?;
            }
            ensure!(
                !split_properties(std::str::from_utf8(&bytes)?)?
                    .1
                    .trim()
                    .is_empty(),
                "invalid: current Plan is empty"
            );
        }
        let source = source.unwrap_or_else(|| request.clone());
        if command == "project.merge" {
            let state = self.store.request_snapshot(&request).await?;
            self.validate_project_merge(&state, &request, &options)?;
            // Protect both identities across the file preflight and database transaction.
            let project = &state.projects[state.project_index(required(&request, "project")?)?];
            let source = &state.projects[state.project_index(required(&request, "source")?)?];
            request["merge_revision"] = json!(project.revision);
            request["source_revision"] = json!(source.revision);
        }
        let recording = command == "session.record";
        let notify_session = if matches!(
            command,
            "session.start" | "session.heartbeat" | "session.end"
        ) {
            request["session"].as_str().map(str::to_owned)
        } else {
            None
        };
        self.prepare_issue_content(&mut request, &options).await?;
        // Keep the file journal on an ambiguous commit failure. The next locked
        // pass removes it only after checking committed metadata and receipts.
        let mut outcome = self.store.execute_as(request, options, source).await?;
        if let Some(session) = notify_session {
            outcome.result["issue_cancellations"] =
                self.store.issue_cancellations(&session).await?;
        }
        drop(lock);
        // Session drafts produce no documents and must not depend on vault access.
        if outcome.result["staged"] == true || (recording && outcome.result["unchanged"] == true) {
            return Ok(outcome);
        }
        self.sync_mutation_outcome(command, &mut outcome).await?;
        Ok(outcome)
    }

    async fn sync_mutation_outcome(&self, command: &str, outcome: &mut Outcome) -> Result<()> {
        if self.defer_projections {
            return Ok(());
        }
        if let Err(error) = self.sync_pending().await {
            outcome.projection_pending = Some(error.to_string());
        }
        if matches!(command, "project.archive" | "project.unarchive") {
            outcome.result = serde_json::to_value(
                self.store
                    .project_result(required(&outcome.result, "id")?)
                    .await?,
            )?;
        } else if command == "job.create"
            && let Some(archived_path) = outcome.result["document_path"]
                .as_str()
                .and_then(|path| path.strip_prefix("Archived Projects/"))
        {
            let active_path = format!("Projects/{archived_path}");
            let id = required(&outcome.result, "id")?;
            if self.store.job_document_path(id).await?.as_deref() == Some(&active_path) {
                // Reflect the move without returning the revision of later Job edits on replay.
                let revision = outcome.result["revision"]
                    .as_i64()
                    .context("missing Job revision")?;
                outcome.result["document_path"] = json!(active_path);
                outcome.result["revision"] = json!(revision + 1);
            }
        }
        Ok(())
    }

    /// Serialize all writers of project documents, including Memory projections.
    pub async fn lock_output(&self) -> Result<File> {
        self.config.validate()?;
        std::fs::create_dir_all(self.config.output_dir())?;
        let path = self.safe_path(".taskix.lock")?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)?;
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) => {
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                }
                Err(error) => return Err(error.into()),
            }
        }
        self.recover_project_merges_locked().await?;
        self.migrate_legacy_archive_folders_locked().await?;
        self.reconcile_project_folders_locked().await?;
        self.relocate_archived_projects_locked().await?;
        self.migrate_issue_content_locked().await?;
        self.cleanup_issue_content_journals_locked().await?;
        Ok(lock)
    }

    pub async fn sync(&self) -> Result<()> {
        self.sync_all().await
    }

    pub async fn sync_pending_documents(&self) -> Result<()> {
        self.sync_pending().await
    }

    /// Import one registered delivery note without loading the whole vault.
    pub async fn sync_delivery_document(&self, id: &str) -> Result<()> {
        let command = if id.starts_with("issue_") {
            json!({"command":"issue.update","issue":id})
        } else if id.starts_with("milestone_") {
            json!({"command":"milestone.update","milestone":id})
        } else {
            anyhow::bail!("invalid: expected an Issue or Milestone ID");
        };
        {
            let _lock = self.lock_output().await?;
            let state = self.store.request_snapshot(&command).await?;
            Box::pin(self.reconcile_issue_documents_locked(Some(&state))).await?;
        }
        self.sync_pending().await
    }

    async fn sync_all(&self) -> Result<()> {
        let _lock = self.lock_output().await?;
        Box::pin(self.reconcile_issue_documents_locked(None)).await?;
        self.store.reap_expired().await?;
        self.render_locked().await
    }

    async fn sync_pending(&self) -> Result<()> {
        let _lock = self.lock_output().await?;
        self.cleanup_deleted_documents().await?;
        if self.store.rebuild_pending().await? {
            Box::pin(self.reconcile_issue_documents_locked(None)).await?;
            return self.render_locked().await;
        }
        let mut error = None;
        // Capture generations after import. Bound queue memory and try each
        // document once; concurrent later generations remain durable for retry.
        let mut cursor = String::new();
        loop {
            let pending = self.store.pending_batch(&cursor).await?;
            if pending.is_empty() {
                break;
            }
            for (key, generation) in pending {
                cursor.clone_from(&key);
                if let Err(failure) = self.render_pending_document(&key, generation).await {
                    error.get_or_insert(failure);
                }
            }
        }
        error.map_or(Ok(()), Err)
    }

    async fn render_pending_document(&self, key: &str, generation: String) -> Result<()> {
        let mut state = self.store.projection_snapshot(key).await?;
        // Status publication must not import existing Issue prose or invalidate review.
        // Only a missing canonical file needs filename-rename recovery here.
        let missing_issue = if let Some(issue) = state
            .issues
            .iter()
            .find(|issue| key == format!("issue:{}", issue.id))
        {
            !self.safe_path(&issue.document_path)?.exists()
        } else {
            false
        };
        if key.starts_with("milestone:") || missing_issue {
            state
                .issues
                .retain(|issue| key == format!("issue:{}", issue.id));
            state
                .milestones
                .retain(|milestone| key == format!("milestone:{}", milestone.id));
            // Keep reconciliation's transaction future out of every caller's inline state.
            Box::pin(self.reconcile_issue_documents_locked(Some(&state))).await?;
            state = self.store.projection_snapshot(key).await?;
        }
        self.render_state_locked(
            &state,
            Some(key),
            &BTreeMap::from([(key.to_owned(), generation)]),
        )
        .await
    }

    // Launch needs one published Task document. Leave unrelated generations
    // for the resident projection worker, except during a global rebuild.
    async fn publish_plan(&self, lock: File, scoped: bool, outcome: &mut Outcome) -> Result<()> {
        let result = if scoped && !self.store.rebuild_pending().await? {
            let key = format!("task:{}", required(&outcome.result, "task_id")?);
            if let Some(generation) = self.store.document_generation(&key).await? {
                self.render_pending_document(&key, generation).await
            } else {
                Ok(())
            }
        } else {
            drop(lock);
            self.sync_pending().await
        };
        if let Err(error) = result {
            outcome.projection_pending = Some(error.to_string());
        }
        Ok(())
    }

    async fn write_plan(&self, request: Value, options: WriteOptions) -> Result<Outcome> {
        let scoped = self.defer_projections && request.get("review").is_some();
        let lock = self.lock_output().await?;
        if let Some(mut outcome) = self.store.replay(&request, &options).await? {
            // An old successful request may predate the readable-path migration.
            if let Some(plan) = self
                .store
                .request_snapshot(
                    &json!({"command":"plan.revise","task":outcome.result["task_id"]}),
                )
                .await?
                .plans
                .iter()
                .find(|p| Some(p.task_id.as_str()) == outcome.result["task_id"].as_str())
            {
                outcome.result["path"] = json!(plan.path);
            }
            outcome.result["absolute_path"] =
                json!(self.safe_path(required(&outcome.result, "path")?)?);
            self.publish_plan(lock, scoped, &mut outcome).await?;
            return Ok(outcome);
        }
        let state = self.store.request_snapshot(&request).await?;
        let task = &state.tasks[state.task_index(required(&request, "task")?)?];
        let command = required(&request, "command")?;
        match (command, task.current_plan.is_some()) {
            ("plan.create", true) => {
                bail!(
                    "conflict: Task already has a Plan. Use plan.show to review it or plan.revise to change it"
                );
            }
            ("plan.revise", false) => {
                bail!("conflict: Task has no Plan. Use plan.create to publish the first version");
            }
            _ => {}
        }
        let body = required(&request, "body")?;
        ensure!(
            !split_properties(body)?.1.trim().is_empty(),
            "invalid: Plan body is empty"
        );
        let version = state
            .plans
            .iter()
            .filter(|p| p.task_id == task.id)
            .map(|p| p.version)
            .max()
            .unwrap_or(0)
            + 1;
        let current = state.plans.iter().find(|p| p.task_id == task.id);
        let plan = Plan {
            id: current.map_or_else(|| new_id("plan"), |p| p.id.clone()),
            task_id: task.id.clone(),
            version,
            path: crate::naming::task_path(&state, task)?,
            hash: hash_bytes(body.as_bytes()),
            created_at: current.map_or_else(|| self.store.now(), |p| p.created_at),
            updated_at: self.store.now(),
            pending_body: Some(body.into()),
        };
        let path = self.safe_path(&plan.path)?;
        if let Some(review) = request.get("review") {
            ensure!(
                task.phase == Some(crate::TaskPhase::Planning),
                "conflict: expected PLANNING"
            );
            if let Some(previous) = current {
                verify_review(previous, &std::fs::read(&path)?, review)?;
            }
        }
        let registration = json!({"command":"plan.register","task":task.id,"plan":plan});
        // Validate ownership and state before touching the filesystem.
        let mut preview = state.clone();
        crate::mutations::apply(&mut preview, &registration, &options, self.store.now())?;
        let managed_task = if current.is_none() && path.is_file() {
            let (properties, _) = split_properties(&std::fs::read_to_string(&path)?)?;
            properties["taskix-generated"] == true && properties["id"] == task.id
        } else {
            false
        };
        ensure!(
            current.is_some() || !path.exists() || managed_task,
            "conflict: unregistered Plan file exists; preserve or move it before retrying"
        );
        // Commit authorization and the replacement body together. Sync publishes it
        // after commit, so a rejected write cannot overwrite the current Plan.
        let mut outcome = self
            .store
            .execute_as(registration, options, request)
            .await?;
        outcome.result["absolute_path"] = json!(path);
        self.publish_plan(lock, scoped, &mut outcome).await?;
        Ok(outcome)
    }

    pub async fn plan(&self, task: &str) -> Result<Value> {
        let plan = self.store.current_plan(task).await?;
        let path = self.safe_path(&plan.path)?;
        let body = std::fs::read_to_string(&path)?;
        self.store
            .update_plan_hash(&plan.id, &hash_bytes(body.as_bytes()))
            .await?;
        let mut result = serde_json::to_value(&plan)?;
        result["hash"] = json!(hash_bytes(body.as_bytes()));
        result["absolute_path"] = json!(path);
        let (properties, content) = split_properties(&body)?;
        result["body"] = json!(content);
        result["properties"] = properties;
        Ok(result)
    }

    /// Read the authored Task body without changing its Plan hash or task state.
    pub async fn task_markdown(&self, id: &str) -> Result<String> {
        let state = self.store.task_document_snapshot(id).await?;
        let task = &state.tasks[state.task_index(id)?];
        let path = self.safe_path(&crate::naming::task_path(&state, task)?)?;
        let document = std::fs::read_to_string(path)?;
        Ok(split_properties(&document)?.1.to_owned())
    }

    /// Read authored Job sections, excluding generated local navigation and graphs.
    pub async fn job_markdown(&self, id: &str) -> Result<String> {
        let job = self.store.job_record(id).await?;
        let document = std::fs::read_to_string(self.safe_path(&job.document_path)?)?;
        let goal = section(&document, "goal")?.unwrap_or_else(|| job.goal.clone());
        let notes = section(&document, "notes")?.unwrap_or_default();
        Ok(format!(
            "## Goal\n\n{goal}\n\n## Notes\n\n{notes}\n{}{}",
            prompt_markdown(&job.prompt),
            conversation_markdown(&job)
        ))
    }

    pub(crate) fn safe_path(&self, relative: &str) -> Result<PathBuf> {
        self.config.document_path(Path::new(relative))
    }

    #[allow(clippy::too_many_lines)]
    async fn render_locked(&self) -> Result<()> {
        self.cleanup_deleted_documents().await?;
        let pending = self.store.pending_documents().await?;
        let state = self.store.snapshot().await?;
        self.render_state_locked(&state, None, &pending).await
    }

    #[allow(clippy::too_many_lines)]
    async fn render_state_locked(
        &self,
        state: &Snapshot,
        selected: Option<&str>,
        pending: &BTreeMap<String, String>,
    ) -> Result<()> {
        // Mark only the snapshot's sequence as rendered, even if writers commit during IO.
        let sequence = self.store.latest_sequence().await?;
        let selected_keys = selected.map(|key| {
            let mut keys = BTreeSet::from([key.to_owned()]);
            if key == "dashboard" {
                keys.insert("pending-review".into());
                keys.insert("issues-dashboard".into());
            }
            if key.starts_with("task:") {
                keys.extend(state.plans.iter().map(|p| format!("plan:{}", p.id)));
            }
            keys
        });
        let previous = self.store.document_paths(selected_keys.as_ref()).await?;
        let previous_paths: BTreeSet<_> = previous.values().map(String::as_str).collect();
        let index = ProjectionIndex::new(state);
        let includes = |key: &str| selected.is_none_or(|selected| selected == key);
        let goals = self
            .store
            .metadata_batch(
                &state
                    .jobs
                    .iter()
                    .filter(|job| includes(&format!("job:{}", job.id)))
                    .map(|job| format!("goal:{}", job.id))
                    .collect(),
            )
            .await?;
        let mut paths = BTreeMap::new();
        let mut files = BTreeMap::new();
        self.render_delivery_documents(state, selected, &previous, &mut files, &mut paths)?;
        for project in &state.projects {
            let board_path = format!("{}/Board.md", project.document_directory());
            if includes(&format!("board:{}", project.id)) {
                let (project_sequence, activity) = self.store.project_receipt(project).await?;
                files.insert(
                    board_path.clone(),
                    self.native_board(project, project_sequence, activity)?,
                );
                paths.insert(format!("board:{}", project.id), board_path.clone());
            }
            for job in index
                .jobs_by_project
                .get(project.id.as_str())
                .into_iter()
                .flatten()
            {
                let key = format!("job:{}", job.id);
                if !includes(&key) {
                    continue;
                }
                let previous_path = previous.get(&key).unwrap_or(&job.document_path);
                let source = self.safe_path(previous_path)?;
                let source = if source.exists() {
                    source
                } else {
                    self.safe_path(&job.document_path)?
                };
                let existing = if source.exists() {
                    std::fs::read_to_string(&source)?
                } else {
                    String::new()
                };
                let notes = section(&existing, "notes")?.unwrap_or_default();
                let goal = section(&existing, "goal")?.unwrap_or_else(|| job.goal.clone());
                let goal = if goals
                    .get(&format!("goal:{}", job.id))
                    .is_some_and(|v| v.as_str() != Some(&job.goal))
                {
                    job.goal.clone()
                } else {
                    goal
                };
                let mut properties = split_properties(&existing)?.0;
                properties.as_object_mut().unwrap().extend(
                    self.job_properties(
                        job,
                        project,
                        state
                            .issues
                            .iter()
                            .find(|issue| Some(&issue.id) == job.issue_id.as_ref()),
                        job.parent_job_id
                            .as_deref()
                            .and_then(|id| index.job(id).ok()),
                    )?
                    .as_object()
                    .unwrap()
                    .clone(),
                );
                for field in ["goal", "prompt", "conversation", "document_path", "name"] {
                    properties.as_object_mut().unwrap().remove(field);
                }
                let mut doc = frontmatter(properties);
                doc.push_str(&Self::header(&job.name));
                doc.push_str(&format!("\n## {}\n\n<!-- taskix:goal:start -->\n{}\n<!-- taskix:goal:end -->\n\n## {}\n", "Goal", goal, "Tasks"));
                doc.push_str(&job_dependency_graph(self, &index, &job.id)?);
                doc.push_str(&format!(
                    "\n### Task board\n\n```base\n{}\n```\n",
                    self.native_base(project, "Task", &json!(TaskStatus::ALL), Some(&job.id))?
                ));
                doc.push_str(&format!(
                    "\n## {}\n\n<!-- taskix:notes:start -->\n{notes}\n<!-- taskix:notes:end -->\n",
                    "Notes"
                ));
                doc.push_str(&prompt_markdown(&job.prompt));
                doc.push_str(&conversation_markdown(job));
                files.insert(job.document_path.clone(), doc);
                paths.insert(key, job.document_path.clone());
            }
        }
        for task in &state.tasks {
            if !includes(&format!("task:{}", task.id)) {
                continue;
            }
            let plan = task
                .current_plan
                .as_deref()
                .and_then(|id| index.plans.get(id).copied());
            let path = index.task_path(task)?;
            let key = format!("task:{}", task.id);
            let candidates = [
                previous.get(&key),
                plan.and_then(|p| previous.get(&format!("plan:{}", p.id))),
                Some(&path),
            ];
            let mut source = self.safe_path(&path)?;
            for candidate in candidates.into_iter().flatten() {
                let candidate = self.safe_path(candidate)?;
                if candidate.exists() {
                    source = candidate;
                    break;
                }
            }
            let existing = if source.exists() {
                std::fs::read_to_string(&source)?
            } else {
                ensure!(
                    plan.is_none_or(|p| p.pending_body.is_some()),
                    "missing Plan {path}"
                );
                String::new()
            };
            let doc = self.task_document(&index, task, plan, &existing)?;
            files.insert(path.clone(), doc);
            paths.insert(key, path.clone());
            if let Some(plan) = plan {
                paths.insert(format!("plan:{}", plan.id), path);
            }
        }
        // Bases query vault notes dynamically. Preserve registered view settings
        // during incremental publication, even when Obsidian removed comments.
        let mut project_filters = Vec::new();
        for project in &state.projects {
            let board = self.base_link(&format!("{}/Board.md", project.document_directory()));
            for path in [board.as_str(), board.trim_end_matches(".md")] {
                for field in ["note.projects", "projects"] {
                    project_filters.push((
                        format!("{field}.contains(link({}))", json!(path)),
                        format!("(project_id == {})", json!(project.id)),
                    ));
                }
            }
        }
        let preserve_base = |key: &str, path: &str| -> Result<Option<Option<String>>> {
            let registered = previous.get(key).is_some_and(|old| old == path);
            let absolute = self.safe_path(path)?;
            if (selected.is_some() || key == "pending-review") && registered && absolute.is_file() {
                return Ok(Some(migrate_legacy_base(
                    &std::fs::read_to_string(absolute)?,
                    &project_filters,
                )?));
            }
            Ok(None)
        };
        if includes("dashboard") {
            if let Some(migrated) = preserve_base("dashboard", "Dashboard.base")? {
                if let Some(source) = migrated {
                    files.insert("Dashboard.base".into(), source);
                }
                paths.insert("dashboard".into(), "Dashboard.base".into());
            } else {
                let (dashboard_path, dashboard) = self.dashboard()?;
                files.insert(dashboard_path.clone(), dashboard);
                paths.insert("dashboard".into(), dashboard_path);
            }
        }

        if includes("dashboard") {
            // Preserve saved global filters and views during full synchronization too.
            let registered = previous
                .get("issues-dashboard")
                .is_some_and(|path| path == "Issue.base");
            if !registered || !self.safe_path("Issue.base")?.is_file() {
                files.insert("Issue.base".into(), self.global_issue_base()?);
            } else if let Some(source) = migrate_legacy_base(
                &std::fs::read_to_string(self.safe_path("Issue.base")?)?,
                &project_filters,
            )? {
                files.insert("Issue.base".into(), source);
            }
            paths.insert("issues-dashboard".into(), "Issue.base".into());
        }

        if includes("pending-review") || includes("dashboard") {
            match preserve_base("pending-review", "Recent Jobs.base")? {
                Some(Some(source)) => {
                    files.insert("Recent Jobs.base".into(), source);
                }
                Some(None) => {}
                None => {
                    files.insert("Recent Jobs.base".into(), self.recent_jobs_base()?);
                }
            }
            paths.insert("pending-review".into(), "Recent Jobs.base".into());
        }
        // Check all new destinations before publishing any file. Existing managed
        // paths can be regenerated; new paths must not clobber unrelated notes.
        for (relative, contents) in &files {
            let path = self.safe_path(relative)?;
            if path.exists() && !previous_paths.contains(relative.as_str()) {
                let existing = std::fs::read_to_string(&path)?;
                let owned = if relative == "Dashboard.base" {
                    existing.starts_with("# taskix-generated: dashboard\n")
                } else if relative == "Issue.base" {
                    existing.starts_with("# taskix-generated: global-issues\n")
                } else if relative == "Recent Jobs.base" {
                    existing.starts_with("# taskix-generated: pending-review\n")
                } else if relative.ends_with("/Issue.base") || relative.ends_with("/Milestone.base")
                {
                    existing.lines().next() == contents.lines().next()
                } else {
                    let (old, _) = split_properties(&existing)?;
                    let (new, _) = split_properties(contents)?;
                    old["taskix-generated"] == true && old["id"] == new["id"]
                };
                ensure!(
                    owned,
                    "conflict: unmanaged document exists at {}",
                    path.display()
                );
            }
        }
        // Read editable content before replacing any managed document.
        for (path, contents) in files {
            atomic_write(&self.safe_path(&path)?, &contents)?;
        }
        let current: BTreeSet<_> = paths.values().collect();
        for (key, old) in previous.iter().filter(|(_, old)| !current.contains(old)) {
            let path = self.safe_path(old)?;
            if path.exists() {
                if let Some(project) = key.strip_prefix("retired-intake:") {
                    let source = std::fs::read_to_string(&path)?;
                    // An initialization receipt alone does not own a user's replacement file.
                    let owned = split_properties(&source).is_ok_and(|(properties, _)| {
                        properties["project_id"] == project
                            && source
                                .contains(&format!("<!-- taskix:inbox:start project={project} -->"))
                    });
                    if !owned {
                        continue;
                    }
                }
                std::fs::remove_file(&path)?;
                // Remove only empty generated ancestors; leave user files intact.
                let mut parent = path.parent();
                while let Some(dir) = parent {
                    if dir == self.config.output_dir()
                        || dir == self.config.documents.root
                        || std::fs::remove_dir(dir).is_err()
                    {
                        break;
                    }
                    parent = dir.parent();
                }
            }
        }
        let mut metadata = crate::publication::PublicationMetadata::default();
        for milestone in &state.milestones {
            if paths.contains_key(&format!("milestone:{}", milestone.id)) {
                metadata.deliveries.insert(
                    milestone.id.clone(),
                    crate::store::hash_bytes(milestone.goal.as_bytes()),
                );
            }
        }
        for issue in &state.issues {
            if paths.contains_key(&format!("issue:{}", issue.id)) {
                metadata
                    .deliveries
                    .insert(issue.id.clone(), issue.content_hash.clone());
            }
        }
        for plan in &state.plans {
            if !paths.contains_key(&format!("plan:{}", plan.id)) {
                continue;
            }
            let bytes = std::fs::read(self.safe_path(&plan.path)?)
                .with_context(|| format!("missing Plan {}", plan.path))?;
            metadata.plans.push(crate::publication::PublishedPlan {
                id: plan.id.clone(),
                version: plan.version,
                hash: hash_bytes(&bytes),
            });
        }
        for job in &state.jobs {
            if !paths.contains_key(&format!("job:{}", job.id)) {
                continue;
            }
            metadata.goals.insert(job.id.clone(), job.goal.clone());
        }
        let removed = previous
            .keys()
            .filter(|key| !paths.contains_key(*key))
            .cloned()
            .collect();
        self.store
            .acknowledge_documents(pending, &paths, &removed, sequence, &metadata)
            .await?;
        for issue in &state.issues {
            if paths.contains_key(&format!("issue:{}", issue.id)) {
                let journal = self.issue_content_path(issue)?;
                if journal.exists() {
                    std::fs::remove_file(journal)?;
                }
            }
        }
        Ok(())
    }

    async fn cleanup_deleted_documents(&self) -> Result<()> {
        for deletion in self.store.pending_deletions().await? {
            for relative in deletion
                .files
                .iter()
                .chain(deletion.candidates.keys())
                .chain(&deletion.directories)
            {
                self.deletion_path(relative)?;
            }
            let mut files = deletion.files.clone();
            // A database destination may never have been published. Only reclaim
            // unregistered files when their generated identity proves ownership.
            for (relative, identities) in &deletion.candidates {
                if files.contains(relative) {
                    continue;
                }
                let path = self.deletion_path(relative)?;
                let body = match std::fs::read_to_string(&path) {
                    Ok(body) => body,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => {
                        return Err(error)
                            .with_context(|| format!("inspect document {}", path.display()));
                    }
                };
                if let Ok((properties, _)) = split_properties(&body)
                    && properties["taskix-generated"] == true
                    && properties["id"]
                        .as_str()
                        .is_some_and(|id| identities.contains(id))
                {
                    files.insert(relative.clone());
                }
            }
            for relative in &files {
                let path = self.deletion_path(relative)?;
                match std::fs::remove_file(&path) {
                    Ok(()) => (),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                    Err(error) => {
                        return Err(error)
                            .with_context(|| format!("delete document {}", path.display()));
                    }
                }
            }
            for relative in &deletion.directories {
                ensure!(
                    relative.split('/').count() >= 2,
                    "invalid project cleanup directory"
                );
                let path = self.deletion_path(relative)?;
                match std::fs::remove_dir_all(&path) {
                    Ok(()) => (),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                    Err(error) => {
                        return Err(error).with_context(|| {
                            format!("delete project documents {}", path.display())
                        });
                    }
                }
            }
            self.store.finish_deletion(&deletion.id).await?;
        }
        Ok(())
    }

    fn deletion_path(&self, relative: &str) -> Result<PathBuf> {
        let path = self.safe_path(relative)?;
        let root = &self.config.documents.root;
        for component in path.ancestors().take_while(|p| *p != root) {
            match std::fs::symlink_metadata(component) {
                Ok(metadata) => ensure!(
                    !metadata.file_type().is_symlink(),
                    "conflict: cleanup path contains a symlink: {}",
                    component.display()
                ),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                Err(error) => return Err(error.into()),
            }
        }
        Ok(path)
    }

    fn notice() -> &'static str {
        "> GENERATED — Use taskix for managed fields; Obsidian status edits require Taskix Sync."
    }

    fn recent_jobs_base(&self) -> Result<String> {
        let folder = self.config.documents.directory.join("Projects");
        let folder = folder.to_string_lossy().replace('\\', "/");
        let base = json!({
            "filters":{"and":[
                format!("file.inFolder({})", json!(folder.trim_start_matches("./"))),
                "file.ext == \"md\"", "note[\"taskix-generated\"] == true",
                "file.hasTag(\"agent/job\")", "archived != true"
            ]},
            "formulas":{"name":NAME_FORMULA, "review_time":REVIEW_TIME_FORMULA, "updated":"date(note.updated_at).format(\"YYYY-MM-DD HH:mm:ss\")"},
            "properties":{
                "formula.name":{"displayName":"Job"},
                "formula.updated":{"displayName":"Updated"},
                "note.project":{"displayName":"Project"},
                "formula.review_time":{"displayName":"Pending review since"}
            },
            "views": recent_jobs_views()
        });
        Ok(format!(
            "# taskix-generated: pending-review\n{}",
            serde_yaml::to_string(&base)?
        ))
    }

    fn dashboard(&self) -> Result<(String, String)> {
        let folder = self.config.documents.directory.join("Projects");
        let folder = folder.to_string_lossy().replace('\\', "/");
        let folder = folder.trim_start_matches("./");
        let base = json!({
            "filters": {"and": [
                format!("file.inFolder({})", json!(folder)),
                "file.ext == \"md\"", "note[\"taskix-generated\"] == true"
            ]},
            "formulas": {
                "name": NAME_FORMULA,
                "status": "note.status", "updated": "date(note.updated_at)",
                "review_time": REVIEW_TIME_FORMULA
            },
            "properties": {
                "formula.name": {"displayName":"Name"},
                "formula.status": {"displayName":"Status"},
                "formula.updated": {"displayName":"Updated"},
                "formula.review_time": {"displayName":"Pending review since"}
            },
            "views": [{
                "type":"table", "name":"Projects",
                "filters":{"and":["file.name == \"Board\"", "file.hasTag(\"agent/project\")", "note.status == \"ACTIVE\""]},
                "order":["formula.name", "formula.status", "formula.updated"],
                "sort":[{"column":"formula.updated","direction":"DESC"}, {"column":"formula.name","direction":"ASC"}]
            }, pending_review_view()]
        });
        Ok((
            "Dashboard.base".into(),
            format!(
                "# taskix-generated: dashboard\n{}",
                serde_yaml::to_string(&base)?
            ),
        ))
    }

    fn job_properties(
        &self,
        job: &crate::Job,
        project: &crate::Project,
        issue: Option<&crate::Issue>,
        parent: Option<&crate::Job>,
    ) -> Result<Value> {
        let mut properties = serde_json::to_value(job)?;
        for field in [
            "created_at",
            "updated_at",
            "started_at",
            "pending_review_at",
            "followup_at",
            "completed_at",
            "cancelled_at",
            "archived_at",
        ] {
            properties[field] = optional_local_timestamp(properties[field].as_i64())?;
        }
        properties["tags"] = if job.archived_at.is_some() {
            json!(["agent/archived/job"])
        } else {
            json!(["agent/job"])
        };
        properties["prs"] = json!(job_pull_requests(job));
        properties["title"] = json!(job.name);
        properties["project"] = json!(self.config.project_link(project));
        properties["issue"] = issue.map_or(Value::Null, |issue| {
            json!(self.link(&issue.document_path, &issue.name))
        });
        if job.parent_job_id.is_some() {
            properties["parent_job"] = parent.map_or(Value::Null, |job| {
                json!(self.link(&job.document_path, &job.name))
            });
        }
        properties["archived"] = json!(job.archived_at.is_some() || project.archived_at.is_some());
        Ok(properties)
    }

    fn native_board(
        &self,
        project: &crate::Project,
        sequence: i64,
        updated_at: i64,
    ) -> Result<String> {
        let title = format!("{} — Board", project.name);
        let root = crate::stored_paths::abbreviate_home(&project.root)?;
        let mut doc = frontmatter(
            json!({"id":project.id,"name":project.name,"created_at":timestamp(project.created_at),"updated_at":timestamp(updated_at),"title":title,"revision":project.revision,"root":root,"remote":project.remote,"archived_at":optional_timestamp(project.archived_at),"status":if project.archived_at.is_some() {"ARCHIVED"} else {"ACTIVE"},"sync_status":"synced","sync_sequence":sequence,"tags":["agent/project","agent/board"]}),
        );
        doc.push_str(&Self::header(&title));
        doc.push_str(&format!(
            "\n## Milestones\n\n![[{}]]\n\n## Issues\n\n![[{}#Issue board]]\n",
            self.base_link(&format!("{}/Milestone.base", project.document_directory())),
            self.base_link(&format!("{}/Issue.base", project.document_directory()))
        ));
        for (kind, statuses) in [
            ("Job", json!(crate::JobStatus::ALL)),
            ("Task", json!(TaskStatus::ALL)),
        ] {
            doc.push_str(&format!(
                "\n## {kind} board\n\n```base\n{}\n```\n",
                self.native_base(project, kind, &statuses, None)?
            ));
        }
        Ok(doc)
    }

    fn native_base(
        &self,
        project: &crate::Project,
        kind: &str,
        statuses: &Value,
        job_id: Option<&str>,
    ) -> Result<String> {
        let folder = self.config.vault_relative_path(Path::new(&format!(
            "{}/{kind}s",
            project.document_directory()
        )));
        let folder = folder.to_string_lossy().replace('\\', "/");
        let folder = folder.trim_start_matches("./");
        let mut filters = vec![
            format!("file.folder == {}", json!(folder)),
            format!("file.hasTag(\"agent/{}\")", kind.to_lowercase()),
            format!("project_id == {}", json!(project.id)),
        ];
        // Job notes retain their own task history after archival.
        filters.push(job_id.map_or_else(
            || "archived != true".into(),
            |id| format!("job_id == {}", json!(id)),
        ));
        let base = json!({
            "filters": {"and": filters},
            "formulas": {"name": NAME_FORMULA},
            "views": [{
                "type": "kanban", "name": format!("{kind} board"),
                "groupBy": {"property": "note.status", "direction": "ASC"},
                "order": ["formula.name", "status"], "sort": completion_sort(),
                "groupOrder": statuses,
                "hideEmptyColumns": false, "columnWidth": 300
            }]
        });
        Ok(serde_yaml::to_string(&base)?.trim_end().to_owned())
    }

    fn task_document(
        &self,
        index: &ProjectionIndex<'_>,
        task: &Task,
        plan: Option<&Plan>,
        existing: &str,
    ) -> Result<String> {
        let (mut authored, existing_body) = split_properties(existing)?;
        let default_body = format!("# {}\n\n{}\n", escape(&task.name), escape(&task.title));
        let body = if let Some(pending) = plan.and_then(|p| p.pending_body.as_ref()) {
            let (properties, body) = split_properties(pending)?;
            authored
                .as_object_mut()
                .unwrap()
                .extend(properties.as_object().unwrap().clone());
            body
        } else if existing.is_empty() {
            &default_body
        } else {
            existing_body
        };
        let project = index.project(&task.project_id)?;
        let job = index.job(&task.job_id)?;
        let job_filename = Path::new(&job.document_path)
            .file_stem()
            .and_then(|name| name.to_str())
            .context("Job document path has no valid filename")?;
        let mut generated = task_state_properties(task)?;
        generated.as_object_mut().unwrap().extend(json!({
            "id":task.id,"task_id":task.id,"plan_id":task.current_plan,"job_id":task.job_id,"project_id":task.project_id,
            "project":self.config.project_link(project),
            "sequence":task.sequence,
            "agent":task.last_executor.as_deref().and_then(crate::model::agent_name),"session_id":task.last_session,
            "archived":job.archived_at.is_some() || project.archived_at.is_some(),
            "job":format!("[[{job_filename}]]")
        }).as_object().unwrap().clone());
        authored.as_object_mut().unwrap().remove("version");
        if authored["title"].is_null() || authored["title"] == authored["name"] {
            authored["title"] = json!(task.name);
        }
        authored["name"] = json!(task.name);
        for (key, value) in generated.as_object().unwrap() {
            authored[key] = value.clone();
        }
        let mut tags = match authored["tags"].clone() {
            Value::Array(tags) => tags,
            Value::String(tag) => vec![json!(tag)],
            _ => Vec::new(),
        };
        tags.retain(|tag| tag != "agent/plan" && tag != "archived");
        if authored["archived"] == true {
            tags.push(json!("archived"));
        }
        for tag in ["agent/task", "task"] {
            if !tags.contains(&json!(tag)) {
                tags.push(json!(tag));
            }
        }
        authored["tags"] = json!(tags);
        let mut doc = frontmatter(authored);
        doc.push_str(body);
        Ok(doc)
    }

    fn header(title: &str) -> String {
        format!("# {}\n\n{}\n", escape(title), Self::notice())
    }

    pub(crate) fn link(&self, to: &str, label: &str) -> String {
        document_link(&self.config, to, label)
    }
}

pub(crate) fn document_link(config: &Config, to: &str, label: &str) -> String {
    let escaped_label = escape(label);
    let needs_plain_label = escaped_label != label;
    let label = escaped_label;
    let to = config
        .vault_relative_path(Path::new(to))
        .to_string_lossy()
        .replace('\\', "/");
    let to = to.trim_start_matches("./").trim_end_matches(".md");
    if needs_plain_label {
        // Obsidian aliases do not decode HTML entities. Keep labels
        // with reserved characters outside a stable wiki link.
        let label = label
            .replace('\\', "&#92;")
            .replace('*', "&#42;")
            .replace('_', "&#95;")
            .replace('`', "&#96;")
            .replace('~', "&#126;");
        format!("[[{to}|Open]] {label}")
    } else {
        format!("[[{to}|{label}]]")
    }
}

fn local_timestamp(value: i64) -> Result<Value> {
    let instant = time::OffsetDateTime::from_unix_timestamp(value)?;
    let offset = time::UtcOffset::local_offset_at(instant)
        .context("cannot resolve the computer's local time zone")?;
    Ok(json!(
        instant
            .to_offset(offset)
            .format(&time::format_description::well_known::Rfc3339)?
    ))
}

fn optional_local_timestamp(value: Option<i64>) -> Result<Value> {
    Ok(value
        .map(local_timestamp)
        .transpose()?
        .unwrap_or(Value::Null))
}

fn timestamp(value: i64) -> Value {
    time::OffsetDateTime::from_unix_timestamp(value)
        .ok()
        .and_then(|t| {
            t.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .map_or(Value::Null, Value::String)
}

// Project activity must not change merely because projections were synchronized.
fn optional_timestamp(value: Option<i64>) -> Value {
    value.map_or(Value::Null, timestamp)
}

fn task_state_properties(task: &Task) -> Result<Value> {
    Ok(json!({
        "status":task.status,"revision":task.revision,"phase":task.phase,
        "dependencies":task.dependencies,
        "created_at":local_timestamp(task.created_at)?,"updated_at":local_timestamp(task.updated_at)?,
        "started_at":optional_local_timestamp(task.started_at)?,"completed_at":optional_local_timestamp(task.completed_at)?
    }))
}

// Derive links from captured replies so all hosts and projection retries share
// the same behavior without introducing a second source of Job state.
fn job_pull_requests(job: &crate::Job) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut links = Vec::new();
    for message in job.conversation.iter().filter(|m| m.role == "assistant") {
        for token in message.text.split(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '<' | '>' | '(' | ')' | '[' | ']' | '"' | '\'' | '`' | '。' | '，'
                )
        }) {
            let Ok(mut url) = url::Url::parse(token.trim_end_matches(['.', ',', ';', '!', ':']))
            else {
                continue;
            };
            if !matches!(url.scheme(), "http" | "https")
                || url.host_str().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
            {
                continue;
            }
            let segments: Vec<_> = url.path().split('/').skip(1).collect();
            let marker = if segments.len() >= 4 && matches!(segments[2], "pull" | "pulls") {
                2
            } else if let Some(index) = segments
                .windows(2)
                .position(|pair| pair == ["-", "merge_requests"])
                .filter(|index| *index >= 2)
            {
                index + 1
            } else {
                continue;
            };
            let Some(number) = segments.get(marker + 1) else {
                continue;
            };
            if number.is_empty()
                || !number.bytes().all(|c| c.is_ascii_digit())
                || number.bytes().all(|c| c == b'0')
                || segments[..marker].iter().any(|s| s.is_empty())
            {
                continue;
            }
            let path = format!("/{}", segments[..=marker + 1].join("/"));
            url.set_path(&path);
            url.set_query(None);
            url.set_fragment(None);
            let link = url.to_string();
            if seen.insert(link.clone()) {
                links.push(link);
            }
        }
    }
    links
}

fn frontmatter(mut properties: Value) -> String {
    #[cfg(test)]
    tests::FRONTMATTER_CALLS.with(|calls| calls.set(calls.get() + 1));
    if properties["id"].as_str().is_some_and(|id| {
        ["issue_", "job_", "task_", "milestone_"]
            .iter()
            .any(|prefix| id.starts_with(prefix))
    }) {
        properties.as_object_mut().unwrap().remove("projects");
    }
    normalize_timestamp_properties(&mut properties);
    properties["taskix-generated"] = json!(true);
    let mut result = String::from("---\n");
    for (key, value) in properties.as_object().unwrap() {
        let key = if key
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
            && matches!(serde_yaml::from_str::<Value>(key), Ok(Value::String(_)))
        {
            key.clone()
        } else {
            serde_json::to_string(key).expect("property keys are serializable strings")
        };
        result.push_str(&format!("{key}: {value}\n"));
    }
    result.push_str("---\n\n");
    result
}

fn normalize_timestamp_properties(properties: &mut Value) -> bool {
    let object = properties.as_object_mut().unwrap();
    let mut changed = false;
    for (old, canonical) in [
        ("dateCreated", "created_at"),
        ("created", "created_at"),
        ("dateModified", "updated_at"),
        ("updated", "updated_at"),
        ("completedDate", "completed_at"),
    ] {
        if let Some(value) = object.remove(old) {
            object.entry(canonical).or_insert(value);
            changed = true;
        }
    }
    changed
}

pub(crate) fn split_properties(body: &str) -> Result<(Value, &str)> {
    let remainder = body
        .strip_prefix("---\r\n")
        .or_else(|| body.strip_prefix("---\n"));
    let frontmatter = remainder.and_then(|remainder| {
        let mut offset = 0;
        for line in remainder.split_inclusive('\n') {
            if line.trim_end_matches(['\r', '\n']) == "---" {
                return Some((&remainder[..offset], &remainder[offset + line.len()..]));
            }
            offset += line.len();
        }
        None
    });
    if let Some((properties, content)) = frontmatter {
        let properties: Value =
            serde_yaml::from_str(properties).context("invalid Plan frontmatter")?;
        ensure!(
            properties.is_object() || properties.is_null(),
            "Plan frontmatter must be a mapping"
        );
        Ok((
            if properties.is_null() {
                json!({})
            } else {
                properties
            },
            content
                .strip_prefix("\r\n")
                .or_else(|| content.strip_prefix('\n'))
                .unwrap_or(content),
        ))
    } else {
        Ok((json!({}), body))
    }
}

fn job_dependency_graph(
    service: &Service,
    index: &ProjectionIndex<'_>,
    job_id: &str,
) -> Result<String> {
    let tasks = index
        .tasks_by_job
        .get(job_id)
        .map_or(&[][..], Vec::as_slice);
    if tasks.is_empty() {
        return Ok(String::new());
    }
    let mut nodes = BTreeSet::new();
    for task in tasks {
        nodes.insert(task.id.as_str());
        nodes.extend(task.dependencies.iter().map(String::as_str));
    }
    let mut diagram = String::from(
        "\nArrows point from prerequisites to dependent tasks.\n\n```mermaid\nflowchart TD\n",
    );
    for id in nodes {
        let task = index.task(id)?;
        let label = if task.job_id == job_id {
            task.name.clone()
        } else {
            let job = index.job(&task.job_id)?;
            format!("{} (Job: {})", task.name, job.name)
        };
        let label = format!("{} · {}", mermaid_label(&label), task.status);
        let path = index.task_path(task)?;
        // Obsidian strips custom URI schemes from Mermaid SVG links.
        // HTML internal links keep the file target separate from the status label.
        let file = service
            .config
            .vault_relative_path(Path::new(&path))
            .to_string_lossy()
            .replace('\\', "/");
        let target = escape(file.trim_start_matches("./"))
            .replace('\'', "&#39;")
            .replace('"', "&quot;");
        diagram.push_str(&format!(
            "    {id}[\"<a class='internal-link' data-href='{target}' href='{target}' style='color:#1f2937'>{label}</a>\"]:::status_{}\n",
            task.status,
        ));
    }
    for task in tasks {
        let mut indirect = BTreeSet::new();
        if task.dependencies.len() > 1 {
            let mut pending: Vec<_> = task.dependencies.iter().map(String::as_str).collect();
            let mut visited = BTreeSet::new();
            while let Some(id) = pending.pop() {
                if !visited.insert(id) {
                    continue;
                }
                let ancestor = index.task(id)?;
                // Other Jobs' incoming edges are not drawn. Only reduce paths
                // that remain visible in this diagram.
                if ancestor.job_id == job_id {
                    for prerequisite in &ancestor.dependencies {
                        indirect.insert(prerequisite.as_str());
                        pending.push(prerequisite.as_str());
                    }
                }
            }
        }
        for prerequisite in &task.dependencies {
            if !indirect.contains(prerequisite.as_str()) {
                diagram.push_str(&format!("    {prerequisite} --> {}\n", task.id));
            }
        }
    }
    for status in TaskStatus::ALL {
        let color = task_status_color(status);
        diagram.push_str(&format!(
            "    classDef status_{status} fill:{color},stroke:{color},color:#1f2937\n"
        ));
    }
    diagram.push_str("```\n");
    Ok(diagram)
}

fn task_status_color(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Todo => "#cbd5e1",
        TaskStatus::InProgress => "#bfdbfe",
        TaskStatus::Blocked => "#fed7aa",
        TaskStatus::WaitingUser => "#ddd6fe",
        TaskStatus::Done => "#bbf7d0",
        TaskStatus::Failed => "#fecaca",
        TaskStatus::Cancelled => "#e2d7e7",
    }
}

fn mermaid_label(text: &str) -> String {
    let mut label = String::new();
    for character in text.chars() {
        match character {
            '"' | '&' | '<' | '>' | '#' | '`' | '[' | ']' | '\\' => {
                label.push_str(&format!("#{};", u32::from(character)));
            }
            c if c.is_control() => label.push(' '),
            c => label.push(c),
        }
    }
    label
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('|', "&#124;")
        .replace('[', "&#91;")
        .replace(']', "&#93;")
        .replace(['\r', '\n'], " ")
}
fn prompt_markdown(prompt: &str) -> String {
    let prompt = crate::conversation::user_text(prompt);
    if prompt.is_empty() {
        return String::new();
    }
    let mut body = String::from("\n## Prompt\n\n");
    // An indented text block preserves Markdown source and cannot close a fence
    // or introduce editable section markers from the user's original request.
    for line in prompt.split('\n') {
        if !line.is_empty() {
            body.push_str("    ");
            body.push_str(line);
        }
        body.push('\n');
    }
    body.push('\n');
    body
}

fn section(body: &str, name: &str) -> Result<Option<String>> {
    if body.is_empty() {
        return Ok(None);
    }
    let start = format!("<!-- taskix:{name}:start -->");
    let end = format!("<!-- taskix:{name}:end -->");
    // Only standalone markers delimit editable sections. Quoted or indented
    // user text (including the original prompt) must not alter the document.
    let positions = |marker: &str| {
        let mut offset = 0;
        body.split_inclusive('\n')
            .filter_map(|line| {
                let position = offset;
                offset += line.len();
                (line.trim_end_matches(['\r', '\n']) == marker).then_some(position)
            })
            .collect::<Vec<_>>()
    };
    let starts = positions(&start);
    let ends = positions(&end);
    ensure!(
        starts.len() == 1 && ends.len() == 1,
        "editable {name} markers missing or duplicated; restore markers before sync"
    );
    let content_start = starts[0] + start.len();
    ensure!(content_start <= ends[0], "reversed section markers");
    Ok(Some(
        body[content_start..ends[0]]
            .trim_matches(['\r', '\n'])
            .to_owned(),
    ))
}

pub(crate) fn atomic_write(path: &Path, body: &str) -> Result<()> {
    // Unchanged Base documents should keep their live Obsidian views mounted.
    if std::fs::read(path).is_ok_and(|existing| existing == body.as_bytes()) {
        return Ok(());
    }
    let parent = path.parent().context("document has no parent")?;
    std::fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(body.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

// Only registered generated Bases reach this migration. Native views and
// unrelated user settings keep their original bytes on subsequent syncs.
fn migrate_project_columns(value: &mut Value) -> bool {
    let mut changed = false;
    if let Some(object) = value.as_object_mut() {
        if let Some(properties) = object.get_mut("properties").and_then(Value::as_object_mut) {
            for (old, new) in [
                ("projects", "project"),
                ("note.projects", "note.project"),
                ("project_id", "project"),
                ("note.project_id", "note.project"),
            ] {
                if let Some(value) = properties.remove(old) {
                    properties.entry(new).or_insert(value);
                    changed = true;
                }
            }
        }
        for (key, value) in object {
            if key == "order" {
                if let Some(columns) = value.as_array_mut() {
                    for column in columns {
                        if matches!(
                            column.as_str(),
                            Some("projects" | "note.projects" | "project_id" | "note.project_id")
                        ) {
                            *column = json!(
                                column
                                    .as_str()
                                    .unwrap()
                                    .replace("projects", "project")
                                    .replace("project_id", "project")
                            );
                            changed = true;
                        }
                    }
                }
            } else if (key == "property" || key == "column")
                && matches!(
                    value.as_str(),
                    Some("projects" | "note.projects" | "project_id" | "note.project_id")
                )
            {
                *value = json!(
                    value
                        .as_str()
                        .unwrap()
                        .replace("projects", "project")
                        .replace("project_id", "project")
                );
                changed = true;
            } else {
                changed |= migrate_project_columns(value);
            }
        }
    } else if let Some(items) = value.as_array_mut() {
        for item in items {
            changed |= migrate_project_columns(item);
        }
    }
    changed
}

fn migrate_project_filters(value: &mut Value, replacements: &[(String, String)]) -> bool {
    let mut changed = false;
    match value {
        Value::String(text) => {
            for (old, new) in replacements {
                if text.contains(old) {
                    *text = text.replace(old, new);
                    changed = true;
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                changed |= migrate_project_filters(item, replacements);
            }
        }
        Value::Object(object) => {
            for item in object.values_mut() {
                changed |= migrate_project_filters(item, replacements);
            }
        }
        _ => {}
    }
    changed
}

fn migrate_legacy_base(
    source: &str,
    project_filters: &[(String, String)],
) -> Result<Option<String>> {
    let mut base: Value = serde_yaml::from_str(source)?;
    let mut changed = migrate_project_columns(&mut base);
    changed |= migrate_project_filters(&mut base, project_filters);
    let Some(views) = base.get_mut("views").and_then(Value::as_array_mut) else {
        return Ok(None);
    };
    let recent = views.iter().any(|view| view["type"] == "taskixRecentJobs");
    for view in views {
        if recent && let Some(object) = view.as_object_mut() {
            object.remove("limit");
        }
        if !["tasknotesKanban", "taskixRecentJobs"]
            .iter()
            .any(|kind| view["type"] == *kind)
        {
            continue;
        }
        changed = true;
        let order = view["columnOrder"]["status"]
            .as_array()
            .cloned()
            .or_else(|| view["pinnedColumns"].as_array().cloned());
        let object = view.as_object_mut().context("invalid legacy Base view")?;
        object.insert("type".into(), json!("kanban"));
        object.remove("columnOrder");
        object.remove("pinnedColumns");
        if !object.contains_key("groupOrder")
            && let Some(order) = order
        {
            object.insert("groupOrder".into(), json!(order));
        }
        object.insert("hideEmptyColumns".into(), json!(false));
        if let Some(order) = object.get_mut("order").and_then(Value::as_array_mut)
            && order.first().is_some_and(|value| value == "status")
        {
            order[0] = json!("formula.name");
        }
    }
    if !changed {
        return Ok(None);
    }
    let formulas = base
        .as_object_mut()
        .context("invalid Base document")?
        .entry("formulas")
        .or_insert(json!({}))
        .as_object_mut()
        .context("invalid Base formulas")?;
    if formulas
        .get("name")
        .is_none_or(|name| name == "link(file.path, note.name)")
    {
        formulas.insert("name".into(), json!(NAME_FORMULA));
    }
    Ok(Some(serde_yaml::to_string(&base)?))
}

const NAME_FORMULA: &str = "link(file.path, if(note.name, note.name, note.title))";

const REVIEW_TIME_FORMULA: &str = "if(note.pending_review_at, date(note.pending_review_at).format(\"YYYY-MM-DD HH:mm:ss\"), \"\")";

fn completion_sort() -> Value {
    json!([
        {"column":"completed_at","direction":"DESC"},
        {"column":"updated_at","direction":"DESC"},
        {"column":"file.name","direction":"ASC"}
    ])
}

fn recent_jobs_views() -> Vec<Value> {
    let statuses = ["ACTIVE", "PENDING_REVIEW", "COMPLETED", "CANCELLED"];
    let sort = completion_sort();
    let mut views = vec![json!({
        "type":"kanban", "name":"Recent jobs",
        "groupBy":{"property":"note.status","direction":"ASC"},
        "order":["formula.name", "project", "formula.updated", "formula.review_time"],
        "sort":sort,
        "groupOrder":statuses,
        "hideEmptyColumns":false, "columnWidth":300
    })];
    // Per-status tables remain available alongside the unlimited native board.
    views.extend(statuses.map(|status| {
        json!({
            "type":"table", "name":status,
            "filters":format!("note.status == {status:?}"),
            "order":["formula.name", "project", "status", "formula.updated", "formula.review_time"],
            "sort":sort
        })
    }));
    views
}

fn pending_review_view() -> Value {
    json!({
        "type":"kanban", "name":"Pending review",
        "filters":{"and":["file.hasTag(\"agent/job\")", "note.status == \"PENDING_REVIEW\"", "archived != true"]},
        "groupBy":{"property":"note.status","direction":"ASC"},
        "order":["formula.name", "project", "formula.review_time"],
        "sort":completion_sort(),
        "groupOrder":["PENDING_REVIEW"],
        "hideEmptyColumns":false, "columnWidth":300
    })
}

fn conversation_markdown(job: &crate::Job) -> String {
    let mut turns: Vec<(String, Option<i64>, Vec<&crate::JobMessage>)> = Vec::new();
    for message in &job.conversation {
        if message.role == "user" {
            let text = crate::conversation::user_text(&message.text);
            if !text.trim().is_empty() {
                turns.push((text.into(), message.completed_at_ms, Vec::new()));
            }
        } else if message.role == "assistant" && !message.text.trim().is_empty() {
            if turns.is_empty() {
                turns.push((
                    crate::conversation::user_text(&job.prompt).into(),
                    None,
                    Vec::new(),
                ));
            }
            turns.last_mut().unwrap().2.push(message);
        }
    }
    if turns.is_empty() {
        return String::new();
    }
    let mut body = String::from("\n## Conversation\n");
    for (index, (prompt, input_time, output)) in turns.iter().enumerate() {
        body.push_str(&format!("\n### Turn {}\n", index + 1));
        if !prompt.trim().is_empty() {
            body.push_str("\n#### User input\n\n");
            append_completion_time(&mut body, *input_time);
            for line in prompt.split('\n') {
                if !line.is_empty() {
                    body.push_str("    ");
                    body.push_str(line);
                }
                body.push('\n');
            }
        }
        if !output.is_empty() {
            body.push_str("\n#### Agent output\n\n");
            let output_time = output.last().and_then(|message| message.completed_at_ms);
            append_completion_time(&mut body, output_time);
            if let (Some(start), Some(end)) = (input_time, output_time)
                && end >= *start
            {
                let elapsed = end - start;
                body.push_str(&format!(
                    "Elapsed: {}.{:03} s\n\n",
                    elapsed / 1000,
                    elapsed % 1000
                ));
            }
            let text = output
                .iter()
                .map(|message| message.text.trim_end_matches(['\r', '\n']))
                .collect::<Vec<_>>()
                .join("\n\n");
            for line in text.split('\n') {
                body.push('>');
                if !line.is_empty() {
                    body.push(' ');
                    body.push_str(line);
                }
                body.push('\n');
            }
        }
    }
    body
}

fn append_completion_time(body: &mut String, millis: Option<i64>) {
    let Some(millis) = millis else {
        return;
    };
    let Ok(instant) =
        time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(millis) * 1_000_000)
    else {
        return;
    };
    let offset = time::UtcOffset::local_offset_at(instant).unwrap_or(time::UtcOffset::UTC);
    if let Ok(value) = instant
        .to_offset(offset)
        .format(&time::format_description::well_known::Rfc3339)
    {
        body.push_str(&format!("Completed at: {value}\n\n"));
    }
}
