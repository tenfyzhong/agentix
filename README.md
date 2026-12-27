# Agentix

Agentix connects local Codex, Pi, Oh My Pi, Claude Code, OpenCode, and Antigravity sessions to Telegram, Feishu, or Slack. Attach a session from chat, send prompts, and follow the agent's replies.

## Features

- Browse local agent sessions, attach from chat, and follow streamed replies and history.
- Control Codex models, reasoning, plans, and reviews; answer Codex and OpenCode approvals and questions in IM.
- Restore session bindings after restarts and receive background completion notifications.
- Create Codex, Pi, OMP, Claude Code, OpenCode, and Antigravity sessions from chat with optional rmux, tmux, or Rex integration.
- Coordinate work with standalone Taskix and browse project, Job, and Task boards in IM or Obsidian.
- Retain evidenced project decisions with optional Taskix memory.
- Verify Jobs before completion and synchronize Obsidian status edits with automatic rollback on failure.

## Quick start

### Install

#### macOS and Linux

Install with Homebrew:

```sh
brew tap tenfyzhong/tap
brew install agentix
```

For Codex, install the official standalone CLI (0.153.0 or newer). The Homebrew Codex package does not include the managed app-server layout Agentix requires:

```sh
curl -fsSL https://chatgpt.com/codex/install.sh | sh
```

#### Windows (x86_64)

