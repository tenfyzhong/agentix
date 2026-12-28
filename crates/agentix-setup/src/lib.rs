//! Shared host plugin installation, incremental Git updates, and removal.

mod git_cache;
mod hosts;
mod opencode;

pub use git_cache::{default_ref_for_version, is_stable_semver, resolve_ref, sync_repository};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_REPO_URL: &str = "https://github.com/tenfyzhong/agentix.git";
pub const DEFAULT_GITHUB_REPO: &str = "tenfyzhong/agentix";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PluginKind {
    AgentixBridge,
    TaskixManager,
}

impl PluginKind {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::AgentixBridge => "agentix-bridge",
            Self::TaskixManager => "taskix-manager",
        }
    }

    #[must_use]
    pub const fn marketplace_id(self) -> &'static str {
        match self {
            Self::AgentixBridge => "agentix-bridge@agentix",
            Self::TaskixManager => "taskix-manager@agentix",
        }
    }

    #[must_use]
    pub const fn other(self) -> Self {
        match self {
            Self::AgentixBridge => Self::TaskixManager,
            Self::TaskixManager => Self::AgentixBridge,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Host {
    Codex,
    Claude,
    Pi,
    Omp,
    OpenCode,
    Antigravity,
}

impl Host {
    pub const ALL: [Self; 6] = [
        Self::Codex,
        Self::Claude,
        Self::Pi,
        Self::Omp,
        Self::OpenCode,
        Self::Antigravity,
    ];

    pub const AGENTIX_PLUGIN_HOSTS: [Self; 5] = [
        Self::Claude,
        Self::Pi,
        Self::Omp,
        Self::OpenCode,
        Self::Antigravity,
    ];

    #[must_use]
    pub const fn cli_name(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Pi => "pi",
            Self::Omp => "omp",
            Self::OpenCode => "opencode",
            Self::Antigravity => "agy",
        }
    }

    #[must_use]
    pub const fn display_name(self) -> &'static str {
        self.cli_name()
    }

    #[must_use]
    const fn uses_shared_checkout(self) -> bool {
        !matches!(self, Self::Claude)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RefKind {
    Branch,
    Tag,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefSpec {
    pub kind: RefKind,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckoutStatus {
    Installed,
    Updated,
    UpToDate,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckoutResult {
    pub path: PathBuf,
    pub ref_spec: RefSpec,
    pub previous_commit: Option<String>,
    pub commit: String,
    pub status: CheckoutStatus,
}

/// Optional process environment overrides used by tests and isolated setups.
#[derive(Clone, Debug, Default)]
pub struct SetupEnvironment {
    pub path: Option<OsString>,
    pub home_dir: Option<PathBuf>,
    pub xdg_config_home: Option<PathBuf>,
    pub xdg_cache_home: Option<PathBuf>,
    pub opencode_config_dir: Option<PathBuf>,
    pub claude_config_dir: Option<PathBuf>,
    pub claude_plugin_cache_dir: Option<PathBuf>,
    pub cli_overrides: BTreeMap<Host, PathBuf>,
    pub extra_env: BTreeMap<String, String>,
}

#[derive(Clone, Debug)]
pub struct SetupOptions {
    pub plugin: PluginKind,
    pub build_version: String,
    pub requested_ref: Option<String>,
    pub repo_url: Option<String>,
    pub cache_dir: Option<PathBuf>,
    pub env: SetupEnvironment,
}

impl SetupOptions {
    #[must_use]
    pub fn new(plugin: PluginKind, build_version: impl Into<String>) -> Self {
        Self {
            plugin,
            build_version: build_version.into(),
            requested_ref: None,
            repo_url: None,
            cache_dir: None,
            env: SetupEnvironment::default(),
        }
    }

    #[must_use]
    pub fn effective_repo_url(&self) -> String {
        self.repo_url
            .clone()
            .or_else(|| {
                env::var("AGENTIX_PLUGIN_REPO_URL")
                    .ok()
                    .filter(|v| !v.is_empty())
            })
            .unwrap_or_else(|| DEFAULT_REPO_URL.to_owned())
    }

    pub fn effective_cache_dir(&self) -> Result<PathBuf> {
        if let Some(dir) = &self.cache_dir {
            return Ok(dir.clone());
        }
        if let Some(dir) = env::var_os("AGENTIX_PLUGIN_CACHE_DIR").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(dir));
        }
        let cache_root = self
            .env
            .xdg_cache_home
            .clone()
            .or_else(|| {
                env::var_os("XDG_CACHE_HOME")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
            })
            .or_else(|| self.env.home_dir.as_ref().map(|h| h.join(".cache")))
            .or_else(|| dirs::home_dir().map(|h| h.join(".cache")))
            .context("Cannot determine cache directory for Agentix plugins")?;
        Ok(cache_root.join("agentix").join("repository"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionStatus {
    Installed,
    Updated,
    Removed,
    Skipped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostOutcome {
    pub host: Host,
    pub plugin: String,
    pub status: ActionStatus,
    pub detail: String,
}

#[must_use]
pub fn find_executable_in_env(name: &str, env_cfg: &SetupEnvironment) -> Option<PathBuf> {
    let candidate = Path::new(name);
    if candidate.is_absolute() || candidate.components().count() != 1 {
        return is_executable_file(candidate).then(|| candidate.to_path_buf());
    }
    let path_var = env_cfg.path.clone().or_else(|| env::var_os("PATH"))?;
    for dir in env::split_paths(&path_var) {
        let full = dir.join(name);
        if is_executable_file(&full) {
            return Some(full);
        }
        #[cfg(windows)]
        {
            for ext in [".exe", ".cmd", ".bat"] {
                let with_ext = dir.join(format!("{name}{ext}"));
                if is_executable_file(&with_ext) {
                    return Some(with_ext);
                }
            }
        }
    }
    None
}

#[must_use]
pub fn host_cli_available(host: Host, env_cfg: &SetupEnvironment) -> bool {
    resolve_host_binary(host, env_cfg).is_ok()
}

pub(crate) fn resolve_host_binary(host: Host, env_cfg: &SetupEnvironment) -> Result<PathBuf> {
    if let Some(override_path) = env_cfg.cli_overrides.get(&host) {
        if is_executable_file(override_path) {
            return Ok(override_path.clone());
        }
        bail!(
            "Configured {} CLI is not executable: {}",
            host.display_name(),
            override_path.display()
        );
    }
    find_executable_in_env(host.cli_name(), env_cfg).with_context(|| {
        format!(
            "Missing {} CLI ('{}' not found on PATH); install it first",
            host.display_name(),
            host.cli_name()
        )
    })
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

pub fn install_hosts(
    hosts: &[Host],
    options: &SetupOptions,
    skip_missing_cli: bool,
) -> Result<(Option<CheckoutResult>, Vec<HostOutcome>)> {
    let mut active_hosts = Vec::new();
    let mut skipped = Vec::new();

    for &host in hosts {
        if host_cli_available(host, &options.env) {
            active_hosts.push(host);
        } else if skip_missing_cli {
            skipped.push(HostOutcome {
                host,
                plugin: options.plugin.name().to_owned(),
                status: ActionStatus::Skipped,
                detail: format!("'{}' CLI not found on PATH", host.cli_name()),
            });
        } else {
            resolve_host_binary(host, &options.env)?;
        }
    }

    if active_hosts.is_empty() {
        return Ok((None, skipped));
    }

    let remote = options.effective_repo_url();
    let ref_spec = resolve_ref(
        &remote,
        &options.build_version,
        options.requested_ref.as_deref(),
        &options.env,
    )?;

    let needs_shared_checkout = active_hosts.iter().any(|h| h.uses_shared_checkout());
    let (checkout, _checkout_lock) = if needs_shared_checkout {
        let cache_dir = options.effective_cache_dir()?;
        let (result, lock) =
            git_cache::sync_repository_locked(&cache_dir, &remote, &ref_spec, &options.env)?;
        (Some(result), Some(lock))
    } else {
        (None, None)
    };

    let mut outcomes = Vec::with_capacity(hosts.len());
    let mut skipped_iter = skipped.into_iter().peekable();
    for &host in hosts {
        if skipped_iter.peek().is_some_and(|item| item.host == host) {
            if let Some(item) = skipped_iter.next() {
                outcomes.push(item);
            }
            continue;
        }
        let outcome = hosts::install_host(
            host,
            options.plugin,
            checkout.as_ref().map(|c| c.path.as_path()),
            &remote,
            &ref_spec,
            &options.env,
        )?;
        outcomes.push(outcome);
    }

    Ok((checkout, outcomes))
}

pub fn uninstall_hosts(
    hosts: &[Host],
    options: &SetupOptions,
    skip_missing_cli: bool,
) -> Result<Vec<HostOutcome>> {
    let cache_dir = options.effective_cache_dir()?;
    let mut outcomes = Vec::with_capacity(hosts.len());
    for &host in hosts {
        if !host_cli_available(host, &options.env) {
            if skip_missing_cli {
                outcomes.push(HostOutcome {
                    host,
                    plugin: options.plugin.name().to_owned(),
                    status: ActionStatus::Skipped,
                    detail: format!("'{}' CLI not found on PATH", host.cli_name()),
                });
                continue;
            }
            resolve_host_binary(host, &options.env)?;
        }
        outcomes.push(hosts::uninstall_host(
            host,
            options.plugin,
            &cache_dir,
            &options.env,
        )?);
    }
    Ok(outcomes)
}

pub(crate) fn copy_dir_filtered(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst).with_context(|| format!("Creating directory {}", dst.display()))?;
    for entry in
        fs::read_dir(src).with_context(|| format!("Reading directory {}", src.display()))?
    {
        let entry = entry?;
        let name = entry.file_name();
        if name == "node_modules" || name == "tests" {
            continue;
        }
        let src_path = entry.path();
        let dst_path = dst.join(&name);
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            copy_dir_filtered(&src_path, &dst_path)?;
        } else if file_type.is_file() {
            fs::copy(&src_path, &dst_path).with_context(|| {
                format!("Copying {} to {}", src_path.display(), dst_path.display())
            })?;
        } else if file_type.is_symlink() {
            let target = fs::read_link(&src_path)?;
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(&target, &dst_path)?;
            }
            #[cfg(not(unix))]
            {
                if src_path.is_dir() {
                    copy_dir_filtered(&src_path, &dst_path)?;
                } else {
                    fs::copy(&src_path, &dst_path)?;
                }
            }
        }
    }
    Ok(())
}
