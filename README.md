# RustJX

RustJX renders React applications on a native Rust web server. A Rust handler loads the data and sets the HTTP response and page metadata. You write the page once in TSX. The embedded Boa JavaScript engine renders it to HTML, then React hydrates the same component in the browser.

RustJX supports dynamic routes, nested layouts, custom 404 pages, redirects and JSON endpoints. After hydration, internal links can prefetch page data and navigate between pages without a full reload.

## Run a first page

With stable Rust and Bun installed, clone this repository as `rustjx`. From its parent directory, create a sibling application.

```sh
cargo new hello-rustjx
cd hello-rustjx
cargo add rustjx --path ../rustjx
bun add react@19 react-dom@19
bun add --dev esbuild
mkdir -p app
touch app/style.css
```

Start the server in `src/main.rs`. The build discovers the application's pages from the `app/` directory.

```rust
fn main() -> std::io::Result<()> {
    rustjx::app!().serve()
}
```

Create `app/page.tsx` for the home page.

```tsx
export default function Home() {
  return <h1>Welcome to RustJX</h1>;
}
```

From `hello-rustjx`, build the React bundles and start the server.

```sh
bun ../rustjx/react/build.ts
cargo run
```

Open [localhost:3000](http://localhost:3000) to see the heading in the initial HTML. Rebuild the bundles when adding, moving or removing pages or loaders, or after editing TSX or CSS. Cargo embeds the bundles in the executable.

## Listen address

`rustjx::app!().serve()` listens on `127.0.0.1:3000` by default. To change either setting, create a TOML file named `.rustjx.config` next to `Cargo.toml`.

```toml
[server]
host = "127.0.0.1"
port = 8080
```

Rebuild the application bundles and the Rust binary after changing the file. At startup, `RUSTJX_ADDR` overrides the embedded address. For a wildcard bind such as `0.0.0.0`, also set `RUSTJX_PUBLIC_URL` to the application's public URL. Existing callers that pass an explicit address can use `serve_at(address)`.

## Pages and server data

| File | URL or purpose |
| --- | --- |
| `app/page.tsx` | `/` |
| `app/blog/page.tsx` | `/blog` |
| `app/blog/[slug]/page.tsx` | Article URLs such as `/blog/first-post` |
| `app/blog/layout.tsx` | Shared layout for the blog and its articles |
| `app/not-found.tsx` | Custom 404 page |

By default, the React page receives a `params` object containing the decoded path parameters. For example, `app/blog/[slug]/page.tsx` can read `params.slug`.

To supply your own props or metadata, add a sibling `page.rs` with a `load` handler. Here is `app/blog/[slug]/page.rs` for an application with `axum` 0.8 and `serde_json` as dependencies.

```rust
use axum::{extract::Path, response::Response};
use rustjx::{Metadata, Page};
use serde_json::json;

pub(super) async fn load(page: Page, Path(slug): Path<String>) -> Response {
    let title = format!("Article: {slug}");
    page.render(json!({ "slug": slug }), Metadata::title(title)).await
}
```

The article component now receives a `slug` prop. The same handler serves the initial HTML request and client navigation. Applications that register handlers explicitly can continue to use `App::new` and `.page(...)`.

## Page languages

The server uses English (`en`) by default. To change it or support more languages, create an optional `.rustjx.config` next to the application's `Cargo.toml`.

```toml
[i18n]
default_locale = "en"
supported_locales = ["tr", "pt-BR"]
```

The build reads this TOML file and embeds the settings in the Rust application. After editing it, rerun the React build and rebuild the binary. The deployed binary can run on its own. Existing apps can still pass a default language to `rustjx::app!("tr")` or replace the configured list with `.supported_locales(...)`.

With `app/[locale]/blog/page.tsx`, `/tr/blog` renders with `<html lang="tr">`. The default `en` is always supported. Unprefixed pages use the default. Locale segments match the configured spelling, including regional tags such as `pt-BR`.

A page component can use `params.locale` to select its content. A Rust loader can use `page.locale()` and pass translated data as props. An unsupported tag such as `fr` renders the custom 404 in the default language before the loader runs. If a loader calls `page.not_found()` for a supported locale, the 404 keeps that locale. Client navigation updates the document language on each completed visit.

## Contributing

See the [contribution guide](CONTRIBUTING.md) for engine setup, tests and pull requests. Report security issues through the [security policy](SECURITY.md).

## License

[MIT](LICENSE)
