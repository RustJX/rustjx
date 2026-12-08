# RustJX

RustJX is a Rust framework for server-rendered React. Write pages and layouts in TSX, load their data in Rust, and deploy the app as a single executable. The server sends HTML on the first request, and React handles navigation in the browser.

## Getting started

Install stable Rust and Bun, then run these commands to create and start your first app.

```sh
cargo install cargo-rustjx --locked
cargo rustjx new my-app
cd my-app
cargo rustjx dev
```

Open [localhost:3000](http://localhost:3000). To change the home page, edit `app/page.tsx` and restart `cargo rustjx dev`.

## Optional V8 renderer

Enable the `v8` Cargo feature on your `rustjx` dependency, then select V8 when constructing the app:

```rust
fn main() -> std::io::Result<()> {
    rustjx::app!().with_v8_workers(1)?.serve()
}
```

Each worker owns one isolate and compiles the server bundle at startup. Each HTML render evaluates that compiled code in a fresh context, so module variables are local to the request. Pass `2` for two parallel HTML renders, subject to the app's page concurrency limit. Client navigation continues to use the JSON response path.

The default app and the standalone `rustjx::render` function use Boa. The first V8 pool initializes the process-wide V8 platform. V8 runs inside the server executable. On the first build the V8 bindings download a native archive for the target platform. See the [rusty_v8 build instructions](https://github.com/denoland/rusty_v8#build-v8-from-source) for other targets.

## Documentation

Learn how to add routes, load data, configure the server, and deploy your app in the [RustJX documentation](https://rustjx.com/docs).

## Contributing

See the [contribution guide](CONTRIBUTING.md) to set up the engine and run its tests. To report a vulnerability, follow the [security policy](SECURITY.md).

RustJX is available under the [MIT license](LICENSE).
