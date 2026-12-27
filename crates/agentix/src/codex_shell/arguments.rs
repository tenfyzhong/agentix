use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CwdOperand {
    index: usize,
    offset: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Route {
    Connect(Option<CwdOperand>),
    Passthrough,
    Incompatible(&'static str),
}

const NATIVE_COMMANDS: &[&[u8]] = &[
    b"app",
    b"app-server",
    b"archive",
    b"completion",
    b"debug",
    b"delete",
    b"doctor",
    b"e",
    b"exec",
    b"exec-server",
    b"execpolicy",
    b"features",
    b"git-credential",
    b"help",
    b"login",
    b"logout",
    b"mcp",
    b"migrate-nfs-db",
    b"migrate-rollouts",
    b"plugin",
    b"queue",
    b"remote-control",
    b"responses-api-proxy",
    b"review",
    b"sandbox",
    b"tcp-tunnel",
    b"unarchive",
    b"update",
];

pub(super) fn classify(args: &[OsString]) -> Route {
    let mut args = args.iter().enumerate();
    let mut subcommand_seen = false;
    let mut cwd = None;
    while let Some((index, token)) = args.next() {
        let bytes = token.as_bytes();
        if bytes == b"--" {
            break;
        }
        if !bytes.starts_with(b"-") || bytes == b"-" {
            if !subcommand_seen {
                if NATIVE_COMMANDS.contains(&bytes) {
                    return Route::Passthrough;
                }
                subcommand_seen = matches!(bytes, b"agents" | b"resume" | b"fork");
            }
            continue;
        }
        let (key, inline) = option(bytes);
        match key {
            b"--remote" | b"--remote-auth-token-env" => {
                return Route::Incompatible("an explicit remote connection");
            }
            b"--no-daemon" => return Route::Incompatible("--no-daemon"),
            b"--add-dir" => return Route::Incompatible("--add-dir"),
            b"--worktree" => return Route::Incompatible("--worktree"),
            b"--cloud" | b"--env" => return Route::Incompatible("a Codex Cloud session"),
            b"--strict-config"
            | b"--approve-for-me"
            | b"--dangerously-bypass-approvals-and-sandbox"
            | b"--dangerously-bypass-hook-trust"
            | b"--search"
            | b"--no-alt-screen"
            | b"--oss"
            | b"--all"
            | b"--last"
            | b"--include-non-interactive" => {
                if inline.is_some() {
                    return Route::Passthrough;
                }
                continue;
            }
            b"-a"
            | b"--ask-for-approval"
            | b"-c"
            | b"--config"
            | b"-C"
            | b"--cd"
            | b"--disable"
            | b"--enable"
            | b"-i"
            | b"--image"
            | b"--local-provider"
            | b"-m"
            | b"--model"
            | b"-p"
            | b"--profile"
            | b"-s"
            | b"--sandbox" => {}
            // Help, version, and unknown options belong to the native CLI.
            _ => return Route::Passthrough,
        }
        let (operand, value) = if let Some(offset) = inline {
            (CwdOperand { index, offset }, &bytes[offset..])
        } else if let Some((index, value)) = args.next() {
            let value = value.as_bytes();
            if value.starts_with(b"-") {
                return Route::Passthrough;
            }
            (CwdOperand { index, offset: 0 }, value)
        } else {
            return Route::Passthrough;
        };
        if value.is_empty() {
            return Route::Passthrough;
        }
        if matches!(key, b"-C" | b"--cd") {
            // Codex may accept overrides at the root and after resume/fork/agents.
            // The argument itself remains in its original scope.
            cwd = Some(operand);
        } else if matches!(key, b"-c" | b"--config") && sets_writable_roots(value) {
            return Route::Incompatible("a writable roots override");
        }
    }
    Route::Connect(cwd)
}

fn option(bytes: &[u8]) -> (&[u8], Option<usize>) {
    if bytes.starts_with(b"--") {
        if let Some(index) = bytes.iter().position(|byte| *byte == b'=') {
            (&bytes[..index], Some(index + 1))
        } else {
            (bytes, None)
        }
    } else {
        // A short value option accepts -Cpath as well as -C=path.
        let index = bytes.len().min(2);
        let offset = (index < bytes.len()).then(|| index + usize::from(bytes[index] == b'='));
        (&bytes[..index], offset)
    }
}

fn sets_writable_roots(value: &[u8]) -> bool {
    std::str::from_utf8(value)
        .ok()
        .and_then(|value| value.split_once('='))
        .is_some_and(|(key, value)| {
            let key = key.trim();
            key == "sandbox_workspace_write.writable_roots"
                || (key == "sandbox_workspace_write" && value.contains("writable_roots"))
        })
}

pub(super) fn with_endpoint(
    mut args: Vec<OsString>,
    cwd: Option<CwdOperand>,
    endpoint: &str,
    current_dir: &Path,
) -> Vec<OsString> {
    let mut injected = vec![OsString::from("--remote"), OsString::from(endpoint)];
    if let Some(CwdOperand { index, offset }) = cwd {
        let raw = args[index].as_bytes();
        let path = Path::new(OsStr::from_bytes(&raw[offset..]));
        if path.is_relative() {
            let mut absolute = OsString::from(OsStr::from_bytes(&raw[..offset]));
            absolute.push(current_dir.join(path));
            args[index] = absolute;
        }
    } else {
        injected.push(OsString::from("--cd"));
        injected.push(current_dir.as_os_str().to_owned());
    }
    injected.append(&mut args);
    injected
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn prepends_connection_and_absolute_cwd_for_interactive_subcommands() {
        let original = args(&["--profile", "work", "resume", "--last"]);
        let Route::Connect(cwd) = classify(&original) else {
            panic!("resume should connect");
        };
        let endpoint = "unix:///tmp/agentix-codex.sock";
        assert_eq!(
            with_endpoint(original, cwd, endpoint, Path::new("/my project")),
            args(&[
                "--remote",
                endpoint,
                "--cd",
                "/my project",
                "--profile",
                "work",
                "resume",
                "--last",
            ])
        );
    }

    #[test]
    fn keeps_relative_cd_in_its_original_scope_with_an_absolute_path() {
        for (input, expected) in [
            (
                &["fork", "-C", "work"][..],
                &["fork", "-C", "/workspace/work"][..],
            ),
            (&["fork", "-Cwork"][..], &["fork", "-C/workspace/work"][..]),
            (
                &["fork", "--cd=work"][..],
                &["fork", "--cd=/workspace/work"][..],
            ),
        ] {
            let original = args(input);
            let Route::Connect(cwd) = classify(&original) else {
                panic!("fork should connect");
            };
            let endpoint = "unix:///tmp/agentix-codex.sock";
            let rewritten = with_endpoint(original, cwd, endpoint, Path::new("/workspace"));
            assert_eq!(&rewritten[..2], &args(&["--remote", endpoint]));
            assert_eq!(&rewritten[2..], &args(expected));
        }
    }

    #[test]
    fn distinguishes_subcommands_options_and_literal_prompts() {
        for input in [
            &["--profile", "resume", "exec", "--", "--add-dir"][..],
            &["completion", "fish"][..],
            &["-c", "x='--worktree'", "login"][..],
            &["resume", "--help"][..],
        ] {
            assert_eq!(classify(&args(input)), Route::Passthrough, "{input:?}");
        }
        for input in [
            &["--", "exec"][..],
            &["--model", "exec", "hello"][..],
            &["resume", "exec"][..],
            &[][..],
        ] {
            assert_eq!(classify(&args(input)), Route::Connect(None), "{input:?}");
        }
    }

    #[test]
    fn leaves_native_only_options_for_the_original_cli() {
        for input in [
            &["--remote=unix:///tmp/other.sock"][..],
            &["resume", "--no-daemon"][..],
            &["--add-dir", "work"][..],
            &["--worktree"][..],
            &["--cloud"][..],
            &["-csandbox_workspace_write.writable_roots=[]"][..],
        ] {
            assert!(
                matches!(classify(&args(input)), Route::Incompatible(_)),
                "{input:?}"
            );
        }
    }
}
