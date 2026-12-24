//! Watch an application, rebuild it and restart its server until interrupted.
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::{Child, Command},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crate::{Result, build, config::Config, error, packages, prerender};

const POLL_INTERVAL: Duration = Duration::from_millis(100);
const SETTLE_TIME: Duration = Duration::from_millis(150);
const IGNORED: &[&str] = &["target", "node_modules", "dist", ".git"];
const SOURCE_EXTENSIONS: &[&str] = &[
    "tsx", "ts", "jsx", "js", "mjs", "cjs", "css", "rs", "toml", "json",
];

type Stamp = (u128, u64);
type Snapshot = BTreeMap<PathBuf, Stamp>;

fn stamp(meta: &fs::Metadata) -> Stamp {
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_nanos());
    (modified, meta.len())
}

fn ignored(name: &OsStr) -> bool {
    name.to_str()
        .is_some_and(|name| name.starts_with('.') || IGNORED.contains(&name))
}

fn watched(path: &Path) -> bool {
    path.file_name() == Some(OsStr::new(".rustjx.config"))
        || path
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|ext| SOURCE_EXTENSIONS.contains(&ext))
}

fn scan(path: &Path, files: &mut Snapshot) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() {
        return;
    }
    if meta.is_file() {
        if watched(path) {
            files.insert(path.to_path_buf(), stamp(&meta));
        }
        return;
    }
    if !meta.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !ignored(&entry.file_name()) {
            scan(&path, files);
        }
    }
}

fn snapshot() -> Snapshot {
    let mut files = Snapshot::new();
    let Ok(entries) = fs::read_dir(".") else {
        return files;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let path = entry.path();
        if name == OsStr::new(".rustjx.config") {
            scan(&path, &mut files);
        } else if !ignored(&name) {
            scan(&path, &mut files);
        }
    }
    files
}

fn check_child(child: &mut Option<Child>) {
    let Some(process) = child.as_mut() else {
        return;
    };
    match process.try_wait() {
        Ok(None) => {}
        Ok(Some(status)) => {
            eprintln!("dev: server exited ({status})");
            *child = None;
        }
        Err(cause) => {
            eprintln!("dev: could not check server: {cause}");
            *child = None;
        }
    }
}

fn wait_for_change(previous: &Snapshot, child: &mut Option<Child>) -> Snapshot {
    loop {
        check_child(child);
        let next = snapshot();
        if &next != previous {
            let mut last = next;
            let mut deadline = Instant::now() + SETTLE_TIME;
            loop {
                if Instant::now() >= deadline {
                    return last;
                }
                thread::sleep(Duration::from_millis(30));
                let now = snapshot();
                if now != last {
                    last = now;
                    deadline = Instant::now() + SETTLE_TIME;
                }
            }
        }
        thread::sleep(POLL_INTERVAL);
    }
}

fn stop_child(child: &mut Option<Child>) {
    if let Some(mut process) = child.take() {
        let _ = process.kill();
        let _ = process.wait();
    }
}

fn preflight() -> Result<()> {
    Config::read()?.address()?;
    for file in ["Cargo.toml", "package.json", "app/style.css"] {
        if !Path::new(file).is_file() {
            return Err(error(format!(
                "Missing {file}. Run cargo rustjx dev from the application root."
            )));
        }
    }
    crate::project()?;
    Ok(())
}

fn rebuild() -> Result<PathBuf> {
    build::assets(packages::Dependencies::Install, false)?;
    let (_, _, binary) = crate::project()?;
    prerender::compile_dev(binary.as_deref())
}

fn rebuild_until_stable(current: &mut Snapshot) -> Result<PathBuf> {
    loop {
        let before = snapshot();
        let result = rebuild();
        let after = snapshot();
        *current = after;
        if *current != before {
            continue;
        }
        return result;
    }
}

/// Rebuild the application on source changes and restart its server.
pub fn run() -> Result<()> {
    preflight()?;
    let session = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let mut generation = 0u64;
    let mut child = None;
    let mut current = snapshot();
    loop {
        match rebuild_until_stable(&mut current) {
            Ok(executable) => {
                stop_child(&mut child);
                generation += 1;
                let generation = format!("{session}-{generation}");
                let mut command = Command::new(&executable);
                command.env("RUSTJX_DEV_GENERATION", &generation);
                match command.spawn() {
                    Ok(process) => {
                        eprintln!("dev: watching project files (generation {generation})");
                        child = Some(process);
                    }
                    Err(cause) => {
                        eprintln!(
                            "dev: could not start {}: {cause}\ndev: waiting for changes...",
                            executable.display()
                        );
                    }
                }
            }
            Err(cause) => {
                eprintln!("dev: build failed: {cause}\ndev: waiting for changes...");
            }
        }
        current = wait_for_change(&current, &mut child);
    }
}
