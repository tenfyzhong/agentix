//! Startup restoration and shutdown orchestration.
use super::{
    ConversationRef, DeliveryClass, Engine, EngineError, Instant, MessageRef, OutboundView,
    RestoredBinding, RestoredBindingStatus, RestoredBindings, RestoredTurn, SessionId,
    ShutdownNotification, StoredTurnView, TurnBuffer, TurnStatus, ViewStatus, live_turn_view,
};
use futures_util::{StreamExt, stream};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

#[derive(Default)]
pub(super) struct ServiceRecipient {
    owner_id: Option<String>,
    observed_direct: bool,
}

impl Engine {
    async fn service_recipients<'a>(
        &self,
        bindings: impl Iterator<Item = &'a ConversationRef>,
    ) -> Result<HashMap<ConversationRef, ServiceRecipient>, EngineError> {
        let mut recipients: HashMap<_, ServiceRecipient> = HashMap::new();
        for conversation in bindings {
            let parent = conversation
                .topic_parts()
                .map_or_else(|| conversation.clone(), |(parent, _)| parent);
            recipients.entry(parent).or_default();
        }
        for (conversation, owner_id) in self.state.list_conversation_owners().await? {
            if let Some((parent, _)) = conversation.topic_parts() {
                recipients
                    .entry(parent)
                    .or_default()
                    .owner_id
                    .get_or_insert(owner_id);
            } else {
                recipients.entry(conversation).or_default().owner_id = Some(owner_id);
            }
        }
        for conversation in self.state.list_direct_conversations().await? {
            if let Some(recipient) = recipients.get_mut(&conversation) {
                recipient.observed_direct = true;
            }
        }
        recipients.retain(|conversation, _| {
            self.transports.contains_key(&conversation.channel)
                && conversation.topic_parts().is_none()
        });
        Ok(recipients)
    }

    async fn is_service_recipient(
        &self,
        conversation: &ConversationRef,
        recipient: &ServiceRecipient,
    ) -> bool {
        let Some(channel) = self.transports.get(&conversation.channel) else {
            return false;
        };
        if let Some(owner) = recipient.owner_id.as_deref()
            && !channel.accepts_lifecycle_recipient(owner).await
        {
            return false;
        }
        if recipient.observed_direct {
            return true;
        }
        // Bound provider lookups for destinations saved before private chats were recorded.
        match tokio::time::timeout(
            Duration::from_secs(2),
            channel.is_direct_chat(conversation, recipient.owner_id.as_deref()),
        )
        .await
        {
            Ok(Ok(direct)) => direct,
            Ok(Err(error)) => {
                tracing::debug!(%error, ?conversation, "could not verify legacy direct chat");
                false
            }
            Err(_) => false,
        }
    }

    pub(super) async fn task_notification_direct_chats(
        &self,
        owner_id: Option<&str>,
    ) -> Result<Vec<(ConversationRef, String)>, EngineError> {
        let recipients = self.service_recipients(std::iter::empty()).await?;
        let candidates = recipients.into_iter().filter(|(_, recipient)| {
            recipient
                .owner_id
                .as_deref()
                .is_some_and(|owner| owner_id.is_none_or(|requested| owner == requested))
        });
        Ok(stream::iter(candidates)
            .map(|(conversation, recipient)| async move {
                if self.is_service_recipient(&conversation, &recipient).await {
                    recipient.owner_id.map(|owner| (conversation, owner))
                } else {
                    None
                }
            })
            .buffer_unordered(8)
            .filter_map(futures_util::future::ready)
            .collect()
            .await)
    }

    async fn reconcile_channel_identities(&self) -> Result<(), EngineError> {
        // Resolve every identity before mutating persistence. Authentication failure
        // must not adopt stale destinations or partially migrate other channels.
        let mut identities = Vec::new();
        for (kind, channel) in &self.transports {
            if let Some(identity) = channel.identity().await? {
                identities.push((*kind, identity));
            }
        }
        for (kind, identity) in identities {
            let detached = self
                .state
                .reconcile_channel_identity(kind, &identity)
                .await?;
            if detached > 0 {
                tracing::warn!(channel = %kind, detached, "bot identity changed or was unknown; old IM bindings disabled; use /sessions to attach again");
            }
        }
        Ok(())
    }

    async fn restore_topic_routes(&self) -> Result<HashMap<SessionId, bool>, EngineError> {
        let mut topic_sessions = HashMap::new();
        for (kind, channel) in &self.transports {
            for parent in self.state.flat_chats(*kind).await? {
                channel.register_flat_chat(&parent);
            }
            for (topic, session, exited) in self.state.topic_routes_with_lifecycle(*kind).await? {
                channel.register_session_topic(&topic).await;
                if channel.supports_session_topics(&topic) {
                    *topic_sessions.entry(session).or_insert(false) |= exited;
                }
            }
        }
        Ok(topic_sessions)
    }

    /// Call after subscribing to agent events so restored watches can report a resume.
    pub async fn watch_saved_topic_lifecycles(&self) -> Result<(), EngineError> {
        for (session, exited) in self.restore_topic_routes().await? {
            self.agent.watch_session_lifecycle(&session, exited).await;
        }
        Ok(())
    }

    async fn restore_topic_routes_and_owners(&self) -> Result<HashSet<SessionId>, EngineError> {
        for (conversation, owner) in self.state.list_conversation_owners().await? {
            if self.transports.contains_key(&conversation.channel) {
                self.interactions
                    .owners
                    .lock()
                    .await
                    .entry(conversation)
                    .or_insert(owner);
            }
        }
        Ok(self.restore_topic_routes().await?.into_keys().collect())
    }

    /// Restores durable conversation bindings and their upstream subscriptions.
    pub async fn restore_bindings(&self) -> Result<usize, EngineError> {
        let updates = self.restore_bindings_deferred().await?;
        let restored = updates.restored_count();
        self.watch_saved_topic_lifecycles().await?;
        self.notify_restored_bindings(updates).await?;
        Ok(restored)
    }

    /// Resolve bot identities, then restore bindings without sending IM messages.
    pub async fn restore_bindings_deferred(&self) -> Result<RestoredBindings, EngineError> {
        self.reconcile_channel_identities().await?;
        let mut updates = RestoredBindings {
            topic_sessions: self.restore_topic_routes_and_owners().await?,
            ..RestoredBindings::default()
        };
        self.restore_conversation_bindings(&mut updates).await?;
        for stored in self.state.list_turn_views().await? {
            if !self
                .transports
                .contains_key(&stored.message.conversation.channel)
            {
                continue;
            }
            let is_current = self
                .sessions
                .bindings
                .lock()
                .await
                .current_session(&stored.message.conversation)
                == Some(&stored.session_id);
            if !is_current {
                self.state
                    .delete_turn_view(&stored.session_id, &stored.turn_id)
                    .await?;
                continue;
            }
            let key = (stored.session_id.clone(), stored.turn_id.clone());
            if let Some(owner_id) = stored.owner_id {
                self.interactions
                    .owners
                    .lock()
                    .await
                    .entry(stored.message.conversation.clone())
                    .or_insert(owner_id);
            }
            if matches!(stored.status, TurnStatus::InProgress | TurnStatus::Unknown) {
                self.turns
                    .active
                    .lock()
                    .await
                    .insert(stored.session_id.clone(), stored.turn_id.clone());
            }
            self.turns.buffers.lock().await.insert(
                key.clone(),
                TurnBuffer {
                    answer_complete: false,
                    final_card_delivered: false,
                    user_text: stored.user_text,
                    agent_text: stored.agent_text,
                    output_items: Vec::new(),
                    started_at: matches!(
                        &stored.status,
                        TurnStatus::InProgress | TurnStatus::Unknown
                    )
                    .then(Instant::now),
                    rendered_elapsed_seconds: None,
                    terminal_elapsed: None,
                    status: stored.status,
                },
            );
            self.turns
                .views
                .lock()
                .await
                .insert(key, stored.message.clone());
            updates.turns.push(RestoredTurn {
                epoch: self.sessions.epoch(&stored.message.conversation).await,
                conversation: stored.message.conversation,
                session: stored.session_id,
                turn: stored.turn_id,
            });
        }
        Ok(updates)
    }

    async fn restore_conversation_bindings(
        &self,
        updates: &mut RestoredBindings,
    ) -> Result<(), EngineError> {
        for (conversation, session) in &self.state.list_bindings().await? {
            let Some(channel) = self.transports.get(&conversation.channel) else {
                continue;
            };
            if channel.requires_session_topics(conversation) && conversation.topic_parts().is_none()
            {
                // A former private-chat binding must not receive session output in General.
                self.state.detach(conversation).await?;
                updates.retired_flat_chats.push(conversation.clone());
                continue;
            }
            if self.topic_mode(conversation)
                && let Some((parent, root)) = conversation.topic_parts()
            {
                self.state
                    .save_session_topic(&parent, session, root)
                    .await?;
                self.channel(conversation.channel)?
                    .register_session_topic(conversation)
                    .await;
                updates.topic_sessions.insert(session.clone());
            }
            let status = self
                .sessions
                .restore_binding(self.agent.as_ref(), conversation, session)
                .await?;
            updates.bindings.push(RestoredBinding {
                conversation: conversation.clone(),
                session: session.clone(),
                status,
                epoch: self.sessions.epoch(conversation).await,
            });
        }
        Ok(())
    }

    /// Present restored bindings and turns. The caller owns cancellation and shutdown.
    pub async fn notify_restored_bindings(
        &self,
        updates: RestoredBindings,
    ) -> Result<(), EngineError> {
        for conversation in updates.retired_flat_chats {
            self.sync_command_menu_best_effort(&conversation, false)
                .await;
        }
        let mut recipients = self
            .service_recipients(updates.bindings.iter().map(|binding| &binding.conversation))
            .await?;
        let mut notices = Vec::new();
        for binding in updates.bindings {
            let RestoredBinding {
                conversation,
                session,
                status,
                epoch,
            } = binding;
            if self.sessions.epoch(&conversation).await != epoch {
                continue;
            }
            if status == RestoredBindingStatus::Attached {
                self.sessions
                    .cache_session_summary(self.agent.clone(), &session)
                    .await;
            }
            if self.sessions.epoch(&conversation).await != epoch {
                continue;
            }
            self.sync_command_menu_best_effort(
                &conversation,
                status != RestoredBindingStatus::Detached,
            )
            .await;
            if self.sessions.epoch(&conversation).await != epoch {
                // A slow old request may have overwritten the newer binding's menu.
                let attached_now = self.sessions.current(&conversation).await.is_some();
                self.sync_command_menu_best_effort(&conversation, attached_now)
                    .await;
                continue;
            }
            if let Some(recipient) = recipients.remove(&conversation) {
                notices.push((conversation, recipient, Some((session, status, epoch))));
            }
        }
        // A saved topic can outlive an IM binding or an active agent client.
        // Ask the backend for metadata without attempting to restore its session.
        self.sessions
            .cache_restored_topic_summaries(self.agent.clone(), updates.topic_sessions)
            .await;
        notices.extend(
            recipients
                .into_iter()
                .map(|(conversation, recipient)| (conversation, recipient, None)),
        );
        notices.sort_by_key(|(_, recipient, _)| !recipient.observed_direct);
        stream::iter(notices)
            .for_each_concurrent(8, |(conversation, recipient, binding)| async move {
                if !self.is_service_recipient(&conversation, &recipient).await {
                    return;
                }
                let view = match binding {
                    Some((session, status, epoch)) if self.sessions.epoch(&conversation).await == epoch => {
                        self.online_binding_notice(&session, status).await
                    }
                    _ => service_notice("Online", "Agentix serve is online.", ViewStatus::Success),
                };
                if let Err(error) = self.send_view(&conversation, &view).await {
                    tracing::warn!(%error, ?conversation, "failed to notify a direct chat that Agentix serve is online");
                }
            })
            .await;
        for RestoredTurn {
            conversation,
            session,
            turn,
            epoch,
        } in updates.turns
        {
            if self.sessions.epoch(&conversation).await != epoch
                || self.sessions.current(&conversation).await.as_ref() != Some(&session)
                || !self
                    .turns
                    .buffers
                    .lock()
                    .await
                    .contains_key(&(session.clone(), turn.clone()))
            {
                continue;
            }
            self.render_turn(&conversation, &session, &turn, DeliveryClass::Live, true)
                .await?;
        }
        Ok(())
    }

    async fn online_binding_notice(
        &self,
        session: &super::SessionId,
        status: RestoredBindingStatus,
    ) -> OutboundView {
        let label = self.session_label(session).await;
        let name = self.agent.display_name();
        let (subtitle, body, view_status) = match status {
            RestoredBindingStatus::Offline => (
                "Online · Waiting for agent",
                format!(
                    "Agentix serve is online. Saved {name} session {label} is temporarily unavailable. Its binding is retained while waiting for the agent to reconnect."
                ),
                ViewStatus::Warning,
            ),
            RestoredBindingStatus::Attached => (
                "Online · Reattached",
                format!("Agentix serve is online. Reattached to {name} session {label}."),
                ViewStatus::Success,
            ),
            RestoredBindingStatus::Detached => (
                "Online · Detached",
                format!(
                    "Agentix serve is online. Saved {name} session {label} is no longer running, so this IM conversation remains detached."
                ),
                ViewStatus::Warning,
            ),
        };
        service_notice(subtitle, body, view_status)
    }

    /// Checkpoints local state, detaches routes, and prepares IM effects without sending them.
    pub async fn prepare_shutdown_notifications(
        &self,
    ) -> Result<Vec<ShutdownNotification>, EngineError> {
        self.state.checkpoint().await?;
        let persisted = self.state.list_bindings().await?;
        let mut recipients = self
            .service_recipients(persisted.iter().map(|(conversation, _)| conversation))
            .await?;
        let mut stored_turns: HashMap<_, Vec<_>> = HashMap::new();
        for stored in self.state.list_turn_views().await? {
            stored_turns
                .entry((
                    stored.message.conversation.clone(),
                    stored.session_id.clone(),
                ))
                .or_default()
                .push(stored);
        }
        self.interactions.actions.lock().await.clear();
        self.interactions.pending.lock().await.clear();
        self.interactions.turn_action_groups.lock().await.clear();
        self.interactions.reply_modes.lock().await.clear();
        self.interactions.session_inputs.lock().await.clear();
        self.expire_directory_drafts().await;
        self.turns.stop_actions.lock().await.clear();

        let mut notifications = Vec::new();
        for (conversation, session) in persisted {
            if !self.transports.contains_key(&conversation.channel) {
                continue;
            }
            self.sessions
                .bindings
                .lock()
                .await
                .detach(&conversation, false);
            let turns = stored_turns
                .remove(&(conversation.clone(), session.clone()))
                .unwrap_or_default();
            let turn_views = self
                .shutdown_turn_views(&conversation, &session, turns)
                .await;
            let offline_notice = if let Some(recipient) = recipients.remove(&conversation) {
                let label = self.session_label(&session).await;
                let view = service_notice(
                    "Offline · Detached",
                    format!(
                        "Saved {} session {label} for automatic reattachment. This IM conversation is detached while Agentix serve is offline.",
                        self.agent.display_name(),
                    ),
                    ViewStatus::Warning,
                );
                Some((recipient, view))
            } else {
                None
            };
            notifications.push(ShutdownNotification {
                conversation,
                reset_binding: true,
                turn_views,
                offline_notice,
            });
        }
        let mut direct_notices: Vec<_> = recipients
            .into_iter()
            .map(|(conversation, recipient)| ShutdownNotification {
                conversation,
                reset_binding: false,
                turn_views: Vec::new(),
                offline_notice: Some((
                    recipient,
                    service_notice("Offline", "Agentix serve is offline.", ViewStatus::Warning),
                )),
            })
            .collect();
        direct_notices.append(&mut notifications);
        direct_notices.sort_by_key(|notification| {
            !notification
                .offline_notice
                .as_ref()
                .is_some_and(|(recipient, _)| recipient.observed_direct)
        });
        Ok(direct_notices)
    }

    async fn shutdown_turn_views(
        &self,
        conversation: &ConversationRef,
        session: &SessionId,
        turns: Vec<StoredTurnView>,
    ) -> Vec<(MessageRef, OutboundView)> {
        if turns.is_empty() {
            return Vec::new();
        }
        let agent_name = self.agent.session_display_name(session);
        let card_title = self.session_card_title(conversation, session).await;
        turns
            .into_iter()
            .map(|stored| {
                let buffer = TurnBuffer {
                    answer_complete: false,
                    final_card_delivered: false,
                    user_text: stored.user_text,
                    agent_text: stored.agent_text,
                    output_items: Vec::new(),
                    status: stored.status,
                    started_at: None,
                    rendered_elapsed_seconds: None,
                    terminal_elapsed: None,
                };
                let view = live_turn_view(
                    agent_name,
                    &card_title,
                    &stored.turn_id,
                    &buffer,
                    DeliveryClass::Live,
                );
                (stored.message, view)
            })
            .collect()
    }

    pub async fn send_shutdown_notification(
        &self,
        notification: ShutdownNotification,
    ) -> Result<bool, EngineError> {
        let conversation = &notification.conversation;
        if notification.reset_binding {
            self.sync_command_menu_best_effort(conversation, false)
                .await;
        }
        for (message, view) in notification.turn_views {
            if let Err(error) = self
                .channel(conversation.channel)?
                .update(conversation, &message, &view)
                .await
            {
                tracing::warn!(%error, ?conversation, "failed to remove live turn controls during shutdown");
            }
        }
        if let Some((recipient, view)) = notification.offline_notice
            && self.is_service_recipient(conversation, &recipient).await
        {
            self.send_view(conversation, &view).await?;
            return Ok(true);
        }
        Ok(false)
    }
}

fn service_notice(subtitle: &str, body: impl Into<String>, status: ViewStatus) -> OutboundView {
    let mut view = OutboundView::text("Agentix serve", body);
    view.subtitle = Some(subtitle.into());
    view.status = status;
    view
}
