//! Generate literal shell exports without initializing runtime configuration.

use std::{collections::BTreeMap, path::Path};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

#[derive(Clone, Copy)]
enum Dialect {
    Posix,
    Fish,
    PowerShell,
}

impl Dialect {
    fn parse(name: &str) -> Result<Self> {
        let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
        let name = name.trim_start_matches('-').trim_end_matches(".exe");
        match name.to_ascii_lowercase().as_str() {
            "sh" | "bash" | "zsh" | "dash" | "ksh" | "ash" => Ok(Self::Posix),
            "fish" => Ok(Self::Fish),
            "powershell" | "pwsh" => Ok(Self::PowerShell),
            _ => bail!("unsupported shell; use --shell sh, bash, zsh, fish, or powershell"),
        }
    }

    fn detect() -> Result<Self> {
        let mut system = System::new();
        let mut pid = Pid::from_u32(std::process::id());
        // Refresh only our ancestry, without collecting environment or command lines.
        for depth in 0..64 {
            system.refresh_processes_specifics(
                ProcessesToUpdate::Some(&[pid]),
                true,
                ProcessRefreshKind::nothing(),
            );
            let Some(process) = system.process(pid) else {
                break;
            };
            if depth > 0 {
                let name = process.name().to_string_lossy();
                if let Ok(shell) = Self::parse(&name) {
                    return Ok(shell);
                }
                if matches!(
                    name.as_ref(),
                    "nu" | "nushell" | "csh" | "tcsh" | "elvish" | "xonsh" | "cmd.exe" | "cmd"
                ) {
                    bail!("unsupported calling shell; specify --shell for the target shell");
                }
            }
            let Some(parent) = process.parent().filter(|parent| *parent != pid) else {
                break;
            };
            pid = parent;
        }
        let fallback =
            std::env::var("SHELL").context("cannot detect calling shell; specify --shell")?;
        Self::parse(&fallback)
    }

    fn assignment(self, key: &str, value: &str) -> String {
        match self {
            Self::Posix => format!("export {key}='{}';\n", value.replace('\'', "'\\''")),
            Self::Fish => format!(
                "set -Ux {key} '{}';\n",
                value.replace('\\', "\\\\").replace('\'', "\\'")
            ),
            Self::PowerShell => format!("$env:{key} = '{}';\n", value.replace('\'', "''")),
        }
    }
}

/// Parse Node dotenv values, retaining portable names for safe shell export.
/// Shared fixtures exercise this contract against node:util.parseEnv.
pub fn parse(source: &str) -> Result<BTreeMap<String, String>> {
    if source.contains('\0') {
        bail!("invalid environment configuration");
    }
    let source = source.replace('\r', "");
    let trim = |s: &str| s.trim_matches([' ', '\t', '\n']).to_owned();
    let mut remaining = source.as_str();
    let mut values = BTreeMap::new();
    while !remaining.is_empty() {
        remaining = remaining.trim_matches([' ', '\t', '\n']);
        if remaining.is_empty() {
            break;
        }
        if remaining.starts_with('#') {
            remaining = remaining.split_once('\n').map_or("", |(_, rest)| rest);
            continue;
        }
        let Some(boundary) = remaining.find(['=', '\n']) else {
            break;
        };
        if remaining.as_bytes()[boundary] == b'\n' {
            remaining = &remaining[boundary + 1..];
            continue;
        }
        let key = trim(&remaining[..boundary]);
        let key = key.strip_prefix("export ").map_or(key.as_str(), str::trim);
        remaining = &remaining[boundary + 1..];
        if !valid_key(key) {
            bail!("invalid environment configuration");
        }
        if remaining.is_empty() || remaining.starts_with('\n') {
            values.insert(key.to_owned(), String::new());
            continue;
        }
        remaining = remaining.trim_matches([' ', '\t', '\n']);
        let quote = remaining
            .chars()
            .next()
            .filter(|c| matches!(c, '\'' | '"' | '`'));
        let closing = quote.and_then(|q| remaining[1..].find(q).map(|i| i + 1));
        let value;
        if let Some(end) = closing {
            value = if quote == Some('"') {
                remaining[1..end].replace("\\n", "\n")
            } else {
                remaining[1..end].to_owned()
            };
            remaining = remaining[end + 1..]
                .split_once('\n')
                .map_or("", |(_, rest)| rest);
        } else {
            let (line, rest) = remaining.split_once('\n').unwrap_or((remaining, ""));
            value = if quote.is_some() {
                line.to_owned()
            } else {
                trim(line.split_once('#').map_or(line, |(value, _)| value))
            };
            remaining = rest;
        }
        values.insert(key.to_owned(), value);
    }
    Ok(values)
}

