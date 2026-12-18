# Local control and native host protocol

Agentix exposes two protocols on the same listener. Local clients make one request per connection. Native host extensions register once and keep a bidirectional connection open. Both use UTF-8 JSON objects delimited by a newline; neither is JSON-RPC 2.0.

The default listener is `unix://~/.local/share/agentix/control.sock`. `[server].endpoint` changes it; Pi/OMP extensions and the Claude/OpenCode plugins use `AGENTIX_CONTROL_ENDPOINT` for the corresponding override. Agentix owns the listener. Pi/OMP extensions connect from the original interactive process; Claude connects through its plugin MCP child. Neither starts a replacement agent process.

## Access and framing

The Unix socket has mode `0600`. Access is granted by local filesystem permissions, with no separate bridge token or credential file. Native registration additionally requires a configured backend and an absolute session file path under its configured session root. This is a same-user integration boundary, not isolation from other programs running as that user.

Native bridging supports Unix endpoints on macOS/Linux and numeric loopback TCP endpoints on all platforms. Set `AGENTIX_CONTROL_ENDPOINT=tcp://127.0.0.1:32198` for each host when using the Windows service default. TCP shares the ordinary local control trust boundary and does not add a separate bridge token. Do not expose a control endpoint through an untrusted proxy.

Each frame ends with `\n`. Limits apply per frame, including when several frames arrive in one socket chunk. The Node decoder accumulates fragments and assembles each completed frame once. Native frames are limited to 8 MiB, including the newline. Ordinary control requests have a 16 MiB limit. The first native/control handshake on a bridge-enabled listener has a three-second deadline. Extensions also wait at most three seconds for registration acknowledgement. Agentix's native RPC deadline is ten seconds, including waiting for and writing to the stream. An oversized response with a request ID becomes a bounded `frame_too_large` error; oversized events or registration frames close the connection. Backpressure can also cause disconnects. A failed or cancelled partial write invalidates the stream, preventing later requests from appending to a truncated frame.

## Local client interface

Send one request and read one response. There is no request ID on this interface:

```json
{"method":"sessions","params":{"cursor":null,"limit":20}}
```

```json
{"method":"session","params":{"operation":"send","session":"pi:native-id","text":"Continue the task","expected_turn":null}}
```

```json
{"ok":true,"result":{"turn_id":"turn-id"}}
```

Failures use `{"ok":false,"error":"description"}`. These errors are descriptive strings; native bridge error codes described below are a separate contract.

| Method | Parameters | Result |
| --- | --- | --- |
| `sessions` | `cursor`, `limit` | Normalized `SessionPage` with `sessions`, `next_cursor` |
| `session` | A `SessionOperation` from the table below | Operation-specific normalized result |
| `call` | `method`, `params` | Raw response from the existing Codex app-server connection |
| `claim` | `ttlMinutes` | Temporary owner claim information; intended for a local terminal |

| Session operation | Fields besides `operation` | Result |
| --- | --- | --- |
| `send` | `session`, `text`, nullable `expected_turn` | `{ "turn_id": "…" }`; a supplied turn selects steering |
| `stop` | `session`, `turn` | `{}` |
| `history` | `session`, nullable `cursor`, `limit` | Normalized `HistoryPage` |
| `command` | `session`, `command` | Normalized `SessionCommandResult` |

For example, a command value is `{"command":"model","params":null}` to list models, or `{"command":"rename","params":"New title"}`. The complete domain types are in [session.rs](../crates/agentix-domain/src/session.rs) and [agent.rs](../crates/agentix-domain/src/agent.rs). `SessionOperations` applies the same access and capability checks for local clients and IM. Native stop is session-scoped: Pi/OMP abort the current turn rather than matching a supplied turn identifier inside the extension.

CLI equivalents:

```sh
agentix client sessions
agentix client send pi:native-id 'Continue the task'
agentix client stop omp:native-id turn-id
agentix client history pi:native-id --limit 20
agentix client command omp:native-id '{"command":"model","params":null}'
```

