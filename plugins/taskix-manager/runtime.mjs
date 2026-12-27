import { taskEnvironment } from "./environment.mjs";
import { decisionConfigured, hostEnvironment, settingsEnvironment } from "./decision-provider.mjs";
import { memoryContext } from "./memory.mjs";
import { withDeadline } from "./jev-io.mjs";
import { assessLifecycle, lifecycleNotice } from "./lifecycle.mjs";
import { randomUUID } from "node:crypto";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { stageTranscript, discussionNotice, selectDiscussion } from "./discussion.mjs";
import { assignmentFromPrompt, visibleMessage, transcriptConversation, recordMessages, codexSideConversation } from "./conversation.mjs";
import { routePrompt, withJevMetrics } from "./jev.mjs";
import { routingReceipt } from "./routing-state.mjs";
import { runTaskix, runRpc, rpcToolSchema, batchHint, nativeWorkflowHint, HOOK_IPC_TIMEOUT_MS, isTaskixUnavailable, parseTaskixArgs, validateManagedOptions, selectedTaskixConfig } from "./taskix-cli.mjs";
import { agentFallback } from "./routing-context.mjs";
export { buildArgs, runTaskix } from "./taskix-cli.mjs";

const writeActions = new Set([
    "attach", "add", "create", "update", "register", "mv", "merge", "revise",
    "claim", "claim-next", "set-status", "start", "done", "cancel", "retry",
    "reopen", "block", "wait", "fail", "release", "archive", "unarchive",
    "submit", "approve", "complete", "reject", "followup", "delete", "depend",
    "undepend",
]);

const intakeMethods = new Set(["job.begin", "job.supplement", "job.resume"]);
const workflowMethods = new Set([...intakeMethods, "task.accept", "task.launch", "task.finish", "task.pause"]);
const classifiers = new Set(["lifecycle.classify", "conversation.classify"]);
// Keep unknown methods, implicit registration, sync and lifecycle changes as barriers.
const batchReads = new Set([
    "project.show", "project.list", "job.show", "job.list", "task.show", "task.list",
    "plan.show", "issue.show", "issue.list", "milestone.show", "milestone.list",
    "conversation.show", "conversation.list", "event.list",
]);
const readConcurrency = 4;

function validateNativeCall({ method, params, args }) {
    if (method === "session.prepare" || method === "session.touch") throw new Error("Session maintenance is host-managed");
    if (method === "task.add-many") throw new Error("Use batch for grouped task additions");
    if (typeof method !== "string" || !/^[a-z][a-z-]*(?:\.[a-z][a-z-]*)*$/.test(method)
        || !params || typeof params !== "object" || Array.isArray(params) || args !== undefined)
        throw new Error("Taskix requires a method and named JSON params");
    for (const key of ["config", "session", "executor", "lease_token", "actor", "json", "offline"]) {
        if (Object.hasOwn(params, key)) throw new Error(`Parameter managed by the host: ${key}`);
    }
}

// Only substitute explicit ID references in parameter values and ID lists.
// Never interpolate authored text or expose arbitrary fields from a response.
function batchParams(params, index, lookup) {
    function resolveId(value) {
        if (Array.isArray(value)) return value.map(resolveId);
        if (!value || typeof value !== "object" || !Object.hasOwn(value, "$id")) return value;
        const ref = value.$id;
        if (Object.keys(value).length !== 1 || !Number.isInteger(ref) || ref < 0 || ref >= index)
            throw new Error(`Invalid batch ID reference at index ${index}`);
        return lookup(ref);
    }
    return Object.fromEntries(Object.entries(params).map(([key, value]) => [key, resolveId(value)]));
}

function validateBatch(params) {
    const { calls } = params;
    if (Object.keys(params).length !== 1 || !Array.isArray(calls) || !calls.length || calls.length > 32)
        throw new Error("Taskix batch requires 1 to 32 calls");
    // Reject malformed envelopes before committing any earlier writes.
    return calls.map((call, index) => {
        if (!call || Object.keys(call).some(key => key !== "method" && key !== "params")
            || call.method === "batch" || workflowMethods.has(call.method) || classifiers.has(call.method))
            throw new Error(`Invalid batch call at index ${index}. Use a single service method and params.`);
        validateNativeCall(call);
        let lastRef = -1;
        batchParams(call.params, index, ref => { lastRef = Math.max(lastRef, ref); });
        return { ...call, lastRef };
    });
}

function siblingAdditions(calls, start, resolve) {
    const items = [];
    for (let i = start; i < calls.length; i++) {
        const { method, params, lastRef } = calls[i];
        if (method !== "task.add" || lastRef >= start || params.dependencies?.length) break;
        // A bad later reference must not prevent an earlier write from running.
        let fields;
        try { fields = resolve(i); } catch { break; }
        if (typeof fields.job !== "string" || (items.length && fields.job !== items[0].job)) break;
        items.push(fields);
    }
    return items;
}

function batchFailure(result, method, error) {
    return {
        ok: false, result,
        error: { index: result.length, method, message: error?.message ?? String(error), code: error?.code },
    };
}

