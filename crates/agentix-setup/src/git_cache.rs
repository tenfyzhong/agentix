use crate::{CheckoutResult, CheckoutStatus, RefKind, RefSpec, SetupEnvironment};
use anyhow::{Context, Result, bail, ensure};
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[must_use]
pub fn is_stable_semver(version: &str) -> bool {
    let mut parts = version.split('.');
    let (Some(major), Some(minor), Some(patch), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    [major, minor, patch].into_iter().all(|part| {
        !part.is_empty()
            && part.bytes().all(|b| b.is_ascii_digit())
            && (part.len() == 1 || !part.starts_with('0'))
    })
}

#[must_use]
pub fn default_ref_for_version(version: &str) -> RefSpec {
    let trimmed = version.trim();
    if is_stable_semver(trimmed) {
        RefSpec {
            kind: RefKind::Tag,
            name: trimmed.to_owned(),
        }
    } else {
        RefSpec {
            kind: RefKind::Branch,
            name: "main".to_owned(),
        }
    }
}

pub fn resolve_ref(
    remote: &str,
    build_version: &str,
    requested_ref: Option<&str>,
    env: &SetupEnvironment,
) -> Result<RefSpec> {
    if let Some(raw) = requested_ref {
        let trimmed = raw.trim();
        ensure!(!trimmed.is_empty(), "Requested Git ref must not be empty");
        ensure!(
            !trimmed.chars().any(char::is_whitespace),
            "Requested Git ref must not contain whitespace: {trimmed}"
        );
        if let Some(name) = trimmed.strip_prefix("refs/tags/") {
            let spec = RefSpec {
                kind: RefKind::Tag,
                name: name.to_owned(),
            };
            verify_remote_ref(remote, &spec, env)?;
            return Ok(spec);
        }
        if let Some(name) = trimmed.strip_prefix("refs/heads/") {
            let spec = RefSpec {
                kind: RefKind::Branch,
                name: name.to_owned(),
            };
            verify_remote_ref(remote, &spec, env)?;
            return Ok(spec);
        }

        let has_tag = remote_ref_exists(remote, RefKind::Tag, trimmed, env)?;
        let has_branch = remote_ref_exists(remote, RefKind::Branch, trimmed, env)?;
        return match (has_tag, has_branch) {
            (true, false) => Ok(RefSpec {
                kind: RefKind::Tag,
                name: trimmed.to_owned(),
            }),
            (false, true) => Ok(RefSpec {
                kind: RefKind::Branch,
                name: trimmed.to_owned(),
            }),
            (true, true) => {
                if is_stable_semver(trimmed) {
                    Ok(RefSpec {
                        kind: RefKind::Tag,
                        name: trimmed.to_owned(),
                    })
                } else {
                    Ok(RefSpec {
                        kind: RefKind::Branch,
                        name: trimmed.to_owned(),
                    })
                }
            }
            (false, false) => {
                bail!("Ref '{trimmed}' was not found on {remote} (neither a branch nor a tag)")
            }
        };
    }

    let spec = default_ref_for_version(build_version);
    verify_remote_ref(remote, &spec, env)?;
    Ok(spec)
}

pub fn remote_ref_exists(
    remote: &str,
    kind: RefKind,
    name: &str,
    env: &SetupEnvironment,
) -> Result<bool> {
    let (flag, full_ref) = match kind {
        RefKind::Branch => ("--heads", format!("refs/heads/{name}")),
        RefKind::Tag => ("--tags", format!("refs/tags/{name}")),
    };
    let output = git_command(env)
        .args(["ls-remote", flag, remote, &full_ref])
        .output()
        .with_context(|| format!("Running git ls-remote against {remote}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("Failed to query remote {remote}: {}", stderr.trim());
    }
    Ok(!String::from_utf8_lossy(&output.stdout).trim().is_empty())
}

fn verify_remote_ref(remote: &str, ref_spec: &RefSpec, env: &SetupEnvironment) -> Result<()> {
    ensure!(
        remote_ref_exists(remote, ref_spec.kind, &ref_spec.name, env)?,
        "Requested {:?} '{}' is unavailable on {remote}",
        ref_spec.kind,
        ref_spec.name
    );
    Ok(())
}

pub fn sync_repository(
    cache_dir: &Path,
    remote: &str,
    ref_spec: &RefSpec,
    env: &SetupEnvironment,
) -> Result<CheckoutResult> {
    let (result, _lock) = sync_repository_locked(cache_dir, remote, ref_spec, env)?;
    Ok(result)
}

pub(crate) fn sync_repository_locked(
    cache_dir: &Path,
    remote: &str,
    ref_spec: &RefSpec,
    env: &SetupEnvironment,
) -> Result<(CheckoutResult, File)> {
    let parent = cache_dir
        .parent()
        .context("Plugin cache directory must have a parent")?;
    fs::create_dir_all(parent)
        .with_context(|| format!("Creating plugin cache directory {}", parent.display()))?;

    let lock_path = lock_file_path(cache_dir);
    let lock = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("Opening lock file {}", lock_path.display()))?;
    lock.lock()
        .with_context(|| format!("Acquiring lock on {}", lock_path.display()))?;

    let result = if cache_dir.join(".git").exists() {
        update_existing_checkout(cache_dir, remote, ref_spec, env)?
    } else {
        create_initial_checkout(parent, cache_dir, remote, ref_spec, env)?
    };
    Ok((result, lock))
}

fn lock_file_path(cache_dir: &Path) -> PathBuf {
    let mut name = cache_dir
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("repository"))
        .to_os_string();
    name.push(".lock");
    cache_dir.with_file_name(name)
}

