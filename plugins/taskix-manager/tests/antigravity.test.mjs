import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdir, mkdtemp, writeFile, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, posix, win32 } from 'node:path';
import { createAntigravityHooks, createAntigravityTool } from '../antigravity/runtime.mjs';
import { taskService } from './support/task-service.mjs';

test('native hooks and MCP share the service-configured identity directory', { skip: process.platform === 'win32' }, async t => {
    const { root, config } = await taskService(t, request => {
        assert.deepEqual(request, { op: 'host_settings' });
        return { antigravity_data_dir: directory };
    });
    const key = 'toml-fixture-host';
    const directory = join(root, 'configured-identity');
    const filename = join(directory, `${createHash('sha256').update(key).digest('hex')}.json`);
    await mkdir(directory);
    await writeFile(filename, JSON.stringify({ session_id: 'previous', cwd: root, ready: true }));
    const runner = async () => ({ ok: true, result: {} });
    const options = { config, key, runner, hookRunner: async () => {} };
    const reader = createAntigravityHooks(options);
    assert.equal((await reader.identity())?.session_id, 'previous');
    const writer = createAntigravityHooks(options);
    const transcriptPath = join(root, 'transcript.jsonl');
    await writeFile(transcriptPath, '');
    await writer.handle({ hookEventName: 'SessionStart', conversationId: 'next', workspacePaths: [root], transcriptPath });
    assert.equal((await reader.identity())?.session_id, 'next');
});

async function fixture(t, overrides = {}) {
    const root = await mkdtemp(join(tmpdir(), 'taskix-agy-'));
    t.after(() => rm(root, { recursive: true, force: true }));
    const transcriptPath = join(root, 'transcript.jsonl'), calls = [], captures = [];
    const write = rows => writeFile(transcriptPath, rows.map(row => JSON.stringify(row)).join('\n') + '\n');
    await write([{ step_index: 0, type: 'USER_INPUT', source: 'USER_EXPLICIT', content: 'request' }]);
    const runner = async (args, options) => {
        calls.push({ args, options });
        if (args[0] === 'hook' && args[1] === 'record') captures.push(JSON.parse(await readFile(args[3], 'utf8')));
        return { schema_version: 1, ok: true, result: {} };
    };
    const hooks = createAntigravityHooks({ root, key: 'host', runner, routing: { env: {}, cacheDir: join(root, 'cache') }, ...overrides });
    const event = (hookEventName, extra = {}) => hooks.handle({ hookEventName, conversationId: 'native', workspacePaths: [root], transcriptPath, ...extra });
    return { root, hooks, event, calls, captures, write };
}

test('native_hooks_inject_context_and_capture_only_visible_native_messages', async t => {
    const f = await fixture(t);
    const start = await f.event('SessionStart');
    assert.match(start.injectSteps[0].ephemeralMessage, /Task session: native/);
    const first = await f.event('PreInvocation', { invocationNum: 0, initialNumSteps: 1 });
    const notice = first.injectSteps.map(step => step.ephemeralMessage).join('\n');
    assert.match(notice, /native:step:0/);
    assert.match(notice, /"conversation\.classify"/);
    assert.doesNotMatch(notice, /discussion\.mjs|Supply the current session_id/);
    assert.equal(f.captures[0].turn_id, 'native:step:0');
    assert.ok(Number.isSafeInteger(f.captures[0].messages[0].completed_at_ms));
    await f.write([
        { step_index: 0, type: 'USER_INPUT', source: 'USER_EXPLICIT', content: 'request' },
        { step_index: 1, type: 'THINKING', source: 'MODEL', content: 'private' },
        { step_index: 2, type: 'PLANNER_RESPONSE', source: 'MODEL', content: 'reply' },
    ]);
    await f.event('Stop', { fullyIdle: false, terminationReason: 'NO_TOOL_CALL' });
    assert.equal(f.captures.at(-1).messages.at(-1).completed_at_ms, undefined);
    assert.deepEqual(await f.event('Stop', { fullyIdle: true, terminationReason: 'NO_TOOL_CALL' }), {});
    assert.ok(Number.isSafeInteger(f.captures.at(-1).messages.at(-1).completed_at_ms));
    assert.deepEqual(f.captures.at(-1).messages.map(message => message.text), ['request', 'reply']);
    assert.ok(f.calls.every(call => call.options.session === 'native'));
    assert.ok(f.calls.every(call => call.options.executor === 'agent:antigravity:native'));
    assert.ok(!f.calls.some(call => call.args[1] === 'session-end'));
});

