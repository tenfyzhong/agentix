//! Scoped IM actions and human reply workflows.
use super::{
    ActionButton, ActionScope, ActionStyle, ConversationRef, DeliveryClass, Engine, EngineError,
    InputProgress, InteractionDecision, InteractionKey, InteractionKind, InteractionRequest,
    MessageRef, OutboundView, PendingInteractionView, SessionId, UiAction, Uuid, Value, ViewStatus,
    completed_input_body, decision_label, input_progress_body, input_questions, input_response,
    interaction_key, json,
};

impl InputProgress {
    fn from_request(request: &InteractionRequest) -> Self {
        let questions = input_questions(request);
        Self {
            answers: vec![None; questions.len()],
            reject_rpc_id: (request.payload.get("rejectable").and_then(Value::as_bool)
                == Some(true))
            .then(|| request.rpc_id.clone()),
            questions,
            current: 0,
        }
    }
}

impl Engine {
    pub(super) async fn clear_reply_inputs(&self, conversation: &ConversationRef) {
        self.cancel_directory_draft(conversation).await;
        self.tasks.take_input(conversation).await;
        self.tasks.take_issue_input(conversation).await;
        self.interactions.take_session_input(conversation).await;
        self.interactions.take_reply_mode(conversation).await;
    }

    pub(super) async fn cancel_pending_reply(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
    ) -> Result<(), EngineError> {
        self.cancel_reattachment(conversation);
        self.cancel_checkout_choices(conversation).await?;
        if let Some(session) = self
            .interactions
            .terminal_inputs
            .lock()
            .await
            .remove(conversation)
        {
            self.cancel_terminal_queue(conversation, &session).await?;
            self.interactions.actions.lock().await.retain(|a| !matches!(a, UiAction::TerminalInput { session_id, .. } if session_id == &session));
        }
        self.tasks.take_input(conversation).await;
        self.tasks.take_issue_input(conversation).await;
        self.tasks
            .issue_executions
            .lock()
            .await
            .remove(conversation);
        self.interactions.take_session_input(conversation).await;
        if let Some(interaction) = self.interactions.take_reply_mode(conversation).await {
            self.show_input_question(conversation, owner_id, &interaction)
                .await?;
        }
        self.send_view(
            conversation,
            &OutboundView::text("Agentix", "Pending reply cancelled."),
        )
        .await?;
        Ok(())
    }

    async fn cancel_checkout_choices(
        &self,
        conversation: &ConversationRef,
    ) -> Result<(), EngineError> {
        let keys = self
            .interactions
            .pending
            .lock()
            .await
            .iter()
            .filter(|(_, pending)| {
                pending.message.conversation == *conversation
                    && (pending.session_switch_client.is_some() || pending.terminal_cancelable)
            })
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        for key in keys {
            let pending = self.interactions.pending.lock().await.remove(&key);
            if let Some(pending) = pending {
                self.revoke_action_group(&pending.action_group).await;
                let result = self
                    .agent
                    .resolve_interaction(InteractionDecision {
                        rpc_id: pending.rpc_id.clone(),
                        response: json!({"decision":"cancel"}),
                    })
                    .await;
                if pending.session_switch_client.is_some() {
                    self.cancel_session_switch(conversation).await?;
                }
                self.show_local_approval_resolution(conversation, pending, "cancel")
                    .await?;
                if let Err(error) = result {
                    self.send_view(
                        conversation,
                        &OutboundView::text("Terminal cancellation failed", error.to_string()),
                    )
                    .await?;
                }
            }
        }
        Ok(())
    }

    pub(super) async fn invalidate_session_actions(
        &self,
        session_id: &str,
    ) -> Result<(), EngineError> {
        let id = SessionId::new(session_id);
        self.interactions
            .questions
            .lock()
            .await
            .retain(|question| question.request.session_id != session_id);
        self.interactions
            .terminal_inputs
            .lock()
            .await
            .retain(|_, session| session != &id);
        self.interactions
            .actions
            .lock()
            .await
            .retain(|action| !action.targets_session(&id));
        self.interactions
            .pending
            .lock()
            .await
            .retain(|key, _| key.session_id != id);
        self.interactions
            .reply_modes
            .lock()
            .await
            .retain(|_, key| key.session_id != id);
        self.clear_session_stop_actions(&id).await?;
        Ok(())
    }

