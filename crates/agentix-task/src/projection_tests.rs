use super::*;

thread_local! {
    pub(super) static FRONTMATTER_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

async fn export_fixture() -> (tempfile::TempDir, Service, String) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".obsidian")).unwrap();
    let service = Service::open(Config {
        tracking: crate::TrackingConfig::default(),
        schema_version: 1,
        storage: crate::StorageConfig {
            path: dir.path().join("tasks.sqlite3"),
        },
        documents: crate::DocumentConfig {
            root: dir.path().to_owned(),
            directory: "notes".into(),
            archive_directory: "Archived Projects".into(),
        },
    })
    .await
    .unwrap();
    let project = service
        .store
        .execute(
            json!({"command":"project.register","name":"Export","root":dir.path()}),
            WriteOptions::default(),
        )
        .await
        .unwrap()
        .result;
    let job = service
        .store
        .execute(
            json!({"command":"job.create","project":project["id"],"title":"Export"}),
            WriteOptions::default(),
        )
        .await
        .unwrap()
        .result;
    let task = service
        .store
        .execute(
            json!({"command":"task.add","job":job["id"],"title":"Task"}),
            WriteOptions::default(),
        )
        .await
        .unwrap()
        .result;
    (dir, service, task["id"].as_str().unwrap().to_owned())
}

#[tokio::test]
async fn failed_group_receipt_rolls_back_only_its_task_and_job_revision() {
    let (_dir, service, task) = export_fixture().await;
    let record = service.store.task_result(&task).await.unwrap();
    let job = record["job_id"].as_str().unwrap();
    let before = service.store.job_record(job).await.unwrap();
    sqlx::query(
        "CREATE TRIGGER reject_second BEFORE INSERT ON idempotency_keys
         WHEN NEW.key='second' BEGIN SELECT RAISE(ABORT,'receipt failure'); END",
    )
    .execute(&service.store.pool)
    .await
    .unwrap();
    let items = ["first", "second", "skipped"].map(|key| {
        (
            json!({"command":"task.add","job":job,"title":key}),
            WriteOptions {
                idempotency_key: Some(key.to_owned()),
                ..WriteOptions::default()
            },
        )
    });
    let (outcomes, error) = service.add_tasks(Vec::from(items)).await.unwrap();
    assert!(format!("{:#}", error.unwrap()).contains("receipt failure"));
    assert_eq!(outcomes.len(), 1);
    let after = service.store.job_record(job).await.unwrap();
    assert_eq!(after.revision, before.revision + 1);
    let tasks = service
        .store
        .tasks(Some(job), None, None, false)
        .await
        .unwrap();
    assert_eq!(tasks.len(), 2);
    assert!(tasks.iter().any(|t| t.title == "first"));
}

#[tokio::test]
async fn grouped_additions_report_missing_jobs_at_the_first_item() {
    let (_dir, service, _) = export_fixture().await;
    let additions = ["A", "B"].map(|title| {
        (
            json!({"command":"task.add","job":"job_missing","title":title}),
            WriteOptions::default(),
        )
    });
    let (outcomes, error) = service.add_tasks(Vec::from(additions)).await.unwrap();
    assert!(outcomes.is_empty());
    assert!(error.unwrap().to_string().contains("job_missing"));
}

#[tokio::test]
async fn obsidian_export_does_not_generate_markdown_for_properties() {
    let (_dir, service, task) = export_fixture().await;
    FRONTMATTER_CALLS.set(0);
    let snapshot = service.obsidian_snapshot().await.unwrap();
    assert_eq!(
        FRONTMATTER_CALLS.get(),
        0,
        "property exports should not render and parse Markdown"
    );
    let point = service.obsidian_note(&task).await.unwrap();
    assert_eq!(snapshot["notes"][0], point);
}

#[tokio::test]
async fn obsidian_export_ignores_authored_bodies() {
    let (_dir, service, _) = export_fixture().await;
    let project = service.store.projects().await.unwrap()[0].id.clone();
    service
        .store
        .execute(
            json!({"command":"issue.create","project":project,"title":"Submission"}),
            WriteOptions::default(),
        )
        .await
        .unwrap();
    let expected = service.obsidian_snapshot().await.unwrap();
    assert_eq!(expected["notes"].as_array().unwrap().len(), 3);
    // Valid JSON with deliberately incompatible body types makes accidental
    // full-entity deserialization fail, without relying on wall-clock timing.
    for query in [
        "UPDATE tasks SET data = json_set(data, '$.title', json('{}'))",
        "UPDATE jobs SET data = json_set(data, '$.title', json('{}'), '$.goal', json('{}'), '$.prompt', json('{}'), '$.conversation', json('{}'))",
    ] {
        sqlx::query(query)
            .execute(&service.store.pool)
            .await
            .unwrap();
    }
    assert_eq!(service.obsidian_snapshot().await.unwrap(), expected);
}

