#[path = "../../cli_completions.rs"]
mod cli_completions;
mod decision;
use std::{
    io::{IsTerminal, Read, Write},
    path::PathBuf,
    process::ExitCode,
};

use agentix_task::{
    Config, DocumentConfig, JobStatus, ProjectDirectory, Service, StorageConfig, WriteOptions,
    expand_home, git_identity,
};
use anyhow::{Context, Result, bail, ensure};
use clap::{Args, CommandFactory, Parser, Subcommand};
use clap_complete::Shell;
use serde_json::{Value, json};

mod issues;
#[cfg(any(unix, windows))]
mod memory;
mod memory_command;
mod metrics;
mod obsidian;
#[cfg(any(unix, windows))]
mod service;
mod setup;
mod telemetry;

#[derive(Parser)]
#[command(
    version = env!("AGENTIX_BUILD_VERSION"),
    about = "Coordinate agent tasks with SQLite and read-only Obsidian boards"
)]
struct Cli {
    #[arg(skip)]
    request_cwd: Option<PathBuf>,
    #[arg(long, global = true, value_hint = clap::ValueHint::FilePath)]
    config: Option<PathBuf>,
    #[arg(long, global = true)]
    json: bool,
    /// Access local storage directly for maintenance when the service is stopped.
    #[arg(long, global = true)]
    offline: bool,
    #[arg(long, global = true)]
    project: Option<String>,
    #[arg(long, global = true, default_value = "user:cli")]
    actor: String,
    #[arg(long, global = true)]
    executor: Option<String>,
    #[arg(long, global = true)]
    session: Option<String>,
    #[arg(long, global = true)]
    delegated_by: Option<String>,
    #[arg(long, global = true)]
    lease_token: Option<String>,
    #[arg(long, global = true)]
    expect_revision: Option<i64>,
    #[arg(long, global = true)]
    idempotency_key: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Command {
    /// Print configured environment exports for the calling shell.
    #[serde(skip)]
    Env {
        /// Override automatic shell detection.
        #[arg(long, value_parser = ["sh", "bash", "zsh", "fish", "powershell", "pwsh"])]
        shell: Option<String>,
    },
    /// Manage Project deliverables across multiple execution Jobs.
    Issue {
        #[command(subcommand)]
        action: issues::IssueCommand,
    },
    /// Organize Issues into basic Project Milestones.
    Milestone {
        #[command(subcommand)]
        action: issues::MilestoneCommand,
    },
    /// Run Taskix services until interrupted.
    #[serde(skip)]
    Serve,
    /// Reload configuration for future service work.
    #[serde(skip)]
    Reload,
    /// Maintain and retrieve project memory through a local service.
    Memory {
        #[command(subcommand)]
        action: memory_command::MemoryCommand,
    },
    /// Inspect and attach session discussion turns.
    Conversation {
        #[command(subcommand)]
        action: ConversationCommand,
    },
    /// Print a shell completion script without loading task configuration.
    #[serde(skip)]
    Completions {
        #[arg(value_enum)]
        shell: Shell,
    },
    /// Create configuration, initialize `SQLite` storage, and generate task documents.
    #[serde(skip)]
    Init(Init),
    /// Install, update, or remove Taskix integrations and host plugins.
    #[serde(skip)]
    Setup {
        /// Integration target (omit to configure Obsidian and all detected hosts).
        #[arg(value_enum)]
        target: Option<setup::SetupTarget>,
        /// Skip Obsidian CLI calls. Close Obsidian before setup and reopen it afterward.
        #[arg(long)]
        no_reload: bool,
        /// Git branch or release tag to install or update plugins from.
        #[arg(long = "ref", value_name = "REF")]
        git_ref: Option<String>,
        /// Remove host plugin(s) instead of installing or updating.
        #[arg(long)]
        uninstall: bool,
    },
    /// Inspect and synchronize registered Obsidian notes.
    Obsidian {
        #[command(subcommand)]
        action: ObsidianCommand,
    },
    /// Check service configuration, availability, Plan files and document synchronization.
    #[serde(skip)]
    Doctor,
    /// Inspect task management, Memory, Decisions and metrics availability.
    #[serde(skip)]
    Status,
    /// Regenerate task documents from the current database state.
    Sync {
        /// Retry only pending document publications without a full rebuild.
        #[arg(long)]
        pending: bool,
    },
    /// Register, inspect, archive, or delete Projects shared across worktrees.
    Project {
        #[command(subcommand)]
        action: ProjectCommand,
    },
    /// Manage Jobs that group Tasks for an independently deliverable requirement.
    Job {
        #[command(subcommand)]
        action: JobCommand,
    },
    /// Manage Task dependencies, ownership leases, and execution status.
    Task {
        #[command(subcommand)]
        action: TaskCommand,
    },
    /// Publish, revise, or inspect the execution Plan in a Task note.
    Plan {
        #[command(subcommand)]
        action: PlanCommand,
    },
    /// Inspect the ordered audit log of task coordination events.
    Event {
        #[command(subcommand)]
        action: EventCommand,
    },
    /// Show Task, Job, lease, Plan, and document context for a session or explicit IDs.
    Context {
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        job: Option<String>,
    },
    /// Read bounded routing facts for host-side classifiers.
    Routing {
        #[command(subcommand)]
        action: RoutingCommand,
    },
    /// Handle agent session lifecycle events and maintain Task leases.
    Hook {
        #[command(subcommand)]
        action: HookCommand,
    },
}

#[derive(Subcommand, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
enum ConversationCommand {
    /// Read pending turns in source order, including their selection revision.
    List {
        /// Include original message bodies instead of only the bounded index.
        #[arg(long)]
        full: bool,
        #[arg(long, default_value_t = 0)]
        after: i64,
        #[arg(long, default_value_t = 32)]
        limit: i64,
    },
    /// Read a turn's original messages and current binding.
    Show { turn: String },
    /// Attach selected discussion turns to an ACTIVE session Job.
    Attach {
        #[arg(long)]
        job: String,
        #[arg(long = "turn", required = true)]
        turns: Vec<String>,
        #[arg(long)]
        conversation_revision: Option<i64>,
    },
}

#[derive(Subcommand, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
enum RoutingCommand {
    /// Inspect optional decision statistics without loading the task database.
    Metrics {
        #[command(subcommand)]
        action: metrics::MetricsCommand,
    },
    /// Refresh leases and Issue edits and return bounded prompt routing context.
    Snapshot,
    /// Read bounded ACTIVE and `PENDING_REVIEW` Jobs and their Tasks by exact Project ID.
    Candidates { project_id: String },
    /// Read only identity and lifecycle fields by exact Job ID.
    Revision { job_id: String },
}

#[derive(Subcommand, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
enum ObsidianCommand {
    /// Read the Obsidian connection configuration without loading task records.
    Connection,
    /// Query one registered Task, Job, Issue, or Milestone by its exact ID.
    Show { id: String },
    /// Import editable content from one registered Issue or Milestone note.
    Sync { id: String },
    /// Query registered notes and authoritative status properties without lease credentials.
    Snapshot,
}

#[derive(Args)]
struct Init {
    #[arg(long, value_hint = clap::ValueHint::DirPath)]
    root: PathBuf,
    #[arg(long, default_value = ".", value_hint = clap::ValueHint::DirPath)]
    directory: PathBuf,
    #[arg(long, value_hint = clap::ValueHint::FilePath)]
    database: Option<PathBuf>,
}

#[derive(Subcommand, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
enum ProjectCommand {
    /// Check automatic tracking policy without opening storage.
    Check {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Delete the Project, its work, and its entire generated document directory.
    Delete { id: String },
    /// Register a Project using its root directory and Git identity when available.
    Register {
        #[arg(long)]
        name: Option<String>,
        #[arg(long, value_hint = clap::ValueHint::DirPath)]
        root: Option<PathBuf>,
    },
    /// Rebind an existing Project after moving its workspace; preserve its ID and work.
    Mv {
        id: String,
        /// New workspace directory (defaults to the current directory).
        #[arg(long, value_hint = clap::ValueHint::DirPath)]
        root: Option<PathBuf>,
        /// Override the destination's Git origin URL.
        #[arg(long)]
        remote: Option<String>,
    },
    /// Combine duplicate Projects with the same Git origin and preserve their work.
    Merge {
        /// First Project ID; argument order does not choose the retained Project.
        first: String,
        /// Second Project ID.
        second: String,
        /// Expected revision of the second Project (--expect-revision guards the first).
        #[arg(long)]
        second_revision: Option<i64>,
    },
    /// List unarchived Projects, or archived Projects with --archived.
    List {
        #[arg(long)]
        archived: bool,
    },
    /// Show a Project's identity, root directory, and archival state.
    Show { id: String },
    /// Archive a Project after all of its Jobs are closed.
    Archive { id: String },
    /// Restore an archived Project to the active project views.
    Unarchive { id: String },
}

#[derive(Args, serde::Deserialize)]
#[allow(clippy::struct_excessive_bools)] // Independent clap filter flags with explicit conflicts.
struct JobList {
    #[arg(long, conflicts_with = "unassociated")]
    issue: Option<String>,
    #[arg(long)]
    unassociated: bool,
    #[arg(long,conflicts_with_all=["completed","archived","pending_review"])]
    active: bool,
    #[arg(long, conflicts_with_all = ["completed", "archived"])]
    pending_review: bool,
    #[arg(long, conflicts_with = "archived")]
    completed: bool,
    #[arg(long)]
    archived: bool,
    #[arg(long)]
    period: Option<String>,
    #[arg(long)]
    created_from: Option<String>,
    #[arg(long)]
    created_to: Option<String>,
    /// Maximum number of matching Jobs to return.
    #[arg(long)]
    limit: Option<u32>,
}
#[derive(Subcommand, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
enum JobCommand {
    /// Resume a pending Job with a supplemental user prompt.
    Followup {
        id: String,
        #[arg(long)]
        issue: Option<String>,
        /// Revision read from the selected Issue before association.
        #[arg(long, requires = "issue")]
        issue_revision: Option<i64>,
        /// Requirement hash read from the selected Issue before association.
        #[arg(long, requires = "issue")]
        issue_content_hash: Option<String>,
        #[arg(long)]
        prompt: String,
        /// Related session turns selected by the decision service or the agent; repeat to include several.
        #[arg(long = "conversation-turn")]
        conversation_turns: Vec<String>,
        #[arg(long)]
        conversation_revision: Option<i64>,
        /// Fingerprint of the target used by the discussion classifier.
        #[arg(long)]
        conversation_target: Option<String>,
    },
    /// Submit an ACTIVE Job for review once all non-cancelled Tasks are DONE.
    Submit(CompletionId),
    /// Record human acceptance of a Job awaiting review.
    Approve { id: String },
    /// Return a Job awaiting review to ACTIVE, preserving its Tasks.
    Reject(Reason),
    /// Delete the Job, its Tasks, and their Plan documents.
    Delete { id: String },
    /// Create a Job with a title and acceptance goal in the selected Project.
    Create {
        #[arg(long)]
        issue: Option<String>,
        /// Revision read from the selected Issue before association.
        #[arg(long, requires = "issue")]
        issue_revision: Option<i64>,
        /// Requirement hash read from the selected Issue before association.
        #[arg(long, requires = "issue")]
        issue_content_hash: Option<String>,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        title: String,
        #[arg(long, default_value = "")]
        goal: String,
        /// Original user prompt, preserved verbatim in the Job document.
        #[arg(long, default_value = "")]
        prompt: String,
        /// Related session turns selected by the decision service or the agent; repeat to include several.
        #[arg(long = "conversation-turn")]
        conversation_turns: Vec<String>,
        #[arg(long)]
        conversation_revision: Option<i64>,
        /// Fingerprint of the target used by the discussion classifier.
        #[arg(long)]
        conversation_target: Option<String>,
        #[arg(long, value_parser = ["required", "none"], default_value = "required")]
        review_policy: String,
    },
    /// Change a Job's display name, title, acceptance goal, or original prompt.
    Update {
        id: String,
        #[arg(long, conflicts_with = "unlink_issue")]
        issue: Option<String>,
        /// Revision read from the selected Issue before association.
        #[arg(long, requires = "issue")]
        issue_revision: Option<i64>,
        /// Requirement hash read from the selected Issue before association.
        #[arg(long, requires = "issue")]
        issue_content_hash: Option<String>,
        #[arg(long)]
        unlink_issue: bool,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        goal: Option<String>,
        /// Replace the original user prompt; an empty string clears it.
        #[arg(long)]
        prompt: Option<String>,
        #[arg(long, value_parser = ["required", "none"])]
        review_policy: Option<String>,
    },
    /// List Jobs, optionally filtered by Project, status, or date.
    List(JobList),
    /// Show a Job's goal, status, and lifecycle metadata.
    Show { id: String },
    /// Cancel a Job and its unfinished Tasks after their leases have been released.
    Cancel { id: String },
    /// Archive a closed Job and move its document to the archive.
    Archive { id: String },
    /// Restore an archived Job document without changing its completion status.
    Unarchive { id: String },
}

#[derive(Args, serde::Deserialize)]
struct Reason {
    id: String,
    #[arg(long)]
    reason: String,
}
#[derive(Args, serde::Deserialize)]
struct TaskId {
    id: String,
}
#[derive(Args, serde::Deserialize)]
struct CompletionId {
    id: String,
    /// Apply a provider completion decision atomically with this transition.
    #[arg(long, value_parser = ["required", "none"], requires = "expect_job_revision")]
    review_policy: Option<String>,
    /// Reject a decision based on an outdated Job snapshot.
    #[arg(long, requires = "review_policy")]
    expect_job_revision: Option<i64>,
}
impl CompletionId {
    fn request(&self, command: &str, entity: &str) -> Value {
        let mut request = json!({"command":command, entity:&self.id});
        if let Some(policy) = &self.review_policy {
            request["completion_policy"] = json!(policy);
            request["expected_job_revision"] = json!(self.expect_job_revision);
        }
        request
    }
}
#[derive(Subcommand, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
enum TaskCommand {
    /// Add a Task to a Job and create its note without publishing a Plan.
    Add {
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        job: String,
        #[arg(long)]
        title: String,
        /// ID of an existing prerequisite Task (repeat for multiple prerequisites).
        #[arg(long = "dependency", value_name = "TASK_ID")]
        dependencies: Vec<String>,
    },
    /// Change a Task's display name, title, or board position.
    Update {
        id: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        position: Option<i64>,
    },
    /// List Tasks, optionally filtered by Job, Project, status, or readiness.
    List {
        #[arg(long)]
        job: Option<String>,
        #[arg(long)]
        ready: bool,
        #[arg(long)]
        status: Option<String>,
    },
    /// Show a Task's status, dependencies, Plan reference, and current lease.
    Show(TaskId),
    /// Add a prerequisite Task in the same Project before execution has started.
    Depend { id: String, dependency: String },
    /// Remove a prerequisite Task before execution has started.
    Undepend { id: String, dependency: String },
    /// Acquire a planning lease using --executor and --session.
    Claim(TaskId),
    /// Begin execution with the current lease, a published Plan, and DONE prerequisites.
    Start(TaskId),
    /// Renew a Task lease using its owning session and lease token.
    Heartbeat(TaskId),
    /// Release ownership and mark the Task BLOCKED with a handoff reason.
    Release(Reason),
    /// Mark a Task BLOCKED with a reason and release its lease.
    Block(Reason),
    /// Mark a Task `WAITING_USER` with a reason and release its lease.
    Wait(Reason),
    /// Mark a Task FAILED with a reason and release its lease.
    Fail(Reason),
    /// Mark an EXECUTING Task DONE and release its lease.
    Done(CompletionId),
    /// Cancel a Task and release its lease.
    Cancel(CompletionId),
    /// Return a FAILED Task to TODO so it can be claimed again.
    Retry(TaskId),
    /// Return a DONE or CANCELLED Task to TODO so it can be claimed again.
    Reopen(TaskId),
}
#[derive(Args, serde::Deserialize)]
struct PlanBody {
    task: String,
    #[arg(
        long,
        required_unless_present = "file",
        conflicts_with = "file",
        allow_hyphen_values = true
    )]
    body: Option<String>,
    #[arg(long, value_hint = clap::ValueHint::FilePath)]
    file: Option<PathBuf>,
}
#[derive(Subcommand, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
enum PlanCommand {
    /// Publish a Plan from --body or --file while holding the Task lease.
    Create(PlanBody),
    /// Replace the Plan body in the same Task note while holding its lease.
    Revise(PlanBody),
    /// Show the current Plan's metadata and absolute file path for a Task.
    Show { task: String },
}
#[derive(Args, serde::Deserialize)]
struct EventMaintenanceArgs {
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(i64).range(1..=36500))]
    retain_days: i64,
    /// Also delete events older than the retention period.
    #[arg(long)]
    prune: bool,
    /// Apply the previewed policy instead of reporting candidates only.
    #[arg(long)]
    apply: bool,
    /// Reclaim freed database pages after applying maintenance.
    #[arg(long, requires = "apply")]
    vacuum: bool,
}

