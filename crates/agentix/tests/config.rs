use std::path::Path;

use agentix::{AgentConfig, Config, ImChannel, LogRotation, add_feishu_owner, add_telegram_owner};

#[test]
fn multi_backend_configuration_expands_paths_and_rejects_ambiguity() {
    let base = "[channel]\nkind='telegram'\n[channel.telegram]\ntoken='test'\n[storage]\npath='~/state.db'\n";
    let agents = "[[agents]]\nkind='codex'\n[[agents]]\nkind='pi'\ncommand='~/bin/pi'\nsession_dir='~/.pi/agent/sessions'\n[[agents]]\nkind='omp'\nsession_dir='~/.omp/agent/sessions'\n";
    let config = Config::from_toml(&format!("{base}{agents}")).unwrap();
    assert_eq!(config.selected_agents().len(), 3);
    assert!(Config::from_toml(&format!("{base}{agents}[agent]\nkind='codex'\n")).is_err());
    assert!(
        Config::from_toml(&format!(
            "{base}{agents}[[agents]]\nkind='pi'\nsession_dir='/tmp'\n"
        ))
        .is_err()
    );
    assert!(Config::from_toml(base).is_err());
}

#[test]
fn native_backends_accept_explicit_bridge_and_use_home() {
    let text = "[channel]\nkind='telegram'\n[channel.telegram]\ntoken='test'\n[storage]\npath='/tmp/state'\n[agent]\nkind='pi'\nsession_dir='/tmp/sessions'\nbridge_extension='~/bridge/pi.ts'\n";
    let config = Config::from_toml(text).unwrap();
    let AgentConfig::Pi {
        bridge_extension, ..
    } = config.agent.unwrap()
    else {
        panic!("Pi config");
    };
    assert!(bridge_extension.unwrap().ends_with("bridge/pi.ts"));
    assert_eq!(config.multiplexer.home_dir, dirs::home_dir().unwrap());
}

fn credential_config(kind: &str, tables: &str) -> String {
    format!(
        r#"[channel]
kind = "{kind}"
[agent]
kind = "codex"
[storage]
path = "/tmp/agentix.sqlite3"
{tables}
"#
    )
}

#[test]
fn telegram_rejects_the_removed_threaded_mode_option() {
    let config = credential_config("telegram", "[channel.telegram]\ntoken='token'");
    assert!(Config::from_toml(&config).is_ok());
    let error = Config::from_toml(&format!("{config}threaded_mode = false\n")).unwrap_err();
    assert!(format!("{error:#}").contains("unknown field `threaded_mode`"));
}

#[test]
fn task_board_configuration_is_optional_and_expands_home() {
    let base = credential_config("telegram", "[channel.telegram]\ntoken='token'");
    assert!(Config::from_toml(&base).unwrap().task_board.is_none());
    let config = Config::from_toml(&format!(
        "{base}\n[task_board]\nconfig='~/.config/taskix/config.toml'\n"
    ))
    .unwrap();
    let task_board = config.task_board.unwrap();
    assert!(!task_board.enable);
    assert!(task_board.config.is_absolute());
}

#[test]
fn accepts_explicit_task_board_enable_switch() {
    let base = credential_config("telegram", "[channel.telegram]\ntoken='token'");
    for enable in [false, true] {
        let config = Config::from_toml(&format!(
            "{base}\n[task_board]\nenable={enable}\nconfig='~/.config/taskix/config.toml'\n"
        ))
        .unwrap();
        assert_eq!(config.task_board.unwrap().enable, enable);
    }
}

#[test]
fn legacy_network_proxy_is_ignored() {
    let base = credential_config("telegram", "[channel.telegram]\ntoken='token'");
    for proxy in [
        "",
        "not-a-proxy",
        "http://user:private-password@proxy.example/path",
    ] {
        Config::from_toml(&format!("{base}\n[network]\nproxy='{proxy}'")).unwrap();
    }
}

#[test]
fn accepts_inline_channel_credentials_without_environment_lookup() {
    for (kind, tables) in [
        (
            "telegram",
            "[channel.telegram]\ntoken = '123:literal-token'\n[channel.feishu]",
        ),
        (
            "feishu",
            "[channel.feishu]\napp_id = 'cli_literal'\napp_secret = 'literal-secret'\n[channel.telegram]",
        ),
    ] {
        Config::from_toml(&credential_config(kind, tables)).unwrap();
    }
}

