use std::{
    collections::BTreeMap,
    io,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Extension, Router,
    extract::FromRequestParts,
    handler::Handler,
    http::{StatusCode, header, request::Parts},
    response::{Html, IntoResponse, Response},
    routing::{MethodRouter, any, get},
};
use serde::Serialize;
use tokio::sync::{Semaphore, oneshot};
use url::Url;

use crate::{
    Metadata, RedirectKind, Revalidator,
    metadata::{escape, public_url_allowed},
    redirect::Rule,
    render,
    revalidation::{PageStamp, events},
};

#[derive(Clone, Copy)]
pub struct Assets {
    pub server: &'static str,
    pub client: &'static str,
    pub styles: &'static str,
    pub pages: &'static [&'static str],
}

/// Embed the output of the React build for the calling application.
#[macro_export]
macro_rules! assets {
    () => {{
        let (server, client, pages) =
            include!(concat!(env!("CARGO_MANIFEST_DIR"), "/dist/assets.rs"));
        $crate::Assets {
            server,
            client,
            pages,
            styles: include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/app/style.css")),
        }
    }};
}

#[derive(Clone)]
struct PageRoute(String);

pub struct App {
    revalidator: Revalidator,
    redirects: Router,
    router: Router<Site>,
    patterns: BTreeMap<String, String>,
    lang: String,
    assets: Assets,
    metadata: BTreeMap<String, Metadata>,
    client_cache: Duration,
}

impl App {
    pub fn new(lang: &str, assets: Assets) -> Self {
        Self {
            router: Router::new(),
            patterns: BTreeMap::new(),
            revalidator: Revalidator::new(),
            redirects: Router::new(),
            lang: lang.into(),
            assets,
            metadata: BTreeMap::new(),
            client_cache: Duration::ZERO,
        }
    }

    /// Obtain the same handle that request handlers can extract.
    pub fn revalidator(&self) -> Revalidator {
        self.revalidator.clone()
    }

    /// Default lifetime of visited pages in the client router. Disabled by default.
    pub fn client_cache(mut self, lifetime: Duration) -> Self {
        self.client_cache = lifetime;
        self
    }

    /// Register defaults at "/" or a section, e.g. "/blog".
    pub fn layout_metadata(mut self, route: &str, metadata: Metadata) -> Self {
        self.metadata.insert(route.to_owned(), metadata);
        self
    }

    // Axum can merge different HTTP methods only when capture names also agree.
    fn register_pattern(&mut self, route: &str) {
        let shape = route
            .split('/')
            .map(crate::route_segment_shape)
            .collect::<Vec<_>>()
            .join("/");
        let registered = self
            .patterns
            .entry(shape)
            .or_insert_with(|| route.to_owned());
        assert!(
            registered == route,
            "conflicting route patterns {registered} and {route}: use the same parameter names for all methods"
        );
    }

    pub fn page<H, T>(mut self, route: &str, handler: H) -> Self
    where
        H: Handler<T, Site>,
        T: 'static,
    {
        assert!(
            self.assets.pages.contains(&route),
            "missing React page for {route}"
        );
        self.register_pattern(route);
        self.router = self.router.route(
            route,
            get(handler).layer(Extension(PageRoute(route.into()))),
        );
        self
    }

    pub fn api(mut self, route: &str, methods: MethodRouter<Site>) -> Self {
        self.register_pattern(route);
        self.router = self.router.route(route, methods);
        self
    }

    pub fn redirect(mut self, source: &str, destination: &str, kind: RedirectKind) -> Self {
        let rule = Rule::new(source, destination, kind);
        self.redirects = self.redirects.route(
            source,
            any(move |uri: axum::http::Uri| async move { rule.respond(&uri) }),
        );
        self
    }

    pub fn into_router(self, public_url: Url) -> Router {
        assert!(
            public_url_allowed(&public_url),
            "expected a credential-free HTTP(S) public URL"
        );
        let assets = self.assets;
        let site = Site(Arc::new(Settings {
            revalidator: self.revalidator,
            initialized: Mutex::new(false),
            render_slots: Arc::new(Semaphore::new(
                std::thread::available_parallelism().map_or(1, |n| n.get()),
            )),
            assets,
            public_url,
            lang: self.lang,
            metadata: self.metadata,
            client_cache: self.client_cache,
        }));
        let pages = self
            .router
            .route("/_rustjx/revalidation", get(events))
            .route(
                "/assets/client.js",
                get(move || async move {
                    (
                        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                        assets.client,
                    )
                }),
            )
            .route(
                "/assets/style.css",
                get(move || async move {
                    (
                        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                        assets.styles,
                    )
                }),
            )
            .fallback(|page: Page| async move { page.not_found().await })
            .with_state(site);
        self.redirects.fallback_service(pages)
    }