#[tokio::test]
async fn obsidian_metadata_payload_does_not_grow_with_job_conversation() {
    let (_dir, service, _) = export_fixture().await;
    let expected = service.store.obsidian_records().await.unwrap();
    let conversation = json!([{"user_input":"x".repeat(1_000_000)}]).to_string();
    sqlx::query("UPDATE jobs SET data = json_set(data, '$.conversation', json(?))")
        .bind(conversation)
        .execute(&service.store.pool)
        .await
        .unwrap();
    assert_eq!(service.store.obsidian_records().await.unwrap(), expected);
}

#[tokio::test]
async fn obsidian_export_ignores_plan_and_lease_bodies() {
    let (_dir, service, task) = export_fixture().await;
    let expected = service.obsidian_snapshot().await.unwrap();
    sqlx::query("INSERT INTO plans(id,data) VALUES('plan_unrelated','{}')")
        .execute(&service.store.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO task_leases(id,data) VALUES(?,'{}')")
        .bind(&task)
        .execute(&service.store.pool)
        .await
        .unwrap();
    assert_eq!(service.obsidian_snapshot().await.unwrap(), expected);
}

#[tokio::test]
async fn full_projection_does_not_rescan_entity_vectors_for_each_document() {
    let (_dir, service, _) = export_fixture().await;
    let project = service.store.projects().await.unwrap()[0].id.clone();
    for index in 0..64 {
        let job = service
            .store
            .execute(
                json!({"command":"job.create","project":project,"title":format!("Job {index}")}),
                WriteOptions::default(),
            )
            .await
            .unwrap()
            .result;
        service
            .store
            .execute(
                json!({"command":"task.add","job":job["id"],"title":format!("Task {index}")}),
                WriteOptions::default(),
            )
            .await
            .unwrap();
    }
    let state = service.store.snapshot().await.unwrap();
    crate::model::RESOLVE_ITEMS.set(0);
    service
        .render_state_locked(&state, None, &BTreeMap::new())
        .await
        .unwrap();
    let visited = crate::model::RESOLVE_ITEMS.get();
    assert!(
        visited < state.tasks.len() * 20,
        "full projection scanned {visited} entity identifiers for {} tasks",
        state.tasks.len()
    );
}

async fn planned_export_fixture() -> (tempfile::TempDir, Service, String) {
    let (dir, service, task) = export_fixture().await;
    let claim = service
        .store
        .execute(
            json!({"command":"task.claim","task":task,"executor":"agent:test","session":"export"}),
            WriteOptions::default(),
        )
        .await
        .unwrap()
        .result;
    service
        .execute(
            json!({"command":"plan.create","task":task,"body":"Initial plan"}),
            WriteOptions {
                session_ref: Some("export".into()),
                lease_token: Some(claim["lease"]["token"].as_str().unwrap().into()),
                ..WriteOptions::default()
            },
        )
        .await
        .unwrap();
    (dir, service, task)
}

#[tokio::test]
async fn publication_receipts_share_one_commit() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let (_dir, service, _) = planned_export_fixture().await;
    let project = service.store.projects().await.unwrap()[0].id.clone();
    for index in 0..16 {
        service
            .store
            .execute(
                json!({"command":"job.create","project":project,"title":format!("Extra {index}")}),
                WriteOptions::default(),
            )
            .await
            .unwrap();
    }
    let state = service.store.snapshot().await.unwrap();
    let commits = Arc::new(AtomicUsize::new(0));
    // Install on every connection without allowing the pool to reuse one slot.
    let mut connections = Vec::new();
    for _ in 0..4 {
        let mut conn = service.store.pool.acquire().await.unwrap();
        let measured = commits.clone();
        conn.lock_handle().await.unwrap().set_commit_hook(move || {
            measured.fetch_add(1, Ordering::Relaxed);
            true
        });
        connections.push(conn);
    }
    drop(connections);
    service
        .render_state_locked(&state, None, &BTreeMap::new())
        .await
        .unwrap();
    assert_eq!(
        commits.load(Ordering::Relaxed),
        1,
        "Plan hashes, Job metadata, and document receipts must commit together"
    );
}

