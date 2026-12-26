import assert from "node:assert/strict";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { registerExtension, runHook } from "../runtime.mjs";
import { createAntigravityHooks } from "../antigravity/runtime.mjs";
import { routingReceipt } from "../routing-state.mjs";

const job = { id: "job_selected", revision: 12 };
const task = { id: "task_selected", job_id: job.id, revision: 7 };
const assignment = `Taskix Assignment\nJob: ${job.id}\nTask: ${task.id}\n\nCheck the artifact.`;
const params = { job_id: job.id, task_id: task.id, expect_job_revision: job.revision, expect_task_revision: task.revision };
const ctx = { cwd: "/work", turnId: "turn-real", sessionManager: { getSessionId: () => "worker" } };
const env = { TASKIX_DECISION_ENABLED: "false" };

function fixture(host, runner, rpc) {
    const handlers = new Map();
    let tool;
    const timers = { setInterval: () => 0, clearInterval() {} };
    registerExtension({ on: (event, handler) => handlers.set(event, handler), registerTool: value => { tool = value; } },
        host, runner, timers, undefined, { env, turnRegistry: new Map() }, rpc);
    return { handlers, tool };
}

test("native_task_accept_uses_host_identity_and_caches_only_the_worker_lease", async () => {
    const requests = [];
    const { tool } = fixture("codex", undefined, async (method, fields, opts) => {
        requests.push({ method, fields, opts });
        if (method === "task.launch") assert.equal(opts.token, "secret");
        return { ok: true, result: { job, task: { ...task, revision: 8, lease: { token: "secret", executor_ref: "agent:codex:worker", session_ref: "worker" } } } };
    });
    const accept = { method: "task.accept", params: { ...params, idempotency_key: "assignment-key" } };
    const accepted = await tool.execute("a", accept, undefined, undefined, ctx);
    assert.equal(accepted.details.result.task.lease.session_ref, "worker");
    assert.doesNotMatch(JSON.stringify(accepted), /secret/);
    assert.equal(requests[0].opts.turnId, undefined);
    assert.equal(requests[0].opts.token, undefined);
    assert.equal(requests[0].opts.executor, "agent:codex:worker");
    assert.equal(requests[0].opts.idempotencyKey, "assignment-key");
    assert.deepEqual(requests[0].fields, params);
    const launch = { method: "task.launch", params: { task_id: task.id, expect_task_revision: 8, plan: { mode: "create", body: "Check output." } } };
    await assert.rejects(tool.execute("b", launch, undefined, undefined, { ...ctx, sessionManager: { getSessionId: () => "other" } }), /Missing workflow lease/);
    await tool.execute("c", launch, undefined, undefined, ctx);
    assert.deepEqual(requests.map(request => request.method), ["task.accept", "task.launch"]);
});

test("native_task_accept_rejects_batch_and_preserves_server_conflicts", async () => {
    const requests = [];
    const { tool } = fixture("codex", undefined, async (method, fields) => {
        requests.push([method, fields]);
        throw Object.assign(new Error("conflict: another worker holds this assignment"), { code: -32000 });
    });
    await assert.rejects(tool.execute("a", { method: "batch", params: { calls: [
        { method: "job.show", params: { id: job.id } }, { method: "task.accept", params },
    ] } }, undefined, undefined, ctx), /Invalid batch call/);
    await assert.rejects(tool.execute("b", { method: "task.accept", params: { ...params, session: "foreign" } },
        undefined, undefined, ctx), /Parameter managed by the host/);
    await assert.rejects(tool.execute("c", { method: "task.accept", params }, undefined, undefined, ctx), /another worker/);
    await assert.rejects(tool.execute("d", { method: "task.launch", params: { task_id: task.id } },
        undefined, undefined, ctx), /Missing workflow lease/);
    assert.deepEqual(requests, [["task.accept", params]]);
});

test("assignment_hook_routes_read_only_and_keeps_heartbeat_without_staging_worker_prompt", async t => {
    const cacheDir = await mkdtemp(join(tmpdir(), "taskix-assignment-"));
    t.after(() => rm(cacheDir, { recursive: true, force: true }));
    const transcript = join(cacheDir, "transcript.jsonl");
    const rows = [
        { type: "event_msg", payload: { type: "task_started", turn_id: ctx.turnId } },
        { type: "response_item", payload: { type: "message", role: "user", content: [{ type: "input_text", text: assignment }] } },
        { type: "response_item", payload: { type: "message", role: "assistant", content: [{ type: "output_text", text: "Result." }] } },
    ];
    await writeFile(transcript, rows.map(row => JSON.stringify(row)).join("\n") + "\n");
    const calls = [];
    const runner = async args => {
        calls.push(args);
        if (args[0] === "project") return { result: { tracking: { enabled: true } } };
        if (args[0] === "hook") return { result: { issue_cancellations: [] } };
        assert.fail(`Unexpected ${args.join(" ")} for assignment`);
    };
    const event = { session_id: "worker", turn_id: ctx.turnId, cwd: ctx.cwd, transcript_path: transcript };
    const routing = { structuredTool: true, env, cacheDir };
    const prompt = await runHook({ ...event, hook_event_name: "UserPromptSubmit", prompt: assignment }, runner, routing);
    assert.match(prompt.hookSpecificOutput.additionalContext, /job\.status/);
    assert.match(prompt.hookSpecificOutput.additionalContext, /task\.accept/);
    assert.match(prompt.hookSpecificOutput.additionalContext, /task_selected/);
    assert.match(prompt.hookSpecificOutput.additionalContext, /trusted/i);
    assert.match(prompt.hookSpecificOutput.additionalContext, /retry once.*same Task/);
    assert.match(prompt.hookSpecificOutput.additionalContext, /result.*summary.*commits/);
    assert.match(prompt.hookSpecificOutput.additionalContext, /session_id "worker" and cwd "\/work"/);
    assert.doesNotMatch(prompt.hookSpecificOutput.additionalContext, /job\.begin|conversation\.classify|Check the artifact/);
    assert.deepEqual(await runHook({ ...event, hook_event_name: "PreToolUse" }, runner, routing), {});
    await runHook({ ...event, hook_event_name: "Stop" }, runner, routing);
    assert.ok(calls.some(args => args[0] === "hook" && args[1] === "heartbeat"));
    assert.ok(!calls.some(args => args[0] === "hook" && args[1] === "record"));
});

