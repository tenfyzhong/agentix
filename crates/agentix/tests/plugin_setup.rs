//! End-to-end CLI tests for `agentix setup`.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

struct CliSetupFixture {
    _root: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    bin: PathBuf,
    remote: PathBuf,
    cache: PathBuf,
    agy_state: PathBuf,
    opencode_dir: PathBuf,
}

impl CliSetupFixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let home = root.join("home");
        let bin = root.join("bin");
        let remote = root.join("remote");
        let cache = root.join("cache/agentix/repository");
        let agy_state = root.join("agy-state.json");
        let opencode_dir = root.join("opencode");
        for path in [&home, &bin, &remote, &opencode_dir] {
            fs::create_dir_all(path).unwrap();
        }
        fs::write(&agy_state, "[]").unwrap();

        let fixture = Self {
            _root: dir,
            root,
            home,
            bin,
            remote,
            cache,
            agy_state,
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
        fs::create_dir_all(self.remote.join("plugins/agentix-bridge/opencode")).unwrap();
        fs::create_dir_all(self.remote.join("plugins/taskix-manager/opencode")).unwrap();
        fs::write(
            self.remote.join("package.json"),
            r#"{"name":"agentix-plugins","version":"0.10.0+dev","type":"module"}"#,
        )
        .unwrap();
        fs::write(
            self.remote.join("plugins/agentix-bridge/revision.txt"),
            revision,
        )
        .unwrap();
        fs::write(
            self.remote.join("plugins/agentix-bridge/opencode/tui.mjs"),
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
        write_exec(&self.bin.join("codex"), "#!/bin/sh\nexit 0\n");
        write_exec(&self.bin.join("opencode"), "#!/bin/sh\nexit 0\n");
        std::os::unix::fs::symlink(which_git(), self.bin.join("git")).unwrap();
        let agy_root = self.root.join("agy-installed");
        fs::create_dir_all(&agy_root).unwrap();
        let state_js = serde_json::to_string(&self.agy_state).unwrap();
        let root_js = serde_json::to_string(&agy_root).unwrap();
        let node = which_node();
        write_exec(
            &self.bin.join("agy"),
            &format!(
                r#"#!{node}
const fs = require("node:fs");
const path = require("node:path");
const statePath = {state_js};
const root = {root_js};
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
}} else if (args[0] === "plugin" && args[1] === "uninstall") {{
  const item = list.find(p => p.name === args[2]);
  if (item) fs.rmSync(item.path, {{ recursive: true, force: true }});
  list = list.filter(p => p.name !== args[2]);
}}
fs.writeFileSync(statePath, JSON.stringify(list));
"#
            ),
        );
    }

    fn run_agentix(&self, args: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_agentix"))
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
fn default_agentix_setup_configures_codex_wrapper_and_detected_plugins_and_updates_incrementally() {
    let f = CliSetupFixture::new();
    let first = f.run_agentix(&["setup", "--shell", "fish"]);
    assert!(
        first.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&first.stderr)
    );
    // Codex shell shim was installed.
    assert!(f.home.join(".local/share/agentix/bin/codex").is_file());
    // Detected agy and opencode plugins were installed.
    let agy_list: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&f.agy_state).unwrap()).unwrap();
    assert_eq!(agy_list[0]["name"], "agentix-bridge");
    assert!(
        fs::read_to_string(f.opencode_dir.join("cli.json"))
            .unwrap()
            .contains("plugins/agentix-bridge")
    );
    // Mark git cache to prove incremental update without re-clone.
    let marker = f.cache.join(".git/cli-cache-reused");
    fs::write(&marker, "kept").unwrap();

    f.write_tree("v2");
    f.commit("v2");
    let second = f.run_agentix(&["setup", "agy"]);
    assert!(
        second.status.success(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    assert_eq!(fs::read_to_string(&marker).unwrap(), "kept");
    assert_eq!(
        fs::read_to_string(f.root.join("agy-installed/agentix-bridge/revision.txt")).unwrap(),
        "v2"
    );

    // Explicit missing host CLI fails cleanly.
    let missing = f.run_agentix(&["setup", "omp"]);
    assert!(!missing.status.success());

    // Uninstall agy plugin cleanly.
    let uninstall = f.run_agentix(&["setup", "agy", "--uninstall"]);
    assert!(
        uninstall.status.success(),
        "{}",
        String::from_utf8_lossy(&uninstall.stderr)
    );
    let agy_after: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&f.agy_state).unwrap()).unwrap();
    assert_eq!(agy_after.as_array().unwrap().len(), 0);
}