#[tokio::test]
async fn failed_document_receipt_rolls_back_plan_and_goal_metadata() {
    let (_dir, service, _) = planned_export_fixture().await;
    sqlx::query(
        "UPDATE plans SET data=json_set(data,'$.hash','old-hash','$.pending_body','Pending body')",
    )
    .execute(&service.store.pool)
    .await
    .unwrap();
    let state = service.store.snapshot().await.unwrap();
    let key = format!("goal:{}", state.jobs[0].id);
    service
        .store
        .set_metadata(&key, &json!("Previous goal"))
        .await
        .unwrap();
    sqlx::query("CREATE TRIGGER reject_receipt BEFORE INSERT ON document_registry BEGIN SELECT RAISE(ABORT,'receipt failure'); END").execute(&service.store.pool).await.unwrap();
    let error = service
        .render_state_locked(&state, None, &BTreeMap::new())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("receipt failure"));
    let after = service.store.snapshot().await.unwrap();
    assert_eq!(after.plans, state.plans);
    assert_eq!(
        service.store.metadata(&key).await.unwrap(),
        Some(json!("Previous goal"))
    );
    sqlx::query("DROP TRIGGER reject_receipt")
        .execute(&service.store.pool)
        .await
        .unwrap();
    service
        .render_state_locked(&after, None, &BTreeMap::new())
        .await
        .unwrap();
    let recovered = service.store.snapshot().await.unwrap();
    assert!(recovered.plans[0].pending_body.is_none());
    assert_ne!(recovered.plans[0].hash, "old-hash");
    assert_eq!(
        service.store.metadata(&key).await.unwrap(),
        Some(json!(state.jobs[0].goal))
    );
}

#[tokio::test]
async fn stale_plan_receipt_preserves_the_newer_version() {
    let (_dir, service, _) = planned_export_fixture().await;
    let state = service.store.snapshot().await.unwrap();
    let plan = &state.plans[0];
    sqlx::query("UPDATE plans SET data=json_set(data,'$.version',?,'$.hash','newer-hash','$.pending_body','Newer body') WHERE id=?")
        .bind(plan.version + 1).bind(&plan.id).execute(&service.store.pool).await.unwrap();
    let expected = service.store.snapshot().await.unwrap().plans;
    let metadata = crate::publication::PublicationMetadata {
        plans: vec![crate::publication::PublishedPlan {
            id: plan.id.clone(),
            version: plan.version,
            hash: "stale-hash".into(),
        }],
        ..Default::default()
    };
    service
        .store
        .acknowledge_documents(
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeSet::new(),
            0,
            &metadata,
        )
        .await
        .unwrap();
    assert_eq!(service.store.snapshot().await.unwrap().plans, expected);
}

#[tokio::test]
async fn archived_relative_paths_stay_inside_vault_and_render_relative_links() {
    let (dir, service, _) = export_fixture().await;
    let path = dir.path().join("Archived Projects/Export/Board.md");
    assert_eq!(
        service
            .safe_path("Archived Projects/Export/Board.md")
            .unwrap(),
        path
    );
    assert!(service.safe_path(path.to_str().unwrap()).is_err());
    assert_eq!(
        service.link("Archived Projects/Export/Board.md", "Board"),
        "[[Archived Projects/Export/Board|Board]]"
    );
    assert!(
        service
            .safe_path(
                dir.path()
                    .parent()
                    .unwrap()
                    .join("outside.md")
                    .to_str()
                    .unwrap()
            )
            .is_err()
    );
    assert!(service.safe_path("../outside.md").is_err());
    assert!(
        service
            .safe_path(
                dir.path()
                    .join("Archived Projects/../outside.md")
                    .to_str()
                    .unwrap()
            )
            .is_err()
    );
}

#[tokio::test]
async fn workflow_plan_does_not_flush_unrelated_pending_documents() {
    let (_dir, service, id) = export_fixture().await;
    service.sync().await.unwrap();
    let service = service.with_deferred_projections();
    let project = service.store.task_result(&id).await.unwrap()["project_id"].clone();
    let other = service
        .execute(
            json!({"command":"job.create","project":project,"title":"Later"}),
            WriteOptions::default(),
        )
        .await
        .unwrap()
        .result;
    let (request, options, source) = launch_inputs(&service, &id).await;
    let outcome = service.launch(request, options, source).await.unwrap();
    assert_eq!(outcome.result["task"]["phase"], "EXECUTING");
    assert!(
        service
            .store
            .document_generation(&format!("job:{}", other["id"].as_str().unwrap()))
            .await
            .unwrap()
            .is_some()
    );
}

