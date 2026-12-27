import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { registerExtension } from "../runtime.mjs";
import { runRpc } from "../taskix-cli.mjs";
import { startTaskix } from "./support/task-service.mjs";

const binary = process.env.AGENTIX_WORKFLOW_TASKIX || process.env.AGENTIX_TEST_TASKIX;
const integration = { skip: !binary };

async function fixture(t, extraEnv = {}, worktree = false) {
    const cwd = await mkdtemp(join(tmpdir(), "taskix-batch-"));
    const config = join(cwd, "config.toml"), vault = join(cwd, "vault");
    const env = { ...process.env, HOME: cwd, USERPROFILE: cwd, TASKIX_CONFIG: config,
        TASKIX_DECISION_ENABLED: "false", TASKIX_MEMORY_ENABLED: "false", ...extraEnv };
    let stop;
    t.after(async () => {
        await stop?.();
        await rm(cwd, { recursive: true, force: true });
    });
    await mkdir(join(vault, ".obsidian"), { recursive: true });
    execFileSync(binary, ["--config", config, "init", "--root", vault, "--database", join(cwd, "tasks.db")], { cwd, env });
    stop = await startTaskix(binary, config, cwd, env);
    const session = "bench", ctx = { cwd, sessionManager: { getSessionId: () => session } };
    const options = { cwd, config, session, executor: "agent:codex:bench" };
    const project = (await runRpc("project.register", { root: cwd, name: "Batch" }, options)).result.id;
    if (worktree) {
        const git = (...args) => execFileSync("git", args, { cwd, env, stdio: "pipe" });
        git("init", "--quiet");
        git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "-s", "--allow-empty", "-m", "test: create fixture");
        ctx.cwd = join(cwd, ".git", "wtm", "scenario");
        git("worktree", "add", "--detach", ctx.cwd);
    }
    let tool;
    const requests = [];
    registerExtension({ on() {}, registerTool(value) { tool = value; } }, "codex",
        undefined, undefined, undefined, { env }, (method, fields, opts) => {
            requests.push(method);
            return runRpc(method, fields, { ...opts, config });
        });
    const calls = [];
    let serial = 0;
    async function stage(turn) {
        ctx.turnId = turn;
        const file = join(cwd, "messages.json");
        await writeFile(file, JSON.stringify({ turn_id: turn, source: "host",
            messages: [{ id: turn, role: "user", text: turn }] }));
        await runRpc("hook.record", { file }, options);
    }
    async function call(method, params, key = String(++serial), host = ctx) {
        calls.push(method);
        const response = await tool.execute(key, { method, params }, undefined, undefined, host);
        if (method.endsWith(".classify")) return response.details;
        assert.equal(response.details.ok, true, response.content[0].text);
        if (["job.begin", "job.resume", "job.supplement", "job.status", "task.accept", "task.launch", "task.finish"].includes(method))
            assert.doesNotMatch(response.content[0].text, /"token":/);
        return response.details.result;
    }
    const restart = async () => {
        await stop();
        stop = await startTaskix(binary, config, cwd, env);
    };
    return { call, calls, requests, stage, project, cwd, restart, ctx, env, rpc: (method, params, path = cwd) => runRpc(method, params, { ...options, cwd: path }).then(r => r.result) };
}

const begin = { job: { title: "Implementation", prompt: "Build", review_policy: "required" }, task: { title: "Build it" } };
const launch = task => ({ task_id: task.id, expect_task_revision: task.revision, plan: { mode: "create", body: "Run tests." } });
const finish = ({ job, task }) => ({ task_id: task.id, expect_job_revision: job.revision,
    expect_task_revision: task.revision, evidence: [{ criterion: "Tests", observation: "Suite passed" }] });

