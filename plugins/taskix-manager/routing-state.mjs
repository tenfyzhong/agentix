import { taskEnvironment } from "./environment.mjs";
import { createHash, randomUUID } from "node:crypto";
import { mkdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

// Hooks are separate processes. Persist only an expiring receipt, never prompts,
// credentials, model responses or task leases. An unreadable receipt is a miss.
function receiptPath(event, directory) {
    const key = createHash("sha256").update(JSON.stringify([event.session_id, taskEnvironment().TASKIX_CONFIG || ""])).digest("hex");
    return join(directory, `${key}.json`);
}
export async function routingReceipt(event, action, directory = join(tmpdir(), `taskix-routing-${process.getuid?.() ?? "user"}`), { assignment = false } = {}) {
    // Stop and interrupt may arrive without a resolved project. Keep the
    // session slot addressable while checking the complete scope on every read.
    const path = receiptPath(event, directory);
    const scope = createHash("sha256").update(JSON.stringify([event.project_id || event.cwd || "", event.generation])).digest("hex");
    try {
        if (action === "clear") {
            await rm(path, { force: true });
            return false;
        }
        if (action === "write") {
            await mkdir(directory, { recursive: true, mode: 0o700 });
            const temporary = `${path}.${randomUUID()}`;
            try {
                const receipt = { scope, turn: event.turn_id ?? null, expires: Date.now() + 3600000 };
                if (assignment) receipt.assignment = true;
                await writeFile(temporary, JSON.stringify(receipt), { mode: 0o600, flag: "wx" });
                await rename(temporary, path);
            } finally {
                await rm(temporary, { force: true });
            }
            return true;
        }
        const receipt = JSON.parse(await readFile(path, "utf8"));
        return (!assignment || receipt.assignment === true) &&
            receipt.scope === scope && receipt.expires > Date.now() && receipt.turn === (event.turn_id ?? null);
    } catch { return false; }
}
