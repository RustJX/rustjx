#![cfg(unix)]

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use axum::routing::post;
use rustjx::{App, Assets};

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn output_lines(server: &mut Server) -> std::sync::mpsc::Receiver<String> {
    let output = server.0.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    rx
}

fn listening(lines: &std::sync::mpsc::Receiver<String>, timeout: Duration) -> Option<String> {
    let deadline = Instant::now() + timeout;
    while let Ok(line) = lines.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        if let Some(address) = line.strip_prefix("RustJX http://") {
            return Some(address.to_owned());
        }
        if Instant::now() >= deadline {
            break;
        }
    }
    None
}

#[test]
fn serve_drains_on_sigterm() {
    const CHILD: &str = "RUSTJX_SHUTDOWN_TEST_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let assets = Assets {
            server: "",
            client: "",
            styles: "",
            pages: &[],
        };
        App::new("en", assets)
            .api("/echo", post(|body: String| async move { body }))
            .serve("127.0.0.1:0")
            .unwrap();
        return;
    }
    let mut server = Server(
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "serve_drains_on_sigterm", "--nocapture"])
            .env(CHILD, "1")
            .env("RUSTJX_ADDR", "127.0.0.1:0")
            .env_remove("RUSTJX_PUBLIC_URL")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let lines = output_lines(&mut server);
    let address = listening(&lines, Duration::from_secs(5)).expect("server startup timed out");
    let connect = |request: &[u8]| {
        let mut stream = TcpStream::connect(&address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream.write_all(request).unwrap();
        BufReader::new(stream)
    };
    let mut events = connect(b"GET /_rustjx/revalidation HTTP/1.0\r\nHost: localhost\r\n\r\n");
    assert!(
        events
            .by_ref()
            .lines()
            .map_while(Result::ok)
            .any(|line| line == "data: reset")
    );
    // 100 Continue confirms the handler has started reading this request.
    let mut ordinary = connect(b"POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: 4\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n");
    let mut line = String::new();
    ordinary.read_line(&mut line).unwrap();
    assert!(line.starts_with("HTTP/1.1 100"));
    assert!(
        Command::new("kill")
            .args(["-TERM", &server.0.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    events.read_to_end(&mut Vec::new()).unwrap();
    ordinary.get_mut().write_all(b"done").unwrap();
    let mut response = String::new();
    ordinary.read_to_string(&mut response).unwrap();
    assert!(response.contains("HTTP/1.1 200"));
    assert!(response.ends_with("done"));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = server.0.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(
            Instant::now() < deadline,
            "server did not exit after draining"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn silent_child_has_a_startup_deadline() {
    let mut child = Server(
        Command::new("sleep")
            .arg("60")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    assert!(listening(&output_lines(&mut child), Duration::from_millis(50)).is_none());
    drop(child);
}

#[test]
fn caller_owned_shutdown_bounds_stalled_writes_and_preserves_signal_ownership() {
    use std::os::unix::process::ExitStatusExt;
    const CHILD: &str = "RUSTJX_DRAIN_TEST_CHILD";
    if std::env::var_os(CHILD).is_some() {
        use axum::{
            response::{Sse, sse::Event},
            routing::get,
        };
        let (stop, signal) = tokio::sync::oneshot::channel();
        let stop = std::sync::Arc::new(std::sync::Mutex::new(Some(stop)));
        // A finite event larger than the socket send buffer leaves a pending transport write.
        let app = App::new(
            "en",
            Assets {
                server: "",
                client: "",
                styles: "",
                pages: &[],
            },
        )
        .shutdown_timeout(Duration::from_millis(250))
        .api(
            "/snapshot",
            get(|| async {
                let event = Event::default().data("x".repeat(16 * 1024 * 1024));
                Sse::new(futures_util::stream::iter([Ok::<
                    _,
                    std::convert::Infallible,
                >(event)]))
            }),
        )
        .api(
            "/stop",
            get(move || {
                let stop = stop.clone();
                async move {
                    stop.lock().unwrap().take().unwrap().send(()).unwrap();
                    "finished"
                }
            }),
        );
        let result = app.serve_with_shutdown("127.0.0.1:0", async { signal.await.unwrap() });
        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
        println!("drained");
        loop {
            std::thread::park();
        }
    }
    let mut child = Server(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "caller_owned_shutdown_bounds_stalled_writes_and_preserves_signal_ownership",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("RUSTJX_ADDR", "127.0.0.1:0")
            .env_remove("RUSTJX_PUBLIC_URL")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let lines = output_lines(&mut child);
    let limit = Duration::from_secs(5);
    let address = listening(&lines, limit).expect("server startup timed out");
    let mut slow = BufReader::new(TcpStream::connect(&address).unwrap());
    slow.get_ref().set_read_timeout(Some(limit)).unwrap();
    slow.get_mut()
        .write_all(b"GET /snapshot HTTP/1.0\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let mut status = String::new();
    slow.read_line(&mut status).unwrap();
    assert!(status.contains("200"));
    let mut normal = TcpStream::connect(&address).unwrap();
    normal.set_read_timeout(Some(limit)).unwrap();
    normal
        .write_all(b"GET /stop HTTP/1.0\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let mut response = String::new();
    normal.read_to_string(&mut response).unwrap();
    assert!(response.ends_with("finished"));
    assert_eq!(lines.recv_timeout(limit).unwrap(), "drained");
    // Process still lives, but closing its private runtime closed the transport.
    assert!(std::io::copy(&mut slow, &mut std::io::sink()).unwrap() < 16 * 1024 * 1024);
    assert!(
        Command::new("kill")
            .args(["-TERM", &child.0.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            assert_eq!(status.signal(), Some(15));
            break;
        }
        assert!(
            Instant::now() < deadline,
            "caller lost default signal handling"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn deadline_cuts_off_a_socket_before_a_busy_handler_yields() {
    const CHILD: &str = "RUSTJX_BUSY_HANDLER_TEST";
    let limit = Duration::from_secs(8);
    if std::env::var_os(CHILD).is_some() {
        let (stop, shutdown) = tokio::sync::oneshot::channel();
        let stop = std::sync::Arc::new(std::sync::Mutex::new(Some(stop)));
        let (release, gate) = std::sync::mpsc::channel::<()>();
        let gate = std::sync::Arc::new(std::sync::Mutex::new(gate));
        let app = App::new(
            "en",
            Assets {
                server: "",
                client: "",
                styles: "",
                pages: &[],
            },
        )
        .shutdown_timeout(Duration::from_millis(100))
        .api(
            "/busy",
            axum::routing::get(move || {
                let gate = gate.clone();
                let stop = stop.clone();
                async move {
                    stop.lock().unwrap().take().unwrap().send(()).unwrap();
                    gate.lock().unwrap().recv_timeout(limit).unwrap();
                    "released"
                }
            }),
        );
        let result = app.serve_with_shutdown("127.0.0.1:0", async { shutdown.await.unwrap() });
        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
        println!("timed out");
        std::io::stdin().read_exact(&mut [0]).unwrap();
        release.send(()).unwrap();
        return;
    }
    let mut child = Server(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "deadline_cuts_off_a_socket_before_a_busy_handler_yields",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("TOKIO_WORKER_THREADS", "1")
            .env("RUSTJX_ADDR", "127.0.0.1:0")
            .env_remove("RUSTJX_PUBLIC_URL")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let lines = output_lines(&mut child);
    let addr = listening(&lines, limit).unwrap();
    let mut socket = TcpStream::connect(addr).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    socket
        .write_all(b"GET /busy HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    assert_eq!(lines.recv_timeout(limit).unwrap(), "timed out");
    assert_eq!(socket.read(&mut [0]).unwrap(), 0);
    child.0.stdin.as_mut().unwrap().write_all(b"x").unwrap();
}

#[test]
fn public_async_entry_drains_its_own_ephemeral_listener() {
    const CHILD: &str = "RUSTJX_ASYNC_ENTRY_TEST";
    let limit = Duration::from_secs(5);
    if std::env::var_os(CHILD).is_some() {
        let (stop, shutdown) = tokio::sync::oneshot::channel::<()>();
        let stop = std::sync::Arc::new(std::sync::Mutex::new(Some(stop)));
        let app = App::new(
            "en",
            Assets {
                server: "",
                client: "",
                styles: "",
                pages: &[],
            },
        )
        .api(
            "/stop",
            post(move || {
                let trigger = stop.lock().unwrap().take();
                async move {
                    trigger.unwrap().send(()).unwrap();
                    "drained"
                }
            }),
        );
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(
                app.serve_async_with_shutdown("127.0.0.1:0", async { shutdown.await.unwrap() }),
            )
            .unwrap();
        return;
    }
    let mut child = Server(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "public_async_entry_drains_its_own_ephemeral_listener",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env_remove("RUSTJX_ADDR")
            .env_remove("RUSTJX_PUBLIC_URL")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let address = listening(&output_lines(&mut child), limit).unwrap();
    let mut stream = TcpStream::connect(address).unwrap();
    stream.set_read_timeout(Some(limit)).unwrap();
    stream
        .write_all(b"POST /stop HTTP/1.0\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n")
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(response.ends_with("drained"));
    let deadline = Instant::now() + limit;
    while child.0.try_wait().unwrap().is_none() {
        assert!(
            Instant::now() < deadline,
            "async serving future did not finish"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(child.0.wait().unwrap().success());
}
