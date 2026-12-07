import { randomUUID } from "node:crypto";
import { isAbsolute } from "node:path";
import { Server, StdioServerTransport, ListToolsRequestSchema, CallToolRequestSchema } from "../antigravity/vendor/sdk.mjs";
import { registerExtension } from "../runtime.mjs";
import { parseTaskixArgs, validateManagedOptions } from "../taskix-cli.mjs";

const server = new Server({ name: "taskix-manager", version: "1" }, { capabilities: { tools: {} } });
const instance = randomUUID();
const inputSchema = {
    type: "object",
    properties: {
        args: {
            type: "array", minItems: 1, items: { type: "string" },
            description: "Start with the subcommand, for example ['task', 'list', '--job', 'JOB_ID']. The host reserves --json, --session, --executor, --lease-token, and --actor. Select configuration with TASKIX_CONFIG.",
        },
        cwd: { type: "string", description: "Absolute path of the current project or worktree." },
        session_id: { type: "string", description: "Current Codex session ID from Taskix hook context." },
        turn_id: { type: "string", description: "Current discussion turn ID for conversation classification." },
    },
    required: ["args", "cwd", "session_id"],
    additionalProperties: false,
};

let tool;
registerExtension({ on() {}, registerTool: value => { tool = value; } }, "codex");

server.setRequestHandler(ListToolsRequestSchema, async () => ({
    tools: [{
        name: tool.name,
        description: `${tool.description} In Codex, use this tool for Taskix operations. Provide the current session ID and absolute worktree path with each call.`,
        inputSchema,
    }],
}));
server.setRequestHandler(CallToolRequestSchema, async ({ params }, { requestId, signal }) => {
    try {
        if (params.name !== tool.name) throw new Error("Unknown Taskix tool");
        const { cwd, session_id, turn_id, args } = params.arguments ?? {};
        if (typeof cwd !== "string" || !isAbsolute(cwd) || typeof session_id !== "string" || !session_id.trim())
            throw new Error("Taskix requires the current Codex session ID and an absolute worktree path");
        if (!Array.isArray(args) || !args.length) throw new Error("Taskix requires an argument array");
        const parsed = parseTaskixArgs(args);
        validateManagedOptions(args, parsed);
        if (parsed.options.some(option => option.name === "--config"))
            throw new Error("Select the Taskix configuration with TASKIX_CONFIG in the Codex environment");
        if (args[0] === "conversation" && args[1] === "classify" && (typeof turn_id !== "string" || !turn_id.trim()))
            throw new Error("Conversation classification requires the current discussion turn ID");
        const result = await tool.execute(`${instance}:${requestId}`, { args }, signal, undefined, {
            cwd, turnId: turn_id, sessionManager: { getSessionId: () => session_id },
        });
        return { content: result.content, structuredContent: result.details };
    } catch (error) {
        return { isError: true, content: [{ type: "text", text: error.message }] };
    }
});

await server.connect(new StdioServerTransport());