    pub(super) async fn render_interaction(
        &self,
        conversation: &ConversationRef,
        request: &InteractionRequest,
        delivery: DeliveryClass,
    ) -> Result<(), EngineError> {
        let session_id = SessionId::new(&request.session_id);
        let interaction = interaction_key(request);
        let session_label = self.session_label(&session_id).await;
        let owner_id = self
            .interactions
            .owners
            .lock()
            .await
            .get(conversation)
            .cloned()
            .ok_or(EngineError::InvalidAction)?;
        let mut actions = Vec::new();
        let action_group = Uuid::new_v4().simple().to_string();
        let input = if request.kind == InteractionKind::UserInput {
            let progress = InputProgress::from_request(request);
            if delivery == DeliveryClass::Live {
                actions = self
                    .input_actions(
                        conversation,
                        &owner_id,
                        &action_group,
                        &interaction,
                        &progress,
                    )
                    .await;
            } else {
                let token = self
                    .issue_action(
                        conversation,
                        &owner_id,
                        &action_group,
                        UiAction::BeginInput(interaction.clone()),
                    )
                    .await;
                actions.push(ActionButton {
                    disabled: false,
                    label: "Answer".into(),
                    token,
                    style: ActionStyle::Primary,
                });
            }
            Some(progress)
        } else {
            actions = self
                .approval_actions(
                    conversation,
                    &owner_id,
                    &action_group,
                    &interaction,
                    request,
                )
                .await;
            None
        };
        let view = OutboundView {
            sections: Vec::new(),
            title: format!("{} · {}", request.title, session_label),
            subtitle: Some(format!(
                "Turn {} · {}",
                request.turn_id,
                if delivery == DeliveryClass::Live {
                    "current session"
                } else {
                    "background session"
                }
            )),
            body: input.as_ref().map_or_else(
                || request.detail.clone(),
                |progress| input_progress_body(progress, false),
            ),
            status: ViewStatus::Waiting,
            actions,
        };
        let message = self.send_view(conversation, &view).await?;
        self.interactions.pending.lock().await.insert(
            interaction,
            PendingInteractionView {
                rpc_id: request.rpc_id.clone(),
                terminal_cancelable: request.method == "agentix/terminal/interaction"
                    && request.payload["cancelable"] == true,
                session_switch_client: (request.method == "agentix/codex/checkoutChoice"
                    || request.method == "agentix/terminal/interaction"
                        && request.payload["sessionSwitch"] == true)
                    .then(|| request.payload["clientId"].as_str().map(str::to_owned))
                    .flatten(),
                message,
                view,
                action_group,
                input,
            },
        );
        Ok(())
    }

    pub(super) async fn approval_actions(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        group_id: &str,
        interaction: &InteractionKey,
        request: &InteractionRequest,
    ) -> Vec<ActionButton> {
        let mut actions = Vec::new();
        for decision in &request.available_decisions {
            let token = self
                .issue_action(
                    conversation,
                    owner_id,
                    group_id,
                    UiAction::Resolve {
                        interaction: interaction.clone(),
                        decision: InteractionDecision {
                            rpc_id: request.rpc_id.clone(),
                            response: json!({"decision": decision}),
                        },
                    },
                )
                .await;
            actions.push(ActionButton {
                disabled: false,
                label: decision_label(decision),
                token,
                style: if decision == "accept" || decision == "acceptForSession" {
                    ActionStyle::Primary
                } else if decision == "decline" {
                    ActionStyle::Danger
                } else {
                    ActionStyle::Default
                },
            });
        }
        actions
    }

