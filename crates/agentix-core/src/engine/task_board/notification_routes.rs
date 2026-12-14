//! Resolve task updates using durable, authorized session destinations.
use std::{collections::HashSet, time::Duration};

use agentix_task::{JobSessionRoutes, TaskEvent};

use super::{TaskNotificationRecipients, error, notification_actor_owner};
use crate::{AgentKind, ConversationRef, Engine, EngineError, SessionId, SessionKey};

const SESSION_LOOKUP_BUDGET: Duration = Duration::from_secs(1);

fn agent_kind(name: &str) -> Option<AgentKind> {
    serde_json::from_value(serde_json::Value::String(name.to_owned())).ok()
}

fn session_candidates<'a>(
    event: &'a TaskEvent,
    job: Option<&'a JobSessionRoutes>,
) -> [(Option<&'a str>, Option<AgentKind>); 3] {
    let original = job.and_then(|job| job.session_id.as_deref());
    let followup = job.and_then(|job| job.followup_session_id.as_deref());
    let job_backend = job.and_then(|job| agent_kind(job.agent.as_deref()?));
    let event_backend = event
        .actor_ref
        .strip_prefix("agent:")
        .and_then(|name| agent_kind(name.split(':').next()?));
    let reference = event.session_ref.as_deref();
    [
        (
            reference,
            event_backend.or(job_backend.filter(|_| reference == original)),
        ),
        (
            followup,
            job_backend
                .filter(|_| followup == original)
                .or(event_backend.filter(|_| followup == reference)),
        ),
        (original, job_backend),
    ]
}

impl Engine {
    pub(in crate::engine) async fn task_session_destinations(
        &self,
        event: &TaskEvent,
    ) -> Result<TaskNotificationRecipients, EngineError> {
        let job = if let Some(job_id) = event.job_id.as_deref()
            && let Some(service) = self.tasks.backend.as_deref()
        {
            service
                .store()
                .job_session_routes(job_id)
                .await
                .map_err(error)?
        } else {
            None
        };
        let owner = notification_actor_owner(event);
        let mut references = HashSet::new();
        let mut tried = HashSet::new();
        let mut fallback_session = None;
        for (reference, backend) in session_candidates(event, job.as_ref()) {
            let Some(reference) = reference.filter(|value| !value.is_empty()) else {
                continue;
            };
            if !references.insert((reference, backend)) {
                continue;
            }
            let Some(session) = self.task_notification_session(reference, backend).await? else {
                continue;
            };
            if tried.insert(session.clone()) {
                let routes = self.task_routes_for_session(&session, owner).await?;
                if !routes.is_empty() {
                    return Ok(TaskNotificationRecipients {
                        session_title: Some(self.task_notification_title(&session).await),
                        destinations: routes,
                    });
                }
                // A direct chat may be attached to an unrelated session.
                fallback_session.get_or_insert(session);
            }
        }
        let chats = self.task_notification_direct_chats(owner).await?;
        let session_title = match fallback_session {
            Some(session) if !chats.is_empty() => {
                Some(self.task_notification_title(&session).await)
            }
            _ => None,
        };
        Ok(TaskNotificationRecipients {
            session_title,
            destinations: chats
                .into_iter()
                .map(|(chat, owner)| (chat, Some(owner)))
                .collect(),
        })
    }

    async fn task_notification_title(&self, session: &SessionId) -> String {
        self.sessions
            .refresh_session_title(self.agent.clone(), session)
            .await;
        self.sessions.await_background_title(session).await;
        // A preview can contain prompt text that should not be copied into notifications.
        self.sessions
            .named_title(session)
            .await
            .unwrap_or_else(|| crate::engine::short_identifier(session.native_str()).to_owned())
    }

    async fn task_notification_session(
        &self,
        reference: &str,
        backend: Option<AgentKind>,
    ) -> Result<Option<SessionId>, EngineError> {
        let native = SessionId::new(reference);
        if let Some(key) = SessionKey::decode(&native) {
            return Ok(Some(key.encode()));
        }
        let backends = self.agent.session_backends();
        if let Some(backend) = backend {
            // A standalone adapter stores native IDs without a registry prefix.
            if backends.is_empty() && self.agent.display_name() == backend.display_name() {
                return Ok(Some(native));
            }
            return Ok(Some(SessionKey::new(backend, native).encode()));
        }
        if backends.is_empty() {
            return Ok(Some(native));
        }
        self.unambiguous_notification_session(&native, &backends)
            .await
    }

    async fn unambiguous_notification_session(
        &self,
        native: &SessionId,
        backends: &[AgentKind],
    ) -> Result<Option<SessionId>, EngineError> {
        let mut recorded = None;
        for backend in AgentKind::ALL {
            let scoped = SessionKey::new(backend, native.clone()).encode();
            let known = self.sessions.bound_conversation(&scoped).await.is_some()
                || self.state.has_saved_session_route(&scoped).await?;
            if known && recorded.replace(scoped).is_some() {
                return Ok(None);
            }
        }
        let Some(recorded) = recorded else {
            return Ok(None);
        };
        if let [backend] = backends
            && SessionKey::new(*backend, native.clone()).encode() == recorded
        {
            return Ok(Some(recorded));
        }
        // A raw identifier can name another backend's live session even if it
        // has no IM route. An empty completed search permits the unique stored
        // identity, including an exited or otherwise unlisted session.
        let lookup = tokio::time::timeout(
            SESSION_LOOKUP_BUDGET,
            self.agent.lookup_native_session(native),
        )
        .await;
        let confirmed = match lookup {
            Ok(Ok(live)) => live.is_none_or(|live| live == recorded),
            Err(_) | Ok(Err(_)) => false,
        };
        Ok(confirmed.then_some(recorded))
    }

    async fn task_routes_for_session(
        &self,
        session: &SessionId,
        actor: Option<&str>,
    ) -> Result<Vec<(ConversationRef, Option<String>)>, EngineError> {
        let mut live_flat = None;
        if let Some(live) = self.sessions.bound_conversation(session).await
            && let Some(owner) = self.authorized_task_destination(&live, actor, true).await?
            && self.sessions.current(&live).await.as_ref() == Some(session)
        {
            if live.topic_parts().is_some() {
                return Ok(vec![(live, owner)]);
            }
            live_flat = Some((live, owner));
        }
        let mut routes = Vec::new();
        for stored in self.state.session_topics_for_session(session).await? {
            let topic = stored.parent.with_topic_root(&stored.root);
            if let Some(owner) = self
                .authorized_task_destination(&topic, actor, false)
                .await?
                && self
                    .state
                    .current_session(&topic)
                    .await?
                    .is_none_or(|current| &current == session)
            {
                routes.push((topic, owner));
            }
        }
        if !routes.is_empty() {
            return Ok(routes);
        }
        if let Some(route) = live_flat {
            return Ok(vec![route]);
        }
        if let Some(flat) = self.state.saved_session_binding(session).await?
            && flat.topic_parts().is_none()
            && let Some(owner) = self.authorized_task_destination(&flat, actor, true).await?
            && self.state.current_session(&flat).await?.as_ref() == Some(session)
            && self
                .sessions
                .current(&flat)
                .await
                .is_none_or(|current| &current == session)
        {
            routes.push((flat, owner));
        }
        Ok(routes)
    }

    async fn authorized_task_destination(
        &self,
        conversation: &ConversationRef,
        actor: Option<&str>,
        allow_legacy_binding: bool,
    ) -> Result<Option<Option<String>>, EngineError> {
        let Some(transport) = self.transports.get(&conversation.channel) else {
            return Ok(None);
        };
        let parent = conversation.topic_parts().map(|(parent, _)| parent);
        if parent
            .as_ref()
            .is_some_and(|parent| !transport.supports_session_topics(parent))
        {
            return Ok(None);
        }
        let mut owner = self.state.conversation_owner(conversation).await?;
        if owner.is_none()
            && let Some(parent) = parent.as_ref()
        {
            owner = self.state.conversation_owner(parent).await?;
        }
        let authorized = if let Some(owner) = owner.as_deref() {
            actor.is_none_or(|actor| actor == owner)
                && transport.accepts_lifecycle_recipient(owner).await
        } else {
            allow_legacy_binding && actor.is_none()
        };
        Ok(authorized.then_some(owner))
    }
}
