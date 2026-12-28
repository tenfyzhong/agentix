import { decisionConfig, hostEnvironment } from "./decision-provider.mjs";
import { runTaskix, readDecisionFacts, selectedTaskixConfig } from "./taskix-cli.mjs";
import { withDeadline } from "./jev-io.mjs";
import { createHash } from "node:crypto";
import { mkdir, readFile, writeFile, rename, rm, realpath } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { classifyDiscussionTurns, withDecisionMetrics } from "./jev.mjs";
import { assignmentFromPrompt, codexSideConversation, transcriptConversation, recordMessages } from "./conversation.mjs";

export function discussionNotice(turn, { structuredTool = false, explicitIdentity = structuredTool } = {}) {
    const target = '{"title":"delivery title","goal":"acceptance goal","prompt":"current verbatim prompt","job_id":"existing Job only"}';
    const call = structuredTool
        ? `call the Taskix tool with {"method":"conversation.classify","params":${target}}.${explicitIdentity ? " Supply the current session_id, cwd, and turn_id." : ""}`
        : `node ${JSON.stringify(fileURLToPath(import.meta.url))} SESSION_ID, with JSON {"current_turn":TURN_ID,"target":${target}} on stdin.`;
    if (structuredTool) return `Current discussion turn: ${JSON.stringify(turn)}. Use job.begin, job.supplement or job.resume with this turn. Only if selection is unresolved, ${call} Always include the current turn and observed revision.`;
    return `Current discussion turn: ${JSON.stringify(turn)}. Before creating, following up, or continuing a Job, select its related pending turns using the taskix-manager discussion workflow. Decision service first: ${call} This operation only classifies; use its guarded arguments for the actual write. If it returns status=agent, read pending turns and decide their ownership. Always include the current turn.`;
}

// Cache only a turn identity after successful staging, never message contents.
export async function stageTranscript(event, runner, options, directory = join(tmpdir(), `taskix-discussion-${process.getuid?.() ?? "user"}`), captureOptions = {}) {
    if (!event.transcript_path) return;
    const transcript = await realpath(event.transcript_path).catch(() => event.transcript_path);
    const side = captureOptions.structuredTool && await codexSideConversation(transcript, options.session);
    const parentSessionId = side?.parentSessionId;
    const key = createHash("sha256").update(JSON.stringify([selectedTaskixConfig(options.config), options.session, transcript, parentSessionId])).digest("hex");
    const path = join(directory,`${key}.capture.json`);
    let receipt;
    try { receipt = JSON.parse(await readFile(path,"utf8")); } catch {}
    const initial = event.hook_event_name === "PreToolUse";
    if (initial && event.turn_id && receipt?.turn === event.turn_id && receipt.expires > Date.now()) return;
    const capture = await transcriptConversation(event.transcript_path,{currentOnly:true,sessionId:options.session});
    if (!capture.turn_id || !capture.messages.length) return;
    if (side && event.turn_id && event.turn_id !== capture.turn_id) return;
    if (initial && receipt?.turn === capture.turn_id && receipt.expires > Date.now()) return;
    const output = capture.messages.findLast(message => message.role === "assistant");
    if (output && Number.isSafeInteger(event.completed_at_ms)) output.completed_at_ms ??= event.completed_at_ms;
    // Keep worker assignments and their replies outside pending user discussion.
    if (assignmentFromPrompt(capture.messages.find(message => message.role === "user")?.text)) return;
    const input = capture.messages.findLast(message => message.role === "user");
    if (input && Number.isSafeInteger(event.submitted_at_ms)) input.completed_at_ms ??= event.submitted_at_ms;
    await recordMessages(capture.messages,runner,options,undefined,{
        turn_id:capture.turn_id,source:"transcript",
        ...(parentSessionId ? { parent_session_id: parentSessionId } : {}),
    });
    if (initial) {
        await mkdir(directory,{recursive:true,mode:0o700});
        const temporary = `${path}.${process.pid}.tmp`;
        try {
            await writeFile(temporary,JSON.stringify({turn:capture.turn_id,expires:Date.now()+3600000}),{mode:0o600});
            await rename(temporary,path);
        } finally { await rm(temporary,{force:true}); }
        return discussionNotice(capture.turn_id, captureOptions);
    }
}

export async function selectDiscussion(input, options, runner, settings = {}) {
    if (!settings.env && runner === runTaskix) {
        settings = { ...settings, env: await hostEnvironment(options) };
    }
    return withDecisionMetrics("discussion", settings.env, options, settings.telemetry,
        telemetry => selectDiscussionMeasured(input, options, runner, {...settings, telemetry}));
}

