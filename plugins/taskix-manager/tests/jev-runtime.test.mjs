import assert from "node:assert/strict";
import { test } from "node:test";
import { mkdtemp, rm, readFile, writeFile, readdir } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { runHook, registerExtension } from "./support/runtime.mjs";
import { choiceAnswers } from "./support/jev.mjs";

for (const host of ["codex","claude","pi","omp"]) test(`${host}_explicit_im_issue_is_reread_even_when_not_in_candidate_page`,async t=>{
    const cacheDir=await mkdtemp(join(tmpdir(),"taskix-im-issue-"));t.after(()=>rm(cacheDir,{recursive:true,force:true}));
    const issue={id:"issue_requested",project_id:"p",revision:4,content_hash:"fresh",status:"TODO",title:"Login",requirement:"Passkey login",acceptance:"Users can log in"};
    const calls=[];
    const runner=async args=>{
        calls.push(args);
        if(args[0]==="routing")return {result:{project_id:"p",issue_candidates:[],routing:{complete:true,candidates:[]}}};
        if(args[0]==="obsidian")return {result:{id:issue.id}};
        if(args[0]==="issue")return {result:{issue,milestone:null}};
        if(args[0]==="hook")return {result:{}};
        assert.fail(`Unexpected operation ${args}`);
    };
    const routing={env,cacheDir,fetch:async(_url,init)=>({ok:true,json:async()=>choiceAnswers(JSON.parse(init.body),{intent:"work",route:"new_job",issue:"none",review_policy:"required"})})};
    const prompt=`Taskix Issue request: ${issue.id}\nImplement passkey login.`;
    let content;
    if(host==="codex"||host==="claude")content=(await runHook({session_id:"s",cwd:"/work",turn_id:"t",hook_event_name:"UserPromptSubmit",prompt},runner,routing)).hookSpecificOutput.additionalContext;
    else {
        const handlers=new Map();registerExtension({on:(n,h)=>handlers.set(n,h),registerTool(){}},host,runner,globalThis,undefined,routing);
        content=(await handlers.get("before_agent_start")({prompt},{cwd:"/work",sessionManager:{getSessionId:()=>"s"}})).message.content;
    }
    assert.match(content,/issue_requested/);
    assert.deepEqual(calls.filter(a=>["obsidian","issue"].includes(a[0])),[["obsidian","sync",issue.id],["issue","show",issue.id]]);
});

const env = { TASKIX_DECISION_ENABLED: "true", TASKIX_DECISION_URL: "https://jev.test/v1/systemone", TASKIX_DECISION_API_KEY: "private" };
const job = {id:"job_a",project_id:"p",revision:1,status:"PENDING_REVIEW",title:"Login",prompt:"Fix login",review_policy:"required"};
async function fixture(t, choice="followup:job_a") {
    const cacheDir=await mkdtemp(join(tmpdir(),"taskix-routing-test-"));
    t.after(()=>rm(cacheDir,{recursive:true,force:true}));
    const context={project_id:"p",previous_job:job,issue_candidates:[{id:"issue_other",project_id:"p",status:"TODO",requirement:"Unrelated Issue body"}]};
    const calls=[];
    let requests=0;
    const runner=async args=>{
        calls.push(args);
        if(args[0]==="context")return {result:context};
        if(args[1]==="snapshot")return {result:{...context,routing:{complete:true,candidates:[{job,tasks:[]}]}}};
        if(args[1]==="candidates")return {result:{complete:true,candidates:[{job,tasks:[]}]}};
        if(args[1]==="revision")return {result:job};
        if(args[0]==="hook")return {result:{issue_cancellations:context.issue_cancellations || []}};
        assert.fail(`Unexpected write ${args}`);
    };
    const routing={env,cacheDir,fetch:async(_url,init)=>{
        requests++;
        const q=JSON.parse(init.body).questions;
        return {ok:true,json:async()=>({answers:Object.fromEntries(Object.entries(q).map(([id,v])=>{
            const discussion=choice==="discussion"||choice.startsWith("discussion:");
            const owner=discussion?(choice.includes(":")?Object.keys(q.route.criteria).find(k=>k.endsWith(":"+choice.split(":")[1])):"new_job"):choice;
            const selected=id==="review_policy"?"required":id==="intent"?(discussion?"question":"work"):id==="route"?owner:"none";
            return [id,{type:"choice",choice:selected,confidence:.99,probabilities:Object.fromEntries(Object.keys(v.criteria).map(k=>[k,k===selected?1:0]))}];
        }))})};
    }};
    const event={session_id:"session",cwd:"/work",turn_id:"turn_1"};
    return {runner,routing,event,context,calls,requests:()=>requests};
}

