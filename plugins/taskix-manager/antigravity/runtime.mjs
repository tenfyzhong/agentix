import { createHash, randomUUID } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { mkdir, readdir, readFile, rename, rm, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import { isAbsolute, join } from 'node:path';
import { runHook, registerExtension, trackingEnabled } from '../runtime.mjs';
import { hostEnvironment } from '../decision-provider.mjs';
import { runTaskix, buildArgs, HOOK_IPC_TIMEOUT_MS } from '../taskix-cli.mjs';
import { assignmentFromPrompt, transcriptConversation } from '../conversation.mjs';

export function hostKey(pid = process.ppid) {
    const started = execFileSync('ps', ['-p', String(pid), '-o', 'lstart='], { encoding: 'utf8' }).trim();
    if (!started) throw new Error('Antigravity parent process is unavailable');
    return `${pid}-${started}`;
}
const dataRoot = env => env.TASKIX_ANTIGRAVITY_DATA_DIR ?? join(homedir(), '.local/share/taskix/antigravity');
const digest = value => createHash('sha256').update(value).digest('hex');

// The desktop MCP transport has no conversation ID. Match the native PreToolUse
// receipt without storing tool input or depending on JSON object key order.
function requestDigest(args) {
    return digest(JSON.stringify(args, (_, value) => value && typeof value === 'object' && !Array.isArray(value)
        ? Object.fromEntries(Object.keys(value).sort().map(key => [key, value[key]])) : value));
}

function taskixArguments(call) {
    if (call?.name === 'taskix') return call.args;
    if (call?.name === 'call_mcp_tool' && call.args?.ToolName === 'taskix' &&
        call.args.ServerName === 'taskix-manager_taskix') return call.args.Arguments;
}

export function createAntigravityTool(options = {}) {
    let tool;
    registerExtension({ on() {}, registerTool: value => { tool = value; } }, 'antigravity', options.runner ?? runTaskix,
        undefined, undefined, options.routing);
    return async (requestId, params, identity, signal) => {
        if (!identity?.session_id || !identity.cwd || identity.ready !== true) throw new Error('Antigravity identity is not available yet');
        if (params?.method === undefined) buildArgs(params?.args);
        return tool.execute(requestId, params, signal, undefined, {
            cwd: identity.cwd, turnId: identity.turn_id,
            sessionManager: { getSessionId: () => identity.session_id },
        });
    };
}

/** Native hook processes share only identity and routing receipts with their MCP child. */
export function createAntigravityHooks(options = {}) {
    const host = digest(options.key ?? hostKey());
    const hookRunner = options.hookRunner ?? runHook, runner = options.runner ?? runTaskix;
    const scopedRunner = (args, scoped) => runner(args, { ...scoped,
        executor: `agent:antigravity:${scoped.session}`, timeout: HOOK_IPC_TIMEOUT_MS });
    const loadEnvironment = cwd => hostEnvironment({ config: options.config, cwd });
    const resolveRoot = async env => options.root ?? process.env.TASKIX_ANTIGRAVITY_DATA_DIR
        ?? dataRoot(env ?? await loadEnvironment());
    let pending = Promise.resolve();
    const readIdentity = async path => {
        try { return JSON.parse(await readFile(path, 'utf8')); }
        catch (error) { if (error.code === 'ENOENT') return null; throw error; }
    };
    async function desktopSessions(root) {
        const directory = join(root, host);
        let files;
        try { files = await readdir(directory); }
        catch (error) { if (error.code === 'ENOENT') return null; throw error; }
        const sessions = await Promise.all(files.filter(file => file.endsWith('.json'))
            .map(file => readIdentity(join(directory, file))));
        return sessions.filter(Boolean);
    }
    async function identities() {
        const root = await resolveRoot();
        return await desktopSessions(root) ?? [await readIdentity(join(root, `${host}.json`))].filter(Boolean);
    }
    async function heartbeat(signal, onError) {
        for (const session of await identities()) {
            if (signal.aborted) return;
            if (!session.ready || session.interrupted) continue;
            try {
                await scopedRunner(['hook', 'heartbeat'], { cwd: session.cwd, session: session.session_id, signal });
            } catch (error) { if (!signal.aborted) onError(error); }
        }
    }
    async function endSessions(onError) {
        await Promise.all((await identities()).map(session =>
            hookRunner({ ...session, hook_event_name: 'SessionEnd' }, scopedRunner, options.routing).catch(onError)));
    }
    async function identity(args) {
        const root = await resolveRoot();
        const sessions = await desktopSessions(root);
        if (!sessions) return readIdentity(join(root, `${host}.json`));
        if (!args) return null;
        const receipt = requestDigest(args);
        const matches = sessions.filter(session => session.request_digest === receipt);
        return matches.length === 1 ? matches[0] : null;
    }
    async function save(root, path, value) {
        await mkdir(root, { recursive: true, mode: 0o700 });
        const temporary = `${path}.${randomUUID()}.tmp`;
        try {
            await writeFile(temporary, JSON.stringify(value), { mode: 0o600, flag: 'wx' });
            await rename(temporary, path);
        } finally { await rm(temporary, { force: true }); }
    }
    async function handle(value) {
        const receivedAt = Date.now();
        if (typeof value.conversationId !== 'string' || !value.conversationId ||
            !Array.isArray(value.workspacePaths) ||
            value.workspacePaths.some(path => typeof path !== 'string' || !isAbsolute(path)) ||
            typeof value.transcriptPath !== 'string' || !isAbsolute(value.transcriptPath)) {
            throw new Error('Invalid Antigravity hook identity');
        }
        const names = ['SessionStart', 'PreInvocation', 'PostInvocation', 'PreToolUse', 'PostToolUse', 'Stop'];
        if (!names.includes(value.hookEventName)) throw new Error('Unsupported Antigravity hook event');
        const event = { session_id: value.conversationId, cwd: value.workspacePaths[0], transcript_path: value.transcriptPath };
        const env = event.cwd && hookRunner === runHook && runner === runTaskix && !options.routing?.env
            ? await loadEnvironment(event.cwd) : undefined;
        // Desktop conversations share a language server. Newer App payloads can
        // include hookEventName just like the CLI, which uses antigravity-cli/brain.
        const desktop = options.client === 'antigravity_app' ||
            event.transcript_path.replaceAll('\\', '/').includes('/antigravity/brain/');
        const base = await resolveRoot(env);
        const root = desktop ? join(base, host) : base;
        const path = join(root, `${desktop ? digest(event.session_id) : host}.json`);
        const previous = await readIdentity(path);
        const same = previous?.session_id === event.session_id;
        const state = { ...(same ? previous : {}), ...event, ...(options.client && { client: options.client }), ready: false };
        if (desktop) {
            const args = value.hookEventName === 'PreToolUse' && taskixArguments(value.toolCall);
            state.request_digest = args ? requestDigest(args) : undefined;
        }
        if (previous && (!same || !event.cwd)) state.previous_session = {
            session_id: previous.session_id, cwd: previous.cwd, transcript_path: previous.transcript_path,
        };
        // App conversations outside a project have no workspace and must clear any prior MCP binding.
        if (event.cwd || previous) await save(root, path, event.cwd ? state : null);
        if (state.previous_session) {
            await hookRunner({ ...state.previous_session, hook_event_name: 'SessionEnd' }, scopedRunner, options.routing);
            delete state.previous_session;
        }
        const contexts = [];
        // Allow delegates to native permission policy; it does not auto-approve tools.
        let decision = value.hookEventName === 'PreToolUse' ? { decision: 'allow' } : undefined;
        if (!event.cwd) return decision ?? {};
        const routing = { ...options.routing, ...(env && { env }), structuredTool: true, explicitIdentity: false };
        const invoke = (name, extra = {}) => hookRunner({ ...event, hook_event_name: name, ...extra }, scopedRunner, routing);
        const collect = result => {
            const content = result?.hookSpecificOutput?.additionalContext;
            if (content) contexts.push(content);
        };
        if (!await trackingEnabled({cwd:event.cwd,session:event.session_id}, scopedRunner)) {
            const reason = String(value.terminationReason ?? '').toLowerCase().replace(/^terminal_/, '');
            const interrupted = value.fullyIdle === true && ['cancelled', 'interrupted', 'user_canceled', 'user_cancelled'].includes(reason);
            const lifecycle = value.hookEventName === 'Stop' ? (interrupted ? 'Interrupt' : 'Stop') : value.hookEventName === 'SessionStart' ? 'SessionStart' : 'PostToolUse';
            await invoke(lifecycle, { willContinue: value.fullyIdle === false });
            state.ready = true;
            await save(root, path, state);
            return decision ?? {};
        }
        if (value.hookEventName === 'SessionStart') collect(await invoke('SessionStart'));
        else if (value.hookEventName === 'PreInvocation') {
            const capture = await transcriptConversation(event.transcript_path, { currentOnly: true, maxBytes: 1024 * 1024, sessionId: event.session_id });
            state.turn_id = capture.turn_id;
            state.interrupted = false;
            const prompt = capture.messages.find(message => message.role === 'user')?.text;
            const unrouted = state.turn_id && prompt && state.routed_turn !== state.turn_id;
            const assignment = unrouted && assignmentFromPrompt(prompt);
            // Establish the assignment receipt before the pre-tool hook can
            // suggest a different Job from general session context.
            if (assignment) collect(await invoke('UserPromptSubmit', { turn_id: state.turn_id, prompt }));
            collect(await invoke('PreToolUse', { turn_id: state.turn_id,
                ...(state.routed_turn !== state.turn_id ? { submitted_at_ms: receivedAt } : {}) }));
            if (unrouted) {
                if (!assignment) collect(await invoke('UserPromptSubmit', { turn_id: state.turn_id, prompt }));
                state.routed_turn = state.turn_id;
            }
        } else if (value.hookEventName === 'Stop') {
            const reason = String(value.terminationReason ?? '').toLowerCase().replace(/^terminal_/, '');
            state.interrupted = value.fullyIdle === true && ['cancelled', 'interrupted', 'user_canceled', 'user_cancelled'].includes(reason);
            await invoke(state.interrupted ? 'Interrupt' : 'Stop', { turn_id: state.turn_id, willContinue: value.fullyIdle === false });
        } else {
            const result = await invoke(value.hookEventName === 'PostInvocation' ? 'PostToolUse' : value.hookEventName, { turn_id: state.turn_id });
            const notice = result?.hookSpecificOutput?.additionalContext;
            if (value.hookEventName === 'PreToolUse' && /^Human Issue work has been cancelled\./m.test(notice ?? '')) {
                decision = { decision: 'deny', reason: notice };
            }
        }
        state.ready = true;
        await save(root, path, state);
        return decision ?? (contexts.length ? { injectSteps: contexts.map(ephemeralMessage => ({ ephemeralMessage })) } : {});
    }
    return { identity, identities, heartbeat, endSessions, handle(value) {
        const result = pending.then(() => handle(value));
        pending = result.catch(() => {});
        return result;
    } };
}
