use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
    routing::{get, post},
};
use rustjx::{App, Assets, Metadata, Page, RedirectKind};
use tower::ServiceExt;
use url::Url;

const OLD: Assets = Assets {
    server: "globalThis.rustjxRender = () => 'old view'",
    client: "hydrateOldView()",
    styles: ".old-view{}",
    pages: &["/"],
};
const NEW: Assets = Assets {
    client: "hydrateNewView()",
    styles: ".new-view{}",
    ..OLD
};

fn router(current: Assets, retained: Assets) -> Router {
    App::new("en", current)
        .retain_assets(retained)
        .page("/", |page: Page| async {
            page.render((), Metadata::default()).await
        })
        .api("/assets/client.js", post(|| async { "uploaded" }))
        .redirect("/assets/{name}", "/application", RedirectKind::Temporary)
        .redirect("/_rustjx/{name}", "/application", RedirectKind::Temporary)
        .into_router(Url::parse("https://example.test/").unwrap())
}

async fn fetch(router: &Router, path: &str, method: &str) -> axum::response::Response {
    router
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn text(response: axum::response::Response) -> String {
    String::from_utf8(
        to_bytes(response.into_body(), 16384)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap()
}

#[tokio::test]
async fn release_assets_survive_a_rolling_deployment_and_overlapping_redirects() {
    let old = router(OLD, NEW);
    let new = router(NEW, OLD);
    for (instance, assets) in [(&old, OLD), (&new, NEW)] {
        let html = text(fetch(instance, "/", "GET").await).await;
        for (attr, expected, media) in [
            ("defer src=", assets.client, "text/javascript"),
            ("stylesheet\" href=", assets.styles, "text/css"),
        ] {
            let path = html
                .split_once(attr)
                .unwrap()
                .1
                .trim_start_matches('"')
                .split('"')
                .next()
                .unwrap();
            assert!(path.starts_with("/assets/rustjx-v1-"));
            for server in [&new, &old] {
                let response = fetch(server, path, "GET").await;
                assert_eq!(response.status(), StatusCode::OK);
                assert!(
                    response.headers()[header::CONTENT_TYPE]
                        .to_str()
                        .unwrap()
                        .starts_with(media)
                );
                assert!(
                    response.headers()[header::CACHE_CONTROL]
                        .to_str()
                        .unwrap()
                        .contains("immutable")
                );
                assert_eq!(text(response).await, expected);
            }
        }
        assert_eq!(
            text(fetch(instance, "/assets/client.js", "GET").await).await,
            assets.client
        );
        assert_eq!(
            text(fetch(instance, "/assets/style.css", "GET").await).await,
            assets.styles
        );
        assert_eq!(
            text(fetch(instance, "/assets/client.js", "POST").await).await,
            "uploaded"
        );
        assert_eq!(
            fetch(instance, "/_rustjx/revalidation", "GET")
                .await
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            fetch(instance, "/assets/icon", "GET").await.status(),
            StatusCode::TEMPORARY_REDIRECT
        );
        assert_eq!(
            fetch(instance, "/assets/rustjx-v1-missing.js", "GET")
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
    }
}

#[test]
#[should_panic(expected = "GET /_rustjx/revalidation")]
fn reserved_get_is_diagnosed_during_registration() {
    App::new("en", NEW).api("/_rustjx/revalidation", get(|| async {}));
}

#[tokio::test]
async fn dev_generation_exposes_a_no_store_endpoint_and_reloads_html() {
    let router = App::new("en", OLD)
        .with_dev_generation("session-1")
        .page("/", |page: Page| async {
            page.render((), Metadata::default()).await
        })
        .into_router(Url::parse("https://example.test/").unwrap());
    let response = fetch(&router, "/_rustjx/dev", "GET").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert!(
        response.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/plain")
    );
    assert_eq!(text(response).await, "session-1");
    let html = text(fetch(&router, "/", "GET").await).await;
    assert!(html.contains(r#"let dev="session-1""#), "{html}");
    assert!(html.contains(r#"fetch("/_rustjx/dev""#), "{html}");
    assert!(html.contains("location.reload()"), "{html}");

    let nested = Router::new().nest("/blog", router);
    assert_eq!(
        text(fetch(&nested, "/blog/_rustjx/dev", "GET").await).await,
        "session-1"
    );
    let html = text(fetch(&nested, "/blog", "GET").await).await;
    assert!(html.contains(r#"fetch("/blog/_rustjx/dev""#), "{html}");
}

#[tokio::test]
async fn production_does_not_serve_dev_generation_or_reload_script() {
    let router = App::new("en", OLD)
        .page("/", |page: Page| async {
            page.render((), Metadata::default()).await
        })
        .api("/_rustjx/dev", get(|| async { "owned" }))
        .into_router(Url::parse("https://example.test/").unwrap());
    let response = fetch(&router, "/_rustjx/dev", "GET").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(text(response).await, "owned");
    let html = text(fetch(&router, "/", "GET").await).await;
    assert!(!html.contains("let dev="), "{html}");
}

#[tokio::test]
async fn dev_generation_escapes_script_breaking_characters() {
    let router = App::new("en", OLD)
        .with_dev_generation("</script><script>alert(1)</script>")
        .page("/", |page: Page| async {
            page.render((), Metadata::default()).await
        })
        .into_router(Url::parse("https://example.test/").unwrap());
    let html = text(fetch(&router, "/", "GET").await).await;
    assert!(!html.contains("</script><script>alert(1)"), "{html}");
    assert!(html.contains(r#"let dev="\u003c/script>"#), "{html}");
}

#[test]
#[should_panic(expected = "GET /_rustjx/dev")]
fn reserved_dev_endpoint_is_diagnosed_during_registration() {
    App::new("en", NEW)
        .with_dev_generation("session-1")
        .api("/_rustjx/dev", get(|| async {}));
}

#[tokio::test]
async fn application_can_serve_brand_assets() {
    let app = App::new("en", OLD)
        .api("/assets/rustjx-logo.svg", get(|| async { "logo" }))
        .into_router(Url::parse("https://example.test/").unwrap());
    assert_eq!(
        text(fetch(&app, "/assets/rustjx-logo.svg", "GET").await).await,
        "logo"
    );
}

#[tokio::test]
async fn nested_document_uses_the_mounted_assets_and_events() {
    let old = router(OLD, NEW);
    let parent = Router::new().nest("/teams/{tenant}/blog", old);
    let html = text(fetch(&parent, "/teams/demo/blog", "GET").await).await;
    assert!(html.contains(r#""mount":"/teams/demo/blog""#));
    for (attr, expected) in [
        ("defer src=", OLD.client),
        ("stylesheet\" href=", OLD.styles),
    ] {
        let path = html
            .split_once(attr)
            .unwrap()
            .1
            .trim_start_matches('"')
            .split('"')
            .next()
            .unwrap();
        assert!(path.starts_with("/teams/demo/blog/assets/"));
        assert_eq!(text(fetch(&parent, path, "GET").await).await, expected);
    }
    assert_eq!(
        fetch(&parent, "/teams/demo/blog/_rustjx/revalidation", "GET")
            .await
            .status(),
        StatusCode::OK
    );
    let redirect = fetch(&parent, "/teams/demo/blog/assets/icon", "GET").await;
    assert_eq!(
        redirect.headers()[header::LOCATION],
        "/teams/demo/blog/application"
    );
}

#[tokio::test]
async fn page_identity_is_stable_across_replicas_and_reuse_requires_opt_in() {
    use serde_json::Value;
    let data = |assets, schema, public| async move {
        let app = App::new("en", assets)
            .schema_version(schema)
            .client_cache(std::time::Duration::from_secs(60))
            .page("/", move |page: Page| async move {
                let page = if public {
                    page.session_independent()
                } else {
                    page
                };
                page.render((), Metadata::default()).await
            })
            .into_router(Url::parse("https://example.test").unwrap());
        let res = app
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header(header::ACCEPT, "application/vnd.rustjx.page+json")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        serde_json::from_str::<Value>(&text(res).await).unwrap()
    };
    let a = data(OLD, "1", false).await;
    let b = data(OLD, "1", true).await;
    assert_eq!(a["sessionIndependent"], false);
    assert_eq!(a["cacheSeconds"], 0);
    assert_eq!(b["sessionIndependent"], true);
    assert_eq!(b["cacheSeconds"], 60);
    assert_eq!(a["buildId"], b["buildId"]);
    assert_ne!(a["revalidation"]["cursor"], b["revalidation"]["cursor"]);
    assert_ne!(a["buildId"], data(NEW, "1", true).await["buildId"]);
    assert_ne!(a["buildId"], data(OLD, "2", true).await["buildId"]);
}

#[tokio::test]
async fn single_threaded_host_receives_an_embedding_diagnostic() {
    let error = App::new("en", OLD)
        .serve_with_shutdown("127.0.0.1:0", async {})
        .unwrap_err();
    assert!(error.to_string().contains("into_router"));
}

#[tokio::test]
async fn file_pages_use_the_same_route_and_props_for_html_and_navigation() {
    let assets = Assets {
        server: "globalThis.rustjxRender = page => page.view === '#not-found' ? 'missing' : JSON.stringify(page.props.params)",
        pages: &["/", "/blog/{slug}"],
        ..OLD
    };
    let router = App::new("en", assets)
        .file_page("/")
        .file_page("/blog/{slug}")
        .into_router(Url::parse("https://example.test/").unwrap());
    for (url, route, params) in [
        ("/", "/", serde_json::json!({})),
        (
            "/blog/hello%20world?preview=1",
            "/blog/{slug}",
            serde_json::json!({"slug": "hello world"}),
        ),
    ] {
        let html = fetch(&router, url, "GET").await;
        assert_eq!(html.status(), StatusCode::OK);
        assert!(
            text(html)
                .await
                .contains(&format!("<div id=\"root\">{params}</div>"))
        );
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(url)
                    .header(header::ACCEPT, "application/vnd.rustjx.page+json")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let page: serde_json::Value = serde_json::from_str(&text(response).await).unwrap();
        assert_eq!(page["view"], route);
        assert_eq!(page["props"]["params"], params);
    }
    assert_eq!(
        fetch(&router, "/missing", "GET").await.status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn server_only_pages_skip_hydration_and_page_data() {
    let assets = Assets {
        server: "globalThis.rustjxRender = p => p.view",
        pages: &["/article", "/live", "/gone"],
        ..OLD
    };
    let router = App::new("en", assets)
        .page("/article", |page: Page| async move {
            page.server_only()
                .meta_name("description", "kept")
                .render((), Metadata::title("Article"))
                .await
        })
        .page("/live", |page: Page| async move {
            page.render((), Metadata::default()).await
        })
        .page("/gone", |page: Page| async move {
            page.server_only().not_found().await
        })
        .into_router(Url::parse("https://example.test/").unwrap());

    let navigate = |path: &'static str| {
        router.clone().oneshot(
            Request::builder()
                .uri(path)
                .header(header::ACCEPT, "application/vnd.rustjx.page+json")
                .body(Body::empty())
                .unwrap(),
        )
    };

    let article = fetch(&router, "/article", "GET").await;
    assert_eq!(article.status(), StatusCode::OK);
    let html = text(article).await;
    assert!(
        html.contains(r#"<div id="root">/article</div></body>"#),
        "{html}"
    );
    assert!(
        html.contains(r#"name="description" content="kept""#),
        "{html}"
    );
    assert!(html.contains(r#"<link rel="stylesheet""#), "{html}");
    assert!(!html.contains(r#"id="props""#), "{html}");
    assert!(!html.contains("<script defer"), "{html}");

    let gone = fetch(&router, "/gone", "GET").await;
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);
    let html = text(gone).await;
    assert!(
        html.contains(r#"name="robots" content="noindex""#),
        "{html}"
    );
    assert!(!html.contains(r#"id="props""#), "{html}");
    assert!(!html.contains("<script defer"), "{html}");

    // Pages that do not opt in still hydrate.
    let live = text(fetch(&router, "/live", "GET").await).await;
    assert!(
        live.contains(r#"<script type="application/json" id="props">"#),
        "{live}"
    );
    assert!(live.contains("<script defer src="), "{live}");
    let live = navigate("/live").await.unwrap();
    assert_eq!(live.status(), StatusCode::OK);
    assert_eq!(
        live.headers()[header::CONTENT_TYPE],
        "application/vnd.rustjx.page+json"
    );

    for path in ["/article", "/gone"] {
        let res = navigate(path).await.unwrap();
        assert_eq!(res.status(), StatusCode::NO_CONTENT, "{path}");
        assert!(res.headers().get(header::CONTENT_TYPE).is_none(), "{path}");
        assert_eq!(res.headers()[header::VARY], "Accept", "{path}");
        assert_eq!(res.headers()[header::CACHE_CONTROL], "private", "{path}");
        assert_eq!(text(res).await, "", "{path}");
    }
}

#[tokio::test]
async fn loaders_set_the_document_language() {
    use serde_json::Value;

    let assets = Assets {
        server: "globalThis.rustjxRender = p => p.view",
        pages: &["/greeting", "/{locale}/greeting"],
        ..OLD
    };
    let greeting = |page: Page| async move {
        let page = page.lang("ru\"><script>");
        let language = page.locale().to_owned();
        page.render(language, Metadata::default()).await
    };
    let router = App::new("en", assets)
        .page("/greeting", greeting)
        .page("/{locale}/greeting", greeting)
        .supported_locales(["tr"])
        .into_router(Url::parse("https://example.test/").unwrap());
    for url in ["/greeting", "/tr/greeting"] {
        let html = text(fetch(&router, url, "GET").await).await;
        assert!(
            html.starts_with("<!doctype html><html lang=\"ru&quot;&gt;&lt;script&gt;\">"),
            "{url}: {html}"
        );
        let res = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(url)
                    .header(header::ACCEPT, "application/vnd.rustjx.page+json")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let page: Value = serde_json::from_str(&text(res).await).unwrap();
        assert_eq!(page["lang"], "ru\"><script>");
        assert_eq!(page["props"], "ru\"><script>");
    }
}

#[tokio::test]
async fn localized_pages_validate_before_loading_and_share_their_document_language() {
    use serde_json::Value;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let assets = Assets {
        server: "globalThis.rustjxRender = p => p.view",
        pages: &["/", "/{locale}/about", "/library/{locale}/{slug}"],
        ..OLD
    };
    let loads = Arc::new(AtomicUsize::new(0));
    let calls = loads.clone();
    let pages = App::new("en", assets)
        .file_page("/")
        .file_page("/{locale}/about")
        .page(
            "/library/{locale}/{slug}",
            move |page: Page,
                  axum::extract::Path(params): axum::extract::Path<
                std::collections::BTreeMap<String, String>,
            >| {
                calls.fetch_add(1, Ordering::SeqCst);
                async move {
                    if params["slug"] == "missing" {
                        return page.not_found().await;
                    }
                    let language = page.locale().to_owned();
                    page.render(language, Metadata::default()).await
                }
            },
        )
        .supported_locales(["tr", "pt-BR"])
        .into_router(Url::parse("https://example.test/").unwrap());
    let router = Router::new().nest("/site", pages);
    for (url, lang, status, view) in [
        ("/site", "en", 200, "/"),
        ("/site/en/about", "en", 200, "/{locale}/about"),
        ("/site/tr/about", "tr", 200, "/{locale}/about"),
        ("/site/fr/about", "en", 404, "#not-found"),
        (
            "/site/library/pt-BR/book",
            "pt-BR",
            200,
            "/library/{locale}/{slug}",
        ),
        ("/site/library/%74r/missing", "tr", 404, "#not-found"),
        ("/site/library/fr/book", "en", 404, "#not-found"),
    ] {
        let html = fetch(&router, url, "GET").await;
        assert_eq!(html.status().as_u16(), status, "{url}");
        assert!(
            text(html)
                .await
                .contains(&format!("<html lang=\"{lang}\">"))
        );
        let res = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(url)
                    .header(header::ACCEPT, "application/vnd.rustjx.page+json")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status().as_u16(), status);
        let page: Value = serde_json::from_str(&text(res).await).unwrap();
        assert_eq!(page["lang"], lang);
        assert_eq!(page["view"], view);
        if view == "/{locale}/about" {
            assert_eq!(page["props"]["params"]["locale"], lang);
        }
        if view == "/library/{locale}/{slug}" {
            assert_eq!(page["props"], lang);
        }
    }
    assert_eq!(loads.load(Ordering::SeqCst), 4);
}
