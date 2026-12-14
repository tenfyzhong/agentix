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

test("batch_limits_concurrent_reads_and_preserves_ids_result_order_and_write_barriers", async () => {
    const active = new Set(), started = [], finished = [];
    let peak = 0;
    const run = batchTool(async (method, { id }) => {
        started.push(id);
        if (method === "job.update") {
            assert.equal(active.size, 0);
            assert.equal(finished.length, 6);
        }
        active.add(id);
        peak = Math.max(peak, active.size);
        await new Promise(resolve => setImmediate(resolve));
        if (id === "a") await new Promise(resolve => setImmediate(resolve));
        active.delete(id);
        finished.push(id);
        return { ok: true, result: { id } };
    });
    const show = id => ({ method: "task.show", params: { id } });
    const response = await run([
        ...["a", "b", "c", "d", "e"].map(show), show({ $id: 0 }),
        { method: "job.update", params: { id: "job", title: "Updated" } },
        { method: "job.show", params: { id: { $id: 6 } } },
    ]);
    assert.equal(peak, 4);
    assert.equal(response.ok, true);
    assert.deepEqual(response.result.map(item => item.result.id), ["a", "b", "c", "d", "e", "a", "job", "job"]);
    assert.deepEqual(started.slice(-2), ["job", "job"]);
    assert.notEqual(finished[0], "a");
});

test("batch_reports_the_first_failure_in_input_order_and_never_runs_a_later_write", async () => {
    const started = [];
    const run = batchTool(async (_method, { id }) => {
        started.push(id);
        if (id === "first") {
            await new Promise(resolve => setImmediate(resolve));
            throw new Error("first failure");
        }
        if (id === "second") throw new Error("second failure");
        return { ok: true, result: { id } };
    });
    const response = await run([
        ...["ok", "first", "second", "fourth", "fifth"].map(id => ({ method: "task.show", params: { id } })),
        { method: "job.update", params: { id: "write" } },
    ]);
    assert.deepEqual(started, ["ok", "first", "second", "fourth"]);
    assert.equal(response.error.index, 1);
    assert.equal(response.error.message, "first failure");
    assert.equal(response.result.length, 1);
});

test("batch_groups_sibling_additions_and_preserves_the_committed_prefix_on_error", async () => {
    const requests = [];
    const run = batchTool(async (method, fields) => {
        requests.push({ method, fields });
        if (method === "job.create") return { ok: true, result: { id: "job" } };
        return { ok: true, result: { items: [{ ok: true, result: { id: "first" } }],
            error: { code: -32000, message: "Rejected" } } };
    });
    const job = { $id: 0 };
    const reply = await run([
        { method: "job.create", params: { title: "Example" } },
        { method: "task.add", params: { job, title: "A" } },
        { method: "task.add", params: { job, title: "B", idempotency_key: "explicit" } },
        { method: "task.list", params: { job } },
    ]);
    assert.deepEqual(requests.map(r => r.method), ["job.create", "task.add-many"]);
    assert.deepEqual(requests[1].fields.items.map(item => item.idempotency_key), ["pi:session:call:batch:1", "explicit"]);
    assert.equal(reply.result[1].result.id, "first");
    assert.deepEqual(reply.error, { index: 2, method: "task.add", message: "Rejected", code: -32000 });
});

test("batch_falls_back_only_when_group_dispatch_is_unsupported_and_never_on_timeout", async () => {
    for (const code of [-32601, "ETIMEDOUT"]) {
        const requests = [];
        const run = batchTool(async (method, fields, options) => {
            requests.push(method);
            if (method === "task.add-many") throw Object.assign(new Error("RPC error"), { code });
            return { ok: true, result: { id: fields.id ?? options.idempotencyKey } };
        });
        const reply = await run([
            ...["A", "B"].map(title => ({ method: "task.add", params: { job: "job", title } })),
            { method: "task.show", params: { id: { $id: 1 } } },
        ]);
        if (code === -32601) {
            assert.deepEqual(requests, ["task.add-many", "task.add", "task.add", "task.show"]);
            assert.equal(reply.result[2].result.id, "pi:session:call:batch:1");
        } else {
            assert.deepEqual(requests, ["task.add-many"]);
            assert.equal(reply.error.code, code);
        }
    }
});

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
