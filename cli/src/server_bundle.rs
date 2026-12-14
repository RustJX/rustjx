//! Select a runtime per entry point without executing project code at build time.
use crate::{Result, error, packages, run};
use oxc_allocator::Allocator;
use oxc_ast::ast::{BindingPattern, Declaration, Expression, Statement, VariableDeclarationKind};
use oxc_parser::Parser;
use oxc_span::SourceType;
use serde::Deserialize;
use std::{collections::HashMap, fs, path::Path, process::Command};

#[derive(Clone, Copy, PartialEq)]
enum Runtime {
    Auto,
    Native,
    Node,
}

fn runtime(name: &str) -> Result<Runtime> {
    match name {
        "auto" => Ok(Runtime::Auto),
        "native" => Ok(Runtime::Native),
        "nodejs" => Ok(Runtime::Node),
        _ => Err(error("Expected runtime auto, native or nodejs")),
    }
}

fn declared(source: &Path) -> Result<Runtime> {
    let text = fs::read_to_string(source)?;
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, &text, SourceType::from_path(source)?).parse();
    if let Some(first) = parsed.diagnostics.first() {
        return Err(error(format!("{}: {first}", source.display())));
    }
    for statement in &parsed.program.body {
        let Statement::ExportDeclaration(export) = statement else {
            continue;
        };
        let Declaration::VariableDeclaration(decl) = &export.declaration else {
            continue;
        };
        for var in &decl.declarations {
            let BindingPattern::BindingIdentifier(name) = &var.id else {
                continue;
            };
            if name.name.as_str() != "runtime" {
                continue;
            }
            if decl.kind == VariableDeclarationKind::Const
                && let Some(Expression::StringLiteral(value)) = &var.init
            {
                return runtime(
                    value
                        .value
                        .as_str()
                        .ok_or_else(|| error("invalid runtime string"))?,
                );
            }
            return Err(error("Use export const runtime with a string literal"));
        }
    }
    Ok(Runtime::Auto)
}

// esbuild leaves these imports external during the neutral build. Inspect its
// final output graph so erased types and tree-shaken modules don't opt into Node.
// Node 22.22.3 module.builtinModules. Prefix-only modules use node:*.
const BUILTINS: &str = "
_http_agent _http_client _http_common _http_incoming _http_outgoing _http_server
_stream_duplex _stream_passthrough _stream_readable _stream_transform _stream_wrap
_stream_writable _tls_common _tls_wrap assert assert/strict async_hooks buffer
child_process cluster console constants crypto dgram diagnostics_channel dns dns/promises
domain events fs fs/promises http http2 https inspector inspector/promises module net os
path path/posix path/win32 perf_hooks process punycode querystring readline
readline/promises repl stream stream/consumers stream/promises stream/web string_decoder
sys timers timers/promises tls trace_events tty url util util/types v8 vm wasi
worker_threads zlib
";

#[derive(Deserialize)]
struct Metadata {
    outputs: HashMap<String, Output>,
}
#[derive(Deserialize)]
struct Output {
    imports: Vec<Import>,
}
#[derive(Deserialize)]
struct Import {
    path: String,
    #[serde(default)]
    external: bool,
}

fn needs_node(meta: &Path) -> Result<bool> {
    let metadata: Metadata = serde_json::from_slice(&fs::read(meta)?)?;
    Ok(metadata
        .outputs
        .values()
        .flat_map(|out| &out.imports)
        .any(|i| {
            i.external
                && (i.path.starts_with("node:")
                    || BUILTINS
                        .split_whitespace()
                        .any(|name| i.path.split('/').next() == Some(name)))
        }))
}

pub(super) fn build(input: &str, output: &str, mode: &str) -> Result<()> {
    let source = Path::new(input).canonicalize()?;
    let output = Path::new(output);
    if !source.is_file()
        || output.extension().and_then(|s| s.to_str()) != Some("js")
        || output.canonicalize().is_ok_and(|p| p == source)
    {
        return Err(error("expected an entry file and a separate .js output"));
    }
    let declared = declared(&source)?;
    let selected = match (runtime(mode)?, declared) {
        (Runtime::Auto, r) | (r, Runtime::Auto) => r,
        (a, b) if a == b => a,
        _ => {
            return Err(error(
                "Runtime flag conflicts with the entry's runtime export",
            ));
        }
    };
    let bin = packages::esbuild()?;
    let dir = tempfile::tempdir()?;
    let bundle = dir.path().join("entry.js");
    let meta = dir.path().join("meta.json");
    let command = || {
        let mut cmd = Command::new(&bin);
        cmd.args(["--bundle", "--target=es2022", "--log-level=warning"])
            .arg(format!("--outfile={}", bundle.display()))
            .arg(&source);
        cmd
    };
    let node = if selected == Runtime::Node {
        true
    } else {
        run(command()
            .args([
                "--platform=neutral",
                "--conditions=browser,import",
                "--main-fields=module,main",
                "--format=iife",
                "--global-name=RustJXHandler",
                "--external:node:*",
            ])
            .args(
                BUILTINS
                    .split_whitespace()
                    .map(|name| format!("--external:{name}")),
            )
            .arg(format!("--metafile={}", meta.display())))?;
        needs_node(&meta)?
    };
    if node {
        if selected == Runtime::Native {
            return Err(error("Native endpoint imports a Node built-in"));
        }
        run(command().args(["--platform=node", "--format=cjs", "--packages=external"]))?;
    }
    let code = fs::read_to_string(bundle)?;
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)?;
    }
    if node {
        eprintln!("{}: nodejs", source.display());
        fs::write(output, format!("// rustjx:runtime=nodejs\n{code}"))?;
    } else {
        eprintln!("{}: native", source.display());
        fs::write(output, code)?;
    }
    Ok(())
}