#[test]
fn rejects_missing_or_blank_selected_channel_credentials() {
    for (kind, field, other) in [
        ("telegram", "token", ""),
        ("feishu", "app_id", "app_secret = 'literal-secret'"),
        ("feishu", "app_secret", "app_id = 'cli_literal'"),
    ] {
        for value in [None, Some(""), Some("   ")] {
            let mut table = format!("[channel.{kind}]\n{other}\n");
            if let Some(value) = value {
                table.push_str(&format!("{field} = '{value}'\n"));
            }
            let error = Config::from_toml(&credential_config(kind, &table)).unwrap_err();
            assert!(
                format!("{error:#}").contains(&format!("channel.{kind}.{field}")),
                "unexpected error: {error:#}"
            );
            assert!(!format!("{error:#}").contains("literal-secret"));
        }
    }
}

#[test]
fn rejects_legacy_credential_environment_fields() {
    for (kind, field) in [
        ("telegram", "token_env"),
        ("feishu", "app_id_env"),
        ("feishu", "app_secret_env"),
    ] {
        let table = format!("[channel.{kind}]\n{field} = 'OLD_CREDENTIAL_VARIABLE'");
        let error = Config::from_toml(&credential_config(kind, &table)).unwrap_err();
        assert!(format!("{error:#}").contains(&format!("unknown field `{field}`")));
    }
}

#[test]
fn logging_defaults_to_info_on_stderr_only() {
    let config = Config::from_toml(
        r#"
[channel]
kind = "telegram"
[channel.telegram]
token = "mock-token"
[agent]
kind = "codex"
[storage]
path = "/tmp/agentix.sqlite3"
"#,
    )
    .unwrap();

    assert_eq!(config.logging.level, "info");
    assert!(!config.logging.file.enabled);
    assert_eq!(config.logging.file.rotation, LogRotation::Daily);
    assert_eq!(config.logging.file.max_files, 7);
}

#[test]
fn parses_and_expands_rotating_file_logging_configuration() {
    let config = Config::from_toml(
        r#"
[logging]
level = "agentix=debug,agentix_codex=trace"

[logging.file]
enabled = true
path = "~/.local/state/agentix/agentix.log"
rotation = "hourly"
max_files = 12

[channel]
kind = "telegram"
[channel.telegram]
token = "mock-token"
[agent]
kind = "codex"
[storage]
path = "/tmp/agentix.sqlite3"
"#,
    )
    .unwrap();

    assert_eq!(config.logging.level, "agentix=debug,agentix_codex=trace");
    assert!(config.logging.file.enabled);
    assert_eq!(config.logging.file.rotation, LogRotation::Hourly);
    assert_eq!(config.logging.file.max_files, 12);
    assert_eq!(
        config.logging.file.path,
        dirs::home_dir()
            .unwrap()
            .join(".local/state/agentix/agentix.log")
    );
}

#[test]
fn rejects_file_logging_without_retained_files() {
    let error = Config::from_toml(
        r#"
[logging.file]
enabled = true
path = "/tmp/agentix.log"
max_files = 0
[channel]
kind = "telegram"
[channel.telegram]
token = "mock-token"
[agent]
kind = "codex"
[storage]
path = "/tmp/agentix.sqlite3"
"#,
    )
    .unwrap_err();

    assert!(error.to_string().contains("logging.file.max_files"));
}

#[test]
fn parses_a_codex_telegram_configuration_with_inline_credentials() {
    let config = Config::from_toml(
        r#"
[channel]
kind = "telegram"

[agent]
kind = "codex"
endpoint = "unix:///tmp/codex.sock"

[storage]
path = "/tmp/agentix.sqlite3"

[channel.telegram]
token = "mock-token"
owner_user_ids = [42]
"#,
    )
    .unwrap();

    assert_eq!(config.channel.kind, ImChannel::Telegram);
    #[cfg(unix)]
    assert_eq!(
        config.server.endpoint,
        format!(
            "unix://{}",
            dirs::home_dir()
                .unwrap()
                .join(".local/share/agentix/control.sock")
                .display()
        )
    );
    #[cfg(windows)]
    assert_eq!(config.server.endpoint, "tcp://127.0.0.1:32198");

    let AgentConfig::Codex { command, .. } = config.agent.unwrap() else {
        panic!("expected Codex configuration");
    };
    assert_eq!(command, Path::new("codex"));
    assert_eq!(config.multiplexer.home_dir, dirs::home_dir().unwrap());
    assert_eq!(config.channel.telegram.unwrap().owner_user_ids, vec![42]);
}

