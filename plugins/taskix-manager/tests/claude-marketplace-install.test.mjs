import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { cp, mkdir, mkdtemp, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

const repo = "tenfyzhong/agentix";
const remoteURL = "https://github.com/" + repo + ".git";
const plugin = "taskix-manager@agentix";
const cwd = new URL("../../../", import.meta.url);

test("claude_github_marketplace_remains_portable_and_refreshes_same_version_plugins", {
    skip: process.env.AGENTIX_TEST_CLAUDE_MARKETPLACE !== "1",
}, async t => {
    const temp = await mkdtemp(join(tmpdir(), "agentix-claude-marketplace-"));
    t.after(() => rm(temp, { recursive: true, force: true }));
    const root = await realpath(temp);
    const config = join(root, "claude");
    const remote = join(root, "remote");
    const cache = join(root, "cache");
    const settings = join(config, "settings.json");
    const env = {
        ...process.env,
        HOME: root,
        CLAUDE_CONFIG_DIR: config,
        CLAUDE_CODE_PLUGIN_CACHE_DIR: join(config, "plugins"),
        CLAUDE_CODE_PLUGIN_PREFER_HTTPS: "1",
        XDG_CACHE_HOME: cache,
        GIT_CONFIG_GLOBAL: "/dev/null",
        GIT_CONFIG_NOSYSTEM: "1",
        GIT_CONFIG_COUNT: "1",
        GIT_CONFIG_KEY_0: "url.file://" + remote + ".insteadOf",
        GIT_CONFIG_VALUE_0: remoteURL,
    };
    const exec = (binary, ...args) => execFileSync(binary, args, { cwd, env, encoding: "utf8", timeout: 30000 });
    const git = (...args) => exec("git", "-C", remote, ...args);
    const claude = (...args) => exec(env.CLAUDE || "claude", "plugin", ...args);
    const json = async path => JSON.parse(await readFile(path, "utf8"));
    const install = (kind, ref) => spawnSync(process.execPath, [
        "scripts/marketplace-plugin.mjs", "install", "claude", kind, ref,
    ], { cwd, env, encoding: "utf8", timeout: 30000 });
    const commit = async label => {
        for (const name of ["taskix-manager", "agentix-bridge"]) {
            await writeFile(join(remote, "plugins", name, "test-revision"), label);
        }
        git("add", ".");
        git("-c", "user.name=Tests", "-c", "user.email=tests@example.test", "commit", "-qm", label);
    };
    await mkdir(remote);
    await mkdir(config);
    await cp(new URL(".claude-plugin", cwd), join(remote, ".claude-plugin"), { recursive: true });
    await cp(new URL("plugins/taskix-manager", cwd), join(remote, "plugins/taskix-manager"), { recursive: true });
    await cp(new URL("plugins/agentix-bridge", cwd), join(remote, "plugins/agentix-bridge"), { recursive: true });
    git("init", "-q", "-b", "main");
    await commit("initial");
    git("tag", "1.2.3");
    git("switch", "-qc", "feature/test");
    await commit("feature");
    git("switch", "-q", "main");

    const assertSource = async ref => {
        const current = (await json(settings)).extraKnownMarketplaces.agentix.source;
        assert.deepEqual(current, { source: "github", repo, ref });
        const list = JSON.parse(claude("marketplace", "list", "--json"));
        return list.find(item => item.name === "agentix").installLocation;
    };
    const assertPlugins = async label => {
        const list = JSON.parse(claude("list", "--json")).filter(item => item.id.endsWith("@agentix"));
        assert.equal(list.length, 2);
        for (const item of list) {
            assert.equal(await readFile(join(item.installPath, "test-revision"), "utf8"), label);
        }
        return list;
    };
    const update = (kind, ref) => {
        const result = install(kind, ref);
        assert.equal(result.status, 0, result.stderr + result.stdout);
    };
    const legacy = join(cache, "agentix", "claude-marketplace");
    await cp(remote, legacy, { recursive: true });
    claude("marketplace", "add", legacy);
    claude("install", plugin);
    assert.equal((await json(settings)).extraKnownMarketplaces.agentix.source.source, "directory");

    update("heads", "main");
    const marketplace = await assertSource("main");
    await assertPlugins("initial");
    await writeFile(join(marketplace, ".git", "agentix-test"), "reused");
    claude("disable", plugin, "--scope", "user");

    await commit("advanced main at the same plugin version");
    update("heads", "main");
    assert.equal(await readFile(join(marketplace, ".git", "agentix-test"), "utf8"), "reused");
    const updated = await assertPlugins("advanced main at the same plugin version");
    assert.equal(updated.find(item => item.id === plugin).enabled, false);

    update("heads", "feature/test");
    await assertSource("feature/test");
    await assertPlugins("feature");
    assert.notEqual(install("heads", "missing").status, 0);
    await assertSource("feature/test");
    await assertPlugins("feature");

    exec("make", "plugin", "HOSTS=claude", "PLUGIN_TAG=1.2.3");
    await assertSource("1.2.3");
    await assertPlugins("initial");

    // Copy only the user configuration to a machine with an empty plugin cache.
    const other = join(root, "other-claude");
    await mkdir(other);
    await cp(settings, join(other, "settings.json"));
    env.CLAUDE_CONFIG_DIR = other;
    env.CLAUDE_CODE_PLUGIN_CACHE_DIR = join(other, "plugins");
    update("tags", "1.2.3");
    const installed = await assertPlugins("initial");
    assert.ok(installed.every(item => item.installPath.startsWith(other + "/")));

    git("branch", "1.2.3", "feature/test");
    const ambiguous = install("tags", "1.2.3");
    assert.notEqual(ambiguous.status, 0);
    assert.match(ambiguous.stderr, /a branch has the same name/);
    await assertPlugins("initial");
});
