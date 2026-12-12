#[allow(dead_code)]
mod support;

#[tokio::test]
async fn records_slack_api_requests_without_payload_labels() {
    let metrics = agentix_metrics::Metrics::new(agentix_metrics::Service::Agentix, "test");
    agentix_metrics::install(metrics.clone()).unwrap();
    use agentix_domain::ChannelAdapter;
    let server = support::Server::new(|_| {
        (
            200,
            vec![],
            serde_json::json!({"ok":false,"error":"private_error"}),
        )
    })
    .await;
    let adapter = agentix_slack::SlackAdapter::with_client(
        reqwest::Client::builder().no_proxy().build().unwrap(),
        server.url.parse().unwrap(),
        "xoxb-test",
        "xapp-test",
        vec!["U1".into()],
    )
    .unwrap();
    assert!(adapter.identity().await.is_err());
    let text = metrics.encode().unwrap();
    assert!(
        text.contains(
            r#"agentix_operation_duration_seconds_count{component="slack",operation="api"} 1"#
        ),
        "{text}"
    );
    assert!(text.contains(r#"operation="api",outcome="error"} 1"#));
    assert!(!text.contains("private"));
}