test("workflow_commits_and_replays_each_scene_with_one_service_request", integration, async t => {
    const { call, stage, requests, rpc, restart } = await fixture(t);
    await stage("Build");
    const first = await call("job.begin", begin, "intake");
    assert.deepEqual(requests, ["job.begin"]);
    assert.equal(first.task.phase, "PLANNING");
    assert.equal(first.job.revision, (await rpc("job.show", { id: first.job.id })).revision);
    await restart();
    assert.deepEqual(await call("job.begin", begin, "intake"), first);
    await assert.rejects(call("job.begin", { ...begin, task: { title: "Changed" } }, "intake"), /idempotency/);
    const started = await call("task.launch", launch(first.task), "launch");
    assert.equal(started.task.phase, "EXECUTING");
    assert.deepEqual(await call("task.launch", launch(first.task), "launch"), started);
    const params = finish(started);
    await assert.rejects(call("task.finish", { ...params, evidence: [] }), /evidence/);
    await assert.rejects(call("task.finish", { ...params, expect_job_revision: 1 }), /revision/);
    const done = await call("task.finish", params, "done");
    assert.equal(done.task.status, "DONE");
    assert.deepEqual(done.task.delivery.evidence, params.evidence);
    assert.equal(done.job.status, "PENDING_REVIEW");
    assert.deepEqual(await call("task.finish", params, "done"), done);
    await stage("Open PR");
    const supplement = await call("job.supplement", { job_id: done.job.id, expect_job_revision: done.job.revision,
        prompt: "Open PR", tasks: [{ key: "pr", title: "Open PR" }], claim: "pr" });
    assert.deepEqual(supplement.task.dependencies, [first.task.id]);
    assert.equal((await rpc("job.show", { id: done.job.id })).prompt, "Build");
    assert.equal(supplement.job.id, done.job.id);
    const result = await call("task.finish", finish(await call("task.launch", launch(supplement.task))));
    assert.equal(result.job.status, "PENDING_REVIEW");
    assert.deepEqual(requests.slice(-3), ["job.supplement", "task.launch", "task.finish"]);
});

test("workflow_rolls_back_graph_cycles_blocked_claims_and_competing_leases", integration, async t => {
    const { call, stage, rpc, project } = await fixture(t);
    await stage("Build");
    const tasks = [{ key: "b", title: "Check", depends_on: ["a"] }, { key: "a", title: "Build" }];
    const graph = { job: begin.job, tasks, claim: "a" };
    await assert.rejects(call("job.begin", { ...graph, tasks: [tasks[0], { ...tasks[1], depends_on: ["b"] }] }), /cycle/);
    await assert.rejects(call("job.begin", { ...graph, claim: "b" }), /dependenc/);
    const first = await call("job.begin", graph);
    await stage("More");
    await assert.rejects(call("job.begin", { ...begin, job: { ...begin.job, prompt: "More" } }), /leased/);
    assert.equal((await rpc("job.list", { project })).length, 1);
    const resumed = await call("job.resume", { job_id: first.job.id, expect_job_revision: first.job.revision, task_id: first.task.id });
    assert.equal(resumed.task.id, first.ids.a);
    const done = await call("task.finish", finish(await call("task.launch", launch(resumed.task))));
    assert.equal(done.job.status, "ACTIVE");
    assert.deepEqual(done.ready, [first.ids.b]);
    const status = await call("job.status", { job_id: done.job.id });
    assert.deepEqual(status.ready, done.ready);
    assert.equal(status.tasks.length, 2);
});

test("workflow_requires_selection_for_multiple_pending_turns", integration, async t => {
    const { call, stage } = await fixture(t);
    await stage("First");
    await stage("Build");
    const decision = await call("job.begin", begin);
    assert.equal(decision.status, "needs_decision");
    await assert.rejects(call("job.begin", { ...begin, job: { ...begin.job,
        conversation_turns: ["Build"], conversation_revision: 0 } }), /discussion candidates changed/);
});

test("manual_finish_keeps_the_lease_and_review_guards_on_invalid_assessments", integration, async t => {
    const { call, stage, rpc } = await fixture(t);
    await stage("Build");
    const first = await call("job.begin", begin);
    const started = await call("task.launch", launch(first.task));
    const params = finish(started);
    const submit = (outcome, review_policy = "required", overrides = {}) =>
        call("task.finish", { ...params, ...overrides, assessment: { outcome, review_policy } });
    await assert.rejects(submit("ready", null), /assessment\.review_policy.*required.*none/);
    for (const outcome of ["uncertain", "failed", "done", "unverified"])
        await assert.rejects(submit(outcome), /assessment\.outcome.*ready/);
    await assert.rejects(submit("verified", "none"), /cannot be downgraded/);
    await assert.rejects(submit("verified", "required", { evidence: [] }), /evidence/);
    await assert.rejects(submit("verified", "required", { expect_task_revision: 1 }), /revision/);
    const current = await rpc("task.show", { id: params.task_id });
    assert.equal(current.phase, "EXECUTING");
    assert.equal(current.revision, params.expect_task_revision);
    assert.equal((await submit("ready")).job.status, "PENDING_REVIEW");
});

