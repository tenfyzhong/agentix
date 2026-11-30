use super::workspace_picker::Picker;
// Workspace browser and mutation orchestration.
use super::{
    ActionButton, ActionStyle, ConversationRef, Engine, EngineError, MultiplexerMutation,
    MultiplexerSession, MultiplexerSnapshot, MultiplexerTarget, MultiplexerUiAction,
    MultiplexerWindow, OutboundView, PaneSplitDirection, SessionId, UiAction, Uuid, ViewStatus,
    is_shell_command, multiplexer_root_body, multiplexer_window_body, plural,
};

impl Engine {
    pub(super) async fn select_multiplexer_backend(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        kind: &str,
    ) -> Result<(), EngineError> {
        let kind = super::parse_backend(kind)?;
        if !self.agent.workspace_backends().contains(&kind) {
            return Err(EngineError::InvalidInput(
                "Agent backend is not configured for terminal workspaces".into(),
            ));
        }
        self.multiplexer
            .selected
            .lock()
            .await
            .insert(conversation.clone(), kind);
        self.show_multiplexer_root(conversation, owner_id).await
    }

    pub(super) async fn multiplexer_backend(
        &self,
        conversation: &ConversationRef,
    ) -> Option<crate::AgentKind> {
        self.multiplexer
            .selected
            .lock()
            .await
            .get(conversation)
            .copied()
    }

    async fn ensure_multiplexer_backend(&self, conversation: &ConversationRef) {
        let backends = self.agent.workspace_backends();
        if self.multiplexer_backend(conversation).await.is_none() {
            let attached = self
                .sessions
                .current(conversation)
                .await
                .and_then(|id| crate::SessionKey::decode(&id))
                .map(|key| key.agent);
            // Browsing and empty pane creation only need a workspace runtime.
            // The launch backend is chosen explicitly after the pane exists.
            if let Some(kind) = attached
                .filter(|kind| backends.contains(kind))
                .or_else(|| backends.first().copied())
            {
                self.multiplexer
                    .selected
                    .lock()
                    .await
                    .insert(conversation.clone(), kind);
            }
        }
    }

    pub(super) async fn show_multiplexer_root(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
    ) -> Result<(), EngineError> {
        self.ensure_multiplexer_backend(conversation).await;
        let Some(workspace) = self
            .multiplexer
            .runtime(self.agent.as_ref(), conversation)
            .await
        else {
            self.send_view(
                conversation,
                &OutboundView {
                    sections: Vec::new(),
                    title: "Terminal multiplexer".into(),
                    subtitle: Some("Unsupported".into()),
                    body: format!(
                        "{} does not support terminal multiplexer management.",
                        self.agent.display_name()
                    ),
                    status: ViewStatus::Warning,
                    actions: Vec::new(),
                },
            )
            .await?;
            return Ok(());
        };
        let snapshot = workspace.snapshot().await?;
        let Some(snapshot) = snapshot else {
            self.send_view(
                conversation,
                &OutboundView {
                    sections: Vec::new(),
                    title: "Terminal multiplexer".into(),
                    subtitle: Some("Not running".into()),
                    body: format!("The {} server is unavailable.", self.multiplexer_kind),
                    status: ViewStatus::Muted,
                    actions: Vec::new(),
                },
            )
            .await?;
            return Ok(());
        };
        let current = self
            .sessions
            .bindings
            .lock()
            .await
            .current_session(conversation)
            .cloned();
        let (_, window_count, pane_count) = multiplexer_root_body(&snapshot, current.as_ref());
        let picker = Picker::default();
        let mut actions = self
            .multiplexer_root_actions(conversation, owner_id, &snapshot, &picker)
            .await;
        let management = actions.split_off(snapshot.sessions.len());
        let items = snapshot
            .sessions
            .iter()
            .zip(actions)
            .map(|(session, action)| {
                let panes = session
                    .windows
                    .iter()
                    .map(|window| window.panes.len())
                    .sum::<usize>();
                let attached =
                    if super::presentation::multiplexer_session_contains(session, current.as_ref())
                    {
                        " · 📎 **Attached**"
                    } else {
                        ""
                    };
                (
                    session.name.clone(),
                    format!(
                        "{} {} · {panes} {}{attached}",
                        session.windows.len(),
                        plural(session.windows.len(), "window", "windows"),
                        plural(panes, "pane", "panes")
                    ),
                    vec![action],
                )
            })
            .collect();
        self.send_workspace_picker(
            conversation,
            &picker,
            items,
            OutboundView {
                sections: Vec::new(),
                title: format!("Terminal · {}", self.multiplexer_kind),
                subtitle: Some(format!(
                    "{} sessions · {window_count} windows · {pane_count} panes",
                    snapshot.sessions.len()
                )),
                body: "Choose a session above, or create a new one.".into(),
                status: ViewStatus::Info,
                actions: management,
            },
        )
        .await
    }

