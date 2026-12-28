use crate::{ActionStatus, Host, HostOutcome, PluginKind, SetupEnvironment, copy_dir_filtered};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use url::Url;

const PACKAGE_DIR_NAME: &str = ".agentix-plugin";

pub fn install(plugin: PluginKind, repo_dir: &Path, env: &SetupEnvironment) -> Result<HostOutcome> {
    let config_dir = opencode_config_dir(env)?;
    fs::create_dir_all(&config_dir)
        .with_context(|| format!("Creating OpenCode config dir {}", config_dir.display()))?;

    let package_root = config_dir.join(PACKAGE_DIR_NAME);
    let plugin_dest = package_root.join("plugins").join(plugin.name());
    let was_installed = plugin_dest.exists();

    let (config_name, entry_file, entry_module) = match plugin {
        PluginKind::AgentixBridge => ("cli", "tui.js", "./opencode/tui.mjs"),
        PluginKind::TaskixManager => ("opencode", "index.js", "./opencode/server.mjs"),
    };
    let entry_url = Url::from_file_path(&plugin_dest)
        .map_err(|()| anyhow::anyhow!("Cannot construct file URL for {}", plugin_dest.display()))?
        .to_string();

    let mut updates = plan_config_updates(&config_dir, config_name, plugin, Some(&entry_url))?;
    // Also clean legacy `tui.json` / `tui.jsonc` `plugin` entries for agentix-bridge.
    if plugin == PluginKind::AgentixBridge {
        updates.extend(plan_legacy_tui_cleanup(&config_dir, plugin)?);
    }

    let transaction = tempfile::Builder::new()
        .prefix(".agentix-setup-")
        .tempdir_in(&config_dir)
        .context("Creating OpenCode setup transaction directory")?;

    let staged_plugin = transaction.path().join("plugin");
    let source_plugin = repo_dir.join("plugins").join(plugin.name());
    ensure!(
        source_plugin.is_dir(),
        "Plugin directory missing from repository cache: {}",
        source_plugin.display()
    );
    copy_dir_filtered(&source_plugin, &staged_plugin)?;
    fs::write(
        staged_plugin.join(entry_file),
        format!("export {{ default }} from '{entry_module}';\n"),
    )
    .with_context(|| format!("Writing OpenCode entrypoint {entry_file}"))?;

    let root_pkg = prepare_root_package_json(repo_dir)?;
    let staged_root_pkg = transaction.path().join("package.json");
    fs::write(&staged_root_pkg, &root_pkg)?;

    // Prepare config backups and staged replacements.
    let mut staged_configs = Vec::with_capacity(updates.len());
    for (idx, update) in updates.into_iter().enumerate() {
        let staged = transaction.path().join(format!("config-{idx}"));
        let backup = if update.path.exists() {
            let backup_path = transaction.path().join(format!("backup-{idx}"));
            fs::copy(&update.path, &backup_path)?;
            Some(backup_path)
        } else {
            None
        };
        fs::write(&staged, &update.text)?;
        staged_configs.push(StagedConfig {
            path: update.path,
            staged,
            backup,
        });
    }

    // Atomically swap the owned plugin directory and package.json, then config files.
    fs::create_dir_all(package_root.join("plugins"))?;
    let previous_plugin = transaction.path().join("previous-plugin");
    let mut moved_plugin = false;
    let mut published_plugin = false;
    let mut committed: Vec<&StagedConfig> = Vec::new();

    let commit_result: Result<()> = (|| {
        if plugin_dest.exists() {
            fs::rename(&plugin_dest, &previous_plugin)?;
            moved_plugin = true;
        }
        fs::rename(&staged_plugin, &plugin_dest)?;
        published_plugin = true;

        fs::rename(&staged_root_pkg, package_root.join("package.json"))?;

        for cfg in &staged_configs {
            fs::rename(&cfg.staged, &cfg.path)?;
            committed.push(cfg);
        }
        Ok(())
    })();

    if let Err(error) = commit_result {
        for cfg in committed.into_iter().rev() {
            if let Some(backup) = &cfg.backup {
                let _ = fs::rename(backup, &cfg.path);
            } else {
                let _ = fs::remove_file(&cfg.path);
            }
        }
        if published_plugin {
            let _ = fs::remove_dir_all(&plugin_dest);
        }
        if moved_plugin {
            let _ = fs::rename(&previous_plugin, &plugin_dest);
        }
        return Err(error).context("Applying OpenCode plugin configuration");
    }

    Ok(HostOutcome {
        host: Host::OpenCode,
        plugin: plugin.name().to_owned(),
        status: if was_installed {
            ActionStatus::Updated
        } else {
            ActionStatus::Installed
        },
        detail: format!("Configured {} in {}", plugin.name(), config_dir.display()),
    })
}

