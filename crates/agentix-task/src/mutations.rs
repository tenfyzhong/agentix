use crate::naming::{next_sequence, numbered_name, unique_name};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    DEFAULT_LEASE_SECONDS, Job, JobStatus, Lease, Plan, Project, Snapshot, Task, TaskPhase,
    TaskStatus, WriteOptions, new_id,
};

pub(crate) fn required<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .with_context(|| format!("invalid: {key} must not be blank"))
}

pub(crate) fn task_dependency_ids(request: &Value) -> Result<Vec<&str>> {
    request.get("dependencies").map_or_else(
        || Ok(Vec::new()),
        |value| {
            Vec::<&str>::deserialize(value)
                .context("invalid: dependencies must be an array of Task IDs")
        },
    )
}

pub(crate) fn check_revision(revision: i64, options: &WriteOptions) -> Result<()> {
    ensure!(
        options.expected_revision.is_none_or(|r| r == revision),
        "conflict: revision changed (current {revision})"
    );
    Ok(())
}

pub(crate) fn validate_request(request: &Value) -> Result<()> {
    ensure!(
        request.get("inbox_ids").is_none() && request.get("inbox").is_none(),
        "invalid: unsupported association field"
    );
    ensure!(
        !required(request, "command")?.starts_with("inbox."),
        "invalid: unsupported command"
    );
    Ok(())
}

pub(crate) fn apply(
    state: &mut Snapshot,
    request: &Value,
    options: &WriteOptions,
    now: i64,
) -> Result<Value> {
    validate_request(request)?;
    let command = required(request, "command")?;
    ensure!(
        request.get("completion_policy").is_none()
            || matches!(command, "task.done" | "task.cancel" | "job.submit"),
        "invalid: completion_policy requires task.done, task.cancel or job.submit"
    );
    let result = match command {
        _ if command.starts_with("issue.") => crate::issue::apply(state, request, options, now),
        _ if command.starts_with("milestone.") => {
            crate::issue::milestone(state, request, options, now)
        }
        "project.register" => register_project(state, request, now),
        "project.move" => move_project(state, request, options),
        "project.merge" => crate::project_merge::apply(state, request, options),
        "project.rename" | "project.relocate" => {
            crate::project_rename::rename(state, request, options)
        }
        "project.delete" | "job.delete" => crate::deletion::apply(state, request, options),
        "project.archive" | "project.unarchive" => archive_project(state, request, options, now),
        "session.record" => crate::conversation::record(state, request, options, now),
        "session.stage" => Ok(if request["recorded_job"].is_string() {
            json!({"job_id":request["recorded_job"],"recorded":0,"unchanged":true})
        } else {
            json!({"staged":true,"recorded":0})
        }),
        "conversation.attach" => {
            let job = &state.jobs[state.job_index(required(request, "job")?)?];
            check_revision(job.revision, options)?;
            ensure!(
                job.status == JobStatus::Active && job.archived_at.is_none(),
                "conflict: conversation attachment requires an ACTIVE Job"
            );
            Ok(json!(job))
        }
        "job.create" => create_job(state, request, options, now),
        "job.update" | "job.cancel" | "job.archive" | "job.unarchive" | "job.submit"
        | "job.approve" | "job.reject" | "job.followup" => update_job(state, request, options, now),
        "task.add" => add_task(state, request, options, now),
        "session.pre-compact" => Ok(json!({"session_ref":required(request, "session")?})),
        "session.start" | "session.end" | "session.interrupt" | "session.heartbeat" => {
            session(state, request, now)
        }
        _ if command.starts_with("task.") || command == "plan.register" => {
            update_task(state, request, options, now)
        }
        _ => bail!("invalid: unknown command {command}"),
    }?;
    if matches!(command, "job.create" | "job.update" | "job.followup") {
        let id = required(&result, "id")?;
        crate::issue::associate(state, id, request, now)?;
        return Ok(serde_json::to_value(&state.jobs[state.job_index(id)?])?);
    }
    Ok(result)
}

