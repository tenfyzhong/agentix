mod terminal;
pub use native_control::{
    codex_terminal_input_with, select_codex_checkout_with, send_codex_exit_with,
    send_codex_new_with,
};
pub use terminal::{TerminalControl, TerminalSnapshot, verify_foreground};
// Backend-independent terminal inventory, validation and workspace management.
mod directories;
mod launch;
pub use launch::{interactive_login_shell_argv, persistent_launch_argv};
#[cfg(all(test, unix))]
mod interaction_tests;
mod interactions;
mod native_control;
#[cfg(all(test, unix))]
mod native_exit_tests;
pub use interactions::{
    TerminalInteractions, inspect_terminal_interaction, inspect_terminal_interaction_with,
    parse_terminal_interaction, respond_terminal_interaction, respond_terminal_interaction_with,
};
/// Internal PID marker set only when the service re-execs with its login environment.
#[doc(hidden)]
pub const SERVICE_ENVIRONMENT_PID: &str = "AGENTIX_SERVICE_ENVIRONMENT_PID";

/// True only in the process whose environment was initialized, not its children.
#[doc(hidden)]
#[must_use]
pub fn service_environment_loaded() -> bool {
    std::env::var(SERVICE_ENVIRONMENT_PID).as_deref() == Ok(std::process::id().to_string().as_str())
}

mod terminal_command;
#[cfg(test)]
use native_control::validate_codex_prompt;
pub use native_control::{
    CodexCheckoutChoice, CodexNewSessionOutcome, codex_terminal_input, select_codex_checkout,
    send_codex_exit, send_codex_new,
};
pub use terminal_command::terminal_command_output;

use agentix_domain::{
    MultiplexerKind, MultiplexerMutation, MultiplexerPane, MultiplexerSession, MultiplexerSnapshot,
    MultiplexerTarget, MultiplexerWindow, SessionId, SessionSummary, TerminalLocation,
};
use async_trait::async_trait;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use thiserror::Error;

/// Map processes to pane roots in the local process tree, including shell and
/// launcher descendants that are absent from the multiplexer inventory.
pub async fn process_locations_for_roots<S: std::hash::BuildHasher>(
    roots: &HashMap<u32, TerminalLocation, S>,
) -> Result<HashMap<u32, TerminalLocation>, MultiplexerError> {
    if roots.is_empty() {
        return Ok(HashMap::new());
    }
    let mut command = tokio::process::Command::new("ps");
    command.args(["-A", "-o", "pid=,ppid="]).kill_on_drop(true);
    let output = terminal_command_output(&mut command).await?;
    if !output.status.success() {
        return Err(MultiplexerError::Backend(
            "Cannot read the local process tree".into(),
        ));
    }
    Ok(process_descendants(
        roots,
        &String::from_utf8_lossy(&output.stdout),
    ))
}

#[must_use]
pub fn process_descendants<T: Clone, S: std::hash::BuildHasher>(
    roots: &HashMap<u32, T, S>,
    processes: &str,
) -> HashMap<u32, T> {
    let parents: HashMap<u32, u32> = processes
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            Some((fields.next()?.parse().ok()?, fields.next()?.parse().ok()?))
        })
        .collect();
    let mut result = HashMap::new();
    for &pid in parents.keys() {
        let mut current = pid;
        let mut seen = HashSet::new();
        while current != 0 && seen.insert(current) {
            if let Some(location) = roots.get(&current) {
                result.insert(pid, location.clone());
                break;
            }
            current = parents.get(&current).copied().unwrap_or_default();
        }
    }
    result
}

#[derive(Debug, Error)]
pub enum MultiplexerError {
    #[error("terminal operation failed: {0}")]
    Backend(String),
    #[error("invalid multiplexer target: {0}")]
    InvalidTarget(String),
    #[error("invalid multiplexer name: use 1-64 ASCII letters, numbers, '.', '_' or '-'")]
    InvalidName,
    #[error("workspace is unavailable: {0}")]
    InvalidWorkspace(String),
    #[error("pane {pane_id} is busy running {command}")]
    BusyPane { pane_id: String, command: String },
}

#[derive(Debug, Clone)]
pub struct PreparedMutation {
    pub mutation: MultiplexerMutation,
    pub cwd: PathBuf,
}
#[derive(Debug, Clone)]
pub struct MultiplexerOutcome {
    pub location: TerminalLocation,
}