fn update_existing_checkout(
    cache_dir: &Path,
    remote: &str,
    ref_spec: &RefSpec,
    env: &SetupEnvironment,
) -> Result<CheckoutResult> {
    let previous_commit = git_rev_parse_head(cache_dir, env).ok();
    ensure_origin_remote(cache_dir, remote, env)?;
    fetch_and_switch(cache_dir, remote, ref_spec, env)?;
    let commit = git_rev_parse_head(cache_dir, env)?;
    let status = if previous_commit.as_deref() == Some(commit.as_str()) {
        CheckoutStatus::UpToDate
    } else {
        CheckoutStatus::Updated
    };
    let canonical = fs::canonicalize(cache_dir).unwrap_or_else(|_| cache_dir.to_path_buf());
    Ok(CheckoutResult {
        path: canonical,
        ref_spec: ref_spec.clone(),
        previous_commit,
        commit,
        status,
    })
}

fn create_initial_checkout(
    parent: &Path,
    cache_dir: &Path,
    remote: &str,
    ref_spec: &RefSpec,
    env: &SetupEnvironment,
) -> Result<CheckoutResult> {
    let stage = tempfile::Builder::new()
        .prefix(".repository-stage-")
        .tempdir_in(parent)
        .context("Creating staging directory for plugin repository")?;

    run_git_in(stage.path(), &["init", "--quiet"], env)?;
    run_git_in(stage.path(), &["remote", "add", "origin", remote], env)?;
    fetch_and_switch(stage.path(), remote, ref_spec, env)?;
    let commit = git_rev_parse_head(stage.path(), env)?;

    if cache_dir.exists() {
        fs::remove_dir_all(cache_dir).with_context(|| {
            format!(
                "Removing incomplete plugin cache at {}",
                cache_dir.display()
            )
        })?;
    }
    let staged_path = stage.keep();
    if let Err(error) = fs::rename(&staged_path, cache_dir) {
        let _ = fs::remove_dir_all(&staged_path);
        return Err(error).with_context(|| {
            format!(
                "Publishing plugin repository cache to {}",
                cache_dir.display()
            )
        });
    }
    let canonical = fs::canonicalize(cache_dir).unwrap_or_else(|_| cache_dir.to_path_buf());
    Ok(CheckoutResult {
        path: canonical,
        ref_spec: ref_spec.clone(),
        previous_commit: None,
        commit,
        status: CheckoutStatus::Installed,
    })
}

fn ensure_origin_remote(directory: &Path, remote: &str, env: &SetupEnvironment) -> Result<()> {
    let output = git_in_command(directory, env)
        .args(["remote", "get-url", "origin"])
        .output()
        .with_context(|| format!("Checking origin remote in {}", directory.display()))?;
    if output.status.success() {
        let current = String::from_utf8_lossy(&output.stdout);
        if current.trim() != remote {
            run_git_in(directory, &["remote", "set-url", "origin", remote], env)?;
        }
    } else {
        run_git_in(directory, &["remote", "add", "origin", remote], env)?;
    }
    Ok(())
}

/// Incrementally fetch a single branch or tag into an existing checkout and switch to it.
pub fn fetch_and_switch(
    directory: &Path,
    remote: &str,
    ref_spec: &RefSpec,
    env: &SetupEnvironment,
) -> Result<()> {
    match ref_spec.kind {
        RefKind::Tag => {
            let remote_ref = format!("refs/tags/{}", ref_spec.name);
            let fetch_spec = format!("+{remote_ref}:{remote_ref}");
            run_git_in(
                directory,
                &["fetch", "--depth=1", "--no-tags", remote, &fetch_spec],
                env,
            )?;
            run_git_in(
                directory,
                &["switch", "--discard-changes", "--detach", &remote_ref],
                env,
            )?;
        }
        RefKind::Branch => {
            let remote_ref = format!("refs/heads/{}", ref_spec.name);
            run_git_in(
                directory,
                &["fetch", "--depth=1", "--no-tags", remote, &remote_ref],
                env,
            )?;
            run_git_in(
                directory,
                &[
                    "switch",
                    "--discard-changes",
                    "--no-track",
                    "-C",
                    &ref_spec.name,
                    "FETCH_HEAD",
                ],
                env,
            )?;
        }
    }
    run_git_in(directory, &["clean", "-fdq"], env)?;
    Ok(())
}

pub fn git_rev_parse_head(directory: &Path, env: &SetupEnvironment) -> Result<String> {
    let output = git_in_command(directory, env)
        .args(["rev-parse", "HEAD"])
        .output()
        .with_context(|| format!("Reading HEAD commit in {}", directory.display()))?;
    ensure!(
        output.status.success(),
        "git rev-parse HEAD failed in {}: {}",
        directory.display(),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn run_git_in(directory: &Path, args: &[&str], env: &SetupEnvironment) -> Result<()> {
    let output = git_in_command(directory, env)
        .args(args)
        .output()
        .with_context(|| format!("Running git {:?} in {}", args, directory.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        bail!("git {} failed: {detail}", args.join(" "));
    }
    Ok(())
}

fn git_in_command(directory: &Path, env: &SetupEnvironment) -> Command {
    let mut cmd = git_command(env);
    cmd.arg("-C")
        .arg(directory)
        .arg("--git-dir=.git")
        .arg("--work-tree=.");
    cmd
}

fn git_command(env: &SetupEnvironment) -> Command {
    let mut cmd = Command::new("git");
    cmd.stdin(Stdio::null());
    if let Some(path) = &env.path {
        cmd.env("PATH", path);
    }
    for (key, value) in &env.extra_env {
        cmd.env(key, value);
    }
    cmd
}
