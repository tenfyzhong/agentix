use std::process::{Command, Output};

use serde_json::{Value, json};
use tempfile::TempDir;

#[path = "support/projections.rs"]
mod projections;

#[path = "support/issues.rs"]
mod issues;

#[path = "support/job_review.rs"]
mod job_review;

#[path = "support/obsidian_sync.rs"]
mod obsidian_sync;

#[path = "support/scoped_reads.rs"]
mod scoped_reads;

#[path = "support/project_resolution.rs"]
mod project_resolution;

#[path = "support/project_move.rs"]
mod project_move;

struct Cli {
    dir: TempDir,
    memory_enabled: bool,
}

#[test]
fn hook_records_memory_only_at_session_boundaries() {
    let cli = Cli::new();
    let project = cli.ok(&[
        "project",
        "register",
        "--root",
        cli.dir.path().to_str().unwrap(),
    ]);
    let file = cli.dir.path().join("capture.json");
    std::fs::write(
        &file,
        json!({"turn_id":"memory-turn","messages":[
            {"id":"decision","role":"user","text":"Offline use is a project constraint"}
        ]})
        .to_string(),
    )
    .unwrap();
    cli.ok(&[
        "hook",
        "record",
        "--session",
        "memory-session",
        "--file",
        file.to_str().unwrap(),
    ]);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let sources = || {
        runtime.block_on(async {
            let store = agentix_task::Store::open(&cli.dir.path().join("state.sqlite3"))
                .await
                .unwrap();
            store.memory_sources(0, 10).await.unwrap()
        })
    };
    assert!(sources().is_empty(), "record must only stage conversation");
    cli.ok(&["hook", "interrupt", "--session", "memory-session"]);
    assert!(
        sources().is_empty(),
        "interrupt must not submit conversation"
    );

    std::fs::write(
        &file,
        json!({"turn_id":"memory-turn","messages":[
            {"id":"reply","role":"assistant","text":"The client persists requests locally"}
        ]})
        .to_string(),
    )
    .unwrap();
    cli.ok(&[
        "hook",
        "record",
        "--session",
        "memory-session",
        "--file",
        file.to_str().unwrap(),
    ]);
    cli.ok(&["hook", "pre-compact", "--session", "other-session"]);
    assert!(sources().is_empty());

    cli.ok(&["hook", "pre-compact", "--session", "memory-session"]);
    let compacted = sources();
    assert_eq!(compacted.len(), 1);
    assert_eq!(compacted[0].project_id, project["id"].as_str().unwrap());
    assert!(compacted[0].job_id.is_none());
    assert_eq!(compacted[0].messages.len(), 2);

    cli.ok(&[
        "hook",
        "record",
        "--session",
        "memory-session",
        "--file",
        file.to_str().unwrap(),
    ]);
    cli.ok(&["hook", "session-end", "--session", "memory-session"]);
    assert_eq!(
        sources(),
        compacted,
        "repeated capture must not submit old facts"
    );

    std::fs::write(
        &file,
        json!({"turn_id":"next-turn","messages":[
            {"id":"next","role":"user","text":"Keep offline queues bounded"}
        ]})
        .to_string(),
    )
    .unwrap();
    cli.ok(&[
        "hook",
        "record",
        "--session",
        "memory-session",
        "--file",
        file.to_str().unwrap(),
    ]);
    assert_eq!(sources(), compacted);
    cli.ok(&["hook", "session-end", "--session", "memory-session"]);
    let ended = sources();
    assert_eq!(ended.len(), 2);
    assert_eq!(ended[0], compacted[0]);
    assert_eq!(ended[1].messages[0]["id"], "next");
}
impl Cli {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let shell = dir.path().join("test-login-shell");
            std::fs::write(&shell, "#!/bin/sh\nexec /bin/sh -c \"$2\"\n").unwrap();
            std::fs::set_permissions(shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::create_dir_all(dir.path().join("vault")).unwrap();
        std::fs::create_dir_all(dir.path().join("vault/.obsidian")).unwrap();
        let cli = Self {
            dir,
            memory_enabled: false,
        };
        cli.ok(&[
            "init",
            "--root",
            cli.dir.path().join("vault").to_str().unwrap(),
            "--directory",
            "Tasks \u{2603}",
            "--database",
            cli.dir.path().join("state.sqlite3").to_str().unwrap(),
        ]);
        cli
    }
    fn with_memory() -> Self {
        Self {
            memory_enabled: true,
            ..Self::new()
        }
    }
    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_taskix"));
        #[cfg(unix)]
        command.env(
            "TASKIX_LOGIN_SHELL",
            self.dir.path().join("test-login-shell"),
        );
        command
            .env_remove("TASKIX_MEMORY_ENABLED")
            .env_remove("TASKIX_DECISION_ENABLED")
            .env_remove("TASKIX_DECISION_METRICS_ENABLED")
            .arg("--config")
            .arg(self.dir.path().join("config.toml"))
            .arg("--json")
            .arg("--offline")
            .args(args)
            .current_dir(self.dir.path());
        if self.memory_enabled {
            command.env("TASKIX_MEMORY_ENABLED", "true");
        }
        command
    }
    fn job(&self, title: &str) -> String {
        let project = self.ok(&[
            "project",
            "register",
            "--name",
            "Demo",
            "--root",
            self.dir.path().to_str().unwrap(),
        ]);
        self.ok(&[
            "job",
            "create",
            "--project",
            project["id"].as_str().unwrap(),
            "--title",
            title,
        ])["id"]
            .as_str()
            .unwrap()
            .into()
    }
    fn task(&self, job: &str, title: &str) -> String {
        let task = self.ok(&["task", "add", "--job", job, "--title", title]);
        let id = task["id"].as_str().unwrap();
        id.into()
    }
    fn owned(&self, args: &[&str], claim: &Value) -> Value {
        let mut args = args.to_vec();
        args.extend([
            "--session",
            claim["lease"]["session_ref"].as_str().unwrap(),
            "--lease-token",
            claim["lease"]["token"].as_str().unwrap(),
        ]);
        self.ok(&args)
    }
    fn claim(&self, task: &str, session: &str) -> Value {
        self.ok(&[
            "task",
            "claim",
            task,
            "--session",
            session,
            "--executor",
            &format!("agent:{session}"),
        ])
    }
    fn ok(&self, args: &[&str]) -> Value {
        let out = self.run(args);
        assert!(
            out.status.success(),
            "{args:?}: {} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["ok"], true);
        value["result"].clone()
    }
}

