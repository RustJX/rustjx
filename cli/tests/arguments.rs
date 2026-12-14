use std::process::Command;

#[test]
fn invalid_arguments_explain_the_failure_and_show_usage() {
    let cli = env!("CARGO_BIN_EXE_cargo-rustjx");
    for args in [&["rustjx", "buidl"][..], &["build", "--unexpected"]] {
        let output = Command::new(cli).args(args).output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            stderr.starts_with("cargo-rustjx: unrecognized arguments\nUsage: cargo rustjx"),
            "unexpected error: {stderr}"
        );
    }
}

#[test]
fn help_prints_usage_and_succeeds() {
    let output = Command::new(env!("CARGO_BIN_EXE_cargo-rustjx"))
        .args(["rustjx", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert!(output.stdout.starts_with(b"Usage: cargo rustjx"));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("check"), "unexpected help: {stdout}");
    assert!(
        stdout.contains("npm install --save-dev typescript"),
        "unexpected help: {stdout}"
    );
}

#[test]
fn bundle_typescript_server_entry() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("entry.ts"),
        "export default (req:Request) => new Response(req.url);",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_cargo-rustjx"))
        .current_dir(dir.path())
        .args(["rustjx", "server-bundle", "entry.ts", "server.js"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let js = std::fs::read_to_string(dir.path().join("server.js")).unwrap();
    assert!(js.contains("var RustJXHandler"));
    assert!(!js.contains(":Request"));
}