async function runBatch(params, signal, execute, addMany) {
    const calls = validateBatch(params);
    const result = [];
    const resolve = index => batchParams(calls[index].params, index, ref => {
        const id = result[ref].result?.id;
        if (typeof id !== "string" || !id) throw new Error(`Batch result ${ref} has no ID`);
        return id;
    });
    const failure = error => batchFailure(result, calls[result.length].method, error);
    let canGroup = true;
    while (result.length < calls.length) {
        const start = result.length;
        const { method } = calls[start];
        try {
            signal?.throwIfAborted();
            if (canGroup && method === "task.add") {
                const items = siblingAdditions(calls, start, resolve);
                if (items.length > 1) {
                    let group;
                    try {
                        group = await addMany(start, items);
                    } catch (error) {
                        // Only decode failures guarantee that no write was dispatched.
                        if (![-32601, -32602].includes(error.code)) throw error;
                        canGroup = false;
                        continue;
                    }
                    if (!Array.isArray(group?.items) || (group.error
                        ? group.items.length >= items.length : group.items.length !== items.length))
                        throw new Error("Invalid task.add-many response");
                    result.push(...group.items);
                    if (group.error) return failure(group.error);
                    continue;
                }
            }
            let end = start + 1;
            if (batchReads.has(method)) {
                while (end < calls.length && end - start < readConcurrency &&
                    batchReads.has(calls[end].method) && calls[end].lastRef < start) end++;
            }
            // Drain the entire read window, then expose only the ordered successful prefix.
            const replies = await Promise.allSettled(calls.slice(start, end).map(async (call, offset) => {
                signal?.throwIfAborted();
                const index = start + offset;
                return execute(index, { method: call.method, params: resolve(index) });
            }));
            for (const reply of replies) {
                if (reply.status === "rejected") return failure(reply.reason);
                if (reply.value.ok === false) return failure(reply.value.error);
                result.push(reply.value);
            }
        } catch (error) {
            return failure(error);
        }
    }
    return { ok: true, result };
}

function validateLegacyBegin(params) {
    const { job, task } = params;
    validateNativeCall({ method: "job.create", params: job });
    validateNativeCall({ method: "task.add", params: task });
    const nonempty = value => typeof value === "string" && value.trim().length > 0;
    if (Object.keys(params).length !== 2 || !nonempty(job.title) || !nonempty(job.prompt)
        || !Array.isArray(job.conversation_turns) || !job.conversation_turns.length
        || !job.conversation_turns.every(nonempty) || !Number.isSafeInteger(job.conversation_revision)
        || Object.hasOwn(job, "idempotency_key"))
        throw new Error("job.begin requires job with title, prompt, conversation_turns and conversation_revision, and a task. The host supplies write keys.");
    if (Object.keys(task).some(key => key !== "title" && key !== "name")
        || !nonempty(task.title) || (task.name !== undefined && !nonempty(task.name)))
        throw new Error("job.begin requires one independent task with a title and optional name");

}

async function beginJob(params, signal, execute) {
    validateLegacyBegin(params);
    const { job, task } = params;
    const batch = await runBatch({ calls: [
        { method: "job.create", params: job },
        { method: "task.add", params: { ...task, job: { $id: 0 } } },
        { method: "task.show", params: { id: { $id: 1 } } },
        { method: "task.list", params: { job: { $id: 0 }, ready: true } },
    ] }, signal, execute);
    if (!batch.ok) return batch;
    const [created, added, shown, ready] = batch.result.map(reply => reply.result);
    const matches = entry => entry?.id === added.id && entry.job_id === created.id
        && entry.revision === added.revision && entry.status === "TODO"
        && Array.isArray(entry.dependencies) && entry.dependencies.length === 0;
    try {
        signal?.throwIfAborted();
        if (!Number.isSafeInteger(added.revision) || !matches(added) || !matches(shown)
            || !Array.isArray(ready) || !ready.some(matches))
            throw new Error("Task changed or is not ready. Inspect the existing Job and Task before claiming.");
        const claim = await execute(batch.result.length, {
            method: "task.claim", params: { id: shown.id, expect_revision: shown.revision },
        });
        if (claim.ok === false) return batchFailure(batch.result, "task.claim", claim.error);
        const pending = [...batch.result, claim].map(reply => reply.projection_pending).filter(Boolean);
        return {
            ok: true, result: { job: created, task: claim.result },
            ...(pending.length ? { projection_pending: pending } : {}),
        };
    } catch (error) {
        return batchFailure(batch.result, "task.claim", error);
    }
}

function skillContext(context, env = taskEnvironment()) {
    return {
        ...context,
        task_language: env.TASKIX_LANG?.trim() || "en",
    };
}

function requestHint(native, method, params) {
    if (native) return JSON.stringify({ method, params });
    const args = method.split(".");
    for (const [name, value] of Object.entries(params)) {
        if (name !== "id") args.push("--" + name.replaceAll("_", "-"));
        if (value !== true) args.push(String(value));
    }
    return args.join(" ");
}

function workflowContext(context, native) {
    const supplement = native
        ? 'job.supplement with job_id, expect_job_revision, verbatim prompt, tasks and claim. It returns the same Job to ACTIVE and adds new Tasks with all old dependencies'
        : `${requestHint(false,"job.followup",{id:"JOB_ID",prompt:"ORIGINAL_TEXT"})} with the current executor/session before delivery work. This returns the same Job to ACTIVE. Add new Tasks, retaining all old Tasks as dependencies`;
    const ownership = `Resolve whether the prompt continues an existing delivery before creating a new Job or choosing its review policy. Git or gh delivery requests such as git commit, git push, gh pr create, and gh pr edit are supplements when they concern a PENDING_REVIEW Job's changes, even when the prompt only says commit or create a PR. Inspect context.previous_job and the conversation/worktree evidence; if no candidate is exposed, inspect this Project's Jobs with ${requestHint(native,"job.list",{pending_review:true})} and confirm which delivery the user means. Do not select a Job from tool names alone. For a related pending delivery, run ${supplement}. Preserve the original prompt. Do not create a separate operational Job for that supplement. Independent requests and requests after COMPLETED get new Jobs; do not reopen a Job merely because another prompt arrived.`;
    const policy = `Resolve current Job ownership first. Preserve its existing single Issue association; do not replace it from keyword similarity. Otherwise compare the current actionable request semantically against context.issue_candidates (same-Project TODO/ACTIVE summaries), selecting at most one Issue. An explicit requested_issue_id has priority; a conflicting owned Job requires reassessment. Before linking, run ${native ? "issue.inspect with id" : "obsidian sync ISSUE_ID then issue show ISSUE_ID"} and read its full requirement, acceptance criteria and Milestone goal. Pass ${native ? "the issue, numeric issue_revision and issue_content_hash fields" : "--issue ISSUE_ID --issue-revision REVISION --issue-content-hash HASH"} on job create/update/followup and the Job ${native ? "expect_revision" : "--expect-revision"} for an existing Job. Ambiguous or incomplete evidence needs main-Agent investigation, without a classification subagent. No match means an independent Job. Linking or planning does not start the Issue; the first successful task start activates TODO atomically. Job completion never approves the Issue; submit it separately when all related Jobs are terminal, and leave human Issue acceptance separate.\nFor independent investigation-only, document-only, or simple Git operation Jobs, set ${native ? "review_policy to none" : "--review-policy none"} so finished work completes directly. Review policy applies to the whole Job, including prior implementation and supplements. Do not downgrade required review merely because the latest Task only commits, pushes, or creates/updates a PR. Keep required review for code changes or mixed implementation Jobs.`;
    const candidate = context?.previous_job?.status === "PENDING_REVIEW"
        ? "The previous Job is pending review. "
        : "";
    return candidate + ownership + "\n" + policy;
}

