# Session Lifecycle and Message Flows

This document describes the implemented Codex, Pi, OMP, Claude Code, and OpenCode paths in
this source tree. The diagrams distinguish native session lifetime, IM attachment,
and turn lifetime: completing a turn does not exit its session, and detaching an
IM conversation does not terminate the native process.

See [Architecture](architecture.md) for component boundaries and
[Host protocol](host-protocol.md) for the native Bridge wire contract.

## Shared IM coordination

Engine routes backend-qualified session IDs to the appropriate adapter.
SessionService manages saved bindings and recovery; TurnCoordinator merges live
and historical content into turn buffers. Backend capabilities determine available
commands and actions. A running Codex, Pi, OMP, or OpenCode turn can expose Stop; Claude does
not advertise remote stop. Reasoning visibility follows the configured display
policy and the content actually supplied by the backend.

Native command metadata is synchronized only when the channel declares
`supports_command_menu_sync`. Telegram opts in; Feishu and Slack skip both the
no-op sync and the backend capability queries needed to construct its menu.
Explicitly requested menu cards still use the normal capability-filtered menu.
Custom adapters implementing `sync_command_menu` must opt in to receive these
updates. In flat chats that need a command card, native resume publishes the
reattachment notice before requesting capabilities for the card.

Menu construction and publication use owned workers, serialized per conversation.
The operation waits at most 50 ms for a fast menu; slower work continues without
holding the session operation queue. Each conversation retains only its latest
pending menu, and newer requests cancel obsolete read-only capability discovery.
An already-started IM publication is allowed to finish before the latest menu is
published, preventing an older request from overwriting a newer menu. Even channels
without native menu sync correct an outstanding explicit menu after a binding change.
There are at most 128 active conversation workers; excess new-conversation menu
requests are skipped with a warning. Workers are shared across configuration reloads
and aborted on runtime shutdown or when their final owner is dropped. These bounds
cover menu work, not the total network latency of other IM messages.

Detached-session unsubscribe requests also have a 50 ms fast path. Slow remote
cleanup remains owned in the background, so detach feedback and attachment to a
different session do not wait for its acknowledgement. Reattaching the same session
announces the transition and waits for its outstanding unsubscribe before requesting
a new subscription; this prevents old cleanup from cancelling the new subscription.
Saved-binding restoration observes the same ordering. Cleanup workers are shared
across reloads and aborted during shutdown. At most 128 sessions can have cleanup
in flight; excess best-effort requests retain the remote subscription and log a warning.
The IM runtime releases the conversation lane while this cleanup is pending. Cleanup
completion schedules a reattachment through the normal conversation/session reservations;
it does not poll. Cancellation, a newer attachment, a changed binding epoch, and shutdown
invalidate stale completions. Up to 128 conversations can await reattachment. Input sent
during this transition uses the existing bounded input queue and its delivery receipts:
it is sent after the requested binding succeeds, or marked unsent if that request is
cancelled or fails. `/stop` cancels input waiting for reattachment while allowing the
connection to recover, so later input can still be sent. This queue is owned across
configuration reloads, not persisted as a
reattachment across process restarts. Direct callers of `handle_inbound` and saved-binding
restoration retain synchronous subscription ordering.

Initial IM subscriptions and their first history read use the same owned completion
path, with a 50 ms fast path. A slower request announces that connection is in
progress and releases the conversation lane. Input waits for the requested binding;
`/cancel`, detach, another attachment, exit, and `/new` revoke obsolete intent.
A later attachment from another conversation takes precedence over an earlier
pending request. Completions check the request ID, binding epoch, and backend
generation before committing. Cancelled requests finish remote preparation before
unused subscriptions are cleaned up, preserving the order with later subscriptions.
At most 128 preparations can be retained. Up to 32 recent turns received during
preparation are coalesced by turn and item ID and merged into the initial history,
including input, reasoning and completion status. This avoids dropping content
between subscription and binding without replaying overlapping deltas twice.
Preparation and its input queue survive reload; shutdown aborts their workers.
The budget bounds backend preparation waiting in the dispatcher, not IM display
latency or provider response time.


