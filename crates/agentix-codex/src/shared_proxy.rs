//! Standalone proxy lifecycle and local control handshake.
use crate::proxy::{
    SocketRecovery, bind_private_socket, ensure_distinct_endpoints, run_shared_unix_listener,
    same_user_peer,
};
use crate::socket_recovery::SocketIdentity;
use crate::{ClientRegistry, CodexEndpoint, ProxyBindError};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Read, Seek};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;

const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const CONTROL_TIMEOUT: Duration = Duration::from_secs(1);
const CONTROL_VERSION: &[u8; 8] = b"AXCODEX1";
const CONTROL_START: u8 = 1;
const CONTROL_FOLLOW: u8 = 2;
const MAX_HELLO_BYTES: usize = 4096;
const MAX_OWNERSHIP_BYTES: u64 = 1024;

/// The management socket next to a shared proxy's frontend.
#[must_use]
pub fn proxy_control_path(listen: &Path) -> PathBuf {
    let mut name = listen.file_stem().unwrap_or_default().to_owned();
    name.push("-control.sock");
    listen.with_file_name(name)
}

fn socket_url(path: &Path) -> Result<String> {
    ensure!(
        path.is_absolute(),
        "Codex proxy socket path must be absolute"
    );
    std::os::unix::net::SocketAddr::from_pathname(path)
        .with_context(|| format!("invalid Codex proxy socket path {}", path.display()))?;
    Ok(format!(
        "unix://{}",
        path.to_str()
            .context("Codex proxy socket path is not UTF-8")?
    ))
}

#[derive(Deserialize, Serialize)]
struct SocketOwnership {
    format: String,
    frontend: Option<SocketIdentity>,
    control: Option<SocketIdentity>,
}

impl Default for SocketOwnership {
    fn default() -> Self {
        Self {
            format: "agentix-codex-proxy-1".into(),
            frontend: None,
            control: None,
        }
    }
}

fn acquire_lock(listen: &Path) -> Result<Option<File>> {
    let mut filename = listen
        .file_name()
        .context("missing Codex proxy socket filename")?
        .to_owned();
    filename.push(".lock");
    let path = listen.with_file_name(filename);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(&path)
        .with_context(|| format!("opening Codex proxy lock {}", path.display()))?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.uid() == nix::unistd::geteuid().as_raw()
            && metadata.mode() & 0o777 == 0o600
            && metadata.nlink() == 1,
        "Codex proxy lock must be a private regular file owned by this user"
    );
    // Keep the lock file in place so simultaneous starters always lock the same inode.
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

fn save_ownership(file: &mut File, ownership: &SocketOwnership) -> Result<()> {
    file.rewind()?;
    serde_json::to_writer(&mut *file, ownership)?;
    let length = file.stream_position()?;
    file.set_len(length)?;
    file.sync_data()?;
    Ok(())
}

