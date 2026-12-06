# RustJX

RustJX serves React applications from a native Rust server. Axum routes load data and set metadata in Rust. The embedded Boa engine renders the application's TSX components to HTML, and React hydrates the same component tree in the browser.

The engine includes file-based React page and layout discovery, dynamic route handlers, redirects, JSON endpoints and custom 404 pages. The client router supports shared layouts, link prefetching and an optional page cache. Rust handlers can invalidate cached pages after a write.

## Development

The Rust crate lives in `src/`. The TSX build tool, browser router and page cache live in `react/`. Run the engine checks from the repository root.

```sh
cargo fmt --all --check
cargo test --locked
```

Use matching React 19 and React DOM 19 versions. Bun and esbuild compile both bundles into a single atomic asset snapshot. Rebuild the application bundles before compiling the Rust binary. The deployed Rust executable embeds the bundles and runs SSR without a Node.js service.

## Contributing

For local setup, bug reports and pull requests, see the [contribution guide](CONTRIBUTING.md). For sensitive reports, follow the [security policy](SECURITY.md).

## License

RustJX is distributed under the [MIT License](LICENSE).
