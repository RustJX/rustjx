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

fn successful_output(args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_cargo-rustjx"))
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "failed for {args:?}");
    assert!(output.stderr.is_empty(), "unexpected stderr for {args:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn version_flags_print_the_package_version() {
    let version = format!("cargo-rustjx {}\n", env!("CARGO_PKG_VERSION"));
    for flag in ["--version", "-V"] {
        assert_eq!(successful_output(&[flag]), version);
        assert_eq!(successful_output(&["rustjx", flag]), version);
    }
}

#[test]
fn help_prints_usage_and_succeeds() {
    let stdout = successful_output(&["rustjx", "--help"]);
    for args in [
        &[][..],
        &["-h"],
        &["--help"],
        &["rustjx"],
        &["rustjx", "-h"],
    ] {
        assert_eq!(successful_output(args), stdout, "help for {args:?}");
    }
    assert!(stdout.starts_with("Usage: cargo rustjx"));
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

#[test]
fn runtime_selection_is_per_entry() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = |source: &str, mode: &str| {
        std::fs::write(dir.path().join("entry.ts"), source).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_cargo-rustjx"))
            .current_dir(dir.path())
            .args(["server-bundle", "entry.ts", "server.js", mode])
            .output()
            .unwrap();
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).into_owned());
        }
        let js = std::fs::read_to_string(dir.path().join("server.js")).unwrap();
        Ok(js.starts_with("// rustjx:runtime=nodejs\n"))
    };
    let native = r#"// export const runtime = "nodejs";
        import type { Stats } from "node:fs";
        export default () => new Response("node:fs");"#;
    assert!(!bundle(native, "--runtime=auto").unwrap());
    assert!(bundle(native, "--runtime=nodejs").unwrap());
    std::fs::write(dir.path().join("util.ts"), "export {basename} from 'path';").unwrap();
    let nested = "import {basename} from './util'; export function GET(){return new Response(basename('/a'))}";
    assert!(bundle(nested, "--runtime=auto").unwrap());
    assert!(
        bundle(nested, "--runtime=native")
            .unwrap_err()
            .contains("Node built-in")
    );
    for builtin in [
        "inspector",
        "inspector/promises",
        "_stream_readable",
        "fs/promises",
    ] {
        let source = format!("import * as api from '{builtin}'; export const GET = () => api;");
        assert!(bundle(&source, "--runtime=auto").unwrap(), "{builtin}");
        assert!(
            bundle(&source, "--runtime=native")
                .unwrap_err()
                .contains("Node built-in")
        );
    }
    let package = dir.path().join("node_modules/process");
    std::fs::create_dir_all(&package).unwrap();
    for (specifier, file) in [("process", "index.js"), ("process/browser", "browser.js")] {
        std::fs::write(package.join(file), "export default 'bundled-polyfill'").unwrap();
        let source = format!("import p from '{specifier}'; export const GET = () => p;");
        for mode in ["--runtime=auto", "--runtime=native"] {
            assert!(!bundle(&source, mode).unwrap());
            let js = std::fs::read_to_string(dir.path().join("server.js")).unwrap();
            assert!(js.contains("bundled-polyfill"));
        }
    }
    for name in [
        "process/missing",
        "process.js",
        "fs/promises.js",
        "path/path.js",
    ] {
        assert!(
            bundle(&format!("import '{name}'"), "--runtime=auto").is_err(),
            "{name}"
        );
    }
    assert!(bundle("import 'node:process'", "--runtime=auto").unwrap());
    let explicit = "export const runtime='nodejs'; export default () => new Response('ok');";
    assert!(bundle(explicit, "--runtime=auto").unwrap());
    assert!(bundle(explicit, "--runtime=native").is_err());
    assert!(bundle("export const runtime='unsupported'", "--runtime=auto").is_err());
    assert!(
        bundle(
            "import fs from 'node:fs'; export const GET=()=>fs.readFileSync('a')",
            "--runtime=auto"
        )
        .unwrap()
    );
    assert!(bundle("import 'nonexistent-test-only-module'", "--runtime=auto").is_err());
}