    #[allow(clippy::too_many_lines)]
    pub(super) async fn handle_action(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        token: &str,
        message: Option<&MessageRef>,
    ) -> Result<(), EngineError> {
        let tasks = self.tasks.view(self);
        let generation = self.agent.generation();
        let binding_epoch = self.sessions.epoch(conversation).await;
        let action = self
            .interactions
            .actions
            .lock()
            .await
            .consume(token, conversation, owner_id, generation, binding_epoch)
            .map_err(|_| EngineError::InvalidAction)?;
        let (action, picker) = match action {
            UiAction::WorkspacePicker { action, picker } => (*action, Some(picker)),
            action => (action, None),
        };
        if !matches!(
            &action,
            UiAction::Multiplexer(_, super::MultiplexerUiAction::Directory { .. })
        ) {
            self.cancel_directory_draft(conversation).await;
        }
        if let Some(picker) = picker {
            self.clear_workspace_picker(conversation, &picker).await;
        } else {
            self.disable_consumed_actions(conversation, message).await?;
        }
        match action {
            UiAction::WorkspacePicker { .. } => return Err(EngineError::InvalidAction),
            UiAction::TerminalInput {
                session_id,
                client_id,
                draft,
                prompt,
                confirm,
            } => {
                self.resolve_terminal_input(
                    conversation,
                    &session_id,
                    &client_id,
                    &draft,
                    prompt,
                    confirm,
                )
                .await?;
            }
            UiAction::Task(action) => {
                tasks
                    .run_task_action(conversation, owner_id, action)
                    .await?;
            }
            UiAction::Issue(action) => {
                tasks
                    .run_issue_action(conversation, owner_id, action)
                    .await?;
            }
            UiAction::TaskBrowse(action) => {
                tasks.browse_tasks(conversation, owner_id, action).await?;
            }
            UiAction::ReviewTopic(session) => {
                if self.sessions.current(conversation).await.as_ref() == Some(&session) {
                    self.show_queued_questions(conversation, &session).await?;
                } else {
                    self.prepare_topic_input(conversation, owner_id).await?;
                }
            }
            UiAction::OpenTopic(session) => {
                let label = self.sessions.topic_title(&session).await;
                let topic = self
                    .sessions
                    .ensure_topic(
                        self.channel(conversation.channel)?.as_ref(),
                        conversation,
                        &session,
                        &label,
                    )
                    .await?;
                if let Err(error) = self
                    .send_view(
                        &topic,
                        &OutboundView::text(label, "Reply here to continue this session."),
                    )
                    .await
                {
                    if !matches!(
                        error,
                        EngineError::Channel(crate::ChannelError::TopicsUnsupported)
                    ) {
                        return Err(error);
                    }
                    self.send_view(
                        conversation,
                        &OutboundView::text(
                            "Session topics unavailable",
                            "This chat uses /attach and /detach.",
                        ),
                    )
                    .await?;
                    self.attach(conversation, owner_id, session).await?;
                } else if let Ok(Some(link)) = self.channel(topic.channel)?.topic_link(&topic).await
                {
                    self.send_view(conversation, &OutboundView::text("Session topic", link))
                        .await?;
                }
            }
            UiAction::Attach(session) => self.attach(conversation, owner_id, session).await?,
            UiAction::AttachFromPicker {
                session_id,
                messages,
            } => {
                // Consuming one token already revokes the whole picker group.
                // Remove sibling keyboards as well, without holding the list lock over I/O.
                self.attach(conversation, owner_id, session_id).await?;
                let messages = std::mem::take(&mut *messages.lock().await);
                for sibling in messages {
                    if message != Some(&sibling) {
                        self.disable_consumed_actions(conversation, Some(&sibling))
                            .await?;
                    }
                }
            }
            UiAction::QueueControl { session_id, action } => {
                if self.sessions.current(conversation).await.as_ref() != Some(&session_id) {
                    return Err(EngineError::InvalidAction);
                }
                self.control_queue(conversation, &action).await?;
            }
            UiAction::Stop {
                session_id,
                turn_id,
            } => {
                self.turns
                    .stop_actions
                    .lock()
                    .await
                    .remove(&(session_id.clone(), turn_id.clone()));
                self.turns.pending_prompts.request_stop(&session_id);
                self.turns.pending_prompts.take_stop(&session_id);
                self.operations.stop(&session_id, &turn_id).await?;
            }
            UiAction::Resolve {
                interaction,
                decision,
            } => {
                let checkout_client = self
                    .interactions
                    .pending
                    .lock()
                    .await
                    .get(&interaction)
                    .and_then(|pending| pending.session_switch_client.clone());
                if let Some(checkout_client) = checkout_client {
                    self.refresh_session_switch(conversation).await?;
                    let switch = self.state.session_switch(conversation).await?;
                    if !switch.is_some_and(|switch| {
                        switch.old_session == interaction.session_id
                            && switch.paused.is_none()
                            && switch.target.is_none()
                            && checkout_client == switch.client_id
                    }) {
                        return Err(EngineError::InvalidAction);
                    }
                }
                let selected = decision
                    .response
                    .get("decision")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_owned();
                let pending = self.interactions.pending.lock().await.remove(&interaction);
                self.agent.resolve_interaction(decision).await?;
                self.finish_queued_question(&interaction).await?;
                if let Some(pending) = pending {
                    self.show_local_approval_resolution(conversation, pending, &selected)
                        .await?;
                }
            }
            UiAction::BeginInput(interaction) => {
                self.show_input_question(conversation, owner_id, &interaction)
                    .await?;
            }
            UiAction::SelectInput {
                interaction,
                answer,
            } => {
                self.answer_input(conversation, owner_id, &interaction, &answer)
                    .await?;
            }
            UiAction::SubmitInput(interaction) => {
                self.answer_input(conversation, owner_id, &interaction, "")
                    .await?;
            }
            UiAction::BeginCustomInput(interaction) => {
                self.begin_custom_input(conversation, &interaction).await?;
            }
            UiAction::SessionCommand {
                session_id,
                command,
            } => {
                if self.current_session(conversation).await? != session_id {
                    return Err(EngineError::InvalidAction);
                }
                self.run_session_command(conversation, owner_id, command)
                    .await?;
            }
            UiAction::MultiplexerLaunch(backend, pane_id) => {
                self.launch_multiplexer_agent(conversation, owner_id, backend, pane_id)
                    .await?;
            }
            UiAction::Multiplexer(backend, action) => {
                if self.multiplexer_backend(conversation).await != backend {
                    return Err(EngineError::InvalidAction);
                }
                self.handle_multiplexer_action(conversation, owner_id, action)
                    .await?;
            }
        }
        Ok(())
    }

