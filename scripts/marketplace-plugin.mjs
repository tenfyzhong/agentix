import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, realpathSync, renameSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";

const [action, host, kind, ref] = process.argv.slice(2);
if (!["codex", "omp", "claude"].includes(host) ||
    !((action === "install" && ["heads", "tags"].includes(kind) && ref) ||
        (action === "remove-cache" && !kind))) {
    throw new Error("Usage: marketplace-plugin.mjs install HOST heads|tags REF | remove-cache HOST");
}

const remote = "https://github.com/tenfyzhong/agentix.git";
const parent = resolve(process.env.XDG_CACHE_HOME || join(homedir(), ".cache"), "agentix");
const checkout = join(parent, `${host}-marketplace`);
const binary = process.env[host.toUpperCase()] || host;
const taskix = "taskix-manager@agentix";
const bridge = "agentix-bridge@agentix";
const options = { stdio: "inherit", timeout: 180000 };
const plugin = (...args) => execFileSync(binary, ["plugin", ...args], options);
const query = (...args) => execFileSync(binary, ["plugin", ...args], {
    ...options, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"],
});
const git = (directory, ...args) => execFileSync("git", [
    "-C", directory, "--git-dir=.git", "--work-tree=.", ...args,
], options);

function fetchCheckout(directory) {
    const remoteRef = `refs/${kind}/${ref}`;
    if (kind === "tags") {
        git(directory, "fetch", "--depth=1", "--no-tags", remote, `+${remoteRef}:${remoteRef}`);
        git(directory, "switch", "--detach", remoteRef);
    } else {
        git(directory, "fetch", "--depth=1", "--no-tags", remote, remoteRef);
        git(directory, "switch", "--no-track", "-C", ref, "FETCH_HEAD");
    }
}

function updateCheckout() {
    if (existsSync(checkout)) {
        fetchCheckout(checkout);
        return;
    }
    // Publish the path only after the first fetch and checkout both succeed.
    const stage = mkdtempSync(join(parent, `${host}-install-`));
    try {
        git(stage, "init", "--quiet");
        git(stage, "remote", "add", "origin", remote);
        fetchCheckout(stage);
        renameSync(stage, checkout);
    } finally {
        rmSync(stage, { recursive: true, force: true });
    }
}

function samePath(source, directory) {
    return source && existsSync(source) && realpathSync(source) === directory;
}

function installPlugins(directory) {
    if (host === "codex") {
        const { marketplaces } = JSON.parse(query("marketplace", "list", "--json"));
        const previous = marketplaces.find(marketplace => marketplace.name === "agentix");
        const registered = previous?.marketplaceSource?.sourceType === "local" &&
            samePath(previous.marketplaceSource.source, directory);
        // Codex requires removing the old marketplace registration to change its
        // source. This leaves the installed plugin in place.
        if (previous && !registered) plugin("marketplace", "remove", "agentix");
        if (!registered) plugin("marketplace", "add", directory);
        plugin("add", taskix);
    } else if (host === "omp") {
        // OMP's marketplace list is text, even with --json.
        const previous = query("marketplace", "list").match(/^\s*agentix[ \t]+(.+)$/m)?.[1].trim();
        if (samePath(previous, directory)) {
            plugin("marketplace", "update", "agentix");
        } else {
            if (previous) plugin("marketplace", "remove", "agentix");
            plugin("marketplace", "add", directory);
        }
        plugin("install", taskix, "--force");
        plugin("install", bridge, "--force");
    } else {
        plugin("marketplace", "add", directory);
        const installed = JSON.parse(query("list", "--json"));
        for (const id of [taskix, bridge]) {
            if (installed.some(entry => entry.id === id && entry.scope === "user")) {
                plugin("update", id, "--scope", "user");
            } else {
                plugin("install", id);
            }
        }
    }
}

mkdirSync(parent, { recursive: true });
const lock = `${checkout}.lock`;
mkdirSync(lock);
try {
    if (action === "remove-cache") {
        rmSync(checkout, { recursive: true, force: true });
    } else {
        updateCheckout();
        installPlugins(realpathSync(checkout));
    }
} finally {
    rmSync(lock, { recursive: true, force: true });
}
