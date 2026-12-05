import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { decisionConfig } from "../decision-provider.mjs";
import { runHook } from "../runtime.mjs";

function fixture(t) {
    const dir = mkdtempSync(join(tmpdir(), "taskix-pass-client-"));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    writeFileSync(join(dir, "pass"), '#!/bin/sh\ntouch "$HOME/pass-ran"\nprintf "unexpected-key\\n"\n', {mode:0o700});
    return { HOME: dir, PATH: dir, TASKIX_CONFIG: join(dir, "config.toml"),
        TASKIX_DECISION_ENABLED: "true", TASKIX_DECISION_API_KEY_PASS: "folder/key" };
}

test("the plugin can configure a pass-backed decision without reading the key", t => {
    const env = fixture(t);
    const config = decisionConfig(env);
    assert.equal(config.protocol, "typesafe");
    assert.equal(config.key, undefined);
    assert.equal(existsSync(join(env.HOME, "pass-ran")), false);
});

test('maintenance hooks leave the decision credential unread', async t => {
    const env = fixture(t);
    const calls = [];
    const runner = async args => {
        calls.push(args.join(' '));
        return {result: {}};
    };
    for (const hook_event_name of ['SessionStart', 'PreToolUse', 'PostToolUse', 'Stop', 'Interrupt', 'SessionEnd']) {
        await runHook({hook_event_name, session_id: 'maintenance'}, runner, {env, cacheDir: env.HOME});
    }
    assert.ok(calls.includes('hook session-end'));
    assert.equal(existsSync(join(env.HOME, 'pass-ran')), false);
});
