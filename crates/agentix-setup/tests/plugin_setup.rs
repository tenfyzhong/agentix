use agentix_setup::{
    ActionStatus, CheckoutStatus, Host, PluginKind, RefKind, RefSpec, SetupEnvironment,
    SetupOptions, default_ref_for_version, install_hosts, resolve_ref, sync_repository,
    uninstall_hosts,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct RemoteRepoFixture {
    _root: tempfile::TempDir,
    root_path: PathBuf,
    remote: PathBuf,
    cache: PathBuf,
}

impl RemoteRepoFixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let root_path = root.path().canonicalize().unwrap();
        let remote = root_path.join("remote");
        let cache = root_path.join("cache").join("repository");
        fs::create_dir_all(&remote).unwrap();

        let fixture = Self {
            _root: root,
            root_path,
            remote,
            cache,
        };
        fixture.git(&["init", "--initial-branch=main"]);
        fixture.write_plugin_tree("v1");
        fixture.commit("initial");
        fixture.git(&["tag", "0.10.0"]);
        fixture
    }

    fn remote_url(&self) -> String {
        let raw = self.remote.to_string_lossy();
        let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
        url::Url::from_file_path(Path::new(stripped))
            .expect("valid local file URL for remote fixture")
            .to_string()
    }

    fn git_null_config() -> &'static str {
        if cfg!(windows) { "NUL" } else { "/dev/null" }
    }

    fn git_env() -> SetupEnvironment {
        let mut env = SetupEnvironment::default();
        env.extra_env
            .insert("GIT_CONFIG_NOSYSTEM".into(), "1".into());
        env.extra_env
            .insert("GIT_CONFIG_GLOBAL".into(), Self::git_null_config().into());
        env
    }

    fn git(&self, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(&self.remote)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", Self::git_null_config())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn write_plugin_tree(&self, revision: &str) {
        fs::create_dir_all(self.remote.join(".claude-plugin")).unwrap();
        fs::create_dir_all(self.remote.join(".agents/plugins")).unwrap();
        fs::create_dir_all(self.remote.join("plugins/taskix-manager/opencode")).unwrap();
        fs::create_dir_all(self.remote.join("plugins/agentix-bridge/opencode")).unwrap();
        fs::write(
            self.remote.join("package.json"),
            r#"{"name":"agentix-plugins","version":"0.10.0+dev","type":"module","exports":{".":"./plugins/taskix-manager/opencode/server.mjs","./tui":"./plugins/agentix-bridge/opencode/tui.mjs"}}"#,
        )
        .unwrap();
        fs::write(
            self.remote.join(".claude-plugin/marketplace.json"),
            r#"{"name":"agentix","plugins":[{"name":"taskix-manager","source":"./plugins/taskix-manager"},{"name":"agentix-bridge","source":"./plugins/agentix-bridge"}]}"#,
        )
        .unwrap();
        fs::write(
            self.remote.join(".agents/plugins/marketplace.json"),
            r#"{"name":"agentix","plugins":[{"name":"taskix-manager","source":{"source":"local","path":"./plugins/taskix-manager"}}]}"#,
        )
        .unwrap();
        fs::write(
            self.remote.join("plugins/taskix-manager/revision.txt"),
            revision,
        )
        .unwrap();
        fs::write(
            self.remote
                .join("plugins/taskix-manager/opencode/server.mjs"),
            format!("export default {{ id: 'taskix', rev: '{revision}', setup() {{}} }};\n"),
        )
        .unwrap();
        fs::write(
            self.remote.join("plugins/agentix-bridge/revision.txt"),
            revision,
        )
        .unwrap();
        fs::write(
            self.remote.join("plugins/agentix-bridge/opencode/tui.mjs"),
            format!("export default {{ id: 'bridge', rev: '{revision}', setup() {{}} }};\n"),
        )
        .unwrap();
    }

    fn commit(&self, message: &str) -> String {
        self.git(&["add", "."]);
        self.git(&[
            "-c",
            "user.name=Tests",
            "-c",
            "user.email=tests@example.test",
            "commit",
            "-m",
            message,
        ]);
        self.git(&["rev-parse", "HEAD"])
    }
}

