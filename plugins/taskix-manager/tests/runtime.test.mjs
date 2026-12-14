import assert from "node:assert/strict";
import { test } from "node:test";
import { buildArgs, runHook, registerExtension } from "./support/runtime.mjs";

test("host_instructions_preserve_one_issue_and_require_full_reread_guards", async () => {
    const result=await runHook({hook_event_name:"SessionStart",session_id:"s",cwd:"/work"},async()=>({result:{issue_id:"issue_one",issue_candidates:[{id:"issue_one"}]}}));
    const text=result.hookSpecificOutput.additionalContext;
    assert.match(text,/one.*Issue|single.*Issue/);
    assert.match(text,/obsidian sync/);
    assert.match(text,/--issue-revision/);
    assert.doesNotMatch(text,/inbox/i);
});

test("native_hook_guidance_uses_named_parameters", async () => {
    const result = await runHook({hook_event_name:"SessionStart",session_id:"s",cwd:"/work"},
        async () => ({result:{}}), {structuredTool:true,env:{TASKIX_DECISION_ENABLED:"false"}});
    const text = result.hookSpecificOutput.additionalContext;
    for (const method of ["job.supplement", "job.resume", "task.launch", "task.finish", "issue.inspect"])
        assert.ok(text.includes(method), method);
    assert.doesNotMatch(text, /Before the final Task completes|After discussion selection/);
    assert.match(text, /issue_revision/);
    assert.match(text, /job\.begin/);
    assert.doesNotMatch(text, /--[a-z]/);
});

test("every_tracked_native_prompt_requires_grouping_even_without_session_start", async () => {
    for (const structuredTool of [true, false]) {
        for (const prompt of ["First", "Second"]) {
            const result = await runHook({ hook_event_name: "UserPromptSubmit", session_id: "s", cwd: "/work", prompt },
                async () => ({ result: { project_id: "prj" } }), { structuredTool, env: { TASKIX_DECISION_ENABLED: "false" } });
            const text = result.hookSpecificOutput.additionalContext;
            assert.equal(text.includes("job.begin"), structuredTool);
            assert.equal(/must use batch/i.test(text), structuredTool);
            assert.equal(JSON.parse(text.split("\n").at(-1)).project_id, "prj");
        }
    }
});

test("host_stops_withdrawn_issue_jobs_at_a_safe_boundary", async () => {
    const result=await runHook({hook_event_name:"PreToolUse",session_id:"s",cwd:"/work"},async()=>({result:{issue_cancellations:[{id:"issue_one",job_id:"job_one"}]}}));
    assert.match(result.hookSpecificOutput.additionalContext,/Issue.*cancelled/);
    assert.match(result.hookSpecificOutput.additionalContext,/Stop work/);
});

test("Job review and Issue lifecycle commands receive idempotency keys without task lease tokens", async () => {
    for (const hostName of ["pi", "omp"]) {
        let tool;
        const calls = [];
        registerExtension({ on() {}, registerTool(value) { tool = value; } }, hostName,
            async (args, options) => {
                calls.push({ args, options });
                return { schema_version: 1, ok: true, result: { task_id: "task_one", lease: { token: "private" } } };
            });
        for (const command of ["submit", "approve", "reject", "reopen"]) {
            const args = command === "reopen" ? ["issue", command, "issue_one"] : ["job", command, "job_one"];
            await tool.execute(command, { args }, undefined, undefined,
                { cwd: "/work", sessionManager: { getSessionId: () => "review" } });
            assert.ok(calls.at(-1).options.idempotencyKey);
            assert.equal(calls.at(-1).options.token, undefined);
        }
    }
});

test("task tool passes arguments without shell interpolation and fences identity", () => {
    const args = buildArgs(
        ["task", "update", "task_one", "--title", "$(touch nope); title"],
        { session: "one", executor: "agent:one", token: "lease_old" },
    );
    assert.ok(args.includes("$(touch nope); title"));
    assert.equal(args.filter((a) => a === "--session").length, 1);
    assert.throws(() =>
        buildArgs(["task", "claim", "t", "--session=other"], {
            session: "one",
        }),
    );
});

test("plan_body_can_contain_a_literal_managed_option", () => {
    const args = ["plan", "create", "task_one", "--body", "--json"];
    assert.deepEqual(buildArgs(args), ["--json", ...args]);
    assert.throws(() => buildArgs([...args, "--session", "other"]), /managed by the host/);
});

