//! Local management stream for a proxy whose lifetime is independent of serve.
use super::{AgentEvent, ClientBinding, ClientRegistry, Connection, State, questions};
use agentix_domain::InteractionRequest;
use anyhow::{Context, bail, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{broadcast, mpsc, oneshot, watch};

const VERSION: u32 = 1;
const MAX_FRAME: usize = 16 * 1024 * 1024;
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);
const CONTENT_INTERVAL: Duration = Duration::from_millis(100);
const REPLACEMENT_TIMEOUT: Duration = Duration::from_mins(2);

#[derive(Default)]
pub(super) struct Follower {
    active: AtomicBool,
    commands: watch::Sender<Option<mpsc::Sender<PendingCommand>>>,
    cursor: Mutex<Option<(String, u64)>>,
}

struct FollowGuard<'a> {
    registry: &'a ClientRegistry,
    follower: &'a Follower,
}

impl Drop for FollowGuard<'_> {
    fn drop(&mut self) {
        self.follower.commands.send_replace(None);
        let mut state = self.registry.state.lock().unwrap();
        state.connections.clear();
        state.content_versions.clear();
        state
            .lifecycle
            .retain(|(_, event)| !matches!(event, AgentEvent::InteractionRequested(_)));
        for (_, question) in std::mem::take(&mut state.questions) {
            state.publish(questions::resolved(&question.request));
        }
        drop(state);
        self.registry.wake();
        self.follower.active.store(false, Ordering::Release);
    }
}

#[derive(Serialize, Deserialize)]
enum SourceFrame {
    Hello { version: u32, epoch: String },
    Registry(RegistryUpdate),
    Content(Vec<ContentUpdate>),
    Prompt(AgentEvent),
    CommandResult(bool),
}

#[derive(Serialize, Deserialize)]
struct RegistryUpdate {
    sequence: u64,
    bindings: Vec<Binding>,
    lifecycle: Vec<(u64, AgentEvent)>,
    questions: Vec<InteractionRequest>,
    resolved: VecDeque<String>,
}

#[derive(Serialize, Deserialize)]
struct Binding {
    client: ClientBinding,
    previous: Option<(String, u64)>,
}

#[derive(Serialize, Deserialize)]
struct ContentUpdate {
    session: String,
    background: bool,
}

#[derive(Serialize, Deserialize)]
enum Command {
    Switch {
        session: String,
        client_id: String,
        pending: bool,
    },
    CompleteQuestion {
        id: Value,
    },
}

struct PendingCommand {
    command: Command,
    reply: oneshot::Sender<bool>,
}

struct FrameReader<T> {
    inner: BufReader<T>,
    partial: Vec<u8>,
}

impl<T: AsyncRead + Unpin> FrameReader<T> {
    fn new(inner: T) -> Self {
        Self {
            inner: BufReader::new(inner),
            partial: Vec::new(),
        }
    }

    async fn read<M: DeserializeOwned>(&mut self) -> anyhow::Result<Option<M>> {
        // read_until preserves bytes on cancellation inside select. Keep that
        // partial frame across calls and count it against the limit.
        let remaining = MAX_FRAME - self.partial.len();
        let count = (&mut self.inner)
            .take(remaining as u64)
            .read_until(b'\n', &mut self.partial)
            .await?;
        if count == 0 && self.partial.is_empty() {
            return Ok(None);
        }
        ensure!(
            self.partial.last() == Some(&b'\n'),
            "incomplete or oversized Codex mirror frame"
        );
        let decoded = serde_json::from_slice(&self.partial)?;
        self.partial.clear();
        Ok(Some(decoded))
    }
}

async fn write_frame<T: AsyncWrite + Unpin>(
    writer: &mut T,
    frame: &impl Serialize,
) -> anyhow::Result<()> {
    let mut bytes = serde_json::to_vec(frame)?;
    ensure!(bytes.len() < MAX_FRAME, "oversized Codex mirror frame");
    bytes.push(b'\n');
    tokio::time::timeout(WRITE_TIMEOUT, writer.write_all(&bytes))
        .await
        .context("Codex mirror write timed out")??;
    Ok(())
}

