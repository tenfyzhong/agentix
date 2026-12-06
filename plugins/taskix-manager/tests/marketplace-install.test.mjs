import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdir, mkdtemp, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

const taskix = "taskix-manager@agentix";
const bridge = "agentix-bridge@agentix";
const remoteURL = "https://github.com/tenfyzhong/agentix.git";

function mockCLI() {
    const { appendFileSync, readFileSync, writeFileSync } = require("node:fs");
    const host = process.env.TEST_HOST;
    const args = process.argv.slice(2);
    const state = JSON.parse(readFileSync(process.env.TEST_STATE));
    const [, command, operation, value] = args;
    appendFileSync(process.env.TEST_CALLS, JSON.stringify(args) + "\n");
    if (command === "marketplace") {
        if (operation === "list") {
            if (host === "codex") {
                const marketplaceSource = {
                    sourceType: state.source?.startsWith("/") ? "local" : "git",
                    source: state.source,
                };
                console.log(JSON.stringify({
                    marketplaces: state.source ? [{ name: "agentix", marketplaceSource }] : [],
                }));
            } else if (state.source) {
                console.log("Configured Marketplaces:\n\n  agentix  " + state.source);
            }
        } else if (operation === "remove") {
            state.source = null;
        } else if (operation === "add") {
            if (state.source && host !== "claude") process.exit(8);
            state.source = value;
        }
    } else if (command === "list") {
        console.log(JSON.stringify(state.installed.map(id => ({ id, scope: "user" }))));
    } else if (command === "update") {
        if (!state.installed.includes(operation)) process.exit(8);
    } else if (command === "install" || command === "add") {
        if (!state.source || (host === "omp" && state.installed.includes(operation) && value !== "--force")) process.exit(8);
        if (!state.installed.includes(operation)) state.installed.push(operation);
    } else {
        process.exit(9);
    }
    writeFileSync(process.env.TEST_STATE, JSON.stringify(state));
}

async function fixture(t, host) {
    const temp = await mkdtemp(join(tmpdir(), "agentix-marketplace-test-"));
    t.after(() => rm(temp, { recursive: true, force: true }));
    const root = await realpath(temp);
    const remote = join(root, "remote");
    const cache = join(root, "agentix", host + "-marketplace");
    const cli = join(root, host);
    const callsPath = join(root, "calls");
    const statePath = join(root, "state");
    const env = {
        ...process.env,
        GIT_CONFIG_NOSYSTEM: "1",
        GIT_CONFIG_GLOBAL: "/dev/null",
        GIT_CONFIG_COUNT: "1",
        GIT_CONFIG_KEY_0: "url.file://" + remote + ".insteadOf",
        GIT_CONFIG_VALUE_0: remoteURL,
        XDG_CACHE_HOME: root,
        [host.toUpperCase()]: cli,
        TEST_CALLS: callsPath,
        TEST_STATE: statePath,
        TEST_HOST: host,
    };
    const git = (directory, ...args) => execFileSync("git", ["-C", directory, ...args], {
        env, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"],
    }).trim();
    await mkdir(remote);
    git(remote, "init", "--initial-branch=main");
    const commit = async marker => {
        await writeFile(join(remote, "marker"), marker);
        git(remote, "add", ".");
        git(remote, "-c", "user.email=tests@example.test", "-c", "user.name=Tests", "commit", "-m", marker);
    };
    await commit("initial");
    git(remote, "tag", "1.2.3");
    // Deliberately use the same name for a branch and the release tag.
    git(remote, "switch", "-c", "1.2.3");
    await commit("branch named like a tag");
    git(remote, "switch", "main");
    await writeFile(statePath, JSON.stringify({ source: null, installed: [] }));
    await writeFile(cli, "#!/usr/bin/env node\n(" + mockCLI.toString() + ")();\n", { mode: 0o755 });
    return {
        cache, remote, commit, git,
        calls: async () => (await readFile(callsPath, "utf8")).trim().split("\n").map(JSON.parse),
        setState: state => writeFile(statePath, JSON.stringify(state)),
        state: async () => JSON.parse(await readFile(statePath, "utf8")),
        run: (...args) => spawnSync(process.execPath, ["scripts/marketplace-plugin.mjs", ...args], {
            cwd: new URL("../../../", import.meta.url), env, encoding: "utf8",
        }),
    };
}

for (const host of ["codex", "omp", "claude"]) {
    test(host + "_first_install_and_updates_selected_checkout_without_removing_plugins", { skip: process.platform === "win32" }, async t => {
        const f = await fixture(t, host);
        const marker = () => readFile(join(f.cache, "marker"), "utf8");
        const install = (kind, ref) => {
            const result = f.run("install", host, kind, ref);
            assert.equal(result.status, 0, result.stderr);
        };
        const ids = host === "codex" ? [taskix] : [taskix, bridge];
        install("heads", "main");
        assert.equal(await marker(), "initial");
        assert.deepEqual(await f.state(), { source: f.cache, installed: ids });
        const gitMarker = join(f.cache, ".git", "cache-is-reused");
        await writeFile(gitMarker, "keep");

        await f.commit("updated main");
        install("heads", "main");
        assert.equal(await marker(), "updated main");
        install("heads", "1.2.3");
        assert.equal(await marker(), "branch named like a tag");
        install("tags", "1.2.3");
        assert.equal(await marker(), "initial");
        assert.equal(f.git(f.cache, "rev-parse", "HEAD"), f.git(f.remote, "rev-parse", "refs/tags/1.2.3"));
        assert.equal(await readFile(gitMarker, "utf8"), "keep");

        const calls = await f.calls();
        assert.ok(calls.every(([, command, operation]) => !["remove", "uninstall"].includes(command) && operation !== "remove"));
        if (host === "claude") {
            assert.deepEqual(calls.filter(([, command]) => command === "install").map(([, , id]) => id), ids);
            assert.deepEqual(calls.filter(([, command]) => command === "update").map(([, , id]) => id), [...ids, ...ids, ...ids]);
        } else {
            assert.equal(calls.filter(([, command, operation]) => command === "marketplace" && operation === "add").length, 1);
        }

        assert.notEqual(f.run("install", host, "heads", "missing").status, 0);
        assert.equal(await marker(), "initial");
        assert.deepEqual(await f.calls(), calls);
        assert.equal(f.run("remove-cache", host).status, 0);
        await assert.rejects(marker(), { code: "ENOENT" });
    });

    test(host + "_migrates_legacy_marketplace_without_uninstalling_plugins", { skip: process.platform === "win32" }, async t => {
        const f = await fixture(t, host);
        const installed = host === "codex" ? [taskix] : [taskix, bridge];
        await f.setState({ source: remoteURL, installed });
        const result = f.run("install", host, "heads", "main");
        assert.equal(result.status, 0, result.stderr);
        assert.deepEqual(await f.state(), { source: f.cache, installed });
        assert.ok((await f.calls()).every(([, command]) => !["remove", "uninstall"].includes(command)));
    });
}
