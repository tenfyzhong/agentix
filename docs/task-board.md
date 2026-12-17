# Task board validation

## Human completion in Obsidian

Taskix Sync submits saved status edits over local IPC as `user:obsidian`, with
the displayed revision. Moving a Job note to `COMPLETED` is human acceptance of
the entire Job: one transaction marks its unfinished Tasks `DONE`, clears their
phases and blocking reasons, releases their leases, and completes the Job. Existing
`DONE`, `FAILED`, and `CANCELLED` outcomes remain unchanged. An empty Job can also
be completed by a human. Document projections follow
the committed Job state.

Moving an individual unfinished Task to `DONE` likewise needs no agent Plan or
lease. Revoked agent tokens cannot overwrite that result. Stale revisions still
reject the whole operation. Agent completion retains the normal Plan, execution,
lease and readiness checks; agents must not use the Obsidian actor identity.

## PR property projection

Job frontmatter includes a managed `prs` URL list, empty when no PR is referenced
in captured assistant replies. Projection recognizes GitHub-style `/pull/N`,
Gitea-style `/pulls/N`, and GitLab-style `/-/merge_requests/N` HTTP(S) URLs,
including self-hosted instances. It removes detail paths, queries and fragments
and deduplicates in conversation order. User-only references and issue URLs are
excluded. The list reflects current stored replies and is regenerated on sync;
manual property changes are overwritten. No network calls or schema migration
are required.

Agents report the full URL after successful PR creation. Normal host conversation
capture then updates the Job document, including late replies after delivery.
Tool output alone does not create an association. Links are references, not
verified PR creation or merge status; a review reply can also reference an
existing PR. Historical captured replies are projected on their next sync.
The regression test `job_pr_properties_follow_agent_replies_and_deduplicate_on_sync`
covers the empty list, multiple hosts, user/issue exclusion, canonicalization,
capture retries and sync.

## Conversation timing

Captured messages optionally carry `completed_at_ms` (Unix milliseconds), separate
from the database's `recorded_at` ingestion time. User inputs use the submission
or completed-input event; only the last visible assistant message receives the
turn completion time. Codex transcript capture uses `task_complete`; live Stop,
Agentix `TurnCompleted`, and extension `agent_end` handlers capture the observed
completion time before persistence. Antigravity's first PreInvocation captures
submission when the transcript does not provide it.

Job projection adds `Completed at` beneath each input/output heading using the
local time zone, and `Elapsed` beneath Agent output as output completion minus
input submission, in seconds with millisecond precision. Intermediate replies
have no completion time. Unknown legacy timestamps remain absent; ingestion
and Job creation times are never substituted. Missing endpoints or a backwards
clock omit elapsed duration. Replays preserve the first captured completion time,
including when an older producer resends the same text without timing metadata.

The conversation timing regressions cover transcript completion boundaries,
metadata-only updates, discussion staging, replay, legacy records, and deterministic
Markdown synchronization. They do not establish live host timing accuracy.

## Antigravity dual-source capture

Antigravity bridge events and Taskix transcript hooks use the same native
`<conversation>:step:<index>` message IDs. The bridge emits each visible planner
response separately, while history retains its aggregated `agent_text` preview.
The Taskix event collector preserves these IDs without adding the turn ID again.
This allows either arrival order and repeated captures to update one input and
one copy of each reply, preserving the first observed completion timestamps.
Identical prompts in different native steps remain separate turns.

Deploy the updated Agentix collector and bridge together. Existing stored duplicate
messages are not automatically rewritten; this change fixes future capture, not
historical data migration.

## Antigravity notification titles

The Antigravity plugin fills `session.name` on registration, `info` and
`snapshot` using the full conversation ID in the native summary store.
Session listings and Taskix notifications share the same bridge metadata.
Refreshes pick up titles generated after registration and subsequent renames.
Update the bridge plugin and restart agy to load this behavior.

For a known ID without a live connection, the bridge can still resolve a title
from `conversation_summaries.db` beside the configured session directory.
With the standard `antigravity-cli/brain` layout it also checks the sibling
desktop store at `antigravity/conversation_summaries.db` if needed. Both lookups
are read-only. Offline conversations stay out of `/sessions`. If no name is
available within the notification deadline, Taskix updates show the short ID
and omit the prompt preview.

## Validation

`make check` installs locked plugin dependencies, then runs Rust formatting, Clippy, workspace tests, and the Node built-in plugin tests. Install Node.js 24+ and npm. Direct Cargo invocations require `npm ci --ignore-scripts --prefix plugins/taskix-manager` first. Normal tests use temporary databases/directories and local mock services, not live accounts.

