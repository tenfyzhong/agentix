# Agentix Product Design

## 1. Product definition

Agentix lets configured trusted owners inspect and control coding-agent sessions from IM clients while the agents continue running on the owner's machine. It is a control surface, not a hosted agent runtime: credentials, repositories, agent processes, and session logs stay local.

The first release supports:

| Area | Included | Deferred |
| --- | --- | --- |
| IM agent backends | Codex, Pi, Oh My Pi, Claude Code plugin with rmux input | Claude native stop, steering, model control, and approval relay |
| Standalone task coordination | taskix and the Codex, Claude Code, Pi, and OMP plugin | automatic team scheduling |
| IM channels | Telegram, Feishu, Slack | Discord and others |
| Session operations | discover, attach, current, detach, history, create, fork, compact | archive/delete |
| Turn operations | start, persistent Codex/Pi/OMP follow-up queues, steer, stream, stop, model and reasoning settings | sandbox configuration |
| Human input | approvals, confirmation, free text, structured multi-question input with an `Other…` path | richer native form layouts |

## 2. Core user model

An Agentix instance selects one or more distinct agent backends and exactly one IM channel. Running multiple IM transports together requires separate configuration/state instances. The same backend can have many concurrent sessions.

The core invariant is deliberately strict:

- One IM conversation has at most one current session.
- One session is current in at most one IM conversation.
- Switching while the old turn is active moves that old session into a draining state.
- A draining session receives only critical completion or interaction events; noisy stream deltas are suppressed.

This prevents two chats from steering the same session and prevents an old stream from overwriting the newly selected session's card.

## 3. Multi-session identity and display

Arrival order is never used for routing. Every normalized upstream event must carry:

```text
agent connection generation
session ID
turn ID
item ID (when applicable)
```

Agentix looks up the IM destination only by the exact session ID. Render state is keyed by `(session ID, turn ID)`, and platform message references are stored under the same key.

The visible hierarchy is:

```text
Codex · 7e52c1a9 · Parser cleanup
Turn 019d… · Working 12s     short turn label, state, and elapsed time

👤 You                       user heading
> update the parser          quoted user context

🤖 Codex                     agent heading
> Working response…          quoted Markdown agent output
```

Each turn owns a separate IM message/card that is updated in place. Live turns, attach hydration, and `/history` share the same one-message-per-turn layout, with the user input and Markdown agent response shown in separate quoted sections beneath their respective headings. Only a short turn ID and a human-readable status appear in the header. Tool execution events and tool summaries are omitted from both live cards and history views so the conversation remains concise. Approval requests remain visible because they require an owner decision. A second session therefore updates a different message, even if events arrive simultaneously. Flat-chat completion and approval cards identify their background state. Turns inside session topics use the same status and style for local and IM input.

Running turn status includes a working duration that advances every five seconds on Telegram, every second on Feishu, and every two seconds on Slack, even when no agent delta arrives. The refresh edits the existing card. Owners can interrupt supported running turns by typing `/stop` in the conversation. Outside a thread, Slack also accepts `/agentix /stop` through its command gateway. Terminal states stop refreshing and retain the final elapsed duration. Restored running turns measure elapsed time from the point Agentix observes them again.

## 4. Main flows

### Discover and attach

1. The owner sends `/sessions` to discover running sessions. In topic mode, this command is available outside individual session topics.
2. Agentix lists each running session in a numbered quote block with a title, visual status, and monospace workspace path. Paths inside the current user's Home directory use `~`; internal session IDs are hidden from the picker.
3. In Slack, Feishu, Telegram private chats, and Telegram forum supergroups, a session without a topic in the current chat shows **Create topic**. Creation opens a native Telegram topic or sends a root card on Feishu and Slack, then updates that session's button in place to **Open topic**. The client uses **Open topic** to navigate directly to the existing topic from the picker. An owner's first reply takes control and submits the input without an Attached notice or an automatic replay of the previous turn. If another chat controls the session, the owner must first select **Take control** and resend the input. Flat chats use **Attach**. Feishu and Slack also accept `/attach <id>` in flat chats.
4. Agentix subscribes upstream, atomically persists the binding, and loads only the latest turn. If it is still running, it becomes the live turn card. `/history` remains the explicit way to load older turns.
5. Transferring control between two flat conversations sends a “session moved” notice to the previous conversation.