test("workflow_asks_once_preserving_a_valid_policy_on_uncertain_outcome", integration, async t => {
    const queries = [];
    const server = createServer(async (request, response) => {
        let data = "";
        for await (const chunk of request) data += chunk;
        queries.push(JSON.parse(data));
        response.end(JSON.stringify({ answers: {
            outcome: { type: "choice", choice: "ready", confidence: 0.2, probabilities: { ready: 0.6, uncertain: 0.4 } },
            completion: { type: "choice", choice: "required", confidence: 1, probabilities: { required: 1, none: 0, uncertain: 0 } },
        } }));
    });
    await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
    t.after(() => server.close());
    const { call, stage, rpc } = await fixture(t, { TASKIX_DECISION_ENABLED: "true",
        TASKIX_DECISION_API_KEY: "test-key", TASKIX_DECISION_PROVIDER: "typesafe",
        TASKIX_DECISION_PROTOCOL: "typesafe", no_proxy: "127.0.0.1",
        TASKIX_DECISION_URL: "http://127.0.0.1:" + server.address().port });
    await stage("Build");
    const first = await call("job.begin", begin);
    const started = await call("task.launch", launch(first.task));
    const params = finish(started);
    const answer = await call("task.finish", params);
    assert.equal(queries.length, 1);
    assert.deepEqual(Object.keys(queries[0].questions).sort(), ["completion", "outcome"]);
    assert.equal(answer.status, "needs_decision");
    assert.equal(answer.assessment.review_policy, "required");
    assert.equal(answer.assessment.outcome, null);
    assert.match(answer.instruction, /assessment\.outcome.*ready/);
    assert.equal((await rpc("task.show", { id: first.task.id })).phase, "EXECUTING");
    const done = await call("task.finish", { ...params, assessment: { ...answer.assessment, outcome: "ready" } });
    assert.equal(done.job.status, "PENDING_REVIEW");
    assert.equal(queries.length, 1);
});

test("session_prepare_and_touch_share_the_resolved_project_and_refresh_cancellations", integration, async t => {
    const { rpc, project, ctx } = await fixture(t, {}, true);
    const prepared = await rpc("session.prepare", {});
    const touch = await rpc("session.touch", {}, ctx.cwd);
    assert.equal(prepared.context.project_id, project);
    assert.equal(touch.project_id, project);
    assert.equal(touch.generation, prepared.generation);
    assert.ok(touch.generation);
    assert.deepEqual(touch.issue_cancellations, []);
    assert.equal(touch.context, undefined);
});

async function legacySupplement(call, jobId, prompt) {
    const batch = (...calls) => call("batch", { calls: calls.map(([method, params]) => ({ method, params })) });
    await call("project.check", {});
    const [{ result: job }] = await batch(["job.show", { id: jobId }], ["task.list", { job: jobId }]);
    const selection = await call("conversation.classify", { title: job.title, job_id: jobId, prompt });
    assert.equal(selection.status, "selected");
    const [, , { result: task }] = await batch(["job.followup", { id: jobId, prompt, ...selection.params }],
        ["task.add", { job: jobId, title: "Open PR" }], ["task.show", { id: { $id: 1 } }],
        ["task.list", { job: jobId, ready: true }]);
    const id = task.id;
    await call("task.claim", { id, expect_revision: task.revision });
    const [, { result: planned }] = await batch(["plan.create", { task: id, body: "Run tests." }], ["task.show", { id }]);
    const started = await call("task.start", { id, expect_revision: planned.revision });
    for (const kind of ["outcome", "completion"]) {
        const answer = await call("lifecycle.classify", { kind, job_id: jobId, task_id: id, prompt });
        assert.equal(answer.reason, "disabled");
    }
    const [, { result: closed }] = await batch(["task.done", { id, expect_revision: started.revision }], ["job.show", { id: jobId }]);
    return closed;
}