    pub(super) async fn disable_consumed_actions(
        &self,
        conversation: &ConversationRef,
        message: Option<&MessageRef>,
    ) -> Result<(), EngineError> {
        if let Some(message) = message.filter(|message| &message.conversation == conversation)
            && let Err(error) = self
                .channel(conversation.channel)?
                .disable_actions(message)
                .await
        {
            tracing::warn!(%error, message = %message.message_id, "failed to disable consumed IM actions");
        }
        Ok(())
    }

    pub(super) async fn show_local_approval_resolution(
        &self,
        conversation: &ConversationRef,
        mut pending: PendingInteractionView,
        decision: &str,
    ) -> Result<(), EngineError> {
        let label = decision_label(decision);
        pending.view.body = if pending.view.body.is_empty() {
            format!("**Selected:** {label}")
        } else {
            format!("{}\n\n**Selected:** {label}", pending.view.body)
        };
        pending.view.status = if decision == "accept" || decision == "acceptForSession" {
            ViewStatus::Success
        } else {
            ViewStatus::Warning
        };
        pending.view.actions.clear();
        self.channel(conversation.channel)?
            .update(conversation, &pending.message, &pending.view)
            .await?;
        Ok(())
    }

    pub(super) async fn input_actions(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        group_id: &str,
        interaction: &InteractionKey,
        progress: &InputProgress,
    ) -> Vec<ActionButton> {
        let Some(question) = progress.questions.get(progress.current) else {
            return Vec::new();
        };
        let mut actions = Vec::with_capacity(question.options.len() + 1);
        for option in &question.options {
            let token = self
                .issue_action(
                    conversation,
                    owner_id,
                    group_id,
                    UiAction::SelectInput {
                        interaction: interaction.clone(),
                        answer: option.label.clone(),
                    },
                )
                .await;
            actions.push(ActionButton {
                disabled: false,
                label: if progress.answers[progress.current]
                    .as_ref()
                    .is_some_and(|selected| selected.contains(&option.label))
                {
                    format!("✓ {}", option.label)
                } else {
                    option.label.clone()
                },
                token,
                style: ActionStyle::Primary,
            });
        }
        if question.custom {
            let token = self
                .issue_action(
                    conversation,
                    owner_id,
                    group_id,
                    UiAction::BeginCustomInput(interaction.clone()),
                )
                .await;
            actions.push(ActionButton {
                disabled: false,
                label: if question.options.is_empty() {
                    "Answer…".into()
                } else {
                    "Other…".into()
                },
                token,
                style: ActionStyle::Default,
            });
        }
        let has_selection = progress.answers[progress.current]
            .as_ref()
            .is_some_and(|answers| !answers.is_empty());
        if !question.required || (question.multiple && has_selection) {
            let token = self
                .issue_action(
                    conversation,
                    owner_id,
                    group_id,
                    UiAction::SubmitInput(interaction.clone()),
                )
                .await;
            actions.push(ActionButton {
                disabled: false,
                label: if question.multiple { "Submit" } else { "Skip" }.into(),
                token,
                style: ActionStyle::Primary,
            });
        }
        if let Some(rpc_id) = &progress.reject_rpc_id {
            let token = self
                .issue_action(
                    conversation,
                    owner_id,
                    group_id,
                    UiAction::Resolve {
                        interaction: interaction.clone(),
                        decision: InteractionDecision {
                            rpc_id: rpc_id.clone(),
                            response: json!({"decision":"reject"}),
                        },
                    },
                )
                .await;
            actions.push(ActionButton {
                disabled: false,
                label: "Reject".into(),
                token,
                style: ActionStyle::Default,
            });
        }
        actions
    }

