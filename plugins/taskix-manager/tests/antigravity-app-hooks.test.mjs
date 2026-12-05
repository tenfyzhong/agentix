import test from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdtemp, writeFile, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { fakeAntigravityTaskix } from './support/task-service.mjs';

const plugin = fileURLToPath(new URL('../', import.meta.url));
const manifest = JSON.parse(await readFile(new URL('../hooks.json', import.meta.url)));
const events = ['SessionStart', 'PreInvocation', 'PostInvocation', 'PreToolUse', 'PostToolUse', 'Stop'];

async function fixture(t) {
    const root = await mkdtemp(join(tmpdir(), 'taskix-app-hooks-'));
    t.after(() => rm(root, { recursive: true, force: true }));
    const log = join(root, 'calls.jsonl');
    const { config } = await fakeAntigravityTaskix(t, log);
    const transcriptPath = join(root, 'transcript.jsonl');
    await writeFile(transcriptPath, '');
    // App 2.31.2 bundled hook contract: common fields have no hookEventName.
    const payload = { conversationId: 'app-fixture', workspacePaths: [root], transcriptPath,
        toolCall: { name: 'view_file', args: { AbsolutePath: join(root, 'README.md') } }, fullyIdle: true };
    const env = { ...process.env, TASKIX_CONFIG: config, TASKIX_ANTIGRAVITY_DATA_DIR: join(root, 'identity'),
        XDG_STATE_HOME: join(root, 'state'), TASKIX_DECISION_ENABLED: 'false' };
    async function run(command, input = payload, overrides = {}) {
        const child = spawn(command, { cwd: plugin, env: { ...env, ...overrides }, shell: true, stdio: ['pipe', 'pipe', 'pipe'] });
        let stdout = '', stderr = '';
        child.stdout.on('data', data => stdout += data);
        child.stderr.on('data', data => stderr += data);
        const done = new Promise((resolve, reject) => { child.once('error', reject); child.once('close', resolve); });
        child.stdin.end(JSON.stringify(input));
        return { code: await done, stdout, stderr };
    }
    return { root, payload, run };
}

for (const host of ['app', 'cli']) {
    test(`${host}_manifest_commands_accept_all_native_events`, { skip: process.platform === 'win32', timeout: 20000 }, async t => {
        const f = await fixture(t);
        for (const event of events) {
            const group = manifest['taskix-manager'][event][0];
            const command = (group.hooks?.[0] ?? group).command;
            const result = await f.run(command, { ...f.payload, ...(host === 'cli' ? { hookEventName: event } : {}) });
            assert.equal(result.code, 0, `${event}: ${result.stderr}`);
            const output = JSON.parse(result.stdout);
            if (event === 'PreToolUse') assert.equal(output.decision, 'allow');
            if (event === 'SessionStart') assert.match(output.injectSteps[0].ephemeralMessage, /Task session: app-fixture/);
        }
    });
}

test('app_manifest_leaves_outside_project_tools_to_native_permissions', { skip: process.platform === 'win32', timeout: 20000 }, async t => {
    const f = await fixture(t);
    const payload = { ...f.payload, workspacePaths: [], cwd: '' };
    for (const event of events) {
        const group = manifest['taskix-manager'][event][0];
        const command = (group.hooks?.[0] ?? group).command;
        const result = await f.run(command, payload);
        assert.equal(result.code, 0, `${event}: ${result.stderr}`);
        assert.deepEqual(JSON.parse(result.stdout), event === 'PreToolUse' ? { decision: 'allow' } : {});
    }
    await assert.rejects(readFile(join(f.root, 'calls.jsonl')), { code: 'ENOENT' });
});

test('native_entrypoint_rejects_conflicting_event_sources', { skip: process.platform === 'win32' }, async t => {
    const f = await fixture(t);
    const result = await f.run('node antigravity/hook.mjs PreToolUse', { ...f.payload, hookEventName: 'Stop' });
    assert.equal(result.code, 1);
    assert.match(result.stderr, /Conflicting Antigravity hook event/);
});

test('native_entrypoint_logs_explicit_event_on_invalid_identity', { skip: process.platform === 'win32' }, async t => {
    const f = await fixture(t);
    const result = await f.run('node antigravity/hook.mjs PreToolUse', { ...f.payload, workspacePaths: ['relative'] });
    assert.equal(result.code, 1);
    assert.match(result.stderr, /Invalid Antigravity hook identity/);
    const log = JSON.parse((await readFile(join(f.root, 'state/taskix/hooks.jsonl'), 'utf8')).trim());
    assert.equal(log.event, 'PreToolUse');
});

test('native hook delegates to host permissions when Taskix is offline', { skip: process.platform === 'win32' }, async t => {
    const f = await fixture(t);
    const result = await f.run('node antigravity/hook.mjs PreToolUse', f.payload, { TASKIX_CONFIG: join(f.root, 'offline.toml') });
    assert.equal(result.code, 0);
    assert.deepEqual(JSON.parse(result.stdout), { decision: 'allow' });
    assert.match(result.stderr, /service unavailable/i);
});