For IM input sent to an idle session, an acknowledgement taking more than 100 ms
triggers a `Sending…` card containing the input. Once the backend supplies a turn
ID, the same card becomes the live turn card with the supported actions. A failed
or uncertain acknowledgement finalizes the pending card accordingly; the display
deadline never cancels or resends the input. Channel delivery still contributes
its own latency.

The production dispatcher gives the pending input card a 50 ms posting budget.
If posting takes longer, an owned task continues the same channel request while
the session lane is released. Card completion returns through the conversation
and session reservations. Received output is accumulated until the card ID is
available, then the same card is updated to the latest turn state. A late card
cannot restore actions in a detached or exited session. Exit preserves the last
available output for the pending card, and shutdown fences already admitted card
completions. Waiting for a card ID does not consume the channel update interval,
so the first visible output after reattachment is not delayed by an invisible
render. If the progress card fails, accumulated output is still eligible for
normal turn delivery.

A separate owned task continues the original backend request; its acknowledgement
returns as dispatch work that reacquires the conversation and session reservations.
Early turn events reuse the input card, and a late acknowledgement preserves
already completed output. Up to 32 unacknowledged starts and 32 pending card
postings are owned concurrently; additional starts retain the synchronous path instead of dropping or resending a
request already in flight. Each session accepts up to 16 local follow-up inputs
while awaiting delivery. Follow-ups retain the original binding epoch and backend
generation, remain ordered across runtime admission, and are cancelled if the
conversation switches or the user stops the turn. A Stop received before the turn
ID is available is applied when a start event or acknowledgement supplies it.
Shutdown fences unresolved deliveries, including follow-ups already admitted to
the dispatcher. The synchronous `handle_inbound` API retains its await-until-result
contract; runtime callers use `execute_work` and drain pending prompt work.

Local follow-up receipts have owned channel workers, so posting or updating a
`Queued` receipt does not hold the session dispatcher. A watch channel coalesces
receipt changes to `Sending`, `Sent`, failed, unconfirmed, or cancelled states.
Stop, a committed binding change, displacement, and session exit publish the
cancellation state before backend acknowledgement; a receipt
whose initial send finishes later then applies that latest state to the same
message. Shutdown aborts receipt workers. At most 512 receipt workers can be
retained; admission rejects additional follow-ups before taking ownership when
that limit is reached. Failed edits to a known receipt receive two retries with
100 ms and 200 ms delays, using the newest state on each attempt. An initial send
failure leaves the worker waiting for a subsequent state change; it does not
automatically repeat an ambiguous post. These receipts do not grant turn actions.

Switching or detaching revokes the old Stop action before editing its card. That
visual cleanup has a 250 ms budget per card so a stalled edit cannot indefinitely
hold session navigation. If the edit fails or times out, the old button may remain
visible, but its token is invalid and cannot stop either session.

```mermaid
flowchart TD
    IM["IM input or action"] --> CORE["Validate owner, binding, capability and action scope"]
    CORE --> ADAPTER["Route to the selected backend adapter"]
    ADAPTER --> HOST["Execute in the original native session"]
    HOST --> EVENT["Backend publishes AgentEvent"]
    EVENT --> ROUTE{"Event and attachment"}
    ROUTE -->|Attached turn| BUFFER["Merge input, reasoning, tools, answer and status"]
    ROUTE -->|Unattached completion and Background enabled| BG["Snapshot completion and admit bounded optional work"]
    BUFFER --> CARD["Render or update IM message"]
    BG --> CARD
    CARD --> ACTION["Expose only supported, valid actions"]
```