    pub(super) async fn multiplexer_root_actions(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        snapshot: &MultiplexerSnapshot,
        picker: &Picker,
    ) -> Vec<ActionButton> {
        let mut actions = Vec::new();
        let action_group = Uuid::new_v4().simple().to_string();
        let default_directory = self
            .multiplexer
            .default_directory(self.agent.as_ref(), conversation)
            .await;
        for session in &snapshot.sessions {
            let token = self
                .issue_picker_action(
                    picker,
                    conversation,
                    owner_id,
                    &action_group,
                    UiAction::Multiplexer(
                        self.multiplexer_backend(conversation).await,
                        MultiplexerUiAction::ShowSession {
                            session_id: session.id.clone(),
                        },
                    ),
                )
                .await;
            actions.push(ActionButton {
                url: None,
                disabled: false,
                label: "Select".into(),
                token,
                style: ActionStyle::Default,
            });
        }
        for (label, action) in [
            (
                "+ Session",
                MultiplexerUiAction::BeginCreate(MultiplexerMutation {
                    target: MultiplexerTarget::NewSession {
                        name: "shell".into(),
                        cwd: default_directory,
                    },
                    launch_agent: false,
                }),
            ),
            ("Refresh", MultiplexerUiAction::ShowRoot),
        ] {
            let token = self
                .issue_picker_action(
                    picker,
                    conversation,
                    owner_id,
                    &action_group,
                    UiAction::Multiplexer(self.multiplexer_backend(conversation).await, action),
                )
                .await;
            actions.push(ActionButton {
                url: None,
                disabled: false,
                label: label.into(),
                token,
                style: ActionStyle::Primary,
            });
        }
        actions
    }

    pub(super) async fn show_multiplexer_session(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        session_id: &str,
    ) -> Result<(), EngineError> {
        let snapshot = self.required_multiplexer_snapshot(conversation).await?;
        let session = snapshot
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .cloned()
            .ok_or_else(|| {
                EngineError::InvalidInput("multiplexer session no longer exists".into())
            })?;
        let current = self
            .sessions
            .bindings
            .lock()
            .await
            .current_session(conversation)
            .cloned();
        let picker = Picker::default();
        let mut actions = self
            .multiplexer_session_actions(conversation, owner_id, &session, &picker)
            .await;
        let management = actions.split_off(session.windows.len());
        let items = session
            .windows
            .iter()
            .zip(actions)
            .map(|(window, action)| {
                let summary = format!(
                    "{} {}",
                    window.panes.len(),
                    plural(window.panes.len(), "pane", "panes")
                );
                let details =
                    multiplexer_window_body(window, current.as_ref(), self.agent.display_name());
                (
                    window.name.clone(),
                    format!("{summary}\n\n{details}"),
                    vec![action],
                )
            })
            .collect();
        self.send_workspace_picker(
            conversation,
            &picker,
            items,
            OutboundView {
                sections: Vec::new(),
                title: format!("{} · {}", self.multiplexer_kind, session.name),
                subtitle: Some(format!(
                    "{} {}",
                    session.windows.len(),
                    plural(session.windows.len(), "window", "windows")
                )),
                body: if session.windows.is_empty() {
                    "No windows. Create a window to get started."
                } else {
                    "Choose a window above, or create a new one."
                }
                .into(),
                status: ViewStatus::Info,
                actions: management,
            },
        )
        .await
    }