function cancellationContext(context) {
    const entries = (context?.issue_cancellations || []).filter(
        (entry) => !context.job_id || entry.job_id === context.job_id,
    );
    if (!entries.length) return undefined;
    return `Human Issue work has been cancelled. Stop work on these Jobs at the next safe boundary, preserve completed results, and do not retry stale writes or roll back changes automatically. Inspect taskix context before selecting other work.\nCancellation facts: ${JSON.stringify(entries.map(entry => ({ id: entry.id, job_id: entry.job_id })))}`;
}

function assignmentContext({ job_id, task_id }, { structuredTool, explicitIdentity = structuredTool, session, cwd }) {
    const request = JSON.stringify({ method: "job.status", params: { job_id } });
    let tool;
    if (structuredTool) {
        tool = "Use the Taskix tool.";
        if (explicitIdentity) tool += ` Supply session_id ${JSON.stringify(session)} and cwd ${JSON.stringify(cwd)}.`;
    } else {
        const helper = fileURLToPath(new URL("./hooks/assignment.mjs", import.meta.url));
        const argument = value => "'" + String(value).replaceAll("'", "'\\''") + "'";
        tool = `Run node ${argument(helper)} --session ${argument(session)} with each request as JSON on stdin.`;
    }
    return `Taskix assignment for Job ${job_id} and Task ${task_id}. Verify a trusted delegation or explicit user instruction before acting. ${tool} Read ${request}. For the ready TODO Task in this ACTIVE Job, use task.accept with both IDs, expect_job_revision and expect_task_revision. If only a sibling changed the Job revision, refresh status and retry once for the same Task with both guards. Otherwise stop on conflicts. Review the Plan before task.launch. Verify before task.finish and include evidence and result {summary,commits?,artifacts?}.`;
}

function deferPrompt(context, routed, routing) {
    if (routing.telemetry) routing.telemetry.outcome = { action: "agent", reason: routed.decision.reason };
    return agentFallback(skillContext(context, routing.env), routed, routing.structuredTool,
        routing.structuredTool ? nativeWorkflowHint + " " : "");
}

async function promptContext(prompt, context, options, runner, routing, history = []) {
    const routed = await routePrompt({ prompt, context, options, runner, history, ...routing });
    if (!routed) {
        const guidance = workflowContext(context, routing.structuredTool);
        return [routing.structuredTool && nativeWorkflowHint, guidance, JSON.stringify(skillContext(context, routing.env))]
            .filter(Boolean).join("\n");
    }
    if (routed.decision.action === "agent") return deferPrompt(context, routed, routing);
    const { action, job_id: jobId, issue_id: issueId } = routed.decision;
    const native = routing.structuredTool;
    const guarded = (method, revision) => requestHint(native, method, { id: jobId, expect_revision: revision });
    const instruction = {
        followup: native ? `Use job.supplement for ${jobId} with expect_job_revision ${routed.context.job?.revision}, the verbatim prompt, tasks and claim. Preserve required review.` : `Run ${guarded("job.followup", routed.context.job?.revision)} with the verbatim current prompt and current executor/session before adding Tasks. Preserve original Prompt, old Task dependencies and required review.`,
        resume: native ? `Use job.resume for ACTIVE Job ${jobId} with expect_job_revision ${routed.context.job?.revision} and the selected task_id. Resolve recovery decisions first.` : `Continue ACTIVE Job ${jobId}; inspect its Tasks and reclaim the waiting Task as appropriate. Do not use job followup for ACTIVE Jobs.`,
        new_job: "Create a new Job for this requirement; preserve the verbatim prompt. Review policy: required for code/mixed work, none for independent investigation/docs/operations.",
        approve: `The user accepts delivery. Run ${guarded("job.approve", routed.decision.job_revision)}; this records the user decision, not agent self-approval.`,
        reject: `The user rejects delivery. Run ${guarded("job.reject", routed.decision.job_revision)} with a concrete ${native ? "reason" : "--reason"} from the user request. Preserve completed Tasks.`,
        cancel: `The user abandons this Job. Run ${guarded("job.cancel", routed.decision.job_revision)}. Preserve completed results; do not roll back changes automatically.`,
        task_action: `Resolve the exact Task in Job ${jobId} and call the lifecycle recovery helper before retry, reopen, cancel or release. Do not reopen the whole Job as a followup merely for this operation.`,
        discussion: `${jobId ? `Discussion about Job ${jobId}. ` : ""}Answer the user; this prompt does not request a Job lifecycle change.`,
    }[action];
    const policy = routed.decision.review_policy ? ` Review policy: ${routed.decision.review_policy}. Pass ${native ? "review_policy" : "--review-policy"} ${routed.decision.review_policy} on creation; for existing Jobs preserve required or upgrade none to required with job update and its current ${native ? "expect_revision" : "--expect-revision"} before implementation.` : "";
    const issue = issueId ? ` Preserve or associate this single Issue: ${native ? JSON.stringify({issue:issueId, issue_revision:routed.decision.issue_revision, issue_content_hash:routed.decision.issue_content_hash}) : `--issue ${issueId} --issue-revision ${routed.decision.issue_revision} --issue-content-hash ${routed.decision.issue_content_hash}`}. Use the current Job ${native ? "expect_revision" : "--expect-revision"} for an existing Job. Its complete document was reread; if evidence changes, reread before writing. The first successful task start activates a TODO Issue; Job completion does not complete it.` : "";
    const hint = native && action !== "discussion" ? ` ${["new_job", "resume", "followup"].includes(action) ? nativeWorkflowHint : batchHint}` : "";
    return `Taskix route: ${action}. ${instruction}${policy}${issue}${hint} Context excerpts are bounded; use job/task show for full details when needed. Use the taskix-manager skill when executing tracked work. If new evidence contradicts this route, inspect taskix context before any write.\n${JSON.stringify(skillContext(routed.context, routing.env))}`;
}

