import { taskEnvironment } from "./environment.mjs";
import { resolve } from "node:path";
import { randomUUID } from "node:crypto";
import { requestTaskix } from "./obsidian/taskix-sync/service-client.cjs";

export const HOOK_IPC_TIMEOUT_MS = 1500;
const unavailableCodes = new Set(["ENOENT", "ECONNREFUSED", "ECONNRESET", "EPIPE", "ETIMEDOUT"]);

export function isTaskixUnavailable(error) {
    return unavailableCodes.has(error?.code) || error?.name === "TimeoutError"
        || error?.cause?.name === "TimeoutError"
        || error?.cause?.message === "Taskix service is busy or shutting down"
        || error?.cause?.message === "Taskix service stopped";
}

const reserved = new Set([
    "--session",
    "--executor",
    "--lease-token",
    "--actor",
    "--json",
]);

const globalValueOptions = new Set([
    "--config", "--project", "--actor", "--executor", "--session", "--delegated-by",
    "--lease-token", "--expect-revision", "--idempotency-key",
]);

// Local options that can precede the Task ID. Taskix validates the full CLI grammar.
const taskValueOptions = new Set([
    "--name", "--title", "--job", "--status", "--position", "--reason",
    "--review-policy", "--expect-job-revision",
]);

export function parseTaskixArgs(args) {
    if (!Array.isArray(args) || args.some((arg) => typeof arg !== "string")) {
        throw new Error("taskix args must be an array of strings");
    }
    const options = [];
    const positional = [];
    let end = args.length;
    for (let index = 0; index < args.length; index++) {
        const arg = args[index];
        if (arg === "--") {
            end = index;
            positional.push(...args.slice(index + 1));
            break;
        }
        if (!arg.startsWith("-") || arg === "-") {
            positional.push(arg);
            continue;
        }
        const equals = arg.indexOf("=");
        const name = equals < 0 ? arg : arg.slice(0, equals);
        const start = index;
        const [kind, action] = positional;
        const planWrite = kind === "plan" && (action === "create" || action === "revise");
        const body = planWrite && name === "--body";
        const takesValue = globalValueOptions.has(name)
            || (kind === "task" && taskValueOptions.has(name))
            || (planWrite && (body || name === "--file"));
        const next = args[index + 1];
        let value;
        if (equals >= 0) value = arg.slice(equals + 1);
        else if (takesValue && next !== undefined && (body || !next.startsWith("-") || next === "-")) {
            value = next;
            index++;
        }
        options.push({ name, value, start, end: index + 1 });
    }
    return { options, positional, end };
}

export function validateManagedOptions(args, parsed) {
    for (const option of parsed.options) {
        if (reserved.has(option.name))
            throw new Error(`Identity option is managed by the host: ${args[option.start]}`);
    }
}

export function buildArgs(args, options = {}) {
    const parsed = parseTaskixArgs(args);
    validateManagedOptions(args, parsed);
    const result = ["--json", ...args.slice(0, parsed.end)];
    for (const [flag, value] of [
        ["--session", options.session],
        ["--executor", options.executor],
        ["--lease-token", options.token],
        ["--idempotency-key", options.idempotencyKey],
    ]) {
        if (value) result.push(flag, value);
    }
    return result.concat(args.slice(parsed.end));
}

export function selectedTaskixConfig(config) {
    return config || process.env.TASKIX_CONFIG || taskEnvironment().TASKIX_CONFIG;
}

export const batchHint = 'Outside named workflows you must use batch with {"calls":[{"method":"...","params":{}}]} for consecutive calls needing no intervening decision. Keep independent reviews separate.';
export const nativeWorkflowHint = 'Use one scenario per phase. For new work use job.begin {job:{title,prompt,review_policy},task:{title}}. For related PENDING_REVIEW work use job.supplement {job_id,expect_job_revision,prompt,tasks:[{key,title}],claim:key}. For ACTIVE work use job.resume {job_id,expect_job_revision,task_id}. Include the host turn. These operations check tracking and discussion. Review the Plan before task.launch {task_id,expect_task_revision,plan:{mode:"create",body}}. After verification use task.finish {task_id,expect_task_revision,expect_job_revision,evidence:[{criterion,observation}]}. Use returned revisions. On task.finish needs_decision keep valid answers and set assessment.outcome to "ready" only after verification. Include assessment.review_policy for the final Task. ' + batchHint;