Background/draining completion snapshots reserve the existing card revision before
local archival. Archival and draining cleanup release a permit for the bounded
background coordinator; a dropped permit cancels optional delivery. History reads
and notifications then run outside the Engine dispatch lane. Loading/final writes
share a logical card writer with live output and action disabling. Rejected edits
preserve the visible Attach token; unknown remote edits retire the old physical
message before replacement. See [background completions](background-completions.md)
for budgets, cancellation, reload behavior and guarantee boundaries.

Saved bindings are restored at service startup. Temporarily unavailable sessions
remain eligible for recovery. Reconnection invalidates obsolete action scopes;
history reconciliation restores content rather than replaying uncertain mutations.
A lost response after a mutating request was dispatched does not authorize an
automatic retry.

Missing input history is recovered outside the session event dispatch lane. An
immediately available result is merged before rendering; a pending read does not
hold back received output or Stop actions. Reads are deduplicated by session and
turn, with at most eight active reads. Completion wakes the runtime and is applied
under the normal session/conversation reservation. Recovery updates the original
card, including an already archived completed turn, without overwriting newer
native input. Binding epochs and adapter generations fence stale results; session
exit cancels its reads, and runtime shutdown stops new recovery requests. This
path adds no periodic polling.

For a confirmed session exit, local bindings/actions are invalidated and the exit
notice is sent before old cards are finalized. Card finalization shares a one-second
budget. Completed, failed, and interrupted turns retain their status; only running
or unknown turns are changed to interrupted. Native replacement events take the
session-switch path so an old-session exit does not discard the replacement.

Telegram, Feishu, and Slack deliver observed exit and resume notices in saved
session topics. Each topic retains its original identifier and history. The service
sends its own startup and shutdown notices only to authorized private chats.

## Codex

### Discovery, attachment, exit, and resume

The `serve` path uses the Proxy registry. Successful non-ephemeral
`thread/start`, `thread/resume`, and `thread/fork` responses establish ownership
between a client connection and a session. Broadcast notifications and failed
responses do not establish ownership. Multiple connections can own the same
session. Agentix's own upstream subscription does not establish terminal ownership.

```mermaid
flowchart TD
    CONNECT["Native client connects through Proxy"] --> REGISTER["Successful start, resume or fork registers ownership"]
    REGISTER --> LIVE["Session is discoverable"]
    LIVE --> TOPIC["Watch saved topic lifecycle without attaching"]
    LIVE --> ATTACH["IM attaches to session"]
    ATTACH --> RESULT{"Upstream attachment result"}
    RESULT -->|Subscribed| DIRECT["Direct event subscription"]
    RESULT -->|Another active writer| OBSERVE["Read-only observation"]
    RESULT -->|Initializing or one-second budget exhausted| PENDING["Keep provisional attachment"]
    PENDING -->|Relevant notification or recovery wake| RECOVER["Retry subscription and recover missed first-turn content"]
    RECOVER --> DIRECT
    RECOVER --> OBSERVE
    DIRECT --> WATCH["Track native ownership independently of content reads"]
    OBSERVE --> WATCH
    TOPIC --> WATCH
    WATCH -->|Client connection closes| REMOVE["Remove that connection's ownership and switch candidate"]
    REMOVE --> OWNERS{"Any remaining native owner?"}
    OWNERS -->|Yes| WATCH
    OWNERS -->|No| EXIT["Emit SessionExited without waiting for history or unsubscribe RPC"]
    EXIT --> NOTICE["Send an exit reply to each saved topic"]
    EXIT --> DETACH["Suspend any saved IM attachment and finalize old cards"]
    EXIT --> SAVED["Track the session for a later resume"]
    SAVED -->|Native resume registers it again| RETURN["Send a resume reply to each saved topic"]
    RETURN -->|Saved attachment| ATTACH
```

An empty session can be registered before its rollout/history is materialized.
Provisional attachment preserves interest in it; recovery captures input and output
that arrived before a usable subscription. Optional title lookup runs in an owned
background task with a one-second budget. Attach, resume, startup restoration and
background completion feedback use available metadata without waiting for this
read. Concurrent callers share one list request; completed metadata populates the
cache for subsequent views. Until then, labels fall back to the session ID. Dropping
the session service cancels a pending read.

