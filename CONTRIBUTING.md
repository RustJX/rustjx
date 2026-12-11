# Contributing to RustJX

## Set up the engine

Use a current stable Rust toolchain with the `rustfmt` component. From the root of the engine repository, run the formatting check and tests.

```sh
cargo fmt --all --check
cargo test --locked --manifest-path cli/Cargo.toml
cargo test --locked
cargo test --locked --no-default-features --features boa
```

The Rust server, renderer and revalidation API live in `src/`. The native builder lives in `cli/src/`. The client router and page cache live in `react/`. The Rust checks run directly from this checkout. With Bun installed, run the client router regression tests with `bun test tests`.

### First changes

For changes to the default `cargo rustjx build` command, start with the relevant CLI source file.

- For `.rustjx.config` parsing, edit [`cli/src/config.rs`](cli/src/config.rs).
- For file-based routing, edit [`cli/src/build.rs`](cli/src/build.rs).

Run the CLI tests from the engine repository root.

```sh
cargo test --locked --manifest-path cli/Cargo.toml
```

For changes to the React code, exercise the affected behavior in a RustJX application. Install the local CLI with `cargo install --locked --path cli`, then run `cargo rustjx build` from the application directory. Rebuild the application's Rust binary to embed the new bundles. Include the steps you used to verify the change in your pull request.

## Report a bug or propose a change

For questions, ideas and general conversation, use [GitHub Discussions](https://github.com/RustJX/rustjx/discussions) before opening an issue.

For a bug, include the RustJX revision, a small reproduction, the expected behavior and the result you observed. For a feature request, describe what you want an application developer to be able to do. Use the private reporting instructions for suspected vulnerabilities. [Security policy](SECURITY.md)

## Submit a pull request

Everyone taking part in the project is expected to follow the [Code of Conduct](CODE_OF_CONDUCT.md).

Work on a branch and keep each pull request focused on one change. Explain its effect on applications, list the checks you ran and add a regression test when fixing a bug. Write code comments, documentation, commits and pull request text in English.

Use `type(scope): description` for commits and pull request titles. Keep the title within 72 characters. For example, `fix(router): preserve query parameters on redirect`.

By submitting a contribution, you agree to license it under the project's [MIT License](LICENSE). Contributions should contain work you have permission to submit.
