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
    let mut output = BufReader::new(server.0.stdout.take().unwrap());
    let address = output
        .by_ref()
        .lines()
        .map_while(Result::ok)
        .find_map(|line| line.strip_prefix("RustJX http://").map(str::to_owned))
        .unwrap();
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