// Exercise the same service, transport, projections and fixture history. Time
// plugin calls only. No network, model, hook staging, GitHub or agent delay.
test("compare_pr_supplement_call_budgets_and_latency", { skip: !binary || !process.env.AGENTIX_BENCH_WORKFLOW }, async t => {
    const { call, stage, calls, requests } = await fixture(t, {}, true);
    const samples = { legacy: [], workflow: [] };
    for (let round = 0; round <= 20; round++) {
        for (const mode of round % 2 ? ["legacy", "workflow"] : ["workflow", "legacy"]) {
            const request = mode + round;
            await stage(request);
            const first = await call("job.begin", { ...begin, job: { ...begin.job, prompt: request } });
            const { job } = await call("task.finish", finish(await call("task.launch", launch(first.task))));
            const prompt = "Open PR " + request;
            await stage(prompt);
            calls.length = requests.length = 0;
            const start = performance.now();
            let closed;
            if (mode === "legacy") closed = await legacySupplement(call, job.id, prompt);
            else {
                const intake = await call("job.supplement", { job_id: job.id, expect_job_revision: job.revision,
                    prompt, tasks: [{ key: "pr", title: "Open PR" }], claim: "pr" });
                closed = (await call("task.finish", finish(await call("task.launch", launch(intake.task))))).job;
            }
            const elapsed = performance.now() - start;
            assert.equal(closed.status, "PENDING_REVIEW");
            assert.equal(closed.id, job.id);
            assert.equal(calls.length, mode === "legacy" ? 10 : 3);
            if (!round) t.diagnostic(mode + ": " + calls.length + " tools, " + requests.length + " RPCs: " + requests.join(", "));
            else samples[mode].push(elapsed);
        }
    }
    for (const [mode, times] of Object.entries(samples)) {
        times.sort((a, b) => a - b);
        t.diagnostic(mode + " n=20 median " + ((times[9] + times[10]) / 2).toFixed(2) + " ms p95 " + times[18].toFixed(2) + " ms");
    }
});

test("issue_guards_and_supplement_preserve_the_original_association", integration, async t => {
    const { project, stage, call, rpc } = await fixture(t);
    const created = await rpc("issue.create", { project, title: "Feature", requirement: "Build", acceptance: "Tests" });
    const { issue } = await call("issue.inspect", { id: created.id });
    assert.equal(issue.requirement, "Build");
    await stage("Build");
    const job = { ...begin.job, issue: issue.id, issue_content_hash: issue.content_hash, issue_revision: issue.revision };
    await assert.rejects(call("job.begin", { ...begin, job: { ...job, issue_revision: 0 } }), /revision/);
    const first = await call("job.begin", { ...begin, job });
    const done = await call("task.finish", finish(await call("task.launch", launch(first.task))));
    assert.equal(done.job.issue_id, issue.id);
    await stage("Open PR");
    const supplement = await call("job.supplement", { job_id: done.job.id, expect_job_revision: done.job.revision,
        prompt: "Open PR", tasks: [{ key: "pr", title: "Open PR" }], claim: "pr" });
    assert.equal(supplement.job.issue_id, issue.id);
});

test("launch_rejects_human_edits_and_reuses_the_reviewed_version_only", integration, async t => {
    const { stage, call, rpc } = await fixture(t);
    await stage("Build");
    const { task } = await call("job.begin", begin);
    await call("plan.create", { task: task.id, body: "Initial plan" });
    const first = await rpc("plan.show", { task: task.id });
    const current = await rpc("task.show", { id: task.id });
    const params = launch(current);
    const { appendFile } = await import("node:fs/promises");
    await appendFile(first.absolute_path, "\nHuman edit\n");
    for (const mode of ["reuse", "revise"]) {
        await assert.rejects(call("task.launch", { ...params, plan: { mode, ...(mode === "revise" ? { body: "Change" } : {}),
            version: first.version, hash: first.hash } }), /hash changed/);
    }
    assert.equal((await rpc("task.show", { id: task.id })).phase, "PLANNING");
    const reviewed = await rpc("plan.show", { task: task.id });
    const result = await call("task.launch", { ...params, plan: { mode: "reuse", version: reviewed.version, hash: reviewed.hash } });
    assert.equal(result.task.phase, "EXECUTING");
});