async fn launch_inputs(service: &Service, id: &str) -> (Value, WriteOptions, Value) {
    let task = service
        .execute(
            json!({"command":"task.claim","task":id,"session":"s","executor":"agent:test:s"}),
            WriteOptions::default(),
        )
        .await
        .unwrap()
        .result;
    let options = WriteOptions {
        actor_ref: "agent:test:s".into(),
        session_ref: Some("s".into()),
        lease_token: Some(task["lease"]["token"].as_str().unwrap().to_owned()),
        expected_revision: Some(task["revision"].as_i64().unwrap()),
        idempotency_key: Some("launch".into()),
        ..Default::default()
    };

    (
        json!({"command":"task.start","task":id,"workflow":{"project":task["project_id"]}}),
        options,
        json!({"command":"task.launch","params":{"plan":{"mode":"create","body":"Verify this."}}}),
    )
}

#[tokio::test]
async fn workflow_plan_retry_after_failed_publication_keeps_one_version() {
    let (dir, service, id) = export_fixture().await;
    service.sync().await.unwrap();
    let service = service.with_deferred_projections();
    let (request, options, source) = launch_inputs(&service, &id).await;
    let state = service.store.task_document_snapshot(&id).await.unwrap();
    let path = service
        .safe_path(
            &crate::naming::task_path(&state, &state.tasks[state.task_index(&id).unwrap()])
                .unwrap(),
        )
        .unwrap();
    let parent = path.parent().unwrap();
    let backup = dir.path().join("backup");
    std::fs::rename(parent, &backup).unwrap();
    std::fs::write(parent, "publication blocked").unwrap();
    let failed = service
        .launch(request.clone(), options.clone(), source.clone())
        .await
        .unwrap();
    assert_eq!(failed.result["status"], "plan_pending");
    assert_eq!(
        service.store.task_result(&id).await.unwrap()["phase"],
        "PLANNING"
    );
    std::fs::remove_file(parent).unwrap();
    std::fs::rename(&backup, parent).unwrap();
    let result = service.launch(request, options, source).await.unwrap();
    assert_eq!(result.result["task"]["phase"], "EXECUTING");
    assert_eq!(service.plan(&id).await.unwrap()["version"], 1);
}

