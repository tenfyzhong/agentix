use super::*;

async fn job_database(f: &Fixture) -> sqlx::SqlitePool {
    sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(&f.service.config().storage.path),
    )
    .await
    .unwrap()
}

async fn job_with_conversation() -> Fixture {
    let f = Fixture::new().await;
    f.service
        .execute(
            json!({"command":"job.update","job":f.job,"prompt":"Original request"}),
            WriteOptions::default(),
        )
        .await
        .unwrap();
    let task = f.task("Conversation order").await;
    f.start(&task, "section-order").await;
    f.service
        .execute(
            json!({"command":"session.record","session":"section-order","job":f.job,"messages":[
                {"id":"u","role":"user","text":"Original request"},
                {"id":"a","role":"assistant","text":"Delivered."}
            ]}),
            WriteOptions {
                session_ref: Some("section-order".into()),
                ..WriteOptions::default()
            },
        )
        .await
        .unwrap();
    f
}

fn job_headings(document: &str) -> Vec<&str> {
    document
        .lines()
        .filter_map(|line| line.strip_prefix("## "))
        .collect()
}

#[tokio::test]
async fn job_document_sync_removes_legacy_prompt_and_preserves_conversation() {
    let f = job_with_conversation().await;
    let state = f.service.store().snapshot().await.unwrap();
    let path = f
        .service
        .config()
        .output_dir()
        .join(&state.jobs[0].document_path);
    let document = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        job_headings(&document),
        ["Goal", "Tasks", "Notes", "Conversation"],
        "Obsidian"
    );

    assert_eq!(document.matches("    Original request").count(), 1);
    let (body, history) = document.split_once("\n## Conversation\n").unwrap();
    let legacy_history =
        format!("\n## Prompt\n\n    Original request\n\n\n## Conversation\n{history}");
    std::fs::write(&path, format!("{body}{legacy_history}")).unwrap();
    f.service.sync().await.unwrap();
    assert_eq!(document, std::fs::read_to_string(&path).unwrap());

    // Older notes placed the history before authored content.
    let (header, sections) = body.split_once("\n## Goal\n").unwrap();
    let legacy = format!("{header}{legacy_history}\n## Goal\n{sections}")
        .replace("Ship it", "Authored goal.")
        .replace(
            "<!-- taskix:notes:start -->",
            "<!-- taskix:notes:start -->\nAuthored notes.",
        );
    std::fs::write(&path, legacy).unwrap();
    f.service.sync().await.unwrap();
    let synced = std::fs::read_to_string(&path).unwrap();
    assert_eq!(job_headings(&synced), job_headings(&document));
    assert!(synced.contains("Authored goal."));
    assert!(synced.contains("Authored notes."));
    assert_eq!(synced.matches("    Original request").count(), 1);
    assert!(synced.contains("> Delivered."));
    f.service.sync().await.unwrap();
    assert_eq!(synced, std::fs::read_to_string(path).unwrap());
}

#[tokio::test]
async fn job_markdown_shows_the_request_once_in_conversation_after_notes() {
    let f = job_with_conversation().await;
    let body = f.service.job_markdown(&f.job).await.unwrap();
    assert_eq!(job_headings(&body), ["Goal", "Notes", "Conversation"]);
    assert_eq!(body.matches("    Original request").count(), 1);
}

#[tokio::test]
async fn conversation_sync_filters_legacy_context_and_keeps_real_user_requests() {
    let f = Fixture::new().await;
    let context = "# AGENTS.md instructions\n<INSTRUCTIONS>Injected rules</INSTRUCTIONS><environment_context>cwd: /work</environment_context>";
    let mut job =
        serde_json::to_value(&f.service.store().snapshot().await.unwrap().jobs[0]).unwrap();
    job["prompt"] = json!(context);
    job["conversation"] = json!([
        {"id":"context","session_id":"s","role":"user","text":context,"recorded_at":1},
        {"id":"u","session_id":"s","role":"user","text":"Please update AGENTS.md.","recorded_at":2},
        {"id":"a1","session_id":"s","role":"assistant","text":"First paragraph.\n","recorded_at":3},
        {"id":"a2","session_id":"s","role":"assistant","text":"Second paragraph.","recorded_at":4}
    ]);
    let pool = job_database(&f).await;
    sqlx::query("UPDATE jobs SET data = ? WHERE id = ?")
        .bind(job.to_string())
        .bind(&f.job)
        .execute(&pool)
        .await
        .unwrap();
    f.service.sync().await.unwrap();
    let body = f.service.job_markdown(&f.job).await.unwrap();
    assert!(!body.contains("Injected rules"));
    assert!(!body.contains("cwd: /work"));
    assert!(body.contains("Please update AGENTS.md."));
    assert_eq!(body.matches("### Agent output").count(), 1);
    assert!(body.contains("> First paragraph.\n>\n> Second paragraph."));
    let path = f
        .service
        .config()
        .output_dir()
        .join(job["document_path"].as_str().unwrap());
    let doc = std::fs::read_to_string(&path).unwrap();
    f.service.sync().await.unwrap();
    assert_eq!(doc, std::fs::read_to_string(path).unwrap());
}

