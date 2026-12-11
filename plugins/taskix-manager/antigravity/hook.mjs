import { createAntigravityHooks } from './runtime.mjs';
import { reportHookError } from '../hooks/error-log.mjs';
import { isTaskixUnavailable } from '../taskix-cli.mjs';

import { hookSample, reportClientLatency } from '../client-latency.mjs';

const started = performance.now();
let event, client;
let outcome = 'success';
try {
    const chunks = []; let bytes = 0;
    for await (const chunk of process.stdin) {
        bytes += chunk.length;
        if (bytes > 8 * 1024 * 1024) throw new Error('Antigravity hook input exceeds 8 MiB');
        chunks.push(chunk);
    }
    event = JSON.parse(Buffer.concat(chunks).toString('utf8'));
    const configuredEvent = process.argv[2];
    if (configuredEvent !== undefined && event.hookEventName !== undefined && event.hookEventName !== configuredEvent) {
        throw new Error('Conflicting Antigravity hook event');
    }
    // Desktop App payloads omit the event name; CLI payloads include it.
    client = configuredEvent && event.hookEventName === undefined ? 'antigravity_app' : undefined;
    event.hookEventName = configuredEvent ?? event.hookEventName;
    const result = await createAntigravityHooks({ client }).handle(event);
    if (result.decision === 'deny') outcome = 'error';
    process.stdout.write(JSON.stringify(result) + '\n');
} catch (error) {
    outcome = 'error';
    if (isTaskixUnavailable(error)) {
        const result = event?.hookEventName === 'PreToolUse' ? { decision: 'allow' } : {};
        process.stdout.write(JSON.stringify(result) + '\n');
    } else {
        process.exitCode = 1;
    }
    await reportHookError(error, event && { hook_event_name: event.hookEventName, session_id: event.conversationId });
} finally {
    const ended = performance.now();
    const cwd = event?.workspacePaths?.[0];
    if (cwd) {
        const at = performance.timeOrigin + (event.hookEventName === 'PreToolUse' ? ended : started);
        await reportClientLatency(hookSample(client, event, ended - started, at, outcome), cwd);
    }
}
