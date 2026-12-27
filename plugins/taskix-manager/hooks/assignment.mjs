import { randomUUID } from "node:crypto";
import { realpath } from "node:fs/promises";
import { pathToFileURL } from "node:url";
import { runRpc } from "../taskix-cli.mjs";

const ownedWrites = new Set(["task.launch", "task.finish", "task.pause"]);
const methods = new Set(["job.status", "task.accept", ...ownedWrites]);
const managedFields = new Set([
    "actor", "actor_ref", "config", "context", "cwd", "executor", "executor_ref",
    "lease", "lease_token", "session", "session_id", "session_ref", "token", "turn_id",
]);

const object = value => value !== null && typeof value === "object" && !Array.isArray(value);

function redactText(text, tokens) {
    return tokens.reduce((value, token) => value.replaceAll(token, "[redacted]"), text);
}

function publicResult(value, tokens) {
    if (Array.isArray(value)) return value.map(item => publicResult(item, tokens));
    if (object(value)) return Object.fromEntries(Object.entries(value)
        .filter(([key]) => key !== "token" && key !== "lease_token")
        .map(([key, item]) => [key, publicResult(item, tokens)]));
    return typeof value === "string" ? redactText(value, tokens) : value;
}

export async function runAssignment(request, session, rpc = runRpc) {
    if (typeof session !== "string" || !session || /^-|\s|\p{Cc}/u.test(session))
        throw new Error("Supply the actual Claude session ID.");
    if (!object(request) || !object(request.params) ||
        Object.keys(request).some(key => key !== "method" && key !== "params"))
        throw new Error("Supply a JSON request with method and params.");
    const { method, params: { idempotency_key: key, ...params } } = request;
    if (!methods.has(method)) throw new Error("Unsupported assignment method.");
    if (Object.keys(params).some(field => managedFields.has(field)))
        throw new Error("Assignment identity and lease are managed by the helper.");
    if (key !== undefined && (method === "job.status" || typeof key !== "string" || !key.trim()))
        throw new Error("An idempotency key must be a nonempty string on a write.");

    const options = { cwd: process.cwd(), session, executor: `agent:claude:${session}` };
    let token;
    if (ownedWrites.has(method)) {
        if (typeof params.task_id !== "string" || !params.task_id.trim())
            throw new Error("Assignment requires task_id.");
        const { result: task } = await rpc("task.show", { id: params.task_id }, options);
        const lease = task?.lease;
        if (task?.id === params.task_id && !lease && task.last_session === session &&
            task.last_executor === options.executor && method !== "task.launch")
            throw new Error(`The lease was released. Task state is ${task.status}. Check job.status for ${task.job_id} before retrying.`);
        if (task?.id !== params.task_id || lease?.session_ref !== session ||
            lease?.executor_ref !== options.executor || typeof lease?.token !== "string" || !lease.token)
            throw new Error("Assignment requires the current worker's owned Task lease.");
        token = lease.token;
    }

    const idempotencyKey = method === "job.status" ? undefined : key ?? randomUUID();
    let reply;
    try {
        reply = await rpc(method, params, {
            ...options,
            ...(idempotencyKey === undefined ? {} : { idempotencyKey }),
            ...(token === undefined ? {} : { token }),
        });
    } catch (error) {
        throw new Error(redactText(error.message, token ? [token] : []));
    }
    const issued = reply.result?.task?.lease?.token;
    if (reply.result?.status === "plan_pending")
        reply = { ...reply, result: { ...reply.result, idempotency_key: idempotencyKey } };
    return publicResult(reply, [token, issued].filter(value => typeof value === "string" && value));
}

const main = import.meta.main ?? (process.argv[1] &&
    import.meta.url === pathToFileURL(await realpath(process.argv[1]).catch(() => "")).href);
if (main) {
    try {
        const args = process.argv.slice(2);
        const session = args.length === 1 ? args[0] :
            args.length === 2 && args[0] === "--session" ? args[1] : undefined;
        let input = "";
        process.stdin.setEncoding("utf8");
        for await (const chunk of process.stdin) input += chunk;
        let request;
        try {
            request = JSON.parse(input);
        } catch {
            throw new Error("Supply an assignment request as JSON on stdin.");
        }
        const reply = await runAssignment(request, session);
        process.stdout.write(`${JSON.stringify(reply)}\n`);
    } catch (error) {
        process.stderr.write(`Taskix assignment: ${error.message}\n`);
        process.exitCode = 1;
    }
}
