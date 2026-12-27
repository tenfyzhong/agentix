//! Launch the Unix proxy from a terminal, independently of the IM service.
use agentix_codex::{CodexClient, CodexEndpoint, ProxyOptions};
use anyhow::Result;
#[cfg(unix)]
use anyhow::{Context, bail, ensure};
use std::path::Path;
#[cfg(unix)]
use std::process::{Command, Stdio};
use std::sync::{Arc, atomic::AtomicBool};
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
fn shared(frontend: &CodexEndpoint, upstream: &CodexEndpoint) -> Result<bool> {
    Ok(upstream.is_native_daemon() && frontend.address() == agentix::default_codex_proxy()?)
}

pub(super) async fn connect(
    listen: &str,
    upstream: CodexEndpoint,
    command: &Path,
    directory: &Path,
    notifications: Arc<AtomicBool>,
    options: &ProxyOptions,
    #[cfg_attr(not(unix), allow(unused_variables))] config_path: &Path,
) -> Result<CodexClient> {
    #[cfg(unix)]
    let frontend = CodexEndpoint::parse(listen)?;
    #[cfg(unix)]
    if shared(&frontend, &upstream)? {
        if options != &ProxyOptions::default() {
            return Err(agentix_codex::ProxyConfigError(
                "WebSocket authentication requires a ws:// proxy listener".into(),
            )
            .into());
        }
        let argv = vec![
            std::env::current_exe()?.to_string_lossy().into_owned(),
            "--config".into(),
            config_path.to_string_lossy().into_owned(),
            "launch-codex".into(),
            "--command".into(),
            command.to_string_lossy().into_owned(),
            "--".into(),
        ];
        return CodexClient::connect_shared(
            frontend.socket_path(),
            upstream,
            command,
            directory,
            notifications,
            argv,
        )
        .await;
    }
    CodexClient::connect_with_proxy_notification_setting(
        listen,
        upstream,
        command,
        directory,
        notifications,
        options,
    )
    .await
}

#[cfg(unix)]
pub(super) async fn ensure(config: &Path, command: &Path) -> Result<String> {
    let (frontend, upstream) = agentix::codex_launch_endpoints(config)?;
    ensure!(
        shared(&frontend, &upstream)?,
        "custom Codex transports require an explicit client connection"
    );
    let listen = frontend.socket_path();
    if agentix_codex::shared_proxy_status(listen, &upstream).await? {
        // The daemon may have stopped during the proxy's idle grace period.
        agentix_codex::ensure_daemon(&upstream, command).await?;
        return Ok(frontend.address());
    }
    let mut process = Command::new(std::env::current_exe()?)
        .arg("launch-codex-proxy")
        .arg("--listen")
        .arg(listen)
        .arg("--command")
        .arg(command)
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("starting the shared Codex proxy")?;
    // A concurrent starter can exit successfully before the winner is ready.
    tokio::time::timeout(Duration::from_secs(22), async {
        loop {
            if agentix_codex::shared_proxy_status(listen, &upstream).await? {
                return Ok(frontend.address());
            }
            if let Some(status) = process.try_wait()?
                && !status.success()
            {
                bail!(
                    "Codex proxy at {} failed to start ({status})",
                    listen.display()
                );
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .context("timed out waiting for the shared Codex proxy")?
}

#[cfg(unix)]
pub(super) fn run(listen: &Path, command: &Path) -> Result<()> {
    // Do not inherit the first launching pane's controlling terminal.
    nix::unistd::setsid().context("detaching the shared Codex proxy")?;
    if let Err(error) = super::raise_service_open_file_limit() {
        tracing::warn!(%error, "Could not raise the Codex proxy open file limit");
    }
    let upstream = CodexEndpoint::default_upstream()?;
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?
        .block_on(agentix_codex::run_shared_proxy(listen, &upstream, command))
}
