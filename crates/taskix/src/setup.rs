//! Install, update, and remove Taskix host plugins and Obsidian integration.

use agentix_setup::{Host, PluginKind, SetupOptions, install_hosts, uninstall_hosts};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum SetupTarget {
    /// Install native Bases task boards (Obsidian 1.14+) and Taskix Sync, then reload the vault.
    Obsidian,
    /// Install or update the Taskix Manager plugin for Codex.
    Codex,
    /// Install or update the Taskix Manager plugin for Antigravity CLI (agy).
    #[value(name = "agy", alias = "antigravity")]
    Agy,
    /// Install or update the Taskix Manager plugin for Claude Code.
    Claude,
    /// Install or update the Taskix Manager plugin for Pi.
    Pi,
    /// Install or update the Taskix Manager plugin for OMP.
    Omp,
    /// Install or update the Taskix Manager server plugin for `OpenCode`.
    Opencode,
}

impl SetupTarget {
    const fn plugin_host(self) -> Option<Host> {
        match self {
            Self::Obsidian => None,
            Self::Codex => Some(Host::Codex),
            Self::Agy => Some(Host::Antigravity),
            Self::Claude => Some(Host::Claude),
            Self::Pi => Some(Host::Pi),
            Self::Omp => Some(Host::Omp),
            Self::Opencode => Some(Host::OpenCode),
        }
    }
}

pub async fn run(
    target: Option<SetupTarget>,
    config_path: &Path,
    no_reload: bool,
    git_ref: Option<String>,
    uninstall: bool,
) -> Result<Value> {
    let mut options = SetupOptions::new(PluginKind::TaskixManager, env!("AGENTIX_BUILD_VERSION"));
    options.requested_ref = git_ref;

    match target {
        Some(SetupTarget::Obsidian) => {
            if uninstall {
                bail!(
                    "Obsidian setup does not support --uninstall; disable or remove Taskix Sync from Obsidian Settings > Community plugins"
                );
            }
            let config = agentix_task::Config::load(config_path)?;
            crate::obsidian::setup(&config, config_path, no_reload).await
        }
        Some(other) => {
            let host = other
                .plugin_host()
                .expect("non-Obsidian target maps to host");
            if uninstall {
                let outcomes = uninstall_hosts(&[host], &options, false)?;
                Ok(json!({ "hosts": outcomes }))
            } else {
                let (checkout, outcomes) = install_hosts(&[host], &options, false)?;
                Ok(json!({ "checkout": checkout, "hosts": outcomes }))
            }
        }
        None => run_all(config_path, no_reload, &options, uninstall).await,
    }
}

async fn run_all(
    config_path: &Path,
    no_reload: bool,
    options: &SetupOptions,
    uninstall: bool,
) -> Result<Value> {
    if uninstall {
        let outcomes = uninstall_hosts(&Host::ALL, options, true)?;
        return Ok(json!({
            "obsidian": {
                "status": "skipped",
                "detail": "Obsidian setup is not removed automatically; manage Taskix Sync in Obsidian Settings",
            },
            "hosts": outcomes,
        }));
    }

    let obsidian_result = if config_path.is_file() {
        let config = agentix_task::Config::load(config_path)?;
        let result = crate::obsidian::setup(&config, config_path, no_reload).await?;
        json!({
            "status": if result["installed"].as_bool() == Some(true) { "installed" } else { "updated" },
            "result": result,
        })
    } else {
        json!({
            "status": "skipped",
            "detail": format!(
                "config not found at {}; create config.toml or run `taskix init`, then run `taskix setup obsidian`",
                config_path.display()
            ),
        })
    };

    let (checkout, outcomes) = install_hosts(&Host::ALL, options, true)?;
    Ok(json!({
        "obsidian": obsidian_result,
        "checkout": checkout,
        "hosts": outcomes,
    }))
}

pub fn print_human(result: &Value) {
    if let Some(obsidian) = result.get("obsidian") {
        let status = obsidian["status"].as_str().unwrap_or("unknown");
        if let Some(detail) = obsidian["detail"].as_str() {
            println!("  obsidian: {status} ({detail})");
        } else if let Some(vault) = obsidian["result"]["vault"].as_str() {
            println!("  obsidian: {status} (vault {vault})");
        }
    }
    if let Some(repo) = result.get("checkout").filter(|v| !v.is_null()) {
        let path = repo["path"].as_str().unwrap_or("");
        let ref_name = repo["ref_spec"]["name"].as_str().unwrap_or("");
        let commit = repo["commit"].as_str().unwrap_or("");
        let short = commit.get(..12).unwrap_or(commit);
        match repo["status"].as_str() {
            Some("installed") => {
                println!("Plugin repository installed at {path} ({ref_name}, {short})");
            }
            Some("updated") => {
                let prev = repo["previous_commit"]
                    .as_str()
                    .map_or("unknown", |s| s.get(..12).unwrap_or(s));
                println!("Plugin repository updated at {path} ({ref_name}, {prev} -> {short})");
            }
            _ => {
                println!("Plugin repository up to date at {path} ({ref_name}, {short})");
            }
        }
    }
    if let Some(hosts) = result.get("hosts").and_then(Value::as_array) {
        for item in hosts {
            let host = item["host"].as_str().unwrap_or("unknown");
            let status = item["status"].as_str().unwrap_or("unknown");
            let detail = item["detail"].as_str().unwrap_or("");
            println!("  {host}: {status} ({detail})");
        }
    }
}
