use super::Application;
use crate::{Cli, Command};
use anyhow::{Context, Result, ensure};
use clap::{ArgAction, CommandFactory};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{path::PathBuf, sync::LazyLock};

#[path = "workflow.rs"]
mod workflow;

// Use the same method names, field names, conflicts and defaults as the
// command model. Decode values with serde so JSON types survive dispatch.
static METHODS: LazyLock<clap::Command> = LazyLock::new(|| {
    let mut root = Cli::command().disable_help_subcommand(true);
    root.build();
    root
});

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostContext {
    cwd: PathBuf,
    session: String,
    executor: String,
    turn_id: Option<String>,
    lease_token: Option<String>,
    idempotency_key: Option<String>,
}

#[derive(Default, Deserialize)]
struct Parameters {
    #[serde(flatten)]
    fields: Map<String, Value>,
    project: Option<String>,
    delegated_by: Option<String>,
    expect_revision: Option<i64>,
    idempotency_key: Option<String>,
}

impl Application {
    pub(super) async fn rpc(&self, request: Value) -> Value {
        let id = &request["id"];
        let error = |code: i32, message: String| json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}});
        if request.get("id").is_none() || !(id.is_null() || id.is_string() || id.is_number()) {
            return json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid JSON-RPC request"}});
        }
        let Some(method) = request["method"]
            .as_str()
            .filter(|_| request["jsonrpc"] == "2.0")
        else {
            return error(-32600, "Invalid JSON-RPC request".into());
        };
        if workflow::METHODS.contains(&method) {
            let host = match host_context(&request) {
                Ok(host) => host,
                Err(err) => return error(-32602, err.to_string()),
            };
            let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
            // Ordinary RPCs should not carry the nested scenario future.
            return match Box::pin(self.workflow(method, params, host)).await {
                Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
                Err(err) => error(
                    if err.is::<serde_json::Error>() {
                        -32602
                    } else {
                        -32000
                    },
                    format!("{err:#}"),
                ),
            };
        }
        if method == "task.add-many" {
            let items = match decode_additions(&request) {
                Ok(items) => items,
                Err(err) => return error(-32602, err.to_string()),
            };
            let tasks = self.tasks.read().await.clone();
            return match tasks.add_tasks(items).await {
                Ok((outcomes, failure)) => {
                    let items = outcomes
                        .iter()
                        .map(crate::mutation_response)
                        .collect::<Vec<_>>();
                    let failure =
                        failure.map(|err| json!({"code":-32000,"message":format!("{err:#}")}));
                    let result = crate::response(json!({"items":items,"error":failure}));
                    json!({"jsonrpc":"2.0","id":id,"result":result})
                }
                Err(err) => error(-32000, format!("{err:#}")),
            };
        }
        let mut leaf = &*METHODS;
        for name in method.split('.') {
            let Some(child) = leaf.find_subcommand(name) else {
                return error(-32601, format!("Unknown method {method}"));
            };
            leaf = child;
        }
        if leaf.has_subcommands()
            || leaf.is_hide_set()
            || matches!(
                method,
                "env"
                    | "init"
                    | "serve"
                    | "reload"
                    | "status"
                    | "doctor"
                    | "completions"
                    | "obsidian.setup"
            )
        {
            return error(-32601, format!("Unknown method {method}"));
        }
        let cli = match decode(method, leaf, &request) {
            Ok(cli) => cli,
            Err(err) => return error(-32602, err.to_string()),
        };
        match self.execute(cli).await {
            Ok(value) => json!({"jsonrpc":"2.0","id":id,"result":value}),
            Err(err) => error(-32000, format!("{err:#}")),
        }
    }
}

fn decode_additions(request: &Value) -> Result<Vec<(Value, agentix_task::WriteOptions)>> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Group {
        items: Vec<Value>,
    }
    let Group { items } = serde_json::from_value(request["params"].clone())?;
    ensure!(
        (2..=32).contains(&items.len()),
        "expected 2 to 32 task additions"
    );
    ensure!(
        request["context"]["idempotency_key"].is_null(),
        "supply a key per task"
    );
    let leaf = METHODS
        .find_subcommand("task")
        .and_then(|cmd| cmd.find_subcommand("add"))
        .context("missing task.add method")?;
    items
        .into_iter()
        .map(|params| {
            let cli = decode(
                "task.add",
                leaf,
                &json!({"params":params,"context":request["context"]}),
            )?;
            let Command::Task { action } = &cli.command else {
                anyhow::bail!("expected Task command");
            };
            ensure!(cli.idempotency_key.is_some(), "expected a key per task");
            Ok((crate::task_add_request(action)?, cli.options()))
        })
        .collect()
}