async function selectDiscussionMeasured({target,current_turn:currentTurn}, options, runner, settings) {
    if (!target?.title?.trim() || !target?.prompt?.trim() || typeof currentTurn !== "string") return {status:"agent",reason:"missing_target"};
    try {
        return await withDeadline(options.signal, async signal => {
            const scoped = {...options, signal};
            const read = async (method, params) => {
                signal.throwIfAborted();
                const { result } = await readDecisionFacts(method, params, scoped, runner);
                signal.throwIfAborted();
                return result;
            };
            let job;
            if (target.job_id) {
                const record = await read("job.show", { id: target.job_id });
                if (record) {
                    const { id, title, goal, prompt, status, revision, archived_at } = record;
                    job = { id, title, goal, prompt, status, revision, archived_at };
                }
                if (!job || !["ACTIVE","PENDING_REVIEW"].includes(job.status) || job.archived_at) return {status:"agent",reason:"invalid_target"};
            }
            const pending = await read("conversation.list", { limit: 100 });
            let result;
            if (pending?.complete !== true || !Number.isSafeInteger(pending.revision) || !pending.turns?.some(turn=>turn.turn_id===currentTurn)) {
                result = {status:"agent",reason:"incomplete_context"};
            } else if (pending.turns.length === 1) {
                result = {status:"selected",turn_ids:[currentTurn],revision:pending.revision};
            } else if (!decisionConfig(settings.env)) {
                result = {status:"agent",reason:"disabled"};
            } else if (pending.turns.reduce((sum,turn)=>sum+(turn.bytes || 0),0)>24000) {
                result = {status:"agent",reason:"context_too_large"};
            } else {
                const full = await read("conversation.list", { limit: 100, full: true });
                result = full.revision !== pending.revision ? {status:"agent",reason:"candidates_changed"}
                    : await classifyDiscussionTurns({target:job ? {...target,job} : target,pending:full,currentTurn,...settings,signal:scoped.signal});
            }
            if (result.status !== "selected") return {...result,revision:pending?.revision,...(options.rpc ? {read_request:{method:"conversation.list",params:{limit:100}}} : {read_args:["conversation","list","--limit","100"]})};
            // Classification cannot authorize stale draft ownership or a changed Job.
            const fresh = await read("conversation.list", { limit: 1 });
            if (fresh.revision !== result.revision) return {status:"agent",reason:"candidates_changed"};
            if (job) {
                const current = await read("routing.revision", { job_id: job.id });
                if (current?.revision !== job.revision || current.status !== job.status || current.archived_at) return {status:"agent",reason:"target_changed"};
            }
            const fingerprint = !job && createHash("sha256").update(JSON.stringify([target.title,target.goal || "",target.prompt])).digest("hex");
            if (options.rpc) return { ...result, target, job_revision: job?.revision, params: {
                conversation_revision: result.revision,
                ...(job ? { expect_revision: job.revision } : { conversation_target: fingerprint }),
                [job?.status === "ACTIVE" ? "turns" : "conversation_turns"]: result.turn_ids,
            } };
            const flag = job?.status === "ACTIVE" ? "--turn" : "--conversation-turn";
            const targetGuard = !job ? ["--conversation-target",fingerprint] : [];
            return {...result,target,job_revision:job?.revision,
                args:[...targetGuard,"--conversation-revision",String(result.revision),...(job?["--expect-revision",String(job.revision)]:[]),...result.turn_ids.flatMap(id=>[flag,id])]};
        });
    } catch { return {status:"agent",reason:"discussion_unavailable"}; }
}

// Node canonicalizes the module URL, while argv may use a symlinked install path.
// Retain canonical detection on runtimes without import.meta.main.
const main = import.meta.main ?? (process.argv[1] &&
    import.meta.url === pathToFileURL(await realpath(process.argv[1]).catch(() => "")).href);
if (main) {
    try {
        const session = process.argv[2];
        if (!session || process.argv.length !== 3) throw new Error("Session required");
        let input="";
        for await (const chunk of process.stdin) { input+=chunk; if (Buffer.byteLength(input)>1024*1024) throw new Error("Input too large"); }
        const {runTaskix} = await import("./taskix-cli.mjs");
        process.stdout.write(JSON.stringify(await selectDiscussion(JSON.parse(input),{session,cwd:process.cwd()},runTaskix))+"\n");
    } catch { process.stdout.write(JSON.stringify({status:"agent",reason:"invalid_input"})+"\n"); process.exitCode=1; }
}