EOF, transport errors, completed connection closure, and Proxy shutdown release
ownership. Exit does not wait for the peer PID to disappear. A silent network
partition is not an observed connection closure: there is no proactive heartbeat
that guarantees a detection deadline.

### Native `/new` versus Ctrl-D

```mermaid
flowchart TD
    UNSUB["Old thread unsubscribe succeeds"] --> CANDIDATE["Remove ownership and retain a replacement candidate"]
    CANDIDATE --> NEXT{"What happens next?"}
    NEXT -->|Connection closes, including Ctrl-D| CLOSE["Discard candidate immediately"]
    CLOSE --> EXIT["Normal exit processing; no new-session wait"]
    NEXT -->|Matching fresh start on the same connection| PAIR["Confirm native replacement"]
    PAIR --> EVENTS["Emit SwitchStarted then SessionReplaced"]
    EVENTS --> BIND["Attach IM to replacement session"]
    NEXT -->|Connection stays open without replacement| EXPIRE["Expire candidate after at most two minutes"]
    EXPIRE --> EXIT
    IMNEW["Explicit IM /new"] --> WAIT["Start switch and queue incoming messages"]
    WAIT -->|Replacement becomes ready| BIND
    WAIT -->|30-second deadline expires| CANCEL["Cancel switch and report timeout"]
```

The native correlation also handles a fresh start arriving before unsubscribe.
Unsubscribe alone does not emit a switch notice because Ctrl-D can use the same
RPC. Candidates are local to an open connection and never cross disconnection.
The two-minute candidate deadline and the 30-second IM switch deadline serve
different purposes.

An IM-initiated Codex `/new` can first open a checkout picker in the original
terminal. Agentix forwards its Current checkout and New worktree options to IM
without selecting a default. Human decision time does not consume the replacement
startup deadline. An explicit choice revalidates the original client and picker
before submitting that option; `/cancel` dismisses the picker and cancels the
handoff. Detached or already answered choices are invalidated.

The configured service uses the shared [terminal interaction observer](terminal-interactions.md)
for this picker and other native dialogs across Codex, Pi, OMP, and Claude Code.
Recognition does not depend on `/new` or checkout option text. Unknown recognizable
dialogs stay visible in IM for local handling; they do not receive speculative input.

### Attached and background messages

Lifecycle, attached-content recovery, and background completion reads run in
separate tasks. Content notifications do not wake lifecycle processing.

```mermaid
flowchart TD
    SERVER["App-server produces turn and item notifications"] --> SUB["Direct subscription receives full events"]
    SUB --> EVENTS["Normalized AgentEvent"]
    SERVER --> PROXY["Proxy extracts session routing hint"]
    PROXY --> KIND{"Consumer"}
    KIND -->|Attached observer or pending recovery| DIRTY["Mark only that session dirty"]
    DIRTY --> MERGE["Coalesce notifications; one read in flight per session"]
    MERGE --> READ["Read history snapshot"]
    READ --> DIFF["Compare state and recover input, reasoning, tools and answer"]
    DIFF --> EVENTS
    KIND -->|Background enabled| FILTER{"Completion or registration/departure reconciliation?"}
    FILTER -->|No| SKIP["No background history read"]
    FILTER -->|Yes| EXCLUDE["Exclude attached sessions before querying"]
    EXCLUDE --> HISTORY["Read relevant completion history and deduplicate turns"]
    HISTORY --> EVENTS
    EVENTS --> CORE["Shared IM coordination and rendering"]
```

The observer path uses notifications as a reason to read, not as a direct copy of
each text delta into IM. Ordinary content reads have a 100ms minimum spacing.
Notifications received while waiting are merged into the read's version; changes
received during a read cause a follow-up. Initial recovery and resumed-session
recovery bypass that spacing. Unrelated content notifications do not trigger
unrelated session RPCs; registration, local configuration, and reconnect wakes
can still require broader reconciliation.