async function preparePrompt(prompt, options, runner, routing, history = [], event) {
    return withJevMetrics(routing.env, { ...options, turn_id: event?.turn_id }, telemetry => prepareMeasuredPrompt(prompt, options, runner, { ...routing, telemetry }, history, event));
}

async function prepareMeasuredPrompt(prompt, options, runner, routing, history = [], event) {
    let context = {}, ready = false;
    try {
        const content = await withDeadline(options.signal, async signal => {
            const scoped = { ...options, signal };
            const checkedRunner = async (args, opts) => {
                signal.throwIfAborted();
                const result = await runner(args, opts);
                signal.throwIfAborted();
                return result;
            };
            if (event) {
                await routingReceipt(event, "clear", routing.cacheDir);
            }
            context = routing.preparedContext ?? (await checkedRunner(["routing", "snapshot"], scoped)).result;
            // IM execution cards carry one explicit Issue at the start of the prompt.
            const requestedIssue = /^Taskix Issue request: (issue_[A-Za-z0-9_-]{1,120})\r?(?:\n|$)/.exec(prompt || "");
            if (requestedIssue) {
                const requestedJob = /^Continue ACTIVE Job (job_[A-Za-z0-9_-]{1,120}) for this Issue\./.exec(prompt.slice(requestedIssue[0].length));
                context = { ...context, requested_issue_id: requestedIssue[1], ...(requestedJob ? { requested_job_id: requestedJob[1] } : {}) };
            }
            ready = true;
            if (routing.telemetry) routing.telemetry.project_id = context.project_id;
            if (event?.transcript_path) {
                try { history = (await transcriptConversation(event.transcript_path, { maxBytes: 256 * 1024, recentTurns: 8, signal, sessionId: options.session })).messages; }
                catch { return deferPrompt(context, { decision: { reason: "history_unavailable" } }, routing); }
            }
            signal.throwIfAborted();
            return promptContext(prompt, context, scoped, checkedRunner, routing, history);
        });
        return { content, context, ready };
    } catch (error) {
        if (isTaskixUnavailable(error)) throw error;
        return { content: deferPrompt(context, { decision: { reason: "preparation_unavailable" } }, routing), context, ready };
    }
}

export async function trackingEnabled(options, runner = runTaskix) {
    const result = await runner(["project", "check"], options);
    return result.result?.tracking?.enabled !== false;
}