    pub fn serve(self, default_address: &str) -> io::Result<()> {
        // Boa parses the application bundle on a blocking worker.
        tokio::runtime::Builder::new_multi_thread()
            .thread_stack_size(8 * 1024 * 1024)
            .enable_all()
            .build()?
            .block_on(async {
                let address =
                    std::env::var("RUSTJX_ADDR").unwrap_or_else(|_| default_address.into());
                let listener = tokio::net::TcpListener::bind(address).await?;
                let local = listener.local_addr()?;
                let origin = std::env::var("RUSTJX_PUBLIC_URL")
                    .unwrap_or_else(|_| format!("http://{local}"));
                let url = Url::parse(&origin).map_err(io::Error::other)?;
                if !public_url_allowed(&url) {
                    return Err(io::Error::other(
                        "expected a credential-free HTTP(S) public URL",
                    ));
                }
                let app = self.into_router(url);
                println!("RustJX http://{local}");
                axum::serve(listener, app).await
            })
    }
}

struct Settings {
    revalidator: Revalidator,
    initialized: Mutex<bool>,
    render_slots: Arc<Semaphore>,
    assets: Assets,
    public_url: Url,
    lang: String,
    metadata: BTreeMap<String, Metadata>,
    client_cache: Duration,
}

#[derive(Clone)]
pub struct Site(Arc<Settings>);

impl Site {
    pub fn revalidator(&self) -> Revalidator {
        self.0.revalidator.clone()
    }
}

const PAGE_MEDIA_TYPE: &str = "application/vnd.rustjx.page+json";

/// Extract in an Axum page handler alongside Path, Query or other extractors.
pub struct Page {
    stamp: PageStamp,
    client_cache: Duration,
    wants_data: bool,
    site: Site,
    route: String,
}

impl FromRequestParts<Site> for Page {
    type Rejection = std::convert::Infallible;
    async fn from_request_parts(parts: &mut Parts, site: &Site) -> Result<Self, Self::Rejection> {
        let route = parts
            .extensions
            .get::<PageRoute>()
            .map(|r| r.0.as_str())
            .unwrap_or("/");
        Ok(Self {
            stamp: site.0.revalidator.stamp(parts.uri.path(), route),
            wants_data: parts
                .headers
                .get(header::ACCEPT)
                .is_some_and(|accept| accept.as_bytes() == PAGE_MEDIA_TYPE.as_bytes()),
            site: site.clone(),
            client_cache: site.0.client_cache,
            route: route.into(),
        })
    }
}

impl Page {
    /// Override this response's client cache lifetime. Zero disables reuse.
    pub fn client_cache(mut self, lifetime: Duration) -> Self {
        self.client_cache = lifetime;
        self
    }

    pub async fn render(
        self,
        props: impl Serialize + Send + 'static,
        metadata: Metadata,
    ) -> Response {
        self.document(props, metadata, StatusCode::OK).await
    }

    pub async fn not_found(mut self) -> Response {
        self.route = "#not-found".into();
        self.document(
            (),
            Metadata {
                robots: Some("noindex".into()),
                ..Metadata::title("404")
            },
            StatusCode::NOT_FOUND,
        )
        .await
    }

