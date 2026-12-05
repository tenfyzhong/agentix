# Local environment files

Agentix loads local defaults from `~/.config/agentix/agentix.env`. Copy
[`config/agentix.env.example`](../config/agentix.env.example) and uncomment the
settings you need. Taskix also accepts an optional `taskix.env` beside its
`config.toml`, at `~/.config/taskix/taskix.env` by default.

Taskix can read its operating settings from `~/.config/taskix/config.toml`.
Start with [`config/taskix.example.toml`](../config/taskix.example.toml) for a new
installation. Upgrade Taskix and Taskix Manager before moving existing settings.

```toml
language = "zh-CN"

[shell]
login = "/opt/homebrew/bin/fish"

[antigravity]
data_dir = "~/.local/share/taskix/antigravity"

[memory]
enabled = false

[decisions]
enabled = true
provider = "openai"
api_key_pass = "taskix/decisions"
metrics_enabled = true
```

The `[decisions]` table also accepts `protocol`, `url`, `model`, `min_confidence`
and `metrics_database`. Antigravity hooks and their MCP server use the same
identity directory from the service. The path accepts an absolute
location or `~/`. The service sends host preferences over local IPC without
credentials or proxy URLs.

Explicit command options take priority over inherited process environment,
which takes priority over the corresponding Taskix TOML settings and then
the env file. An inherited empty value still overrides file defaults.
Restart `taskix serve` after changing startup settings. Remove the old env file
once the new service and plugins are working and all its required settings
have been migrated. Keep any proxy variables required by the service when
moving settings out of the env file. Settings used to select the config file, such as
`TASKIX_CONFIG`, still come from the launch environment.

CLIs load defaults at startup before runtime configuration. On Unix they use
`exec` when defaults must be added, preserving PID and signals without unsafe
process-environment mutation. On Windows the bootstrap waits for the replacement
process and returns its exit status. Child processes inherit the resulting
values. This never modifies a parent shell or fish universal variables.

Agentix Bridge and Taskix Manager independently load their own files, including
when started directly by an agent host. Plugins cache file contents in memory
once per resolved path for the lifetime of the process, and do not modify the
host's shared `process.env`. Restart a resident host/plugin or service after
editing a file. New hook processes see the new file automatically. Missing files
are optional during normal startup; invalid variable names, NUL bytes or unreadable files report errors.

Use `--config PATH` to select a CLI TOML file and its adjacent env file. Taskix
also honors inherited `TASKIX_CONFIG`. Standalone plugins honor inherited
`TASKIX_CONFIG` or `AGENTIX_CONFIG` to locate their corresponding files.
Set these selectors outside the env file; discovery happens before it is read.

## Outbound proxies