test("intake_classifies_multiple_turns_without_a_second_tool_call", integration, async t => {
    const queries = [];
    const server = createServer(async (request, response) => {
        let data = "";
        for await (const chunk of request) data += chunk;
        const body = JSON.parse(data);
        queries.push(body);
        response.end(JSON.stringify({ answers: Object.fromEntries(Object.keys(body.questions).map(name =>
            [name, { type: "choice", choice: "related", confidence: 1, probabilities: { related: 1, unrelated: 0, uncertain: 0 } }])) }));
    });
    await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
    t.after(() => server.close());
    const { stage, call, rpc, requests } = await fixture(t, { TASKIX_DECISION_ENABLED: "true",
        TASKIX_DECISION_API_KEY: "test-key", TASKIX_DECISION_PROVIDER: "typesafe", TASKIX_DECISION_PROTOCOL: "typesafe",
        no_proxy: "127.0.0.1", TASKIX_DECISION_URL: "http://127.0.0.1:" + server.address().port });
    await stage("Discuss");
    await stage("Build");
    const result = await call("job.begin", begin);
    assert.equal(result.status, "applied");
    assert.deepEqual(requests, ["job.begin"]);
    assert.equal(queries.length, 1);
    assert.equal((await rpc("job.show", { id: result.job.id })).prompt, "Discuss");
});

test("resume_returns_the_current_plan_and_pause_records_the_reason", integration, async t => {
    const { stage, call, rpc } = await fixture(t);
    await stage("Build");
    const { task, job } = await call("job.begin", begin);
    await call("plan.create", { task: task.id, body: "Review first" });
    const current = await rpc("job.show", { id: job.id });
    await assert.rejects(call("job.resume", { job_id: job.id, task_id: task.id,
        expect_task_revision: task.revision, expect_job_revision: current.revision }), /revision/);
    const resume = await call("job.resume", { job_id: job.id, task_id: task.id, expect_job_revision: current.revision });
    assert.equal(resume.plan.body.trim(), "Review first");
    const result = await call("task.pause", { task_id: task.id, expect_task_revision: resume.task.revision,
        action: "wait", reason: "Awaiting clarification" });
    assert.equal(result.task.status, "WAITING_USER");
    assert.equal(result.task.reason, "Awaiting clarification");
    assert.equal(result.task.lease, null);
});

test("finish_saves_verified_delivery_and_rejects_invalid_results_before_completion", integration, async t => {
    const { call, stage, rpc, restart } = await fixture(t);
    await stage("Build");
    const { task } = await call("job.begin", begin);
    const params = finish(await call("task.launch", launch(task)));
    const result = { summary: "Added validation", commits: ["abcdef1"], artifacts: ["src/validation.rs"] };
    for (const invalid of [{ summary: " " }, { ...result, commits: ["not a commit"] },
        { ...result, artifacts: [""] }, { ...result, executor: "someone-else" }]) {
        await assert.rejects(call("task.finish", { ...params, result: invalid }), /invalid|unknown field/);
    }
    assert.equal((await rpc("task.show", { id: task.id })).delivery, undefined);
    const done = await call("task.finish", { ...params, result }, "finish-build");
    assert.deepEqual(done.task.delivery, { ...result, evidence: params.evidence });
    await restart();
    assert.deepEqual((await rpc("task.show", { id: task.id })).delivery, done.task.delivery);
    assert.deepEqual(await call("task.finish", { ...params, result }, "finish-build"), done);
    await assert.rejects(call("task.finish", { ...params, result: { summary: "different" } }, "finish-build"), /idempotency/);
});