export async function runHook(event, runner = runTaskix, routing = {}) {
    if (event.hook_event_name === "Stop" && event.willContinue !== true) event = { ...event, completed_at_ms: Date.now() };
    if (!event.session_id) throw new Error("Hook requires session_id");
    if (event.hook_event_name === "PostToolUseFailure" && event.is_interrupt !== true)
        return {};
    const options = { cwd: event.cwd, session: event.session_id,
        ...(runner === runTaskix ? { timeout: HOOK_IPC_TIMEOUT_MS } : {}) };
    const sideConversation = routing.structuredTool &&
        await codexSideConversation(event.transcript_path, event.session_id);
    if (sideConversation) {
        const hookEventName = event.hook_event_name;
        if (sideConversation.parentSessionId &&
            ["UserPromptSubmit", "PreToolUse", "Stop", "PreCompact", "Interrupt", "PostToolUseFailure", "SessionEnd"].includes(hookEventName) &&
            await trackingEnabled(options, runner)) {
            await stageTranscript(event, runner, { ...options, executor: `agent:codex:${event.session_id}` },
                routing.cacheDir, sideConversation);
        }
        if (hookEventName === "SessionStart" || hookEventName === "UserPromptSubmit") {
            return { hookSpecificOutput: { hookEventName, additionalContext:
                "This is a Codex side conversation. Answer the side question directly without invoking Taskix or continuing a Job from the parent conversation.",
            } };
        }
        return {};
    }
    if (event.hook_event_name === "PreCompact") {
        if (await trackingEnabled(options, runner)) {
            try {
                await stageTranscript(event, runner, options, routing.cacheDir);
            } finally {
                await runner(["hook", "pre-compact"], options);
            }
        }
        return {};
    }
    const operation =
        event.hook_event_name === "SessionStart"
            ? "session-start"
            : event.hook_event_name === "SessionEnd"
              ? "session-end"
              : ["Interrupt", "PostToolUseFailure"].includes(event.hook_event_name)
                ? "interrupt"
                : "heartbeat";
    const assignment = event.hook_event_name === "UserPromptSubmit" && assignmentFromPrompt(event.prompt);
    let maintenance;
    if (runner === runTaskix && ["UserPromptSubmit", "PreToolUse", "PostToolUse"].includes(event.hook_event_name)) {
        const method = event.hook_event_name === "UserPromptSubmit" && !assignment ? "session.prepare" : "session.touch";
        try {
            maintenance = (await runRpc(method, {}, { ...options, executor: "agent:hook:" + event.session_id })).result;
            if (!maintenance.tracking.enabled) return {};
            event = { ...event, project_id: maintenance.project_id, generation: maintenance.generation };
            routing = { ...routing, env: routing.env ?? settingsEnvironment(maintenance.settings), preparedContext: maintenance.context };
        } catch (error) {
            if (error.code !== -32601) throw error;
        }
    }
    if (!maintenance && !await trackingEnabled(options, runner)) {
        // Preserve lifecycle maintenance for pre-existing leases, without intake.
        await runner(["hook", operation], options);
        return {};
    }
    if (assignment) {
        await routingReceipt(event, "clear", routing.cacheDir);
        if (event.turn_id) await routingReceipt(event, "write", routing.cacheDir, { assignment: true });
        const notice = cancellationContext({ ...maintenance, job_id: assignment.job_id });
        return { hookSpecificOutput: {
            hookEventName: "UserPromptSubmit",
            additionalContext: [notice, assignmentContext(assignment, { ...routing, session: event.session_id, cwd: event.cwd })].filter(Boolean).join("\n"),
        } };
    }
    if (runner === runTaskix && !routing.env && ["SessionStart", "UserPromptSubmit", "PreToolUse", "PostToolUse"].includes(event.hook_event_name))
        routing = { ...routing, env: await hostEnvironment(options) };
    const enabled = decisionConfigured(routing.env);
    const reuseRoute = enabled || Boolean(maintenance && event.turn_id);
    if (event.hook_event_name === "UserPromptSubmit") {
        const memory = memoryContext(event.prompt, event.turn_id, options, runner, { ...routing, requireEnabled: true });
        if (!enabled && !event.prompt?.trim()) {
            const content = await memory;
            return content ? { hookSpecificOutput: { hookEventName: "UserPromptSubmit", additionalContext: content } } : {};
        }
        const prepared = await preparePrompt(event.prompt, options, runner, routing, [], enabled ? event : undefined);
        if (reuseRoute && prepared.ready) await routingReceipt(event, "write", routing.cacheDir);
        const notice = cancellationContext(prepared.context);
        return { hookSpecificOutput: { hookEventName: "UserPromptSubmit", additionalContext: `${notice ? notice + "\n" : ""}${[prepared.content, await memory].filter(Boolean).join("\n")}` } };
    }
    if (["SessionStart", "SessionEnd", "Interrupt", "PostToolUseFailure", "Stop", "UserPromptSubmit"].includes(event.hook_event_name))
        await routingReceipt(event, "clear", routing.cacheDir);
    if (operation === "session-end") {
        // Collect the final visible reply before publishing the session's staged turns.
        try {
            await stageTranscript(event, runner, options, routing.cacheDir);
        } finally {
            await runner(["hook", operation], options);
        }
        return {};
    }
    const heartbeat = maintenance ? { result: maintenance } : await runner(["hook", operation], options);
    let discussion;
    if (["PreToolUse", "Stop", "Interrupt", "PostToolUseFailure"].includes(event.hook_event_name)) {
        discussion = await stageTranscript(event, runner, options, routing.cacheDir, routing);
    }
    if (operation === "session-start") {
        const toolHint = routing.structuredTool ? ` Use the Taskix MCP tool for Taskix operations. ${nativeWorkflowHint}` : "";
        if (enabled) return { hookSpecificOutput: { hookEventName: "SessionStart", additionalContext: `Task session: ${event.session_id}. Taskix routes each prompt before execution. Use taskix-manager for tracked work.${toolHint} ${lifecycleNotice(routing)}` } };
        const context = await runner(["context"], options);
        return {
            hookSpecificOutput: {
                hookEventName: "SessionStart",
                additionalContext: `Task session: ${event.session_id}. Use the taskix-manager skill for tracked work.${toolHint}\n${workflowContext(context.result, routing.structuredTool)}\n${JSON.stringify(skillContext(context.result, routing.env))}`,
            },
        };
    }
    if (["PreToolUse", "PostToolUse"].includes(event.hook_event_name)) {
        // A receipt suppresses discovery, never the live lease/cancellation heartbeat.
        const routed = (reuseRoute || event.turn_id) &&
            await routingReceipt(event, "read", routing.cacheDir, { assignment: !reuseRoute });
        if (routed &&
            Array.isArray(heartbeat?.result?.issue_cancellations)) {
            const notice = [cancellationContext(heartbeat.result), discussion].filter(Boolean).join("\n");
            return notice ? { hookSpecificOutput: {
                hookEventName: event.hook_event_name, additionalContext: notice,
            } } : {};
        }
        const context = await runner(["context"], options);
        const notice = [discussion, cancellationContext(context.result) ||
            (event.hook_event_name === "PreToolUse" && !routed && (context.result.previous_job?.status === "PENDING_REVIEW" || context.result.issue_candidates?.length)
                ? `${workflowContext(context.result, routing.structuredTool)}\n${JSON.stringify(skillContext(context.result, routing.env))}`
                : undefined)].filter(Boolean).join("\n");
        if (notice)
            return {
                hookSpecificOutput: {
                    hookEventName: event.hook_event_name,
                    additionalContext: notice,
                },
            };
    }
    return {};
}