Background processing reads newly registered/departed sessions and sessions with
completion notifications, plus an initial reconciliation when enabled. It skips
attached sessions before issuing requests. History prefers `thread/turns/list`,
with `thread/read(includeTurns=true)` as a compatibility fallback.

The legacy direct client API has no Proxy notification source and retains its
10-second polling interval. The Proxy path has no periodic content/history poll
while idle. The 100ms spacing is not an end-to-end IM latency guarantee: RPC,
render scheduling, and channel delivery add their own latency.

## Shared native Bridge lifecycle

Pi, OMP, and OpenCode load an extension in the original process. OpenCode uses delivered inbox IDs and tagged history for turn identity; its Taskix server plugin is separate. Claude loads an MCP child
that uses the same Bridge transport. All connect outward to Agentix's local
control endpoint. BridgeHub is the authoritative live connection registry;
listing sessions does not scan all native history files. A second live instance
claiming the same backend/session is rejected.

```mermaid
flowchart TD
    HOST["Loaded native integration obtains session identity"] --> CONNECT["BridgeTransport connects to Agentix control endpoint"]
    CONNECT --> REGISTER["Register backend, session, instance and metadata"]
    REGISTER --> HUB["BridgeHub validates and owns the live connection"]
    HUB --> RESUME["Publish availability or signal resume after a confirmed exit"]
    RESUME --> ATTACH["Attach verifies live connection; history is fetched separately"]
    ATTACH --> EVENTS["Stream sequenced events from the native integration"]
    EVENTS -->|Transport loss| OFFLINE["Remove registration and publish Offline status"]
    OFFLINE --> RETRY["Active Bridge retries connection after one second"]
    RETRY --> CONNECT
    EVENTS -->|Explicit native shutdown event| EXIT["Publish SessionExited and close Bridge"]
    EXIT --> STOP["Disable reconnect for the closed integration"]
```

Offline status on socket loss is distinct from an explicit native exit. An
integration that remains loaded retries even if Agentix starts later. No loaded
Bridge means no such automatic discovery. Detaching IM does not close the Bridge.

Frames carry an instance and sequence number. Stale/duplicate frames are ignored;
a sequence gap or invalid session identity closes the connection for recovery.
Live events are not buffered by the transport while disconnected; native history
and persisted receipts provide recovery data after registration.

## Pi

Pi's lifecycle comes from `session_start`, `session_before_switch`,
`session_switch`, and `session_shutdown`. A new-session switch pauses the remote
queue, records the previous session ID, and emits `SessionSwitchStarted`. The new
registration carries the previous ID and stable client ID, allowing BridgeHub to
emit `SessionReplaced` followed by `SessionResumed`. Other session switches do not
claim a native `/new` replacement.

```mermaid
flowchart TD
    START["Pi session_start"] --> OPEN["Load native branch and durable queue; open Bridge"]
    OPEN --> INPUT["Terminal input or IM prompt through sendUserMessage"]
    INPUT --> USER["message_start publishes user input and turn start"]
    USER --> UPDATE["text_delta, thinking_end and tool events"]
    UPDATE --> IM["Bridge events update IM turn buffer"]
    IM --> SETTLED["agent_settled finalizes turn and advances queue"]
    OPEN -->|Native new-session switch| SWITCH["Pause queue and register replacement identity"]
    OPEN -->|IM /new when supported| CMD["Abort if busy; invoke registered /agentix-new command"]
    CMD --> NEW["Command context calls newSession"]
    NEW --> SWITCH
    SWITCH --> OPEN
    OPEN -->|session_shutdown| EXIT["SessionExited; close transport and stop reconnect"]
```

Pi completes a turn on `agent_settled`, not merely `agent_end`. This avoids ending
the IM turn before host continuation has settled. Assistant text is streamed;
reasoning is published on `thinking_end`, and tool start/end events update items.
History projects the current native branch and saved associations. Queue mutations
and delivery receipts are persisted in native custom entries; the queue pumps when
the host is idle and after settled completion.