test("hook_routes_before_model_and_suppresses_repeated_tool_context",async t=>{
    const f=await fixture(t);
    const start=await runHook({...f.event,hook_event_name:"SessionStart"},f.runner,f.routing);
    assert.ok(!start.hookSpecificOutput.additionalContext.includes("Unrelated Issue body"));
    const prompt=await runHook({...f.event,hook_event_name:"UserPromptSubmit",prompt:"Create PR"},f.runner,f.routing);
    assert.match(prompt.hookSpecificOutput.additionalContext,/job followup/);
    assert.ok(!prompt.hookSpecificOutput.additionalContext.includes("Unrelated Issue body"));
    assert.ok(prompt.hookSpecificOutput.additionalContext.length<1800);
    for(let i=0;i<3;i++)assert.deepEqual(await runHook({...f.event,hook_event_name:"PreToolUse"},f.runner,f.routing),{});
    assert.equal(f.requests(),1);
    f.context.issue_cancellations=[{id:"issue_cancelled",job_id:"job_a"}];
    const cancel=await runHook({...f.event,hook_event_name:"PostToolUse"},f.runner,f.routing);
    assert.match(cancel.hookSpecificOutput.additionalContext,/cancelled/);
});

test("uncertain_prompt_returns_to_main_agent_and_next_turn_is_not_suppressed",async t=>{
    const f=await fixture(t,"uncertain");
    const prompt=await runHook({...f.event,hook_event_name:"UserPromptSubmit",prompt:"Continue"},f.runner,f.routing);
    assert.match(prompt.hookSpecificOutput.additionalContext,/Agent/);
    assert.match(prompt.hookSpecificOutput.additionalContext,/Unrelated Issue body/);
    assert.match(prompt.hookSpecificOutput.additionalContext,/current Agent/);
    assert.doesNotMatch(prompt.hookSpecificOutput.additionalContext,/Delegate once|Snapshot:/);
    assert.deepEqual(await runHook({...f.event,hook_event_name:"PreToolUse"},f.runner,f.routing),{});
    const next=await runHook({...f.event,turn_id:"turn_2",hook_event_name:"PreToolUse"},f.runner,f.routing);
    assert.match(next.hookSpecificOutput.additionalContext,/Resolve whether/);
});

test("disabled_prompt_hook_injects_local_workflow_without_classification",async t=>{
    const f=await fixture(t);
    f.routing.env={};
    const prompt=await runHook({...f.event,hook_event_name:"UserPromptSubmit",prompt:"Create PR"},f.runner,f.routing);
    assert.match(prompt.hookSpecificOutput.additionalContext,/"project_id":"p"/);
    assert.doesNotMatch(prompt.hookSpecificOutput.additionalContext,/Taskix route:/);
    const tool=await runHook({...f.event,hook_event_name:"PreToolUse"},f.runner,f.routing);
    assert.match(tool.hookSpecificOutput.additionalContext,/Unrelated Issue body/);
    assert.equal(f.requests(),0);
});