#[test]
fn accepts_an_explicit_codex_command_for_daemon_startup() {
    let config = Config::from_toml(
        r#"
[channel]
kind = "telegram"

[agent]
kind = "codex"
command = "/opt/codex/bin/codex"

[storage]
path = "/tmp/agentix.sqlite3"

[channel.telegram]
token = "mock-token"
owner_user_ids = [42]
"#,
    )
    .unwrap();

    let AgentConfig::Codex { command, .. } = config.agent.unwrap() else {
        panic!("expected Codex configuration");
    };
    assert_eq!(command, Path::new("/opt/codex/bin/codex"));
}

#[test]
fn expands_home_in_codex_configuration_paths() {
    let home = dirs::home_dir().expect("the test user should have a home directory");
    let config = Config::from_toml(
        r#"
[channel]
kind = "telegram"

[agent]
kind = "codex"
command = "~/.local/bin/codex"
endpoint = "unix://~/.codex/custom.sock"

[storage]
path = "~/.local/share/agentix/state.sqlite3"

[channel.telegram]
token = "mock-token"
owner_user_ids = [42]
"#,
    )
    .unwrap();

    let AgentConfig::Codex {
        command, endpoint, ..
    } = config.agent.unwrap()
    else {
        panic!("expected Codex configuration");
    };
    assert_eq!(command, home.join(".local/bin/codex"));
    assert_eq!(
        endpoint,
        format!("unix://{}", home.join(".codex/custom.sock").display())
    );
    assert_eq!(config.multiplexer.home_dir, home);
    assert_eq!(
        config.storage.path,
        home.join(".local/share/agentix/state.sqlite3")
    );
}

#[test]
fn rejects_the_removed_agent_directory_alias() {
    let base = credential_config("telegram", "[channel.telegram]\ntoken='test'");
    let text = base.replace(
        "kind = \"codex\"",
        "kind = \"codex\"\nmultiplexer_directory = \"~/workspace\"",
    );
    assert!(Config::from_toml(&text).is_err());
}

#[test]
fn expands_home_in_pi_and_oh_my_pi_configuration_paths() {
    let home = dirs::home_dir().expect("the test user should have a home directory");

    for (kind, command, session_dir) in [
        ("pi", "~/.local/bin/pi", "~/.pi/agent/sessions"),
        ("oh-my-pi", "~/.local/bin/omp", "~/.omp/agent/sessions"),
    ] {
        let config = Config::from_toml(&format!(
            r#"
[channel]
kind = "telegram"

[agent]
kind = "{kind}"
command = "{command}"
session_dir = "{session_dir}"

[storage]
path = "~/agentix.sqlite3"

[channel.telegram]
token = "mock-token"
owner_user_ids = [42]
"#
        ))
        .unwrap();

        let (actual_command, actual_session_dir) = match config.agent.unwrap() {
            AgentConfig::Pi {
                command,
                session_dir,
                ..
            }
            | AgentConfig::OhMyPi {
                command,
                session_dir,
                ..
            } => (command, session_dir),
            AgentConfig::Antigravity { .. }
            | AgentConfig::Codex { .. }
            | AgentConfig::Claude { .. }
            | AgentConfig::OpenCode { .. } => {
                panic!("expected a Pi-compatible configuration")
            }
        };
        assert_eq!(actual_command, home.join(command.trim_start_matches("~/")));
        assert_eq!(
            actual_session_dir,
            home.join(session_dir.trim_start_matches("~/"))
        );
        assert_eq!(config.storage.path, home.join("agentix.sqlite3"));
    }
}

