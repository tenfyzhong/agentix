//! Temporary macOS GUI-domain jobs for opt-in service integration tests.
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;
use tokio::process::Command;

const LAUNCHCTL: &str = "/bin/launchctl";

pub(super) struct LaunchdJob {
    domain: String,
    target: String,
    plist: PathBuf,
    stderr: PathBuf,
}

impl LaunchdJob {
    pub(super) fn new(home: &Path, command: &Command) -> Self {
        let label = format!("com.agentix.test.codex.{}", uuid::Uuid::new_v4().simple());
        let domain = format!("gui/{}", nix::unistd::geteuid());
        let target = format!("{domain}/{label}");
        let plist = home.join("agentix-test.plist");
        let stdout = home.join("launchd.stdout");
        let stderr = home.join("launchd.stderr");
        let command = command.as_std();

        // exec Agentix with the fixture environment, without inherited GUI
        // credentials or connection settings.
        let mut arguments = String::new();
        push_string(&mut arguments, "/usr/bin/env".as_ref());
        push_string(&mut arguments, "-i".as_ref());
        for (key, value) in command.get_envs() {
            let Some(value) = value else { continue };
            let mut assignment = key.to_os_string();
            assignment.push("=");
            assignment.push(value);
            push_string(&mut arguments, &assignment);
        }
        push_string(&mut arguments, command.get_program());
        for argument in command.get_args() {
            push_string(&mut arguments, argument);
        }

        let mut working_directory = String::new();
        push_string(
            &mut working_directory,
            command.get_current_dir().unwrap_or(home).as_os_str(),
        );
        let mut output = String::new();
        let mut errors = String::new();
        push_string(&mut output, stdout.as_os_str());
        push_string(&mut errors, stderr.as_os_str());
        std::fs::write(
            &plist,
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{label}</string>
  <key>ProgramArguments</key><array>{arguments}</array>
  <key>WorkingDirectory</key>{working_directory}
  <key>KeepAlive</key><true/>
  <key>RunAtLoad</key><true/>
  <key>StandardOutPath</key>{output}
  <key>StandardErrorPath</key>{errors}
</dict>
</plist>"#
            ),
        )
        .unwrap();
        Self {
            domain,
            target,
            plist,
            stderr,
        }
    }

    pub(super) async fn bootstrap(&self) {
        let output = Command::new(LAUNCHCTL)
            .arg("bootstrap")
            .arg(&self.domain)
            .arg(&self.plist)
            .output()
            .await
            .unwrap();
        self.assert_success("bootstrap", &output);
    }

    pub(super) async fn bootout(&self) {
        let output = self.invoke("bootout").await;
        self.assert_success("bootout", &output);
        // launchctl can acknowledge bootout while the process is still
        // shutting down. Wait for the label to disappear before bootstrapping.
        tokio::time::timeout(Duration::from_secs(15), async {
            while self.invoke("print").await.status.success() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "{} was still loaded after bootout\n{}",
                self.target,
                self.stderr()
            )
        });
    }

    pub(super) async fn pid(&self) -> Option<u32> {
        let output = self.invoke("print").await;
        if !output.status.success() {
            return None;
        }
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .find_map(|line| line.trim().strip_prefix("pid = ")?.parse().ok())
    }

    async fn invoke(&self, command: &str) -> Output {
        Command::new(LAUNCHCTL)
            .args([command, &self.target])
            .output()
            .await
            .unwrap()
    }

    fn assert_success(&self, operation: &str, output: &Output) {
        assert!(
            output.status.success(),
            "{operation} {} failed: {}\n{}",
            self.target,
            String::from_utf8_lossy(&output.stderr),
            self.stderr()
        );
    }

    fn stderr(&self) -> String {
        std::fs::read_to_string(&self.stderr).unwrap_or_default()
    }
}

impl Drop for LaunchdJob {
    fn drop(&mut self) {
        let _ = std::process::Command::new(LAUNCHCTL)
            .args(["bootout", &self.target])
            .output();
    }
}

fn push_string(xml: &mut String, value: &OsStr) {
    let value = value.to_str().expect("launchd plist paths must be UTF-8");
    let escaped = value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    write!(xml, "<string>{escaped}</string>").unwrap();
}
