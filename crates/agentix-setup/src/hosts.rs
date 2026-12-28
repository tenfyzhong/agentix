use crate::git_cache::{fetch_and_switch, remote_ref_exists};
use crate::{
    ActionStatus, DEFAULT_GITHUB_REPO, Host, HostOutcome, PluginKind, RefKind, RefSpec,
    SetupEnvironment, copy_dir_filtered, opencode, resolve_host_binary,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub fn install_host(
    host: Host,
    plugin: PluginKind,
    repo_dir: Option<&Path>,
    remote: &str,
    ref_spec: &RefSpec,
    env: &SetupEnvironment,
) -> Result<HostOutcome> {
    match host {
        Host::Codex => {
            ensure!(
                plugin == PluginKind::TaskixManager,
                "Codex has no standalone agentix-bridge plugin; use agentix setup codex for shell integration"
            );
            let checkout = repo_dir.context("Missing repository checkout for Codex")?;
            install_codex(checkout, env)
        }
        Host::Omp => {
            let checkout = repo_dir.context("Missing repository checkout for OMP")?;
            install_omp(plugin, checkout, env)
        }
        Host::Claude => install_claude(plugin, remote, ref_spec, env),
        Host::Antigravity => {
            let checkout = repo_dir.context("Missing repository checkout for Antigravity")?;
            install_agy(plugin, checkout, env)
        }
        Host::Pi => {
            let checkout = repo_dir.context("Missing repository checkout for Pi")?;
            install_pi(plugin, checkout, env)
        }
        Host::OpenCode => {
            let checkout = repo_dir.context("Missing repository checkout for OpenCode")?;
            opencode::install(plugin, checkout, env)
        }
    }
}

pub fn uninstall_host(
    host: Host,
    plugin: PluginKind,
    cache_dir: &Path,
    env: &SetupEnvironment,
) -> Result<HostOutcome> {
    match host {
        Host::Codex => {
            ensure!(
                plugin == PluginKind::TaskixManager,
                "Codex has no standalone agentix-bridge plugin"
            );
            uninstall_codex(env)
        }
        Host::Omp => uninstall_omp(plugin, env),
        Host::Claude => uninstall_claude(plugin, env),
        Host::Antigravity => uninstall_agy(plugin, env),
        Host::Pi => uninstall_pi(plugin, cache_dir, env),
        Host::OpenCode => opencode::uninstall(plugin, env),
    }
}

fn install_codex(repo_dir: &Path, env: &SetupEnvironment) -> Result<HostOutcome> {
    let binary = resolve_host_binary(Host::Codex, env)?;
    let list_out = run_cli_capture(
        &binary,
        &["plugin", "marketplace", "list", "--json"],
        None,
        env,
    )?;
    let parsed: Value =
        serde_json::from_str(&list_out).context("Parsing codex plugin marketplace list output")?;
    let previous = parsed
        .get("marketplaces")
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .find(|m| m.get("name").and_then(Value::as_str) == Some("agentix"))
        });

    let registered = previous.is_some_and(|entry| {
        let src = entry.get("marketplaceSource");
        src.and_then(|s| s.get("sourceType"))
            .and_then(Value::as_str)
            == Some("local")
            && src
                .and_then(|s| s.get("source"))
                .and_then(Value::as_str)
                .is_some_and(|path| same_canonical_path(Path::new(path), repo_dir))
    });

    if previous.is_some() && !registered {
        run_cli_status(
            &binary,
            &["plugin", "marketplace", "remove", "agentix"],
            None,
            env,
        )?;
    }
    if !registered {
        let dir_str = repo_dir.to_string_lossy();
        run_cli_status(
            &binary,
            &["plugin", "marketplace", "add", dir_str.as_ref()],
            None,
            env,
        )?;
    }

    let id = PluginKind::TaskixManager.marketplace_id();
    run_cli_status(&binary, &["plugin", "add", id], None, env)?;

    Ok(HostOutcome {
        host: Host::Codex,
        plugin: PluginKind::TaskixManager.name().to_owned(),
        status: if registered {
            ActionStatus::Updated
        } else {
            ActionStatus::Installed
        },
        detail: format!("Configured {id} from {}", repo_dir.display()),
    })
}