for(const host of ["pi","omp"])test(`${host}_classifies_before_agent_start`,async t=>{
    const f=await fixture(t,"new_job"),handlers=new Map();
    registerExtension({on:(n,h)=>handlers.set(n,h),registerTool(){}},host,f.runner,globalThis,undefined,f.routing);
    const result=await handlers.get("before_agent_start")({prompt:"Implement search"},{cwd:"/work",sessionManager:{getSessionId:()=>"session"}});
    assert.match(result.message.content,/new_job/);
    assert.match(result.message.content, /^Taskix route: new_job\..*job\.begin.*must use batch/i);
    assert.ok(!result.message.content.includes("Unrelated Issue body"));
    assert.equal(f.requests(),1);
});

test("shared_manifest_registers_prompt_routing_and_package_includes_router",async()=>{
    const hooks=JSON.parse(await readFile(new URL("../hooks/hooks.json",import.meta.url),"utf8"));
    assert.equal(hooks.hooks.UserPromptSubmit[0].hooks[0].timeout,30);
    const pkg=JSON.parse(await readFile(new URL("../package.json",import.meta.url),"utf8"));
    assert.ok(pkg.files.includes("jev.mjs"));
    assert.ok(pkg.files.includes("routing-state.mjs"));
});

for (const eventName of ["Stop", "Interrupt", "SessionEnd"])test(`${eventName}_clears_prompt_receipt`,async t=>{
    const f=await fixture(t);
    await runHook({...f.event,hook_event_name:"UserPromptSubmit",prompt:"Create PR"},f.runner,f.routing);
    await runHook({...f.event,hook_event_name:eventName},f.runner,f.routing);
    const result=await runHook({...f.event,hook_event_name:"PreToolUse"},f.runner,f.routing);
    assert.match(result.hookSpecificOutput.additionalContext,/Resolve whether/);
});

test("claude_receipt_without_turn_id_does_not_leak_into_another_session",async t=>{
    const f=await fixture(t);
    delete f.event.turn_id;
    await runHook({...f.event,hook_event_name:"UserPromptSubmit",prompt:"Create PR"},f.runner,f.routing);
    assert.deepEqual(await runHook({...f.event,hook_event_name:"PreToolUse"},f.runner,f.routing),{});
    const another=await runHook({...f.event,session_id:"another",hook_event_name:"PreToolUse"},f.runner,f.routing);
    assert.match(another.hookSpecificOutput.additionalContext,/Resolve whether/);
});

test("unwritable_receipt_retains_legacy_tool_fallback",async t=>{
    const f=await fixture(t);
    f.routing.cacheDir=new URL("../package.json",import.meta.url).pathname;
    await runHook({...f.event,hook_event_name:"UserPromptSubmit",prompt:"Create PR"},f.runner,f.routing);
    const result=await runHook({...f.event,hook_event_name:"PreToolUse"},f.runner,f.routing);
    assert.match(result.hookSpecificOutput.additionalContext,/Resolve whether/);
});

for (const configuration of [{}, { TASKIX_DECISION_ENABLED: "true" }, { ...env, TASKIX_DECISION_API_KEY: "" }]) {
    test(`disabled_prompt_uses_only_local_snapshot_${JSON.stringify(configuration)}`, async t => {
        const f = await fixture(t);
        f.routing.env = configuration;
        await runHook({ ...f.event, hook_event_name: "UserPromptSubmit", prompt: "Continue" }, f.runner, f.routing);
        assert.deepEqual(f.calls, [["routing", "snapshot"]]);
        assert.equal(f.requests(), 0);
    });
}

for (const hook of ["PreToolUse", "PostToolUse"]) test(`${hook}_routed_turn_uses_only_heartbeat_and_keeps_cancellation`, async t => {
    const f = await fixture(t);
    await runHook({ ...f.event, hook_event_name: "UserPromptSubmit", prompt: "Create PR" }, f.runner, f.routing);
    f.calls.length = 0;
    f.context.issue_cancellations = [{ id: "cancelled_entry", job_id: "job_a" }];
    const result = await runHook({ ...f.event, hook_event_name: hook }, f.runner, f.routing);
    assert.deepEqual(f.calls, [["hook", "heartbeat"]]);
    assert.match(result.hookSpecificOutput.additionalContext, /cancelled_entry/);
});