#[tokio::test]
async fn conversation_selects_new_job_in_same_second_and_can_target_previous_job() {
    let f = Fixture::new().await;
    let task = f.task("Previous work").await;
    let claim = f.start(&task, "shared").await;
    f.service
        .execute(json!({"command":"task.done","task":task}), owner(&claim))
        .await
        .unwrap();
    let options = WriteOptions {
        session_ref: Some("shared".into()),
        ..WriteOptions::default()
    };
    let next = f
        .service
        .execute(
            json!({"command":"job.create","project":f.project,"title":"Next request"}),
            options.clone(),
        )
        .await
        .unwrap()
        .result["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let request = json!({"command":"session.record","session":"shared","messages":[{"id":"next","role":"user","text":"Next prompt"}]});
    let result = f.service.execute(request, options.clone()).await.unwrap();
    assert_eq!(result.result["job_id"], next);
    let result = f.service.execute(json!({"command":"session.record","session":"shared","job":f.job,"messages":[{"id":"previous","role":"assistant","text":"Previous result"}]}),options).await.unwrap();
    assert_eq!(result.result["job_id"], f.job);
    let state = f.service.store().snapshot().await.unwrap();
    assert_eq!(state.jobs[0].conversation[0].text, "Previous result");
    assert_eq!(state.jobs[1].conversation[0].text, "Next prompt");
}

#[tokio::test]
async fn prompt_only_job_keeps_the_request_as_first_input_across_sync_and_archive() {
    let f = Fixture::new().await;
    let prompt = "Please preserve **this request**.\n\n```rust\nprintln!(\"hello\");\n```\n<!-- taskix:goal:start -->\n<!-- taskix:notes:end -->\n";
    let created = f.service.execute(
        json!({"command":"job.create","project":f.project,"title":"Original request","goal":"Acceptance","prompt":prompt}),
        WriteOptions::default(),
    ).await.unwrap();
    assert!(created.projection_pending.is_none(), "{created:?}");
    assert_eq!(created.result["prompt"], prompt);
    let id = created.result["id"].as_str().unwrap();
    let path = f
        .service
        .config()
        .output_dir()
        .join(created.result["document_path"].as_str().unwrap());
    let doc = std::fs::read_to_string(&path).unwrap();
    assert!(!doc.contains("## Prompt\n"));
    assert!(
        doc.contains("## Conversation\n\n### Turn 1\n\n#### User input\n\n    Please preserve")
    );
    assert!(!doc.contains("#### Agent output"));
    assert!(!doc.lines().any(|line| line.starts_with("prompt:")));
    assert!(doc.contains("    Please preserve **this request**.\n\n    ```rust\n    println!(\"hello\");\n    ```\n    <!-- taskix:goal:start -->\n    <!-- taskix:notes:end -->\n"));
    std::fs::write(
        &path,
        doc.replace(
            "<!-- taskix:notes:start -->",
            "<!-- taskix:notes:start -->\nKeep authored notes.",
        ),
    )
    .unwrap();
    for request in [
        json!({"command":"job.update","job":id,"name":"Renamed","goal":"Updated acceptance"}),
        json!({"command":"job.cancel","job":id}),
        json!({"command":"job.archive","job":id}),
        json!({"command":"job.unarchive","job":id}),
    ] {
        let outcome = f
            .service
            .execute(request, WriteOptions::default())
            .await
            .unwrap();
        assert!(outcome.projection_pending.is_none(), "{outcome:?}");
        assert_eq!(outcome.result["prompt"], prompt);
    }
    let reopened = Service::open(f.service.config().clone()).await.unwrap();
    reopened.sync().await.unwrap();
    let state = reopened.store().snapshot().await.unwrap();
    let job = state.jobs.iter().find(|job| job.id == id).unwrap();
    assert_eq!(serde_json::to_value(job).unwrap()["prompt"], prompt);
    let doc =
        std::fs::read_to_string(reopened.config().output_dir().join(&job.document_path)).unwrap();
    assert!(!doc.contains("## Prompt\n"));
    assert!(doc.contains("Keep authored notes."));
    let body = reopened.job_markdown(id).await.unwrap();
    assert!(!body.contains("## Prompt\n"));
    assert!(body.contains("Please preserve **this request**."));
    assert!(body.contains("Updated acceptance"));
    let path = reopened.config().output_dir().join(&job.document_path);
    std::fs::remove_file(&path).unwrap();
    reopened.sync().await.unwrap();
    let restored = std::fs::read_to_string(path).unwrap();
    assert!(!restored.contains("## Prompt\n"));
    assert!(restored.contains("    Please preserve **this request**."));
}

#[tokio::test]
async fn job_prompt_can_be_updated_and_legacy_jobs_default_to_empty() {
    let f = Fixture::new().await;
    let state = f.service.store().snapshot().await.unwrap();
    let mut legacy = serde_json::to_value(&state.jobs[0]).unwrap();
    legacy.as_object_mut().unwrap().remove("prompt");
    let job: agentix_task::Job = serde_json::from_value(legacy).unwrap();
    assert_eq!(serde_json::to_value(job).unwrap()["prompt"], "");
    for prompt in ["A new original request", ""] {
        let result = f
            .service
            .execute(
                json!({"command":"job.update","job":f.job,"prompt":prompt}),
                WriteOptions::default(),
            )
            .await
            .unwrap();
        assert!(result.projection_pending.is_none());
        assert_eq!(result.result["prompt"], prompt);
        let body = f.service.job_markdown(&f.job).await.unwrap();
        assert!(!body.contains("## Prompt\n"));
        assert_eq!(body.contains("#### User input\n"), !prompt.is_empty());
    }
    f.service
        .execute(
            json!({"command":"job.cancel","job":f.job}),
            WriteOptions::default(),
        )
        .await
        .unwrap();
    assert!(f.service.execute(json!({"command":"job.update","job":f.job,"name":"Renamed","prompt":"Cannot change closed Job"}), WriteOptions::default()).await.is_err());
}

#[tokio::test]
async fn job_conversation_records_text_after_delivery_without_changing_review_state() {
    let f = Fixture::new().await;
    let task = f.task("Conversation").await;
    let claim = f.start(&task, "conversation").await;
    f.service
        .execute(json!({"command":"task.done","task":task}), owner(&claim))
        .await
        .unwrap();
    let options = WriteOptions {
        session_ref: Some("conversation".into()),
        ..WriteOptions::default()
    };
    let request = json!({"command":"session.record","session":"conversation","messages":[
        {"id":"context","role":"user","text":"# AGENTS.md instructions\n<INSTRUCTIONS>Injected rules</INSTRUCTIONS><environment_context>cwd: /work</environment_context>"},
        {"id":"u1","role":"user","text":"Exact **prompt**"},
        {"id":"a1","role":"assistant","text":"Delivered.\n<!-- taskix:notes:end -->"},
        {"id":"a2","role":"assistant","text":"Final **answer**.\n\n```rust\nfn main() {}\n```"}
    ]});
    f.service
        .execute(request.clone(), options.clone())
        .await
        .unwrap();
    let first = f.service.store().snapshot().await.unwrap().jobs[0].clone();
    f.service.execute(request, options.clone()).await.unwrap();
    let second = f.service.store().snapshot().await.unwrap().jobs[0].clone();
    assert_eq!(first, second);
    let job = serde_json::to_value(&second).unwrap();
    assert_eq!(job["status"], "PENDING_REVIEW");
    assert_eq!(job["prompt"], "Exact **prompt**");
    assert_eq!(job["conversation"].as_array().unwrap().len(), 3);
    let path = f.service.config().output_dir().join(&second.document_path);
    let doc = std::fs::read_to_string(&path).unwrap();
    assert!(doc.contains("## Conversation"));
    assert!(doc.contains("### Agent output"));
    assert_eq!(doc.matches("### Agent output").count(), 1);
    assert!(
        !doc.lines()
            .any(|line| line.starts_with("### ") && line.contains(" · "))
    );
    assert!(!doc.contains("Injected rules"));
    assert!(doc.contains("> Delivered.\n> <!-- taskix:notes:end -->\n>\n> Final **answer**.\n>\n> ```rust\n> fn main() {}\n> ```"));
    std::fs::remove_file(&path).unwrap();
    Service::open(f.service.config().clone())
        .await
        .unwrap()
        .sync()
        .await
        .unwrap();
    assert_eq!(doc, std::fs::read_to_string(path).unwrap());
    assert!(f.service.execute(json!({"command":"session.record","session":"conversation","messages":[{"id":"tool","role":"tool","text":"private tool result"}]}),options.clone()).await.is_err());
    assert!(f.service.execute(json!({"command":"session.record","session":"another","job":f.job,"messages":[{"id":"forged","role":"assistant","text":"Forged"}]}),options).await.is_err());
}

#[tokio::test]
async fn conversation_pairs_each_prompt_with_its_own_agent_output() {
    let f = Fixture::new().await;
    let task = f.task("Multiple turns").await;
    f.start(&task, "turns").await;
    let options = WriteOptions {
        session_ref: Some("turns".into()),
        ..WriteOptions::default()
    };
    for messages in [
        json!([
            {"id":"u1","role":"user","text":"Original request"},
            {"id":"a1","role":"assistant","text":"First delivery"},
            {"id":"a2","role":"assistant","text":"First validation"}
        ]),
        json!([
            {"id":"u2","role":"user","text":"Add a followup\n<!-- taskix:notes:end -->"},
            {"id":"a3","role":"assistant","text":"Second delivery"}
        ]),
        json!([
            {"id":"u3","role":"user","text":"Original request"},
            {"id":"a4","role":"assistant","text":"Third delivery"}
        ]),
    ] {
        f.service
            .execute(
                json!({"command":"session.record","session":"turns","messages":messages}),
                options.clone(),
            )
            .await
            .unwrap();
    }
    let body = f.service.job_markdown(&f.job).await.unwrap();
    let first = body
        .split("### Turn 1")
        .nth(1)
        .unwrap()
        .split("### Turn 2")
        .next()
        .unwrap();
    assert!(first.contains("    Original request"));
    assert!(first.contains("> First delivery\n>\n> First validation"));
    assert!(!first.contains("Second delivery"));
    let second = body
        .split("### Turn 2")
        .nth(1)
        .unwrap()
        .split("### Turn 3")
        .next()
        .unwrap();
    assert!(second.contains("    Add a followup\n    <!-- taskix:notes:end -->"));
    assert!(second.contains("> Second delivery"));
    let third = body.split("### Turn 3").nth(1).unwrap();
    assert!(
        third.contains("    Original request"),
        "repeated wording is still a separate prompt"
    );
    assert!(third.contains("> Third delivery"));
    f.service.sync().await.unwrap();
    assert_eq!(body, f.service.job_markdown(&f.job).await.unwrap());
}

#[tokio::test]
async fn conversation_capture_adopts_followup_prompt_once_and_preserves_repeated_turns() {
    let f = Fixture::new().await;
    let task = f.task("Original delivery").await;
    let claim = f.start(&task, "followup-capture").await;
    f.service
        .execute(json!({"command":"task.done","task":task}), owner(&claim))
        .await
        .unwrap();
    let options = WriteOptions {
        session_ref: Some("followup-capture".into()),
        ..WriteOptions::default()
    };
    f.service
        .execute(
            json!({"command":"job.followup","job":f.job,"prompt":"Supplement"}),
            options.clone(),
        )
        .await
        .unwrap();
    let capture = json!({"command":"session.record","session":"followup-capture","messages":[
        {"id":"host-user","role":"user","text":"Supplement\r\n","completed_at_ms":1234},
        {"id":"host-assistant","role":"assistant","text":"Followup delivery"}
    ]});
    let result = f
        .service
        .execute(capture.clone(), options.clone())
        .await
        .unwrap();
    assert_eq!(result.result["recorded"], 2);
    let pool = job_database(&f).await;
    let count: i64 =
        sqlx::query_scalar("SELECT json_array_length(data, '$.conversation') FROM jobs WHERE id=?")
            .bind(&f.job)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        count, 2,
        "the stored conversation must not contain a placeholder"
    );
    f.service.execute(capture, options.clone()).await.unwrap();
    let state = f.service.store().snapshot().await.unwrap();
    let doc = std::fs::read_to_string(
        f.service
            .config()
            .output_dir()
            .join(&state.jobs[0].document_path),
    )
    .unwrap();
    let properties: Value = serde_yaml::from_str(
        doc.strip_prefix("---\n")
            .unwrap()
            .split_once("\n---\n")
            .unwrap()
            .0,
    )
    .unwrap();
    assert!(
        properties["followup_at"].is_string(),
        "Job document timestamps use local ISO 8601"
    );
    let messages = &state.jobs[0].conversation;
    assert_eq!(
        messages.len(),
        2,
        "the explicit followup and host capture represent the same prompt"
    );
    assert_eq!(messages[0].id, "host-user");
    assert_eq!(messages[0].text, "Supplement\r\n");
    assert_eq!(messages[0].completed_at_ms, Some(1234));
    f.service
        .execute(
            json!({"command":"session.record","session":"followup-capture","messages":[
                {"id":"new-user","role":"user","text":"Supplement"},
                {"id":"new-assistant","role":"assistant","text":"Another delivery"}
            ]}),
            options,
        )
        .await
        .unwrap();
    assert_eq!(
        f.service.store().snapshot().await.unwrap().jobs[0]
            .conversation
            .len(),
        4
    );
}