    pub(super) async fn multiplexer_session_actions(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        session: &MultiplexerSession,
        picker: &Picker,
    ) -> Vec<ActionButton> {
        let mut actions = Vec::new();
        let action_group = Uuid::new_v4().simple().to_string();
        let default_directory = self
            .multiplexer
            .default_directory(self.agent.as_ref(), conversation)
            .await;
        for window in &session.windows {
            let token = self
                .issue_picker_action(
                    picker,
                    conversation,
                    owner_id,
                    &action_group,
                    UiAction::Multiplexer(
                        self.multiplexer_backend(conversation).await,
                        MultiplexerUiAction::ShowWindow {
                            session_id: session.id.clone(),
                            window_id: window.id.clone(),
                        },
                    ),
                )
                .await;
            actions.push(ActionButton {
                url: None,
                disabled: false,
                label: "Select".into(),
                token,
                style: ActionStyle::Default,
            });
        }
        for (label, action) in [
            (
                "+ Window",
                MultiplexerUiAction::BeginCreate(MultiplexerMutation {
                    target: MultiplexerTarget::NewWindow {
                        session_id: session.id.clone(),
                        name: "shell".into(),
                        cwd: default_directory,
                    },
                    launch_agent: false,
                }),
            ),
            ("← Back", MultiplexerUiAction::ShowRoot),
        ] {
            let token = self
                .issue_picker_action(
                    picker,
                    conversation,
                    owner_id,
                    &action_group,
                    UiAction::Multiplexer(self.multiplexer_backend(conversation).await, action),
                )
                .await;
            actions.push(ActionButton {
                url: None,
                disabled: false,
                label: label.into(),
                token,
                style: ActionStyle::Primary,
            });
        }
        actions
    }

    pub(super) async fn show_multiplexer_window(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        session_id: &str,
        window_id: &str,
    ) -> Result<(), EngineError> {
        let snapshot = self.required_multiplexer_snapshot(conversation).await?;
        let session = snapshot
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .cloned()
            .ok_or_else(|| {
                EngineError::InvalidInput("multiplexer session no longer exists".into())
            })?;
        let window = session
            .windows
            .iter()
            .find(|window| window.id == window_id)
            .cloned()
            .ok_or_else(|| {
                EngineError::InvalidInput("multiplexer window no longer exists".into())
            })?;
        let current = self
            .sessions
            .bindings
            .lock()
            .await
            .current_session(conversation)
            .cloned();
        let picker = Picker::default();
        let action_group = Uuid::new_v4().simple().to_string();
        let pane_actions = self
            .multiplexer_pane_actions(
                conversation,
                owner_id,
                &window,
                current.as_ref(),
                &action_group,
                &picker,
            )
            .await?;
        let items = window
            .panes
            .iter()
            .zip(pane_actions)
            .map(|(pane, actions)| {
                (
                    format!("{} · {}", pane.index, pane.current_command),
                    super::presentation::multiplexer_pane_body(
                        pane,
                        current.as_ref(),
                        self.agent.display_name(),
                    ),
                    actions,
                )
            })
            .collect();
        let mut actions = self
            .multiplexer_split_actions(conversation, owner_id, &window, &action_group, &picker)
            .await?;
        let back_token = self
            .issue_picker_action(
                &picker,
                conversation,
                owner_id,
                &action_group,
                UiAction::Multiplexer(
                    self.multiplexer_backend(conversation).await,
                    MultiplexerUiAction::ShowSession {
                        session_id: session.id.clone(),
                    },
                ),
            )
            .await;
        actions.push(ActionButton {
            url: None,
            disabled: false,
            label: "← Back".into(),
            token: back_token,
            style: ActionStyle::Primary,
        });
        self.send_workspace_picker(
            conversation,
            &picker,
            items,
            OutboundView {
                sections: Vec::new(),
                title: format!(
                    "{} · {} · {}",
                    self.multiplexer_kind, session.name, window.name
                ),
                subtitle: Some(format!(
                    "{} {}",
                    window.panes.len(),
                    plural(window.panes.len(), "pane", "panes")
                )),
                body: "Choose a pane above, or split this window.".into(),
                status: ViewStatus::Info,
                actions,
            },
        )
        .await
    }