    async fn document(
        self,
        props: impl Serialize + Send + 'static,
        metadata: Metadata,
        status: StatusCode,
    ) -> Response {
        let settings = &self.site.0;
        let mut resolved = settings.metadata.get("/").cloned().unwrap_or_default();
        let mut prefix = String::new();
        for segment in self.route.split('/').filter(|s| !s.is_empty()) {
            prefix.push('/');
            prefix.push_str(segment);
            if let Some(layer) = settings.metadata.get(&prefix) {
                resolved.inherit(layer);
            }
        }
        resolved.inherit(&metadata);
        if status == StatusCode::NOT_FOUND {
            resolved.canonical = None;
        }
        let head = resolved.head(&settings.public_url);
        let lang = escape(&settings.lang);
        let bundle = settings.assets.server;
        #[derive(Serialize)]
        struct Input<T> {
            view: String,
            props: T,
            #[serde(rename = "cacheSeconds")]
            cache_seconds: u64,
            revalidation: PageStamp,
        }
        let input = Input {
            view: self.route,
            revalidation: self.stamp,
            cache_seconds: if status == StatusCode::OK {
                self.client_cache.as_secs()
            } else {
                0
            },
            props,
        };
        // The same handler supplies SSR and client navigation, including custom 404s.
        if self.wants_data {
            #[derive(Serialize)]
            struct Navigation<T> {
                #[serde(flatten)]
                page: Input<T>,
                head: String,
            }
            let payload = Navigation { page: input, head };
            let body = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                serde_json::to_vec(&payload)
            })) {
                Ok(Ok(body)) => body,
                Ok(Err(error)) => return server_error(error),
                Err(_) => return server_error("page data serializer panicked"),
            };
            return (
                status,
                [
                    (header::CONTENT_TYPE, PAGE_MEDIA_TYPE),
                    (header::VARY, "Accept"),
                ],
                body,
            )
                .into_response();
        }
        let site = self.site;
        // Wait on the async side so disconnected requests leave the admission queue.
        let permit = site
            .0
            .render_slots
            .clone()
            .acquire_owned()
            .await
            .expect("render pool stays open");
        let (tx, rx) = oneshot::channel();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            // Boa's React symbols need one successful render before parallel use.
            let mut initialized = site
                .0
                .initialized
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            if tx.is_closed() {
                return;
            }
            let result = if *initialized {
                drop(initialized);
                render(bundle, &input)
            } else {
                let first = render(bundle, &input);
                *initialized = first.is_ok();
                first
            };
            let _ = tx.send(result);
        });
        match rx.await {
            Ok(Ok(page)) => (status, [(header::VARY, "Accept")], Html(format!(
                r#"<!doctype html><html lang="{lang}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">{head}<link rel="stylesheet" href="/assets/style.css"></head><body><div id="root">{}</div><script type="application/json" id="props">{}</script><script defer src="/assets/client.js"></script></body></html>"#,
                page.html, page.props_json
            ))).into_response(),
            Ok(Err(err)) => server_error(err),
            Err(err) => server_error(err),
        }
    }
}

