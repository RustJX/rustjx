use super::{eval, install_web};
use futures_util::{StreamExt, future::abortable, stream::FuturesUnordered};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::{
    sync::Semaphore,
    time::{Instant, timeout_at},
};
use url::Url;

pub(super) const BODY_LIMIT: usize = 1024 * 1024;
type Result<T> = std::result::Result<T, &'static str>;

// Blocking workers outlive their caller's runtime during shutdown. Share a
// single independent timer thread so a dropped caller cannot disarm V8.
fn watchdog_runtime() -> Result<&'static tokio::runtime::Runtime> {
    static TIMER: OnceLock<std::io::Result<tokio::runtime::Runtime>> = OnceLock::new();
    TIMER
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .thread_name("rustjx-deadlines")
                .enable_time()
                .build()
        })
        .as_ref()
        .map_err(|_| "handler watchdog unavailable")
}

/// A trusted IIFE with a default export. Clones share a concurrency limit.
/// Use a single instance per route. Never load tenant bundles here.
#[derive(Clone)]
pub struct Handler {
    #[cfg(feature = "node-handlers")]
    pub(super) node: Option<super::node::NodeEndpoint>,
    source: Arc<str>,
    env: Arc<Value>,
    slots: Arc<Semaphore>,
    origins: Vec<String>,
    http: reqwest::Client,
    #[cfg(feature = "postgres")]
    db: Option<tokio_postgres::Config>,
}

#[derive(Deserialize)]
struct Batch {
    jobs: Vec<Job>,
    cancelled: Vec<u64>,
    done: Option<Value>,
}
#[derive(Deserialize)]
struct Job {
    id: u64,
    op: String,
    data: Value,
}
#[derive(Deserialize)]
struct Fetch {
    url: String,
    method: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

// Fetch ByteString maps each HTTP byte to one JS code point.
pub(super) fn header_string(value: &[u8]) -> String {
    value.iter().copied().map(char::from).collect()
}

pub(super) fn header_bytes(value: &str) -> Option<Vec<u8>> {
    value.chars().map(|c| u8::try_from(c).ok()).collect()
}

fn context(scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    if args.length() > 0 {
        scope.set_continuation_preserved_embedder_data(args.get(0));
    } else {
        rv.set(scope.get_continuation_preserved_embedder_data());
    }
}

// Pass data as JSON values, never as executable source.
fn call(scope: &mut v8::PinScope, name: &str, data: Value) -> Result<()> {
    let global = scope.get_current_context().global(scope);
    let key = v8::String::new(scope, name).ok_or("binding name")?;
    let function = global
        .get(scope, key.into())
        .and_then(|v| v8::Local::<v8::Function>::try_from(v).ok())
        .ok_or("missing binding")?;
    let text = v8::String::new(scope, &data.to_string()).ok_or("input allocation")?;
    let input = v8::json::parse(scope, text).ok_or("input parsing")?;
    function
        .call(scope, global.into(), &[input])
        .ok_or("handler call failed")?;
    Ok(())
}

impl Handler {
    /// Only explicitly passed environment values are visible to the script.
    pub fn new(source: impl Into<Arc<str>>, env: Value) -> Result<Self> {
        if !env.is_object() {
            return Err("expected environment object");
        }
        let source = source.into();
        if source.starts_with(super::NODE_MARKER) {
            return Err("Node bundle requires node-handlers and Handler::auto");
        }
        Ok(Self {
            #[cfg(feature = "node-handlers")]
            node: None,
            source,
            env: Arc::new(env),
            #[cfg(feature = "postgres")]
            db: None,
            slots: Arc::new(Semaphore::new(8)),
            origins: Vec::new(),
            http: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(10))
                .build()
                .map_err(|_| "http client")?,
        })
    }