test("older_heartbeat_without_cancellations_retains_live_context_check", async t => {
    const f = await fixture(t);
    await runHook({ ...f.event, hook_event_name: "UserPromptSubmit", prompt: "Create PR" }, f.runner, f.routing);
    f.calls.length = 0;
    f.context.issue_cancellations = [{ id: "legacy_cancel", job_id: "job_a" }];
    const runner = async args => {
        const result = await f.runner(args);
        return args[0] === "hook" ? { result: {} } : result;
    };
    const result = await runHook({ ...f.event, hook_event_name: "PreToolUse" }, runner, f.routing);
    assert.deepEqual(f.calls, [["hook", "heartbeat"], ["context"]]);
    assert.match(result.hookSpecificOutput.additionalContext, /legacy_cancel/);
});

test("agent_fallback_has_a_total_budget_and_preserves_assignment_references", async t => {
    const f = await fixture(t, "uncertain");
    f.context.job_id = "job_a";
    f.context.task_id = "task_owned";
    f.context.task = { id: "task_owned", reason: "界".repeat(100000) };
    f.context.previous_job = { ...job, prompt: "x".repeat(100000) };
    f.context.issue_candidates = Array.from({ length: 32 }, (_, i) => ({ id: `issue_${i}`, project_id: "p",status: "TODO",requirement: "界".repeat(10000) }));
    const output = await runHook({ ...f.event, hook_event_name: "UserPromptSubmit", prompt: "Continue" }, f.runner, f.routing);
    const content = output.hookSpecificOutput.additionalContext;
    assert.ok(content.length <= 12000, `fallback injected ${content.length} characters`);
    const facts = JSON.parse(content.slice(content.lastIndexOf("\n") + 1));
    assert.equal(facts.task_id, "task_owned");
    assert.equal(facts.job_id, "job_a");
    assert.equal(facts.issue_count, 32);
    assert.equal(facts.issue_ids.length, 32);
    assert.equal(facts.full_sources_required, true);
    assert.ok(!(await readdir(f.routing.cacheDir)).some(name => name.endsWith(".snapshot.json")));
});

test("native_fallback_counts_batch_guidance_in_the_context_budget", async t => {
    const f = await fixture(t, "uncertain");
    f.context.issue_candidates = Array.from({ length: 32 }, (_, i) => ({
        id: `issue_${i}`, project_id: "p", status: "TODO",
        title: "x".repeat(180), requirement: "x".repeat(240 - i * 4),
    }));
    const output = await runHook({ ...f.event, hook_event_name: "UserPromptSubmit", prompt: "Continue" },
        f.runner, { ...f.routing, structuredTool: true });
    const content = output.hookSpecificOutput.additionalContext;
    assert.match(content, /job\.begin.*must use batch/i);
    assert.ok(content.length <= 12000, `fallback injected ${content.length} characters`);
    assert.equal(JSON.parse(content.split("\n").at(-1)).issue_ids.length, 32);
});

test("oversized_prompt_history_defers_without_a_jev_request", async t => {
    const f = await fixture(t);
    const path = join(f.routing.cacheDir, "transcript.jsonl");
    await writeFile(path, JSON.stringify({ type: "user", uuid: "u", message: { role: "user", content: "x".repeat(300000) } }));
    const result = await runHook({ ...f.event, hook_event_name: "UserPromptSubmit", prompt: "Continue", transcript_path: path }, f.runner, f.routing);
    assert.equal(f.requests(), 0);
    assert.match(result.hookSpecificOutput.additionalContext, /history_unavailable/);
    assert.ok(result.hookSpecificOutput.additionalContext.length <= 12000);
});

