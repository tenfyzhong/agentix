//! Install, update, and remove Agentix host integrations and plugins.

use agentix_setup::{
    ActionStatus, CheckoutResult, CheckoutStatus, Host, HostOutcome, PluginKind, SetupOptions,
    install_hosts, uninstall_hosts,
};
use anyhow::Result;

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum SetupTarget {
    /// Connect interactive Codex sessions to Agentix through a PATH wrapper.
    Codex,
    /// Install or update the Agentix Bridge plugin for Antigravity CLI (agy).
    #[value(name = "agy", alias = "antigravity")]
    Agy,
    /// Install or update the Agentix Bridge plugin for Claude Code.
    Claude,
    /// Install or update the Agentix Bridge plugin for Pi.
    Pi,
    /// Install or update the Agentix Bridge plugin for OMP.
    Omp,
    /// Install or update the Agentix Bridge TUI plugin for `OpenCode`.
    Opencode,
}

impl SetupTarget {
    const fn plugin_host(self) -> Option<Host> {
        match self {
            Self::Codex => None,
            Self::Agy => Some(Host::Antigravity),
            Self::Claude => Some(Host::Claude),
            Self::Pi => Some(Host::Pi),
            Self::Omp => Some(Host::Omp),
            Self::Opencode => Some(Host::OpenCode),
        }
    }
}

pub fn run(
    target: Option<SetupTarget>,
    shell: Option<&str>,
    git_ref: Option<String>,
    uninstall: bool,
) -> Result<()> {
    let mut options = SetupOptions::new(PluginKind::AgentixBridge, env!("AGENTIX_BUILD_VERSION"));
    options.requested_ref = git_ref;

    match target {
        Some(SetupTarget::Codex) => run_codex_shell(shell, uninstall),
        Some(other) => {
            let host = other.plugin_host().expect("non-Codex target maps to host");
            if uninstall {
                let outcomes = uninstall_hosts(&[host], &options, false)?;
                print_outcomes(None, &outcomes);
            } else {
                let (checkout, outcomes) = install_hosts(&[host], &options, false)?;
                print_outcomes(checkout.as_ref(), &outcomes);
            }
            Ok(())
        }
        None => run_all(shell, &options, uninstall),
    }
}

fn run_codex_shell(shell: Option<&str>, uninstall: bool) -> Result<()> {
    #[cfg(unix)]
    {
        if uninstall {
            crate::codex_shell::uninstall(shell)
        } else {
            crate::codex_shell::install(shell)
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (shell, uninstall);
        anyhow::bail!("Codex shell integration is only supported on Unix platforms")
    }
}

fn run_all(shell: Option<&str>, options: &SetupOptions, uninstall: bool) -> Result<()> {
    #[cfg(unix)]
    {
        if uninstall {
            let shim_present = dirs::home_dir()
                .is_some_and(|home| home.join(".local/share/agentix/bin/codex").exists());
            if shim_present {
                crate::codex_shell::uninstall(shell)?;
            } else {
                println!("  codex: skipped (Codex shell integration is not installed)");
            }
        } else if crate::codex_shell::native_command(std::path::Path::new("codex")).is_ok() {
            crate::codex_shell::install(shell)?;
        } else {
            println!("  codex: skipped ('codex' CLI not found on PATH)");
        }
    }
    #[cfg(not(unix))]
    {
        let _ = shell;
        println!("  codex: skipped (Codex shell integration requires Unix)");
    }

    if uninstall {
        let outcomes = uninstall_hosts(&Host::AGENTIX_PLUGIN_HOSTS, options, true)?;
        print_outcomes(None, &outcomes);
    } else {
        let (checkout, outcomes) = install_hosts(&Host::AGENTIX_PLUGIN_HOSTS, options, true)?;
        print_outcomes(checkout.as_ref(), &outcomes);
    }
    Ok(())
}

fn print_outcomes(checkout: Option<&CheckoutResult>, outcomes: &[HostOutcome]) {
    if let Some(repo) = checkout {
        let short = short_sha(&repo.commit);
        match repo.status {
            CheckoutStatus::Installed => println!(
                "Plugin repository installed at {} ({}, {short})",
                repo.path.display(),
                repo.ref_spec.name
            ),
            CheckoutStatus::Updated => {
                let prev = repo.previous_commit.as_deref().map_or("unknown", short_sha);
                println!(
                    "Plugin repository updated at {} ({}, {prev} -> {short})",
                    repo.path.display(),
                    repo.ref_spec.name
                );
            }
            CheckoutStatus::UpToDate => println!(
                "Plugin repository up to date at {} ({}, {short})",
                repo.path.display(),
                repo.ref_spec.name
            ),
        }
    }
    for outcome in outcomes {
        let label = match outcome.status {
            ActionStatus::Installed => "installed",
            ActionStatus::Updated => "updated",
            ActionStatus::Removed => "removed",
            ActionStatus::Skipped => "skipped",
        };
        println!(
            "  {}: {label} ({})",
            outcome.host.display_name(),
            outcome.detail
        );
    }
}

fn short_sha(commit: &str) -> &str {
    commit.get(..12).unwrap_or(commit)
}