#[test]
fn default_ref_aligns_release_versions_to_tags_and_dev_versions_to_main() {
    assert_eq!(
        default_ref_for_version("0.10.0"),
        RefSpec {
            kind: RefKind::Tag,
            name: "0.10.0".into(),
        }
    );
    assert_eq!(
        default_ref_for_version("0.10.0+dev"),
        RefSpec {
            kind: RefKind::Branch,
            name: "main".into(),
        }
    );
    assert_eq!(
        default_ref_for_version("0.10.0+dev.07c5c38abc12"),
        RefSpec {
            kind: RefKind::Branch,
            name: "main".into(),
        }
    );
    assert_eq!(
        default_ref_for_version("0.0.0-local.abcdef.release"),
        RefSpec {
            kind: RefKind::Branch,
            name: "main".into(),
        }
    );
}

#[test]
fn sync_repository_reuses_git_checkout_for_incremental_updates_and_preserves_state_on_failure() {
    let fixture = RemoteRepoFixture::new();
    let env = RemoteRepoFixture::git_env();
    let remote = fixture.remote_url();
    let main_ref = RefSpec {
        kind: RefKind::Branch,
        name: "main".into(),
    };

    let first = sync_repository(&fixture.cache, &remote, &main_ref, &env).unwrap();
    assert_eq!(first.status, CheckoutStatus::Installed);
    assert!(first.previous_commit.is_none());
    assert_eq!(
        fs::read_to_string(fixture.cache.join("plugins/taskix-manager/revision.txt")).unwrap(),
        "v1"
    );

    // Mark `.git` to prove subsequent updates fetch in place instead of cloning from scratch.
    let git_marker = fixture.cache.join(".git/reused-cache-marker");
    fs::write(&git_marker, "keep").unwrap();

    // Repeated sync with no new commits reports UpToDate and keeps `.git`.
    let repeat = sync_repository(&fixture.cache, &remote, &main_ref, &env).unwrap();
    assert_eq!(repeat.status, CheckoutStatus::UpToDate);
    assert_eq!(repeat.commit, first.commit);
    assert_eq!(fs::read_to_string(&git_marker).unwrap(), "keep");

    // Advance remote main and verify incremental fetch updates the working tree without re-cloning.
    fixture.write_plugin_tree("v2");
    let v2_commit = fixture.commit("advance main");
    let updated = sync_repository(&fixture.cache, &remote, &main_ref, &env).unwrap();
    assert_eq!(updated.status, CheckoutStatus::Updated);
    assert_eq!(
        updated.previous_commit.as_deref(),
        Some(first.commit.as_str())
    );
    assert_eq!(updated.commit, v2_commit);
    assert_eq!(
        fs::read_to_string(fixture.cache.join("plugins/taskix-manager/revision.txt")).unwrap(),
        "v2"
    );
    assert_eq!(fs::read_to_string(&git_marker).unwrap(), "keep");

    // Switch to release tag 0.10.0 in place.
    let tag_ref = resolve_ref(&remote, "0.10.0", None, &env).unwrap();
    assert_eq!(
        tag_ref,
        RefSpec {
            kind: RefKind::Tag,
            name: "0.10.0".into(),
        }
    );
    let tagged = sync_repository(&fixture.cache, &remote, &tag_ref, &env).unwrap();
    assert_eq!(tagged.status, CheckoutStatus::Updated);
    assert_eq!(
        fs::read_to_string(fixture.cache.join("plugins/taskix-manager/revision.txt")).unwrap(),
        "v1"
    );
    assert_eq!(fs::read_to_string(&git_marker).unwrap(), "keep");

    // A missing ref fails cleanly without clobbering the existing checkout.
    let missing = RefSpec {
        kind: RefKind::Branch,
        name: "nonexistent-branch".into(),
    };
    assert!(sync_repository(&fixture.cache, &remote, &missing, &env).is_err());
    assert_eq!(
        fs::read_to_string(fixture.cache.join("plugins/taskix-manager/revision.txt")).unwrap(),
        "v1"
    );
    assert_eq!(fs::read_to_string(&git_marker).unwrap(), "keep");
}

