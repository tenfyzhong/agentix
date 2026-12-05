import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import vm from "node:vm";

export function loadPlugin(obsidian = {}, globals = {}, modules = {}) {
    const module = { exports: {} };
    const filename = new URL("../../obsidian/taskix-sync/main.js", import.meta.url);
    // Obsidian evaluates plugin source with the app's module loader.
    const require = createRequire(import.meta.url);
    vm.runInNewContext(readFileSync(filename, "utf8"), {
        module, exports: module.exports, console, process, AbortController, setTimeout, clearTimeout,
        require: (id) => id === "obsidian" ? {
            Plugin: class {}, PluginSettingTab: class {}, ...obsidian,
        } : modules[id] || require(id),
        ...globals,
    }, { filename: filename.pathname });
    return module.exports;
}

export const copy = (value) => JSON.parse(JSON.stringify(value));

export async function fixture(overrides = {}) {
    const { SyncEngine } = loadPlugin();
    const row = {
        kind: "task", id: "task_one", project_id: "prj_one", path: "Tasks/Projects/Demo/Tasks/One.md",
        revision: 1, status: "TODO", properties: { status: "TODO", completed_at: null },
    };
    const state = { documents: { root: "/vault", directory: "Tasks" }, notes: [row] };
    const files = new Map([[row.path, { id: row.id, task_id: row.id, revision: 1, status: "TODO", completed_at: null, custom: "keep" }]]);
    const calls = [], notices = [];
    let engine;
    const io = {
        connection: async () => ({ documents: copy(state.documents) }),
        lookup: async (id) => copy(state.notes.find((note) => note.id === id) || null),
        openNotes: () => [...files].map(([path, properties]) => ({ path, properties: copy(properties) })),
        read: async (path) => copy(files.get(path)),
        patch: async (path, expected, properties) => {
            const file = files.get(path);
            if (!file || file.id !== expected.id || file.revision !== expected.revision || JSON.stringify(file.status) !== JSON.stringify(expected.status)) return false;
            Object.assign(file, copy(properties));
            engine.observe(path, copy(file));
            return true;
        },
        execute: async (args) => {
            calls.push(copy(args));
            const command = args[1];
            const status = { done: "DONE", approve: "COMPLETED", block: "BLOCKED", wait: "WAITING_USER", cancel: "CANCELLED", retry: "TODO", reopen: "TODO" }[command];
            if (!status) throw new Error("Unsupported fixture command");
            row.status = status;
            row.revision++;
            row.properties.status = status;
            Object.assign(files.get(row.path), { status, revision: row.revision });
            engine.observe(row.path, copy(files.get(row.path)));
            return { ok: true, result: copy(row), projection_pending: null };
        },
        notice: (message) => notices.push(message),
        ...overrides,
    };
    engine = new SyncEngine(io);
    await engine.initialize();
    return {
        engine, io, state, row, files, calls, notices,
        edit(status) {
            const file = files.get(row.path);
            file.status = status;
            engine.observe(row.path, copy(file));
        },
    };
}

export async function connectionFixture(directory = "11-Agents", globals = {}, { storage = new Map(), leaves = [] } = {}) {
    const notices = [], requests = [], commands = [], buttons = [], views = [];
    const vaultEvents = new Map(), metadataEvents = new Map(), workspaceEvents = new Map();
    class TFile {}
    const file = new TFile();
    const manifestDir = ".custom-config/plugins/taskix-sync";
    let settingsTab;
    const Plugin = loadPlugin({
        TFile,
        parseYaml: JSON.parse,
        PluginSettingTab: class { constructor() { this.containerEl = { empty() {} }; } },
        Notice: class {
            constructor(message) { this.message = message; this.hidden = false; notices.push(this); }
            hide() { this.hidden = true; }
        },
        Setting: class {
            setName() { return this; }
            setDesc() { return this; }
            addText(callback) {
                callback({ setValue() { return this; }, onChange() { return this; } });
                return this;
            }
            addButton(callback) {
                const button = {
                    setButtonText(value) { this.text = value; return this; },
                    setDisabled(value) { this.disabled = value; return this; },
                    onClick(handler) { this.click = handler; return this; },
                };
                buttons.push(button); callback(button); return this;
            }
        },
    }, globals, {
        "node:fs": { realpathSync: (path) => path },
        [resolve("/vault", manifestDir, "service-client.cjs")]: {
            requestTaskix(request, options) {
                return new Promise((resolve, reject) => requests.push({ ...request, options, resolve, reject }));
            },
        },
    });
    const plugin = new Plugin();
    plugin.manifest = { dir: manifestDir };
    plugin.app = {
        loadLocalStorage: key => storage.has(key) ? copy(storage.get(key)) : null,
        saveLocalStorage: (key, value) => storage.set(key, copy(value)),
        vault: { adapter: { getBasePath: () => "/vault" }, on: (name, handler) => vaultEvents.set(name, handler), getAbstractFileByPath() { return null; } },
        metadataCache: { on: (name, handler) => metadataEvents.set(name, handler) },
        workspace: { iterateAllLeaves: callback => leaves.forEach(callback), onLayoutReady() {}, on: (name, handler) => workspaceEvents.set(name, handler), getLeavesOfType() { return []; } },
    };
    plugin.loadData = async () => ({ configPath: "/config.toml" });
    plugin.addSettingTab = (tab) => { settingsTab = tab; };
    plugin.addCommand = (command) => commands.push(command);
    plugin.registerEvent = () => {};
    plugin.registerBasesView = (type) => views.push(type);
    await plugin.onload();
    settingsTab.display();
    return {
        plugin, file, storage, notices, requests, commands, views, vaultEvents, metadataEvents, workspaceEvents, button: buttons[0],
        reply(error, index = requests.length - 1, result) {
            result ??= requests[index].args.includes("show") ? null : { protocol_version: 1, documents: { root: "/vault", directory } };
            if (error) requests[index].reject(new Error(error));
            else requests[index].resolve({ schema_version: 1, ok: true, result });
        },
    };
}