## OMP

OMP uses the same Bridge lifecycle, event conversion, native-history projection,
and durable queue as Pi. Its host adapter selects different completion and
new-session operations.

```mermaid
flowchart TD
    START["OMP session_start or session_switch"] --> OPEN["Restore session and queue; register Bridge identity"]
    OPEN --> INPUT["Terminal input or IM prompt through native host API"]
    INPUT --> STREAM["User message, text, reasoning and tool events update IM"]
    STREAM --> END{"agent_end is terminal?"}
    END -->|willContinue is true or isTerminal is false| STREAM
    END -->|Yes| FINISH["Finalize turn and advance idle queue"]
    OPEN -->|IM /new when supported| CHECK["Resolve original tmux pane and check foreground/editor"]
    CHECK --> ABORT["Abort active work if needed and wait for idle"]
    ABORT --> NEW["Submit literal /new in original terminal"]
    NEW --> SWITCH["Host switch events register the replacement"]
    SWITCH --> OPEN
    OPEN -->|session_shutdown| EXIT["SessionExited; close Bridge"]
```

OMP finalizes on `agent_end` only when `willContinue` is not true and `isTerminal`
is not false. Remote `/new` is advertised only with the required terminal/editor
support. NativeSessionControl verifies the original foreground pane, requires an
empty editor, and uses the fixed `/new` command. Its busy-stop wait checks every
50ms for up to 30 seconds; this is a command-local wait, not session discovery
polling. Remote Stop and metadata/history/queue reads can bypass a pending
extension command.

## Claude Code

Claude's MCP child obtains identity from exec-form hooks through a private mailbox.
Filesystem notifications trigger consumption, with a one-second fallback scan.
The child registers a Bridge only after a SessionStart identity is available.
State uses a checkpoint and incremental journal; transcript history supplies
content recovery. Each session caches its latest transcript turn and UUID deduplication
state. On completion it compares the bounded raw tail with the previous bytes and
parses only newly appended complete records. Rewrites, truncation, session changes,
and a moving 16MiB window rebuild the projection; callers receive independent
snapshots. The full-history startup reader remains stateless.

### Lifecycle and replacement

```mermaid
flowchart TD
    START["Claude SessionStart hook writes identity"] --> MAIL["Mailbox watcher or fallback scan"]
    MAIL --> SESSION["Create ClaudeSession and load persisted/transcript state"]
    SESSION --> REGISTER["MCP child registers Bridge identity"]
    REGISTER --> ATTACH["Session is discoverable and attachable"]
    ATTACH -->|SessionEnd hook| END["Finish active turn as interrupted and publish SessionExited"]
    END --> CLOSE["Close Bridge"]
    ATTACH -->|Bridge transport loss| OFFLINE["Offline status; active transport retries registration"]
    OFFLINE --> REGISTER
    ATTACH -->|Native clear or supported IM /new| CLEAR["Run /clear and observe clear lifecycle hooks"]
    CLEAR --> PREVIOUS["Carry previous session ID into new SessionStart identity"]
    PREVIOUS --> REPLACE["Register replacement; publish replacement and resume events"]
    REPLACE --> ATTACH
```

A `SessionEnd` with reason `clear` also emits a switch-start event. A subsequent
`SessionStart` with source `clear` records the previous identity for replacement
correlation. MCP stdin EOF or process shutdown closes the transport; an abrupt
loss may be observed only as Offline if no SessionEnd hook was delivered.

Remote `/new` is available only when the terminal delivery integration supplies
native new-session control (including the tmux requirement). It submits `/clear`
to the original pane after foreground/readiness checks and stopping active work.
Channel mode does not advertise this terminal control.

### Input, completion, and IM output

