//! Shared proxy ownership, control connections and idle shutdown.
#![cfg(unix)]

use agentix_codex::{
    ClientRegistry, CodexEndpoint, connect_proxy_control, proxy_control_path, run_shared_proxy,
    shared_proxy_status,
};
use futures_util::{SinkExt, StreamExt};
use std::path::Path;
use std::time::Duration;
use tokio::net::{UnixListener, UnixStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{accept_async, client_async};

async fn wait_for_proxy(path: &Path, upstream: &CodexEndpoint) -> UnixStream {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Ok(stream) = connect_proxy_control(path, upstream).await {
                break stream;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("proxy must become ready")
}

fn mock_upstream(path: &Path) -> tokio::task::JoinHandle<()> {
    let listener = UnixListener::bind(path).unwrap();
    tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                incoming = listener.accept() => {
                    let (stream, _) = incoming.unwrap();
                    connections.spawn(async move {
                        let mut socket = accept_async(stream).await.unwrap();
                        while let Some(Ok(Message::Text(text))) = socket.next().await {
                            socket.send(Message::Text(text)).await.unwrap();
                        }
                    });
                }
                _ = connections.join_next(), if !connections.is_empty() => {}
            }
        }
    })
}

#[tokio::test]
async fn shared_proxy_keeps_clients_across_control_reconnects_and_exits_when_idle() {
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    let daemon_path = directory.path().join("daemon.sock");
    let daemon = mock_upstream(&daemon_path);
    let upstream = CodexEndpoint::parse_with_codex_home("unix://", Some(directory.path())).unwrap();
    std::fs::create_dir(upstream.socket_path().parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&daemon_path, upstream.socket_path()).unwrap();
    let path = directory.path().join("codex.sock");
    let mut proxy = {
        let path = path.clone();
        let upstream = upstream.clone();
        tokio::spawn(async move { run_shared_proxy(&path, &upstream, Path::new("unused")).await })
    };
    let management = tokio::select! {
        result = &mut proxy => panic!("proxy exited before readiness: {result:?}"),
        management = wait_for_proxy(&path, &upstream) => management,
    };
    assert!(shared_proxy_status(&path, &upstream).await.unwrap());
    assert!(
        run_shared_proxy(&path, &upstream, Path::new("unused"))
            .await
            .is_ok(),
        "concurrent starter must reuse the running proxy"
    );
    assert!(
        connect_proxy_control(
            &path,
            &CodexEndpoint::parse("unix:///unexpected.sock").unwrap()
        )
        .await
        .is_err(),
        "management must verify the selected upstream"
    );
    assert!(
        shared_proxy_status(&path.with_extension("other"), &upstream)
            .await
            .is_err(),
        "management must verify the frontend even if two paths derive the same control name"
    );
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(55)).await;
    tokio::time::resume();
    assert!(shared_proxy_status(&path, &upstream).await.unwrap());
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(10)).await;
    tokio::time::resume();
    let (mut tui, _) = client_async("ws://localhost/", UnixStream::connect(&path).await.unwrap())
        .await
        .unwrap();
    drop(management);
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(65)).await;
    tokio::time::resume();
    let management = connect_proxy_control(&path, &upstream).await.unwrap();
    let mirror = ClientRegistry::mirror();
    let following = {
        let mirror = mirror.clone();
        tokio::spawn(async move { mirror.follow_mirror(management).await })
    };
    tokio::time::timeout(Duration::from_secs(2), mirror.mirror_ready())
        .await
        .expect("rebinding the control stream must restore the live connections");
    assert_eq!(mirror.snapshot().len(), 1);
    assert_eq!(mirror.snapshot()[0].pid, Some(std::process::id()));
    let request = r#"{"id":1,"method":"initialize","params":{"clientInfo":{"name":"codex-tui"}}}"#;
    tui.send(Message::Text(request.into())).await.unwrap();
    assert_eq!(
        tui.next().await.unwrap().unwrap().into_text().unwrap(),
        request
    );
    let mut updates = mirror.subscribe();
    drop(tui);
    tokio::time::timeout(Duration::from_secs(2), async {
        while !mirror.snapshot().is_empty() {
            updates.changed().await.unwrap();
        }
    })
    .await
    .expect("wait for socket EOF before advancing the idle clock");
    tokio::time::pause();
    tokio::time::timeout(Duration::from_secs(65), proxy)
        .await
        .expect("an open management connection must not keep the proxy running")
        .unwrap()
        .unwrap();
    assert!(!path.exists());
    assert!(!proxy_control_path(&path).exists());
    assert!(daemon_path.exists());
    assert!(upstream.socket_path().is_symlink());
    following.abort();
    daemon.abort();
}

#[tokio::test]
async fn shared_proxy_preserves_foreign_stale_and_live_socket_paths() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("codex.sock");
    let upstream = CodexEndpoint::parse("unix:///unused-upstream.sock").unwrap();
    let foreign = UnixListener::bind(&path).unwrap();
    assert!(
        shared_proxy_status(&path, &upstream)
            .await
            .is_ok_and(|ready| !ready)
    );
    assert!(
        run_shared_proxy(&path, &upstream, Path::new("unused"))
            .await
            .is_err()
    );
    assert!(UnixStream::connect(&path).await.is_ok());
    drop(foreign);
    assert!(
        run_shared_proxy(&path, &upstream, Path::new("unused"))
            .await
            .is_err()
    );
    assert!(
        path.exists(),
        "a stale socket without an ownership record must survive"
    );
}

#[tokio::test]
async fn shared_proxy_does_not_bind_the_upstream_socket() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("daemon.sock");
    let upstream = CodexEndpoint::from_socket_path(&path).unwrap();
    assert!(
        run_shared_proxy(&path, &upstream, Path::new("unused"))
            .await
            .is_err()
    );
    assert!(!path.exists());
    assert!(!proxy_control_path(&path).exists());
}