#[test]
fn expands_a_standalone_home_marker() {
    let home = dirs::home_dir().expect("the test user should have a home directory");
    let config = Config::from_toml(
        r#"
[channel]
kind = "telegram"

[agent]
kind = "codex"

[storage]
path = "~"

[channel.telegram]
token = "mock-token"
owner_user_ids = [42]
"#,
    )
    .unwrap();

    assert_eq!(config.storage.path, home);
}

#[test]
fn leaves_named_user_tildes_unchanged() {
    let config = Config::from_toml(
        r#"
[channel]
kind = "telegram"

[agent]
kind = "codex"
command = "~someone/bin/codex"
endpoint = "unix://~someone/.codex/socket"

[storage]
path = "~someone/agentix.sqlite3"

[channel.telegram]
token = "mock-token"
owner_user_ids = [42]
"#,
    )
    .unwrap();

    let AgentConfig::Codex {
        command, endpoint, ..
    } = config.agent.unwrap()
    else {
        panic!("expected Codex configuration");
    };
    assert_eq!(command, Path::new("~someone/bin/codex"));
    assert_eq!(endpoint, "unix://~someone/.codex/socket");
    assert_eq!(config.storage.path, Path::new("~someone/agentix.sqlite3"));
}

#[test]
fn requires_an_explicit_channel_with_matching_configuration() {
    let no_selection = Config::from_toml(
        r#"
[agent]
kind = "pi"
session_dir = "/tmp/pi-sessions"
[storage]
path = "/tmp/agentix.sqlite3"

[channel.telegram]
token = "mock-token"
owner_user_ids = [42]
"#,
    )
    .unwrap_err();
    assert!(format!("{no_selection:#}").contains("missing field `kind`"));

    let missing_selected_config = Config::from_toml(
        r#"
[channel]
kind = "telegram"

[agent]
kind = "pi"
session_dir = "/tmp/pi-sessions"
[storage]
path = "/tmp/agentix.sqlite3"
"#,
    )
    .unwrap_err();
    assert!(
        missing_selected_config
            .to_string()
            .contains("selected telegram channel requires [channel.telegram]")
    );

    let no_owners = Config::from_toml(
        r#"
[channel]
kind = "feishu"

[agent]
kind = "oh-my-pi"
session_dir = "/tmp/omp-sessions"
[storage]
path = "/tmp/agentix.sqlite3"
[channel.feishu]
app_id = "cli_mock"
app_secret = "mock-secret"
"#,
    )
    .unwrap();
    assert!(
        no_owners
            .channel
            .feishu
            .expect("Feishu configuration should be present")
            .owner_open_ids
            .is_empty()
    );

    let telegram_without_owners = Config::from_toml(
        r#"
[channel]
kind = "telegram"

[agent]
kind = "codex"
[storage]
path = "/tmp/agentix.sqlite3"
[channel.telegram]
token = "mock-token"
"#,
    )
    .unwrap();
    assert!(
        telegram_without_owners
            .channel
            .telegram
            .unwrap()
            .owner_user_ids
            .is_empty()
    );
}

#[test]
fn claimed_feishu_owner_is_written_without_losing_config_formatting() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    std::fs::write(
        &path,
        r#"# Keep this comment.
[channel]
kind = "feishu"

[channel.feishu]
app_id = "cli_mock"
app_secret = "mock-secret"
owner_open_ids = [] # Claimed owners.

[agent]
kind = "codex"

[storage]
path = "~/agentix.sqlite3"
"#,
    )
    .unwrap();

    add_feishu_owner(&path, "ou_claimed").unwrap();
    add_feishu_owner(&path, "ou_claimed").unwrap();

    let updated = std::fs::read_to_string(&path).unwrap();
    assert!(updated.contains("# Keep this comment."));
    assert!(updated.contains("owner_open_ids = [\"ou_claimed\"] # Claimed owners."));
    assert_eq!(updated.matches("ou_claimed").count(), 1);
    assert_eq!(
        Config::load(&path)
            .unwrap()
            .channel
            .feishu
            .unwrap()
            .owner_open_ids,
        vec!["ou_claimed"]
    );

    let path_without_owner_field = directory.path().join("config-without-owner.toml");
    std::fs::write(
        &path_without_owner_field,
        r#"[channel]
kind = "feishu"
[channel.feishu]
app_id = "cli_mock"
app_secret = "mock-secret"
[agent]
kind = "codex"
[storage]
path = "~/agentix.sqlite3"
"#,
    )
    .unwrap();
    add_feishu_owner(&path_without_owner_field, "ou_claimed").unwrap();
    assert_eq!(
        Config::load(&path_without_owner_field)
            .unwrap()
            .channel
            .feishu
            .unwrap()
            .owner_open_ids,
        vec!["ou_claimed"]
    );
}

