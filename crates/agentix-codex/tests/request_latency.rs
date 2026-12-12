#[test]
fn proxy_matches_ids_per_connection_and_discards_incomplete_requests() {
    let metrics = agentix_metrics::Metrics::new(agentix_metrics::Service::Agentix, "test");
    agentix_metrics::install(metrics.clone()).unwrap();
    let registry = agentix_codex::ClientRegistry::default();
    let a = registry.connect(None);
    let b = registry.connect(None);
    for id in [a, b] {
        registry.client_frame(id, r#"{"id":1,"method":"private_method"}"#);
    }
    registry.client_frame(a, r#"{"id":"1","method":"thread/start"}"#);
    registry.client_frame(a, r#"{"method":"notification"}"#);
    registry.server_frame(b, r#"{"id":1,"error":{"message":"private"}}"#);
    registry.server_frame(a, r#"{"id":"1","result":{}}"#);
    registry.server_frame(a, r#"{"id":"1","result":{}}"#);
    registry.disconnect(a);
    registry.disconnect(b);
    let text = metrics.encode().unwrap();
    assert!(
        text.contains(
            r#"agentix_operation_duration_seconds_count{component="codex",operation="proxy_rpc"} 3"#
        ),
        "{text}"
    );
    for outcome in ["success", "error", "cancelled"] {
        assert!(text.contains(&format!(r#"operation="proxy_rpc",outcome="{outcome}"}} 1"#)));
    }
    assert!(!text.contains("private"));
}
