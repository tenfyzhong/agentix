import assert from "node:assert/strict";
import { test } from "node:test";
import { cp, mkdir, mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { fileURLToPath, pathToFileURL } from "node:url";
import { dirname, join, posix } from "node:path";
import { tmpdir } from "node:os";

const root = new URL("../", import.meta.url);
const readJson = async (path) =>
    JSON.parse(await readFile(new URL(path, root), "utf8"));

async function assertOmpSkill(packageRoot) {
    // OMP installs the marketplace plugin, whose skills directory is canonical.
    await assert.rejects(readFile(new URL("skills/taskix-manager/SKILL.md", packageRoot)), { code: "ENOENT" });
    const entry = new URL("plugins/taskix-manager/skills/taskix-manager/SKILL.md", packageRoot);
    const content = await readFile(entry, "utf8");
    assert.match(content, /^name: taskix-manager$/m);
    assert.match(content, /^description: .+/m);
    const shared = new URL("skills/taskix-manager/", root);
    const bundled = new URL("plugins/taskix-manager/skills/taskix-manager/", packageRoot);
    const files = await readdir(shared, { recursive: true, withFileTypes: true });
    for (const file of files.filter(file => file.isFile())) {
        const source = join(file.parentPath, file.name);
        const relative = source.slice(fileURLToPath(shared).length).replaceAll("\\", "/");
        const actual = await readFile(new URL(relative, bundled), "utf8");
        assert.equal(actual, await readFile(source, "utf8"), `OMP must bundle the complete shared ${relative}`);
        if (!relative.endsWith(".md")) continue;
        for (const [, target] of actual.matchAll(/\[[^\]]+\]\(([^\s)]+)\)/g)) {
            if (/^[a-z]+:|^#/i.test(target)) continue;
            const destination = new URL(target, new URL(relative, bundled));
            assert.ok(destination.href.startsWith(bundled.href), `skill:// links must stay inside the skill: ${target}`);
            await readFile(destination, "utf8");
        }
    }
}

test("OMP marketplace plugin uses the canonical workflow without root copies", async () => {
    await assertOmpSkill(new URL("../../", root));
});

test("Pi and OMP remote packages load without external npm dependencies", async () => {
    const repository = new URL("../../", root);
    const pkg = await readJson("../../package.json");
    const plugin = await readJson("package.json");
    for (const host of ["pi", "omp"]) {
        assert.ok(pkg[host], `root package must declare ${host} resources`);
        for (const kind of host === "pi" ? ["extensions", "skills"] : ["extensions"]) {
            assert.deepEqual(
                pkg[host][kind],
                [
                    ...plugin[host][kind].map(path => `./plugins/taskix-manager/${path.replace(/^\.\//, "")}`),
                    ...(kind === "extensions" ? [`./plugins/agentix-bridge/extensions/${host}.ts`] : []),
                ],
            );
        }
    }

    const directory = await mkdtemp(`${tmpdir()}/agentix-pi-install-`);
    const npmCache = await mkdtemp(`${tmpdir()}/agentix-npm-cache-`);
    try {
        await mkdir(`${directory}/plugins/taskix-manager`, { recursive: true });
        for (const path of ["package.json", "package-lock.json", "plugins/taskix-manager", "plugins/agentix-bridge"]) {
            await cp(new URL(path, repository), `${directory}/${path}`, {
                recursive: true,
                filter: source => !/[\\/](node_modules|tests)([\\/]|$)/.test(source),
            });
        }
        const runNpm = (command, cwd) => execFileSync(
            process.platform === "win32" ? process.execPath : "/bin/sh",
            process.platform === "win32"
                ? [join(dirname(process.execPath), "node_modules/npm/bin/npm-cli.js"), ...command.split(" ").slice(1)]
                : ["-c", `exec ${command}`],
            {
                cwd,
                encoding: "utf8",
                // Use a cold cache and omit development tools, as runtime
                // loading must not depend on a previous npm installation.
                timeout: 120000,
                env: { ...process.env, npm_config_cache: npmCache },
            },
        );
        // Check both package consumers and Git checkout installation layouts.
        const [archive] = JSON.parse(runNpm("npm pack --ignore-scripts --offline --json", directory));
        const consumer = `${directory}/consumer`;
        await mkdir(consumer);
        await writeFile(`${consumer}/package.json`, `${JSON.stringify({ private: true }, null, 2)}\n`);
        await cp(`${directory}/${archive.filename}`, `${consumer}/package.tgz`);
        runNpm("npm install ./package.tgz --omit=dev --ignore-scripts --offline --no-audit --no-fund", consumer);
        for (const host of ["omp", "pi"]) {
            if (host === "pi") {
                runNpm("npm ci --omit=dev --ignore-scripts --offline --no-audit --no-fund", directory);
            }
            const installedRoot = host === "pi" ? directory : `${consumer}/node_modules/${pkg.name}`;
            if (host === "omp") await assertOmpSkill(pathToFileURL(`${installedRoot}/`));
            let entrypoint = join(installedRoot, pkg[host].extensions[0]);
            if (host === "omp") {
                // These adapters contain plain JavaScript. Node cannot load
                // .ts under node_modules; .mjs keeps dependency resolution intact.
                await cp(entrypoint, `${entrypoint}.mjs`);
                entrypoint += ".mjs";
            }
            const { default: install } = await import(
                pathToFileURL(entrypoint)
            );
            const events = [], tools = [];
            install({
                on: event => events.push(event),
                registerTool: tool => tools.push(tool.name),
            });
            assert.equal(events.includes("agent_settled"), host === "pi", `load the ${host} lifecycle adapter`);
            assert.deepEqual(tools, ["taskix"]);
            let bridgeEntry = join(installedRoot, pkg[host].extensions[1]);
            if (host === "omp") { await cp(bridgeEntry, `${bridgeEntry}.mjs`); bridgeEntry += ".mjs"; }
            const { default: installBridge } = await import(pathToFileURL(bridgeEntry));
            const bridge = installBridge({ on: event => events.push(event) });
            assert.equal(typeof bridge.close, "function");
            await bridge.close();
            for (const path of pkg[host].skills ?? []) {
                await readFile(`${installedRoot}/${path}/taskix-manager/SKILL.md`, "utf8");
            }
        }
    } finally {
        await rm(directory, { recursive: true, force: true, maxRetries: 10 });
        await rm(npmCache, { recursive: true, force: true, maxRetries: 10 });
    }
});