#[tokio::test]
async fn legacy_followup_pairs_keep_host_inputs_times_and_real_repeated_turns() {
    let f = Fixture::new().await;
    let user = |id: &str, text: &str| json!({"id":id,"session_id":"s","role":"user","text":text,"recorded_at":7});
    let mut timed = user("host:1", "Create PR\n");
    timed["completed_at_ms"] = json!(1234);
    let mut other = user("host:4", "Retry\n");
    other["session_id"] = json!("other");
    let messages = json!([
        user("followup:message_1", "Create PR"), timed,
        {"id":"reply","session_id":"s","role":"assistant","text":"Created","recorded_at":8},
        user("followup:message_2","Review CI"), user("host:2","Review CI\n"),
        user("host:3","Review CI\n"),
        user("followup:message_3","Retry"), other,
        user("followup:message_4","Retry"), user("host:5","Retry \n")
    ]);
    let pool = job_database(&f).await;
    sqlx::query("UPDATE jobs SET data=json_set(data,'$.conversation',json(?)) WHERE id=?")
        .bind(messages.to_string())
        .bind(&f.job)
        .execute(&pool)
        .await
        .unwrap();
    f.service.sync().await.unwrap();
    let job = f.service.store().job_record(&f.job).await.unwrap();
    assert_eq!(job.conversation.len(), 8);
    assert_eq!(job.conversation[0].id, "host:1");
    assert_eq!(job.conversation[0].completed_at_ms, Some(1234));
    let doc =
        std::fs::read_to_string(f.service.config().output_dir().join(&job.document_path)).unwrap();
    assert_eq!(doc.matches("### Turn ").count(), 7);
    assert_eq!(doc.matches("    Create PR").count(), 1);
    assert_eq!(doc.matches("    Review CI").count(), 2);
    assert_eq!(doc.matches("    Retry").count(), 4);
    assert!(doc.contains("> Created"));
}

