//! End-to-end CLI tests for `taskix setup`.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

struct TaskixSetupFixture {
    _root: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    bin: PathBuf,
    remote: PathBuf,
    cache: PathBuf,
    codex_state: PathBuf,
    opencode_dir: PathBuf,
}

impl TaskixSetupFixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let home = root.join("home");
        let bin = root.join("bin");
        let remote = root.join("remote");
        let cache = root.join("cache/agentix/repository");
        let codex_state = root.join("codex-state.json");
        let opencode_dir = root.join("opencode");
        for path in [&home, &bin, &remote, &opencode_dir] {
            fs::create_dir_all(path).unwrap();
        }
        fs::write(&codex_state, r#"{"source":null,"plugins":[]}"#).unwrap();

        let fixture = Self {
            _root: dir,
            root,
            home,
            bin,
            remote,
            cache,
            codex_state,
            opencode_dir,
        };
        fixture.init_remote();
        fixture.write_fake_hosts();
        fixture
    }

    fn init_remote(&self) {
        self.git(&["init", "--initial-branch=main"]);
        self.write_tree("v1");
        self.commit("initial");
        self.git(&["tag", "0.10.0"]);
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.remote)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn write_tree(&self, revision: &str) {
        fs::create_dir_all(self.remote.join(".agents/plugins")).unwrap();
        fs::create_dir_all(self.remote.join("plugins/taskix-manager/opencode")).unwrap();
        fs::write(
            self.remote.join("package.json"),
            r#"{"name":"agentix-plugins","version":"0.10.0+dev","type":"module"}"#,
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
            format!("export default {{ rev: '{revision}', setup() {{}} }};\n"),
        )
        .unwrap();
    }

    fn commit(&self, msg: &str) {
        self.git(&["add", "."]);
        self.git(&[
            "-c",
            "user.name=Tests",
            "-c",
            "user.email=tests@example.test",
            "commit",
            "-m",
            msg,
        ]);
    }

    fn write_fake_hosts(&self) {
        write_exec(&self.bin.join("opencode"), "#!/bin/sh\nexit 0\n");
        std::os::unix::fs::symlink(which_git(), self.bin.join("git")).unwrap();
        let state_js = serde_json::to_string(&self.codex_state).unwrap();
        let node = which_node();
        write_exec(
            &self.bin.join("codex"),
            &format!(
                r#"#!{node}
const fs = require("node:fs");
const statePath = {state_js};
const state = JSON.parse(fs.readFileSync(statePath, "utf8"));
const args = process.argv.slice(2);
if (args[0] === "plugin" && args[1] === "marketplace") {{
  if (args[2] === "list") {{
    const marketplaces = state.source ? [{{ name: "agentix", marketplaceSource: {{ sourceType: "local", source: state.source }} }}] : [];
    console.log(JSON.stringify({{ marketplaces }}));
  }} else if (args[2] === "add") state.source = args[3];
  else if (args[2] === "remove") state.source = null;
}} else if (args[0] === "plugin" && args[1] === "add") {{
  if (!state.plugins.includes(args[2])) state.plugins.push(args[2]);
}} else if (args[0] === "plugin" && args[1] === "remove") {{
  state.plugins = state.plugins.filter(p => p !== args[2]);
}}
fs.writeFileSync(statePath, JSON.stringify(state));
"#
            ),
        );
    }

    fn run_taskix(&self, args: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_taskix"))
            .arg("--config")
            .arg(self.root.join("missing-config.toml"))
            .args(args)
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join(".config"))
            .env("XDG_CACHE_HOME", self.root.join("cache"))
            .env("OPENCODE_CONFIG_DIR", &self.opencode_dir)
            .env(
                "AGENTIX_PLUGIN_REPO_URL",
                format!("file://{}", self.remote.display()),
            )
            .env("AGENTIX_PLUGIN_CACHE_DIR", &self.cache)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("PATH", &self.bin)
            .output()
            .unwrap()
    }
}

fn write_exec(path: &Path, content: &str) {
    fs::write(path, content).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn which_git() -> String {
    let out = Command::new("which").arg("git").output().unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn which_node() -> String {
    let out = Command::new("which").arg("node").output().unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

#[test]
fn default_taskix_setup_installs_detected_host_plugins_even_without_config_and_updates_in_place() {
    let f = TaskixSetupFixture::new();
    let out = f.run_taskix(&["--json", "setup"]);
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let body: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(body["ok"], true);
    assert_eq!(body["result"]["obsidian"]["status"], "skipped");

    let codex_state: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&f.codex_state).unwrap()).unwrap();
    assert_eq!(
        codex_state["plugins"],
        serde_json::json!(["taskix-manager@agentix"])
    );
    assert!(
        fs::read_to_string(f.opencode_dir.join("opencode.json"))
            .unwrap()
            .contains("plugins/taskix-manager")
    );

    // Mark git cache and advance remote to verify incremental update without re-clone.
    let marker = f.cache.join(".git/taskix-cache-reused");
    fs::write(&marker, "kept").unwrap();
    f.write_tree("v2");
    f.commit("v2");

    let updated = f.run_taskix(&["--json", "setup", "opencode"]);
    assert!(
        updated.status.success(),
        "{}",
        String::from_utf8_lossy(&updated.stderr)
    );
    assert_eq!(fs::read_to_string(&marker).unwrap(), "kept");
    assert_eq!(
        fs::read_to_string(
            f.opencode_dir
                .join(".agentix-plugin/plugins/taskix-manager/revision.txt")
        )
        .unwrap(),
        "v2"
    );

    // Explicit missing CLI fails cleanly.
    let missing = f.run_taskix(&["--json", "setup", "agy"]);
    assert!(!missing.status.success());

    // Uninstall codex plugin cleanly.
    let uninstall = f.run_taskix(&["--json", "setup", "codex", "--uninstall"]);
    assert!(
        uninstall.status.success(),
        "{}",
        String::from_utf8_lossy(&uninstall.stderr)
    );
    let codex_after: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&f.codex_state).unwrap()).unwrap();
    assert_eq!(codex_after["plugins"], serde_json::json!([]));
}