    /// Grant one exact HTTPS origin. Redirects are never followed.
    pub fn allow_origin(mut self, origin: &str) -> Result<Self> {
        #[cfg(feature = "node-handlers")]
        if self.node.is_some() {
            return Err("native grants cannot restrict Node handlers");
        }
        let url = Url::parse(origin).map_err(|_| "invalid origin")?;
        if url.scheme() != "https" || url.origin().ascii_serialization() != origin {
            return Err("expected canonical HTTPS origin");
        }
        self.origins.push(origin.to_owned());
        Ok(self)
    }

    async fn fetch(&self, data: Value) -> Option<Value> {
        let req: Fetch = serde_json::from_value(data).ok()?;
        let url = Url::parse(&req.url).ok()?;
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || !self.origins.contains(&url.origin().ascii_serialization())
            || req.body.len() > BODY_LIMIT
        {
            return None;
        }
        let mut builder = self.http.request(req.method.parse().ok()?, url.clone());
        for (k, v) in req.headers {
            if matches!(
                k.to_ascii_lowercase().as_str(),
                "host"
                    | "connection"
                    | "transfer-encoding"
                    | "content-length"
                    | "upgrade"
                    | "proxy-authorization"
            ) {
                return None;
            }
            builder = builder.header(k, header_bytes(&v)?);
        }
        let mut res = builder.body(req.body).send().await.ok()?;
        let headers: Vec<_> = res
            .headers()
            .iter()
            .map(|(k, v)| (k.as_str().to_owned(), header_string(v.as_bytes())))
            .collect();
        let mut body = Vec::new();
        while let Some(chunk) = res.chunk().await.ok()? {
            if body.len() + chunk.len() > BODY_LIMIT {
                return None;
            }
            body.extend_from_slice(&chunk);
        }
        Some(
            json!({"url":url.as_str(),"headers":headers,"status":res.status().as_u16(),"body":body}),
        )
    }

    /// Expose a local PostgreSQL database to this trusted handler only.
    #[cfg(feature = "postgres")]
    pub fn postgres(mut self, dsn: &str) -> Result<Self> {
        #[cfg(feature = "node-handlers")]
        if self.node.is_some() {
            return Err("native grants cannot restrict Node handlers");
        }
        self.db = Some(
            super::postgres::local_config(dsn)
                .ok_or("expected a local PostgreSQL address with one port and no required TLS")?,
        );
        Ok(self)
    }
    async fn dispatch(
        &self,
        job: Job,
        #[cfg(feature = "postgres")] clients: &super::postgres::Connections,
    ) -> Value {
        let value = match job.op.as_str() {
            "sleep" => {
                if let Some(ms) = job.data.as_u64() {
                    tokio::time::sleep(Duration::from_millis(ms.min(16000))).await;
                    Some(Value::Null)
                } else {
                    None
                }
            }
            "fetch" => self.fetch(job.data).await,
            #[cfg(feature = "postgres")]
            op if op.starts_with("pg.") => match &self.db {
                Some(config) => clients.execute(config, op, job.id, job.data).await,
                None => None,
            },
            _ => None,
        };
        json!({"id":job.id,"ok":value.is_some(),"value":value})
    }

    /// Run one buffered request {url, method?, headers?, body?: byte[]}.
    /// Returns {status, headers, body: byte[]} or a redacted error.
    pub async fn run(&self, input: Value) -> Result<Value> {
        if let Some(body) = input.get("body").filter(|value| !value.is_null()) {
            let bytes = body.as_array().ok_or("invalid body")?;
            if bytes.len() > BODY_LIMIT
                || !bytes.iter().all(|b| b.as_u64().is_some_and(|n| n <= 255))
            {
                return Err("invalid body");
            }
        }
        self.run_reserved(input, self.reserve()?).await
    }