pub(crate) fn create_job(
    state: &mut Snapshot,
    request: &Value,
    options: &WriteOptions,
    now: i64,
) -> Result<Value> {
    let project_index = state.project_index(required(request, "project")?)?;
    let project = &state.projects[project_index];
    let parent_job_id = request["parent_job"]
        .as_str()
        .map(|id| -> Result<_> {
            let parent = &state.jobs[state.job_index(id)?];
            ensure!(
                parent.project_id == project.id,
                "invalid: parent Job belongs to another Project"
            );
            Ok(parent.id.clone())
        })
        .transpose()?;
    let id = new_id("job");
    let title = required(request, "title")?;
    let name = entity_name(
        state,
        &project.id,
        "job",
        None,
        request["name"].as_str().unwrap_or(title),
    );
    let sequence = next_sequence(
        now,
        state
            .jobs
            .iter()
            .filter(|j| j.project_id == project.id)
            .map(|j| (j.created_at, j.sequence))
            .chain(std::iter::once((
                now,
                *state
                    .query_context
                    .sequences
                    .get(&(project.id.clone(), "job".into()))
                    .unwrap_or(&0),
            )))
            .chain(std::iter::once((
                now,
                *state
                    .document_sequences
                    .get(&crate::deletion::sequence_key(&project.id, "job", now))
                    .unwrap_or(&0),
            ))),
    )?;
    let filename = numbered_name(&name, now, sequence)?;
    let job = Job {
        document_path: format!("{}/Jobs/{filename}.md", project.document_directory()),
        sequence,
        name,
        id,
        project_id: project.id.clone(),
        parent_job_id,
        issue_id: None,
        title: required(request, "title")?.into(),
        goal: request["goal"].as_str().unwrap_or_default().into(),
        prompt: request["prompt"].as_str().unwrap_or_default().into(),
        agent: crate::model::agent_name(&options.actor_ref).map(str::to_owned),
        session_id: options.session_ref.clone(),
        status: JobStatus::Active,
        conversation: Vec::new(),
        review_reason: None,
        review_policy: review_policy(request)?.unwrap_or_default(),
        followup_task_ids: Vec::new(),
        followup_session_id: None,
        followup_at: None,
        followup_id: None,
        pending_review_at: None,
        revision: 1,
        created_at: now,
        updated_at: now,
        started_at: None,
        completed_at: None,
        cancelled_at: None,
        archived_at: None,
    };
    let result = serde_json::to_value(&job)?;
    // Keep the current document directory until projection moves the whole Project.
    let project = &mut state.projects[project_index];
    if project.archived_at.take().is_some() {
        project.revision += 1;
    }
    state.jobs.push(job);
    Ok(result)
}

fn add_task(
    state: &mut Snapshot,
    request: &Value,
    options: &WriteOptions,
    now: i64,
) -> Result<Value> {
    let job_index = state.job_index(required(request, "job")?)?;
    let job = &state.jobs[job_index];
    if let Some(issue) = &job.issue_id {
        crate::issue::writable(state, issue)?;
    }
    ensure!(
        state.projects[state.project_index(&job.project_id)?]
            .archived_at
            .is_none(),
        "conflict: Project is archived"
    );
    ensure!(
        job.status == JobStatus::Active && job.archived_at.is_none(),
        "conflict: Job is closed or archived; create a new Job for new scope"
    );
    let mut dependencies = job.followup_task_ids.clone();
    for id in task_dependency_ids(request)? {
        let dependency = dependency_task(state, &job.project_id, id)?;
        if !dependencies.contains(&dependency.id) {
            dependencies.push(dependency.id.clone());
        }
    }
    let task = Task {
        sequence: next_sequence(
            now,
            state
                .tasks
                .iter()
                .filter(|t| t.project_id == job.project_id)
                .map(|t| (t.created_at, t.sequence))
                .chain(std::iter::once((
                    now,
                    *state
                        .query_context
                        .sequences
                        .get(&(job.project_id.clone(), "task".into()))
                        .unwrap_or(&0),
                )))
                .chain(std::iter::once((
                    now,
                    *state
                        .document_sequences
                        .get(&crate::deletion::sequence_key(&job.project_id, "task", now))
                        .unwrap_or(&0),
                ))),
        )?,
        name: entity_name(
            state,
            &job.project_id,
            "task",
            None,
            request["name"]
                .as_str()
                .unwrap_or(required(request, "title")?),
        ),
        id: new_id("task"),
        project_id: job.project_id.clone(),
        job_id: job.id.clone(),
        title: required(request, "title")?.into(),
        status: TaskStatus::Todo,
        phase: None,
        revision: 1,
        position: state
            .query_context
            .task_count
            .unwrap_or(i64::try_from(state.tasks.len())?),
        created_at: now,
        updated_at: now,
        started_at: None,
        completed_at: None,
        reason: None,
        dependencies,
        current_plan: None,
        last_executor: crate::model::agent_name(&options.actor_ref)
            .map(|_| options.actor_ref.clone()),
        last_session: options.session_ref.clone(),
        delegated_by: None,
        system_block: false,
        delivery: None,
    };
    let result = serde_json::to_value(&task)?;
    state.tasks.push(task);
    state.jobs[job_index].revision += 1;
    state.jobs[job_index].updated_at = now;
    Ok(result)
}

