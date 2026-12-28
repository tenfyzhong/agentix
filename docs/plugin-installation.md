# Install plugins without a checkout

Install Agentix, Taskix, Git, Node.js, and the host CLI first. Run the CLI setup
commands from any directory; cloning Agentix and running Make are unnecessary.

## Recommended: Built-in CLI setup

Both CLIs include a built-in `setup` command that installs and updates host
integrations using a managed Git cache (`$XDG_CACHE_HOME/agentix/repository`,
falling back to `~/.cache/agentix/repository`). Subsequent runs perform an
incremental `git fetch` and `git switch` in place instead of cloning the
repository again.

```sh
# Configure Codex shell integration and Agentix Bridge plugins for all detected hosts
agentix setup

# Configure Obsidian (when config.toml exists) and Taskix Manager plugins for all detected hosts
taskix setup
```

You can also target a single host (`codex`, `agy`/`antigravity`, `claude`, `pi`,
`omp`, `opencode`, plus `obsidian` for `taskix`):

```sh
agentix setup codex
agentix setup agy
taskix setup codex
taskix setup agy
```

Release builds default to their matching release tag (`X.Y.Z`); development
builds default to `main`. Use `--ref <BRANCH_OR_TAG>` to pin or switch refs,
rerun `agentix setup` / `taskix setup` to update plugins in place, and pass
`--uninstall` to remove a host integration.

| Host | `agentix setup <host>` | `taskix setup <host>` |
| --- | --- | --- |
| `codex` | Codex shell wrapper (`~/.local/share/agentix/bin/codex`) | Taskix Manager plugin |
| `agy` (`antigravity`) | Agentix Bridge native plugin | Taskix Manager native plugin |
| `claude` | Agentix Bridge plugin | Taskix Manager plugin |
| `pi` | Agentix Bridge extension | Taskix Manager extension and skill |
| `omp` | Agentix Bridge plugin | Taskix Manager plugin |
| `opencode` | Agentix Bridge TUI plugin | Taskix Manager server plugin |
| `obsidian` | — | Native Bases task boards and Taskix Sync |

## Manual host commands

If you prefer invoking host plugin managers directly, run the commands for your
host from any directory. This section covers all six supported hosts: Codex,
Claude Code, Pi, OMP, OpenCode, and Antigravity.

## Codex

Install Agentix's shell integration, then open a new terminal and run `codex`:

```sh
agentix setup codex
```

