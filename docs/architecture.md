# Agentix Architecture

## 1. Overview

See [Session lifecycle and message flows](session-lifecycle.md) for Codex, Pi, OMP, Claude, and OpenCode discovery, attachment, streaming, replacement, exit, and recovery diagrams.

Agentix separates domain contracts, runtime persistence, application orchestration, and external adapters. `agentix-domain` defines identity, binding rules, views, and ports; `agentix-storage` implements runtime persistence; `agentix-core` coordinates sessions and tasks. Agent and IM crates translate external protocols through domain contracts.

```mermaid
flowchart LR
    IM["Telegram, Feishu, or Slack"]
    CLI["agentix client"]
    BACKEND["Codex app-server and Pi / OMP / Claude / OpenCode live bridges"]
    RMUX["rmux, tmux, or Rex server"]

    subgraph SERVICE["agentix serve"]
        subgraph CHANNEL["Selected ChannelAdapter and its clones"]
            DECODE["Owner policy and event normalization"]
            LOCAL["Menus, claims, acknowledgements, reply lookups"]
            subgraph CENTER["Shared MessageCenter · agentix-domain"]
                IN["Inbound FIFO"]
                OUT["Outbound FIFO per conversation"]
            end
            HEAD["Conversation heads: API calls, shared pacing and retries"]
        end

        subgraph RUNTIME["Runtime and orchestration"]
            RT["Bounded dispatch · 256 admitted / 32 active"]
            TICK["Working-duration timer"]
            E["Engine facade"]
            SC["SessionService: durable bindings, discovery and history cursors"]
            TC["TurnCoordinator: buffers and message references"]
            IC["InteractionCoordinator: actions and approvals"]
            RC["MultiplexerController"]
            DB[("SqliteState: bindings, event claims, checkpoints")]
        end

        AA["Shared AgentAdapter and optional capability ports"]
        CT["Local control endpoint and handler"]
        CLAIM["Owner claim registry"]
    end

    IM -->|"IM events"| DECODE
    DECODE -->|"InboundEnvelope"| IN
    IN -->|"Bounded runtime channel"| RT
    TICK --> RT
    AA -->|"AgentEvent subscription"| RT
    RT --> E
    E --> SC
    E --> TC
    E --> IC
    E --> RC
    E <--> DB
    E -->|"Agent commands"| AA
    RC -->|"WorkspaceRuntimePort"| AA
    AA <-->|"Backend protocol"| BACKEND
    AA <-->|"MultiplexerDriver"| RMUX
    E -->|"ChannelAdapter calls: views, menus, action cleanup"| OUT
    LOCAL --> OUT
    OUT --> HEAD
    HEAD -->|"IM API requests"| IM
    CLI <--> CT
    CT -->|"SessionOperations, listing and raw Codex RPC"| AA
    CT -->|"Issue claim code"| CLAIM
    DECODE -.->|"Validate and consume claim"| CLAIM
```

The executable selects one or several backends and one IM channel from validated TOML configuration. The engine supports a collection of channel adapters, while `serve` currently assembles only the configured channel. The diagram shows logical components inside that process, not a separate task for every box. `MessageCenter` is defined in `agentix-domain` and owned by each selected channel adapter; clones share inbound admission and per-conversation outbound queues.

The local control handler runs separately from Engine dispatch and uses the shared registry for session listing and the existing Codex connection for raw requests. Its claim requests use the owner claim registry. SDK polling, connection setup, and WebSocket control frames are omitted from the application message paths shown above.

`Engine` is the orchestration facade rather than the owner of one large shared state bag. `SessionService` owns durable binding transitions, restoration, discovery, session metadata, and history cursors; `TurnCoordinator` owns active turns, render buffers, and message references; `InteractionCoordinator` owns pending interactions and scoped actions; and `MultiplexerController` isolates workspace-runtime access. `TaskBoardService` owns task input prompts, conversation recording, notification ingestion, durable outbox staging, and its consumer cursor identity. Its views use a narrow `TaskBoardUi` port for session context, scoped actions, and channel output; the service can record conversations without constructing an Engine. Issue edit and execution requests are bounded and scoped by owner, entity revision, conversation generation and attachment epoch. Pure view construction lives in `engine/presentation.rs` and has no adapter or storage dependency. The Engine entry point dispatches to focused session, workspace, turn, interaction, and startup workflow modules. These modules coordinate existing services and explicit post-commit effects; they do not introduce additional state containers. `SessionService` serializes local binding commits separately from remote subscription and IM notification I/O. Pending task, rename, and interaction replies are taken as owned values before awaiting remote operations, so their shared state locks cannot block other conversations. Engine runtime admission resolves local conversation/session resources before starting owned workers; remote operations run inside those workers.

## Layer boundaries and ownership

```mermaid
flowchart TB
    UI["Telegram / Feishu / Slack / local CLI"] --> APP["Engine + SessionOperations"]
    APP --> DOMAIN["SessionRef · capabilities · access · binding rules"]
    DOMAIN --> PORTS["AgentAdapter and optional capability ports"]
    PORTS --> REG["Registry: backend routing and identity qualification"]
    REG --> CODEX["Codex adapter: app-server proxy and client registry"]
    REG --> BRIDGE["BridgeAdapter → BridgeHub connection registry"]
    BRIDGE <-->|"Shared control.sock · bridge v2"| TRANSPORT["Extension transport"]
    TRANSPORT --> RUNTIME["Pi / OMP extension runtime"]
    RUNTIME --> STATE["Session projection + durable queue"]
    RUNTIME --> HOST["Pi / OMP host adapter"]
    HOST --> NATIVE["Original interactive process and native session log"]
    TRANSPORT --> OC["OpenCode TUI SDK + bounded projection"]
    OC --> OCLOG["Agentix sidecar: queue, checkpoints, receipt archive"]
    OC --> OCHOST["Original OpenCode TUI / native SDK"]
    OCHOST --> OCSERVER["Optional Taskix server plugin"]
    OCSERVER --> TURN["Canonical native-turn normalization"]
    OC --> TURN
    TRANSPORT --> CLAUDE["Claude MCP child + ClaudeSession"]
    CLAUDE --> STORE["Private checkpoint and incremental journal"]
    CLAUDE --> INPUT["TerminalDelivery or ChannelDelivery"]
    INPUT --> CC["Original Claude process"]
    CC --> HOOKS["Process-scoped hook mailbox"]
    HOOKS --> CLAUDE
```

| Layer | Owns | Boundary |
| --- | --- | --- |
| Entrypoints | Configuration, listener lifecycle, channel/backend assembly | `agentix` wires dependencies; it does not implement host-specific turn logic |
| Application | IM orchestration and shared send/stop/history/command policy | `SessionOperations` is used by CLI and Engine; raw Codex `call` remains an explicit diagnostic escape hatch |
| Domain | Qualified identity, access, capabilities, bindings, action/turn/session coordination | Host display names never determine permission; `SessionAccess` distinguishes writable, read-only reasons, and offline |
| Routing | Backend selection, native/public ID conversion, backend event forwarding | `SessionRef` contains an `AgentKind` and opaque `NativeSessionId`; string `SessionId` remains at compatibility and persistence boundaries |
| Agent adapters | Wire/domain conversion, host-specific capabilities and optional ports | Generated wire DTOs stay in `agentix-bridge`; explicit conversions produce core types |
| Native connection ownership | Registration, duplicate rejection, online connections, one resume/offline lifecycle source | `BridgeHub` is authoritative; adapters do not maintain a second connection cache |
| Extension | Original-process execution, native history projection and durable remote queue | Transport owns framing/reconnect; runtime coordinates; session owns turn association/history; queue owns receipts/replay; host adapter owns Pi/OMP API differences |
| OpenCode plugins | TUI SDK projection, native controls/interactions, sidecar delivery receipts; separate Taskix routing/tools | One canonical tagged-message normalizer generates self-contained copies for both packages; delivered inbox IDs retain real prompt identity |
| Claude plugin | Hook mailbox, observed turns, delivery receipts, terminal or Channel input | MCP tools and Channel capability are exposed only in Channel mode; hooks and delivery adapters own Claude-specific behavior |
| Infrastructure | SQLite state, channel transport, rmux SDK and native session storage | Pi/OMP queue records remain in native logs; Claude keeps a private checkpoint and incremental journal; OpenCode keeps Agentix sidecar checkpoints and a receipt archive separately from native storage; Agentix SQLite stores IM bindings and coordination state |

The registry does not poll every backend for lifecycle changes. Adapters publish them: the Codex adapter observes its client registry and transport lifecycle, deferred adapters retry unavailable backends, and BridgeHub owns native connection lifecycle. On event broadcast lag, Engine invalidates stale actions and reconciles history for active bindings.

Control requests use the shared bounded `DispatchQueue`: at most 256 admitted requests, including at most 32 active workers. Mutations preserve per-session order; history and stop have independent lanes so they remain available while a native prompt awaits acknowledgment. Backend-qualified identities and legacy aliases reserve the same session resource. A raw Codex call acquires exclusive access to the Codex backend, while ordinary requests share that backend resource and retain their individual session ordering. It does not fence other backends. The runtime owns its workers and cancels them on shutdown; the queue itself never spawns detached work. The Engine runtime uses the same admission primitive for inbound requests, agent events, recovery, and periodic work.

Session-switch recovery reserves its current backend exclusively because it can attach a persisted replacement not yet present in the routing snapshot. This orders replacement events before or after the handoff while other known backends remain independent. Without a current binding, recovery conservatively reserves all registered backends. The reservation lasts for the recovery operation, including any attachment or delivery I/O.