export function registerExtension(
    api,
    host,
    commandRunner = runTaskix,
    timers = globalThis,
    parameters = rpcToolSchema,
    routing = {},
    rpcRunner = runRpc,
) {
    let active;
    const runner = (args, options) => commandRunner(args, commandRunner === runTaskix
        ? { ...options, timeout: HOOK_IPC_TIMEOUT_MS } : options);
    const allowUnavailable = async (ctx, operation) => {
        try {
            return await operation();
        } catch (error) {
            if (!isTaskixUnavailable(error)) throw error;
            ctx.ui?.notify?.("Taskix hook skipped because the service is unavailable", "warning");
        }
    };
    const onHook = (name, handler) => api.on(name, (event, ctx) =>
        allowUnavailable(ctx, () => handler(event, ctx)));
    // Same-process bridge integration shares native turn IDs without an IPC dependency.
    const turnRegistry = routing.turnRegistry ?? (globalThis[Symbol.for("agentix.discussion.turns")] ??= new Map());
    // Retries of one host call must retain the original authorization input,
    // even when the first attempt committed and released the current lease.
    const requestTokens = new Map();
    const leases = new Map();
    const remember = (map, key, value) => {
        map.set(key, value);
        if (map.size > 512) map.delete(map.keys().next().value);
    };
    async function workflow(callId, { method, params }, options, ctx, executeStep) {
        const { idempotency_key: explicit, ...fields } = params;
        const key = explicit ?? writeKey(options.session, callId);
        const intake = intakeMethods.has(method);
        const accept = method === "task.accept";
        const turnId = intake ? stateFor(ctx)?.turn ?? ctx.turnId : undefined;
        if (method === "job.begin" && !fields.tasks && (!turnId || fields.job?.conversation_turns))
            validateLegacyBegin(fields);
        const scope = [selectedTaskixConfig(options.config), resolve(options.cwd || process.cwd()), options.session, options.executor];
        const identity = id => JSON.stringify([...scope, id]);
        const request = JSON.stringify([...scope, method, key]);
        let token;
        if (!intake && !accept) {
            token = requestTokens.get(request) ?? leases.get(identity(fields.task_id))?.token;
            if (!token) throw new Error("Missing workflow lease. Use task.accept for an assigned Task or job.resume to restore current ownership.");
            remember(requestTokens, request, token);
        }
        let reply;
        try {
            reply = await rpcRunner(method, fields, { ...options, turnId, token, idempotencyKey: key });
        } catch (error) {
            if (error.code === -32601 && method === "job.begin" && fields.task && !explicit)
                return beginJob(fields, options.signal, executeStep);
            if (error.code === -32000 && /lease|owner/.test(error.message) && leases.get(identity(fields.task_id))?.token === token)
                leases.delete(identity(fields.task_id));
            throw error;
        }
        if (reply.result?.status === "plan_pending") reply.result.idempotency_key = key;
        const task = reply.result?.task;
        if (task?.lease?.token) {
            const { token: current, ...publicLease } = task.lease;
            const id = identity(task.id);
            if ((leases.get(id)?.revision ?? 0) <= task.revision) {
                remember(leases, id, { token: current, revision: task.revision });
                const state = accept && host === "opencode" && stateFor(ctx);
                if (state?.started && state.tracking && !state.ended) {
                    state.ownedLease = true;
                    renew(state, ctx);
                }
            }
            task.lease = publicLease;
        } else if (task && (method === "task.finish" || method === "task.pause") && leases.get(identity(task.id))?.token === token) {
            // Keep the terminal revision so a late intake replay cannot restore
            // a released generation. A new claim has a strictly higher revision.
            remember(leases, identity(task.id), { revision: task.revision });
        }
        return reply;
    }
    const optionsFor = (ctx) => {
        const session = ctx.sessionManager.getSessionId();
        return { cwd: ctx.cwd, session, executor: `agent:${host}:${session}` };
    };
    const stateFor = (ctx) =>
        active?.options.session === optionsFor(ctx).session ? active : undefined;
    const pause = (state) => {
        if (state.timer !== undefined) timers.clearInterval(state.timer);
        state.timer = undefined;
        state.heartbeat?.abort();
    };
    const renew = (state, ctx) => {
        if (state.timer !== undefined) return;
        const timer = timers.setInterval(async () => {
            // A callback already queued before clearInterval must stay inert.
            if (active !== state || state.timer !== timer || state.heartbeat) return;
            const controller = new AbortController();
            state.heartbeat = controller;
            try {
                const result = await runner(["hook", "heartbeat"], {
                    ...state.options,
                    signal: controller.signal,
                });
                if (active === state && !controller.signal.aborted) {
                    const notice = cancellationContext(result.result);
                    if (notice && notice !== state.cancellationNotice) {
                        api.sendMessage(
                            { customType: "taskix-issue-cancelled", content: notice, display: true },
                            { triggerTurn: false, deliverAs: "steer" },
                        );
                        state.cancellationNotice = notice;
                    }
                    if (host === "opencode" && state.tracking && state.idle) {
                        const context = await runner(["context"], {
                            ...state.options,
                            signal: controller.signal,
                        });
                        if (active === state && !controller.signal.aborted) {
                            state.ownedLease = Boolean(context.result?.lease);
                            if (!state.ownedLease) pause(state);
                        }
                    }
                }
            } catch (error) {
                if (!controller.signal.aborted)
                    ctx.ui?.notify?.(`Task heartbeat failed: ${error.message}`, "warning");
            } finally {
                if (state.heartbeat === controller) state.heartbeat = undefined;
            }
        }, 60000);
        state.timer = timer;
        timer?.unref?.();
    };
    const release = async (state, operation) => {
        pause(state);
        // Join concurrent cleanup, but allow SessionEnd after Interrupt and retries
        // after errors. A failed cleanup must never silently restart renewal.
        if (state.cleanup) await state.cleanup;
        if (state.ended || (operation === "interrupt" && state.interrupted)) return;
        const cleanup = runner(["hook", operation], state.options).then(() => {
            if (operation === "session-end") state.ended = true;
            else state.interrupted = true;
        });
        state.cleanup = cleanup;
        try {
            await cleanup;
        } finally {
            if (state.cleanup === cleanup) state.cleanup = undefined;
        }
    };
    const startSession = async (state, ctx) => {
        state.tracking = await trackingEnabled(state.options, runner);
        await runner(["hook", "session-start"], state.options);
        state.started = true;
        if (active === state && (host !== "opencode" || !state.tracking)) renew(state, ctx);
    };
    onHook("session_start", async (_event, ctx) => {
        const options = optionsFor(ctx);
        const previous = active;
        if (previous) {
            pause(previous);
            await allowUnavailable(ctx, () => previous.options.session !== options.session
                ? release(previous, "session-end") : previous.cleanup);
        }
        const state = { options };
        active = state;
        await startSession(state, ctx);
    });
    api.on("session_before_compact", async (_event, ctx) => {
        const state = stateFor(ctx);
        if (state?.tracking && !state.ended) {
            try {
                await runner(["hook", "pre-compact"], state.options);
            } catch (error) {
                ctx.ui?.notify?.(`Taskix Memory submission failed: ${error.message}`, "warning");
            }
        }
    });
    if (host === "opencode") api.on("session_detach", (_event, ctx) => {
        const state = stateFor(ctx);
        if (!state) return;
        pause(state);
        if (active === state) active = undefined;
        turnRegistry.delete(state.options.session);
    });
    onHook("session_shutdown", async (_event, ctx) => {
        const state = stateFor(ctx);
        if (!state) return;
        await allowUnavailable(ctx, () => release(state, "session-end"));
        if (active === state) active = undefined;
        turnRegistry.delete(state.options.session);
    });
    api.on("agent_start", async (_event, ctx) => {
        const state = stateFor(ctx);
        if (state) {
            state.aborted = false;
            state.idle = false;
        }
    });
    onHook("agent_end", async (event, ctx) => {
        const completedAt = Date.now();
        const state = stateFor(ctx);
        if (!state?.started) return;
        if (state.tracking === false) {
            state.aborted = event.messages?.findLast(message => message.role === "assistant")?.stopReason === "aborted" && event.willContinue !== true;
            if (["omp", "opencode"].includes(host) && state.aborted) await release(state, "interrupt");
            return;
        }
        const turn = host === "opencode" ? event.turnId ?? state.turn : state.turn;
        const prompt = host === "opencode" ? event.prompt ?? state.prompt : state.prompt;
        const assignment = event.assignment === true || assignmentFromPrompt(prompt?.text);
        let messages = (event.messages || []).map((message, index) => visibleMessage(message, `${turn}:${index}`)).filter(Boolean);
        if (turn && (host === "opencode" || turnRegistry.get(state.options.session)?.bridge)) {
            const text = messages.filter(message => message.role === "assistant").map(message => message.text).join("");
            messages = messages.filter(message => message.role !== "assistant");
            if (text) messages.push({id:`${turn}:${turn}:assistant`,role:"assistant",text});
        }
        if (prompt) {
            const user = messages.findIndex(message => message.role === "user" && message.text === prompt.text);
            if (user >= 0) messages[user] = prompt;
            else messages.unshift(prompt);
        }
        const completedOutput = messages.findLast(message => message.role === "assistant");
        if (completedOutput && event.willContinue !== true) {
            if (state.completion?.turn !== turn || state.completion?.id !== completedOutput.id)
                state.completion = { turn, id: completedOutput.id, time: completedAt };
            completedOutput.completed_at_ms = state.completion.time;
        }
        const lastAssistant = event.messages?.findLast(message => message.role === "assistant");
        state.aborted = lastAssistant?.stopReason === "aborted" && event.willContinue !== true;
        try {
            if (!assignment) {
                await recordMessages(messages, runner, state.options, undefined, turn ? {turn_id:turn,source:host} : undefined);
                state.history = [...(state.history || []), ...messages].slice(-8);
            }
            const shared = turnRegistry.get(state.options.session);
            if (shared && shared.id === turn) shared.active = false;
        } finally {
            // Native interruption must stop renewal even if transcript storage fails.

            if (["omp", "opencode"].includes(host) && state.aborted) await release(state, "interrupt");
        }
    });
    if (host === "opencode") {
        api.on("tracking_enabled", (_event, ctx) => stateFor(ctx)?.tracking !== false);
        onHook("agent_restored", async (event, ctx) => {
            const state = stateFor(ctx);
            if (!state || state.tracking === false || !event.turnId) return;
            state.turn = event.turnId;
            state.idle = false;
            state.prompt = undefined;
            turnRegistry.set(state.options.session, { id: state.turn, active: true });
            // Restore identity without replaying admission or claiming a Task.
            // Only an actual current lease authorizes background renewal.
            const context = await runner(["context"], state.options);
            state.ownedLease = Boolean(context.result?.lease);
            if (state.ownedLease) renew(state, ctx);
            else pause(state);
            return state.ownedLease;
        });
        api.on("lease_owned", (_event, ctx) => Boolean(stateFor(ctx)?.ownedLease));
        onHook("agent_settled", async (_event, ctx) => {
            const state = stateFor(ctx);
            if (!state?.started || state.tracking === false) return false;
            state.idle = true;
            // Heartbeat returns changed tasks only, so an empty heartbeat is not
            // evidence that a session owns no lease. Read scoped context once.
            const context = await runner(["context"], state.options);
            const owned = Boolean(context.result?.lease);
            state.ownedLease = owned;
            if (!owned) pause(state);
            return owned;
        });
    }
    if (host === "pi") {
        // agent_end can precede auto-retry/compaction/follow-ups. Only release
        // when Pi reports a terminal settle, never during those continuations.
        onHook("agent_settled", async (_event, ctx) => {
            const state = stateFor(ctx);
            if (state?.aborted && ctx.isIdle()) await release(state, "interrupt");
        });
    }
    onHook("before_agent_start", async (event, ctx) => {
        const submittedAt = Date.now();
        const assignment = assignmentFromPrompt(event.prompt);
        const state = stateFor(ctx);
        if (state && !state.started) await startSession(state, ctx);
        if (state ? !state.tracking : !await trackingEnabled(optionsFor(ctx), runner)) return;
        if (state) {
            if (state.cleanup) await state.cleanup;
            if (active === state && !state.ended) {
                state.aborted = false;
                state.interrupted = false;
                renew(state, ctx);
            }
        }
        if (state && event.prompt) {
            const shared = turnRegistry.get(state.options.session);
            state.turn = event.turnId || event.turn_id || (shared?.active && shared.prompt === event.prompt ? shared.id : randomUUID());
            turnRegistry.set(state.options.session, {id:state.turn,prompt:event.prompt,active:true,bridge:shared?.id===state.turn && shared.bridge});
            state.prompt = visibleMessage({id:`${state.turn}:${state.turn}:user`,role:"user",content:event.prompt});
            if (state.prompt) state.prompt.completed_at_ms = submittedAt;
            if (state.prompt && !assignment) await recordMessages([state.prompt], runner, state.options, undefined, {turn_id:state.turn,source:host});
        }
        if (assignment) return {
            message: { customType: "taskix-context",
                content: assignmentContext(assignment, { structuredTool: true, explicitIdentity: false }), display: false },
        };
        const options = optionsFor(ctx);
        const settings = { ...routing, structuredTool: true };
        if (commandRunner === runTaskix && !settings.env) settings.env = await hostEnvironment(options);
        const memory = memoryContext(event.prompt, state?.turn || event.turnId || event.turn_id, options, runner, { ...settings, requireEnabled: true });
        let content;
        if (decisionConfigured(settings.env)) {
            const prepared = await preparePrompt(event.prompt, options, runner, settings, state?.history);
            const notice = cancellationContext(prepared.context);
            content = `${notice ? notice + "\n" : ""}${prepared.content}`;
        } else {
            const result = await runner(["context"], options);
            content = result.result.project_id === null && event.prompt?.trim()
                ? (await preparePrompt(event.prompt, options, runner, settings)).content
                : await promptContext(event.prompt, result.result, options, runner, settings, state?.history);
        }
        return {
            message: {
                customType: "taskix-context",
                content: `${state?.turn ? discussionNotice(state.turn, { structuredTool: true, explicitIdentity: false }) + "\n" : ""}${[content, await memory].filter(Boolean).join("\n")}`,
                display: false,
            },
        };
    });
    const writeKey = (session, callId) => `${host}:${session}:${callId}`;
    async function executeOne(toolCallId, params, options, ctx) {
        const { method, params: fields, args } = params;
        const native = method !== undefined;
        let kind, command, identifier, explicitKey;
        if (native) {
            [kind, command] = method.split(".");
            identifier = kind === "plan" ? fields.task : fields.id;
            explicitKey = fields.idempotency_key;
        } else {
            // Older hosts can finish calls issued against the previous tool schema.
            const parsed = parseTaskixArgs(args);
            validateManagedOptions(args, parsed);
            const config = parsed.options.findLast(option => option.name === "--config");
            if (config) {
                if (!config.value) throw new Error("--config requires a file path");
                options.config = config.value;
            }
            [kind, command, identifier] = parsed.positional;
            explicitKey = parsed.options.find(option => option.name === "--idempotency-key")?.value;
        }
        if (native ? classifiers.has(method) : command === "classify" && (kind === "lifecycle" || kind === "conversation")) {
            if (!native && (args.length !== 3 || args[0] !== kind || args[1] !== command))
                throw new Error(`${kind} classify requires exactly one JSON argument`);
            const input = native ? fields : JSON.parse(identifier);
            if (native) options.rpc = rpcRunner;
            return kind === "lifecycle"
                ? assessLifecycle(input, options, commandRunner, routing)
                : selectDiscussion({ target: input, current_turn: stateFor(ctx)?.turn ?? ctx.turnId },
                    options, commandRunner, routing);
        }
        let key;
        if (writeActions.has(command)) {
            if (explicitKey === undefined) options.idempotencyKey = writeKey(options.session, toolCallId);
            key = options.idempotencyKey ?? explicitKey;
        }
        const planWrite = kind === "plan" && ["create", "revise"].includes(command);
        const taskWrite = kind === "task" && command !== "claim" && (writeActions.has(command) || command === "heartbeat");
        if (identifier && (planWrite || taskWrite)) {
            const currentToken = async () => {
                const task = native ? await rpcRunner("task.show", { id: identifier }, options)
                    : await commandRunner(["task", "show", "--", identifier], options);
                const lease = task.result.lease;
                return lease && lease.session_ref === options.session ? lease.token : undefined;
            };
            const selected = selectedTaskixConfig(options.config);
            const service = selected && (selected.startsWith("~/") ? selected : resolve(options.cwd || process.cwd(), selected));
            const scopedKey = key && JSON.stringify([service, options.session, key]);
            let pending = scopedKey && requestTokens.get(scopedKey);
            if (!pending) {
                pending = currentToken();
                if (scopedKey) {
                    requestTokens.set(scopedKey, pending);
                    if (requestTokens.size > 512) requestTokens.delete(requestTokens.keys().next().value);
                }
            }
            try {
                options.token = await pending;
            } catch (error) {
                if (scopedKey && requestTokens.get(scopedKey) === pending) requestTokens.delete(scopedKey);
                throw error;
            }
        }
        return native ? rpcRunner(method, fields, options) : commandRunner(args, options);
    }
    api.registerTool({
        name: "taskix",
        label: "Task board",
        description:
            "Manage Project/Milestone/Issue/Job/Task/Plan through taskix. Supply a method and named JSON params. The host supplies session, executor, and the current lease token. Use the taskix-manager skill for workflow and document rules.",
        parameters,
        async execute(toolCallId, params, signal, _onUpdate, ctx) {
            if (params.method !== undefined) validateNativeCall(params);
            const options = { ...optionsFor(ctx), signal };
            const stepId = index => `${toolCallId}:${params.method}:${index}`;
            const executeStep = (index, call) => executeOne(stepId(index), call, { ...options }, ctx);
            const addMany = async (start, fields) => {
                const items = fields.map((params, offset) => ({
                    idempotency_key: writeKey(options.session, stepId(start + offset)), ...params,
                }));
                return (await rpcRunner("task.add-many", { items }, options)).result;
            };
            let result;
            if (params.method === "batch") result = await runBatch(params.params, signal, executeStep, addMany);
            else if (workflowMethods.has(params.method)) result = await workflow(toolCallId, params, options, ctx, executeStep);
            else result = await executeOne(toolCallId, params, options, ctx);
            return {
                content: [{ type: "text", text: JSON.stringify(result) }],
                details: result,
            };
        },
    });
}