#[cfg(unix)]
fn write_executable(path: &Path, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn opencode_installs_updates_and_removes_agentix_and_taskix_independently() {
    let fixture = RemoteRepoFixture::new();
    let bin_dir = fixture.root_path.join("bin");
    let opencode_dir = fixture.root_path.join("opencode");
    fs::create_dir_all(&bin_dir).unwrap();
    fs::create_dir_all(&opencode_dir).unwrap();
    let opencode_bin = bin_dir.join("opencode");
    write_executable(&opencode_bin, "#!/bin/sh\nexit 0\n");

    let cli_json = opencode_dir.join("cli.json");
    let server_json = opencode_dir.join("opencode.json");
    fs::write(
        &cli_json,
        "{\n  // keep comment\n  \"plugins\": [\"other-tui\"]\n}\n",
    )
    .unwrap();
    fs::write(&server_json, "{\"plugins\":[\"other-server\"]}\n").unwrap();

    let mut env = RemoteRepoFixture::git_env();
    env.opencode_config_dir = Some(opencode_dir.clone());
    env.cli_overrides.insert(Host::OpenCode, opencode_bin);

    let mut agentix_opts = SetupOptions::new(PluginKind::AgentixBridge, "0.10.0+dev");
    agentix_opts.repo_url = Some(fixture.remote_url());
    agentix_opts.cache_dir = Some(fixture.cache.clone());
    agentix_opts.env = env.clone();

    let (_, outcomes) = install_hosts(&[Host::OpenCode], &agentix_opts, false).unwrap();
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].status, ActionStatus::Installed);
    let cli_text = fs::read_to_string(&cli_json).unwrap();
    assert!(cli_text.contains("// keep comment"));
    assert!(cli_text.contains("other-tui"));
    assert!(cli_text.contains("plugins/agentix-bridge"));
    let server_text = fs::read_to_string(&server_json).unwrap();
    assert!(!server_text.contains("taskix-manager"));

    let mut taskix_opts = SetupOptions::new(PluginKind::TaskixManager, "0.10.0+dev");
    taskix_opts.repo_url = Some(fixture.remote_url());
    taskix_opts.cache_dir = Some(fixture.cache.clone());
    taskix_opts.env = env;

    let (_, outcomes) = install_hosts(&[Host::OpenCode], &taskix_opts, false).unwrap();
    assert_eq!(outcomes[0].status, ActionStatus::Installed);
    let server_text = fs::read_to_string(&server_json).unwrap();
    assert!(server_text.contains("other-server"));
    assert!(server_text.contains("plugins/taskix-manager"));

    fixture.write_plugin_tree("v2");
    fixture.commit("v2");
    let (_, outcomes) = install_hosts(&[Host::OpenCode], &taskix_opts, false).unwrap();
    assert_eq!(outcomes[0].status, ActionStatus::Updated);
    assert_eq!(
        fs::read_to_string(
            opencode_dir.join(".agentix-plugin/plugins/taskix-manager/revision.txt")
        )
        .unwrap(),
        "v2"
    );

    let removed = uninstall_hosts(&[Host::OpenCode], &agentix_opts, false).unwrap();
    assert_eq!(removed[0].status, ActionStatus::Removed);
    let cli_after = fs::read_to_string(&cli_json).unwrap();
    assert!(!cli_after.contains("agentix-bridge"));
    assert!(cli_after.contains("other-tui"));
    assert!(
        fs::read_to_string(&server_json)
            .unwrap()
            .contains("plugins/taskix-manager")
    );
}

#[cfg(unix)]
#[test]
fn opencode_rejects_bare_slash_in_malformed_config_without_looping() {
    let fixture = RemoteRepoFixture::new();
    let bin_dir = fixture.root_path.join("bin");
    let opencode_dir = fixture.root_path.join("opencode-bad");
    fs::create_dir_all(&bin_dir).unwrap();
    fs::create_dir_all(&opencode_dir).unwrap();
    let opencode_bin = bin_dir.join("opencode");
    write_executable(&opencode_bin, "#!/bin/sh\nexit 0\n");

    fs::write(
        opencode_dir.join("cli.json"),
        "{\n  \"path\": /tmp/unquoted\n}\n",
    )
    .unwrap();

    let mut env = RemoteRepoFixture::git_env();
    env.opencode_config_dir = Some(opencode_dir);
    env.cli_overrides.insert(Host::OpenCode, opencode_bin);

    let mut opts = SetupOptions::new(PluginKind::AgentixBridge, "0.10.0+dev");
    opts.repo_url = Some(fixture.remote_url());
    opts.cache_dir = Some(fixture.cache.clone());
    opts.env = env;

    let err = install_hosts(&[Host::OpenCode], &opts, false).unwrap_err();
    assert!(
        err.to_string().contains("Unexpected '/'"),
        "unexpected error: {err:#}"
    );
}