pub(super) fn source_epoch() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let ordinal = NEXT.fetch_add(1, Ordering::Relaxed);
    let time = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{}-{time}-{ordinal}", std::process::id())
}

impl ClientRegistry {
    /// Create an initially disconnected registry that follows an independent proxy.
    #[must_use]
    pub fn mirror() -> Self {
        Self {
            follower: Some(Arc::default()),
            ..Self::default()
        }
    }

    /// Wait until the first snapshot of the current management connection is applied.
    pub async fn mirror_ready(&self) {
        if let Some(follower) = &self.follower {
            let _ = follower
                .commands
                .subscribe()
                .wait_for(Option::is_some)
                .await;
        }
    }

    pub(super) fn follower_is_ready(&self) -> bool {
        self.follower
            .as_ref()
            .is_none_or(|state| state.commands.borrow().is_some())
    }

    /// Serve one management connection accepted on the proxy's private listener.
    pub async fn serve_mirror(&self, stream: UnixStream) -> anyhow::Result<()> {
        ensure!(!self.is_mirror(), "cannot export a mirrored Codex registry");
        let (reader, mut writer) = stream.into_split();
        let mut reader = FrameReader::new(reader);
        let mut changed = self.subscribe();
        let mut content = self.subscribe_content();
        let mut prompts = self.subscribe_prompts();
        let mut content_due = None;

        write_frame(
            &mut writer,
            &SourceFrame::Hello {
                version: VERSION,
                epoch: self.epoch.get_or_init(source_epoch).clone(),
            },
        )
        .await?;
        let (mut sequence, frame) = self.registry_frame(0);
        write_frame(&mut writer, &frame).await?;
        let (mut content_sequence, frame) = self.content_frame(0);
        if let Some(frame) = frame {
            write_frame(&mut writer, &frame).await?;
        }

        loop {
            tokio::select! {
                command = reader.read::<Command>() => {
                    let Some(command) = command? else { return Ok(()) };
                    let result = match command {
                        Command::Switch { session, client_id, pending } =>
                            self.set_requested_switch(&session, &client_id, pending),
                        Command::CompleteQuestion { id } => {
                            self.complete_question(&id);
                            true
                        }
                    };
                    write_frame(&mut writer, &SourceFrame::CommandResult(result)).await?;
                }
                result = changed.changed() => {
                    result?;
                    self.write_registry_update(&mut writer, &mut sequence).await?;
                }
                result = content.changed(), if content_due.is_none() => {
                    result?;
                    content_due = Some(tokio::time::Instant::now() + CONTENT_INTERVAL);
                }
                () = async {
                    if let Some(deadline) = content_due {
                        tokio::time::sleep_until(deadline).await;
                    }
                }, if content_due.is_some() => {
                    content_due = None;
                    content.borrow_and_update();
                    let (latest, frame) = self.content_frame(content_sequence);
                    content_sequence = latest;
                    if let Some(frame) = frame {
                        write_frame(&mut writer, &frame).await?;
                    }
                }
                prompt = prompts.recv() => {
                    match prompt {
                        Ok(prompt) => {
                            // A user item can arrive immediately after the
                            // response that first establishes its owner.
                            if changed.has_changed()? {
                                changed.borrow_and_update();
                                self.write_registry_update(&mut writer, &mut sequence).await?;
                            }
                            write_frame(&mut writer, &SourceFrame::Prompt(prompt)).await?;
                        },
                        // A missed live prompt is recovered from turn history.
                        Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => return Ok(()),
                    }
                }
            }
        }
    }