#[test]
fn cli_deletes_jobs_and_projects_with_their_documents() {
    let cli = Cli::new();
    let job = cli.job("Remove me");
    let task = cli.task(&job, "Remove plan");
    let claim = cli.claim(&task, "delete");
    let plan = cli.owned(
        &["plan", "create", &task, "--body", "# Delete this plan"],
        &claim,
    );
    cli.owned(
        &["task", "release", &task, "--reason", "ready to delete"],
        &claim,
    );
    let before = cli.ok(&["job", "show", &job]);
    let project = before["project_id"].as_str().unwrap();
    assert_eq!(cli.ok(&["job", "delete", &job])["deleted"], true);
    assert_eq!(cli.run(&["task", "show", &task]).status.code(), Some(1));
    assert!(!std::path::Path::new(plan["absolute_path"].as_str().unwrap()).exists());
    let directory = cli.dir.path().join("vault/Tasks ☃/Projects/Demo");
    std::fs::write(
        directory.join("attachment.txt"),
        "Remove project attachment",
    )
    .unwrap();
    assert_eq!(cli.ok(&["project", "delete", project])["deleted"], true);
    assert!(!directory.exists());
    assert!(cli.ok(&["project", "list"]).as_array().unwrap().is_empty());
    assert_eq!(cli.ok(&["doctor"])["tasks"]["healthy"], true);
}

#[test]
fn cli_claim_plan_start_done_requires_ownership_and_preserves_lease() {
    let cli = Cli::new();
    let job = cli.job("Owned planning");
    let id = cli.task(&job, "Plan safely");
    assert_eq!(
        cli.run(&["plan", "create", &id, "--body", "# Plan"])
            .status
            .code(),
        Some(1)
    );
    let claim = cli.ok(&[
        "task",
        "claim",
        &id,
        "--executor",
        "agent:a",
        "--session",
        "a",
    ]);
    assert_eq!(claim["phase"], "PLANNING");
    let token = claim["lease"]["token"].as_str().unwrap();
    cli.ok(&[
        "plan",
        "create",
        &id,
        "--body",
        "# Plan",
        "--session",
        "a",
        "--lease-token",
        token,
    ]);
    assert_eq!(
        cli.run(&[
            "task",
            "done",
            &id,
            "--session",
            "a",
            "--lease-token",
            token
        ])
        .status
        .code(),
        Some(1)
    );
    assert_eq!(
        cli.run(&[
            "task",
            "start",
            &id,
            "--session",
            "b",
            "--lease-token",
            token
        ])
        .status
        .code(),
        Some(1)
    );
    let args = [
        "task",
        "start",
        &id,
        "--session",
        "a",
        "--lease-token",
        token,
        "--idempotency-key",
        "start-once",
    ];
    let started = cli.ok(&args);
    assert_eq!(started["phase"], "EXECUTING");
    assert_eq!(started["lease"]["token"], token);
    assert_eq!(cli.ok(&args), started);
    assert_eq!(
        cli.ok(&["context", "--session", "a"])["task"]["phase"],
        "EXECUTING"
    );
    cli.ok(&[
        "task",
        "done",
        &id,
        "--session",
        "a",
        "--lease-token",
        token,
    ]);
}

struct RunningCli(std::process::Child);
impl RunningCli {
    fn start(cli: &Cli, args: &[&str]) -> Self {
        Self(
            cli.command(args)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap(),
        )
    }
    fn output(&mut self) -> Output {
        use std::io::Read;
        let status = self.0.wait().unwrap();
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        self.0
            .stdout
            .take()
            .unwrap()
            .read_to_end(&mut stdout)
            .unwrap();
        self.0
            .stderr
            .take()
            .unwrap()
            .read_to_end(&mut stderr)
            .unwrap();
        Output {
            status,
            stdout,
            stderr,
        }
    }
}
impl Drop for RunningCli {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn separate_cli_processes_racing_to_claim_have_exactly_one_winner() {
    let cli = Cli::new();
    let job = cli.job("Race");
    let task = cli.task(&job, "Exclusive");
    let mut children: Vec<_> = (0..8)
        .map(|i| {
            RunningCli::start(
                &cli,
                &[
                    "task",
                    "claim",
                    &task,
                    "--executor",
                    &format!("agent:{i}"),
                    "--session",
                    &format!("session:{i}"),
                ],
            )
        })
        .collect();
    let outputs: Vec<_> = children.iter_mut().map(RunningCli::output).collect();
    assert_eq!(outputs.iter().filter(|o| o.status.success()).count(), 1);
    for output in outputs.iter().filter(|o| !o.status.success()) {
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(
            value["error"]["message"]
                .as_str()
                .unwrap()
                .contains("conflict"),
            "{value}"
        );
    }
    assert_eq!(cli.ok(&["task", "show", &task])["status"], "IN_PROGRESS");
}

#[test]
fn concurrent_cli_jobs_preserve_notes_and_all_projections() {
    let cli = Cli::new();
    let jobs: Vec<_> = (0..4)
        .map(|i| cli.job(&format!("Requirement {i}")))
        .collect();
    let tasks: Vec<_> = jobs
        .iter()
        .enumerate()
        .map(|(i, j)| cli.task(j, &format!("Parallel {i}")))
        .collect();
    let output = cli.dir.path().join("vault/Tasks \u{2603}");
    let paths: Vec<_> = jobs
        .iter()
        .map(|j| {
            output.join(
                cli.ok(&["job", "show", j])["document_path"]
                    .as_str()
                    .unwrap(),
            )
        })
        .collect();
    for path in &paths {
        let body = std::fs::read_to_string(path).unwrap().replace(
            "<!-- taskix:notes:start -->",
            "<!-- taskix:notes:start -->\nKeep my notes.",
        );
        std::fs::write(path, body).unwrap();
    }
    let mut children: Vec<_> = tasks
        .iter()
        .enumerate()
        .map(|(i, t)| {
            RunningCli::start(
                &cli,
                &[
                    "task",
                    "claim",
                    t,
                    "--executor",
                    &format!("agent:{i}"),
                    "--session",
                    &format!("session:{i}"),
                ],
            )
        })
        .collect();
    for child in &mut children {
        let result = child.output();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stdout)
        );
        let value: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert!(value["projection_pending"].is_null(), "{value}");
    }
    for ((path, task), job) in paths.iter().zip(&tasks).zip(&jobs) {
        let body = std::fs::read_to_string(path).unwrap();
        assert_eq!(body.matches("Keep my notes.").count(), 1);
        assert!(body.contains("```base\n") && body.contains("kanban"));
        assert!(body.contains(&format!("job_id == \"{job}\"")));
        let folder = path.parent().unwrap().parent().unwrap().join("Tasks");
        let note = std::fs::read_dir(folder)
            .unwrap()
            .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
            .find(|s| s.contains(task))
            .unwrap();
        assert!(note.contains("status: \"IN_PROGRESS\""));
        assert!(note.contains(&format!("job_id: \"{job}\"")));
    }
    assert_eq!(
        cli.ok(&["task", "list", "--status", "IN_PROGRESS"])
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert_eq!(cli.ok(&["doctor"])["tasks"]["healthy"], true);
}