Feishu's **Open topic** button targets the latest reply when the picker is built. Running `/sessions` again picks up newer replies. If the thread is empty or Feishu does not return a reply position, the button opens the topic without a specific reply.

### Session lifecycle notifications

Starting a session locally makes it available in `/sessions`. **Create topic** and background delivery use the same topic for a session in the current chat. Existing topics receive a status reply when Agentix observes the session exit or resume, even before an owner has replied or taken control. Agentix preserves each topic's history and updates the Feishu or Slack root card in place. Repeated events for the same status are deduplicated.

The native Telegram topic title and the Feishu or Slack root card show only the session title, such as `Design review`. Telegram title updates use the stored topic ID and the latest session name. A session without a name uses its preview or short ID until a name becomes available. Agentix edits that card in place when the name becomes available or changes. `/sessions` displays the list while Agentix checks the root cards for listed sessions with a name and an existing topic in the current chat. Agentix corrects mismatched titles in place in the background. On startup it also checks saved topics whose sessions have no active IM attachment. Feishu allows edits for 14 days after a card is sent. In a Feishu private chat, the client labels the thread window separately and its public API exposes no setting for that heading. [Feishu card updates](https://open.feishu.cn/document/server-docs/im-v1/message-card/patch) and [thread API overview](https://open.feishu.cn/document/im-v1/message/thread-introduction).

When the underlying Codex process exits, Agentix marks any visible running turn as interrupted, removes its stale controls, and temporarily detaches the controlling conversation. The desired binding remains durable. If `codex resume` starts the same session again, Agentix restores the saved subscription and IM attachment automatically. Users can request the topic command list with `/help`.

The `agentix serve` online and offline notices go only to authorized private chats.

### Background completion

With background notifications enabled, a local Codex CLI prompt appears in the Feishu session topic as soon as Agentix observes the submitted input. Creating the topic while the turn is running also retrieves that turn's prompt before resolving the topic link. Completion updates the same card. Neither operation takes control of the session.

When a turn finishes outside the currently attached session, Agentix delivers the result in its topic using the session title. Flat chats offer a one-tap Attach action. A session that is draining after a switch updates its existing turn card; another unbound session sends or updates one notification containing the completed turn's prompt and response for each authenticated conversation known to the running service. Codex subagent sessions do not generate standalone notices; parent sessions and existing attached or draining turn cards continue updating normally. The standalone notices can be disabled with `notifications.background_turns = false`; existing cards still finish in place. Replayed terminal events are deduplicated. Completion in the current session remains part of its normal turn card and does not create a second notification.

### Prompt, queue, and steer

- If the selected session is idle, ordinary text starts a new turn.
- A Telegram or Feishu reply prefixes the new prompt with the earlier visible message content. Telegram prefers a manually selected quote over the full replied-to text or caption; Feishu resolves the parent message through OpenAPI. Only that earlier content is blockquoted, the new input stays ordinary prompt text, and slash commands do not include reply context.
- Inside a session topic, `/help` lists session commands and enabled Project commands. It uses the topic's session even before the first reply takes control. Use `/sessions` in the parent chat for discovery and `/history` inside a topic for past turns.
- Unknown or malformed slash commands produce an IM warning containing the parsing error and the same command list as `/help`. They are treated as handled input rather than retryable engine failures.
- If a Codex session has an active turn, ordinary text is persisted in its app-server FIFO queue as a separate follow-up turn. Agentix immediately returns the queue position, and `/queue` reads the current ordered queue.
- The Codex CLI Tab queue is independent from the app-server queue. Neither side synchronizes or deduplicates the other. When both contain pending input, they may both submit after the active turn ends, producing back-to-back turns with no shared ordering guarantee; users should not operate both queues concurrently for one session.
- Backends without persistent queue support continue to send ordinary text through their steering operation while a turn is active.
- Codex automatically starts the next queued message after a completed or failed turn. Interrupting a turn leaves its queue paused until Codex resumes it.
- During streaming, the turn card is updated at most once every five seconds on Telegram and once per second on Feishu, and once every two seconds on Slack. Completion bypasses that refresh interval. Telegram chats and topics, Feishu topics, and Slack threads complete a live turn by updating its existing card, including retries. Turn cards inside a session topic use the session title, falling back to its preview or short ID. In flat conversations, Feishu and Slack send the full response in a fresh card at the bottom of the conversation after a bounded best-effort final update of the streaming card. Repeated completion events and late content updates reuse the final card. Telegram outbound pacing and cooldowns still apply.

### Approval and input

- Approval buttons carry only opaque, random, single-use tokens.
- Tokens are bound to conversation, owner, and one in-memory action.
- After an approval decision succeeds, the original IM view removes every decision button and shows the selected option.
- Structured input renders one question at a time with buttons for declared options and an `Other…` path for free text. After the last answer, Agentix submits the complete question-ID map and replaces the controls with a summary.
- A request resolved by another app-server client removes its IM actions and pending free-text mode, then marks it as resolved externally; the notification does not reveal the external decision or answers.
- Any backend disconnect invalidates old buttons and pending reply modes.
- Choosing `Other…` enters a reply mode for the current conversation; `/cancel` returns to that question's choices.
- Feishu callbacks are acknowledged by the SDK before the action is processed.

### Switch while running

The old session becomes draining and the new session becomes current. Old stream deltas are hidden. Its completion, failure, or urgent interaction is still delivered. In flat chats, the card has a background-session label and a terminal update adds an Attach button before Agentix unsubscribes the old session.

## 5. Channel presentation

Telegram converts agent Markdown to MarkdownV2 in bounded UTF-8 text messages, registers a native command menu, and uses two-column inline keyboards. Feishu uses shared Card JSON 2.0 documents with a status-colored header, title/subtitle, Markdown body, and callback buttons. Attachment silently synchronizes native menus without posting command cards to Feishu or Slack; users can send `/help` to view available commands. Feishu uses an editable interactive command card for other menu updates because it has no runtime API for per-conversation native bot menus. Slack uses bounded Block Kit sections and buttons, with an editable command message and app-wide slash commands synchronized through Slack CLI during adapter initialization. All presentations are generated from the same channel-neutral `OutboundView` and `CommandMenu` models.

Status colors are blue for running, orange for waiting or warning, green for success, red for error, and grey for muted information. In flat chats, Feishu uses a purple header and a grey quote container for background turns. Telegram uses a ⚫ Background marker when rendering background turns.

## 6. Security and privacy

- Default deny: only configured user IDs/open IDs are accepted.
- Groups additionally require a bot mention.
- Bot messages and unsupported message types are rejected.
- Channel credentials are stored directly in the local configuration file, which should be accessible only to its owner.
- Codex transport is Unix-domain-socket only in this release.
- IM event IDs are deduplicated durably.
- Action tokens contain no session ID, RPC ID, decision, or secret.
- Agent runtime approval and sandbox policies remain authoritative; Agentix does not weaken them.

## 7. Success criteria

- Two simultaneous sessions cannot cross-post deltas or overwrite each other's message.
- A switch during an active turn shows only critical old-session events.
- Graceful shutdown checkpoints durable bindings, clears legacy controls from saved turn messages, restores detached command menus, and sends one offline notice per authorized Agentix private chat.
- Restart sends one online notice per authorized Agentix private chat, restores still-running sessions and in-progress turn messages, and discards saved bindings whose sessions are no longer attachable.
- Transport loss and a confirmed local Codex process exit do not remove a durable binding. Manual detach, replacement by another attachment, or a rejected startup reattachment does.
- A stale, repeated, cross-chat, or cross-owner button action is rejected.
- A transport reconnect reinitializes the protocol and restores subscriptions.