#[test]
fn claimed_telegram_owner_is_written_without_losing_config_formatting() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    std::fs::write(
        &path,
        r#"# Keep this comment.
[channel]
kind = "telegram"

[channel.telegram]
token = "mock-token"
owner_user_ids = [] # Claimed owners.

[agent]
kind = "codex"

[storage]
path = "~/agentix.sqlite3"
"#,
    )
    .unwrap();

    add_telegram_owner(&path, 42).unwrap();
    add_telegram_owner(&path, 42).unwrap();

    let updated = std::fs::read_to_string(&path).unwrap();
    assert!(updated.contains("# Keep this comment."));
    assert!(updated.contains("owner_user_ids = [42] # Claimed owners."));
    assert_eq!(
        Config::load(&path)
            .unwrap()
            .channel
            .telegram
            .unwrap()
            .owner_user_ids,
        vec![42]
    );
}

#[test]
fn accepts_an_explicit_agentix_control_endpoint() {
    let config = Config::from_toml(
        r#"
[server]
endpoint = "tcp://127.0.0.1:32198"

[channel]
kind = "telegram"

[agent]
kind = "codex"

[storage]
path = "/tmp/agentix.sqlite3"

[channel.telegram]
token = "mock-token"
owner_user_ids = [42]
"#,
    )
    .unwrap();

    assert_eq!(config.server.endpoint, "tcp://127.0.0.1:32198");
}

#[test]
fn preserves_literal_feishu_credentials() {
    let config = Config::from_toml(
        r#"
[channel]
kind = "feishu"

[agent]
kind = "codex"
endpoint = "unix:///tmp/codex.sock"
[storage]
path = "/tmp/agentix.sqlite3"
[channel.feishu]
app_id = "cli_mock"
app_secret = "mock-secret"
owner_open_ids = ["ou_owner"]
"#,
    )
    .unwrap();
    let credentials = config.channel.feishu.unwrap();
    assert_eq!(credentials.app_id, "cli_mock");
    assert_eq!(credentials.app_secret, "mock-secret");
}

#[test]
fn only_the_explicitly_selected_channel_is_active() {
    let config = Config::from_toml(
        r#"
[channel]
kind = "feishu"

[agent]
kind = "codex"

[storage]
path = "/tmp/agentix.sqlite3"

[channel.telegram]
token = "mock-token"
owner_user_ids = []

[channel.feishu]
app_id = "cli_mock"
app_secret = "mock-secret"
owner_open_ids = ["ou_owner"]
"#,
    )
    .unwrap();

    assert_eq!(config.channel.kind, ImChannel::Feishu);
    assert_eq!(config.channel.feishu.unwrap().app_id, "cli_mock");
}

#[test]
fn accepts_disabling_background_turn_notifications() {
    let config = Config::from_toml(&credential_config(
        "telegram",
        "[channel.telegram]\ntoken = 'mock-token'\n[notifications]\nbackground_turns = false",
    ))
    .unwrap();
    assert!(!config.notifications.background_turns);
}

#[test]
fn background_turn_notifications_default_to_enabled() {
    for extra in [
        "",
        "\n[notifications]",
        "\n[notifications]\nbackground_turns = true",
    ] {
        let config = Config::from_toml(&credential_config(
            "telegram",
            &format!("[channel.telegram]\ntoken = 'mock-token'{extra}"),
        ))
        .unwrap();
        assert!(config.notifications.background_turns);
    }
}

