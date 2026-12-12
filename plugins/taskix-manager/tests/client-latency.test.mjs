import assert from 'node:assert/strict';
import test from 'node:test';
import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { taskService } from './support/task-service.mjs';
import { codexClient, hookSample, reportClientLatency } from '../client-latency.mjs';

test('attributes Codex samples from native originators', () => {
    assert.equal(codexClient('codex-tui'), 'codex_cli');
    assert.equal(codexClient('codex_cli_rs'), 'codex_cli');
    assert.equal(codexClient('Codex Desktop'), 'codex_app');
    assert.equal(codexClient('agentix'), undefined);
});

test('pairs only dedicated Taskix skill reads, without exposing tool inputs', () => {
    const read = '/private/skills/taskix-manager/references/workflow.md';
    const codex = { session_id: 'private-session', tool_use_id: 'private-call',
        hook_event_name: 'PreToolUse', tool_name: 'Bash', tool_input: {command: "cat '" + read + "'"} };
    const pre = hookSample('codex_cli', codex, 10, 125, 'success');
    const post = hookSample('codex_cli', { ...codex, hook_event_name: 'PostToolUse' }, 20, 158, 'success');
    assert.equal(pre.skill.phase, 'start');
    assert.equal(post.skill.phase, 'end');
    assert.equal(pre.skill.key, post.skill.key);
    assert.equal(pre.skill.at_ms, 125);
    assert.equal(post.skill.at_ms, 158);
    assert.doesNotMatch(JSON.stringify(pre), /private/);
    for (const command of ['echo ' + read, 'cat ' + read + ' && sleep 1', 'cat ' + read + ' /tmp/unrelated']) {
        assert.equal(hookSample('codex_cli', { ...codex, tool_input: {command} }, 10, 125, 'success').skill, undefined);
    }
    assert.equal(hookSample('codex_cli', codex, 10, 125, 'error').skill, undefined);
});

test('recognizes Antigravity App native read tools and keeps phases distinct', () => {
    const d = { conversationId: 'app-session', hookEventName: 'PostToolUse', toolCall: {
        id: 'read-1', name: 'read_file', args: { Path: '/local/taskix-manager/SKILL.md' }
    } };
    assert.equal(hookSample('antigravity_app', d, 10, 99, 'success').skill.phase, 'end');
    assert.equal(hookSample('antigravity_app', {...d, error: 'private failure'}, 10, 99, 'success').skill.outcome, 'error');
    assert.equal(hookSample('antigravity_app', {...d, hookEventName: 'PreInvocation'}, 10, 99, 'success').activity, 'hook_prompt');
    const view = {...d, hookEventName: 'PreToolUse', toolCall: {id: 'view-1', name: 'view_file',
        args: {AbsolutePath: '/local/taskix-manager/SKILL.md'}}};
    assert.equal(hookSample('antigravity_app', view, 10, 99, 'success').skill.phase, 'start');
});

test('latency_reports_follow_taskix_env_and_inherited_config_precedence', { skip: process.platform === 'win32' }, async t => {
    const requests = [];
    const fileService = await taskService(t, request => requests.push(['file', request]));
    const inheritedService = await taskService(t, request => requests.push(['inherited', request]));
    const directory = join(fileService.root, '.config', 'taskix');
    await mkdir(directory, { recursive: true });
    await writeFile(join(directory, 'taskix.env'), 'TASKIX_CONFIG=~/config.toml\n');
    const previous = { HOME: process.env.HOME, TASKIX_CONFIG: process.env.TASKIX_CONFIG };
    t.after(() => {
        for (const [key, value] of Object.entries(previous)) {
            if (value === undefined) delete process.env[key];
            else process.env[key] = value;
        }
    });
    process.env.HOME = fileService.root;
    delete process.env.TASKIX_CONFIG;
    const sample = { client: 'codex_cli', activity: 'mcp', duration_ms: 8, outcome: 'success' };
    await reportClientLatency(sample, fileService.root);
    process.env.TASKIX_CONFIG = inheritedService.config;
    await reportClientLatency(sample, fileService.root);
    assert.deepEqual(requests, [
        ['file', { op: 'client_latency', sample }],
        ['inherited', { op: 'client_latency', sample }],
    ]);
});
