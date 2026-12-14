use super::{
    Handler,
    runtime::{BODY_LIMIT, header_bytes, header_string},
};
use axum::{
    body::{Body, to_bytes},
    extract::Request,
    http::{HeaderName, HeaderValue, StatusCode},
    response::Response,
    routing::{MethodRouter, any},
};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashSet;
use url::Url;

#[derive(Deserialize)]
struct Output {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn connection_fields<'a>(values: impl Iterator<Item = &'a str>) -> HashSet<String> {
    values
        .flat_map(|value| value.split(','))
        .map(|name| name.trim().to_ascii_lowercase())
        .filter(|name| !name.is_empty())
        .collect()
}

fn transport_header(name: &str, nominated: &HashSet<String>) -> bool {
    if nominated.contains(name) {
        return true;
    }
    matches!(
        name,
        "connection"
            | "content-length"
            | "transfer-encoding"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "proxy-connection"
            | "te"
            | "trailer"
            | "upgrade"
    )
}

// The URL parser removes these segments after Axum has already matched the route.
fn dot_segment(segment: &str) -> bool {
    matches!(segment.len(), 1..=6)
        && matches!(
            percent_encoding::percent_decode_str(segment)
                .collect::<Vec<_>>()
                .as_slice(),
            b"." | b".."
        )
}

