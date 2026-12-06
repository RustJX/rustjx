use std::{future::Future, io, net::SocketAddr, time::Duration};

use tokio::{net::TcpListener, sync::oneshot};
use url::Url;

use crate::{App, metadata::public_url_allowed, transport::Connections};

/// Stack size used for Tokio workers that parse and render React bundles with Boa.
pub const SSR_STACK_SIZE: usize = 8 * 1024 * 1024;

impl App {
    /// Process-lifetime entry point. Tokio installs process-wide signal handlers on Unix.
    pub fn serve(self, default_address: &str) -> io::Result<()> {
        self.run(default_address, shutdown_signal)
    }

    /// Run on a private SSR runtime with a caller-owned shutdown future.
    /// This entry point installs no process signal handlers.
    pub fn serve_with_shutdown(
        self,
        default_address: &str,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> io::Result<()> {
        self.run(default_address, || Ok(shutdown))
    }

    /// Await the built-in server from a Tokio host, including a current-thread runtime.
    pub async fn serve_async_with_shutdown(
        self,
        address: impl Into<String>,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> io::Result<()> {
        let address = address.into();
        let (cancel, cancelled) = oneshot::channel::<()>();
        let (done, result) = oneshot::channel();
        std::thread::Builder::new()
            .name("rustjx-server".into())
            .spawn(move || {
                let result = self.run_private(&address, || {
                    Ok(async move {
                        tokio::select! {
                            _ = cancelled => {},
                            _ = shutdown => {},
                        }
                    })
                });
                let _ = done.send(result);
            })?;
        // Dropping this future closes the cancellation channel, including during startup.
        let result = result.await.map_err(io::Error::other)?;
        drop(cancel);
        result
    }

    fn run<F>(self, default_address: &str, setup: impl FnOnce() -> io::Result<F>) -> io::Result<()>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(io::Error::other(
                "use App::serve_async_with_shutdown or App::into_router inside a Tokio runtime",
            ));
        }
        self.run_private(default_address, setup)
    }

    fn run_private<F>(
        self,
        default_address: &str,
        setup: impl FnOnce() -> io::Result<F>,
    ) -> io::Result<()>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .thread_stack_size(SSR_STACK_SIZE)
            .enable_all()
            .build()?;
        let result = runtime.block_on(async {
            let address = std::env::var("RUSTJX_ADDR").unwrap_or_else(|_| default_address.into());
            let listener = TcpListener::bind(address).await?;
            let local = listener.local_addr()?;
            let url = public_origin(local, std::env::var("RUSTJX_PUBLIC_URL").ok())?;
            let shutdown = setup()?;
            let cache = self.revalidator();
            let timeout = self.drain_timeout;
            let (stop, stopping) = oneshot::channel();
            let router = self.into_router(url);
            println!("RustJX http://{local}");
            let connections = Connections::default();
            let server = axum::serve(connections.listen(listener), router)
                .with_graceful_shutdown(async {
                    let _ = stopping.await;
                })
                .into_future();
            tokio::pin!(server);
            tokio::select! {
                result = &mut server => return result,
                _ = shutdown => {}
            }
            cache.close_streams();
            let _ = stop.send(());
            // The runtime's I/O and timer drivers can both be occupied by a
            // handler poll. Wake the serving thread independently at the deadline.
            let (cancel, cancelled) = std::sync::mpsc::channel::<()>();
            let (expired, deadline) = oneshot::channel();
            let timer = std::thread::Builder::new()
                .name("rustjx-drain".into())
                .spawn(move || {
                    if cancelled.recv_timeout(timeout)
                        == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    {
                        let _ = expired.send(());
                    }
                });
            if let Err(error) = timer {
                connections.close();
                return Err(error);
            }
            let result = tokio::select! {
                biased;
                result = &mut server => result,
                _ = deadline => {
                    connections.close();
                    Err(io::Error::new(io::ErrorKind::TimedOut, "server drain deadline expired"))
                }
            };
            drop(cancel);
            result
        });
        // A handler or blocking worker may still be running after transport cutoff.
        runtime.shutdown_timeout(Duration::ZERO);
        result
    }
}

fn public_origin(local: SocketAddr, configured: Option<String>) -> io::Result<Url> {
    let origin = match configured {
        Some(origin) => origin,
        None if local.ip().is_unspecified() => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "set RUSTJX_PUBLIC_URL when binding to a wildcard address",
            ));
        }
        None => format!("http://{local}"),
    };
    let url = Url::parse(&origin).map_err(io::Error::other)?;
    if !public_url_allowed(&url) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a credential-free HTTP(S) public URL with a concrete host",
        ));
    }
    Ok(url)
}

#[cfg(unix)]
fn shutdown_signal() -> io::Result<impl Future<Output = ()>> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    Ok(async move {
        tokio::select! { _ = interrupt.recv() => {}, _ = terminate.recv() => {} }
    })
}

#[cfg(windows)]
fn shutdown_signal() -> io::Result<impl Future<Output = ()>> {
    let mut interrupt = tokio::signal::windows::ctrl_c()?;
    let mut close = tokio::signal::windows::ctrl_break()?;
    Ok(async move {
        tokio::select! { _ = interrupt.recv() => {}, _ = close.recv() => {} }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wildcard_listeners_require_a_concrete_public_origin() {
        for bind in ["0.0.0.0:8080", "[::]:8080"] {
            let local = bind.parse().unwrap();
            assert!(
                public_origin(local, None)
                    .unwrap_err()
                    .to_string()
                    .contains("RUSTJX_PUBLIC_URL")
            );
            let base = public_origin(local, Some("https://blog.example".into())).unwrap();
            let metadata = crate::Metadata {
                canonical: Some("/posts".into()),
                ..Default::default()
            };
            assert!(metadata.head(&base).contains("https://blog.example/posts"));
            assert!(public_origin(local, Some(format!("http://{local}"))).is_err());
        }
        let local = "127.0.0.1:8080".parse().unwrap();
        assert_eq!(
            public_origin(local, None).unwrap().as_str(),
            "http://127.0.0.1:8080/"
        );
    }
}
