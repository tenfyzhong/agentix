use super::{Fixture, Value, WriteOptions, json, owner};
use agentix_task::{Outcome, Service};

async fn revisions(fixture: &Fixture, task: &str) -> (i64, i64) {
    let job = fixture
        .service
        .store()
        .job_record(&fixture.job)
        .await
        .unwrap();
    let task = fixture.service.store().task_result(task).await.unwrap();
    (job.revision, task["revision"].as_i64().unwrap())
}

async fn accept(
    service: &Service,
    project: &str,
    job: &str,
    task: &str,
    (job_revision, task_revision): (i64, i64),
    session: &str,
) -> anyhow::Result<Outcome> {
    service
        .accept_task(
            job,
            task,
            project,
            job_revision,
            WriteOptions {
                actor_ref: format!("agent:{session}"),
                session_ref: Some(session.into()),
                expected_revision: Some(task_revision),
                idempotency_key: Some(format!("accept-{session}-{task}")),
                ..WriteOptions::default()
            },
            json!({"command":"task.accept","project":project,
                "params":{"job_id":job,"task_id":task,
                    "expect_job_revision":job_revision,"expect_task_revision":task_revision}}),
        )
        .await
}

#[tokio::test]
async fn accepts_exact_ready_task_in_a_separate_session_and_replays_original_receipt() {
    let f = Fixture::new().await;
    let parent_task = f.task("Parent work").await;
    let target = f.task("Delegated work").await;
    let parent = f.start(&parent_task, "agy:parent").await;
    let job_before = f.service.store().job_record(&f.job).await.unwrap();
    let revision = revisions(&f, &target).await;
    let run = || {
        accept(
            &f.service,
            &f.project,
            &f.job,
            &target,
            revision,
            "codex:worker",
        )
    };
    let (first, replay) = tokio::join!(run(), run());
    let first = first.unwrap();
    assert_eq!(first.sequence, replay.as_ref().unwrap().sequence);
    assert_eq!(first.result, replay.unwrap().result);
    let result = first.result;
    assert_eq!(result["task"]["id"], target);
    assert_eq!(result["task"]["phase"], "PLANNING");
    assert_eq!(result["task"]["revision"], revision.1 + 1);
    assert_eq!(
        result["task"]["lease"]["executor_ref"],
        "agent:codex:worker"
    );
    assert_eq!(result["task"]["lease"]["session_ref"], "codex:worker");
    assert_ne!(result["task"]["lease"]["token"], parent["lease"]["token"]);
    assert_eq!(result["job"]["revision"], revision.0 + 1);
    assert_eq!(result["next"], "review_plan");
    let job_after = f.service.store().job_record(&f.job).await.unwrap();
    assert_eq!(job_after.conversation, job_before.conversation);
    assert_eq!(job_after.session_id, job_before.session_id);
    assert_eq!(
        f.service.store().task_result(&parent_task).await.unwrap(),
        parent
    );
}

#[tokio::test]
async fn rejects_prefix_wrong_job_wrong_project_or_stale_revision_without_claiming() {
    let f = Fixture::new().await;
    let target = f.task("Delegated work").await;
    let other_job = f
        .service
        .execute(
            json!({"command":"job.create","project":f.project,"title":"Other Job"}),
            WriteOptions::default(),
        )
        .await
        .unwrap()
        .result;
    let before = f.service.store().task_result(&target).await.unwrap();
    let revision = revisions(&f, &target).await;
    let short_task = &target[..target.len() - 4];
    let short_job = &f.job[..f.job.len() - 4];
    for (project, job, task, version, message) in [
        (&*f.project, &*f.job, short_task, revision, "exact Task"),
        (&*f.project, short_job, &*target, revision, "exact Job"),
        (
            &*f.project,
            other_job["id"].as_str().unwrap(),
            &*target,
            revision,
            "exact Job",
        ),
        (
            "prj_another_project",
            &*f.job,
            &*target,
            revision,
            "Project",
        ),
        (
            &*f.project,
            &*f.job,
            &*target,
            (revision.0 - 1, revision.1),
            "Job revision",
        ),
        (
            &*f.project,
            &*f.job,
            &*target,
            (revision.0, revision.1 - 1),
            "revision changed",
        ),
    ] {
        let error = accept(&f.service, project, job, task, version, "codex:worker")
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(message),
            "{error:?} did not contain {message:?}"
        );
    }
    assert_eq!(
        f.service.store().task_result(&target).await.unwrap(),
        before
    );
    assert_eq!(revisions(&f, &target).await, revision);
}

#[tokio::test]
async fn enforces_dependency_readiness_and_never_reclaims_active_or_blocked_tasks() {
    let f = Fixture::new().await;
    let dependency = f.task("Prerequisite").await;
    let dependent = f.task("Delegated work").await;
    f.service
        .execute(
            json!({"command":"task.depend","task":dependent,"dependency":dependency}),
            WriteOptions::default(),
        )
        .await
        .unwrap();
    let session = "codex:worker";
    let try_accept = |task: String| {
        let f = &f;
        async move {
            accept(
                &f.service,
                &f.project,
                &f.job,
                &task,
                revisions(f, &task).await,
                session,
            )
            .await
        }
    };
    assert!(
        try_accept(dependent.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("dependencies")
    );
    let claim = f.start(&dependency, session).await;
    assert!(
        try_accept(dependency.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("TODO")
    );
    let spare = f.task("Independent work").await;
    assert!(
        try_accept(spare.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("already leased")
    );
    f.service
        .execute(
            json!({"command":"task.done","task":dependency}),
            owner(&claim),
        )
        .await
        .unwrap();
    let claim: Value = try_accept(dependent.clone()).await.unwrap().result["task"].clone();
    assert_eq!(claim["lease"]["session_ref"], session);
    f.service
        .execute(
            json!({"command":"session.interrupt","session":session}),
            WriteOptions::default(),
        )
        .await
        .unwrap();
    assert!(
        accept(
            &f.service,
            &f.project,
            &f.job,
            &dependent,
            revisions(&f, &dependent).await,
            "pi:replacement",
        )
        .await
        .unwrap_err()
        .to_string()
        .contains("TODO")
    );
}
