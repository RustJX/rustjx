//! One lazy process per trusted Node endpoint. No shared application globals
//! between endpoints. A Node process is not an isolation boundary.
use super::{Handler, runtime::BODY_LIMIT};
use serde_json::{Value, json};
use std::{
    io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    sync::Mutex,
    task::JoinHandle,
    time::{sleep, timeout},
};

type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone)]
pub(super) struct NodeEndpoint {
    executable: Arc<Path>,
    slot: Arc<Mutex<Option<Worker>>>,
    idle: Duration,
    deadline: Duration,
}

#[cfg(unix)]
type Channel = tokio::net::UnixStream;
#[cfg(windows)]
type Channel = tokio::net::windows::named_pipe::NamedPipeServer;

struct Worker {
    child: Child,
    channel: Channel,
    reaper: Option<JoinHandle<()>>,
}

impl Worker {
    async fn start(executable: &Path) -> io::Result<Self> {
        // Bootstrap over inherited stdin. Authenticate the local peer before
        // sending any bundle, configuration or request bytes.
        use ring::rand::{SecureRandom, SystemRandom};
        let random = || {
            let mut bytes = [0u8; 32];
            SystemRandom::new()
                .fill(&mut bytes)
                .map_err(|_| io::Error::other("worker randomness"))?;
            Ok::<_, io::Error>(bytes)
        };
        let token = random()?;
        #[cfg(unix)]
        let (_dir, path, accept) = {
            use std::os::unix::fs::PermissionsExt;
            let dir = tempfile::Builder::new()
                .permissions(std::fs::Permissions::from_mode(0o700))
                .tempdir()?;
            let path = dir.path().join("ipc");
            let listener = tokio::net::UnixListener::bind(&path)?;
            (dir, path, async move {
                listener.accept().await.map(|(socket, _)| socket)
            })
        };
        #[cfg(windows)]
        let (path, accept) = {
            use tokio::net::windows::named_pipe::ServerOptions;
            let name = u128::from_le_bytes(random()?[..16].try_into().unwrap());
            let path = format!(r"\\.\pipe\rustjx-{name:032x}");
            let pipe = ServerOptions::new()
                .first_pipe_instance(true)
                .reject_remote_clients(true)
                .create(&path)?;
            (path, async move {
                pipe.connect().await?;
                Ok::<_, io::Error>(pipe)
            })
        };
        let bootstrap = serde_json::to_vec(&(path, token))?;
        let mut command = Command::new(executable);
        command.env_clear();
        // Keep only OS paths required for Windows process initialization.
        #[cfg(windows)]
        for key in ["SystemRoot", "TEMP", "TMP"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        let mut child = command
            .args([
                "--input-type=commonjs",
                "--eval",
                concat!(include_str!("dispatch.js"), include_str!("node_worker.cjs")),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let mut stdin = child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
        stdin.write_all(&bootstrap).await?;
        stdin.shutdown().await?;
        drop(stdin);
        let mut channel = tokio::select! {
            result = accept => result?,
            _ = child.wait() => return Err(io::ErrorKind::BrokenPipe.into()),
        };
        let mut received = [0; 32];
        channel.read_exact(&mut received).await?;
        if received != token {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(Self {
            child,
            channel,
            reaper: None,
        })
    }

    async fn exchange(&mut self, message: &Value) -> io::Result<Value> {
        let bytes = serde_json::to_vec(message)?;
        if bytes.len() > 32 * BODY_LIMIT {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.channel.write_u32(bytes.len() as u32).await?;
        self.channel.write_all(&bytes).await?;
        let len = self.channel.read_u32().await? as usize;
        if len > 5 * BODY_LIMIT {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut bytes = vec![0; len];
        self.channel.read_exact(&mut bytes).await?;
        Ok(serde_json::from_slice(&bytes)?)
    }
}

impl Handler {
    /// Opt in to the runtime chosen by server-bundle. Only use reviewed bundles.
    /// The Node executable is resolved on the first Node request. Pass its
    /// absolute path, e.g. /usr/bin/node. Native entries never require it.
    pub fn auto(
        source: impl Into<Arc<str>>,
        env: Value,
        executable: impl Into<PathBuf>,
    ) -> Result<Self> {
        let source = source.into();
        let Some(code) = source.strip_prefix(super::NODE_MARKER) else {
            return Self::new(source, env);
        };
        let executable = executable.into();
        if !executable.is_absolute() {
            return Err("expected absolute Node executable path");
        }
        let mut handler = Self::new(code, env)?;
        handler.node = Some(NodeEndpoint {
            executable: Arc::from(executable),
            slot: Arc::new(Mutex::new(None)),
            idle: Duration::from_secs(30),
            deadline: Duration::from_secs(15),
        });
        Ok(handler)
    }
}

impl NodeEndpoint {
    pub(super) async fn run(&self, source: &str, env: &Value, input: Value) -> Result<Value> {
        // One in-flight call per worker. Removing it from the slot ensures
        // cancellation or a partial exchange can never poison the next reply.
        let mut stage = "worker communication";
        timeout(self.deadline, async {
            let mut slot = self.slot.lock().await;
            let mut message = json!({"input":input,"env":env});
            let mut previous = slot.take();
            if let Some(w) = previous.as_mut() {
                if let Some(task) = w.reaper.take() {
                    task.abort()
                }
                if w.child.try_wait()?.is_some() {
                    previous = None;
                }
            }
            let mut worker = match previous {
                Some(w) => w,
                None => {
                    message["source"] = Value::String(source.to_owned());
                    stage = "worker startup";
                    let worker = Worker::start(&self.executable).await?;
                    stage = "worker communication";
                    worker
                }
            };
            let result = worker.exchange(&message).await?;
            if let Some(error) = result.get("workerError") {
                // Only print fixed labels, even if a worker sends arbitrary data.
                stage = match error.as_str() {
                    Some("initialization") => "bundle initialization",
                    Some("request") => "request construction",
                    Some("handler") => "handler execution",
                    Some("response") => "response encoding",
                    _ => "worker communication",
                };
                return Err(io::ErrorKind::InvalidData.into());
            }
            let weak = Arc::downgrade(&self.slot);
            let idle = self.idle;
            worker.reaper = Some(tokio::spawn(async move {
                sleep(idle).await;
                if let Some(slot) = weak.upgrade() {
                    let mut slot = slot.lock().await;
                    // An aborted task may already be running. Only the timer
                    // assigned to this idle period may remove the worker.
                    if slot
                        .as_ref()
                        .and_then(|w| w.reaper.as_ref())
                        .map(JoinHandle::id)
                        == Some(tokio::task::id())
                    {
                        slot.take();
                    }
                }
            }));
            *slot = Some(worker);
            Ok::<_, io::Error>(result)
        })
        .await
        .map_err(|_| {
            eprintln!("rustjx: Node worker deadline exceeded");
            "handler deadline"
        })?
        .map_err(|_| {
            eprintln!("rustjx: Node endpoint failed during {stage}");
            "node handler failed"
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, Assets};
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;

    const NATIVE: &str =
        r#"const RustJXHandler={ GET:()=>Response.json([typeof process,typeof require]) }"#;
    const NODE: &str = r#"// rustjx:runtime=nodejs
        const {basename}=require("node:path");
        let count=0;
        exports.POST=async (req, env)=>{
            const text=await req.text();
            if (text==="hang") return new Promise(()=>{});
            if (text==="crash") process.exit(1);
            console.log("ordinary application log");
            return Response.json([process.pid,++count,text,basename(req.url),env.KEY,process.env.HOME??null],{
                headers:[["set-cookie","a=1"],["set-cookie","b=2"]]
            });
        };
    "#;

    fn executable() -> PathBuf {
        std::env::var_os("RUSTJX_NODE_BIN")
            .expect("set RUSTJX_NODE_BIN to an absolute Node 22+ path")
            .into()
    }
    fn router(native: Handler, node: Handler) -> axum::Router {
        let origin = "https://example.test";
        App::new(
            "en",
            Assets {
                server: "",
                client: "",
                styles: "",
                pages: &[],
            },
        )
        .api("/v8", native.routes(origin).unwrap())
        .api("/node", node.routes(origin).unwrap())
        .into_router(origin.parse().unwrap())
    }

    async fn check_dispatch(h: &Handler) {
        for (method, expected) in [
            ("post", "POST"),
            ("Custom", "exact"),
            ("custom", "fallback"),
            ("constructor", "fallback"),
            ("toString", "fallback"),
        ] {
            let out = h
                .run(json!({"url":"https://example.test/","method":method}))
                .await
                .unwrap();
            assert_eq!(out["status"], 200);
            assert_eq!(out["body"], json!(expected.as_bytes()));
        }
    }

    const EXPORTS: &str = r#"({
        message:"fallback",
        default:Object.assign(function(){return new Response(this.message)}, {call:null}),
        POST:Object.assign(function(r){return new Response(r.method)}, {call:42}),
        Custom(){return new Response("exact")}
    })"#;

    #[tokio::test]
    async fn native_method_selection_and_allow() {
        let h = Handler::new(format!("const RustJXHandler={EXPORTS}"), json!({})).unwrap();
        check_dispatch(&h).await;
        let h = Handler::new(
            "const RustJXHandler={GET(){}, Custom(){}, post(){}, metadata:1}",
            json!({}),
        )
        .unwrap();
        let out = h
            .run(json!({"url":"https://example.test","method":"toString"}))
            .await
            .unwrap();
        assert_eq!(out["status"], 405);
        assert_eq!(out["headers"], json!([["allow", "GET, Custom"]]));
    }

    #[tokio::test]
    #[ignore = "requires RUSTJX_NODE_BIN"]
    #[cfg(windows)]
    async fn windows_worker_keeps_only_startup_paths() {
        let h = Handler::auto(
            format!("{}exports.GET=()=>Response.json([!!process.env.SystemRoot,process.env.PATH??null])",super::super::NODE_MARKER),
            json!({}),executable()).unwrap();
        let out = h.run(json!({"url":"https://example.test/"})).await.unwrap();
        assert_eq!(out["body"], json!(b"[true,null]"));
    }

    #[tokio::test]
    #[ignore = "requires RUSTJX_NODE_BIN"]
    async fn raw_stdio_writes_do_not_interleave_with_worker_frames() {
        let h = Handler::auto(
            r#"// rustjx:runtime=nodejs
            const {writeSync} = require("node:fs");
            writeSync(1, "initializing\n");
            let n = 0;
            exports.GET = () => {
                writeSync(1, "direct stdout\n");
                writeSync(2, "direct stderr\n");
                return new Response(String(++n));
            };
        "#,
            json!({}),
            executable(),
        )
        .unwrap();
        for expected in [b"1", b"2"] {
            let out = h.run(json!({"url":"https://example.test/"})).await.unwrap();
            assert_eq!(out["body"], json!(expected));
        }
    }

    #[tokio::test]
    #[ignore = "requires RUSTJX_NODE_BIN"]
    async fn node_entry_binds_top_level_this_to_initial_exports() {
        let h = Handler::auto(
            r#"// rustjx:runtime=nodejs
            "use strict";
            if (this !== exports || this !== module.exports) throw Error("wrong receiver");
            this.GET = () => new Response(Buffer.from("ok"));
        "#,
            json!({}),
            executable(),
        )
        .unwrap();
        let out = h.run(json!({"url":"https://example.test/"})).await.unwrap();
        assert_eq!(out["body"], json!(b"ok"));
    }

    #[tokio::test]
    #[ignore = "requires RUSTJX_NODE_BIN"]
    async fn node_response_requires_byte_chunks_within_the_total_limit() {
        for chunks in [
            r#"["not bytes"]"#,
            r#"["x".repeat(1048577)]"#,
            "[new Uint8Array(1048576), Buffer.from([1])]",
            r#"[Object.defineProperty(new Uint8Array(1048577),"byteLength",{value:0})]"#,
        ] {
            let code = format!(
                r#"{}exports.GET = () => new Response(new ReadableStream({{
                start(c) {{ for (const chunk of {chunks}) c.enqueue(chunk); c.close(); }}
            }}));"#,
                super::super::NODE_MARKER
            );
            let h = Handler::auto(code, json!({}), executable()).unwrap();
            let out = h.run(json!({"url":"https://example.test/"})).await;
            assert_eq!(out.unwrap_err(), "node handler failed", "{chunks}");
        }
    }

    #[tokio::test]
    #[ignore = "requires RUSTJX_NODE_BIN"]
    async fn node_copies_reused_stream_chunks() {
        let h = Handler::auto(
            r#"// rustjx:runtime=nodejs
            exports.GET = () => {
                const buf = new Uint8Array(1);
                let i = 0;
                return new Response(new ReadableStream({
                    pull(controller) {
                        if (i === 2) return controller.close();
                        buf[0] = ++i;
                        controller.enqueue(buf);
                    }
                }, {highWaterMark:0}));
            };
        "#,
            json!({}),
            executable(),
        )
        .unwrap();
        let out = h.run(json!({"url":"https://example.test/"})).await.unwrap();
        assert_eq!(out["body"], json!([1, 2]));
    }

    #[tokio::test]
    #[ignore = "requires RUSTJX_NODE_BIN"]
    async fn node_failures_only_return_a_stage_to_the_host() {
        for (code, stage) in [
            ("throw Error('private')", "initialization"),
            ("exports.GET=()=>{throw Error('private')}", "handler"),
            ("exports.GET=()=>null", "response"),
        ] {
            let input = json!({"url":"https://example.test/"});
            let mut worker = Worker::start(&executable()).await.unwrap();
            let reply = worker
                .exchange(&json!({"source":code, "env":{}, "input":input}))
                .await
                .unwrap();
            assert_eq!(reply, json!({"workerError":stage}));
            let h = Handler::auto(
                format!("{}{code}", super::super::NODE_MARKER),
                json!({}),
                executable(),
            )
            .unwrap();
            assert_eq!(h.run(input).await.unwrap_err(), "node handler failed");
            assert!(h.node.unwrap().slot.lock().await.is_none());
        }
    }

    #[tokio::test]
    #[ignore = "requires RUSTJX_NODE_BIN"]
    async fn node_method_selection_and_bad_request_reuse() {
        let h = Handler::auto(
            format!("{}module.exports={EXPORTS}", super::super::NODE_MARKER),
            json!({}),
            executable(),
        )
        .unwrap();
        check_dispatch(&h).await;
        let h = Handler::auto(NODE, json!({}), executable()).unwrap();
        let run = |method: &str| h.run(json!({"url":"https://example.test","method":method}));
        let body = |out: Value| {
            let bytes: Vec<u8> = serde_json::from_value(out["body"].clone()).unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };
        let first = body(run("POST").await.unwrap());
        assert_eq!(run("TRACE").await.unwrap()["status"], 400);
        let rejected = run("constructor").await.unwrap();
        assert_eq!(rejected["status"], 405);
        assert_eq!(rejected["headers"], json!([["allow", "POST"]]));
        let next = body(run("post").await.unwrap());
        assert_eq!(next[0], first[0]);
        assert_eq!(next[1], 2);
    }

    #[tokio::test]
    async fn native_requests_never_need_the_node_executable() {
        assert!(Handler::new(NODE, json!({})).is_err());
        let missing = std::env::temp_dir().join("rustjx-missing-node-test");
        let native = Handler::auto(NATIVE, json!({}), &missing).unwrap();
        assert!(native.node.is_none());
        let node = Handler::auto(NODE, json!({}), &missing).unwrap();
        assert!(node.clone().allow_origin("https://example.test").is_err());
        let slot = node.node.as_ref().unwrap().slot.clone();
        let app = router(native, node);
        let res = app
            .clone()
            .oneshot(Request::get("/v8").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(
            to_bytes(res.into_body(), 1024).await.unwrap(),
            r#"["undefined","undefined"]"#
        );
        assert!(slot.lock().await.is_none());
        let res = app
            .clone()
            .oneshot(Request::post("/node").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), 500);
        let res = app
            .oneshot(Request::get("/v8").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), 200);
    }

    #[tokio::test]
    #[ignore = "requires RUSTJX_NODE_BIN"]
    async fn lazy_worker_is_reused_and_retired() {
        let native = Handler::auto(NATIVE, json!({}), executable()).unwrap();
        let mut node = Handler::auto(NODE, json!({"KEY":"visible"}), executable()).unwrap();
        node.node.as_mut().unwrap().idle = Duration::from_millis(300);
        let slot = node.node.as_ref().unwrap().slot.clone();
        let app = router(native, node);
        let req = Request::get("/v8").body(Body::empty()).unwrap();
        assert_eq!(app.clone().oneshot(req).await.unwrap().status(), 200);
        assert!(slot.lock().await.is_none());
        let mut pid = Value::Null;
        for i in 1..=2 {
            let req = Request::post("/node").body(Body::from("hello 🌍")).unwrap();
            let res = app.clone().oneshot(req).await.unwrap();
            assert_eq!(res.status(), 200);
            assert_eq!(res.headers().get_all("set-cookie").iter().count(), 2);
            let value: Value =
                serde_json::from_slice(&to_bytes(res.into_body(), 4096).await.unwrap()).unwrap();
            if i == 1 {
                pid = value[0].clone();
                assert!(pid.is_number());
            }
            assert_eq!(value, json!([pid, i, "hello 🌍", "node", "visible", null]));
        }
        assert!(slot.lock().await.is_some());
        timeout(Duration::from_secs(3), async {
            while slot.lock().await.is_some() {
                sleep(Duration::from_millis(25)).await
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    #[ignore = "requires RUSTJX_NODE_BIN"]
    async fn failed_workers_never_replay_requests() {
        let mut h = Handler::auto(NODE, json!({}), executable()).unwrap();
        h.node.as_mut().unwrap().deadline = Duration::from_secs(2);
        let run = |s: &str| {
            h.run(json!({"method":"POST","url":"https://example.test/node","body":s.as_bytes()}))
        };
        assert_eq!(run("crash").await, Err("node handler failed"));
        assert_eq!(run("hang").await, Err("handler deadline"));
        let res = run("ok").await.unwrap();
        let bytes: Vec<u8> = serde_json::from_value(res["body"].clone()).unwrap();
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v[1], 1);
        assert_eq!(v[2], "ok");
    }

    #[tokio::test]
    #[ignore = "requires RUSTJX_TEST_CLI and RUSTJX_NODE_BIN"]
    async fn compiled_entries_share_a_router_but_never_a_worker() {
        let dir = tempfile::tempdir().unwrap();
        let compile = |entry: &str| {
            let file = dir.path().join(format!("{entry}.js"));
            let status = std::process::Command::new(std::env::var_os("RUSTJX_TEST_CLI").unwrap())
                .arg("server-bundle")
                .arg(format!("examples/hybrid/{entry}.ts"))
                .arg(&file)
                .status()
                .unwrap();
            assert!(status.success());
            Handler::auto(
                std::fs::read_to_string(file).unwrap(),
                json!({}),
                executable(),
            )
            .unwrap()
        };
        let native = compile("native");
        let node = compile("node");
        assert!(native.node.is_none());
        let slot = node.node.as_ref().unwrap().slot.clone();
        let app = router(native, node);
        let res = app
            .clone()
            .oneshot(Request::get("/v8").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), 200);
        assert_eq!(
            to_bytes(res.into_body(), 1024).await.unwrap(),
            r#"{"path":"/v8","runtime":"native"}"#
        );
        assert!(slot.lock().await.is_none());
        let send = |text: &'static str| {
            app.clone()
                .oneshot(Request::post("/node").body(Body::from(text)).unwrap())
        };
        let (abc, empty) = tokio::join!(send("abc"), send(""));
        for (res, expected) in [
            (
                abc,
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
            (
                empty,
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            ),
        ] {
            let res = res.unwrap();
            assert_eq!(res.status(), 200);
            let bytes = to_bytes(res.into_body(), 1024).await.unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&bytes).unwrap(),
                json!({"digest":expected})
            );
        }
        let res = app
            .oneshot(Request::get("/node").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), 405);
        assert_eq!(res.headers()["allow"], "POST");
    }
}
