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