pub fn uninstall(plugin: PluginKind, env: &SetupEnvironment) -> Result<HostOutcome> {
    let config_dir = opencode_config_dir(env)?;
    if !config_dir.is_dir() {
        return Ok(HostOutcome {
            host: Host::OpenCode,
            plugin: plugin.name().to_owned(),
            status: ActionStatus::Skipped,
            detail: format!(
                "OpenCode config directory not found ({})",
                config_dir.display()
            ),
        });
    }

    let config_name = match plugin {
        PluginKind::AgentixBridge => "cli",
        PluginKind::TaskixManager => "opencode",
    };
    let mut updates = plan_config_updates(&config_dir, config_name, plugin, None)?;
    if plugin == PluginKind::AgentixBridge {
        updates.extend(plan_legacy_tui_cleanup(&config_dir, plugin)?);
    }

    let package_root = config_dir.join(PACKAGE_DIR_NAME);
    let plugin_dest = package_root.join("plugins").join(plugin.name());
    let mut changed = false;

    for update in updates {
        if update.changed {
            let mut temp = tempfile::NamedTempFile::new_in(&config_dir)?;
            std::io::Write::write_all(&mut temp, update.text.as_bytes())?;
            temp.persist(&update.path)?;
            changed = true;
        }
    }

    if plugin_dest.exists() {
        fs::remove_dir_all(&plugin_dest)?;
        changed = true;
    }
    // Remove `.agentix-plugin` container if the other plugin is not installed either.
    let other_dest = package_root.join("plugins").join(plugin.other().name());
    if !other_dest.exists() && package_root.exists() {
        let _ = fs::remove_dir_all(&package_root);
    }

    Ok(HostOutcome {
        host: Host::OpenCode,
        plugin: plugin.name().to_owned(),
        status: if changed {
            ActionStatus::Removed
        } else {
            ActionStatus::Skipped
        },
        detail: if changed {
            format!("Removed {} from {}", plugin.name(), config_dir.display())
        } else {
            format!("{} is not installed in OpenCode", plugin.name())
        },
    })
}

