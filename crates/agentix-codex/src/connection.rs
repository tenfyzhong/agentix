//! Owns the proxy listener, client registrations and shared upstream lifetime.
use crate::{CodexEndpoint, CodexProxy, ProxyOptions, UpstreamServer};
use anyhow::Result;
use std::path::Path;

/// Keep a service restart independent of the lifetime of every terminal.
pub(crate) async fn follow_proxy(
    listen: std::path::PathBuf,
    upstream: CodexEndpoint,
    registry: crate::ClientRegistry,
) {
    let mut delay = std::time::Duration::from_millis(100);
    let mut warned = false;
    loop {
        match crate::connect_proxy_control(&listen, &upstream).await {
            Ok(stream) => {
                delay = std::time::Duration::from_millis(100);
                warned = false;
                if let Err(error) = registry.follow_mirror(stream).await {
                    tracing::warn!(%error, "Lost the Codex proxy registry connection");
                }
            }
            Err(error)
                if !warned
                    && !error.downcast_ref::<std::io::Error>().is_some_and(|e| {
                        matches!(
                            e.kind(),
                            std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
                        )
                    }) =>
            {
                tracing::warn!(%error, "Cannot follow the Codex proxy registry; retrying");
                warned = true;
            }
            Err(_) => {}
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(std::time::Duration::from_secs(1));
    }
}

/// Owned only by public client clones, never by the background tasks themselves.
/// The final owner cancels readers, reconnect attempts and lifecycle polling.
pub(crate) struct ClientTasks(pub Vec<tokio::task::JoinHandle<()>>);

impl Drop for ClientTasks {
    fn drop(&mut self) {
        for task in &self.0 {
            task.abort();
        }
    }
}

pub(crate) struct ConnectionManager {
    pub proxy: CodexProxy,
    upstream: UpstreamServer,
}
impl ConnectionManager {
    pub async fn shutdown(&self) -> Result<()> {
        self.upstream.shutdown().await
    }

    pub async fn start(
        listen: &str,
        upstream: &CodexEndpoint,
        command: &Path,
        options: &ProxyOptions,
    ) -> Result<Self> {
        let listen = CodexEndpoint::parse(listen)?.address();
        if listen == upstream.address() {
            return Err(
                crate::ProxyConfigError("proxy and upstream endpoints must differ".into()).into(),
            );
        }
        if listen == "stdio://" && options != &ProxyOptions::default() {
            return Err(crate::ProxyConfigError(
                "WebSocket authentication requires a ws:// proxy listener".into(),
            )
            .into());
        }
        // Reserve the frontend first. A conflicting listener must never launch an upstream.
        let mut proxy = if listen == "stdio://" {
            None
        } else {
            Some(CodexProxy::bind_with_options(&listen, &upstream.address(), options).await?)
        };
        let server = UpstreamServer::ensure(upstream, command).await?;
        if proxy.is_none() {
            proxy =
                Some(CodexProxy::bind_with_options(&listen, &upstream.address(), options).await?);
        }
        Ok(Self {
            proxy: proxy.unwrap(),
            upstream: server,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn invalid_stdio_auth_is_rejected_before_starting_upstream() {
        let options = ProxyOptions {
            ws_auth: Some(crate::WsAuthMode::CapabilityToken),
            ws_token_sha256: Some("a".repeat(64)),
            ..ProxyOptions::default()
        };
        let endpoint = CodexEndpoint::parse("unix:///unused-agentix-upstream.sock").unwrap();
        let result = ConnectionManager::start(
            "stdio://",
            &endpoint,
            Path::new("must-not-launch"),
            &options,
        )
        .await;
        let error = result.err().expect("invalid stdio authentication");
        assert!(error.is::<crate::ProxyConfigError>(), "{error:#}");
    }
}