#[cfg(unix)]
fn js_path(path: &Path) -> String {
    serde_json::to_string(path).unwrap()
}

#[cfg(unix)]
fn write_mock_codex_and_omp(root: &Path, bin_dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let codex_state = root.join("codex-state.json");
    let codex_calls = root.join("codex-calls.log");
    fs::write(&codex_state, r#"{"source":null,"plugins":[]}"#).unwrap();
    let codex_bin = bin_dir.join("codex");
    let codex_state_js = js_path(&codex_state);
    let codex_calls_js = js_path(&codex_calls);
    write_executable(
        &codex_bin,
        &format!(
            r#"#!/usr/bin/env node
const fs = require("node:fs");
const statePath = {codex_state_js};
const callsPath = {codex_calls_js};
const state = JSON.parse(fs.readFileSync(statePath, "utf8"));
const args = process.argv.slice(2);
fs.appendFileSync(callsPath, JSON.stringify(args) + "\n");
if (args[0] === "plugin" && args[1] === "marketplace") {{
  if (args[2] === "list") {{
    const marketplaces = state.source ? [{{ name: "agentix", marketplaceSource: {{ sourceType: "local", source: state.source }} }}] : [];
    console.log(JSON.stringify({{ marketplaces }}));
  }} else if (args[2] === "add") {{
    state.source = args[3];
  }} else if (args[2] === "remove") {{
    state.source = null;
  }}
}} else if (args[0] === "plugin" && args[1] === "add") {{
  if (!state.plugins.includes(args[2])) state.plugins.push(args[2]);
}} else if (args[0] === "plugin" && args[1] === "remove") {{
  state.plugins = state.plugins.filter(p => p !== args[2]);
}}
fs.writeFileSync(statePath, JSON.stringify(state));
"#
        ),
    );

    let omp_state = root.join("omp-state.json");
    fs::write(&omp_state, r#"{"source":null,"plugins":[]}"#).unwrap();
    let omp_bin = bin_dir.join("omp");
    let omp_state_js = js_path(&omp_state);
    write_executable(
        &omp_bin,
        &format!(
            r#"#!/usr/bin/env node
const fs = require("node:fs");
const statePath = {omp_state_js};
const state = JSON.parse(fs.readFileSync(statePath, "utf8"));
const args = process.argv.slice(2);
if (args[0] === "plugin" && args[1] === "marketplace") {{
  if (args[2] === "list" && state.source) console.log("  agentix  " + state.source);
  else if (args[2] === "add") state.source = args[3];
  else if (args[2] === "remove") state.source = null;
}} else if (args[0] === "plugin" && args[1] === "install") {{
  if (!state.plugins.includes(args[2])) state.plugins.push(args[2]);
}} else if (args[0] === "plugin" && args[1] === "uninstall") {{
  state.plugins = state.plugins.filter(p => p !== args[2]);
}} else if (args[0] === "plugin" && args[1] === "list") {{
  for (const p of state.plugins) console.log(p);
}}
fs.writeFileSync(statePath, JSON.stringify(state));
"#
        ),
    );
    (codex_bin, omp_bin, omp_state)
}

#[cfg(unix)]
fn write_mock_agy_and_pi(root: &Path, bin_dir: &Path) -> (PathBuf, PathBuf) {
    let agy_root = root.join("agy-plugins");
    fs::create_dir_all(&agy_root).unwrap();
    let agy_state = root.join("agy-state.json");
    fs::write(&agy_state, "[]").unwrap();
    let agy_bin = bin_dir.join("agy");
    let agy_state_js = js_path(&agy_state);
    let agy_root_js = js_path(&agy_root);
    write_executable(
        &agy_bin,
        &format!(
            r#"#!/usr/bin/env node
const fs = require("node:fs");
const path = require("node:path");
const statePath = {agy_state_js};
const root = {agy_root_js};
let list = JSON.parse(fs.readFileSync(statePath, "utf8"));
const args = process.argv.slice(2);
if (args[0] === "plugin" && args[1] === "list") {{
  console.log(JSON.stringify(list));
}} else if (args[0] === "plugin" && args[1] === "install") {{
  const name = path.basename(args[2]);
  const dest = path.join(root, name);
  fs.rmSync(dest, {{ recursive: true, force: true }});
  fs.cpSync(args[2], dest, {{ recursive: true }});
  list = list.filter(p => p.name !== name);
  list.push({{ name, path: dest, enabled: true }});
}} else if (args[0] === "plugin" && args[1] === "disable") {{
  const item = list.find(p => p.name === args[2]);
  if (item) item.enabled = false;
}} else if (args[0] === "plugin" && args[1] === "uninstall") {{
  const item = list.find(p => p.name === args[2]);
  if (item) fs.rmSync(item.path, {{ recursive: true, force: true }});
  list = list.filter(p => p.name !== args[2]);
}}
fs.writeFileSync(statePath, JSON.stringify(list));
"#
        ),
    );

    let pi_state = root.join("pi-state.json");
    fs::write(&pi_state, "[]").unwrap();
    let pi_bin = bin_dir.join("pi");
    let pi_state_js = js_path(&pi_state);
    write_executable(
        &pi_bin,
        &format!(
            r#"#!/usr/bin/env node
const fs = require("node:fs");
const statePath = {pi_state_js};
let list = JSON.parse(fs.readFileSync(statePath, "utf8"));
const args = process.argv.slice(2);
if (args[0] === "list") {{
  console.log("User packages:");
  for (const item of list) console.log("  " + item + "\n    " + item);
}} else if (args[0] === "install") {{
  if (!list.includes(args[1])) list.push(args[1]);
}} else if (args[0] === "remove") {{
  list = list.filter(p => p !== args[1]);
}}
fs.writeFileSync(statePath, JSON.stringify(list));
"#
        ),
    );
    (agy_bin, pi_bin)
}

#[cfg(unix)]
fn install_mock_host_clis(root: &Path, bin_dir: &Path) -> (SetupEnvironment, PathBuf) {
    let (codex_bin, omp_bin, omp_state) = write_mock_codex_and_omp(root, bin_dir);
    let (agy_bin, pi_bin) = write_mock_agy_and_pi(root, bin_dir);
    let mut env = RemoteRepoFixture::git_env();
    env.cli_overrides.insert(Host::Codex, codex_bin);
    env.cli_overrides.insert(Host::Omp, omp_bin);
    env.cli_overrides.insert(Host::Antigravity, agy_bin);
    env.cli_overrides.insert(Host::Pi, pi_bin);
    (env, omp_state)
}

#[cfg(unix)]
#[test]
fn codex_omp_pi_and_agy_install_update_in_place_and_uninstall_cleanly() {
    let fixture = RemoteRepoFixture::new();
    let bin_dir = fixture.root_path.join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let (env, omp_state) = install_mock_host_clis(&fixture.root_path, &bin_dir);

    let mut taskix_opts = SetupOptions::new(PluginKind::TaskixManager, "0.10.0+dev");
    taskix_opts.repo_url = Some(fixture.remote_url());
    taskix_opts.cache_dir = Some(fixture.cache.clone());
    taskix_opts.env = env.clone();

    let (checkout, outcomes) = install_hosts(
        &[Host::Codex, Host::Omp, Host::Antigravity, Host::Pi],
        &taskix_opts,
        false,
    )
    .unwrap();
    assert!(checkout.is_some());
    assert_eq!(outcomes.len(), 4);
    assert!(outcomes.iter().all(|o| o.status == ActionStatus::Installed));

    // Also install agentix-bridge on OMP, Antigravity, Pi using the SAME cached repository.
    let mut agentix_opts = SetupOptions::new(PluginKind::AgentixBridge, "0.10.0+dev");
    agentix_opts.repo_url = Some(fixture.remote_url());
    agentix_opts.cache_dir = Some(fixture.cache.clone());
    agentix_opts.env = env;

    let (checkout2, outcomes2) = install_hosts(
        &[Host::Omp, Host::Antigravity, Host::Pi],
        &agentix_opts,
        false,
    )
    .unwrap();
    assert_eq!(checkout2.unwrap().status, CheckoutStatus::UpToDate);
    assert_eq!(outcomes2.len(), 3);

    // Uninstall agentix-bridge on OMP: taskix-manager and agentix marketplace must stay!
    let removed = uninstall_hosts(&[Host::Omp], &agentix_opts, false).unwrap();
    assert_eq!(removed[0].status, ActionStatus::Removed);
    let omp_after: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&omp_state).unwrap()).unwrap();
    assert_eq!(
        omp_after["plugins"],
        serde_json::json!(["taskix-manager@agentix"])
    );
    assert!(omp_after["source"].is_string());

    // Now uninstall taskix-manager on OMP: marketplace should be removed too.
    let removed = uninstall_hosts(&[Host::Omp], &taskix_opts, false).unwrap();
    assert_eq!(removed[0].status, ActionStatus::Removed);
    let omp_after: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&omp_state).unwrap()).unwrap();
    assert_eq!(omp_after["plugins"], serde_json::json!([]));
    assert!(omp_after["source"].is_null());
}

