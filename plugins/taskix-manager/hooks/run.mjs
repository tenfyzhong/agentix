import { runHook } from "../runtime.mjs";
import { reportHookError } from "./error-log.mjs";
import { isTaskixUnavailable } from "../taskix-cli.mjs";

let event;
try {
    let input = "";
    for await (const chunk of process.stdin) input += chunk;
    event = JSON.parse(input);
    const structuredTool = Boolean(process.env.PLUGIN_ROOT && !process.env.CLAUDE_PLUGIN_ROOT);
    const result = await runHook(event, undefined, { structuredTool });
    // Claude Code treats PreCompact stdout as instructions for its summary.
    if (event.hook_event_name !== "PreCompact") process.stdout.write(`${JSON.stringify(result)}\n`);
} catch (error) {
    if (isTaskixUnavailable(error)) {
        if (event?.hook_event_name !== "PreCompact") process.stdout.write("{}\n");
    } else {
        process.exitCode = 1;
    }
    await reportHookError(error, event);
}
