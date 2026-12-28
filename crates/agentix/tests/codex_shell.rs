//! Shell installation and removal in a temporary home directory.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct ShellHome {
    _directory: tempfile::TempDir,
    home: PathBuf,
    native: PathBuf,
}

impl ShellHome {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path().join("home with 'quotes'");
        let native = home.join("native");
        fs::create_dir_all(&native).unwrap();
        fs::write(
            native.join("codex"),
            "#!/bin/sh\nfor argument do printf '<%s>\\n' \"$argument\"; done\n",
        )
        .unwrap();
        fs::set_permissions(native.join("codex"), fs::Permissions::from_mode(0o755)).unwrap();
        Self {
            _directory: directory,
            home,
            native,
        }
    }

    fn shim(&self) -> PathBuf {
        self.home.join(".local/share/agentix/bin/codex")
    }

    fn command(&self, binary: impl AsRef<Path>) -> Command {
        let mut command = Command::new(binary.as_ref());
        command
            .current_dir(&self.home)
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join("config"))
            .env_remove("ZDOTDIR")
            .env_remove("BASH_ENV")
            .env_remove("ENV")
            .env(
                "PATH",
                std::env::join_paths([self.native.as_path(), Path::new("/usr/bin")]).unwrap(),
            );
        command
    }

    fn setup(&self, shell: &str) -> Command {
        let mut command = self.command(env!("CARGO_BIN_EXE_agentix"));
        command.args(["setup", "codex", "--shell", shell]);
        command
    }

    fn install(&self, shell: &str) -> Output {
        self.setup(shell).output().unwrap()
    }

    fn uninstall(&self, shell: &str) -> Output {
        self.setup(shell).arg("--uninstall").output().unwrap()
    }
}