test("task_tool_resolves_lease_and_retry_key_independent_of_option_order", async () => {
    const calls = [];
    let tool;
    registerExtension({ on() {}, registerTool(value) { tool = value; } }, "codex",
        async (args, options) => {
            calls.push({ args, options });
            return { result: { id: "task_one", lease: { token: "owned", session_ref: options.session } } };
        });
    const ctx = { cwd: "/work", sessionManager: { getSessionId: () => "session" } };
    const args = ["--project", "prj_example", "plan", "revise", "--body", "--idempotency-key", "task_one"];
    await tool.execute("plan-write", { args }, undefined, undefined, ctx);
    assert.deepEqual(calls.at(-1).args, args);
    assert.equal(calls.at(-1).options.token, "owned");
    assert.equal(calls.at(-1).options.idempotencyKey, "codex:session:plan-write");
});

test("concurrent_task_retries_share_the_original_targeted_lease_read", async () => {
    let reads = 0;
    const tokens = [];
    let release;
    const gate = new Promise(resolve => { release = resolve; });
    let tool;
    registerExtension({ on() {}, registerTool(value) { tool = value; } }, "pi",
        async (args, options) => {
            if (args[0] === "context" || args[1] === "show") {
                const token = `lease-${++reads}`;
                await gate;
                return { result: { id: "task_one", task_id: "task_one", lease: { token, session_ref: options.session } } };
            }
            tokens.push(options.token);
            return { result: {} };
        });
    const ctx = { cwd: "/work", sessionManager: { getSessionId: () => "session" } };
    const args = ["task", "done", "task_one", "--idempotency-key", "same-write"];
    const attempts = ["first", "second"].map(id => tool.execute(id, { args }, undefined, undefined, ctx));
    release();
    await Promise.all(attempts);
    assert.equal(reads, 1);
    assert.deepEqual(tokens, ["lease-1", "lease-1"]);
});

test("native_tool_scopes_the_lease_and_retry_to_the_selected_configuration", async () => {
    let tool;
    const calls = [];
    registerExtension({ on() {}, registerTool(value) { tool = value; } }, "pi",
        async (args, options) => {
            calls.push({ args, options });
            return { result: { id: "task_one", task_id: "task_one",
                lease: { token: `${options.cwd}:${options.config}`, session_ref: options.session } } };
        });
    for (const [cwd, config] of [
        ["/work", "/a/config.toml"], ["/work", "/b/config.toml"],
        ["/work-a", "taskix.toml"], ["/work-b", "taskix.toml"],
    ]) {
        const ctx = { cwd, sessionManager: { getSessionId: () => "session" } };
        const args = ["--config", config, "task", "done", "task_one", "--idempotency-key", "key"];
        await tool.execute(config, { args }, undefined, undefined, ctx);
        assert.equal(calls.at(-2).options.config, config);
        assert.equal(calls.at(-1).options.token, `${cwd}:${config}`);
    }
});

for (const host of ["pi", "omp", "opencode"]) {
    test(`${host}_discussion_notice_uses_the_native_tool`, async () => {
        const hooks = new Map();
        let tool;
        const timers = { setInterval: () => 0, clearInterval() {} };
        const ctx = { cwd: "/work", sessionManager: { getSessionId: () => host } };
        registerExtension({ on: (name, handler) => hooks.set(name, handler), registerTool(value) { tool = value; } },
            host, async ([command]) => ({ result: command === "conversation"
                ? { complete: true, revision: 1, turns: [{ turn_id: "turn-1" }] }
                : { project_id: "prj_example" } }), timers, undefined, { env: {}, turnRegistry: new Map() });
        await hooks.get("session_start")({}, ctx);
        const input = { title: "Task", goal: "Verify", prompt: "Continue" };
        const notice = await hooks.get("before_agent_start")({ prompt: input.prompt, turnId: "turn-1" }, ctx);
        assert.match(notice.message.content, /"conversation\.classify"/);
        assert.match(notice.message.content, /job\.begin/);
        assert.match(notice.message.content, /must use batch/i);
        assert.doesNotMatch(notice.message.content, /discussion\.mjs|session_id/);
        const result = await tool.execute("classify", { args: ["conversation", "classify", JSON.stringify(input)] },
            undefined, undefined, ctx);
        assert.equal(result.details.status, "selected");
    });
}