test("workers_accept_existing_tasks_from_separate_sessions_and_refresh_stale_sibling_revisions", integration, async t => {
    const { call, stage, cwd, rpc, project } = await fixture(t, {}, true);
    await stage("Build");
    const { job, ids } = await call("job.begin", { job: begin.job, tasks: [
        { key: "a", title: "Build API" }, { key: "b", title: "Build client" },
        { key: "c", title: "Check integration", depends_on: ["a", "b"] },
    ] });
    const original = await rpc("job.show", { id: job.id });
    const worker = session => {
        const path = join(cwd, ".git", "wtm", session);
        execFileSync("git", ["worktree", "add", "--detach", path], { cwd, stdio: "pipe" });
        return (method, params, key) =>
            call(method, params, key, { cwd: path, sessionManager: { getSessionId: () => session } });
    };
    const a = worker("worker-a"), b = worker("worker-b");
    const status = () => call("job.status", { job_id: job.id });
    const assignment = (state, id) => ({ job_id: job.id, task_id: id, expect_job_revision: state.job.revision,
        expect_task_revision: state.tasks.find(task => task.id === id).revision });
    const before = await status();
    await assert.rejects(a("task.accept", assignment(before, ids.c)), /dependenc/);
    const claim = assignment(before, ids.a);
    const first = await a("task.accept", claim, "accept-a");
    assert.equal(first.task.last_session, "worker-a");
    assert.equal(first.task.delegated_by, `job:${job.id}`);
    assert.equal((await call("task.show", { id: ids.a })).lease.token, undefined);
    assert.equal((await b("task.show", { id: ids.a })).lease.token, undefined);
    assert.equal((await call("context", { task: ids.a })).lease.token, undefined);
    assert.equal((await b("context", { task: ids.a })).lease.token, undefined);
    assert.equal(first.task.phase, "PLANNING");
    assert.deepEqual(await a("task.accept", claim, "accept-a"), first);
    await assert.rejects(b("task.accept", assignment(before, ids.b)), /revision/);
    const second = await b("task.accept", assignment(await status(), ids.b));
    assert.equal(second.task.last_session, "worker-b");
    await assert.rejects(b("task.launch", launch(first.task)), /lease/);
    const startA = await a("task.launch", launch(first.task));
    const startB = await b("task.launch", launch(second.task));
    await assert.rejects(a("task.finish", finish(startA)), /revision/);
    const doneA = await a("task.finish", { ...finish(startA), expect_job_revision: startB.job.revision,
        result: { summary: "API ready" } });
    assert.deepEqual(doneA.ready, []);
    const doneB = await b("task.finish", { ...finish(startB), expect_job_revision: doneA.job.revision });
    assert.deepEqual(doneB.ready, [ids.c]);
    const last = await a("task.accept", assignment(doneB, ids.c));
    const done = await a("task.finish", finish(await a("task.launch", launch(last.task))));
    assert.equal(done.job.status, "PENDING_REVIEW");
    assert.equal((await rpc("job.list", { project })).length, 1);
    assert.equal((await rpc("task.show", { id: ids.a })).delivery.summary, "API ready");
    const completed = await rpc("job.show", { id: job.id });
    assert.equal(completed.session_id, "bench");
    assert.deepEqual(completed.conversation, original.conversation);
    await rpc("sync", { pending: true });
    const { documents } = await rpc("context", { job: job.id });
    const note = await readFile(join(documents.root, documents.directory, completed.document_path), "utf8");
    assert.match(note, /## Delivery[\s\S]*API ready/);
    assert.match(note, /worker-a/);
    assert.match(note, /worker-b/);
    assert.match(note, /Suite passed/);
    const plan = await rpc("plan.show", { task: ids.a });
    assert.equal(plan.body.trim(), "Run tests.");
    assert.match(await readFile(plan.absolute_path, "utf8"), /## Delivery[\s\S]*API ready/);
});

test("shell_worker_delivers_with_its_own_session_without_printing_lease_tokens", integration, async t => {
    const { stage, call, cwd, env } = await fixture(t);
    await stage("Build");
    const { job, ids } = await call("job.begin", { job: begin.job, tasks: [{ key: "build", title: "Build" }] });
    const helper = fileURLToPath(new URL("../hooks/assignment.mjs", import.meta.url));
    const worker = (method, params) => {
        const response = execFileSync(process.execPath, [helper, "--session", "worker-claude"], {
            input: JSON.stringify({ method, params }), encoding: "utf8", cwd, env,
        });
        assert.doesNotMatch(response, /"token":|lease_[0-9a-f]{32}/);
        return JSON.parse(response).result;
    };
    const status = worker("job.status", { job_id: job.id });
    const accepted = worker("task.accept", { job_id: job.id, task_id: ids.build,
        expect_job_revision: status.job.revision, expect_task_revision: status.tasks[0].revision });
    const executing = worker("task.launch", launch(accepted.task));
    const done = worker("task.finish", { ...finish(executing), result: { summary: "Built" } });
    assert.equal(done.job.status, "PENDING_REVIEW");
    assert.equal(done.task.last_executor, "agent:claude:worker-claude");
    assert.equal((await call("task.show", { id: ids.build })).delivery.summary, "Built");
});
