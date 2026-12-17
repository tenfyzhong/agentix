import { spawn } from "node:child_process";
import { requestTaskix } from "../../obsidian/taskix-sync/service-client.cjs";
import { createHash } from "node:crypto";
import { appendFile, chmod, mkdir, mkdtemp, realpath, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";

export async function taskService(t, handle) {
    const root = await mkdtemp(join(tmpdir(), "taskix-rpc-"));
    const config = join(root, "config.toml");
    await writeFile(config, "");
    const digest = createHash("sha256").update(await realpath(config)).digest("hex").slice(0, 24);
    const directory = `/tmp/taskix-ipc-${process.geteuid()}`;
    await mkdir(directory, { recursive: true, mode: 0o700 });
    const endpoint = join(directory, `${digest}.sock`);
    const server = createServer(socket => {
        socket.on("error", () => {});
        let bytes = Buffer.alloc(0);
        socket.on("data", async chunk => {
            bytes = Buffer.concat([bytes, chunk]);
            if (bytes.length < 4 || bytes.length < 4 + bytes.readUInt32BE()) return;
            const { request } = JSON.parse(bytes.subarray(4).toString());
            let result;
            try { result = { version: 1, ok: true, result: await handle(request) }; }
            catch (error) { result = { version: 1, ok: false, error: error.message }; }
            const body = Buffer.from(JSON.stringify(result));
            const prefix = Buffer.alloc(4);
            prefix.writeUInt32BE(body.length);
            socket.end(Buffer.concat([prefix, body]));
        });
    });
    await new Promise((resolve, reject) => server.once("error", reject).listen(endpoint, resolve));
    await chmod(endpoint, 0o600);
    t.after(async () => {
        await new Promise((resolve, reject) => server.close(err => err ? reject(err) : resolve()));
        await rm(root, { recursive: true, force: true });
    });
    return { root, config };
}

export function fakeAntigravityTaskix(t, log) {
    return taskService(t, async ({ op, args }) => {
        if (op === "client_latency") return {};
        await appendFile(log, JSON.stringify(args) + "\n");
        const lease = { token: "lease_fixture", session_ref: args[args.indexOf("--session") + 1] };
        const result = args[1] === "task" && args[2] === "show"
            ? { id: "task_fixture", lease }
            : args[1] === "context" ? { task_id: "task_fixture", lease } : { args };
        return { schema_version: 1, ok: true, result };
    });
}

export async function startTaskix(binary, config, cwd, env) {
    const child = spawn(binary, ["--config", config, "serve"], {
        cwd, env: { ...env, TASKIX_LOGIN_SHELL: join(cwd, "no-login-shell") },
        stdio: ["ignore", "ignore", "pipe"],
    });
    let stderr = "";
    const exited = new Promise(resolve => {
        child.once("exit", resolve);
        child.once("error", error => { stderr += error.message; resolve(); });
    });
    child.stderr.on("data", data => stderr += data);
    const stop = async () => {
        child.kill();
        const timeout = setTimeout(() => child.kill("SIGKILL"), 2000);
        try { await exited; }
        finally { clearTimeout(timeout); }
    };
    try {
        for (let attempt = 0; attempt < 200; attempt++) {
            const status = await requestTaskix({ op: "status" }, { config, cwd, timeout: 300 }).catch(() => null);
            if (status?.tasks?.online) return stop;
            if (child.exitCode !== null || child.signalCode !== null) break;
            await new Promise(resolve => setTimeout(resolve, 25));
        }
        throw new Error(`Taskix service did not start: ${stderr}`);
    } catch (error) {
        await stop();
        throw error;
    }
}
