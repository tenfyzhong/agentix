use std::path::Path;
use std::process::Command;

#[cfg(unix)]
#[path = "../../../tests/support/setup_completions.rs"]
mod setup_completions;

#[cfg(unix)]
#[test]
fn fish_completes_the_setup_target_once() {
    setup_completions::assert_fish_setup_completion(&[
        "obsidian", "codex", "agy", "claude", "pi", "omp", "opencode",
    ]);
}

#[test]
#[allow(clippy::too_many_lines)] // Keep shell/config permutations and completion contracts together.
fn completions_skip_configuration_and_task_state_and_match_checked_in_files() {
    let directory = tempfile::tempdir().unwrap();
    let missing = directory.path().join("missing.toml");
    let invalid = directory.path().join("invalid.toml");
    let configured = directory.path().join("configured.toml");
    let database = directory.path().join("tasks.sqlite3");
    let config = agentix_task::Config {
        tracking: agentix_task::TrackingConfig::default(),
        schema_version: 1,
        storage: agentix_task::StorageConfig {
            path: database.clone(),
        },
        documents: agentix_task::DocumentConfig {
            root: directory.path().to_owned(),
            directory: "documents".into(),
            archive_directory: "Archived Projects".into(),
        },
    };
    std::fs::write(&invalid, "not valid TOML = [").unwrap();
    std::fs::write(&configured, toml::to_string(&config).unwrap()).unwrap();

    for (shell, file, registration) in [
        ("bash", "taskix.bash", "complete -F _taskix"),
        ("zsh", "_taskix", "#compdef taskix"),
        ("fish", "taskix.fish", "complete -c taskix"),
    ] {
        let checked_in = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../completions")
            .join(file);
        for config_path in [None, Some(&missing), Some(&invalid), Some(&configured)] {
            let mut command = Command::new(env!("CARGO_BIN_EXE_taskix"));
            if let Some(path) = config_path {
                command.arg("--config").arg(path);
            }
            let output = command
                .args(["--json", "completions", shell])
                .env("TASKIX_CONFIG", &invalid)
                .current_dir(directory.path())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{shell}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(output.stderr, b"");
            let script = String::from_utf8(output.stdout).unwrap();
            assert!(
                script.contains(registration),
                "{shell}: missing registration"
            );
            for command in [
                "memory",
                "projection-status",
                "backfill",
                "reindex",
                "init",
                "obsidian",
                "setup",
                "doctor",
                "sync",
                "project",
                "job",
                "task",
                "plan",
                "event",
                "context",
                "hook",
                "claim",
                "start",
                "done",
                "delete",
                "session-start",
                "completions",
            ] {
                assert!(script.contains(command), "{shell}: missing {command}");
            }
            for option in [
                "config",
                "lease-token",
                "idempotency-key",
                "ready",
                "file",
                "no-reload",
            ] {
                assert!(script.contains(option), "{shell}: missing {option}");
            }
            assert!(
                !script.contains("plugin-dir"),
                "obsolete TaskNotes installation option"
            );
            assert!(
                !script.contains("worker"),
                "internal worker must not be suggested to users"
            );
            assert_eq!(
                script,
                std::fs::read_to_string(&checked_in).unwrap(),
                "{shell}: run make completions to refresh the completion files"
            );
            assert!(!database.exists());
            assert!(!directory.path().join("documents").exists());
        }
    }
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 2);
}

#[test]
fn completions_require_a_supported_shell() {
    for arguments in [vec!["completions"], vec!["completions", "invalid-shell"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_taskix"))
            .args(&arguments)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(output.stdout, b"");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains("<SHELL>"), "unexpected error: {error}");
        if arguments.len() == 2 {
            for shell in ["bash", "zsh", "fish"] {
                assert!(error.contains(shell), "missing {shell}: {error}");
            }
        }
    }
}

#[test]
#[cfg(unix)]
fn bash_completes_nested_commands_options_and_paths() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("example config.toml"), "").unwrap();
    std::fs::write(directory.path().join("plan draft.md"), "").unwrap();
    let completion = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../completions/taskix.bash");
    for (words, index, expected) in [
        ("taskix ta", "1", "task"),
        ("taskix set", "1", "setup"),
        ("taskix setup ob", "2", "obsidian"),
        ("taskix setup co", "2", "codex"),
        ("taskix setup ag", "2", "agy"),
        ("taskix setup obsidian --no", "3", "--no-reload"),
        ("taskix setup agy --re", "3", "--ref"),
        ("taskix task cl", "2", "claim"),
        ("taskix task start --le", "3", "--lease-token"),
        ("taskix plan create --fi", "3", "--file"),
        ("taskix job list --ar", "3", "--archived"),
        ("taskix completions fi", "2", "fish"),
        ("taskix --config ex", "2", "example config.toml"),
        ("taskix plan create task_ID --file pl", "5", "plan draft.md"),
    ] {
        let output = Command::new("bash")
            .args([
                "--noprofile",
                "--norc",
                "-c",
                r#"source "$1"
read -r -a COMP_WORDS <<< "$2"
COMP_CWORD=$3
_taskix "${COMP_WORDS[0]}" "${COMP_WORDS[COMP_CWORD]}" "${COMP_WORDS[COMP_CWORD-1]}"
printf '%s\n' "${COMPREPLY[@]}""#,
                "completion-test",
            ])
            .arg(&completion)
            .args([words, index])
            .current_dir(directory.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{words}: {:?}", output.stderr);
        let candidates = String::from_utf8(output.stdout).unwrap();
        assert!(
            candidates.lines().any(|candidate| candidate == expected),
            "{words}: expected {expected:?}, got {candidates:?}"
        );
    }
}

#[cfg(any(unix, windows))]
#[test]
fn memory_commands_load_configuration_on_supported_platforms() {
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("config.toml");
    let task_config = agentix_task::Config {
        tracking: agentix_task::TrackingConfig::default(),
        schema_version: 1,
        storage: agentix_task::StorageConfig {
            path: directory.path().join("tasks.sqlite3"),
        },
        documents: agentix_task::DocumentConfig {
            root: directory.path().to_owned(),
            directory: "documents".into(),
            archive_directory: "Archived Projects".into(),
        },
    };
    std::fs::write(&config, toml::to_string(&task_config).unwrap()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_taskix"))
        .args(["--json", "status"])
        .env_remove("TASKIX_MEMORY_ENABLED")
        .env("TASKIX_CONFIG", &config)
        .current_dir(directory.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["result"]["memory"]["enabled"], false);
    assert_eq!(value["result"]["tasks"]["database_exists"], false);
    assert_eq!(value["result"]["online"], false);
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
}