/// Serve one shared proxy until its last CLI disconnects and the idle timer elapses.
/// A simultaneous starter returns successfully when another process owns the lock.
pub async fn run_shared_proxy(
    listen: &Path,
    upstream: &CodexEndpoint,
    command: &Path,
) -> Result<()> {
    let control = proxy_control_path(listen);
    let frontend_url = socket_url(listen)?;
    let control_url = socket_url(&control)?;
    let upstream_url = upstream.address();
    let hello = control_hello(&frontend_url, &upstream_url)?;
    let daemon_url = CodexEndpoint::parse("unix://")?.address();
    let validate_endpoints = || -> Result<()> {
        ensure_distinct_endpoints(&frontend_url, &control_url)?;
        for url in [&frontend_url, &control_url] {
            ensure_distinct_endpoints(url, &upstream_url)?;
            ensure_distinct_endpoints(url, &daemon_url)?;
        }
        Ok(())
    };
    validate_endpoints()?;
    std::fs::create_dir_all(
        listen
            .parent()
            .context("missing Codex proxy socket directory")?,
    )?;
    let Some(mut lock) = acquire_lock(listen)? else {
        return Ok(());
    };
    let mut record = Vec::new();
    (&mut lock)
        .take(MAX_OWNERSHIP_BYTES)
        .read_to_end(&mut record)?;
    let mut ownership = SocketOwnership::default();
    if !record.is_empty() {
        // A torn or unrecognized record cannot authorize removal or overwrite.
        let previous: SocketOwnership =
            serde_json::from_slice(&record).context("invalid Codex proxy lock record")?;
        ensure!(
            previous.format == ownership.format,
            "unrecognized Codex proxy lock record"
        );
        ownership = previous;
    }
    let (frontend, _frontend_file) = bind_private_socket(
        listen,
        SocketRecovery::Recorded(ownership.frontend.as_ref()),
    )
    .await
    .map_err(|source| ProxyBindError {
        endpoint: frontend_url.clone(),
        source,
    })?;
    ownership.frontend = Some(SocketIdentity::read(listen)?);
    save_ownership(&mut lock, &ownership)?;
    let (control_listener, _control_file) = bind_private_socket(
        &control,
        SocketRecovery::Recorded(ownership.control.as_ref()),
    )
    .await
    .map_err(|source| ProxyBindError {
        endpoint: control_url.clone(),
        source,
    })?;
    ownership.control = Some(SocketIdentity::read(&control)?);
    save_ownership(&mut lock, &ownership)?;
    // A previously dangling alias must not start resolving to the new listener.
    validate_endpoints()?;
    crate::client::ensure_daemon(upstream, command).await?;

    let registry = ClientRegistry::default();
    let (keep_alive, keep_alive_requests) = mpsc::channel(16);
    tokio::select! {
        result = run_shared_unix_listener(
            frontend, registry.clone(), upstream_url, IDLE_TIMEOUT, keep_alive_requests
        ) => result,
        result = run_control(control_listener, registry, hello, keep_alive) => result,
    }
}

fn control_hello(frontend: &str, upstream: &str) -> Result<Vec<u8>> {
    let hello = serde_json::to_vec(&(frontend, upstream))?;
    ensure!(
        hello.len() <= MAX_HELLO_BYTES,
        "oversized Codex proxy endpoint addresses"
    );
    Ok(hello)
}

