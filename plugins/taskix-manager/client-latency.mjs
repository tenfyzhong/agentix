import { createHash } from "node:crypto";
import { homedir } from "node:os";
import { join } from "node:path";
import { selectedTaskixConfig } from "./taskix-cli.mjs";
import { requestTaskix } from "./obsidian/taskix-sync/service-client.cjs";

export function codexClient(originator) {
    if (originator === "Codex Desktop") return "codex_app";
    if (["codex-tui", "codex_cli_rs", "codex_exec"].includes(originator)) return "codex_cli";
}

export async function codexMcpClient(sessionId) {
    if (!sessionId) return;
    try {
        const { DatabaseSync } = await import("node:sqlite");
        const root = process.env.CODEX_SQLITE_HOME || process.env.CODEX_HOME || join(homedir(), ".codex");
        const db = new DatabaseSync(join(root, "state_5.sqlite"), { readOnly: true });
        try {
            return codexClient(db.prepare("SELECT originator FROM threads WHERE id = ?").get(sessionId)?.originator);
        } finally {
            db.close();
        }
    } catch {
        // The native catalog can be absent, locked, or use an unsupported schema.
    }
}

const skillPath = /(?:^|[/\\])taskix-manager[/\\](?:SKILL\.md|references[/\\](?:workflow|commands)\.md)$/u;
const toolHooks = new Set(["PreToolUse", "PostToolUse"]);
const promptHooks = new Set(["UserPromptSubmit", "PreInvocation"]);

function readsSkill(command) {
    if (typeof command !== "string" || command.length > 4096 || /[\n\r;&|<>$\x60*?]/u.test(command)) return false;
    const parts = command.match(/"[^"]*"|'[^']*'|[^\s"']+/gu) ?? [];
    if (!["cat", "head", "tail", "sed", "nl", "bat"].includes(parts[0])) return false;
    const args = parts.slice(1).map(arg => arg.replace(/^(['"])(.*)\1$/u, "$2"));
    // Restrict this to a single read, with ordinary line selection flags.
    const paths = args.filter(arg => !/^(?:--?[\w-]+|\d+|\d+(?:,\d+)?p)$/u.test(arg));
    return paths.length > 0 && paths.every(path => skillPath.test(path));
}

export function hookSample(client, event, duration, at, outcome) {
    if (!client || !event) return;
    const antigravity = client === "antigravity_app";
    const name = antigravity ? event.hookEventName : event.hook_event_name;
    if (!name) return;
    const activity = promptHooks.has(name) ? "hook_prompt" : toolHooks.has(name) ? "hook_tool" : "hook_session";
    const sample = { client, activity, duration_ms: duration, outcome };
    if (!toolHooks.has(name) || outcome !== "success") return sample;

    const session = antigravity ? event.conversationId : event.session_id;
    const call = antigravity ? event.toolCall?.id : event.tool_use_id;
    if (typeof session !== "string" || typeof call !== "string" || !session || !call) return sample;
    const before = name === "PreToolUse";
    // Post hooks use the already-classified start. Some hosts omit tool input on completion.
    if (before) {
        const tool = antigravity ? event.toolCall?.name : event.tool_name;
        const args = antigravity ? event.toolCall?.args : event.tool_input;
        const path = tool === "read_file" ? args?.Path : tool === "view_file" ? args?.AbsolutePath : undefined;
        const read = antigravity
            ? (typeof path === "string" && skillPath.test(path)) || (tool === "run_command" && readsSkill(args?.CommandLine))
            : tool === "Bash" && readsSkill(args?.command);
        if (!read) return sample;
    }
    const key = createHash("sha256").update(JSON.stringify([session, call])).digest("hex");
    sample.skill = { phase: before ? "start" : "end", key, at_ms: at,
        outcome: antigravity && event.error ? "error" : "success" };
    return sample;
}

export async function reportClientLatency(sample, cwd) {
    if (!sample?.client) return;
    await requestTaskix({ op: "client_latency", sample }, {
        config: selectedTaskixConfig(), cwd, timeout: 25,
    }).catch(() => {});
}
