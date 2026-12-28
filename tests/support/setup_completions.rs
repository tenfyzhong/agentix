use std::path::Path;
use std::process::Command;

pub fn assert_fish_setup_completion(targets: &[&str]) {
    let program = env!("CARGO_PKG_NAME");
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../completions")
        .join(format!("{program}.fish"));
    let directory = tempfile::tempdir().unwrap();
    let result = Command::new("fish")
        .args([
            "--no-config",
            "-c",
            r#"source "$argv[1]"
complete -C "$argv[2] setup "
echo done
complete -C "$argv[2] setup $argv[3] ""#,
        ])
        .arg(script)
        .args([program, targets[0]])
        .current_dir(directory.path())
        .output();
    if result
        .as_ref()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        return;
    }
    let output = result.unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    let candidates = String::from_utf8(output.stdout).unwrap();
    let lines: Vec<&str> = candidates.lines().collect();
    let done_pos = lines
        .iter()
        .position(|&line| line == "done")
        .expect("missing done marker");
    let before_done = &lines[..done_pos];
    let after_done = &lines[done_pos + 1..];
    for target in targets {
        assert!(
            before_done.contains(target),
            "missing setup target {target:?} in fish completions: {before_done:?}"
        );
    }
    assert!(
        after_done.is_empty(),
        "setup targets should not repeat after selecting one: {after_done:?}"
    );
}