#[async_trait]
pub trait MultiplexerDriver: std::fmt::Debug + Send + Sync {
    async fn inspect_interaction(
        &self,
        _agent: agentix_domain::AgentKind,
        _pid: u32,
    ) -> Result<Option<agentix_domain::TerminalInteraction>, MultiplexerError> {
        Ok(None)
    }
    async fn respond_interaction(
        &self,
        _agent: agentix_domain::AgentKind,
        _pid: u32,
        _expected: &agentix_domain::TerminalInteraction,
        _response: agentix_domain::TerminalInteractionResponse,
    ) -> Result<(), MultiplexerError> {
        Err(MultiplexerError::Backend(
            "Terminal interaction is unavailable".into(),
        ))
    }
    fn kind(&self) -> MultiplexerKind;
    async fn inventory(&self, start: bool) -> Result<Option<Vec<PaneState>>, MultiplexerError>;
    async fn execute(
        &self,
        prepared: &PreparedMutation,
        argv: Option<&[String]>,
    ) -> Result<MultiplexerOutcome, MultiplexerError>;
    async fn codex_terminal_input(
        &self,
        _pid: u32,
        _clear: Option<&str>,
    ) -> Result<Option<String>, MultiplexerError> {
        Err(MultiplexerError::Backend(
            "Terminal input inspection is unavailable".into(),
        ))
    }
    async fn new_codex_session(
        &self,
        _pid: u32,
    ) -> Result<CodexNewSessionOutcome, MultiplexerError> {
        Err(MultiplexerError::Backend(
            "Native session control is unavailable".into(),
        ))
    }
    async fn exit_codex_session(&self, _pid: u32) -> Result<(), MultiplexerError> {
        Err(MultiplexerError::Backend(
            "Native agent exit is unavailable; start Codex inside the configured rmux, tmux, or Rex"
                .into(),
        ))
    }
    async fn select_codex_checkout(
        &self,
        _pid: u32,
        _choice: CodexCheckoutChoice,
    ) -> Result<(), MultiplexerError> {
        Err(MultiplexerError::Backend(
            "Terminal checkout selection is unavailable".into(),
        ))
    }
    async fn process_locations(&self) -> Result<HashMap<u32, TerminalLocation>, MultiplexerError> {
        Ok(self
            .inventory(false)
            .await?
            .unwrap_or_default()
            .into_iter()
            .filter_map(|pane| {
                pane.foreground_pid
                    .map(|pid| (pid, terminal_location(&pane)))
            })
            .collect())
    }
}

fn inventory_metric(kind: MultiplexerKind) -> agentix_metrics::Operation {
    use agentix_metrics::Operation;
    match kind {
        MultiplexerKind::Tmux => Operation::TmuxInventory,
        MultiplexerKind::Rmux => Operation::RmuxInventory,
        MultiplexerKind::Rex => Operation::RexInventory,
    }
}

fn control_metric(kind: MultiplexerKind) -> agentix_metrics::Operation {
    use agentix_metrics::Operation;
    match kind {
        MultiplexerKind::Tmux => Operation::TmuxControl,
        MultiplexerKind::Rmux => Operation::RmuxControl,
        MultiplexerKind::Rex => Operation::RexControl,
    }
}

/// The configured driver is shared with background discovery clones.
#[derive(Debug, Clone)]
pub struct WorkspaceManager {
    driver: Arc<RwLock<Option<Arc<dyn MultiplexerDriver>>>>,
    argv: Vec<String>,
    cwd_argument: Option<String>,
    default_directory: PathBuf,
}