test("skill language is injected by hooks and extensions independently of taskix", async (t) => {
    const original = process.env.TASKIX_LANG;
    const legacy = process.env.TASKIX_LANGUAGE;
    t.after(() => {
        if (original === undefined) delete process.env.TASKIX_LANG;
        else process.env.TASKIX_LANG = original;
        if (legacy === undefined) delete process.env.TASKIX_LANGUAGE;
        else process.env.TASKIX_LANGUAGE = legacy;
    });
    process.env.TASKIX_LANGUAGE = "zh-CN";
    const context = { job_id: "job_one", documents: { root: "/vault", directory: "Tasks" } };
    const runner = async () => ({ schema_version: 1, ok: true, result: context });
    for (const [setting, expected] of [[undefined,"en"],["  ","en"],[" zh-CN ","zh-CN"],["ja","ja"]]) {
        if (setting === undefined) delete process.env.TASKIX_LANG;
        else process.env.TASKIX_LANG = setting;
        const hook = await runHook({hook_event_name:"SessionStart",session_id:"s1",cwd:"/work"},runner);
        const value = JSON.parse(hook.hookSpecificOutput.additionalContext.split("\n").at(-1));
        assert.equal(value.task_language,expected);
        assert.deepEqual(value.documents,context.documents);
        for (const host of ["pi","omp"]) {
            const handlers = new Map();
            registerExtension({on:(event,fn)=>handlers.set(event,fn),registerTool(){}},host,runner);
            const result = await handlers.get("before_agent_start")({}, {cwd:"/work",sessionManager:{getSessionId:()=>"s1"}});
            const value = JSON.parse(result.message.content.split("\n").at(-1));
            assert.equal(value.task_language,expected);
            assert.equal(value.job_id,"job_one");
        }
        assert.equal(context.task_language,undefined);
    }
});

test("hooks distinguish session end from turn completion and provide session context", async () => {
    const calls = [];
    const runner = async (args, options) => {
        calls.push({ args, options });
        return { schema_version: 1, ok: true, result: {} };
    };
    await runHook(
        {
            hook_event_name: "SessionStart",
            session_id: "thr_123",
            cwd: "/work",
        },
        runner,
    );
    assert.deepEqual(calls[0].args, ["hook", "session-start"]);
    assert.equal(calls[0].options.session, "thr_123");
    calls.length = 0;
    await runHook(
        { hook_event_name: "Stop", session_id: "thr_123", cwd: "/work" },
        runner,
    );
    assert.equal(calls[0].args[1], "heartbeat");
    calls.length = 0;
    await runHook(
        { hook_event_name: "PreCompact", session_id: "thr_123", cwd: "/work" },
        runner,
    );
    assert.deepEqual(calls.map(call => call.args), [["hook", "pre-compact"]]);
    calls.length = 0;
    await runHook(
        { hook_event_name: "SessionEnd", session_id: "thr_123", cwd: "/work" },
        runner,
    );
    assert.equal(calls[0].args[1], "session-end");
});

test("Pi and OMP tool reuses current lease, injects context and cancels heartbeat timer", async () => {
    const handlers = new Map();
    const tools = [];
    const calls = [];
    const timers = new Map();
    const host = {
        on: (event, callback) => handlers.set(event, callback),
        registerTool: (tool) => tools.push(tool),
    };
    const runner = async (args, options) => {
        calls.push({ args, options });
        if (args[0] === "task" && args[1] === "show")
            return { result: { id: "task_one", lease: { token: "lease_one", session_ref: options.session } } };
        if (args[0] === "context")
            return {
                schema_version: 1,
                ok: true,
                result: {
                    job_id: "job_one",
                    task_id: "task_one",
                    lease: { token: "lease_one" },
                    documents: { root: "/vault", directory: "Tasks" },
                },
            };
        return { schema_version: 1, ok: true, result: {} };
    };
    registerExtension(host, "pi", runner, {
        setInterval: (fn) => {
            timers.set(1, fn);
            return 1;
        },
        clearInterval: (id) => timers.delete(id),
    });
    const ctx = { cwd: "/work", sessionManager: { getSessionId: () => "s1" } };
    await handlers.get("session_start")({}, ctx);
    assert.equal(timers.size, 1);
    const injected = await handlers.get("before_agent_start")({}, ctx);
    assert.ok(injected.message.content.includes("job_one"));
    const result = await tools[0].execute(
        "call1",
        { args: ["task", "done", "task_one"] },
        undefined,
        undefined,
        ctx,
    );
    assert.equal(result.isError, undefined);
    assert.ok(
        calls.some(
            (c) => c.args[1] === "done" && c.options.token === "lease_one",
        ),
    );
    await tools[0].execute(
        "start1",
        { args: ["task", "start", "task_one"] },
        undefined,
        undefined,
        ctx,
    );
    const start = calls.at(-1);
    assert.equal(start.options.token, "lease_one");
    assert.ok(start.options.idempotencyKey);
    await handlers.get("session_shutdown")({}, ctx);
    assert.equal(timers.size, 0);
    assert.ok(calls.some((c) => c.args[1] === "session-end"));
});