impl Handler {
    /// Mount with App::api. The configured origin must match the public site URL.
    pub fn routes(self, origin: &str) -> Result<MethodRouter<crate::Site>, &'static str> {
        let url = Url::parse(origin).map_err(|_| "invalid handler origin")?;
        if !matches!(url.scheme(), "http" | "https") || url.origin().ascii_serialization() != origin
        {
            return Err("expected a canonical HTTP(S) origin");
        }
        let origin = origin.to_owned();
        Ok(any(move |req: Request| {
            let handler = self.clone();
            let origin = origin.clone();
            async move { handler.respond(&origin, req).await }
        }))
    }

    async fn respond(&self, origin: &str, req: Request) -> Result<Response, StatusCode> {
        let bad = StatusCode::BAD_REQUEST;
        let error = StatusCode::INTERNAL_SERVER_ERROR;
        // Apply backpressure before buffering or expanding bytes into JSON.
        let permit = self
            .reserve()
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let (parts, body) = req.into_parts();
        let path = parts.uri.path_and_query().ok_or(bad)?.as_str();
        if !path.starts_with('/')
            || path.starts_with("//")
            || parts.uri.path().contains('\\')
            || parts.uri.path().split('/').any(dot_segment)
            || matches!(
                parts.method.as_str().to_ascii_uppercase().as_str(),
                "CONNECT" | "TRACE" | "TRACK"
            )
        {
            return Err(bad);
        }
        let nominated = connection_fields(
            parts
                .headers
                .get_all("connection")
                .iter()
                .map(|value| value.to_str())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| bad)?
                .into_iter(),
        );
        let mut headers = Vec::new();
        let mut cookies = Vec::new();
        for (name, value) in &parts.headers {
            let key = name.as_str();
            if transport_header(key, &nominated)
                || key.starts_with("x-forwarded-")
                || matches!(
                    key,
                    "forwarded" | "host" | "x-real-ip" | "cf-connecting-ip" | "true-client-ip"
                )
            {
                continue;
            }
            let value = header_string(value.as_bytes());
            if key == "cookie" {
                cookies.push(value);
            } else {
                headers.push((key, value));
            }
        }
        if !cookies.is_empty() {
            headers.push(("cookie", cookies.join("; ")));
        }
        headers.push(("host", origin.split_once("://").ok_or(error)?.1.to_owned()));
        let body = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            to_bytes(body, BODY_LIMIT),
        )
        .await
        .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
        .map_err(|err| {
            if std::error::Error::source(&err)
                .is_some_and(|cause| cause.is::<http_body_util::LengthLimitError>())
            {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                bad
            }
        })?;
        let input = json!({"url":format!("{origin}{path}"),"method":parts.method.as_str(),
            "headers":headers,"body":(!body.is_empty()).then_some(body.as_ref())});
        let result = self
            .run_reserved(input, permit)
            .await
            .map_err(|e| match e {
                "handler deadline" => StatusCode::GATEWAY_TIMEOUT,
                _ => error,
            })?;
        let out: Output = serde_json::from_value(result).map_err(|_| error)?;
        if out.body.len() > BODY_LIMIT {
            return Err(error);
        }
        let head = parts.method == axum::http::Method::HEAD;
        let representation_length = out.status == 304 || (head && !matches!(out.status, 204 | 205));
        let body = if matches!(out.status, 204 | 304) || (head && out.body.is_empty()) {
            // An exact size hint would make Axum insert Content-Length: 0 even
            // when the size of the selected representation is unknown.
            Body::from_stream(futures_util::stream::empty::<
                Result<axum::body::Bytes, std::convert::Infallible>,
            >())
        } else {
            Body::from(out.body)
        };
        let mut response = Response::new(body);
        *response.status_mut() = StatusCode::from_u16(out.status).map_err(|_| error)?;
        let nominated = connection_fields(
            out.headers
                .iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case("connection"))
                .map(|(_, v)| v.as_str()),
        );
        for (name, value) in out.headers {
            let key = HeaderName::try_from(name).map_err(|_| error)?;
            // HEAD and 304 can report the size of the selected representation.
            if key == "content-length"
                && representation_length
                && !nominated.contains("content-length")
            {
                if !value.is_empty()
                    && value.bytes().all(|b| b.is_ascii_digit())
                    && let Ok(length) = value.parse::<u64>()
                {
                    response
                        .headers_mut()
                        .insert(key, HeaderValue::from(length));
                }
            } else if !transport_header(key.as_str(), &nominated) {
                response.headers_mut().append(
                    key,
                    HeaderValue::try_from(header_bytes(&value).ok_or(error)?).map_err(|_| error)?,
                );
            }
        }
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, Assets};
    use tower::ServiceExt;
    pub(super) fn router(handler: Handler) -> axum::Router {
        let origin = "http://localhost:3000";
        App::new(
            "en",
            Assets {
                server: "",
                client: "",
                styles: "",
                pages: &[],
            },
        )
        .api("/api/auth/{*path}", handler.routes(origin).unwrap())
        .into_router(Url::parse(origin).unwrap())
    }
    #[tokio::test]
    async fn forwards_end_to_end_bytes_and_joins_request_cookies() {
        let handler = Handler::new(r#"const RustJXHandler={default:r=>{
            const h = r.headers;
            return Response.json([r.method,h.get("cookie"),h.get("x-one"),h.get("x-two")],
                {headers:[["x-opaque",h.get("x-opaque")],["x-local","skip"],
                          ["connection","keep-alive, X-LoCal"],["set-cookie","a=1"],["set-cookie","b=2"]]});
        }}"#, json!({})).unwrap();
        let req = Request::builder()
            .method("Example")
            .uri("/api/auth/check")
            .header("cookie", "a=1")
            .header("cookie", "b=2")
            .header("connection", "x-one")
            .header("connection", "close, X-TWO")
            .header("x-one", "skip")
            .header("x-two", "skip")
            .header("x-opaque", &b"\xa0\xe9\xff"[..])
            .body(Body::empty())
            .unwrap();
        let res = router(handler).oneshot(req).await.unwrap();
        assert_eq!(res.status(), 200);
        assert_eq!(res.headers()["x-opaque"].as_bytes(), b"\xa0\xe9\xff");
        assert!(!res.headers().contains_key("x-local"));
        assert_eq!(res.headers().get_all("set-cookie").iter().count(), 2);
        assert_eq!(
            to_bytes(res.into_body(), 1024).await.unwrap(),
            r#"["Example","a=1; b=2",null,null]"#
        );
    }

    #[tokio::test]
    async fn reject_normalized_dot_paths_and_preserve_304_metadata() {
        let handler = Handler::new(
            r#"const RustJXHandler={default:r=>{
            const headers = {"content-length":"123"};
            if (r.url.endsWith("/hop")) headers.connection = "Content-Length";
            return new Response(null,{status:304,headers});
        }}"#,
            json!({}),
        )
        .unwrap();
        let app = router(handler);
        let get = |suffix: &str| {
            app.clone().oneshot(
                Request::get(format!("/api/auth/{suffix}"))
                    .body(Body::empty())
                    .unwrap(),
            )
        };
        for path in [
            "../other",
            "a/./b",
            "a/%2E./b",
            "%2e%2E/other",
            ".%2e/other",
        ] {
            assert_eq!(get(path).await.unwrap().status(), 400, "{path}");
        }
        let res = get("a.b?next=/../").await.unwrap();
        assert_eq!(res.status(), 304);
        assert_eq!(res.headers()["content-length"], "123");
        assert!(to_bytes(res.into_body(), 1).await.unwrap().is_empty());
        assert!(
            !get("hop")
                .await
                .unwrap()
                .headers()
                .contains_key("content-length")
        );
    }

    #[tokio::test]
    async fn head_and_no_content_have_distinct_length_rules() {
        let handler = Handler::new(
            r#"const RustJXHandler={default:r=>{
            const headers = {"content-length":"123"};
            if (r.url.endsWith("/hop")) headers.connection = "Content-Length";
            return new Response(null,{status:r.url.endsWith("/empty") ? 204 : 200,headers});
        }}"#,
            json!({}),
        )
        .unwrap();
        let app = router(handler);
        for (method, path, status, length) in [
            ("HEAD", "file", 200, Some("123")),
            ("HEAD", "hop", 200, None),
            ("GET", "empty", 204, None),
            ("HEAD", "empty", 204, None),
        ] {
            let req = Request::builder()
                .method(method)
                .uri(format!("/api/auth/{path}"))
                .body(Body::empty())
                .unwrap();
            let res = app.clone().oneshot(req).await.unwrap();
            assert_eq!(res.status(), status);
            assert_eq!(
                res.headers()
                    .get("content-length")
                    .map(|v| v.to_str().unwrap()),
                length
            );
            assert!(to_bytes(res.into_body(), 1).await.unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn http_adapter() {
        let handler=Handler::new(r#"const RustJXHandler={default:async r=>{
            if(r.url.endsWith("error")) throw Error("private");
            const headers=[["set-cookie","a=1"],["set-cookie","b=2"],["connection","close"]];
            return Response.json([r.url,r.headers.get("host"),r.headers.get("x-forwarded-host"),await r.text()],{status:201,headers});
        }}"#,json!({})).unwrap();
        assert!(handler.clone().routes("https://example.org/path").is_err());
        let app = router(handler);
        let req = Request::post("/api/auth/check?a=b")
            .header("host", "evil.example")
            .header("x-forwarded-host", "evil.example")
            .body(Body::from("hello"))
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), 201);
        assert_eq!(res.headers().get_all("set-cookie").iter().count(), 2);
        assert!(!res.headers().contains_key("connection"));
        assert_eq!(
            to_bytes(res.into_body(), 1024).await.unwrap(),
            r#"["http://localhost:3000/api/auth/check?a=b","localhost:3000",null,"hello"]"#
        );
        let large = Request::post("/api/auth/check")
            .body(Body::from(vec![0; BODY_LIMIT + 1]))
            .unwrap();
        assert_eq!(app.clone().oneshot(large).await.unwrap().status(), 413);
        let stream = futures_util::stream::once(async {
            Err::<axum::body::Bytes, _>(std::io::Error::other("read failed"))
        });
        let broken = Request::post("/api/auth/check")
            .body(Body::from_stream(stream))
            .unwrap();
        assert_eq!(app.clone().oneshot(broken).await.unwrap().status(), 400);
        let failure = app
            .oneshot(Request::get("/api/auth/error").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(failure.status(), 500);
        assert!(
            to_bytes(failure.into_body(), 1024)
                .await
                .unwrap()
                .is_empty()
        );
    }
    #[cfg(feature = "postgres")]
    #[tokio::test]
    #[ignore = "requires a fresh local test database and a bundled Better Auth entry"]
    async fn github_session() {
        use std::{env, fs};
        use tokio_postgres::NoTls;
        let dsn = env::var("RUSTJX_TEST_DATABASE_URL").unwrap();
        let bundle = fs::read_to_string(env::var("RUSTJX_TEST_AUTH_BUNDLE").unwrap()).unwrap();
        let source = format!(
            "{}\n{}",
            include_str!("../../tests/fixtures/github-test.js"),
            bundle
        );
        let handler=Handler::new(source,json!({
        "BASE_URL":"http://localhost:3000","SECRET":"test-only-6ab87fde23a456c7e212-b3a0c1c978",
        "GITHUB_CLIENT_ID":"test","GITHUB_CLIENT_SECRET":"fixture"
    })).unwrap().postgres(&dsn).unwrap();
        let (client, connection) = tokio_postgres::connect(&dsn, NoTls).await.unwrap();
        let driver = tokio::spawn(connection);
        client
            .batch_execute(include_str!("../../tests/fixtures/schema.sql"))
            .await
            .unwrap();
        let app = router(handler);
        let req = Request::post("/api/auth/sign-in/social")
            .header("content-type", "application/json")
            .header("origin", "http://localhost:3000")
            .body(Body::from(
                r#"{"provider":"github","callbackURL":"/dashboard","disableRedirect":true}"#,
            ))
            .unwrap();
        let login = app.clone().oneshot(req).await.unwrap();
        assert_eq!(login.status(), 200);
        let cookies = |res: &Response| {
            res.headers()
                .get_all("set-cookie")
                .iter()
                .map(|v| v.to_str().unwrap().split(';').next().unwrap())
                .collect::<Vec<_>>()
                .join("; ")
        };
        let cookie = cookies(&login);
        assert!(!cookie.is_empty());
        let data: serde_json::Value =
            serde_json::from_slice(&to_bytes(login.into_body(), 8192).await.unwrap()).unwrap();
        let auth = Url::parse(data["url"].as_str().unwrap()).unwrap();
        assert_eq!(auth.origin().ascii_serialization(), "https://github.com");
        let params: std::collections::HashMap<_, _> = auth.query_pairs().collect();
        assert_eq!(params["code_challenge_method"], "S256");
        assert_eq!(
            params["redirect_uri"],
            "http://localhost:3000/api/auth/callback/github"
        );
        let state = &params["state"];
        assert_eq!(
            client
                .query(
                    "select id from verification where value::jsonb->>'oauthState'=$1",
                    &[&state.as_ref()]
                )
                .await
                .unwrap()
                .len(),
            1
        );
        let callback = Request::get(format!(
            "/api/auth/callback/github?code=test-code&state={state}"
        ))
        .header("cookie", cookie)
        .body(Body::empty())
        .unwrap();
        let result = app.clone().oneshot(callback).await.unwrap();
        assert!(
            result.status().is_redirection(),
            "callback {}",
            result.status()
        );
        assert!(
            result.headers()["location"]
                .to_str()
                .unwrap()
                .ends_with("/dashboard"),
            "{:?}",
            result.headers().get("location")
        );
        let session = cookies(&result);
        assert!(session.contains("session_token"));
        let req = Request::get("/api/auth/get-session")
            .header("cookie", session)
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), 200);
        let data: serde_json::Value =
            serde_json::from_slice(&to_bytes(res.into_body(), 8192).await.unwrap()).unwrap();
        assert_eq!(data["user"]["email"], "tester@example.com");
        let anonymous = app
            .oneshot(
                Request::get("/api/auth/get-session")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(anonymous.status(), 200);
        let body = to_bytes(anonymous.into_body(), 8192).await.unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
            serde_json::Value::Null
        );
        drop(client);
        driver.await.unwrap().unwrap();
    }
}
