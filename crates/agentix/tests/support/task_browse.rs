use super::*;
use serde_json::{Value, json};

// Exercise identical navigation through each actual channel's inbound transport and renderer.
enum Browser {
    Telegram(MockTelegramApi, Option<i32>),
    Feishu(MockFeishuApi, Option<String>),
}

impl Browser {
    async fn requests(&self) -> Vec<String> {
        match self {
            Self::Telegram(api, _) => api.requests().await.into_iter().map(|r| r.body).collect(),
            Self::Feishu(api, _) => api.requests().await.into_iter().map(|r| r.body).collect(),
        }
    }

    async fn command(&self, sequence: u32, text: &str) {
        match self {
            Self::Telegram(api, root) => {
                let update = if let Some(root) = root {
                    telegram_topic_message(
                        u64::from(sequence),
                        i32::try_from(sequence).unwrap(),
                        *root,
                        text,
                    )
                } else {
                    telegram_message(u64::from(sequence), i32::try_from(sequence).unwrap(), text)
                };
                api.push_updates(vec![update]).await;
            }
            Self::Feishu(api, root) => {
                let id = format!("browse_{sequence}");
                let event = if let Some(root) = root {
                    topic_message(&id, &timestamp(), text, root)
                } else {
                    feishu_message(&id, &timestamp(), text)
                };
                api.push_event(event).await;
            }
        }
    }

    async fn click(&self, sequence: u32, token: &str) {
        match self {
            Self::Telegram(api, root) => {
                let update = root.map_or_else(
                    || telegram_message(0, 77, "Board"),
                    |thread| telegram_topic_message(0, 77, thread, "Board"),
                );
                api.push_updates(vec![json!({"update_id":sequence,"callback_query":{
                    "id":format!("browse_{sequence}"),
                    "from":{"id":42,"is_bot":false,"first_name":"Owner"},
                    "chat_instance":"mock-chat",
                    "message":update["message"],
                    "data":token
                }})])
                .await;
            }
            Self::Feishu(api, root) => {
                api.push_event(json!({"schema":"2.0","header":{
                    "event_id":format!("browse_{sequence}"),"event_type":"card.action.trigger",
                    "app_id":"mock-app","tenant_key":"tenant","create_time":timestamp()
                },"event":{
                    "operator":{"open_id":"ou_owner","user_id":"owner_user","tenant_key":"tenant"},
                    "context":{"open_message_id":"om_mock_message","open_chat_id":"oc_mock_chat"},
                    "action":{"tag":"button","name":"browse","value":{"token":token,"topic_root":root}},
                    "token":"verification-token","host":"feishu","delivery_type":"push"
                }}))
                .await;
            }
        }
    }

    async fn view(&self, after: usize, label: &str) -> Value {
        let body = wait_for_value(|| async {
            let values: Vec<Value> = self
                .requests()
                .await
                .into_iter()
                .skip(after)
                .filter_map(|body| serde_json::from_str(&body).ok())
                .collect();
            values
                .iter()
                .any(|value| button_token(value, label).is_some())
                .then(|| serde_json::to_string(&values).unwrap())
        })
        .await;
        serde_json::from_str(&body).unwrap()
    }

    async fn follow(&self, sequence: u32, view: &Value, label: &str, next_label: &str) -> Value {
        let after = self.requests().await.len();
        self.click(sequence, &button_token(view, label).unwrap())
            .await;
        self.view(after, next_label).await
    }

    fn assert_markdown(&self, view: &Value, bold: &str) {
        let body = markdown_content(view).expect("channel must send a Markdown element");
        match self {
            Self::Telegram(_, _) => {
                assert!(body.contains(&format!("*{bold}*")), "{body}");
                assert!(
                    !body.contains(&format!("**{bold}**")),
                    "MarkdownV2 bold conversion"
                );
                assert!(body.len() < 4096);
            }
            Self::Feishu(_, _) => assert!(body.contains(&format!("**{bold}**")), "{body}"),
        }
        assert!(!body.contains("taskix:"));
        assert!(!body.contains("```mermaid"));
    }
}

fn timestamp() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .to_string()
}

