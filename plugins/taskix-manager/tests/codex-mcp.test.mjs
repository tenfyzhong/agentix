import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { EventEmitter, once } from "node:events";
import { mkdir, mkdtemp, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { discussionNotice } from "../discussion.mjs";
import { lifecycleNotice } from "../lifecycle.mjs";
import { runHook } from "../runtime.mjs";
import { rpcToolSchema } from "../taskix-cli.mjs";
import { startTaskix, taskService } from "./support/task-service.mjs";

const root = new URL("../", import.meta.url);
const manifest = JSON.parse(await readFile(new URL(".codex-plugin/plugin.json", root)));

async function serverConfig() {
    assert.equal(typeof manifest.mcpServers, "string", "Codex must discover the bundled Taskix MCP server");
    return JSON.parse(await readFile(new URL(manifest.mcpServers, root))).mcpServers.taskix;
}

test("Codex plugin declares the Taskix MCP server with a plugin-relative cwd", async () => {
    const server = await serverConfig();
    assert.equal(server.command, "node");
    assert.equal(server.cwd, ".");
    assert.ok(server.env_vars.includes("TASKIX_CONFIG"));
    await readFile(new URL(server.args[0], root));
});

test("Codex checkpoint notices direct the agent to its Taskix tool", () => {
    const discussion = discussionNotice("turn-1", { structuredTool: true });
    assert.match(discussion, /"conversation\.classify"/);
    assert.match(discussion, /turn-1/);
    const lifecycle = lifecycleNotice({ structuredTool: true });
    assert.match(lifecycle, /"lifecycle\.classify"/);
    assert.match(rpcToolSchema.properties.method.description, /needs_decision.*assessment\.outcome.*"ready"/);
    assert.doesNotMatch(discussion + lifecycle, /node |\.mjs/);
});

test("Codex /btw routes prompts and maintains its own leases and discussion", async t => {
    const cwd = await mkdtemp(join(tmpdir(), "codex-side-chat-"));
    t.after(() => rm(cwd, { recursive: true, force: true }));
    const transcriptPath = join(cwd, "rollout.jsonl");
    const meta = {
        type: "session_meta",
        payload: { id: "side", forked_from_id: "main", thread_source: "tui_side_chat" },
    };
    await writeFile(transcriptPath, [meta,
        { type: "event_msg", payload: { type: "task_started", turn_id: "side-turn" } },
        { type: "response_item", payload: { type: "message", id: "u", role: "user",
            content: [{ type: "input_text", text: "How is that job going?" }] } },
    ].map(row => JSON.stringify(row)).join("\n") + "\n");
    const captures = [];
    const calls = [];
    const runner = async ([kind, operation, , path], options) => {
        assert.equal(options.session, "side");
        calls.push([kind, operation].filter(Boolean).join("."));
        if (kind === "project" && operation === "check") return { result: { tracking: { enabled: true } } };
        if (kind === "hook" && operation === "record") captures.push(JSON.parse(await readFile(path, "utf8")));
        return { result: { project_id: "project" } };
    };
    const event = { cwd, session_id: "side", turn_id: "side-turn", transcript_path: transcriptPath, prompt: "How is that job going?" };
    for (const hookEventName of ["SessionStart", "UserPromptSubmit", "PreToolUse", "PostToolUse", "Stop", "PreCompact", "Interrupt", "SessionEnd"]) {
        const result = await runHook({ ...event, hook_event_name: hookEventName }, runner, {
            structuredTool: true, cacheDir: cwd, env: { TASKIX_DECISION_ENABLED: "false", TASKIX_MEMORY_ENABLED: "false" },
        });
        const context = result.hookSpecificOutput?.additionalContext;
        if (hookEventName === "SessionStart") {
            assert.match(context, /Task session: side.*Use the Taskix MCP tool/);
        } else if (hookEventName === "UserPromptSubmit") {
            assert.match(context, /job\.begin.*task\.launch.*task\.finish/);
        } else if (hookEventName === "PreToolUse") {
            assert.match(context, /Current discussion turn: "side-turn".*job\.begin/);
        } else {
            assert.deepEqual(result, {});
        }
    }
    for (const command of ["hook.session-start", "routing.snapshot", "hook.pre-compact", "hook.interrupt", "hook.session-end"]) {
        assert.ok(calls.includes(command), command);
    }
    assert.equal(calls.filter(call => call === "hook.heartbeat").length, 3);
    assert.equal(captures.length, 5);
    assert.ok(captures.every(capture => capture.parent_session_id === "main" && capture.turn_id === "side-turn"));
});

test("Codex keeps Taskix enabled for a primary session and regular fork", async t => {
    const cwd = await mkdtemp(join(tmpdir(), "codex-regular-chat-"));
    t.after(() => rm(cwd, { recursive: true, force: true }));
    const transcriptPath = join(cwd, "rollout.jsonl");
    const runner = async ([kind, operation]) => {
        if (kind === "project" && operation === "check") return { result: { tracking: { enabled: true } } };
        assert.ok((kind === "hook" && operation === "session-start") || kind === "context");
        return { result: {} };
    };
    for (const payload of [{ id: "main" }, { id: "regular-fork", forked_from_id: "main" }]) {
        await writeFile(transcriptPath, JSON.stringify({ type: "session_meta", payload }) + "\n");
        const output = await runHook({ cwd, session_id: payload.id, transcript_path: transcriptPath,
            hook_event_name: "SessionStart" }, runner, { structuredTool: true });
        assert.match(output.hookSpecificOutput.additionalContext, /Use the Taskix MCP tool/);
    }
});

function rpc(t, binary, args, options) {
    const child = spawn(binary, args, { ...options, stdio: ["pipe", "pipe", "inherit"] });
    const exited = once(child, "exit");
    t.after(async () => {
        child.stdin.end();
        child.kill();
        await exited;
    });
    const pending = new Map();
    const notifications = new EventEmitter();
    const lines = createInterface({ input: child.stdout });
    lines.on("line", line => {
        const reply = JSON.parse(line);
        if (reply.id === undefined && reply.method) notifications.emit("notification:" + reply.method, reply.params);
        const waiter = pending.get(reply.id);
        if (waiter) {
            pending.delete(reply.id);
            waiter.resolve(reply);
        }
    });
    lines.on("close", () => {
        for (const waiter of pending.values()) waiter.reject(new Error("RPC server disconnected"));
        pending.clear();
    });
    let id = 0;
    const send = message => child.stdin.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\n");
    const request = async (method, params = {}) => {
        const expected = ++id;
        const response = new Promise((resolve, reject) => pending.set(expected, { resolve, reject }));
        send({ id: expected, method, params });
        const reply = await response;
        assert.equal(reply.error, undefined, JSON.stringify(reply.error));
        return reply.result;
    };
    return { send, request, notifications };
}

async function connect(t, env) {
    const server = await serverConfig();
    const { send, request } = rpc(t, process.execPath, server.args, {
        cwd: fileURLToPath(new URL(server.cwd, root)),
        env: { ...env, PATH: join(env.HOME, "no-executables") },
    });
    await request("initialize", { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "test", version: "1" } });
    send({ method: "notifications/initialized" });
    assert.deepEqual((await request("tools/list")).tools.map(tool => tool.name), ["taskix"]);
    return args => request("tools/call", { name: "taskix", arguments: args });
}