fn uninstall_codex(env: &SetupEnvironment) -> Result<HostOutcome> {
    let binary = resolve_host_binary(Host::Codex, env)?;
    let id = PluginKind::TaskixManager.marketplace_id();
    let _ = run_cli_capture(&binary, &["plugin", "remove", id], None, env);
    let _ = run_cli_capture(
        &binary,
        &["plugin", "marketplace", "remove", "agentix"],
        None,
        env,
    );
    Ok(HostOutcome {
        host: Host::Codex,
        plugin: PluginKind::TaskixManager.name().to_owned(),
        status: ActionStatus::Removed,
        detail: format!("Removed {id} and agentix marketplace from Codex"),
    })
}

fn install_omp(plugin: PluginKind, repo_dir: &Path, env: &SetupEnvironment) -> Result<HostOutcome> {
    let binary = resolve_host_binary(Host::Omp, env)?;
    let list_out = run_cli_capture(&binary, &["plugin", "marketplace", "list"], None, env)?;
    let previous = parse_omp_agentix_marketplace(&list_out);

    let updated_existing = if let Some(prev_path) = previous.as_deref() {
        if same_canonical_path(Path::new(prev_path), repo_dir) {
            run_cli_status(
                &binary,
                &["plugin", "marketplace", "update", "agentix"],
                None,
                env,
            )?;
            true
        } else {
            run_cli_status(
                &binary,
                &["plugin", "marketplace", "remove", "agentix"],
                None,
                env,
            )?;
            let dir_str = repo_dir.to_string_lossy();
            run_cli_status(
                &binary,
                &["plugin", "marketplace", "add", dir_str.as_ref()],
                None,
                env,
            )?;
            false
        }
    } else {
        let dir_str = repo_dir.to_string_lossy();
        run_cli_status(
            &binary,
            &["plugin", "marketplace", "add", dir_str.as_ref()],
            None,
            env,
        )?;
        false
    };

    let id = plugin.marketplace_id();
    run_cli_status(&binary, &["plugin", "install", id, "--force"], None, env)?;

    Ok(HostOutcome {
        host: Host::Omp,
        plugin: plugin.name().to_owned(),
        status: if updated_existing {
            ActionStatus::Updated
        } else {
            ActionStatus::Installed
        },
        detail: format!("Configured {id} from {}", repo_dir.display()),
    })
}

fn uninstall_omp(plugin: PluginKind, env: &SetupEnvironment) -> Result<HostOutcome> {
    let binary = resolve_host_binary(Host::Omp, env)?;
    let id = plugin.marketplace_id();
    let _ = run_cli_capture(&binary, &["plugin", "uninstall", id], None, env);

    let remaining = run_cli_capture(&binary, &["plugin", "list"], None, env).unwrap_or_default();
    let other_id = plugin.other().marketplace_id();
    if !remaining.contains(other_id) && !remaining.contains(plugin.other().name()) {
        let _ = run_cli_capture(
            &binary,
            &["plugin", "marketplace", "remove", "agentix"],
            None,
            env,
        );
    }
    Ok(HostOutcome {
        host: Host::Omp,
        plugin: plugin.name().to_owned(),
        status: ActionStatus::Removed,
        detail: format!("Removed {id} from OMP"),
    })
}

fn parse_omp_agentix_marketplace(output: &str) -> Option<String> {
    for line in output.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("agentix")
            && rest.starts_with([' ', '\t'])
        {
            let value = rest.trim();
            if !value.is_empty() {
                return Some(value.to_owned());
            }
        }
    }
    None
}

