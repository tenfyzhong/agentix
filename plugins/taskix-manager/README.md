# Taskix Manager implementation

Run `taskix serve` with the same configuration as the plugin. The service owns task operations and optional Decision requests. Use `taskix status --json` to check connectivity and `taskix doctor --json` for storage and document diagnostics.

## Bundled entrypoints

| Host | Plugin configuration | Lifecycle entrypoint |
| --- | --- | --- |
| Codex | `.codex-plugin/plugin.json` | Explicit `hooks/codex.json` and the bundled `taskix` MCP tool |
| Claude Code | `.claude-plugin/plugin.json` | Default `hooks/hooks.json` plus manifest `hooks/claude.json` |
| Pi | `package.json` → `pi.extensions` | `extensions/pi.ts` |
| OMP | `package.json` → `omp.extensions` | `extensions/omp.ts` |
| Antigravity agy 1.5.5 | `.antigravity-plugin/plugin.json` (packaged as `plugin.json`) | `hooks.json` and `antigravity/server.mjs` |
| OpenCode 2.0.32+ | Taskix package default export | `opencode/server.mjs` |

Codex loads the lifecycle and Interrupt events from its explicit `hooks/codex.json` configuration. The commands select Codex MCP decision instructions explicitly. Claude discovers `hooks/hooks.json` by default and adds PostToolUseFailure from its manifest-selected `hooks/claude.json`. Both hosts call the same Node runtime. Pi and OMP each select exactly one extension, so neither loads the other host's entrypoint. Pi declares the shared `skills/` directory in its manifest. OMP installs the marketplace plugin and discovers its shared `skills/` directory. The npm `files` list includes host manifests, hooks, extensions, OpenCode entrypoints, runtime, skills, Taskix Sync and its board styles, and this technical reference.

## Codex Taskix tool

The Codex plugin starts a local MCP adapter with Node. Agent requests carry the
session ID from the hook and the absolute project or worktree path. The adapter
discovers the endpoint for the selected Taskix configuration and connects directly
over its private Unix socket or authenticated Windows loopback endpoint. Set
`TASKIX_CONFIG` in the Codex environment for a custom Taskix service. The tool
does not need a socket address in the plugin manifest or a `taskix` executable
on its PATH. Requests report a missing service and discover the endpoint again
on the next call.

When a saved Codex `/btw` side conversation has a parent Job in the same
tracked Project, Taskix creates a child Job on the first captured question.
Later turns reuse that child Job. Its Obsidian note links to the parent and
records the side conversation's questions and answers. If no parent Job can
be resolved, the turn is staged in the side session as a discussion draft.

## Decision configuration

