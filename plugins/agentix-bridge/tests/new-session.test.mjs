import test from 'node:test';
import assert from 'node:assert/strict';
import { NativeSessionControl } from '../new-session.mjs';

test('antigravity_new_accepts_the_installed_binary_name', async () => {
    const calls = [];
    const terminal = { inspect: async () => ['1', 'antigravity', '2', '2', '0', '0'], foreground: async () => {},
        sendKey: async key => calls.push(key), sendText: async text => calls.push(text) };
    const control = new NativeSessionControl('antigravity', { resolve: async () => terminal, ready: async () => {} });
    await control.newSession(() => false);
    assert.deepEqual(calls, ['/new', 'Enter']);
});

for (const kind of ['omp', 'claude', 'antigravity']) {
    test(`${kind}: native new validates pane, stops and submits only its fixed command`, async () => {
        const calls = []; let busy = true;
        const terminal = { pane: '%1', inspect: async () => ['1', kind === 'antigravity' ? 'agy' : kind, '0', '0', '0', '0'], foreground: async () => {},
            sendKey: async key => calls.push(["key", key]), sendText: async text => calls.push(["text", text]) };
        const control = new NativeSessionControl(kind, { resolve: async () => terminal, ready: async () => assert.equal(busy, false),
            stop: async () => { calls.push(['stop']); busy = false; } });
        await control.newSession(() => busy);
        assert.deepEqual(calls, [['stop'], ['text', kind === 'claude' ? '/clear' : '/new'], ['key', 'Enter']]);
        terminal.inspect = async () => ['1', 'zsh', '0', '0', '0', '0'];
        await assert.rejects(control.newSession(() => false), /active/);
        assert.equal(calls.length, 3);
    });
}

for (const kind of ['omp', 'claude', 'antigravity']) {
    for (const scenario of ['copy mode', 'dead pane', 'draft', 'foreground changed']) {
        test(`${kind}: native new rejects ${scenario} without submitting input`, async () => {
            const calls = [];
            const terminal = {
                pane: '%1',
                inspect: async () => ['1', kind === 'antigravity' ? 'agy' : kind, '0', '0', scenario === 'copy mode' ? '1' : '0', scenario === 'dead pane' ? '1' : '0'],
                foreground: async () => { if (scenario === 'foreground changed') throw new Error('foreground changed'); },
                sendKey: async key => calls.push(["key", key]), sendText: async text => calls.push(["text", text]),
            };
            const control = new NativeSessionControl(kind, {
                resolve: async () => terminal,
                ready: async () => { if (scenario === 'draft') throw new Error('draft'); },
            });
            await assert.rejects(control.newSession(() => false));
            assert.deepEqual(calls, []);
        });
    }
    test(`${kind}: native new rechecks foreground before pressing Enter`, async () => {
        const calls = []; let foregroundChecks = 0;
        const terminal = {
            pane: '%1', inspect: async () => ['1', kind === 'antigravity' ? 'agy' : kind, '0', '0', '0', '0'],
            foreground: async () => { if (++foregroundChecks === 3) throw new Error('agent exited'); },
            sendKey: async key => calls.push(["key", key]), sendText: async text => calls.push(["text", text]),
        };
        const control = new NativeSessionControl(kind, { resolve: async () => terminal, ready: async () => {} });
        await assert.rejects(control.newSession(() => false), /agent exited/);
        assert.deepEqual(calls, [['text', kind === 'claude' ? '/clear' : '/new']]);
    });
}
