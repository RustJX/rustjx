# RustJX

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

## Server-side rendering

RustJX uses embedded V8 by default. `rustjx::app!().serve()` starts one worker that compiles the server bundle once and reuses it across HTML requests. Each request gets a fresh JavaScript context. Client navigation loads JSON without running the renderer.

For bundles with expensive, deterministic module initialization, enable a V8 startup snapshot.

```rust
fn main() -> std::io::Result<()> {
    rustjx::app!().with_v8_snapshot_workers(1)?.serve()
}
```

Each worker runs the bundle once at startup. Each HTML request restores its own JavaScript context from that initial state and calls `rustjxRender` with fresh props. The snapshot contains module-level values as they were at startup. Read the current time, generate random values, and construct native resources such as Intl formatters during rendering if they must be fresh or cannot be serialized by V8. Use the ordinary worker mode for bundles that require per-request module initialization.

Snapshot workers give V8 a 48 MiB young-generation limit per isolate so it collects discarded request contexts sooner. The old generation can grow independently for longer-lived objects.

For parallel HTML renders, set the worker count at startup. Each worker owns an isolate and its own compiled bundle, so increasing the count uses more memory. The app's page concurrency limit also applies.

```rust
fn main() -> std::io::Result<()> {
    rustjx::app!().with_v8_workers(2)?.serve()
}
```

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