fn host_context(request: &Value) -> Result<HostContext> {
    let host: HostContext = serde_json::from_value(request["context"].clone())?;
    ensure!(
        host.cwd.is_absolute()
            && !host.session.trim().is_empty()
            && !host.executor.trim().is_empty(),
        "Invalid host context"
    );
    ensure!(
        request.get("params").is_none_or(Value::is_object),
        "Expected named JSON parameters"
    );
    Ok(host)
}

fn decode(method: &str, leaf: &clap::Command, request: &Value) -> Result<Cli> {
    let host = host_context(request)?;
    let mut parameters: Parameters = request
        .get("params")
        .cloned()
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default();
    let turn_alias = match method {
        "job.create" | "job.followup" => Some(("conversation_turn", "conversation_turns")),
        "conversation.attach" => Some(("turn", "turns")),
        _ => None,
    };
    if let Some((alias, canonical)) = turn_alias
        && let Some(turns) = parameters.fields.remove(alias)
    {
        ensure!(
            !parameters.fields.contains_key(canonical),
            "Conflicting parameters {alias} and {canonical}"
        );
        parameters.fields.insert(canonical.into(), turns);
    }
    let command = decode_command(method, leaf, parameters.fields)?;
    Ok(Cli {
        command,
        request_cwd: Some(host.cwd),
        config: None,
        json: true,
        offline: false,
        project: parameters.project,
        actor: host.executor.clone(),
        executor: Some(host.executor),
        session: Some(host.session),
        delegated_by: parameters.delegated_by,
        lease_token: host.lease_token,
        expect_revision: parameters.expect_revision,
        idempotency_key: parameters.idempotency_key.or(host.idempotency_key),
    })
}

fn decode_command(
    method: &str,
    leaf: &clap::Command,
    mut params: Map<String, Value>,
) -> Result<Command> {
    let fields: Vec<_> = leaf
        .get_arguments()
        .filter(|arg| {
            !arg.is_global_set()
                && !matches!(arg.get_action(), ArgAction::Help | ArgAction::Version)
        })
        .collect();
    for name in params.keys() {
        ensure!(
            fields.iter().any(|arg| arg.get_id().as_str() == name),
            "Unknown parameter {name}"
        );
    }
    let present = |name: &str| params.get(name).is_some_and(|v| !v.is_null() && v != false);
    for arg in &fields {
        let name = arg.get_id().as_str();
        if present(name) {
            for conflict in leaf.get_arg_conflicts_with(arg) {
                ensure!(
                    !present(conflict.get_id().as_str()),
                    "Conflicting parameters {name} and {}",
                    conflict.get_id()
                );
            }
            let choices = arg.get_possible_values();
            if !choices.is_empty()
                && let Some(value) = params[name].as_str()
            {
                ensure!(
                    choices.iter().any(|choice| choice.matches(value, false)),
                    "Invalid {name}"
                );
            }
        }
        if arg.is_required_set() {
            ensure!(
                present(name) && params[name].as_array().is_none_or(|a| !a.is_empty()),
                "Missing parameter {name}"
            );
        }
    }
    ensure!(
        !present("issue_revision") && !present("issue_content_hash") || present("issue"),
        "Issue guard requires issue"
    );
    ensure!(
        !present("vacuum") || present("apply"),
        "vacuum requires apply"
    );
    if matches!(method, "plan.create" | "plan.revise") {
        ensure!(
            present("file") ^ present("body"),
            "Supply one of body or file"
        );
    }
    if matches!(method, "job.submit" | "task.done" | "task.cancel") {
        ensure!(
            present("review_policy") == present("expect_job_revision"),
            "Completion requires both review_policy and expect_job_revision"
        );
    }
    for (key, range) in [
        ("retain_days", 1..=36500),
        ("interval_seconds", 60..=31_536_000),
    ] {
        if let Some(n) = params.get(key).and_then(Value::as_i64) {
            ensure!(range.contains(&n), "{key} out of range");
        }
    }
    if method.starts_with("routing.metrics.")
        && let Some(n) = params.get("limit").and_then(Value::as_i64)
    {
        ensure!((1..=1000).contains(&n), "limit out of range");
    }
    for arg in &fields {
        let name = arg.get_id().as_str();
        if !params.contains_key(name) {
            if let Some(default) = arg.get_default_values().first() {
                let value = default.to_str().context("Invalid default")?;
                params.insert(
                    name.into(),
                    serde_json::from_str(value).unwrap_or_else(|_| json!(value)),
                );
            } else if matches!(arg.get_action(), ArgAction::Append) {
                params.insert(name.into(), json!([]));
            }
        }
    }
    let mut names = method.rsplit('.');
    let name = names.next().unwrap_or(method);
    let mut command = if fields.is_empty() {
        json!(name)
    } else {
        json!({name:params})
    };
    for group in names {
        command = json!({group:{"action":command}});
    }
    Ok(serde_json::from_value(command)?)
}