fn claude_dirs(env: &SetupEnvironment) -> Result<(PathBuf, PathBuf)> {
    let config = env
        .claude_config_dir
        .clone()
        .or_else(|| {
            std::env::var_os("CLAUDE_CONFIG_DIR")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| env.home_dir.as_ref().map(|h| h.join(".claude")))
        .or_else(|| dirs::home_dir().map(|h| h.join(".claude")))
        .context("Cannot determine Claude Code config directory")?;
    let cache = env
        .claude_plugin_cache_dir
        .clone()
        .or_else(|| {
            std::env::var_os("CLAUDE_CODE_PLUGIN_CACHE_DIR")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| config.join("plugins"));
    Ok((config, cache))
}

fn ensure_claude_marketplace(
    binary: &Path,
    cache_root: &Path,
    remote: &str,
    ref_spec: &RefSpec,
    env: &SetupEnvironment,
) -> Result<Value> {
    let native_path = cache_root.join("marketplaces").join("agentix");
    if ref_spec.kind == RefKind::Tag
        && remote_ref_exists(remote, RefKind::Branch, &ref_spec.name, env)?
    {
        bail!(
            "Claude Code cannot select release tag '{}' because a branch with the same name exists",
            ref_spec.name
        );
    }

    let matches_ref = |entry: Option<&Value>| -> bool {
        entry.is_some_and(|e| {
            e.get("source").and_then(Value::as_str) == Some("github")
                && e.get("repo").and_then(Value::as_str) == Some(DEFAULT_GITHUB_REPO)
                && e.get("ref").and_then(Value::as_str) == Some(ref_spec.name.as_str())
        })
    };
    let is_native_checkout = |entry: Option<&Value>| -> bool {
        native_path.join(".git").exists()
            && entry
                .and_then(|e| e.get("installLocation"))
                .and_then(Value::as_str)
                .is_some_and(|loc| same_canonical_path(Path::new(loc), &native_path))
    };

    let mut marketplace = find_claude_marketplace(binary, env)?;
    if matches_ref(marketplace.as_ref()) && is_native_checkout(marketplace.as_ref()) {
        // Refresh the existing native git checkout incrementally in place.
        let loc = marketplace
            .as_ref()
            .and_then(|e| e.get("installLocation"))
            .and_then(Value::as_str)
            .context("Missing Claude marketplace installLocation")?;
        fetch_and_switch(Path::new(loc), remote, ref_spec, env)?;
    } else {
        let settings = json!({
            "extraKnownMarketplaces": {
                "agentix": {
                    "source": {
                        "source": "github",
                        "repo": DEFAULT_GITHUB_REPO,
                        "ref": ref_spec.name,
                    }
                }
            }
        });
        let settings_str = serde_json::to_string(&settings)?;
        let spec = format!("{DEFAULT_GITHUB_REPO}@{}", ref_spec.name);
        run_cli_status(
            binary,
            &[
                "--settings",
                &settings_str,
                "plugin",
                "marketplace",
                "add",
                &spec,
            ],
            None,
            env,
        )?;
        marketplace = find_claude_marketplace(binary, env)?;
        ensure!(
            matches_ref(marketplace.as_ref()) && is_native_checkout(marketplace.as_ref()),
            "Claude Code did not register Agentix from the requested GitHub ref '{}'",
            ref_spec.name
        );
    }
    marketplace.context("Missing registered Claude marketplace")
}

fn install_claude(
    plugin: PluginKind,
    remote: &str,
    ref_spec: &RefSpec,
    env: &SetupEnvironment,
) -> Result<HostOutcome> {
    let binary = resolve_host_binary(Host::Claude, env)?;
    let (_, cache_root) = claude_dirs(env)?;
    let marketplace = ensure_claude_marketplace(&binary, &cache_root, remote, ref_spec, env)?;

    let id = plugin.marketplace_id();
    let before = claude_user_plugins(&binary, env)?;
    let previous = before
        .iter()
        .find(|entry| entry.get("id").and_then(Value::as_str) == Some(id));
    let was_installed = previous.is_some();

    if was_installed {
        run_cli_status(
            &binary,
            &["plugin", "update", id, "--scope", "user"],
            None,
            env,
        )?;
    } else {
        run_cli_status(&binary, &["plugin", "install", id], None, env)?;
    }

    let after = claude_user_plugins(&binary, env)?;
    let current = after
        .iter()
        .find(|entry| entry.get("id").and_then(Value::as_str) == Some(id));
    if let (Some(prev_path), Some(curr_path), Some(mp_loc)) = (
        previous
            .and_then(|e| e.get("installPath"))
            .and_then(Value::as_str),
        current
            .and_then(|e| e.get("installPath"))
            .and_then(Value::as_str),
        marketplace.get("installLocation").and_then(Value::as_str),
    ) && prev_path == curr_path
    {
        refresh_claude_cache(plugin, Path::new(mp_loc), &cache_root, Path::new(curr_path))?;
    }

    Ok(HostOutcome {
        host: Host::Claude,
        plugin: plugin.name().to_owned(),
        status: if was_installed {
            ActionStatus::Updated
        } else {
            ActionStatus::Installed
        },
        detail: format!(
            "Configured {id} from {DEFAULT_GITHUB_REPO}@{}",
            ref_spec.name
        ),
    })
}

fn uninstall_claude(plugin: PluginKind, env: &SetupEnvironment) -> Result<HostOutcome> {
    let binary = resolve_host_binary(Host::Claude, env)?;
    let id = plugin.marketplace_id();
    let before = claude_user_plugins(&binary, env)?;
    let was_installed = before
        .iter()
        .any(|entry| entry.get("id").and_then(Value::as_str) == Some(id));

    if was_installed {
        run_cli_status(&binary, &["plugin", "uninstall", id], None, env)?;
    }

    let remaining = claude_user_plugins(&binary, env).unwrap_or_default();
    let any_agentix_left = remaining.iter().any(|entry| {
        entry
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|item| item.ends_with("@agentix"))
    });
    if !any_agentix_left {
        let _ = run_cli_capture(
            &binary,
            &["plugin", "marketplace", "remove", "agentix"],
            None,
            env,
        );
    }

    Ok(HostOutcome {
        host: Host::Claude,
        plugin: plugin.name().to_owned(),
        status: if was_installed {
            ActionStatus::Removed
        } else {
            ActionStatus::Skipped
        },
        detail: if was_installed {
            format!("Removed {id} from Claude Code")
        } else {
            format!("{id} is not installed in Claude Code")
        },
    })
}

fn find_claude_marketplace(binary: &Path, env: &SetupEnvironment) -> Result<Option<Value>> {
    let out = run_cli_capture(
        binary,
        &["plugin", "marketplace", "list", "--json"],
        None,
        env,
    )?;
    let list: Vec<Value> =
        serde_json::from_str(&out).context("Parsing claude plugin marketplace list output")?;
    Ok(list
        .into_iter()
        .find(|entry| entry.get("name").and_then(Value::as_str) == Some("agentix")))
}

fn claude_user_plugins(binary: &Path, env: &SetupEnvironment) -> Result<Vec<Value>> {
    let out = run_cli_capture(binary, &["plugin", "list", "--json"], None, env)?;
    let list: Vec<Value> = serde_json::from_str(&out).context("Parsing claude plugin list")?;
    Ok(list
        .into_iter()
        .filter(|entry| entry.get("scope").and_then(Value::as_str) == Some("user"))
        .collect())
}

fn refresh_claude_cache(
    plugin: PluginKind,
    marketplace: &Path,
    cache_root: &Path,
    install_path: &Path,
) -> Result<()> {
    let name = plugin.name();
    let manifest_path = marketplace.join(".claude-plugin").join("marketplace.json");
    let manifest: Value = serde_json::from_str(&fs::read_to_string(&manifest_path)?)?;
    let expected_source = format!("./plugins/{name}");
    let matches_manifest = manifest
        .get("plugins")
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .find(|entry| entry.get("name").and_then(Value::as_str) == Some(name))
        })
        .and_then(|entry| entry.get("source"))
        .and_then(Value::as_str)
        == Some(expected_source.as_str());
    if !matches_manifest {
        return Ok(());
    }

    let expected_parent = fs::canonicalize(cache_root.join("cache").join("agentix").join(name))?;
    let destination = fs::canonicalize(install_path)?;
    ensure!(
        destination.parent() == Some(expected_parent.as_path())
            && destination.file_name() == install_path.file_name(),
        "Unexpected Claude Code plugin cache path: {}",
        install_path.display()
    );

    let stage = tempfile::Builder::new()
        .prefix(".agentix-update-")
        .tempdir_in(&expected_parent)?;
    let next = stage.path().join("next");
    let previous = stage.path().join("previous");
    copy_dir_filtered(&marketplace.join("plugins").join(name), &next)?;

    fs::rename(&destination, &previous)?;
    if let Err(error) = fs::rename(&next, &destination) {
        if let Err(rollback_error) = fs::rename(&previous, &destination) {
            let recovery = stage.keep();
            bail!(
                "Failed refreshing Claude plugin cache ({error}) and rollback failed ({rollback_error}); recovery files remain at {}",
                recovery.display()
            );
        }
        return Err(error).context("Refreshing Claude plugin cache");
    }
    Ok(())
}

