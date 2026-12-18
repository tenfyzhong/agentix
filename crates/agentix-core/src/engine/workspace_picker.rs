//! Session-topic navigation and terminal browser pickers.
use super::{
    ActionButton, ConversationRef, Engine, EngineError, MessageRef, OutboundView, SessionId,
    UiAction,
};
use std::sync::Arc;
use tokio::sync::Mutex;

pub(super) type Picker = Arc<Mutex<PickerState>>;

#[derive(Debug, Default)]
pub(super) struct PickerState {
    consumed: bool,
    messages: Vec<(MessageRef, OutboundView)>,
}

impl Engine {
    pub(super) async fn issue_picker_action(
        &self,
        picker: &Picker,
        conversation: &ConversationRef,
        owner: &str,
        group: &str,
        action: UiAction,
    ) -> String {
        self.issue_action(
            conversation,
            owner,
            group,
            UiAction::WorkspacePicker {
                action: Box::new(action),
                picker: picker.clone(),
            },
        )
        .await
    }

    pub(super) async fn send_workspace_picker(
        &self,
        conversation: &ConversationRef,
        picker: &Picker,
        items: Vec<(String, String, Vec<ActionButton>)>,
        mut footer: OutboundView,
    ) -> Result<(), EngineError> {
        if conversation.channel == crate::ChannelKind::Telegram {
            for (title, body, actions) in items {
                let view = OutboundView {
                    title,
                    body,
                    actions,
                    subtitle: Some(footer.title.clone()),
                    sections: Vec::new(),
                    status: footer.status,
                };
                self.send_picker_view(conversation, picker, &view).await?;
            }
        } else {
            let management = std::mem::take(&mut footer.actions);
            for (title, body, actions) in items {
                footer.sections.push(agentix_domain::ViewSection {
                    title,
                    body,
                    action_tokens: actions.iter().map(|action| action.token.clone()).collect(),
                    ..agentix_domain::ViewSection::default()
                });
                footer.actions.extend(actions);
            }
            footer.actions.extend(management);
            if !footer.sections.is_empty() {
                footer.body = footer
                    .sections
                    .iter()
                    .map(|section| format!("**{}**\n{}", section.title, section.body))
                    .collect::<Vec<_>>()
                    .join("\n\n");
            }
        }
        self.send_picker_view(conversation, picker, &footer).await
    }

    pub(super) async fn send_picker_view(
        &self,
        conversation: &ConversationRef,
        picker: &Picker,
        view: &OutboundView,
    ) -> Result<(), EngineError> {
        // Topic callbacks edit a single picker in place and need its receipt.
        // Telegram sends each row separately and may consume a previous row mid-send.
        let registration = if self.topic_mode(conversation) {
            Some(picker.lock().await)
        } else {
            None
        };
        let message = self.send_view(conversation, view).await?;
        if !view.actions.is_empty() {
            let mut state = match registration {
                Some(state) => state,
                None => picker.lock().await,
            };
            if state.consumed {
                drop(state);
                self.clear_picker_message(conversation, &message, view.clone())
                    .await;
            } else {
                state.messages.push((message, view.clone()));
            }
        }
        Ok(())
    }

    pub(super) async fn topic_picker_button(
        &self,
        conversation: &ConversationRef,
        owner: &str,
        session: &SessionId,
        picker: &Picker,
    ) -> Result<ActionButton, EngineError> {
        let parent = conversation
            .topic_parts()
            .map_or_else(|| conversation.clone(), |(parent, _)| parent);
        let root = self.state.session_topic(&parent, session).await?;
        let group = uuid::Uuid::new_v4().simple().to_string();
        let mut button = ActionButton {
            label: "Create topic".into(),
            style: crate::ActionStyle::Default,
            disabled: false,
            token: group.clone(),
            url: None,
        };
        if let Some(root) = root {
            match self.topic_url(&parent.with_topic_root(&root)).await {
                Ok(url) => {
                    button.url = Some(url);
                    button.label = "Open topic".into();
                    return Ok(button);
                }
                Err(error) => {
                    tracing::warn!(%error, %session, "could not resolve session topic for picker");
                    button.label = "Retry topic link".into();
                }
            }
        }
        button.token = self
            .issue_action(
                conversation,
                owner,
                &group,
                UiAction::CreateTopic {
                    session: session.clone(),
                    picker: picker.clone(),
                },
            )
            .await;
        Ok(button)
    }

    async fn topic_url(&self, topic: &ConversationRef) -> Result<String, EngineError> {
        self.channel(topic.channel)?
            .topic_link(topic)
            .await?
            .ok_or_else(|| {
                EngineError::InvalidInput("The channel did not provide a topic address.".into())
            })
    }

    pub(super) async fn create_picker_topic(
        &self,
        conversation: &ConversationRef,
        session: &SessionId,
        picker: &Picker,
        token: &str,
    ) -> Result<(), EngineError> {
        let mut picker = picker.lock().await;
        let Some((message, view)) = picker
            .messages
            .iter_mut()
            .find(|(_, view)| view.actions.iter().any(|button| button.token == token))
        else {
            return Err(EngineError::InvalidAction);
        };
        self.sessions
            .refresh_session_title(self.agent.clone(), session)
            .await;
        self.sessions.await_background_title(session).await;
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
        self.seed_picker_topic(session, &topic).await;
        let url = self.topic_url(&topic).await?;
        let button = view
            .actions
            .iter_mut()
            .find(|button| button.token == token)
            .expect("picker contains creating action");
        button.label = "Open topic".into();
        button.url = Some(url);
        // This picker lock serializes all edits until its controls are cleared.
        // A lost acknowledgement must retry the original picker, never send a replacement.
        let transport = self
            .transports
            .get(&conversation.channel)
            .ok_or(EngineError::MissingChannel(conversation.channel))?;
        agentix_domain::DeliveryAttempt::default()
            .run(transport.update(conversation, message, view))
            .await?;
        Ok(())
    }

    pub(super) async fn clear_workspace_picker(
        &self,
        conversation: &ConversationRef,
        picker: &Picker,
    ) {
        let messages = {
            let mut state = picker.lock().await;
            state.consumed = true;
            std::mem::take(&mut state.messages)
        };
        for (message, view) in messages {
            self.clear_picker_message(conversation, &message, view)
                .await;
        }
    }

    async fn clear_picker_message(
        &self,
        conversation: &ConversationRef,
        message: &MessageRef,
        mut view: OutboundView,
    ) {
        view.actions.clear();
        for section in &mut view.sections {
            section.action_tokens.clear();
        }
        let result = match self.channel(conversation.channel) {
            Ok(channel) => channel
                .update(conversation, message, &view)
                .await
                .map_err(EngineError::from),
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            tracing::warn!(%error, message = %message.message_id, "failed to remove consumed picker controls");
        }
    }
}
