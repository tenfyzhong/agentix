# Taskix protocol reference

This reference describes the native JSON-RPC implementation. The manager plugin adds two read-only classifiers and ordered batches. A client calling Taskix through Codex uses the **tool arguments** below. A client implementing a Taskix transport needs the **service request and IPC frame** as well.

**Quick links** · [Tool call](#a-request-through-codex) · [Service envelope and errors](#service-request-result-and-errors) · [Plan walkthrough](#project-plan-and-task-sequence) · [Plugin classifiers](#manager-only-classifiers) · [Service methods](#service-method-catalogue) · [IPC operations](#local-ipc-v1-and-service-operations) · [Memory IPC](#memory-ipc-operations) · [Provider formats](#decision-provider-protocols)

## Interfaces and versions

| Caller → receiver | Interface | What crosses the boundary |
| --- | --- | --- |
| Codex or Antigravity → Taskix Manager | MCP over stdio | MCP initialization, `tools/list`, then `tools/call` for the single tool named `taskix`. The host negotiates the MCP protocol version. |
| Pi, OMP or OpenCode → Taskix Manager | Native extension tool | The same `method` and named `params` object. The extension obtains workspace and session identity from the host. |
| Manager → Taskix service | Taskix JSON-RPC 2.0 profile, inside local IPC v1 | One identified request with named parameters and host context. One correlated result or error. |
| CLI, automatic hooks or Obsidian → Taskix service | Local IPC v1 operations | A request selected by `op`. The existing command adapter still transports a CLI argument array here. |
| Taskix service → Memory daemon | Local IPC v1 on a separate endpoint | Typed Memory operations selected by `op` and scoped to a Project. |
| Decision client → configured provider | HTTP POST with JSON | One of `typesafe`, `openai_decisions`, or `gemini`. With service-managed settings, the Taskix service sends the provider request. |
| Codex or Claude → hook entrypoint | Host event JSON on stdin | A host event may renew a lease, record a transcript, or return additional prompt context. |
| Memory worker → model or embedding provider | Provider-specific HTTP JSON | Structured model/tool exchange or a batch of embedding vectors. |
| Metrics scraper → Taskix | HTTP GET | Optional Prometheus-compatible metrics exposition. |
| Taskix ↔ Obsidian vault | Document synchronization | Stable entity IDs, revisions and managed note content. `obsidian.connection` reports document protocol version 1. |

When upgrading, deploy the service and native plugin together, then refresh the host's tool registration. In Codex, `tools/list` should show `method`, `params`, `cwd` and `session_id` as required fields. A schema requiring `args` identifies an older loaded adapter.

The Taskix result envelope has its own `schema_version: 1`. MCP negotiation, JSON-RPC version, IPC frame version and Obsidian's document protocol version apply to different boundaries. Agentix's separate bridge for controlling external agent sessions is described in the [host protocol](host-protocol.md).

## A request through Codex

The following is the complete **tool argument** for publishing a Plan. Supply the actual absolute path and the session ID from the current hook. Newlines, Unicode and leading hyphens in the body are ordinary string data.

```json
{
  "method": "plan.create",
  "params": {
    "task": "task_EXAMPLE",
    "body": "Check connectivity between nodes.\nVerify the systemd services."
  },
  "cwd": "/absolute/worktree",
  "session_id": "SESSION"
}
```

| Host field | Contract |
| --- | --- |
| `method`, `params` | Required by the native tool schema. An operation name and a JSON object. Use `{}` for no fields. |
| `cwd`, `session_id` | Required by Codex. Antigravity, Pi, OMP and OpenCode obtain identity from their host integration. |
| `turn_id` | Required by Codex for `conversation.classify`. Other native hosts obtain it from the active turn. |

Antigravity Desktop can run several conversations under one language server.
Taskix stores each conversation's identity and turn separately. The shared MCP
server matches tool arguments to a unique native `PreToolUse` receipt using a
digest and rejects missing or ambiguous matches. It renews leases for each ready,
uninterrupted conversation and sends `SessionEnd` for all remaining sessions on
shutdown. Activity in another conversation leaves existing leases intact.
The single-session CLI still releases the previous session on a native switch.

On the MCP wire the argument sits inside the standard call. For example, the preflight read is:

```json
{
  "jsonrpc": "2.0",
  "id": 7,
  "method": "tools/call",
  "params": {
    "name": "taskix",
    "arguments": {
      "method": "project.check",
      "params": {},
      "cwd": "/absolute/worktree",
      "session_id": "SESSION"
    }
  }
}
```

Codex returns the Taskix value as `structuredContent` and as JSON text in `content`. A tool failure returns `isError: true` and a text message. Antigravity returns MCP text content. OpenCode returns text through its native tool interface. Pi and OMP expose tool content and details. The manager generates a separate service request ID, so a client should correlate replies at the boundary where it sent the request.

## Service request, result and errors

Here is the decoded IPC payload sent by the manager for that same read, followed by an illustrative successful reply.

```json
{
  "jsonrpc": "2.0",
  "id": "req-1",
  "method": "project.check",
  "params": {},
  "context": {
    "cwd": "/absolute/worktree",
    "session": "SESSION",
    "executor": "agent:codex:SESSION"
  }
}
```

```json
{
  "jsonrpc": "2.0",
  "id": "req-1",
  "result": {
    "schema_version": 1,
    "ok": true,
    "result": {
      "tracking": {"enabled": true, "matched_rule": null, "matched_path": null}
    }
  }
}
```

Transactional writes can also return `sequence` and `projection_pending` alongside the inner result. A committed write can have a pending document projection.

The service implements single request/reply calls. Supply an ID for every request. The native client generates a UUID string and checks that the reply echoes it. The service accepts string, numeric or explicit null IDs. Notifications and batches have no dispatch path. At the service boundary, omitted `params` defaults to an empty object. Positional arrays and unknown method parameters are rejected.

| Shared field | Owner and meaning |
| --- | --- |
| `context.cwd`, `context.session`, `context.executor` | Required. Absolute path and two nonempty identity strings. Supplied by the native adapter. |
| `context.lease_token` | Optional string. The adapter reads the target Task and attaches the token only when the lease belongs to the current session. |
| `context.idempotency_key` | Optional string. For supported writes the adapter derives a retry key from the host, session and tool-call ID. |
| `params.project` | Optional Project ID for operations that support explicit scoping. Event policy and maintenance operate on the whole database. |
| `params.delegated_by` | Optional delegation identity on a Task claim. |
| `params.expect_revision` | Optional integer guard on a mutation. Preserve the revision read for the specific entity. |
| `params.idempotency_key` | Optional explicit retry key. It takes precedence over the derived key. Reuse it for retries of the same write. |

Keep `session`, `executor`, `lease_token`, `actor` and configuration selection out of method parameters. Select the service with `TASKIX_CONFIG`. Business text such as `"--json"` is a valid string value. A leading `--` has no escaping or terminator role in JSON.

| Error surface | Meaning | Caller action |
| --- | --- | --- |
| JSON-RPC `-32600` | Invalid version, method envelope or ID | Send one identified JSON-RPC 2.0 request. |
| JSON-RPC `-32601` | Unknown method, group name, hidden operation or CLI-only command | Use a leaf method from the catalogue. Send classifier calls to the manager. |
| JSON-RPC `-32602` | Invalid context, field name, type, required value or conflicting parameters | Correct the named JSON fields before retrying. |
| JSON-RPC `-32000` | The service dispatched the operation and it failed. Examples include an invalid transition, stale revision, lease conflict or unreadable Plan file. | Inspect the message and read fresh state. Before starting the Task, verify that the intended Plan is published. |
| IPC failure or MCP tool error | Endpoint unavailable, invalid frame, timeout, or adapter rejection | Inspect the error at that boundary. A lost response to a write may follow a successful commit. Use the original retry key when replaying. |

For example, a request for a nonexistent method can return `{"jsonrpc":"2.0","id":"req-1","error":{"code":-32601,"message":"Unknown method task.unknown"}}`. Codex surfaces the message as a tool error. Clients that need the numeric code can read the raw service reply.

## Project, Plan and Task sequence

Each row gives the native tool's `method` and `params`. Codex also needs the host fields shown above.

| Step | Method | Example params | Check before continuing |
| --- | --- | --- | --- |
| Check tracking policy | `project.check` | `{}` | Automatic tracking proceeds only when `result.tracking.enabled` is true. |
| Discover current assignment | `context` | `{}` | Read the current Project, Job, Task and lease if present. |
| Register a missing Git Project | `project.register` | `{}` | Use the Project ID returned for this worktree. A root belonging to a different repository is a registration conflict. |
| Claim an existing Task | `task.claim` | `{"id":"task_EXAMPLE"}` | The current session owns the planning lease. Check `current_plan` in this result or in `task.show`. |
| Publish the first Plan | `plan.create` | `{"task":"task_EXAMPLE","body":"Verify connectivity."}` | `current_plan` is null before the write and the write succeeds. |
| Review a published Plan | `plan.show` | `{"task":"task_EXAMPLE"}` | Reuse the Plan if it still fits. Use `plan.revise` with `task` and the updated `body` to change it. |
| Start execution | `task.start` | `{"id":"task_EXAMPLE"}` | Verify phase `EXECUTING`. Dependencies must be satisfied. |

After a conflict or uncertain Plan write, inspect `task.show` again. If a Plan exists, review it with `plan.show` before making another write. Both Plan writes take exactly one of `body` and `file`. A `file` names an existing readable file. Passing a shell error as the file path yields a read error. For authored text, use `body` directly. The [task state machines](task-state-machines.md) describe transition preconditions.

## Service workflow methods

The manager sends one JSON-RPC request per scenario. See the [workflow
examples](../plugins/taskix-manager/skills/taskix-manager/references/commands.md#jobbegin).
Supply `context.turn_id` on intake and `context.idempotency_key` on writes.
The service resolves the actual path and Project. Task writes require the
current lease token. The manager retains it privately for workflow responses.

| Method | Behavior |
| --- | --- |
| `job.begin` | Bind pending discussion, create a Job and graph, optionally claim one ready Task. |
| `job.supplement` | Check the pending revision, retain the original delivery and snapshot previous dependencies. |
| `job.resume` | Attach to ACTIVE work and return the owned Task or claim an explicitly eligible one. |
| `task.accept` | Take a ready TODO Task from its ACTIVE Job under the current worker's session and both expected revisions. |
| `task.launch` | Register and publish a reviewed Plan or verify its version and hash. Recheck the file, lease and dependencies before starting. |
| `task.finish` | Check acceptance evidence, ask one combined decision if configured, guard both revisions, and return the recorded delivery, Job and ready Tasks. |
| `task.pause` | Wait, block, release or fail with a reason and the owned revision. |
| `job.status` | Read counts, ownership, blockers, Plan versions and review state. |
| `issue.inspect` | Reconcile the selected document and return full Issue details. |
| `session.prepare`, `session.touch` | Internal hook requests for tracking, settings, routing or lease maintenance and cancellation notices. |

Intake stores one receipt and commits its graph, claim and discussion together.
Launch uses a registration receipt followed by a guarded start because the
filesystem has a separate commit boundary. Normal success returns `applied`.
`plan_pending` preserves registration for retry. `needs_decision` returns
references or partial answers. A continuation uses fresh authorization and a
new key. Conflicts and blocked preconditions use JSON-RPC errors. The adapter
falls back to legacy guarded single-task intake only on method-not-found.
No fallback follows a timeout or an ambiguous write.

For a `task.finish` continuation, retain the evidence, delivery result,
revision guards and valid answers. Set `assessment.outcome` to `"ready"`
after verification.
Manual assessments also accept `"verified"` as an alias. The provider protocol
still uses `"ready"`. A final Task requires `assessment.review_policy` for
the entire Job and cannot downgrade required review.

### Cross-session assignment and delivery

The coordinating session uses `job.begin` with a Task graph to register new
delegated work and omits the graph claim when it owns none of those Tasks.
Dispatch is external to Taskix. An assignment starts with these three lines,
then a blank line and the Task instructions.

```text
Taskix Assignment
Job: job_...
Task: task_...
```

The worker verifies the assignment's source and reads `job.status {job_id}`
before accepting it. `task.accept` takes
`{job_id,task_id,expect_job_revision,expect_task_revision}`. The service checks
the current Project, Job membership, ACTIVE state, TODO state, readiness and
both revisions. Acceptance creates the worker session's own planning lease
with `delegated_by` set to `job:<job_id>`. For these assignments `task.show`
and `context` omit the lease token unless the session and executor match.
Legacy hooks skip implicit worker
transcript capture for these assignments. Explicit attachment remains available.
The worker continues with normal Plan review, launch and verified finish.

`task.finish` accepts optional `result: {summary, commits?, artifacts?}`.
`summary` is a nonempty string. `commits` and `artifacts` are arrays of strings,
and each commit ID has 7–64 hexadecimal characters. Existing requests that
omit `result` still record acceptance evidence. The finished Task in the
response and in `task.show` exposes `delivery` with the evidence and any
supplied result. The Task's `last_executor` and `last_session` record the owner.
`job.status` remains a compact progress read. Job documents summarize delivery,
and Task documents hold the details. Supply concise results and artifact
references. Keep raw worker transcripts out of this protocol.

### Reproducible supplement benchmark

Build with `cargo build -p taskix`. To compare legacy tool calls with
the three workflow calls in an isolated worktree, run the following in fish.

```fish
env AGENTIX_WORKFLOW_TASKIX=(realpath target/debug/taskix) AGENTIX_BENCH_WORKFLOW=1 node --test --test-name-pattern compare_pr plugins/taskix-manager/tests/workflow.test.mjs
```

The test reports handler calls, service requests, median and p95 over 20
alternating pairs after warm-up. It disables model decisions and excludes
the outer MCP transport, hooks, external work and agent generation.

## Manager-only batch

The native tool accepts `{"method":"batch","params":{"calls":[...]}}` with
1–32 ordered `{method, params}` service calls. Supply the usual outer host fields.
The manager checks all call envelopes, managed fields and reference indices
before dispatch. Service parameter and business checks still run per call.
Use `{"$id":0}` as a parameter value or array element to insert the first
response's string `result.id`. Only earlier results can be referenced.
Nested batches, workflow writes and classifiers are excluded. See the
[agent example](../plugins/taskix-manager/skills/taskix-manager/references/commands.md#batch).

The manager runs up to four adjacent independent reads concurrently. Each
window ends before a write, a reference into that window or an operation
outside the read allowlist. Already dispatched reads can finish after an error.
The manager reports the first failure in input order and skips later windows.

Consecutive `task.add` calls for one Job with no explicit prerequisites use
one `task.add-many` RPC. The adapter sends each item's original write key.
Services without this method return `-32601`. Both that error and a
pre-dispatch decoding error (`-32602`) allow serial fallback. Transport
failures never trigger automatic replay. Other writes and lease lookups
retain their usual RPCs.

For an exact unlinked Job ID, the service uses one SQLite write transaction
and one savepoint per addition. Each Task retains its receipt, sequence and
events. A failed step rolls back to its savepoint and the service commits
the successful prefix. Linked Issues, ID prefixes and missing Jobs take
the regular per-item path for document reconciliation and replay checks.
The service reply's inner result contains `items` (successful envelopes)
and `error` (null or a code and message for the next item).

Each generated write key includes the zero-based call index. On
success, `{ok:true, result:[...]}` contains the full ordered Taskix envelopes.
An execution failure stops dispatch and returns `ok:false`, the successful
prefix in `result`, and `error` with `index`, `method`, `message` and optional
`code`. MCP marks the result as an error. Earlier commits persist. Check
state after a timeout before retrying any write under a new host call ID.

## Manager-only classifiers

These two read-only methods use the native tool envelope. They produce a decision or a fallback for the caller. The caller performs the subsequent write separately.

| Method | Input | Output and next step |
| --- | --- | --- |
| `conversation.classify` | `title` and verbatim `prompt` strings, optional `goal` and existing `job_id`. Supply the current turn through the host. | On `status:"selected"`, merge the returned `params` into `job.create`, `job.followup` or `conversation.attach` as appropriate. They carry the selected turns and revision or target guards. On `status:"agent"`, inspect `reason` and any `read_request`. |
| `lifecycle.classify` | `kind` is `recovery`, `outcome`, `review_policy` or `completion`. Supply `job_id` and verbatim `prompt`. Optional `history` contains visible role/text records. `outcome` requires `task_id`. For completion use `task_id` with `done` or `cancel`, or omit it for `submit`. | A selected result includes `decision`, `request` (possibly null) and `required_params`. Fill any required fields, such as `reason`, and verify acceptance before a completion write. A fallback returns `status:"agent"` and `reason`. |

For creation and follow-up, selected turn IDs travel in a `conversation_turns` array, with `conversation_turn` accepted as an alias. Active Job attachment uses a `turns` array, with `turn` accepted as an alias. Supply only one spelling and use an array even for a single turn. Treat the classifier's revision fields as integers and forward its fingerprint unchanged. See the [lifecycle assessments](decision-lifecycle-assessments.md).

## Service method catalogue

Methods below are available at the service JSON-RPC boundary. Required and optional columns contain only method-specific fields. Types are JSON types, `integer` is a JSON number with an integral value, and `string[]` is an array of strings. An equals sign gives the default when a field is omitted. An em dash means there are no fields in that column. IDs and paths are strings except for the numeric Memory work IDs shown below.

### Workspace

| Method | Required | Optional | Operation |
| --- | --- | --- | --- |
| `context` | — | `task: string`<br>`job: string` | Show Task, Job, lease, Plan, and document context for a session or explicit IDs. |
| `sync` | — | `pending: boolean=false` | Full sync reconciles duplicate input captures in stored Job conversations and regenerates documents, including archived Jobs. Pending sync only processes queued changes. |
| `project.check` | — | `path: string="."` | Check automatic tracking policy without opening storage. |
| `project.delete` | `id: string` | — | Delete the Project, its work, and its entire generated document directory. |
| `project.register` | — | `name: string`<br>`root: string` | Register a Project using its root directory and Git identity when available. |
| `project.mv` | `id: string` | `root: string`<br>`remote: string` | Rebind an existing Project after moving its workspace; preserve its ID and work. |
| `project.merge` | `first: string`<br>`second: string` | `second_revision: integer` | Combine duplicate Projects with the same Git origin and preserve their work. |
| `project.list` | — | `archived: boolean=false` | List unarchived Projects, or archived Projects with `archived`. |
| `project.show` | `id: string` | — | Show a Project's identity, root directory, and archival state. |
| `project.archive` | `id: string` | — | Archive a Project after all of its Jobs are closed. |
| `project.unarchive` | `id: string` | — | Restore an archived Project to the active project views. |

### Milestones and Issues

| Method | Required | Optional | Operation |
| --- | --- | --- | --- |
| `milestone.create` | — | `title: string`<br>`name: string`<br>`goal: string`<br>`order: integer`<br>`due_date: string`<br>`clear_due_date: boolean=false` | Create a basic Project Milestone. |
| `milestone.update` | `id: string` | `title: string`<br>`name: string`<br>`goal: string`<br>`order: integer`<br>`due_date: string`<br>`clear_due_date: boolean=false` | Edit a Milestone's title, goal, order, or optional due date. |
| `milestone.list` | — | — | List Milestones in Project order. |
| `milestone.show` | `id: string` | — | Show a Milestone and Issue acceptance counts. |
| `milestone.start` | `id: string` | — | Start a planned Milestone. |
| `milestone.complete` | `id: string` | — | Complete a Milestone after every associated Issue is terminal. |
| `milestone.cancel` | `id: string` | — | Cancel a Milestone without cancelling its Issues or Jobs. |
| `milestone.reopen` | `id: string` | — | Reopen a terminal Milestone as planned. |
| `milestone.archive` | `id: string` | — | Archive a terminal Milestone without changing its status. |
| `milestone.unarchive` | `id: string` | — | Restore an archived Milestone without changing its status. |
| `milestone.delete` | `id: string` | — | Delete a Milestone after unlinking or reassigning its Issues. |
| `issue.create` | — | `issue_type: string`<br>`clear_type: boolean=false`<br>`title: string`<br>`name: string`<br>`requirement: string`<br>`acceptance: string`<br>`notes: string`<br>`milestone: string`<br>`unlink_milestone: boolean=false` | Create a project deliverable using the shared Issue document template. |
| `issue.update` | `id: string` | `issue_type: string`<br>`clear_type: boolean=false`<br>`title: string`<br>`name: string`<br>`requirement: string`<br>`acceptance: string`<br>`notes: string`<br>`milestone: string`<br>`unlink_milestone: boolean=false` | Edit requirement, acceptance criteria, notes, or Milestone association. |
| `issue.list` | — | `status: string`<br>`milestone: string`<br>`archived: boolean=false`<br>`after: string`<br>`limit: integer=32` | List Issues with predicates applied before pagination. |
| `issue.show` | `id: string` | — | Show a requirement, acceptance criteria, Milestone, and associated Jobs. |
| `issue.start` | `id: string` | — | Mark a TODO Issue active without creating execution work. |
| `issue.submit` | `id: string` | — | Submit a deliverable after every associated Job is terminal. |
| `issue.approve` | `id: string` | — | Record human acceptance of an Issue awaiting review. |
| `issue.reject` | `id: string`<br>`reason: string` | — | Return an Issue to ACTIVE with a human rejection reason. |
| `issue.cancel` | `id: string` | — | Cancel an Issue and revoke all related execution leases. |
| `issue.reopen` | `id: string` | — | Reopen a terminal Issue while preserving all historical Jobs. |
| `issue.archive` | `id: string` | — | Archive a completed or cancelled Issue document. |
| `issue.unarchive` | `id: string` | — | Restore an archived Issue without changing its lifecycle. |

### Jobs

| Method | Required | Optional | Operation |
| --- | --- | --- | --- |
| `job.followup` | `id: string`<br>`prompt: string` | `issue: string`<br>`issue_revision: integer`<br>`issue_content_hash: string`<br>`conversation_turns: string[]=[]`<br>`conversation_revision: integer`<br>`conversation_target: string` | Resume a pending Job with a supplemental user prompt. |
| `job.submit` | `id: string` | `review_policy: string`<br>`expect_job_revision: integer` | Submit an ACTIVE Job for review once all non-cancelled Tasks are DONE. |
| `job.approve` | `id: string` | — | Record human acceptance of a Job awaiting review. |
| `job.reject` | `id: string`<br>`reason: string` | — | Return a Job awaiting review to ACTIVE, preserving its Tasks. |
| `job.delete` | `id: string` | — | Delete the Job, its Tasks, and their Plan documents. |
| `job.create` | `title: string` | `issue: string`<br>`issue_revision: integer`<br>`issue_content_hash: string`<br>`name: string`<br>`goal: string=""`<br>`prompt: string=""`<br>`conversation_turns: string[]=[]`<br>`conversation_revision: integer`<br>`conversation_target: string`<br>`review_policy: string="required"` | Create a Job with a title and acceptance goal in the selected Project. |
| `job.update` | `id: string` | `issue: string`<br>`issue_revision: integer`<br>`issue_content_hash: string`<br>`unlink_issue: boolean=false`<br>`name: string`<br>`title: string`<br>`goal: string`<br>`prompt: string`<br>`review_policy: string` | Change a Job's display name, title, acceptance goal, or original prompt. |
| `job.list` | — | `issue: string`<br>`unassociated: boolean=false`<br>`active: boolean=false`<br>`pending_review: boolean=false`<br>`completed: boolean=false`<br>`archived: boolean=false`<br>`period: string`<br>`created_from: string`<br>`created_to: string`<br>`limit: integer` | List Jobs in insertion order with filters and an optional result limit. Omit `limit` to return all matches. |
| `job.show` | `id: string` | — | Show a Job's goal, status, and lifecycle metadata. |
| `job.cancel` | `id: string` | — | Cancel a Job and its unfinished Tasks after their leases have been released. |
| `job.archive` | `id: string` | — | Archive a closed Job and move its document to the archive. |
| `job.unarchive` | `id: string` | — | Restore an archived Job document without changing its completion status. |

### Tasks and Plans

| Method | Required | Optional | Operation |
| --- | --- | --- | --- |
| `task.add` | `job: string`<br>`title: string` | `name: string`<br>`dependencies: string[]=[]` | Create a Task with its dependency links in one transaction and generate its note without publishing a Plan. |
| `task.add-many` | `items: object[]` | — | Internal RPC for [manager batches](#manager-only-batch). Supply 2–32 independent `task.add` parameter objects for one Job, each with its own `idempotency_key`. |
| `task.update` | `id: string` | `name: string`<br>`title: string`<br>`position: integer` | Change a Task's display name, title, or board position. |
| `task.list` | — | `job: string`<br>`ready: boolean=false`<br>`status: string` | List Tasks, optionally filtered by Job, Project, status, or readiness. |
| `task.show` | `id: string` | — | Show a Task's status, dependencies, Plan reference, and current lease. |
| `task.depend` | `id: string`<br>`dependency: string` | — | Add a prerequisite Task in the same Project before execution has started. |
| `task.undepend` | `id: string`<br>`dependency: string` | — | Remove a prerequisite Task before execution has started. |
| `task.claim` | `id: string` | — | Acquire a planning lease for the current session. |
| `task.start` | `id: string` | — | Begin execution with the current lease, a published Plan, and DONE prerequisites. |
| `task.heartbeat` | `id: string` | — | Renew a Task lease using its owning session and lease token. |
| `task.release` | `id: string`<br>`reason: string` | — | Release ownership and mark the Task BLOCKED with a handoff reason. |
| `task.block` | `id: string`<br>`reason: string` | — | Mark a Task BLOCKED with a reason and release its lease. |
| `task.wait` | `id: string`<br>`reason: string` | — | Mark a Task `WAITING_USER` with a reason and release its lease. |
| `task.fail` | `id: string`<br>`reason: string` | — | Mark a Task FAILED with a reason and release its lease. |
| `task.done` | `id: string` | `review_policy: string`<br>`expect_job_revision: integer` | Mark an EXECUTING Task DONE and release its lease. |
| `task.cancel` | `id: string` | `review_policy: string`<br>`expect_job_revision: integer` | Cancel a Task and release its lease. |
| `task.retry` | `id: string` | — | Return a FAILED Task to TODO so it can be claimed again. |
| `task.reopen` | `id: string` | — | Return a DONE or CANCELLED Task to TODO so it can be claimed again. |
| `plan.create` | `task: string` | `body: string`<br>`file: string` | Publish the first Plan from `body` or `file` while holding the Task lease. |
| `plan.revise` | `task: string` | `body: string`<br>`file: string` | Change an existing Plan's body in the same Task note while holding its lease. |
| `plan.show` | `task: string` | — | Show the current Plan's body, metadata, and absolute file path for a Task. |

The optional `task.add` dependency array accepts existing Task IDs or unambiguous
prefixes in the same Project. Taskix deduplicates entries and adds them to any
prerequisites inherited from a Job follow-up. An invalid prerequisite rejects
the entire creation request.

### Conversation and routing

| Method | Required | Optional | Operation |
| --- | --- | --- | --- |
| `conversation.list` | — | `full: boolean=false`<br>`after: integer=0`<br>`limit: integer=32` | Read pending turns in source order, including their selection revision. |
| `conversation.show` | `turn: string` | — | Read a turn's original messages and current binding. |
| `conversation.attach` | `job: string`<br>`turns: string[]` | `conversation_revision: integer` | Attach selected discussion turns to an ACTIVE session Job. |
| `routing.metrics.report` | — | `details: boolean=false` | Show adoption, fallback reasons, reviewed accuracy, and threshold comparisons. |
| `routing.metrics.list` | — | `limit: integer=50` | Show recent requests and their individual answer scores. |
| `routing.metrics.label` | `request_id: string`<br>`review: string` | — | Record human assessment of the full proposed route and Issue association. |
| `routing.snapshot` | — | — | Refresh leases and Issue edits and return bounded prompt routing context. |
| `routing.candidates` | `project_id: string` | — | Read bounded ACTIVE and `PENDING_REVIEW` Jobs and their Tasks by exact Project ID. |
| `routing.revision` | `job_id: string` | — | Read only identity and lifecycle fields by exact Job ID. |

### Hooks, events and Obsidian

| Method | Required | Optional | Operation |
| --- | --- | --- | --- |
| `hook.record` | `file: string` | `job: string` | Record visible messages from a capture file. |
| `hook.stop` | — | — | Acknowledge turn completion without starting new work. |
| `hook.session-start` | — | — | Recover the session's Tasks blocked by interruption or lease expiry into planning. |
| `hook.pre-compact` | — | — | Submit staged Memory sources before compacting the current session. |
| `hook.session-end` | — | — | Submit staged Memory sources and release active Task leases. |
| `hook.interrupt` | — | — | Release an interrupted session's Task leases while preserving its Plans. |
| `hook.heartbeat` | — | — | Renew all active Task leases owned by the session. |
| `event.policy` | — | `enabled: boolean`<br>`retain_days: integer`<br>`interval_seconds: integer` | Inspect or configure automatic Taskix-owned event retention. |
| `event.maintain` | — | `retain_days: integer=30`<br>`prune: boolean=false`<br>`apply: boolean=false`<br>`vacuum: boolean=false` | Preview historical payload compaction and optional age-based pruning. |
| `event.list` | — | `job: string`<br>`after: integer=0`<br>`limit: integer=100` | List events after a sequence cursor, optionally filtered by Job and limited in count. |
| `obsidian.connection` | — | — | Read the Obsidian connection configuration without loading task records. |
| `obsidian.show` | `id: string` | — | Query one registered Task, Job, Issue, or Milestone by its exact ID. |
| `obsidian.sync` | `id: string` | — | Import editable content from one registered Issue or Milestone note. |
| `obsidian.snapshot` | — | — | Query registered notes and authoritative status properties without lease credentials. |

### Memory

| Method | Required | Optional | Operation |
| --- | --- | --- | --- |
| `memory.sync` | — | `after: string=""`<br>`limit: integer=20` | Restore one page of read-only project memory notes from the database. |
| `memory.document` | `path: string` | — | Read the authoritative Markdown for a managed vault-relative memory path. |
| `memory.projection-status` | — | — | Inspect pending publication and preserved edit conflicts. |
| `memory.search` | `query: string` | `limit: integer=10` | Search project memory (offline FTS fallback is available). |
| `memory.show` | `id: string` | `revision: integer` | Read one current or historical memory. |
| `memory.list` | — | `after: string=""`<br>`limit: integer=20`<br>`all: boolean=false` | List a bounded memory page. |
| `memory.context` | `query: string`<br>`turn: string` | `budget: integer` | Retrieve a small context, deduplicated within a session. |
| `memory.source` | `receipt_id: string` | `message: string`<br>`offset: integer=0` | Inspect source evidence or a bounded message page. |
| `memory.create` | `file: string` | — | Add a memory from a JSON `MemoryInput` document through the service. |
| `memory.update` | `id: string`<br>`revision: integer`<br>`file: string` | — | Update a memory with an explicit expected revision. |
| `memory.forget` | `id: string`<br>`revision: integer`<br>`reason: string` | — | Remove a memory from retrieval and suppress replay of its evidence. |
| `memory.set-status` | `id: string`<br>`status: string`<br>`revision: integer`<br>`reason: string` | — | Change lifecycle status while preserving history. |
| `memory.reindex` | — | `after: string=""`<br>`limit: integer=50` | Rebuild a bounded FTS page without changing memory content. |
| `memory.compact` | — | `after: string=""`<br>`limit: integer=10` | Enqueue a bounded page of low-priority semantic compaction proposals. |
| `memory.work` | `id: integer` | — | Inspect one durable maintenance task and its audit. |
| `memory.retry` | `id: integer` | — | Retry failed work against its current source revision. |
| `memory.receipt` | `receipt_id: string` | `wait_seconds: integer=0` | Inspect receipt coverage; optionally wait with a deadline. |
| `memory.backfill` | `job: string` | `offset: integer=0`<br>`limit: integer=20` | Explicitly backfill a bounded page of a historical Job. |
| `memory.ask` | `query: string` | — | Run a separately limited, read-only Agent query with citations. |

## Results, guards and pagination

| Operation | Fields clients use |
| --- | --- |
| `project.check` | `tracking.enabled`, `tracking.matched_rule`, `tracking.matched_path`. Read-only. |
| `task.show`, `task.claim`, `context` | Look up the Task ID, status/phase and revision. Task detail exposes `current_plan` and `lease`. In scoped context the active Task is under `task`. A missing current Plan is null. |
| `job.show` | Inspect the Job status, review policy and revision before a guarded transition. |
| `issue.list`, `issue.show`, `milestone.show` | Issue pages have `items`, `total`, `complete` and `next_cursor`. Issue detail groups `issue`, `jobs` and `milestone`. Milestone detail groups `milestone` and `progress`. |
| `conversation.list` | A page of pending turns and a selection `revision`. Check `complete` before treating the page as the full candidate set. `full:true` includes original message bodies. |
| `event.list` | Object with `events`, `next_cursor`, `pruned_through` and `history_truncated`. Pass `next_cursor` as the next integer `after`. A stale cursor can point into pruned history. |
| `sync`, `obsidian.connection`, `memory.document` | Respectively `{"synced":true}`, document configuration under `documents` plus `protocol_version`, and `path`, `id`, `project_id`, `revision`, `text`. |

**Write guards.** On Job creation, update or follow-up, `issue_revision` and `issue_content_hash` require `issue`. A selected conversation can also carry `conversation_revision`, `conversation_target` and `expect_revision`. For `task.done`, `task.cancel` and `job.submit`, provide both `review_policy` and `expect_job_revision` to apply an assessed completion policy, or omit both. The policy values are `required` and `none`. For `project.merge`, `expect_revision` guards the first Project and `second_revision` guards the second.

**Filter and edit constraints.** `job.list` accepts one of the status switches `active`, `pending_review`, `completed` or `archived`. Its `issue` and `unassociated` filters conflict. `period` is a month (`YYYY-MM`), and date bounds use `YYYY-MM-DD`. A set field and its clear/unlink switch conflict when declared as alternatives, for example `issue_type` and `clear_type`, or `due_date` and `clear_due_date`. Issue types are `feature`, `bug`, `enhancement`, `documentation`, `question` and `refactor`. `issue.list.status` accepts `TODO`, `ACTIVE`, `PENDING_REVIEW`, `COMPLETED`, `CANCELLED` or `ALL`.

`job.list` applies `limit` after filtering and ordering. The range is 0 through 4,294,967,295. A limit of 0 returns an empty list.

**Maintenance.** Event retention accepts 1–36,500 days, and the policy interval accepts 60–31,536,000 seconds. Event maintenance previews by default. `vacuum:true` requires `apply:true`. Routing metrics list limits are 1–1,000 and a review label is `correct` or `incorrect`.

## Local IPC v1 and service operations

The configuration identifies the main endpoint. On Unix the client canonicalizes the selected configuration path, hashes it with SHA-256, and uses the first 24 hexadecimal characters in `/tmp/taskix-ipc-<effective-uid>/<digest>.sock`. The socket and directory are private and owned by that user. On Windows the adjacent `<canonical-config>.tcp` descriptor identifies a loopback port and proof. The client checks the server greeting, then sends the proof before the first frame. Use the shared IPC client for endpoint discovery and authentication.

A frame starts with an unsigned four-byte big-endian byte length followed by that many bytes of UTF-8 JSON. The main endpoint limits requests to 4 MiB and responses to 8 MiB. Frame length includes the JSON wrapper. The native JavaScript client's default request timeout is 30 seconds. Hooks use shorter deadlines. These wrappers apply to both JSON-RPC and the existing `op` messages.

```json
{"version":1,"request":{"op":"status"}}
```

The IPC response is `{"version":1,"ok":true,"result":...}` or `{"version":1,"ok":false,"error":"..."}`. For a JSON-RPC operation, the outer IPC result contains the **whole JSON-RPC reply**, including a possible JSON-RPC error. A successful JSON-RPC reply in turn contains the Taskix result envelope. For `op:"status"` the IPC result is a status object directly.

| Main service op | Fields in addition to `op` | IPC result |
| --- | --- | --- |
| `command` | Absolute `cwd`, `args` array of CLI strings | Taskix schema-v1 result. Used by CLI forwarding, automatic hooks and existing Obsidian calls. |
| `status` | None | `tasks`, `memory` and `decisions` health/configuration summaries. |
| `host_settings` | None | Service-managed settings for hosts, or null when that mode is inactive. |
| `decision` | `protocol`, `model`, provider-encoded `body` object | The provider's JSON reply. Protocol and model must match the configured service. |
| `reload` | None | `{"reloaded":true}` on success. Changes to storage, documents or other restart-only settings are rejected. |

The standalone CLI also provides local commands including `init`, `serve`, `env`, `completions`, `status`, `doctor`, `reload` and `obsidian setup`. Some use service operations internally. The CLI can use `--json` to print a Taskix result. The native tool already returns structured data.

## Host event and document protocols

Codex and Claude hooks read a JSON event from stdin. Common fields include `hook_event_name`, `session_id`, `cwd` and, when available, `turn_id`, `prompt` or `transcript_path`. The manifests register session start/end, user prompt, pre/post tool use, pre-compaction, stop and interrupt handling. Claude has an additional failure hook. The native extensions map their hosts' lifecycle callbacks into the same workflow.

A hook can emit `{}` or `{"hookSpecificOutput":{"hookEventName":"SessionStart","additionalContext":"..."}}`. The shell bridge leaves stdout empty on pre-compaction. A discussion notice may give the current turn ID for the next tool call. Session events and heartbeat operations maintain leases. Recording uses `hook.record` and a JSON file containing a message array or an object with `messages` and turn metadata. Only visible user/assistant content belongs in the capture. See the [host event-to-action mapping](task-workflow-mechanisms.md).

Obsidian discovers the configured document root through `obsidian.connection`. `obsidian.snapshot` reads the board, `obsidian.show` reads an entity note, and `obsidian.sync` synchronizes that entity before returning its note data. The plugin also writes through the same service using stable entity IDs and revision guards. See the [document edit and synchronization protocol](obsidian-edit-sync.md).

A minimal capture file for `hook.record`:

```json
{
  "turn_id": "TURN",
  "source": "host",
  "messages": [
    {"id":"message-1","role":"user","text":"Verify the five nodes."}
  ]
}
```

## Memory IPC operations

The main service resolves the Project and translates public `memory.*` methods into requests on the Memory database endpoint. The Memory API uses snake_case operation names. The daemon handles `reload`, `sync` and `backfill` directly. The remaining operations below use the tagged Memory request type. Every row except `reload` and the optional Project on `status` requires a `project` string.

| Memory op | Additional fields | Purpose |
| --- | --- | --- |
| `status`, `projection_status` | None | Inspect service or document projection state. |
| `search` | `query`, optional integer `limit` | Search within the Project. |
| `show` | `id`, optional integer `revision` | Read a current or historical memory. |
| `list` | Optional `after` string, `limit` integer, `all` boolean | Read a page of memories. |
| `context` | `session`, `turn`, `query`, optional integer `budget` | Retrieve context for a specific turn. |
| `source` | `receipt_id`, optional `message_id` and integer `offset` | Read evidence. The public method calls the message selector `message`. |
| `create`, `update` | `content` object, `actor`; update also requires `id` and integer `revision` | Write Memory content. The public adapter reads `file` and sends parsed JSON. |
| `set_status` | `id`, integer `revision`, `status`, `reason`, `actor` | Apply a lifecycle change. `memory.forget` sets status to `forgotten`. |
| `reindex`, `compact` | Optional `after` string and integer `limit` | Process one maintenance page. |
| `work`, `retry` | Integer `id` | Inspect or retry durable work. |
| `receipt` | `receipt_id` | Look up receipt coverage. Public `wait_seconds` controls polling at the caller. |
| `ask` | `query` | Run a configured read-only deep query. |
| `sync` | Optional `after` string and integer `limit` | Synchronize a projection page. |
| `backfill` | `job`, optional integers `offset` and `limit` | Backfill a bounded Job page. |
| `reload` | None | Reload supported Memory settings. |

`memory.document` reads authoritative document text through the Taskix document path. A Memory write's `actor` is `agent` or `human`. The content object carries `title`, `conclusion`, `rationale`, `scope`, `tags`, `kind` and `evidence`, with optional `fact`, `conditions` and `valid_until`. See the [Memory content and evidence types](../crates/agentix-memory/src/domain.rs) and [Memory architecture](taskix-memory-design.md).

## Decision provider protocols

The decision client encodes the same state and choice questions into one of three HTTP formats. In service-managed mode, `op:"decision"` passes that body to the daemon, which owns the endpoint and credential. Its request body limit is 24,000 bytes and the provider reply limit is 1 MiB.

| Protocol | Request JSON | Reply handling |
| --- | --- | --- |
| `typesafe` | `model`, `state`, and named `questions` | The client consumes the provider's answers object. The service uses bearer authentication. |
| `openai_decisions` | `model`, an `input` message with `input_json` data, and a `questions` array with named choices | The client normalizes answer choices/probabilities to its decision contract. The service uses bearer authentication. |
| `gemini` | `systemInstruction`, `contents`, and `generationConfig` with a JSON response schema | The client decodes the candidate's JSON text and validates the answers. The service uses the `x-goog-api-key` header. |

A provider decision can select or recommend an action. Mutations still run through the applicable Taskix method and its ownership, revision and lifecycle checks. See the [provider configuration and formats](decision-providers.md).

## Memory model, embedding and metrics interfaces

Memory config uses a different protocol vocabulary from decision routing. Model requests carry instructions, conversation or input items, and tool definitions. For embeddings the caller supplies a batch of texts and validates the number and dimensions of the returned vectors.

| Memory provider protocol | Agent model endpoint or resource | Embedding endpoint or resource |
| --- | --- | --- |
| `openai_responses` | `responses` | `embeddings` |
| `openai_chat_completions` | `chat/completions` | `embeddings` |
| `anthropic` | `messages` | Unsupported |
| `google` | Model resource with `:generateContent` | Model resource with `:batchEmbedContents` |
| `ollama` | Unsupported | `api/embed` |

The optional application metrics endpoint serves a scrape at `GET /metrics`. It exposes a text metrics snapshot. For routing decision records and human review labels, use `routing.metrics.list`, `routing.metrics.label` and `routing.metrics.report` from the native catalogue. See the [application metrics reference](application-metrics.md), [Memory model adapter](../crates/agentix-memory/src/providers/model.rs) and [embedding adapter](../crates/agentix-memory/src/providers/embedding.rs).

## Implementation references

- [MCP tool registration](../plugins/taskix-manager/codex/server.mjs), [host adapter and lease handling](../plugins/taskix-manager/runtime.mjs), [native RPC client](../plugins/taskix-manager/taskix-cli.mjs)
- [Service RPC decoder](../crates/taskix/src/service/rpc.rs), [service operations](../crates/taskix/src/service.rs), [method definitions](../crates/taskix/src/main.rs), [Issue and Milestone fields](../crates/taskix/src/issues.rs)
- [IPC framing](../crates/agentix-memory/src/ipc.rs), [JavaScript IPC client](../plugins/taskix-manager/obsidian/taskix-sync/service-client.cjs), [Memory operations](../crates/agentix-memory/src/api.rs)
- [Codex MCP end-to-end tests](../plugins/taskix-manager/tests/codex-mcp.test.mjs), [service contract tests](../crates/taskix/tests/task_service.rs)