test("tool failures propagate instead of appearing as successful completions", async () => {
    let tool;
    const host = {
        on() {},
        registerTool: (t) => {
            tool = t;
        },
    };
    registerExtension(host, "omp", async () => {
        throw new Error("conflict: stale lease");
    });
    await assert.rejects(
        tool.execute(
            "call",
            { args: ["task", "done", "t"] },
            undefined,
            undefined,
            { cwd: "/work", sessionManager: { getSessionId: () => "s" } },
        ),
        /stale lease/,
    );
});

test("task_tool_does_not_attach_another_sessions_lease", async () => {
    let tool;
    const calls = [];
    const host = {
        on() {},
        registerTool: (value) => {
            tool = value;
        },
    };
    registerExtension(host, "pi", async (args, options) => {
        calls.push({ args, options });
        return {
            schema_version: 1,
            ok: true,
            result: { id: "task_target", lease: { token: "other_token", session_ref: "another-session" } },
        };
    });
    await tool.execute(
        "call",
        { args: ["task", "done", "task_target"] },
        undefined,
        undefined,
        { cwd: "/work", sessionManager: { getSessionId: () => "one" } },
    );
    assert.equal(calls.at(-1).options.token, undefined);
});

test("heartbeat callbacks serialize renewals, report failure and follow session switches", async () => {
    const handlers = new Map(),
        timers = new Map(),
        calls = [],
        warnings = [];
    let nextTimer = 0,
        session = "first",
        finish;
    const host = {
        on: (name, fn) => handlers.set(name, fn),
        registerTool() {},
    };
    registerExtension(
        host,
        "pi",
        async (args, options) => {
            calls.push({ args, options });
            if (args[1] === "heartbeat")
                await new Promise((resolve, reject) => {
                    finish = { resolve, reject };
                });
            return { schema_version: 1, ok: true, result: {} };
        },
        {
            setInterval: (fn) => {
                timers.set(++nextTimer, fn);
                return nextTimer;
            },
            clearInterval: (id) => timers.delete(id),
        },
    );
    const ctx = {
        cwd: "/work",
        sessionManager: { getSessionId: () => session },
        ui: { notify: (message) => warnings.push(message) },
    };
    await handlers.get("session_start")({}, ctx);
    const tick = timers.get(1);
    const pending = tick();
    await tick();
    assert.equal(calls.filter((c) => c.args[1] === "heartbeat").length, 1);
    finish.reject(new Error("temporary process failure"));
    await pending;
    assert.ok(warnings[0].includes("temporary process failure"));
    const retry = tick();
    finish.resolve();
    await retry;
    session = "second";
    await handlers.get("session_start")({}, ctx);
    assert.equal(timers.size, 1);
    assert.ok(!timers.has(1));
    assert.ok(
        calls.some(
            (c) => c.args[1] === "session-end" && c.options.session === "first",
        ),
    );
    const renewed = timers.get(2)();
    assert.equal(calls.at(-1).options.session, "second");
    finish.resolve();
    await renewed;
    await handlers.get("session_shutdown")({}, ctx);
    assert.equal(timers.size, 0);
});

