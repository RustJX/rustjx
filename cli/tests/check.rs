use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn app(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rustjx-check-{}-{name}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn check(dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cargo-rustjx"))
        .args(["rustjx", "check"])
        .current_dir(dir)
        .output()
        .unwrap()
}

#[cfg(unix)]
fn fake_tsc(dir: &Path, exit: &str) {
    use std::os::unix::fs::PermissionsExt;

    let bin = dir.join("node_modules/.bin");
    fs::create_dir_all(&bin).unwrap();
    let tsc = bin.join("tsc");
    // Emulate the emission behaviour of a real compiler: without --noEmit
    // it writes the JavaScript output for app/page.tsx next to the source.
    // That way the no-emit assertion below fails if the CLI ever stops
    // forwarding --noEmit, instead of passing because nothing could emit.
    let script = r#"#!/bin/sh
echo "tsc args: $@"
emit=1
for arg in "$@"; do
  if [ "$arg" = "--noEmit" ]; then
    emit=0
  fi
done
if [ "$emit" -eq 1 ]; then
  mkdir -p app
  printf 'export const answer = 42;\n' > app/page.js
fi
echo "app/page.tsx(3,14): error TS2322: Type 'string' is not assignable to type 'number'."
exit __EXIT__
"#
    .replace("__EXIT__", exit);
    fs::write(&tsc, script).unwrap();
    fs::set_permissions(&tsc, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn check_succeeds_without_emitting_javascript() {
    let dir = app("valid");
    // An otherwise emittable application: a TypeScript source file and a
    // tsconfig that does not set noEmit, so only the CLI's --noEmit flag
    // keeps the compiler from writing app/page.js.
    fs::create_dir_all(dir.join("app")).unwrap();
    fs::write(
        dir.join("app/page.tsx"),
        "export const answer: number = 42;\n",
    )
    .unwrap();
    fs::write(
        dir.join("tsconfig.json"),
        r#"{
  "compilerOptions": {
    "target": "ES2022",
    "module": "ESNext",
    "moduleResolution": "Bundler",
    "jsx": "react-jsx",
    "strict": true
  },
  "include": ["app/**/*.tsx"]
}
"#,
    )
    .unwrap();
    fake_tsc(&dir, "0");

    let output = check(&dir);

    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("tsc args: --noEmit --pretty false -p tsconfig.json"),
        "unexpected output: {stdout}"
    );
    assert!(!dir.join("app/page.js").exists());
    assert_eq!(
        fs::read_to_string(dir.join("app/page.tsx")).unwrap(),
        "export const answer: number = 42;\n"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn check_reports_diagnostics_and_exits_nonzero() {
    let dir = app("invalid");
    fs::write(dir.join("tsconfig.json"), "{}").unwrap();
    fake_tsc(&dir, "2");

    let output = check(&dir);

    assert!(!output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("app/page.tsx(3,14): error TS2322"),
        "unexpected output: {stdout}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn check_explains_how_to_install_typescript() {
    let dir = app("missing-typescript");
    fs::write(dir.join("tsconfig.json"), "{}").unwrap();

    let output = check(&dir);

    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("npm install --save-dev typescript"),
        "unexpected error: {stderr}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn check_requires_a_tsconfig() {
    let dir = app("missing-tsconfig");

    let output = check(&dir);

    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("No tsconfig.json"),
        "unexpected error: {stderr}"
    );
    fs::remove_dir_all(dir).unwrap();
}
