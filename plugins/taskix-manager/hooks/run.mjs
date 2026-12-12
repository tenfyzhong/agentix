import { runHook } from "../runtime.mjs";
import { reportHookError } from "./error-log.mjs";
import { isTaskixUnavailable } from "../taskix-cli.mjs";

import { codexSessionMetadata } from "../conversation.mjs";
import { codexClient, hookSample, reportClientLatency } from "../client-latency.mjs";

const started = performance.now();
const structuredTool = process.argv[1] === "--codex";
let event;
let outcome = "success";
try {
    let input = "";
    for await (const chunk of process.stdin) input += chunk;
    event = JSON.parse(input);
    const result = await runHook(event, undefined, { structuredTool });
    // Claude Code treats PreCompact stdout as instructions for its summary.
    if (event.hook_event_name !== "PreCompact") process.stdout.write(`${JSON.stringify(result)}\n`);
} catch (error) {
    outcome = "error";
    if (isTaskixUnavailable(error)) {
        if (event?.hook_event_name !== "PreCompact") process.stdout.write("{}\n");
    } else {
        process.exitCode = 1;
    }
    await reportHookError(error, event);
} finally {
    const ended = performance.now();
    if (structuredTool && event?.session_id) {
        const metadata = await codexSessionMetadata(event.transcript_path, event.session_id);
        const client = codexClient(metadata?.originator);
        const at = performance.timeOrigin + (event.hook_event_name === "PreToolUse" ? ended : started);
        await reportClientLatency(hookSample(client, event, ended - started, at, outcome), event.cwd);
    }
}