test("transport failure retries retain the original lease after a committed write releases it", async () => {
    let tool,
        committed = false;
    const tokens = [];
    registerExtension(
        {
            on() {},
            registerTool: (value) => {
                tool = value;
            },
        },
        "omp",
        async (args, options) => {
            if (args[0] === "task" && args[1] === "show")
                return {
                    result: committed
                        ? {}
                        : { id: "task_one", lease: { token: "original", session_ref: options.session } },
                };
            tokens.push(options.token);
            if (!committed) {
                committed = true;
                throw new Error("reply lost after commit");
            }
            return { schema_version: 1, ok: true, result: { status: "DONE" } };
        },
    );
    const ctx = {
        cwd: "/work",
        sessionManager: { getSessionId: () => "session" },
    };
    const invoke = () =>
        tool.execute(
            "same-call",
            {
                args: [
                    "task",
                    "done",
                    "task_one",
                    "--idempotency-key=explicit-key",
                ],
            },
            undefined,
            undefined,
            ctx,
        );
    await assert.rejects(invoke(), /reply lost/);
    assert.equal((await invoke()).details.result.status, "DONE");
    assert.deepEqual(tokens, ["original", "original"]);
});

test("retry tokens are scoped by the exact session and idempotency key", async () => {
    let tool,
        session = "a:b";
    const tokens = [];
    registerExtension(
        {
            on() {},
            registerTool(value) {
                tool = value;
            },
        },
        "pi",
        async (args, options) => {
            if (args[0] === "task" && args[1] === "show")
                return {
                    result: {
                        id: "task_one",
                        lease: { token: `token:${session}`, session_ref: session },
                    },
                };
            tokens.push(options.token);
            return { result: {} };
        },
    );
    const ctx = {
        cwd: "/work",
        sessionManager: { getSessionId: () => session },
    };
    const invoke = (key) =>
        tool.execute(
            "call",
            { args: ["task", "done", "task_one", "--idempotency-key", key] },
            undefined,
            undefined,
            ctx,
        );
    await invoke("c");
    session = "a";
    await invoke("b:c");
    assert.deepEqual(tokens, ["token:a:b", "token:a"]);
});


test("Codex Interrupt releases the session instead of renewing it", async () => {
    const calls = [];
    const result = await runHook(
        { hook_event_name: "Interrupt", session_id: "interrupted", turn_id: "turn_one", cwd: "/work" },
        async (args, options) => {
            calls.push({ args, options });
            return { schema_version: 1, ok: true, result: {} };
        },
    );
    assert.deepEqual(calls, [{ args: ["hook", "interrupt"], options: { cwd: "/work", session: "interrupted" } }]);
    assert.deepEqual(result, {});
});

for (const host of ["pi", "omp"]) {
    test(`${host} resolves task prefixes before injecting ownership and preserves retry tokens`, async () => {
        let tool, ambiguous = false;
        const calls = [];
        const runner = async (args, options) => {
            calls.push({ args, options: { ...options } });
            if (args[1] === "show") {
                if (ambiguous) throw new Error("ambiguous identifier");
                const owned = args.at(-1) === "task_own";
                const lease = owned ? { token: "lease_owned", session_ref: "owner" } : null;
                return { ok: true, result: { id: owned ? "task_owned" : "task_other", lease } };
            }
            return { ok: true, result: {} };
        };
        registerExtension({ on() {}, registerTool(value) { tool = value; } }, host, runner);
        const ctx = { cwd: "/work", sessionManager: { getSessionId: () => "owner" } };
        for (const args of [["task", "start", "task_own"], ["plan", "revise", "task_own", "--body", "# Revised"]]) {
            const id = args[1];
            await tool.execute(id, { args }, undefined, undefined, ctx);
            assert.equal(calls.at(-1).options.token, "lease_owned");
            assert.deepEqual(calls.at(-1).args, args, "keep the original arguments for idempotency");
            ambiguous = true;
            await tool.execute(id, { args }, undefined, undefined, ctx);
            assert.equal(calls.at(-1).options.token, "lease_owned", "retry must reuse its original credentials without re-resolving");
            await assert.rejects(tool.execute(`${id}-new`, { args }, undefined, undefined, ctx), /ambiguous/);
            ambiguous = false;
        }
        assert.ok(calls.some(call => JSON.stringify(call.args) === JSON.stringify(["task", "show", "--", "task_own"])));
        await tool.execute("other", { args: ["task", "start", "task_other"] }, undefined, undefined, ctx);
        assert.equal(calls.at(-1).options.token, undefined);
    });
}

