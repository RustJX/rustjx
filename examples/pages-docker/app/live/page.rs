use axum::response::Response;
use rustjx::{Metadata, Page};
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) async fn load(page: Page) -> Response {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch")
        .as_millis();
    page.render(
        json!({ "renderedAt": format!("{millis} ms since epoch") }),
        Metadata::title("Live SSR"),
    )
    .await
}
