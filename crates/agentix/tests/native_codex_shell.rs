//! Real Codex and disposable terminal servers. Opt in with `AGENTIX_TEST_CODEX_BINARY`.
#![cfg(unix)]

use agentix_codex::{ClientRegistry, CodexEndpoint, connect_proxy_control, shared_proxy_status};
use agentix_core::{MultiplexerKind as MuxKind, TerminalLocation};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;
use tokio::net::UnixStream;
use tokio::process::Command as AsyncCommand;
use tokio::time::{sleep, timeout};

const AGENTIX: &str = env!("CARGO_BIN_EXE_agentix");
const READY_TIMEOUT: Duration = Duration::from_secs(20);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

fn isolated_command(binary: impl AsRef<Path>, home: &Path) -> Command {
    let mut command = Command::new(binary.as_ref());
    command
        .env_clear()
        .current_dir(home)
        .env("HOME", home)
        .env("CODEX_HOME", home.join(".codex"))
        .env("SHELL", "/bin/sh")
        .env("TERM", "xterm-256color")
        .env(
            "PATH",
            std::env::join_paths([
                home.join("bin"),
                PathBuf::from("/usr/bin"),
                PathBuf::from("/bin"),
            ])
            .unwrap(),
        );
    for proxy in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
        command.env(proxy, "http://127.0.0.1:1");
    }
    command.env("NO_PROXY", "127.0.0.1,localhost");
    command
}

fn checked(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

struct Mux<'a> {
    binary: PathBuf,
    home: &'a Path,
    kind: MuxKind,
    rex_session: Option<String>,
}

impl Mux<'_> {
    fn socket(&self) -> PathBuf {
        self.home.join("mux.sock")
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = isolated_command(&self.binary, self.home);
        command.arg("-S");
        match self.kind {
            MuxKind::Tmux | MuxKind::Rmux => {
                command.arg(self.socket()).args(["-f", "/dev/null"]);
            }
            MuxKind::Rex => {
                command
                    .arg(format!("unix://{}", self.socket().display()))
                    .args(["--autostart=false", "--timeout", "4s"]);
            }
        }
        command.args(args);
        command
    }

    fn run(&self, args: &[&str]) -> String {
        checked(self.command(args).output().unwrap())
    }

    async fn start_rex(&self) -> tokio::process::Child {
        let socket = self.socket();
        let mut process = AsyncCommand::from(self.command(&[
            "server",
            "run",
            "--listen",
            &format!("unix://{}", socket.display()),
            "--state-dir",
            self.home.join("rex-state").to_str().unwrap(),
            "--config",
            "/dev/null",
            "--restore=false",
        ]))
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
        timeout(READY_TIMEOUT, async {
            while UnixStream::connect(&socket).await.is_err() {
                assert!(process.try_wait().unwrap().is_none(), "Rex exited");
                sleep(POLL_INTERVAL).await;
            }
        })
        .await
        .expect("the private Rex endpoint must be ready");
        process
    }

    fn open_panes(&mut self, workspace: &str) -> (String, String) {
        let launch = r#". "$HOME/.bashrc"; exec codex --no-alt-screen"#;
        if self.kind == MuxKind::Rex {
            let shell = [
                "--shell=none",
                "--cwd",
                workspace,
                "--json",
                "--env",
                "HOME",
                "--env",
                "CODEX_HOME",
                "--env",
                "PATH",
                "--env",
                "HTTP_PROXY",
                "--env",
                "HTTPS_PROXY",
                "--env",
                "ALL_PROXY",
                "--env",
                "NO_PROXY",
                "--",
                "/bin/sh",
                "-c",
                launch,
            ];
            let mut create = vec!["new", "fixture"];
            create.extend(shell);
            let created = self.json(&create);
            let session = created["session_id"].as_str().unwrap();
            self.rex_session = Some(session.to_owned());
            let first = created["initial_windows"][0]["block_ids"][0]
                .as_str()
                .unwrap();
            let mut split = vec!["split", "-s", session, "-b", first];
            split.extend(shell);
            let second = self.json(&split);
            return (
                first.to_owned(),
                second["block_ids"][0].as_str().unwrap().to_owned(),
            );
        }
        let first = self.run(&[
            "new-session",
            "-d",
            "-s",
            "fixture",
            "-x",
            "120",
            "-y",
            "40",
            "-P",
            "-F",
            "#{pane_id}",
            "-c",
            workspace,
            launch,
        ]);
        let second = self.run(&[
            "split-window",
            "-t",
            &first,
            "-P",
            "-F",
            "#{pane_id}",
            "-c",
            workspace,
            launch,
        ]);
        (first, second)
    }

    fn json(&self, args: &[&str]) -> serde_json::Value {
        serde_json::from_str(&self.run(args)).unwrap()
    }

    fn pane_pid(&self, pane: &str) -> u32 {
        if let Some(session) = &self.rex_session {
            let process = self.json(&["block", "call", "-s", session, "-b", pane, "process", "{}"]);
            return u32::try_from(process["foreground"]["pid"].as_u64().unwrap()).unwrap();
        }
        self.run(&["display-message", "-p", "-t", pane, "#{pane_pid}"])
            .parse()
            .unwrap()
    }

    fn location(&self, pane: &str, index: &str) -> TerminalLocation {
        TerminalLocation {
            multiplexer: self.kind,
            session: self.rex_session.clone().unwrap_or_else(|| "fixture".into()),
            window_index: "0".into(),
            window_name: "fixture".into(),
            pane_index: index.into(),
            pane_id: pane.into(),
        }
    }
}

