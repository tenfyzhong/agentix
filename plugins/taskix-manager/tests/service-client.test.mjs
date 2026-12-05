import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import { test } from "node:test";
import { runTaskix } from "../taskix-cli.mjs";
import * as decisionProvider from "../decision-provider.mjs";
import { startTaskix, taskService } from "./support/task-service.mjs";

test("the host uses resident settings without a local credential", { skip: process.platform === "win32" }, async t => {
    const { root, config } = await taskService(t, request => {
        assert.deepEqual(request, { op: "host_settings" });
        return { task_language: "zh-CN", memory_enabled: true, decision_metrics_enabled: true,
            decisions: { provider: "openai", protocol: "openai_decisions", model: "fixture", min_confidence: 0.8 } };
    });
    const env = await decisionProvider.hostEnvironment({ config, cwd: root });
    assert.equal(env.TASKIX_LANG, "zh-CN");
    assert.equal(env.TASKIX_MEMORY_ENABLED, "true");
    assert.equal(decisionProvider.metricsEnabled(env), true);
    assert.deepEqual(decisionProvider.decisionConfig(env), {
        provider: "openai", protocol: "openai_decisions", model: "fixture", threshold: 0.8,
    });
});

test("Taskix sends guarded commands and caller cwd directly to the service", { skip: process.platform === "win32" }, async t => {
    const requests = [];
    const { root, config } = await taskService(t, request => {
        requests.push(request);
        return { schema_version: 1, ok: true, result: { status: "DONE" } };
    });
    const result = await runTaskix(
        ["--config", config, "task", "done", "task_id", "--expect-revision", "5"],
        { cwd: root, session: "session_id", executor: "agent:codex", token: "lease", idempotencyKey: "operation" },
    );
    assert.equal(result.result.status, "DONE");
    assert.deepEqual(requests, [{
        op: "command", cwd: root,
        args: ["--json", "task", "done", "task_id", "--expect-revision", "5",
            "--session", "session_id", "--executor", "agent:codex", "--lease-token", "lease",
            "--idempotency-key", "operation"],
    }]);
});

test("the Node client reads and writes through the real Taskix service", {
    skip: !process.env.AGENTIX_TEST_TASKIX,
}, async t => {
    const binary = process.env.AGENTIX_TEST_TASKIX;
    const root = await mkdtemp(join(tmpdir(), "taskix-service-e2e-"));
    const config = join(root, "config.toml");
    const vault = join(root, "vault");
    const env = { ...process.env, TASKIX_CONFIG: config,
        TASKIX_MEMORY_ENABLED: "false", TASKIX_DECISION_ENABLED: "false" };
    let stop;
    t.after(async () => {
        if (stop) await stop();
        await rm(root, { recursive: true, force: true });
    });
    await mkdir(join(vault, ".obsidian"), { recursive: true });
    const execute = promisify(execFile);
    const cli = args => execute(binary, ["--config", config, "--json", ...args], { cwd: root, env });
    await cli(["init", "--root", vault, "--database", join(root, "tasks.db")]);
    stop = await startTaskix(binary, config, root, env);
    const run = async args => (await runTaskix(["--config", config, ...args], { cwd: root })).result;
    const project = await run(["project", "register", "--name", "IPC fixture"]);
    const issue = await run(["--project", project.id, "issue", "create", "--title", "Inspect IPC"]);
    assert.equal((await run(["issue", "show", issue.id])).issue.status, "TODO");
    const job = await run(["--project", project.id, "job", "create", "--title", "Delivery"]);
    const task = await run(["task", "add", "--job", job.id, "--title", "Verify"]);
    assert.equal((await run(["task", "show", task.id])).status, "TODO");
    const status = JSON.parse((await cli(["status"])).stdout).result;
    assert.equal(status.tasks.online, true);
    assert.equal(status.memory.enabled, false);
    const lookup = ["job", "show", job.id];
    assert.equal(JSON.parse((await cli(lookup)).stdout).result.id, job.id);
    if (process.env.TASKIX_BENCH_IPC === "1") {
        const operations = [
            ["Plugin IPC", () => run(lookup)],
            ["CLI IPC", () => cli(lookup)],
            ["CLI direct database", () => cli(["--offline", ...lookup])],
        ];
        for (const [label, operation] of operations) {
            const samples = [];
            for (let index = 0; index < 105; index++) {
                const started = performance.now();
                await operation();
                if (index >= 5) samples.push(performance.now() - started);
            }
            samples.sort((left, right) => left - right);
            t.diagnostic(`${label}: p95 ${samples[94].toFixed(2)} ms, p99 ${samples[98].toFixed(2)} ms`);
        }
    }
});