export const rpcToolSchema = {
    type: "object",
    properties: {
        method: { type: "string", description: `Taskix method. Read progress with job.status or requirements with issue.inspect. For a delegated Task use task.accept {job_id,task_id,expect_job_revision,expect_task_revision} with current revisions from job.status. ${nativeWorkflowHint} Batch accepts up to 32 calls. Use {"$id":0} for the first result ID. Stops on error without rollback.` },
        params: { type: "object", additionalProperties: true, description: "Named JSON parameters. Check task.show {id} for current_plan. Use plan.create {task, body} for the first Plan, plan.show {task} to read an existing Plan, and plan.revise {task, body} to change it. For task.start use {id}. See the Taskix command reference." },
    },
    required: ["method", "params"],
    additionalProperties: false,
};

// Decision helpers are shared by native RPC tools and older shell hooks.
export function readDecisionFacts(method, params, options, runner) {
    if (options.rpc) return options.rpc(method, params, options);
    const args = method.split(".");
    if (method === "conversation.list") {
        args.push("--limit", String(params.limit));
        if (params.full) args.push("--full");
    } else {
        const id = params.id ?? params.job_id ?? params.project_id;
        if (id !== undefined) args.push(id);
    }
    return runner(args, options);
}

export async function runRpc(method, params, options) {
    const id = randomUUID();
    const cwd = resolve(options.cwd || process.cwd());
    const context = { cwd, session: options.session, executor: options.executor,
        turn_id: options.turnId, lease_token: options.token, idempotency_key: options.idempotencyKey };
    try {
        const reply = await requestTaskix({ jsonrpc: "2.0", id, method, params, context },
            { cwd, config: selectedTaskixConfig(options.config), signal: options.signal, timeout: options.timeout });
        if (reply?.jsonrpc !== "2.0" || reply.id !== id) throw new Error("Invalid Taskix JSON-RPC response");
        if (reply.error) throw Object.assign(new Error(reply.error.message), { code: reply.error.code });
        if (reply.result?.schema_version !== 1 || !reply.result.ok) throw new Error("Unsupported Taskix result");
        return reply.result;
    } catch (error) {
        const message = error.name === "TimeoutError" ? "Taskix service request timed out." : isTaskixUnavailable(error) ? "Taskix service unavailable. Start taskix serve with the selected configuration." : error.message;
        throw Object.assign(new Error(`${method}: ${message}`, { cause: error }), { code: error.code, command: method });
    }
}

export async function runTaskix(args, options = {}) {
    const cwd = resolve(options.cwd || process.cwd());
    const { config, commandArgs } = connectionOptions(buildArgs(args, options), options.config);
    try {
        const response = await requestTaskix({ op: "command", cwd, args: commandArgs },
            { cwd, config, signal: options.signal, timeout: options.timeout });
        if (response.schema_version !== 1 || !response.ok)
            throw new Error(response.error?.message || "Unsupported Taskix response");
        return response;
    } catch (error) {
        let message = error.message;
        if (error.name === "TimeoutError") message = "Taskix service request timed out.";
        else if (isTaskixUnavailable(error))
            message = "Taskix service unavailable. Start taskix serve with the selected configuration.";
        const command = `taskix ${commandArgs.slice(1, 3).filter(arg => /^[a-z][a-z-]*$/.test(arg)).join(" ")}`.trim();
        const failure = new Error(`${command}: ${message}`, { cause: error });
        failure.command = command;
        failure.code = error.code;
        throw failure;
    }
}

function connectionOptions(args, config) {
    const commandArgs = [];
    let cursor = 0;
    for (const option of parseTaskixArgs(args).options) {
        if (option.name !== "--config") continue;
        if (!option.value) throw new Error("--config requires a file path");
        config = option.value;
        commandArgs.push(...args.slice(cursor, option.start));
        cursor = option.end;
    }
    return { config: selectedTaskixConfig(config), commandArgs: commandArgs.concat(args.slice(cursor)) };
}
