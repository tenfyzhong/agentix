use crate::{Cli, Command, EventCommand, ObsidianCommand, ProjectCommand, RoutingCommand, memory};
use agentix_memory::{IpcClient, IpcServer, MemoryLocation, RequestHandler, ServiceConfig};
use agentix_task::{Config, Service};
use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use clap::Parser;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{IsTerminal, Read},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    sync::{Mutex, RwLock, mpsc, oneshot, watch},
    task::{JoinSet, LocalSet},
};

mod client_latency;
mod decisions;
pub(crate) mod logging;
#[cfg(unix)]
mod login_environment;
mod rpc;

#[test]
fn request_futures_leave_stack_space_for_nested_mutations() {
    fn future_size<A, B, F>(_: fn(A, B) -> F) -> usize {
        size_of::<F>()
    }

    // Both paths run on the Windows main thread. In debug builds each
    // enclosing future can require several stack temporaries when polled.
    let handle = future_size(Application::handle);
    let command = future_size(crate::dispatch_task_command);
    assert!(
        handle <= 8 * 1024 && command <= 8 * 1024,
        "request handler: {handle} bytes, task command: {command} bytes"
    );
}

pub async fn serve(cli: &Cli) -> Result<Value> {
    #[cfg(unix)]
    login_environment::reexec().await?;
    let path = cli.config_path()?;
    let config = logging::LoggingConfig::load(&path)?;
    let _log_guard = logging::init(&config)?;
    let result = LocalSet::new().run_until(run(&path, config)).await;
    match &result {
        Ok(_) => tracing::info!("taskix service stopped"),
        Err(error) => tracing::error!(error = %format!("{error:#}"), "taskix service failed"),
    }
    result
}

fn limits() -> ServiceConfig {
    ServiceConfig {
        max_query_concurrency: 48,
        max_request_bytes: 4 * 1024 * 1024,
        max_response_bytes: 8 * 1024 * 1024,
        ..ServiceConfig::default()
    }
}

pub async fn forward(cli: &Cli) -> Result<Value> {
    let path = cli.config_path()?;
    let mut args = std::env::args_os()
        .skip(1)
        .map(|arg| {
            arg.into_string()
                .map_err(|_| anyhow::anyhow!("Taskix service arguments must be UTF-8"))
        })
        .collect::<Result<Vec<_>>>()?;
    if matches!(cli.command, Command::Hook { .. })
        && cli.session.is_none()
        && !std::io::stdin().is_terminal()
    {
        let mut input = String::new();
        std::io::stdin().read_to_string(&mut input)?;
        let event: Value = serde_json::from_str(&input)?;
        let session = event["session_id"]
            .as_str()
            .context("hook requires session_id")?;
        args.splice(0..0, ["--session".into(), session.into()]);
    }
    let timeout = match &cli.command {
        Command::Memory {
            action: crate::memory_command::MemoryCommand::Receipt { wait_seconds, .. },
        } => Duration::from_secs((*wait_seconds).min(300) + 15),
        Command::Memory {
            action: crate::memory_command::MemoryCommand::Ask { .. },
        } => Duration::from_secs(70),
        _ => Duration::from_secs(30),
    };
    let client =
        IpcClient::new(&path, limits()).context("select the configuration used by taskix serve")?;
    client
        .call_with_timeout(
            json!({"op":"command","cwd":cli.cwd()?,"args":args}),
            timeout,
        )
        .await
}

async fn run(path: &Path, logging: logging::LoggingConfig) -> Result<Value> {
    let path = path
        .canonicalize()
        .context("initialize Taskix with taskix init first")?;
    let config = Config::load(&path)?;
    ensure!(
        config.storage.path.is_file(),
        "task database must be initialized before taskix serve"
    );
    let server = IpcServer::bind(&path, limits())?;
    let tasks = Service::open(config).await?.with_deferred_projections();
    tasks.store().set_background_maintenance(false);
    let location = MemoryLocation::load(&path)?;
    let metrics = crate::telemetry::load_config(&path)?;
    let _metrics = crate::telemetry::start(&metrics, &location).await?;
    let app = Arc::new(Application {
        path: path.clone(),
        tasks: RwLock::new(tasks.clone()),
        location: location.clone(),
        logging: logging.clone(),
        metrics,
        client_latency: client_latency::ClientLatency::default(),
        decisions: RwLock::new(Arc::new(decisions::Decisions::load(&path))),
        generation: RwLock::new(agentix_task::new_id("config")),
        reload: Mutex::new(()),
        maintenance_error: RwLock::new(None),
    });
    let (stop, shutdown) = watch::channel(false);
    let memory = location.enabled.then(|| {
        let stopping = shutdown.clone();
        let store = tasks.store().clone();
        tokio::task::spawn_local(async move {
            if let Err(error) =
                memory::daemon::serve(&path, location, logging, store, stopping).await
            {
                tracing::error!(%error, "Taskix Memory stopped");
            }
        })
    });
    let maintenance = tokio::spawn(app.clone().maintain());
    let (requests, inbox) = mpsc::channel(48);
    let dispatcher = tokio::task::spawn_local(app.dispatch(inbox));
    tracing::info!(endpoint = %server.path().display(), "Taskix service listening");
    let mut serving = Box::pin(server.serve(Arc::new(Endpoint(requests)), shutdown));
    let result = tokio::select! {
        result = &mut serving => result,
        result = memory::daemon::shutdown_signal() => {
            stop.send_replace(true);
            result.and(serving.await)
        }
    };
    stop.send_replace(true);
    dispatcher.abort();
    let _ = dispatcher.await;
    maintenance.abort();
    let _ = maintenance.await;
    if let Some(memory) = memory {
        memory.await?;
    }
    result?;
    Ok(json!({"stopped":true}))
}

