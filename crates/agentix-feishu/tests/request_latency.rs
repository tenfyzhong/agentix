#[allow(dead_code)]
mod support;

#[tokio::test]
async fn records_feishu_api_requests_without_payload_labels() {
    let metrics = agentix_metrics::Metrics::new(agentix_metrics::Service::Agentix, "test");
    agentix_metrics::install(metrics.clone()).unwrap();
    use agentix_domain::{ChannelAdapter, ChannelKind, ConversationRef, OutboundView};
    let server = support::MockFeishuApi::start().await;
    let client = larksuite_oapi_sdk_rs::LarkClient::builder("mock-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = agentix_feishu::FeishuAdapter::with_client(client, ["ou_owner"]);
    adapter.prepare_connection().await.unwrap();
    adapter
        .send(
            &ConversationRef::new(ChannelKind::Feishu, "oc_private"),
            &OutboundView::text("title", "body"),
        )
        .await
        .unwrap();
    let text = metrics.encode().unwrap();
    assert!(
        text.contains(
            r#"agentix_operation_duration_seconds_count{component="feishu",operation="api"} 2"#
        ),
        "{text}"
    );
    assert!(text.contains(r#"operation="api",outcome="success"} 2"#));
    assert!(!text.contains("private"));
}
