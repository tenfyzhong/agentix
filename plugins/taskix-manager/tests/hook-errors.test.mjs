import test from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, writeFile, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";

import { taskService } from "./support/task-service.mjs";

const hook = fileURLToPath(new URL("../hooks/run.mjs", import.meta.url));

async function fixture(t) {
    const dir = await mkdtemp(join(tmpdir(), "taskix-hook-errors-"));
    t.after(() => rm(dir, { recursive: true, force: true }));
    return { dir, log: join(dir, "state", "taskix", "hooks.jsonl") };
}

async function run(f, input, extra = {}, command) {
    const child = spawn(command ?? process.execPath, command ? [] : [hook], {
        env: { ...process.env, TASKIX_CONFIG: join(f.dir, "offline.toml"),
            XDG_STATE_HOME: join(f.dir, "state"), TASKIX_DECISION_ENABLED: "false", ...extra },
        stdio: ["pipe", "pipe", "pipe"],
        shell: Boolean(command),
    });
    let stdout = "", stderr = "";
    child.stdout.on("data", data => stdout += data);
    child.stderr.on("data", data => stderr += data);
    child.stdin.end(typeof input === "string" ? input : JSON.stringify(input));
    const status = await new Promise((resolve, reject) => {
        child.once("error", reject);
        child.once("close", resolve);
    });
    return { status, stdout, stderr };
}

test("bundled_hooks_select_host_specific_decision_instructions", {
    skip: process.platform === "win32",
}, async t => {
    const f = await fixture(t);
    const { config } = await taskService(t, ({ op, args, method, id }) => {
        if (method === "session.touch") return { jsonrpc: "2.0", id, result: { schema_version: 1, ok: true,
            result: { tracking: { enabled: true }, issue_cancellations: [] } } };
        if (op === "host_settings") {
            return { decisions: { provider: "typesafe", protocol: "typesafe", model: "fixture", min_confidence: 0.65 } };
        }
        return { schema_version: 1, ok: true, result: args.includes("project") ? { tracking: { enabled: true } } : {} };
    });
    const root = fileURLToPath(new URL("../", import.meta.url));
    const readJson = async path => JSON.parse(await readFile(join(root, path), "utf8"));
    const codex = await readJson(".codex-plugin/plugin.json");
    const codexHooks = {};
    for (const path of [codex.hooks].flat()) Object.assign(codexHooks, (await readJson(path)).hooks);
    const claudeHooks = (await readJson("hooks/hooks.json")).hooks;
    const transcript = join(f.dir, "session.jsonl");
    await writeFile(transcript, [
        { type: "event_msg", payload: { type: "task_started", turn_id: "turn-1" } },
        { type: "response_item", payload: { type: "message", role: "user", content: [{ type: "input_text", text: "A request" }] } },
    ].map(row => JSON.stringify(row)).join("\n") + "\n");
    for (const [host, hooks] of [["codex", codexHooks], ["claude", claudeHooks]]) {
        const env = {
            TASKIX_CONFIG: config, TMPDIR: f.dir,
            PLUGIN_ROOT: host === "codex" ? root : f.dir,
            CLAUDE_PLUGIN_ROOT: host === "claude" ? root : f.dir,
        };
        for (const [event, operation, helper] of [
            ["SessionStart", /"lifecycle\.classify"/, /node .*lifecycle\.mjs/],
            ["PreToolUse", /"conversation\.classify"/, /node .*discussion\.mjs/],
        ]) {
            const result = await run(f, { hook_event_name: event, session_id: host, cwd: f.dir,
                turn_id: "turn-1", transcript_path: transcript }, env, hooks[event][0].hooks[0].command);
            assert.equal(result.status, 0, result.stderr);
            const context = JSON.parse(result.stdout).hookSpecificOutput.additionalContext;
            if (host === "codex") {
                assert.match(context, operation);
                assert.doesNotMatch(context, helper);
            } else {
                assert.match(context, helper);
            }
        }
    }
});