fn register_project(state: &mut Snapshot, request: &Value, now: i64) -> Result<Value> {
    let root = required(request, "root")?;
    if let Some(project) = state
        .projects
        .iter_mut()
        .find(|p| p.root == root || state.query_context.registered_project.as_ref() == Some(&p.id))
    {
        if let Some(remote) = request["remote"].as_str().filter(|v| !v.trim().is_empty()) {
            ensure!(
                crate::project::compatible_checkout_remote(project.remote.as_deref(), remote),
                "conflict: registered root belongs to a different Git remote"
            );
            if project.remote.as_deref() != Some(remote) {
                project.remote = Some(remote.to_owned());
                project.revision += 1;
            }
        }
        if project.root != root
            && request["remote"]
                .as_str()
                .is_some_and(|remote| project.remote.as_deref() == Some(remote))
        {
            ensure!(
                std::path::Path::new(root).is_dir(),
                "invalid: Project root must be an existing directory"
            );
            project.root = std::path::Path::new(root)
                .canonicalize()?
                .to_string_lossy()
                .into_owned();
            project.revision += 1;
        }
        return Ok(serde_json::to_value(project)?);
    }
    let name = required(request, "name")?;
    let id = new_id("prj");
    let key = state
        .query_context
        .available_project_key
        .clone()
        .unwrap_or_else(|| unique_name(name, state.projects.iter().map(|p| p.key.as_str())));
    let project = Project {
        id,
        name: key.clone(),
        key,
        root: root.into(),
        remote: request["remote"].as_str().map(str::to_owned),
        revision: 1,
        created_at: now,
        archived_at: None,
        document_directory: None,
    };
    let result = serde_json::to_value(&project)?;
    state.projects.push(project);
    Ok(result)
}

fn move_project(state: &mut Snapshot, request: &Value, options: &WriteOptions) -> Result<Value> {
    let index = state.project_index(required(request, "project")?)?;
    let project = &mut state.projects[index];
    check_revision(project.revision, options)?;
    let root = std::path::Path::new(required(request, "root")?);
    ensure!(
        root.is_dir(),
        "invalid: Project root must be an existing directory"
    );
    let root = root.canonicalize()?.to_string_lossy().into_owned();
    let remote = match request.get("remote") {
        None | Some(Value::Null) => None,
        Some(Value::String(remote)) if !remote.trim().is_empty() => Some(remote.clone()),
        _ => bail!("invalid: remote must be a nonblank string or null"),
    };
    project.root = root;
    project.remote = remote;
    project.revision += 1;
    Ok(serde_json::to_value(project)?)
}

fn archive_project(
    state: &mut Snapshot,
    request: &Value,
    options: &WriteOptions,
    now: i64,
) -> Result<Value> {
    let i = state.project_index(required(request, "project")?)?;
    let project = &state.projects[i];
    check_revision(project.revision, options)?;
    let archive = required(request, "command")? == "project.archive";
    ensure!(
        archive == project.archived_at.is_none(),
        "conflict: Project archive state unchanged"
    );
    if archive {
        ensure!(
            !state
                .issues
                .iter()
                .any(|issue| issue.project_id == project.id && !issue.status.terminal()),
            "conflict: complete or cancel all Issues before archiving Project"
        );
        ensure!(
            !state
                .jobs
                .iter()
                .any(|j| j.project_id == project.id && !j.status.terminal()),
            "conflict: complete or cancel all Jobs before archiving Project"
        );
    }
    state.projects[i].archived_at = archive.then_some(now);
    state.projects[i].revision += 1;
    Ok(serde_json::to_value(&state.projects[i])?)
}

