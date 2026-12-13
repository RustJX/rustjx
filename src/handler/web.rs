//! Buffered Fetch primitives for a trusted V8 context. Never installed in page renderers.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use url::Url;

fn convert(op: &str, data: Value) -> Option<Value> {
    let get = |i: usize| data.get(i)?.as_str();
    Some(match op {
        "crypto" => return super::crypto::apply(data),
        "url" => {
            let mut url = if let Some(base) = get(1) {
                Url::parse(base).ok()?.join(get(0)?).ok()?
            } else {
                Url::parse(get(0)?).ok()?
            };
            if let Some(field) = get(2) {
                let value = get(3)?;
                match field {
                    "pathname" => url.set_path(value),
                    "search" => url.set_query(
                        (!value.is_empty()).then(|| value.strip_prefix('?').unwrap_or(value)),
                    ),
                    "hash" => url.set_fragment(
                        (!value.is_empty()).then(|| value.strip_prefix('#').unwrap_or(value)),
                    ),
                    _ => return None,
                }
            }
            json!({
                "href":url.as_str(),"protocol":format!("{}:",url.scheme()),"origin":url.origin().ascii_serialization(),
                "host":&url[url::Position::BeforeHost..url::Position::AfterPort],
                "hostname":url.host_str().unwrap_or_default(),"port":url.port().map(|n| n.to_string()).unwrap_or_default(),
                "username":url.username(),"password":url.password().unwrap_or_default(),
                "pathname":url.path(),"search":url.query().filter(|q|!q.is_empty()).map(|q|format!("?{q}")).unwrap_or_default(),
                "hash":url.fragment().filter(|s|!s.is_empty()).map(|s| format!("#{s}")).unwrap_or_default()
            })
        }
        "params" => {
            json!(url::form_urlencoded::parse(data.as_str()?.as_bytes()).collect::<Vec<_>>())
        }
        "query" => {
            let pairs: Vec<(String, String)> = serde_json::from_value(data).ok()?;
            json!(
                url::form_urlencoded::Serializer::new(String::new())
                    .extend_pairs(pairs)
                    .finish()
            )
        }
        "encode" => json!(data.as_str()?.as_bytes()),
        "strictDecode" => json!(String::from_utf8(serde_json::from_value(data).ok()?).ok()?),
        "decode" => json!(String::from_utf8_lossy(
            &serde_json::from_value::<Vec<u8>>(data).ok()?
        )),
        "btoa" => json!(STANDARD.encode(serde_json::from_value::<Vec<u8>>(data).ok()?)),
        "atob" => json!(STANDARD.decode(data.as_str()?).ok()?),
        _ => return None,
    })
}

pub(super) fn callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let op = args.get(0).to_rust_string_lossy(scope);
    let input = args.get(1).to_rust_string_lossy(scope);
    if let Some(result) = serde_json::from_str(&input)
        .ok()
        .and_then(|v| convert(&op, v))
        && let Some(s) = v8::String::new(scope, &result.to_string())
    {
        rv.set(s.into());
    }
}