The registry uses `SessionRef { agent, native_id }`. Public service IDs encode it as `pi:<native-id>`, `omp:<native-id>`, `claude:<native-id>`, `opencode:<native-id>`, or `codex:<native-id>`. Native IDs remain opaque, including any embedded colons. Unqualified IDs are accepted only when ownership is unambiguous. Extension frames and taskix provenance always use the native ID.

## Native registration, version 2

The extension sends this first frame:

```json
{"id":"register","method":"register","params":{"version":2,"agent":"pi","instance":"instance-uuid","pid":1234,"session_id":"native-id","cwd":"/work/project","session_file":"/home/user/.pi/agent/sessions/project/session.jsonl","snapshot":{"instance":"instance-uuid","seq":0,"session":{"id":"native-id","name":null,"preview":null,"cwd":"/work/project","updatedAt":1788880000,"status":"idle"},"capabilities":["prompt","steer","history","stop","queue","queue_control","status"]}}}
```

`snapshot` is a `SessionInfo`: metadata and capabilities only. It does not require history or a queue payload. A full legacy snapshot's additional fields are tolerated. `updatedAt` is Unix time in seconds and represents activity, not the time of a listing query. Its type, required nullable fields, and permitted statuses are defined in the schema.

Agentix replies `{"id":"register","ok":true}` on success. Invalid version, root, identity, backend, or duplicate live ownership can close the connection without a success acknowledgement. Do not send requests before acknowledgement. The `instance` and `snapshot.instance` must match, as must `session_id` and `snapshot.session.id`. Subsequent metadata cannot change either identity.

One live connection owns each `(backend, native session ID)`. Pending registrations reserve that identity without holding the shared registry lock across socket writes; cancellation releases the reservation. A new native session or fork uses a fresh instance UUID. Reconnecting the same extension preserves its instance and event sequence. Hub registration emits the service's resume lifecycle event; extensions must not emit a second resume event. Disconnect removes that owner and emits offline once. Detaching an IM conversation leaves the native connection and terminal alive. Service shutdown closes connections; the default extension retries every second while active. No reconnect automatically resubmits a prompt.

For diagnostics, a short-lived connection can send:

```json
{"id":"inspect","method":"inspect","params":{"version":2,"agent":"pi","session_root":"/home/user/.pi/agent/sessions"}}
```

The response is `{"id":"inspect","ok":true,"result":{"count":1}}`. The root must match the configured root to produce a nonzero count. Diagnostics query the existing listener and never bind another socket.

## Requests and responses on a registered connection

Agentix sends `{"id":"unique-rpc-id","method":"info","params":{}}`. The extension answers `{"id":"unique-rpc-id","ok":true,"result":{…}}`, or `{"id":"unique-rpc-id","ok":false,"error":"description","code":"busy"}`. Correlate responses by ID; responses and events may interleave. An RPC ID identifies a transport exchange. A delivery `request_id` identifies a logical prompt across retries.

| Method | Parameters | Result and behavior |
| --- | --- | --- |
| `info` | `{}` | `SessionInfo`; listing uses this without scanning history or copying the queue |
| `snapshot` | `{}` | `Snapshot`: metadata, latest history page, queue view |
| `history` | Optional `cursor`, `limit` | `History`: `turns`, `older_cursor`, `newer_cursor` |
| `prompt` | `text`, `request_id` | `PromptResult`; starts a turn only when idle |
| `steer` | `text`, `request_id` | `PromptResult`; steers an existing active turn |
| `stop` | `{}` | `{}`; pauses the remote queue and aborts the host's current turn |
| `queue` | `text`, `request_id` | `QueueItem`; records FIFO work and schedules delivery when idle |
| `queue_state` | `{}` | `QueueState`: `items`, `paused`, `uncertain` |
| `queue_resume` | `{}` | `{ "message": "Queue resumed" }`; rejects uncertain delivery |
| `queue_clear` | `{}` | A message; removes pending/uncertain work, retaining an active delivery if busy |
| `command` | `name`, optional/nullable `value` | `CommandResult`: `body`, `choices` |
| `interaction` | `rpc_id`, `response` | `{}`; resolves a pending native request, when supported |

