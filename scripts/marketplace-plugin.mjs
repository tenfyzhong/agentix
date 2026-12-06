import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, renameSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";

const [action, host, kind, ref] = process.argv.slice(2);
if (!["codex", "omp", "claude"].includes(host) ||
    !((action === "install" && ["heads", "tags"].includes(kind) && ref) ||
        (action === "remove-cache" && !kind))) {
    throw new Error("Usage: marketplace-plugin.mjs install HOST heads|tags REF | remove-cache HOST");
}

const repo = "tenfyzhong/agentix";
const remote = "https://github.com/" + repo + ".git";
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
    } else {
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
    }
}

function refreshClaudeCache(id, marketplace, cacheRoot, installPath) {
    const name = id.split("@")[0];
    const manifest = JSON.parse(readFileSync(join(marketplace, ".claude-plugin", "marketplace.json"), "utf8"));
    const source = manifest.plugins.find(entry => entry.name === name)?.source;
    if (source !== "./plugins/" + name) return;
    const expectedParent = realpathSync(join(cacheRoot, "cache", "agentix", name));
    const destination = realpathSync(installPath);
    if (dirname(destination) !== expectedParent || basename(destination) !== basename(installPath)) {
        throw new Error("Unexpected Claude Code plugin cache path: " + installPath);
    }
    const stage = mkdtempSync(join(expectedParent, ".agentix-update-"));
    const previous = join(stage, "previous");
    let keepRecovery = false;
    try {
        const next = join(stage, "next");
        cpSync(join(marketplace, "plugins", name), next, { recursive: true, verbatimSymlinks: true });
        renameSync(destination, previous);
        try {
            renameSync(next, destination);
        } catch (error) {
            try {
                renameSync(previous, destination);
            } catch (rollbackError) {
                keepRecovery = true;
                throw new AggregateError([error, rollbackError], "Plugin recovery files are in " + stage);
            }
            throw error;
        }
    } finally {
        if (!keepRecovery) rmSync(stage, { recursive: true, force: true });
    }
    console.log("Refreshed " + id + " from the selected GitHub ref.");
}

function installClaude() {
    const config = process.env.CLAUDE_CONFIG_DIR || join(homedir(), ".claude");
    const cacheRoot = process.env.CLAUDE_CODE_PLUGIN_CACHE_DIR || join(config, "plugins");
    const registered = () => JSON.parse(query("marketplace", "list", "--json")).find(entry => entry.name === "agentix");
    const matches = entry => entry?.source === "github" && entry.repo === repo && entry.ref === ref;
    const nativePath = join(cacheRoot, "marketplaces", "agentix");
    const isNativeCheckout = entry => existsSync(join(nativePath, ".git")) &&
        samePath(entry?.installLocation, realpathSync(nativePath));
    if (kind === "tags") {
        const head = execFileSync("git", ["ls-remote", "--heads", remote, "refs/heads/" + ref], {
            encoding: "utf8", timeout: options.timeout,
        });
        if (head.trim()) {
            throw new Error("Claude Code cannot select the release tag when a branch has the same name: " + ref);
        }
    }
    let marketplace = registered();
    if (matches(marketplace) && isNativeCheckout(marketplace)) {
        // Claude Code can replace its clone when the remote branch advances.
        // Refresh the existing checkout directly for a repeated install.
        fetchCheckout(marketplace.installLocation);
    } else {
        // An existing user declaration can block adding a different source or
        // ref. Supply the new source for this command through Claude's settings.
        const settings = {
            extraKnownMarketplaces: { agentix: { source: { source: "github", repo, ref } } },
        };
        execFileSync(binary, ["--settings", JSON.stringify(settings),
            "plugin", "marketplace", "add", repo + "@" + ref], options);
        marketplace = registered();
        if (!matches(marketplace) || !isNativeCheckout(marketplace)) {
            throw new Error("Claude Code did not register Agentix from the requested GitHub ref");
        }
    }

    const installed = () => JSON.parse(query("list", "--json")).filter(entry => entry.scope === "user");
    const before = installed();
    for (const id of [taskix, bridge]) {
        if (before.some(entry => entry.id === id)) {
            plugin("update", id, "--scope", "user");
        } else {
            plugin("install", id);
        }
    }
    // Development refs can share the same manifest version. Claude keeps the
    // previous cache contents in that case, so refresh the existing entry.
    const after = installed();
    for (const id of [taskix, bridge]) {
        const previous = before.find(entry => entry.id === id);
        const current = after.find(entry => entry.id === id);
        if (current?.installPath && current.installPath === previous?.installPath) {
            refreshClaudeCache(id, marketplace.installLocation, cacheRoot, current.installPath);
        }
    }
}

mkdirSync(parent, { recursive: true });
const lock = `${checkout}.lock`;
mkdirSync(lock);
try {
    if (action === "remove-cache") {
        rmSync(checkout, { recursive: true, force: true });
    } else if (host === "claude") {
        installClaude();
    } else {
        updateCheckout();
        installPlugins(realpathSync(checkout));
    }
} finally {
    rmSync(lock, { recursive: true, force: true });
}
