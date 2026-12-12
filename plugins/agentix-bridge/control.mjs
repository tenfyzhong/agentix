import { agentEnvironment } from './environment.mjs';
import net from 'node:net';
import { homedir } from 'node:os';
import { join } from 'node:path';

export function controlConnection(endpoint = agentEnvironment().AGENTIX_CONTROL_ENDPOINT ?? `unix://${join(homedir(), '.local/share/agentix/control.sock')}`) {
    if (endpoint.startsWith('unix://') && endpoint.length > 7) {
        return { path: endpoint.slice(7).replace(/^~(?=\/)/, homedir()) };
    }
    if (endpoint.startsWith('tcp://')) {
        try {
            const url = new URL(endpoint);
            if (url.hostname && Number(url.port) > 0 && !url.username && !url.password
                && !url.pathname && !url.search && !url.hash) {
                return { host: url.hostname.replace(/^\[|\]$/g, ''), port: Number(url.port) };
            }
        } catch { /* Report the same configuration error for all malformed URLs. */ }
    }
    throw new Error('Invalid Agentix control endpoint: expected unix://path or tcp://host:port');
}

// Never wait for a response or retry. A short deadline bounds hook process exit.
function report(params) {
    try {
        const options = controlConnection();
        if (options.host && !['127.0.0.1', '::1', 'localhost'].includes(options.host)) return;
        const socket = net.createConnection(options);
        const deadline = setTimeout(() => socket.destroy(), 25);
        socket.once('close', () => clearTimeout(deadline));
        socket.once('error', () => socket.destroy());
        socket.end(JSON.stringify({ method: 'bridge_latency', params }) + '\n', () => socket.destroy());
    } catch { /* Telemetry must never affect the host. */ }
}

export function timed(agent, operation, handle) {
    return async (...args) => {
        const started = performance.now();
        let success = false;
        try {
            const result = await handle(...args);
            success = !result?.isError;
            return result;
        } finally {
            report({ agent, operation, success, duration_ms: performance.now() - started });
        }
    };
}