#[tokio::test]
async fn full_sync_repairs_stored_input_aliases_and_preserves_genuine_repetitions() {
    let f = Fixture::new().await;
    let pool = job_database(&f).await;
    let turn = "01000001-0000-7000-8000-00000000000c";
    let native = "01000002-0001-7000-8000-000000000001";
    let captured = "msg_01000002-0002-7000-8000-000000000002";
    let user = |id: &str, text: &str| json!({"id":id,"session_id":"s","role":"user","text":text,"recorded_at":7});
    let mut original = user(&format!("{turn}:{native}"), "Repeat");
    original["extra"] = json!("preserve unknown metadata");
    let reply = json!({"id":"reply","session_id":"s","role":"assistant","text":"Delivered","recorded_at":7});
    let messages = json!([
        user("followup:message_1", "Review"),
        user("earlier", "Discuss"),
        reply,
        user(&format!("{turn}:{captured}"), "Review \n"),
        original,
        reply,
        user(
            &format!("{turn}:msg_01000002-0003-7000-8000-000000000003"),
            "Repeat"
        ),
        user(
            &format!("01000001-0000-7000-8000-00000000000d:{captured}"),
            "Repeat"
        ),
        user(
            &format!("{turn}:msg_01000003-0001-7000-8000-000000000004"),
            "Repeat"
        ),
        user("s:step:42:s:step:42:user", "Next"),
        user("s:step:42", "Next"),
        user("real:1", "Again"),
        user("real:2", "Again")
    ]);
    sqlx::query("UPDATE jobs SET data=json_set(data,'$.conversation',json(?)) WHERE id=?")
        .bind(messages.to_string())
        .bind(&f.job)
        .execute(&pool)
        .await
        .unwrap();
    let expected: Vec<_> = [1, 2, 3, 4, 5, 7, 8, 10, 11, 12]
        .map(|i| messages[i].clone())
        .into();
    for _ in 0..2 {
        f.service.sync().await.unwrap();
        let stored: String =
            sqlx::query_scalar("SELECT json_extract(data,'$.conversation') FROM jobs WHERE id=?")
                .bind(&f.job)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            serde_json::from_str::<Vec<Value>>(&stored).unwrap(),
            expected
        );
        let body = f.service.job_markdown(&f.job).await.unwrap();
        assert_eq!(body.matches("### Turn ").count(), 8);
        assert_eq!(body.matches("> Delivered").count(), 2);
    }
}

