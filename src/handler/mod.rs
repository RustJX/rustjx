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
          const copy = structuredClone(src, undefined);
          if (structuredClone(42) !== 42) throw Error("clone without options");
          for (const opts of [{},null,{transfer:[]},{transfer:new Set()}]) {
            if (structuredClone(src,opts).bytes[0] !== 9) throw Error("empty clone options");
          }
          let transferred = false;
          try { structuredClone(src,{transfer:[src.bytes.buffer]}); }
          catch (e) { transferred = e instanceof TypeError; }
          if (!transferred || src.bytes[0] !== 9) throw Error("unsupported transfer");
          if (copy === src || copy.self !== copy || copy.date.getTime() !== 42 ||
              copy.bytes === src.bytes || copy.bytes[0] !== 9) throw Error("clone failed");
          const fatal = new TextDecoder("utf-8",{fatal:true});
          if (Reflect.set(fatal, "fatal", false) || !fatal.fatal) throw Error("writable fatal");
          if (fatal.decode(new Uint8Array([65])) !== "A") throw Error("valid UTF-8 rejected");
          let rejected = false;
          try { fatal.decode(new Uint8Array([255])); }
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
    fn buffered_web_mutations() {
        let mut isolate = crate::v8_renderer::handler_isolate();
        v8::scope!(let scope,&mut isolate);
        let context = v8::Context::new(scope, Default::default());
        let scope = &mut v8::ContextScope::new(scope, context);
        install_web(scope).unwrap();
        eval(scope, r#"
          const u = new URL("http://x.test/?old");
          const params = u.searchParams;
          u.protocol = "https:"; u.host = "a.test:8080"; u.hostname = "b.test";
          u.username = "user"; u.password = "pass";
          if (u.host !== "b.test:8080") throw Error("host");
          u.port = "9000"; u.search = "?a=1"; u.pathname = "/b";
          params.append("b","2");
          if (params !== u.searchParams || u.href !== "https://user:pass@b.test:9000/b?a=1&b=2") throw Error("url");
          const h = new Headers([["set-cookie","a"],["set-cookie","b"]]);
          function rejects(fn) {
            try { fn(); } catch(e) { if (e instanceof TypeError) return; }
            throw Error("missing TypeError");
          }
          rejects(() => h.set("set-cookie","a\nb"));
          if (h.getSetCookie().join() !== "a,b") throw Error("cookies");
          rejects(() => Response.json(undefined));
          Response.json(null);
          if (atob("YR==") !== "a" || atob("YR") !== "a") throw Error("base64");
          rejects(() => atob("Y==="));
          const req = new Request("https://x.test",{method:"Custom"});
          if (req.clone().method !== "Custom" || new Request(req,{method:"post"}).method !== "POST") throw Error("method");
          if (new Headers({x:" \xa0ok\xa0\t"}).get("x") !== "\xa0ok\xa0") throw Error("opaque byte");
          for (const method of ["", "bad method", "trace", "Track", "CONNECT", "K"]) {
            rejects(() => new Request(req,{method}));
          }
          rejects(() => h.set("K", "bad"));
          u.search = "?tag=red&tag=blue&tag=red";
          params.delete("tag","red");
          if (u.search !== "?tag=blue" || params.has("tag","red")) throw Error("selective delete");
          params.delete("tag",undefined);
          if (u.search) throw Error("delete all");
          u.search = "?a=1&b=2";
          rejects(() => params.set("a", Object.create(null)));
          if (params.get("a") !== "1" || u.search !== "?a=1&b=2") throw Error("non-atomic set");
          const it = params.keys();
          if (it.next().value !== "a") throw Error("key");
          params.delete("b");
          if (!it.next().done) throw Error("stale iterator");
          params.append("b","2");
          const seen = [];
          params.forEach((v,k) => { seen.push(k); params.delete("b"); });
          if (seen.join() !== "a") throw Error("stale forEach");
          const original = new Request(req,{method:"POST",body:"x"});
          const copyBody = original.clone();
          new Request(original,{body:"y"});
          rejects(() => new Request(original,{method:"GET"}));
          if (original.bodyUsed) throw Error("early transfer");
          const moved = new Request(original);
          if (!original.bodyUsed || copyBody.bodyUsed || moved.bodyUsed) throw Error("transfer");
          rejects(() => original.clone());
          rejects(() => new Request(original));
          let texts;
          Promise.all([copyBody.text(),moved.text(),original.text().catch(()=>"used")])
            .then(v => texts = v.join(","));
          let bom = "";
          new Response("\ufeffa=kept",{headers:{"content-type":"application/x-www-form-urlencoded"}})
            .formData().then(data => bom = data.get("\ufeffa"));
          let form = "";
          new Response("?a=ok",{headers:{"content-type":"Application/X-Www-Form-Urlencoded; charset=utf-8"}})
            .formData().then(data => form = data.get("?a"));
        "#).unwrap();
        scope.perform_microtask_checkpoint();
        assert_eq!(
            eval(scope, "texts").unwrap().to_rust_string_lossy(scope),
            "x,x,used"
        );
        assert_eq!(
            eval(scope, "bom").unwrap().to_rust_string_lossy(scope),
            "kept"
        );
        assert_eq!(
            eval(scope, "form").unwrap().to_rust_string_lossy(scope),
            "ok"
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