struct Application {
    path: PathBuf,
    tasks: RwLock<Service>,
    location: MemoryLocation,
    logging: logging::LoggingConfig,
    metrics: agentix_metrics::Config,
    client_latency: client_latency::ClientLatency,
    decisions: RwLock<Arc<Result<Option<decisions::Decisions>>>>,
    generation: RwLock<String>,
    reload: Mutex<()>,
    maintenance_error: RwLock<Option<String>>,
}

#[derive(Deserialize)]
struct CommandRequest {
    args: Vec<String>,
    cwd: PathBuf,
}

struct Request {
    body: Value,
    reply: oneshot::Sender<Result<Value>>,
}

struct Endpoint(mpsc::Sender<Request>);

#[async_trait]
impl RequestHandler for Endpoint {
    async fn handle(&self, request: Value) -> Result<Value> {
        let (reply, result) = oneshot::channel();
        self.0
            .try_send(Request {
                body: request,
                reply,
            })
            .map_err(|_| anyhow::anyhow!("Taskix service is busy or shutting down"))?;
        result.await.context("Taskix service stopped")?
    }
}

impl Application {
    async fn host_settings(&self) -> Result<Value> {
        if std::env::var("TASKIX_TOML_SETTINGS").as_deref() != Ok("1") {
            return Ok(Value::Null);
        }
        let decisions = self.decisions.read().await;
        Ok(json!({
            "task_language": std::env::var("TASKIX_LANG").ok(),
            "antigravity_data_dir": std::env::var("TASKIX_ANTIGRAVITY_DATA_DIR").ok(),
            "memory_enabled": self.location.enabled,
            "decisions": decisions.as_ref().as_ref().ok().and_then(Option::as_ref)
                .map(decisions::Decisions::host_settings),
            "decision_metrics_enabled": std::env::var("TASKIX_DECISION_METRICS_ENABLED")
                .is_ok_and(|value| matches!(value.to_ascii_lowercase().as_str(), "true" | "1")),
            "decision_metrics_database": std::env::var("TASKIX_DECISION_METRICS_DB").ok(),
        }))
    }

    async fn dispatch(self: Arc<Self>, mut inbox: mpsc::Receiver<Request>) {
        let mut tasks = JoinSet::new();
        loop {
            tokio::select! {
                request = inbox.recv(), if tasks.len() < 48 => {
                    let Some(request) = request else { break };
                    let app = self.clone();
                    tasks.spawn_local(async move {
                        let result = app.handle(request.body).await;
                        let _ = request.reply.send(result);
                    });
                }
                Some(result) = tasks.join_next(), if !tasks.is_empty() => {
                    if let Err(error) = result {
                        tracing::error!(%error, "Taskix request handler stopped");
                    }
                }
            }
        }
    }

    async fn handle(&self, request: Value) -> Result<Value> {
        if request.get("jsonrpc").is_some() || request.get("method").is_some() {
            return Ok(self.rpc(request).await);
        }
        match request["op"].as_str() {
            Some("client_latency") => {
                let sample = serde_json::from_value(request["sample"].clone())?;
                self.client_latency.record(sample)?;
                Ok(Value::Null)
            }
            Some("command") => self.command(serde_json::from_value(request)?).await,
            Some("status") => Ok(json!({
                "tasks":{"online":true,"database_exists":true,
                    "maintenance_error":*self.maintenance_error.read().await},
                "memory":{"enabled":self.location.enabled},
                "decisions": self.decision_status().await,
            })),
            Some("host_settings") => self.host_settings().await,
            Some("decision") => {
                let config = self.decisions.read().await.clone();
                let decisions = config
                    .as_ref()
                    .as_ref()
                    .map_err(|_| anyhow::anyhow!("invalid Taskix Decision configuration"))?
                    .as_ref()
                    .context("Taskix Decisions is disabled")?;
                decisions.evaluate(serde_json::from_value(request)?).await
            }
            Some("reload") => self.reload().await,
            _ => anyhow::bail!("invalid Taskix service operation"),
        }
    }

