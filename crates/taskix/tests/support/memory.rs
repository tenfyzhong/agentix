use super::*;
use std::{
    process::Stdio,
    time::{Duration, Instant},
};

struct Daemon(std::process::Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn memory_cli_uses_the_environment_switch_without_a_memory_config_section() {
    let cli = Cli::new();
    for value in [
        None,
        Some(""),
        Some("false"),
        Some("0"),
        Some("TRUE"),
        Some("yes"),
        Some(" true "),
        Some("true"),
        Some("1"),
    ] {
        let mut command = cli.command(&["doctor"]);
        if let Some(value) = value {
            command.env("TASKIX_MEMORY_ENABLED", value);
        }
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let response: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            response["result"]["memory"]["enabled"],
            matches!(value, Some("true" | "1")),
            "value {value:?}"
        );
    }
    let context = cli.ok(&["memory", "context", "offline", "--turn", "disabled"]);
    assert_eq!(context["enabled"], false);
    assert_eq!(context["text"], "");
    assert_eq!(context["items"], json!([]));
    assert!(!cli.dir.path().join("memory.sqlite3").exists());
}

#[tokio::test]
async fn memory_offline_cli_reads_sourced_memories_without_upgrading_schema_27() {
    let cli = Cli::with_memory();
    let project = cli.ok(&[
        "project",
        "register",
        "--root",
        cli.dir.path().to_str().unwrap(),
    ]);
    let project = project["id"].as_str().unwrap();
    recovery_capture(&cli, "legacy");
    let path = cli.dir.path().join("state.sqlite3");
    let tasks = agentix_task::Store::open_read_only(&path).await.unwrap();
    let source = tasks.memory_sources(0, 1).await.unwrap().remove(0);
    drop(tasks);
    let memory = agentix_memory::MemoryStore::open(&cli.dir.path().join("memory.sqlite3"))
        .await
        .unwrap();
    memory
        .ingest(&serde_json::from_value(serde_json::to_value(&source).unwrap()).unwrap())
        .await
        .unwrap();
    let created = memory
        .create(
            project,
            serde_json::from_value(json!({
                "title":"Offline recovery","conclusion":"Offline recovery is required",
                "rationale":"User constraint","scope":"project","tags":[],"kind":"user_decision",
                "evidence":[{"receipt_id":source.receipt_id,"message_id":"legacy","quote":"Offline recovery is required"}]
            }))
            .unwrap(),
            agentix_memory::Actor::Agent,
        )
        .await
        .unwrap();
    drop(memory);
    let pool =
        sqlx::SqlitePool::connect_with(sqlx::sqlite::SqliteConnectOptions::new().filename(&path))
            .await
            .unwrap();
    sqlx::raw_sql(
        "DROP TABLE memory_pending_turns;
         DROP TABLE memory_source_job_bindings;
         PRAGMA user_version=27;",
    )
    .execute(&pool)
    .await
    .unwrap();

    let search = cli.ok(&["memory", "search", "recovery", "--project", project]);
    assert_eq!(search["mode"], "offline_fts");
    assert_eq!(search["memories"][0]["id"], created.id);
    let context = cli.ok(&[
        "memory",
        "context",
        "recovery",
        "--project",
        project,
        "--session",
        "host",
        "--turn",
        "t1",
    ]);
    assert_eq!(context["mode"], "offline_fts");
    assert_eq!(context["items"].as_array().unwrap().len(), 1);
    let list = cli.ok(&["memory", "list", "--project", project]);
    assert_eq!(list[0]["id"], created.id);
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(version, 27);
}

