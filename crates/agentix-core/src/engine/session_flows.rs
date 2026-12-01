//! IM session commands: coordinate session services and presentation.
use super::{
    ActionButton, ActionStyle, AgentCommand, AgentError, AttachOutcome, ConversationRef,
    DeliveryClass, Engine, EngineError, HistoryPage, HistoryPresentation, Instant, OutboundView,
    ParsedInput, PendingSessionInput, SessionCommand, SessionCommandChoice, SessionId, TurnBuffer,
    TurnStatus, UiAction, Uuid, ViewStatus, display_workspace, history_views, markdown_quote,
    session_display_label, session_status_label,
};

const SESSION_COMMAND_HELP: &[(&str, &str)] = &[
    (
        "/new",
        "Start a new session in the original client and follow it automatically.",
    ),
    (
        "/fast [on|off]",
        "Show or change fast mode for subsequent turns.",
    ),
    (
        "/clear [name]",
        "Start a fresh session, optionally with a name.",
    ),
    ("/exit", "Exit the agent in the original client."),
    ("/diff", "Show workspace changes."),
    ("/rename <name>", "Change the current session name."),
    ("/compact", "Compact the current session context."),
    (
        "/fork",
        "Create a new session from the current conversation.",
    ),
    ("/model [id]", "Show available models or select a model."),
    ("/reasoning [effort]", "Show or change reasoning effort."),
    ("/skills", "List skills available to the agent."),
    (
        "/plan [prompt|off]",
        "Enter plan mode with an optional prompt, or leave plan mode.",
    ),
    (
        "/goal [objective|pause|resume|clear]",
        "Show, set, pause, resume, or clear the session goal.",
    ),
    ("/review", "Start a review of workspace changes."),
    ("/status", "Show session settings and usage."),
    ("/mcp", "Show MCP server status."),
];

impl Engine {
    pub(super) async fn steer_current(
        &self,
        conversation: &ConversationRef,
        text: &str,
    ) -> Result<(), EngineError> {
        let session = self.current_session(conversation).await?;
        if self.agent.session_access(&session).await.can_write() {
            let turn = self.turns.active_turn(&session).await.ok_or_else(|| {
                EngineError::InvalidInput(
                    "No active turn; send an ordinary message instead.".into(),
                )
            })?;
            self.operations.send(&session, text, Some(&turn)).await?;
        } else {
            self.show_read_only_notice(conversation).await?;
        }
        Ok(())
    }

    pub(super) async fn show_help(
        &self,
        conversation: &ConversationRef,
    ) -> Result<(), EngineError> {
        let body = self.available_commands(conversation).await?;
        self.send_view(conversation, &OutboundView::text("Agentix commands", body))
            .await?;
        Ok(())
    }

    pub(super) async fn show_invalid_command(
        &self,
        conversation: &ConversationRef,
        error: &str,
    ) -> Result<(), EngineError> {
        let commands = self.available_commands(conversation).await?;
        self.send_view(
            conversation,
            &OutboundView {
                sections: Vec::new(),
                title: "Invalid command".into(),
                subtitle: None,
                body: format!("**Error:** {error}\n\n**Available commands**\n\n{commands}"),
                status: ViewStatus::Warning,
                actions: Vec::new(),
            },
        )
        .await?;
        Ok(())
    }

    #[allow(clippy::too_many_lines)] // Present both command levels and capability-specific help together.
    async fn available_commands(
        &self,
        conversation: &ConversationRef,
    ) -> Result<String, EngineError> {
        let topic_mode = self.topic_mode(conversation);
        let session = self
            .sessions
            .session_for_command_context(conversation, topic_mode)
            .await?;
        let in_session_topic =
            topic_mode && conversation.topic_parts().is_some() && session.is_some();
        let read_only = if let Some(session) = &session {
            !self.agent.session_access(session).await.can_write()
        } else {
            false
        };
        let workspace_command = format!("/{} [backend]", self.multiplexer_kind);
        let mut commands = vec![
            ("/help", "Show available commands and their purpose."),
            (
                "/sessions [backend]",
                "List existing sessions, optionally filtered by backend.",
            ),
            (
                "/attach <thread-id>",
                "Connect this conversation to an existing session.",
            ),
            ("/cancel", "Cancel the pending command input."),
        ];
        if self.multiplexer_enabled {
            commands.insert(
                2,
                (
                    workspace_command.as_str(),
                    "Browse terminal sessions and create or attach an agent session.",
                ),
            );
        }
        let mut secondary_commands = Vec::new();
        if in_session_topic {
            commands.clear();
            secondary_commands.push(("/cancel", "Cancel the pending command input."));
        }
        if self.tasks.backend.is_some() {
            let project_commands = if in_session_topic {
                &mut secondary_commands
            } else {
                commands.push((
                    "/dashboard",
                    "Browse projects; click a project to open its board.",
                ));
                &mut commands
            };
            project_commands.extend([
                (
                    "/issues [STATUS] [--milestone ID]",
                    "Browse Project issues; choose a Project when unattached.",
                ),
                (
                    "/issue <id> | new -title \"Title\" [-type <type>] [description]",
                    "Create, read, edit, execute or accept an Issue. Optional -type: feature, bug, enhancement, documentation, question or refactor. Place -type before or after the description; use -- before literal text. Example: /issue new -title \"Login fails\" Details -type bug.",
                ),
                ("/milestones", "Browse Project milestones and their Issues."),
            ]);
        }
        if session.is_some() {
            if super::supports_session_inspection_commands(conversation.channel, topic_mode) {
                secondary_commands.extend([
                    (
                        "/current",
                        "Show the session attached to this conversation.",
                    ),
                    (
                        "/last",
                        "Show the latest turn again, including its live controls.",
                    ),
                ]);
            }
            secondary_commands.extend([
                (
                    "/history [recent|older|newer]",
                    "Browse the attached session history.",
                ),
                ("/detach", "Disconnect this conversation from its session."),
            ]);
            if !read_only {
                secondary_commands.extend([
                    (
                        "/queue [resume|clear]",
                        "Show, resume, or clear queued prompts.",
                    ),
                    ("/stop", "Interrupt the active turn."),
                    (
                        "/steer <text>",
                        "Steer the active turn with additional instructions.",
                    ),
                ]);
                if self.agent.capabilities().session_control {
                    secondary_commands.extend_from_slice(SESSION_COMMAND_HELP);
                }
            }
            if self.tasks.backend.is_some() {
                secondary_commands.extend([
                    ("/board", "Current session's task board"),
                    ("/jobs", "Current session's jobs"),
                    (
                        "/tasks [job-id]",
                        "List tasks for the current session or a job.",
                    ),
                    ("/task <id>", "Read a task and its Markdown details."),
                ]);
            }
        }
        if topic_mode {
            commands.retain(|(usage, _)| !usage.starts_with("/attach "));
            secondary_commands.retain(|(usage, _)| *usage != "/detach");
        }
        let mut lines = Vec::new();
        for (heading, group) in [
            ("First-level commands", commands),
            ("Second-level commands", secondary_commands),
        ] {
            self.append_command_help(&mut lines, heading, group, session.as_ref())
                .await;
        }
        if read_only {
            lines.push("\nThis session is connected read-only.".into());
        }
        Ok(lines.join("\n"))
    }

