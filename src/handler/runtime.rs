use super::{eval, install_web};
use futures_util::{StreamExt, stream::FuturesUnordered};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::Semaphore,
    time::{Instant, timeout_at},
};
use url::Url;

pub(super) const BODY_LIMIT: usize = 1024 * 1024;
type Result<T> = std::result::Result<T, &'static str>;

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
            builder = builder.header(k, v);
        }
        let mut res = builder.body(req.body).send().await.ok()?;
        let headers: Vec<_> = res
            .headers()
            .iter()
            .map(|(k, v)| Some((k.as_str().to_owned(), v.to_str().ok()?.to_owned())))
            .collect::<Option<_>>()?;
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
        self.db =
            Some(super::postgres::local_config(dsn).ok_or("expected a local PostgreSQL address")?);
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
        let handler = self.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut isolate = crate::v8_renderer::handler_isolate();
            let handle = isolate.thread_safe_handle();
            let deadline = Instant::now() + Duration::from_secs(15);
            let watchdog = tokio::spawn(async move {
                tokio::time::sleep_until(deadline).await;
                handle.terminate_execution();
            });
            let result = handler.execute(&mut isolate, input, deadline);
            watchdog.abort();
            result
        })
        .await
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
        eval(tc, include_str!("runtime.js")).ok_or("runtime initialization")?;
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
        let mut budget = 256usize;
        loop {
            tc.perform_microtask_checkpoint();
            let state = eval(tc, "__drain()")
                .ok_or("handler interrupted")?
                .to_rust_string_lossy(tc);
            let batch: Batch = serde_json::from_str(&state).map_err(|_| "invalid job batch")?;
            if let Some(mut done) = batch.done {
                return done
                    .get_mut("value")
                    .map(Value::take)
                    .ok_or("handler failed");
            }
            budget = budget
                .checked_sub(batch.jobs.len())
                .ok_or("operation limit")?;
            for job in batch.jobs {
                work.push(self.dispatch(
                    job,
                    #[cfg(feature = "postgres")]
                    &clients,
                ));
            }
            let result = tokio::runtime::Handle::current()
                .block_on(async { timeout_at(deadline, work.next()).await })
                .map_err(|_| "handler deadline")?
                .ok_or("unresolved promise")?;
            call(tc, "__settle", result)?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