fn server_error(error: impl std::fmt::Display) -> Response {
    eprintln!("RustJX SSR: {error}");
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const ASSETS: Assets = Assets {
        server: "globalThis.rustjxRender = () => 'ready'",
        client: "",
        styles: "",
        pages: &["/"],
    };

    fn site() -> Site {
        Site(Arc::new(Settings {
            revalidator: Revalidator::new(),
            initialized: Mutex::new(false),
            render_slots: Arc::new(Semaphore::new(1)),
            assets: ASSETS,
            public_url: Url::parse("https://example.test").unwrap(),
            lang: "en".into(),
            metadata: BTreeMap::new(),
            client_cache: Duration::ZERO,
        }))
    }

    fn page(site: &Site) -> Page {
        Page {
            stamp: site.0.revalidator.stamp("/", "/"),
            client_cache: Duration::ZERO,
            wants_data: false,
            site: site.clone(),
            route: "/".into(),
        }
    }

    #[test]
    #[should_panic(expected = "credential-free")]
    fn router_rejects_credentials_before_serving_requests() {
        let _ = App::new("en", ASSETS)
            .into_router(Url::parse("https://user:sample@example.test").unwrap());
    }

    const ROUTE_ASSETS: Assets = Assets {
        pages: &["/release%20notes/{id}"],
        ..ASSETS
    };

    #[test]
    #[should_panic(expected = "use the same parameter names")]
    fn registering_conflicting_capture_names_reports_the_contract() {
        App::new("en", ROUTE_ASSETS)
            .api("/release%20notes/{slug}", axum::routing::post(|| async {}))
            .page("/release%20notes/{id}", || async {});
    }

    #[test]
    fn encoded_page_and_api_share_one_pattern_and_dispatch_by_method() {
        use tower::ServiceExt;
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let app = App::new("en", ROUTE_ASSETS)
                .page("/release%20notes/{id}", |page: Page| async move {
                    page.render("article", Metadata::default()).await
                })
                .api(
                    "/release%20notes/{id}",
                    axum::routing::post(|| async { "updated" }),
                )
                .into_router(Url::parse("https://example.test").unwrap());
            for (method, accept, expected) in [
                ("GET", "text/html", "<!doctype html>"),
                ("GET", PAGE_MEDIA_TYPE, "/release%20notes/{id}"),
                ("POST", "text/plain", "updated"),
            ] {
                let req = axum::http::Request::builder()
                    .method(method)
                    .uri("/release%20notes/42")
                    .header(header::ACCEPT, accept)
                    .body(axum::body::Body::empty())
                    .unwrap();
                let res = app.clone().oneshot(req).await.unwrap();
                assert_eq!(res.status(), StatusCode::OK);
                let body = axum::body::to_bytes(res.into_body(), 10000).await.unwrap();
                assert!(std::str::from_utf8(&body).unwrap().contains(expected));
            }
        });
    }

    #[test]
    fn navigation_serialization_errors_have_an_error_status_and_no_page_media_type() {
        struct Invalid;
        impl Serialize for Invalid {
            fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
                Err(serde::ser::Error::custom("invalid test data"))
            }
        }
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let mut request = page(&site());
            request.wants_data = true;
            let response = request.render(Invalid, Metadata::default()).await;
            assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
            assert!(!response.headers().contains_key(header::CONTENT_TYPE));
        });
    }

    #[test]
    fn graceful_shutdown_drains_an_open_http_stream() {
        use std::io::{BufRead, BufReader, Read, Write};
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let app = App::new("en", ASSETS);
            let cache = app.revalidator();
            let (stop, stopping) = oneshot::channel::<()>();
            let router = app.into_router(Url::parse("https://example.test").unwrap());
            let server = tokio::spawn(async move {
                axum::serve(listener, router)
                    .with_graceful_shutdown(async move {
                        stopping.await.unwrap();
                        cache.close_streams();
                    })
                    .await
                    .unwrap()
            });
            tokio::task::spawn_blocking(move || {
                let mut client = std::net::TcpStream::connect(address).unwrap();
                client
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                client
                    .write_all(b"GET /_rustjx/revalidation HTTP/1.0\r\nHost: localhost\r\n\r\n")
                    .unwrap();
                let mut reader = BufReader::new(client);
                let mut line = String::new();
                loop {
                    line.clear();
                    assert!(reader.read_line(&mut line).unwrap() > 0);
                    if line.starts_with("data: reset") {
                        break;
                    }
                }
                stop.send(()).unwrap();
                reader.read_to_end(&mut Vec::new()).unwrap();
            })
            .await
            .unwrap();
            tokio::time::timeout(Duration::from_secs(3), server)
                .await
                .unwrap()
                .unwrap();
        });
    }

    #[test]
    fn first_render_can_retry_after_a_serializer_panic() {
        struct Broken;
        impl Serialize for Broken {
            fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
                panic!("test serializer");
            }
        }
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let site = site();
            for wants_data in [false, true] {
                let mut request = page(&site);
                request.wants_data = wants_data;
                let failed = request.render(Broken, Metadata::default()).await;
                assert_eq!(failed.status(), StatusCode::INTERNAL_SERVER_ERROR);
                assert!(!failed.headers().contains_key(header::CONTENT_TYPE));
                let mut next = page(&site);
                next.wants_data = wants_data;
                assert_eq!(
                    next.render((), Metadata::default()).await.status(),
                    StatusCode::OK
                );
            }
            let next = page(&site).render((), Metadata::default()).await;
            assert_eq!(next.status(), StatusCode::OK);
        });
    }

    #[test]
    fn cancelled_waiter_never_enters_the_renderer() {
        struct Count(Arc<AtomicUsize>);
        impl Serialize for Count {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                self.0.fetch_add(1, Ordering::SeqCst);
                s.serialize_unit()
            }
        }
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let site = site();
            let gate = site.0.render_slots.acquire().await.unwrap();
            let calls = Arc::new(AtomicUsize::new(0));
            let mut waiting =
                Box::pin(page(&site).render(Count(calls.clone()), Metadata::default()));
            use futures_util::FutureExt;
            assert!(waiting.as_mut().now_or_never().is_none());
            drop(waiting);
            drop(gate);
            assert_eq!(
                page(&site).render((), Metadata::default()).await.status(),
                StatusCode::OK
            );
            assert_eq!(calls.load(Ordering::SeqCst), 0);
        });
    }
}
