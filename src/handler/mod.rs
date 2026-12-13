//! Experimental primitives for trusted server code. SSR never installs these globals.
mod clone;
mod crypto;
#[cfg(feature = "node-handlers")]
mod node;
#[cfg(feature = "postgres")]
mod postgres;
const NODE_MARKER: &str = "// rustjx:runtime=nodejs\n";
mod routes;
mod runtime;
mod web;
pub use runtime::Handler;

fn eval<'s>(scope: &mut v8::PinScope<'s, '_>, source: &str) -> Option<v8::Local<'s, v8::Value>> {
    let source = v8::String::new(scope, source)?;
    v8::Script::compile(scope, source, None)?.run(scope)
}

/// Install the buffered Web API subset in the current, fresh V8 context.
/// The caller owns the isolate and must discard the context if installation fails.
pub fn install_web(scope: &mut v8::PinScope) -> Result<(), &'static str> {
    let global = scope.get_current_context().global(scope);
    let name = v8::String::new(scope, "__rjxConvert").ok_or("missing binding name")?;
    let function = v8::Function::new(scope, web::callback).ok_or("missing web bindings")?;
    if global.set(scope, name.into(), function.into()) != Some(true) {
        return Err("cannot install binding");
    }
    let key = v8::String::new(scope, "structuredClone").ok_or("missing clone binding")?;
    let clone =
        v8::Function::new(scope, clone::structured_clone).ok_or("missing clone callback")?;
    if global.set(scope, key.into(), clone.into()) != Some(true) {
        return Err("cannot install structuredClone");
    }
    eval(scope, include_str!("crypto.js")).ok_or("cannot install Web Crypto")?;
    eval(scope, include_str!("web.js")).ok_or("cannot install Web APIs")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn buffered_web_apis_keep_set_cookie_separate() {
        let mut isolate = crate::v8_renderer::handler_isolate();
        v8::scope!(let scope,&mut isolate);
        let context = v8::Context::new(scope, Default::default());
        let scope = &mut v8::ContextScope::new(scope, context);
        install_web(scope).unwrap();
        let value = eval(scope,r#"
          const src = {date:new Date(42), bytes:new Uint8Array([9])};
          src.self = src;
          const copy = structuredClone(src);
          if (copy === src || copy.self !== copy || copy.date.getTime() !== 42 ||
              copy.bytes === src.bytes || copy.bytes[0] !== 9) throw Error("clone failed");
          let rejected = false;
          try { new TextDecoder("utf-8",{fatal:true}).decode(new Uint8Array([255])); }
          catch { rejected = true; }
          if (!rejected) throw Error("invalid UTF-8 accepted");
          const u = new URL("../c?x=1", "https://example.com/a/b");
          u.searchParams.append("x","a b");
          const r = Response.json({ok:true},{headers:[["Set-Cookie","one=1"],["set-cookie","two=2"]]});
          let invalid = false;
          try { r.headers.append("foo", "a\r\nb"); } catch { invalid = true; }
          [new Request(u).url, new Headers(r.headers).getSetCookie().length, invalid,
           new TextDecoder().decode(new TextEncoder().encode("世界")),atob(btoa("ok"))].join("|")
        "#).unwrap();
        assert_eq!(
            value.to_rust_string_lossy(scope),
            "https://example.com/c?x=1&x=a+b|2|true|世界|ok"
        );
    }
    #[test]
    fn page_renderers_remain_separate() {
        assert_eq!(
            crate::render("globalThis.rustjxRender = () => typeof Request", &())
                .unwrap()
                .html,
            "undefined"
        );
    }
}