    /// Follow the authoritative registry until EOF, cancellation, or a protocol error.
    pub async fn follow_mirror(&self, stream: UnixStream) -> anyhow::Result<()> {
        let follower = self
            .follower
            .as_ref()
            .context("expected a Codex mirror registry")?;
        ensure!(
            !follower.active.swap(true, Ordering::AcqRel),
            "a Codex mirror connection is already active"
        );
        let _guard = FollowGuard {
            registry: self,
            follower,
        };
        let (reader, mut writer) = stream.into_split();
        let mut reader = FrameReader::new(reader);
        let (epoch, snapshot) = tokio::time::timeout(WRITE_TIMEOUT, async {
            let Some(SourceFrame::Hello {
                version: VERSION,
                epoch,
            }) = reader.read().await?
            else {
                bail!("invalid Codex mirror handshake");
            };
            let Some(SourceFrame::Registry(snapshot)) = reader.read().await? else {
                bail!("Codex mirror is missing its initial snapshot");
            };
            Ok((epoch, snapshot))
        })
        .await
        .context("Codex mirror handshake timed out")??;
        self.apply_registry(follower, &epoch, snapshot);
        let (sender, mut commands) = mpsc::channel::<PendingCommand>(16);
        follower.commands.send_replace(Some(sender));
        self.wake();
        let mut in_flight = None;
        let mut command_deadline = tokio::time::Instant::now();

        loop {
            tokio::select! {
                frame = reader.read::<SourceFrame>() => {
                    let Some(frame) = frame? else { return Ok(()) };
                    match frame {
                        SourceFrame::Hello { .. } => bail!("unexpected Codex mirror handshake"),
                        SourceFrame::Registry(update) => self.apply_registry(follower, &epoch, update),
                        SourceFrame::Content(updates) => self.apply_content(updates),
                        SourceFrame::Prompt(event @ AgentEvent::UserMessage { .. }) => {
                            let _ = self.prompts.send(event);
                        }
                        SourceFrame::Prompt(_) => bail!("invalid Codex mirror prompt"),
                        SourceFrame::CommandResult(accepted) => {
                            let Some(reply): Option<oneshot::Sender<bool>> = in_flight.take() else {
                                bail!("unexpected Codex mirror command response");
                            };
                            let _ = reply.send(accepted);
                        }
                    }
                }
                Some(PendingCommand { command, reply }) = commands.recv(), if in_flight.is_none() => {
                    if !reply.is_closed() {
                        write_frame(&mut writer, &command).await?;
                        in_flight = Some(reply);
                        command_deadline = tokio::time::Instant::now() + COMMAND_TIMEOUT;
                    }
                }
                () = tokio::time::sleep_until(command_deadline), if in_flight.is_some() => {
                    bail!("Codex mirror command response timed out");
                }
            }
        }
    }

    pub(super) async fn request_remote_switch(
        &self,
        session: &str,
        client_id: &str,
        pending: bool,
    ) -> bool {
        self.send_command(Command::Switch {
            session: session.into(),
            client_id: client_id.into(),
            pending,
        })
        .await
    }

    pub(super) async fn complete_remote_question(&self, id: &Value) {
        self.send_command(Command::CompleteQuestion { id: id.clone() })
            .await;
    }

    async fn send_command(&self, command: Command) -> bool {
        let Some(sender) = self
            .follower
            .as_ref()
            .and_then(|state| state.commands.borrow().clone())
        else {
            return false;
        };
        tokio::time::timeout(COMMAND_TIMEOUT, async {
            let (reply, result) = oneshot::channel();
            sender.send(PendingCommand { command, reply }).await.ok()?;
            result.await.ok()
        })
        .await
        .ok()
        .flatten()
        .unwrap_or(false)
    }

    async fn write_registry_update(
        &self,
        writer: &mut (impl AsyncWrite + Unpin),
        sequence: &mut u64,
    ) -> anyhow::Result<()> {
        let (latest, frame) = self.registry_frame(*sequence);
        write_frame(writer, &frame).await?;
        *sequence = latest;
        Ok(())
    }

    fn registry_frame(&self, sequence: u64) -> (u64, SourceFrame) {
        let state = self.state.lock().unwrap();
        let bindings = state
            .connections
            .iter()
            .map(|(&id, connection)| Binding {
                client: ClientBinding::for_connection(id, connection),
                previous: connection.previous.as_ref().and_then(|(session, since)| {
                    let remaining = REPLACEMENT_TIMEOUT.checked_sub(since.elapsed())?;
                    Some((session.clone(), u64::try_from(remaining.as_millis()).ok()?))
                }),
            })
            .collect();
        let lifecycle = state
            .lifecycle
            .iter()
            .filter(|(index, event)| *index > sequence && !is_question_event(event))
            .cloned()
            .collect();
        let questions = state
            .questions
            .values()
            .map(|question| question.request.clone())
            .collect();
        (
            state.sequence,
            SourceFrame::Registry(RegistryUpdate {
                sequence: state.sequence,
                bindings,
                lifecycle,
                questions,
                resolved: state.resolved_questions.clone(),
            }),
        )
    }