    async fn append_command_help(
        &self,
        lines: &mut Vec<String>,
        heading: &str,
        mut group: Vec<(&str, &str)>,
        session: Option<&SessionId>,
    ) {
        if group.is_empty() {
            return;
        }
        group.sort_unstable_by_key(|(usage, _)| *usage);
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.push(format!("**{heading}**"));
        for (usage, description) in group {
            let name = usage
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .trim_start_matches('/');
            if let Some(session) = session
                && matches!(
                    crate::parse_input(&format!("/{name}")),
                    Ok(ParsedInput::Command(AgentCommand::Session(_)))
                )
                && name != "exit"
                && !self.agent.supports_command(session, name).await
            {
                continue;
            }
            lines.push(format!("**{usage}** — {description}"));
        }
    }

    pub(super) async fn show_sessions(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
    ) -> Result<(), EngineError> {
        self.show_sessions_filtered(conversation, owner_id, None)
            .await
    }

    #[allow(clippy::too_many_lines)] // The picker shares one action group across the platform-specific cards.
    pub(super) async fn show_sessions_filtered(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        kind: Option<crate::AgentKind>,
    ) -> Result<(), EngineError> {
        let title_revision = self.sessions.title_revision();
        let mut page = self
            .sessions
            .filtered_sessions(self.agent.as_ref(), kind)
            .await?;
        let current_session = self.sessions.current(conversation).await;
        let mut body = String::new();
        let mut sections = Vec::new();
        let mut actions = Vec::new();
        let mut telegram_cards = Vec::new();
        let picker_messages = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let action_group = Uuid::new_v4().simple().to_string();
        let topic_picker = super::workspace_picker::Picker::default();
        let topic_mode = self.topic_mode(conversation);
        for (index, session) in page.iter_mut().enumerate() {
            self.sessions
                .remember_session_summary(session, title_revision)
                .await;
            let title = format!(
                "{} · {}",
                self.agent.session_display_name(&session.id),
                session_display_label(session)
            );
            let is_current = current_session.as_ref() == Some(&session.id);
            let (status_icon, status_label) = session_status_label(&session.status);
            if !body.is_empty() {
                body.push_str("\n\n");
            }
            let location = session_picker_location(session);
            let telegram_card = (conversation.channel == crate::ChannelKind::Telegram).then(|| {
                telegram_session_card(
                    session,
                    self.agent.session_display_name(&session.id),
                    &location,
                    is_current,
                )
            });
            let item = markdown_quote(&format!(
                "**{} · {title}**\n{status_icon} **Status:** {status_label}\n{location}",
                index + 1,
            ));
            body.push_str(&item);
            let action = if topic_mode {
                self.topic_picker_button(conversation, owner_id, &session.id, &topic_picker)
                    .await?
            } else {
                let token = if is_current {
                    format!("disabled-{}", Uuid::new_v4().simple())
                } else {
                    let action = if telegram_card.is_some() {
                        UiAction::AttachFromPicker {
                            session_id: session.id.clone(),
                            messages: picker_messages.clone(),
                        }
                    } else {
                        UiAction::Attach(session.id.clone())
                    };
                    self.issue_action(conversation, owner_id, &action_group, action)
                        .await
                };
                ActionButton {
                    url: None,
                    label: if is_current { "Attached" } else { "Attach" }.into(),
                    token,
                    style: ActionStyle::Default,
                    disabled: is_current,
                }
            };
            let action_tokens = vec![action.token.clone()];
            if let Some(mut card) = telegram_card {
                if topic_mode || !is_current {
                    card.actions.push(action.clone());
                }
                telegram_cards.push(card);
            }
            actions.push(action);
            sections.push(agentix_domain::ViewSection {
                title: String::new(),
                body: item,
                collapsible: false,
                expanded: None,
                action_tokens,
            });
        }
        let view = OutboundView {
            sections,
            title: format!("Existing {} sessions", self.agent.display_name()),
            subtitle: None,
            body,
            status: ViewStatus::Info,
            actions,
        };
        if !telegram_cards.is_empty() {
            if topic_mode {
                for card in &telegram_cards {
                    self.send_picker_view(conversation, &topic_picker, card)
                        .await?;
                }
            } else {
                self.send_telegram_picker(conversation, telegram_cards, &picker_messages)
                    .await?;
            }
        } else if topic_mode {
            self.send_picker_view(conversation, &topic_picker, &view)
                .await?;
        } else {
            self.send_view(conversation, &view).await?;
        }
        self.sessions
            .schedule_listed_topic_titles(&page, topic_mode.then_some(conversation))
            .await;
        Ok(())
    }

