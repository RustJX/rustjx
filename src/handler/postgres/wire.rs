//! Bound individual PostgreSQL messages before the driver buffers a full row.
//! Track the ROLLBACK completion tag that the driver discards. No TLS on this adapter.
use super::{BODY_LIMIT, Connection};
use std::{
    io,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, ready},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_postgres::{
    Config, NoTls,
    config::{Host, SslMode, TargetSessionAttrs},
};

// Allow protocol metadata and binary encodings in addition to the JSON budget.
const MAX_MESSAGE: usize = BODY_LIMIT + 64 * 1024;

#[derive(Default)]
struct Frames {
    header: [u8; 5],
    used: usize,
    remaining: usize,
    rollback_candidate: bool,
    rolled_back: Arc<AtomicBool>,
}

impl Frames {
    fn accept(&mut self, mut chunk: &[u8]) -> bool {
        while !chunk.is_empty() {
            if self.remaining > 0 {
                let n = chunk.len().min(self.remaining);
                if self.rollback_candidate {
                    let tag = b"ROLLBACK\0";
                    let start = tag.len() - self.remaining;
                    self.rollback_candidate = chunk[..n] == tag[start..start + n];
                }
                self.remaining -= n;
                if self.remaining == 0 && self.header[0] == b'C' {
                    self.rolled_back
                        .store(self.rollback_candidate, Ordering::Release);
                }
                chunk = &chunk[n..];
                continue;
            }
            // One byte of message type then a big-endian size including the size field.
            let n = chunk.len().min(5 - self.used);
            self.header[self.used..self.used + n].copy_from_slice(&chunk[..n]);
            self.used += n;
            chunk = &chunk[n..];
            if self.used == 5 {
                let len = u32::from_be_bytes(self.header[1..].try_into().unwrap()) as usize;
                if !(4..=MAX_MESSAGE).contains(&len) {
                    return false;
                }
                self.remaining = len - 4;
                self.rollback_candidate =
                    self.header[0] == b'C' && self.remaining == b"ROLLBACK\0".len();
                self.used = 0;
            }
        }
        true
    }
}

struct Limited<S> {
    socket: S,
    frames: Frames,
    overflow: Arc<AtomicBool>,
}

impl<S: AsyncRead + Unpin> AsyncRead for Limited<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let start = buf.filled().len();
        ready!(Pin::new(&mut self.socket).poll_read(cx, buf))?;
        if !self.frames.accept(&buf.filled()[start..]) {
            buf.set_filled(start);
            self.overflow.store(true, Ordering::Release);
            return Poll::Ready(Err(io::ErrorKind::InvalidData.into()));
        }
        Poll::Ready(Ok(()))
    }
}
impl<S: AsyncWrite + Unpin> AsyncWrite for Limited<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.socket).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_shutdown(cx)
    }
}

async fn start<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    socket: S,
    config: &Config,
) -> Option<Connection> {
    let overflow = Arc::new(AtomicBool::new(false));
    let frames = Frames::default();
    let rolled_back = frames.rolled_back.clone();
    let limited = Limited {
        socket,
        frames,
        overflow: overflow.clone(),
    };
    let (client, driver) = config.connect_raw(limited, NoTls).await.ok()?;
    let conn = Connection {
        client,
        overflow,
        rolled_back,
        driver: tokio::spawn(async move {
            let _ = driver.await;
        }),
    };
    // connect_raw leaves the session preference check to the caller.
    let target = config.get_target_session_attrs();
    if target != TargetSessionAttrs::Any {
        let mode: String = conn
            .client
            .query_one("SHOW transaction_read_only", &[])
            .await
            .ok()?
            .try_get(0)
            .ok()?;
        if (mode == "on") != (target == TargetSessionAttrs::ReadOnly) {
            return None;
        }
    }
    Some(conn)
}

pub(super) async fn connect(config: &Config) -> Option<Connection> {
    if config.get_ssl_mode() == SslMode::Require || config.get_ports().len() > 1 {
        return None;
    }
    let port = config.get_ports().first().copied().unwrap_or(5432);
    let open = async {
        match config.get_hosts() {
            [Host::Tcp(addr)] => {
                let ip = addr.parse::<std::net::IpAddr>().ok()?;
                if !ip.is_loopback() {
                    return None;
                }
                let socket = tokio::net::TcpStream::connect((ip, port)).await.ok()?;
                socket.set_nodelay(true).ok()?;
                let sock = socket2::SockRef::from(&socket);
                #[cfg(target_os = "linux")]
                if let Some(duration) = config.get_tcp_user_timeout() {
                    sock.set_tcp_user_timeout(Some(*duration)).ok()?;
                }
                if config.get_keepalives() {
                    let mut policy =
                        socket2::TcpKeepalive::new().with_time(config.get_keepalives_idle());
                    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
                    if let Some(interval) = config.get_keepalives_interval() {
                        policy = policy.with_interval(interval);
                    }
                    #[cfg(any(target_os = "linux", target_os = "macos"))]
                    if let Some(retries) = config.get_keepalives_retries() {
                        policy = policy.with_retries(retries);
                    }
                    sock.set_tcp_keepalive(&policy).ok()?;
                }
                start(socket, config).await
            }
            #[cfg(unix)]
            [Host::Unix(dir)] if dir.is_absolute() => {
                let socket = tokio::net::UnixStream::connect(dir.join(format!(".s.PGSQL.{port}")))
                    .await
                    .ok()?;
                start(socket, config).await
            }
            _ => None,
        }
    };
    match config.get_connect_timeout() {
        Some(limit) => tokio::time::timeout(*limit, open).await.ok()?,
        None => open.await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_tag_survives_fragmented_reads_and_resets_on_commit() {
        let mut frames = Frames::default();
        for byte in b"C\0\0\0\rROLLBACK\0Z\0\0\0\x05I" {
            assert!(frames.accept(&[*byte]));
        }
        assert!(frames.rolled_back.load(Ordering::Acquire));
        assert!(frames.accept(b"C\0\0\0\x0bCOMMIT\0"));
        assert!(!frames.rolled_back.load(Ordering::Acquire));
        assert!(frames.accept(b"D\0\0\0\rROLLBACK\0"));
        assert!(!frames.rolled_back.load(Ordering::Acquire));
    }

    #[test]
    fn checks_split_headers_before_payload_arrives() {
        for split in 0..=5 {
            let mut frames = Frames::default();
            assert!(frames.accept(b"Z\0\0\0\x05ID\0\0\0\x06\0"));
            assert!(frames.accept(&[0]));
            let header = [b'D', 0, 0x20, 0, 4];
            let accepted = frames.accept(&header[..split]) && frames.accept(&header[split..]);
            assert!(!accepted);
        }
    }
}
