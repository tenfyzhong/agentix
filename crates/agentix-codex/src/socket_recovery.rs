//! Recover abandoned sockets without taking over a live listener.
use serde::{Deserialize, Serialize};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;
use std::time::Duration;
use tokio::net::UnixStream;

fn occupied(message: &str) -> io::Error {
    io::Error::new(ErrorKind::AddrInUse, message)
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SocketIdentity {
    dev: u64,
    ino: u64,
    ctime: i64,
    ctime_nsec: i64,
}

impl SocketIdentity {
    pub(crate) fn read(path: &Path) -> io::Result<Self> {
        let meta = std::fs::symlink_metadata(path)?;
        if !meta.file_type().is_socket() || meta.uid() != nix::unistd::geteuid().as_raw() {
            return Err(occupied("existing path is not a socket owned by this user"));
        }
        Ok(Self {
            dev: meta.dev(),
            ino: meta.ino(),
            ctime: meta.ctime(),
            ctime_nsec: meta.ctime_nsec(),
        })
    }
}

/// Explicit legacy listeners can recover a stale, same-user socket. The shared
/// proxy additionally requires a match with its recorded socket identity.
pub(crate) async fn recover(path: &Path, expected: Option<&SocketIdentity>) -> io::Result<()> {
    let original = match SocketIdentity::read(path) {
        Ok(value) => value,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if expected.is_some_and(|identity| *identity != original) {
        return Err(occupied(
            "existing socket does not belong to the shared proxy",
        ));
    }
    let result = tokio::time::timeout(Duration::from_secs(1), UnixStream::connect(path))
        .await
        .map_err(|_| occupied("socket probe timed out"))?;
    match result {
        Ok(_) => Err(occupied("socket already has a listener")),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) if error.kind() == ErrorKind::ConnectionRefused => {
            if SocketIdentity::read(path)? != original {
                return Err(occupied("socket was replaced during recovery"));
            }
            std::fs::remove_file(path)?;
            tracing::info!(path = %path.display(), "removed abandoned Codex proxy socket");
            Ok(())
        }
        Err(error) => Err(error),
    }
}