test("repository marketplaces resolve the same complete host plugin", async () => {
    const codex = await readJson("../../.agents/plugins/marketplace.json");
    const claude = await readJson("../../.claude-plugin/marketplace.json");
    assert.equal(codex.name, "agentix");
    assert.equal(claude.name, codex.name);
    assert.equal(codex.interface.displayName, "Agentix");
    assert.equal(claude.owner.name, "tenfyzhong");
    for (const [host, marketplace] of [["codex", codex], ["claude", claude]]) {
        assert.ok(marketplace.plugins.length >= 1);
        const entry = marketplace.plugins.find(plugin => plugin.name === "taskix-manager");
        assert.equal(entry.name, "taskix-manager");
        const source = host === "codex" ? entry.source.path : entry.source;
        assert.equal(source, "./plugins/taskix-manager");
        const manifest = await readJson(`../../${source}/.${host}-plugin/plugin.json`);
        assert.equal(manifest.name, entry.name);
        assert.equal(manifest.version, (await readJson("package.json")).version);
    }
    assert.equal(codex.plugins[0].source.source, "local");
    assert.deepEqual(codex.plugins[0].policy, {
        installation: "AVAILABLE",
        authentication: "ON_INSTALL",
    });
    assert.equal(codex.plugins[0].category, "Productivity");
});

test("hosts discover shared hooks once and load only their own interruption events", async () => {
    for (const host of ["codex", "claude"]) {
        const manifest = await readJson(`.${host}-plugin/plugin.json`);
        assert.equal(manifest.name, "taskix-manager");
        assert.deepEqual(
            manifest.hooks,
            host === "codex" ? ["./hooks/hooks.json", "./hooks/codex.json"] : "./hooks/claude.json",
            "load shared hooks once and keep Codex events out of Claude config",
        );
        assert.equal(manifest.skills, "./skills/");
    }
    const claude = await readJson("hooks/claude.json");
    assert.deepEqual(Object.keys(claude.hooks), ["PostToolUseFailure"]);
    assert.equal(claude.hooks.PostToolUseFailure[0].hooks[0].timeout, 3);
    const codex = await readJson("hooks/codex.json");
    assert.deepEqual(Object.keys(codex.hooks), ["Interrupt"]);
    assert.equal(codex.hooks.Interrupt.length, 1);
    assert.equal(codex.hooks.Interrupt[0].hooks.length, 1);
    assert.equal(codex.hooks.Interrupt[0].hooks[0].timeout, 3);
    assert.equal(codex.hooks.Interrupt[0].hooks[0].type, "command");
    const config = await readJson("hooks/hooks.json");
    assert.deepEqual(Object.keys(config.hooks).sort(), [
        "PostToolUse",
        "PreCompact",
        "PreToolUse",
        "SessionEnd",
        "SessionStart",
        "Stop",
        "UserPromptSubmit",
    ]);
    for (const [event, groups] of Object.entries(config.hooks)) {
        assert.equal(groups.length, 1, event);
        assert.equal(groups[0].hooks.length, 1, event);
        assert.ok([undefined, "", "*"].includes(groups[0].matcher));
        const hook = groups[0].hooks[0];
        assert.equal(hook.type, "command");
        assert.equal(hook.timeout, ["PreCompact", "SessionEnd"].includes(event) ? 3 : 30);
    }
});