fn install_agy(plugin: PluginKind, repo_dir: &Path, env: &SetupEnvironment) -> Result<HostOutcome> {
    let binary = resolve_host_binary(Host::Antigravity, env)?;
    let name = plugin.name();
    let source_dir = repo_dir.join("plugins").join(name);
    ensure!(
        source_dir.is_dir(),
        "Antigravity plugin source missing: {}",
        source_dir.display()
    );

    let installed = agy_installed_plugins(&binary, env)?;
    let previous = installed
        .iter()
        .find(|entry| entry.get("name").and_then(Value::as_str) == Some(name));

    let stage = tempfile::Builder::new()
        .prefix("agentix-agy-setup-")
        .tempdir()?;
    let backup_dir = stage.path().join("backup").join(name);
    if let Some(prev) = previous {
        let prev_path = prev
            .get("path")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .with_context(|| format!("Missing previous plugin path for {name}"))?;
        copy_dir_filtered(Path::new(prev_path), &backup_dir)?;
    }

    let source_str = source_dir.to_string_lossy();
    if let Err(install_err) = run_cli_status(
        &binary,
        &["plugin", "install", source_str.as_ref()],
        None,
        env,
    ) {
        if let Some(prev) = previous {
            let backup_str = backup_dir.to_string_lossy();
            let _ = run_cli_status(
                &binary,
                &["plugin", "install", backup_str.as_ref()],
                None,
                env,
            );
            if prev.get("enabled").and_then(Value::as_bool) == Some(false) {
                let _ = run_cli_status(&binary, &["plugin", "disable", name], None, env);
            }
        }
        return Err(install_err).with_context(|| format!("Installing Antigravity plugin {name}"));
    }

    if previous
        .and_then(|p| p.get("enabled"))
        .and_then(Value::as_bool)
        == Some(false)
    {
        run_cli_status(&binary, &["plugin", "disable", name], None, env)?;
    }

    Ok(HostOutcome {
        host: Host::Antigravity,
        plugin: name.to_owned(),
        status: if previous.is_some() {
            ActionStatus::Updated
        } else {
            ActionStatus::Installed
        },
        detail: format!("Configured {name} from {}", source_dir.display()),
    })
}