fn find_nested(value: &Value, predicate: &impl Fn(&Value) -> Option<String>) -> Option<String> {
    predicate(value).or_else(|| match value {
        Value::Object(values) => values.values().find_map(|v| find_nested(v, predicate)),
        Value::Array(values) => values.iter().find_map(|v| find_nested(v, predicate)),
        Value::String(text) => serde_json::from_str::<Value>(text)
            .ok()
            .filter(Value::is_object)
            .and_then(|v| find_nested(&v, predicate)),
        _ => None,
    })
}

pub(super) fn button_token(value: &Value, label: &str) -> Option<String> {
    find_nested(value, &|v| {
        if v["text"]
            .as_str()
            .is_some_and(|text| text.trim_start_matches(['🔵', '🔴', ' ']) == label)
        {
            v["callback_data"].as_str().map(str::to_owned)
        } else if v["text"]["content"] == label {
            v["behaviors"][0]["value"]["token"]
                .as_str()
                .map(str::to_owned)
        } else {
            None
        }
    })
}

fn markdown_content(value: &Value) -> Option<String> {
    fn collect(value: &Value, parts: &mut Vec<String>) {
        if value["parse_mode"] == "MarkdownV2" {
            if let Some(text) = value["text"].as_str() {
                parts.push(text.into());
            }
        } else if value["tag"] == "markdown" {
            if let Some(text) = value["content"].as_str() {
                parts.push(text.into());
            }
        } else {
            match value {
                Value::Object(values) => {
                    for value in values.values() {
                        collect(value, parts);
                    }
                }
                Value::Array(values) => {
                    for value in values {
                        collect(value, parts);
                    }
                }
                Value::String(text) => {
                    if let Ok(value) = serde_json::from_str::<Value>(text)
                        && (value.is_object() || value.is_array())
                    {
                        collect(&value, parts);
                    }
                }
                _ => {}
            }
        }
    }
    let mut parts = Vec::new();
    collect(value, &mut parts);
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

async fn browse_round_trip(telegram: bool) {
    let (_dir, service, id) = task_board_fixture().await;
    prepare_browse_documents(&service, &id).await;
    let before = service.store().snapshot().await.unwrap();
    let codex = MockCodexAppServer::start();
    codex
        .add_thread(MockThread::new(
            "thr_tasks",
            "Task integration",
            "/work/tasks",
        ))
        .await;
    let client = Arc::new(CodexClient::connect(codex.endpoint()).await.unwrap());
    let shutdown = CancellationToken::new();
    let (mut browser, stack) = if telegram {
        let api = MockTelegramApi::start().await;
        let channel = Arc::new(TelegramAdapter::with_bot(
            Bot::new("test-token").set_api_url(api.api_url().parse().unwrap()),
            TelegramPolicy::new([42]),
        ));
        let stack =
            run_stack_with_tasks(client, channel, shutdown.clone(), Some(service.clone())).await;
        (Browser::Telegram(api, None), stack)
    } else {
        let api = MockFeishuApi::start().await;
        let lark = LarkClient::builder("mock-app", "mock-secret")
            .base_url(api.base_url())
            .max_retries(1)
            .build()
            .unwrap();
        let stack = run_stack_with_tasks(
            client,
            Arc::new(FeishuAdapter::with_client(lark, ["ou_owner"])),
            shutdown.clone(),
            Some(service.clone()),
        )
        .await;
        (Browser::Feishu(api, None), stack)
    };
    // Global navigation must work before attachment.
    browser.command(400, "/dashboard").await;
    let dashboard = browser.view(0, "Channel tests").await;
    let board = browser
        .follow(401, &dashboard, "Channel tests", "Completed")
        .await;
    let empty = browser.follow(402, &board, "Completed", "All").await;
    assert!(
        markdown_content(&empty)
            .unwrap()
            .contains("No matching jobs")
    );
    let board = browser.follow(403, &empty, "All", "IM integration").await;
    let job = browser
        .follow(404, &board, "IM integration", "Channel task")
        .await;
    let task = browser.follow(405, &job, "Channel task", "Job").await;
    browser.assert_markdown(&task, "Bold plan");
    assert!(markdown_content(&task).unwrap().contains("`code`"));
    let job = browser.follow(406, &task, "Job", "Channel task").await;
    browser.assert_markdown(&job, "Bold goal");
    browser.assert_markdown(&job, "Bold notes");
    let task_again = browser.follow(407, &job, "Channel task", "Job").await;
    browser.assert_markdown(&task_again, "Bold plan");
    let job_again = browser
        .follow(408, &task_again, "Job", "Project jobs")
        .await;
    let board_again = browser
        .follow(409, &job_again, "Project jobs", "Dashboard")
        .await;
    browser
        .follow(410, &board_again, "Dashboard", "Channel tests")
        .await;

    match &mut browser {
        Browser::Feishu(api, root) => *root = Some(open_feishu_topic(api, &timestamp()).await),
        Browser::Telegram(api, root) => {
            open_telegram_session_topic(api, "Task integration", 415).await;
            *root = Some(31);
        }
    }
    browser.command(417, "/status").await;
    let after = browser.requests().await.len();
    browser.command(418, "/board").await;
    let board = browser.view(after, "Channel task").await;
    assert!(markdown_content(&board).unwrap().contains("Current"));
    let after = browser.requests().await.len();
    browser.command(419, "/jobs").await;
    let jobs = browser.view(after, "IM integration").await;
    let job = browser
        .follow(420, &jobs, "IM integration", "Channel task")
        .await;
    browser.assert_markdown(&job, "Bold notes");
    assert_eq!(
        service.store().snapshot().await.unwrap(),
        before,
        "transport browsing must be read-only"
    );
    issue_round_trip(&browser, &service).await;
    shutdown.cancel();
    join_stack(stack).await;
}

async fn prepare_browse_documents(service: &agentix_task::Service, id: &str) {
    let state = service.store().snapshot().await.unwrap();
    service.execute(json!({"command":"plan.revise","task":id,"body":"## Plan\n\n**Bold plan** and `code`\n\n- Test navigation"}), agentix_task::WriteOptions {
        session_ref:Some("thr_tasks".into()), lease_token:Some(state.leases[0].token.clone()),
        ..agentix_task::WriteOptions::default()
    }).await.unwrap();
    let path = service
        .config()
        .output_dir()
        .join(&state.jobs[0].document_path);
    let document = std::fs::read_to_string(&path)
        .unwrap()
        .replace(
            "<!-- taskix:goal:start -->",
            "<!-- taskix:goal:start -->\n**Bold goal**",
        )
        .replace(
            "<!-- taskix:notes:start -->",
            "<!-- taskix:notes:start -->\n**Bold notes**",
        );
    std::fs::write(path, document).unwrap();
}

async fn issue_round_trip(browser: &Browser, service: &agentix_task::Service) {
    let content =
        "Transport requirement\n\n**Issue detail** and `code`\n\n- [ ] nested acceptance check";
    let after = browser.requests().await.len();
    browser.command(421, "/issue new -title '  '").await;
    wait_for_value(|| async {
        browser
            .requests()
            .await
            .into_iter()
            .skip(after)
            .find(|body| body.contains("Issue title is required"))
    })
    .await;
    assert!(service.store().snapshot().await.unwrap().issues.is_empty());
    let after = browser.requests().await.len();
    browser
        .command(
            422,
            &format!("/issue new -title \"Transport requirement\" {content}"),
        )
        .await;
    let detail = browser.view(after, "Edit requirement").await;
    browser.assert_markdown(&detail, "Issue detail");
    let list = browser
        .follow(423, &detail, "Project issues", "Transport requirement")
        .await;
    assert!(markdown_content(&list).unwrap().contains("Todo"));
    let detail = browser
        .follow(424, &list, "Transport requirement", "Edit requirement")
        .await;
    browser.assert_markdown(&detail, "Issue detail");
    let state = service.store().snapshot().await.unwrap();
    assert_eq!(state.issues.len(), 1);
    assert_eq!(
        service
            .issue_content(&state.issues[0].id)
            .await
            .unwrap()
            .requirement,
        content
    );
}

#[tokio::test]
async fn telegram_dashboard_session_board_jobs_and_markdown_navigation_round_trip() {
    browse_round_trip(true).await;
}

#[test]
fn feishu_dashboard_session_board_jobs_and_markdown_navigation_round_trip() {
    with_feishu_sdk_stack(|| browse_round_trip(false));
}