impl WorkspaceManager {
    #[must_use]
    pub fn new(argv: Vec<String>, default_directory: &Path) -> Self {
        Self {
            driver: Arc::default(),
            argv,
            cwd_argument: None,
            default_directory: default_directory.into(),
        }
    }
    pub fn set_argv(&mut self, argv: Vec<String>) {
        self.argv = argv;
    }
    /// Pass the revalidated pane directory explicitly to agents that need it.
    pub fn set_cwd_argument(&mut self, argument: &str) {
        self.cwd_argument = Some(argument.into());
    }
    pub fn set_driver(&self, driver: Arc<dyn MultiplexerDriver>) {
        *self.driver.write().expect("multiplexer driver lock") = Some(driver);
    }
    fn driver(&self) -> Result<Arc<dyn MultiplexerDriver>, MultiplexerError> {
        self.driver
            .read()
            .expect("multiplexer driver lock")
            .clone()
            .ok_or_else(|| MultiplexerError::Backend("multiplexer is not configured".into()))
    }
    #[must_use]
    pub fn kind(&self) -> MultiplexerKind {
        self.driver
            .read()
            .expect("multiplexer driver lock")
            .as_ref()
            .map_or(MultiplexerKind::default(), |d| d.kind())
    }
    #[must_use]
    pub fn default_directory(&self) -> &Path {
        &self.default_directory
    }
    #[must_use]
    pub fn launch_argv(&self) -> &[String] {
        &self.argv
    }
    pub async fn snapshot(
        &self,
        sessions: &[SessionSummary],
    ) -> Result<Option<MultiplexerSnapshot>, MultiplexerError> {
        let driver = self.driver()?;
        Ok(agentix_metrics::global()
            .track(inventory_metric(driver.kind()), driver.inventory(true))
            .await?
            .map(|panes| snapshot_from_inventory(&panes, &sessions_by_pane(sessions))))
    }
    pub async fn process_locations(
        &self,
    ) -> Result<HashMap<u32, TerminalLocation>, MultiplexerError> {
        let Ok(driver) = self.driver() else {
            return Ok(HashMap::new());
        };
        agentix_metrics::global()
            .track(inventory_metric(driver.kind()), driver.process_locations())
            .await
    }
    pub async fn codex_terminal_input(
        &self,
        pid: u32,
        clear: Option<&str>,
    ) -> Result<Option<String>, MultiplexerError> {
        let driver = self.driver()?;
        agentix_metrics::global()
            .track(
                control_metric(driver.kind()),
                driver.codex_terminal_input(pid, clear),
            )
            .await
    }
    pub async fn new_codex_session(
        &self,
        pid: u32,
    ) -> Result<CodexNewSessionOutcome, MultiplexerError> {
        let driver = self.driver()?;
        agentix_metrics::global()
            .track(control_metric(driver.kind()), driver.new_codex_session(pid))
            .await
    }
    pub async fn exit_codex_session(&self, pid: u32) -> Result<(), MultiplexerError> {
        let driver = self.driver()?;
        agentix_metrics::global()
            .track(
                control_metric(driver.kind()),
                driver.exit_codex_session(pid),
            )
            .await
    }
    pub async fn select_codex_checkout(
        &self,
        pid: u32,
        choice: CodexCheckoutChoice,
    ) -> Result<(), MultiplexerError> {
        let driver = self.driver()?;
        agentix_metrics::global()
            .track(
                control_metric(driver.kind()),
                driver.select_codex_checkout(pid, choice),
            )
            .await
    }
    pub async fn pane_exists(&self, location: &TerminalLocation) -> Result<bool, MultiplexerError> {
        let driver = self.driver()?;
        if driver.kind() != location.multiplexer {
            return Ok(false);
        }
        Ok(agentix_metrics::global()
            .track(inventory_metric(driver.kind()), driver.inventory(false))
            .await?
            .unwrap_or_default()
            .iter()
            .any(|p| p.pane_id == location.pane_id))
    }
    pub async fn execute(
        &self,
        prepared: &PreparedMutation,
    ) -> Result<MultiplexerOutcome, MultiplexerError> {
        let driver = self.driver()?;
        let prepared = self.prepare(prepared.mutation.clone()).await?;
        let argv = prepared.mutation.launch_agent.then(|| {
            let mut argv = self.argv.clone();
            if let Some(argument) = &self.cwd_argument {
                argv.push(argument.clone());
                argv.push(prepared.cwd.to_string_lossy().into_owned());
            }
            argv
        });
        agentix_metrics::global()
            .track(
                control_metric(driver.kind()),
                driver.execute(&prepared, argv.as_deref()),
            )
            .await
    }
    pub async fn prepare(
        &self,
        mut mutation: MultiplexerMutation,
    ) -> Result<PreparedMutation, MultiplexerError> {
        let snapshot = self.snapshot(&[]).await?.ok_or_else(|| {
            MultiplexerError::InvalidTarget("multiplexer is not available".into())
        })?;
        let cwd = match &mutation.target {
            MultiplexerTarget::NewSession { name, cwd } => {
                validate_name(name)?;
                resolve_workspace(cwd)?
            }
            MultiplexerTarget::NewWindow {
                session_id,
                name,
                cwd,
            } => {
                validate_name(name)?;
                if !snapshot
                    .sessions
                    .iter()
                    .any(|session| session.id == *session_id)
                {
                    return Err(MultiplexerError::InvalidTarget(format!(
                        "session {session_id} no longer exists"
                    )));
                }
                resolve_workspace(cwd)?
            }
            MultiplexerTarget::SplitPane { pane_id, cwd, .. } => {
                find_pane(&snapshot, pane_id).ok_or_else(|| {
                    MultiplexerError::InvalidTarget(format!("pane {pane_id} no longer exists"))
                })?;
                resolve_workspace(cwd)?
            }
            MultiplexerTarget::ExistingPane { pane_id } => {
                let pane = find_pane(&snapshot, pane_id).ok_or_else(|| {
                    MultiplexerError::InvalidTarget(format!("pane {pane_id} no longer exists"))
                })?;
                if !is_shell_command(&pane.current_command) {
                    return Err(MultiplexerError::BusyPane {
                        pane_id: pane.id.clone(),
                        command: pane.current_command.clone(),
                    });
                }
                resolve_workspace(&pane.cwd)?
            }
        };
        if let MultiplexerTarget::NewSession { name, .. } = &mut mutation.target {
            *name = available_session_name(&snapshot, name);
        }
        if !mutation.launch_agent
            && matches!(mutation.target, MultiplexerTarget::ExistingPane { .. })
        {
            return Err(MultiplexerError::InvalidTarget(
                "an existing pane must launch an agent".into(),
            ));
        }
        Ok(PreparedMutation { mutation, cwd })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneState {
    pub multiplexer: MultiplexerKind,
    pub session_id: String,
    pub session_name: String,
    pub window_id: String,
    pub window_index: u32,
    pub window_name: String,
    pub pane_id: String,
    pub pane_index: u32,
    pub active: bool,
    pub current_command: String,
    pub cwd: String,
    pub foreground_pid: Option<u32>,
}

#[must_use]
pub fn terminal_location(pane: &PaneState) -> TerminalLocation {
    TerminalLocation {
        multiplexer: pane.multiplexer,
        session: pane.session_name.clone(),
        window_index: pane.window_index.to_string(),
        window_name: pane.window_name.clone(),
        pane_index: pane.pane_index.to_string(),
        pane_id: pane.pane_id.clone(),
    }
}

fn snapshot_from_inventory(
    inventory: &[PaneState],
    sessions_by_terminal: &HashMap<(agentix_domain::MultiplexerKind, String), SessionId>,
) -> MultiplexerSnapshot {
    let mut sessions = Vec::<MultiplexerSession>::new();
    for pane in inventory {
        let session_position = sessions
            .iter()
            .position(|session| session.id == pane.session_id)
            .unwrap_or_else(|| {
                sessions.push(MultiplexerSession {
                    id: pane.session_id.clone(),
                    name: pane.session_name.clone(),
                    windows: Vec::new(),
                });
                sessions.len() - 1
            });
        let session = &mut sessions[session_position];
        let window_position = session
            .windows
            .iter()
            .position(|window| window.id == pane.window_id)
            .unwrap_or_else(|| {
                session.windows.push(MultiplexerWindow {
                    id: pane.window_id.clone(),
                    index: pane.window_index.to_string(),
                    name: pane.window_name.clone(),
                    panes: Vec::new(),
                });
                session.windows.len() - 1
            });
        session.windows[window_position]
            .panes
            .push(MultiplexerPane {
                id: pane.pane_id.clone(),
                index: pane.pane_index.to_string(),
                active: pane.active,
                current_command: pane.current_command.clone(),
                cwd: pane.cwd.clone(),
                agent_session: sessions_by_terminal
                    .get(&(pane.multiplexer, pane.pane_id.clone()))
                    .cloned(),
            });
    }
    sessions.sort_by(|left, right| left.name.cmp(&right.name));
    for session in &mut sessions {
        session
            .windows
            .sort_by_key(|window| window.index.parse::<u32>().unwrap_or(u32::MAX));
        for window in &mut session.windows {
            window
                .panes
                .sort_by_key(|pane| pane.index.parse::<u32>().unwrap_or(u32::MAX));
        }
    }
    MultiplexerSnapshot { sessions }
}

#[must_use]
pub fn session_at_location<'a>(
    sessions: &'a [SessionSummary],
    location: &TerminalLocation,
) -> Option<&'a SessionSummary> {
    let mut candidates = sessions.iter().filter(|session| {
        session.terminal.as_ref().is_some_and(|terminal| {
            terminal.multiplexer == location.multiplexer && terminal.pane_id == location.pane_id
        })
    });
    let session = candidates.next()?;
    candidates.next().is_none().then_some(session)
}