#[test]
fn named_backends_infer_kind_and_expand_paths() {
    let base = "[channel]\nkind='telegram'\n[channel.telegram]\ntoken='test'\n[storage]\npath='~/state.db'\n";
    let text = format!(
        "{base}[agent.codex]\n[agent.omp]\nsession_dir='~/.omp/agent/sessions'\n[agent.pi]\nsession_dir='~/.pi/agent/sessions'\nbridge_extension='~/bridge/pi.ts'\n"
    );
    let config = Config::from_toml(&text).unwrap();
    assert_eq!(
        config
            .selected_agents()
            .iter()
            .map(|a| a.kind().as_str())
            .collect::<Vec<_>>(),
        ["codex", "omp", "pi"]
    );
    let AgentConfig::Pi {
        session_dir,
        bridge_extension,
        ..
    } = config.selected_agents()[2]
    else {
        panic!("expected Pi")
    };
    assert!(session_dir.is_absolute());
    assert!(bridge_extension.as_ref().unwrap().is_absolute());
    assert_eq!(
        Config::from_toml(&format!("{base}[agent.codex]\n"))
            .unwrap()
            .selected_agents()
            .len(),
        1
    );
}

#[test]
fn named_backends_reject_typos_kind_and_mixed_formats() {
    let base = "[channel]\nkind='telegram'\n[channel.telegram]\ntoken='test'\n[storage]\npath='/tmp/state.db'\n";
    for agent in [
        "[agent.unknown]\n",
        "[agent.codex]\nkind='pi'\n",
        "[agent.codex]\ncommmand='codex'\n",
        "[agent.codex]\n[[agents]]\nkind='pi'\nsession_dir='/tmp'\n",
        "[agent]\nkind='codex'\n[agent.pi]\nsession_dir='/tmp'\n",
        "[agent]\n",
    ] {
        assert!(
            Config::from_toml(&format!("{base}{agent}")).is_err(),
            "accepted {agent}"
        );
    }
}

#[test]
fn claude_named_backend_uses_plugin_bridge() {
    let config = Config::from_toml("[channel]\nkind='telegram'\n[channel.telegram]\ntoken='test'\n[storage]\npath='/tmp/state.db'\n[agent.claude]\nsession_dir='~/.claude/projects'\n").unwrap();
    assert_eq!(config.selected_agents()[0].kind().as_str(), "claude");
}

#[test]
fn slack_configuration_requires_both_tokens_and_accepts_ownerless_bootstrap() {
    let credentials = "[channel.slack]\nbot_token='xoxb-test'\napp_token='xapp-test'";
    let config = Config::from_toml(&credential_config("slack", credentials)).unwrap();
    assert!(format!("{:?}", config.channel).contains("Slack"));
    for invalid in [
        "",
        "[channel.slack]\nbot_token='xoxb-test'",
        "[channel.slack]\napp_token='xapp-test'",
        "[channel.slack]\nbot_token=' '\napp_token='xapp-test'",
        "[channel.slack]\nbot_token='xoxb-test'\napp_token=' '",
        "[channel.slack]\nbot_token='xoxb-test'\napp_token='xapp-test'\nowner_user_ids=[' ']",
    ] {
        assert!(Config::from_toml(&credential_config("slack", invalid)).is_err());
    }
    let debug = format!("{config:?}");
    assert!(!debug.contains("xoxb-test"));
    assert!(!debug.contains("xapp-test"));
}

#[test]
fn slack_owner_persistence_preserves_comments_and_deduplicates() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("agentix.toml");
    std::fs::write(
        &path,
        credential_config(
            "slack",
            "[channel.slack]\n# credentials\nbot_token='bot'\napp_token='app'\n",
        ),
    )
    .unwrap();
    agentix::add_slack_owner(&path, "U1").unwrap();
    agentix::add_slack_owner(&path, "U1").unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("# credentials"));
    assert_eq!(
        Config::from_toml(&text)
            .unwrap()
            .channel
            .slack
            .unwrap()
            .owner_user_ids,
        vec!["U1"]
    );
    assert!(agentix::add_slack_owner(&path, " ").is_err());
}