    async fn decision_status(&self) -> Value {
        match self.decisions.read().await.as_ref() {
            Ok(Some(decisions)) => decisions.status(),
            Ok(None) => json!({"enabled":false,"configured":false}),
            Err(error) => json!({"enabled":true,"configured":false,"error":error.to_string()}),
        }
    }

    async fn command(&self, request: CommandRequest) -> Result<Value> {
        ensure!(
            request.cwd.is_absolute(),
            "command cwd must be an absolute path"
        );
        let mut cli = Cli::try_parse_from(std::iter::once("taskix".into()).chain(request.args))
            .map_err(|error| {
                anyhow::anyhow!("invalid Taskix command arguments ({:?})", error.kind())
            })?;
        ensure!(
            !cli.offline,
            "offline commands are available only in the Taskix CLI"
        );
        cli.request_cwd = Some(request.cwd);
        if let Some(path) = &cli.config {
            ensure!(
                cli.resolve_path(path)?.canonicalize()? == self.path,
                "select configuration when connecting to the service"
            );
        }
        self.execute(cli).await
    }

    async fn execute(&self, mut cli: Cli) -> Result<Value> {
        cli.config = Some(self.path.clone());
        let tasks = self.tasks.read().await.clone();
        if let Some(result) = crate::excluded_context(&cli, &tasks.config().tracking)? {
            return Ok(result);
        }
        let started = Instant::now();
        let result = match &cli.command {
            Command::Project {
                action: ProjectCommand::Check { path },
            } => {
                let tracking = tasks.config().tracking.check(&cli.resolve_path(path)?)?;
                Ok(crate::response(json!({"tracking":tracking})))
            }
            Command::Obsidian {
                action: ObsidianCommand::Connection,
            } => Ok(crate::response(
                json!({"protocol_version":1,"documents":tasks.config().documents}),
            )),
            Command::Memory { action } => Ok(crate::response(memory::run(&cli, action).await?)),
            Command::Routing {
                action: RoutingCommand::Metrics { action },
            } => Ok(crate::response(crate::metrics::run(action).await?)),
            Command::Init(_)
            | Command::Serve
            | Command::Reload
            | Command::Doctor
            | Command::Status
            | Command::Env { .. }
            | Command::Completions { .. }
            | Command::Obsidian {
                action: ObsidianCommand::Setup { .. },
            }
            | Command::Event {
                action: EventCommand::Worker { .. },
            } => {
                anyhow::bail!("command is available only in the Taskix CLI")
            }
            Command::Hook { .. } if cli.session.is_none() => {
                anyhow::bail!("hook requests require --session")
            }
            _ => crate::dispatch_task_command(&cli, &tasks).await,
        };
        tracing::debug!(
            elapsed_ms = started.elapsed().as_millis(),
            ok = result.is_ok(),
            "Taskix command"
        );
        result
    }

    async fn maintain(self: Arc<Self>) {
        let mut tick = tokio::time::interval(Duration::from_millis(500));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            let tasks = self.tasks.read().await.clone();
            let started = Instant::now();
            let result = async {
                tasks.store().reap_expired().await?;
                if tasks.store().has_pending_documents().await? {
                    tasks.sync_pending_documents().await?;
                    tracing::debug!(
                        elapsed_ms = started.elapsed().as_millis(),
                        "Taskix documents synchronized"
                    );
                }
                if tasks.store().maintenance_requested().await? {
                    tasks.store().run_event_maintenance().await?;
                }
                Ok::<_, anyhow::Error>(())
            }
            .await;
            let latest = result.err().map(|error| format!("{error:#}"));
            let mut current = self.maintenance_error.write().await;
            if *current != latest {
                if let Some(error) = &latest {
                    tracing::warn!(%error, "Taskix maintenance will retry");
                }
                *current = latest;
            }
        }
    }

    async fn reload(&self) -> Result<Value> {
        let _reload = self.reload.lock().await;
        let config = Config::load(&self.path)?;
        let current = self.tasks.read().await.clone();
        ensure!(
            config.storage.path == current.config().storage.path
                && json!(config.documents) == json!(current.config().documents),
            "changing task storage or documents requires restarting taskix serve"
        );
        ensure!(
            logging::LoggingConfig::load(&self.path)? == self.logging,
            "changing logging requires restarting taskix serve"
        );
        ensure!(
            crate::telemetry::load_config(&self.path)? == self.metrics,
            "changing metrics requires restarting taskix serve"
        );
        let location = MemoryLocation::load(&self.path)?;
        ensure!(
            location.enabled == self.location.enabled && location.path == self.location.path,
            "changing Memory enablement or storage requires restarting taskix serve"
        );
        let updated = Service::new(config, current.store().clone())?.with_deferred_projections();
        let decisions = decisions::Decisions::load(&self.path)?;
        if location.enabled {
            IpcClient::new(&location.path, location.service)?
                .call(json!({"op":"reload"}))
                .await?;
        }
        *self.tasks.write().await = updated;
        *self.decisions.write().await = Arc::new(Ok(decisions));
        *self.generation.write().await = agentix_task::new_id("config");
        Ok(json!({"reloaded":true}))
    }
}

