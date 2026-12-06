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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn built_in_server_can_drain_from_a_tokio_host() {
    let (trigger, shutdown) = tokio::sync::oneshot::channel();
    tokio::spawn(async move { trigger.send(()).unwrap() });
    App::new("en", OLD)
        .serve_async_with_shutdown("127.0.0.1:0", async { shutdown.await.unwrap() })
        .await
        .unwrap();
}

#[tokio::test]
async fn single_threaded_host_receives_an_embedding_diagnostic() {
    let error = App::new("en", OLD)
        .serve_with_shutdown("127.0.0.1:0", async {})
        .unwrap_err();
    assert!(error.to_string().contains("into_router"));
}

#[test]
fn async_server_leaves_the_host_blocking_pool_available_and_stops_on_abort() {
    use std::{future::pending, net::TcpListener, time::Duration};

    let host = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    host.block_on(async {
        let address = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let server = tokio::spawn(
            App::new("en", OLD).serve_async_with_shutdown(address.to_string(), pending()),
        );
        let deadline = Duration::from_secs(5);
        tokio::time::timeout(deadline, async {
            while tokio::net::TcpStream::connect(address).await.is_err() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("server startup timed out");
        let work = tokio::time::timeout(deadline, tokio::task::spawn_blocking(|| 42)).await;
        server.abort();
        assert!(server.await.unwrap_err().is_cancelled());
        tokio::time::timeout(deadline, async {
            while TcpListener::bind(address).is_err() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("aborting the serving task should release the listener");
        assert_eq!(work.unwrap().unwrap(), 42);
    });
}
