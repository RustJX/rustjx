// Keep one control handle per live connection so a drain timeout can shut down
// the socket independently of the task polling the application handler.
use std::{
    io::{self, IoSlice},
    net::{Shutdown, SocketAddr},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};

use axum::serve::Listener;
use slab::Slab;
use socket2::{SockRef, Socket};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
};

#[derive(Clone, Default)]
pub(crate) struct Connections(Arc<Mutex<Slab<Socket>>>);

impl Connections {
    pub(crate) fn close(&self) {
        for (_, socket) in self.0.lock().unwrap().iter() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }

    pub(crate) fn listen(&self, listener: TcpListener) -> impl Listener<Addr = SocketAddr> {
        TrackedListener(listener, self.clone())
    }
}

struct TrackedListener(TcpListener, Connections);

impl Listener for TrackedListener {
    type Addr = SocketAddr;
    type Io = Connection;

    async fn accept(&mut self) -> (Connection, SocketAddr) {
        loop {
            let (stream, peer) = Listener::accept(&mut self.0).await;
            match SockRef::from(&stream).try_clone() {
                Ok(socket) => {
                    let id = self.1.0.lock().unwrap().insert(socket);
                    return (
                        Connection {
                            stream,
                            id,
                            connections: self.1.clone(),
                        },
                        peer,
                    );
                }
                Err(error) => {
                    eprintln!("RustJX could not track a connection: {error}");
                    drop(stream);
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.local_addr()
    }
}

struct Connection {
    stream: TcpStream,
    id: usize,
    connections: Connections,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.connections.0.lock().unwrap().remove(self.id);
    }
}

impl AsyncRead for Connection {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for Connection {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }
    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write_vectored(cx, bufs)
    }
    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}