fn opencode_config_dir(env: &SetupEnvironment) -> Result<PathBuf> {
    if let Some(dir) = &env.opencode_config_dir {
        return Ok(dir.clone());
    }
    if let Some(dir) = std::env::var_os("OPENCODE_CONFIG_DIR").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    let xdg = env
        .xdg_config_home
        .clone()
        .or_else(|| {
            std::env::var_os("XDG_CONFIG_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| env.home_dir.as_ref().map(|h| h.join(".config")))
        .or_else(|| dirs::home_dir().map(|h| h.join(".config")))
        .context("Cannot determine OpenCode config directory")?;
    Ok(xdg.join("opencode"))
}

fn prepare_root_package_json(repo_dir: &Path) -> Result<String> {
    let raw = fs::read_to_string(repo_dir.join("package.json"))
        .with_context(|| format!("Reading {}", repo_dir.join("package.json").display()))?;
    let mut pkg: Value = serde_json::from_str(&raw).context("Parsing repository package.json")?;
    if let Some(obj) = pkg.as_object_mut() {
        obj.remove("workspaces");
        obj.remove("devDependencies");
    }
    let mut formatted = serde_json::to_string_pretty(&pkg)?;
    formatted.push('\n');
    Ok(formatted)
}

struct ConfigUpdate {
    path: PathBuf,
    text: String,
    changed: bool,
}

struct StagedConfig {
    path: PathBuf,
    staged: PathBuf,
    backup: Option<PathBuf>,
}

fn plan_config_updates(
    config_dir: &Path,
    name: &str,
    plugin: PluginKind,
    entry: Option<&str>,
) -> Result<Vec<ConfigUpdate>> {
    let extensions: &[&str] = if name == "cli" {
        &["json"]
    } else {
        &["json", "jsonc"]
    };
    let mut files = Vec::new();
    for ext in extensions {
        let path = config_dir.join(format!("{name}.{ext}"));
        if path.exists() {
            let text = fs::read_to_string(&path)
                .with_context(|| format!("Reading OpenCode config {}", path.display()))?;
            files.push((path, text));
        }
    }
    if files.is_empty() && entry.is_some() {
        files.push((config_dir.join(format!("{name}.json")), "{}\n".to_owned()));
    }

    let last_index = files.len().saturating_sub(1);
    let mut updates = Vec::with_capacity(files.len());
    for (idx, (path, original)) in files.into_iter().enumerate() {
        let target_entry = if idx == last_index { entry } else { None };
        let cleaned = edit_jsonc_plugins(&original, "plugin", plugin, None, config_dir)?;
        let rewritten = edit_jsonc_plugins(&cleaned, "plugins", plugin, target_entry, config_dir)?;
        let changed = rewritten != original;
        updates.push(ConfigUpdate {
            path,
            text: rewritten,
            changed,
        });
    }
    Ok(updates)
}

fn plan_legacy_tui_cleanup(config_dir: &Path, plugin: PluginKind) -> Result<Vec<ConfigUpdate>> {
    let mut updates = Vec::new();
    for ext in ["json", "jsonc"] {
        let path = config_dir.join(format!("tui.{ext}"));
        if path.exists() {
            let original = fs::read_to_string(&path)?;
            let rewritten = edit_jsonc_plugins(&original, "plugin", plugin, None, config_dir)?;
            let changed = rewritten != original;
            if changed {
                updates.push(ConfigUpdate {
                    path,
                    text: rewritten,
                    changed,
                });
            }
        }
    }
    Ok(updates)
}

fn is_owned_entry(spec: &str, plugin: PluginKind, config_dir: &Path) -> bool {
    let plugin_name = plugin.name();
    let local_prefix = Url::from_file_path(config_dir.join(PACKAGE_DIR_NAME))
        .ok()
        .map(|u| format!("{}/plugins/{plugin_name}", u.as_str().trim_end_matches('/')));
    if let Some(prefix) = local_prefix
        && (spec == prefix || spec.starts_with(&format!("{prefix}/")))
    {
        return true;
    }
    // Match remote specs like `github:tenfyzhong/agentix#<ref>::path:plugins/<plugin_name>`
    if let Some(rest) = spec.strip_prefix("github:tenfyzhong/agentix#")
        && let Some((ref_part, path_part)) = rest.split_once("::path:plugins/")
        && !ref_part.is_empty()
        && !ref_part.contains(':')
        && path_part == plugin_name
    {
        return true;
    }
    false
}

#[derive(Debug)]
struct Token {
    start: usize,
    end: usize,
    text: String,
}

fn tokenize_jsonc(text: &str) -> Result<Vec<Token>> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
            continue;
        }
        // Block comment
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            let mut closed = false;
            while i + 1 < bytes.len() {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            ensure!(closed, "Unterminated block comment in OpenCode config");
            continue;
        }
        // String literal
        if b == b'"' {
            let start = i;
            i += 1;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    closed = true;
                    break;
                }
                i += 1;
            }
            ensure!(closed, "Unterminated string literal in OpenCode config");
            tokens.push(Token {
                start,
                end: i,
                text: text[start..i].to_owned(),
            });
            continue;
        }
        // Punctuation
        if matches!(b, b'{' | b'}' | b'[' | b']' | b',' | b':') {
            tokens.push(Token {
                start: i,
                end: i + 1,
                text: text[i..=i].to_owned(),
            });
            i += 1;
            continue;
        }
        // Bare slash that is neither `//` nor `/*` is invalid JSONC.
        ensure!(
            b != b'/',
            "Unexpected '/' character in OpenCode config at byte {i}"
        );
        // Bare literal (true, false, null, numbers)
        let start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && !matches!(bytes[i], b'{' | b'}' | b'[' | b']' | b',' | b':' | b'/')
        {
            i += 1;
        }
        ensure!(
            i > start,
            "Unexpected token in OpenCode config at byte {start}"
        );
        tokens.push(Token {
            start,
            end: i,
            text: text[start..i].to_owned(),
        });
    }
    Ok(tokens)
}