#[allow(clippy::too_many_lines)] // Keep Job validation and state changes together.
fn update_job(
    state: &mut Snapshot,
    request: &Value,
    options: &WriteOptions,
    now: i64,
) -> Result<Value> {
    let i = state.job_index(required(request, "job")?)?;
    check_revision(state.jobs[i].revision, options)?;
    ensure!(
        state.projects[state.project_index(&state.jobs[i].project_id)?]
            .archived_at
            .is_none(),
        "conflict: Project is archived"
    );
    let command = required(request, "command")?;
    if matches!(command, "job.submit" | "job.approve" | "job.reject") {
        return review_job(state, i, request, now, options.actor_ref == "user:obsidian");
    }
    if command == "job.followup" {
        if let Some(issue) = &state.jobs[i].issue_id {
            ensure!(
                request.get("workflow").is_none()
                    || request.get("issue").is_none_or(|v| v == issue),
                "conflict: cannot replace the original Issue"
            );
            crate::issue::writable(state, issue)?;
        }
        return followup_job(state, i, request, options, now);
    }
    if command == "job.cancel" {
        ensure!(
            !state.jobs[i].status.terminal(),
            "conflict: Job is not active"
        );
        let job_id = state.jobs[i].id.clone();
        ensure!(
            !state.leases.iter().any(|l| state
                .tasks
                .iter()
                .any(|t| t.id == l.task_id && t.job_id == job_id)),
            "conflict: release active Task leases before cancelling Job"
        );
        for task in state
            .tasks
            .iter_mut()
            .filter(|t| t.job_id == job_id && !t.status.terminal())
        {
            task.completed_at = Some(now);
            task.status = TaskStatus::Cancelled;
            task.phase = None;
            task.revision += 1;
            task.updated_at = now;
            task.system_block = false;
        }
        state.jobs[i].status = JobStatus::Cancelled;
        state.jobs[i].cancelled_at = Some(now);
    }
    let renamed = if command == "job.update" && request.get("name").is_some() {
        Some(entity_name(
            state,
            &state.jobs[i].project_id,
            "job",
            Some(&state.jobs[i].id),
            required(request, "name")?,
        ))
    } else {
        None
    };
    let project_directory =
        state.projects[state.project_index(&state.jobs[i].project_id)?].document_directory();
    let association_only = request.get("issue").is_some()
        && request.as_object().is_some_and(|fields| {
            fields.keys().all(|key| {
                matches!(
                    key.as_str(),
                    "command" | "job" | "issue" | "issue_revision" | "issue_content_hash"
                )
            })
        });
    let job = &mut state.jobs[i];
    match command {
        "job.update" => {
            ensure!(
                (job.status == JobStatus::Active
                    || association_only
                    || (renamed.is_some()
                        && request.get("title").is_none()
                        && request.get("goal").is_none()
                        && request.get("prompt").is_none()
                        && request.get("review_policy").is_none()))
                    && (job.archived_at.is_none() || association_only),
                "conflict: Job is closed"
            );
            if let Some(name) = renamed {
                let parent = job
                    .document_path
                    .rsplit_once('/')
                    .context("invalid Job path")?
                    .0;
                let filename = numbered_name(&name, job.created_at, job.sequence)?;
                job.document_path = format!("{parent}/{filename}.md");
                job.name = name;
            }
            if request.get("title").is_some() {
                job.title = required(request, "title")?.into();
            }
            if let Some(policy) = review_policy(request)? {
                job.review_policy = policy;
            }
            if let Some(prompt) = request["prompt"].as_str() {
                job.prompt = prompt.into();
            }
            if let Some(goal) = request["goal"].as_str() {
                job.goal = goal.into();
            }
        }
        "job.archive" => {
            ensure!(
                job.status.terminal(),
                "conflict: complete or cancel Job before archiving"
            );
            ensure!(job.archived_at.is_none(), "conflict: Job already archived");
            job.archived_at = Some(now);
            let filename = numbered_name(&job.name, job.created_at, job.sequence)?;
            job.document_path = format!("{project_directory}/Jobs/Archived/{filename}.md");
        }
        "job.unarchive" => {
            ensure!(job.archived_at.is_some(), "conflict: Job is not archived");
            job.archived_at = None;
            let filename = numbered_name(&job.name, job.created_at, job.sequence)?;
            job.document_path = format!("{project_directory}/Jobs/{filename}.md");
        }
        _ => {}
    }
    job.revision += 1;
    job.updated_at = now;
    Ok(serde_json::to_value(job)?)
}

fn authorize(state: &Snapshot, task: &Task, options: &WriteOptions, now: i64) -> Result<()> {
    if let Some(lease) = state.leases.iter().find(|l| l.task_id == task.id) {
        ensure!(
            options.lease_token.as_deref() == Some(lease.token.as_str())
                && options.session_ref.as_deref() == Some(lease.session_ref.as_str())
                && lease.lease_expires_at > now,
            "conflict: active Task requires the current lease token and session"
        );
    } else {
        ensure!(
            options.lease_token.is_none(),
            "conflict: lease has expired or been released"
        );
    }
    Ok(())
}