#[allow(clippy::too_many_lines)]
#[test]
fn memory_daemon_and_offline_fallback_survive_a_vault_outage_without_model_credentials() {
    let cli = Cli::with_memory();
    let help = cli.run(&["memory", "--help"]);
    assert!(
        help.status.success(),
        "{}",
        String::from_utf8_lossy(&help.stderr)
    );
    assert!(String::from_utf8_lossy(&help.stdout).contains("compact"));
    let project = cli.ok(&[
        "project",
        "register",
        "--root",
        cli.dir.path().to_str().unwrap(),
    ]);
    let project = project["id"].as_str().unwrap();
    let path = cli.dir.path().join("config.toml");
    let mut config = std::fs::read_to_string(&path).unwrap();
    config.push_str("\n[memory]\n[memory.providers.openai]\nprotocol='openai_responses'\nbase_url = 'http://127.0.0.1:9/v1'\n[memory.agent]\nmodel = 'gpt-6-astra'\nrequest_timeout_seconds = 1\n[memory.service]\npoll_interval_ms = 50\n");
    std::fs::write(&path, &config).unwrap();
    let capture = cli.dir.path().join("source.json");
    std::fs::write(&capture,json!({"turn_id":"turn","messages":[{"id":"message","role":"user","text":"External project constraint"}]}).to_string()).unwrap();
    cli.ok(&[
        "hook",
        "record",
        "--project",
        project,
        "--session",
        "discussion",
        "--file",
        capture.to_str().unwrap(),
    ]);
    cli.ok(&["hook", "session-end", "--session", "discussion"]);
    let log = std::fs::File::create(cli.dir.path().join("daemon.log")).unwrap();
    let mut daemon = Daemon(
        cli.command(&["serve"])
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let output = cli.run(&["status", "--project", project]);
        if output.status.success() {
            let status: Value = serde_json::from_slice(&output.stdout).unwrap();
            if status["result"]["memory"]["online"] == true
                && status["result"]["memory"]["sources"].as_i64().unwrap_or(0) > 0
            {
                break;
            }
        }
        assert!(
            daemon.0.try_wait().unwrap().is_none(),
            "{}",
            std::fs::read_to_string(cli.dir.path().join("daemon.log")).unwrap()
        );
        assert!(
            Instant::now() < deadline,
            "memory daemon failed to become ready"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    std::fs::remove_dir_all(cli.dir.path().join("vault")).unwrap();
    let input = cli.dir.path().join("memory.json");
    std::fs::write(&input,json!({"title":"离线约束","conclusion":"离线可用","rationale":"用户要求","scope":"project","tags":[],"kind":"user_decision","evidence":[]}).to_string()).unwrap();
    let created = cli.ok(&[
        "memory",
        "create",
        "--project",
        project,
        "--file",
        input.to_str().unwrap(),
    ]);
    let found = cli.ok(&["memory", "search", "离线", "--project", project]);
    assert_eq!(found["memories"][0]["id"], created["id"]);
    let context = cli.ok(&[
        "memory",
        "context",
        "离线",
        "--project",
        project,
        "--session",
        "host",
        "--turn",
        "t1",
    ]);
    assert_eq!(context["items"].as_array().unwrap().len(), 1);
    let context = cli.ok(&[
        "memory",
        "context",
        "离线",
        "--project",
        project,
        "--session",
        "host",
        "--turn",
        "t2",
    ]);
    assert_eq!(
        context["items"].as_array().unwrap().len(),
        1,
        "CLI reads do not imply host delivery"
    );
    daemon.0.kill().unwrap();
    daemon.0.wait().unwrap();
    std::fs::write(
        &path,
        config.replace("model = 'gpt-6-astra'", "model = false"),
    )
    .unwrap();
    let offline = cli.ok(&["memory", "search", "离线", "--project", project]);
    assert_eq!(offline["mode"], "offline_fts");
    assert_eq!(offline["memories"][0]["id"], created["id"]);
    assert!(
        !cli.run(&[
            "memory",
            "create",
            "--project",
            project,
            "--file",
            input.to_str().unwrap()
        ])
        .status
        .success()
    );
}

#[test]
fn memory_reload_rejects_ipc_limits_without_changing_the_running_configuration() {
    let cli = Cli::with_memory();
    cli.ok(&[
        "project",
        "register",
        "--root",
        cli.dir.path().to_str().unwrap(),
    ]);
    let path = cli.dir.path().join("config.toml");
    let base = std::fs::read_to_string(&path).unwrap();
    let config = format!(
        "{base}\n[memory]\n[memory.providers.openai]\nprotocol='openai_responses'\nbase_url='http://127.0.0.1:9/v1'\n[memory.agent]\nmodel='gpt-6-astra'\n"
    );
    std::fs::write(&path, &config).unwrap();
    let log_path = cli.dir.path().join("reload-service.log");
    let mut daemon = Daemon(
        cli.command(&["serve"])
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log_path).unwrap())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if cli.ok(&["status"])["memory"]["online"] == true {
            break;
        }
        assert!(
            daemon.0.try_wait().unwrap().is_none() && Instant::now() < deadline,
            "{}",
            std::fs::read_to_string(&log_path).unwrap()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::write(
        &path,
        format!("{config}\n[memory.service]\nmax_request_bytes=524288\n"),
    )
    .unwrap();
    let result = cli.run(&["reload"]);
    assert!(!result.status.success(), "IPC bounds require a restart");
    assert_eq!(cli.ok(&["status"])["memory"]["model"], "gpt-6-astra");
    assert_eq!(cli.ok(&["status"])["memory"]["enabled"], true);
    assert_eq!(cli.ok(&["status"])["online"], true);
    std::fs::write(&path, config.replace("gpt-6-astra", "gpt-6-sol")).unwrap();
    assert_eq!(cli.ok(&["reload"])["reloaded"], true);
    assert_eq!(cli.ok(&["status"])["memory"]["model"], "gpt-6-sol");
    std::fs::write(&path, format!("{config}reasoning_effort='low'\n")).unwrap();
    assert_eq!(cli.ok(&["reload"])["reloaded"], true);
    assert_eq!(cli.ok(&["status"])["memory"]["reasoning_effort"], "low");
    assert_eq!(
        cli.ok(&["doctor"])["memory"]["configuration"]["reasoning_effort"],
        "low"
    );
    std::fs::write(&path, format!("{config}reasoning_effort='loow'\n")).unwrap();
    assert!(!cli.run(&["reload"]).status.success());
    assert_eq!(cli.ok(&["status"])["memory"]["reasoning_effort"], "low");
}

#[allow(clippy::too_many_lines)]
#[test]
fn memory_service_restores_read_only_notes_through_the_real_cli() {
    let cli = Cli::with_memory();
    let project = cli.ok(&[
        "project",
        "register",
        "--root",
        cli.dir.path().to_str().unwrap(),
    ]);
    let id = project["id"].as_str().unwrap();
    let config_path = cli.dir.path().join("config.toml");
    let config = std::fs::read_to_string(&config_path).unwrap();
    std::fs::write(
        &config_path,
        format!(
            "{config}\n[memory]\n[memory.providers.openai]\nprotocol='openai_responses'\nbase_url='http://127.0.0.1:9/v1'\n"
        ),
    )
    .unwrap();
    let daemon = Daemon(
        cli.command(&["serve"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while cli.ok(&["status"])["memory"]["online"] != true {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    let input = cli.dir.path().join("memory-input.json");
    std::fs::write(&input, json!({"title":"Regional endpoint","conclusion":"Use regional service","rationale":"Residency policy","scope":"Production","conditions":[],"tags":[],"kind":"user_assertion","evidence":[]}).to_string()).unwrap();
    let memory = cli.ok(&[
        "memory",
        "create",
        "--project",
        id,
        "--file",
        input.to_str().unwrap(),
    ]);
    let memory_id = memory["id"].as_str().unwrap();
    cli.ok(&["memory", "sync", "--project", id]);
    let path = cli
        .dir
        .path()
        .join("vault")
        .join("Tasks ☃")
        .join("Projects")
        .join(project["key"].as_str().unwrap())
        .join("Memory")
        .join(format!("{memory_id}.md"));
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        text.replace("Use regional service", "Use European service"),
    )
    .unwrap();
    cli.ok(&["memory", "sync", "--project", id]);
    assert_eq!(
        cli.ok(&["memory", "show", memory_id, "--project", id])["content"]["conclusion"],
        "Use regional service"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    assert_eq!(
        cli.ok(&["memory", "projection-status", "--project", id])["pending"],
        0
    );
    drop(daemon);
    let relative = path
        .strip_prefix(cli.dir.path().join("vault"))
        .unwrap()
        .to_str()
        .unwrap();
    let document = cli.ok(&["memory", "document", relative]);
    assert_eq!(document["text"], text);
    let props: Value = serde_yaml::from_str(text.split("---").nth(1).unwrap()).unwrap();
    assert_eq!(
        props["project"],
        format!(
            "[[Tasks ☃/Projects/{}/Board|{}]]",
            project["key"].as_str().unwrap(),
            project["name"].as_str().unwrap()
        )
    );
    assert_eq!(props["project_id"], id);
    assert_eq!(document["path"], relative);
    let foreign = relative.replace(project["key"].as_str().unwrap(), "foreign-project");
    assert!(!cli.run(&["memory", "document", &foreign]).status.success());

    assert!(
        !cli.run(&["memory", "document", &format!("../{relative}")])
            .status
            .success()
    );
    cli.ok(&["project", "archive", id]);
    let archived_relative = std::path::PathBuf::from("Archived Projects")
        .join(project["key"].as_str().unwrap())
        .join("Memory")
        .join(format!("{memory_id}.md"));
    let archived_relative = archived_relative.to_str().unwrap();
    let archived_document = cli.ok(&["memory", "document", archived_relative]);
    assert_eq!(
        archived_document["text"],
        text.replace("Tasks ☃/Projects/", "Archived Projects/")
    );
    assert_eq!(archived_document["path"], archived_relative);
    assert!(
        archived_document["text"]
            .as_str()
            .unwrap()
            .contains("Archived Projects/")
    );
    assert!(
        archived_document["text"]
            .as_str()
            .unwrap()
            .contains("/Board|")
    );
    assert!(!path.exists());
    let daemon = Daemon(
        cli.command(&["serve"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while cli.ok(&["status"])["memory"]["online"] != true {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    cli.ok(&["memory", "sync", "--project", id]);
    cli.ok(&["project", "unarchive", id]);
    cli.ok(&["memory", "sync", "--project", id]);
    drop(daemon);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
}

fn start_memory(cli: &Cli, expected_sources: i64) -> Daemon {
    let log = std::fs::File::create(cli.dir.path().join("recovery.log")).unwrap();
    let mut daemon = Daemon(
        cli.command(&["serve"])
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let status = cli.run(&["status"]);
        if status.status.success() {
            let value: Value = serde_json::from_slice(&status.stdout).unwrap();
            if value["result"]["memory"]["online"] == true
                && value["result"]["memory"]["sources"] == expected_sources
            {
                return daemon;
            }
        }
        let exit = daemon.0.try_wait().unwrap();
        assert!(
            exit.is_none(),
            "memory startup for {expected_sources} sources exited with {exit:?}: {}",
            std::fs::read_to_string(cli.dir.path().join("recovery.log")).unwrap()
        );
        assert!(Instant::now() < deadline, "replay did not complete");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn stage_recovery_turn(cli: &Cli, turn: &str) {
    let path = cli.dir.path().join("capture.json");
    std::fs::write(&path, json!({"turn_id":turn,"messages":[{"id":turn,"role":"user","text":"Offline recovery is required"}]}).to_string()).unwrap();
    cli.ok(&[
        "hook",
        "record",
        "--session",
        "restore-session",
        "--file",
        path.to_str().unwrap(),
    ]);
}

fn recovery_capture(cli: &Cli, turn: &str) {
    stage_recovery_turn(cli, turn);
    cli.ok(&["hook", "pre-compact", "--session", "restore-session"]);
}

#[test]
fn memory_replay_retries_a_failed_acknowledged_receipt_after_later_receipts_succeed() {
    let cli = Cli::with_memory();
    cli.ok(&[
        "project",
        "register",
        "--root",
        cli.dir.path().to_str().unwrap(),
    ]);
    let path = cli.dir.path().join("config.toml");
    let config = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{config}\n[memory]\n[memory.providers.openai]\nprotocol='openai_responses'\nbase_url='http://127.0.0.1:9/v1'\n[memory.service]\npoll_interval_ms=20\n")).unwrap();
    for turn in ["first", "second", "third"] {
        recovery_capture(&cli, turn);
    }
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let memory_path = cli.dir.path().join("memory.sqlite3");
    runtime.block_on(async {
        let tasks = agentix_task::Store::open(&cli.dir.path().join("state.sqlite3")).await.unwrap();
        // A restored older memory database must replay receipts already acknowledged
        // by the newer task database. Fail only the second replay insertion.
        for source in tasks.memory_sources(0, 100).await.unwrap() {
            tasks.acknowledge_memory_source(&source.instance_id, &source.receipt_id).await.unwrap();
        }
        let _memory = agentix_memory::MemoryStore::open(&memory_path).await.unwrap();
        let pool = sqlx::SqlitePool::connect_with(sqlx::sqlite::SqliteConnectOptions::new().filename(&memory_path)).await.unwrap();
        sqlx::query("CREATE TRIGGER fail_replay BEFORE INSERT ON sources WHEN json_extract(NEW.data,'$.sequence')=2 BEGIN SELECT RAISE(FAIL,'injected transient replay failure'); END").execute(&pool).await.unwrap();
        pool.close().await;
    });
    let daemon = Daemon(
        cli.command(&["serve"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let status = cli.ok(&["status"]);
        if status["memory"]["background_errors"]
            .to_string()
            .contains("injected transient replay failure")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "injected replay failure was not observed"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // Keep the failure installed until the daemon stops, so recovery must cross restart.
    drop(daemon);
    runtime.block_on(async {
        let tasks = agentix_task::Store::open(&cli.dir.path().join("state.sqlite3"))
            .await
            .unwrap();
        let later = tasks.replay_memory_sources(2, 1).await.unwrap().remove(0);
        let memory = agentix_memory::MemoryStore::open(&memory_path)
            .await
            .unwrap();
        // Independent intake may have persisted a later source beyond the checkpoint.
        memory
            .ingest(&serde_json::from_value(serde_json::to_value(later).unwrap()).unwrap())
            .await
            .unwrap();
        let pool = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(&memory_path),
        )
        .await
        .unwrap();
        sqlx::query("DROP TRIGGER fail_replay")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    });
    // Restart also must not treat MAX(sequence)=3 as proof that receipt 2 exists.
    let _daemon = Daemon(
        cli.command(&["serve"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut count;
    loop {
        count = cli.ok(&["status"])["memory"]["sources"]
            .as_i64()
            .unwrap_or(0);
        if count == 3 || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        count, 3,
        "a failed replay receipt must remain recoverable after later successes and restart"
    );
}

fn database_snapshot(source: &std::path::Path, destination: &std::path::Path) {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let pool = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(source),
        )
        .await
        .unwrap();
        sqlx::query("VACUUM INTO ?")
            .bind(destination.to_str().unwrap())
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    });
}

#[cfg(unix)]
fn backup_and_restore_with_script(
    cli: &Cli,
    config_path: &std::path::Path,
    restored: &std::path::Path,
) {
    let script =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/taskix-backup.py");
    let archives = cli.dir.path().join("backups");
    let backup = Command::new("python3")
        .arg(&script)
        .arg("--config")
        .arg(config_path)
        .arg("--output-dir")
        .arg(&archives)
        .args(["--remote", "mock:archive", "--rclone", "/usr/bin/true"])
        .output()
        .unwrap();
    assert!(
        backup.status.success(),
        "{}",
        String::from_utf8_lossy(&backup.stderr)
    );
    let archive = std::fs::read_dir(&archives)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.to_string_lossy().ends_with(".tar.gz"))
        .unwrap();
    let restore = Command::new("python3")
        .arg(script)
        .arg("--restore")
        .arg(archive)
        .arg("--restore-dir")
        .arg(restored)
        .output()
        .unwrap();
    assert!(
        restore.status.success(),
        "{}",
        String::from_utf8_lossy(&restore.stderr)
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn memory_restore_replays_acknowledged_sources_and_rejects_a_forked_task_history() {
    let cli = Cli::with_memory();
    cli.ok(&[
        "project",
        "register",
        "--root",
        cli.dir.path().to_str().unwrap(),
    ]);
    let config_path = cli.dir.path().join("config.toml");
    let config = std::fs::read_to_string(&config_path).unwrap();
    std::fs::write(&config_path, format!("{config}\n[memory]\n[memory.providers.openai]\nprotocol='openai_responses'\nbase_url='http://127.0.0.1:9/v1'\n[memory.service]\npoll_interval_ms=50\n")).unwrap();
    recovery_capture(&cli, "first");
    let daemon = start_memory(&cli, 1);
    let memory_path = cli.dir.path().join("memory.sqlite3");
    let old_memory = cli.dir.path().join("old-memory.sqlite3");
    database_snapshot(&memory_path, &old_memory);
    drop(daemon);
    recovery_capture(&cli, "second");
    let daemon = start_memory(&cli, 2);
    // Confirm the outbox no longer exposes either receipt as pending.
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let tasks = agentix_task::Store::open(&cli.dir.path().join("state.sqlite3"))
            .await
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !tasks.memory_sources(0, 100).await.unwrap().is_empty() {
            assert!(Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    drop(daemon);
    // An offline snapshot safely folds a possible crash WAL before replacement.
    let discarded = cli.dir.path().join("discarded.sqlite3");
    database_snapshot(&memory_path, &discarded);
    for suffix in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", memory_path.display()));
    }
    std::fs::copy(old_memory, &memory_path).unwrap();
    let daemon = start_memory(&cli, 2);
    let restored = cli.dir.path().join("restored");
    #[cfg(unix)]
    backup_and_restore_with_script(&cli, &config_path, &restored);
    #[cfg(not(unix))]
    {
        // The backup script requires fcntl; exercise SQLite recovery on every platform.
        std::fs::create_dir(&restored).unwrap();
        database_snapshot(
            &cli.dir.path().join("state.sqlite3"),
            &restored.join("tasks.sqlite3"),
        );
        database_snapshot(&memory_path, &restored.join("memory.sqlite3"));
    }
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let memory = agentix_memory::MemoryStore::open_read_only(&restored.join("memory.sqlite3"))
            .await
            .unwrap();
        let tasks = agentix_task::Store::open(&restored.join("tasks.sqlite3"))
            .await
            .unwrap();
        let sources = memory.recovery_sources("", 100).await.unwrap();
        assert_eq!(sources.len(), 2);
        tasks
            .verify_memory_sources(
                &serde_json::from_value::<Vec<agentix_task::MemorySource>>(
                    serde_json::to_value(sources).unwrap(),
                )
                .unwrap(),
            )
            .await
            .unwrap();
    });
    drop(daemon);
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let pool = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(cli.dir.path().join("state.sqlite3")),
        )
        .await
        .unwrap();
        sqlx::query("UPDATE memory_source_outbox SET receipt_id='fork' WHERE sequence=1")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    });
    let log = cli.dir.path().join("forked.log");
    let mut daemon = Daemon(
        cli.command(&["serve"])
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let status = cli.ok(&["status"]);
        if status["tasks"]["online"] == true
            && std::fs::read_to_string(&log)
                .unwrap()
                .contains("histories differ")
        {
            assert_eq!(status["memory"]["online"], false);
            break;
        }
        assert!(daemon.0.try_wait().unwrap().is_none());
        assert!(
            Instant::now() < deadline,
            "{}",
            std::fs::read_to_string(&log).unwrap()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn memory_diagnostics_handle_a_missing_database_directory_without_creating_it() {
    let cli = Cli::with_memory();
    let path = cli.dir.path().join("config.toml");
    let config = std::fs::read_to_string(&path).unwrap();
    let directory = cli.dir.path().join("uninitialized");
    let database = directory.join("memory.sqlite3");
    std::fs::write(
        &path,
        format!(
            "{config}\n[memory]\n[memory.storage]\npath={}\n",
            serde_json::to_string(&database).unwrap()
        ),
    )
    .unwrap();
    let doctor = cli.ok(&["doctor"]);
    assert_eq!(doctor["online"], false);
    assert_eq!(doctor["memory"]["database"]["exists"], false);
    let status = cli.ok(&["status"]);
    assert_eq!(status["memory"]["initialized"], false);
    assert_eq!(status["online"], false);
    assert!(!directory.exists());
}

#[test]
fn memory_doctor_reports_invalid_model_configuration_without_a_provider_request() {
    let cli = Cli::with_memory();
    let path = cli.dir.path().join("config.toml");
    let config = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        format!("{config}\n[memory]\n[memory.agent]\nmodel=false\n"),
    )
    .unwrap();
    let result = cli.ok(&["doctor"]);
    assert_eq!(result["memory"]["configuration"]["valid"], false);
    assert_eq!(result["memory"]["database"]["exists"], false);
    assert!(!cli.dir.path().join("memory.sqlite3").exists());
}

#[path = "../../../agentix-memory/tests/support/http.rs"]
mod provider_http;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn memory_visible_turn_to_mock_model_to_real_host_hook_end_to_end() {
    fn response(name: &str, args: &Value) -> (u16, Value) {
        (
            200,
            json!({"status":"completed","output":[{"type":"function_call","call_id":name,"name":name,"arguments":args.to_string()}]}),
        )
    }
    let cli = Cli::with_memory();
    cli.ok(&[
        "project",
        "register",
        "--root",
        cli.dir.path().to_str().unwrap(),
    ]);
    recovery_capture(&cli, "first");
    let tasks = agentix_task::Store::open(&cli.dir.path().join("state.sqlite3"))
        .await
        .unwrap();
    let source = tasks.memory_sources(0, 1).await.unwrap().remove(0);
    let candidate = json!({"fact":{"entity":"project","attribute":"recovery.mode","qualifiers":[],"value":"offline"},"title":"Offline recovery","conclusion":"Offline recovery is required","rationale":"User constraint","scope":"project","conditions":[],"valid_until":null,"tags":[],"kind":"user_decision","evidence":[{"receipt_id":source.receipt_id,"message_id":"first","quote":"Offline recovery is required"}]});
    let server = provider_http::MockHttp::start(vec![
        response("repo_read", &json!({"path":"README.md","offset":0})),
        response("submit_candidates", &json!({"candidates":[candidate]})),
        response("memory_search", &json!({"query":"Offline recovery"})),
        response("submit_decisions", &json!({"decisions":[{"candidate":0,"action":"create","target":null,"expected_revision":null,"content":null,"reason":"New external constraint"}]})),
    ]).await;
    std::fs::write(cli.dir.path().join("README.md"), "Repository overview").unwrap();
    let config_path = cli.dir.path().join("config.toml");
    let config = std::fs::read_to_string(&config_path).unwrap();
    std::fs::write(&config_path, format!("{config}\n[memory]\n[memory.providers.mock]\nprotocol='openai_responses'\nbase_url={}\n[memory.agent]\nprovider='mock'\nrepository_review_interval_seconds=0\n[memory.service]\npoll_interval_ms=50\n", json!(server.url))).unwrap();
    let _daemon = start_memory(&cli, 1);
    let receipt = cli.ok(&[
        "memory",
        "receipt",
        &source.receipt_id,
        "--wait-seconds",
        "10",
    ]);
    assert_eq!(receipt["complete"], true, "{receipt}");
    let memories = cli.ok(&["memory", "search", "Offline recovery"]);
    assert_eq!(
        memories["memories"][0]["content"]["evidence"][0]["receipt_id"],
        source.receipt_id
    );
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let binary_dir = std::path::Path::new(env!("CARGO_BIN_EXE_taskix"))
        .parent()
        .unwrap();
    let mut paths = vec![binary_dir.to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let host = Command::new("node")
        .arg("--test")
        .arg(root.join("plugins/taskix-manager/tests/support/memory-service.mjs"))
        .env("PATH", std::env::join_paths(paths).unwrap())
        .env("TASKIX_CONFIG", config_path)
        .env("TASKIX_MEMORY_ENABLED", "true")
        .current_dir(cli.dir.path())
        .output()
        .unwrap();
    assert!(
        host.status.success(),
        "{}{}",
        String::from_utf8_lossy(&host.stdout),
        String::from_utf8_lossy(&host.stderr)
    );
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 4);
    assert_eq!(
        requests[2].1["input"].as_array().unwrap().len(),
        1,
        "consolidation must start with fresh context"
    );
}

async fn wait_for_memory_receipt(cli: &Cli, receipt_id: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let output = cli.run(&["memory", "receipt", receipt_id]);
        let response: Value = serde_json::from_slice(&output.stdout).unwrap();
        if output.status.success() {
            let receipt = &response["result"];
            if receipt["complete"] == true {
                break;
            }
            assert!(
                receipt["states"]["failed"].as_u64().unwrap_or_default() == 0
                    && receipt["states"]["cancelled"].as_u64().unwrap_or_default() == 0,
                "{receipt_id}: {receipt}"
            );
        } else {
            // The task outbox can expose a receipt before Memory has imported its source.
            assert_eq!(
                response["error"]["message"], "not_found: memory source",
                "{receipt_id}: {response}"
            );
        }
        assert!(Instant::now() < deadline, "{receipt_id}: {response}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn memory_extracts_compact_and_exit_sources_without_calling_decisions() {
    let cli = Cli::with_memory();
    cli.ok(&[
        "project",
        "register",
        "--root",
        cli.dir.path().to_str().unwrap(),
    ]);
    let decision = provider_http::MockHttp::start(vec![(
        200,
        json!({
            "answers": {"memory_triage": {"type": "choice", "choice": "skip", "confidence": 0.99,
                "probabilities": {"skip": 0.99, "extract": 0.005, "uncertain": 0.005}}}
        }),
    )])
    .await;
    let extraction = (
        200,
        json!({
            "status": "completed",
            "output": [{"type": "function_call", "call_id": "finish", "name": "submit_candidates",
                        "arguments": "{\"candidates\":[]}"}]
        }),
    );
    let model = provider_http::MockHttp::start(vec![extraction.clone(), extraction]).await;
    let path = cli.dir.path().join("config.toml");
    let config = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{config}\n[memory]\n[memory.providers.mock]\nprotocol='openai_responses'\nbase_url='{}'\n[memory.agent]\nprovider='mock'\nrepository_review_interval_seconds=0\n[memory.service]\npoll_interval_ms=20\n", model.url)).unwrap();

    stage_recovery_turn(&cli, "compacted");
    let tasks = agentix_task::Store::open(&cli.dir.path().join("state.sqlite3"))
        .await
        .unwrap();
    assert!(tasks.replay_memory_sources(0, 10).await.unwrap().is_empty());

    let _daemon = Daemon(
        cli.command(&["serve"])
            .env("TASKIX_DECISION_ENABLED", "true")
            .env("TASKIX_DECISION_PROVIDER", "typesafe")
            .env("TASKIX_DECISION_PROTOCOL", "typesafe")
            .env("TASKIX_DECISION_URL", format!("{}/evaluate", decision.url))
            .env("TASKIX_DECISION_API_KEY", "mock-key")
            .env("TASKIX_DECISION_MODEL", "jev-fixture")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while cli.ok(&["status"])["memory"]["online"] != true {
        assert!(Instant::now() < deadline, "Memory service did not start");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut cursor = 0;
    for (boundary, turn) in [("pre-compact", "compacted"), ("session-end", "exited")] {
        if turn == "exited" {
            stage_recovery_turn(&cli, turn);
        }
        assert!(
            tasks
                .replay_memory_sources(cursor, 10)
                .await
                .unwrap()
                .is_empty()
        );
        cli.ok(&["hook", boundary, "--session", "restore-session"]);
        let sources = tasks.replay_memory_sources(cursor, 10).await.unwrap();
        assert_eq!(sources.len(), 1);
        let source = &sources[0];
        assert_eq!(source.turn_id, turn);
        wait_for_memory_receipt(&cli, &source.receipt_id).await;
        cursor = source.sequence;
    }
    assert_eq!(
        model.requests.lock().unwrap().len(),
        2,
        "both sources reach the extractor"
    );
    assert!(
        decision.requests.lock().unwrap().is_empty(),
        "Memory must not call Decisions"
    );
}

#[test]
fn service_file_logging_writes_lifecycle_and_rejects_reload_changes() {
    let cli = Cli::with_memory();
    let path = cli.dir.path().join("config.toml");
    let base = std::fs::read_to_string(&path).unwrap();
    let log = cli.dir.path().join("logs/taskix.log");
    let config = format!(
        "{base}\n[logging]\nlevel='info'\n[logging.file]\nenabled=true\npath='{}'\nrotation='never'\nmax_files=2\n",
        log.display()
    );
    std::fs::write(&path, &config).unwrap();
    cli.ok(&["context", "--session", "logging"]);
    let config = format!(
        "{config}\n[memory.providers.openai]\nprotocol='openai_responses'\nbase_url='http://127.0.0.1:9/v1'\n[memory.agent]\nmodel='gpt-6-astra'\n"
    );
    std::fs::write(&path, &config).unwrap();
    let daemon = start_memory(&cli, 0);
    cli.ok(&["reload"]);
    std::fs::write(&path, config.replace("level='info'", "level='debug'")).unwrap();
    let output = cli.run(&["reload"]);
    assert!(!output.status.success(), "logging changes require restart");
    assert!(String::from_utf8_lossy(&output.stdout).contains("logging"));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        if text.contains("memory service listening") && text.contains("configuration reloaded") {
            assert!(!text.contains('\u{1b}'));
            break;
        }
        assert!(Instant::now() < deadline, "missing file logs: {text}");
        std::thread::sleep(Duration::from_millis(20));
    }
    #[cfg(unix)]
    {
        let mut daemon = daemon;
        assert!(
            Command::new("/bin/kill")
                .args(["-TERM", &daemon.0.id().to_string()])
                .status()
                .unwrap()
                .success()
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = daemon.0.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            assert!(Instant::now() < deadline, "service did not shut down");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            std::fs::read_to_string(&log)
                .unwrap()
                .contains("taskix service stopped")
        );
    }
    #[cfg(not(unix))]
    drop(daemon);
}

#[test]
fn service_file_logging_flushes_startup_errors() {
    let cli = Cli::with_memory();
    let path = cli.dir.path().join("config.toml");
    let base = std::fs::read_to_string(&path).unwrap();
    let log = cli.dir.path().join("startup.log");
    std::fs::write(
        &path,
        format!(
            "{base}\n[logging.file]\nenabled=true\npath='{}'\nrotation='never'\n",
            log.display()
        ),
    )
    .unwrap();
    std::fs::remove_file(cli.dir.path().join("state.sqlite3")).unwrap();
    let output = cli.run(&["serve"]);
    assert!(!output.status.success());
    let text = std::fs::read_to_string(log).expect("startup errors must reach file logging");
    assert!(text.contains("task database must be initialized"), "{text}");
}

#[test]
fn service_file_logging_validates_configuration_before_starting() {
    for (setting, expected) in [
        ("[logging]\nlevel=''", "logging.level"),
        ("[logging]\nlevel='['", "logging.level"),
        (
            "[logging.file]\nenabled=true\nmax_files=0",
            "logging.file.max_files",
        ),
        (
            "[logging.file]\nenabled=true\npath='/'",
            "logging.file.path",
        ),
        ("[logging.file]\nrotation='weekly'", "weekly"),
    ] {
        let cli = Cli::with_memory();
        let path = cli.dir.path().join("config.toml");
        let base = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("{base}\n{setting}\n")).unwrap();
        std::fs::remove_file(cli.dir.path().join("state.sqlite3")).unwrap();
        let output = cli
            .command(&["serve"])
            .env_remove("RUST_LOG")
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stdout).contains(expected),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}

#[test]
fn service_file_logging_honors_rotation_disabled_and_configured_filter_despite_rust_log() {
    for (rotation, enabled, level) in [
        ("daily", true, "error"),
        ("hourly", true, "error"),
        ("minutely", true, "error"),
        ("never", false, "error"),
        ("never", true, "off"),
    ] {
        let cli = Cli::with_memory();
        let path = cli.dir.path().join("config.toml");
        let base = std::fs::read_to_string(&path).unwrap();
        let logs = cli.dir.path().join("logs");
        std::fs::write(&path, format!("{base}\n[logging]\nlevel='{level}'\n[logging.file]\nenabled={enabled}\npath='{}'\nrotation='{rotation}'\n", logs.join("taskix.log").display())).unwrap();
        std::fs::remove_file(cli.dir.path().join("state.sqlite3")).unwrap();
        let output = cli
            .command(&["serve"])
            .env("RUST_LOG", if level == "off" { "error" } else { "off" })
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert_eq!(
            String::from_utf8_lossy(&output.stderr).contains("taskix service failed"),
            level == "error"
        );
        if !enabled {
            assert!(!logs.exists());
            continue;
        }
        let files: Vec<_> = std::fs::read_dir(logs)
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(files.len(), 1);
        let name = files[0].file_name().to_string_lossy().into_owned();
        if rotation == "never" {
            assert_eq!(name, "taskix.log");
        } else {
            assert!(name.starts_with("taskix.log."), "{name}");
        }
        let text = std::fs::read_to_string(files[0].path()).unwrap();
        assert_eq!(text.contains("taskix service failed"), level == "error");
    }
}

#[test]
fn service_file_logging_prunes_old_rotations_without_removing_other_files() {
    let cli = Cli::with_memory();
    let path = cli.dir.path().join("config.toml");
    let base = std::fs::read_to_string(&path).unwrap();
    let logs = cli.dir.path().join("logs");
    std::fs::create_dir(&logs).unwrap();
    for day in ["2000-01-01", "2000-01-02", "2000-01-03"] {
        std::fs::write(logs.join(format!("taskix.log.{day}")), day).unwrap();
    }
    std::fs::write(logs.join("other.log"), "preserve").unwrap();
    std::fs::write(
        &path,
        format!(
            "{base}\n[logging.file]\nenabled=true\npath='{}'\nrotation='daily'\nmax_files=2\n",
            logs.join("taskix.log").display()
        ),
    )
    .unwrap();
    std::fs::remove_file(cli.dir.path().join("state.sqlite3")).unwrap();
    assert!(!cli.run(&["serve"]).status.success());
    assert_eq!(std::fs::read_dir(&logs).unwrap().count(), 3);
    assert_eq!(
        std::fs::read_to_string(logs.join("other.log")).unwrap(),
        "preserve"
    );
    // The appender orders by creation time, which may tie on some filesystems.
    let old_logs = ["2000-01-01", "2000-01-02", "2000-01-03"]
        .into_iter()
        .filter(|day| logs.join(format!("taskix.log.{day}")).exists())
        .count();
    assert_eq!(old_logs, 1);
    let current = std::fs::read_dir(&logs)
        .unwrap()
        .map(Result::unwrap)
        .find(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.starts_with("taskix.log.") && !name.starts_with("taskix.log.2000-")
        })
        .expect("current log must be retained");
    assert!(
        std::fs::read_to_string(current.path())
            .unwrap()
            .contains("task database must be initialized")
    );
}

#[test]
fn service_diagnostics_report_metrics_without_memory() {
    let cli = Cli::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let path = cli.dir.path().join("config.toml");
    let config = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        format!("{config}\n[metrics]\nenabled=true\nlisten='{address}'\n"),
    )
    .unwrap();
    for command in ["status", "doctor"] {
        let result = cli.ok(&[command]);
        assert_eq!(result["metrics"]["enabled"], true);
        assert_eq!(result["metrics"]["online"], false);
        assert_eq!(result["online"], false);
    }
    let mut daemon = Daemon(
        cli.command(&["serve"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let result = cli.ok(&["status"]);
        // Metrics and task IPC become reachable independently during startup.
        if result["metrics"]["online"] == true && result["online"] == true {
            assert_eq!(result["memory"]["enabled"], false);
            break;
        }
        assert!(daemon.0.try_wait().unwrap().is_none());
        assert!(
            Instant::now() < deadline,
            "services never became ready: {result}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let doctor = cli.ok(&["doctor"]);
    assert_eq!(doctor["online"], true);
    assert_eq!(doctor["metrics"]["online"], true);
    assert!(doctor["tasks"]["missing_plans"].is_array());
    assert!(!cli.dir.path().join("memory.sqlite3").exists());
    for command in ["status", "doctor"] {
        assert_eq!(cli.run(&["memory", command]).status.code(), Some(2));
    }
}

#[test]
fn service_diagnostics_report_invalid_metrics_configuration_without_secrets() {
    let cli = Cli::new();
    let path = cli.dir.path().join("config.toml");
    let config = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        format!("{config}\n[metrics]\nenabled=true\nlisten='secret-invalid-address'\n"),
    )
    .unwrap();
    for command in ["doctor", "status"] {
        let result = cli.ok(&[command]);
        assert_eq!(result["metrics"]["configuration_valid"], false);
        assert_eq!(result["metrics"]["online"], false);
        assert!(!result.to_string().contains("secret-invalid-address"));
    }
}

#[test]
fn service_doctor_does_not_initialize_a_missing_task_database() {
    let cli = Cli::new();
    std::fs::remove_file(cli.dir.path().join("state.sqlite3")).unwrap();
    let result = cli.ok(&["doctor"]);
    assert_eq!(result["tasks"]["database_exists"], false);
    assert_eq!(result["tasks"]["healthy"], false);
    assert!(!cli.dir.path().join("state.sqlite3").exists());
}