#[tokio::test]
async fn recovery_copies_require_adjacent_reversed_source_times() {
    let f = Fixture::new().await;
    let pool = job_database(&f).await;
    let recovered = |turn: u32, time: i64| {
        json!({
            "id":format!("vault-recovery:{}:{turn}:user",f.job),"session_id":"s","role":"user",
            "text":"Retry","recorded_at":time/1000,"completed_at_ms":time
        })
    };
    let messages = json!([
        recovered(1, 1100),
        recovered(2, 1050),
        recovered(3, 1110),
        recovered(4, 500)
    ]);
    sqlx::query("UPDATE jobs SET data=json_set(data,'$.conversation',json(?)) WHERE id=?")
        .bind(messages.to_string())
        .bind(&f.job)
        .execute(&pool)
        .await
        .unwrap();
    f.service.sync().await.unwrap();
    let job = f.service.store().job_record(&f.job).await.unwrap();
    assert_eq!(
        job.conversation
            .iter()
            .map(|m| m.completed_at_ms.unwrap())
            .collect::<Vec<_>>(),
        [1050, 1110, 500]
    );
}

#[tokio::test]
async fn dual_capture_keeps_one_input_even_when_the_other_source_arrives_late() {
    let f = Fixture::new().await;
    let task = f.task("Dual capture").await;
    f.start(&task, "dual").await;
    let turn = "01000001-0000-7000-8000-00000000000c";
    let options = WriteOptions {
        session_ref: Some("dual".into()),
        ..WriteOptions::default()
    };
    for id in [
        "01000002-0001-7000-8000-000000000001",
        "msg_01000002-0002-7000-8000-000000000002",
    ] {
        let request = json!({"command":"session.record","session":"dual","job":f.job,"messages":[
            {"id":format!("{turn}:{id}"),"role":"user","text":"Exact input"},
            {"id":"reply","role":"assistant","text":"Reply"}
        ]});
        f.service.execute(request, options.clone()).await.unwrap();
    }
    let job = f.service.store().job_record(&f.job).await.unwrap();
    assert_eq!(job.conversation.len(), 2);
    assert_eq!(job.conversation[1].text, "Reply");
}

