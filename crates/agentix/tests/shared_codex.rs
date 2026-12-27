//! Real launcher, proxy, and service processes. No user configuration or live IM.
#![cfg(unix)]
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::net::UnixStream;
use tokio::process::Command;
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

#[path = "../../agentix-codex/tests/support/mod.rs"]
#[allow(dead_code)]
mod support;

#[cfg(target_os = "macos")]
#[path = "support/launchd.rs"]
mod launchd;

fn agentix(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_agentix"));
    command
        .env_clear()
        .env("HOME", home)
        .env("CODEX_HOME", home.join("native"))
        .env("AGENTIX_LOGIN_SHELL", home.join("login"))
        .env(
            "PATH",
            std::env::join_paths([home, Path::new("/usr/bin"), Path::new("/bin")]).unwrap(),
        )
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .current_dir(home)
        .arg("--config")
        .arg(home.join("config.toml"))
        .kill_on_drop(true);
    command
}

async fn resume(proxy: &Path, id: &str) -> WebSocketStream<UnixStream> {
    let stream = UnixStream::connect(proxy).await.unwrap();
    let (mut socket, _) = tokio_tungstenite::client_async("ws://localhost/", stream)
        .await
        .unwrap();
    for request in [
        json!({"method":"initialize","id":1,"params":{"clientInfo":{"name":"codex-tui","version":"test"}}}),
        json!({"method":"thread/resume","id":2,"params":{"threadId":id,"excludeTurns":true}}),
    ] {
        socket
            .send(Message::text(request.to_string()))
            .await
            .unwrap();
        let response: Value =
            serde_json::from_str(socket.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert!(response.get("result").is_some(), "{response}");
        if request["id"] == 1 {
            socket
                .send(Message::text(
                    json!({"method":"initialized","params":{}}).to_string(),
                ))
                .await
                .unwrap();
        }
    }
    socket
}

async fn wait_for_sessions(home: &Path, expected: &[&str]) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let output = agentix(home)
                .args(["client", "call", "agentix/clients"])
                .output()
                .await
                .unwrap();
            if output.status.success() {
                let response: Value = serde_json::from_slice(&output.stdout).unwrap();
                let mut sessions = response["clients"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .flat_map(|binding| binding["sessions"].as_array().unwrap())
                    .map(|id| id.as_str().unwrap())
                    .collect::<Vec<_>>();
                sessions.sort_unstable();
                if sessions == expected {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("service must restore exact proxy registrations");
}

async fn shared_proxy_fixture(home: &Path) -> (support::MockCodexAppServer, PathBuf, PathBuf) {
    let daemon = support::MockCodexAppServer::start();
    for id in ["original", "second"] {
        daemon
            .add_thread(support::MockThread::new(id, id, "/same"))
            .await;
    }
    let native = home.join("native/app-server-control/app-server-control.sock");
    let proxy = home.join(".local/share/agentix/codex.sock");
    std::fs::create_dir_all(native.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(daemon.endpoint().socket_path(), &native).unwrap();
    for (name, body) in [
        ("login", r#"exec /bin/sh -c "$2""#),
        ("codex", r#"printf '%s\n' "$@""#),
    ] {
        let path = home.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    std::fs::write(
        home.join("config.toml"),
        format!(
            r#"
[agent.codex]
[multiplexer]
kind = "tmux"
[server]
endpoint = "unix://{}/control.sock"
[storage]
path = "{}/state.db"
[logging]
level = "error"
[channel]
kind = "feishu"
[channel.feishu]
app_id = "mock-application"
app_secret = "mock-secret"
owner_open_ids = ["mock-owner"]
"#,
            home.display(),
            home.display()
        ),
    )
    .unwrap();
    (daemon, native, proxy)
}

#[tokio::test]
async fn first_launch_and_idle_reuse_start_only_the_native_daemon_when_missing() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let home = temp.path();
    let (daemon, native, proxy) = shared_proxy_fixture(home).await;
    std::fs::remove_file(home.join("config.toml")).unwrap();
    std::fs::write(
        home.join("codex"),
        r#"#!/bin/sh
if [ "$1" = app-server ]; then
    printf '%s\n' "$*" >> "$HOME/starts"
    exec /bin/ln -s "$MOCK_SOCKET" "$CODEX_HOME/app-server-control/app-server-control.sock"
fi
printf '%s\n' "$@"
"#,
    )
    .unwrap();
    let mut proxy_inode = None;
    for count in 1..=2 {
        std::fs::remove_file(&native).unwrap();
        let output = agentix(home)
            .env("MOCK_SOCKET", daemon.endpoint().socket_path())
            .args(["launch-codex", "--"])
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("--remote"),
            "{output:?}"
        );
        assert_eq!(
            std::fs::read_to_string(home.join("starts")).unwrap(),
            "app-server daemon start\n".repeat(count)
        );
        let inode = std::fs::metadata(&proxy).unwrap().ino();
        assert_eq!(*proxy_inode.get_or_insert(inode), inode);
        assert!(native.is_symlink());
    }
}

#[tokio::test]
async fn service_first_and_old_default_paths_use_the_same_private_proxy() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let home = temp.path();
    let (_daemon, native, proxy) = shared_proxy_fixture(home).await;
    let path = home.join("config.toml");
    // An explicit pair copied from the old example can predate a CODEX_HOME change.
    std::fs::write(&path, std::fs::read_to_string(&path).unwrap().replace(
        "[agent.codex]",
        "[agent.codex]\nproxy_endpoint='unix://~/.codex/app-server-control/app-server-control.sock'\nendpoint='unix://~/.codex/app-server-control/app-server-control-upstream.sock'",
    )).unwrap();
    let original = std::fs::read(&path).unwrap();
    let mut service = agentix(home).arg("serve").spawn().unwrap();
    wait_for_sessions(home, &[]).await;
    assert!(!proxy.exists());
    let output = agentix(home)
        .args(["launch-codex", "--command", "codex", "--", "--cd"])
        .arg(home)
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let client = resume(&proxy, "original").await;
    wait_for_sessions(home, &["original"]).await;
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert!(native.is_symlink());
    assert!(!home.join(".codex/app-server-control").exists());
    drop(client);
    service.kill().await.unwrap();
}

#[tokio::test]
async fn concurrent_launches_before_service_retain_clients_across_service_restart() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let home = temp.path();
    let (_daemon, native, proxy) = shared_proxy_fixture(home).await;
    let inode = std::fs::symlink_metadata(&native).unwrap().ino();
    let launch = || async {
        let output = agentix(home)
            .args(["launch-codex", "--", "resume", "--last"])
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let args = String::from_utf8(output.stdout).unwrap();
        assert!(
            args.contains(&format!("--remote\nunix://{}\n", proxy.display())),
            "{args} {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(args.contains("resume\n--last\n"));
    };
    tokio::join!(launch(), launch());
    let first = resume(&proxy, "original").await;
    let second = resume(&proxy, "second").await;
    let proxy_inode = std::fs::metadata(&proxy).unwrap().ino();
    let mut service = agentix(home).arg("serve").spawn().unwrap();
    wait_for_sessions(home, &["original", "second"]).await;
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(i32::try_from(service.id().unwrap()).unwrap()),
        nix::sys::signal::Signal::SIGTERM,
    )
    .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(15), service.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
    assert_eq!(std::fs::metadata(&proxy).unwrap().ino(), proxy_inode);
    let mut service = agentix(home).arg("serve").spawn().unwrap();
    wait_for_sessions(home, &["original", "second"]).await;
    drop(first);
    wait_for_sessions(home, &["second"]).await;
    drop(second);
    wait_for_sessions(home, &[]).await;
    service.kill().await.unwrap();
    assert_eq!(std::fs::symlink_metadata(&native).unwrap().ino(), inode);
}

async fn start_proxy(home: &Path, proxy: &Path) -> tokio::process::Child {
    let upstream =
        agentix_codex::CodexEndpoint::parse_with_codex_home("unix://", Some(&home.join("native")))
            .unwrap();
    let mut proxy_process = agentix(home)
        .args(["launch-codex-proxy", "--listen"])
        .arg(proxy)
        .arg("--command")
        .arg(home.join("codex"))
        .spawn()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if agentix_codex::shared_proxy_status(proxy, &upstream)
                .await
                .unwrap()
            {
                break;
            }
            assert!(proxy_process.try_wait().unwrap().is_none(), "proxy exited");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("isolated shared proxy did not start");
    proxy_process
}

#[tokio::test]
async fn new_launcher_recovers_owned_sockets_after_a_proxy_crash() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let home = temp.path();
    let (_daemon, native, proxy) = shared_proxy_fixture(home).await;
    let native_inode = std::fs::symlink_metadata(&native).unwrap().ino();
    let mut process = start_proxy(home, &proxy).await;
    let mut first = resume(&proxy, "original").await;
    assert_proxy_thread(&mut first, 3, "original").await;
    process.kill().await.unwrap();
    assert!(proxy.exists());
    assert!(agentix_codex::proxy_control_path(&proxy).exists());
    tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(Ok(_)) = first.next().await {}
    })
    .await
    .expect("the old connection must close when the proxy dies");
    let mut replacement = start_proxy(home, &proxy).await;
    let mut second = resume(&proxy, "second").await;
    assert_proxy_thread(&mut second, 3, "second").await;
    assert_eq!(
        std::fs::symlink_metadata(&native).unwrap().ino(),
        native_inode
    );
    replacement.kill().await.unwrap();
}

