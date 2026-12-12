import test from 'node:test';
import assert from 'node:assert/strict';
import net from 'node:net';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

for (const agent of ['claude', 'antigravity']) {
    test(agent + '_hook_reports_only_elapsed_time_and_outcome', async t => {
        const root = mkdtempSync(join(tmpdir(), 'bridge-latency-'));
        const frames = [];
        const server = net.createServer(socket => {
            socket.on('data', data => frames.push(data));
        });
        t.after(() => rmSync(root, { recursive: true, force: true }));
        server.listen(0, '127.0.0.1');
        await once(server, 'listening');
        const child = spawn(process.execPath, [fileURLToPath(new URL('../' + agent + '/hook.mjs', import.meta.url))], {
            env: { ...process.env, HOME: root, AGENTIX_CONTROL_ENDPOINT: 'tcp://127.0.0.1:' + server.address().port },
        });
        child.stdin.end('private_invalid_json');
        const [code] = await once(child, 'exit');
        await new Promise(resolve => server.close(resolve));
        assert.equal(code, 0);
        assert.equal(frames.length > 0, true);
        const frame = JSON.parse(Buffer.concat(frames).toString());
        assert.ok(frame.params.duration_ms >= 0);
        assert.deepEqual(frame, { method: 'bridge_latency', params: {
            agent, operation: 'hook', success: false, duration_ms: frame.params.duration_ms,
        } });
    });
}