test("codex_sends_named_json_rpc_parameters_to_the_service", {
    skip: process.platform === "win32",
}, async t => {
    const calls = [];
    const { root: cwd, config } = await taskService(t, request => {
        calls.push(request);
        return { jsonrpc: "2.0", id: request.id, result: { schema_version: 1, ok: true, result: [] } };
    });
    const call = await connect(t, { ...process.env, HOME: cwd, TASKIX_CONFIG: config });
    const params = { ready: true, job: "--json" };
    const response = await call({ method: "task.list", params, cwd, session_id: "native" });
    assert.ok(!response.isError, response.content[0].text);
    assert.equal(calls.length, 1);
    assert.equal(calls[0].jsonrpc, "2.0");
    assert.equal(calls[0].method, "task.list");
    assert.deepEqual(calls[0].params, params);
    assert.equal(calls[0].context.session, "native");
    assert.equal(calls[0].args, undefined);
});

test("codex_batch_reports_committed_results_and_stops_at_the_first_error", {
    skip: process.platform === "win32",
}, async t => {
    const requests = [];
    const { root: cwd, config } = await taskService(t, request => {
        requests.push(request);
        const reply = { jsonrpc: "2.0", id: request.id };
        if (request.method === "task.add")
            return { ...reply, error: { code: -32000, message: "Task rejected" } };
        return { ...reply, result: { schema_version: 1, ok: true, sequence: 7, result: { id: "job_one" } } };
    });
    const call = await connect(t, { ...process.env, HOME: cwd, TASKIX_CONFIG: config });
    const response = await call({ cwd, session_id: "native", method: "batch", params: { calls: [
        { method: "job.create", params: { title: "Example" } },
        { method: "task.add", params: { job: { $id: 0 }, title: "Test" } },
        { method: "task.list", params: { job: { $id: 0 } } },
    ] } });
    assert.deepEqual(requests.map(r => r.method), ["job.create", "task.add"]);
    assert.equal(requests[1].params.job, "job_one");
    assert.equal(response.isError, true);
    const details = JSON.parse(response.content[0].text);
    assert.deepEqual(response.structuredContent, details);
    assert.equal(details.ok, false);
    assert.equal(details.error.index, 1);
    assert.equal(details.error.method, "task.add");
    assert.match(details.error.message, /Task rejected/);
    assert.equal(details.result.length, 1);
    assert.equal(details.result[0].sequence, 7);
});