#[tokio::test]
async fn incompatible_proxy_version_preserves_the_live_listener_and_bypasses_integration() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixListener;

    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let home = temp.path();
    let (_daemon, _native, proxy) = shared_proxy_fixture(home).await;
    std::fs::create_dir_all(proxy.parent().unwrap()).unwrap();
    let frontend = UnixListener::bind(&proxy).unwrap();
    let control = agentix_codex::proxy_control_path(&proxy);
    let management = UnixListener::bind(&control).unwrap();
    let mut client = UnixStream::connect(&proxy).await.unwrap();
    let (mut original, _) = frontend.accept().await.unwrap();
    let greeting = tokio::spawn(async move {
        let (mut stream, _) = management.accept().await.unwrap();
        stream.read_u8().await.unwrap();
        stream.write_all(b"AXCODEX0").await.unwrap();
        management
    });
    let output = tokio::time::timeout(
        Duration::from_secs(5),
        agentix(home)
            .args(["launch-codex", "--", "resume", "--last"])
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"resume\n--last\n");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("incompatible Codex proxy control version")
    );
    let _management = greeting.await.unwrap();
    client.write_u8(42).await.unwrap();
    assert_eq!(original.read_u8().await.unwrap(), 42);
    assert!(UnixStream::connect(&proxy).await.is_ok());
    assert!(UnixStream::connect(&control).await.is_ok());
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "requires a logged-in macOS GUI launchd domain"]
async fn macos_launchd_restart_keeps_existing_codex_proxy_clients() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let home = temp.path();
    let (_daemon, native, proxy) = shared_proxy_fixture(home).await;
    let native_inode = std::fs::symlink_metadata(&native).unwrap().ino();
    let mut proxy_process = start_proxy(home, &proxy).await;

    let mut first = resume(&proxy, "original").await;
    let second = resume(&proxy, "second").await;
    let proxy_inode = std::fs::metadata(&proxy).unwrap().ino();
    let mut serve = agentix(home);
    serve.arg("serve");
    let job = launchd::LaunchdJob::new(home, &serve);
    job.bootstrap().await;
    wait_for_sessions(home, &["original", "second"]).await;
    let first_pid = job.pid().await.expect("launchd service PID before restart");

    job.bootout().await;
    assert!(job.pid().await.is_none());
    assert_proxy_thread(&mut first, 3, "original").await;

    job.bootstrap().await;
    wait_for_sessions(home, &["original", "second"]).await;
    let second_pid = job.pid().await.expect("launchd service PID after restart");
    assert_ne!(first_pid, second_pid);
    assert_proxy_thread(&mut first, 4, "original").await;
    assert_eq!(std::fs::metadata(&proxy).unwrap().ino(), proxy_inode);
    assert_eq!(
        std::fs::symlink_metadata(&native).unwrap().ino(),
        native_inode
    );

    drop(first);
    wait_for_sessions(home, &["second"]).await;
    drop(second);
    wait_for_sessions(home, &[]).await;
    job.bootout().await;
    proxy_process.kill().await.unwrap();
}

async fn assert_proxy_thread(socket: &mut WebSocketStream<UnixStream>, id: u32, thread: &str) {
    let request = json!({"id": id, "method": "thread/read", "params": {"threadId": thread}});
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        socket
            .send(Message::text(request.to_string()))
            .await
            .unwrap();
        loop {
            let frame = socket
                .next()
                .await
                .expect("terminal socket closed")
                .unwrap();
            if let Ok(text) = frame.to_text()
                && let Ok(response) = serde_json::from_str::<Value>(text)
                && response["id"] == id
            {
                return response;
            }
        }
    })
    .await
    .expect("live terminal socket did not answer");
    assert_eq!(result["result"]["thread"]["id"], thread, "{result}");
}