test('native_session_start_advertises_the_lifecycle_tool_without_explicit_identity', async t => {
    const f = await fixture(t, { routing: { env: {
        TASKIX_DECISION_ENABLED: 'true', TASKIX_DECISION_API_KEY: 'fixture-key',
    } } });
    const start = await f.event('SessionStart');
    const notice = start.injectSteps[0].ephemeralMessage;
    assert.match(notice, /"lifecycle\.classify"/);
    assert.doesNotMatch(notice, /lifecycle\.mjs|Supply the current session_id/);
});

test('model_invocations_route_once_per_explicit_native_user_step', async t => {
    const events = [];
    const f = await fixture(t, { hookRunner: async event => { events.push(event); return {}; } });
    await f.event('SessionStart');
    await f.event('PreInvocation', { invocationNum: 0 });
    await f.event('PreInvocation', { invocationNum: 1 });
    await f.event('PreToolUse');
    assert.equal(events.filter(event => event.hook_event_name === 'UserPromptSubmit').length, 1);
    await f.write([
        { step_index: 0, type: 'USER_INPUT', source: 'USER_EXPLICIT', content: 'request' },
        { step_index: 4, type: 'USER_INPUT', source: 'USER_EXPLICIT', content: 'request' },
    ]);
    await f.event('PreInvocation', { invocationNum: 0 });
    assert.deepEqual(events.filter(event => event.hook_event_name === 'UserPromptSubmit').map(event => event.turn_id), ['native:step:0', 'native:step:4']);
});

test('only_explicit_native_interruptions_release_task_leases', async t => {
    const f = await fixture(t);
    await f.event('Stop', { fullyIdle: false, terminationReason: 'TERMINAL_CANCELLED' });
    await f.event('PostToolUse', { error: 'tool failed' });
    assert.ok(!f.calls.some(call => call.args[1] === 'interrupt'));
    await f.event('Stop', { fullyIdle: true, terminationReason: 'USER_CANCELED' });
    assert.ok(f.calls.some(call => call.args[1] === 'interrupt'));
});
test('cancelled_issue_blocks_native_tools_without_auto_approving_permissions', async t => {
    const f = await fixture(t, { runner: async () => ({ result: { issue_cancellations: [{ id: 'issue_one', job_id: 'job_one' }] } }) });
    const result = await f.event('PreToolUse');
    assert.equal(result.decision, 'deny');
    assert.match(result.reason, /Issue work has been cancelled/);
    assert.equal(result.permissionOverrides, undefined);
});

test('native_conversation_switch_releases_only_previous_session_and_persisted_receipts_survive_restart', async t => {
    const events = [];
    const hookRunner = async event => { events.push(event); return {}; };
    const f = await fixture(t, { hookRunner });
    await f.event('SessionStart');
    await f.event('PreInvocation');
    const resumed = createAntigravityHooks({ root: f.root, key: 'host', runner: async () => ({result:{tracking:{enabled:true}}}), hookRunner });
    const identity = await resumed.identity();
    await resumed.handle({ hookEventName: 'PreInvocation', conversationId: 'native', workspacePaths: [f.root], transcriptPath: identity.transcript_path });
    assert.equal(events.filter(event => event.hook_event_name === 'UserPromptSubmit').length, 1);
    await resumed.handle({ hookEventName: 'SessionStart', conversationId: 'next', workspacePaths: [f.root], transcriptPath: identity.transcript_path });
    assert.deepEqual(events.filter(event => event.hook_event_name === 'SessionEnd').map(event => event.session_id), ['native']);
    assert.equal((await resumed.identity()).routed_turn, undefined);
    assert.equal((await resumed.identity()).session_id, 'next');
});