fn uninstall_agy(plugin: PluginKind, env: &SetupEnvironment) -> Result<HostOutcome> {
    let binary = resolve_host_binary(Host::Antigravity, env)?;
    let name = plugin.name();
    let installed = agy_installed_plugins(&binary, env)?;
    let present = installed
        .iter()
        .any(|entry| entry.get("name").and_then(Value::as_str) == Some(name));
    if !present {
        return Ok(HostOutcome {
            host: Host::Antigravity,
            plugin: name.to_owned(),
            status: ActionStatus::Skipped,
            detail: format!("{name} is not installed in Antigravity"),
        });
    }
    run_cli_status(&binary, &["plugin", "uninstall", name], None, env)?;
    Ok(HostOutcome {
        host: Host::Antigravity,
        plugin: name.to_owned(),
        status: ActionStatus::Removed,
        detail: format!("Removed {name} from Antigravity"),
    })
}

fn agy_installed_plugins(binary: &Path, env: &SetupEnvironment) -> Result<Vec<Value>> {
    let out = run_cli_capture(binary, &["plugin", "list", "--json"], None, env)?;
    serde_json::from_str(&out).context("Parsing agy plugin list --json output")
}

fn install_pi(plugin: PluginKind, repo_dir: &Path, env: &SetupEnvironment) -> Result<HostOutcome> {
    let binary = resolve_host_binary(Host::Pi, env)?;
    let name = plugin.name();
    let plugin_dir = repo_dir.join("plugins").join(name);
    ensure!(
        plugin_dir.is_dir(),
        "Pi plugin directory missing from repository cache: {}",
        plugin_dir.display()
    );
    let canonical_plugin = fs::canonicalize(&plugin_dir).unwrap_or(plugin_dir);
    let plugin_str = canonical_plugin.to_string_lossy();

    // Run Pi from the repository cache directory (no `.pi/` directory) so it never prompts.
    let list_out = run_cli_capture(&binary, &["list"], Some(repo_dir), env).unwrap_or_default();
    let already_registered = pi_list_contains_path(&list_out, &canonical_plugin);

    // Migrate legacy combined `git:github.com/tenfyzhong/agentix...` packages so Pi does not
    // load duplicate extensions alongside the per-plugin local cache registration.
    let mut migrated_legacy = false;
    for legacy in pi_legacy_agentix_entries(&list_out) {
        if run_cli_capture(&binary, &["remove", &legacy], Some(repo_dir), env).is_ok() {
            migrated_legacy = true;
        }
    }

    if !already_registered {
        run_cli_status(
            &binary,
            &["install", plugin_str.as_ref()],
            Some(repo_dir),
            env,
        )?;
    }

    let mut detail = format!("Configured {name} from {}", canonical_plugin.display());
    if migrated_legacy {
        let other_cli = match plugin {
            PluginKind::AgentixBridge => "taskix setup pi",
            PluginKind::TaskixManager => "agentix setup pi",
        };
        detail.push_str(&format!(
            " (migrated legacy combined Pi package; run `{other_cli}` if you also use the companion plugin)"
        ));
    }

    Ok(HostOutcome {
        host: Host::Pi,
        plugin: name.to_owned(),
        status: if already_registered {
            ActionStatus::Updated
        } else {
            ActionStatus::Installed
        },
        detail,
    })
}