fn edit_jsonc_plugins(
    text: &str,
    key: &str,
    plugin: PluginKind,
    entry: Option<&str>,
    config_dir: &Path,
) -> Result<String> {
    let tokens = tokenize_jsonc(text)?;
    ensure!(!tokens.is_empty(), "OpenCode config must be a JSON object");

    // Strip trailing commas before `]` or `}` so serde_json can parse cleanly.
    let mut cleaned = String::with_capacity(text.len());
    for (i, token) in tokens.iter().enumerate() {
        let is_trailing_comma = token.text == ","
            && tokens
                .get(i + 1)
                .is_some_and(|next| next.text == "]" || next.text == "}");
        if !is_trailing_comma {
            if !cleaned.is_empty() {
                cleaned.push(' ');
            }
            cleaned.push_str(&token.text);
        }
    }

    let value: Value =
        serde_json::from_str(&cleaned).context("Parsing OpenCode configuration JSON")?;
    let obj = value
        .as_object()
        .context("OpenCode config must be a JSON object")?;
    let before = match obj.get(key) {
        None => Vec::new(),
        Some(Value::Array(items)) => items.clone(),
        Some(_) => bail!("OpenCode '{key}' setting must be an array"),
    };

    let mut plugins: Vec<Value> = before
        .iter()
        .filter(|item| {
            let spec = match item {
                Value::String(s) => Some(s.as_str()),
                Value::Array(arr) => arr.first().and_then(Value::as_str),
                Value::Object(map) => map.get("package").and_then(Value::as_str),
                _ => None,
            };
            spec.is_none_or(|s| !is_owned_entry(s, plugin, config_dir))
        })
        .cloned()
        .collect();

    let unchanged_removal = entry.is_none() && plugins.len() == before.len();
    if unchanged_removal {
        return Ok(text.to_owned());
    }
    if let Some(new_entry) = entry {
        plugins.push(Value::String(new_entry.to_owned()));
    }

    // Locate the byte range of the value for `key` at top-level depth 1.
    let quoted_key = serde_json::to_string(key)?;
    let value_range = find_top_level_value_range(&tokens, &quoted_key);

    let formatted = serde_json::to_string_pretty(&plugins)?;
    if let Some((start, end)) = value_range {
        let mut out = String::with_capacity(text.len() + formatted.len());
        out.push_str(&text[..start]);
        out.push_str(&formatted);
        out.push_str(&text[end..]);
        return Ok(out);
    }

    if entry.is_none() {
        return Ok(text.to_owned());
    }

    let end_brace = tokens.last().context("Missing closing brace")?.start;
    let has_trailing_comma = tokens
        .len()
        .checked_sub(2)
        .and_then(|idx| tokens.get(idx))
        .is_some_and(|tok| tok.text == ",");
    let mut out = String::with_capacity(text.len() + formatted.len() + 32);
    out.push_str(&text[..end_brace]);
    if !obj.is_empty() && !has_trailing_comma {
        out.push(',');
    }
    out.push_str("\n  ");
    out.push_str(&quoted_key);
    out.push_str(": ");
    out.push_str(&formatted);
    out.push('\n');
    out.push_str(&text[end_brace..]);
    Ok(out)
}

fn find_top_level_value_range(tokens: &[Token], quoted_key: &str) -> Option<(usize, usize)> {
    let mut depth: i32 = 0;
    let mut value_range = None;
    for i in 0..tokens.len() {
        let t = &tokens[i].text;
        if depth == 1
            && *t == quoted_key
            && tokens.get(i + 1).is_some_and(|next| next.text == ":")
            && let Some(first) = tokens.get(i + 2)
        {
            let mut j = i + 2;
            let mut nested: i32 = 0;
            while j < tokens.len() {
                let s = tokens[j].text.as_str();
                if s == "[" || s == "{" {
                    nested += 1;
                } else if s == "]" || s == "}" {
                    nested -= 1;
                }
                j += 1;
                if nested <= 0 {
                    break;
                }
            }
            if let Some(last) = tokens.get(j - 1) {
                value_range = Some((first.start, last.end));
            }
        }
        if t == "{" || t == "[" {
            depth += 1;
        } else if t == "}" || t == "]" {
            depth -= 1;
        }
    }
    value_range
}
