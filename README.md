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

## Revalidation and deployment

The client reuses a response only while connected to its originating server instance and within both the Rust and HTTP freshness limits. Pages that vary on anything other than the fixed navigation `Accept` header require a fresh request. With multiple replicas, route a tab and its event stream to the same replica and deliver mutations to every replica.

On a browser-facing HTTP/2 or HTTP/3 connection each tab can use its own event stream. On HTTP/1 or when the negotiated protocol is unknown, the router uses Web Locks to reserve at most two streams per origin. Other tabs fetch directly and can claim a free slot on a later interaction. Browsers without Web Locks need a detectable multiplexed connection for cache reuse.

When hosting `App::into_router`, obtain `app.revalidator()` before consuming the app. Call `revalidator.close_streams()` in the signal passed to Axum’s `with_graceful_shutdown`. Open streams then finish, and new subscriptions receive HTTP 204 during shutdown.

## Contributing

For local setup, bug reports and pull requests, see the [contribution guide](CONTRIBUTING.md). For sensitive reports, follow the [security policy](SECURITY.md).

## License

RustJX is distributed under the [MIT License](LICENSE).
