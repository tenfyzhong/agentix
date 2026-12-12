use agentix_core::MultiplexerKind;
use agentix_multiplexer::{
    MultiplexerDriver, MultiplexerError, MultiplexerOutcome, PaneState, PreparedMutation,
    WorkspaceManager,
};

#[derive(Debug)]
struct Driver;
#[async_trait::async_trait]
impl MultiplexerDriver for Driver {
    fn kind(&self) -> MultiplexerKind {
        MultiplexerKind::Tmux
    }
    async fn inventory(&self, _: bool) -> Result<Option<Vec<PaneState>>, MultiplexerError> {
        Ok(None)
    }
    async fn execute(
        &self,
        _: &PreparedMutation,
        _: Option<&[String]>,
    ) -> Result<MultiplexerOutcome, MultiplexerError> {
        unreachable!()
    }
}

#[tokio::test]
async fn request_latency_covers_terminal_inventory_and_failed_control() {
    let metrics = agentix_metrics::Metrics::new(agentix_metrics::Service::Agentix, "test");
    agentix_metrics::install(metrics.clone()).unwrap();
    let manager = WorkspaceManager::new(vec![], std::path::Path::new("/"));
    manager.set_driver(std::sync::Arc::new(Driver));
    manager.snapshot(&[]).await.unwrap();
    assert!(manager.exit_codex_session(123).await.is_err());
    let text = metrics.encode().unwrap();
    assert!(
        text.contains(r#"component="tmux",operation="inventory",outcome="success"} 1"#),
        "{text}"
    );
    assert!(text.contains(r#"component="tmux",operation="control",outcome="error"} 1"#));
}
