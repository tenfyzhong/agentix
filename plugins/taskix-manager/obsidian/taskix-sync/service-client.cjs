const { createHash } = require("node:crypto");
const { lstat, open, realpath } = require("node:fs/promises");
const { createConnection } = require("node:net");
const { homedir } = require("node:os");
const { dirname, join, resolve } = require("node:path");

async function endpoint(config, cwd, env) {
    const home = env.HOME || env.USERPROFILE || homedir();
    const selected = config || join(home, ".config", "taskix", "config.toml");
    const canonical = await realpath(selected.startsWith("~/")
        ? join(home, selected.slice(2)) : resolve(cwd, selected));
    if (process.platform === "win32") {
        const file = await open(`${canonical}.tcp`, "r");
        const bytes = Buffer.alloc(129);
        let size;
        try { ({ bytesRead: size } = await file.read(bytes)); }
        finally { await file.close(); }
        const descriptor = /^tcp:\/\/127\.0\.0\.1:(\d+)\r?\n([\da-f-]{36})\r?\n?$/i.exec(bytes.toString("utf8", 0, size));
        const port = Number(descriptor?.[1]);
        const proof = Buffer.from(descriptor?.[2].replaceAll("-", "") || "", "hex");
        if (!(port > 0 && port <= 65535) || proof.length !== 16)
            throw new Error("Invalid Taskix service endpoint");
        return { address: { host: "127.0.0.1", port }, proof };
    }
    const uid = process.geteuid();
    const digest = createHash("sha256").update(canonical).digest("hex").slice(0, 24);
    const path = `/tmp/taskix-ipc-${uid}/${digest}.sock`;
    const [directory, socket] = await Promise.all([lstat(dirname(path)), lstat(path)]);
    if (!directory.isDirectory() || !socket.isSocket() || directory.uid !== uid
        || socket.uid !== uid || ((directory.mode | socket.mode) & 0o077) !== 0)
        throw new Error("Taskix IPC endpoint must be private and owned by the current user");
    return { address: { path } };
}

async function requestTaskix(request, { config, cwd = process.cwd(), env = process.env, signal, timeout = 30000 } = {}) {
    const deadline = AbortSignal.timeout(timeout);
    signal = signal ? AbortSignal.any([signal, deadline]) : deadline;
    signal.throwIfAborted();
    const { address, proof } = await endpoint(config, cwd, env);
    signal.throwIfAborted();
    const body = Buffer.from(JSON.stringify({ version: 1, request }));
    if (body.length > 4 * 1024 * 1024) throw new Error("Taskix request exceeds the IPC size limit");
    const frame = Buffer.alloc(body.length + 4);
    frame.writeUInt32BE(body.length);
    body.copy(frame, 4);
    return new Promise((resolve, reject) => {
        const socket = createConnection(address);
        const abort = () => socket.destroy(signal.reason);
        signal.addEventListener("abort", abort, { once: true });
        socket.once("close", () => {
            signal.removeEventListener("abort", abort);
            reject(Object.assign(new Error("Taskix service closed the connection before replying"),
                { code: "ECONNRESET" }));
        });
        socket.once("error", reject);
        if (signal.aborted) abort();
        if (!proof) socket.once("connect", () => socket.write(frame));
        let greeting = proof && createHash("sha256").update(proof).digest();
        const prefix = Buffer.alloc(4);
        let offset = 0;
        let result;
        socket.on("data", chunk => {
            try {
                if (greeting) {
                    const count = Math.min(chunk.length, greeting.length);
                    if (!chunk.subarray(0, count).equals(greeting.subarray(0, count)))
                        throw new Error("Taskix service instance changed");
                    greeting = greeting.subarray(count);
                    if (greeting.length) return;
                    greeting = null;
                    chunk = chunk.subarray(count);
                    socket.write(Buffer.concat([proof, frame]));
                }
                if (!result) {
                    const count = Math.min(chunk.length, 4 - offset);
                    chunk.copy(prefix, offset, 0, count);
                    offset += count;
                    if (offset < 4) return;
                    const length = prefix.readUInt32BE();
                    if (!length || length > 8 * 1024 * 1024)
                        throw new Error("Taskix response exceeds the IPC size limit");
                    result = Buffer.alloc(length);
                    offset = 0;
                    chunk = chunk.subarray(count);
                }
                if (chunk.length > result.length - offset) throw new Error("Invalid Taskix IPC response length");
                chunk.copy(result, offset);
                offset += chunk.length;
                if (offset < result.length) return;
                const reply = JSON.parse(result.toString("utf8"));
                if (reply.version !== 1) throw new Error("Unsupported Taskix service protocol");
                if (!reply.ok) throw new Error(reply.error || "Taskix request failed");
                resolve(reply.result);
                socket.destroy();
            } catch (error) {
                socket.destroy(error);
            }
        });
    });
}

module.exports = { requestTaskix };
