import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { runAssignment } from "../hooks/assignment.mjs";

const session = "claude-worker";
const executor = "agent:claude:claude-worker";
const token = "private-worker-lease";
const taskId = "task_example";
const jobId = "job_example";
const lease = { token, session_ref: session, executor_ref: executor };
const task = { id: taskId, revision: 3, lease };

function recordingRunner(reply) {
    const calls = [];
    const rpc = async (method, params, options) => {
        calls.push({ method, params, options });
        return reply(method);
    };
    return { rpc, calls };
}

test("status_and_accept_use_only_the_current_claude_identity_and_hide_the_lease_token", async () => {
    const { rpc, calls } = recordingRunner(method => ({
        result: method === "task.accept" ? { task } : { job: { id: jobId } },
    }));
    const status = await runAssignment({ method: "job.status", params: { job_id: jobId } }, session, rpc);
    assert.equal(status.result.job.id, jobId);
    const params = { job_id: jobId, task_id: taskId, expect_job_revision: 5, expect_task_revision: 1 };
    const accepted = await runAssignment({
        method: "task.accept",
        params: { ...params, idempotency_key: "accept-retry" },
    }, session, rpc);
    assert.deepEqual(calls, [
        { method: "job.status", params: { job_id: jobId }, options: { cwd: process.cwd(), session, executor } },
        { method: "task.accept", params, options: { cwd: process.cwd(), session, executor, idempotencyKey: "accept-retry" } },
    ]);
    assert.equal(accepted.result.task.lease.session_ref, session);
    assert.equal(Object.hasOwn(accepted.result.task.lease, "token"), false);
    assert.equal(JSON.stringify(accepted).includes(token), false);
    assert.equal(task.lease.token, token);
});

test("launch_finish_and_pause_lookup_the_exact_task_and_use_the_current_owned_lease", async () => {
    const { rpc, calls } = recordingRunner(method => ({
        result: method === "task.show" ? task : { task, status: "applied" },
    }));
    const params = { task_id: taskId, expect_task_revision: 3 };
    for (const method of ["task.launch", "task.finish", "task.pause"]) {
        const reply = await runAssignment({ method, params }, session, rpc);
        assert.equal(JSON.stringify(reply).includes(token), false);
    }
    const keys = new Set();
    for (const [index, method] of ["task.launch", "task.finish", "task.pause"].entries()) {
        const [lookup, write] = calls.slice(index * 2, index * 2 + 2);
        assert.deepEqual(lookup, {
            method: "task.show",
            params: { id: taskId },
            options: { cwd: process.cwd(), session, executor },
        });
        assert.equal(write.method, method);
        assert.deepEqual(write.params, params);
        assert.equal(write.options.token, token);
        assert.ok(write.options.idempotencyKey);
        keys.add(write.options.idempotencyKey);
    }
    assert.equal(keys.size, 3);
});

test("a_plan_pending_reply_preserves_its_key_and_error_output_redacts_the_token", async () => {
    const { rpc } = recordingRunner(method => {
        if (method === "task.show") return { result: task };
        if (method === "task.launch") return { result: { status: "plan_pending", task } };
        throw new Error(`rejected ${token}`);
    });
    const params = { task_id: taskId, expect_task_revision: 3, idempotency_key: "launch-retry" };
    const reply = await runAssignment({ method: "task.launch", params }, session, rpc);
    assert.equal(reply.result.idempotency_key, "launch-retry");
    await assert.rejects(runAssignment({ method: "task.finish", params }, session, rpc), error =>
        error.message.includes("rejected") && !error.message.includes(token) && !error.cause);
});

test("an_unowned_missing_or_mismatched_lease_prevents_a_write", async () => {
    for (const candidate of [
        { ...task, id: "task_other" },
        { ...task, lease: { ...lease, session_ref: "foreign" } },
        { ...task, lease: { ...lease, executor_ref: "agent:other" } },
        { ...task, lease: null },
        { ...task, lease: { ...lease, token: "" } },
    ]) {
        const { rpc, calls } = recordingRunner(() => ({ result: candidate }));
        await assert.rejects(runAssignment({ method: "task.launch", params: { task_id: taskId } }, session, rpc), /owned.*lease/i);
        assert.deepEqual(calls.map(call => call.method), ["task.show"]);
    }
});

test("a_released_lease_reports_the_observed_state_without_repeating_a_terminal_write", async () => {
    for (const [method, status] of [["task.finish", "DONE"], ["task.pause", "BLOCKED"]]) {
        const { rpc, calls } = recordingRunner(() => ({ result: {
            ...task, status, job_id: jobId, last_session: session, last_executor: executor, lease: null,
        } }));
        await assert.rejects(runAssignment({ method, params: {
            task_id: taskId, idempotency_key: "uncertain",
        } }, session, rpc), error => error.message.includes(status) && error.message.includes("job.status"));
        assert.deepEqual(calls.map(call => call.method), ["task.show"]);
    }
});

test("unsupported_methods_and_caller_identity_fields_are_rejected_before_rpc", async () => {
    const { rpc, calls } = recordingRunner(() => assert.fail("must not dispatch"));
    const params = { task_id: taskId };
    for (const request of [
        { method: "job.begin", params: {} },
        { method: "task.show", params },
        { method: "task.accept", params: { ...params, executor: "agent:other" } },
        { method: "task.launch", params: { ...params, lease_token: "fake" } },
        { method: "task.finish", params, session_id: "foreign" },
        { method: "task.finish", params: { ...params, idempotency_key: 42 } },
        { method: "task.pause", params: [] },
    ]) {
        await assert.rejects(runAssignment(request, session, rpc));
    }
    assert.deepEqual(calls, []);
});

test("the_packaged_entrypoint_accepts_flag_or_positional_session_and_keeps_errors_safe", () => {
    const entrypoint = fileURLToPath(new URL("../hooks/assignment.mjs", import.meta.url));
    const input = JSON.stringify({ method: "task.claim", params: {} });
    for (const args of [["--session", session], [session]]) {
        const result = spawnSync(process.execPath, [entrypoint, ...args], { input, encoding: "utf8" });
        assert.equal(result.status, 1);
        assert.equal(result.stdout, "");
        assert.match(result.stderr, /unsupported assignment method/i);
        assert.doesNotMatch(result.stderr, /Error:|at file:/);
    }
    const result = spawnSync(process.execPath, [entrypoint], { input, encoding: "utf8" });
    assert.equal(result.status, 1);
    assert.match(result.stderr, /session/i);
});