#[allow(clippy::too_many_lines)] // Keep the transactional state-machine dispatch together.
fn update_task(
    state: &mut Snapshot,
    request: &Value,
    options: &WriteOptions,
    now: i64,
) -> Result<Value> {
    let i = state.task_index(required(request, "task")?)?;
    let task = state.tasks[i].clone();
    let j = state.job_index(&task.job_id)?;
    let was_ready = job_ready(state, &task.job_id);
    let completion = completion_policy(&state.jobs[j], request)?;
    check_revision(task.revision, options)?;
    ensure!(
        state.projects[state.project_index(&task.project_id)?]
            .archived_at
            .is_none(),
        "conflict: Project is archived"
    );
    ensure!(
        state.jobs[j].archived_at.is_none() && state.jobs[j].status != JobStatus::Cancelled,
        "conflict: Job is archived or cancelled"
    );
    let command = required(request, "command")?;
    if let Some(workflow) = request.get("workflow") {
        ensure!(
            task.project_id == workflow["project"]
                && state.jobs[j].project_id == workflow["project"]
                && state.jobs[j].status == JobStatus::Active,
            "conflict: expected an ACTIVE Job in this Project"
        );
        if workflow.get("accept").is_some() {
            validate_task_accept(state, &task, request, options)?;
        } else {
            ensure!(
                task.status == TaskStatus::InProgress
                    && state
                        .leases
                        .iter()
                        .any(|l| l.task_id == task.id && l.executor_ref == options.actor_ref),
                "conflict: workflow requires current ownership"
            );
        }
        if let Some(revision) = workflow.get("expect_job_revision") {
            ensure!(
                *revision == state.jobs[j].revision,
                "conflict: Job revision changed"
            );
        }
    }
    let finish_human =
        command == "task.done" && options.actor_ref == "user:obsidian" && !task.status.terminal();
    if command != "task.claim" && !finish_human {
        authorize(state, &task, options, now)?;
    }
    let finish_blocked = command == "task.done" && task.status == TaskStatus::Blocked;
    if matches!(command, "plan.register" | "task.start" | "task.done")
        && !finish_blocked
        && !finish_human
    {
        ensure!(
            task.status == TaskStatus::InProgress
                && state.leases.iter().any(|l| l.task_id == task.id),
            "conflict: {command} requires an active Task lease"
        );
    }
    match command {
        "task.claim" => claim(state, i, request, now)?,
        "task.start" => {
            if let Some(issue) = state.jobs[j].issue_id.clone() {
                let index = crate::issue::writable(state, &issue)?;
                crate::issue::activate(state, index, now);
            }
            ensure!(
                task.phase == Some(TaskPhase::Planning),
                "conflict: Task must be in PLANNING before start"
            );
            ensure!(
                task.current_plan.is_some(),
                "invalid: current Plan is required before start"
            );
            ensure!(
                task.dependencies.iter().all(|d| state
                    .tasks
                    .iter()
                    .any(|t| t.id == *d && t.status == TaskStatus::Done)),
                "conflict: dependencies are incomplete"
            );
            state.tasks[i].phase = Some(TaskPhase::Executing);
            state.tasks[i].started_at.get_or_insert(now);
            state.jobs[j].started_at.get_or_insert(now);
        }
        "task.heartbeat" => {
            let lease = state
                .leases
                .iter_mut()
                .find(|l| l.task_id == task.id)
                .context("conflict: no active lease")?;
            lease.lease_expires_at = now + DEFAULT_LEASE_SECONDS;
        }
        "task.update" => {
            ensure!(
                (state.jobs[j].status == JobStatus::Active && !task.status.terminal())
                    || (request.get("name").is_some()
                        && request.get("title").is_none()
                        && request.get("position").is_none()),
                "conflict: Task is closed"
            );
            if request.get("name").is_some() {
                let name = entity_name(
                    state,
                    &task.project_id,
                    "task",
                    Some(&task.id),
                    required(request, "name")?,
                );
                let filename = numbered_name(&name, task.created_at, task.sequence)?;
                for plan in state.plans.iter_mut().filter(|p| p.task_id == task.id) {
                    let parent = plan.path.rsplit_once('/').context("invalid Plan path")?.0;
                    plan.path = format!("{parent}/{filename}.md");
                }
                state.tasks[i].name = name;
            }
            if request.get("title").is_some() {
                state.tasks[i].title = required(request, "title")?.into();
            }
            if let Some(position) = request["position"].as_i64() {
                ensure!(position >= 0, "invalid: negative position");
                state.tasks[i].position = position;
            }
        }
        "task.depend" | "task.undepend" => {
            ensure!(
                task.started_at.is_none(),
                "conflict: dependencies cannot change after Task starts"
            );
            let dependency =
                dependency_task(state, &task.project_id, required(request, "dependency")?)?
                    .id
                    .clone();
            ensure!(
                dependency != task.id,
                "invalid: Task cannot depend on itself"
            );
            if command == "task.depend" {
                ensure!(
                    !depends_on(state, &dependency, &task.id),
                    "invalid: dependency cycle"
                );
                if !state.tasks[i].dependencies.contains(&dependency) {
                    state.tasks[i].dependencies.push(dependency);
                }
            } else {
                state.tasks[i].dependencies.retain(|d| *d != dependency);
            }
        }
        "plan.register" => {
            ensure!(!task.status.terminal(), "conflict: Task is closed");
            let plan: Plan = serde_json::from_value(request["plan"].clone())?;
            let version = state
                .plans
                .iter()
                .filter(|p| p.task_id == task.id)
                .map(|p| p.version)
                .max()
                .unwrap_or(0)
                + 1;
            ensure!(
                plan.task_id == task.id && plan.version == version,
                "conflict: Plan version changed"
            );
            state.tasks[i].current_plan = Some(plan.id.clone());
            state.plans.retain(|p| p.task_id != task.id);
            state.plans.push(plan.clone());
            state.tasks[i].revision += 1;
            state.tasks[i].updated_at = now;
            return Ok(serde_json::to_value(plan)?);
        }
        "task.retry" | "task.reopen" => {
            ensure!(
                if command == "task.retry" {
                    task.status == TaskStatus::Failed
                } else {
                    matches!(task.status, TaskStatus::Done | TaskStatus::Cancelled)
                },
                "invalid: wrong terminal state for {command}"
            );
            ensure!(
                !state
                    .tasks
                    .iter()
                    .any(|t| t.started_at.is_some() && depends_on(state, &t.id, &task.id)),
                "conflict: a downstream Task has already started"
            );
            state.tasks[i].completed_at = None;
            state.tasks[i].delivery = None;
            state.tasks[i].status = TaskStatus::Todo;
            state.tasks[i].phase = None;
            state.tasks[i].reason = None;
            state.tasks[i].system_block = false;
            state.jobs[j].status = JobStatus::Active;
            state.jobs[j].completed_at = None;
        }
        "task.block" | "task.wait" | "task.done" | "task.fail" | "task.cancel" | "task.release" => {
            if command == "task.done" && !finish_blocked && !finish_human {
                ensure!(
                    task.phase == Some(TaskPhase::Executing),
                    "conflict: Task must be EXECUTING before done; call start first"
                );
            }
            let next = match command {
                "task.done" => TaskStatus::Done,
                "task.fail" => TaskStatus::Failed,
                "task.cancel" => TaskStatus::Cancelled,
                "task.wait" => TaskStatus::WaitingUser,
                _ => TaskStatus::Blocked,
            };
            ensure!(
                finish_human || task.status.allows(next),
                "invalid: transition {} -> {next}",
                task.status
            );
            let reason = if matches!(
                next,
                TaskStatus::Blocked | TaskStatus::WaitingUser | TaskStatus::Failed
            ) {
                Some(required(request, "reason")?.to_owned())
            } else {
                None
            };
            state.tasks[i].completed_at = next.terminal().then_some(now);
            if next == TaskStatus::Done {
                state.tasks[i].delivery = request["workflow"]
                    .get("delivery")
                    .map(crate::TaskDelivery::deserialize)
                    .transpose()?;
            }
            state.tasks[i].status = next;
            state.tasks[i].phase = None;
            state.tasks[i].reason = reason;
            state.tasks[i].system_block = false;
            state.leases.retain(|l| l.task_id != task.id);
        }
        _ => bail!("invalid: unknown command {command}"),
    }
    state.tasks[i].revision += 1;
    state.tasks[i].updated_at = now;
    if let Some(policy) = completion {
        ensure!(
            !was_ready && job_ready(state, &task.job_id),
            "conflict: completion policy requires the final unfinished Task"
        );
        state.jobs[j].review_policy = policy;
    }
    aggregate_job(state, j, was_ready, now);
    state.task_result(&task.id)
}