    async fn send_telegram_picker(
        &self,
        conversation: &ConversationRef,
        cards: Vec<OutboundView>,
        messages: &tokio::sync::Mutex<Vec<crate::MessageRef>>,
    ) -> Result<(), EngineError> {
        for card in cards {
            let message = self.send_view(conversation, &card).await?;
            if !card.actions.is_empty() {
                messages.lock().await.push(message);
            }
        }
        Ok(())
    }

    pub(super) async fn topic_for_session(
        &self,
        conversation: &ConversationRef,
        owner: &str,
        session: &SessionId,
    ) -> Result<ConversationRef, EngineError> {
        if !self.topic_mode(conversation) {
            return Ok(conversation.clone());
        }
        let label = self.sessions.topic_title(session).await;
        let topic = self
            .sessions
            .ensure_topic(
                self.agent.as_ref(),
                self.channel(conversation.channel)?.as_ref(),
                conversation,
                session,
                &label,
            )
            .await?;
        match self
            .send_view(
                &topic,
                &OutboundView::text(label, "Reply in this topic to continue."),
            )
            .await
        {
            Ok(_) => {}
            Err(EngineError::Channel(crate::ChannelError::TopicsUnsupported)) => {
                return Ok(topic.topic_parts().expect("session topic has a root").0);
            }
            Err(error) => return Err(error),
        }
        self.state.save_conversation_owner(&topic, owner).await?;
        self.interactions
            .owners
            .lock()
            .await
            .insert(topic.clone(), owner.into());
        Ok(topic)
    }

    pub(super) async fn prepare_topic_input(
        &self,
        conversation: &ConversationRef,
        owner: &str,
    ) -> Result<bool, EngineError> {
        let Some((parent, root)) = conversation.topic_parts() else {
            self.send_view(
                conversation,
                &OutboundView::text(
                    "Session topics",
                    "Open a session with /sessions and reply inside its topic.",
                ),
            )
            .await?;
            return Ok(false);
        };
        if self.state.topic_exited(&parent, root).await? {
            self.send_view(
                conversation,
                &OutboundView::text(
                    "Session exited",
                    "Resume this session in its agent to continue.",
                ),
            )
            .await?;
            return Ok(false);
        }
        if self.sessions.current(conversation).await.is_some() {
            return Ok(true);
        }
        let Some(session) = self.state.topic_session(&parent, root).await? else {
            self.send_view(
                conversation,
                &OutboundView::text("Session topics", "Choose a session with /sessions."),
            )
            .await?;
            return Ok(false);
        };
        if self
            .sessions
            .bound_conversation(&session)
            .await
            .is_some_and(|chat| chat != parent)
            || self
                .sessions
                .cleanup
                .attachment_conversations(&session)
                .iter()
                .any(|chat| chat != conversation)
        {
            let mut view = OutboundView::text(
                "Session controlled in another chat",
                "Take control here, then resend your input.",
            );
            let mut button = self.attach_action(conversation, owner, &session).await;
            button.label = "Take control".into();
            view.actions.push(button);
            self.send_view(conversation, &view).await?;
            return Ok(false);
        }
        self.attach_with_delivery(conversation, owner, session.clone(), false)
            .await?;
        Ok(self.sessions.current(conversation).await.as_ref() == Some(&session))
    }

    pub(super) async fn attach(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        session_id: SessionId,
    ) -> Result<(), EngineError> {
        self.attach_with_delivery(conversation, owner_id, session_id, true)
            .await
    }

    async fn attach_with_delivery(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        session_id: SessionId,
        deferred: bool,
    ) -> Result<(), EngineError> {
        self.cancel_reattachment(conversation);
        let session_id = self.agent.canonical_session(&session_id).await?;
        self.cancel_session_attachments(&session_id);
        self.interactions
            .terminal_inputs
            .lock()
            .await
            .remove(conversation);
        self.cancel_session_switch(conversation).await?;
        let already_attached = self
            .sessions
            .bindings
            .lock()
            .await
            .current_session(conversation)
            .is_some_and(|current| current == &session_id);
        if already_attached {
            let card_title = self.session_card_title(conversation, &session_id).await;
            self.send_view(
                conversation,
                &OutboundView::text(card_title, "This session is already attached."),
            )
            .await?;
            self.show_queued_questions(conversation, &session_id)
                .await?;
            return Ok(());
        }
        if self
            .defer_subscription_cleanup(conversation, &session_id, owner_id, deferred)
            .await?
        {
            return Ok(());
        }
        if deferred && super::pending_prompts::Delivery::current().is_some() {
            return self
                .begin_attachment(conversation, owner_id, session_id)
                .await;
        }
        if let Err(error) = self.agent.attach(&session_id).await {
            return self
                .show_attach_failure(conversation, owner_id, &session_id, &error)
                .await;
        }
        let history = {
            let title = self
                .sessions
                .cache_session_summary(self.agent.clone(), &session_id);
            let history = self.operations.history(&session_id, None, 1);
            tokio::pin!(title, history);
            // Use a ready title, but never hold attachment feedback for metadata.
            tokio::select! {
                biased;
                () = &mut title => history.await,
                result = &mut history => result,
            }
        };
        let history = match history {
            Ok(history) => history,
            Err(error) => {
                if self
                    .sessions
                    .bound_conversation(&session_id)
                    .await
                    .is_none()
                {
                    self.sessions
                        .cleanup
                        .enqueue(self.agent.clone(), &session_id)
                        .await;
                }
                return self
                    .show_attach_failure(conversation, owner_id, &session_id, &error)
                    .await;
            }
        };
        self.finish_attachment(conversation, &session_id, &history)
            .await
    }