test("codex_accepts_an_assignment_without_turn_and_reuses_the_lease_for_launch", {
    skip: process.platform === "win32",
}, async t => {
    const requests = [];
    const task = { id: "task_work", revision: 3, lease: { token: "private-worker-lease" } };
    const { root: cwd, config } = await taskService(t, request => {
        requests.push(request);
        return { jsonrpc: "2.0", id: request.id, result: { schema_version: 1, ok: true, result: { task } } };
    });
    const call = await connect(t, { ...process.env, HOME: cwd, TASKIX_CONFIG: config });
    const identity = { cwd, session_id: "native-worker" };
    const accepted = await call({ ...identity, method: "task.accept", params: {
        job_id: "job_work", task_id: task.id, expect_job_revision: 1, expect_task_revision: 2,
    } });
    assert.equal(accepted.isError, false);
    assert.doesNotMatch(JSON.stringify(accepted), /private-worker-lease/);
    const launched = await call({ ...identity, method: "task.launch", params: {
        task_id: task.id, expect_task_revision: 3, plan: { mode: "create", body: "Check the output." },
    } });
    assert.equal(launched.isError, false);
    assert.doesNotMatch(JSON.stringify(launched), /private-worker-lease/);
    assert.deepEqual(requests.map(({ method, context }) => [method, context.session, context.turn_id, context.lease_token]), [
        ["task.accept", "native-worker", undefined, undefined],
        ["task.launch", "native-worker", undefined, "private-worker-lease"],
    ]);
});

test("codex_rejects_host_settings_and_legacy_args_before_dispatch", async t => {
    const cwd = await mkdtemp(join(tmpdir(), "codex-invalid-rpc-"));
    t.after(() => rm(cwd, { recursive: true, force: true }));
    const config = join(cwd, "missing-config.toml");
    const call = await connect(t, { ...process.env, HOME: cwd, TASKIX_CONFIG: config });
    for (const input of [
        { args: ["project", "check"] }, { method: "context", params: [] },
        ...["config","session","actor","executor","lease_token","json"].map(key => ({ method: "context", params: { [key]: "override" } })),
    ]) {
        const response = await call({ cwd, session_id: "test", ...input });
        assert.equal(response.isError, true);
        assert.match(response.content[0].text, /named JSON params|managed by the host/);
    }
});

