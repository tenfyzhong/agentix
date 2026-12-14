import assert from "node:assert/strict";
import { test } from "node:test";
import { registerExtension } from "../runtime.mjs";

function batchTool(rpc, getSessionId = () => "session") {
    let tool;
    registerExtension({ on() {}, registerTool(value) { tool = value; } }, "pi",
        undefined, undefined, undefined, {}, rpc);
    const ctx = { cwd: "/work", sessionManager: { getSessionId } };
    return async (calls, signal) => (await tool.execute("call", { method: "batch", params: { calls } },
        signal, undefined, ctx)).details;
}

test("batch_uses_the_original_host_identity_for_every_step", async () => {
    let session = "original";
    const run = batchTool(async (_method, _params, options) => {
        session = "other";
        return { ok: true, result: options.executor };
    }, () => session);
    const calls = [{ method: "context", params: {} }, { method: "task.list", params: {} }];
    const response = await run(calls);
    assert.deepEqual(response.result.map(item => item.result), ["agent:pi:original", "agent:pi:original"]);
});

test("batch_stops_on_an_unsuccessful_service_envelope", async () => {
    let count = 0;
    const run = batchTool(async () => {
        count++;
        return { ok: false, error: { message: "Rejected", code: -32000 } };
    });
    const response = await run([{ method: "job.create", params: {} }, { method: "task.list", params: {} }]);
    assert.equal(count, 1);
    assert.deepEqual(response.result, []);
    assert.deepEqual(response.error, { index: 0, method: "job.create", message: "Rejected", code: -32000 });
});

test("batch_resolves_dependencies_and_isolates_write_keys_and_leases_on_retry", async () => {
    const writes = [];
    const run = batchTool(async (method, params, options) => {
        if (method === "task.show")
            return { result: { lease: { session_ref: "session", token: "owned" } } };
        writes.push({ method, params, options });
        return { ok: true, result: { id: params.title ?? "plan" } };
    });
    const calls = [
        { method: "task.add", params: { job: "job", title: "first" } },
        { method: "task.add", params: { job: "job", title: "next", dependencies: [{ $id: 0 }] } },
        { method: "plan.create", params: { task: "owned_task", body: "Keep $id literal", idempotency_key: "manual" } },
        { method: "task.list", params: { ready: true } },
    ];
    const first = await run(calls);
    assert.equal(first.result.length, 4);
    assert.equal(first.ok, true);
    assert.deepEqual(await run(calls), first);
    assert.deepEqual(writes.slice(4), writes.slice(0, 4));
    assert.deepEqual(writes[1].params.dependencies, ["first"]);
    assert.deepEqual(calls[1].params.dependencies, [{ $id: 0 }]);
    assert.ok(writes[0].options.idempotencyKey);
    assert.notEqual(writes[0].options.idempotencyKey, writes[1].options.idempotencyKey);
    assert.equal(writes[2].params.idempotency_key, "manual");
    assert.equal(writes[2].options.idempotencyKey, undefined);
    assert.equal(writes[2].options.token, "owned");
    assert.equal(writes[3].options.token, undefined);
    assert.equal(writes[3].options.idempotencyKey, undefined);
});

test("batch_validates_all_envelopes_and_id_references_before_dispatch", async () => {
    let count = 0;
    const run = batchTool(async () => { count++; });
    const create = { method: "job.create", params: { title: "Example" } };
    for (const calls of [[], Array(33).fill(create), ...[
        { method: "batch", params: { calls: [create] } },
        { method: "conversation.classify", params: {} },
        { method: "lifecycle.classify", params: {} },
        { method: "task.add", params: { session: "other" } },
        { method: "task.start", params: { lease_token: "other" } },
        { method: "task.add", params: { job: { $id: 1 } } },
        { method: "task.add", params: { dependencies: [{ $id: -1 }] } },
        { method: "task.list", params: [], args: [] },
        { ...create, cwd: "/elsewhere" },
        { args: ["context"] },
        null,
    ].map(invalid => [create, invalid])]) {
        await assert.rejects(run(calls), /batch|managed by the host|named JSON params/i);
    }
    assert.equal(count, 0);
});

test("batch_stops_on_missing_result_ids_and_cancellation", async () => {
    for (const cancel of [false, true]) {
        const controller = new AbortController();
        let count = 0;
        const run = batchTool(async () => {
            count++;
            if (cancel) controller.abort();
            return { ok: true, result: cancel ? { id: "job" } : [] };
        });
        const response = await run([
            { method: "job.list", params: {} },
            { method: "task.list", params: { job: { $id: 0 } } },
        ], controller.signal);
        assert.equal(count, 1);
        assert.equal(response.ok, false);
        assert.equal(response.error.index, 1);
        assert.match(response.error.message, cancel ? /abort/i : /id/i);
    }
});