test('desktop_interleaved_conversations_keep_their_leases_and_routing_receipts', async t => {
    const events = [];
    const f = await fixture(t, { client: 'antigravity_app', hookRunner: async event => { events.push(event); return {}; } });
    await f.event('PreInvocation');
    await f.event('SessionStart', { conversationId: 'second' });
    await f.event('PreInvocation', { conversationId: 'second' });
    await f.event('PreInvocation');
    await f.event('PreToolUse', { conversationId: 'outside', workspacePaths: [] });
    assert.deepEqual(events.filter(e => e.hook_event_name === 'SessionEnd'), []);
    assert.deepEqual(events.filter(e => e.hook_event_name === 'UserPromptSubmit').map(e => e.session_id), ['native', 'second']);
    const sidecar = createAntigravityHooks({ root: f.root, key: 'host' });
    await f.event('Stop', { conversationId: 'second', fullyIdle: true, terminationReason: 'TERMINAL_CANCELLED' });
    const sessions = await sidecar.identities();
    assert.deepEqual(sessions.filter(s => !s.interrupted).map(s => s.session_id), ['native']);
    assert.equal(sessions.find(s => s.session_id === 'second').interrupted, true);
    await f.event('Stop', { conversationId: 'second', workspacePaths: [] });
    assert.deepEqual(events.filter(e => e.hook_event_name === 'SessionEnd').map(e => e.session_id), ['second']);
    assert.deepEqual((await sidecar.identities()).map(s => s.session_id), ['native']);
});

test('desktop_heartbeat_renews_each_ready_session_and_skips_interrupted_sessions', async t => {
    const f = await fixture(t, { client: 'antigravity_app' });
    await f.event('SessionStart');
    await f.event('SessionStart', { conversationId: 'other' });
    await f.event('Stop', { conversationId: 'cancelled', fullyIdle: true, terminationReason: 'TERMINAL_CANCELLED' });
    f.calls.length = 0;
    await f.hooks.heartbeat(new AbortController().signal, assert.fail);
    assert.deepEqual(f.calls.map(call => call.options.session).sort(), ['native', 'other']);
    for (const { args, options } of f.calls) {
        assert.deepEqual(args, ['hook', 'heartbeat']);
        assert.equal(options.executor, `agent:antigravity:${options.session}`);
    }
});

for (const [style, path] of Object.entries({ posix, win32 })) test(`desktop_mcp_requires_a_unique_match_${style}`, async t => {
    const f = await fixture(t, { hookRunner: async () => ({}) });
    const sidecar = createAntigravityHooks({ root: f.root, key: 'host' });
    const request = { method: 'task.show', params: { id: 'task_a' } };
    const transcript = id => [f.root, 'antigravity', 'brain', id, 'transcript.jsonl'].join(path.sep);
    const preTool = (conversationId, args) => f.event('PreToolUse', {
        conversationId, transcriptPath: transcript(conversationId),
        toolCall: { name: 'call_mcp_tool', args: { ToolName: 'taskix', ServerName: 'taskix-manager_taskix', Arguments: args } },
    });
    await preTool('a', request);
    await preTool('b', { method: 'context', params: {} });
    assert.equal((await sidecar.identity({ params: request.params, method: request.method }))?.session_id, 'a');
    await preTool('b', request);
    assert.equal(await sidecar.identity(request), null);
    await f.event('PostToolUse', { conversationId: 'a', transcriptPath: transcript('a') });
    assert.equal((await sidecar.identity(request))?.session_id, 'b');
    assert.equal(await sidecar.identity({ method: 'context', params: {} }), null);
});