    pub(super) async fn show_input_question(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        interaction: &InteractionKey,
    ) -> Result<(), EngineError> {
        let Some(mut pending) = self.interactions.pending.lock().await.remove(interaction) else {
            return Err(EngineError::InvalidAction);
        };
        let Some(progress) = pending.input.as_ref() else {
            return Err(EngineError::InvalidAction);
        };
        let action_group = Uuid::new_v4().simple().to_string();
        pending.view.body = input_progress_body(progress, false);
        pending.view.actions = self
            .input_actions(conversation, owner_id, &action_group, interaction, progress)
            .await;
        pending.view.status = ViewStatus::Waiting;
        self.channel(conversation.channel)?
            .update(conversation, &pending.message, &pending.view)
            .await?;
        pending.action_group = action_group;
        self.interactions
            .pending
            .lock()
            .await
            .insert(interaction.clone(), pending);
        Ok(())
    }

    pub(super) async fn begin_custom_input(
        &self,
        conversation: &ConversationRef,
        interaction: &InteractionKey,
    ) -> Result<(), EngineError> {
        let Some(mut pending) = self.interactions.pending.lock().await.remove(interaction) else {
            return Err(EngineError::InvalidAction);
        };
        let Some(progress) = pending.input.as_ref() else {
            return Err(EngineError::InvalidAction);
        };
        pending.view.body = input_progress_body(progress, true);
        pending.view.actions.clear();
        self.channel(conversation.channel)?
            .update(conversation, &pending.message, &pending.view)
            .await?;
        self.interactions
            .pending
            .lock()
            .await
            .insert(interaction.clone(), pending);
        self.clear_reply_inputs(conversation).await;
        self.interactions
            .reply_modes
            .lock()
            .await
            .insert(conversation.clone(), interaction.clone());
        Ok(())
    }