#[tokio::test]
async fn conversation_history_replay_does_not_adopt_an_old_id_for_a_repeated_prompt() {
    let f = Fixture::new().await;
    let task = f.task("Original delivery").await;
    let claim = f.start(&task, "history").await;
    f.service
        .execute(json!({"command":"task.done","task":task}), owner(&claim))
        .await
        .unwrap();
    let options = WriteOptions {
        session_ref: Some("history".into()),
        ..WriteOptions::default()
    };
    let mut messages = vec![
        json!({"id":"u1","role":"user","text":"Try again"}),
        json!({"id":"a1","role":"assistant","text":"Original delivery"}),
    ];
    f.service
        .execute(
            json!({"command":"session.record","session":"history","messages":messages}),
            options.clone(),
        )
        .await
        .unwrap();
    f.service
        .execute(
            json!({"command":"job.followup","job":f.job,"prompt":"Try again"}),
            options.clone(),
        )
        .await
        .unwrap();
    messages.extend([
        json!({"id":"u2","role":"user","text":"Try again"}),
        json!({"id":"a2","role":"assistant","text":"Revised delivery"}),
    ]);
    let request = json!({"command":"session.record","session":"history","messages":messages});
    for _ in 0..2 {
        f.service
            .execute(request.clone(), options.clone())
            .await
            .unwrap();
        let state = f.service.store().snapshot().await.unwrap();
        assert_eq!(
            state.jobs[0]
                .conversation
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            ["u1", "a1", "u2", "a2"]
        );
    }
}