Use `agentix setup codex --uninstall` to remove the shell integration. See the
[Codex setup guide](https://github.com/tenfyzhong/agentix/wiki/Configuration-and-Operations#codex)
for shell selection, lifecycle, and custom endpoints.

For Taskix workflows, install Taskix Manager from the marketplace:

```sh
codex plugin marketplace add tenfyzhong/agentix --ref main
codex plugin add taskix-manager@agentix
codex plugin list
```

Start a new Codex thread after installing Taskix Manager, and review and trust
its hooks with `/hooks`.

To refresh the marketplace and installed plugin:

```sh
codex plugin marketplace upgrade agentix
codex plugin add taskix-manager@agentix
```

To remove it:

```sh
codex plugin remove taskix-manager@agentix
codex plugin marketplace remove agentix
```

## Claude Code

Install both plugins:

```sh
claude plugin marketplace add tenfyzhong/agentix@main
claude plugin install taskix-manager@agentix
claude plugin install agentix-bridge@agentix
claude plugin list
```

These commands use the default user scope. Restart Claude Code after installation
or update so its hooks and bridge load in the original session.

To update:

```sh
claude plugin marketplace update agentix
claude plugin update taskix-manager@agentix
claude plugin update agentix-bridge@agentix
```

To remove:

```sh
claude plugin uninstall taskix-manager@agentix
claude plugin uninstall agentix-bridge@agentix
claude plugin marketplace remove agentix
```

## Pi

Install the repository package, which includes both host extensions and the
shared Taskix skill:

```sh
pi install git:github.com/tenfyzhong/agentix@main
pi list
```

Restart Pi after installation or update to load the extensions. The default is a
user installation; add `-l` to install only for the current project.

To update:

```sh
pi update git:github.com/tenfyzhong/agentix@main
```

To remove:

```sh
pi remove git:github.com/tenfyzhong/agentix@main
```

Use the same source string that was installed. For project-local installations,
run the removal command with `-l` from that project.

## OpenCode 2.0.32+

```sh
opencode plugin add 'github:tenfyzhong/agentix#main::path:plugins/taskix-manager'
opencode plugin add 'github:tenfyzhong/agentix#main::path:plugins/agentix-bridge'
```

Use `opencode plugin update` to update. Restart the TUI and its background server
(`opencode service restart`) after finishing active work. The native installer
registers the server and TUI exports in their respective configurations.

## Antigravity CLI

```sh
agy plugin install https://github.com/tenfyzhong/agentix/tree/main/plugins/taskix-manager
agy plugin install https://github.com/tenfyzhong/agentix/tree/main/plugins/agentix-bridge
```

Repeat the commands to update and restart agy. See [Antigravity](antigravity.md)
for configuration and removal.

## OMP

```sh
omp plugin marketplace add tenfyzhong/agentix
omp plugin install taskix-manager@agentix
omp plugin install agentix-bridge@agentix
```

To update, run `omp plugin marketplace update agentix`, then repeat both install
commands with `--force`. Restart OMP to load the extensions. To remove them, use
`omp plugin uninstall taskix-manager@agentix` and
`omp plugin uninstall agentix-bridge@agentix`.

## Existing installations and development

Do not keep legacy local and remote copies enabled together. Remove old
registrations using the host's plugin manager before switching sources.
Developers can use `make plugin HOSTS=opencode` in a checkout to migrate old
OpenCode registrations while preserving unrelated settings.

The Make targets remain developer conveniences for published branches. OMP's
native marketplace command follows the repository default branch; its non-main
developer helper retains a managed branch checkout because the native command
has no branch selector. Ordinary main installations use native commands directly.

## Verification

The opt-in Node test uses isolated homes and starts in an empty directory:

```sh
AGENTIX_TEST_NATIVE_REMOTE_INSTALL=1 node --test plugins/taskix-manager/tests/native-remote-install.test.mjs
```

It verifies native downloads and registrations from published main. Local package
and installer regression tests verify unpublished changes; remote tests do not
claim that those changes have been published or that model conversations passed.

## Unified release versions

The tooling in this section is introduced by the unified-version change; use a
checkout containing it until the first release with this policy is published.

Agentix, Taskix, both host plugins, and Taskix Sync use the same release tag.
CI-produced CLI archives contain the release version; direct Git plugin installs
keep the committed development manifest version (see Release packaging below).
The commands above use `main`, a development channel. To install a stable release,
select a published numeric tag from [Releases](https://github.com/tenfyzhong/agentix/releases)
and replace `main` in the Codex, Claude, Pi, OpenCode and agy source references
with that exact tag. Upgrade the two CLIs and plugins together. Releases before
this policy was introduced retain their historical independent plugin versions.

A tag is pinned: refreshing it does not move to the next release. To upgrade,
remove the old marketplace/source registration using the commands above, then
install the new tag. For Pi, remove the exact old `git:...@TAG` source before
installing the new one to avoid duplicate extensions. Keep unrelated plugins.
OMP's native marketplace command follows main; use the checkout helper below
for a fixed tag, since OMP has no native marketplace ref selector.

With a checkout containing the unified-version tooling:

```sh
make plugin-stable HOSTS=codex
make plugin PLUGIN_TAG=1.2.3 HOSTS="pi claude"
make remove-plugin PLUGIN_TAG=1.2.3 HOSTS=pi
```

`1.2.3` is an example, not a claim that this tag exists. `plugin-stable` resolves
GitHub's latest stable release once, then passes the same numeric tag to every
selected host. An unavailable tag fails before the installer changes the
installation. With no `PLUGIN_TAG`, `make plugin` follows the published GitHub
branch matching the current checkout. Rerun the command to update an existing
installation or switch its branch or tag. Codex and OMP reuse their managed
checkouts. Pi reuses its Git package checkout. Claude Code keeps the GitHub
repository and ref in its user settings and reuses its native checkout for
updates to the same ref. Running `make plugin HOSTS=claude` also migrates older
directory registrations to the portable GitHub source. For Claude Code, use a
release tag whose name differs from every branch.

### Inspect the installed version

Use your host's plugin listing to locate its installed Taskix Manager directory:

```sh
node /path/to/installed/taskix-manager/version.mjs --check
```

The command reads that directory, not the current working checkout. It reports
version, source URL, branch/tag, full commit SHA, dirty state, latest release, and
update status. Without `--check` it works offline; `--json` returns structured
output. To inspect an older plugin without this script, or Agentix Bridge or
Taskix Sync, use the new script with `--path /actual/plugin/directory`. From a
checkout the equivalent is:

```sh
make plugin-status PLUGIN_PATH=/path/to/installed/taskix-manager
```

A source checkout is not proof of an installed or active host plugin. Choose the
actual directory reported by the host, and restart that host after updating.
Caches without Git metadata report an unknown source/commit; equal manifest
versions alone do not prove current code. Branch checks compare its local SHA
with the same remote branch; stable tag checks compare release versions. Dirty
sources report `modified`. Missing metadata, deleted branches, API rate limits
and network failures report `unknown`, never `current`. This command is read-only
and does not refresh caches or change host registrations.

### Release packaging

Maintainers can invoke the repository's `release-version` skill with an explicit
version (for example `$release-version 0.8.1`). It updates main, prepares and checks
a version-only release PR, waits for CI, squash-merges the checked head, then
creates and pushes an annotated tag at the squash commit. A release request
without a version must ask for one before making changes.

For same-repository `release/X.Y.Z` PRs, the Tests workflow verifies that the
entire diff exactly matches the base version-preparation output before skipping
its test jobs. Version checks and formatting/Clippy remain active. Code or
dependency changes, ordinary PRs, main pushes and manual runs still run tests.

Development uses the most recent release number with build metadata, for example
`0.8.0+dev`. It does not reserve the next release number. Development CLI builds
append the commit (`0.8.0+dev.<sha>`) and `.dirty` when appropriate. Build metadata
does not affect SemVer precedence; compare source commits for development updates.

Before publishing, run `make prepare-release VERSION=0.8.1` and
`make check-versions TAG=0.8.1`, then commit the updated VERSION, Cargo/npm metadata,
lockfiles and plugin manifests in a release PR. After merging, tag that exact
commit with the numeric version (no `v` prefix). Release CI rejects mismatching
versions instead of rewriting source files. Git-native installations pinned to
new release tags therefore receive both the matching code and manifest version.
Existing tags are unchanged; historical tags created with development manifests
still contain those original manifests.

After successful archive and Homebrew publication, CI opens a signed-off
`development/0.8.1` PR targeting main, updating all components to `0.8.1+dev`.
It reuses existing PRs, recovers a branch pushed before PR creation failed, and
skips main if its version no longer matches the release. It never pushes main or
merges the PR. If main moves while preparing the branch, rerun the release
workflow after inspecting the current version. Merge the development PR only while
main still has the corresponding stable version; close it if a newer release PR
has superseded it. Closed PRs are not recreated automatically.

The repository must allow GitHub Actions to create pull requests. Optionally set
`RELEASE_PR_TOKEN` to a repository-scoped token with Contents and Pull requests
write access to run PR checks without the approval required for GitHub-token
created PRs. Otherwise the workflow uses `GITHUB_TOKEN`; approve its PR workflow
runs as required by GitHub. See [GitHub token behavior](https://docs.github.com/en/actions/concepts/security/github_token).

The Taskix release archive includes taskix-manager and its Obsidian manifest.
Use `taskix setup obsidian` to update the desktop plugin and install its local
IPC client beside the plugin entry point. Start `taskix serve` with the same
configuration that Taskix Sync uses.
CLI and plugin installations remain separate operations. Protocol/schema
versions and third-party dependencies remain independent. Caches without Git
metadata cannot prove their source commit from the manifest alone.