Pi/OMP commands include `status`, `model`, `reasoning`, `rename`, `compact`, `skills`, and `diff`, when their public APIs support them. Choices contain `label` and `value`; send the selected value through the same command. Advertise actual capabilities, using names from `SessionCapability`. Current remote queue capability names are `queue` and `queue_control`. Unknown names do not grant capabilities. Pi/OMP third-party dialogs retain their terminal handling path. OpenCode exposes structured permission and question requests through the interaction extension described below.

IM `/exit` requests termination through the attached backend's exit capability. Codex submits native `/exit` to its verified original CLI in the configured rmux or tmux, requiring an empty terminal composer. Unsupported backends reject `/exit`. In flat Feishu or Slack chats, `/detach` disconnects the IM binding. The binding remains until a confirmed session-exit event.

OMP registration, `info`, `snapshot`, and `status` prefer the host's session name. When it is blank, the bridge checks the active branch's latest `title_change` entry and the session header. Until OMP provides a title, the bridge uses the first line of the first user input, limited to 80 Unicode code points. This display fallback never renames the native session.

Pi/OMP history pages contain at most 20 turns. Cursors are branch-relative offsets encoded as strings; they are not stable database snapshots across branch changes. Text longer than 100,000 characters is visibly shortened and item lists retain the latest 20 entries per turn. A stable native leaf ID permits reuse of the branch index; leaf changes, host activity, or turn association invalidate it. Hosts without a leaf API rebuild the index. Listing queries up to 16 connections concurrently and sorts summaries before applying its own pagination.

For Pi/OMP, `info`, `snapshot`, `history`, `queue_state`, and `stop` bypass unrelated pending extension commands. Other extension mutations are serialized. This is an extension scheduling guarantee, not a bound on IM, service-handler, provider, or network latency.

## Events and recovery

An event has no RPC ID:

```json
{"instance":"instance-uuid","seq":1,"event":{"TurnStarted":{"session_id":"native-id","turn_id":"turn-id"}}}
```

| Event | Payload fields |
| --- | --- |
| `TurnStarted` | `session_id`, `turn_id` |
| `AgentMessageDelta` | `session_id`, `turn_id`, `item_id`, `delta` |
| `ItemStarted` | `session_id`, `turn_id`, `item_id`, `kind`, `label` |
| `ItemCompleted` | `session_id`, `turn_id`, `item` |
| `TurnCompleted` | `session_id`, `turn_id`, `status`, nullable `error` |
| `QueueChanged` | `session_id` |
| `SessionExited` | `session_id` |
| `InteractionRequested` | `rpc_id`, `method`, `session_id`, `turn_id`, nullable `item_id`, `kind`, `title`, `detail`, `available_decisions`, `payload`, nullable `auto_resolution_ms` |
| `InteractionResolved` | `session_id`, `request_id` |

`seq` increases by one per emitted event, beginning after the registration snapshot's sequence. Duplicate/older sequences and foreign instances are ignored. A gap, malformed payload, or foreign session invalidates the connection. Reconnect establishes a fresh metadata baseline; history reconciles missed output. The service also reconciles active bindings if its internal event broadcast lags, invalidating stale interactive actions first.

The host emits `SessionExited` when the native session ends. Routine bridge reconnects restore session availability. A registration for the same session after a confirmed exit can also signal a session resume.

Only signal completion after the host settles. Pi uses `agent_settled`; OMP intermediate `agent_end` events with `willContinue=true` or `isTerminal=false` do not finish a turn. Tool and text events may precede the response to a prompt request.