#[tokio::test]
async fn killed_cli_after_database_commit_replays_without_duplicates_and_repairs_files() {
    let cli = Cli::new();
    let job = cli.job("Crash recovery");
    let store = agentix_task::Store::open(&cli.dir.path().join("state.sqlite3"))
        .await
        .unwrap();
    let lock =
        std::fs::File::open(cli.dir.path().join("vault/Tasks \u{2603}/.taskix.lock")).unwrap();
    lock.lock().unwrap();
    let args = [
        "task",
        "add",
        "--job",
        &job,
        "--title",
        "Committed before crash",
        "--idempotency-key",
        "crash-once",
    ];
    let mut child = RunningCli::start(&cli, &args);
    let task = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        loop {
            let state = store.snapshot().await.unwrap();
            if let Some(task) = state.tasks.first() {
                break task.clone();
            }
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "CLI exited before commit"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        child.0.try_wait().unwrap().is_none(),
        "projection must still be blocked"
    );
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    let sequence = store.latest_sequence().await.unwrap();
    drop(lock);
    drop(store);
    let replay = cli.ok(&args);
    assert_eq!(replay["id"], task.id);
    let reopened = agentix_task::Store::open(&cli.dir.path().join("state.sqlite3"))
        .await
        .unwrap();
    assert_eq!(reopened.latest_sequence().await.unwrap(), sequence);
    assert_eq!(reopened.snapshot().await.unwrap().tasks.len(), 1);
    assert_eq!(cli.ok(&["doctor"])["tasks"]["healthy"], true);
    let path = cli.ok(&["job", "show", &job])["document_path"]
        .as_str()
        .unwrap()
        .to_owned();
    let path = cli.dir.path().join("vault/Tasks \u{2603}").join(path);
    let body = std::fs::read_to_string(&path).unwrap();
    assert!(body.contains("```base\n") && body.contains("kanban"));
    assert!(body.contains(&format!("job_id == \"{job}\"")));
    let folder = path.parent().unwrap().parent().unwrap().join("Tasks");
    let note = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .find(|s| s.contains(&format!("id: \"{}\"", task.id)))
        .unwrap();
    assert!(note.contains(&format!("job_id: \"{job}\"")));
    assert!(note.contains("status: \"TODO\""));
}