#[must_use]
pub fn started_session<'a, S: std::hash::BuildHasher>(
    sessions: &'a [SessionSummary],
    location: &TerminalLocation,
    known_sessions: &HashSet<SessionId, S>,
    cwd: &Path,
) -> Option<&'a SessionSummary> {
    if let Some(session) = session_at_location(sessions, location)
        .filter(|session| !known_sessions.contains(&session.id))
    {
        return Some(session);
    }
    let mut candidates = sessions.iter().filter(|session| {
        !known_sessions.contains(&session.id)
            && session.terminal.is_none()
            && session
                .cwd
                .as_deref()
                .is_some_and(|value| Path::new(value) == cwd)
    });
    let candidate = candidates.next()?;
    candidates.next().is_none().then_some(candidate)
}

fn sessions_by_pane(
    sessions: &[SessionSummary],
) -> HashMap<(agentix_domain::MultiplexerKind, String), SessionId> {
    sessions
        .iter()
        .filter_map(|session| {
            session.terminal.as_ref().map(|terminal| {
                (
                    (terminal.multiplexer, terminal.pane_id.clone()),
                    session.id.clone(),
                )
            })
        })
        .collect()
}

fn find_pane<'a>(snapshot: &'a MultiplexerSnapshot, pane_id: &str) -> Option<&'a MultiplexerPane> {
    snapshot
        .sessions
        .iter()
        .flat_map(|session| &session.windows)
        .flat_map(|window| &window.panes)
        .find(|pane| pane.id == pane_id)
}