| Boundary | Automated coverage |
| --- | --- |
| State and ownership | Seven Task states with IN_PROGRESS split into two phases against ten commands (80 cases), no partial writes on rejection, claim-before-Plan, Plan/start ownership, missing/blank Plans, lease renewal/recovery/handoff, stale tokens, dependency changes, archival |
| Processes and storage | Eight competing CLI processes with exactly one claim winner; four concurrent Jobs; start waits for Plan writes and rechecks lease expiry; v1 phase migration preserves leases/timestamps; kill after SQLite commit but before projection, then replay without duplicate events and repair files |
| Document projection | Legacy Dashboard migration to Bases, collision preservation and retry, archive visibility and activity sorting; seven-state Mermaid graphs with cross-Job prerequisites and renamed links; native Bases Kanban views and per-task Obsidian notes, exact folder/project scope, frontmatter state projection and repair without SQLite writes, legacy Plan-path migration, editable Notes under concurrent writes, safe marker/symlink failures, and YAML-frontmatter Plan bodies |
| Host plugin | Actual Pi/OMP TypeScript entrypoints and lifecycle hooks invoke the compiled CLI; structured tool schema, plans, leases, Obsidian wikilinks, retry identity after lease release/lost responses and deletion, ordinary Claude failures and automatic Pi/OMP continuations that retain ownership, errors, aborts, identity fencing, and periodic heartbeat behavior |
| IM orchestration | Dashboard → project Jobs → Job ↔ Task navigation, attached-session scope and released work, sorted contextual menus, project/Job/task pagination, archive filtering, missing-document fallbacks, long Markdown/reasons/titles, read-only snapshots; session/revision/owner scoping, Wait/Fail reasons, cancellation, Job completion, notification paging, route isolation, retry after channel failure, durable delivery cursor after Engine reconstruction |
| Channel adapters | Actual Telegram HTTP and Feishu HTTP/WebSocket adapters exercise dashboard and detail navigation before attachment, attached `/board` and `/jobs`, and MarkdownV2/card output; task callbacks and reason messages verify SQLite state, projected Markdown, and notifications at local mock APIs |

The plugin tests use a minimal host API harness, not installed Pi/OMP loaders or model-generated tool calls. Codex/Claude hook tests execute their manifest commands with representative payloads, not live host sessions. CI runs the normal suite on Linux/macOS and task core/CLI/plugin checks on Windows; Unix-only symlink cases are excluded on Windows.

For actual Obsidian rendering, enable the ignored desktop tests explicitly. Open a test vault in Obsidian 1.14 or newer with Bases enabled, bring its window to the foreground, enable the Obsidian CLI, and ensure the chosen parent directory already exists:

```sh
TASKIX_OBSIDIAN_VAULT="Test vault" TASKIX_OBSIDIAN_PARENT="Tests" \
  cargo test -p taskix --test obsidian_smoke -- --ignored --nocapture --test-threads=1 \
    --skip mermaid_state_machine_diagrams_render_in_desktop
```

`OBSIDIAN_BIN` can select a specific CLI executable. For each format, the test creates an isolated `taskix-smoke-*` directory under that parent (default `Taskix-Acceptance/agent`) and a temporary tab, then restores the previous tab and deletes only its own generated files. It checks Dashboard columns, dates, archive/unarchive filtering and link targets through native navigation, plus separate Job/Task Kanban columns and cards, note identities and links, and task note bodies. The separate ignored `mermaid_state_machine_diagrams_render_in_desktop` test checks the three state-machine diagrams when the vault renders Mermaid. The status bridge scenario loads the bundled plugin under a temporary ID against an isolated database, edits real frontmatter, and verifies rollback notifications and successful CLI writes. The test waits for actual native rendering, including virtualized columns. It loads a temporary Taskix Sync instance through Obsidian's plugin loader and unloads it during cleanup. Native Kanban checks cover all four Job status groups, more than ten Jobs per group, bounded height and internal scrolling. Community plugins must be allowed in this test vault to load the isolated sync instance. It does not change persistent community-plugin settings. A force-killed test process can leave its temporary directory/tab behind; do not run it concurrently with manual edits in that directory.

The [integration coverage map](integration-coverage.md) links each behavior to its executable tests. These tests do not establish complete branch coverage or live-system acceptance. Real IM credentials/permissions, host installer and loader compatibility, model-directed tool selection, desktop themes/plugins, and multi-machine/network-filesystem behavior require separate checks. The supported concurrency target remains multiple local processes on one computer.