#[test]
fn plugin_entrypoints_execute_the_compiled_taskix() {
    let plugin =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/taskix-manager");
    let binary_dir = std::path::Path::new(env!("CARGO_BIN_EXE_taskix"))
        .parent()
        .unwrap();
    let mut paths = vec![binary_dir.to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let output = Command::new("node")
        .args([
            "--test",
            "tests/integration.mjs",
            "tests/jev-metrics.test.mjs",
            "tests/workflow.test.mjs",
        ])
        .env("TASKIX_TEST_METRICS_BIN", env!("CARGO_BIN_EXE_taskix"))
        .env("AGENTIX_WORKFLOW_TASKIX", env!("CARGO_BIN_EXE_taskix"))
        .current_dir(plugin)
        .env("PATH", std::env::join_paths(paths).unwrap())
        .output()
        .expect("Node.js 24+ is required for plugin integration tests");
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn cli_rejects_invalid_inputs_and_preserves_configuration_and_state() {
    let cli = Cli::new();
    let job = cli.job("Validation");
    let task = cli.task(&job, "Check inputs");
    let before = cli.ok(&["task", "show", &task]);
    for args in [
        vec!["task", "update", &task, "--title", " "],
        vec!["task", "update", &task, "--position=-1"],
        vec!["task", "list", "--status", "UNKNOWN"],
        vec!["task", "depend", &task, &task],
        vec!["task", "claim", &task],
        vec!["job", "archive", &job],
        vec!["job", "unarchive", &job],
        vec!["job", "list", "--period", "2026-13"],
        vec!["job", "list", "--created-from", "not-a-date"],
        vec!["event", "list", "--after=-1"],
        vec!["event", "list", "--limit", "0"],
        vec!["event", "list", "--limit", "1001"],
        vec!["plan", "create", &task, "--body", "duplicate"],
    ] {
        let output = cli.run(&args);
        assert_eq!(
            output.status.code(),
            Some(1),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stdout)
        );
        let error: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(error["ok"], false);
        assert_eq!(cli.ok(&["task", "show", &task]), before);
    }
    for args in [
        vec!["task", "block", &task],
        vec!["job", "list", "--active", "--completed"],
        vec!["plan", "revise", &task, "--body", "x", "--file", "x"],
    ] {
        assert_eq!(cli.run(&args).status.code(), Some(2), "{args:?}");
    }
    let config = std::fs::read(cli.dir.path().join("config.toml")).unwrap();
    assert_eq!(
        cli.run(&[
            "init",
            "--root",
            cli.dir.path().join("vault").to_str().unwrap()
        ])
        .status
        .code(),
        Some(1)
    );
    assert_eq!(
        std::fs::read(cli.dir.path().join("config.toml")).unwrap(),
        config
    );
}

#[test]
fn cli_dependency_edits_filters_plan_files_and_archive_round_trip() {
    let cli = Cli::new();
    let job = cli.job("First requirement");
    let a = cli.task(&job, "prerequisite");
    let b = cli.task(&job, "dependent");
    cli.ok(&["task", "depend", &b, &a]);
    assert_eq!(
        cli.ok(&["task", "list", "--ready"])
            .as_array()
            .unwrap()
            .len(),
        1
    );
    cli.ok(&["task", "undepend", &b, &a]);
    assert_eq!(
        cli.ok(&["task", "list", "--ready"])
            .as_array()
            .unwrap()
            .len(),
        2
    );
    cli.ok(&[
        "task",
        "update",
        &b,
        "--title",
        "Changed title",
        "--position",
        "0",
    ]);
    cli.ok(&[
        "job",
        "update",
        &job,
        "--title",
        "Changed job",
        "--goal",
        "Acceptance goal",
    ]);
    let plan = cli.dir.path().join("input-plan.md");
    std::fs::write(&plan, "# File plan\nPreserve exact body.\n").unwrap();
    let claim = cli.claim(&b, "editor");
    cli.owned(&["plan", "create", &b, "--body", "# Initial"], &claim);
    cli.owned(
        &["plan", "revise", &b, "--file", plan.to_str().unwrap()],
        &claim,
    );
    assert_eq!(
        cli.ok(&["plan", "show", &b])["body"],
        "# File plan\nPreserve exact body.\n"
    );
    cli.owned(&["task", "release", &b, "--reason", "cancel scope"], &claim);
    cli.ok(&["job", "cancel", &job]);
    assert!(
        cli.ok(&["task", "list", "--job", &job])
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["status"] == "CANCELLED")
    );
    cli.ok(&["job", "archive", &job]);
    assert_eq!(
        cli.ok(&["job", "list", "--archived"])
            .as_array()
            .unwrap()
            .len(),
        1
    );
    cli.ok(&["job", "unarchive", &job]);
    assert!(
        cli.ok(&["job", "list", "--archived"])
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(cli.ok(&["job", "show", &job])["status"], "CANCELLED");
    let next = cli.job("New scope");
    assert_ne!(next, job);
    let events = cli.ok(&["event", "list", "--job", &job, "--limit", "2"]);
    assert_eq!(events["events"].as_array().unwrap().len(), 2);
    let cursor = events["next_cursor"].as_i64().unwrap();
    let page = cli.ok(&[
        "event",
        "list",
        "--job",
        &job,
        "--after",
        &cursor.to_string(),
    ]);
    assert!(
        page["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["sequence"].as_i64().unwrap() > cursor)
    );
}

#[test]
fn inline_plan_bodies_accept_yaml_frontmatter_and_merge_properties() {
    let cli = Cli::new();
    let job = cli.job("Frontmatter");
    let task = cli.ok(&[
        "task",
        "add",
        "--job",
        &job,
        "--title",
        "Plan with properties",
    ]);
    let id = task["id"].as_str().unwrap();
    let claim = cli.ok(&[
        "task",
        "claim",
        id,
        "--session",
        "frontmatter",
        "--executor",
        "agent:frontmatter",
    ]);
    let token = claim["lease"]["token"].as_str().unwrap();
    for (command, title) in [("create", "First"), ("revise", "Second")] {
        let body = format!("---\ntitle: {title}\n---\n\n# Plan\n");
        cli.ok(&[
            "plan",
            command,
            id,
            "--body",
            &body,
            "--session",
            "frontmatter",
            "--lease-token",
            token,
        ]);
        let shown = cli.ok(&["plan", "show", id]);
        assert_eq!(shown["body"], "# Plan\n");
        assert_eq!(shown["properties"]["title"], title);
    }
}

#[test]
fn cli_creates_and_repairs_plugin_views_without_installing_obsidian_plugins() {
    let cli = Cli::new();
    let job = cli.job("Plugin-compatible views");
    let task = cli.task(&job, "Visible card");
    let project = cli.ok(&["project", "list"])[0].clone();
    let output = cli.dir.path().join("vault/Tasks \u{2603}");
    let directory = output.join(format!("Projects/{}", project["key"].as_str().unwrap()));
    let board = std::fs::read_to_string(directory.join("Board.md")).unwrap();
    assert!(!directory.join("Tasks.md").exists());
    assert!(board.starts_with("---\n"));
    assert!(board.contains("kanban"));
    assert!(!board.contains("kanban-plugin:"));
    assert!(
        std::fs::read_dir(directory.join("Tasks"))
            .unwrap()
            .any(|e| e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains("Visible card"))
    );
    assert!(!board.contains("|Project]]") && !board.contains("[Project]("));
    assert!(!directory.join("meta.md").exists());
    assert!(!board.contains("Task list"));
    let before = cli.ok(&["task", "show", &task]);
    std::fs::write(directory.join("Board.md"), "# Old table or manual edit\n").unwrap();
    cli.ok(&["sync"]);
    assert_eq!(
        std::fs::read_to_string(directory.join("Board.md")).unwrap(),
        board
    );
    assert!(!directory.join("Tasks.md").exists());
    assert_eq!(cli.ok(&["task", "show", &task]), before);
    let settings = cli.dir.path().join("vault/.obsidian");
    assert!(settings.exists());
    if settings.exists() {
        assert_eq!(std::fs::read_dir(settings).unwrap().count(), 0);
    }
}

#[test]
fn standalone_json_workflow_in_obsidian() {
    let cli = Cli::new();
    let project = cli.ok(&[
        "project",
        "register",
        "--name",
        "Demo",
        "--root",
        cli.dir.path().to_str().unwrap(),
    ]);
    let pid = project["id"].as_str().unwrap();
    let job = cli.ok(&[
        "job",
        "create",
        "--project",
        pid,
        "--title",
        "Deliver task board",
        "--goal",
        "CLI works standalone",
    ]);
    let jid = job["id"].as_str().unwrap();
    let task = cli.ok(&["task", "add", "--job", jid, "--title", "Build"]);
    let tid = task["id"].as_str().unwrap();
    let claim = cli.ok(&[
        "task",
        "claim",
        tid,
        "--executor",
        "agent:test",
        "--session",
        "session:test",
        "--delegated-by",
        "team:test",
    ]);
    let token = claim["lease"]["token"].as_str().unwrap();
    cli.ok(&[
        "plan",
        "create",
        tid,
        "--body",
        "# Build\nRun tests.",
        "--session",
        "session:test",
        "--lease-token",
        token,
    ]);
    cli.ok(&[
        "task",
        "start",
        tid,
        "--session",
        "session:test",
        "--lease-token",
        token,
    ]);
    let context = cli.ok(&["context", "--session", "session:test"]);
    assert_eq!(context["job_id"], jid);
    assert!(context["documents"].get("format").is_none());
    cli.ok(&[
        "task",
        "done",
        tid,
        "--session",
        "session:test",
        "--lease-token",
        token,
    ]);
    assert_eq!(cli.ok(&["job", "show", jid])["status"], "PENDING_REVIEW");
    cli.ok(&["job", "approve", jid]);
    cli.ok(&["job", "archive", jid]);
    assert_eq!(
        cli.ok(&["job", "list", "--archived"])
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        !cli.ok(&["event", "list", "--job", jid])["events"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(cli.ok(&["doctor"])["tasks"]["healthy"], true);
    cli.ok(&["sync"]);
}

#[test]
fn invalid_arguments_and_business_errors_have_distinct_exit_codes() {
    let cli = Cli::new();
    assert_eq!(cli.run(&["watch"]).status.code(), Some(2));
    let out = cli.run(&["task", "show", "task_missing"]);
    assert_eq!(out.status.code(), Some(1));
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["ok"], false);
    assert!(!value["error"]["message"].as_str().unwrap().is_empty());
    let version = Command::new(env!("CARGO_BIN_EXE_taskix"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&version.stdout).starts_with("taskix "));
}

#[test]
fn hooks_consume_host_json_and_do_not_require_a_job() {
    use std::io::Write;
    let cli = Cli::new();
    let mut child = Command::new(env!("CARGO_BIN_EXE_taskix"))
        .arg("--config")
        .arg(cli.dir.path().join("config.toml"))
        .args(["--json", "--offline", "hook", "session-start"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(json!({"session_id":"host-session","cwd":cli.dir.path(),"hook_event_name":"SessionStart"}).to_string().as_bytes()).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["result"]["session_ref"], "host-session");
}

#[test]
fn git_worktrees_share_one_project() {
    let cli = Cli::new();
    let repo = cli.dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    for args in [
        vec!["init", "-b", "main"],
        vec![
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-s",
            "--no-verify",
            "--allow-empty",
            "-m",
            "init",
        ],
    ] {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(&repo)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    let worktree = cli.dir.path().join("branch");
    assert!(
        Command::new("git")
            .args(["worktree", "add", "-b", "test"])
            .arg(&worktree)
            .current_dir(&repo)
            .output()
            .unwrap()
            .status
            .success()
    );
    let nested = worktree.join("nested");
    std::fs::create_dir(&nested).unwrap();
    let origin = "https://example.invalid/test/repo.git";
    assert!(
        Command::new("git")
            .args(["remote", "add", "origin", origin])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    let children = [("primary", &repo), ("linked", &nested)].map(|(session, cwd)| {
        cli.command(&["routing", "snapshot", "--session", session])
            .current_dir(cwd)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    });
    let ids = children
        .map(|child| child.wait_with_output().unwrap())
        .map(|out| {
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stdout)
            );
            let result = serde_json::from_slice::<Value>(&out.stdout).unwrap();
            assert!(result["result"]["project_id"].is_string(), "{result}");
            result["result"]["project_id"].clone()
        });
    assert_eq!(ids[0], ids[1]);
    let first = cli.ok(&["project", "show", ids[0].as_str().unwrap()]);
    assert_eq!(first["root"], json!(repo.canonicalize().unwrap()));
    assert_eq!(first["remote"], origin);
    let second = cli.ok(&["project", "register", "--root", worktree.to_str().unwrap()]);
    assert_eq!(first["id"], second["id"]);
    for cwd in [&repo, &worktree, &nested] {
        let out = cli.command(&["context"]).current_dir(cwd).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stdout).unwrap()["result"]["project_id"],
            first["id"]
        );
    }
    assert_eq!(cli.ok(&["project", "list"]).as_array().unwrap().len(), 1);
}

#[test]
fn legacy_document_language_is_ignored_without_accepting_other_unknown_fields() {
    let cli = Cli::new();
    let path = cli.dir.path().join("config.toml");
    let mut config: toml::Value = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    config["documents"]
        .as_table_mut()
        .unwrap()
        .insert("language".into(), toml::Value::String("fr".into()));
    std::fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
    let docs = &cli.ok(&["doctor"])["tasks"]["documents"];
    assert!(docs.get("language").is_none());
    config["documents"].as_table_mut().unwrap().insert(
        "unknown_setting".into(),
        toml::Value::String("invalid".into()),
    );
    std::fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
    assert_eq!(cli.ok(&["doctor"])["tasks"]["healthy"], false);
}

#[test]
fn taskix_preserves_authored_language_without_language_configuration() {
    let cli = Cli::new();
    let job = cli.job("Long requirement");
    let task = cli.ok(&[
        "task",
        "add",
        "--job",
        &job,
        "--title",
        "Implement all acceptance checks for this long requirement",
        "--name",
        "验收检查",
    ]);
    assert_eq!(task["name"], "验收检查");
    let output = cli
        .command(&["sync"])
        .env("TASKIX_LANGUAGE", "zh-CN")
        .env("TASKIX_LANG", "ja")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let dashboard =
        std::fs::read_to_string(cli.dir.path().join("vault/Tasks ☃/Dashboard.base")).unwrap();
    assert!(dashboard.contains("Projects"), "{dashboard}");
    assert!(
        std::fs::read_dir(cli.dir.path().join("vault/Tasks ☃/Projects/Demo/Tasks"))
            .unwrap()
            .any(|e| e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains("验收检查"))
    );
    let output = cli
        .command(&["sync"])
        .env("TASKIX_LANGUAGE", "unsupported")
        .output()
        .unwrap();
    assert!(output.status.success());
    let project = cli.ok(&["project", "list"])[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    cli.ok(&["job", "cancel", &job]);
    cli.ok(&["project", "archive", &project]);
    assert!(cli.ok(&["project", "list"]).as_array().unwrap().is_empty());
    assert_eq!(cli.ok(&["project", "list", "--archived"])[0]["id"], project);
    cli.ok(&["project", "unarchive", &project]);
    assert_eq!(cli.ok(&["project", "list"])[0]["id"], project);
}

#[test]
fn initialization_ignores_language_environment_and_omits_language_configuration() {
    let cli = Cli {
        dir: TempDir::new().unwrap(),
        memory_enabled: false,
    };
    let root = cli.dir.path().join("documents");
    std::fs::create_dir_all(root.join(".obsidian")).unwrap();
    let output = cli
        .command(&[
            "init",
            "--root",
            root.to_str().unwrap(),
            "--database",
            cli.dir.path().join("tasks.sqlite3").to_str().unwrap(),
        ])
        .env("TASKIX_LANGUAGE", "zh-CN")
        .env("TASKIX_LANG", "ja")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(
        std::fs::read_to_string(root.join("Dashboard.base"))
            .unwrap()
            .contains("Projects")
    );
    let config = std::fs::read_to_string(cli.dir.path().join("config.toml")).unwrap();
    assert!(!config.contains("language"));
    assert!(
        cli.ok(&["doctor"])["tasks"]["documents"]
            .get("language")
            .is_none()
    );
}

#[test]
fn task_note_timestamps_follow_the_system_local_zone() {
    let cli = Cli::new();
    let job = cli.job("System local time projection");
    let id = cli.task(&job, "System time zone");
    let created = time::OffsetDateTime::from_unix_timestamp(
        cli.ok(&["task", "show", &id])["created_at"]
            .as_i64()
            .unwrap(),
    )
    .unwrap();
    let offset = time::UtcOffset::local_offset_at(created).unwrap();
    // Windows CI changes the OS time zone and supplies an independent expected offset.
    if let Ok(expected) = std::env::var("TASKIX_TEST_EXPECTED_OFFSET_SECONDS") {
        assert_eq!(offset.whole_seconds(), expected.parse::<i32>().unwrap());
    }
    assert_task_note_timestamps(&cli, &id, offset);
    cli.ok(&["sync"]);
    assert_task_note_timestamps(&cli, &id, offset);
}

// Windows resolves the native system time zone and does not use POSIX TZ overrides.
#[cfg(unix)]
#[test]
fn task_note_timestamps_follow_the_process_local_zone() {
    let cli = Cli::new();
    let job = cli.job("Local time projection");
    let id = cli.task(&job, "Time zones");
    for (zone, hours) in [("Asia/Tokyo", 9), ("Etc/GMT+5", -5), ("UTC", 0)] {
        let output = cli.command(&["sync"]).env("TZ", zone).output().unwrap();
        assert!(
            output.status.success(),
            "{zone}: {}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert_task_note_timestamps(&cli, &id, time::UtcOffset::from_hms(hours, 0, 0).unwrap());
    }
}

fn assert_task_note_timestamps(cli: &Cli, id: &str, offset: time::UtcOffset) {
    let task = cli.ok(&["task", "show", id]);
    let project = cli.ok(&["project", "list"])[0].clone();
    let folder = cli
        .dir
        .path()
        .join("vault/Tasks ☃/Projects")
        .join(project["key"].as_str().unwrap())
        .join("Tasks");
    let path = std::fs::read_dir(folder)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let doc = std::fs::read_to_string(path).unwrap();
    let created =
        time::OffsetDateTime::from_unix_timestamp(task["created_at"].as_i64().unwrap()).unwrap();
    let expected = created
        .to_offset(offset)
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap();
    assert!(
        doc.contains(&format!("created_at: {expected:?}")),
        "{offset}: {doc}"
    );
    assert!(doc.contains(&format!("created_at: {expected:?}")));
    assert!(doc.contains("completed_at: null"));
    assert!(!doc.lines().any(|line| line.starts_with("version:")));
}

#[test]
fn cli_creates_and_updates_job_prompt_verbatim() {
    let cli = Cli::new();
    let existing = cli.job("Existing");
    let project = cli.ok(&["job", "show", &existing])["project_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let prompt = "  Please implement this.\n\nKeep the original wording.\n";
    let job = cli.ok(&[
        "job",
        "create",
        "--project",
        &project,
        "--title",
        "Prompt",
        "--prompt",
        prompt,
    ]);
    assert_eq!(job["prompt"], prompt);
    let id = job["id"].as_str().unwrap();
    assert_eq!(cli.ok(&["job", "show", id])["prompt"], prompt);
    let updated = cli.ok(&["job", "update", id, "--prompt", "Revised request"]);
    assert_eq!(updated["prompt"], "Revised request");
    assert_eq!(cli.ok(&["job", "update", id, "--prompt", ""])["prompt"], "");
}

#[test]
fn hook_record_persists_only_text_in_its_sessions_job() {
    let cli = Cli::new();
    let project = cli.ok(&["project", "register", "--name", "demo"])["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let job = cli
        .ok(&[
            "job",
            "create",
            "--project",
            &project,
            "--title",
            "Capture",
            "--session",
            "capture",
            "--executor",
            "agent:codex",
        ])
        .clone();
    let path = cli.dir.path().join("messages.json");
    std::fs::write(&path, json!([{"id":"u","role":"user","text":"Original"},{"id":"a","role":"assistant","text":"Answer"}]).to_string()).unwrap();
    cli.ok(&[
        "hook",
        "record",
        "--session",
        "capture",
        "--file",
        path.to_str().unwrap(),
    ]);
    let current = cli
        .ok(&["job", "show", job["id"].as_str().unwrap()])
        .clone();
    assert_eq!(current["conversation"][1]["text"], "Answer");
}

#[test]
fn hook_record_accepts_planning_envelope() {
    let cli = Cli::new();
    let job = cli.job("Planning");
    cli.ok(&["job", "update", &job, "--prompt", "Implement the plan."]);
    let task = cli.task(&job, "Implement");
    cli.claim(&task, "planning");
    let file = cli.dir.path().join("planning.json");
    std::fs::write(&file, serde_json::to_vec(&json!({
        "messages":[
            {"id":"p:u","role":"user","text":"Plan the feature"},
            {"id":"p:a","role":"assistant","text":"<proposed_plan>Use local scope</proposed_plan>"},
            {"id":"i:u","role":"user","text":"Implement the plan."}
        ],
        "planning":{"prompt":"Plan the feature","implementation_prompt":"Implement the plan."}
    })).unwrap()).unwrap();
    let args = [
        "hook",
        "record",
        "--session",
        "planning",
        "--file",
        file.to_str().unwrap(),
    ];
    assert_eq!(cli.ok(&args)["recorded"], 3);
    assert_eq!(cli.ok(&args)["recorded"], 0);
    let result = cli.ok(&["job", "show", &job]);
    assert_eq!(result["prompt"], "Plan the feature");
    assert_eq!(
        result["conversation"][1]["text"],
        "<proposed_plan>Use local scope</proposed_plan>"
    );
}

#[test]
fn routing_reads_bounded_candidates_and_revision_without_mutation() {
    let cli = Cli::new();
    let job = cli.job("Route work");
    let task = cli.task(&job, "Waiting task");
    cli.ok(&["task", "wait", &task, "--reason", "Choose a region"]);
    let before = cli.ok(&["job", "show", &job]);
    let project = before["project_id"].as_str().unwrap();
    let result = cli.ok(&["routing", "candidates", project]);
    assert_eq!(result["complete"], true);
    assert_eq!(result["candidates"][0]["job"]["id"], job);
    assert_eq!(
        result["candidates"][0]["tasks"][0]["reason"],
        "Choose a region"
    );
    let revision = cli.ok(&["routing", "revision", &job]);
    assert_eq!(revision["revision"], before["revision"]);
    assert!(revision.get("conversation").is_none());
    assert_eq!(cli.ok(&["job", "show", &job]), before);
}

#[test]
fn routing_snapshot_renews_assignment_and_reports_issue_cancellation() {
    let cli = Cli::new();
    let job = cli.job("Route work");
    let task = cli.task(&job, "Owned task");
    cli.claim(&task, "routing-snapshot");
    let project = cli.ok(&["job", "show", &job])["project_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let item = cli.ok(&[
        "issue",
        "create",
        "--project",
        &project,
        "--title",
        "Route work",
        "--requirement",
        "Deliver",
    ]);
    cli.ok(&[
        "job",
        "update",
        &job,
        "--issue",
        item["id"].as_str().unwrap(),
    ]);
    let snapshot = cli.ok(&["routing", "snapshot", "--session", "routing-snapshot"]);
    assert_eq!(snapshot["job_id"], job);
    assert_eq!(snapshot["task_id"], task);
    assert_eq!(snapshot["routing"]["candidates"][0]["job"]["id"], job);
    assert_eq!(snapshot["routing"]["complete"], true);
    assert!(snapshot.get("lease").is_none());
    assert_eq!(snapshot["issue_id"], item["id"]);
    cli.ok(&["issue", "cancel", item["id"].as_str().unwrap()]);
    let cancelled = cli.ok(&["routing", "snapshot", "--session", "routing-snapshot"]);
    assert_eq!(cancelled["job_id"], Value::Null);
    assert_eq!(cancelled["task_id"], Value::Null);
    assert_eq!(cancelled["issue_cancellations"][0]["job_id"], job);
    assert_eq!(cancelled["routing"]["candidates"], json!([]));
}

#[test]
fn discussion_cli_recovers_original_request_and_projects_selected_turns() {
    let cli = Cli::new();
    let capture = cli.dir.path().join("discussion.json");
    std::fs::write(&capture, json!({"turn_id":"discussion","messages":[{"id":"question","role":"user","text":"Why are cards truncated?"},{"id":"reply","role":"assistant","text":"Split only at capacity."}]}).to_string()).unwrap();
    let captured = cli.ok(&[
        "hook",
        "record",
        "--session",
        "s",
        "--file",
        capture.to_str().unwrap(),
    ]);
    assert_eq!(captured["staged"], true);
    let pending = cli.ok(&["conversation", "list", "--session", "s"]);
    assert_eq!(pending["turns"][0]["turn_id"], "discussion");
    let project = cli.ok(&[
        "project",
        "register",
        "--name",
        "Demo",
        "--root",
        cli.dir.path().to_str().unwrap(),
    ]);
    let job = cli.ok(&[
        "job",
        "create",
        "--project",
        project["id"].as_str().unwrap(),
        "--session",
        "s",
        "--title",
        "Cards",
        "--prompt",
        "Implement it",
        "--conversation-turn",
        "discussion",
        "--conversation-revision",
        &pending["revision"].to_string(),
    ]);
    assert_eq!(job["prompt"], "Why are cards truncated?");
    let document = std::fs::read_to_string(
        cli.dir
            .path()
            .join("vault/Tasks ☃")
            .join(job["document_path"].as_str().unwrap()),
    )
    .unwrap();
    assert!(document.contains("Why are cards truncated?"));
    assert!(document.contains("Split only at capacity."));
    assert!(
        cli.ok(&["conversation", "list", "--session", "s"])["turns"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn discussion_list_exposes_a_bounded_index_without_message_bodies() {
    let cli = Cli::new();
    let file = cli.dir.path().join("capture.json");
    std::fs::write(&file,json!({"turn_id":"large","messages":[{"id":"u","role":"user","text":"Long source body".repeat(1000)}]}).to_string()).unwrap();
    cli.ok(&[
        "hook",
        "record",
        "--session",
        "s",
        "--file",
        file.to_str().unwrap(),
    ]);
    let index = cli.ok(&["conversation", "list", "--session", "s"]);
    assert!(index.to_string().len() < 1000);
    assert!(index["turns"][0].get("messages").is_none());
    assert!(index["turns"][0]["bytes"].as_u64().unwrap() > 10000);
    assert_eq!(
        cli.ok(&["conversation", "show", "large", "--session", "s"])["messages"][0]["text"],
        "Long source body".repeat(1000)
    );
}

#[test]
fn non_git_directory_uses_its_own_project_and_reuses_it() {
    let cli = Cli::new();
    let outer = cli.ok(&["project", "register", "--name", "Machine maintenance"]);
    let cwd = cli.dir.path().join("customer-notes");
    std::fs::create_dir(&cwd).unwrap();
    let run = |args: &[&str]| {
        let out = cli.command(args).current_dir(&cwd).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["result"].clone()
    };
    let context = run(&["context", "--session", "directory-session"]);
    let id = context["project_id"].as_str().expect("directory project");
    assert_ne!(id, outer["id"].as_str().unwrap());
    let project = cli.ok(&["project", "show", id]);
    assert_eq!(project["name"], "customer-notes");
    assert_eq!(
        project["root"],
        cwd.canonicalize().unwrap().to_str().unwrap()
    );
    assert_eq!(run(&["context"])["project_id"], id);
    assert_eq!(
        run(&["job", "create", "--title", "Directory work"])["project_id"],
        id
    );
    assert_eq!(
        run(&[
            "job",
            "create",
            "--title",
            "Explicit work",
            "--project",
            outer["id"].as_str().unwrap()
        ])["project_id"],
        outer["id"]
    );
}

#[test]
fn non_git_job_creation_registers_directory_without_context() {
    let cli = Cli::new();
    let cwd = cli.dir.path().join("directory-work");
    std::fs::create_dir(&cwd).unwrap();
    let out = cli
        .command(&["job", "create", "--title", "First directory job"])
        .current_dir(&cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let job = serde_json::from_slice::<Value>(&out.stdout).unwrap()["result"].clone();
    let project = cli.ok(&["project", "show", job["project_id"].as_str().unwrap()]);
    assert_eq!(
        project["root"],
        cwd.canonicalize().unwrap().to_str().unwrap()
    );
    assert_eq!(project["name"], "directory-work");
}

#[cfg(any(unix, windows))]
#[path = "support/memory.rs"]
mod memory;

#[cfg(unix)]
#[path = "support/memory_login.rs"]
mod memory_login;

#[test]
fn event_maintenance_defaults_to_preview_and_requires_explicit_apply() {
    let cli = Cli::new();
    cli.job("Keep my job");
    let result = cli.ok(&["event", "maintain"]);
    assert_eq!(result["applied"], false);
    assert_eq!(result["deleted_events"], 0);
    assert_eq!(cli.ok(&["event", "maintain", "--apply"])["applied"], true);
    assert!(
        !cli.run(&["event", "maintain", "--project", "unrelated", "--apply"])
            .status
            .success()
    );
    assert!(!cli.run(&["event", "maintain", "--vacuum"]).status.success());
    assert!(
        !cli.run(&["event", "maintain", "--retain-days", "0"])
            .status
            .success()
    );
}

#[tokio::test]
async fn event_maintenance_does_not_reap_leases_or_change_current_state() {
    use sqlx::Connection;
    let cli = Cli::new();
    let job = cli.job("Keep state");
    let task = cli.task(&job, "Keep lease");
    cli.claim(&task, "maintenance");
    let mut db = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(cli.dir.path().join("state.sqlite3")),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE task_leases SET data=json_set(data,'$.lease_expires_at',0)")
        .execute(&mut db)
        .await
        .unwrap();
    let before: String = sqlx::query_scalar("SELECT data FROM tasks WHERE id=?")
        .bind(&task)
        .fetch_one(&mut db)
        .await
        .unwrap();
    for args in [
        vec!["event", "maintain"],
        vec!["event", "maintain", "--apply"],
    ] {
        cli.ok(&args);
        let after: String = sqlx::query_scalar("SELECT data FROM tasks WHERE id=?")
            .bind(&task)
            .fetch_one(&mut db)
            .await
            .unwrap();
        assert_eq!(
            before, after,
            "maintenance must not run lifecycle operations"
        );
    }
}

#[test]
fn event_policy_is_enabled_by_default_and_can_be_configured_without_agentix() {
    let cli = Cli::new();
    let policy = cli.ok(&["event", "policy"]);
    assert_eq!(policy["enabled"], true);
    assert_eq!(policy["retain_days"], 30);
    assert_eq!(policy["interval_seconds"], 86400);
    let policy = cli.ok(&[
        "event",
        "policy",
        "--enabled",
        "false",
        "--retain-days",
        "7",
        "--interval-seconds",
        "3600",
    ]);
    assert_eq!(policy["enabled"], false);
    assert_eq!(policy["retain_days"], 7);
    assert_eq!(policy["interval_seconds"], 3600);
    assert!(
        !cli.run(&["event", "policy", "--retain-days", "0"])
            .status
            .success()
    );
}

#[tokio::test]
async fn event_list_reports_expired_history_without_changing_current_job() {
    use sqlx::Connection;
    let cli = Cli::new();
    let job = cli.job("Keep current job");
    let mut db = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(cli.dir.path().join("state.sqlite3")),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE task_events SET data=json_set(data,'$.occurred_at',0)")
        .execute(&mut db)
        .await
        .unwrap();
    cli.ok(&["event", "maintain", "--prune", "--apply"]);
    let events = cli.ok(&["event", "list"]);
    assert_eq!(events["history_truncated"], true);
    assert!(events["pruned_through"].as_i64().unwrap() > 0);
    assert_eq!(events["next_cursor"], events["pruned_through"]);
    assert_eq!(cli.ok(&["job", "show", &job])["title"], "Keep current job");
}

#[tokio::test]
async fn automatic_worker_drains_backlog_after_cli_exit() {
    use sqlx::Connection;
    let cli = Cli::new();
    cli.ok(&["event", "policy", "--enabled", "false"]);
    let mut db = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(cli.dir.path().join("state.sqlite3")),
    )
    .await
    .unwrap();
    for id in 0..150 {
        sqlx::query("INSERT INTO task_events(event_id,data) VALUES (?,?)")
            .bind(format!("expired_{id}"))
            .bind(json!({"occurred_at":0,"payload":{"title":"old"}}).to_string())
            .execute(&mut db)
            .await
            .unwrap();
    }
    cli.ok(&["event", "policy", "--enabled", "true"]);
    cli.job("Trigger autonomous maintenance");
    let drained = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let count: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM task_events WHERE event_id LIKE 'expired_%'",
            )
            .fetch_one(&mut db)
            .await
            .unwrap();
            if count == 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await;
    assert!(
        drained.is_ok(),
        "maintenance must continue without further user commands: {:?}",
        std::fs::read_to_string(cli.dir.path().join("state.maintenance.log"))
    );
}

#[test]
fn service_commands_are_top_level_and_old_memory_entrypoints_are_rejected() {
    for command in ["serve", "reload", "doctor", "status"] {
        let output = Command::new(env!("CARGO_BIN_EXE_taskix"))
            .args([command, "--help"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let old = Command::new(env!("CARGO_BIN_EXE_taskix"))
            .args(["memory", command, "--help"])
            .output()
            .unwrap();
        assert_eq!(old.status.code(), Some(2));
    }
}

#[cfg(any(unix, windows))]
#[test]
fn reload_requires_a_running_service_without_registering_a_project() {
    let cli = Cli::with_memory();
    assert_eq!(cli.ok(&["project", "list"]), json!([]));
    let output = cli.run(&["reload"]);
    assert_eq!(output.status.code(), Some(1));
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["ok"], false);
    assert_eq!(cli.ok(&["project", "list"]), json!([]));
}

#[path = "support/tracking.rs"]
mod tracking;

#[test]
fn doctor_pass_credentials_are_deferred_without_decryption() {
    for source in [
        "api_key_pass='test/key'",
        "api_key_env='TASKIX_DOCTOR_TEST_KEY'",
    ] {
        let cli = Cli::new();
        let path = cli.dir.path().join("config.toml");
        let original = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("{original}\n[memory.providers.openai]\nbase_url='http://localhost:9/v1'\nprotocol='openai_responses'\n{source}\n")).unwrap();
        let output = cli
            .command(&["doctor"])
            .env("TASKIX_MEMORY_ENABLED", "true")
            .env_remove("TASKIX_DOCTOR_TEST_KEY")
            .env("TASKIX_DOCTOR_TEST_KEY_PASS", "test/key")
            .env("PATH", cli.dir.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let data: Value = serde_json::from_slice(&output.stdout).unwrap();
        let config = &data["result"]["memory"]["configuration"];
        assert_eq!(config["protocol"], "openai_responses");
        assert!(config.get("api").is_none());
        let provider = &config["providers"][0];
        assert_eq!(provider["protocol"], "openai_responses");
        assert_eq!(provider["credential_source"], "pass", "{data}");
        assert!(provider["credentials_available"].is_null());
        assert_eq!(
            provider["credentials_check"],
            "deferred_to_provider_initialization"
        );
    }
}
