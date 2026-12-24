use std::collections::{BTreeMap, HashMap};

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
pub(crate) const DEV: &str = "/_rustjx/dev";

pub(crate) fn versioned_path(path: &str) -> bool {
    path.strip_prefix("/assets/rustjx-v1-")
        .is_some_and(|name| !name.is_empty() && !name.contains('/'))
}

impl Assets {
    pub(crate) fn compatibility_id<'a>(
        self,
        schema_version: &'a str,
        default_locale: &'a str,
        supported_locales: impl IntoIterator<Item = &'a str>,
    ) -> String {
        let mut hash = Sha256::new();
        for part in [
            self.server,
            self.client,
            self.styles,
            schema_version,
            default_locale,
        ]
        .into_iter()
        .chain(
            supported_locales
                .into_iter()
                .filter(|tag| *tag != default_locale),
        ) {
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part.as_bytes());
        }
        format!("{:x}", hash.finalize())
    }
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

pub(crate) async fn versioned(
    State(site): State<Site>,
    Path(params): Path<HashMap<String, String>>,
) -> Response {
    match params
        .get("name")
        .and_then(|name| site.client_assets().files.get(name))
    {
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

pub(crate) async fn dev(State(site): State<Site>) -> Response {
    match site.dev_generation() {
        Some(generation) => (
            [
                (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            generation.to_owned(),
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, [(header::CACHE_CONTROL, "no-store")]).into_response(),
    }
}