fn validate_task_accept(
    state: &Snapshot,
    task: &Task,
    request: &Value,
    options: &WriteOptions,
) -> Result<()> {
    let workflow = &request["workflow"];
    ensure!(
        request["command"] == "task.claim",
        "invalid: acceptance requires task.claim"
    );
    ensure!(
        workflow["accept"].as_str() == Some(task.job_id.as_str()),
        "conflict: expected exact Job ID for this Task"
    );
    ensure!(
        request["task"].as_str() == Some(task.id.as_str()),
        "conflict: expected exact Task ID"
    );
    ensure!(
        workflow["expect_job_revision"].is_i64() && options.expected_revision.is_some(),
        "invalid: task.accept requires Job and Task revisions"
    );
    ensure!(
        required(request, "executor")? == options.actor_ref
            && Some(required(request, "session")?) == options.session_ref.as_deref()
            && options.lease_token.is_none()
            && options
                .idempotency_key
                .as_ref()
                .is_some_and(|key| !key.trim().is_empty()),
        "invalid: task.accept requires the accepting actor and session, an idempotency key, and no lease token"
    );
    ensure!(
        task.status == TaskStatus::Todo,
        "conflict: acceptance requires a TODO Task"
    );
    ensure!(
        state.dependencies_done(task),
        "blocked: dependencies are incomplete"
    );
    Ok(())
}

fn claim(state: &mut Snapshot, i: usize, request: &Value, now: i64) -> Result<()> {
    let task = &state.tasks[i];
    ensure!(
        task.status.allows(TaskStatus::InProgress),
        "conflict: Task cannot be claimed from {}",
        task.status
    );
    let executor = required(request, "executor")?;
    let session = required(request, "session")?;
    ensure!(
        !state
            .leases
            .iter()
            .any(|l| l.task_id == task.id
                || (l.executor_ref == executor && l.session_ref == session)),
        "conflict: Task or executor session already leased"
    );
    let delegated_by = request["delegated_by"].as_str().map(str::to_owned);
    state.leases.push(Lease {
        task_id: task.id.clone(),
        executor_ref: executor.into(),
        session_ref: session.into(),
        delegated_by: delegated_by.clone(),
        token: new_id("lease"),
        lease_expires_at: now + DEFAULT_LEASE_SECONDS,
    });
    let task = &mut state.tasks[i];
    task.status = TaskStatus::InProgress;
    task.phase = Some(TaskPhase::Planning);
    task.system_block = false;
    task.reason = None;
    task.last_executor = Some(executor.into());
    task.last_session = Some(session.into());
    task.delegated_by = delegated_by;
    Ok(())
}

fn dependency_task<'a>(state: &'a Snapshot, project_id: &str, id: &str) -> Result<&'a Task> {
    let dependency = &state.tasks[state.task_index(id)?];
    ensure!(
        dependency.project_id == project_id,
        "invalid: dependency must belong to the same Project"
    );
    Ok(dependency)
}