#[derive(Args, serde::Deserialize)]
struct EventPolicyArgs {
    #[arg(long)]
    enabled: Option<bool>,
    #[arg(long, value_parser = clap::value_parser!(i64).range(1..=36500))]
    retain_days: Option<i64>,
    #[arg(long, value_parser = clap::value_parser!(i64).range(60..=31_536_000))]
    interval_seconds: Option<i64>,
}

#[derive(Subcommand, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
enum EventCommand {
    /// Drain pending maintenance in a detached Taskix process.
    #[command(hide = true)]
    #[serde(skip)]
    Worker {
        #[arg(long)]
        database: PathBuf,
    },
    /// Inspect or configure automatic Taskix-owned event retention.
    Policy(EventPolicyArgs),
    /// Preview historical payload compaction and optional age-based pruning.
    Maintain(EventMaintenanceArgs),
    /// List events after a sequence cursor, optionally filtered by Job and limited in count.
    List {
        #[arg(long)]
        job: Option<String>,
        #[arg(long, default_value_t = 0)]
        after: i64,
        #[arg(long, default_value_t = 100)]
        limit: i64,
    },
}
#[derive(Subcommand, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
enum HookCommand {
    /// Record visible user/assistant messages from a JSON array in the session Job.
    Record {
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        job: Option<String>,
    },
    /// Acknowledge turn completion without starting new work.
    Stop,
    /// Recover the session's Tasks blocked by interruption or lease expiry into planning.
    SessionStart,
    /// Submit staged Memory sources before compacting the current session.
    PreCompact,
    /// Submit staged Memory sources and release active Task leases.
    SessionEnd,
    /// Release an interrupted session's Task leases while preserving its Plans.
    Interrupt,
    /// Renew all active Task leases owned by the session.
    Heartbeat,
}