for (const stalled of ["snapshot"]) test(`prompt_deadline_covers_${stalled}_and_defers`, async t => {
    const f = await fixture(t);
    t.mock.timers.enable({ apis: ["setTimeout"] });
    const entered = Promise.withResolvers();
    const runner = async (args, options) => {
        if (args.includes(stalled)) {
            entered.resolve(options.signal);
            if (!options.signal) throw new Error("Missing shared deadline");
            return new Promise((_, reject) => options.signal.addEventListener("abort", () => reject(options.signal.reason), { once: true }));
        }
        return f.runner(args);
    };
    const pending = runHook({ ...f.event, hook_event_name: "UserPromptSubmit", prompt: "Continue" }, runner, f.routing);
    const settled = pending.then(value => ({ value }), error => ({ error }));
    const signal = await entered.promise;
    t.mock.timers.tick(8000);
    const result = await settled;
    assert.ok(signal instanceof AbortSignal, "Preparation must receive the shared signal");
    assert.equal(signal.aborted, true);
    assert.equal(result.error, undefined);
    assert.match(result.value.hookSpecificOutput.additionalContext, /Agent/);
    assert.equal(f.requests(), 0);
});

test("prompt_preparation_and_jev_share_one_signal", async t => {
    const f = await fixture(t);
    const signals = [];
    const runner = async (args, options) => { signals.push(options.signal); return f.runner(args); };
    const fetch = f.routing.fetch;
    f.routing.fetch = async (url, init) => { signals.push(init.signal); return fetch(url, init); };
    await runHook({ ...f.event, hook_event_name: "UserPromptSubmit", prompt: "Create PR" }, runner, f.routing);
    assert.ok(signals.length >= 3);
    assert.ok(signals.every(signal => signal instanceof AbortSignal && signal === signals[0]));
});

for (const host of ["pi", "omp"]) test(`${host}_snapshot_preparation_is_in_routing_deadline`, async t => {
    const f = await fixture(t), handlers = new Map();
    t.mock.timers.enable({ apis: ["setTimeout"] });
    const entered = Promise.withResolvers();
    const runner = async (args, options) => {
        if (args[1] === "snapshot") {
            entered.resolve(options.signal);
            if (!options.signal) throw new Error("Missing shared deadline");
            return new Promise((_, reject) => options.signal.addEventListener("abort", () => reject(options.signal.reason), { once: true }));
        }
        return f.runner(args);
    };
    registerExtension({ on: (n, h) => handlers.set(n, h), registerTool() {} }, host, runner, globalThis, undefined, f.routing);
    const pending = handlers.get("before_agent_start")({ prompt: "Continue" }, { cwd: "/work", sessionManager: { getSessionId: () => "session" } });
    const settled = pending.then(value => ({ value }), error => ({ error }));
    const signal = await entered.promise;
    t.mock.timers.tick(8000);
    const result = await settled;
    assert.ok(signal instanceof AbortSignal);
    assert.equal(result.error, undefined);
    assert.match(result.value.message.content, /Agent/);
});

test("jev_uses_only_time_remaining_after_preparation", async t => {
    const f = await fixture(t);
    t.mock.timers.enable({ apis: ["setTimeout"] });
    const entered = Promise.withResolvers();
    const runner = async (args, options) => {
        if (args[1] === "snapshot") t.mock.timers.tick(6000);
        return f.runner(args, options);
    };
    f.routing.fetch = async (_url, init) => {
        entered.resolve(init.signal);
        return new Promise((_, reject) => init.signal.addEventListener("abort", () => reject(init.signal.reason), { once: true }));
    };
    const pending = runHook({ ...f.event, hook_event_name: "UserPromptSubmit", prompt: "Continue" }, runner, f.routing);
    const signal = await entered.promise;
    t.mock.timers.tick(1999);
    assert.equal(signal.aborted, false);
    t.mock.timers.tick(1);
    assert.match((await pending).hookSpecificOutput.additionalContext, /Agent/);
    assert.equal(signal.aborted, true);
});