fn uninstall_pi(
    plugin: PluginKind,
    cache_dir: &Path,
    env: &SetupEnvironment,
) -> Result<HostOutcome> {
    let binary = resolve_host_binary(Host::Pi, env)?;
    let name = plugin.name();
    let plugin_dir = cache_dir.join("plugins").join(name);
    let canonical_plugin = fs::canonicalize(&plugin_dir).unwrap_or(plugin_dir);
    let cwd = cache_dir.parent().filter(|p| p.is_dir());

    let list_out = run_cli_capture(&binary, &["list"], cwd, env).unwrap_or_default();
    let mut removed = false;
    for candidate in pi_matching_entries(&list_out, &canonical_plugin) {
        if run_cli_capture(&binary, &["remove", &candidate], cwd, env).is_ok() {
            removed = true;
        }
    }
    if !removed {
        let direct = canonical_plugin.to_string_lossy();
        if run_cli_capture(&binary, &["remove", direct.as_ref()], cwd, env).is_ok()
            && pi_list_contains_path(&list_out, &canonical_plugin)
        {
            removed = true;
        }
    }

    Ok(HostOutcome {
        host: Host::Pi,
        plugin: name.to_owned(),
        status: if removed {
            ActionStatus::Removed
        } else {
            ActionStatus::Skipped
        },
        detail: if removed {
            format!("Removed {name} from Pi")
        } else {
            format!("{name} is not installed in Pi")
        },
    })
}