Typesafe (Jev), OpenAI Decisions, Google Gemini and third-party services share the same decision pipeline. `TASKIX_DECISION_PROVIDER` identifies the service; `TASKIX_DECISION_PROTOCOL` selects `typesafe`, `openai_decisions` or `gemini`. See [configuration and compatibility](https://github.com/tenfyzhong/agentix/blob/main/docs/decision-providers.md) and the [Wiki](https://github.com/tenfyzhong/agentix/wiki/Taskix-Manager#optional-decision-routing). Metrics v3 preserves historical Typesafe data; upgrade the CLI, service and plugin together.

## Runtime boundaries

| Module | Responsibility |
| --- | --- |
| `decision-provider.mjs` | Provider identity, protocol selection, configuration and wire adapters |
| `jev.mjs` | Shared confidence checks and semantic routing advice; legacy module name |
| `routing-context.mjs` | Pure, bounded rendering of fallback hints; no I/O or task writes |
| `environment.runtime.mjs` | Shared Codex/Claude/Pi/OMP/OpenCode orchestration, deadlines, receipts and heartbeats |
| `taskix-cli.mjs` | Local service requests with host identity and revision guards |
| `obsidian/taskix-sync/service-client.cjs` | Shared IPC transport for agent hosts and Taskix Sync |
| `discussion.mjs` | Discussion selection and its standalone command-line entrypoint |

The runtime re-exports `buildArgs` and `runTaskix` for existing callers. The standalone
discussion helper loads the CLI adapter directly, avoiding a runtime/discussion
import cycle. Its entrypoint recognizes canonical and symlinked installation paths.

Fallback instructions refer to the workflow skill instead of repeating its full
policy. Identity hints have priority over body excerpts. The renderer considers at
most 32 Job and 32 Issue candidates, serializes each fragment once, and accounts for
JSON escaping and separators before appending it. Counts and `candidates_complete`
make omitted evidence explicit. A discussion-only prompt needs no lifecycle write;
Decision confidence thresholds and task ownership rules are unchanged.

## Validation

The Obsidian status bridge sends revision-guarded human completion commands as
`user:obsidian`. Completing a Job finishes its unfinished Tasks and revokes their
leases in the same transaction, while preserving terminal outcomes. Individual
unfinished Tasks can also be completed without an agent Plan or lease. Agent
entrypoints retain their normal ownership and execution guards.

The remote-package installation test uses an empty npm cache and offline
installation with development dependencies omitted. It verifies Pi checkout
installs and OMP package-consumer installs, including the canonical plugin skill
directory and its contained reference links. The cold-install tests additionally
copy the plugin directory and unpack its npm tarball into isolated directories
without `node_modules`, then execute the hook, check its error handler and
environment activation, load both command helpers, and register Pi/OMP adapters.

## Optional lifecycle assessment

With `TASKIX_DECISION_ENABLED` configuration (legacy Typesafe variables remain supported), prompt routing also classifies review policy and explicit user acceptance, rejection, Job cancellation and Task-operation intent. A proposal accepted for implementation remains work; delivery acceptance is distinct. Existing required review is preserved locally; code supplements upgrade a none policy. Disabling decision evaluation retains the original main-Agent workflow.

`lifecycle.mjs` supplies the shared read-only checkpoint used by the Taskix tool and the Claude shell helper. Recovery can select a Task from the existing Job candidates, assess whether waiting reasons have been resolved, or classify explicit retry, reopen, cancellation and handoff. Outcome assessment distinguishes continuing work, waiting for the user, external blockage, final failure and readiness for independent acceptance verification. Reassessment of review policy uses the same pipeline when scope changes. Before the final Task finishes an ACTIVE Job, the `completion` checkpoint asks the decision service to select `pending_review` or `completed` from the entire delivered scope. Execute its guarded atomic completion command after verification, using the final Task ID and current lease. Policy and status are committed together. Upgrade the CLI and plugin together. This can replace an earlier required default for a wholly non-code Job; it cannot serve as approval of already pending work. Disabled or uncertain results retain the saved policy.

All assessments reuse the existing filtered Job/Task facts and visible conversation excerpts, 30,000-byte request ceiling, eight-second deadline, score gates and current-Job revision check. No raw tool results, source files, lease credentials or reasoning are collected. Explicit terminal Task recovery reads only that named Task and projects the same title/status/reason fields within existing bounds; normal prompt candidate discovery is unchanged. Shared instructions are sent once rather than repeated for every Job. Each assessment makes one provider request; disabled configuration makes no CLI or HTTP calls.

Results contain guarded command arguments, never execute them, and defer to the main Agent on uncertainty, failure, oversize or stale evidence. Actual CLI lease, dependency, Plan and transition guards remain authoritative. `ready` is not `done` and never authorizes self-approval. Prompt metrics include the work-scope question when it can change the selected policy; lifecycle checkpoints have separate request-kind statistics. See [command examples](skills/taskix-manager/references/commands.md#optional-lifecycle-classification).

## OpenCode server boundary

OpenCode 2.0.32+ loads the Taskix Manager package's default export separately
from the Bridge package's `./tui` export. Both use native `{ id, setup(context) }`
plugins. Taskix registers prompt/context hooks, a plain JSON Schema tool and an
abortable native event subscription. The tool is registered outside Code Mode
so each invocation keeps its own native call ID for idempotency.

Prompt preparation only stages context. A queued prompt becomes active on native
inbox delivery; admitting a later prompt does not replace the running turn's
Taskix context. Discussion provenance uses the delivered native inbox/user ID.
Minimal active ownership/context state is saved in native plugin storage for
restart and compacted-history recovery. Cleanup aborts event consumption and
stops lease timers. Native execution terminal events settle promoted turns;
individual model/tool steps and assistant step errors do not. Cleanup preserves
active source/context for native continuation rather than recording a completed
reply. Failed activation can retry with the same native source ID.

Dispatch allows sixteen outstanding event jobs globally and four per session,
with native-stream backpressure and per-session ordering. Active work, leases and
dispatcher work pin wrappers against the inactive-session LRU limit.

Install directly without cloning Agentix:

```sh
opencode plugin add 'github:tenfyzhong/agentix#main::path:plugins/taskix-manager'
opencode plugin add 'github:tenfyzhong/agentix#main::path:plugins/agentix-bridge'
```

OpenCode manages both package caches and the server/TUI configuration.
Use `opencode plugin update` for updates. Developers can still use
`make plugin HOSTS=opencode` to install the current published branch and migrate
legacy local registrations. Earlier 2.0 patches and OpenCode 1.x are unsupported;
2.0.32 is the validated baseline.
See the [OpenCode guide](https://github.com/tenfyzhong/agentix/wiki/OpenCode).

## OMP installation

Install directly without an Agentix checkout:

```sh
omp plugin marketplace add tenfyzhong/agentix
omp plugin install taskix-manager@agentix
omp plugin install agentix-bridge@agentix
```

OMP downloads and manages the marketplace and plugin caches. Restart OMP to load
the extensions. Use `omp plugin marketplace update agentix` and reinstall with
`--force` to refresh an existing installation.

## Antigravity native host

Install independently loadable native packages directly:

```sh
agy plugin install https://github.com/tenfyzhong/agentix/tree/main/plugins/taskix-manager
agy plugin install https://github.com/tenfyzhong/agentix/tree/main/plugins/agentix-bridge
```

The skill entrypoint requires the complete `references/workflow.md` for all hosts,
so direct Antigravity installs do not truncate its lifecycle instructions.
The Taskix MCP tool binds session/executor/lease options itself. Hooks map native
invocations to stable user steps, distinguish invocation completion from idle
Stop, and preserve shared memory, discussion, routing and lifecycle behavior.
MCP EOF supplies SessionEnd; native user cancellation releases the lease.
See the [Antigravity guide](https://github.com/tenfyzhong/agentix/wiki/Antigravity) for setup and boundaries.

## Version and update status

All Agentix components share the repository release version. From the installed
plugin directory, run `node version.mjs --check` to read its version, Git source,
branch/commit and latest release. Use `--json` for structured output or omit
`--check` for offline inspection. Missing Git metadata and network failures are
reported explicitly. See [plugin installation](https://github.com/tenfyzhong/agentix/wiki/Plugin-Installation#unified-release-versions).

## Exclude test directories

Set `[tracking].exclude_paths` in `~/.config/taskix/config.toml` to absolute or `~/` directory paths. Each rule excludes the directory and all descendants, including non-Git directories and nested repositories. For example, `exclude_paths = ["/private"]` excludes `/private/tmp/demo`, but not `/private-other`.

Run `taskix project check --path /private/tmp/demo --json` to inspect the matching rule without opening storage or generating documents. A main repository rule covers all its worktrees; a worktree-only rule leaves other worktrees enabled. Symlinks resolve to their physical paths. Glob and negation syntax are not supported.

Upgrade Taskix, Agentix, and host plugins together, then restart hosts and Agentix. Excluded directories skip automatic routing, conversation capture and memory context. Explicit CLI management remains available; existing records and task lifecycle maintenance are preserved. Archive historical projects separately after closing their Issues and Jobs. Removing a rule resumes future capture without backfilling excluded turns.

## Local environment defaults

Taskix Manager reads the configured language, Antigravity, Decision and Memory settings from `taskix serve` over local IPC. Restart the service after changing startup settings. Deployments using local environment defaults can still load `taskix.env` with inherited environment overrides. See [local environment files](https://github.com/tenfyzhong/agentix/wiki/Environment-Export) for syntax and migration.

The loader uses Node built-in `util.parseEnv` (Node 20.12.0 / 21.7.0 or newer;
current LTS recommended). Bun hosts must support `node:util.parseEnv`.

## Optional pass credentials

Decisions and Memory providers accept `api_key`, `api_key_env`, or `api_key_pass`.
Choose one credential per TOML table. The Decision service caches a successful
pass lookup until reload or restart. Configure
GPG/pinentry for the service user first; otherwise use a direct API key.
The service decrypts on demand, when a Decision request needs a credential.
See [pass setup and precedence](https://github.com/tenfyzhong/agentix/wiki/Pass-Secrets).