Delivery state belongs to the extension's original native session. The Pi/OMP implementation appends `agentix.bridge` custom entries containing incremental queue mutations, pause/in-flight state, receipts, and turn association. It can replay older full checkpoints followed by incremental records. Append must succeed before acknowledging a delivery or emitting its start. A failed append leaves queue ownership and receipts unchanged; native storage controls the physical durability guarantee.

A repeated delivery ID with the same operation and text returns its original result or failure without submitting again. Reusing it for different content fails. Receipts are retained for the session lifetime, including after clearing pending work. Reload with an in-flight delivery marks it uncertain and pauses the queue: inspect history, clear explicitly, and submit a new request if needed. This avoids automatic duplicate execution but is not an exactly-once provider guarantee. A fork does not replay another session's queue. Native terminal queues remain separate.

Stable failure codes are `invalid_request`, `unsupported_method`, `unsupported_command`, `busy`, `delivery_uncertain`, `host_error`, `frame_too_large`, and `session_changed`. Do not classify failures by their prose. A timeout or lost response does not prove that a prompt was not accepted. Agentix does not automatically retry it; a lower-level client retaining the delivery ID can query/retry according to the deduplication contract.

## Adding another host

Use the [schema](../plugins/agentix-bridge/protocol/schema.json) as the wire source of truth. [wire.ts](../plugins/agentix-bridge/protocol/wire.ts) and [wire.rs](../crates/agentix-bridge/src/wire.rs) are generated by `node plugins/agentix-bridge/protocol/generate.mjs`; `--check` verifies freshness. The checked-in snapshot fixture and Node/Rust contract tests validate serialization and explicit domain conversion.

A new host needs an adapter tied to the original session for native identity, activity, events, history, prompt delivery, and supported controls. Reuse the transport/session/queue modules when their native semantics fit. Register its backend identity and configuration in the service; the current accepted backend kinds are not dynamically extensible by merely sending an arbitrary name. Keep protocol DTOs at the adapter boundary and convert to domain types explicitly. Add contract, reconnect, isolation, uncertain-delivery, and original-process integration tests before enabling the host. See [architecture](architecture.md), [integration coverage](integration-coverage.md), and [benchmarks](performance.md).

## Claude Code

