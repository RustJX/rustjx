use std::collections::BTreeMap;

use axum::{
    extract::{Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use sha2::{Digest, Sha256};

use crate::{Assets, Site};

pub(crate) const VERSIONED: &str = "/assets/rustjx-v1-{name}";
pub(crate) const CLIENT: &str = "/assets/client.js";
pub(crate) const STYLES: &str = "/assets/style.css";
pub(crate) const EVENTS: &str = "/_rustjx/revalidation";

pub(crate) fn versioned_path(path: &str) -> bool {
    path.strip_prefix("/assets/rustjx-v1-")
        .is_some_and(|name| !name.is_empty() && !name.contains('/'))
}

#[derive(Default)]
pub(crate) struct ClientAssets {
    files: BTreeMap<String, (&'static str, &'static str)>,
    pub(crate) script: String,
    pub(crate) stylesheet: String,
}

impl ClientAssets {
    pub(crate) fn new(assets: Assets) -> Self {
        let mut files = Self::default();
        (files.script, files.stylesheet) = files.insert(assets);
        files
    }

    pub(crate) fn insert(&mut self, assets: Assets) -> (String, String) {
        let mut add = |content: &'static str, extension: &str, media| {
            let name = format!("{:x}.{extension}", Sha256::digest(content.as_bytes()));
            let path = format!("/assets/rustjx-v1-{name}");
            self.files.insert(name, (content, media));
            path
        };
        (
            add(assets.client, "js", "text/javascript; charset=utf-8"),
            add(assets.styles, "css", "text/css; charset=utf-8"),
        )
    }
}

pub(crate) async fn versioned(State(site): State<Site>, Path(name): Path<String>) -> Response {
    match site.client_assets().files.get(&name) {
        Some(&(content, media)) => (
            [
                (header::CONTENT_TYPE, media),
                (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
            ],
            content,
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, [(header::CACHE_CONTROL, "no-store")]).into_response(),
    }
}