Native list queries fetch `SessionInfo` with at most 16 concurrent RPCs instead of copying history and queue snapshots. Pi/OMP index a stable native branch once and invalidates it on leaf/activity/association changes. Queue logs append mutations rather than repeatedly serializing all receipts. Pi/OMP `stop` and metadata/history/queue reads can bypass a pending extension command, while other mutations remain serialized. Claude has no remote stop or FIFO submission; its pending delivery receipt guards concurrent prompt requests while hooks and reads remain responsive. These optimizations preserve state ownership; measured limits and component-level results are in [performance](performance.md).

Bridge transport errors distinguish a failure before dispatch from a lost response after a mutating request was fully written. The latter returns `AgentError::Uncertain`; Engine durably fences the inbound event against automatic replay because the original process may already have executed it. Read-only RPCs and failures before dispatch remain retryable. Completed command notices are best effort and do not suppress inline plan prompts. If a command creates a replacement but its local binding cannot be persisted, the inbound event is fenced and the error identifies the created session for explicit reattachment. If an uncertain command and its error notice both fail, the original uncertain outcome takes precedence over the notification error. A new user request has a new event identity; users should inspect session state before resubmitting an operation with an uncertain outcome.

Codex RPCs use a 30-second deadline covering writer admission, WebSocket send and response delivery. A request owns its pending response slot through an RAII guard, so completion, timeout and cancellation all release it synchronously. Once a mutating send begins, transport failure has an uncertain outcome and uses the same inbound fencing contract. Reads and explicitly idempotent resume/unsubscribe operations retain their retry behavior. Once `turn/start` succeeds, a subsequent subscription recovery failure preserves that success and leaves the pending subscription for background recovery.

The Rust generic bridge crate and the Node `plugins/agentix-bridge` package serve different sides of the same protocol. The unused legacy subprocess RPC implementation has been removed. Adding a new live host should extend the generic bridge path, following [the host protocol](host-protocol.md), without adding host-name branches to Engine.

Adapters depend on `agentix-domain`, never on the application or runtime storage.
`agentix-core` composes domain contracts and `agentix-storage`; the latter owns all
runtime SQL. Startup qualifies persisted identities from the registry's backend
list, so `AgentAdapter` no longer accepts a SQLite implementation.
[Architecture tests](../crates/agentix/tests/architecture.rs) enforce these
production dependency boundaries. Adapter integration tests may depend on the
application explicitly to verify a complete use case.

## 2. Crates

| Crate | Responsibility |
| --- | --- |
| `agentix-domain` | host-independent identity, capabilities, adapter contracts, view data and shared channel primitives |
| `agentix-storage` | SQLite bindings/checkpoints and disposable serialized turn cache; no application or host dependency |
| `agentix-core` | application coordinators, command parsing, session policy, routing and rendering orchestration |
| `agentix-codex` | app-server protocol, native WebSocket-over-UDS client, history fallback, reconnect/resubscribe |
| `agentix-bridge` | generic native extension protocol, connection ownership, RPC correlation, event conversion, and live adapter |
| `agentix-multiplexer` | shared driver contract, validation, inventory hierarchy and workspace manager |
| `agentix-rmux` | typed rmux SDK driver |
| `agentix-tmux` | bounded tmux CLI driver and process ancestry mapping |
| `agentix-telegram` | owner policy, mention handling, native command menu, long polling, message edit, callback acknowledgment |
| `agentix-slack` | Socket Mode, workspace/owner policy, thread identities, Block Kit messages and callbacks, edited message events, bounded API retries, Slack CLI startup manifest synchronization |
| `agentix-feishu` | owner policy, long connection, Card JSON 2.0 send/edit, dynamic command cards, reply-context lookup, card callbacks |
| `agentix` | config, dependency assembly, lifecycle, local control transport, `serve`, `doctor`, and the diagnostic CLI client |
| `agentix-task` | independent SQLite Projects/Jobs/Tasks/Plans, leases, dependencies, events, and document projection |
| `taskix` | standalone task commands and host-hook interface over `agentix-task` |

## 3. Canonical data flow

```mermaid
sequenceDiagram
    participant IM as IM adapter
    participant In as MessageCenter inbound FIFO
    participant Runtime as Bounded runtime
    participant Core as Engine facade
    participant DB as SQLite
    participant Agent as Agent adapter
    participant Out as Conversation outbound FIFO

    IM->>In: Normalized InboundEnvelope
    In->>Runtime: Deliver through bounded runtime channel
    Runtime->>Core: handle inbound envelope
    Core->>DB: claim event as processing
    DB-->>Core: claimed or already in flight/completed
    Core->>Core: resolve current session / validate action token
    Core->>Agent: start, steer, interrupt, or resolve
    Core->>DB: complete event or release it for retry
    Agent-->>Runtime: AgentEvent(session, turn, item, delta/status)
    Runtime->>Core: handle agent event
    Core->>Core: route by exact session ID
    Core->>Out: ChannelAdapter send/update with OutboundView
    Out->>IM: Execute API operation at queue head
    IM-->>Out: MessageRef or delivery result
    Out-->>Core: Complete the awaiting channel call
```

Inbound delivery and each conversation’s outbound FIFO progress independently. In this example A and B target the same conversation: B waits behind the rate-limited head while an already-normalized inbound envelope reaches the runtime channel:

```mermaid
sequenceDiagram
    participant A as Caller A
    participant B as Caller B
    participant Out as Outbound FIFO
    participant API as IM API
    participant In as Inbound FIFO
    participant Runtime as Runtime channel

    A->>Out: Submit operation A
    activate Out
    Out->>API: Attempt A
    API-->>Out: Rate limit
    B->>Out: Submit operation B and wait behind A
    Note over Out: A retains the head during cooldown
    In->>Runtime: Deliver a normalized inbound envelope
    loop Until A succeeds, fails permanently, or is cancelled
        Out->>API: Retry A after cooldown
        API-->>Out: Result
    end
    Out-->>A: Return result, or abandon cancelled operation
    deactivate Out
    Note over Out: A saved cooldown still applies if A was cancelled
    activate Out
    Out->>API: Attempt B when permitted
    API-->>Out: Result
    Out-->>B: Return result
    deactivate Out
```

Engine workers can wait on separate conversations concurrently. Requests affecting the same conversation or session retain their order; the per-conversation outbound queues also preserve API attempt order. A Feishu reply-context lookup uses the outbound queue before normalization can finish. The queue itself does not spawn background workers; cancelling a caller drops that operation and releases its queue position.

Each IM adapter and all of its clones share a `MessageCenter`. It has one inbound FIFO and a separate outbound FIFO for each conversation; unscoped API calls share a separate queue. Tokio’s fair mutexes preserve first-poll order within each queue. The inbound head delivers to the bounded runtime channel. Each outbound head owns its operation and retries, while other conversations may perform I/O concurrently. Weak queue references are pruned as operations enter, so idle conversation queues do not accumulate. Work stays in caller futures with no detached retry workers. Dropping a future abandons its queue position; established transport cooldowns remain in shared adapter state. No global queue or rate-state lock is held across HTTP I/O. A server-directed cooldown delays new attempts across all conversations; requests already in flight may still finish.

The center covers all Agentix-owned IM API paths: sends, edits, action cleanup, command menus, owner-claim replies, Telegram bot initialization and callback acknowledgements, and Feishu reply-context lookups. SDK polling, connection bootstrap, heartbeats, and WebSocket frame acknowledgements remain transport mechanics outside the application queues. Inbound delivery is independent of outbound pacing; a Telegram callback can reach the runtime while its acknowledgement waits. A Feishu prompt that requires a reply-context lookup must finish that queued lookup before its normalized envelope is ready.

Feishu paginates `OutboundView` inside its adapter. A page budget includes the serialized card, JSON string escaping, and an envelope reserve; section count is also bounded. Short views retain their original layout, while long views use ordered continuation cards with all actions on the first physical message, which remains the logical `MessageRef`. A whole group send/update/disable operation holds one conversation FIFO position. Each physical request retains token refresh, rate-limit handling, and delivery-scope checks; sends use distinct UUIDs stable across retries. Updates remember each successful page before proceeding, and retries skip unchanged pages. Surplus pages are recalled after a shrinking update. An initial send rejected partway through recalls confirmed pages before returning; failed cleanup reports transport uncertainty. Groups are not atomic remote transactions, and cancellation or unknown delivery outcomes can leave partial output.

Card-group IDs and rendered pages are in-memory adapter state shared across clones, not durable routing state. Replacing an adapter or restarting the process loses continuation ownership and can leave old continuation messages when a turn is restored. Single-card views without active actions are not retained. `render_cards` exposes capacity-based rendering; `render_card` rejects views requiring more than one card rather than returning truncated content.

The main Engine dispatcher owns one admission loop and at most 32 workers, with a total capacity of 256 pending plus active operations. Intake pauses at global capacity, retaining upstream backpressure. Each conversation may have at most 16 unfinished inbound requests. Further requests are durably rejected and produce coalesced Session busy notices; accepted requests retain FIFO order and rejected IDs cannot execute on replay. Pending duplicate IDs do not consume another slot. Scope resolution uses a fresh local binding/action snapshot when pending work has an available worker; idle and worker-saturated iterations skip snapshot allocation. Attach reserves the old session, target session, and displaced conversation; opaque buttons receive the same reservations without consuming or authorizing their tokens. Backend-qualified IDs and legacy aliases intersect. Fork, clear, and workspace mutations fence the affected backend because replacement session IDs are not known until the host replies. Unrelated backends remain runnable. Connection-wide invalidation and broadcast-gap recovery use an explicit global barrier.