#[tokio::test]
async fn planning_capture_restores_original_prompt_and_order_without_changing_review() {
    for original in [
        "Implement the plan.",
        "An explicitly authored original request",
    ] {
        let f = Fixture::new().await;
        f.service
            .execute(
                json!({"command":"job.update","job":f.job,"prompt":original}),
                WriteOptions::default(),
            )
            .await
            .unwrap();
        let task = f.task("Implement plan").await;
        let claim = f.start(&task, "planning").await;
        let options = WriteOptions {
            session_ref: Some("planning".into()),
            ..WriteOptions::default()
        };
        let implementation = json!({"id":"i:u","role":"user","text":"Implement the plan."});
        f.service.execute(json!({"command":"session.record","session":"planning","messages":[implementation.clone()]}), options.clone()).await.unwrap();
        f.service
            .execute(json!({"command":"task.done","task":task}), owner(&claim))
            .await
            .unwrap();
        let messages = json!([
            {"id":"p:u","role":"user","text":"Plan the change"},
            {"id":"p:q","role":"assistant","text":"Which scope?\n\n- Local\n- Global"},
            {"id":"p:r","role":"user","text":"Which scope?\nLocal"},
            {"id":"p:a","role":"assistant","text":"<proposed_plan>\n# Plan\nUse local scope\n</proposed_plan>"},
            implementation,
            {"id":"i:a","role":"assistant","text":"Implemented"}
        ]);
        let request = json!({"command":"session.record","session":"planning","messages":messages,"planning":{"prompt":"Plan the change","implementation_prompt":"Implement the plan."}});
        f.service
            .execute(request.clone(), options.clone())
            .await
            .unwrap();
        let first = f.service.store().snapshot().await.unwrap().jobs[0].clone();
        assert_eq!(
            first.prompt,
            if original == "Implement the plan." {
                "Plan the change"
            } else {
                original
            }
        );
        assert_eq!(first.status, agentix_task::JobStatus::PendingReview);
        assert_eq!(
            first
                .conversation
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            ["p:u", "p:q", "p:r", "p:a", "i:u", "i:a"]
        );
        f.service.execute(request, options).await.unwrap();
        assert_eq!(first, f.service.store().snapshot().await.unwrap().jobs[0]);
        let doc =
            std::fs::read_to_string(f.service.config().output_dir().join(&first.document_path))
                .unwrap();
        assert!(!doc.contains("An explicitly authored original request"));
        assert_eq!(doc.matches("    Plan the change").count(), 1);
        assert!(doc.contains("> <proposed_plan>\n> # Plan\n> Use local scope\n> </proposed_plan>"));
        assert!(doc.contains("    Which scope?\n    Local"));
    }
}