    pub(super) async fn finish_attachment(
        &self,
        conversation: &ConversationRef,
        session_id: &SessionId,
        history: &HistoryPage,
    ) -> Result<(), EngineError> {
        self.sessions
            .remember_history_cursors(conversation, history)
            .await;
        let old = self
            .sessions
            .bindings
            .lock()
            .await
            .current_session(conversation)
            .cloned();
        let old_active = if let Some(old_session) = &old {
            self.turns.active.lock().await.contains_key(old_session)
        } else {
            false
        };
        self.bind_subscribed_session(conversation, session_id, old_active)
            .await?;
        self.send_history_views(
            conversation,
            session_id,
            history,
            HistoryPresentation::Attached,
        )
        .await?;
        self.show_queued_questions(conversation, session_id).await?;
        Box::pin(self.resume_issue_execution(conversation, session_id, false)).await?;
        Ok(())
    }

    pub(super) async fn show_attach_failure(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        session: &SessionId,
        error: &AgentError,
    ) -> Result<(), EngineError> {
        tracing::warn!(%error, %session, "failed to attach IM session");
        let mut retry = self.attach_action(conversation, owner_id, session).await;
        retry.label = "Retry attach".into();
        self.send_view(
            conversation,
            &OutboundView {
                sections: Vec::new(),
                title: format!("{} · Attach failed", self.agent.display_name()),
                subtitle: Some(session.to_string()),
                body: format!("{error}\n\nRetry below or use /sessions in the main chat to choose another session."),
                status: ViewStatus::Error,
                actions: vec![retry],
            },
        )
        .await?;
        Ok(())
    }

    pub(super) async fn show_read_only_notice(
        &self,
        conversation: &ConversationRef,
    ) -> Result<(), EngineError> {
        let session = self.current_session(conversation).await?;
        let name = self.agent.session_display_name(&session);
        let body = if matches!(
            self.agent.session_access(&session).await,
            crate::SessionAccess::ReadOnly(crate::ReadOnlyReason::OwnedByOtherProcess)
        ) {
            format!(
                "This session is connected read-only because another {name} process owns it. Use /history to read its latest content, or the original {name} session to send messages and make changes."
            )
        } else {
            format!(
                "The {name} session is currently unavailable for changes. Check the original {name} terminal and reconnect."
            )
        };
        self.send_view(
            conversation,
            &OutboundView {
                sections: Vec::new(),
                title: format!("{name} · Read-only session"),
                subtitle: None,
                body,
                status: ViewStatus::Info,
                actions: Vec::new(),
            },
        )
        .await?;
        Ok(())
    }

    pub(super) async fn show_current(
        &self,
        conversation: &ConversationRef,
    ) -> Result<(), EngineError> {
        let session = self
            .sessions
            .bindings
            .lock()
            .await
            .current_session(conversation)
            .cloned()
            .ok_or(EngineError::NoCurrentSession)?;
        let active = self.turns.active.lock().await.get(&session).cloned();
        let card_title = self.session_card_title(conversation, &session).await;
        self.send_view(
            conversation,
            &OutboundView {
                sections: Vec::new(),
                title: card_title,
                subtitle: active.as_ref().map(|turn| format!("Turn {turn} · running")),
                body: active.map_or_else(
                    || "Session is idle.".into(),
                    |_| "Session is active.".into(),
                ),
                status: ViewStatus::Info,
                actions: Vec::new(),
            },
        )
        .await?;
        Ok(())
    }

    pub(super) async fn show_last(
        &self,
        conversation: &ConversationRef,
    ) -> Result<(), EngineError> {
        let session = self.current_session(conversation).await?;
        let writable = self.agent.session_access(&session).await.can_write();
        // Live buffers include output that the host has not persisted yet.
        let active = if writable {
            self.turns.active_turn(&session).await
        } else {
            None
        };
        let turn_id = if let Some(turn_id) = active {
            self.restore_cold_turn(&session, &turn_id).await?;
            turn_id
        } else {
            let history = self.operations.history(&session, None, 1).await?;
            let Some(turn) = history.turns.last() else {
                self.send_view(
                    conversation,
                    &OutboundView::text("Last message", "No conversation history yet."),
                )
                .await?;
                return Ok(());
            };
            self.restore_cold_turn(&session, &turn.id).await?;
            let key = (session.clone(), turn.id.clone());
            {
                let mut buffers = self.turns.buffers.lock().await;
                let buffer = buffers
                    .entry(key)
                    .or_insert_with(|| TurnBuffer::from_summary(turn, self.output));
                buffer.merge_summary(turn, self.output);
                buffer.set_status(turn.status.clone());
            }
            if matches!(turn.status, TurnStatus::InProgress | TurnStatus::Unknown) {
                self.record_turn_started(session.clone(), turn.id.clone())
                    .await?;
            } else {
                self.clear_session_stop_actions(&session).await?;
                self.turns.remove_active(&session).await;
            }
            turn.id.clone()
        };
        let key = (session.clone(), turn_id.clone());
        self.clear_turn_stop_action(&key).await?;
        let previous = self.turns.views.lock().await.remove(&key);
        // Sending a new card makes it visible at the bottom of the conversation;
        // subsequent deltas and completion continue updating this new message.
        if let Err(error) = self
            .render_turn(conversation, &session, &turn_id, DeliveryClass::Live, true)
            .await
        {
            if let Some(previous) = previous {
                self.turns.views.lock().await.entry(key).or_insert(previous);
            }
            return Err(error);
        }
        Ok(())
    }

    pub(super) async fn show_history(
        &self,
        conversation: &ConversationRef,
        cursor: Option<String>,
    ) -> Result<(), EngineError> {
        let session = self.current_session(conversation).await?;
        let history = self.operations.history(&session, cursor, 5).await?;
        self.sessions
            .remember_history_cursors(conversation, &history)
            .await;
        self.send_history_views(
            conversation,
            &session,
            &history,
            HistoryPresentation::History,
        )
        .await?;
        Ok(())
    }