test("antigravity_routes_assignment_before_generic_pretool_context", async t => {
    const root = await mkdtemp(join(tmpdir(), "taskix-assignment-agy-"));
    t.after(() => rm(root, { recursive: true, force: true }));
    const transcriptPath = join(root, "transcript.jsonl");
    await writeFile(transcriptPath, JSON.stringify({
        step_index: 1, type: "USER_INPUT", source: "USER_EXPLICIT", content: assignment,
    }) + "\n");
    const calls = [];
    const runner = async args => {
        calls.push(args);
        if (args[0] === "project") return { result: { tracking: { enabled: true } } };
        if (args[0] === "hook") return { result: { issue_cancellations: [{ id: "issue_cancelled", job_id: job.id }] } };
        return { result: { project_id: "project", previous_job: { status: "PENDING_REVIEW", id: "job_other" } } };
    };
    const hooks = createAntigravityHooks({ key: "assignment", root, runner, routing: { env, cacheDir: root } });
    const result = await hooks.handle({
        conversationId: "agy-worker", workspacePaths: [ctx.cwd], transcriptPath, hookEventName: "PreInvocation",
    });
    const text = result.injectSteps.map(step => step.ephemeralMessage).join("\n");
    assert.match(text, /task\.accept/);
    assert.match(text, /Human Issue work has been cancelled/);
    assert.doesNotMatch(text, /Supply session_id/);
    assert.doesNotMatch(text, /job\.begin|job_other/);
    assert.ok(!calls.some(args => args[0] === "context" || args[0] === "routing" || args[1] === "record"));
});

test("shell_hook_supplies_the_native_session_to_the_assignment_helper", async t => {
    const cacheDir = await mkdtemp(join(tmpdir(), "taskix-assignment-shell-"));
    t.after(() => rm(cacheDir, { recursive: true, force: true }));
    const result = await runHook({
        hook_event_name: "UserPromptSubmit", session_id: "claude-worker", cwd: ctx.cwd, prompt: assignment,
    }, async args => {
        assert.deepEqual(args, ["project", "check"]);
        return { result: { tracking: { enabled: true } } };
    }, { cacheDir, env });
    const text = result.hookSpecificOutput.additionalContext;
    assert.match(text, /hooks[\\/]assignment\.mjs' --session 'claude-worker'/);
    assert.match(text, /job\.status/);
    assert.match(text, /task\.accept/);
});

test("general_route_receipt_does_not_suppress_context_when_decisions_are_disabled", async t => {
    const cacheDir = await mkdtemp(join(tmpdir(), "taskix-assignment-routing-"));
    t.after(() => rm(cacheDir, { recursive: true, force: true }));
    const event = { hook_event_name: "PreToolUse", session_id: "worker", turn_id: "ordinary", cwd: ctx.cwd };
    await routingReceipt(event, "write", cacheDir);
    const result = await runHook(event, async args => {
        if (args[0] === "project") return { result: { tracking: { enabled: true } } };
        if (args[0] === "hook") return { result: { issue_cancellations: [] } };
        if (args[0] === "context") return { result: { previous_job: { id: "job_other", status: "PENDING_REVIEW" } } };
        assert.fail(`Unexpected ${args.join(" ")}`);
    }, { cacheDir, env });
    assert.match(result.hookSpecificOutput?.additionalContext ?? "", /job_other/);
});

for (const host of ["pi", "omp", "opencode"]) test(`${host}_recognizes_standalone_assignment_without_routing_or_recording_it`, async () => {
    const calls = [];
    const runner = async args => {
        calls.push(args);
        if (args[0] === "project") return { result: { tracking: { enabled: true } } };
        if (args[0] === "context" || args[0] === "routing") return { result: { project_id: "project" } };
        if (args[0] === "hook") return { result: {} };
        assert.fail(`Unexpected ${args.join(" ")}`);
    };
    const { handlers } = fixture(host, runner);
    await handlers.get("session_start")({}, ctx);
    const assigned = await handlers.get("before_agent_start")({ prompt: assignment.replaceAll("\n", "\r\n"), turnId: "assignment" }, ctx);
    assert.match(assigned.message.content, /task\.accept/);
    assert.doesNotMatch(assigned.message.content, /job\.begin|conversation\.classify/);
    await handlers.get("agent_end")({ messages: [{ role: "assistant", content: "Artifact checked." }] }, ctx);
    assert.deepEqual(calls, [["project", "check"], ["hook", "session-start"]]);
    for (const prompt of [
        `Help me understand this example:\n${assignment}`,
        assignment.replace("\n\n", "\n"),
        assignment.replace("task_selected", "task_selected other text"),
    ]) {
        const normal = await handlers.get("before_agent_start")({ prompt, turnId: "normal" }, ctx);
        assert.doesNotMatch(normal.message.content, /Taskix assignment for/);
    }
    assert.ok(calls.some(args => args[0] === "hook" && args[1] === "record"));
});