    pub(super) async fn answer_input(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        interaction: &InteractionKey,
        answer: &str,
    ) -> Result<(), EngineError> {
        if self.sessions.current(conversation).await.as_ref() != Some(&interaction.session_id) {
            return Err(EngineError::InvalidAction);
        }
        let Some(mut pending) = self.interactions.pending.lock().await.remove(interaction) else {
            return Err(EngineError::InvalidAction);
        };
        let Some(progress) = pending.input.as_mut() else {
            return Err(EngineError::InvalidAction);
        };
        let Some(slot) = progress.answers.get_mut(progress.current) else {
            return Err(EngineError::InvalidAction);
        };
        let question = &progress.questions[progress.current];
        let multiple = question.multiple;
        if question.required
            && answer.trim().is_empty()
            && (!multiple || slot.as_ref().is_none_or(Vec::is_empty))
        {
            self.interactions
                .pending
                .lock()
                .await
                .insert(interaction.clone(), pending);
            return Err(EngineError::InvalidAction);
        }
        if multiple && !answer.is_empty() {
            let selected = slot.get_or_insert_with(Vec::new);
            if let Some(index) = selected.iter().position(|value| value == answer) {
                selected.remove(index);
            } else {
                selected.push(answer.to_owned());
            }
        } else {
            if multiple {
                slot.get_or_insert_with(Vec::new);
            } else {
                *slot = Some(if answer.is_empty() {
                    Vec::new()
                } else {
                    vec![answer.to_owned()]
                });
            }
            progress.current += 1;
        }
        if progress.current < progress.questions.len() {
            let action_group = Uuid::new_v4().simple().to_string();
            pending.view.body = input_progress_body(progress, false);
            pending.view.actions = self
                .input_actions(conversation, owner_id, &action_group, interaction, progress)
                .await;
            self.channel(conversation.channel)?
                .update(conversation, &pending.message, &pending.view)
                .await?;
            pending.action_group = action_group;
            self.interactions
                .pending
                .lock()
                .await
                .insert(interaction.clone(), pending);
            return Ok(());
        }

        let response = input_response(progress);
        self.agent
            .resolve_interaction(InteractionDecision {
                rpc_id: pending.rpc_id.clone(),
                response,
            })
            .await?;
        self.finish_queued_question(interaction).await?;
        pending.view.body = completed_input_body(progress);
        pending.view.status = ViewStatus::Success;
        pending.view.actions.clear();
        self.channel(conversation.channel)?
            .update(conversation, &pending.message, &pending.view)
            .await?;
        Ok(())
    }

    pub(super) async fn resolve_external_interaction(
        &self,
        conversation: &ConversationRef,
        interaction: &InteractionKey,
    ) -> Result<(), EngineError> {
        let Some(mut pending) = self.interactions.pending.lock().await.remove(interaction) else {
            return Ok(());
        };
        self.revoke_action_group(&pending.action_group).await;
        self.interactions
            .reply_modes
            .lock()
            .await
            .retain(|_, pending| pending != interaction);
        let channel_name = conversation.channel.display_name();
        let resolution = format!("**Resolved:** Outside {channel_name}");
        pending.view.body = if pending.view.body.is_empty() {
            resolution
        } else {
            format!("{}\n\n{resolution}", pending.view.body)
        };
        pending.view.status = ViewStatus::Muted;
        pending.view.actions.clear();
        self.channel(conversation.channel)?
            .update(conversation, &pending.message, &pending.view)
            .await?;
        Ok(())
    }

    pub(super) async fn resolve_external_request(
        &self,
        conversation: &ConversationRef,
        session_id: SessionId,
        request_id: String,
    ) -> Result<(), EngineError> {
        self.resolve_external_interaction(
            conversation,
            &InteractionKey {
                session_id,
                request_id,
            },
        )
        .await
    }

    pub(super) async fn issue_action(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        group_id: &str,
        action: UiAction,
    ) -> String {
        let generation = self.agent.generation();
        let binding_epoch = self.sessions.epoch(conversation).await;
        self.interactions.actions.lock().await.issue(
            ActionScope::new(
                conversation.clone(),
                owner_id,
                generation,
                binding_epoch,
                group_id,
            ),
            action,
        )
    }

    pub(super) async fn revoke_action_group(&self, group_id: &str) {
        self.interactions
            .actions
            .lock()
            .await
            .revoke_group(group_id);
    }
}
