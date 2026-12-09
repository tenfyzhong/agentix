import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { discussionNotice } from "../discussion.mjs";
import { lifecycleNotice } from "../lifecycle.mjs";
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
    assert.doesNotMatch(discussion + lifecycle, /node |\.mjs/);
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
    const lines = createInterface({ input: child.stdout });
    lines.on("line", line => {
        const reply = JSON.parse(line);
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
    return { send, request };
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
    const job = await run("job.create", create);
    assert.equal((await run("conversation.show", { turn: "turn-1" })).job_id, job.id);
    const task = await run("task.add", { job: job.id, title: "MCP task" });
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
});

test("installed Codex plugin exposes a callable Taskix tool using a custom service configuration", {
    skip: !process.env.AGENTIX_TEST_CODEX || process.platform === "win32", timeout: 45000,
}, async t => {
    const codex = process.env.AGENTIX_TEST_CODEX;
    const { root: cwd, config } = await taskService(t, async ({ id, context }) => ({
        jsonrpc: "2.0", id, result: { schema_version: 1, ok: true, result: context },
    }));
    const env = { ...process.env, HOME: cwd, CODEX_HOME: join(cwd, ".codex"), TASKIX_CONFIG: config };
    await mkdir(env.CODEX_HOME);
    const marketplace = fileURLToPath(new URL("../../", root));
    for (const args of [["plugin", "marketplace", "add", marketplace], ["plugin", "add", "taskix-manager@agentix"]]) {
        execFileSync(codex, args, { cwd, env, timeout: 15000 });
    }

    const { send, request } = rpc(t, codex, ["-c", "features.hooks=true", "app-server", "--listen", "stdio://"], { cwd, env });
    await request("initialize", { clientInfo: { name: "taskix-test", version: "1" }, capabilities: { experimentalApi: true } });
    send({ method: "initialized" });
    const { thread } = await request("thread/start", { cwd });
    const { data: hookEntries } = await request("hooks/list", { threadId: thread.id });
    const hooks = hookEntries.flatMap(entry => entry.hooks).filter(hook => hook.pluginId === "taskix-manager@agentix");
    assert.deepEqual(hooks.map(hook => hook.eventName).sort(), [
        "interrupt", "postToolUse", "preCompact", "preToolUse", "sessionEnd", "sessionStart", "stop", "userPromptSubmit",
    ]);
    assert.ok(hooks.every(hook => hook.sourcePath.endsWith("/hooks/codex.json")));
    const { data } = await request("mcpServerStatus/list", { threadId: thread.id });
    const server = data.find(item => Object.values(item.tools).some(tool => tool.name === "taskix"));
    assert.ok(server, JSON.stringify(data));
    const result = await request("mcpServer/tool/call", {
        threadId: thread.id, server: server.name, tool: "taskix",
        arguments: { cwd, session_id: thread.id, method: "project.check", params: {} },
    });
    assert.equal(result.structuredContent?.result.cwd, cwd, JSON.stringify(result));
    assert.equal(result.structuredContent.result.session, thread.id);
});