Agentix and Taskix use the same environment variables for outgoing HTTP requests.
Set `http_proxy` or `HTTP_PROXY` for HTTP destinations and `https_proxy` or
`HTTPS_PROXY` for HTTPS destinations. Use `NO_PROXY` or `no_proxy` for destinations
that should connect directly. Export the variables where the service starts and
restart it after changes. See [outbound proxy examples](https://github.com/tenfyzhong/agentix/wiki/Configuration-and-Operations#outbound-proxies-from-the-environment).

## Taskix credentials

Choose one field in `[decisions]` or in each `[memory.providers.<name>]` table.

| Field | Value |
| --- | --- |
| `api_key` | The API key itself. |
| `api_key_env` | The name of an environment variable, such as `OPENAI_API_KEY`. |
| `api_key_pass` | A relative pass entry, such as `taskix/openai`. |

If the variable named by `api_key_env` is unset, Taskix checks the corresponding
`_PASS` variable for a pass entry. A present but invalid value fails validation.
Decisions can use provider environment defaults when all three fields are omitted.

Keep a `config.toml` containing direct keys private to the service user.
On Unix, use permissions `0600`. Rotate a direct key by updating the file and
running `taskix reload`. Restart `taskix serve` after changing
`antigravity.data_dir`.

## Dotenv format

Plugins use Node's built-in `util.parseEnv`, without a third-party parser or
`process.loadEnvFile`. The API requires Node 20.12.0 / 21.7.0 or newer; use a
current Node LTS release. Compatible Bun hosts must provide `node:util.parseEnv`.
Rust uses the same value rules, covered by shared fixtures tested against Node.

Use `KEY=VALUE` with portable names matching `[A-Za-z_][A-Za-z0-9_]*`.
An optional `export ` prefix is accepted. Duplicate keys use the last value.
Unquoted values are trimmed and `#` starts a comment; quote values containing
literal `#`. Matching single, double or backtick quotes preserve whitespace
and allow multiline values. Double-quoted `\n` becomes a newline; single quotes
preserve backslashes. Empty values are supported. All values remain strings.

There is no variable interpolation, command substitution or shell evaluation.
`$HOME`, `${VAR}`, `$(...)` and `~user` remain literal.
As with Node, lines without `=` are ignored and an unmatched opening quote
remains part of the line's value. This is not a strict syntax checker.
NUL bytes and parsed nonportable variable names are rejected without exposing
values in diagnostics, so generated shell exports remain safe.

## Home shorthand in paths

Known filesystem settings accept `~` and `~/...` in both env files. CLIs,
plugins and optional shell exports expand them using inherited `HOME`, then
`USERPROFILE`, then the operating system home directory. An env-file `HOME`
value does not change this base. Inherited overrides remain unchanged.

Supported keys are `AGENTIX_CONFIG`, `AGENTIX_LOGIN_SHELL`,
`AGENTIX_CLAUDE_DATA_DIR`, `AGENTIX_OPENCODE_STATE_DIR`,
`AGENTIX_ANTIGRAVITY_DATA_DIR`, `AGENTIX_ANTIGRAVITY_SESSION_DIR`, `CODEX_HOME`,
`TASKIX_CONFIG`, `TASKIX_BIN` (legacy), `TASKIX_LOGIN_SHELL`,
`TASKIX_ANTIGRAVITY_DATA_DIR` and `TASKIX_DECISION_METRICS_DB`.
Config selectors still need to be set outside the file for discovery.
`TASKIX_BIN` expansion does not restore the legacy executable override; plugins
resolve the Taskix executable through `PATH`.

```dotenv
CODEX_HOME=~/.codex
TASKIX_DECISION_METRICS_DB=~/.local/state/taskix/decision-metrics.sqlite
```

Other values, including credentials, URLs and unknown keys, remain literal even
when they begin with `~/`. For example, `OPENAI_API_KEY=~/secret` is a literal
key, not a reference to a file. Path expansion does not execute shell code.

`XDG_STATE_HOME` is a global host setting. Both application env files ignore
this key during loading and shell export; an inherited global value (including
an empty value) remains unchanged. Configure it in the host environment, not in
`agentix.env` or `taskix.env`.

Logging is configured only through `[logging].level` in each application's
`config.toml`. `RUST_LOG` in application env files is ignored during loading and
export. An inherited `RUST_LOG` does not override either application's logger.

## Migration

Move entries out of the old TOML `[environment]` table into the matching env
file, removing the table header and TOML-specific escaping. The old table is no
longer used for exports or automatic loading. Remove old shell definitions if
you want file defaults to take effect; in fish, remove the corresponding
universal variables with `set -eU NAME` (and any shadowing global/local values).
Neither installed configuration nor existing shell variables is changed for you.

## Optional shell export

`agentix env` and `taskix env` still print executable assignments from these same
env files, without initializing services or databases. They export file values,
not unrelated inherited variables. Use this only when another tool needs them.

```fish
agentix env | source
taskix env | source
```

Fish output uses `set -Ux`, so explicitly applying it persists values across
sessions. In bash, zsh or POSIX sh, use `eval "$(taskix env)"`; in PowerShell use
`taskix env | Out-String | Invoke-Expression` (likewise for Agentix).

Shell detection walks the calling process ancestry, with `$SHELL` as fallback.
Override with `env --shell sh|bash|zsh|fish|powershell|pwsh`. Unsupported shells
produce an error. `--config PATH` still selects the adjacent env file, and
`taskix env` rejects `--json`. An explicitly requested export requires an existing
env file; an empty file emits nothing. Invalid entries fail before any script is
printed. Output is sorted and quoted literally. Protect files and generated
scripts containing credentials with appropriate file permissions.

## Optional pass credentials

Memory accepts `api_key_pass` directly, or `api_key_env` with a matching `_PASS`
entry in `taskix.env`. Plugins accept `TASKIX_DECISION_API_KEY_PASS`. Configure
GPG/pinentry for the service user first; otherwise use a direct API key.
See [pass setup and precedence](https://github.com/tenfyzhong/agentix/wiki/Pass-Secrets).