test("Codex MCP discovers Taskix, writes with the owned lease and reconnects after restart", {
    skip: !process.env.AGENTIX_TEST_TASKIX, timeout: 15000,
}, async t => {
    const binary = process.env.AGENTIX_TEST_TASKIX;
    const cwd = await mkdtemp(join(tmpdir(), "codex-taskix "));
    let stop;
    t.after(async () => {
        if (stop) await stop();
        await rm(cwd, { recursive: true, force: true });
    });
    const config = join(cwd, ".config", "taskix", "config.toml");
    const vault = join(cwd, "vault");
    await mkdir(join(vault, ".obsidian"), { recursive: true });
    const env = { ...process.env, HOME: cwd, USERPROFILE: cwd, TASKIX_DECISION_ENABLED: "false", TASKIX_MEMORY_ENABLED: "false" };
    delete env.TASKIX_CONFIG;
    execFileSync(binary, ["--config", config, "init", "--root", vault, "--database", join(cwd, "tasks.sqlite3")], { cwd, env });
    const call = await connect(t, env);
    const session = "codex-test-session";
    const invoke = (method, params = {}, scope = {}) => call({ cwd, session_id: session, method, params, ...scope });
    assert.match((await invoke("project.check")).content[0].text, /service unavailable/i);
    stop = await startTaskix(binary, config, cwd, env);

    const run = async (method, params) => {
        const response = await invoke(method, params);
        assert.ok(!response.isError, response.content[0].text);
        return JSON.parse(response.content[0].text).result;
    };
    assert.equal((await run("project.check")).tracking.enabled, true);
    assert.deepEqual(await run("project.list"), []);
    const project = await run("project.register", { root: cwd, name: "Codex MCP" });
    const target = { title: "MCP job", goal: "Verify Taskix transport", prompt: "Deliver an MCP test" };
    const messages = join(cwd, "messages.json");
    await writeFile(messages, JSON.stringify({
        turn_id: "turn-1", source: "host", messages: [{ id: "user-1", role: "user", text: target.prompt }],
    }));
    await run("hook.record", { file: messages });
    const storedTurn = await run("conversation.show", { turn: "turn-1" });
    assert.equal(storedTurn.turn_id, "turn-1");
    const selection = await invoke("conversation.classify", target, { turn_id: "turn-1" });
    assert.equal(selection.structuredContent.status, "selected");
    const { conversation_turns, ...guards } = selection.structuredContent.params;
    assert.deepEqual(conversation_turns, ["turn-1"]);
    const create = { project: project.id, ...target, ...guards, conversation_turn: conversation_turns };
    const staleCreate = await invoke("job.create", { ...create, conversation_revision: guards.conversation_revision + 1 });
    assert.equal(staleCreate.isError, true);
    assert.match(staleCreate.content[0].text, /discussion candidates changed/);
    const conflictingCreate = await invoke("job.create", { ...create, conversation_turns: [] });
    assert.equal(conflictingCreate.isError, true);
    assert.match(conflictingCreate.content[0].text, /Conflicting parameters conversation_turn and conversation_turns/);
    const scalarTurn = await invoke("job.create", { ...create, conversation_turn: "turn-1" });
    assert.equal(scalarTurn.isError, true);
    assert.match(scalarTurn.content[0].text, /invalid type.*sequence/);
    assert.deepEqual(await run("job.list", { project: project.id }), []);
    const [creation, addition, ready] = await run("batch", { calls: [
        { method: "job.create", params: create },
        { method: "task.add", params: { job: { $id: 0 }, title: "MCP task" } },
        { method: "task.list", params: { job: { $id: 0 }, ready: true } },
    ] });
    const job = await run("job.show", { id: creation.result.id });
    const task = addition.result;
    assert.equal(task.job_id, job.id);
    assert.deepEqual(ready.result.map(entry => entry.id), [task.id]);
    assert.equal((await run("conversation.show", { turn: "turn-1" })).job_id, job.id);
    const otherScope = { session_id: "unrelated-session" };
    const staged = await invoke("hook.record", { file: messages }, otherScope);
    assert.ok(!staged.isError, staged.content[0].text);
    const list = await invoke("conversation.list", {}, otherScope);
    const { revision: otherRevision } = list.structuredContent.result;
    const foreignAttach = await invoke("conversation.attach", {
        job: job.id, expect_revision: job.revision, conversation_revision: otherRevision, turns: ["turn-1"],
    }, otherScope);
    assert.equal(foreignAttach.isError, true);
    assert.match(foreignAttach.content[0].text, /Job belongs to another session/);
    assert.equal((await run("job.show", { id: job.id })).revision, job.revision);
    assert.equal((await run("task.list", { job: job.id }))[0].id, task.id);
    const claimed = await run("task.claim", { id: task.id });
    const rejected = await invoke("plan.create", { task: task.id, body: "Wrong session" }, { session_id: "another-session" });
    assert.equal(rejected.isError, true);
    const missing = await invoke("plan.create", { task: task.id, file: "/bin/sh: syntax error" });
    assert.equal(missing.isError, true);
    assert.match(missing.content[0].text, /Plan file.*Plan body/);
    assert.equal((await run("task.show", { id: task.id })).current_plan, null);
    const premature = await invoke("plan.revise", { task: task.id, body: "No Plan yet" });
    assert.equal(premature.isError, true);
    assert.match(premature.content[0].text, /Task has no Plan\. Use plan\.create/);

    const created = await run("plan.create", { task: task.id, body: "--config", expect_revision: claimed.revision });
    const duplicate = await invoke("plan.create", { task: task.id, body: "Keep the existing Plan" });
    assert.equal(duplicate.isError, true);
    assert.match(duplicate.content[0].text, /Task already has a Plan\. Use plan\.show to review it or plan\.revise to change it/);
    assert.equal((await run("task.show", { id: task.id })).current_plan, created.id);
    const existing = await run("plan.show", { task: task.id });
    assert.equal(existing.version, 1);
    assert.equal(existing.body.trim(), "--config");
    await run("plan.revise", { task: task.id, body: "--" });
    await run("plan.revise", { task: task.id, body: "--json" });
    const prepared = await run("task.show", { id: task.id });
    await run("task.start", { project: project.id, id: task.id, expect_revision: prepared.revision });
    const context = await run("context");
    assert.equal(context.task.phase, "EXECUTING");
    assert.equal(context.task.last_session, session);
    assert.equal(context.task.last_executor, `agent:codex:${session}`);
    const lifecycle = await invoke("lifecycle.classify", { kind: "outcome", job_id: job.id, prompt: "MCP test" });
    assert.deepEqual(JSON.parse(lifecycle.content[0].text), { status: "agent", reason: "disabled" });
    await stop();
    stop = undefined;
    const disconnected = await invoke("task.show", { id: task.id });
    assert.equal(disconnected.isError, true);
    assert.match(disconnected.content[0].text, /service unavailable/i);
    stop = await startTaskix(binary, config, cwd, env);
    const finish = () => run("task.done", { id: task.id, idempotency_key: "same-finish" });
    const [finished, replayed] = await Promise.all([finish(), finish()]);
    assert.equal(finished.status, "DONE");
    assert.deepEqual(replayed, finished);
    const pending = await run("job.show", { id: job.id });
    assert.equal(pending.status, "PENDING_REVIEW");
    const pendingJobs = { project: project.id, pending_review: true };
    assert.deepEqual((await run("job.list", { ...pendingJobs, limit: 12 })).map(job => job.id), [job.id]);
    for (const limit of [-1, 1.5, "12"]) {
        const invalidLimit = await invoke("job.list", { ...pendingJobs, limit });
        assert.equal(invalidLimit.isError, true);
        assert.match(invalidLimit.content[0].text, /invalid (type|value)/);
    }

    const prompt = "Verify the supplemental work";
    await writeFile(messages, JSON.stringify({
        turn_id: "turn-2", source: "host", messages: [{ id: "user-2", role: "user", text: prompt }],
    }));
    await run("hook.record", { file: messages });
    const revision = (await run("conversation.list")).revision;
    const followup = {
        id: job.id, prompt, conversation_turn: ["turn-2"],
        conversation_revision: revision, expect_revision: pending.revision,
    };
    const staleFollowup = await invoke("job.followup", { ...followup, expect_revision: pending.revision + 1 });
    assert.equal(staleFollowup.isError, true);
    assert.match(staleFollowup.content[0].text, /revision/);
    assert.equal((await run("job.followup", followup)).status, "ACTIVE");
    assert.equal((await run("conversation.show", { turn: "turn-2" })).job_id, job.id);
    const siblings = await run("batch", { calls: [
        { method: "task.add", params: { job: job.id, title: "Review API" } },
        { method: "task.add", params: { job: job.id, title: "Review UI" } },
        { method: "task.show", params: { id: { $id: 0 } } },
        { method: "task.show", params: { id: { $id: 1 } } },
        { method: "task.list", params: { job: job.id, ready: true } },
    ] });
    for (const index of [0, 1]) {
        assert.equal(siblings[index + 2].result.id, siblings[index].result.id);
        assert.deepEqual(siblings[index + 2].result.dependencies, [task.id]);
    }
    assert.deepEqual(siblings[4].result.map(entry => entry.id), siblings.slice(0, 2).map(entry => entry.result.id));

    await writeFile(messages, JSON.stringify({
        turn_id: "turn-3", source: "host", messages: [{ id: "user-3", role: "user", text: "Attach a related turn" }],
    }));
    await run("hook.record", { file: messages });
    const attach = {
        job: job.id, turn: ["turn-3"],
        conversation_revision: (await run("conversation.list")).revision,
        expect_revision: (await run("job.show", { id: job.id })).revision,
    };
    const staleDiscussion = await invoke("conversation.attach", { ...attach, conversation_revision: attach.conversation_revision + 1 });
    assert.equal(staleDiscussion.isError, true);
    assert.match(staleDiscussion.content[0].text, /discussion candidates changed/);
    const staleJob = await invoke("conversation.attach", { ...attach, expect_revision: attach.expect_revision + 1 });
    assert.equal(staleJob.isError, true);
    assert.match(staleJob.content[0].text, /revision changed/);
    const foreignSession = await invoke("conversation.attach", attach, { session_id: "another-session" });
    assert.equal(foreignSession.isError, true);
    assert.match(foreignSession.content[0].text, /Job belongs to another session/);
    const conflictingAttach = await invoke("conversation.attach", { ...attach, turns: attach.turn });
    assert.equal(conflictingAttach.isError, true);
    assert.match(conflictingAttach.content[0].text, /Conflicting parameters turn and turns/);
    const scalarAttach = await invoke("conversation.attach", { ...attach, turn: "turn-3" });
    assert.equal(scalarAttach.isError, true);
    assert.match(scalarAttach.content[0].text, /invalid type.*sequence/);
    assert.equal((await run("conversation.show", { turn: "turn-3" })).job_id, null);
    await run("conversation.attach", attach);
    assert.equal((await run("conversation.show", { turn: "turn-3" })).job_id, job.id);

    await writeFile(messages, JSON.stringify({
        turn_id: "turn-4", source: "host", messages: [{ id: "user-4", role: "user", text: "Attach with the canonical field" }],
    }));
    await run("hook.record", { file: messages });
    await run("conversation.attach", {
        job: job.id, turns: ["turn-4"],
        conversation_revision: (await run("conversation.list")).revision,
        expect_revision: (await run("job.show", { id: job.id })).revision,
    });
    assert.equal((await run("conversation.show", { turn: "turn-4" })).job_id, job.id);

    await writeFile(messages, JSON.stringify({
        turn_id: "turn-5", source: "host", messages: [{ id: "user-5", role: "user", text: target.prompt }],
    }));
    await run("hook.record", { file: messages });
    const next = await invoke("conversation.classify", target, { turn_id: "turn-5" });
    assert.equal(next.structuredContent.status, "selected");
    const begun = await run("job.begin", {
        job: { project: project.id, ...target, ...next.structuredContent.params },
        task: { title: "Plan the next delivery" },
    });
    assert.equal((await run("conversation.show", { turn: "turn-5" })).job_id, begun.job.id);
    assert.equal(begun.task.job_id, begun.job.id);
    assert.equal(begun.task.phase, "PLANNING");
    assert.equal(begun.task.current_plan, null);
    assert.equal((await run("task.show", { id: begun.task.id })).lease.session_ref, session);
    assert.equal(begun.task.lease.token, undefined);
    const launched = await run("task.launch", { task_id: begun.task.id, expect_task_revision: begun.task.revision,
        plan: { mode: "create", body: "Check the transport." } });
    assert.equal(launched.task.phase, "EXECUTING");
    const verified = await run("task.finish", { task_id: launched.task.id, expect_task_revision: launched.task.revision,
        expect_job_revision: launched.job.revision, evidence: [{ criterion: "Transport", observation: "RPC round trip passed" }],
        assessment: { outcome: "verified", review_policy: "required" } });
    assert.equal(verified.task.status, "DONE");
    assert.equal(verified.job.status, "PENDING_REVIEW");
});

