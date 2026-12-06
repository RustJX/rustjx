//! On-demand invalidation of data held by client routers of one application.
use std::{
    borrow::Cow,
    collections::hash_map::RandomState,
    convert::Infallible,
    hash::{BuildHasher, Hash, Hasher},
    sync::{Arc, Mutex},
};

use axum::{
    Extension,
    extract::{FromRequestParts, Query},
    http::{HeaderMap, header, request::Parts, uri::PathAndQuery},
    response::{
        IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
};
use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::sync::{Semaphore, broadcast, watch};

use crate::Site;

#[derive(Clone, Debug)]
struct Change {
    revision: u64,
    token: Option<String>,
}

struct Channel {
    hash: RandomState,
    epoch: String,
    revision: Mutex<u64>,
    changes: broadcast::Sender<Change>,
    shutdown: watch::Sender<bool>,
}

/// Cloneable, app-scoped handle. Extract it directly in an Axum handler or
/// obtain it from App::revalidator() before moving the app into serve().
#[derive(Clone)]
pub struct Revalidator(Arc<Channel>);

#[derive(Debug, thiserror::Error)]
#[error("expected a local pathname without query or fragment")]
pub struct InvalidRevalidationPath;

#[derive(Serialize)]
pub(crate) struct PageStamp {
    cursor: String,
    keys: [String; 2],
}

impl Revalidator {
    pub(crate) fn new() -> Self {
        let hash = RandomState::new();
        let epoch = format!("{:016x}", hash.hash_one(()));
        let (changes, _) = broadcast::channel(128);
        Self(Arc::new(Channel {
            hash,
            epoch,
            revision: Mutex::new(0),
            changes,
            shutdown: watch::channel(false).0,
        }))
    }

    fn path_token(&self, path: &str) -> String {
        // Hash each decoded component separately so encoded slashes remain data.
        let mut hash = self.0.hash.build_hasher();
        "path".hash(&mut hash);
        for segment in path.split('/') {
            let bytes: Cow<'_, [u8]> = percent_encoding::percent_decode_str(segment).into();
            bytes.hash(&mut hash);
        }
        format!("p:{:016x}", hash.finish())
    }

    fn route_token(&self, route: &str) -> String {
        format!("p:{:016x}", self.0.hash.hash_one(("route", route)))
    }

    fn cursor(&self, revision: u64) -> String {
        format!("{}-{revision}", self.0.epoch)
    }

    pub(crate) fn stamp(&self, pathname: &str, route: &str) -> PageStamp {
        PageStamp {
            cursor: self.cursor(*self.0.revision.lock().unwrap()),
            keys: [self.path_token(pathname), self.route_token(route)],
        }
    }

    /// Invalidate a concrete pathname (all query variants), or a registered
    /// page pattern such as "/blog/{slug}". Fresh data is loaded on demand.
    pub fn revalidate_path(&self, path: &str) -> Result<(), InvalidRevalidationPath> {
        if !path.starts_with('/')
            || path.starts_with("//")
            || path.contains(['?', '#', '\\'])
            || path.parse::<PathAndQuery>().is_err()
        {
            return Err(InvalidRevalidationPath);
        }
        let is_pattern = path
            .split('/')
            .any(|segment| crate::capture_shape(segment).is_some());
        self.publish(Some(if is_pattern {
            self.route_token(path)
        } else {
            self.path_token(path)
        }));
        Ok(())
    }

    pub fn revalidate_all(&self) {
        self.publish(None);
    }

    /// End existing event streams and reject new subscriptions while the server drains.
    /// Call this from the signal passed to Axum's with_graceful_shutdown.
    pub fn close_streams(&self) {
        self.0.shutdown.send_replace(true);
    }

    fn publish(&self, token: Option<String>) {
        let mut revision = self.0.revision.lock().unwrap();
        *revision += 1;
        let _ = self.0.changes.send(Change {
            revision: *revision,
            token,
        });
    }

    fn subscribe(&self) -> (String, broadcast::Receiver<Change>) {
        let revision = self.0.revision.lock().unwrap();
        (self.cursor(*revision), self.0.changes.subscribe())
    }
}

impl FromRequestParts<Site> for Revalidator {
    type Rejection = Infallible;
    async fn from_request_parts(_: &mut Parts, site: &Site) -> Result<Self, Infallible> {
        Ok(site.revalidator())
    }
}

#[derive(Deserialize)]
pub(crate) struct Subscription {
    since: Option<String>,
}

pub(crate) async fn events(
    cache: Revalidator,
    Extension(slots): Extension<Arc<Semaphore>>,
    Query(query): Query<Subscription>,
    headers: HeaderMap,
) -> Response {
    let mut shutdown = cache.0.shutdown.subscribe();
    if *shutdown.borrow() {
        return axum::http::StatusCode::NO_CONTENT.into_response();
    }
    let Ok(permit) = slots.try_acquire_owned() else {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let (cursor, changes) = cache.subscribe();
    let known = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .or(query.since.as_deref());
    // On reconnect or process restart a missed event may concern any saved page.
    let initial = if known == Some(cursor.as_str()) {
        "ready"
    } else {
        "reset"
    };
    let first = Event::default().id(cursor).data(initial);
    let events = stream::unfold(
        (Some(first), changes, cache),
        |(first, mut rx, cache)| async move {
            let event = if let Some(first) = first {
                first
            } else {
                match rx.recv().await {
                    Ok(change) => Event::default()
                        .id(cache.cursor(change.revision))
                        .data(change.token.as_deref().unwrap_or("reset")),
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let (cursor, receiver) = cache.subscribe();
                        rx = receiver;
                        Event::default().id(cursor).data("reset")
                    }
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
            };
            Some((Ok::<_, Infallible>(event), (None, rx, cache)))
        },
    );
    (
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::HeaderName::from_static("x-accel-buffering"), "no"),
        ],
        Sse::new(events.take_until(async move {
            let _permit = permit;
            let _ = shutdown.wait_for(|closed| *closed).await;
        }))
        .keep_alive(KeepAlive::default()),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shutdown_finishes_an_idle_response_and_refuses_new_streams() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let cache = Revalidator::new();
            let subscribe = || {
                events(
                    cache.clone(),
                    Extension(Arc::new(Semaphore::new(1))),
                    Query(Subscription { since: None }),
                    HeaderMap::new(),
                )
            };
            let mut body = subscribe().await.into_body().into_data_stream();
            assert!(body.next().await.is_some());
            cache.close_streams();
            assert!(
                tokio::time::timeout(std::time::Duration::from_secs(1), body.next())
                    .await
                    .unwrap()
                    .is_none()
            );
            assert_eq!(
                subscribe().await.status(),
                axum::http::StatusCode::NO_CONTENT
            );
        });
    }

    #[test]
    fn literal_and_escaped_spellings_share_only_their_own_invalidation() {
        let cache = Revalidator::new();
        let literal = cache.stamp("/blog/%66irst", "/blog/{slug}");
        let (_, mut changes) = cache.subscribe();
        cache.revalidate_path("/blog/first").unwrap();
        assert_eq!(
            changes.try_recv().unwrap().token.as_ref(),
            Some(&literal.keys[0])
        );
        assert_ne!(cache.path_token("/a%2fb"), cache.path_token("/a/b"));
        assert_eq!(cache.path_token("/a%2fb"), cache.path_token("/a%2Fb"));
        assert_ne!(cache.path_token("/blog/%7Bslug%7D"), literal.keys[1]);
        assert_ne!(cache.path_token("/blog/%2566irst"), literal.keys[0]);
    }

    #[test]
    fn unnamed_braces_invalidate_concrete_paths() {
        let cache = Revalidator::new();
        let (_, mut changes) = cache.subscribe();
        for (literal, encoded) in [("/{}", "/%7B%7D"), ("/{*}", "/%7B*%7D")] {
            let page = cache.stamp(encoded, "/{slug}");
            for path in [literal, encoded] {
                cache.revalidate_path(path).unwrap();
                assert_eq!(
                    changes.try_recv().unwrap().token.as_ref(),
                    Some(&page.keys[0])
                );
            }
        }
        let page = cache.stamp("/a/b", "/{*rest}");
        cache.revalidate_path("/{*rest}").unwrap();
        assert_eq!(
            changes.try_recv().unwrap().token.as_ref(),
            Some(&page.keys[1])
        );
    }

    #[test]
    fn path_and_route_patterns_match_only_their_own_keys() {
        let cache = Revalidator::new();
        let first = cache.stamp("/blog/first", "/blog/{slug}");
        let other = cache.stamp("/blog/second", "/blog/{slug}");
        let (initial, mut changes) = cache.subscribe();
        assert_eq!(initial, first.cursor);
        cache.revalidate_path("/blog/first").unwrap();
        cache.revalidate_path("/blog/{slug}").unwrap();
        cache.revalidate_all();
        let path = changes.try_recv().unwrap().token.unwrap();
        assert!(first.keys.contains(&path));
        assert!(!other.keys.contains(&path));
        let pattern = changes.try_recv().unwrap().token.unwrap();
        assert!(first.keys.contains(&pattern) && other.keys.contains(&pattern));
        assert!(changes.try_recv().unwrap().token.is_none());
        assert_ne!(cache.stamp("/blog/first", "/blog/{slug}").cursor, initial);
        assert!(cache.revalidate_path("https://example.com").is_err());
    }
}