fn depends_on(state: &Snapshot, source: &str, target: &str) -> bool {
    let mut pending = vec![source.to_owned()];
    let mut seen = std::collections::HashSet::new();
    while let Some(id) = pending.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        if let Some(task) = state.tasks.iter().find(|t| t.id == id) {
            if task.dependencies.iter().any(|d| d == target) {
                return true;
            }
            pending.extend(task.dependencies.iter().cloned());
        }
    }
    false
}

fn job_ready(state: &Snapshot, job_id: &str) -> bool {
    let (eligible, incomplete) = state
        .query_context
        .job_counts
        .get(job_id)
        .copied()
        .unwrap_or_default();
    let mut tasks = state
        .tasks
        .iter()
        .filter(|t| t.job_id == job_id && t.status != TaskStatus::Cancelled)
        .peekable();
    (eligible > 0 || tasks.peek().is_some())
        && incomplete == 0
        && tasks.all(|t| t.status == TaskStatus::Done)
}

pub(crate) fn entity_name(
    state: &Snapshot,
    project: &str,
    kind: &str,
    excluded: Option<&str>,
    title: &str,
) -> String {
    if let Some(names) = state
        .query_context
        .names
        .get(&(project.into(), kind.into()))
    {
        return unique_name(
            title,
            names
                .iter()
                .filter(|(id, _)| Some(id.as_str()) != excluded)
                .map(|(_, name)| name.as_str()),
        );
    }
    if kind == "task" {
        unique_name(
            title,
            state
                .tasks
                .iter()
                .filter(|t| t.project_id == project && Some(t.id.as_str()) != excluded)
                .map(|t| t.name.as_str()),
        )
    } else {
        unique_name(
            title,
            state
                .jobs
                .iter()
                .filter(|j| j.project_id == project && Some(j.id.as_str()) != excluded)
                .map(|j| j.name.as_str()),
        )
    }
}

pub(crate) fn review_job(
    state: &mut Snapshot,
    index: usize,
    request: &Value,
    now: i64,
    obsidian: bool,
) -> Result<Value> {
    let command = required(request, "command")?;
    let completion = completion_policy(&state.jobs[index], request)?;
    let accept_active = command == "job.approve" && state.jobs[index].status == JobStatus::Active;
    let expected = if command == "job.submit" || accept_active {
        JobStatus::Active
    } else {
        JobStatus::PendingReview
    };
    ensure!(
        state.jobs[index].archived_at.is_none() && state.jobs[index].status == expected,
        "conflict: {command} requires an unarchived {expected} Job"
    );
    let human_completion = obsidian && command == "job.approve";
    if human_completion {
        let job_id = &state.jobs[index].id;
        for task in state.tasks.iter_mut().filter(|task| &task.job_id == job_id) {
            if !task.status.terminal() {
                task.status = TaskStatus::Done;
                task.phase = None;
                task.reason = None;
                task.system_block = false;
                task.completed_at = Some(now);
                task.updated_at = now;
                task.revision += 1;
            }
        }
        state.leases.retain(|lease| {
            !state
                .tasks
                .iter()
                .any(|task| &task.job_id == job_id && task.id == lease.task_id)
        });
    }
    let reason = if command == "job.reject" {
        Some(required(request, "reason")?.to_owned())
    } else {
        if !human_completion && accept_active {
            let job_id = &state.jobs[index].id;
            let mut tasks = state
                .tasks
                .iter()
                .filter(|task| &task.job_id == job_id)
                .peekable();
            ensure!(
                tasks.peek().is_some() && tasks.all(|task| task.status.terminal()),
                "conflict: all Tasks must be DONE, FAILED or CANCELLED and at least one must exist"
            );
        } else if !human_completion {
            ensure!(
                job_ready(state, &state.jobs[index].id),
                "conflict: all non-cancelled Tasks must be DONE and at least one must exist"
            );
        }
        None
    };
    let job = &mut state.jobs[index];
    if let Some(policy) = completion {
        job.review_policy = policy;
    }
    job.status = match command {
        "job.submit" => ready_status(job.review_policy),
        "job.approve" => JobStatus::Completed,
        _ => JobStatus::Active,
    };
    job.completed_at = (job.status == JobStatus::Completed).then_some(now);
    if job.status == JobStatus::PendingReview {
        job.pending_review_at = Some(now);
    }
    job.review_reason = reason;
    job.revision += 1;
    job.updated_at = now;
    Ok(serde_json::to_value(job)?)
}

fn aggregate_job(state: &mut Snapshot, index: usize, was_ready: bool, now: i64) {
    let ready = job_ready(state, &state.jobs[index].id);
    let job = &mut state.jobs[index];
    if job.status == JobStatus::Active && !was_ready && ready {
        job.status = ready_status(job.review_policy);
        job.pending_review_at = (job.status == JobStatus::PendingReview).then_some(now);
        job.completed_at = (job.status == JobStatus::Completed).then_some(now);
        job.review_reason = None;
    }
    job.revision += 1;
    job.updated_at = now;
}