    pub(super) async fn multiplexer_pane_actions(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        window: &MultiplexerWindow,
        current: Option<&SessionId>,
        action_group: &str,
        picker: &Picker,
    ) -> Result<Vec<Vec<ActionButton>>, EngineError> {
        let mut actions = Vec::new();
        let topics = self.topic_mode(conversation);
        for pane in &window.panes {
            let (label, action) = if let Some(session) = &pane.agent_session {
                if topics {
                    actions.push(vec![
                        self.topic_picker_button(conversation, owner_id, session, picker)
                            .await?,
                    ]);
                    continue;
                }
                if Some(session) == current {
                    actions.push(Vec::new());
                    continue;
                }
                ("Attach".into(), UiAction::Attach(session.clone()))
            } else if is_shell_command(&pane.current_command) {
                (
                    "Run agent".into(),
                    UiAction::Multiplexer(
                        self.multiplexer_backend(conversation).await,
                        MultiplexerUiAction::ChooseAgent {
                            pane_id: pane.id.clone(),
                        },
                    ),
                )
            } else {
                actions.push(Vec::new());
                continue;
            };
            let token = self
                .issue_picker_action(picker, conversation, owner_id, action_group, action)
                .await;
            actions.push(vec![ActionButton {
                url: None,
                disabled: false,
                label,
                token,
                style: ActionStyle::Default,
            }]);
        }
        Ok(actions)
    }

    pub(super) async fn multiplexer_split_actions(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        window: &MultiplexerWindow,
        action_group: &str,
        picker: &Picker,
    ) -> Result<Vec<ActionButton>, EngineError> {
        let pane_id = window
            .panes
            .iter()
            .find(|pane| pane.active)
            .or_else(|| window.panes.first())
            .map(|pane| pane.id.clone())
            .ok_or_else(|| EngineError::InvalidInput("multiplexer window has no panes".into()))?;
        let mut actions = Vec::new();
        let default_directory = self
            .multiplexer
            .default_directory(self.agent.as_ref(), conversation)
            .await;
        for (label, direction) in [
            ("Split ↔", PaneSplitDirection::Horizontal),
            ("Split ↕", PaneSplitDirection::Vertical),
        ] {
            let action = UiAction::Multiplexer(
                self.multiplexer_backend(conversation).await,
                MultiplexerUiAction::BeginCreate(MultiplexerMutation {
                    target: MultiplexerTarget::SplitPane {
                        pane_id: pane_id.clone(),
                        direction,
                        cwd: default_directory.clone(),
                    },
                    launch_agent: false,
                }),
            );
            let token = self
                .issue_picker_action(picker, conversation, owner_id, action_group, action)
                .await;
            actions.push(ActionButton {
                url: None,
                disabled: false,
                label: label.into(),
                token,
                style: ActionStyle::Primary,
            });
        }
        Ok(actions)
    }

    pub(super) async fn required_multiplexer_snapshot(
        &self,
        conversation: &ConversationRef,
    ) -> Result<MultiplexerSnapshot, EngineError> {
        self.multiplexer
            .runtime(self.agent.as_ref(), conversation)
            .await
            .ok_or_else(|| EngineError::InvalidInput("workspace runtime is unavailable".into()))?
            .snapshot()
            .await?
            .ok_or_else(|| {
                EngineError::InvalidInput(format!("{} is no longer running", self.multiplexer_kind))
            })
    }

    pub(super) async fn handle_multiplexer_action(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        action: MultiplexerUiAction,
    ) -> Result<(), EngineError> {
        match action {
            MultiplexerUiAction::ShowRoot => {
                self.show_multiplexer_root(conversation, owner_id).await
            }
            MultiplexerUiAction::ShowSession { session_id } => {
                self.show_multiplexer_session(conversation, owner_id, &session_id)
                    .await
            }
            MultiplexerUiAction::ShowWindow {
                session_id,
                window_id,
            } => {
                self.show_multiplexer_window(conversation, owner_id, &session_id, &window_id)
                    .await
            }
            MultiplexerUiAction::ChooseAgent { pane_id } => {
                self.show_multiplexer_agent_picker(conversation, owner_id, &pane_id)
                    .await
            }
            MultiplexerUiAction::BeginCreate(mutation) => {
                self.begin_directory_draft(conversation, owner_id, mutation)
                    .await
            }
            MultiplexerUiAction::Directory { id, action } => {
                self.handle_directory_action(conversation, owner_id, &id, action)
                    .await
            }
        }
    }

