import { randomUUID } from "node:crypto";
import { isAbsolute } from "node:path";
import { Server, StdioServerTransport, ListToolsRequestSchema, CallToolRequestSchema } from "../antigravity/vendor/sdk.mjs";
import { registerExtension } from "../runtime.mjs";
import { rpcToolSchema } from "../taskix-cli.mjs";
import { codexMcpClient, reportClientLatency } from "../client-latency.mjs";

const server = new Server({ name: "taskix-manager", version: "1" }, { capabilities: { tools: {} } });
const instance = randomUUID();
const inputSchema = {
    type: "object",
    properties: {
        ...rpcToolSchema.properties,
        cwd: { type: "string", description: "Absolute path of the current project or worktree." },
        session_id: { type: "string", description: "Current Codex session ID from Taskix hook context." },
        turn_id: { type: "string", description: "Current discussion turn ID for job.begin, job.supplement, job.resume and conversation.classify." },
    },
    required: [...rpcToolSchema.required, "cwd", "session_id"],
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
    const started = performance.now();
    const { cwd, session_id, turn_id, method, params: fields } = params.arguments ?? {};
    let outcome = "error";
    try {
        if (params.name !== tool.name) throw new Error("Unknown Taskix tool");
        if (typeof cwd !== "string" || !isAbsolute(cwd) || typeof session_id !== "string" || !session_id.trim())
            throw new Error("Taskix requires the current Codex session ID and an absolute worktree path");
        if (!method || Object.hasOwn(params.arguments, "args")) throw new Error("Taskix requires a method and named JSON params");
        if (method === "conversation.classify" && (typeof turn_id !== "string" || !turn_id.trim()))
            throw new Error("Conversation classification requires the current discussion turn ID");
        const result = await tool.execute(`${instance}:${requestId}`, { method, params: fields }, signal, undefined, {
            cwd, turnId: turn_id, sessionManager: { getSessionId: () => session_id },
        });
        outcome = result.details?.ok === false ? "error" : "success";
        return { content: result.content, structuredContent: result.details, isError: outcome === "error" };
    } catch (error) {
        return { isError: true, content: [{ type: "text", text: error.message }] };
    } finally {
        const duration_ms = performance.now() - started;
        if (params.name === tool.name && typeof cwd === "string" && isAbsolute(cwd) && typeof session_id === "string") {
            void codexMcpClient(session_id).then(client =>
                reportClientLatency({ client, activity: "mcp", duration_ms, outcome }, cwd));
        }
    }
});

await server.connect(new StdioServerTransport());