/// The env file lives beside the selected TOML, even when TOML does not exist.
pub fn path(config: &Path, app: &str) -> Result<std::path::PathBuf> {
    Ok(crate::expand_home(config)?.with_file_name(format!("{app}.env")))
}

// Keep the path allowlist aligned with plugins/shared/environment.mjs.
fn file_defaults(mut values: BTreeMap<String, String>) -> Result<BTreeMap<String, String>> {
    const PATH_KEYS: &[&str] = &[
        "AGENTIX_CONFIG",
        "AGENTIX_LOGIN_SHELL",
        "AGENTIX_CLAUDE_DATA_DIR",
        "AGENTIX_OPENCODE_STATE_DIR",
        "AGENTIX_ANTIGRAVITY_DATA_DIR",
        "AGENTIX_ANTIGRAVITY_SESSION_DIR",
        "CODEX_HOME",
        "TASKIX_CONFIG",
        "TASKIX_BIN",
        "TASKIX_LOGIN_SHELL",
        "TASKIX_ANTIGRAVITY_DATA_DIR",
        "TASKIX_DECISION_METRICS_DB",
    ];
    // This global setting belongs to the host, never an application env file.
    values.remove("XDG_STATE_HOME");
    // Application logging is configured exclusively through config.toml.
    values.remove("RUST_LOG");
    for (key, value) in &mut values {
        if PATH_KEYS.contains(&key.as_str()) && (value == "~" || value.starts_with("~/")) {
            let home = std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .or_else(|| std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()))
                .map(std::path::PathBuf::from)
                .or_else(dirs::home_dir)
                .context("home directory unavailable")?;
            *value = if value == "~" {
                home
            } else {
                home.join(value[2..].trim_start_matches('/'))
            }
            .to_string_lossy()
            .into_owned();
        }
    }
    Ok(values)
}