test('failed_switch_initialization_never_leaves_the_tool_bound_to_the_old_identity', async t => {
    const f = await fixture(t);
    await f.event('SessionStart');
    const old = await f.hooks.identity();
    const broken = createAntigravityHooks({ root: f.root, key: 'host', runner: async () => ({result:{tracking:{enabled:true}}}), hookRunner: async () => { throw new Error('storage unavailable'); } });
    await assert.rejects(broken.handle({ hookEventName: 'SessionStart', conversationId: 'next', workspacePaths: [f.root], transcriptPath: old.transcript_path }), /storage unavailable/);
    const current = await broken.identity();
    assert.equal(current.session_id, 'next');
    assert.equal(current.ready, false);
    await assert.rejects(createAntigravityTool()('request', { args: ['context'] }, current), /identity/i);
});

test('leaving_a_workspace_clears_the_previous_taskix_identity', async t => {
    const events = [];
    const f = await fixture(t, { hookRunner: async event => { events.push(event); return {}; } });
    await f.event('SessionStart');
    const outside = { conversationId: 'outside', workspacePaths: [], cwd: '' };
    assert.deepEqual(await f.event('PreToolUse', outside), { decision: 'allow' });
    assert.deepEqual(await f.event('Stop', outside), {});
    assert.equal(await f.hooks.identity(), null);
    assert.deepEqual(events.map(event => [event.hook_event_name, event.session_id]), [
        ['SessionStart', 'native'], ['SessionEnd', 'native'],
    ]);
    assert.ok(f.calls.every(call => call.options.session === 'native'));

    await f.event('SessionStart');
    assert.equal((await f.hooks.identity()).session_id, 'native');
    assert.equal((await f.hooks.identity()).ready, true);
});

test('native_tool_binds_executor_session_and_current_lease_without_shell_parsing', async () => {
    const calls = [];
    const tool = createAntigravityTool({ runner: async (args, options) => {
        calls.push({ args, options });
        return { result: { id: 'task_one', lease: { token: 'lease_one', session_ref: options.session } } };
    } });
    const identity = { session_id: 'native', cwd: '/work', turn_id: 'native:step:0', ready: true };
    await tool('call', { args: ['task', 'done', 'task_one'] }, identity);
    assert.equal(calls.at(-1).options.session, 'native');
    assert.equal(calls.at(-1).options.executor, 'agent:antigravity:native');
    assert.equal(calls.at(-1).options.token, 'lease_one');
    assert.equal(calls.at(-1).options.idempotencyKey, 'antigravity:native:call');
    await tool('title', { args: ['task', 'update', 'task_one', '--title', '$(touch nope); title'] }, identity);
    assert.equal(calls.at(-1).args.at(-1), '$(touch nope); title');
    await assert.rejects(tool('invalid', { args: ['task', 'done', 'task_one'] }, null), /identity/i);
    await assert.rejects(tool('spoof', { args: ['context', '--session=other'] }, identity), /managed by the host/);
});

test('native_tool_discussion_selection_uses_the_original_user_step', async () => {
    const tool = createAntigravityTool({ routing: { env: {} }, runner: async args => {
        if (args[0] === 'conversation') return { result: { complete: true, revision: 1, turns: [{ turn_id: 'native:step:0' }] } };
        return { result: {} };
    } });
    const response = await tool('discussion', { args: ['conversation', 'classify', JSON.stringify({ title: 'Task', goal: 'Implement', prompt: 'request' })] },
        { session_id: 'native', cwd: '/work', turn_id: 'native:step:0', ready: true });
    assert.equal(response.details.status, 'selected');
    assert.deepEqual(response.details.turn_ids, ['native:step:0']);
});

test('ordinary_pre_tool_hook_delegates_to_native_permission_policy', async t => {
    const f = await fixture(t);
    assert.deepEqual(await f.event('PreToolUse', { toolCall: { name: 'run_command', args: { CommandLine: 'printf fixture' } } }),
        { decision: 'allow' });
});