Download and extract `agentix-<version>-x86_64-pc-windows-msvc.zip` from the [latest release](https://github.com/tenfyzhong/agentix/releases/latest), then add its directory to `PATH`. Pi/OMP live bridges can use a configured loopback TCP endpoint on Windows; Codex Unix sockets and rmux/tmux/Rex terminal delivery require macOS/Linux. See [installation options](https://github.com/tenfyzhong/agentix/wiki/Installation) for checksums and source builds.

### Configure

For a Homebrew installation, copy the example configuration:

```sh
mkdir -p ~/.config/agentix
cp "$(brew --prefix agentix)/share/agentix/agentix.example.toml" ~/.config/agentix/config.toml
chmod 600 ~/.config/agentix/config.toml
```

On Windows, assuming the archive was extracted into `agentix`:

```powershell
New-Item -ItemType Directory -Force "$HOME\.config\agentix" | Out-Null
Copy-Item .\agentix\agentix.example.toml "$HOME\.config\agentix\config.toml"
```

Edit `~/.config/agentix/config.toml`:

1. Enable the backend you use: `[agent.codex]`, `[agent.pi]`, `[agent.omp]`, `[agent.claude]`, `[agent.opencode]`, or `[agent.antigravity]`. The example enables Codex; each table selects its backend without a `kind` field.
2. Set `[channel].kind` to `telegram`, `feishu`, or `slack`.
3. Fill in the matching channel table: Telegram `token`, Feishu `app_id` and `app_secret`, or Slack `bot_token` and `app_token`. Each secret also accepts a direct pass entry via its `_pass` field; configure pinentry first ([setup](docs/pass-secrets.md)).
4. Leave the selected channel's owner list empty for first-time claiming.

Pi/OMP need the [live-session bridge](https://github.com/tenfyzhong/agentix/wiki/Pi-and-OMP) loaded in the original terminal. Claude Code needs the [bridge plugin and terminal setup](https://github.com/tenfyzhong/agentix/wiki/Claude-Code). OpenCode 2.0.32+ uses the [OpenCode TUI and server plugins](https://github.com/tenfyzhong/agentix/wiki/OpenCode). Antigravity agy 1.5.5 uses the [native plugins and terminal bridge](https://github.com/tenfyzhong/agentix/wiki/Antigravity). For Windows configuration, bot creation, and other settings, see [Getting started](https://github.com/tenfyzhong/agentix/wiki/Getting-Started) and [configuration and operations](https://github.com/tenfyzhong/agentix/wiki/Configuration-and-Operations).

### Start and claim the bot

Start Agentix and keep it running:

```sh
agentix serve
```

On Windows, use `agentix.exe serve`; run `agentix.exe doctor` from another terminal for diagnostics.

From another local terminal:

```sh
agentix client claim
```

Send the printed `/claim <code>` command to the bot in a private chat. In Slack, send `/agentix /claim <code>` in the bot DM. Skip claiming if your owner ID is already configured. A Homebrew installation can run in the background with `brew services start tenfyzhong/tap/agentix`.

### Connect and use a session

For Codex in fish, zsh, or bash, install the shell integration once:

```sh
agentix setup codex
```

Open a new terminal and run `codex` as usual. Agentix starts its local Codex proxy when you launch an integrated session. The Codex CLI and its daemon can run while `agentix serve` is down. Once the service starts, it can discover the sessions launched through the integration. Sessions already connected directly to Codex can rejoin through the integration by resuming them in a new CLI process.

Run `agentix setup codex --uninstall` before removing Agentix. Pass `--shell fish`, `--shell zsh`, or `--shell bash` to select a specific shell for setup or removal. See [Codex configuration and troubleshooting](https://github.com/tenfyzhong/agentix/wiki/Configuration-and-Operations#codex) for custom endpoints.

For Pi, OMP, Claude Code, OpenCode, or Antigravity, start the configured host with its bridge loaded and keep the original terminal running.

1. Send `/sessions` outside a session topic. In Slack or Feishu, and in Telegram private chats or forum supergroups, choose **Create topic** if needed, then **Open topic**. In flat chats, choose **Attach**.
2. Reply in the session topic to send input. Opening a topic preserves its current owner. If another chat controls the session, select **Take control** before sending input there.
3. Use `/history` to browse turns. Use `/exit` to request agent exit where supported (Codex requires its original CLI in the configured rmux, tmux, or Rex).
4. Send `/help` to see available commands. Inside a topic it lists session commands and, when the Taskix board is enabled, project commands.

Starting a session in the terminal makes it visible in `/sessions`. **Create topic** and the first eligible background notification share the same topic for that session in the chat. When the session exits, its topic keeps the history and shows the exit status. Resuming the same session reuses that topic. Running `/new` inside a topic creates a new one when the agent confirms the replacement and forwards queued input in order.

Agentix enables **Threaded Mode** for Telegram bot private chats at startup using [Bot API 10.5 or later](https://core.telegram.org/bots/api#setmysettings). If it cannot enable topics, the Telegram service reports a startup error. In private chats, run `/sessions` in **General**, then open a session topic to send prompts. In Telegram supergroups, enable **Topics**, grant the bot **Manage Topics** as an administrator, and run `/sessions@your_bot_username` in **General**.

If **Open topic** in an older Telegram session list leaves the list open, run `/sessions` again on the updated service to get fresh links.

Mention the bot outside a session topic in group chats. Inside a topic, authorized owners can reply directly when the bot receives ordinary group messages. Feishu requires `im:message.group_msg` for these replies. Slack requires `message.channels` and `message.groups` for public and private channels respectively. If another Codex process owns the session's writer, the attachment is read-only; send prompts through the original process.

Taskix can read its runtime settings from `config.toml` and serves host preferences over local IPC. Agentix and Taskix also load the optional `agentix.env` and `taskix.env` beside their TOML configurations. Plugins cache these defaults per process; global shell
exports are optional. `agentix env` and `taskix env` still generate shell scripts
from the same files, with `set -Ux` for fish. See
[Local environment files](docs/environment-export.md) for setup and migration.

## Detailed documentation

Read the [GitHub Wiki](https://github.com/tenfyzhong/agentix/wiki) for the full guides and advanced options:

- [Installation](https://github.com/tenfyzhong/agentix/wiki/Installation): Homebrew, release archives, Windows, source builds, and shell completions.
- [Application metrics](docs/application-metrics.md): application and own-process metrics, one grouped Grafana Cloud dashboard and alerts.
- [Configuration and operations](https://github.com/tenfyzhong/agentix/wiki/Configuration-and-Operations): backends, chat channels, startup, reload, and diagnostics.
- [Using Agentix](https://github.com/tenfyzhong/agentix/wiki/Usage): session attachment, commands, prompts, history, and queues.
- [Agent setup](https://github.com/tenfyzhong/agentix/wiki#user-content-set-up-your-environment): Pi, OMP, Claude Code, OpenCode, Antigravity, and Slack guides.
- [Taskix workflows](https://github.com/tenfyzhong/agentix/wiki#user-content-optional-taskix-workflows): host plugins, Jobs and Tasks, Obsidian, memory, and backups.

Start `taskix serve` after initialization to enable the normal Taskix CLI and host plugins. Check the running service with `taskix status --json`. [Taskix service guide](https://github.com/tenfyzhong/agentix/wiki/Taskix#run-the-taskix-service).

Obsidian task boards require **Obsidian 1.14 or newer** with the built-in Bases plugin. Run `taskix setup obsidian` to install Taskix Sync for status changes and bounded, scrollable boards. TaskNotes is no longer required. Recent Jobs includes all unarchived Jobs without a per-status limit.

## Development

See [CONTRIBUTING.md](CONTRIBUTING.md) for the development workflow, tests, and releases. Architecture, protocols, benchmarks, and implementation reviews are indexed in [Technical documentation](docs/README.md).

For local Rex terminal integration, configure `[multiplexer] kind = "rex"` and start Rex before Agentix. See [Rex multiplexer](docs/rex-multiplexer.md) for executable discovery, supported operations, and validation coverage.

Install OpenCode, Antigravity, and OMP plugins with [native commands](docs/plugin-installation.md), without cloning this repository.