    pub(super) async fn send_history_views(
        &self,
        conversation: &ConversationRef,
        session_id: &SessionId,
        history: &HistoryPage,
        presentation: HistoryPresentation,
    ) -> Result<(), EngineError> {
        let card_title = self.session_card_title(conversation, session_id).await;
        let mut views = history_views(
            self.agent.session_display_name(session_id),
            &card_title,
            history,
            presentation,
            self.output,
        )
        .into_iter();
        if let Some(mut overview) = views.next() {
            if matches!(presentation, HistoryPresentation::Attached)
                && !self.agent.session_access(session_id).await.can_write()
            {
                if matches!(
                    self.agent.session_access(session_id).await,
                    crate::SessionAccess::ReadOnly(crate::ReadOnlyReason::OwnedByOtherProcess)
                ) {
                    let name = self.agent.session_display_name(session_id);
                    overview.body.push_str(&format!("\n\nConnected read-only: another {name} process owns this session. Latest content is checked every 10 seconds; sending messages, stopping turns, and changing settings require the original {name} session."));
                } else {
                    overview.body.push_str(
                        "\n\nThe original terminal is currently unavailable for changes.",
                    );
                }
            }
            self.send_view(conversation, &overview).await?;
        }
        let running_turn_id = match presentation {
            HistoryPresentation::Attached => history
                .turns
                .last()
                .filter(|turn| matches!(turn.status, TurnStatus::InProgress | TurnStatus::Unknown))
                .map(|turn| turn.id.as_str()),
            HistoryPresentation::History => None,
        };
        if matches!(presentation, HistoryPresentation::Attached) && running_turn_id.is_none() {
            self.turns.remove_active(session_id).await;
        }
        for (turn, view) in history.turns.iter().zip(views) {
            if running_turn_id == Some(turn.id.as_str()) {
                self.hydrate_running_turn(conversation, session_id, turn)
                    .await?;
            } else {
                self.send_view(conversation, &view).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn detach(&self, conversation: &ConversationRef) -> Result<(), EngineError> {
        let cancelled = self.cancel_reattachment(conversation);
        if cancelled && self.sessions.current(conversation).await.is_none() {
            return self
                .send_view(
                    conversation,
                    &OutboundView::text("Agentix", "Reattachment cancelled."),
                )
                .await
                .map(|_| ());
        }
        self.interactions
            .terminal_inputs
            .lock()
            .await
            .remove(conversation);
        self.cancel_session_switch(conversation).await?;
        self.interactions
            .session_inputs
            .lock()
            .await
            .remove(conversation);
        let current = self
            .sessions
            .current(conversation)
            .await
            .ok_or(EngineError::NoCurrentSession)?;
        let active = self.turns.is_active(&current).await;
        self.clear_session_stop_actions(&current).await?;
        let session = self.sessions.commit_detach(conversation, active).await?;
        self.turns
            .pending_prompts
            .cancel_queued_conversation(conversation);
        let session_label = self.session_label(&session).await;
        if !active {
            self.sessions
                .cleanup
                .enqueue(self.agent.clone(), &session)
                .await;
        }
        self.update_command_menu_best_effort(conversation, false)
            .await;
        if let Err(error) = self
            .send_view(
                conversation,
                &OutboundView::text("Agentix", format!("Detached from {session_label}.")),
            )
            .await
        {
            tracing::warn!(%error, ?conversation, "failed to notify a detached conversation");
        }
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    pub(super) async fn run_session_command(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        command: SessionCommand,
    ) -> Result<(), EngineError> {
        let session = match self.current_session(conversation).await {
            Ok(session) => session,
            Err(EngineError::NoCurrentSession) => {
                self.send_view(
                    conversation,
                    &OutboundView {
                        sections: Vec::new(),
                        title: "Agentix · Session command".into(),
                        subtitle: Some("Not attached".into()),
                        body: "Attach a session with `/sessions` before using this command.".into(),
                        status: ViewStatus::Warning,
                        actions: Vec::new(),
                    },
                )
                .await?;
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        if !self.agent.session_access(&session).await.can_write() {
            return self.show_read_only_notice(conversation).await;
        }
        if !self
            .agent
            .session_capabilities(&session)
            .await
            .supports(command.capability())
        {
            return self
                .send_view(
                    conversation,
                    &OutboundView::text(
                        "Command unavailable",
                        "This command is not supported by the attached session.",
                    ),
                )
                .await
                .map(|_| ());
        }
        if matches!(command, SessionCommand::New) {
            return self.request_new_session(conversation, &session).await;
        }
        if matches!(command, SessionCommand::Rename(None)) {
            self.clear_reply_inputs(conversation).await;
            self.interactions.session_inputs.lock().await.insert(
                conversation.clone(),
                PendingSessionInput::Rename(session.clone()),
            );
            self.send_view(
                conversation,
                &OutboundView::text(
                    format!("{} · Rename", self.agent.session_display_name(&session)),
                    "Reply with the new session name. Use `/cancel` to stop.",
                ),
            )
            .await?;
            return Ok(());
        }
        let inline_plan_prompt = match &command {
            SessionCommand::Plan { prompt, .. } => prompt.clone(),
            _ => None,
        };
        let renamed_to = match &command {
            SessionCommand::Rename(Some(name)) => Some(name.clone()),
            _ => None,
        };
        if matches!(
            command,
            SessionCommand::Clear(_) | SessionCommand::Plan { .. }
        ) && self.turns.active_turn(&session).await.is_some()
        {
            self.send_view(
                conversation,
                &OutboundView {
                    sections: Vec::new(),
                    title: format!("{} · Command unavailable", self.agent.display_name()),
                    subtitle: Some(self.session_label(&session).await),
                    body: "Wait for the active turn to finish, or use `/stop` first.".into(),
                    status: ViewStatus::Warning,
                    actions: Vec::new(),
                },
            )
            .await?;
            return Ok(());
        }
        let Some(_session_control) = self.agent.session_control() else {
            self.send_view(
                conversation,
                &OutboundView {
                    sections: Vec::new(),
                    title: "Agentix · Session command".into(),
                    subtitle: Some("Unsupported".into()),
                    body: format!(
                        "{} does not support attached-session commands.",
                        self.agent.display_name()
                    ),
                    status: ViewStatus::Warning,
                    actions: Vec::new(),
                },
            )
            .await?;
            return Ok(());
        };
        let session_label = self.session_label(&session).await;
        let compact = matches!(command, SessionCommand::Compact);
        let result = match self.operations.command(&session, command).await {
            Ok(result) => result,
            Err(error) => {
                self.send_view(
                    conversation,
                    &OutboundView {
                        sections: Vec::new(),
                        title: format!("{} · Command failed", self.agent.display_name()),
                        subtitle: Some(session_label),
                        body: error.to_string(),
                        status: ViewStatus::Error,
                        actions: Vec::new(),
                    },
                )
                .await
                .map_err(|delivery_error| {
                    if matches!(error, AgentError::Uncertain(_)) {
                        EngineError::Agent(error)
                    } else {
                        delivery_error
                    }
                })?;
                return Ok(());
            }
        };
        if compact {
            self.tasks
                .view(self)
                .task_session_event("session.pre-compact", session.as_str())
                .await;
        }
        let mut destination = conversation.clone();
        let target_session = if let Some(replacement) = result.replacement_session {
            let replacement_id = replacement.id.clone();
            let old_active = self.turns.active.lock().await.contains_key(&session);
            self.sessions
                .cache
                .lock()
                .await
                .insert(replacement_id.clone(), replacement);
            if self.topic_mode(conversation) {
                destination = self
                    .topic_for_session(conversation, owner_id, &replacement_id)
                    .await?;
            }
            self.bind_subscribed_session(&destination, &replacement_id, old_active)
                .await
                .map_err(|error| AgentError::Uncertain(format!(
                    "Session command created {replacement_id}, but the local binding failed: {error}. Use /attach {replacement_id} after recovery."
                )))?;
            replacement_id
        } else {
            session
        };
        let conversation = &destination;
        if let Some(name) = renamed_to {
            self.sessions.set_session_title(&target_session, name).await;
        }
        if let Some(turn_id) = &result.active_turn {
            self.turns
                .active
                .lock()
                .await
                .insert(target_session.clone(), turn_id.clone());
        }
        let target_label = self.session_label(&target_session).await;
        let actions = self
            .session_command_actions(conversation, owner_id, &target_session, result.choices)
            .await;
        if let Err(error) = self
            .send_view(
                conversation,
                &OutboundView {
                    sections: Vec::new(),
                    title: result.title,
                    subtitle: Some(target_label),
                    body: result.body,
                    status: if result.active_turn.is_some() {
                        ViewStatus::Running
                    } else {
                        ViewStatus::Info
                    },
                    actions,
                },
            )
            .await
        {
            tracing::warn!(%error, session = %target_session,
                "failed to show the completed session command");
        }
        if let Some(prompt) = inline_plan_prompt {
            self.send_prompt(conversation, &prompt).await?;
        }
        Ok(())
    }

    pub(super) async fn session_command_actions(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        session_id: &SessionId,
        choices: Vec<SessionCommandChoice>,
    ) -> Vec<ActionButton> {
        let action_group = Uuid::new_v4().simple().to_string();
        let mut actions = Vec::with_capacity(choices.len());
        for choice in choices {
            let token = self
                .issue_action(
                    conversation,
                    owner_id,
                    &action_group,
                    UiAction::SessionCommand {
                        session_id: session_id.clone(),
                        command: choice.command,
                    },
                )
                .await;
            actions.push(ActionButton {
                url: None,
                disabled: false,
                label: choice.label,
                token,
                style: ActionStyle::Default,
            });
        }
        actions
    }

    pub(super) async fn bind_subscribed_session(
        &self,
        conversation: &ConversationRef,
        session_id: &SessionId,
        old_active: bool,
    ) -> Result<(), EngineError> {
        if let Some(previous) = self.sessions.current(conversation).await {
            self.clear_session_stop_actions(&previous).await?;
        }
        self.clear_session_stop_actions(session_id).await?;
        let transition = self
            .sessions
            .commit_binding(conversation, session_id, old_active)
            .await?;
        let outcome = transition.outcome;
        let persisted_previous = transition.persisted_previous;
        let live_previous = outcome.previous_session.clone();

        self.apply_binding_effects(conversation, session_id, old_active, outcome)
            .await;
        if let Some(previous) = persisted_previous
            && live_previous.as_ref() != Some(&previous)
        {
            self.sessions
                .cleanup
                .enqueue(self.agent.clone(), &previous)
                .await;
        }
        Ok(())
    }

    pub(super) async fn apply_binding_effects(
        &self,
        conversation: &ConversationRef,
        session_id: &SessionId,
        old_active: bool,
        outcome: AttachOutcome,
    ) {
        self.turns
            .pending_prompts
            .cancel_queued_conversation(conversation);
        if let Some(displaced) = &outcome.displaced_conversation {
            self.turns
                .pending_prompts
                .cancel_queued_conversation(displaced);
        }
        if let Some(previous) = outcome.previous_session
            && !old_active
        {
            self.sessions
                .cleanup
                .enqueue(self.agent.clone(), &previous)
                .await;
        }
        if let Some(displaced) = outcome.displaced_conversation {
            self.update_command_menu_best_effort(&displaced, false)
                .await;
            if conversation.topic_parts().is_none() && displaced.topic_parts().is_none() {
                let session_label = self.session_label(session_id).await;
                if let Err(error) = self
                    .send_view(
                        &displaced,
                        &OutboundView {
                            sections: Vec::new(),
                            title: format!("{} session moved", self.agent.display_name()),
                            subtitle: Some(session_label),
                            body: "This session was attached from another IM conversation.".into(),
                            status: ViewStatus::Muted,
                            actions: Vec::new(),
                        },
                    )
                    .await
                {
                    tracing::warn!(%error, ?displaced, "failed to notify a displaced conversation");
                }
            }
        }
        self.sync_command_menu_best_effort(conversation, true).await;
    }

    pub(super) async fn update_command_menu_best_effort(
        &self,
        conversation: &ConversationRef,
        attached: bool,
    ) {
        self.queue_command_menu(conversation, attached, false).await;
    }

    pub(super) async fn sync_command_menu_best_effort(
        &self,
        conversation: &ConversationRef,
        attached: bool,
    ) {
        self.queue_command_menu(conversation, attached, true).await;
    }

    pub(super) async fn stop_current(
        &self,
        conversation: &ConversationRef,
    ) -> Result<(), EngineError> {
        if let Some(request) = self.sessions.cleanup.attachment(conversation) {
            self.turns
                .pending_prompts
                .finish_reattachment(request.id, None);
            if self.sessions.current(conversation).await.is_none() {
                return self
                    .send_view(
                        conversation,
                        &OutboundView::text(
                            "Agentix · Stopped",
                            "Waiting input was cancelled. Session reattachment will continue.",
                        ),
                    )
                    .await
                    .map(|_| ());
            }
        }
        let session = self.current_session(conversation).await?;
        if !self.agent.session_access(&session).await.can_write() {
            return self.show_read_only_notice(conversation).await;
        }
        let pending_stop = self.turns.pending_prompts.request_stop(&session);
        let turn = self
            .turns
            .active_turn(&session)
            .await
            .or_else(|| self.turns.pending_prompts.observed_turn(&session));
        if pending_stop && let Some(turn) = &turn {
            self.restore_cold_turn(&session, turn).await?;
            let completed = self
                .turns
                .buffers
                .lock()
                .await
                .get(&(session.clone(), turn.clone()))
                .is_some_and(|buffer| {
                    !matches!(buffer.status, TurnStatus::InProgress | TurnStatus::Unknown)
                });
            if completed {
                self.send_view(
                    conversation,
                    &OutboundView::text(
                        "Agentix · Completed",
                        "The turn has already completed. Pending follow-up inputs were cancelled.",
                    ),
                )
                .await?;
                return Ok(());
            }
        }
        if turn.is_none() && pending_stop {
            self.send_view(
                conversation,
                &OutboundView::text(
                    "Agentix · Stopping…",
                    "The stop request will be applied as soon as the agent identifies the turn.",
                ),
            )
            .await?;
            return Ok(());
        }
        let turn =
            turn.ok_or_else(|| EngineError::InvalidInput("the current session is idle".into()))?;
        self.turns.pending_prompts.take_stop(&session);
        self.operations.stop(&session, &turn).await?;
        Ok(())
    }

    pub(super) async fn send_prompt(
        &self,
        conversation: &ConversationRef,
        prompt: &str,
    ) -> Result<(), EngineError> {
        if let Some(request) = self.sessions.cleanup.attachment(conversation)
            && self
                .queue_reattachment_prompt(conversation, &request, prompt)
                .await?
        {
            return Ok(());
        }
        let session = self.current_session(conversation).await?;
        if !self.agent.session_access(&session).await.can_write() {
            return self.show_read_only_notice(conversation).await;
        }
        if self
            .check_terminal_input(conversation, &session, Some(prompt.to_owned()))
            .await?
        {
            return Ok(());
        }
        if self
            .queue_pending_prompt(conversation, &session, prompt)
            .await?
        {
            return Ok(());
        }
        let active = self.turns.active_turn(&session).await;
        if let Some(turn) = active {
            if self
                .agent
                .session_capabilities(&session)
                .await
                .supports(crate::SessionCapability::Queue)
                && let Some(queue) = self.agent.queued_prompts()
            {
                return self
                    .queue_prompt(queue, conversation, &session, prompt)
                    .await;
            }
            let turn_id = self.operations.send(&session, prompt, Some(&turn)).await?;
            self.turns.set_active(session, turn_id).await;
            return Ok(());
        }
        let Some(turn_id) = self
            .start_prompt_with_feedback(conversation, &session, prompt)
            .await?
        else {
            return Ok(());
        };
        self.turns
            .set_active(session.clone(), turn_id.clone())
            .await;
        self.turns.buffers.lock().await.insert(
            (session.clone(), turn_id.clone()),
            TurnBuffer {
                answer_complete: false,
                final_card_delivered: false,
                user_text: prompt.to_owned(),
                agent_text: String::new(),
                output_items: Vec::new(),
                status: TurnStatus::InProgress,
                started_at: Some(Instant::now()),
                rendered_elapsed_seconds: None,
                terminal_elapsed: None,
            },
        );
        if let Err(error) = self
            .render_turn(conversation, &session, &turn_id, DeliveryClass::Live, true)
            .await
        {
            tracing::warn!(
                %error,
                session = %session,
                turn = %turn_id,
                "failed to show the initial IM working state"
            );
        }
        Ok(())
    }

    pub(super) async fn queue_prompt(
        &self,
        queue: &dyn crate::QueuedPromptPort,
        conversation: &ConversationRef,
        session: &SessionId,
        prompt: &str,
    ) -> Result<(), EngineError> {
        let client_message_id = Uuid::new_v4().to_string();
        let queued = queue
            .queue_prompt(session, prompt, &client_message_id)
            .await?;
        let position = queue
            .list_queued_prompts(session)
            .await
            .ok()
            .and_then(|prompts| prompts.iter().position(|item| item.id == queued.id))
            .map(|index| index + 1);
        if let Err(error) = self
            .send_view(
                conversation,
                &OutboundView {
                    sections: Vec::new(),
                    title: format!("{} · Queued", self.agent.display_name()),
                    subtitle: position.map(|position| format!("Position #{position}")),
                    body: format!("**👤 You**\n\n{}", markdown_quote(prompt)),
                    status: ViewStatus::Info,
                    actions: Vec::new(),
                },
            )
            .await
        {
            // The backend already accepted this prompt. A notification failure
            // must not release the inbound claim and enqueue it again on replay.
            tracing::warn!(%error, session = %session, queued_prompt = %queued.id,
                "failed to show the accepted queue entry");
        }
        Ok(())
    }

    pub(super) async fn show_queue(
        &self,
        conversation: &ConversationRef,
    ) -> Result<(), EngineError> {
        if self.show_switch_queue(conversation).await? {
            return Ok(());
        }
        let session = self.current_session(conversation).await?;
        if !self.agent.session_access(&session).await.can_write() {
            return self.show_read_only_notice(conversation).await;
        }
        let card_title = self.session_card_title(conversation, &session).await;
        let Some(queue) = self.agent.queued_prompts() else {
            self.send_view(
                conversation,
                &OutboundView::text(
                    format!("{} · Queue", self.agent.display_name()),
                    "Persistent queued prompts are not supported by this agent.",
                ),
            )
            .await?;
            return Ok(());
        };
        let prompts = queue.list_queued_prompts(&session).await?;
        let count = prompts.len();
        let mut body = if prompts.is_empty() {
            "The queue is empty.".to_owned()
        } else {
            prompts
                .iter()
                .enumerate()
                .map(|(index, prompt)| {
                    markdown_quote(&format!("**{}**\n{}", index + 1, prompt.text))
                })
                .collect::<Vec<_>>()
                .join("\n\n")
        };
        if let Some(status) = queue.queue_status(&session).await? {
            body = format!("{status}\n\n{body}");
        }
        let mut actions = Vec::new();
        if self
            .agent
            .session_capabilities(&session)
            .await
            .supports(crate::SessionCapability::QueueControl)
            && let Some(owner) = self
                .interactions
                .owners
                .lock()
                .await
                .get(conversation)
                .cloned()
        {
            let group = uuid::Uuid::new_v4().to_string();
            for (label, action) in [("Resume queue", "resume"), ("Clear queue", "clear")] {
                let token = self
                    .issue_action(
                        conversation,
                        &owner,
                        &group,
                        UiAction::QueueControl {
                            session_id: session.clone(),
                            action: action.into(),
                        },
                    )
                    .await;
                actions.push(ActionButton {
                    url: None,
                    disabled: false,
                    label: label.into(),
                    token,
                    style: ActionStyle::Default,
                });
            }
        }
        self.send_view(
            conversation,
            &OutboundView {
                sections: Vec::new(),
                title: card_title,
                subtitle: Some(format!(
                    "Queue · {count} {}",
                    if count == 1 { "message" } else { "messages" }
                )),
                body,
                status: ViewStatus::Info,
                actions,
            },
        )
        .await?;
        Ok(())
    }

    pub(super) async fn control_queue(
        &self,
        conversation: &ConversationRef,
        action: &str,
    ) -> Result<(), EngineError> {
        if self.control_switch_queue(conversation, action).await? {
            return Ok(());
        }
        let session = self.current_session(conversation).await?;
        if !self.agent.session_access(&session).await.can_write() {
            return self.show_read_only_notice(conversation).await;
        }
        let queue = self
            .agent
            .queued_prompts()
            .ok_or_else(|| EngineError::InvalidInput("Queue unavailable".into()))?;
        queue.control_queue(&session, action).await?;
        self.show_queue(conversation).await
    }

    pub(super) async fn current_session(
        &self,
        conversation: &ConversationRef,
    ) -> Result<SessionId, EngineError> {
        self.sessions
            .current(conversation)
            .await
            .ok_or(EngineError::NoCurrentSession)
    }

    pub(super) async fn session_card_title(
        &self,
        conversation: &ConversationRef,
        session: &SessionId,
    ) -> String {
        if conversation.topic_parts().is_some() {
            return self.sessions.topic_title(session).await;
        }
        let cache = self.sessions.cache.lock().await;
        super::presentation::qualified_session_title(
            self.agent.session_display_name(session),
            session,
            cache
                .get(session)
                .and_then(super::presentation::session_title),
        )
    }

    pub(super) async fn session_label(&self, session_id: &SessionId) -> String {
        self.sessions
            .cache
            .lock()
            .await
            .get(session_id)
            .map_or_else(
                || super::presentation::short_identifier(session_id.native_str()).to_owned(),
                session_display_label,
            )
    }

    pub(super) async fn attach_action(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        session_id: &SessionId,
    ) -> ActionButton {
        let action_group = Uuid::new_v4().simple().to_string();
        let token = self
            .issue_action(
                conversation,
                owner_id,
                &action_group,
                UiAction::Attach(session_id.clone()),
            )
            .await;
        ActionButton {
            url: None,
            disabled: false,
            label: "Attach".into(),
            token,
            style: ActionStyle::Primary,
        }
    }
}

fn session_picker_location(session: &crate::SessionSummary) -> String {
    let mut location = format!(
        "📁 **Workspace:** `{}`",
        display_workspace(session.cwd.as_deref())
    );
    if let Some(terminal) = &session.terminal {
        location.push_str(&format!(
            "\n🖥️ **{}** · `{}` · `{}` (`{}`) · `{}`",
            terminal.multiplexer,
            terminal.session,
            terminal.window_index,
            terminal.window_name,
            terminal.pane_index
        ));
    }
    location
}

fn telegram_session_card(
    session: &crate::SessionSummary,
    agent_name: &str,
    location: &str,
    is_current: bool,
) -> OutboundView {
    let short_id = super::short_identifier(session.id.native_str());
    let name = session
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .or_else(|| {
            session.cwd.as_deref().and_then(|cwd| {
                cwd.trim_end_matches(['/', '\\'])
                    .rsplit(['/', '\\'])
                    .next()
                    .filter(|name| !name.is_empty())
            })
        })
        .unwrap_or(short_id);
    let (status_icon, status_label) = session_status_label(&session.status);
    let mut card = OutboundView::text(
        format!("{agent_name} · {name}"),
        format!("`{short_id}` · {status_icon} {status_label}\n{location}"),
    );
    if is_current {
        card.body.push_str("\n✓ Attached");
    }
    card
}