test("late_snapshot_result_cannot_restart_classification_after_timeout", async t => {
    const f = await fixture(t);
    t.mock.timers.enable({ apis: ["setTimeout"] });
    const entered = Promise.withResolvers(), delayed = Promise.withResolvers();
    const runner = async args => {
        if (args[1] === "snapshot") { entered.resolve(); return delayed.promise; }
        return f.runner(args);
    };
    const pending = runHook({ ...f.event, hook_event_name: "UserPromptSubmit", prompt: "Continue" }, runner, f.routing);
    await entered.promise;
    t.mock.timers.tick(8000);
    assert.match((await pending).hookSpecificOutput.additionalContext, /preparation_unavailable/);
    delayed.resolve({ result: f.context });
    await new Promise(setImmediate);
    assert.equal(f.requests(), 0);
    assert.ok(!f.calls.some(args => args[0] === "routing"));
});

test("prompt_uses_one_snapshot_and_one_revision_process", async t => {
    const f = await fixture(t);
    const calls = [];
    const runner = async args => {
        calls.push(args);
        if (args[0] === "routing" && args[1] === "snapshot") return { result: { ...f.context, routing: { complete: true, candidates: [{ job, tasks: [] }] } } };
        if (args[0] === "routing" && args[1] === "revision") return { result: job };
        throw new Error("Separate heartbeat/context/candidate processes are forbidden");
    };
    const result = await runHook({ ...f.event, hook_event_name: "UserPromptSubmit", prompt: "Create PR" }, runner, f.routing);
    assert.match(result.hookSpecificOutput.additionalContext, /Taskix route: followup/);
    assert.deepEqual(calls, [["routing", "snapshot"], ["routing", "revision", "job_a"]]);
});

test("older_cli_without_snapshot_defers_and_retains_legacy_tool_context", async t => {
    const f = await fixture(t);
    const runner = async args => {
        if (args[0] === "routing" && args[1] === "snapshot") throw new Error("unrecognized subcommand snapshot");
        return f.runner(args);
    };
    const prompt = await runHook({ ...f.event, hook_event_name: "UserPromptSubmit", prompt: "Continue" }, runner, f.routing);
    assert.match(prompt.hookSpecificOutput.additionalContext, /Agent/);
    assert.match(prompt.hookSpecificOutput.additionalContext, /taskix context/);
    assert.equal(f.requests(), 0);
    const tool = await runHook({ ...f.event, hook_event_name: "PreToolUse" }, runner, f.routing);
    assert.match(tool.hookSpecificOutput.additionalContext, /Unrelated Issue body/);
    assert.deepEqual(f.calls, [["hook", "heartbeat"], ["context"]]);
});

test("unwritable_receipt_keeps_bounded_main_agent_fallback", async t => {
    const f = await fixture(t, "uncertain");
    f.routing.cacheDir = new URL("../package.json", import.meta.url).pathname;
    const output = await runHook({ ...f.event, hook_event_name: "UserPromptSubmit", prompt: "Continue" }, f.runner, f.routing);
    assert.match(output.hookSpecificOutput.additionalContext, /bounded summaries/);
    assert.doesNotMatch(output.hookSpecificOutput.additionalContext, /Snapshot:/);
});