The `claude` backend uses the same version 2 transport through its MCP plugin, with rmux prompt delivery by default and an explicit Channel alternative. See [protocol and lifecycle](#protocol-and-lifecycle) for registration, hook identity, explicit delivery acknowledgement, history, and supported capabilities. MCP is used only between Claude and the plugin, not on the Agentix socket. Claude advertises `prompt`, `history`, `status`, and `queue_control`; other methods in the table are not implied capabilities. Its history pages also contain at most 20 turns. Hooks and reads remain responsive during the seven-second prompt acknowledgement wait. Claude has no remote FIFO: queue methods inspect or clear uncertain receipts, and another prompt while busy is rejected.

### Multiplexer configuration on registration

Successful registration returns `result.multiplexer.kind` (`rmux`, `tmux`, or `null`) from the startup detection result. `null` means terminal management is disabled. Clients refresh this value on every registration, including reconnects. Claude delivery mode `multiplexer` requires an enabled backend before accepting prompts; a `null` value clears terminal delivery without rejecting registration; `auto` verifies its inherited terminal context independently.

### Protocol and lifecycle

The registration acknowledgement includes `result.multiplexer.kind` from the running service startup detection (`null` when disabled). The plugin does not reread a separate TOML file. The plugin reuses bridge protocol version 2, newline-delimited JSON registration, requests, responses, snapshots, and events on the existing control socket. MCP JSON-RPC is confined to the Claude-to-plugin stdio connection. No additional socket listener is created.

Exec-form hooks and the MCP server run as children of the same Claude process. They exchange hook events through a private mailbox keyed by parent PID and process start time, so two terminals in the same working directory remain separate. Filesystem notifications wake the consumer; a one-second fallback scan covers unavailable or missed notifications. An event is removed only after handling succeeds, so a failed state write leaves it and subsequent events available for retry. SessionStart supplies the real session ID, transcript path, and working directory before or after MCP startup. A session switch replaces the bridge incarnation. Agentix reconnection preserves it. Reconnecting Agentix while the plugin remains running reconciles the turns observed by that plugin. The private store is not a continuous mirror of edits made to the transcript while the plugin and its hooks are absent; inspect native history locally if activity was not observed.

The default state directory is `~/.local/share/agentix/claude`; `AGENTIX_CLAUDE_DATA_DIR` overrides it. `AGENTIX_CONTROL_ENDPOINT` overrides the Agentix control endpoint, as for Pi/OMP: use `unix:///custom/control.sock` or `tcp://127.0.0.1:4150`, matching `[server].endpoint`. State files contain conversation text and delivery receipts and are created with owner-only permissions. Claude transcript files are read, never modified. On first registration the plugin imports up to 16 MiB of the transcript tail, excluding an incomplete final JSONL record. Subsequent observed turns and receipts are saved independently for recovery. Existing `sessions/<hash>.json` checkpoints remain readable; changes are appended to the adjacent `.jsonl` journal instead of rewriting all history and receipts on every hook. Startup replays the journal and truncates an incomplete final append; malformed complete records fail explicitly. These files retain conversation text and deduplication receipts for the session lifetime. Back up both files together. Local filesystem writes are synchronous but do not issue a per-record `fsync`; this is process-restart recovery, not a power-loss durability guarantee.

The supported capabilities are `prompt`, `history`, `status`, and `queue_control`. Stop, steering, remote model changes, approval relay, and queued prompt submission are not advertised. Queue controls only reconcile uncertain deliveries; they do not manage Claude’s native event queue. Replies are delivered through completion hooks (or the reply tool in Channel mode), rather than token-by-token streaming. The terminal remains the place to interrupt Claude or handle permissions.

The delivery interface is `send({ request_id, text, signal })`; `TerminalDelivery` is the default implementation and `ChannelDelivery` is an explicit alternative. Transport writes do not acknowledge delivery. The bridge waits up to seven seconds for the matching prompt hook (terminal delivery) or explicit tool acknowledgement (Channel) before returning `delivery_uncertain`. It retains the receipt and does not resend automatically, including after a restart. Late acknowledgements reconcile the original request. An unresolved delivery prevents another remote prompt; inspect the session and `/status`, then use `/queue clear` to explicitly abandon the uncertain receipt before submitting a new request. This does not cancel input already submitted to Claude. A reply tool call updates the answer but does not complete the turn, because Claude may continue using tools afterward.

### Development and verification

```sh
npm ci --ignore-scripts
node plugins/agentix-bridge/claude/build.mjs --check
node --test plugins/agentix-bridge/tests/claude*.test.mjs
AGENTIX_TEST_NATIVE_HOSTS=1 node --test plugins/agentix-bridge/tests/claude-native.test.mjs
cargo test -p agentix-bridge
```

The native smoke test installs the plugin into an isolated Claude configuration and verifies registration from the original host PID. It uses an unreachable local model endpoint and does not call an external model service. Protocol tests exercise acknowledgements, replies, completion, and the real Rust bridge adapter without model inference. To update the bundled MCP SDK after changing its locked development dependency, run `node plugins/agentix-bridge/claude/build.mjs` and commit the generated bundle.

References: [Channels](https://code.claude.com/docs/en/channels), [Channel protocol](https://code.claude.com/docs/en/channels-reference), and [hooks](https://code.claude.com/docs/en/hooks).

## Native new-session lifecycle

Version 2 registration accepts optional string fields `client_id` and `previous_session_id`. Older registrations without these fields remain valid. A client identity must survive session replacement and reconnect, and must not be inferred from cwd or PID alone. Pi/OMP retain a process-scoped token; Claude uses the parent process identity including its start time. `instance` still changes for every session incarnation.

A native new-session request returns acceptance promptly. `SessionSwitchStarted { session_id, client_id }` marks the gap; `SessionSwitchFailed { session_id, client_id, reason }` pauses it. Registration of the replacement carries the old session ID and the same client ID. The hub translates it into `SessionReplaced { session_id, replacement_session_id, client_id }`, followed by the normal resume event. Both session IDs are namespaced by the registry. Codex's proxy tracks successful thread start/unsubscribe responses in either order, retaining ordered lifecycle evidence through coalesced watch notifications.

The engine records the source binding epoch before requesting the switch. It commits the new binding and FIFO state atomically, ignores stale/foreign replacements, and preserves queued messages on timeout, cancellation, or uncertain delivery. It reserves the source and destination sessions for the short binding operation; waiting does not reserve an entire backend.

### Terminal draft preflight

Claude bridges accept `terminal_input` with `clear: null` for inspection or `clear: "confirmed draft"` for conditional clearing. The response is `{ "draft": null }` for an empty input, or `{ "draft": "current text" }` when confirmation is needed. Changed content is returned without clearing. Unsupported or unrecognized terminal layouts fail before prompt delivery. Channel delivery returns no terminal draft. IM action tokens additionally fence the owner, conversation, binding epoch, backend generation and original client identity.

## OpenCode

The `opencode` backend targets OpenCode 2.0.32 or newer, with 2.0.32 as the
validated baseline. Earlier 2.0 patches and 1.x are rejected; later native API
changes require compatibility testing. The pinned upstream
[2.x migration guide](https://github.com/anomalyco/opencode/blob/v2.0.32/services/www/src/docs/content/build/plugins/migrate-v1.mdx)
describes the incompatible native plugin API. Its TUI plugin registers
the original PID, a process-scoped client identity, and the current native session
ID. The separate Taskix server plugin provides routing and tools. The Bridge
needs no server companion. Both use native `{ id, setup(context) }` exports and
returned cleanup functions. These plugins do not start a
replacement TUI or read a developer's OpenCode database directly. IM-created
terminals launch `--standalone` with the bridge endpoint and state root so their
native server inherits the environment; existing TUI sessions can also register.

The TUI SDK supplies native step/text/tool, execution, permission and form events.
Delivered native inbox/user IDs serve as turn IDs in history and Taskix provenance.
The canonical tagged-message contract generates self-contained package copies,
retaining bounded ID-only associations. Compaction entries are separate types;
synthetic part stamps and prompt fingerprints are unnecessary. Identical real
prompts remain distinct. Admission alone does not activate queued Taskix context:
native inbox delivery does. One busy execution may promote several user prompts;
its terminal/idle boundary settles them together. Individual model/tool steps
do not complete a turn. Native process exit can preserve an unfinished tail for
resume. A failed assistant step remains active until a native execution terminal
or idle marker; it is not itself a failed-turn boundary. History follows opaque
native pagination cursors. A session
change creates a fresh bridge incarnation; an ordinary resume carries no predecessor
link. `/new` aborts active work, creates and navigates to a native session, and
registers that replacement with the previous session ID for the IM handoff.

Capabilities include prompt, streaming history, stop, queue controls, new session,
status, rename, model, compact, diff and skills. Steering, fork and reasoning
controls are not advertised. IM model changes call native `session.switchModel`;
the original TUI can still send its locally selected model on its next prompt.

`InteractionRequested` and `InteractionResolved` extend the existing v2 event
union without changing registration. Connections that do not emit them retain
their current behavior. Pending native request IDs belong to the registered
connection; stale or ambiguous replies fail. OpenCode permission decisions remain
`once`, `always`, and `reject`, preserving native rule scope. Reject denies the
requested tool and supplies explicit rejection feedback; the assistant may then
respond. `/stop` interrupts the whole execution. Question payloads
preserve multiple questions, each question's `multiple` and `custom` flags, and
options. IM collects all answers before replying; native resolution retires its
controls. A rejected question calls native `session.form.cancel` with explicit
feedback, allowing the assistant to respond; `/stop` interrupts the execution. String and
multiselect fields map to IM questions, preserving option values and custom-input
rules. Conditional forms, unsupported typed fields or validation constraints
require the native terminal; IM offers rejection without discarding semantics.

The sidecar JSONL journal lives under `AGENTIX_OPENCODE_STATE_DIR`, defaulting to
`~/.local/share/agentix/opencode`, with owner-only permissions. Registration uses
that root rather than OpenCode's database path. Queue and delivery receipts are
separate for every native session. An interrupted in-flight receipt becomes
uncertain on reload; it is never resent automatically. Incomplete final journal
records are truncated, while complete corrupt records fail explicitly. Sidecar
writes do not provide a per-record power-loss durability guarantee.

OpenCode metadata/alias caches target 4,096 entries, with active identity pinning.
The separate part-text cache retains at most 8,192 entries / 8 MiB and evicts old
entries without pinning active text. History fetches
at most twenty 200-message pages in a five-second total deadline. A turn that
cannot be reconstructed within this limit reports `history_unavailable` rather
than silently returning a complete-looking partial turn. Remote queue
admission is 128 prompts / 8 MiB and 256 KiB per prompt. The sidecar checkpoints
after 4,096 delta records or 1 MiB of deltas; hot receipts retain 2,048 entries /
1 MiB except pinned active work. Older receipts move to hash-addressed disk
archives and are looked up lazily for exact retry deduplication. Archives grow
with distinct deliveries; the limits are not a lifetime session quota.

Taskix persists minimal active ownership/context in native plugin storage so
compaction and process restart do not attribute a reply to a later queued prompt.
Prompt staging is bounded and does not start a lease timer before delivery.

Bridge history, interaction replay and asynchronous route changes are fenced to
their originating session incarnation. Foreign-session events are filtered before
queueing; selected-session tool snapshots omit unused payloads. Selected-session
event count remains uncapped while a bounded SDK operation is waiting (normally
five seconds), so retained-cache bounds do not establish a total memory ceiling.

Taskix event dispatch uses at most sixteen outstanding jobs globally and four per
native session. It retains per-session ordering while allowing different sessions
to progress concurrently below those limits. At capacity, backpressure pauses
the shared native event stream. Wrappers with active work,
owned leases or dispatcher work are not evicted to meet the inactive-session LRU
limit. Failed activation can retry with the same native identity. Plugin cleanup
preserves active source/context for native continuation while releasing timers;
it does not synthesize a completed assistant reply.

## Antigravity

`antigravity` uses native agy 1.5.5 `SessionStart`, `PreInvocation`,
`PostInvocation` and `Stop` hooks plus an MCP sidecar in the original CLI process.
The sidecar advertises no model tools. `conversationId` is the native session ID;
`client_id` includes the parent process start time, not just its PID. Native
`USER_INPUT` steps have stable turn IDs `<conversationId>:step:<step_index>`;
multiple model invocations belong to the same user turn. Only a fully idle Stop
settles it. User cancellation is interrupted; invocation/token limits fail.

The bridge uses protocol v2 registration, event sequence, snapshot/history,
terminal_input, native command, interaction and prompt receipt contracts. The
original socket remains available long enough to acknowledge a pending prompt
across native `/new`. Unlike eager-ID hosts, `/new` is ready before agy allocates
the replacement identity: the first input must reach the original terminal
before the normal SessionSwitchStarted/SessionReplaced handoff can complete.
Uncertain prompts survive restart and require explicit recovery without replay.
There is no automatic prompt FIFO.

Terminal adapters revalidate foreground process, composer, choice menus and
approval/question cards before sending keys. A draft clear is conditional on an
exact matching single-line input. Unknown layouts fail closed. Native file and
command permissions remain host decisions. The Taskix sidecar is independently
packaged, preserves the common tool authorization rules, and releases its
session on MCP EOF. See [setup and boundaries](antigravity.md).