```mermaid
flowchart TD
    IM["IM prompt"] --> RECEIPT["Create pending delivery receipt"]
    RECEIPT --> MODE{"Delivery mode"}
    MODE -->|Terminal| TYPE["Submit literal prompt to original rmux/tmux/Rex pane"]
    TYPE --> HOOK["Matching UserPromptSubmit acknowledges receipt"]
    MODE -->|Channel| CHANNEL["Send MCP Channel notification"]
    CHANNEL --> ACK["Claude calls agentix_acknowledge"]
    HOOK --> BEGIN["Publish turn start and user input"]
    ACK --> BEGIN
    NATIVE["Native terminal UserPromptSubmit"] --> BEGIN
    BEGIN --> WORK["Claude executes the turn"]
    WORK -->|Channel reply tool| REPLY["Publish answer item; turn remains active"]
    WORK -->|Stop, StopFailure or SessionEnd hook| COMPLETE["Read matching transcript items and finalize status"]
    REPLY --> COMPLETE
    COMPLETE --> EVENTS["Publish final answer and TurnCompleted"]
    EVENTS --> CARD["Bridge and Core update IM"]
```

The standard hook path does not stream every token. It publishes input at prompt
submission, then imports matching transcript reasoning/tools and final content
when a completion hook is processed. `Stop` completes the turn, `StopFailure`
fails it, and `SessionEnd` interrupts an active turn. A Channel reply can publish
answer text earlier but does not itself complete the turn.

Claude advertises prompt, history, status, and uncertain-delivery recovery controls;
it does not advertise remote Stop, steer, or a FIFO submission queue. A pending
receipt guards concurrent prompt delivery. Acknowledgment loss can produce an
uncertain result, which must not be automatically resent.

## OpenCode

OpenCode 2.0.32+ registers the original TUI process and native session through
BridgeTransport. A process-scoped client identity survives session replacement;
each session incarnation has a fresh instance. Its 250 ms route check reads local
reactive state only. SDK history reads happen on attachment/reconciliation or
explicit history requests, and completed-turn finalization, rather than periodic
idle-history polling.

```mermaid
flowchart TD
    TUI["TUI ready / active native route"] --> REGISTER["Register original PID, client and session"]
    REGISTER --> PROMPT["Terminal or IM native prompt"]
    PROMPT --> ID["Delivered native inbox/user identity"]
    ID --> STREAM["Native step / text / tool events"]
    STREAM --> ASK["Permission or question request"]
    ASK --> ANSWER["IM reply or original TUI resolution"]
    ANSWER --> STREAM
    STREAM --> IDLE["Native execution terminal / idle marker"]
    IDLE --> QUEUE["Finish receipt; deliver next queued prompt if unpaused"]
    REGISTER --> NEW["IM /new: abort, create, navigate"]
    NEW --> REPLACE["Register replacement with predecessor and same client"]
    REGISTER --> LOSS["Transport or process loss: Offline"]
    LOSS --> RECOVER["Reconnect / native resume: reconcile history and pending requests"]
    RECOVER --> REGISTER
```

Permissions preserve native `once`, `always`, and `reject` decisions. Questions
preserve multiple selection and explicit custom-input restrictions; answering
locally resolves the IM controls. Service restart invalidates old action tokens
and replays still-pending requests through a newly registered bridge. `/new`
links the replacement only for that client; ordinary resume carries no handoff.

Native compaction entries are separate tagged messages and do not create user
turns. Queue admission does not activate a Taskix discussion: native inbox
delivery does. Real user IDs remain distinct even for identical text or attachments.
One busy execution may include several promoted or steered users; its terminal
event settles them together. Model/tool step completion or an assistant step error is not a turn boundary.
An unfinished execution can survive native process exit for resume. Minimal
Taskix ownership/context persists in native plugin storage when compaction omits
old users from the model context.

