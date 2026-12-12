#[allow(dead_code)]
mod support;

#[tokio::test]
async fn records_telegram_api_requests_without_payload_labels() {
    let metrics = agentix_metrics::Metrics::new(agentix_metrics::Service::Agentix, "test");
    agentix_metrics::install(metrics.clone()).unwrap();
    let server = support::MockTelegramApi::start().await;
    let bot = teloxide::Bot::new("test").set_api_url(server.api_url().parse().unwrap());
    let adapter = agentix_telegram::TelegramAdapter::with_bot(
        bot,
        agentix_telegram::TelegramPolicy::new([42]),
    );
    adapter.register_menu().await.unwrap();
    let text = metrics.encode().unwrap();
    assert!(
        text.contains(
            r#"agentix_operation_duration_seconds_count{component="telegram",operation="api"} 2"#
        ),
        "{text}"
    );
    assert!(text.contains(r#"operation="api",outcome="success"} 2"#));
    assert!(!text.contains("private"));
}