test("installed Codex plugin completes a /btw investigation in its own linked Job", {
    skip: !process.env.AGENTIX_TEST_CODEX || !process.env.AGENTIX_TEST_TASKIX || process.platform === "win32", timeout: 45000,
}, async t => {
    const codex = process.env.AGENTIX_TEST_CODEX;
    const taskix = process.env.AGENTIX_TEST_TASKIX;
    const cwd = await mkdtemp(join(tmpdir(), "codex-side-chat-live-"));
    const config = join(cwd, "taskix.toml");
    const vault = join(cwd, "vault");
    let stop;
    t.after(async () => {
        if (stop) await stop();
        await rm(cwd, { recursive: true, force: true });
    });
    const env = { ...process.env, HOME: cwd, CODEX_HOME: join(cwd, ".codex"), TASKIX_CONFIG: config,
        XDG_STATE_HOME: join(cwd, "state"), TASKIX_DECISION_ENABLED: "false", TASKIX_MEMORY_ENABLED: "false" };
    await mkdir(env.CODEX_HOME);
    await mkdir(join(vault, ".obsidian"), { recursive: true });
    execFileSync(taskix, ["--config", config, "init", "--root", vault, "--database", join(cwd, "tasks.sqlite3")], { cwd, env });
    stop = await startTaskix(taskix, config, cwd, env);
    // Complete turns locally so Codex runs its production Stop hook.
    let responseId = 0;
    const provider = createServer((req, res) => {
        req.resume();
        const id = ++responseId;
        const item = { type: "message", role: "assistant", id: `msg_${id}`, status: "completed",
            content: [{ type: "output_text", text: "An offline answer.", annotations: [] }] };
        const events = [
            { type: "response.created", response: { id: `resp_${id}` } },
            { type: "response.output_item.done", item },
            { type: "response.completed", response: { id: `resp_${id}` } },
        ];
        res.writeHead(200, { "content-type": "text/event-stream" });
        res.end(events.map(event => `data: ${JSON.stringify(event)}\n\n`).join(""));
    });
    provider.listen(0, "127.0.0.1");
    t.after(() => provider.close());
    await once(provider, "listening");
    await writeFile(join(env.CODEX_HOME, "config.toml"), `
model = "gpt-6-astra"
model_provider = "fixture"
[model_providers.fixture]
name = "Offline fixture"
base_url = "http://127.0.0.1:${provider.address().port}/v1"
wire_api = "responses"
requires_openai_auth = false
request_max_retries = 0
stream_max_retries = 0
[projects.${JSON.stringify(await realpath(cwd))}]
trust_level = "trusted"
`);
    const marketplace = fileURLToPath(new URL("../../", root));
    for (const args of [["plugin", "marketplace", "add", marketplace], ["plugin", "add", "taskix-manager@agentix"]]) {
        execFileSync(codex, args, { cwd, env, timeout: 15000 });
    }

    const { send, request, notifications } = rpc(t, codex, ["-c", "features.hooks=true", "app-server", "--listen", "stdio://"], { cwd, env });
    await request("initialize", { clientInfo: { name: "taskix-test", version: "1" }, capabilities: { experimentalApi: true } });
    send({ method: "initialized" });
    const { thread } = await request("thread/start", { cwd });
    const { data: hookEntries } = await request("hooks/list", { threadId: thread.id });
    const hooks = hookEntries.flatMap(entry => entry.hooks).filter(hook => hook.pluginId === "taskix-manager@agentix");
    assert.deepEqual(hooks.map(hook => hook.eventName).sort(), [
        "interrupt", "postToolUse", "preCompact", "preToolUse", "sessionEnd", "sessionStart", "stop", "userPromptSubmit",
    ]);
    assert.ok(hooks.every(hook => hook.sourcePath.endsWith("/hooks/codex.json")));
    await request("config/batchWrite", {
        edits: [{ keyPath: "hooks.state", mergeStrategy: "upsert", value: Object.fromEntries(
            hooks.map(hook => [hook.key, { trusted_hash: hook.currentHash }]),
        ) }],
        reloadUserConfig: true,
    });
    const { data } = await request("mcpServerStatus/list", { threadId: thread.id });
    const server = data.find(item => Object.values(item.tools).some(tool => tool.name === "taskix"));
    assert.ok(server, JSON.stringify(data));
    const taskixCall = async (method, params = {}, threadId = thread.id, turnId) => {
        const result = await request("mcpServer/tool/call", {
            threadId, server: server.name, tool: "taskix",
            arguments: { cwd, session_id: threadId, turn_id: turnId, method, params },
        });
        assert.ok(!result.isError, JSON.stringify(result));
        return result.structuredContent.result;
    };
    const project = await taskixCall("project.register", { root: cwd, name: "Live Codex" });
    const parent = await taskixCall("job.create", { project: project.id, title: "Main Codex Job" });
    assert.equal(parent.session_id, thread.id);

    async function runTurn(threadId, text) {
        const finished = once(notifications, "notification:turn/completed", { signal: AbortSignal.timeout(10000) });
        const [{ turn }, [completion]] = await Promise.all([
            request("turn/start", { threadId, input: [{ type: "text", text }] }),
            finished,
        ]);
        assert.equal(completion.turn.id, turn.id);
        assert.equal(completion.turn.status, "completed", JSON.stringify(completion.turn.error));
        return turn.id;
    }
    await runTurn(thread.id, "A primary question");
    assert.ok((await readFile(thread.path, "utf8")).includes("Use the Taskix MCP tool"), "primary thread receives Taskix context");
    const { thread: side } = await request("thread/fork", {
        threadId: thread.id, threadSource: "tui_side_chat", attachToSource: true, excludeTurns: true,
    });
    const prompt = "Investigate the failed CI run";
    const turn = await runTurn(side.id, prompt);
    const sideRollout = await readFile(side.path, "utf8");
    assert.ok(sideRollout.includes(`Task session: ${side.id}`));
    assert.ok(sideRollout.includes("Use the Taskix MCP tool"));
    const sideCall = (method, params) => taskixCall(method, params, side.id, turn);
    const draft = await sideCall("conversation.show", { turn });
    assert.equal(draft.job_id, null);
    const begun = await sideCall("job.begin", {
        job: { title: "CI investigation", prompt, review_policy: "none" },
        task: { title: "Identify the failed check" },
    });
    assert.equal(begun.task.phase, "PLANNING");
    assert.equal(begun.task.lease.session_ref, side.id);
    const launched = await sideCall("task.launch", {
        task_id: begun.task.id, expect_task_revision: begun.task.revision,
        plan: { mode: "create", body: "Inspect the offline CI fixture." },
    });
    assert.equal(launched.task.phase, "EXECUTING");
    const finished = await sideCall("task.finish", {
        task_id: launched.task.id, expect_task_revision: launched.task.revision,
        expect_job_revision: launched.job.revision,
        evidence: [{ criterion: "Check identified", observation: "Fixture reports a missing runner" }],
    });
    assert.equal(finished.task.status, "DONE");
    assert.equal(finished.job.status, "COMPLETED");
    await runTurn(side.id, "A separate discussion");
    const jobs = await taskixCall("job.list", { project: project.id });
    const children = jobs.filter(job => job.session_id === side.id);
    assert.equal(children.length, 1, JSON.stringify(jobs));
    const child = await taskixCall("job.show", { id: children[0].id });
    assert.equal(child.parent_job_id, parent.id);
    assert.equal(child.id, finished.job.id);
    assert.deepEqual(child.conversation.map(message => message.text), [prompt, "An offline answer."]);
    const main = await taskixCall("job.show", { id: parent.id });
    assert.equal(main.revision, parent.revision);
    assert.deepEqual(main.conversation, []);
});