pub fn load(path: &Path) -> Result<BTreeMap<String, String>> {
    match std::fs::read_to_string(path) {
        Ok(source) => file_defaults(parse(&source)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(error).context("read environment configuration"),
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct TaskixSettings {
    workflow: Option<WorkflowSettings>,
    shell: Option<ShellSettings>,
    antigravity: Option<AntigravitySettings>,
    decisions: Option<DecisionDefaults>,
    proxy: Option<ProxyDefaults>,
    memory: Option<MemorySettings>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkflowSettings {
    language: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShellSettings {
    login: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AntigravitySettings {
    data_dir: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct DecisionDefaults {
    enabled: Option<bool>,
    provider: Option<String>,
    protocol: Option<String>,
    url: Option<String>,
    model: Option<String>,
    api_key: Option<String>,
    api_key_env: Option<String>,
    api_key_pass: Option<String>,
    min_confidence: Option<f64>,
    metrics_enabled: Option<bool>,
    metrics_database: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ProxyDefaults {
    http: Option<String>,
    https: Option<String>,
    no_proxy: Option<String>,
}

#[derive(Deserialize)]
struct MemorySettings {
    enabled: Option<bool>,
}

fn load_taskix_settings(config: &Path) -> Result<TaskixSettings> {
    let source = match std::fs::read_to_string(crate::expand_home(config)?) {
        Ok(source) => source,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(TaskixSettings::default());
        }
        Err(error) => return Err(error).context("read Taskix configuration"),
    };
    toml::from_str(&source).map_err(|_| anyhow::anyhow!("invalid Taskix TOML configuration"))
}

/// Read credentials from TOML without exporting them to the process environment.
pub fn taskix_decision_credential(config: &Path) -> Result<Option<agentix_secrets::ApiKey>> {
    let settings = load_taskix_settings(config)?.decisions.unwrap_or_default();
    agentix_secrets::ApiKeySource::select(
        settings.api_key.as_deref(),
        settings.api_key_env.as_deref(),
        settings.api_key_pass.as_deref(),
    )?
    .map(agentix_secrets::ApiKeySource::resolve)
    .transpose()
}

fn taskix_settings_defaults(config: &Path) -> Result<BTreeMap<String, String>> {
    let settings = load_taskix_settings(config)?;
    let has_settings = settings.workflow.is_some()
        || settings.shell.is_some()
        || settings.antigravity.is_some()
        || settings.decisions.is_some()
        || settings.proxy.is_some()
        || settings
            .memory
            .is_some_and(|section| section.enabled.is_some());
    let antigravity_data_dir = settings.antigravity.and_then(|section| section.data_dir);
    if let Some(path) = &antigravity_data_dir {
        anyhow::ensure!(
            crate::expand_home(Path::new(path))?.is_absolute(),
            "antigravity.data_dir must be absolute or start with ~/"
        );
    }
    let decision = settings.decisions.unwrap_or_default();
    let proxy = settings.proxy.unwrap_or_default();
    let values = [
        ("TASKIX_TOML_SETTINGS", has_settings.then(|| "1".into())),
        (
            "TASKIX_LANG",
            settings.workflow.and_then(|section| section.language),
        ),
        (
            "TASKIX_LOGIN_SHELL",
            settings.shell.and_then(|section| section.login),
        ),
        ("TASKIX_ANTIGRAVITY_DATA_DIR", antigravity_data_dir),
        (
            "TASKIX_DECISION_ENABLED",
            decision.enabled.map(|v| v.to_string()),
        ),
        ("TASKIX_DECISION_PROVIDER", decision.provider),
        ("TASKIX_DECISION_PROTOCOL", decision.protocol),
        ("TASKIX_DECISION_URL", decision.url),
        ("TASKIX_DECISION_MODEL", decision.model),
        (
            "TASKIX_DECISION_MIN_CONFIDENCE",
            decision.min_confidence.map(|v| v.to_string()),
        ),
        (
            "TASKIX_DECISION_METRICS_ENABLED",
            decision.metrics_enabled.map(|v| v.to_string()),
        ),
        ("TASKIX_DECISION_METRICS_DB", decision.metrics_database),
        ("http_proxy", proxy.http),
        ("https_proxy", proxy.https),
        ("no_proxy", proxy.no_proxy),
    ];
    file_defaults(
        values
            .into_iter()
            .filter_map(|(key, value)| value.map(|value| (key.to_owned(), value)))
            .collect(),
    )
}

/// Read a dedicated env file and return a complete script, never partial output.
pub fn export(path: &Path, shell: Option<&str>) -> Result<String> {
    let path = crate::expand_home(path)?;
    let source = std::fs::read_to_string(&path).context("read environment configuration")?;
    let values = file_defaults(parse(&source)?)?;
    let shell = shell.map_or_else(Dialect::detect, Dialect::parse)?;
    Ok(values
        .into_iter()
        .map(|(key, value)| shell.assignment(&key, &value))
        .collect())
}

/// Start with file defaults without unsafe mutation of a process environment.
/// Unix exec preserves the PID and signals. Windows waits for the replacement.
/// Existing environment values, including empty ones, always win.
pub fn bootstrap(config: &Path, app: &str) -> Result<()> {
    let marker = format!("{}_LOCAL_ENV_PID", app.to_ascii_uppercase());
    if std::env::var(&marker).ok().as_deref() == Some(&std::process::id().to_string()) {
        return Ok(());
    }
    let mut values = load(&path(config, app)?)?;
    if app == "taskix" {
        values.extend(taskix_settings_defaults(config)?);
    }
    let defaults: BTreeMap<_, _> = values
        .into_iter()
        .filter(|(key, _)| std::env::var_os(key).is_none())
        .collect();
    if defaults.is_empty() {
        return Ok(());
    }
    let mut command = std::process::Command::new(std::env::current_exe()?);
    command.args(std::env::args_os().skip(1)).envs(defaults);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.env(marker, std::process::id().to_string());
        Err(command.exec()).context("restart with local environment configuration")
    }
    #[cfg(not(unix))]
    {
        let status = command
            .status()
            .context("start with local environment configuration")?;
        std::process::exit(status.code().unwrap_or(1))
    }
}

fn valid_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_files_cannot_set_or_export_global_state_home() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("taskix.env");
        std::fs::write(
            &file,
            "XDG_STATE_HOME=~/private-state\nRUST_LOG=trace\nOTHER=retained\n",
        )
        .unwrap();
        assert_eq!(
            load(&file).unwrap(),
            BTreeMap::from([("OTHER".into(), "retained".into())])
        );
        assert_eq!(
            export(&file, Some("fish")).unwrap(),
            "set -Ux OTHER 'retained';\n"
        );
    }

    #[test]
    fn loads_and_exports_home_paths_without_expanding_other_values() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("taskix.env");
        std::fs::write(&file, "TASKIX_BIN=~/bin/taskix\nCODEX_HOME=~\nOPENAI_API_KEY=~/literal\nCUSTOM_PATH=~/literal\nTASKIX_LOGIN_SHELL=~someone/bin/fish\nAGENTIX_LOGIN_SHELL=$HOME/bin/fish\n").unwrap();
        let values = load(&file).unwrap();
        let home = std::env::var_os("HOME")
            .filter(|value| !value.is_empty())
            .or_else(|| std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()))
            .map(std::path::PathBuf::from)
            .or_else(dirs::home_dir)
            .unwrap();
        assert_eq!(
            values["TASKIX_BIN"],
            home.join("bin/taskix").to_string_lossy()
        );
        assert_eq!(values["CODEX_HOME"], home.to_string_lossy());
        assert_eq!(values["OPENAI_API_KEY"], "~/literal");
        assert_eq!(values["CUSTOM_PATH"], "~/literal");
        assert_eq!(values["TASKIX_LOGIN_SHELL"], "~someone/bin/fish");
        assert_eq!(values["AGENTIX_LOGIN_SHELL"], "$HOME/bin/fish");
        let script = export(&file, Some("fish")).unwrap();
        assert!(script.contains(&Dialect::Fish.assignment("TASKIX_BIN", &values["TASKIX_BIN"])));
    }

    #[test]
    fn accepts_only_portable_environment_identifiers() {
        for name in ["A", "_", "TASKIX_CONFIG", "http_proxy", "A1"] {
            assert!(valid_key(name), "{name}");
        }
        for name in ["", "1A", "A-B", "A=B", "A;echo", "A\nB", "变量"] {
            assert!(!valid_key(name), "{name}");
        }
    }

    #[test]
    fn recognizes_shell_paths_and_login_names() {
        for name in ["/bin/bash", "-zsh", "/bin/sh", "dash", "ksh", "ash"] {
            assert!(matches!(Dialect::parse(name).unwrap(), Dialect::Posix));
        }
        assert!(matches!(
            Dialect::parse("/usr/local/bin/fish").unwrap(),
            Dialect::Fish
        ));
        assert!(matches!(
            Dialect::parse("C:\\Program Files\\PowerShell\\7\\pwsh.exe").unwrap(),
            Dialect::PowerShell
        ));
        for name in ["", "nu", "fishy", "cmd.exe"] {
            assert!(Dialect::parse(name).is_err());
        }
    }

    #[test]
    fn shared_plugin_syntax_fixtures() {
        let cases: serde_json::Value = serde_json::from_str(include_str!(
            "../../../plugins/shared/environment-fixtures.json"
        ))
        .unwrap();
        for item in cases["valid"].as_array().unwrap() {
            assert_eq!(
                serde_json::to_value(parse(item["source"].as_str().unwrap()).unwrap()).unwrap(),
                item["values"]
            );
        }
        for source in cases["invalid"].as_array().unwrap() {
            assert!(parse(source.as_str().unwrap()).is_err());
        }
    }

    #[test]
    fn literal_environment_parser_matches_plugin_contract() {
        let values =
            parse("# comment\r\nA=one=two\nB=\"$HOME $(secret)\"\nC='a\\b'\nEMPTY=\n").unwrap();
        assert_eq!(values["A"], "one=two");
        assert_eq!(values["B"], "$HOME $(secret)");
        assert_eq!(values["C"], "a\\b");
        assert_eq!(values["EMPTY"], "");
        for source in ["BAD-KEY=secret", "A=secret\0"] {
            let error = parse(source).unwrap_err().to_string();
            assert!(!error.contains("secret"));
        }
    }
}