Working-duration refreshes are individual session operations and are coalesced while pending or active. Stable round-robin admission prevents a large active set from repeatedly excluding later sessions. Task-board refresh has one coalesced ingestion consumer. It stores one delivery per destination and advances the event cursor in the same SQLite transaction. Workers recheck the recorded recipient before sending an owner-scoped update. A separate pool of up to 32 owned delivery workers leases only each consumer’s oldest notification in each conversation. Slow sends and retries do not block ingestion or delivery to other conversations. Task and admission-notice consumers share this pool with alternating priority. Each send has a 20-second deadline; 60-second leases recover interrupted workers, and failures retry with exponential delays of 1–256 seconds. A send acknowledged by IM but not yet committed locally may be repeated after a crash. Legacy taskix consumer cursors are imported once.

Shutdown stops admission, gives active workers one second to settle, then aborts and joins the remainder. Requests still in the pending queue never claim their event IDs. Interrupted in-flight requests whose outcome is unknown are stored as `uncertain`; restart does not automatically replay them. Completed requests remain completed, and explicitly failed requests retain their retry semantics. Worker panics stop the service because a partially applied application transition cannot safely be assumed recoverable. After workers stop, shutdown preparation attempts a nonblocking SQLite checkpoint, invalidates actions, and detaches every live route before performing any IM I/O. Committed WAL records are already durable; checkpoint lock contention does not prevent preparation or offline notices, while other storage errors still propagate. Owned notification plans then run with at most 32 concurrent deliveries and one shared deadline; an unreachable conversation cannot prevent another conversation from receiving its notice or keep the service alive indefinitely.