fn available_session_name(snapshot: &MultiplexerSnapshot, requested: &str) -> String {
    if !snapshot
        .sessions
        .iter()
        .any(|session| session.name == requested)
    {
        return requested.into();
    }
    (2..=snapshot.sessions.len() + 2)
        .map(|suffix| format!("{requested}-{suffix}"))
        .find(|candidate| {
            !snapshot
                .sessions
                .iter()
                .any(|session| session.name == *candidate)
        })
        .expect("an available session suffix must exist")
}

fn validate_name(name: &str) -> Result<(), MultiplexerError> {
    if !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._-".contains(character))
    {
        Ok(())
    } else {
        Err(MultiplexerError::InvalidName)
    }
}

fn resolve_workspace(value: &str) -> Result<PathBuf, MultiplexerError> {
    let path = if value == "~" {
        dirs::home_dir().ok_or_else(|| MultiplexerError::InvalidWorkspace(value.into()))?
    } else if let Some(suffix) = value.strip_prefix("~/") {
        dirs::home_dir()
            .ok_or_else(|| MultiplexerError::InvalidWorkspace(value.into()))?
            .join(suffix)
    } else {
        PathBuf::from(value)
    };
    if !path.is_dir() {
        return Err(MultiplexerError::InvalidWorkspace(
            path.display().to_string(),
        ));
    }
    std::fs::canonicalize(&path)
        .map_err(|_| MultiplexerError::InvalidWorkspace(path.display().to_string()))
}

pub fn is_shell_command(command: &str) -> bool {
    Path::new(command)
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| {
            matches!(
                name,
                "bash" | "dash" | "elvish" | "fish" | "ksh" | "nu" | "sh" | "tcsh" | "zsh"
            )
        })
}