fn completion_command() -> clap::Command {
    // clap_complete includes hidden subcommands in suggestions; expose only the public event API.
    Cli::command().mut_subcommand("event", |event| {
        clap::Command::new("event")
            .about(event.get_about().cloned().unwrap_or_default())
            .subcommand_required(true)
            .arg_required_else_help(true)
            .subcommands(
                event
                    .get_subcommands()
                    .filter(|command| !command.is_hide_set())
                    .cloned(),
            )
    })
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if !cli.uses_service()
        && !matches!(
            cli.command,
            Command::Env { .. } | Command::Completions { .. }
        )
    {
        match cli
            .config_path()
            .and_then(|path| agentix_task::environment::bootstrap(&path, "taskix"))
        {
            Ok(()) => {}
            Err(error) => {
                eprintln!("taskix: {error:#}");
                return ExitCode::FAILURE;
            }
        }
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("create Taskix runtime")
        .block_on(main_async(cli))
}

async fn main_async(cli: Cli) -> ExitCode {
    if let Command::Completions { shell } = &cli.command {
        cli_completions::generate(*shell, completion_command());
        return ExitCode::SUCCESS;
    }
    if let Command::Env { shell } = &cli.command {
        let result = (|| -> Result<String> {
            ensure!(
                !cli.json,
                "env emits a shell script and cannot be used with --json"
            );
            agentix_task::environment::export(
                &agentix_task::environment::path(&cli.config_path()?, "taskix")?,
                shell.as_deref(),
            )
        })();
        return match result {
            Ok(script) => {
                print!("{script}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("taskix: {error:#}");
                ExitCode::FAILURE
            }
        };
    }
    match run(&cli).await {
        Ok(value) => {
            if cli.json {
                println!("{value}");
            } else {
                if let Command::Routing {
                    action:
                        RoutingCommand::Metrics {
                            action: metrics::MetricsCommand::Report { details },
                        },
                } = &cli.command
                {
                    metrics::print_report(&value["result"], *details);
                } else if matches!(&cli.command, Command::Setup { target: None, .. })
                    || matches!(
                        &cli.command,
                        Command::Setup {
                            target: Some(t),
                            ..
                        } if !matches!(t, setup::SetupTarget::Obsidian)
                    )
                {
                    setup::print_human(&value["result"]);
                } else {
                    print_human(&value["result"]);
                }
                if let Some(warning) = value["projection_pending"].as_str() {
                    eprintln!("projection pending: {warning}");
                }
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            let message = format!("{error:#}");
            if cli.json {
                println!(
                    "{}",
                    json!({"schema_version":1,"ok":false,"error":{"code":error_code(&message),"message":message}})
                );
            } else {
                eprintln!("taskix: {message}");
            }
            ExitCode::FAILURE
        }
    }
}

fn error_code(message: &str) -> &str {
    if message.contains("conflict:") {
        "conflict"
    } else if message.contains("not_found:") {
        "not_found"
    } else {
        "invalid_or_failed"
    }
}
fn response(result: Value) -> Value {
    let mut envelope = json!({"schema_version":1,"ok":true});
    envelope["result"] = result;
    envelope
}
fn print_human(value: &Value) {
    if let (Some(retained), Some(removed)) =
        (value["retained_id"].as_str(), value["removed_id"].as_str())
    {
        println!(
            "Retained Project: {retained}\nRemoved Project: {removed}\nRoot: {}\nObsidian directory: {}",
            value["root"].as_str().unwrap_or(""),
            value["document_directory"].as_str().unwrap_or("")
        );
    } else if let Some(items) = value.as_array() {
        for item in items {
            print_human(item);
        }
    } else if let (Some(id), Some(title)) = (
        value["id"].as_str(),
        value["title"].as_str().or_else(|| value["name"].as_str()),
    ) {
        println!("{id}  {}  {title}", value["status"].as_str().unwrap_or(""));
    } else {
        println!(
            "{}",
            serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
        );
    }
}

impl Cli {
    fn uses_service(&self) -> bool {
        !self.offline
            && !matches!(
                self.command,
                Command::Init(_)
                    | Command::Setup { .. }
                    | Command::Env { .. }
                    | Command::Completions { .. }
                    | Command::Serve
                    | Command::Status
                    | Command::Doctor
                    | Command::Reload
                    | Command::Routing {
                        action: RoutingCommand::Metrics { .. }
                    }
                    | Command::Event {
                        action: EventCommand::Worker { .. }
                    }
            )
    }

    fn cwd(&self) -> Result<PathBuf> {
        if let Some(path) = &self.request_cwd {
            Ok(path.clone())
        } else {
            Ok(std::env::current_dir()?)
        }
    }

    fn resolve_path(&self, path: &std::path::Path) -> Result<PathBuf> {
        Ok(self.cwd()?.join(expand_home(path)?))
    }

    fn config_path(&self) -> Result<PathBuf> {
        let path = self
            .config
            .clone()
            .or_else(|| std::env::var_os("TASKIX_CONFIG").map(PathBuf::from));
        path.map_or_else(Config::default_path, |p| expand_home(&p))
    }
    fn options(&self) -> WriteOptions {
        WriteOptions {
            actor_ref: self.executor.clone().unwrap_or_else(|| self.actor.clone()),
            session_ref: self.session.clone(),
            delegated_by: self.delegated_by.clone(),
            lease_token: self.lease_token.clone(),
            expected_revision: self.expect_revision,
            idempotency_key: self.idempotency_key.clone(),
        }
    }
}

async fn run(cli: &Cli) -> Result<Value> {
    if cli.uses_service() {
        #[cfg(any(unix, windows))]
        return service::forward(cli).await;
        #[cfg(not(any(unix, windows)))]
        bail!("Taskix service commands require Unix or Windows");
    }
    if let Command::Project {
        action: ProjectCommand::Check { path },
    } = &cli.command
    {
        let tracking = agentix_task::TrackingConfig::load(&cli.config_path()?)?.check(path)?;
        return Ok(response(json!({"tracking": tracking})));
    }
    if automatically_tracks(cli) {
        let config = agentix_task::TrackingConfig::load(&cli.config_path()?)?;
        if let Some(result) = excluded_context(cli, &config)? {
            return Ok(result);
        }
    }
    run_command(cli).await
}

fn automatically_tracks(cli: &Cli) -> bool {
    matches!(&cli.command, Command::Context { task: None, job: None } if cli.project.is_none())
        || matches!(
            &cli.command,
            Command::Routing {
                action: RoutingCommand::Snapshot
            } | Command::Hook {
                action: HookCommand::Record { .. }
            }
        )
}

fn excluded_context(cli: &Cli, config: &agentix_task::TrackingConfig) -> Result<Option<Value>> {
    if automatically_tracks(cli) {
        let tracking = config.check(&cli.cwd()?)?;
        if !tracking.enabled {
            return Ok(Some(response(
                json!({"tracking":tracking,"project_id":null,"job_id":null,"task_id":null,"lease":null}),
            )));
        }
    }
    Ok(None)
}

async fn run_command(cli: &Cli) -> Result<Value> {
    if matches!(cli.command, Command::Serve | Command::Reload) {
        #[cfg(any(unix, windows))]
        return Ok(response(match cli.command {
            Command::Serve => service::serve(cli).await?,
            Command::Reload => service::reload(cli).await?,
            _ => unreachable!(),
        }));
        #[cfg(not(any(unix, windows)))]
        bail!("service commands require Unix or Windows");
    }
    if matches!(cli.command, Command::Doctor | Command::Status) {
        #[cfg(any(unix, windows))]
        return Ok(response(
            service::diagnostics(cli, matches!(cli.command, Command::Doctor)).await?,
        ));
        #[cfg(not(any(unix, windows)))]
        bail!("service commands require Unix or Windows");
    }
    if let Command::Memory { action } = &cli.command {
        #[cfg(any(unix, windows))]
        return Ok(response(memory::run(cli, action).await?));
        #[cfg(not(any(unix, windows)))]
        {
            let _ = action;
            bail!("memory commands require Unix or Windows");
        }
    }
    if let Command::Event {
        action: EventCommand::Worker { database },
    } = &cli.command
    {
        let store = agentix_task::Store::open(database).await?;
        store.set_background_maintenance(false);
        store.run_event_maintenance().await?;
        return Ok(response(json!({"maintained":true})));
    }
    if let Command::Routing {
        action: RoutingCommand::Metrics { action },
    } = &cli.command
    {
        return Ok(response(metrics::run(action).await?));
    }
    run_task_command(cli).await
}

async fn run_task_command(cli: &Cli) -> Result<Value> {
    if let Command::Init(init) = &cli.command {
        return initialize(cli, init).await;
    }
    if let Command::Setup {
        target,
        no_reload,
        git_ref,
        uninstall,
    } = &cli.command
    {
        let path = cli.config_path()?;
        return Ok(response(
            setup::run(*target, &path, *no_reload, git_ref.clone(), *uninstall).await?,
        ));
    }
    let config = Config::load(&cli.config_path()?)?;
    if matches!(
        &cli.command,
        Command::Obsidian {
            action: ObsidianCommand::Connection
        }
    ) {
        return Ok(response(
            json!({"protocol_version":1,"documents":config.documents}),
        ));
    }
    let service = Service::open(config).await?;
    service.store().set_background_maintenance(false);
    let result = dispatch_task_command(cli, &service).await;
    match service.store().maintenance_requested().await {
        Ok(true) => {
            if let Err(error) = spawn_maintenance(&service) {
                eprintln!("taskix: maintenance launch will retry: {error}");
            }
        }
        Err(error) => eprintln!("taskix: maintenance check will retry: {error}"),
        Ok(false) => {}
    }
    result
}

fn spawn_maintenance(service: &Service) -> Result<()> {
    use std::process::{Command, Stdio};
    if service.store().try_maintenance_lock()?.is_none() {
        return Ok(());
    }
    let database = std::fs::canonicalize(&service.config().storage.path)?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(database.with_extension("maintenance.log"))?;
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg("event")
        .arg("worker")
        .arg("--database")
        .arg(database)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn redact_assignment_lease(cli: &Cli, lease: &mut Value) {
    // Coordinators and siblings inspect the assignment without inheriting its lease.
    if lease["delegated_by"]
        .as_str()
        .is_some_and(|s| s.starts_with("job:"))
        && (lease["session_ref"].as_str() != cli.session.as_deref()
            || lease["executor_ref"].as_str() != cli.executor.as_deref())
        && let Some(lease) = lease.as_object_mut()
    {
        lease.remove("token");
    }
}

async fn show_task(cli: &Cli, service: &Service, id: &str) -> Result<Value> {
    let mut task = service.store().task_result(id).await?;
    redact_assignment_lease(cli, &mut task["lease"]);
    Ok(response(task))
}

async fn dispatch_task_command(cli: &Cli, service: &Service) -> Result<Value> {
    // Point reads must not load all entities through global lease maintenance.
    match &cli.command {
        Command::Task {
            action: TaskCommand::Show(args),
        } => {
            return show_task(cli, service, &args.id).await;
        }
        Command::Obsidian {
            action: ObsidianCommand::Show { id },
        } => {
            return Ok(response(service.obsidian_note(id).await?));
        }
        Command::Obsidian {
            action: ObsidianCommand::Sync { id },
        } => {
            service.sync_delivery_document(id).await?;
            return Ok(response(service.obsidian_note(id).await?));
        }
        Command::Event {
            action: EventCommand::Policy(args),
        } => {
            ensure!(
                cli.project.is_none(),
                "invalid: event policy applies to the whole database"
            );
            return Ok(response(
                service
                    .store()
                    .event_policy(args.enabled, args.retain_days, args.interval_seconds)
                    .await?,
            ));
        }
        Command::Event {
            action: EventCommand::Maintain(args),
        } => {
            ensure!(
                cli.project.is_none(),
                "invalid: event maintenance applies to the whole database; --project is not supported"
            );
            return maintain_events(service, args).await;
        }
        _ => (),
    }
    service.store().reap_expired().await?;
    match &cli.command {
        Command::Conversation { action } => conversation(cli, service, action).await,
        Command::Issue { action } => issues::issue(cli, service, action).await,
        Command::Milestone { action } => issues::milestone(cli, service, action).await,
        Command::Sync { pending } => {
            if *pending {
                service.sync_pending_documents().await?;
            } else {
                service.sync().await?;
            }
            memory::project_merge::sync(&cli.config_path()?, service).await?;
            Ok(response(json!({"synced":true})))
        }
        Command::Project { action } => project(cli, service, action).await,
        Command::Job { action } => job(cli, service, action).await,
        Command::Task { action } => task(cli, service, action).await,
        Command::Plan { action } => plan(cli, service, action).await,
        Command::Event {
            action: EventCommand::List { job, after, limit },
        } => list_events(service, job.as_deref(), *after, *limit).await,
        Command::Context { task, job } => {
            context(cli, service, task.as_deref(), job.as_deref()).await
        }
        Command::Routing { action } => routing(cli, service, action).await,
        Command::Hook { action } => hook(cli, service, action).await,
        Command::Obsidian {
            action: ObsidianCommand::Snapshot,
        } => Ok(response(service.obsidian_snapshot().await?)),
        Command::Doctor
        | Command::Status
        | Command::Serve
        | Command::Reload
        | Command::Memory { .. }
        | Command::Event {
            action:
                EventCommand::Maintain(_) | EventCommand::Policy(_) | EventCommand::Worker { .. },
        }
        | Command::Init(_)
        | Command::Setup { .. }
        | Command::Env { .. }
        | Command::Completions { .. }
        | Command::Obsidian { .. } => unreachable!(),
    }
}

async fn list_events(
    service: &Service,
    job: Option<&str>,
    after: i64,
    limit: i64,
) -> Result<Value> {
    let events = service.store().events(job, after, limit).await?;
    let policy = service.store().event_policy(None, None, None).await?;
    let pruned = policy["pruned_through"].as_i64().unwrap_or(0);
    let next = events.last().map_or(after.max(pruned), |e| e.sequence);
    Ok(response(
        json!({"events":events,"next_cursor":next,"pruned_through":pruned,"history_truncated":after < pruned}),
    ))
}

async fn doctor(service: &Service) -> Result<Value> {
    let state = service.store().snapshot().await?;
    let mut missing = Vec::new();
    for plan in &state.plans {
        if !service
            .config()
            .document_path(std::path::Path::new(&plan.path))?
            .is_file()
        {
            missing.push(plan.path.clone());
        }
    }
    let sequence = service.store().latest_sequence().await?;
    let rendered = service
        .store()
        .metadata("sequence")
        .await?
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let healthy = missing.is_empty()
        && rendered >= sequence
        && !service.store().has_pending_documents().await?;
    Ok(response(
        json!({"healthy":healthy,"missing_plans":missing,"sequence":sequence,"rendered_sequence":rendered,"documents":service.config().documents}),
    ))
}

async fn maintain_events(service: &Service, args: &EventMaintenanceArgs) -> Result<Value> {
    let mut result = service
        .store()
        .maintain_events(args.retain_days, args.prune, args.apply)
        .await?;
    if args.vacuum {
        service.store().vacuum_events().await?;
    }
    result["vacuumed"] = json!(args.vacuum);
    Ok(response(result))
}

async fn conversation(cli: &Cli, service: &Service, action: &ConversationCommand) -> Result<Value> {
    let session = cli
        .session
        .as_deref()
        .context("conversation requires --session")?;
    match action {
        ConversationCommand::List { after, limit, full } => Ok(response(if *full {
            service.store().discussion_list(session, *after, *limit).await?
        } else {
            service.store().discussion_index(session, *after, *limit).await?
        })),
        ConversationCommand::Show { turn } => Ok(response(service.store().discussion_show(session, turn).await?)),
        ConversationCommand::Attach { job, turns, conversation_revision } => mutate(cli, service, json!({"command":"conversation.attach","job":job,"conversation_turns":turns,"conversation_revision":conversation_revision})).await,
    }
}

async fn routing(cli: &Cli, service: &Service, action: &RoutingCommand) -> Result<Value> {
    Ok(response(match action {
        RoutingCommand::Metrics { .. } => unreachable!(),
        RoutingCommand::Snapshot => {
            service
                .routing_snapshot(
                    cli.session
                        .as_deref()
                        .context("routing snapshot requires --session")?,
                    &cli.cwd()?,
                    cli.project.as_deref(),
                    cli.options(),
                )
                .await?
        }
        RoutingCommand::Candidates { project_id } => {
            service.store().routing_candidates(project_id).await?
        }
        RoutingCommand::Revision { job_id } => service.store().routing_revision(job_id).await?,
    }))
}

async fn initialize(cli: &Cli, init: &Init) -> Result<Value> {
    let path = cli.config_path()?;
    ensure!(!path.exists(), "config already exists: {}", path.display());
    let config = Config {
        tracking: agentix_task::TrackingConfig::default(),
        schema_version: 1,
        storage: StorageConfig {
            path: expand_home(
                &init
                    .database
                    .clone()
                    .unwrap_or_else(|| PathBuf::from("~/.local/share/taskix/tasks.sqlite3")),
            )?,
        },
        documents: DocumentConfig {
            root: expand_home(&init.root)?,
            directory: init.directory.clone(),
            archive_directory: "Archived Projects".into(),
        },
    };
    config.validate()?;
    let service = Service::open(config.clone()).await?;
    service.sync().await?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?
        .write_all(toml::to_string_pretty(&config)?.as_bytes())?;
    Ok(response(
        json!({"config":path,"database":config.storage.path,"documents":config.output_dir()}),
    ))
}

async fn mutate(cli: &Cli, service: &Service, request: Value) -> Result<Value> {
    let outcome = service.execute(request, cli.options()).await?;
    Ok(mutation_response(&outcome))
}

fn mutation_response(outcome: &agentix_task::Outcome) -> Value {
    json!({"schema_version":1,"ok":true,"result":outcome.result,"sequence":outcome.sequence,"projection_pending":outcome.projection_pending})
}

async fn project(cli: &Cli, service: &Service, action: &ProjectCommand) -> Result<Value> {
    match action {
        ProjectCommand::Check { .. } => unreachable!("policy check is handled before storage"),
        ProjectCommand::Delete { id } => {
            mutate(
                cli,
                service,
                json!({"command":"project.delete","project":id}),
            )
            .await
        }
        ProjectCommand::Register { name, root } => {
            let root = root
                .as_deref()
                .map_or_else(|| cli.cwd(), |path| cli.resolve_path(path))?;
            let (root, remote) = git_identity(&root)?;
            let name = name
                .clone()
                .or_else(|| root.file_name().map(|n| n.to_string_lossy().into_owned()))
                .context("project name required")?;
            mutate(
                cli,
                service,
                json!({"command":"project.register","name":name,"root":root,"remote":remote}),
            )
            .await
        }
        ProjectCommand::Mv { id, root, remote } => {
            let root = root
                .as_deref()
                .map_or_else(|| cli.cwd(), |path| cli.resolve_path(path))?;
            let (root, discovered_remote) = git_identity(&root)?;
            let remote = remote.clone().or(discovered_remote);
            mutate(
                cli,
                service,
                json!({"command":"project.move","project":id,"root":root,"remote":remote}),
            )
            .await
        }
        ProjectCommand::Merge {
            first,
            second,
            second_revision,
        } => {
            let result = mutate(cli, service, json!({"command":"project.merge","project":first,"source":second,"source_revision":second_revision})).await?;
            memory::project_merge::sync(&cli.config_path()?, service)
                .await
                .context("Project merged; retry pending Memory migration with taskix sync")?;
            Ok(result)
        }
        ProjectCommand::List { archived } => Ok(response(json!(
            service
                .store()
                .projects()
                .await?
                .into_iter()
                .filter(|p| p.archived_at.is_some() == *archived)
                .collect::<Vec<_>>()
        ))),
        ProjectCommand::Archive { id } => {
            mutate(
                cli,
                service,
                json!({"command":"project.archive","project":id}),
            )
            .await
        }
        ProjectCommand::Unarchive { id } => {
            mutate(
                cli,
                service,
                json!({"command":"project.unarchive","project":id}),
            )
            .await
        }
        ProjectCommand::Show { id } => {
            Ok(response(json!(service.store().project_result(id).await?)))
        }
    }
}

async fn resolve_project(cli: &Cli, service: &Service) -> Result<String> {
    if let Some(id) = &cli.project {
        return Ok(service.store().project_result(id).await?.id);
    }
    let directory = ProjectDirectory::discover(&cli.cwd()?)?;
    service
        .ensure_directory_project(&directory)
        .await?
        .map(|p| p.id)
        .context("register this project first with taskix project register, or specify --project")
}

#[allow(clippy::too_many_lines)] // Keep the CLI-to-domain Job contract visible in one dispatch.
async fn job(cli: &Cli, service: &Service, action: &JobCommand) -> Result<Value> {
    match action {
        JobCommand::Followup {
            id,
            issue,
            issue_revision,
            issue_content_hash,
            prompt,
            conversation_turns,
            conversation_revision,
            conversation_target,
        } => {
            let mut request = json!({"command":"job.followup","job":id,"prompt":prompt,"conversation_turns":conversation_turns,"conversation_revision":conversation_revision,"conversation_target":conversation_target});
            request["issue_revision"] = json!(issue_revision);
            request["issue_content_hash"] = json!(issue_content_hash);
            if let Some(issue) = issue {
                request["issue"] = json!(issue);
            }
            mutate(cli, service, request).await
        }
        JobCommand::Submit(args) => mutate(cli, service, args.request("job.submit", "job")).await,
        JobCommand::Approve { id } => {
            mutate(cli, service, json!({"command":"job.approve","job":id})).await
        }
        JobCommand::Reject(args) => {
            mutate(
                cli,
                service,
                json!({"command":"job.reject","job":args.id,"reason":args.reason}),
            )
            .await
        }
        JobCommand::Delete { id } => {
            mutate(cli, service, json!({"command":"job.delete","job":id})).await
        }
        JobCommand::Create {
            issue,
            issue_revision,
            issue_content_hash,
            conversation_turns,
            conversation_revision,
            conversation_target,
            title,
            goal,
            name,
            prompt,
            review_policy,
        } => {
            let project = resolve_project(cli, service).await?;
            mutate(
                cli,
                service,
                json!({"command":"job.create","project":project,"title":title,"goal":goal,"name":name,"prompt":prompt,"issue":issue,"issue_revision":issue_revision,"issue_content_hash":issue_content_hash,"review_policy":review_policy,"conversation_turns":conversation_turns,"conversation_revision":conversation_revision,"conversation_target":conversation_target}),
            )
            .await
        }
        JobCommand::Update {
            id,
            issue,
            issue_revision,
            issue_content_hash,
            unlink_issue,
            title,
            goal,
            name,
            prompt,
            review_policy,
        } => {
            let mut request = json!({"command":"job.update","job":id});
            request["issue_revision"] = json!(issue_revision);
            request["issue_content_hash"] = json!(issue_content_hash);
            if let Some(issue) = issue {
                request["issue"] = json!(issue);
            }
            if *unlink_issue {
                request["issue"] = Value::Null;
            }
            if let Some(review_policy) = review_policy {
                request["review_policy"] = json!(review_policy);
            }
            if let Some(name) = name {
                request["name"] = json!(name);
            }
            if let Some(title) = title {
                request["title"] = json!(title);
            }
            if let Some(prompt) = prompt {
                request["prompt"] = json!(prompt);
            }
            if let Some(goal) = goal {
                request["goal"] = json!(goal);
            }
            mutate(cli, service, request).await
        }
        JobCommand::List(filters) => list_jobs(cli, service, filters).await,
        JobCommand::Show { id } => Ok(response(json!(service.store().job_record(id).await?))),
        JobCommand::Cancel { id } => {
            mutate(cli, service, json!({"command":"job.cancel","job":id})).await
        }
        JobCommand::Archive { id } => {
            mutate(cli, service, json!({"command":"job.archive","job":id})).await
        }
        JobCommand::Unarchive { id } => {
            mutate(cli, service, json!({"command":"job.unarchive","job":id})).await
        }
    }
}

async fn list_jobs(cli: &Cli, service: &Service, filters: &JobList) -> Result<Value> {
    let from = filters.created_from.as_ref().map(|s| date(s)).transpose()?;
    let to = filters.created_to.as_ref().map(|s| date(s)).transpose()?;
    if let Some(period) = &filters.period {
        ensure!(
            period.len() == 7 && date(&format!("{period}-01")).is_ok(),
            "period must be YYYY-MM"
        );
    }
    let (archived_from, archived_before) = if let Some(period) = &filters.period {
        let start = date(&format!("{period}-01"))?;
        let day = time::OffsetDateTime::from_unix_timestamp(start)?;
        // Preserve the existing unpadded-year formatting for early dates.
        let days = if format_date(start).starts_with(period) {
            i64::from(time::util::days_in_month(day.month(), day.year()))
        } else {
            0
        };
        (Some(start), Some(start + days * 86400))
    } else {
        (None, None)
    };
    let filter = agentix_task::JobFilter {
        issue_id: filters.issue.clone(),
        unassociated: filters.unassociated,
        status: if filters.active {
            Some(JobStatus::Active)
        } else if filters.pending_review {
            Some(JobStatus::PendingReview)
        } else if filters.completed {
            Some(JobStatus::Completed)
        } else {
            None
        },
        archived: if filters.active || filters.pending_review {
            Some(false)
        } else if filters.archived {
            Some(true)
        } else {
            None
        },
        created_from: from,
        created_before: to.map(|timestamp| timestamp + 86400),
        archived_from,
        archived_before,
        limit: filters.limit,
    };
    let jobs = service
        .store()
        .filtered_jobs(cli.project.as_deref(), &filter)
        .await?;
    Ok(response(json!(jobs)))
}

fn task_add_request(action: &TaskCommand) -> Result<Value> {
    let TaskCommand::Add {
        job,
        title,
        name,
        dependencies,
    } = action
    else {
        anyhow::bail!("expected task.add");
    };
    let mut request = json!({"command":"task.add","job":job,"title":title,"name":name});
    if !dependencies.is_empty() {
        request["dependencies"] = json!(dependencies);
    }
    Ok(request)
}

async fn task(cli: &Cli, service: &Service, action: &TaskCommand) -> Result<Value> {
    let request = match action {
        TaskCommand::Add { .. } => task_add_request(action)?,
        TaskCommand::Update {
            id,
            name,
            title,
            position,
        } => {
            let mut r = json!({"command":"task.update","task":id});
            if let Some(name) = name {
                r["name"] = json!(name);
            }
            if let Some(t) = title {
                r["title"] = json!(t);
            }
            if let Some(p) = position {
                r["position"] = json!(p);
            }
            r
        }
        TaskCommand::List { job, ready, status } => {
            let tasks = service
                .store()
                .tasks(
                    job.as_deref(),
                    cli.project.as_deref(),
                    status.as_deref(),
                    *ready,
                )
                .await?;
            return Ok(response(json!(tasks)));
        }
        TaskCommand::Show(args) => {
            return show_task(cli, service, &args.id).await;
        }
        TaskCommand::Depend { id, dependency } => {
            json!({"command":"task.depend","task":id,"dependency":dependency})
        }
        TaskCommand::Undepend { id, dependency } => {
            json!({"command":"task.undepend","task":id,"dependency":dependency})
        }
        TaskCommand::Claim(args) => {
            json!({"command":"task.claim","task":args.id,"executor":cli.executor.as_ref().context("claim requires --executor")?,"session":cli.session.as_ref().context("claim requires --session")?,"delegated_by":cli.delegated_by})
        }
        TaskCommand::Heartbeat(args) => json!({"command":"task.heartbeat","task":args.id}),
        TaskCommand::Start(args) => json!({"command":"task.start","task":args.id}),
        TaskCommand::Done(args) => args.request("task.done", "task"),
        TaskCommand::Cancel(args) => args.request("task.cancel", "task"),
        TaskCommand::Retry(args) => json!({"command":"task.retry","task":args.id}),
        TaskCommand::Reopen(args) => json!({"command":"task.reopen","task":args.id}),
        TaskCommand::Block(args) => {
            json!({"command":"task.block","task":args.id,"reason":args.reason})
        }
        TaskCommand::Wait(args) => {
            json!({"command":"task.wait","task":args.id,"reason":args.reason})
        }
        TaskCommand::Fail(args) => {
            json!({"command":"task.fail","task":args.id,"reason":args.reason})
        }
        TaskCommand::Release(args) => {
            json!({"command":"task.release","task":args.id,"reason":args.reason})
        }
    };
    mutate(cli, service, request).await
}

async fn plan(cli: &Cli, service: &Service, action: &PlanCommand) -> Result<Value> {
    let (command, args) = match action {
        PlanCommand::Create(args) => ("plan.create", args),
        PlanCommand::Revise(args) => ("plan.revise", args),
        PlanCommand::Show { task } => return Ok(response(service.plan(task).await?)),
    };
    let body = match (&args.body, &args.file) {
        (Some(body), _) => body.clone(),
        (_, Some(path)) => tokio::fs::read_to_string(cli.resolve_path(path)?)
            .await
            .context("Could not read the Plan file. Supply an existing file or provide the Plan body directly")?,
        _ => bail!("Plan body is required"),
    };
    mutate(
        cli,
        service,
        json!({"command":command,"task":args.task,"body":body}),
    )
    .await
}

async fn context(
    cli: &Cli,
    service: &Service,
    task: Option<&str>,
    job: Option<&str>,
) -> Result<Value> {
    if !service.defers_projections() && service.store().has_pending_documents().await? {
        service.sync_pending_documents().await?;
    }
    let mut directory = None;
    let mut value = context_snapshot(cli, service, task, job, &mut directory).await?;
    if let Some(project) = value["result"]["project_id"].as_str() {
        let candidates = service.store().routing_issues(project).await?;
        value["result"]["issue_candidates"] = candidates["entries"].clone();
        value["result"]["issue_candidates_complete"] = candidates["complete"].clone();
    } else {
        value["result"]["issue_candidates"] = json!([]);
        value["result"]["issue_candidates_complete"] = json!(false);
    }
    if let Some(session) = cli.session.as_deref() {
        let pending = service.store().discussion_index(session, 0, 8).await?;
        value["result"]["discussion"] = pending;
    }
    Ok(value)
}

async fn context_snapshot(
    cli: &Cli,
    service: &Service,
    task: Option<&str>,
    job: Option<&str>,
    directory: &mut Option<ProjectDirectory>,
) -> Result<Value> {
    let state = service
        .store()
        .context_snapshot(task, job, cli.session.as_deref())
        .await?;
    let task = if let Some(id) = task {
        Some(&state.tasks[state.task_index(id)?])
    } else {
        state
            .leases
            .iter()
            .find(|l| cli.session.as_deref() == Some(l.session_ref.as_str()))
            .and_then(|l| state.tasks.iter().find(|t| t.id == l.task_id))
    };
    let job = job
        .map(|id| state.job_index(id).map(|i| &state.jobs[i]))
        .transpose()?
        .or_else(|| task.and_then(|t| state.jobs.iter().find(|j| j.id == t.job_id)));
    let project = if let Some(job) = job {
        Some(state.projects[state.project_index(&job.project_id)?].clone())
    } else if let Some(id) = &cli.project {
        Some(service.store().project_result(id).await?)
    } else {
        if directory.is_none() {
            *directory = Some(ProjectDirectory::discover(&cli.cwd()?)?);
        }
        match service
            .ensure_directory_project(directory.as_ref().unwrap())
            .await?
        {
            Some(project) => Some(project),
            None => {
                service
                    .project_for_session(None, cli.session.as_deref())
                    .await?
            }
        }
    };
    let previous_job = if job.is_none() {
        if let Some((session, project)) = cli.session.as_deref().zip(project.as_ref()) {
            service.store().previous_job(session, &project.id).await?
        } else {
            None
        }
    } else {
        None
    };
    let issue_id = job.and_then(|j| j.issue_id.as_deref());
    let issue = match issue_id {
        Some(id) => service.store().routing_issue(id).await?,
        None => Value::Null,
    };
    let milestone = match issue["milestone_id"].as_str() {
        Some(id) => service.store().routing_milestone(id).await?,
        None => Value::Null,
    };
    let cancellations = match cli.session.as_deref() {
        Some(session) => service.store().issue_cancellations(session).await?,
        None => json!([]),
    };
    let plan = task.and_then(|t| {
        state
            .plans
            .iter()
            .find(|p| Some(&p.id) == t.current_plan.as_ref())
    });
    let mut lease =
        serde_json::to_value(task.and_then(|t| state.leases.iter().find(|l| l.task_id == t.id)))?;
    redact_assignment_lease(cli, &mut lease);
    let plan_path = plan
        .map(|p| {
            service
                .config()
                .document_path(std::path::Path::new(&p.path))
        })
        .transpose()?;
    Ok(response(
        json!({"previous_job":previous_job,"project_id":project.map(|p|p.id),"job_id":job.map(|j|&j.id),"task_id":task.map(|t|&t.id),"task":task,"lease":lease,"plan_path":plan_path,"documents":service.config().documents,"context_owner":"external_agent_team","editable_regions":["Goal","Notes","Plan body"],"issue_id":issue_id,"issue":issue,"milestone":milestone,"issue_cancellations":cancellations}),
    ))
}

async fn hook(cli: &Cli, service: &Service, action: &HookCommand) -> Result<Value> {
    let mut input = String::new();
    if cli.session.is_none() && !std::io::stdin().is_terminal() {
        std::io::stdin().read_to_string(&mut input)?;
    }
    let event: Value = if input.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(&input)?
    };
    let session = cli
        .session
        .as_deref()
        .or_else(|| event["session_id"].as_str())
        .context("hook requires session_id on stdin or --session")?;
    let command = match action {
        HookCommand::Record { file, job } => {
            let capture: Value =
                serde_json::from_slice(&tokio::fs::read(cli.resolve_path(file)?).await?)?;
            let messages = if capture.is_array() {
                &capture
            } else {
                &capture["messages"]
            };
            let mut request =
                json!({"command":"session.record","session":session,"messages":messages});
            if let Some(project) = &cli.project {
                request["project"] = json!(service.store().project_result(project).await?.id);
            } else {
                let directory = ProjectDirectory::discover(&cli.cwd()?)?;
                if let Some(project) = service.project_for_directory(&directory).await? {
                    request["project_hint"] = json!(project.id);
                }
            }
            for key in ["turn_id", "source", "parent_session_id"] {
                if let Some(value) = capture.get(key) {
                    request[key] = value.clone();
                }
            }
            if let Some(planning) = capture.get("planning") {
                request["planning"] = planning.clone();
            }
            if let Some(job) = job {
                request["job"] = json!(job);
            }
            let mut options = cli.options();
            options.session_ref = Some(session.into());
            let outcome = service.execute(request, options).await?;
            return Ok(mutation_response(&outcome));
        }
        // Keep the legacy entrypoint safe for installed plugins that still call it.
        HookCommand::Stop => {
            return Ok(response(
                json!({"claimed":false,"reason":"manual_intake_required"}),
            ));
        }
        HookCommand::SessionStart => "session.start",
        HookCommand::PreCompact => "session.pre-compact",
        HookCommand::SessionEnd => "session.end",
        HookCommand::Interrupt => "session.interrupt",
        HookCommand::Heartbeat => "session.heartbeat",
    };
    mutate(cli, service, json!({"command":command,"session":session})).await
}

fn date(value: &str) -> Result<i64> {
    let format = time::format_description::parse_borrowed::<2>("[year]-[month]-[day]")?;
    Ok(time::Date::parse(value, &format)?
        .midnight()
        .assume_utc()
        .unix_timestamp())
}
fn format_date(timestamp: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp(timestamp)
        .map(|d| format!("{}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day()))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn completion_flags_require_both_policy_and_job_revision() {
        for (entity, action) in [("task", "done"), ("task", "cancel"), ("job", "submit")] {
            assert!(
                Cli::try_parse_from([
                    "taskix",
                    entity,
                    action,
                    "id",
                    "--review-policy",
                    "none",
                    "--expect-job-revision",
                    "7"
                ])
                .is_ok()
            );
            assert!(
                Cli::try_parse_from(["taskix", entity, action, "id", "--review-policy", "none"])
                    .is_err()
            );
            assert!(
                Cli::try_parse_from(["taskix", entity, action, "id", "--expect-job-revision", "7"])
                    .is_err()
            );
        }
    }

    #[test]
    fn cli_reports_build_version() {
        use clap::Parser;

        let Err(version) = super::Cli::try_parse_from(["taskix", "--version"]) else {
            panic!("--version must exit with the version text");
        };
        assert_eq!(version.kind(), clap::error::ErrorKind::DisplayVersion);
        assert_eq!(
            version.to_string(),
            format!("taskix {}\n", env!("AGENTIX_BUILD_VERSION"))
        );
    }

    use super::*;

    async fn previous_job(
        state: &agentix_task::Snapshot,
        session: &str,
        project: &str,
    ) -> Option<Value> {
        use sqlx::Connection;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasks.sqlite3");
        let store = agentix_task::Store::open(&path).await.unwrap();
        let mut conn = sqlx::SqliteConnection::connect_with(
            &sqlx::sqlite::SqliteConnectOptions::new().filename(&path),
        )
        .await
        .unwrap();
        sqlx::query("INSERT INTO projects(id,data) VALUES(?,'{}')")
            .bind(project)
            .execute(&mut conn)
            .await
            .unwrap();
        for job in &state.jobs {
            sqlx::query("INSERT INTO jobs(id,data) VALUES(?,?)")
                .bind(&job.id)
                .bind(json!(job).to_string())
                .execute(&mut conn)
                .await
                .unwrap();
        }
        store.previous_job(session, project).await.unwrap()
    }

    #[tokio::test]
    async fn previous_job_orders_same_second_followups_and_ignores_late_replies() {
        let make_job = |id: &str, created_at: i64| {
            json!({
                "id": id, "project_id": "project", "title": "Work", "goal": "",
                "status": "PENDING_REVIEW", "revision": 1, "created_at": created_at,
                "updated_at": created_at, "document_path": "job.md", "session_id": "session"
            })
        };
        let mut old = make_job("job_001", 1);
        old["followup_session_id"] = json!("session");
        old["followup_at"] = json!(100);
        old["followup_id"] = json!("message_003");
        old["conversation"] = json!([{
            "id": "followup:message_003", "session_id": "session", "role": "user",
            "text": "Supplement", "recorded_at": 100
        }]);
        let mut state: agentix_task::Snapshot = serde_json::from_value(json!({
            "projects": [], "jobs": [old, make_job("job_002", 100)],
            "tasks": [], "plans": [], "leases": []
        }))
        .unwrap();
        assert_eq!(
            previous_job(&state, "session", "project").await.unwrap()["id"],
            "job_001"
        );
        state
            .jobs
            .push(serde_json::from_value(make_job("job_004", 100)).unwrap());
        assert_eq!(
            previous_job(&state, "session", "project").await.unwrap()["id"],
            "job_004"
        );
        state.jobs[0].updated_at = 101;
        state.jobs[0].conversation.push(agentix_task::JobMessage {
            id: "reply_005".into(),
            session_id: "session".into(),
            role: "assistant".into(),
            text: "Late reply".into(),
            recorded_at: 101,
            completed_at_ms: None,
        });
        assert_eq!(
            previous_job(&state, "session", "project").await.unwrap()["id"],
            "job_004"
        );
    }

    #[test]
    fn every_subcommand_has_a_description_in_short_and_long_help() {
        fn check(command: &mut clap::Command, path: &str, missing: &mut Vec<String>) {
            let about = command.get_about().map(ToString::to_string);
            if let Some(about) = about.filter(|text| !text.trim().is_empty()) {
                assert!(
                    command.render_help().to_string().contains(&about),
                    "{path}: description missing from short help"
                );
                assert!(
                    command.render_long_help().to_string().contains(&about),
                    "{path}: description missing from long help"
                );
            } else {
                missing.push(path.to_owned());
            }
            for child in command.get_subcommands_mut() {
                if child.get_name() != "help" {
                    check(child, &format!("{path} {}", child.get_name()), missing);
                }
            }
        }

        let mut missing = Vec::new();
        check(&mut Cli::command(), "taskix", &mut missing);
        assert!(missing.is_empty(), "missing descriptions: {missing:#?}");
    }
}