    fn content_frame(&self, sequence: u64) -> (u64, Option<SourceFrame>) {
        let state = self.state.lock().unwrap();
        let updates = state
            .content_versions
            .iter()
            .filter(|(_, (content, _))| *content > sequence)
            .map(|(session, (_, background))| ContentUpdate {
                session: session.clone(),
                background: *background > sequence,
            })
            .collect::<Vec<_>>();
        (
            state.content_sequence,
            (!updates.is_empty()).then_some(SourceFrame::Content(updates)),
        )
    }

    fn apply_registry(&self, follower: &Follower, epoch: &str, update: RegistryUpdate) {
        let mut cursor = follower.cursor.lock().unwrap();
        let prior_sequence = cursor
            .as_ref()
            .filter(|(source, _)| source == epoch)
            .map(|(_, sequence)| *sequence);
        if prior_sequence.is_some_and(|sequence| update.sequence < sequence) {
            return;
        }
        let mut state = self.state.lock().unwrap();
        if prior_sequence.is_none() {
            state.resolved_questions.clear();
        }
        state.connections = update
            .bindings
            .into_iter()
            .map(|binding| {
                let ClientBinding {
                    connection_id,
                    client_id,
                    pid,
                    client_name,
                    sessions,
                } = binding.client;
                let previous = binding.previous.and_then(|(session, remaining)| {
                    let age = REPLACEMENT_TIMEOUT.saturating_sub(Duration::from_millis(remaining));
                    Some((session, Instant::now().checked_sub(age)?))
                });
                (
                    connection_id,
                    Connection {
                        client_id,
                        pid,
                        client_name,
                        sessions: sessions.into_iter().collect(),
                        previous,
                        ..Connection::default()
                    },
                )
            })
            .collect();
        super::prune_content_versions(&mut state);
        for (sequence, event) in update.lifecycle {
            if sequence > prior_sequence.unwrap_or(0) {
                state.publish(event);
            }
        }
        apply_questions(&mut state, update.questions, update.resolved);
        *cursor = Some((epoch.to_owned(), update.sequence));
        drop(state);
        self.wake();
    }

    fn apply_content(&self, updates: Vec<ContentUpdate>) {
        let mut state = self.state.lock().unwrap();
        let mut background = false;
        for update in updates {
            state.content_sequence = state.content_sequence.wrapping_add(1);
            let sequence = state.content_sequence;
            let entry = state.content_versions.entry(update.session).or_default();
            entry.0 = sequence;
            if update.background {
                entry.1 = sequence;
                background = true;
            }
        }
        let sequence = state.content_sequence;
        drop(state);
        self.content_changed.send_replace(sequence);
        if background {
            self.background_changed.send_replace(sequence);
        }
    }
}

fn apply_questions(
    state: &mut State,
    requests: Vec<InteractionRequest>,
    resolved: VecDeque<String>,
) {
    for key in resolved {
        questions::remember_resolution(state, key);
    }
    let active = requests
        .into_iter()
        .map(|request| (request.rpc_id.to_string(), request))
        .filter(|(key, _)| !state.resolved_questions.contains(key))
        .collect::<HashMap<_, _>>();
    for (key, question) in std::mem::take(&mut state.questions) {
        if active.contains_key(&key) {
            state.questions.insert(key, question);
        } else {
            state.publish(questions::resolved(&question.request));
        }
    }
    for (key, request) in active {
        if !state.questions.contains_key(&key) {
            state.publish(AgentEvent::InteractionRequested(request.clone()));
            state
                .questions
                .insert(key, questions::PendingQuestion::mirrored(request));
        }
    }
}

fn is_question_event(event: &AgentEvent) -> bool {
    matches!(
        event,
        AgentEvent::InteractionRequested(_) | AgentEvent::InteractionResolved { .. }
    )
}
