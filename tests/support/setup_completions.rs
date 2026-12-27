use std::path::Path;
use std::process::Command;

pub fn assert_fish_setup_completion(target: &str) {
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
        .args([program, target])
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
    assert_eq!(candidates.lines().collect::<Vec<_>>(), [target, "done"]);
}
