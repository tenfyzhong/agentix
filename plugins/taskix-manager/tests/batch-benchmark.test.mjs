import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { registerExtension } from "../runtime.mjs";
import { runRpc } from "../taskix-cli.mjs";
import { startTaskix } from "./support/task-service.mjs";

// Opt in with AGENTIX_BENCH_TASKIX=/absolute/path/to/taskix. Compare the same
// service and IPC transport without counting model or MCP round trips.
test("benchmark_batch_against_serial_rpc", { skip: !process.env.AGENTIX_BENCH_TASKIX }, async t => {
    const binary = process.env.AGENTIX_BENCH_TASKIX;
    const cwd = await mkdtemp(join(tmpdir(), "taskix-batch-"));
    const config = join(cwd, "config.toml"), vault = join(cwd, "vault");
    const env = { ...process.env, HOME: cwd, USERPROFILE: cwd, TASKIX_CONFIG: config,
        TASKIX_DECISION_ENABLED: "false", TASKIX_MEMORY_ENABLED: "false" };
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
    let tool, requests;
    registerExtension({ on() {}, registerTool(value) { tool = value; } }, "codex",
        undefined, undefined, undefined, {}, (method, fields, opts) => {
            requests.push(method);
            return runRpc(method, fields, { ...opts, config });
        });
    const samples = { serial: { add: [], show: [] }, batch: { add: [], show: [] } };
    async function measure(round, mode, operation, calls) {
        requests = [];
        const key = mode + round + operation;
        const start = performance.now();
        const results = [];
        if (mode === "serial") {
            for (const [i, { method, params }] of calls.entries()) {
                const idempotencyKey = operation === "add" ? key + i : undefined;
                results.push(await runRpc(method, params, { ...options, idempotencyKey }));
            }
        } else {
            const reply = await tool.execute(key, { method: "batch", params: { calls } }, undefined, undefined, ctx);
            assert.equal(reply.details.ok, true, reply.content[0].text);
            results.push(...reply.details.result);
            if (operation === "add") assert.deepEqual(requests, ["task.add-many"]);
        }
        if (round > 0) samples[mode][operation].push(performance.now() - start);
        assert.equal(results.length, calls.length);
        return results.map(r => r.result.id);
    }
    for (let round = 0; round <= 15; round++) {
        for (const mode of round % 2 ? ["serial", "batch"] : ["batch", "serial"]) {
            const job = (await runRpc("job.create", { project, title: mode + round }, options)).result.id;
            const adds = Array.from({ length: 4 }, (_, i) => ({ method: "task.add", params: { job, title: "Task " + i } }));
            const ids = await measure(round, mode, "add", adds);
            const reads = ids.map(id => ({ method: "task.show", params: { id } }));
            assert.deepEqual(await measure(round, mode, "show", reads), ids);
        }
    }
    for (const [mode, operations] of Object.entries(samples)) {
        for (const [operation, times] of Object.entries(operations)) {
            times.sort((a, b) => a - b);
            t.diagnostic(`${mode} 4 x task.${operation} median ${times[7].toFixed(2)} ms over ${times.length} runs`);
        }
    }
});