#[test]
fn skip_missing_cli_skips_absent_hosts_without_touching_git() {
    let fixture = RemoteRepoFixture::new();
    let mut env = RemoteRepoFixture::git_env();
    env.path = Some(fixture.root_path.join("empty-path").into_os_string());

    let mut opts = SetupOptions::new(PluginKind::AgentixBridge, "0.10.0+dev");
    opts.repo_url = Some(fixture.remote_url());
    opts.cache_dir = Some(fixture.cache.clone());
    opts.env = env;

    let (checkout, outcomes) = install_hosts(
        &[
            Host::Claude,
            Host::Pi,
            Host::Omp,
            Host::OpenCode,
            Host::Antigravity,
        ],
        &opts,
        true,
    )
    .unwrap();
    assert!(checkout.is_none());
    assert_eq!(outcomes.len(), 5);
    assert!(outcomes.iter().all(|o| o.status == ActionStatus::Skipped));
    assert!(!fixture.cache.exists());
}

#[cfg(unix)]
#[test]
fn claude_updates_native_checkout_in_place_refreshes_cache_and_uninstalls_independently() {
    let fixture = RemoteRepoFixture::new();
    let bin_dir = fixture.root_path.join("bin");
    let claude_cfg = fixture.root_path.join("claude-cfg");
    let claude_plugins = claude_cfg.join("plugins");
    fs::create_dir_all(&bin_dir).unwrap();
    fs::create_dir_all(&claude_plugins).unwrap();

    let claude_state = fixture.root_path.join("claude-state.json");
    fs::write(&claude_state, r#"{"marketplace":null,"plugins":[]}"#).unwrap();
    let claude_bin = bin_dir.join("claude");
    let claude_state_js = js_path(&claude_state);
    let claude_plugins_js = js_path(&claude_plugins);
    let remote_js = serde_json::to_string(&fixture.remote_url()).unwrap();
    write_executable(
        &claude_bin,
        &format!(
            r#"#!/usr/bin/env node
const fs = require("node:fs");
const path = require("node:path");
const {{ execFileSync }} = require("node:child_process");
const statePath = {claude_state_js};
const pluginsRoot = {claude_plugins_js};
const remote = {remote_js};
const state = JSON.parse(fs.readFileSync(statePath, "utf8"));
let args = process.argv.slice(2);
if (args[0] === "--settings") args = args.slice(2);
if (args[0] === "plugin" && args[1] === "marketplace") {{
  if (args[2] === "list") {{
    console.log(JSON.stringify(state.marketplace ? [state.marketplace] : []));
  }} else if (args[2] === "add") {{
    const [repo, ref] = args[3].split("@");
    const dest = path.join(pluginsRoot, "marketplaces", "agentix");
    fs.rmSync(dest, {{ recursive: true, force: true }});
    fs.mkdirSync(path.dirname(dest), {{ recursive: true }});
    execFileSync("git", ["clone", "--quiet", "--branch", ref, remote, dest]);
    state.marketplace = {{ name: "agentix", source: "github", repo, ref, installLocation: dest }};
  }} else if (args[2] === "remove") {{
    state.marketplace = null;
  }}
}} else if (args[0] === "plugin" && args[1] === "list") {{
  console.log(JSON.stringify(state.plugins));
}} else if (args[0] === "plugin" && args[1] === "install") {{
  const id = args[2];
  const name = id.split("@")[0];
  const installPath = path.join(pluginsRoot, "cache", "agentix", name, "0.10.0+dev");
  fs.mkdirSync(path.dirname(installPath), {{ recursive: true }});
  fs.cpSync(path.join(state.marketplace.installLocation, "plugins", name), installPath, {{ recursive: true }});
  state.plugins = state.plugins.filter(p => p.id !== id);
  state.plugins.push({{ id, scope: "user", enabled: true, installPath }});
}} else if (args[0] === "plugin" && args[1] === "update") {{
  // Simulate same-version manifest where Claude keeps installPath untouched.
}} else if (args[0] === "plugin" && args[1] === "uninstall") {{
  const id = args[2];
  state.plugins = state.plugins.filter(p => p.id !== id);
}}
fs.writeFileSync(statePath, JSON.stringify(state));
"#
        ),
    );

    let mut env = RemoteRepoFixture::git_env();
    env.claude_config_dir = Some(claude_cfg);
    env.claude_plugin_cache_dir = Some(claude_plugins.clone());
    env.cli_overrides.insert(Host::Claude, claude_bin);

    let mut taskix_opts = SetupOptions::new(PluginKind::TaskixManager, "0.10.0+dev");
    taskix_opts.repo_url = Some(fixture.remote_url());
    taskix_opts.cache_dir = Some(fixture.cache.clone());
    taskix_opts.env = env.clone();

    let (_, outcomes) = install_hosts(&[Host::Claude], &taskix_opts, false).unwrap();
    assert_eq!(outcomes[0].status, ActionStatus::Installed);

    let mut agentix_opts = SetupOptions::new(PluginKind::AgentixBridge, "0.10.0+dev");
    agentix_opts.repo_url = Some(fixture.remote_url());
    agentix_opts.cache_dir = Some(fixture.cache.clone());
    agentix_opts.env = env;

    let (_, outcomes) = install_hosts(&[Host::Claude], &agentix_opts, false).unwrap();
    assert_eq!(outcomes[0].status, ActionStatus::Installed);

    let mp_marker = claude_plugins.join("marketplaces/agentix/.git/reused-claude-marker");
    fs::write(&mp_marker, "keep").unwrap();

    // Advance remote main at the same manifest version and verify in-place git fetch + cache refresh.
    fixture.write_plugin_tree("v2-claude");
    fixture.commit("advance main for claude");
    let (_, outcomes) = install_hosts(&[Host::Claude], &taskix_opts, false).unwrap();
    assert_eq!(outcomes[0].status, ActionStatus::Updated);
    assert_eq!(fs::read_to_string(&mp_marker).unwrap(), "keep");
    assert_eq!(
        fs::read_to_string(
            claude_plugins.join("cache/agentix/taskix-manager/0.10.0+dev/revision.txt")
        )
        .unwrap(),
        "v2-claude"
    );

    // Uninstall taskix-manager: marketplace stays because agentix-bridge is still installed.
    let removed = uninstall_hosts(&[Host::Claude], &taskix_opts, false).unwrap();
    assert_eq!(removed[0].status, ActionStatus::Removed);
    let state: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&claude_state).unwrap()).unwrap();
    assert!(state["marketplace"].is_object());
    assert_eq!(state["plugins"].as_array().unwrap().len(), 1);

    // Uninstall agentix-bridge: marketplace is removed once no @agentix plugins remain.
    let removed = uninstall_hosts(&[Host::Claude], &agentix_opts, false).unwrap();
    assert_eq!(removed[0].status, ActionStatus::Removed);
    let state: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&claude_state).unwrap()).unwrap();
    assert!(state["marketplace"].is_null());
}
