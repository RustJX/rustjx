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

Both HTML and page JSON default to `Cache-Control: private`. For a page that can be shared, use `page.cache_control(HeaderValue::from_static("public, max-age=60"))` with `axum::http::HeaderValue`. The RustJX client cache lifetime is configured separately.

The browser router uses Web Locks to reserve at most two event streams per origin across tabs. Tabs without a slot or Web Locks fetch pages directly. The server also limits simultaneous streams per instance to 256 by default. Set `App::stream_limit` to adjust the limit. A full server returns HTTP 503 to additional subscriptions. The router fetches fresh page data while disconnected.

`App::page_concurrency` limits simultaneous requests that extract `Page`, from extraction through JSON serialization or HTML rendering. The default is the available CPU parallelism. Excess requests receive HTTP 503 immediately. Place `Page` before expensive request extractors to apply admission first. Both representations run application serializers on blocking workers.

`App::serve` drains in-flight requests and closes revalidation streams on SIGTERM or SIGINT on Unix and Ctrl+C or Ctrl+Break on Windows.

When hosting `App::into_router`, obtain `app.revalidator()` before consuming the app. Call `revalidator.close_streams()` in the signal passed to Axum’s `with_graceful_shutdown`. Open streams then finish, and new subscriptions receive HTTP 204 during shutdown.

## Contributing

For local setup, bug reports and pull requests, see the [contribution guide](CONTRIBUTING.md). For sensitive reports, follow the [security policy](SECURITY.md).

## License

RustJX is distributed under the [MIT License](LICENSE).
