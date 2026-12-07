import { taskEnvironment } from "./environment.mjs";
import { resolve } from "node:path";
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

export function optionEnd(args) {
    for (let index = 0; index < args.length; index++) {
        if (args[index] === "--") return index;
        // The CLI's --body option accepts a dash-prefixed value, including "--".
        if (args[index] === "--body") index++;
    }
    return args.length;
}

export function buildArgs(args, options = {}) {
    if (!Array.isArray(args) || args.some((arg) => typeof arg !== "string")) {
        throw new Error("taskix args must be an array of strings");
    }
    const end = optionEnd(args);
    for (const arg of args.slice(0, end)) {
        if (reserved.has(arg.split("=")[0]))
            throw new Error(`Identity option is managed by the host: ${arg}`);
    }
    const result = ["--json", ...args.slice(0, end)];
    for (const [flag, value] of [
        ["--session", options.session],
        ["--executor", options.executor],
        ["--lease-token", options.token],
        ["--idempotency-key", options.idempotencyKey],
    ]) {
        if (value) result.push(flag, value);
    }
    return result.concat(args.slice(end));
}

export async function runTaskix(args, options = {}) {
    const cwd = resolve(options.cwd || process.cwd());
    const { config, commandArgs } = connectionOptions(buildArgs(args, options));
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

function connectionOptions(args) {
    let config = process.env.TASKIX_CONFIG;
    const commandArgs = [];
    const end = optionEnd(args);
    for (let index = 0; index < end; index++) {
        const arg = args[index];
        if (arg === "--config") {
            config = args[++index];
            if (!config || config.startsWith("--")) throw new Error("--config requires a file path");
        } else if (arg.startsWith("--config=")) {
            config = arg.slice(9);
            if (!config) throw new Error("--config requires a file path");
        } else commandArgs.push(arg);
    }
    return { config: config || taskEnvironment().TASKIX_CONFIG, commandArgs: commandArgs.concat(args.slice(end)) };
}
