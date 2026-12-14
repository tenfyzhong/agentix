import assert from "node:assert/strict";
import { test } from "node:test";
import { registerExtension } from "../runtime.mjs";

const job = {
    title: "Job", prompt: "Original prompt", conversation_turns: ["turn"],
    conversation_revision: 3, conversation_target: "guard", review_policy: "required",
};
const task = { name: "Test", title: "Verify the plugin" };
const added = { id: "task", job_id: "job", status: "TODO", revision: 1, dependencies: [] };
const claimed = { ...added, status: "IN_PROGRESS", phase: "PLANNING", revision: 2 };

function fixture(overrides = {}) {
    const calls = [], replies = {
        "job.create": { id: "job" }, "task.add": added, "task.show": added,
        "task.list": [added], "task.claim": claimed, ...overrides,
    };
    let tool;
    const rpc = async (method, params, options) => {
        calls.push({ method, params, key: options.idempotencyKey });
        const reply = replies[method];
        if (reply instanceof Error) throw reply;
        if (!reply) throw new Error("Unexpected method " + method);
        return { ok: true, result: typeof reply === "function" ? await reply() : reply };
    };
    registerExtension({ on() {}, registerTool(value) { tool = value; } }, "pi",
        undefined, undefined, undefined, {}, rpc);
    const ctx = { cwd: "/work", sessionManager: { getSessionId: () => "session" } };
    const run = async (params = { job, task }, method = "job.begin") =>
        (await tool.execute("call", { method, params }, undefined, undefined, ctx)).details;
    return { run, calls, tool };
}

test("job_begin_preserves_guards_checks_readiness_concurrently_and_stops_at_planning", async () => {
    const { run, calls, tool } = fixture({
        "task.show": async () => {
            await new Promise(resolve => setImmediate(resolve));
            assert.equal(calls.at(-1).method, "task.list");
            return added;
        },
    });
    const reply = await run();
    assert.equal(reply.ok, true, JSON.stringify(reply.error));
    assert.deepEqual(reply.result, { job: { id: "job" }, task: claimed });
    assert.deepEqual(calls.map(({ method, params }) => [method, params]), [
        ["job.create", job], ["task.add", { ...task, job: "job" }],
        ["task.show", { id: "task" }], ["task.list", { job: "job", ready: true }],
        ["task.claim", { id: "task", expect_revision: 1 }],
    ]);
    const keys = () => calls.map(call => call.key).filter(Boolean);
    const first = keys();
    assert.equal(new Set(first).size, 3);
    await run();
    assert.deepEqual(keys(), [...first, ...first]);
    assert.match(tool.parameters.properties.method.description, /job\.begin/);
});

test("job_begin_rejects_unsafe_inputs_before_writes", async () => {
    const { run, calls } = fixture();
    for (const params of [
        { job, task: { title: " " } }, { job, task: { ...task, job: "another" } },
        { job, task: { ...task, dependencies: ["other"] } }, { job, task, plan: {} },
        { job: { ...job, session: "other" }, task }, { job: { ...job, conversation_turns: [] }, task },
        { job: { ...job, conversation_revision: undefined }, task },
    ]) await assert.rejects(run(params));
    await assert.rejects(run({ calls: [{ method: "job.begin", params: { job, task } }] }, "batch"));
    assert.deepEqual(calls, []);
});

test("job_begin_never_claims_changed_or_unready_tasks_and_reports_partial_writes", async () => {
    for (const overrides of [
        { "task.list": [] }, { "task.list": [{ ...added, id: "other" }] },
        { "task.show": { ...added, revision: 2 } }, { "task.show": { ...added, dependencies: ["other"] } },
        { "task.show": { ...added, status: "BLOCKED" } },
    ]) {
        const { run, calls } = fixture(overrides);
        const reply = await run();
        assert.equal(reply.ok, false);
        assert.equal(reply.error.method, "task.claim");
        assert.equal(reply.error.index, 4);
        assert.equal(reply.result[1].result.id, "task");
        assert.equal(calls.length, 4);
    }
    const conflict = await fixture({ "task.claim": new Error("revision conflict") }).run();
    assert.equal(conflict.error.message, "revision conflict");
    assert.equal(conflict.result.length, 4);
    const failed = await fixture({ "task.add": new Error("rejected") }).run();
    assert.equal(failed.error.index, 1);
    assert.equal(failed.result.length, 1);
});