test("hook_failure_persists_reason_and_context_without_event_payload", { skip: process.platform === "win32" }, async t => {
    const f = await fixture(t);
    const { config } = await taskService(t, () => { throw new Error("Operation not permitted (os error 1)"); });
    const result = await run(f, { hook_event_name: "PostToolUse", session_id: "test-session", cwd: f.dir, prompt: "private-prompt", tool_input: { secret: "private-input" } }, { TASKIX_CONFIG: config });
    assert.equal(result.status, 1);
    assert.equal(result.stdout, "");
    assert.match(result.stderr, /Operation not permitted/);
    assert.match(result.stderr, /session.touch/);
    assert.ok(result.stderr.includes(f.log));
    const raw = await readFile(f.log, "utf8");
    const entry = JSON.parse(raw);
    assert.equal(entry.event, "PostToolUse");
    assert.equal(entry.session_id, "test-session");
    assert.equal(entry.cwd, f.dir);
    assert.equal(entry.command, "session.touch");
    assert.match(entry.message, /Operation not permitted/);
    assert.ok(Number.isFinite(Date.parse(entry.timestamp)));
    assert.doesNotMatch(raw, /private-prompt|private-input/);
    if (process.platform !== "win32") {
        const { stat } = await import("node:fs/promises");
        assert.equal((await stat(f.log)).mode & 0o777, 0o600);
    }
});

test("hook_invalid_input_is_logged_and_log_failure_preserves_original_error", async t => {
    const f = await fixture(t);
    const result = await run(f, "{");
    assert.equal(result.status, 1);
    assert.equal(JSON.parse(await readFile(f.log, "utf8")).event, "unknown");
    const blocked = join(f.dir, "blocked");
    await writeFile(blocked, "file");
    const failed = await run(f, { hook_event_name: "Stop" }, { XDG_STATE_HOME: blocked });
    assert.equal(failed.status, 1);
    assert.match(failed.stderr, /Hook requires session_id/);
    assert.match(failed.stderr, /Could not write hook error log/);
    assert.equal(failed.stdout, "");
});

test("successful_hook_does_not_create_error_log", async t => {
    const f = await fixture(t);
    const result = await run(f, { hook_event_name: "PostToolUseFailure", session_id: "test-session", is_interrupt: false });
    assert.equal(result.status, 0);
    assert.equal(result.stderr, "");
    assert.deepEqual(JSON.parse(result.stdout), {});
    await assert.rejects(readFile(f.log), { code: "ENOENT" });
});

test("missing_taskix_service_skips_the_hook_and_logs_the_failure", async t => {
    const f = await fixture(t);
    const result = await run(f, { hook_event_name: "PostToolUse", session_id: "test-session", cwd: f.dir });
    assert.equal(result.status, 0);
    assert.deepEqual(JSON.parse(result.stdout), {});
    const entry = JSON.parse(await readFile(f.log, "utf8"));
    assert.equal(entry.code, "ENOENT");
    assert.match(entry.message, /session.touch.*service unavailable/);
    assert.doesNotMatch(entry.message, /--session|--json/);
});

test("a stalled Taskix service cannot hold a prompt hook until its host deadline", { skip: process.platform === "win32" }, async t => {
    const f = await fixture(t);
    const { config } = await taskService(t, async () => {
        await delay(4000);
        return { schema_version: 1, ok: true, result: { tracking: { enabled: false } } };
    });
    const started = Date.now();
    const result = await run(f, { hook_event_name: "UserPromptSubmit", session_id: "test-session", cwd: f.dir }, { TASKIX_CONFIG: config });
    assert.equal(result.status, 0);
    assert.deepEqual(JSON.parse(result.stdout), {});
    assert.ok(Date.now() - started < 3500, "the hook must return before the server replies");
    assert.match(result.stderr, /timed out/i);
});

test("unchanged_native_hook_turn_uses_one_service_request_each_without_model_routing", { skip: process.platform === "win32" }, async t => {
    const f = await fixture(t);
    const requests = [];
    const { config } = await taskService(t, ({ id, method, args, op }) => {
        if (op === "client_latency") return null;
        requests.push(method || args?.slice(1, 3).join(".") || op);
        const result = { project_id: "project", generation: "test", tracking: { enabled: true },
            context: { project_id: "project" }, settings: { memory_enabled: false }, issue_cancellations: [] };
        const reply = { schema_version: 1, ok: true, result };
        return method ? { jsonrpc: "2.0", id, result: reply } : reply;
    });
    for (const event of ["UserPromptSubmit", "PreToolUse", "PostToolUse"]) {
        const result = await run(f, { hook_event_name: event, session_id: "workflow", turn_id: "turn",
            cwd: f.dir, prompt: "Verify" }, { TASKIX_CONFIG: config, TMPDIR: f.dir });
        assert.equal(result.status, 0, result.stderr);
    }
    assert.deepEqual(requests, ["session.prepare", "session.touch", "session.touch"]);
});