for (const host of ["codex", "claude", "pi", "omp"]) {
    for (const failure of ["uncertain", "low_confidence", "service_unavailable", "incomplete_snapshot"]) {
        test(`${host}_${failure}_returns_to_main_agent_without_delegation`, async t => {
            const f = await fixture(t, failure === "uncertain" ? "uncertain" : "discussion");
            const fetch = f.routing.fetch;
            if (failure === "service_unavailable") f.routing.fetch = async () => { throw new Error("offline"); };
            if (failure === "low_confidence") f.routing.fetch = async (...args) => {
                const data = await (await fetch(...args)).json();
                data.answers.route.confidence = 0.64;
                return { ok: true, json: async () => data };
            };
            const runner = async args => {
                const result = await f.runner(args);
                if (failure === "incomplete_snapshot" && args[1] === "snapshot") result.result.routing.complete = false;
                return result;
            };
            let content;
            if (["codex", "claude"].includes(host)) {
                const event = { ...f.event, hook_event_name: "UserPromptSubmit", prompt: "hey" };
                if (host === "claude") delete event.turn_id;
                content = (await runHook(event, runner, f.routing)).hookSpecificOutput.additionalContext;
            } else {
                const handlers = new Map();
                registerExtension({ on: (name, handler) => handlers.set(name, handler), registerTool() {} }, host, runner, globalThis, undefined, f.routing);
                content = (await handlers.get("before_agent_start")({ prompt: "hey" }, {
                    cwd: "/work", sessionManager: { getSessionId: () => "session" },
                })).message.content;
            }
            assert.match(content, /Decision service deferred to the current Agent/);
            assert.match(content, /taskix context/);
            assert.match(content, ["pi", "omp"].includes(host) ? /job\.supplement.*expect_job_revision/ : /--expect-revision/);
            assert.match(content, /job_a/);
            assert.match(content, /issue_other/);
            assert.doesNotMatch(content, /Delegate once|Snapshot:|routing-classifier|routing-decision|private/);
            assert.ok(content.length <= 12000);
            assert.ok(!(await readdir(f.routing.cacheDir)).some(name => name.endsWith(".snapshot.json")));
            assert.ok(f.calls.every(args => ["context", "routing"].includes(args[0])));
        });
    }
}

// The revision checked by the router must survive into the actual write command.
test("followup_instruction_binds_the_observed_revision", async t => {
    const f = await fixture(t);
    const result = await runHook({ ...f.event, hook_event_name: "UserPromptSubmit", prompt: "Create PR" }, f.runner, f.routing);
    assert.match(result.hookSpecificOutput.additionalContext, /job followup job_a --expect-revision 1/);
});

for (const candidates of [0, 1]) test(`main_agent_fallback_has_compact_instructions_${candidates}_candidates`, async t => {
    const f = await fixture(t, "uncertain");
    const runner = async args => {
        const result = await f.runner(args);
        if (args[1] === "snapshot" && !candidates) result.result.routing.candidates = [];
        return result;
    };
    const output = await runHook({ ...f.event, hook_event_name: "UserPromptSubmit", prompt: "hey" }, runner, f.routing);
    const content = output.hookSpecificOutput.additionalContext;
    assert.ok(content.length < 1800, `small fallback injected ${content.length} characters`);
    t.diagnostic(JSON.stringify({ candidates, contextChars: content.length }));
    assert.match(content, /discussion.*no.*lifecycle/i);
    assert.match(content, /--expect-revision/);
    const facts = JSON.parse(content.slice(content.lastIndexOf("\n") + 1));
    assert.equal(facts.candidate_count, candidates);
    assert.equal(facts.candidates_complete, true);
    assert.deepEqual(f.calls, [["routing", "snapshot"]]);
});

for (const host of ["codex", "claude", "pi", "omp"]) test(`${host}_related_discussion_preserves_job_without_lifecycle_write`, async t => {
    const f = await fixture(t, "discussion:job_a");
    let content;
    if (["codex", "claude"].includes(host)) {
        const result = await runHook({ ...f.event, hook_event_name: "UserPromptSubmit", prompt: "有性能问题吗" }, f.runner, f.routing);
        content = result.hookSpecificOutput.additionalContext;
    } else {
        const handlers = new Map();
        registerExtension({ on: (n, h) => handlers.set(n, h), registerTool() {} }, host, f.runner, globalThis, undefined, f.routing);
        const result = await handlers.get("before_agent_start")({ prompt: "有性能问题吗" }, { cwd: "/work", sessionManager: { getSessionId: () => "session" } });
        content = result.message.content;
    }
    assert.match(content, /Discussion about Job job_a/);
    assert.doesNotMatch(content, /job\.begin/);
    assert.match(content, /does not request a Job lifecycle change/);
    assert.equal(JSON.parse(content.slice(content.indexOf("\n") + 1)).job.id, "job_a");
    assert.ok(f.calls.every(args => args[0] === "routing" || args[0] === "hook"));
    assert.equal(f.requests(), 1);
});

