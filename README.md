# RustJX

[![rustjx on crates.io](https://img.shields.io/crates/v/rustjx?label=rustjx&style=flat)](https://crates.io/crates/rustjx) [![cargo-rustjx on crates.io](https://img.shields.io/crates/v/cargo-rustjx?label=cargo-rustjx&style=flat)](https://crates.io/crates/cargo-rustjx) [![RustJX guides](https://img.shields.io/badge/docs-guides-blue?style=flat)](https://rustjx.com/docs) [![MIT license](https://img.shields.io/badge/license-MIT-green?style=flat)](https://github.com/RustJX/rustjx/blob/main/LICENSE) [![code review · Inkspect](https://inkspect.ai/brand/code-review-inkspect.svg)](https://inkspect.ai/)

RustJX is a Rust framework for server-rendered React. Write pages and layouts in TSX, load their data in Rust, and deploy the app as a single executable. The server sends HTML on the first request, and React handles navigation in the browser.

## Getting started

Install stable Rust, then run these commands to create and start your first app.

```sh
cargo install cargo-rustjx --locked
cargo rustjx new my-app
cd my-app
cargo run
```

The CLI downloads the pinned standalone esbuild and starter React packages, verifies their checksums, and compiles your app. For projects with additional npm dependencies, install them with your preferred package manager before building.

Open [localhost:3000](http://localhost:3000). To change the home page, edit `app/page.tsx` and restart `cargo rustjx dev`.

## Static HTML generation

With the matching CLI and engine, `cargo rustjx build` generates static HTML by default. It runs the application's production route handlers at build time and embeds the resulting documents in the release executable. Concrete file routes without a Rust loader are discovered automatically, including variants for configured locales. Redirects keep their HTTP redirect behavior. Dev mode renders on request.

For a production origin, set `RUSTJX_PUBLIC_URL=https://example.com` both when building and serving. By default the build uses the configured local server address. The runtime falls back to SSR if the deployment origin or build ID differs. A static GET or HEAD bypasses the page loader and V8. Navigation JSON, query strings, mounted routes and unlisted paths keep their normal behavior.

To render all pages on request, set this top-level option in `.rustjx.config` and rebuild:

```toml
static_html = false
```

You can also start an existing executable with `RUSTJX_STATIC_HTML=0` to bypass its static documents. Restart without the override to serve them again.

Use the optional top-level `static_paths = ["/pricing", "/blog/hello"]` list for public, concrete URLs backed by a loader or a parameterized route. A custom loader must use `page.session_independent()` and return a successful document. Keep authentication and visitor-specific redirects outside the exported handler. The generator rejects cookies, no-store responses and variation on request headers other than Accept.

The built-in server handles the build command automatically. A custom Axum host can attach generated HTML with `let app = rustjx::built_html!(app);` and dispatch the CLI before binding its listener:

```rust,ignore
if rustjx::App::is_static_build() {
    return app.run_static_build().await;
}
let router = app.try_into_router(public_url)?;
```

For external build pipelines, `app.prerender(public_url, paths, directory).await?` and `app.with_static_dir(directory)` generate and serve a manifest and HTML files alongside the executable.

## Server-side rendering

The default V8 renderer uses one snapshot worker. It evaluates a deterministic server bundle once and captures its initialized state. Each dynamic HTML request restores a fresh JavaScript context from that state and supplies fresh request props. When embedded static documents are available, the default worker starts on the first request that needs HTML rendering.

Module-level values are captured at worker startup. Read the current time, generate random values, and construct native resources such as Intl formatters during rendering when they must be fresh or cannot be serialized by V8. Use `App::with_v8_workers(1)` to run module initialization per request. Use `App::with_v8_snapshot_workers(count)` to set the snapshot worker count explicitly. Each worker owns a V8 isolate. Snapshot workers limit the young generation to 48 MiB per isolate.

The first V8 build downloads a native archive for your target. See the [rusty_v8 build instructions](https://github.com/denoland/rusty_v8#build-v8-from-source) for other targets.

### Boa for low-traffic applications

If idle memory use is a priority and HTML requests are infrequent, choose Boa. It creates a JavaScript context and parses the bundle for each HTML render. Add these settings to your existing `[dependencies.rustjx]` entry in `Cargo.toml` and rebuild:

```toml
default-features = false
features = ["boa"]
```

This configuration builds without V8 and requires no changes to page handlers. Cargo combines features across dependencies, so if another dependency enables `rustjx/v8`, V8 takes precedence. The standalone `rustjx::render` function uses the same build-time selection and creates a fresh engine context for each call.

## Documentation

Learn how to add routes, load data, configure the server, and deploy your app in the [RustJX documentation](https://rustjx.com/docs).

## Contributing

See the [contribution guide](CONTRIBUTING.md) to set up the engine and run its tests. To report a vulnerability, follow the [security policy](SECURITY.md).

RustJX is available under the [MIT license](LICENSE).

### Experimental handler runtime

Enable the optional `handlers` feature to use `rustjx::handler::install_web`
in a fresh V8 context for trusted server code. Page rendering does not install
these globals. The initial subset includes buffered Request and Response,
Headers with separate Set-Cookie values, URL and URLSearchParams, UTF-8 codecs
and base64 helpers. Streams, multipart bodies and full browser compatibility
are outside this subset. This API is not a security boundary.

`Handler::new(source, env)` accepts a trusted IIFE with a
`RustJXHandler.default(request, env)` export returning a Response or promise.
`run` creates a fresh isolate, with at most eight active calls per handler,
a 15-second deadline and 256 host operations. AsyncLocalStorage supports
run and getStore. Timers are request-local. Fetch requires an explicit
`allow_origin("https://example.com")` per origin and buffers up to 1 MiB.
Aborting rejects the JS promise and cancels pending host work on the next
drain. A remote server may already have received the request. No background
work is guaranteed after return. When embedding in a custom Tokio runtime,
set `thread_stack_size(rustjx::SSR_STACK_SIZE)` as the built-in server does.

Web Crypto includes secure random values, UUID v4, SHA-256/384/512, HMAC
with those hashes, and AES-GCM with 128 or 256-bit keys, 96-bit IVs and
128-bit tags. Use a fresh unique IV for every encryption with a given key.
Only raw non-extractable secret keys are accepted. Unsupported algorithms
and usages reject. The isolate and its scripts must be trusted with all key material.

Enable `postgres` and pass a dedicated, least-privileged DSN to
`handler.postgres(dsn)?` to expose `RustJX.postgres()`. Only a literal loopback
address or absolute Unix socket is supported, without TLS. The DSN stays in Rust.
The trusted bundle can run arbitrary SQL as this role. Never grant this
capability to untrusted code. The adapter implements connect, query and release
for the Kysely PostgreSQL driver. Transactions must use one checked-out client.
Commands run in order per client. Each request allows up to four clients,
1,024 rows and 1 MiB of serialized row data per query. Supported result types
include text, booleans, integers (bigint as string), floats, JSON and timestamps.
Unsupported result column types are rejected before execution. If multiple
columns have the same name, only the last one is returned and checked.
Infinite timestamps return JavaScript `Infinity` or `-Infinity`. If a value cannot be
decoded, the query rejects with `RUSTJX_RESULT_DECODE`. Check the outcome before
retrying a write, since the server may already have applied it.
The command field assumes a simple leading SQL verb. A failed transaction
reports ROLLBACK on COMMIT. Result limits reject with `RUSTJX_RESULT_LIMIT`.
The statement may already have taken effect. Roll back an explicit transaction
or check the outcome before retrying a write. To bound driver buffering,
a single server message over 1 MiB plus 64 KiB of protocol headroom closes
the connection. After a result limit or decoding error, the adapter spends
up to 250 ms discarding up to 1,024 more rows. If the response is still
incomplete, it closes the connection. When `error.connectionClosed` is true,
release that client and obtain a new one. No cursors or COPY.

To exercise the database tests, set `RUSTJX_TEST_DATABASE_URL` to a disposable
local database and run
`cargo test --locked --features postgres handler::postgres::tests -- --ignored`.

### Mounting a TypeScript handler

The optional `handlers` feature supports trusted server code only. Compile
the entry using the native CLI and embed it in your Rust executable.
Keep the output outside public assets. The CLI uses the pinned native
esbuild binary and expects imported packages to be available during the build.

```sh
cargo rustjx server-bundle handlers/auth.ts target/private/auth.js
```

For [the Better Auth example](examples/better-auth/auth.ts), enable
`postgres` (which includes `handlers`). In the Rust startup function,
mount the handler on the existing app. Supply only the required environment
values. Use a canonical public HTTPS origin and the provider callback
`/api/auth/callback/github`.

```rust,ignore
use rustjx::handler::Handler;
use std::env::var;

let origin = var("BETTER_AUTH_URL")?;
let auth = Handler::new(
    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/target/private/auth.js")),
    serde_json::json!({
        "BASE_URL": origin,
        "SECRET": var("BETTER_AUTH_SECRET")?,
        "GITHUB_CLIENT_ID": var("GITHUB_CLIENT_ID")?,
        "GITHUB_CLIENT_SECRET": var("GITHUB_CLIENT_SECRET")?,
    }),
)?
.postgres(&var("AUTH_DATABASE_URL")?)?
.allow_origin("https://github.com")?
.allow_origin("https://api.github.com")?;
let app = app.api("/api/auth/{*path}", auth.routes(&origin)?);
```

The HTTP adapter builds URLs from the configured origin, removes forwarding
headers, preserves multiple cookies and limits buffered bodies to 1 MiB.
Use a reverse proxy with request limits. Run migrations separately and
configure persistent rate limiting for production. Request-local isolates
do not share in-memory rate counters. This experimental runtime does not
provide tenant isolation. Never pass customer projects or unreviewed code to it.

#### Reproduce the OAuth integration test

With Better Auth 1.7.30 available to the example's module resolver,
compile the example and point the test at an **empty, disposable** local
PostgreSQL database. The test creates tables in that database. The SQL
fixture is only for the test. Use your installed version's migrations for
application data.

```sh
cargo run --locked --manifest-path cli/Cargo.toml -- server-bundle examples/better-auth/auth.ts target/test-auth.js
export RUSTJX_TEST_AUTH_BUNDLE="$PWD/target/test-auth.js"
# Set RUSTJX_TEST_DATABASE_URL to the disposable database.
cargo test --locked --features postgres --lib github_session -- --ignored
```

The test drives the app router, OAuth state persistence, callback and
session lookup. A test-only script supplies GitHub responses. No provider
credentials or network access are needed for the test.

### Optional Node endpoints

Build each endpoint separately. The default `auto` mode selects native V8
unless the bundled output imports a Node built-in, or the entry explicitly
requests Node. The CLI uses the TypeScript syntax tree and esbuild metadata.
It never starts Node to analyze code. Type-only imports and comments do
not opt in. The native build resolves installed packages such as `process`
and `process/browser` first. Use `node:process` to explicitly request the
built-in module. Each file can export a default function or named HTTP methods
such as `GET` and `POST`. A named method takes precedence over the default.

```sh
cargo rustjx server-bundle examples/hybrid/native.ts target/private/native.js
cargo rustjx server-bundle examples/hybrid/node.ts target/private/node.js
```

For dynamic dependencies, native addons and packages exposing different
browser and Node implementations, select the runtime explicitly in the entry.

```ts
export const runtime = "nodejs";
```

The same modes are available as `--runtime=auto`, `--runtime=native` and
`--runtime=nodejs` after the output path. A conflicting selection or a
detected Node import in native mode fails the build. Automatic detection
cannot infer every dependency on Node globals or computed imports. A
failed native request is never retried in Node.

Enable the opt-in `node-handlers` Cargo feature to mount mixed endpoints.
`Handler::new` stays native-only and rejects Node bundles. Only use
`Handler::auto` for reviewed server entries that may run with **full Node
permissions**. The executable path is supplied by the Rust application.
No request header, URL or query parameter chooses the runtime.

```rust,ignore
use rustjx::handler::Handler;
use serde_json::json;

let node = "/usr/bin/node";
let native = Handler::auto(
    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/target/private/native.js")),
    json!({}), node,
)?;
let hash = Handler::auto(
    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/target/private/node.js")),
    json!({}), node,
)?;
let app = app
    .api("/status", native.routes(&origin)?)
    .api("/hash", hash.routes(&origin)?);
```

- Native routes and SSR run without a Node installation. A Node route
  starts one private Node 22+ worker on its first request, reuses it
  serially across calls and retires it after 30 seconds idle. Register a
  fresh handler per endpoint. Clones share a worker and module globals.
  Keep request-specific data out of globals.
- Local code is compiled to CommonJS. External packages must be installed
  in the application working directory and loadable via require. Top-level
  await in bundled sources is unsupported. The worker starts with a cleared
  process environment except for Windows startup paths (`SystemRoot`, `TEMP`,
  `TMP`) on Windows. Read explicitly passed configuration from the second
  handler argument. The worker receives a one-time handshake over stdin.
  Framed messages use a private Unix socket or Windows named pipe. Application
  stdout and stderr are discarded. The host writes a fixed failure category to stderr
  without exception text, request data or configuration. Frames are capped
  at 32 MiB in and 5 MiB out.
- Each request has a 15-second execution budget including worker queueing.
  A crashed or interrupted worker is discarded. The next request can
  start a new one. The native fetch allowlist and native PostgreSQL grant
  are unavailable to Node endpoints. Node can access the filesystem and
  network with the service account's privileges. **Never load tenant code
  into this host process.** Enforce tenant resource and network restrictions
  outside the runtime in the deployment sandbox.

To run the mixed-router and worker lifecycle tests, build the CLI, set
`RUSTJX_TEST_CLI` to its absolute path and `RUSTJX_NODE_BIN` to the absolute
Node executable path, then run
`cargo test --locked --features node-handlers --lib handler::node -- --include-ignored`.