async fn seed_task_delivery(service: &Service, task: &str, delivery: &Value) {
    sqlx::query(
        "UPDATE tasks SET data=json_set(data, '$.delivery', json(?),
            '$.last_executor', 'agent:codex:worker',
            '$.last_session', 'worker-session') WHERE id=?",
    )
    .bind(delivery.to_string())
    .bind(task)
    .execute(&service.store.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn task_delivery_projects_to_job_and_task_without_injecting_markup() {
    let (_dir, service, task_id) = planned_export_fixture().await;
    let state = service.store.snapshot().await.unwrap();
    let task = &state.tasks[state.task_index(&task_id).unwrap()];
    let job_path = service.safe_path(&state.jobs[0].document_path).unwrap();
    let task_path = service
        .safe_path(&crate::naming::task_path(&state, task).unwrap())
        .unwrap();
    let original = std::fs::read_to_string(&job_path).unwrap();
    std::fs::write(
        &job_path,
        original.replace(
            "<!-- taskix:notes:start -->\n\n",
            "<!-- taskix:notes:start -->\n\nAuthored **notes**.\n",
        ),
    )
    .unwrap();
    let commit = "ac5433bdee4c746b371f4d876a14fe6c3a4370eb";
    seed_task_delivery(
        &service,
        &task_id,
        &json!({
            "summary": "Delivered the fixture.\n<!-- taskix:notes:end -->\n| [external](https://example.test) <img src=x>",
            "commits": [commit],
            "artifacts": ["reports/output.md\n## Forged heading", "# Forged list heading"],
            "evidence": [{
                "criterion": "Full output is safe",
                "observation": format!("Verification passed.\n<!-- taskix:task-delivery:end -->\n<script>alert(1)</script>{} Full Task output.", "x".repeat(241))
            }]
        }),
    )
    .await;
    for key in [format!("job:{}", task.job_id), format!("task:{task_id}")] {
        let scoped = service.store.projection_snapshot(&key).await.unwrap();
        service
            .render_state_locked(&scoped, Some(&key), &BTreeMap::new())
            .await
            .unwrap();
    }

    let job = std::fs::read_to_string(job_path).unwrap();
    let task_doc = std::fs::read_to_string(task_path).unwrap();
    for doc in [&job, &task_doc] {
        assert!(doc.contains("## Delivery"), "{doc}");
        assert!(doc.contains("Delivered the fixture."), "{doc}");
        assert!(doc.contains(commit));
        assert!(doc.contains("agent:codex:worker"));
        assert!(doc.contains("Verification passed."));
        assert!(!doc.contains("[external](https://example.test)"));
        assert!(!doc.contains("<img src=x>"));
        assert!(!doc.contains("<script>alert(1)</script>"));
        assert!(!doc.lines().any(|line| line == "## Forged heading"));
    }
    let delivery = job.split_once("## Delivery").unwrap().1;
    let expected_link = service.link(&crate::naming::task_path(&state, task).unwrap(), &task.name);
    assert!(delivery.contains(&expected_link));
    assert!(delivery.contains(&task.status.to_string()));
    assert!(job.contains("Authored **notes**."));
    assert_eq!(job.matches("<!-- taskix:notes:end -->").count(), 1);
    assert!(!job.contains("reports/output.md"));
    assert!(task_doc.contains("Full output is safe"));
    assert!(task_doc.contains("reports/output.md"));
    assert!(!task_doc.contains("- # Forged list heading"));
    assert!(task_doc.contains("Full Task output."));
    assert!(!job.contains("Full Task output."));
    assert!(task_doc.contains("worker-session"));
    assert!(task_doc.contains("Initial plan"));
}

#[tokio::test]
async fn generated_delivery_survives_plan_publication_without_entering_the_plan_body() {
    let (_dir, service, task_id) = planned_export_fixture().await;
    let initial = service.plan(&task_id).await.unwrap();
    let task_path = std::path::PathBuf::from(initial["absolute_path"].as_str().unwrap());
    let authored = "Initial plan\n\n## Authored notes\n\nKeep this plan text.\n\n```md\n<!-- taskix:task-delivery:end -->\n```";
    let old_doc = std::fs::read_to_string(&task_path).unwrap();
    std::fs::write(&task_path, old_doc.replace("Initial plan", authored)).unwrap();
    seed_task_delivery(
        &service,
        &task_id,
        &json!({
            "summary": "Generated delivery, not a Plan instruction.",
            "commits": [],
            "artifacts": [],
            "evidence": []
        }),
    )
    .await;
    service.render_locked().await.unwrap();

    let delivered_doc = std::fs::read_to_string(&task_path).unwrap();
    assert!(delivered_doc.contains("Generated delivery, not a Plan instruction."));
    let published_plan = service.plan(&task_id).await.unwrap();
    assert_eq!(published_plan["body"], authored);
    assert!(
        published_plan["properties"]
            .get(delivery::DELIVERY_PROPERTY)
            .is_none()
    );
    let plan_input = delivery::plan_input(&delivered_doc).unwrap();
    assert_eq!(split_properties(&plan_input).unwrap().1, authored);
    assert!(!plan_input.contains("Generated delivery, not a Plan instruction."));
    assert_eq!(service.task_markdown(&task_id).await.unwrap(), authored);

    let state = service.store.snapshot().await.unwrap();
    let plan = &state.plans[0];
    verify_review(
        plan,
        delivered_doc.as_bytes(),
        &json!({"version":plan.version,"body":authored}),
    )
    .unwrap();
    sqlx::query("UPDATE plans SET data=json_set(data,'$.pending_body',?) WHERE id=?")
        .bind(&delivered_doc)
        .bind(&plan.id)
        .execute(&service.store.pool)
        .await
        .unwrap();
    service.render_locked().await.unwrap();
    service.render_locked().await.unwrap();
    assert_eq!(std::fs::read_to_string(&task_path).unwrap(), delivered_doc);
    assert_eq!(service.plan(&task_id).await.unwrap()["body"], authored);

    sqlx::query("UPDATE tasks SET data=json_remove(data, '$.delivery') WHERE id=?")
        .bind(&task_id)
        .execute(&service.store.pool)
        .await
        .unwrap();
    service.render_locked().await.unwrap();
    let cleaned = std::fs::read_to_string(task_path).unwrap();
    assert!(!cleaned.contains("## Delivery"));
    assert_eq!(split_properties(&cleaned).unwrap().1, authored);
}