async fn run_control(
    listener: UnixListener,
    registry: ClientRegistry,
    hello: Vec<u8>,
    keep_alive: mpsc::Sender<oneshot::Sender<()>>,
) -> Result<()> {
    let hello: Arc<[u8]> = hello.into();
    let mut clients = JoinSet::new();
    loop {
        tokio::select! {
            _ = clients.join_next(), if !clients.is_empty() => {}
            accepted = listener.accept() => {
                let (mut stream, _) = match accepted {
                    Ok(connection) => connection,
                    Err(error) => {
                        tracing::warn!(%error, "failed to accept a Codex proxy control connection");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                };
                if !same_user_peer(&stream) {
                    continue;
                }
                let hello = hello.clone();
                let registry = registry.clone();
                let keep_alive = keep_alive.clone();
                clients.spawn(async move {
                    let result = serve_control(&mut stream, &hello, &keep_alive).await;
                    match result {
                        Ok(CONTROL_FOLLOW) => {
                            if let Err(error) = registry.serve_mirror(stream).await {
                                tracing::debug!(%error, "Codex proxy control stream closed");
                            }
                        }
                        Ok(_) => {}
                        Err(error) => tracing::debug!(%error, "Codex proxy control handshake failed"),
                    }
                });
            }
        }
    }
}

async fn serve_control(
    stream: &mut UnixStream,
    hello: &[u8],
    keep_alive: &mpsc::Sender<oneshot::Sender<()>>,
) -> Result<u8> {
    tokio::time::timeout(CONTROL_TIMEOUT, async {
        let opcode = stream.read_u8().await?;
        match opcode {
            CONTROL_START => {
                // Acknowledge a launcher only after the frontend accepted its idle
                // extension. Following registry changes alone never extends idle life.
                let (ack, acknowledged) = oneshot::channel();
                keep_alive
                    .send(ack)
                    .await
                    .context("Codex proxy is exiting")?;
                acknowledged.await.context("Codex proxy is exiting")?;
            }
            CONTROL_FOLLOW => {}
            _ => bail!("unknown Codex proxy control request"),
        }
        stream.write_all(CONTROL_VERSION).await?;
        stream.write_u32(u32::try_from(hello.len())?).await?;
        stream.write_all(hello).await?;
        Ok(opcode)
    })
    .await?
}

/// Probe readiness and extend the proxy idle deadline for a new CLI launch.
pub async fn shared_proxy_status(listen: &Path, upstream: &CodexEndpoint) -> Result<bool> {
    match connect_control(listen, upstream, CONTROL_START).await {
        Ok(_) => Ok(true),
        Err(error)
            if error.downcast_ref::<std::io::Error>().is_some_and(|error| {
                matches!(
                    error.kind(),
                    ErrorKind::NotFound
                        | ErrorKind::ConnectionRefused
                        | ErrorKind::ConnectionReset
                        | ErrorKind::BrokenPipe
                        | ErrorKind::UnexpectedEof
                        | ErrorKind::TimedOut
                )
            }) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

/// Open a same-user registry stream and verify both of the serving proxy's endpoints.
pub async fn connect_proxy_control(listen: &Path, upstream: &CodexEndpoint) -> Result<UnixStream> {
    connect_control(listen, upstream, CONTROL_FOLLOW).await
}

async fn connect_control(
    listen: &Path,
    upstream: &CodexEndpoint,
    opcode: u8,
) -> Result<UnixStream> {
    let path = proxy_control_path(listen);
    socket_url(&path)?;
    let expected = control_hello(&socket_url(listen)?, &upstream.address())?;
    SocketIdentity::read(&path)?;
    tokio::time::timeout(CONTROL_TIMEOUT, async {
        let mut stream = UnixStream::connect(&path).await?;
        ensure!(
            same_user_peer(&stream),
            "Codex proxy control listener belongs to another user"
        );
        stream.write_u8(opcode).await?;
        let mut version = [0; CONTROL_VERSION.len()];
        stream.read_exact(&mut version).await?;
        ensure!(
            version == *CONTROL_VERSION,
            "incompatible Codex proxy control version"
        );
        let length = usize::try_from(stream.read_u32().await?)?;
        ensure!(
            length <= MAX_HELLO_BYTES,
            "oversized Codex proxy control greeting"
        );
        let mut hello = vec![0; length];
        stream.read_exact(&mut hello).await?;
        ensure!(
            hello == expected,
            "Codex proxy uses a different frontend or upstream"
        );
        Ok(stream)
    })
    .await
    .map_err(|_| std::io::Error::from(ErrorKind::TimedOut))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn proxy_recovers_only_sockets_matching_its_lock_record() {
        let directory = tempfile::tempdir().unwrap();
        let frontend = directory.path().join("codex.sock");
        let control = proxy_control_path(&frontend);
        let listeners = [
            UnixListener::bind(&frontend).unwrap(),
            UnixListener::bind(&control).unwrap(),
        ];
        let record = SocketOwnership {
            frontend: Some(SocketIdentity::read(&frontend).unwrap()),
            control: Some(SocketIdentity::read(&control).unwrap()),
            ..SocketOwnership::default()
        };
        let mut lock = acquire_lock(&frontend).unwrap().unwrap();
        save_ownership(&mut lock, &record).unwrap();
        // Closing without the cleanup guards models a proxy crash.
        drop(listeners);
        drop(lock);
        assert!(frontend.exists());
        assert!(control.exists());

        let daemon_path = directory.path().join("missing.sock");
        let endpoint = CodexEndpoint::from_socket_path(&daemon_path).unwrap();
        let error = run_shared_proxy(&frontend, &endpoint, Path::new("unused"))
            .await
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<std::io::Error>().unwrap().kind(),
            ErrorKind::NotFound
        );
        assert!(!frontend.exists());
        assert!(!control.exists());
    }
}