fn checked(output: Output) -> Output {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

#[test]
fn setup_accepts_optional_target_and_rejects_unknown_targets() {
    let fixture = ShellHome::new();
    let setup = |args: &[&str]| {
        fixture
            .command(env!("CARGO_BIN_EXE_agentix"))
            .arg("setup")
            .args(args)
            .output()
            .unwrap()
    };
    let help = String::from_utf8(checked(setup(&["--help"])).stdout).unwrap();
    assert!(help.contains("[TARGET]") && help.contains("codex") && help.contains("agy"));
    assert!(help.contains("--shell") && help.contains("--uninstall") && help.contains("--ref"));
    for args in [&["obsidian"][..], &["codex", "extra"]] {
        assert_eq!(setup(args).status.code(), Some(2));
    }
    assert!(!fixture.shim().exists());
}

#[test]
fn fish_shim_preserves_a_codex_function_and_forwards_native_arguments() {
    let Ok(fish) = std::process::Command::new("fish").arg("--version").output() else {
        return;
    };
    assert!(fish.status.success());
    let fixture = ShellHome::new();
    let hook = fixture.home.join("config/fish/conf.d/agentix-codex.fish");
    checked(fixture.install("fish"));
    let initial_hook = fs::read(&hook).unwrap();
    checked(fixture.install("fish"));
    assert_eq!(fs::read(&hook).unwrap(), initial_hook);

    let inherited_path = std::env::var_os("PATH").unwrap();
    let fish_binary = std::env::split_paths(&inherited_path)
        .map(|directory| directory.join("fish"))
        .find(|path| path.is_file())
        .unwrap();
    let output = checked(
        fixture
            .command(fish_binary)
            .args([
                "--no-config",
                "-c",
                r#"
source "$XDG_CONFIG_HOME/fish/conf.d/agentix-codex.fish"
fish_add_path --path --prepend --move "$HOME/native"
emit fish_prompt
command -s codex
function codex
    command codex --profile 'work profile' $argv
end
codex exec -- 'literal argument' ''
"#,
            ])
            .output()
            .unwrap(),
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!(
            "{}\n<--profile>\n<work profile>\n<exec>\n<-->\n<literal argument>\n<>\n",
            fixture.shim().display()
        )
    );

    checked(fixture.uninstall("fish"));
    checked(fixture.uninstall("fish"));
    assert!(!fixture.shim().exists());
    assert!(!hook.exists());
}

#[test]
fn uninstall_uses_the_original_fish_config_location() {
    let fixture = ShellHome::new();
    checked(fixture.install("fish"));
    let hook = fixture.home.join("config/fish/conf.d/agentix-codex.fish");
    assert!(hook.is_file());
    checked(
        fixture
            .setup("fish")
            .arg("--uninstall")
            .env("XDG_CONFIG_HOME", fixture.home.join("new config"))
            .output()
            .unwrap(),
    );
    assert!(!hook.exists());
    assert!(!fixture.shim().exists());
}

#[test]
fn stale_shim_falls_back_after_agentix_is_removed() {
    let fixture = ShellHome::new();
    let agentix = fixture.home.join("agentix for install");
    let binary = env!("CARGO_BIN_EXE_agentix");
    if fs::hard_link(binary, &agentix).is_err() {
        fs::copy(binary, &agentix).unwrap();
    }
    checked(
        fixture
            .command(&agentix)
            .args(["setup", "codex", "--shell", "fish"])
            .output()
            .unwrap(),
    );
    fs::remove_file(agentix).unwrap();

    let shim = fixture.shim();
    let alternate = fixture.home.join("alternate");
    fs::create_dir(&alternate).unwrap();
    symlink(&shim, alternate.join("codex")).unwrap();
    let output = checked(
        fixture
            .command(&shim)
            .env(
                "PATH",
                std::env::join_paths([
                    alternate.as_path(),
                    shim.parent().unwrap(),
                    fixture.native.as_path(),
                ])
                .unwrap(),
            )
            .args(["--version", "literal text"])
            .output()
            .unwrap(),
    );
    assert_eq!(output.stdout, b"<--version>\n<literal text>\n");
}

#[test]
fn bash_and_zsh_uninstall_restore_startup_files_and_keep_the_other_shell() {
    let fixture = ShellHome::new();
    let bash_profile = fixture.home.join(".profile");
    let bash_rc = fixture.home.join(".bashrc");
    let zsh_rc = fixture.home.join(".zshrc");
    for file in [&bash_profile, &bash_rc, &zsh_rc] {
        fs::write(file, "# Existing configuration without trailing newline").unwrap();
    }
    checked(fixture.install("bash"));
    checked(fixture.install("zsh"));
    assert!(!fixture.home.join(".bash_profile").exists());
    for file in [&bash_profile, &bash_rc, &zsh_rc] {
        assert!(fs::read_to_string(file).unwrap().contains("Agentix Codex"));
    }
    for file in [&bash_profile, &bash_rc, &zsh_rc] {
        let output = checked(
            fixture
                .command("/bin/sh")
                .args(["-c", r#". "$1"; command -v codex"#, "sh"])
                .arg(file)
                .output()
                .unwrap(),
        );
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim_end(),
            fixture.shim().to_str().unwrap()
        );
    }

    checked(fixture.uninstall("bash"));
    assert!(fixture.shim().is_file());
    checked(fixture.uninstall("zsh"));
    assert!(!fixture.shim().exists());
    for file in [&bash_profile, &bash_rc, &zsh_rc] {
        assert_eq!(
            fs::read_to_string(file).unwrap(),
            "# Existing configuration without trailing newline"
        );
    }
}

#[test]
fn install_refuses_symlink_or_foreign_shim() {
    let fixture = ShellHome::new();
    let shim = fixture.shim();
    fs::create_dir_all(shim.parent().unwrap()).unwrap();
    let native = fixture.native.join("codex");
    let original = fs::read(&native).unwrap();
    symlink(&native, &shim).unwrap();
    assert!(!fixture.install("fish").status.success());
    assert_eq!(fs::read_link(&shim).unwrap(), native);
    assert_eq!(fs::read(&native).unwrap(), original);
    fs::remove_file(&shim).unwrap();

    fs::write(&shim, "User-owned file").unwrap();
    assert!(!fixture.install("fish").status.success());
    assert_eq!(fs::read_to_string(&shim).unwrap(), "User-owned file");
    assert!(
        !fixture
            .home
            .join("config/fish/conf.d/agentix-codex.fish")
            .exists()
    );
}