The sidecar saves queue/delivery state independently of OpenCode storage. A
process killed during delivery resumes with a paused, uncertain receipt and
retains queued work. It does not automatically submit the uncertain prompt again;
explicit queue inspection/clearing is required. Disk receipt archives retain
exact retry deduplication while in-memory caches and delta journals are bounded.
See [host protocol](host-protocol.md#opencode) for limits and recovery details.

## Timing and behavior comparison

| Mechanism | Codex Proxy | Pi | OMP | Claude | OpenCode |
| --- | --- | --- | --- | --- | --- |
| Live discovery source | Successful native RPC ownership | Bridge registration | Bridge registration | Hook identity plus Bridge registration | TUI route plus Bridge registration |
| Ordinary message updates | Direct events or targeted history reads | Native text/tool events | Native text/tool events | Prompt/completion hooks; optional Channel reply | Native message/part/tool events |
| Completion boundary | App-server turn completion | `agent_settled` | Terminal `agent_end` | `Stop`, `StopFailure`, or `SessionEnd` | Native session idle; compaction replay remains one user turn |
| Idle history polling | None | None | None | No periodic transcript read; mailbox fallback scan remains | None; local route check every 250 ms |
| Content read spacing | 100ms for ordinary observer reads | Not applicable | Not applicable | Not applicable | On demand; bounded paged SDK reads |
| Bridge reconnect retry | Not applicable to Codex transport | 1 second | 1 second | 1 second while active | 1 second while loaded |
| Native exit signal | Last ownership removed after closure | `session_shutdown` | `session_shutdown` | `SessionEnd`; abrupt transport loss reports Offline | Native deletion; abrupt process loss reports Offline |
| Remote Stop | Supported | Supported | Supported | Not advertised | Supported |
| Remote new-session operation | Native/session-switch orchestration | Registered command calling `newSession` | Restricted terminal `/new` | Restricted terminal `/clear` when supported | SDK abort/create/route navigation |

Shared explicit IM session switches have a 30-second replacement startup deadline,
excluding a pending Codex checkout decision in IM. Codex native
replacement candidates have a separate two-minute deadline while their connection
remains open. Bridge registration has a three-second connection/handshake deadline;
graceful Bridge close allows up to 100ms to flush. These values bound individual
operations, not total user-visible latency.

## Implementation references

- Codex: [client and monitors](../crates/agentix-codex/src/client.rs),
  [ownership registry](../crates/agentix-codex/src/registry.rs),
  [background completion reads](../crates/agentix-codex/src/client/background.rs).
- Shared native integration: [BridgeHub](../crates/agentix-bridge/src/bridge_hub.rs),
  [adapter and connection](../crates/agentix-bridge/src/bridge.rs),
  [Node transport](../plugins/agentix-bridge/transport.mjs).
- Pi and OMP: [extension runtime](../plugins/agentix-bridge/runtime.mjs),
  [host differences](../plugins/agentix-bridge/host.mjs),
  [native session projection](../plugins/agentix-bridge/session.mjs),
  [terminal new-session control](../plugins/agentix-bridge/new-session.mjs).
- OpenCode: [TUI runtime](../plugins/agentix-bridge/opencode/runtime.mjs),
  [native turn contract](../plugins/shared/opencode-turns.mjs),
  [Taskix server](../plugins/taskix-manager/opencode/runtime.mjs), and
  [setup and controls](https://github.com/tenfyzhong/agentix/wiki/OpenCode).
- Claude: [MCP server lifecycle](../plugins/agentix-bridge/claude/server.mjs),
  [hook mailbox](../plugins/agentix-bridge/claude/mailbox.mjs),
  [session and receipts](../plugins/agentix-bridge/claude/session.mjs),
  [setup and supported operations](https://github.com/tenfyzhong/agentix/wiki/Claude-Code).
- Shared IM behavior: [session switching](../crates/agentix-core/src/engine/session_switch.rs),
  [turn and exit handling](../crates/agentix-core/src/engine/turn_flows.rs).

### Terminal card timing

Live turn elapsed time freezes when the turn first completes, fails, or is
interrupted. Exit cleanup, repeated completion events, and `/last` reuse that
duration, including after the turn leaves the hot buffer and is restored from
the temporary cache. Historical turns with no observed start time do not invent
a duration.
