# Task Decomposition, Skills, and Hooks

This document explains how the task-management components work together: who breaks down requirements, who decides when work starts or finishes, who maintains session state, and which operations are protected when multiple agents work concurrently. For command arguments and installation instructions, see the [task board guide](https://github.com/tenfyzhong/agentix/wiki/Taskix) and [plugin guide](https://github.com/tenfyzhong/agentix/wiki/Taskix-Manager). For native method signatures, JSON envelopes and IPC framing, see the [Taskix protocol reference](taskix-protocols.md).

First decompose the requirement into a Task DAG, create or resolve every node’s Task ID, and configure each edge A → B with `task depend B_ID A_ID`. Verify the stored dependencies against the DAG before implementation. Each Task already has a note with managed frontmatter at this point. When taking up a Task, follow `claim → publish Plan in its note → start → execute and verify → done`. The agent makes decisions using the Skill, hooks respond to host events, and taskix validates and persists task state.

## 1. Responsibilities

| Component | Responsibilities | Outside its scope |
| --- | --- | --- |
| Agent | Understand requirements, decompose work, claim Tasks, write Plans, execute, and verify acceptance | A natural-language statement such as "finished" does not change database state |
| Skill | Provide the agent with a workflow, command guidance, and document rules | Does not run continuously, acquire locks, execute tests, or enforce compliance |
| Hook / Extension | Handle session events, optionally classify prompt ownership with Jev, inject task context, renew leases, and handle exits and resumption | Does not decompose work, generate Plans, or automatically call start or done |
| taskix / agentix-task | Validate state transitions, ownership, dependencies, revisions, and idempotency; persist changes | Does not judge business correctness or run acceptance commands from a Plan |
| SQLite | Store Project, Milestone, Issue, Job, Task, and Plan metadata, leases, and events | Does not store complete Plan bodies or isolate code workspaces |
| Obsidian files | Store Plans and editable delivery documents; display generated boards | Issue documents import authored requirements; Taskix Sync submits supported Obsidian status edits through taskix |

The Skill defines working instructions, hooks adapt host events, and taskix provides validated task operations. None replaces the others.

## 2. Decomposing Work

### 2.1 Project, Job, Task, and Plan boundaries

- **Project: a long-lived project.** Worktrees of the same Git repository share one Project. Non-Git work can use a stable directory.
- **Job: one independently tracked execution round.** New requirements for the same project get new Jobs instead of being appended indefinitely to a completed Job.
- **Issue: a durable project requirement with human acceptance.** It can span multiple Jobs and optionally belong to one Milestone. Independent Jobs are valid.
- **Milestone: a basic project delivery grouping.** It records a goal, order and optional due date.
- **Task: work that one agent can claim and deliver.** Each Task should have a clear result, scope, and verification method.
- **Plan: the current Task's execution approach.** Write it after claiming the Task; publish changes through `plan revise` to update the same file and advance the Task revision.

A Job's `goal` records the overall objective and acceptance conditions. Tasks currently have no separate structured acceptance field. Put the detailed scope, test approach, and risks in the Plan; delivery notes can go in the Job's Notes section.

### Issue association and acceptance

Issue is the requirement; Job is one execution round. A Job references at most one Issue, and an Issue can have multiple Jobs. Existing owned association and explicit IM Issue/Job selection take priority. Jev can select one same-Project TODO/ACTIVE candidate; ambiguity returns to the main Agent for full reading. No match keeps the Job independent. Association is guarded by the Issue revision/content hash. The first successful associated Task start activates a TODO Issue; claim and planning do not. Job completion does not complete or submit the Issue.

Explicit Issue submission requires closed associated Jobs. A title-only Issue is valid; status transitions do not inspect Requirement, Acceptance Criteria or Notes. Human approval rechecks related Job readiness. Reject returns to ACTIVE with a reason. Cancellation stops unfinished associated work; reopening preserves history. Requirement notes are data, not permission to execute another Issue. After delivering the requested work, wait for human input. There is no automatic queue draining. See [Project Issue design](project-issues.md) for templates, shared Base views, IM and migration contracts.

### 2.2 Split by deliverables, not individual actions

For example, a Job to export a task list could be organized as follows:

```text
Project: agentix
└── Job: Export the task list
    ├── Task A: Implement the export data interface, including unit tests
    ├── Task B: Implement an independent CSV encoder, including unit tests
    └── Task C: Integrate the CLI and add end-to-end acceptance checks
        Dependencies: A, B
```

If the interface contract is already clear, A and B can run concurrently. C can be claimed and planned early, but it cannot start until both A and B are DONE. If B actually depends on A's output, declare that dependency rather than omitting it to increase concurrency.

Check the following when decomposing work:

1. Does each Task produce a verifiable result, rather than merely describe an action such as "read the code" or "edit files"?
2. Are its inputs clear, and does it depend on another Task's output?
3. Can it be completed in an independent worktree? If Tasks must change the same interface or configuration, should they first agree on a contract, declare dependencies, or assign an integration Task?
4. Does each behavioral Task include its own TDD cycle: a failing test, the smallest implementation, and passing validation?
5. Are all known initial Tasks and their dependency edges registered, with generated Task notes available, before implementation starts? This makes the scope visible and prevents premature Job completion. Prepare each detailed Plan when taking up that Task, after claiming it.

Do not split "write the failing test" and "implement the behavior" into independently executable Tasks that can bypass one another. Additional cross-module acceptance checks can be a downstream Task, but they do not replace each behavioral Task's own tests.

Manage dependencies with `task depend` and `task undepend`. They must stay within one Project, may cross Jobs, and must not form cycles. Dependencies cannot change after execution first starts; claim alone does not set the first execution timestamp.

Each Task note exports the prerequisite Task IDs in `dependencies`, including an explicit empty list when none exist. These properties come from SQLite and are restored by sync; Plan frontmatter cannot override them. `task start` checks the database and requires every prerequisite to be DONE. Use the completed outputs when preparing the dependent Task's Plan.

### 2.3 Who decomposes work, and how duplication is avoided

The primary agent currently creates Jobs and Tasks using the Skill, or the user assigns existing work. Hooks do not decompose requirements, and SQLite does not generate a task graph from natural language.

Use one coordinator to manage a Job's initial decomposition at a given stage, while execution agents claim existing Tasks. This is a coordination convention, not a Job-level planning lock provided by the system:

- `claim` protects an existing Task, not the decision about which Tasks to create.
- Two planners can submit separate requests that create semantically identical Tasks; the system does not automatically deduplicate them.
- An idempotency key prevents duplicate records when retrying the same request. It cannot recognize that two different requests describe the same requirement.

Exclusive ownership of one Task and one-time decomposition of a requirement are different problems. A future Team layer must define its coordinator and task-graph update process separately.

## 3. Why Claim Comes Before the Plan

If agents write a Plan before claiming the Task, two agents can plan and write files for the same unclaimed Task before discovering that only one can own it. A file-write lock serializes writes; it does not decide which agent should do the planning.

The workflow establishes ownership before allowing Plan publication:

```mermaid
sequenceDiagram
    participant A as Agent
    participant C as taskix / Service
    participant D as SQLite
    participant F as Document directory
    A->>C: claim(task, executor, session)
    C->>D: Validate and create a lease in a short transaction
    D-->>A: PLANNING + lease token
    A->>A: Write the Plan using the Skill
    A->>C: plan create/revise + session/token
    C->>F: Acquire output lock, validate ownership, and write Plan
    C->>D: Revalidate and register the version in a transaction
    A->>C: start + session/token
    C->>C: Validate Plan file, dependencies, and lease
    C->>D: Switch to EXECUTING and retain token
    A->>A: Implement, test, and verify acceptance
    A->>C: done + session/token
    C->>D: Mark DONE and release the lease
```

The board still has seven status columns. PLANNING and EXECUTING are phases within IN_PROGRESS, not additional columns.

| Operation | Preconditions | Result |
| --- | --- | --- |
| claim | Task is claimable; neither the Task nor the executor/session pair has a lease | Enter IN_PROGRESS / PLANNING and obtain a new token; no existing Plan or completed dependencies required |
| plan create/revise | Hold the Task's valid session/token | Write and register a Plan version without starting execution |
| start | Be in PLANNING with a valid lease, a nonblank current Plan file, and all dependencies DONE | Enter EXECUTING with the same token; set `started_at` on the first execution start |
| done | Be in EXECUTING with a valid lease | Enter DONE, clear the phase and lease, and check Job readiness for review |
| block / wait / fail / release | Satisfy the applicable transition rules; supply current ownership when leased | Record the reason and release the lease; release enters BLOCKED |

Validation of `done` establishes that the state and ownership are valid. **It does not prove that acceptance checks passed.** The agent must follow the Skill to check that tests ran and results meet the user's requirements, with user or independent review when needed.

A Job enters PENDING_REVIEW when at least one non-CANCELLED Task exists and every such Task is DONE. A reviewer approves it to COMPLETED or rejects it to ACTIVE, preserving Task outcomes. Cancelling every Task does not count as delivery. See the [Task and Job state machines](task-state-machines.md) for all transitions and guards.

## 4. How the Skill Works

The plugin's [taskix-manager Skill](../plugins/taskix-manager/skills/taskix-manager/SKILL.md) is an instruction file for the model, not a background process. Once the host loads the plugin's skills directory, the agent uses it when relevant. Codex/Claude session-start hooks also remind the agent to use the Skill, but that reminder does not guarantee that the model has read or followed every instruction.

The Skill guides the agent to:

1. Read `taskix context --session <actual-host-session-id> --json` first and prioritize continuing an existing Job/Task.
2. Decide whether the request needs durable tracking; do not create a Job for every short question.
3. Discover or register the Project, create or reuse a Job, and decompose Tasks and dependencies.
4. Draft and publish the Plan only after claim succeeds; do not keep writing that Task's Plan after a claim conflict.
5. Execute only after start succeeds, and renew the lease during both planning and execution.
6. Call done only after acceptance checks pass; use the appropriate command and a concrete reason for blockers, user decisions, or failures.

This creates two kinds of checks:

- **Agent judgment and working instructions:** sound decomposition, an adequate Plan, adherence to TDD, and actual acceptance verification.
- **Programmatic validation:** a valid lease, legal state transitions, DONE dependencies, an existing nonblank Plan file, and revision checks.

The program does not understand the Plan's meaning and cannot prevent arbitrary code-file edits before start. The Skill and code-workspace isolation remain necessary.

### Context is not complete shared memory

`context` returns facts such as Project/Job/Task IDs, Task status and phase, leases, the current Plan path, and document configuration. It does not include the full session history, a Job-wide shared memory, or the Plan body. The agent must additionally call `job show`, `plan show`, or read the relevant documents.

A session query may return empty task fields when there is no active Task. It does not automatically create a Job or claim new work.

## 5. How Hooks and Extensions Work

This document uses "hook layer" for both host integration mechanisms: Codex/Claude command hooks and Pi/OMP in-process extension callbacks. Both ultimately call the same taskix.

### 5.1 Codex / Claude: command hooks

Codex loads the lifecycle and Interrupt events from [hooks/codex.json](../plugins/taskix-manager/hooks/codex.json). Claude discovers [hooks/hooks.json](../plugins/taskix-manager/hooks/hooks.json) by default and adds PostToolUseFailure from its manifest-selected [hooks/claude.json](../plugins/taskix-manager/hooks/claude.json). Both hosts run the Node entrypoint [hooks/run.mjs](../plugins/taskix-manager/hooks/run.mjs), which reads host event JSON from stdin and passes it to the shared runtime. The Codex commands explicitly select MCP instructions for discussion and lifecycle decisions.

Codex also loads the bundled [Taskix MCP tool](../plugins/taskix-manager/codex/server.mjs) for explicit agent reads, writes, and decision checkpoints. The tool shares the hook's IPC endpoint discovery. It discovers the private socket or Windows loopback descriptor for `TASKIX_CONFIG` or the default configuration on each request. It uses the current Codex session and worktree for lease and project scope. Service failures reach the tool caller without a CLI fallback.

Codex `/btw` runs the same routing, lease, and completion hooks as a primary
session, using the side thread's own session and turn IDs. Discussion stays
in drafts until the agent selects turns for tracked work. For a saved
`tui_side_chat` rollout, the hook also sends the parent session ID. Taskix
resolves the parent Job in the same Project when it first stages the turn.
Schema 29 stores that optional link in `discussion_parents`. When `job.begin`
creates a Job and its Tasks, the earliest selected turn with a valid parent
supplies the Obsidian `parent_job` link. The link grants no lease or assignment.
Later prompts go through routing again. Upgrading leaves historical Jobs unchanged.

| Configured host event | Commands | Plugin behavior |
| --- | --- | --- |
| SessionStart | `taskix hook session-start`, then `taskix context` | Attempt to resume eligible Tasks; return the actual session ID, task facts, and a Skill reminder as additional context |
| PreToolUse | `taskix hook heartbeat`, then `taskix context` | Renew active leases and surface Issue cancellation facts |
| PostToolUse | `taskix hook heartbeat`, then `taskix context` | Renew active leases and surface Issue cancellation facts |
| Stop | `taskix hook heartbeat` | Renew leases without taking additional work or requesting continuation; the legacy `hook stop` command is a compatibility no-op |
| Codex Interrupt | `taskix hook interrupt` | Mark active Tasks as system BLOCKED with reason `session interrupted`; release leases and preserve Plans |
| Claude PostToolUseFailure | `taskix hook interrupt` only when `is_interrupt` is boolean `true` | Release interrupted work; ordinary failures neither renew nor release ownership |
| PreCompact | `taskix hook pre-compact` | Stage the latest visible text and submit the session's staged Memory sources |
| SessionEnd | `taskix hook session-end` | Submit staged Memory sources, mark in-progress Tasks as system BLOCKED, and release their leases |

Command hooks do not stay running or start a heartbeat daemon. There is no periodic heartbeat without tool events; a single long tool call or an idle gap exceeding 15 minutes can still expire the lease. A PostToolUse heartbeat after expiry or interruption cannot revive the old lease; session resumption or a new claim is required. Stop means normal turn completion, not user interruption. Interrupt, PreCompact, and SessionEnd request a three-second hook timeout; other command hooks allow 30 seconds. The host may impose a shorter total shutdown budget. See the [lifecycle guide](https://github.com/tenfyzhong/agentix/wiki/Taskix-Manager#lifecycle-behavior) for event availability, host requirements, and explicit cleanup when no event arrives.

PreToolUse renews leases and supplies cancellation facts. It does not check whether the next tool will bypass taskix to write a Plan, and it is not a general file-write interceptor. If Taskix IPC is unavailable, the hook skips Taskix work and lets the agent continue. Hook IPC requests use a 1.5-second timeout. Connection failures are reported through hook diagnostics or host warnings, and a later hook can resume Taskix work when the service returns. Skipped heartbeats leave the current lease expiry in effect. Explicit Taskix operations and service-side validation errors still return errors to the caller.

These descriptions cover the repository's configuration and implementation, not verified live loading in every host version. The host must load the plugin correctly and satisfy its hook-enablement and trust requirements. Installation entrypoints are documented in the plugin guide.

### 5.2 Pi / OMP: extension callbacks and a structured tool

Both [pi.ts](../plugins/taskix-manager/extensions/pi.ts) and [omp.ts](../plugins/taskix-manager/extensions/omp.ts) call the shared `registerExtension`. Each host selects its entrypoint through its package configuration.

| Callback or tool | Plugin behavior |
| --- | --- |
| session_start | Resume eligible Tasks and start a once-per-minute heartbeat; on a session switch, attempt to release the previous session's task ownership through session-end |
| before_agent_start | Wait for pending cleanup, restart paused heartbeat, and inject current facts; never claim implicitly |
| agent_start | Reset the previous aborted-result marker |
| Pi agent_end + agent_settled | Release interrupted work at idle settle; successful final responses leave Issues unchanged for explicit user input |
| OMP agent_end | Release aborted work when `willContinue` is false; successful final responses leave Issues unchanged for explicit user input |
| session_before_compact | Run pre-compact to submit staged Memory sources |
| session_shutdown | Stop lease renewal and run session-end to submit staged Memory sources and release leases |
| taskix tool | Accept a method and named JSON parameters, connect to the Taskix service, and return JSON results or errors |

For example, the agent supplies:

```json
{
  "method": "task.start",
  "params": { "id": "task_ID" }
}
```

The extension supplies the session and executor from the host context. For Task writes it resolves the requested Task, including an unambiguous prefix, and attaches a lease held by the current session. The lease lookup uses the same service as the write. Metadata mutations, including Job/Project delete, also receive an idempotency key derived from the host, session, and tool call ID. Retrying a committed delete returns its original result without duplicate events. Sync and lifecycle heartbeats run without this automatic retry key.

The tool sends JSON-RPC 2.0 requests over local IPC. Each request has an ID, a dotted method name, named JSON parameters, and a host-supplied `context` containing identity and cwd. Replies echo the ID and carry a Taskix result or a JSON-RPC error. Plan bodies, including newlines and leading hyphens, are plain strings. A policy probe such as `project check` goes directly to the service without reading project context or creating a Project. Shell-only hosts supply their own session and lease token when invoking the CLI.

For Task writes, the extension scopes cached lease reads by service configuration, session, and idempotency key. Concurrent retries share the original lease lookup, and a retry after a lost response reuses the original token. The cache holds up to 512 writes per extension instance. Use a new idempotency key for a new operation.

Pi/OMP reports periodic heartbeat failures and retries on later ticks. Interruption stops renewal before cleanup, and queued old timer callbacks cannot restart it. Cleanup errors propagate and keep renewal paused; repeated cleanup events can retry. Old-session shutdown and interruption callbacks cannot release the new session’s Tasks. Repeated session_start for the same session does not revoke an active executing lease. Lease expiry remains the fallback if the process exits, pauses for too long, or cannot schedule its timers.

### 5.3 Agentix IM integration

Taskix is independent of the IM bridge. With task boards enabled, `/issues`, `/issue ID`, `/issue new -title "Title" [-type <type>] [description]` and `/milestones` browse/manage project requirements even without an agent attachment. Execution controls select a writable same-Project session through existing session/workspace flows. Human acceptance is separate from Job delivery. See [Issue IM contract](project-issues.md#routing-and-im).

Plan creation remains part of the Taskix workflow. The IM refresh loop consumes committed events from SQLite. It stages **Task update** notifications when a Task waits for the user, is blocked, or fails, when a Job enters review, is rejected, or completes, when an Issue enters review, and when a Milestone is started, completed, cancelled, or reopened. Agentix uses the corresponding session's IM destination or falls back to an eligible private chat. See [Task update routing](https://github.com/tenfyzhong/agentix/wiki/Taskix#task-update-routing).

Each notification shows the entity type and title, followed by a `Status` line such as `In progress → Blocked` and a reason when recorded. The transition comes from the event's recorded statuses, so later changes to the entity do not alter the notification. Older events that lack a previous status display only the destination status.

## 6. Concurrency and Ownership

| Mechanism | Scope and duration | Purpose |
| --- | --- | --- |
| SQLite write transaction | A short database-level write lock from `BEGIN IMMEDIATE` through commit | Make state reads, validation, and lease writes atomic to prevent duplicate claims |
| Task lease | Valid for 15 minutes after claim, renewable through heartbeats | Maintain ownership during planning and execution and reject stale session/token writes |
| Document output lock | Held during Plan publication, start's Plan validation and commit, and projection synchronization | Serialize shared document writes and prevent start from interleaving with managed Plan writes |

When two agents claim the same Task, the first to commit gets the lease. The second sees the updated state inside its transaction and receives a conflict. A primary key also ensures one lease per Task, while a unique constraint limits each executor/session pair to one Task.

The database lock is not held after commit while the agent works. Different Tasks can therefore be planned, implemented, and tested concurrently. Short database writes and document output queue behind their locks; this does not serialize all task execution.

Two request-level protections complement these locks:

- `--expect-revision` prevents decisions based on an old revision from overwriting newer state. Use it when updating previously read task information. Plan publication changes the Task revision, so refresh it before subsequent operations.
- `--idempotency-key` returns the original result when the same request is retried, without duplicate entities or events; reusing the key for a different request is rejected. A replayed result is historical and does not establish current lease ownership. Recheck context before continuing work.

### Protection boundaries

- The supported target is multiple processes sharing SQLite on one computer, not a shared database on a network filesystem.
- Task leases do not lock Git files or terminate an agent that loses its lease. Code Tasks need separate branches/worktrees and explicit coordination of shared resources.
- Direct database edits, token sharing, and direct overwrites of Plan files bypass the normal coordination boundaries. Leases are not operating-system access controls.
- Context currently selects the first active lease for a session. If future team members share a session but claim Tasks under different executors, the existing automatic context and token injection cannot be assumed to distinguish them. Use separate sessions or add explicit Task/member addressing in the Team adapter.

## 7. Interruptions, Expiry, and Resumption

Automatic resumption applies to system interruptions, not manual blocks:

1. Claim enters PLANNING; heartbeats are required throughout planning too.
2. SessionEnd or a detected interruption marks the Task as system BLOCKED and releases its lease, preserving its Plan. A forcibly killed process, idle client disconnect, or host without the matching event may skip cleanup. After stopping that session’s work, explicit `taskix hook interrupt --session SESSION_ID` or `taskix hook session-end --session SESSION_ID` can release its leases.
3. Without a normal exit event, later CLI/library operations or Agentix refreshes check lease expiry and mark expired Tasks as system BLOCKED. No continuously running expiry scanner is required.
4. SessionStart for the same session attempts to reclaim its previously system-blocked Tasks. Resumption fails if another executor has taken over, the Job has closed, or other claim constraints are not met.
5. Successful resumption issues a new token and returns to PLANNING. It does not automatically resume execution, even if the previous phase was EXECUTING.
6. The agent reviews context, the workspace, and existing work, completes or revises the Plan, and explicitly starts before executing. The old token cannot publish a Plan, start, or finish the Task.

A Plan that has not yet been created, or a missing Plan file, does not prevent resuming planning ownership, but it prevents start. Manual `block`, `wait`, and `release` are not automatically resumable system blocks; they require an explicit new claim.

This distinction prevents a session restart from being mistaken for confirmation that dependencies and the execution workspace are still safe.

## 8. Documents and the Obsidian Status Bridge

SQLite is authoritative for task status, dependencies, revisions, ownership, and other metadata. Board, Dashboard, and Job task sections are logically read-only views generated from those facts. The optional desktop Taskix Sync plugin listens to saved status edits and submits supported changes through taskix.

Obsidian uses a native `Dashboard.base` table with clickable Name, Status, and Updated formula columns, filtered to active generated project Boards and sorted by recent activity. Board contains project metadata; there is no separate meta note or Project link on Board. Sync safely migrates registered legacy files after publishing replacements. Job task sections render dependency arrows, seven statuses, and task links in Mermaid, without repeating Dependencies prose.

`taskix` generates `Board.md` with a Job Base above a Task Base. Each native `kanban` view selects its exact project folder, entity tag, project ID, and unarchived notes. `groupOrder` selects the known statuses and preserves their empty columns. Each Task has one file under `Tasks/`, whose frontmatter records status and metadata and whose body contains the Plan. Jobs link these notes directly, so their checklists and authored Plan checklists do not duplicate task cards. Internal note links use Obsidian wikilinks. Rendering requires Obsidian 1.14 or newer with Bases; generating notes does not modify vault settings.

Document locations in SQLite are configuration-independent relative paths. Active
`Projects/<key>/...` paths resolve under `documents.root/documents.directory`;
logical `Archived Projects/<key>/...` paths resolve under
`documents.root/documents.archive_directory`. Project workspace roots identify source
repositories independently of document storage. SQLite abbreviates the current home
prefix as `~` (for example, `~/go/src/project`); runtime reads expand it. Generated
Board frontmatter uses the same home abbreviation. Project-folder rename and archive
recovery accept both abbreviated and legacy absolute Board roots after expansion,
while rejecting a different workspace. Workspace paths outside the home directory
remain unchanged. Moving the
vault or either configured document folder requires updating that configuration,
while Project, Job, Plan and document-registry paths remain stable. Obsidian links and
CLI absolute-path responses are calculated from the current configuration.

Creating a Job in an archived Project restores the same Project as part of the
Job creation transaction. Document synchronization moves the whole Project folder
back to the active location and publishes the new Job under its `Jobs/` directory.
If a filesystem conflict delays the move, the committed Job and restore remain
pending for document synchronization.

Schema 19 converts existing absolute archive paths in one database transaction,
including pending deletions, registered files and generated event/idempotency fields.
Invalid traversal aborts the complete migration; authored conversation is preserved.
Database triggers reject absolute document paths from older processes that still hold
open connections. Schema 20 also abbreviates home prefixes in Project roots, lookup
indexes, historical generated event/replay root fields, and Agentix sync cursor keys
in one transaction. Colliding numeric cursor keys retain the highest watermark;
incompatible values roll back the migration. Original conversation and message
text is preserved. Upgrade both Agentix and Taskix before opening a migrated database.

Task boards require Obsidian 1.14 or newer with the native Bases plugin enabled. Taskix Sync submits status edits and limits managed Kanban views to `min(600px, 70vh)` with internal scrolling. Recent Jobs and its status tables display all unarchived Jobs without a ten-item cap. Initialize against the vault with `taskix init --root /existing/vault`. SQLite retains ownership of task state, and state changes must go through Taskix or Agentix. Taskix Sync sends guarded writes directly to the running local Taskix service.

Taskix Sync debounces saved status changes, verifies the registered note identity and revision, and serializes CLI writes with idempotency keys. It never obtains or borrows leases. Unsupported transitions and ownership conflicts restore authoritative properties and show a Notice. Startup drift is reconciled without replaying offline edits. See the [supported status edits](https://github.com/tenfyzhong/agentix/wiki/Obsidian#status-edits).

Plan bodies live in the Task notes, alongside frontmatter properties. Projection preserves editable Goal/Notes sections, while an explicit `job update --goal` replaces the Goal. Agents must publish Plans through `plan create/revise`, not overwrite registered files directly.

- Agents use the separate Obsidian Skill to author bodies with `[[wikilinks]]`. If a temporary draft is needed, use a session-specific path and publish through taskix with the lease.
- taskix generates directories and projections deterministically. It does not start a model or automatically invoke the Obsidian Skill.

The Taskix service commits task state before replying and publishes durable pending projections in the background. Use `taskix sync --pending` to force repair without repeating the state change. Explicit offline writes may report `projection_pending` after successfully committing. Plan publication validates and writes the file before registering metadata transactionally. The filesystem and SQLite do not share one atomic transaction, so an interruption can leave an unregistered file. The implementation checks existing content at that path instead of blindly overwriting it.

Edits to generated Base definitions and other managed metadata are overwritten by projection. Without Taskix Sync, saved status edits also remain local until projection restores them. Manual Plan-body edits can refresh hashes through `sync` or `plan show`, but this provides no concurrent ownership protection and is not an agent collaboration workflow.

## 9. Extending the System for Agent Teams

The system already provides stable Job/Task IDs, individual Task claims, leases, `context` queries, cursor-based events, and optional `delegated_by=team:<id>` metadata. A Team can organize members around a Job and let them claim different Tasks.

Team membership, automatic scheduling, shared-context storage and version-conflict handling, Job decomposition locks, code merging, and automatic business acceptance are not implemented. `delegated_by` records origin only; it does not authorize other Team members to use a lease.

A future layer could assign the coordinator responsibility for requirements and the task graph, key shared context by Job ID, and let members read shared facts before claiming Tasks. Versioned documents and events can collect deliverables and verification results. Concurrent shared-context writes still need a Team-level design; Task leases do not solve that problem.

## 10. Implementation and Validation References

| Mechanism | Code or tests |
| --- | --- |
| Agent working instructions | [SKILL.md](../plugins/taskix-manager/skills/taskix-manager/SKILL.md), [command reference](../plugins/taskix-manager/skills/taskix-manager/references/commands.md) |
| Four-host hooks, context injection, and tool adaptation | [runtime.mjs](../plugins/taskix-manager/runtime.mjs), [hooks.json](../plugins/taskix-manager/hooks/hooks.json) |
| Context and hook command entrypoints | [taskix/main.rs](../crates/taskix/src/main.rs) |
| Claim, start, done, and session-resumption state machine | [mutations.rs](../crates/agentix-task/src/mutations.rs) |
| Write transactions, lease expiry, and idempotent replay | [store.rs](../crates/agentix-task/src/store.rs), [schema.sql](../crates/agentix-task/src/schema.sql) |
| Plan publication, output locking, and projection | [projection.rs](../crates/agentix-task/src/projection.rs) |
| Concurrent claims, state transitions, and resumption tests | [task_system.rs](../crates/agentix-task/tests/task_system.rs), [CLI integration tests](../crates/taskix/tests/cli.rs) |
| Actual CLI and host-adapter entrypoint integration tests | [integration.mjs](../plugins/taskix-manager/tests/integration.mjs) |

Existing tests cover competing CLI processes, phase transitions, stale tokens, planning resumption without a Plan, Plan validation, idempotent retries, and hooks calling the actual CLI. Host-adapter tests use event and API harnesses; they do not establish that a real model always decomposes work correctly, reads the Skill, or verifies acceptance. The opt-in Obsidian desktop test checks Dashboard tables, project filtering and links, native Kanban cards, and rendered note navigation in a foreground vault. Live host loading and trust remain separate acceptance checks. See the [coverage map](integration-coverage.md) for test entrypoints and boundaries.

Optional [Jev routing](https://github.com/tenfyzhong/agentix/wiki/Taskix-Manager#optional-jev-routing) runs before the coding Agent. It selects Job ownership and semantic Issue matches without lifecycle writes. Confident routes omit unrelated candidates and repeated tool-hook rules; low confidence, conflicts, incomplete evidence, or service failures return the decision to the Agent. Disabled or incomplete configuration preserves the default workflow.

Fallback ownership decisions remain with the main Agent. It reads complete Issue and Job evidence and applies guarded lifecycle commands. Taskix remains authoritative for transitions, dependencies and review policy. Optional metrics use an independent SQLite database through a worker with a 250 ms parent wait budget; metrics failures do not alter routing.