test("prompt_hook_passes_earlier_turn_referent_to_jev", async t => {
    const f = await fixture(t, "discussion:job_a");
    const path = join(f.routing.cacheDir, "multi-turn.jsonl");
    const messages = ["优化登录缓存", "采用写入失效", "风险呢", "验证并发更新", "有性能问题吗"];
    const rows = messages.flatMap((text, i) => [
        ...(i % 2 === 0 ? [{ type: "event_msg", payload: { type: "task_started", turn_id: `t${i}` } }] : []),
        { type: "response_item", payload: { type: "message", role: i % 2 ? "assistant" : "user", id: `m${i}`, content: text } },
    ]);
    await writeFile(path, rows.map(row => JSON.stringify(row)).join("\n"));
    const fetch = f.routing.fetch;
    let history;
    f.routing.fetch = async (url, init) => { history = JSON.parse(init.body).state.recent_conversation; return fetch(url, init); };
    await runHook({ ...f.event, hook_event_name: "UserPromptSubmit", prompt: "有性能问题吗", transcript_path: path }, f.runner, f.routing);
    assert.deepEqual(history.map(m => m.text), messages.slice(0, -1));
});

for (const host of ["pi", "omp"]) test(`${host}_keeps_four_pairs_for_followup_references`, async t => {
    const f = await fixture(t, "discussion:job_a"), handlers = new Map();
    registerExtension({ on: (n, h) => handlers.set(n, h), registerTool() {} }, host, f.runner, globalThis, undefined, f.routing);
    const ctx = { cwd: "/work", sessionManager: { getSessionId: () => "session" } };
    await handlers.get("session_start")({}, ctx);
    t.after(() => handlers.get("session_shutdown")({}, ctx));
    for (let i = 0; i < 4; i++) {
        await handlers.get("before_agent_start")({ prompt: `讨论登录方案 ${i}` }, ctx);
        await handlers.get("agent_end")({ messages: [{ role: "assistant", content: `回答 ${i}` }] }, ctx);
    }
    const fetch = f.routing.fetch;
    let history;
    f.routing.fetch = async (url, init) => { history = JSON.parse(init.body).state.recent_conversation; return fetch(url, init); };
    await handlers.get("before_agent_start")({ prompt: "这样修改" }, ctx);
    assert.equal(history.length, 8);
    assert.equal(history[0].text, "讨论登录方案 0");
});

test("prompt_routes_with_complete_recent_advice_despite_oversized_older_history", async t => {
    const f = await fixture(t);
    const path = join(f.routing.cacheDir, "transcript.jsonl");
    const rows = [
        { type: "response_item", payload: { type: "message", role: "user", id: "old", content: "x".repeat(300000) } },
        { type: "event_msg", payload: { type: "task_started", turn_id: "advice" } },
        { type: "response_item", payload: { type: "message", role: "user", id: "u", content: "How should login be fixed?" } },
        { type: "response_item", payload: { type: "message", role: "assistant", id: "a", content: "Reuse the login callback." } },
        { type: "event_msg", payload: { type: "task_started", turn_id: "current" } },
        { type: "response_item", payload: { type: "message", role: "user", id: "c", content: "按照建议进行修改" } },
    ];
    await writeFile(path, rows.map(row => JSON.stringify(row)).join("\n"));
    const fetcher = f.routing.fetch;
    f.routing.fetch = async (url, init) => {
        const state = JSON.parse(init.body).state;
        assert.equal(state.dialogue_focus.previous_assistant_message.text, "Reuse the login callback.");
        assert.equal(state.dialogue_focus.previous_user_message.text, "How should login be fixed?");
        return fetcher(url, init);
    };
    const result = await runHook({ ...f.event, hook_event_name: "UserPromptSubmit", prompt: "按照建议进行修改", transcript_path: path }, f.runner, f.routing);
    assert.equal(f.requests(), 1);
    assert.match(result.hookSpecificOutput.additionalContext, /job followup/);
});