fn pi_list_contains_path(list_output: &str, target: &Path) -> bool {
    list_output.lines().any(|line| {
        let trimmed = line.trim();
        !trimmed.is_empty() && same_canonical_path(Path::new(trimmed), target)
    })
}

fn pi_matching_entries(list_output: &str, target: &Path) -> Vec<String> {
    let mut entries = Vec::new();
    let mut last_spec: Option<String> = None;
    for line in list_output.lines() {
        let indent = line.len() - line.trim_start().len();
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.ends_with(':') {
            continue;
        }
        if indent == 2 {
            if same_canonical_path(Path::new(trimmed), target) {
                entries.push(trimmed.to_owned());
            }
            last_spec = Some(trimmed.to_owned());
        } else if indent >= 4 && same_canonical_path(Path::new(trimmed), target) {
            if let Some(spec) = last_spec.take()
                && !entries.contains(&spec)
            {
                entries.push(spec);
            }
            if !entries.iter().any(|e| e == trimmed) {
                entries.push(trimmed.to_owned());
            }
        }
    }
    entries
}

fn pi_legacy_agentix_entries(list_output: &str) -> Vec<String> {
    let mut legacy = Vec::new();
    for line in list_output.lines() {
        let trimmed = line.trim();
        if trimmed == "git:github.com/tenfyzhong/agentix"
            || trimmed.starts_with("git:github.com/tenfyzhong/agentix@")
        {
            legacy.push(trimmed.to_owned());
        }
    }
    legacy
}

fn same_canonical_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

fn build_cli_command(
    binary: &Path,
    args: &[&str],
    cwd: Option<&Path>,
    env: &SetupEnvironment,
) -> Command {
    let mut cmd = Command::new(binary);
    cmd.args(args).stdin(Stdio::null());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    if let Some(path) = &env.path {
        cmd.env("PATH", path);
    }
    if let Some(home) = &env.home_dir {
        cmd.env("HOME", home);
    }
    if let Some(xdg_config) = &env.xdg_config_home {
        cmd.env("XDG_CONFIG_HOME", xdg_config);
    }
    if let Some(xdg_cache) = &env.xdg_cache_home {
        cmd.env("XDG_CACHE_HOME", xdg_cache);
    }
    if let Some(claude_cfg) = &env.claude_config_dir {
        cmd.env("CLAUDE_CONFIG_DIR", claude_cfg);
    }
    if let Some(claude_cache) = &env.claude_plugin_cache_dir {
        cmd.env("CLAUDE_CODE_PLUGIN_CACHE_DIR", claude_cache);
    }
    if let Some(opencode_cfg) = &env.opencode_config_dir {
        cmd.env("OPENCODE_CONFIG_DIR", opencode_cfg);
    }
    for (key, value) in &env.extra_env {
        cmd.env(key, value);
    }
    cmd
}

fn run_cli_capture(
    binary: &Path,
    args: &[&str],
    cwd: Option<&Path>,
    env: &SetupEnvironment,
) -> Result<String> {
    let output = build_cli_command(binary, args, cwd, env)
        .output()
        .with_context(|| format!("Running {} {}", binary.display(), args.join(" ")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        bail!("{} {} failed: {detail}", binary.display(), args.join(" "));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn run_cli_status(
    binary: &Path,
    args: &[&str],
    cwd: Option<&Path>,
    env: &SetupEnvironment,
) -> Result<()> {
    let _ = run_cli_capture(binary, args, cwd, env)?;
    Ok(())
}