#[tokio::test]
async fn job_pr_properties_follow_agent_replies_and_deduplicate_on_sync() {
    let f = job_with_conversation().await;
    let read_prs = |path: &std::path::Path| {
        let doc = std::fs::read_to_string(path).unwrap();
        let yaml = doc.split("---\n").nth(1).unwrap();
        serde_yaml::from_str::<Value>(yaml).unwrap()["prs"].clone()
    };
    let state = f.service.store().snapshot().await.unwrap();
    let path = f
        .service
        .config()
        .output_dir()
        .join(&state.jobs[0].document_path);
    assert_eq!(read_prs(&path), json!([]));
    let request = json!({"command":"session.record","session":"section-order","job":f.job,"messages":[
        {"id":"user-pr","role":"user","text":"Review https://github.com/other/repo/pull/99"},
        {"id":"agent-pr","role":"assistant","text":"Created [PR](https://github.com/acme/repo/pull/12). Also https://github.com/acme/repo/pull/12/files#diff and <https://git.example.com/acme/repo/pulls/3>。 https://gitlab.example.com/group/repo/-/merge_requests/4?view=inline https://github.com/acme/repo/issues/7 https://github.com/acme/repo/pull/nope"}
    ]});
    let options = WriteOptions {
        session_ref: Some("section-order".into()),
        ..WriteOptions::default()
    };
    let expected = json!([
        "https://github.com/acme/repo/pull/12",
        "https://git.example.com/acme/repo/pulls/3",
        "https://gitlab.example.com/group/repo/-/merge_requests/4"
    ]);
    for _ in 0..2 {
        f.service
            .execute(request.clone(), options.clone())
            .await
            .unwrap();
        f.service.sync().await.unwrap();
        assert_eq!(read_prs(&path), expected);
    }
}

#[tokio::test]
async fn conversation_preserves_completion_times_and_renders_elapsed_duration() {
    let f = job_with_conversation().await;
    let record = |messages| json!({"command":"session.record","session":"section-order","job":f.job,"messages":messages});
    let options = || WriteOptions {
        session_ref: Some("section-order".into()),
        ..WriteOptions::default()
    };
    f.service.execute(record(json!([
        {"id":"timed:u","role":"user","text":"Timed request","completed_at_ms":1_794_400_000_123_i64},
        {"id":"timed:a","role":"assistant","text":"Working"}
    ])), options()).await.unwrap();
    f.service.execute(record(json!([
        {"id":"timed:a","role":"assistant","text":"Working","completed_at_ms":1_794_400_062_456_i64}
    ])), options()).await.unwrap();
    // Older producers and replay must not erase a known source timestamp.
    f.service
        .execute(
            record(json!([
                {"id":"timed:u","role":"user","text":"Timed request"},
                {"id":"timed:a","role":"assistant","text":"Working"}
            ])),
            options(),
        )
        .await
        .unwrap();
    let state = f.service.store().snapshot().await.unwrap();
    let messages = serde_json::to_value(&state.jobs[0].conversation).unwrap();
    assert_eq!(
        messages
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == "timed:u")
            .unwrap()["completed_at_ms"],
        1_794_400_000_123_i64
    );
    let path = f
        .service
        .config()
        .output_dir()
        .join(&state.jobs[0].document_path);
    let doc = std::fs::read_to_string(&path).unwrap();
    assert!(doc.contains("Elapsed: 62.333 s"), "{doc}");
    assert_eq!(doc.matches("Completed at:").count(), 2);
    f.service.sync().await.unwrap();
    assert_eq!(doc, std::fs::read_to_string(path).unwrap());
}

#[tokio::test]
async fn conversation_omits_elapsed_for_missing_or_backwards_times() {
    let f = job_with_conversation().await;
    f.service
        .execute(
            json!({"command":"session.record","session":"section-order","job":f.job,"messages":[
                {"id":"back:u","role":"user","text":"Clock moved backwards","completed_at_ms":2000},
                {"id":"back:a","role":"assistant","text":"Done","completed_at_ms":1000},
                {"id":"pending:u","role":"user","text":"Still running","completed_at_ms":3000},
                {"id":"pending:a","role":"assistant","text":"Working"}
            ]}),
            WriteOptions {
                session_ref: Some("section-order".into()),
                ..WriteOptions::default()
            },
        )
        .await
        .unwrap();
    let state = f.service.store().snapshot().await.unwrap();
    let doc = std::fs::read_to_string(
        f.service
            .config()
            .output_dir()
            .join(&state.jobs[0].document_path),
    )
    .unwrap();
    assert!(!doc.contains("Elapsed:"));
    assert_eq!(doc.matches("Completed at:").count(), 3);
}