test("package manifests select one host-specific extension and the shared skill", async () => {
    const pkg = await readJson("package.json");
    for (const host of ["pi", "omp"]) {
        assert.deepEqual(pkg[host].extensions, [`./extensions/${host}.ts`]);
        if (host === "pi") assert.deepEqual(pkg[host].skills, ["./skills"]);
        else await readFile(new URL("skills/taskix-manager/SKILL.md", root), "utf8");
        const { default: install } = await import(
            new URL(pkg[host].extensions[0], root)
        );
        const handlers = new Map(),
            tools = [];
        install({
            on: (event, handler) => {
                assert.ok(!handlers.has(event), event);
                handlers.set(event, handler);
            },
            registerTool: (tool) => tools.push(tool),
        });
        assert.deepEqual([...handlers.keys()].sort(), [
            "agent_end",
            ...(host === "pi" ? ["agent_settled"] : []),
            "agent_start",
            "before_agent_start",
            "session_before_compact",
            "session_shutdown",
            "session_start",
        ]);
        assert.deepEqual(
            tools.map((tool) => tool.name),
            ["taskix"],
        );
    }
});

test("npm package contains all host manifests, hooks and resources but no tests", async () => {
    const pkg = await readJson("package.json");
    assert.ok(
        Array.isArray(pkg.files),
        "declare the plugin's installable files explicitly",
    );
    const command = "npm pack --dry-run --json --ignore-scripts --offline";
    const output = execFileSync(
        process.platform === "win32" ? "cmd.exe" : "/bin/sh",
        process.platform === "win32"
            ? ["/d", "/s", "/c", `"${command}"`]
            : ["-c", command],
        {
            cwd: fileURLToPath(root),
            encoding: "utf8",
            timeout: 30000,
            windowsVerbatimArguments: process.platform === "win32",
        },
    );
    const files = JSON.parse(output)[0].files.map((file) => file.path);
    // Claude Code discovers a root .mcp.json even without a manifest entry.
    await assert.rejects(readFile(new URL(".mcp.json", root)), { code: "ENOENT" });
    assert.ok(!files.includes(".mcp.json"), "Claude must not discover the Codex MCP server");
    for (const path of [
        ".codex-plugin/plugin.json",
        "codex/mcp.json",
        "codex/server.mjs",
        ".claude-plugin/plugin.json",
        "package.json",
        "hooks/hooks.json",
        "hooks/codex.json",
        "hooks/claude.json",
        "hooks/run.mjs",
        "runtime.mjs",
        "taskix-cli.mjs",
        "routing-context.mjs",
        "conversation.mjs",
        "discussion.mjs",
        "jev.mjs",
        "decision-provider.mjs",
        "jev-io.mjs",
        "routing-state.mjs",
        "jev-metrics.mjs",
        "metrics-schema.sql",
        "metrics-schema.md",
        "extensions/pi.ts",
        "extensions/omp.ts",
        "skills/taskix-manager/SKILL.md",
        "skills/taskix-manager/references/commands.md",
        "obsidian/taskix-sync/manifest.json",
        "obsidian/taskix-sync/main.js",
        "obsidian/taskix-sync/service-client.cjs",
        "obsidian/taskix-sync/styles.css",
        "README.md",
    ])
        assert.ok(files.includes(path), `missing packaged file: ${path}`);
    assert.ok(!files.some((path) => path.startsWith("tests/") || path.startsWith("vendor/")));
    assert.ok(
        !files.includes("obsidian/README.md"),
        "the Obsidian user guide belongs in the Wiki rather than the plugin package",
    );
    for (const obsolete of ["routing-delegation.mjs", "routing-decision.mjs", "skills/taskix-manager/references/routing-classifier.md"]) {
        assert.ok(!files.includes(obsolete), `obsolete classifier file packaged: ${obsolete}`);
    }
    for (const path of files.filter(path => path.endsWith(".md"))) {
        const prose = (await readFile(new URL(path, root), "utf8"))
            .replace(/```[\s\S]*?```/g, "")
            .replace(/`[^`\n]*`/g, "");
        for (const [, target] of prose.matchAll(/\[[^\]]+\]\(([^\s)]+)\)/g)) {
            if (/^[a-z]+:|^#/i.test(target)) continue;
            const destination = posix.normalize(posix.join(posix.dirname(path), decodeURIComponent(target.split("#")[0])));
            assert.ok(files.includes(destination), `${path}: link ${target} is missing from the installed package`);
        }
    }
});