fn session(state: &mut Snapshot, request: &Value, now: i64) -> Result<Value> {
    let session = required(request, "session")?;
    let command = required(request, "command")?;
    let mut changed = Vec::new();
    for i in 0..state.tasks.len() {
        if state.tasks[i].last_session.as_deref() != Some(session)
            || request["executor"].as_str().is_some_and(|host| {
                state.tasks[i]
                    .last_executor
                    .as_deref()
                    .is_none_or(|executor| {
                        executor != host && !executor.starts_with(&format!("{host}:"))
                    })
            })
        {
            continue;
        }
        if matches!(command, "session.end" | "session.interrupt")
            && state.tasks[i].status == TaskStatus::InProgress
        {
            let reason = if command == "session.interrupt" {
                "session interrupted"
            } else {
                "session ended"
            };
            system_block(state, i, reason, now);
            changed.push(state.tasks[i].id.clone());
        } else if command == "session.start"
            && state.tasks[i].system_block
            && state.tasks[i].status == TaskStatus::Blocked
        {
            let task = state.tasks[i].clone();
            let req = json!({"executor":task.last_executor,"session":session,"delegated_by":task.delegated_by});
            if claim(state, i, &req, now).is_ok() {
                state.tasks[i].revision += 1;
                state.tasks[i].updated_at = now;
                changed.push(task.id);
            }
        } else if command == "session.heartbeat" {
            for lease in state
                .leases
                .iter_mut()
                .filter(|l| l.task_id == state.tasks[i].id && l.session_ref == session)
            {
                lease.lease_expires_at = now + DEFAULT_LEASE_SECONDS;
            }
        }
    }
    Ok(json!({"session_ref":session,"tasks":changed}))
}

pub(crate) fn system_block(state: &mut Snapshot, index: usize, reason: &str, now: i64) {
    let task = &mut state.tasks[index];
    task.status = TaskStatus::Blocked;
    task.phase = None;
    task.reason = Some(reason.into());
    task.system_block = true;
    task.revision += 1;
    task.updated_at = now;
    state.leases.retain(|l| l.task_id != task.id);
}

fn review_policy(request: &Value) -> Result<Option<crate::ReviewPolicy>> {
    request
        .get("review_policy")
        .filter(|v| !v.is_null())
        .map(|v| {
            serde_json::from_value(v.clone())
                .context("invalid: review_policy must be required or none")
        })
        .transpose()
}

fn completion_policy(job: &Job, request: &Value) -> Result<Option<crate::ReviewPolicy>> {
    let Some(value) = request.get("completion_policy") else {
        return Ok(None);
    };
    let policy = serde_json::from_value(value.clone())
        .context("invalid: completion_policy must be required or none")?;
    let revision = request
        .get("expected_job_revision")
        .and_then(Value::as_i64)
        .context("invalid: completion_policy requires expected_job_revision")?;
    ensure!(
        job.revision == revision,
        "conflict: Job revision changed (current {})",
        job.revision
    );
    ensure!(
        job.status == JobStatus::Active,
        "conflict: completion policy requires an ACTIVE Job"
    );
    Ok(Some(policy))
}

fn ready_status(policy: crate::ReviewPolicy) -> JobStatus {
    match policy {
        crate::ReviewPolicy::Required => JobStatus::PendingReview,
        crate::ReviewPolicy::None => JobStatus::Completed,
    }
}

fn followup_job(
    state: &mut Snapshot,
    index: usize,
    request: &Value,
    options: &WriteOptions,
    now: i64,
) -> Result<Value> {
    let prompt = required(request, "prompt")?;
    ensure!(
        state.jobs[index].status == JobStatus::PendingReview
            && state.jobs[index].archived_at.is_none(),
        "conflict: job.followup requires an unarchived PENDING_REVIEW Job"
    );
    let old_tasks = state
        .tasks
        .iter()
        .filter(|t| t.job_id == state.jobs[index].id)
        .map(|t| t.id.clone())
        .collect();
    let job = &mut state.jobs[index];
    job.followup_task_ids = old_tasks;
    job.followup_session_id.clone_from(&options.session_ref);
    job.followup_at = Some(now);
    let followup_id = new_id("message");
    job.followup_id = Some(followup_id.clone());
    job.conversation.push(crate::JobMessage {
        id: format!("followup:{followup_id}"),
        session_id: options
            .session_ref
            .clone()
            .or_else(|| job.session_id.clone())
            .unwrap_or_default(),
        role: "user".into(),
        text: prompt.into(),
        recorded_at: now,
        completed_at_ms: None,
    });
    job.status = JobStatus::Active;
    job.review_reason = None;
    job.completed_at = None;
    job.revision += 1;
    job.updated_at = now;
    Ok(serde_json::to_value(job)?)
}