test("hooks expose the previous pending Job before tools without reopening unrelated prompts", async () => {
    const previous = { id: "job_previous", status: "PENDING_REVIEW", prompt: "Original request", task_ids: ["task_old"] };
    for (const event of ["SessionStart", "PreToolUse"]) {
        const calls = [];
        const result = await runHook({hook_event_name:event,session_id:"s",cwd:"/work"}, async args => {
            calls.push(args);
            return {result:{previous_job:previous}};
        });
        const context = result.hookSpecificOutput.additionalContext;
        assert.match(context, /job followup/);
        assert.match(context, /review-policy none/);
        assert.match(context, /job_previous/);
        assert.ok(!calls.some(args => ["followup", "create", "approve"].includes(args[1])));
    }
});

test("Pi and OMP explain pending Job followups at each prompt and protect retry identity", async () => {
    for (const host of ["pi", "omp"]) {
        const handlers = new Map(), calls = [];
        let tool;
        registerExtension({on:(name,fn)=>handlers.set(name,fn),registerTool:value=>{tool=value;}},host,
            async (args,options) => {
                calls.push({args,options});
                return {result:{previous_job:{id:"job_previous",status:"PENDING_REVIEW"}}};
            });
        const ctx = {cwd:"/work",sessionManager:{getSessionId:()=>"s"}};
        const result = await handlers.get("before_agent_start")({prompt:"Supplement"},ctx);
        assert.match(result.message.content, /job\.supplement/);
        assert.match(result.message.content, /review_policy to none/);
        await tool.execute("followup-call",{args:["job","followup","job_previous","--prompt","Supplement"]},undefined,undefined,ctx);
        assert.equal(calls.at(-1).options.idempotencyKey, `${host}:s:followup-call`);
        assert.equal(calls.at(-1).options.token, undefined);
    }
});

function assertGitDeliveryFollowupGuidance(content, native = false) {
    for (const command of ["git commit", "git push", "gh pr create", "gh pr edit"]) {
        assert.ok(content.includes(command), `missing delivery example: ${command}`);
    }
    assert.match(content, /before creating a new Job or choosing.*review policy/i);
    assert.match(content, native ? /"pending_review":true/ : /job list --pending-review/);
    assert.match(content, native ? /job\.supplement/ : /job followup/);
    assert.match(content, /ACTIVE/);
    assert.match(content, /new Tasks/);
    assert.match(content, /dependencies/);
    assert.match(content, /Do not downgrade.*required/i);
    assert.match(content, /independent requests.*COMPLETED.*new Jobs/i);
}

for (const previous_job of [null, { id: "job_delivery", status: "PENDING_REVIEW" }, { id: "job_done", status: "COMPLETED" }]) {
    test(`hooks explain Git delivery ownership with candidate ${previous_job?.status ?? "missing"}`, async () => {
        for (const hook_event_name of ["SessionStart", "PreToolUse"]) {
            const calls = [];
            const result = await runHook({ hook_event_name, session_id: "s", cwd: "/work" }, async args => {
                calls.push(args);
                return { result: { previous_job, issue_candidates: [{ id: "issue_candidate" }] } };
            });
            assertGitDeliveryFollowupGuidance(result.hookSpecificOutput.additionalContext);
            assert.ok(calls.every(args => ["hook", "context"].includes(args[0])), "guidance must not mutate Jobs");
        }
    });
    for (const host of ["pi", "omp"]) {
        test(`${host} explains Git delivery ownership with candidate ${previous_job?.status ?? "missing"}`, async () => {
            const handlers = new Map(), calls = [];
            registerExtension({ on: (name, fn) => handlers.set(name, fn), registerTool() {} }, host, async args => {
                calls.push(args);
                return { result: { previous_job } };
            }, undefined, undefined, { env: {} });
            const ctx = { cwd: "/work", sessionManager: { getSessionId: () => "s" } };
            for (const prompt of ["提交之前的改动", "创建 PR", "Push the previous changes", "Commit an unrelated repository"]) {
                const result = await handlers.get("before_agent_start")({ prompt }, ctx);
                assertGitDeliveryFollowupGuidance(result.message.content, true);
            }
            assert.ok(calls.every(args => ["hook", "context"].includes(args[0])), "tools alone must not choose a Job");
        });
    }
}