#[test]
fn slack_cli_path_is_global_and_requires_an_absolute_override() {
    let credentials = "[channel.slack]\nbot_token='bot'\napp_token='app'\napp_id='A123'";
    let base = credential_config("slack", credentials);
    let path = std::env::current_exe().unwrap();
    let input = format!("slack_cli_path = '{}'\n{base}", path.display());
    let config = Config::from_toml(&input).unwrap();
    assert_eq!(config.slack_cli_path.as_deref(), Some(path.as_path()));
    assert_eq!(
        config.channel.slack.unwrap().app_id.as_deref(),
        Some("A123")
    );
    assert!(Config::from_toml(&format!("slack_cli_path = 'relative/slack'\n{base}")).is_err());
    assert!(Config::from_toml(&base.replace("A123", " ")).is_err());
}

#[test]
fn slack_command_affixes_are_configurable_and_validated() {
    let base = "[agent.codex]\n[storage]\npath='/tmp/state'\n[channel]\nkind='slack'\n[channel.slack]\nbot_token='test'\napp_token='test'\n";
    let config = Config::from_toml(&format!(
        "{base}command_prefix='ax-'\ncommand_suffix='-dev'\n"
    ))
    .unwrap();
    let slack = config.channel.slack.unwrap();
    assert_eq!(slack.command_prefix, "ax-");
    assert_eq!(slack.command_suffix, "-dev");
    assert!(Config::from_toml(&format!("{base}command_prefix='bad prefix'\n")).is_err());
    assert!(Config::from_toml(&format!("{base}command_suffix='{}'\n", "x".repeat(30))).is_err());
}

#[test]
fn process_output_switches_default_off_and_can_be_enabled_independently() {
    let base = "[agent.codex]\n[storage]\npath='/tmp/state'\n[channel]\nkind='telegram'\n[channel.telegram]\ntoken='test'\n";
    let defaults = Config::from_toml(base).unwrap();
    assert!(!defaults.output.show_reasoning && !defaults.output.show_tool_calls);
    for (reasoning, tools) in [(true, false), (false, true), (true, true)] {
        let config = Config::from_toml(&format!(
            "{base}[output]\nshow_reasoning={reasoning}\nshow_tool_calls={tools}\n"
        ))
        .unwrap();
        assert_eq!(config.output.show_reasoning, reasoning);
        assert_eq!(config.output.show_tool_calls, tools);
    }
}

#[test]
fn codex_proxy_and_upstream_have_separate_configurable_endpoints() {
    let base = "[channel]\nkind='telegram'\n[channel.telegram]\ntoken='test'\n[storage]\npath='/tmp/state'\n[agent]\nkind='codex'\n";
    let AgentConfig::Codex {
        endpoint,
        proxy_endpoint,
        ..
    } = Config::from_toml(base).unwrap().agent.unwrap()
    else {
        panic!()
    };
    assert!(proxy_endpoint.ends_with("/.local/share/agentix/codex.sock"));
    assert_eq!(endpoint, "unix://");
    let AgentConfig::Codex {
        endpoint,
        proxy_endpoint,
        ..
    } = Config::from_toml(&format!(
        "{base}endpoint='unix://~/upstream.sock'\nproxy_endpoint='ws://127.0.0.1:4501'\n"
    ))
    .unwrap()
    .agent
    .unwrap()
    else {
        panic!()
    };
    assert!(endpoint.ends_with("/upstream.sock"));
    assert_eq!(proxy_endpoint, "ws://127.0.0.1:4501");
}

#[test]
fn legacy_codex_defaults_reserve_the_native_endpoint_for_the_daemon() {
    let old = agentix_codex::CodexEndpoint::parse("unix://").unwrap();
    let base = "[channel]\nkind='telegram'\n[channel.telegram]\ntoken='test'\n[storage]\npath='/tmp/state'\n[agent.codex]\n";
    let config = Config::from_toml(&format!(
        "{base}proxy_endpoint='{}'\nendpoint='unix://{}'\n",
        old.address(),
        old.socket_path()
            .with_file_name("app-server-control-upstream.sock")
            .display(),
    ))
    .unwrap();
    let AgentConfig::Codex {
        endpoint,
        proxy_endpoint,
        ..
    } = &config.agents[0]
    else {
        panic!()
    };
    assert_eq!(endpoint, "unix://");
    assert!(proxy_endpoint.ends_with("/.local/share/agentix/codex.sock"));
    assert!(
        Config::from_toml(&format!(
            "{base}proxy_endpoint='unix://'\nendpoint='unix:///other.sock'\n"
        ))
        .is_err()
    );
}