    pub(super) fn reserve(&self) -> Result<tokio::sync::OwnedSemaphorePermit> {
        self.slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| "handler busy")
    }

    pub(super) async fn run_reserved(
        &self,
        input: Value,
        permit: tokio::sync::OwnedSemaphorePermit,
    ) -> Result<Value> {
        #[cfg(feature = "node-handlers")]
        if let Some(node) = &self.node {
            return node.run(&self.source, &self.env, input).await;
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        self.run_until(input, permit, deadline).await
    }

    async fn run_until(
        &self,
        input: Value,
        permit: tokio::sync::OwnedSemaphorePermit,
        deadline: Instant,
    ) -> Result<Value> {
        let handler = self.clone();
        // The caller owns admission until a worker actually starts. Cancelling
        // a queued job frees its slot even while the blocking pool is full.
        let admission = Arc::new(permit);
        let queued = Arc::downgrade(&admission);
        let mut workers = tokio::task::JoinSet::new();
        workers.spawn_blocking(move || {
            let _permit = queued.upgrade().ok_or("handler cancelled")?;
            if Instant::now() >= deadline {
                return Err("handler deadline");
            }
            let mut isolate = crate::v8_renderer::handler_isolate();
            if Instant::now() >= deadline {
                return Err("handler deadline");
            }
            let handle = isolate.thread_safe_handle();
            let watchdog = watchdog_runtime()?.spawn(async move {
                tokio::time::sleep_until(deadline).await;
                handle.terminate_execution();
            });
            let result = handler.execute(&mut isolate, input, deadline);
            watchdog.abort();
            result
        });
        // Dropping the JoinSet aborts queued work on timeout or caller drop.
        // An already running isolate retains its permit and independent watchdog.
        timeout_at(deadline, workers.join_next())
            .await
            .map_err(|_| "handler deadline")?
            .ok_or("missing handler worker")?
            .map_err(|_| "handler worker failed")?
    }

    fn execute(
        &self,
        isolate: &mut v8::OwnedIsolate,
        input: Value,
        deadline: Instant,
    ) -> Result<Value> {
        v8::scope!(let scope,isolate);
        let ctx = v8::Context::new(scope, Default::default());
        let scope = &mut v8::ContextScope::new(scope, ctx);
        v8::tc_scope!(let tc,scope);
        install_web(tc)?;
        let key = v8::String::new(tc, "__context").ok_or("binding name")?;
        let func = v8::Function::new(tc, context).ok_or("binding function")?;
        ctx.global(tc)
            .set(tc, key.into(), func.into())
            .ok_or("binding failed")?;
        eval(
            tc,
            concat!(
                "(() => {\n",
                include_str!("dispatch.js"),
                include_str!("runtime.js"),
                "\n})();"
            ),
        )
        .ok_or("runtime initialization")?;
        #[cfg(feature = "postgres")]
        let clients = super::postgres::Connections::default();
        #[cfg(feature = "postgres")]
        if self.db.is_some() {
            eval(tc, include_str!("postgres.js")).ok_or("postgres initialization")?;
        }
        eval(tc, &self.source).ok_or("bundle initialization")?;
        call(
            tc,
            "__start",
            json!({"input":input,"env":self.env.as_ref()}),
        )?;

        // Keep the isolate pinned to this worker. Only host futures use Tokio I/O.
        let mut work = FuturesUnordered::new();
        let mut handles = HashMap::new();
        let mut budget = 256usize;
        loop {
            tc.perform_microtask_checkpoint();
            let state = eval(tc, "__drain()")
                .ok_or("handler interrupted")?
                .to_rust_string_lossy(tc);
            let batch: Batch = serde_json::from_str(&state).map_err(|_| "invalid job batch")?;
            budget = budget
                .checked_sub(batch.jobs.len())
                .ok_or("operation limit")?;
            if let Some(mut done) = batch.done {
                return done
                    .get_mut("value")
                    .map(Value::take)
                    .ok_or("handler failed");
            }
            for job in batch.jobs {
                let id = job.id;
                let (task, handle) = abortable(self.dispatch(
                    job,
                    #[cfg(feature = "postgres")]
                    &clients,
                ));
                handles.insert(id, handle);
                work.push(async move { (id, task.await) });
            }
            // Cancel before polling, including operations queued in this same batch.
            for id in batch.cancelled {
                if let Some(handle) = handles.remove(&id) {
                    handle.abort();
                }
            }
            loop {
                let (id, result) = tokio::runtime::Handle::current()
                    .block_on(async { timeout_at(deadline, work.next()).await })
                    .map_err(|_| "handler deadline")?
                    .ok_or("unresolved promise")?;
                handles.remove(&id);
                if let Ok(value) = result {
                    call(tc, "__settle", value)?;
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn elapsed_timers_can_cancel_each_other() {
        let h = Handler::new(
            r#"const RustJXHandler={default:async()=>{
            let fired = 0;
            for (let i=0; i<24; i++) {
                await new Promise(resolve=>{
                    const a = setTimeout(()=>{ fired++; clearTimeout(b); resolve(); },0);
                    const b = setTimeout(()=>{ fired++; clearTimeout(a); resolve(); },0);
                });
            }
            await new Promise(resolve=>setTimeout(resolve,1));
            return Response.json(fired);
        }}"#,
            json!({}),
        )
        .unwrap();
        let res = h.run(json!({"url":"https://example.test"})).await.unwrap();
        assert_eq!(res["body"], json!(b"24"));
    }

    #[tokio::test]
    async fn timers_iterables_and_final_operation_budget() {
        let h = Handler::new(
            r#"const RustJXHandler={default:async()=>{
            for (const delay of [Infinity, NaN, 2**65]) {
                await new Promise(resolve=>setTimeout(resolve,delay));
            }
            const blob = new Blob(new Set(["x",new Uint8Array([121])]));
            return new Response(await blob.text());
        }}"#,
            json!({}),
        )
        .unwrap();
        let input = json!({"url":"https://example.test"});
        let out = tokio::time::timeout(Duration::from_secs(2), h.run(input.clone()))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(out["body"], json!(b"xy"));
        let h = Handler::new(
            r#"const RustJXHandler={default:(_,env)=>{
            for(let i=0;i<env.count;i++) setTimeout(()=>{},1);
            return new Response();
        }}"#,
            json!({"count":257}),
        )
        .unwrap();
        assert_eq!(h.run(input).await, Err("operation limit"));
    }

    #[tokio::test]
    async fn async_context_and_isolates() {
        let handler=Handler::new(r#"let count=0; const RustJXHandler={default:async (req,env)=>{
            const local=new AsyncLocalStorage();
            const value=await Promise.all([2,1].map(n=>local.run(n,async()=>{
                await new Promise(resolve=>setTimeout(resolve,n));
                return local.getStore();
            })));
            return Response.json([value,local.getStore(),++count,env.key,typeof process,typeof require]);
        }}"#,json!({"key":"ok"})).unwrap();
        for _ in 0..2 {
            let out = handler
                .run(json!({"url":"https://example.com/"}))
                .await
                .unwrap();
            let bytes: Vec<u8> = serde_json::from_value(out["body"].clone()).unwrap();
            assert_eq!(
                String::from_utf8(bytes).unwrap(),
                r#"[[2,1],null,1,"ok","undefined","undefined"]"#
            );
        }
    }
    #[tokio::test]
    async fn validate_bytes_before_conversion_and_fetch_before_dispatch() {
        let handler = Handler::new(r#"const RustJXHandler={default:async r=>{
            const headers = new Headers([["Cookie","a=1"],["cookie","b=2"],["X","1"],["X","2"]]);
            if (new Request(r.url,{headers}).headers.get("cookie") !== "a=1; b=2" ||
                headers.get("x") !== "1, 2") throw Error("headers");
            for (const body of [new Uint8Array(1048577), new Blob([new Uint8Array(1048577)]), "é".repeat(524289)]) {
              try { await fetch(r.url,{method:"POST",body}); }
              catch (e) { if (e instanceof RangeError && e.message === "Body limit") continue; throw e; }
              throw Error("oversized fetch");
            }
            return new Response(await r.bytes());
        }}"#, json!({})).unwrap();
        let run = |body: Value| {
            handler.run(json!({"url":"https://example.test","method":"POST","body":body}))
        };
        for body in [
            json!([256]),
            json!([-1]),
            json!([0.5]),
            json!(["1"]),
            json!("abc"),
        ] {
            assert_eq!(run(body).await, Err("invalid body"));
        }
        assert_eq!(run(json!([0, 255])).await.unwrap()["body"], json!([0, 255]));
    }

    #[test]
    fn header_bytes_round_trip() {
        let bytes = b"\xa0\xe9\xff";
        assert_eq!(header_bytes(&header_string(bytes)).unwrap(), bytes);
        assert!(header_bytes("世界").is_none());
    }

    #[test]
    fn shutdown_preserves_the_isolate_deadline() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let start = std::time::Instant::now();
        rt.block_on(async {
            // Bounded even if termination regresses. Drop the caller while
            // the synchronous bundle is still executing on the blocking pool.
            let h = Handler::new(
                "const end=Date.now()+4000; while(Date.now()<end) {}",
                json!({}),
            )
            .unwrap();
            let permit = h.slots.clone().try_acquire_owned().unwrap();
            let deadline = Instant::now() + Duration::from_millis(600);
            let result = tokio::time::timeout(
                Duration::from_millis(200),
                h.run_until(json!({}), permit, deadline),
            )
            .await;
            assert!(result.is_err());
        });
        drop(rt);
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    #[tokio::test]
    async fn request_signal_override_and_blob_types() {
        let h = Handler::new(
            r#"const RustJXHandler={default:async r=>{
            const controller = new AbortController();
            controller.abort("old");
            const src = new Request(r.url,{signal:controller.signal});
            if (!new Request(src).signal.aborted || new Request(src,{signal:null}).signal.aborted)
                throw Error("signal");
            try { await fetch(src, {signal:null}); }
            catch (e) { if (e === "old") throw e; }
            for (const type of ["text/é", "text/\n", "text/\x7f"]) {
                const b = new Blob(["abc"], {type});
                const req = new Request(r.url,{method:"POST",body:b});
                if (b.type !== "" || req.headers.has("content-type") ||
                    await new Response(b).text() !== "abc") throw Error("blob");
            }
            return new Response(new Blob([], {type:"TEXT/PLAIN"}).type);
        }}"#,
            json!({}),
        )
        .unwrap();
        let out = h.run(json!({"url":"https://example.test/"})).await.unwrap();
        assert_eq!(out["body"], json!(b"text/plain"));
    }

    #[tokio::test]
    async fn default_signal_and_abort_reason() {
        let h = Handler::new(r#"const RustJXHandler={default:async r=>{
            if (!(r.signal instanceof AbortSignal) || r.signal.aborted) throw Error("missing signal");
            r.signal.throwIfAborted();
            const c = new AbortController();
            const req = new Request(r.url, {signal:c.signal});
            c.abort();
            const reason = c.signal.reason;
            if (!(reason instanceof DOMException) || reason.name !== "AbortError" ||
                reason.code !== 20 || req.signal.reason !== reason) throw Error("wrong reason");
            try { await fetch(req); } catch (e) {
                if (e === reason) return new Response("ok");
            }
            throw Error("fetch did not propagate reason");
        }}"#, json!({})).unwrap();
        let out = h.run(json!({"url":"https://example.test/"})).await.unwrap();
        assert_eq!(out["body"], json!(b"ok"));
    }

    #[test]
    fn dropping_a_queued_request_releases_its_slot_immediately() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let (tx, rx) = std::sync::mpsc::channel();
            let blocker =
                tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(3)));
            let h = Handler::new(
                "const RustJXHandler={default:()=>new Response()}",
                json!({}),
            )
            .unwrap();
            let available = h.slots.available_permits();
            let mut call = Box::pin(h.run(json!({"url":"https://example.test/"})));
            tokio::select! {
                biased;
                _ = &mut call => panic!("worker started while pool was busy"),
                _ = std::future::ready(()) => {}
            }
            assert_eq!(h.slots.available_permits(), available - 1);
            drop(call);
            assert_eq!(h.slots.available_permits(), available);
            tx.send(()).unwrap();
            blocker.await.unwrap().unwrap();
        });
    }

    #[test]
    fn deadline_includes_blocking_queue() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let (tx, rx) = std::sync::mpsc::channel();
            let blocker =
                tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(2)));
            let h = Handler::new("", json!({})).unwrap();
            let permit = h.slots.clone().try_acquire_owned().unwrap();
            let result = h
                .run_until(
                    json!({}),
                    permit,
                    Instant::now() + Duration::from_millis(50),
                )
                .await;
            tx.send(()).unwrap();
            blocker.await.unwrap().unwrap();
            assert_eq!(result, Err("handler deadline"));
        });
    }

    #[tokio::test]
    async fn late_timer_error_preserves_completed_response() {
        let h = Handler::new(
            r#"const RustJXHandler={default(){
            const res = new Response();
            res.bytes = () => new Promise(resolve => setTimeout(() => {
                resolve(new Uint8Array());
                throw Error("late");
            },0));
            return res;
        }}"#,
            json!({}),
        )
        .unwrap();
        assert_eq!(
            h.run(json!({"url":"https://example.org"})).await.unwrap()["status"],
            200
        );
    }

    #[tokio::test]
    async fn cancellation_and_methods() {
        let h = Handler::new(
            r#"const RustJXHandler={default:async req=>{
            const c = new AbortController();
            c.signal.addEventListener("abort",()=>{throw Error("listener")});
            const t = setTimeout(()=>{},16000);
            const task = fetch(req.url,{signal:c.signal,method:"Custom"});
            await Promise.resolve();
            c.abort("cancelled");
            try { await task; } catch(e) { if(e !== "cancelled") throw e; }
            await new Promise(resolve=>setTimeout(resolve,1));
            clearTimeout(t);
            return new Response(req.method + new Request(req.url,{method:"post"}).method);
        }}"#,
            json!({}),
        )
        .unwrap();
        let out = h
            .run(json!({"url":"https://example.org","method":"Custom"}))
            .await
            .unwrap();
        assert_eq!(out["body"], json!(b"CustomPOST"));
        for code in [
            "clearTimeout(setTimeout(()=>{},16000));",
            "const t=setTimeout(()=>{},16000); setTimeout(()=>clearTimeout(t),1);",
        ] {
            let h = Handler::new(
                format!(
                    "const RustJXHandler={{default:()=>{{{code}return new Promise(()=>{{}})}}}}"
                ),
                json!({}),
            )
            .unwrap();
            let result = tokio::time::timeout(
                Duration::from_secs(2),
                h.run(json!({"url":"https://example.org"})),
            )
            .await
            .unwrap();
            assert_eq!(result, Err("unresolved promise"));
        }
    }

    #[tokio::test]
    async fn default_deny_and_stalled_promises() {
        let handler = Handler::new(
            "const RustJXHandler={default:()=>fetch('https://example.org')}",
            json!({}),
        )
        .unwrap();
        assert!(handler.clone().allow_origin("http://example.org").is_err());
        assert!(
            handler
                .clone()
                .allow_origin("https://example.org/other")
                .is_err()
        );
        assert_eq!(
            handler.run(json!({"url":"https://example.org"})).await,
            Err("handler failed")
        );
        let stalled = Handler::new(
            "const RustJXHandler={default:()=>new Promise(()=>{})}",
            json!({}),
        )
        .unwrap();
        assert_eq!(
            stalled.run(json!({"url":"https://example.org"})).await,
            Err("unresolved promise")
        );
    }
}
