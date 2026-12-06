# RustJX

RustJX serves React applications from a native Rust server. Axum routes load data and set metadata in Rust. The embedded Boa engine renders the application's TSX components to HTML, and React hydrates the same component tree in the browser.

The engine includes file-based React page and layout discovery, dynamic route handlers, redirects, JSON endpoints and custom 404 pages. The client router supports shared layouts, link prefetching and an optional page cache. Rust handlers can invalidate cached pages after a write.

## Development

The Rust crate lives in `src/`. The TSX build tool, browser router and page cache live in `react/`. Run the engine checks from the repository root.

```sh
cargo fmt --all --check
cargo test --locked
```

Use matching React 19 and React DOM 19 versions. The build snapshots both JavaScript bundles, the stylesheet and the route list together. Rebuild once when upgrading from a snapshot that predates embedded CSS. Rebuild the application bundles before compiling the Rust binary. The deployed Rust executable embeds the bundles and runs SSR without a Node.js service.

## Revalidation and deployment

HTML references JavaScript and CSS by their SHA-256 digests. The build writes the matching files to `dist/public/assets/`. For a rolling deployment, publish those files under `/assets/` on a shared static origin before switching traffic. Upload only the digest-named JS and CSS files. Build writers coordinate through SQLite filesystem locks in `.rustjx-stage` under `dist` and `dist/public/assets`. The assets directory can be a writable mount with a read-only parent. Keep files for earlier releases available for the lifetime of their documents. During the first upgrade from unversioned assets, keep requests from old documents pinned to their originating release until they expire. Each binary serves its embedded versions directly. Applications that bundle multiple releases can use `App::retain_assets` to serve additional versions on the same instance.

RustJX serves its versioned assets, the compatibility URLs `/assets/client.js` and `/assets/style.css`, and `/_rustjx/revalidation` before application redirects. The compatibility and revalidation endpoints own GET and provide HEAD by default. Applications can register additional methods at those exact paths. Filenames beginning with `rustjx-v1-` directly under `/assets/` belong to the engine.

When listening on a wildcard IPv4 or IPv6 address, set `RUSTJX_PUBLIC_URL` to the externally visible HTTP(S) URL. RustJX uses it to resolve relative canonical and Open Graph URLs.

Mark a page with `page.session_independent()` only when its props, metadata and access rules are identical for every session. Set its lifetime with `App::client_cache` or `Page::client_cache`. A visit to or from a session-sensitive page remounts the page and its layouts. Session-sensitive responses are fetched on each visit, including exact self-links. When the browser restores a frozen session-sensitive document, the router keeps it hidden until fresh data arrives.

Each document and navigation response carries a compatibility ID derived from the embedded bundles, CSS and application schema version. Change `App::schema_version` when a Rust-only change alters the page data contract. Tabs loading an incompatible response navigate to the document. For the first deployment of this protocol, pin tabs running older routers to their originating release until they reload.

Once the browser router starts, application code can call `window.RustJX?.clearPageCache(url)` to evict a URL, or omit the URL to clear the tab’s page cache. The API is optional during route module initialization.

The client reuses a response only while connected to its originating server instance and within both the Rust and HTTP freshness limits. Pages that vary on anything other than the fixed navigation `Accept` header require a fresh request. With multiple replicas, route a tab and its event stream to the same replica and deliver mutations to every replica.

Both HTML and page JSON default to `Cache-Control: private`. For a page that can be shared, use `page.cache_control(HeaderValue::from_static("public, max-age=60"))` with `axum::http::HeaderValue`. The RustJX client cache lifetime is configured separately.

The browser router uses Web Locks to reserve at most two event streams per origin across tabs. Tabs without a slot or Web Locks fetch pages directly. The server also limits simultaneous streams per instance to 256 by default. Set `App::stream_limit` to adjust the limit. A full server returns HTTP 503 to additional subscriptions. The router fetches fresh page data while disconnected.

`App::page_concurrency` limits simultaneous requests that extract `Page`, from extraction through JSON serialization or HTML rendering. The default is the available CPU parallelism. Excess requests receive HTTP 503 immediately. Place `Page` before expensive request extractors to apply admission first. Both representations run application serializers on blocking workers. Each app also bounds outstanding render submissions to the same limit. Cancelling a queued request releases its page permit immediately.

Use `App::serve` for the process entry point. It handles SIGTERM and SIGINT on Unix and Ctrl+C and Ctrl+Break on Windows. Tokio retains process-wide Unix signal handling after this call returns. Synchronous hosts that continue running should use `App::serve_with_shutdown(address, future)` to own their shutdown trigger.

Tokio applications can await `App::serve_async_with_shutdown(address, future)` or host `App::into_router` directly. Dropping the async serving future begins the same bounded shutdown. The server runs on its own thread and leaves the host’s blocking pool available. The synchronous methods return an embedding diagnostic if called within a Tokio runtime.

The built-in server stops accepting connections and closes revalidation streams on shutdown. The default drain deadline is 30 seconds. Set `App::shutdown_timeout` to change it. If the deadline expires, the server shuts down both directions of the remaining TCP connections and returns `io::ErrorKind::TimedOut`. An application handler already executing may continue until it yields.

When nesting the router, Axum’s original URI supplies the public mount prefix for scripts, stylesheets, revalidation and application redirects. Use the public prefix in application-authored links.

When hosting `App::into_router`, build the host Tokio runtime with `thread_stack_size(rustjx::SSR_STACK_SIZE)` (8 MiB) for Boa on the blocking pool. The host owns the transport drain deadline. Obtain `app.revalidator()` before consuming the app. Call `revalidator.close_streams()` in the signal passed to Axum’s `with_graceful_shutdown`. Open streams then finish, and new subscriptions receive HTTP 204 during shutdown.

## Contributing

For local setup, bug reports and pull requests, see the [contribution guide](CONTRIBUTING.md). For sensitive reports, follow the [security policy](SECURITY.md).

## License

RustJX is distributed under the [MIT License](LICENSE).