#[test]
fn codex_proxy_authentication_configuration_is_owned_by_connection_layer() {
    let text = "[channel]\nkind='telegram'\n[channel.telegram]\ntoken='test'\n[storage]\npath='/tmp/state'\n[agent.codex]\nproxy_endpoint='ws://0.0.0.0:9000'\n[agent.codex.proxy]\nws_auth='capability-token'\nws_token_file='~/token'\n";
    let config = Config::from_toml(text).unwrap();
    let AgentConfig::Codex { proxy, .. } = &config.selected_agents()[0] else {
        panic!()
    };
    assert!(proxy.ws_token_file.as_ref().unwrap().is_absolute());
    assert!(Config::from_toml(&text.replace("ws_token_file", "ws_typo")).is_err());
}

#[test]
fn application_metrics_are_opt_in_and_loopback_only() {
    let base = credential_config("telegram", "[channel.telegram]\ntoken='token'");
    let config = Config::from_toml(&base).unwrap();
    assert!(!config.metrics.enabled);
    assert_eq!(config.metrics.listen.to_string(), "127.0.0.1:9464");
    let config = Config::from_toml(&format!(
        "{base}\n[metrics]\nenabled=true\nlisten='127.0.0.1:9468'\n"
    ))
    .unwrap();
    assert!(config.metrics.enabled);
    assert!(
        Config::from_toml(&format!(
            "{base}\n[metrics]\nenabled=true\nlisten='0.0.0.0:9464'\n"
        ))
        .is_err()
    );
}

#[test]
fn environment_export_table_is_accepted_without_applying_it() {
    let base = credential_config("telegram", "[channel.telegram]\ntoken='token'");
    let config = Config::from_toml(&format!(
        "{base}\n[environment]\nAGENTIX_ENV_TEST='literal'\nENABLED=true\n"
    ))
    .unwrap();
    assert_eq!(config.selected_agents().len(), 1);
    assert!(std::env::var_os("AGENTIX_ENV_TEST").is_none());
}

#[test]
fn channel_pass_references_validate_without_decrypting() {
    for (kind, field, extra) in [
        ("telegram", "token", ""),
        ("feishu", "app_secret", "app_id='app'\n"),
        ("slack", "bot_token", "app_token_pass='agentix/app'\n"),
        ("slack", "app_token", "bot_token_pass='agentix/bot'\n"),
    ] {
        let table = format!("[channel.{kind}]\n{extra}{field}_pass='agentix/key'\n");
        Config::from_toml(&credential_config(kind, &table)).unwrap();
        let error = Config::from_toml(&credential_config(
            kind,
            &format!("{table}{field}='secret'"),
        ))
        .unwrap_err();
        assert!(error.to_string().contains("mutually exclusive"));
        for invalid in ["", "../key", "-key"] {
            assert!(
                Config::from_toml(&credential_config(
                    kind,
                    &table.replace("agentix/key", invalid)
                ))
                .is_err()
            );
        }
    }
}

#[test]
fn channel_credentials_are_redacted_in_debug() {
    for (kind, fields) in [
        ("telegram", "token='sensitive-value'"),
        ("feishu", "app_id='app'\napp_secret='sensitive-value'"),
        (
            "slack",
            "bot_token='sensitive-value'\napp_token='sensitive-value'",
        ),
    ] {
        let config = Config::from_toml(&credential_config(
            kind,
            &format!("[channel.{kind}]\n{fields}"),
        ))
        .unwrap();
        assert!(!format!("{config:?}").contains("sensitive-value"));
    }
}

#[test]
fn unselected_pass_channels_do_not_require_valid_credentials() {
    let config = Config::from_toml(&credential_config(
        "telegram",
        "[channel.telegram]\ntoken='direct'\n[channel.feishu]\napp_secret_pass='../unused'\n[channel.slack]\nbot_token_pass=''\n",
    )).unwrap();
    assert_eq!(
        config.channel.telegram.unwrap().resolve_token().unwrap(),
        "direct"
    );
}