`agentix reload` uses the same local control endpoint and a server-owned configuration path. Its supervisor prepares a configuration snapshot and validates changed channel credentials while the current service runs. Engine and control dispatch queues, workers, notification delivery, source polling, and unchanged event subscriptions survive the switch. Engine snapshots share live session, turn, interaction, and task-input coordination state, so in-flight work can finish without restoring or detaching bindings. Matching IM and backend adapters are reused; owners are updated on the existing channel policy. Only changed IM receivers are handed off, using the persistent inbound queue. Failed preparation or credential validation leaves the old service untouched. Listener, storage, logging, existing Codex transport, and bot identity changes require restart. See [configuration reload](https://github.com/tenfyzhong/agentix/wiki/Configuration-and-Operations#reloading-configuration) for connection-handoff limits.

`ConversationRef` consists of channel kind and channel-native conversation ID. `SessionId` is opaque; `SessionKey` encodes the backend and native ID at the registry boundary. Multiple configured adapters can therefore expose identical native IDs without sharing binding, action, history, or dispatch state.

Attachment, startup, and shutdown menu synchronization uses `ChannelAdapter::sync_command_menu`, whose contract forbids sending chat messages and defaults to no operation. Telegram implements it by updating native command metadata; Feishu and Slack inherit the default. Interactive menu presentation continues to use `set_command_menu`. The engine builds the shared command catalog and delegates both operations without selecting platform behavior.

At startup, each configured channel adapter supplies its stable, non-secret bot identity before durable routes are restored. SQLite's `channel_identities` table associates all routing state for a channel with its configured bot (one bot per channel). A changed or unknown identity atomically invalidates that channel's bindings, message views, interactions, deduplication records, and notification outbox, while retaining monotonic binding epochs and notification cursors. Identity resolution belongs to adapters; reconciliation and restoration use the shared domain contract. See [changing the configured bot](https://github.com/tenfyzhong/agentix/wiki/Usage#changing-the-configured-bot).

## 4. Binding state machine

The in-memory `BindingTable` has three indexes:

- `by_conversation`: current session for a chat
- `by_session`: current chat for a session
- `draining`: previous active sessions still allowed to deliver critical events

SQLite enforces the same one-to-one current mapping with a primary key on conversation and a unique constraint on session ID. Binding epochs increment on attach/detach and provide a durable invalidation boundary. The persisted epoch is authoritative: startup restoration and every subsequent attach copy it into the in-memory binding table, so repeated restarts cannot reset or desynchronize the epoch.

Attach and detach use a state/effect boundary. The SQLite transition is committed first, then the in-memory coordinator is updated. Subscription cleanup, command-menu updates, and IM notifications run afterward as best-effort effects. A temporary channel failure therefore cannot roll back or misreport an attachment that is already durable.

Delivery classification:

| Route | Stream event | Interaction | Completion |
| --- | --- | --- | --- |
| Current/live | deliver | deliver | update the live turn card |
| Draining | suppress | deliver with a background label in flat chats | update the existing card and add Attach in flat chats |
| Unbound | suppress | offer review in the session topic when enabled | notify known authenticated conversations in the session topic, or with Attach in flat chats |

## 5. Turn rendering

Slack and Feishu store a root message ID, while Telegram stores the native forum topic ID, scoped to each bot, chat and full session ID. The session picker and background notifications share topic creation and reuse. The picker opens existing topics through native navigation buttons. Telegram sends to the topic with `message_thread_id` and edits existing messages by chat and message ID. Topic lookup is independent of the exclusive input binding. Only an authorized input or confirmed takeover changes that binding. The first authorized topic input subscribes and binds without an attachment notice or an automatic history read. The explicit history command can still read older turns. Exited roots remain available for history and are reused on resume. Flat chats retain conversation-level attachment.

The `/sessions` picker keeps numbered quote blocks and section-associated actions on Feishu and Slack. Telegram sends one compact message per session, with its own Attach button. Its heading uses the session name, falling back to the workspace basename and then the short session ID; the body preserves the short ID, status, workspace and terminal location. The currently attached session shows `✓ Attached` in its body without an Attach button. Selecting a Telegram picker action revokes its action group and removes the keyboards from all messages in that same picker, without affecting other lists or conversations. Failed keyboard edits are logged and do not block attachment or the remaining cleanup. Message references share the action lifetime rather than a separate global cache. Attachment retains the existing named confirmation; a fresh picker reflects the current binding. Workspace paths under the current user's Home directory are abbreviated with `~` before entering the channel adapter. Telegram disables automatic link previews on sends and edits so filesystem paths cannot create unrelated webpage cards.

Turn buffers are keyed by `(session_id, turn_id)` and accumulate user text and assistant deltas. Message references use the same key. The first visible conversation event sends a message; later visible events edit that exact message. Live turns, attach hydration, and history pages all use the same conversation layout: the user input and Markdown agent output appear in separate quoted sections under their respective headings. When attach hydration finds that the latest turn is still in progress, it restores the active-turn route, buffer, and message checkpoint. Owners can interrupt a supported writable turn by typing `/stop`. Outside a thread, Slack also accepts `/agentix /stop` through its command gateway. Live headers use short turn IDs and human-readable statuses. Tool start and completion events do not trigger IM sends or edits, and history rendering omits tool summaries. Approval requests remain separate actionable views.

Completed turns and running turns superseded by a newer turn leave the hot render maps. Their text, message reference, status, and timing move to a private temporary SQLite database with a 256 KiB page-cache target. Late events restore the exact record and edit the original message; throttled late updates return their changed state to temporary storage too. Failed cache writes retain hot state for retry. Session exit removes its records, including unbound sessions, and closing the cache connection automatically deletes the temporary database. This trades temporary disk usage and per-turn I/O for bounded retention of completed-turn bodies in memory; disk usage follows retained history until cleanup. It does not add durable history or change running-turn restart checkpoints.

The Codex runtime follows proxy registry changes even when no IM session is attached. The direct client without a proxy reconciles every ten seconds. Background observation uses `thread/turns/list` with `itemsView: "notLoaded"` and falls back to `thread/read` with turns if pagination is unsupported. It never calls `thread/resume` to monitor a session: another process may already own that session's writer lock.

Explicit IM attachment first attempts `thread/resume`. A newly created session without a rollout remains provisionally attached while subscription recovery retries. Once recovery succeeds, the adapter restores the latest turn snapshot, including its input, to cover events emitted before the subscription existed. If the original client acquires the writer in the meantime, recovery switches to read-only observation from an empty cursor so the first turn is still delivered. An active-writer rejection falls back to a read-only attachment with display-summary snapshots every ten seconds, independently of background-notification settings. Observed sessions survive transport reconnects without another resume attempt and detach without an unsubscribe request. Changed snapshots produce item and turn events for the existing IM renderer; these connections expose no write controls. The adapter rejects session mutations locally. Other attachment or initial-history failures show an IM error and a fresh retry action before changing the durable binding. Session discovery derives activity from the latest saved turn when the app-server reports `notLoaded`; this is a history-based estimate, not live status from the owning process.

The observer pages through new terminal turns until it reaches its previous completion, then emits completed, failed, and interrupted events in execution order, preserving error details. Its initial snapshot skips historical completions predating service startup; timestamped completions since startup are still reported if they finish before discovery. Failed reads preserve the previous completion marker for retry, and a disappearing session receives a final read. Completions received over the live subscription are recorded too, so detaching before the next poll does not replay them as background notices. The mock app-server enforces per-connection subscriptions and rejects resume for externally owned writers.

A terminal event without a live or draining route is a background completion. The Engine snapshots the exact turn, terminal state and authenticated recipients, admits bounded optional work, then archives the turn and completes draining cleanup before releasing a delivery permit. Disabled transports are skipped. Current-session completions stay on their live card. Standalone notices suppress subagents and failed source queries through a bounded `AgentAdapter::is_subagent` check; draining cards bypass that check.

`BackgroundCompletions` owns at most four active jobs and 64 total jobs, deduplicates in-flight keys and remembers 256 recent completions. Complete cached prompt/answer content avoids history lookup; other jobs read history with a five-second deadline and one retry. Slow reads show a loading card whose final update retains available content and explains missing history. History and delivery progress concurrently within each owned job; at most four recipient flows run per job (16 across four jobs), each preserving loading/final order. Recipients that start after history completes skip loading. Adapter pacing remains shared. Compatible Engine reloads reuse the coordinator; incompatible reloads and shutdown cancel workers. Optional queries and IM delivery never hold an Engine dispatch lane.

`CardWrites` serializes edits and control disabling per logical card across all Engine paths. Revisions discard obsolete pending states; a separate control barrier preserves pending answer content when buttons are consumed. `DeliveryAttempt` distinguishes local admission from remote dispatch, with a 60-second operation budget and five seconds per dispatched request. Definite failures remain retryable. Unknown edit outcomes normally retire the physical message and use a replacement, sharing the logical writer across both IDs so a late old request cannot overwrite the replacement. Telegram live turn cards also retire uncertain targets, including cancelled dispatched edits, but require acknowledged deletion of the old message before sending a replacement. Late edits therefore cannot overwrite the replacement or leave a duplicate transcript. Deletion uses the existing pacing and delivery budgets; an already absent message counts as success. Rejected, cancelled, or uncertain deletion preserves the fence and prevents replacement until a later attempt confirms absence. This favors consistency over availability: deletion restrictions (including Telegram age or permission limits) can defer delivery, and a failed replacement send after deletion can leave no visible card. Edits inside Feishu topics and Slack threads keep the original message ID after an uncertain response so retries update the same card. Terminal snapshots in these topics and on Telegram retry one transport failure under the same logical revision. Existing live cards also enter a binding-epoch-scoped recovery queue (at most 128 turns), serviced by the normal engine timer after remote completion. The queue allows six additional retry rounds with exponential backoff capped at 60 seconds; a binding change or exhausted budget stops recovery and archives the retained content. Completion is never restored as an active backend turn. Other card types and transports retain replacement isolation. An uncertain replacement send stops automatic retries. Successful replacement receipts update the turn reference and its durable running-turn record, including replacements made by duration-only refreshes, so a fresh Engine uses the current message ID. In-flight isolation fences and final-delivery retries survive compatible Engine reloads but remain process-local; a full process restart during uncertain delivery does not replay those requests.

In flat chats, loading/final cards reuse an owner-, conversation-, connection- and binding-scoped Attach token. Failed edits do not revoke the visible token; consumed tokens are not recreated, and an already attached target shows disabled `Attached`. Structured sections and fallback text both contain loading/missing-content explanations. Session titles use a shared bounded metadata reader with a 50 ms initial wait and a native-ID fallback. For topic cards, the turn outcome determines the status and style in both interactive and standalone delivery. In flat chats, `ViewStatus::Background` supplies the purple Feishu header and grey container, while Telegram uses a Background marker and standard blockquotes. Completion, failure and interruption remain in the subtitle.

`notifications.background_turns` defaults to true and controls standalone notices and Codex automatic discovery. Disabled notices skip optional metadata/history reads; attached and draining lifecycle handling remains enabled. See [background completions](background-completions.md) for the limits, ownership model, failure semantics and regression coverage.


For Codex, ordinary input received during an active turn uses the experimental `thread/queue/add` API instead of `turn/steer`. The server persists each input as a separate FIFO follow-up turn and emits `thread/queue/changed`; Agentix parses that notification and reads `thread/queue/list` to render `/queue` and determine the position shown in its immediate enqueue confirmation. Idle input still uses `turn/start`. Adapters that do not advertise persistent queue support retain same-turn steering.

This app-server queue is distinct from the Codex TUI's Tab queue in Codex CLI 0.153.0. The TUI stores Tab-submitted messages in process-local memory and currently ignores `thread/queue/changed`; app-server exposes no RPC for that local state. Agentix therefore cannot merge or deduplicate the two queues without a Codex protocol change. If both contain pending input when a turn completes, the TUI and app-server queue services may independently attempt to submit their respective heads, yielding back-to-back turns without a shared ordering guarantee. Terminal input injection and screen scraping are deliberately excluded because they can corrupt an existing draft, truncate long queues, and duplicate turns.

Queueing is an optional `QueuedPromptPort`; attached-session commands use `SessionControlPort`; and terminal operations use `WorkspaceRuntimePort`. `AgentAdapter` contains only operations common to every backend and exposes an `AgentCapabilities` value derived from the optional ports. The engine uses those capabilities to construct help and command menus instead of relying on backend-name checks or a growing set of support booleans.

Non-final event rendering uses the channel update interval: five seconds for Telegram, one second for Feishu, and two seconds for Slack. The engine loop ticks once per second, but working-duration refreshes share that same interval with streamed content instead of bypassing it. Buffered content and locally measured duration are refreshed even without new agent output. Completion bypasses the refresh interval, flushes the accumulated text, records the final duration, and removes successful deliveries from future ticks. Failed Telegram final edits remain eligible for bounded delivery recovery without making the remote turn active again. Restored running turns start a fresh local measurement because upstream history does not expose a compatible monotonic start instant. Telegram sends, edits, command menus, owner-claim replies, and callback acknowledgements preserve order within each chat’s message-center queue. Pacing reservations are made under a brief shared lock, which is released before sleeping or sending HTTP requests. Request starts are spaced globally by at least 50 ms and within a chat by 1.1 seconds in private chats or 3.1 seconds in groups. A chat waiting for its pacing slot does not reserve the global lock. A 429 response stores a shared cooldown for the requested delay plus a 100 ms margin; cancelling one retry does not clear the cooldown. Completed-turn messages also respect these transport limits. Expired per-chat pacing entries are removed on subsequent requests. Telegram converts quoted sections independently to escaped MarkdownV2 before restoring their quote markers, preserving paragraph and list boundaries inside each visual block. Conversion happens before length enforcement so truncation cannot leave broken formatting delimiters.

## 6. Agent transports

Native terminal fallback is shared by all configured backends through
`TerminalInteractionPort`. Native adapters provide original PID/client identity;
`AgentRegistry` continuously observes attached sessions, normalizes supported
dialog shapes into `InteractionRequested`, and routes explicit responses to the
configured multiplexer. Structured requests take priority. Terminal observation
and response validation remain in the multiplexer adapter rather than the IM
engine. See [terminal interactions](terminal-interactions.md) for recognition,
deduplication, invalidation, and unknown-dialog boundaries.

### Codex

The default `[agent.codex].endpoint` is `unix://`, Codex's own daemon socket under `CODEX_HOME`. The default `proxy_endpoint` is `unix://~/.local/share/agentix/codex.sock`. The exact former default pair is migrated in memory. Agentix reserves the native socket for Codex and starts a missing native daemon using `codex app-server daemon start`.

In the default mode, the fish, zsh, or bash integration installs a PATH shim through `agentix codex install`. The shim invokes the real Codex CLI with an internal `--remote` argument for supported interactive commands. Agentix uses the same proxy for IM session launches. The first integrated launch starts a shared proxy independent of `serve`. A versioned handshake on the sibling `codex-control.sock` coordinates reuse and gives the service a snapshot of live registrations and subsequent updates. The proxy exits 60 seconds after the last integrated CLI disconnects. Restarting `serve` reconnects its observer and leaves the CLI connections and native daemon running.

Custom upstreams and custom proxy listeners, including WS and stdio, keep service-managed proxy behavior. Unix and WS frontends preserve each client's independent upstream connection, initialization, request IDs, and subscription. The stdio frontend translates JSON lines to one upstream WebSocket. The shared upstream uses Unix or WS, and Agentix's own initialized connection goes directly to it.

On Unix, `agentix serve` raises its soft open-file limit to 4096 when the inherited limit is lower, up to the process hard limit. Newly launched app-servers inherit this capacity for concurrent sessions and hook processes. If the OS rejects the adjustment, Agentix logs a warning and continues.

For a custom local upstream that is unavailable, Agentix starts the configured executable with `app-server --listen ENDPOINT` after reading the effective user's login environment. The child starts in a separate process group with detached standard streams. Startup failure or cancellation terminates the child. After readiness, a reaper keeps its handle until exit or shutdown. Owned custom app-servers receive SIGTERM on service shutdown and have five seconds to exit before forced termination and reaping. Backend shutdowns run concurrently. Existing upstreams remain running. Agentix only removes sockets it owns, after checking their identity, or verified stale Agentix proxy sockets during recovery. An occupied live listener is never taken over. Bind or authentication errors in service-managed mode stop `serve` startup. Default proxy startup errors affect the integrated launch.

The proxy inspects method and request ID fields before parsing tracked lifecycle messages in full, avoiding complete JSON object allocation for streamed notifications. WebSocket messages pass through unchanged. Peer identification runs in each accepted connection task rather than serializing listener acceptance.

On disconnect, Agentix's internal upstream client:

1. fails pending request waiters;
2. emits a generation-scoped disconnect event, invalidating old UI actions;
3. reconnects with exponential backoff;
4. performs a fresh initialize handshake;
5. swaps the writer and replays `thread/resume` for attached sessions;
6. emits a new connection generation.

The current generation is shared atomically by every `CodexClient` clone so actions created after reconnection are scoped to the new connection. If the connection closes before an attach-related `thread/read`, `thread/resume`, or history response arrives, Agentix waits for the next generation and keeps retrying that idempotent request across transient reconnects within one 30-second deadline. Every `thread/resume`, including subscription replay after reconnect, sets `excludeTurns: true`; paginated history is fetched separately with `thread/turns/list` and `itemsView: "summary"`, avoiding the unsupported full-history resume path for an already-running thread.

Attach hydration, history browsing, and read-only polling use the app-server display summary (user input and assistant output). For local rollouts, Agentix supplements it with persisted `item_completed` display events to recover reasoning summaries, tool calls, and intermediate assistant messages for attach and background completion cards. Native item IDs preserve ordering and updates; matching final-answer text also handles legacy synthetic history IDs. This best-effort recovery validates the session metadata and event thread/turn IDs, runs disk/JSON work in a blocking worker, and caches appended records without rescanning unchanged files. It reads at most the latest 8 MiB per call, skips records larger than 256 KiB and media-only items, limits process text to 16 KiB, and keeps at most 512 items / 1 MiB per session in a 16-session LRU. A missing path can require one metadata-only RPC (100 ms budget); local recovery has a 250 ms budget. Missing, remote-only, oversized, old records outside the retained window, and timed-out recovery leave the summary available. It adds no polling and never requests full tool/media history for this recovery.

Turn pagination alone does not bound full-history size: a single media-heavy turn can exceed the RPC deadline. Live event delivery is unchanged; older app-servers without turn pagination retain the `thread/read` fallback. Mutating turn and approval requests are not retried automatically because their execution status may be ambiguous after transport loss.

The proxy records connection IDs, operating-system peer PIDs where available, client names, and successful `thread/start`, `thread/resume`, and `thread/fork` results. Server broadcasts and failed responses never create ownership. Successful unsubscribe removes that connection's association; EOF, disconnect, or proxy shutdown removes all its associations. Unsubscribe alone does not announce a native `/new`: Ctrl-D uses the same RPC. A non-ephemeral replacement start confirms the switch. The lifecycle monitor retains the old attachment candidate for up to two minutes only while its connection remains open, without listing the old session as active or sending a switch notice. Closing the connection immediately releases the candidate and wakes exit processing, even if the client process is still alive. Exit cleanup preserves completed, failed, and interrupted turn results and their content; only unfinished turns become interrupted. Replacement correlation does not cross a closed connection. Confirmed replacement events on the same connection precede departure cleanup. Multiple clients may own the same session independently. Unix uses peer credentials; WS and stdio leave PID unknown. The connection ID tracks session ownership and liveness. Unix peer PID information associates connections with the process in a verified Rex, rmux, or tmux pane. Sessions sharing a working directory remain distinct.

`agentix-codex::ConnectionManager` owns listener setup and the upstream lifetime. `CodexProxy` owns forwarding and connection registrations; after authenticated handshakes, `proxy_wire` copies raw frames and observes message content through a decoder whose generated output is discarded. Handshake-prefetched bytes are retained, and fragmented messages remain observable without changing wire frames; `proxy_auth` validates inbound WS upgrades, and `proxy_handshake` delays confirmation until the upstream upgrade succeeds. Main only decodes/overlays configuration and constructs the Codex client. Authentication is checked before opening each upstream connection; the proxy Authorization header is never forwarded. The validated client WebSocket key and negotiation headers are retained, so the upstream success response (including the selected subprotocol) can be relayed unchanged. URI and Host target the configured upstream. Upstream HTTP rejections retain their status, headers and body; connection/protocol failures return 502 and the existing ten-second upstream handshake deadline returns 504. The HTTP-only proxy_http module bounds all handshake response writes to ten seconds, including success and authentication errors. Rejected responses finish at the Content-Length or chunked-body boundary, including trailers; only bodies without a declared boundary require upstream EOF. The rejection deadline covers headers and body together; it is not a WebSocket Close timeout. Non-loopback listeners require capability-token or HS256 bearer authentication. Proxy configuration failures, like bind failures, terminate startup instead of entering backend retries.

The public client clones jointly own a connection-layer task guard. Dropping the last clone aborts the internal reader/reconnect loop, lifecycle monitor, and attached-content monitor, releasing their upstream socket and pending-request state when cancellation is processed. Background tasks never own this guard or the proxy runtime, avoiding a self-retaining ownership cycle. Dropping one clone leaves the remaining clones operational. Proxy runtime drop cancels the listener and its accepted connections, removes registrations, and unlinks only its own Unix socket inode. The native Codex daemon and external upstreams survive this cleanup.

The two forwarding directions run independently with transfer buffers starting at 16 KiB and growing on full reads up to 128 KiB per direction (without waiting to fill them), so one blocked write does not stall reverse traffic or reverse EOF detection. Both remain readable after their Close frames are forwarded; either EOF/error ends the pair, and completion of both Close writes also releases it. Successful accepts do not enter a timer wait. Accept errors are logged and retried with exponential backoff from 25 ms to one second, without aborting existing clients; cancellation and client-task reaping remain responsive during backoff.

The stdio adapter runs input/upstream writes, upstream reads, and stdout writes concurrently, with an eight-message output queue. Incoming JSON is fully validated; single-line text moves into the output queue without reserialization or a payload clone, while multiline JSON is compacted to preserve JSONL framing. A blocked stdout does not prevent input EOF cleanup or reverse requests; upstream control frames can progress until bounded queues fill. Normal upstream Close is acknowledged, then the upstream socket and registration are released before buffered output drains. Input EOF can cancel that drain. Unix stdio uses readiness-based nonblocking pipe/terminal I/O instead of uncancellable Tokio stdin/stdout workers; original descriptor flags are restored on drop and regular-file redirection is supported. IPv6 listener, proxy upstream, and internal client URLs use parsed IP addresses without URL brackets for socket resolution; local upstream startup recognizes IPv6 loopback. WS listeners use the scheme default port 80 when no non-default port is present. Unix proxy/upstream identity checks resolve existing filesystem prefixes before creation and repeat after binding to catch dangling symlinks; a collision fails before upstream startup. For WS, proxy_address compares actual listener addresses/ports against resolved upstream addresses (including mapped IPv4 and local interfaces under wildcard listeners), and checks the connected peer again before sending an upstream handshake.

There is no proactive WS heartbeat or Pong deadline. Unix/WS proxy connections forward Ping/Pong unchanged in both directions; only the actual peer can reply. After both peers’ Close frames have been forwarded completely, the relay shuts down both write halves, drops both socket handles, and removes the connection registration. EOF, transport errors, or proxy shutdown also release the connection and registration. A decoder error or observation size limit disables only that direction’s observer and frees its buffers; raw forwarding continues, with cleanup relying on EOF/errors if Close can no longer be observed. No extra Close reply or closing timeout is introduced. Connection closure/errors remove registrations, but silent network partitions may remain registered until transport failure. The registry reconciliation timer does not probe remote processes or impose idle expiry.

Foreground session listing reads registered IDs and fetches their metadata from the upstream, including new threads without a rollout file. In proxy registry mode, lifecycle changes, attached-content refreshes and background history reads are notification-driven: there is no 250-millisecond content timer or ten-second reconciliation timer. The proxy extracts read-only routing hints from item, turn and thread-status notifications and refreshes only the owning session. Routing skips string payloads without decoding them and stops at the thread ID; ownership changes and interactive requests still require complete JSON validation. Content notifications do not wake the lifecycle monitor. Attach, detach, configuration changes and upstream reconnect also wake processing. Each attached session has at most one recovery or content read in flight. Content reads use a 100-millisecond minimum spacing through one-shot waits only when dirty; the latest version is captured when the read starts, merging notifications received while waiting. Initial recovery is immediate, and changes during a read trigger a follow-up. Background history runs independently for newly registered or departed sessions and turn boundaries, excluding attached sessions before querying. The proxy forwards confirmed user items through a bounded broadcast without retaining them in the lifecycle journal. A newly started turn can also supply its prompt through a read-only latest-turn summary. Both sources deduplicate by session and turn. It also performs initial reconciliation when enabled. The legacy direct API retains its original ten-second polling interval. A native switch candidate has a one-shot expiry deadline. Optional session-title lookups run off the foreground path with a one-second budget and fall back to the session ID. Title metadata is routed only to the owning backend; Codex reads the requested thread directly without listing other sessions or resolving terminal locations. Live rendering retries missing or blank titles at most once every five seconds per session using one shared reader and a deduplicated FIFO queue (bounded to 1024 sessions); queued sessions run without requiring another render event, and expired retry entries are reclaimed; late metadata fills only missing titles and never overwrites an already named session. Registered attach attempts defer upstream work after one second and recover on notifications; provisional history is empty until recovery completes. Agentix's direct upstream subscriptions do not make a terminal session appear active. The legacy direct client API retains process/loaded-thread discovery and polling because it has no proxy notification source; `serve` uses the proxy registry. Raw `agentix/clients` requests are answered locally with current registrations.

Session exit invalidates local bindings and actions and sends its notice before updating old cards. Card finalization shares a one-second budget (also applied during native `/new` exit cleanup); slow IM edits cannot hold subsequent lifecycle events indefinitely. Finished turns retain their terminal status, while running or unknown turns become interrupted.

History prefers `thread/turns/list` and falls back to stable `thread/read(includeTurns=true)` when the experimental method is unavailable. Persistent follow-up queue writes require Codex's experimental queue methods; the initialize handshake already advertises `experimentalApi`.

Stable control-path responses are deserialized into protocol DTOs rather than inspected as ad hoc JSON. These types cover turn start/steer, queue add/list, and model/reasoning discovery. Raw JSON remains available for experimental commands and the diagnostic CLI.

### Agentix local control

`serve` owns a registry of independently connected backend adapters shared by its IM channel and local CLI clients. Config selects backends through `[agent.codex]`, `[agent.pi]`, `[agent.omp]`, and `[agent.claude]` without `kind`. The decoding boundary normalizes these tables into runtime `AgentConfig` values. Legacy `[agent]` and `[[agents]]` inputs remain compatible but cannot mix with named tables. Engine, action routing, and persisted bindings use backend-qualified session IDs; adapters and taskix retain native IDs. An unavailable backend is retried without stopping the other backends, except that a service-managed Codex proxy bind or authentication configuration failure terminates `serve`. It exposes a small newline-delimited JSON protocol over `unix://~/.local/share/agentix/control.sock` by default on macOS/Linux or `tcp://127.0.0.1:32198` on Windows. Ordinary CLI connections carry one request and one response; native registrations upgrade to persistent bidirectional streams. CLI requests list sessions, execute shared session operations, pass a raw RPC through the existing Codex connection, or create a temporary owner claim for the selected IM channel. This keeps client diagnostics consistent with the live service and avoids a second direct Codex app-server connection.

The Unix listener is owner-only (`0600`), removes stale sockets before binding, and removes its own socket during graceful shutdown. TCP listeners are restricted to numeric loopback addresses. The endpoint can be overridden by `[server].endpoint`.

The workspace runtime depends on `agentix-multiplexer`, which owns the `MultiplexerDriver` contract and common workspace validation, name allocation, session matching and UI inventory conversion. The application composition root selects `agentix-rmux` (typed SDK) or `agentix-tmux` (bounded CLI subprocesses); Codex, Bridge and core do not import concrete drivers. Global `multiplexer.kind` applies to all agents. The application resolves HOME once; core infers cwd from the attached agent or target pane, with HOME as the fallback. Shared runtime methods resolve paths and list directories without consulting taskix or project registration. Creation drafts are scoped to conversation, owner, selected backend, connection generation and binding epoch, and are consumed only after directory confirmation. Reusing an idle shell pane clears its draft before a structured process launch. Each conversation action captures its selected agent, while terminal identity includes the multiplexer kind to prevent equal pane IDs from colliding. Native attachment requires a live registration in the created pane.

On Unix, `agentix serve` initializes its complete login environment before reading service configuration or starting backends. It selects the account login shell (or `AGENTIX_LOGIN_SHELL`) and runs it with `-lc`. The service re-execs with the exported environment, honoring unset variables and preserving its PID; a PID-scoped internal marker prevents repeated initialization without being reusable by a different child service. Account discovery and each shell attempt have three-second wait budgets. Failed or timed-out attempts retry with delays of 1, 2, 4, 8, 16, then at most 30 seconds; a still-running account query is awaited again rather than creating more blocking queries. Signals can stop bootstrap while it waits. Each shell lookup owns a separate process group, which is terminated on timeout or cancellation so startup helpers cannot accumulate. An empty exported environment is a valid snapshot. No backend starts with the incomplete launcher environment. Diagnostics identify account versus shell lookup failures without logging environment values.

Once initialized, Agentix itself, newly started Codex app-servers, and IM-triggered tmux/rmux control commands inherit the same snapshot. Codex reconnect/start attempts and terminal commands do not start another login shell or periodically refresh PATH; configuration reload also retains this process environment. Restart the service to refresh it. Existing external app-servers, terminal servers and panes retain their own environments. Creating an interactive terminal still launches its normal login shell. Non-service CLI entrypoints retain their existing environment behavior; standalone Codex startup retains its bounded login lookup and rejects a timeout before spawning.

All terminal CLI operations use a shared command runner: Codex native `/new` and composer inspection, tmux inventory and workspace operations, and process queries. Inside an initialized service, the runner uses the inherited service environment, including PATH, without a lookup. Outside that service, on Unix it obtains PATH from the user's login shell before starting any command, including explicitly configured executable paths (`AGENTIX_LOGIN_SHELL` overrides the account shell). The standalone path does not first try the launcher PATH; invalid, failed, or timed-out login lookup rejects the operation without starting the target command. Neither path retries an executed command. Login lookup is bounded to three seconds within the five-second operation deadline. Arguments remain structured, other inherited environment values and PID/pane/draft safety checks are preserved, and startup errors identify the requested executable.


### Pi and Oh My Pi

Pi/OMP extensions reuse the existing Unix control listener (`control.sock`). Its first-frame dispatcher keeps CLI `sessions`, `call`, and `claim` requests on the existing path and hands native `register`/`inspect` frames to `agentix-bridge::BridgeHub`. The hub owns no listener or credential files. Unix socket permissions provide the same local access boundary as CLI control. Extensions register with protocol v2, native session ID, instance UUID, PID, capabilities, and lightweight session metadata; `BridgeAdapter` routes commands over the accepted connection. The hub validates session roots, rejects duplicate live owners, and closes connections on service shutdown. Registration acknowledgement writes reserve only the registering identity and do not hold the shared connection registry lock; cancellation releases the reservation. Custom host endpoints use `AGENTIX_CONTROL_ENDPOINT`, matching `[server].endpoint`. Attaching never launches a resumed RPC subprocess; the older RPC library remains unused by `serve`.

The extension forwards public host events, native model/setting controls, and branch-aware history. It completes Pi turns on `agent_settled`; OMP intermediate `agent_end` events with `willContinue` or `isTerminal=false` do not complete a turn. Native user messages and assistant text cross the same Engine path as Codex events.

The host persists incremental FIFO mutations, delivery receipts, pause state, and active turn identity as custom session entries. Persistence precedes receipt acknowledgement and remote turn-start events; a failed append does not consume queued work. Replay accepts legacy full checkpoints and new incremental records. Stop pauses pending work. Uncertain delivery after reload requires history inspection and explicit queue clearing; no reconnect automatically resends a prompt. A fork does not inherit the source session's queue. Local third-party dialogs remain local.

Each event stream carries monotonic sequence numbers. Gaps or disconnects mark only that backend/session offline and invalidate its actions. Extensions reconnect in the background when the service is unavailable or restarts, without blocking the CLI. The hub is the sole connection registry and publishes lifecycle changes directly, and `doctor` queries the running listener without binding a socket. Resumption reads the latest native history to reconcile a completion missed while disconnected. `agentix-bridge` is a separate Node package loaded beside Taskix Manager by the Pi repository package or OMP marketplace installation. Pi/OMP entrypoints use Node built-ins; the Claude plugin includes its bundled MCP SDK.

## 7. Channel transports

Each service process starts exactly one channel adapter selected by `[channel].kind`. Settings live under `[channel.telegram]`, `[channel.feishu]`, or `[channel.slack]`. Slack uses Socket Mode with an app token and Web API calls with a bot token. Its initialization module uses a logged-in Slack CLI to fetch, merge, update, and verify app-wide slash commands when `channel.slack.app_id` is configured. CLI credentials and refresh remain outside the engine; synchronization failures are handled by the Slack adapter. The global `slack_cli_path` optionally overrides PATH resolution. See [Slack initialization](https://github.com/tenfyzhong/agentix/wiki/Slack-Setup). Telegram uses long polling; authorized callback queries are normalized independently of their queued acknowledgements. Feishu uses the SDK's long WebSocket connection with automatic reconnect and callback acknowledgment. It resolves reply `parent_id` values through the get-message OpenAPI and falls back to the unquoted prompt when the parent is unavailable. Feishu OpenAPI operations treat business code `99991663` as a stale tenant access token: the adapter expires the exact cached token entry and replays the operation once, while a repeated failure is returned without further replay. The SDK client uses one transport attempt per operation so this adapter-level bound is preserved. HTTP 429 responses keep that conversation’s outbound queue head and retry with exponential delays of 1, 2, 4 seconds and so on, capped at 60 seconds, until delivery or cancellation. SDK 0.3.11 discards `Retry-After`, so this is a fallback backoff rather than the exact server delay. The shared cooldown deadline survives cancellation. Menu state uses a separate lock for each conversation. Token invalidation is guarded by a generation counter: a late response for an old token cannot discard a token another conversation already refreshed. Other transport and business errors return without replay, and stale-token refresh remains limited to once across all attempts of one operation. The SDK policy and Agentix policy both enforce owner and mention rules. When any channel starts without configured owners, its adapter accepts only `/claim <code>` as an enrollment operation from unknown private-chat senders (Slack also accepts the legacy `/agentix /claim <code>` payload). Slack synchronizes a claim-only menu when its owner list is empty, then replaces it with the normal catalog only after successful owner persistence. A failed post-claim synchronization keeps the owner and is retried at the next startup.

The local `agentix client claim` request asks `serve` to replace its single pending claim with a random code and Unix expiry held only in memory. The same registry is injected into the selected Telegram, Feishu, or Slack adapter. A successful private-chat match atomically persists the sender's numeric Telegram user ID, Feishu `open_id`, or Slack user ID before enabling it in memory and consumes the claim. Expired or mismatched codes do not change authorization. The code, hash, and expiry are never persisted, so service restart invalidates every pending claim. Running multiple transports requires separate Agentix config/state instances.

Channels receive a generic `CommandMenu` made of command name, description, and contextual metadata. Telegram maps it to a chat-scoped native menu, while Feishu maps it to an editable command card. Slack maintains an editable Block Kit command message. All adapters add the attached-session marker to contextual entries; the core does not know about platform-specific scopes, colors, cards, or emoji.

Action callbacks retain the source `MessageRef`. Once the core validates and consumes the opaque token, it asks the originating channel to disable that message's action group before executing the operation. Telegram removes the inline keyboard. Feishu retains only live actionable views in an in-memory cache and edits the consumed card with disabled buttons. Feishu command-card callbacks carry slash commands rather than one-time action tokens, so the menu remains reusable. Attachment silently synchronizes native menus without posting or editing command cards; other interactive menu updates edit the card in place. Failure to update controls is logged but does not roll back or duplicate the validated upstream action.

## 8. Persistence

SQLite stores bindings, binding epochs, processed IM event state, active turn-message checkpoints, and the pending-interaction schema. Processed events use `processing`, `completed`, `failed`, and `uncertain` states. Explicit delivery failures release a claim so the same channel event ID can be retried; startup reclaims work left in `processing` by an abrupt process crash. Bounded worker cancellation fences an interrupted request as `uncertain` because its remote outcome may be unknown, and startup never automatically replays that state. Completed events remain idempotent.

Generic action payloads remain in memory by design. `ActionRegistry<T>` binds every opaque token to its conversation, owner, connection generation, binding epoch, and action group. A successful choice consumes the token and revokes its sibling choices; disconnect invalidates only actions belonging to that connection generation. A restart deliberately expires all such actions instead of replaying security-sensitive RPC responses against another process.

On Unix, SIGINT (Ctrl+C), SIGTERM, SIGHUP, SIGQUIT, SIGUSR1, SIGUSR2, and SIGALRM trigger graceful shutdown, including service-manager stops. SIGHUP exits rather than reloading configuration; use `agentix reload` for reloads. SIGQUIT exits normally without requesting a core dump, and SIGUSR1/SIGUSR2 are shutdown requests rather than diagnostic commands. Service shutdown removes its own `control.sock` and any service-managed proxy socket it owns. The on-demand proxy and native Codex daemon have independent lifetimes. SIGKILL and SIGSTOP cannot be caught; synchronous crashes and forced termination cannot guarantee cleanup. Other signals retain their existing behavior, including child-process notifications, terminal resize, and job control.

On graceful shutdown, the engine checkpoints SQLite, invalidates transient actions, clears legacy controls from persisted turn messages, switches bound conversations to detached menus, and sends the offline notification to each known authorized private chat. At startup, the engine restores bindings for all conversation types and sends the online notice once per private chat. Successful attachments reconstruct the in-memory routing indexes and extended menus. Rejected stale attachments are deleted and remain detached. Temporarily unavailable agents do not prevent service startup: their durable bindings and turn checkpoints are retained, and the startup notice reports that Agentix is waiting for the agent. The control listener can then accept extension reconnects; the resume event reconciles missed completion from native history without replaying prompts. The engine then restores in-progress turn buffers and message references for retained bindings and updates each original IM message. Completion continues editing that same message and deletes the checkpoint.

## 9. Failure behavior

- Completed or concurrently processing IM event: return success without executing again.
- Failed IM delivery: retain the event ID in a retryable state and execute it again on redelivery. Preparation failures, including conversation-owner persistence, also release the claim before any backend execution.
- Missing/stale action: reject without upstream side effects.
- Agent RPC rejection: log and return a channel-level request failure.
- Binding menu/notification failure: preserve the already committed binding and log the failed effect.
- Turn IM send/edit failure: preserve the turn buffer so a later final update still has full content. Backend completion clears active-turn routing before the final IM edit, so a failed edit cannot steer subsequent input into the finished turn.
- Accepted queued prompt: confirmation-card failure is logged without making the input retryable; redelivery cannot enqueue the accepted prompt again. `/queue` can inspect the backend queue.
- Lagged broadcast receiver: log the dropped count; completed history remains recoverable from the backend.
- Rejected saved-session attachment during restore: remove the stale binding, retain detached controls, and report the failure; do not route messages to that session.

## 10. Test architecture

The workspace uses four complementary test layers:

| Layer | Coverage |
| --- | --- |
| Pure protocol and model tests | JSON decoding, command parsing, rendering, binding rules, and process/rmux mapping |
| Adapter integration tests | Mock Telegram Bot API, mock Feishu OpenAPI/WebSocket, mock Slack Web API/Socket Mode, mock rmux protocol daemon, native bridge subprocess fixtures, process-level CLI, configuration, and focused Codex UDS behavior |
| Core orchestration tests | durable attachment, routing, queues, menus, turn rendering, approvals, plan input, shutdown, restart, deadline, and retry semantics |
| Stateful Codex integration tests | real WebSocket-over-UDS handshake, the complete Agentix-used RPC/event subset, and full Telegram/Feishu/Slack-to-`Engine`-to-Codex scenarios |

The Codex integration fixture is an in-process mock app-server under `crates/agentix-codex/tests/support/`. Its wire shapes follow the Codex CLI 0.153.0 generated schema for the subset consumed by Agentix. It owns mutable thread, turn, queue, model, reasoning, and goal state; records RPC results, notifications, server requests, and client responses; supports cursor pagination and deterministic RPC failure injection; emits lifecycle, queue, tool, approval, user-input, and externally resolved interaction events; and accepts replacement connections.

The integration suite exercises the client RPC methods used by Agentix. It verifies required protocol fields, session and turn lifecycle, history pagination and fallback, queued prompts, every attached-session command, command and file approvals, plan-style user input, status and tool events, reconnect/resubscribe, and complete Telegram/Feishu/Slack-to-engine-to-Codex round trips. Agentix control tests exercise Unix and TCP socket lifecycle, malformed and oversized requests, and process-level client requests without allowing the client to contact the mock Codex socket directly. Service tests cover durable reattachment across restarts, offline notification, retained bindings, control-listener orchestration, and separate shared five-second deadlines for shutdown notifications and channel-task cleanup. CLI diagnostics verify runtime file logging, local timestamps, ANSI-free files, rotation, and bounded retention. The fixtures are hermetic: they do not depend on a developer's Codex installation, daemon state, session files, or network.

Core message-center tests verify FIFO admission within a conversation across clones, independent conversations and inbound delivery, backpressure, cancellation, and failure release. Adapter regressions hold real mock HTTP responses to prove cross-conversation isolation, including Feishu menus, and verify concurrent token refresh. Repeated 429 responses cannot let later operations in the same conversation overtake its head; cancelled requests retain cross-conversation cooldowns. Telegram chat pacing and inbound actions remain independent of another chat’s waits.

The Telegram fixture implements the Bot API methods used by the adapter and records requests while serving queued polling updates and injected failures. It verifies bot discovery, menus, owner filtering and claiming, callback acknowledgement, send/edit payloads, MarkdownV2, and inline-keyboard cleanup. The Feishu fixture implements the consumed token, bot, message, and WebSocket endpoints. It issues rotating tenant credentials, sends official SDK protobuf frames, and verifies inbound message/card-action delivery, frame acknowledgements, interactive cards, updates, authorization, owner claiming, and API error mapping. Invalid-token coverage exercises every Agentix-owned Feishu OpenAPI call site: sends, card edits, action cleanup, both command-menu mutations, reply lookup, and claim responses. Separate cases prove retry exhaustion, no retry for unrelated API errors, and no business-request replay when refreshing the token itself fails. CLI integration tests launch the compiled binary against a mock Agentix control endpoint, including terminal-only claim generation, while native Pi/OMP bridge fixtures run in original Node host processes; the retained legacy Pi RPC library has separate subprocess tests.

Multiplexer tests cover shared validation and matching, core navigation through a fake runtime port, typed rmux protocol packets and a real isolated tmux server. `AGENTIX_TEST_TMUX=1` enables tmux creation, splitting, launch-argument preservation and Claude terminal-delivery tests; CI runs them on Linux and macOS.

CI runs the full workspace suite on Linux and macOS. Windows checks the whole workspace and runs the native TCP control tests plus the task library, taskix, and plugin tests; it does not run the full workspace test suite. `agentix-codex` exposes a clear unsupported-transport result on Windows because Codex app-server integration currently requires WebSocket over a Unix-domain socket.

Focused scripted UDS tests remain useful for malformed, missing, or version-specific response shapes. The stateful mock is used when correctness depends on a sequence of operations and the state created by earlier requests.

## 11. Task coordination

`agentix-task` owns an independent SQLite database, task leases, dependency validation, audit events, and read-only document projection. `taskix` and the optional Engine task-board integration share this library. Task action buttons reuse the existing ActionRegistry scope and add task revisions and lease fencing. For each task-board notification, the Engine checks the event session, then the associated Job’s follow-up and original sessions. For the first session with an authorized destination, the Engine prefers its active topic binding, then its existing topics, then its active or saved flat-chat binding. If none has a usable destination, the Engine uses authorized Agentix direct chats. Notifications show the title of the session used for routing, or the first resolved session for direct-chat fallback. A missing title falls back to the short session ID. Events without a resolved session omit the field. For IM-originated updates it limits delivery to the requesting owner. Future Agent Team tooling owns shared Job context externally. Obsidian projects are listed in a native `Dashboard.base` table; Markdown output uses `Dashboard.md`. `Board.md` is the project note and embeds native Bases Kanban views (Obsidian 1.14 or newer); Job documents display dependencies and seven Task states in clickable Mermaid graphs. Projections remain logically read-only and never import task-state edits. See [Task board](https://github.com/tenfyzhong/agentix/wiki/Taskix) for the full API and recovery boundaries, and the [integration coverage map](integration-coverage.md) for executable checks.

### Claude Code plugin

The `agentix-bridge@agentix` Claude plugin owns an MCP subprocess that reuses `BridgeTransport` and connects to the shared control socket. Exec-form lifecycle hooks supply process-scoped identity and completion events through private files. `ClaudeSession` delegates prompt submission to a delivery interface. `TerminalDelivery` resolves a rmux/tmux adapter through auto detection or Bridge registration configuration, then checks the original pane and submits literal text; matching `UserPromptSubmit` hooks acknowledge delivery and completion hooks report replies. `ChannelDelivery` remains an explicit alternative. `BridgeAdapter` provides Rust-side routing using the unchanged bridge protocol. Capabilities expose prompt, history, status, and uncertain-delivery recovery; unsupported native controls stay hidden. Only Channel mode advertises Channel capabilities, instructions, and acknowledgement/reply tools to Claude. The mailbox uses filesystem notifications plus a one-second fallback scan and removes events only after handling succeeds. `ClaudeStateStore` loads the existing JSON checkpoint and appends changed turns/receipts to JSONL, avoiding a full-history rewrite on each event. Partial journal tails are repaired on load; complete corrupt records fail explicitly. See [Claude Code](host-protocol.md#protocol-and-lifecycle) and the [architecture review](native-bridge-review.md).

The completed four-point optimization and its acceptance evidence are recorded in [Architecture optimization review](architecture-review.md).

## Slack transport boundary

`ChannelKind` owns platform identity and display names and is reused by configuration. `ChannelAdapter`, `InboundEnvelope`, `OutboundView`, and `MessageCenter` remain the shared application contracts. String-based owner persistence uses the domain `OwnerClaimer` port, shared by Feishu and Slack. Slack protocol details stay in `agentix-slack`: event normalization, rendering, Web API requests, and Socket Mode lifecycle are separate modules.

Slack conversations encode `team:channel[:thread_ts]`; Slack timestamps remain strings as message IDs. The core and SQLite treat these as opaque identities. The authenticated workspace from `auth.test` and owner allowlist gate text, edits, slash commands, and actions. The bounded Socket Mode queue keeps ACK handling independent of outbound requests and engine work.

Codex asynchronous questions carried by `agentMessage.questions` on `item/completed` are projected as separate user-input interactions while preserving the ordinary item-completion event. Their internal object identity separates them from real RPC request IDs. IM answers are sent as ordinary follow-up text through `turn/start`, matching the CLI editor semantics, rather than as JSON-RPC responses. This explicit answer path is allowed for an observed CLI session without lifting the general read-only request guard. The proxy deduplicates observed questions and records successful IM answers; the CLI's local question-editor state is not remotely cleared.

## Taskix discussion storage and attachment

Host capture and Job ownership are separate operations. Capture stores visible messages under stable session/turn/message identities in SQLite; it cannot select the latest Job. The read-only discussion helper proposes a selection using configured Jev, or defers to the agent when context is incomplete, uncertain, oversized, or unavailable. Job creation, follow-up, and explicit attachment validate the selection and target guards inside the same transaction as the lifecycle write. A conflicting selection rolls back the entire write.

Unbound capture does not deserialize a previous Job or acquire an Obsidian output lock. Identical bound capture also skips Job loading and projection. These paths do not repair unrelated pending projections; ordinary document-producing writes or `taskix sync` perform that recovery. Changed bound capture reads only the current turn body and one later-turn message identity as an ordering anchor. It does not replay all bound source bodies. Indexed metadata queries serve the pending-turn list without deserializing message bodies.

Conversation merging indexes existing message identities, computes insertion anchors in one reverse pass, and assembles inserted batches once. This avoids repeated history searches and vector shifts while preserving late replies, session-scoped identities, and follow-up prompt adoption. Merging is linear in the existing history plus incoming batch size; changing a bound Job still serializes its full stored Job and regenerates its document, so this is not constant-time end-to-end capture. Bound source copies remain available for subsequent updates and are deleted transactionally with their Job. Unassigned copies expire after 30 days of session inactivity.

The bounded Jev request contains original messages rather than summaries. Exceeding its context budget triggers explicit agent fallback; it never silently truncates evidence to obtain a selection. See [integration coverage](integration-coverage.md#discussion-attachment-and-scaling) for reproducible checks and measurement boundaries.

## Taskix service

`taskix serve` holds the task store open and accepts bounded local requests scoped
to a configuration file. The CLI and plugins send command arguments, working
directory and ownership guards without changing the service process directory.
Write responses contain the committed result and sequence. A maintenance loop
publishes durable pending document generations and runs lease and event work.
Explicit recovery can access local storage via the CLI's `--offline` mode.
Decision evaluation is bounded separately and owns its credentials inside the
service. Launch the binary and plugins from the same build.

## Project memory service

`agentix-task` captures immutable conversation revisions and an outbox alongside
task state. The independent `agentix-memory` crate owns evidence, memory versions,
FTS/vector retrieval, durable workers, API adapters and read-only projections.
Neither library depends on the other. `taskix serve` composes them using
an explicit source adapter, while `agentix-core` and host plugins keep capture
outside internal memory model conversations.

```mermaid
flowchart LR
    Host[Host hooks and Agentix events] --> TaskDB[(tasks.sqlite3 outbox)]
    TaskDB --> Intake[Receipt ingestion and recovery validation]
    Intake --> MemoryDB[(memory.sqlite3)]
    MemoryDB --> Workers[Fair extraction and per-project consolidation/review]
    Workers <--> Models[Independent API models]
    Workers --> MemoryDB
    MemoryDB <--> API[Private local IPC and bounded retrieval]
    API --> Host
    MemoryDB --> Notes[Read-only Obsidian memory notes]
```

Queries have independent concurrency limits. Provider calls hold no database
transaction. Source acknowledgements follow durable receipt/work persistence;
recovery replays acknowledged inputs from a newer task snapshot using a durable
ordered checkpoint, never the maximum stored source sequence. Context packets
are prepared independently of delivery; receiving hosts own cross-turn deduplication.
A separate
configuration snapshot governs each model loop. See the [memory design](taskix-memory-design.md),
[operating guide](https://github.com/tenfyzhong/agentix/wiki/Taskix-Memory) and [dual-database backup protocol](https://github.com/tenfyzhong/agentix/wiki/Backup-and-Recovery).

### OpenCode TUI and server plugins

OpenCode 2.0.32+ joins the shared native bridge through a TUI plugin. The original
process supplies its PID and client identity. Native Promise SDK calls and events
provide streaming, history, controls, permissions and forms. A separate server
plugin hosts Taskix routing and tools; the Bridge needs no server companion.
Both are dependency-free native `{ id, setup(context) }` plugins.

Native tagged user/assistant/compaction/idle history and delivered inbox IDs replace
synthetic part stamps and heuristic compaction aliases. The canonical contract in
`plugins/shared/opencode-turns.mjs` generates self-contained copies for both
packages; `node scripts/generate-opencode-turns.mjs --check` guards drift. Prompt
preparation/admission does not replace active Taskix ownership; native delivery
activates it. Execution terminal events settle promoted turns; an assistant step
error alone does not. Taskix saves
minimal active identity/context in native plugin storage for compaction/restart
recovery. Delivery queues and receipts stay in an Agentix sidecar journal.

The v2 Agentix bridge protocol adds interaction events and a reply operation;
existing host registrations remain compatible. OpenCode's own major version is
separate from that wire version. The tested host baseline is 2.0.32; earlier patches
are rejected and later API changes need compatibility testing. See
[OpenCode protocol](host-protocol.md#opencode) for lifecycle and capability limits.

OpenCode metadata/alias caches target 4,096 entries with active identity pinning.
The part-text cache has independent bounds of 8,192 entries / 8 MiB; active text
is not pinned against eviction. History reads fetch at most twenty pages of 200 native
messages within a five-second total deadline. Queued remote work is limited to
128 prompts / 8 MiB, with 256 KiB per prompt. The sidecar checkpoints after
4,096 delta records or 1 MiB of deltas. Hot receipts retain at most 2,048 entries /
1 MiB except pinned active work; older full receipts are archived on disk under hashed IDs and
looked up lazily for exact deduplication. The archive intentionally grows with
distinct deliveries. These are working-set limits, not a session-lifetime quota.

Taskix retains at most 64 inactive native-session wrappers by LRU. Idle wrappers
stop lease timers and refresh ownership from context; wrappers with active owned
leases renew them and are not evicted to meet the idle limit. See
[performance](performance.md#opencode-working-set-and-taskix-overhead) for measured
latency and write-cost tradeoffs.

Session-incarnation fences reject stale asynchronous history, interaction replay
and route results. Bridge filtering excludes foreign sessions and unused tool
payloads before queueing. Selected-session event count remains uncapped during
bounded SDK waits, so cache limits are not an end-to-end memory ceiling.

Taskix dispatch has a sixteen-job global limit and four-job per-session limit,
with native-stream backpressure and ordered work within each session. It pins
wrappers with active work, leases or dispatcher work. Retryable activation retains
native source identity; cleanup preserves continuation context without recording
a completed reply. The event pool bounds queued plugin work, not native history
or external provider memory.

### Rex terminal adapter

`agentix-rex` implements the multiplexer port using the Rex CLI against a verified local Unix socket. Shared `TerminalControl` snapshots and guarded input operations in `agentix-multiplexer` keep Codex composer and interaction parsing independent of tmux command syntax. Agent adapters do not depend on concrete terminal crates. The Node bridge exposes the same semantic operations through its Rex adapter for Claude and OMP native terminal control. See [Rex multiplexer](rex-multiplexer.md) for discovery and validation boundaries.