pub async fn reload(cli: &Cli) -> Result<Value> {
    IpcClient::new(&cli.config_path()?, limits())?
        .call(json!({"op":"reload"}))
        .await
}

/// Inspect the resident service and optional capabilities without starting them.
pub async fn diagnostics(cli: &Cli, doctor: bool) -> Result<Value> {
    let path = cli.config_path()?;
    let action = if doctor {
        crate::memory_command::MemoryCommand::Doctor
    } else {
        crate::memory_command::MemoryCommand::Status
    };
    let resident = async {
        IpcClient::new(&path, limits())?
            .call_with_timeout(json!({"op":"status"}), Duration::from_secs(1))
            .await
    };
    let (resident, memory, metrics) =
        tokio::join!(resident, memory::run(cli, &action), metrics_status(&path));
    let resident = resident.unwrap_or_default();
    let mut memory = memory.unwrap_or_else(
        |_| json!({"online":false,"error":"could not inspect Memory configuration or storage"}),
    );
    memory["enabled"] = json!(resident["memory"]["enabled"].as_bool().or_else(|| {
        MemoryLocation::load(&path)
            .ok()
            .map(|location| location.enabled)
    }));
    let decisions = if resident.is_null() {
        match decisions::Decisions::load(&path) {
            Ok(Some(decisions)) => decisions.status(),
            Ok(None) => json!({"enabled":false,"configured":false}),
            Err(error) => json!({"enabled":true,"configured":false,"error":error.to_string()}),
        }
    } else {
        resident["decisions"].clone()
    };
    let mut tasks = resident["tasks"].clone();
    let storage = agentix_task::StorageConfig::load(&path);
    tasks["online"] = json!(tasks["online"] == true);
    tasks["database_exists"] = json!(storage.as_ref().is_ok_and(|config| config.path.is_file()));
    if doctor {
        let checks = async {
            let config = Config::load(&path)?;
            ensure!(config.storage.path.is_file(), "initialize Taskix with taskix init");
            let store = agentix_task::Store::open_read_only(&config.storage.path).await?;
            let service = Service::new(config, store)?;
            Ok::<_, anyhow::Error>(crate::doctor(&service).await?["result"].clone())
        }.await.unwrap_or_else(|_| json!({"healthy":false,"error":"cannot validate task storage or Obsidian documents"}));
        tasks
            .as_object_mut()
            .expect("task diagnostics")
            .extend(checks.as_object().expect("task checks").clone());
    }
    Ok(
        json!({"online":tasks["online"],"tasks":tasks,"memory":memory,"decisions":decisions,"metrics":metrics}),
    )
}

async fn metrics_status(path: &std::path::Path) -> Value {
    let Ok(config) = crate::telemetry::load_config(path) else {
        return json!({"configuration_valid":false,"online":false,
            "error":"invalid metrics configuration; check enabled and loopback listen address"});
    };
    let endpoint = format!("http://{}/metrics", config.listen);
    let online = if config.enabled {
        probe_metrics(&endpoint).await.unwrap_or(false)
    } else {
        false
    };
    json!({"enabled":config.enabled,"configuration_valid":true,"listen":config.listen,
        "endpoint":endpoint,"online":online})
}

async fn probe_metrics(endpoint: &str) -> Result<bool> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(2))
        .build()?;
    let mut response = client.get(endpoint).send().await?.error_for_status()?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            body.len() + chunk.len() <= 1024 * 1024,
            "metrics response too large"
        );
        body.extend_from_slice(&chunk);
    }
    Ok(std::str::from_utf8(&body)?
        .lines()
        .any(|line| line.starts_with("taskix_build_info{")))
}