    pub(super) async fn launch_multiplexer_agent(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        backend: Option<crate::AgentKind>,
        pane_id: String,
    ) -> Result<(), EngineError> {
        if let Some(kind) = backend {
            if !self.agent.workspace_backends().contains(&kind) {
                return Err(EngineError::InvalidAction);
            }
            self.multiplexer
                .selected
                .lock()
                .await
                .insert(conversation.clone(), kind);
        }
        self.execute_multiplexer_mutation(
            conversation,
            owner_id,
            MultiplexerMutation {
                target: MultiplexerTarget::ExistingPane { pane_id },
                launch_agent: true,
            },
        )
        .await
    }

    async fn show_multiplexer_agent_picker(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        pane_id: &str,
    ) -> Result<(), EngineError> {
        let mut view = OutboundView::text(
            format!("Terminal · {}", self.multiplexer_kind),
            format!("Pane `{pane_id}` is ready. Choose the agent to launch."),
        );
        let group = Uuid::new_v4().simple().to_string();
        let backends = self.agent.workspace_backends();
        let choices = if backends.is_empty() {
            vec![None]
        } else {
            backends.into_iter().map(Some).collect()
        };
        for backend in choices {
            let token = self
                .issue_action(
                    conversation,
                    owner_id,
                    &group,
                    UiAction::MultiplexerLaunch(backend, pane_id.into()),
                )
                .await;
            view.actions.push(ActionButton {
                url: None,
                disabled: false,
                label: backend
                    .map_or(self.agent.display_name(), crate::AgentKind::display_name)
                    .into(),
                token,
                style: ActionStyle::Default,
            });
        }
        self.send_view(conversation, &view).await?;
        Ok(())
    }

    pub(super) async fn execute_multiplexer_mutation(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        mutation: MultiplexerMutation,
    ) -> Result<(), EngineError> {
        let result = match self
            .multiplexer
            .runtime(self.agent.as_ref(), conversation)
            .await
            .ok_or_else(|| EngineError::InvalidInput("workspace runtime is unavailable".into()))?
            .mutate(mutation)
            .await
        {
            Ok(result) => result,
            Err(error) => {
                self.send_view(
                    conversation,
                    &OutboundView {
                        sections: Vec::new(),
                        title: format!("Terminal · {}", self.multiplexer_kind),
                        subtitle: Some("Operation failed".into()),
                        body: error.to_string(),
                        status: ViewStatus::Error,
                        actions: Vec::new(),
                    },
                )
                .await?;
                return Ok(());
            }
        };
        if result.session.is_none() && !result.pane_id.is_empty() {
            return self
                .show_multiplexer_agent_picker(conversation, owner_id, &result.pane_id)
                .await;
        }
        let subtitle = if let Some(session) = result.session {
            let session_id = session.id.clone();
            let old = self
                .sessions
                .bindings
                .lock()
                .await
                .current_session(conversation)
                .cloned();
            let old_active = if let Some(old) = &old {
                self.turns.active.lock().await.contains_key(old)
            } else {
                false
            };
            self.sessions
                .cache
                .lock()
                .await
                .insert(session_id.clone(), session);
            let destination = self
                .topic_for_session(conversation, owner_id, &session_id)
                .await?;
            let pending = if destination == *conversation {
                None
            } else {
                self.tasks
                    .issue_executions
                    .lock()
                    .await
                    .remove(conversation)
            };
            if let Some(mut pending) = pending {
                pending.epoch = self.sessions.epoch(&destination).await;
                self.tasks
                    .issue_executions
                    .lock()
                    .await
                    .insert(destination.clone(), pending);
            }
            let conversation = &destination;
            self.bind_subscribed_session(conversation, &session_id, old_active)
                .await?;
            Box::pin(self.resume_issue_execution(conversation, &session_id, true)).await?;
            format!("Attached · {}", self.session_label(&session_id).await)
        } else {
            "Created".into()
        };
        self.send_view(
            conversation,
            &OutboundView {
                sections: Vec::new(),
                title: format!("Terminal · {}", self.multiplexer_kind),
                subtitle: Some(subtitle),
                body: result.message,
                status: ViewStatus::Success,
                actions: Vec::new(),
            },
        )
        .await?;
        Ok(())
    }
}