pub fn command_basename(command: &str) -> String {
    Path::new(command)
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or(command)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentix_domain::SessionStatus;
    fn snapshot() -> MultiplexerSnapshot {
        MultiplexerSnapshot {
            sessions: vec![MultiplexerSession {
                id: "$1".into(),
                name: "agentix".into(),
                windows: vec![MultiplexerWindow {
                    id: "@1".into(),
                    index: "0".into(),
                    name: "codex".into(),
                    panes: Vec::new(),
                }],
            }],
        }
    }

    #[test]
    fn workspace_must_be_a_directory() {
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(resolve_workspace(file.path().to_str().unwrap()).is_err());
    }

    #[test]
    fn known_terminal_cannot_fall_back_to_another_multiplexer() {
        let location = TerminalLocation {
            multiplexer: MultiplexerKind::Tmux,
            session: "work".into(),
            window_index: "0".into(),
            window_name: "agent".into(),
            pane_index: "0".into(),
            pane_id: "%1".into(),
        };
        let mut other = location.clone();
        other.multiplexer = MultiplexerKind::Rmux;
        let sessions = [SessionSummary {
            id: SessionId::new("other"),
            name: None,
            preview: None,
            cwd: Some("/work".into()),
            updated_at: None,
            status: SessionStatus::Active,
            terminal: Some(other),
        }];
        assert!(
            started_session(&sessions, &location, &HashSet::new(), Path::new("/work")).is_none()
        );
    }

    #[test]
    fn default_session_name_gets_the_first_available_suffix() {
        let mut existing = snapshot();
        existing.sessions.push(MultiplexerSession {
            id: "$2".into(),
            name: "codex".into(),
            windows: Vec::new(),
        });
        existing.sessions.push(MultiplexerSession {
            id: "$3".into(),
            name: "codex-2".into(),
            windows: Vec::new(),
        });

        assert_eq!(available_session_name(&existing, "codex"), "codex-3");
    }

    #[test]
    fn converts_driver_inventory_into_the_ui_hierarchy() {
        let base = PaneState {
            multiplexer: MultiplexerKind::Rmux,
            session_id: "$1".into(),
            session_name: "agentix".into(),
            window_id: "@1".into(),
            window_index: 0,
            window_name: "codex".into(),
            pane_id: "%1".into(),
            pane_index: 0,
            active: true,
            current_command: "codex".into(),
            cwd: "/work/agentix".into(),
            foreground_pid: Some(42),
        };
        let inventory = vec![
            base.clone(),
            PaneState {
                pane_id: "%2".into(),
                pane_index: 1,
                active: false,
                current_command: "fish".into(),
                foreground_pid: Some(43),
                ..base
            },
        ];
        let sessions_by_terminal = HashMap::from([(
            (MultiplexerKind::Rmux, "%1".into()),
            SessionId::new("thr_agentix"),
        )]);

        let snapshot = snapshot_from_inventory(&inventory, &sessions_by_terminal);

        assert_eq!(snapshot.sessions.len(), 1);
        assert_eq!(snapshot.sessions[0].windows[0].panes.len(), 2);
        assert!(snapshot.sessions[0].windows[0].panes[0].active);
        assert_eq!(
            snapshot.sessions[0].windows[0].panes[0].agent_session,
            Some(SessionId::new("thr_agentix"))
        );
    }

    #[test]
    fn finds_only_the_session_running_in_the_created_pane() {
        let target = TerminalLocation {
            multiplexer: MultiplexerKind::Rmux,
            session: "agentix".into(),
            window_index: "2".into(),
            window_name: "codex".into(),
            pane_index: "0".into(),
            pane_id: "%9".into(),
        };
        let sessions = [SessionSummary {
            id: SessionId::new("thr_target"),
            name: None,
            preview: None,
            cwd: None,
            updated_at: None,
            status: SessionStatus::Active,
            terminal: Some(target.clone()),
        }];

        assert_eq!(
            session_at_location(&sessions, &target).map(|session| session.id.as_str()),
            Some("thr_target")
        );
    }

    #[test]
    fn finds_the_only_new_session_when_terminal_discovery_is_still_stale() {
        let target = TerminalLocation {
            multiplexer: MultiplexerKind::Rmux,
            session: "agentix".into(),
            window_index: "2".into(),
            window_name: "codex".into(),
            pane_index: "0".into(),
            pane_id: "%9".into(),
        };
        let sessions = [
            SessionSummary {
                id: SessionId::new("thr_existing"),
                name: None,
                preview: None,
                cwd: Some("/work/agentix".into()),
                updated_at: None,
                status: SessionStatus::Active,
                terminal: Some(target.clone()),
            },
            SessionSummary {
                id: SessionId::new("thr_started"),
                name: None,
                preview: None,
                cwd: Some("/work/agentix".into()),
                updated_at: None,
                status: SessionStatus::Active,
                terminal: None,
            },
        ];
        let known = HashSet::from([SessionId::new("thr_existing")]);

        assert_eq!(
            started_session(&sessions, &target, &known, Path::new("/work/agentix"))
                .map(|session| session.id.as_str()),
            Some("thr_started")
        );
    }
}

#[cfg(test)]
mod native_new_tests {
    #[test]
    fn native_new_requires_original_codex_and_empty_prompt() {
        assert!(
            super::validate_codex_prompt("codex|2|1|0|0", "header\n› Ask anything\nfooter").is_ok()
        );
        for state in [
            "zsh|2|1|0|0",
            "codex|8|1|0|0",
            "codex|2|1|1|0",
            "codex|2|1|0|1",
        ] {
            assert!(super::validate_codex_prompt(state, "header\n› draft\nfooter").is_err());
        }
        assert!(
            super::validate_codex_prompt("codex|2|1|0|0", "header\nConfirm action?\nfooter")
                .is_err()
        );
    }
}

#[cfg(all(test, unix))]
mod launch_tests;