impl Drop for Mux<'_> {
    fn drop(&mut self) {
        if self.kind != MuxKind::Rex {
            let _ = self.command(&["kill-server"]).output();
        } else if let Some(session) = &self.rex_session {
            let _ = self.command(&["kill", session]).output();
        }
    }
}

fn find_binary(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|directory| directory.join(name))
        .find(|path| path.is_file())
}

#[allow(clippy::too_many_lines)]
async fn verify_native_shell(binary: &Path, mux_binary: PathBuf, kind: MuxKind) {
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    let home = directory.path().canonicalize().unwrap();
    let workspace = home.join("workspace");
    let codex_home = home.join(".codex");
    fs::create_dir(&workspace).unwrap();
    fs::create_dir(home.join("bin")).unwrap();
    symlink(binary.canonicalize().unwrap(), home.join("bin/codex")).unwrap();
    let upstream = CodexEndpoint::parse_with_codex_home("unix://", Some(&codex_home)).unwrap();
    fs::create_dir_all(upstream.socket_path().parent().unwrap()).unwrap();
    fs::write(
        codex_home.join("config.toml"),
        format!(
            r#"
model = "gpt-6-astra"
model_provider = "fixture"

[model_providers.fixture]
name = "Offline fixture"
base_url = "http://127.0.0.1:1/v1"
wire_api = "responses"
requires_openai_auth = false

[projects.{}]
trust_level = "trusted"
"#,
            serde_json::to_string(&workspace).unwrap()
        ),
    )
    .unwrap();

    checked(
        isolated_command(AGENTIX, &home)
            .args(["codex", "install", "--shell", "bash"])
            .output()
            .unwrap(),
    );
    let mut upstream_process = AsyncCommand::from(isolated_command(binary, &home))
        .args(["app-server", "--listen", &upstream.address()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    timeout(READY_TIMEOUT, async {
        while UnixStream::connect(upstream.socket_path()).await.is_err() {
            assert!(upstream_process.try_wait().unwrap().is_none());
            sleep(POLL_INTERVAL).await;
        }
    })
    .await
    .expect("the isolated native Codex socket must be ready");
    let upstream_inode = fs::symlink_metadata(upstream.socket_path()).unwrap().ino();

    let frontend = home.join(".local/share/agentix/codex.sock");
    let mut proxy_process = AsyncCommand::from(isolated_command(AGENTIX, &home))
        .args(["launch-codex-proxy", "--listen"])
        .arg(&frontend)
        .arg("--command")
        .arg(home.join("bin/codex"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    timeout(READY_TIMEOUT, async {
        while !shared_proxy_status(&frontend, &upstream).await.unwrap() {
            assert!(proxy_process.try_wait().unwrap().is_none());
            sleep(POLL_INTERVAL).await;
        }
    })
    .await
    .expect("the shared Codex proxy must be ready");

    let _rex;
    let mut mux = Mux {
        binary: mux_binary,
        home: &home,
        kind,
        rex_session: None,
    };
    if kind == MuxKind::Rex {
        _rex = mux.start_rex().await;
    }
    let (pane_a, pane_b) = mux.open_panes(workspace.to_str().unwrap());
    assert_ne!(pane_a, pane_b);

    let registry = ClientRegistry::mirror();
    let stream = connect_proxy_control(&frontend, &upstream).await.unwrap();
    let follower = {
        let registry = registry.clone();
        tokio::spawn(async move { registry.follow_mirror(stream).await })
    };
    let sessions = timeout(READY_TIMEOUT, async {
        loop {
            let sessions = registry
                .snapshot()
                .into_iter()
                .filter(|binding| !binding.sessions.is_empty())
                .collect::<Vec<_>>();
            if sessions.len() >= 2 {
                break sessions;
            }
            sleep(POLL_INTERVAL).await;
        }
    })
    .await
    .expect("two real Codex sessions must register through the shell integration");
    assert_eq!(sessions.len(), 2);
    let bindings = sessions
        .into_iter()
        .map(|binding| {
            assert_eq!(binding.sessions.len(), 1);
            (binding.pid.unwrap(), binding.sessions[0].clone())
        })
        .collect::<BTreeMap<_, _>>();
    let pid_a = mux.pane_pid(&pane_a);
    let pid_b = mux.pane_pid(&pane_b);
    let first = bindings.get(&pid_a).expect("binding for first pane");
    let second = bindings.get(&pid_b).expect("binding for second pane");
    assert_ne!(first, second);
    let roots = HashMap::from([
        (pid_a, mux.location(&pane_a, "0")),
        (pid_b, mux.location(&pane_b, "1")),
    ]);
    let panes = agentix_multiplexer::process_locations_for_roots(&roots)
        .await
        .unwrap();
    let terminals = registry.session_terminals(&panes);
    assert_eq!(terminals[first], roots[&pid_a]);
    assert_eq!(terminals[second], roots[&pid_b]);
    follower.abort();
    assert_eq!(
        fs::symlink_metadata(upstream.socket_path()).unwrap().ino(),
        upstream_inode
    );
}

#[tokio::test]
async fn native_codex_shell_binds_two_tmux_panes_in_one_directory() {
    let Some(binary) = std::env::var_os("AGENTIX_TEST_CODEX_BINARY") else {
        return;
    };
    verify_native_shell(
        Path::new(&binary),
        find_binary("tmux").expect("this opt-in test requires tmux"),
        MuxKind::Tmux,
    )
    .await;
}

#[tokio::test]
async fn native_codex_shell_binds_two_rmux_panes_in_one_directory() {
    let Some(binary) = std::env::var_os("AGENTIX_TEST_CODEX_BINARY") else {
        return;
    };
    if let Some(rmux) = find_binary("rmux") {
        verify_native_shell(Path::new(&binary), rmux, MuxKind::Rmux).await;
    }
}

#[tokio::test]
async fn native_codex_shell_binds_two_rex_blocks_in_one_directory() {
    let Some(binary) = std::env::var_os("AGENTIX_TEST_CODEX_BINARY") else {
        return;
    };
    if let Some(rex) = find_binary("rex") {
        verify_native_shell(Path::new(&binary), rex, MuxKind::Rex).await;
    }
}
