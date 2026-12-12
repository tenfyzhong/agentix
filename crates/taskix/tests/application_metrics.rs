use serde_json::json;
use std::time::Duration;
#[tokio::test]
async fn metrics_only_service_does_not_initialize_memory_or_need_providers() {
    let dir = tempfile::tempdir().unwrap();
    let task_path = dir.path().join("tasks.db");
    agentix_task::Store::open(&task_path).await.unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let config = dir.path().join("config.toml");
    let vault = dir.path().join("vault");
    std::fs::create_dir_all(vault.join(".obsidian")).unwrap();
    std::fs::write(&config,format!("schema_version=1\n[storage]\npath={task_path:?}\n[documents]\nroot={vault:?}\ndirectory='Work'\n[metrics]\nenabled=true\nlisten='{address}'\n")).unwrap();
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_taskix"))
        .args(["--config", config.to_str().unwrap(), "serve"])
        .env("TASKIX_MEMORY_ENABLED", "false")
        .env("TASKIX_LOGIN_SHELL", "/nonexistent")
        .env(
            "TASKIX_DECISION_METRICS_DB",
            dir.path().join("absent-jev.db"),
        )
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let client = reqwest::Client::new();
    let text = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            assert!(
                child.try_wait().unwrap().is_none(),
                "metrics-only service exited before exposing metrics"
            );
            if let Ok(response) = client.get(format!("http://{address}/metrics")).send().await {
                let text = response.text().await.unwrap();
                if text.contains("taskix_entities")
                    && text.contains("taskix_process_resident_memory_bytes ")
                {
                    break text;
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    assert!(text.contains("taskix_build_info"));
    assert!(!text.contains("component=\"codex_cli\""));
    report_client_samples(&config).await;
    let text = client
        .get(format!("http://{address}/metrics"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    for (component, operation, sum) in [
        ("codex_cli", "hook_prompt", "0.35"),
        ("codex_app", "mcp", "0.012"),
        ("antigravity_app", "skill_read", "0.4"),
    ] {
        assert!(text.contains(&format!("taskix_operation_duration_seconds_sum{{component=\"{component}\",operation=\"{operation}\"}} {sum}")), "{text}");
        assert!(text.contains(&format!("taskix_operation_duration_seconds_count{{component=\"{component}\",operation=\"{operation}\"}} 1")), "{text}");
    }
    assert!(!text.contains("private-client"));
    if let Ok(path) = std::env::var("METRICS_FIXTURE_FILE") {
        std::fs::write(path, &text).unwrap();
    }
    assert!(!text.contains("taskix_memory_work_items"));
    assert!(!dir.path().join("memory.sqlite3").exists());
    assert!(!dir.path().join("absent-jev.db").exists());
    child.kill().await.unwrap();
    child.wait().await.unwrap();
}

async fn report_client_samples(config: &std::path::Path) {
    let ipc =
        agentix_memory::IpcClient::new(config, agentix_memory::ServiceConfig::default()).unwrap();
    for sample in [
        json!({"client":"codex_cli", "activity":"hook_prompt", "duration_ms":350.0, "outcome":"success"}),
        json!({"client":"codex_app", "activity":"mcp", "duration_ms":12.0, "outcome":"error"}),
        json!({"client":"antigravity_app", "activity":"hook_tool", "duration_ms":20.0, "outcome":"success",
          "skill":{"phase":"start","key":"a".repeat(64),"at_ms":1000.0,"outcome":"success"}}),
        json!({"client":"antigravity_app", "activity":"hook_tool", "duration_ms":20.0, "outcome":"success",
          "skill":{"phase":"end","key":"a".repeat(64),"at_ms":1400.0,"outcome":"success"}}),
    ] {
        ipc.call_with_timeout(
            json!({"op":"client_latency","sample":sample}),
            Duration::from_secs(1),
        )
        .await
        .unwrap();
    }
    // A replayed end or an invalid client cannot create another observation.
    ipc.call_with_timeout(
        json!({"op":"client_latency","sample":{
          "client":"antigravity_app","activity":"hook_tool","duration_ms":20,"outcome":"success",
          "skill":{"phase":"end","key":"a".repeat(64),"at_ms":1400,"outcome":"success"}
        }}),
        Duration::from_secs(1),
    )
    .await
    .unwrap();
    assert!(
        ipc.call_with_timeout(
            json!({"op":"client_latency","sample":{
              "client":"private-client", "activity":"mcp", "duration_ms":1, "outcome":"success"
            }}),
            Duration::from_secs(1)
        )
        .await
        .is_err()
    );
}
