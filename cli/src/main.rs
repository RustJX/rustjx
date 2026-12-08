use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use serde::Deserialize;

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    resolve: Resolution,
}

#[derive(Deserialize)]
struct Package {
    id: String,
    name: String,
    manifest_path: PathBuf,
}

#[derive(Deserialize)]
struct Resolution {
    root: Option<String>,
    nodes: Vec<Node>,
}

#[derive(Deserialize)]
struct Node {
    id: String,
    dependencies: Vec<String>,
}

const HELP: &str = "Usage: cargo rustjx new [project-name]\n       cargo rustjx dev";

fn main() -> ExitCode {
    let mut args: Vec<_> = env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "rustjx") {
        args.remove(0);
    }
    let result = match args.as_slice() {
        [] => {
            println!("{HELP}");
            Ok(())
        }
        [flag] if flag == "--help" || flag == "-h" => {
            println!("{HELP}");
            Ok(())
        }
        [flag] if flag == "--version" || flag == "-V" => {
            println!("cargo-rustjx {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        [cmd] if cmd == "new" => prompt_name().and_then(|name| create(&name)),
        [cmd, name] if cmd == "new" => create(name),
        [cmd] if cmd == "dev" => dev(),
        _ => Err(io::Error::other(HELP)),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("cargo-rustjx: {error}");
            ExitCode::FAILURE
        }
    }
}

fn prompt_name() -> io::Result<String> {
    print!("What is your project named? (my-app) ");
    io::stdout().flush()?;
    let mut name = String::new();
    if io::stdin().read_line(&mut name)? == 0 {
        return Err(io::Error::other(
            "Pass a project name or enter one at the prompt.",
        ));
    }
    let name = name.trim();
    Ok(if name.is_empty() { "my-app" } else { name }.to_owned())
}

fn run(command: &mut Command) -> io::Result<()> {
    let program = command.get_program().to_string_lossy().into_owned();
    let status = command
        .status()
        .map_err(|error| io::Error::other(format!("could not start {program}: {error}")))?;
    if !status.success() {
        return Err(io::Error::other(format!("{program} exited with {status}")));
    }
    Ok(())
}

fn create(name: &str) -> io::Result<()> {
    let target = Path::new(name);
    // Cargo validates package names and refuses an existing destination.
    run(Command::new("cargo").args(["new", "--bin", "--vcs", "none", "--", name]))?;
    let mut manifest = fs::OpenOptions::new()
        .append(true)
        .open(target.join("Cargo.toml"))?;
    writeln!(manifest, "\n[dependencies.rustjx]\nversion = \"0.2.0\"")?;
    fs::create_dir(target.join("app"))?;
    for (path, contents) in [
        ("src/main.rs", include_str!("../template/main.rs")),
        ("app/page.tsx", include_str!("../template/page.tsx")),
        ("app/style.css", include_str!("../template/style.css")),
        ("package.json", include_str!("../template/package.json")),
        ("tsconfig.json", include_str!("../template/tsconfig.json")),
        (".gitignore", "/node_modules/\n/target/\n/dist/\n"),
    ] {
        fs::write(target.join(path), contents)?;
    }
    println!(
        "\nCreated {}. To start your app:\n\n  cd {:?}\n  cargo rustjx dev\n\nEdit app/page.tsx to change your first page.",
        target.display(),
        target
    );
    Ok(())
}

// The engine crate ships the Bun builder. Use the exact dependency Cargo
// resolved for this app, including a workspace or locally patched engine.
fn builder() -> io::Result<PathBuf> {
    let output = Command::new("cargo")
        .args([
            "metadata",
            "--format-version",
            "1",
            "--manifest-path",
            "Cargo.toml",
        ])
        .output()?;
    if !output.status.success() {
        io::stderr().write_all(&output.stderr)?;
        return Err(io::Error::other(
            "could not resolve application dependencies",
        ));
    }
    let metadata: Metadata = serde_json::from_slice(&output.stdout)?;
    let root = metadata
        .resolve
        .nodes
        .iter()
        .find(|node| Some(&node.id) == metadata.resolve.root.as_ref())
        .ok_or_else(|| io::Error::other("Run this command from an application package."))?;
    metadata
        .packages
        .iter()
        .find(|pkg| pkg.name == "rustjx" && root.dependencies.contains(&pkg.id))
        .and_then(|pkg| pkg.manifest_path.parent())
        .map(|dir| dir.join("react/build.ts"))
        .ok_or_else(|| io::Error::other("This application must depend on rustjx."))
}

fn dev() -> io::Result<()> {
    if !Path::new("app").is_dir()
        || !Path::new("package.json").is_file()
        || !Path::new("Cargo.toml").is_file()
    {
        return Err(io::Error::other(
            "Run cargo rustjx dev from your RustJX application directory.",
        ));
    }
    let build_script = builder()?;
    run(Command::new("bun").arg("install"))?;
    run(Command::new("bun").arg("run").arg(build_script))?;
    run(Command::new("cargo").arg("run"))
}
