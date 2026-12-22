//! The accept loop and graceful shutdown (D2, D11).
//!
//! One `TcpListener`; each accepted connection is served by hyper's
//! HTTP/1.1 connection builder in its own spawned task and registered
//! with a `GracefulShutdown` watcher. SIGINT/SIGTERM stop the accept
//! loop, then `graceful.shutdown()` races a 10 s hard limit.

use crate::error::ServeError;
use crate::handler::{self, ServiceState};
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::server::graceful::GracefulShutdown;
use std::time::Duration;
use tokio::net::TcpListener;

/// Hard cap on how long shutdown waits for in-flight transfers.
const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(10);

/// Run the server until the shutdown signal fires.
pub async fn run(
    state: ServiceState,
    listener: TcpListener,
    shutdown_signal: impl std::future::Future<Output = ()>,
) -> Result<(), ServeError> {
    let graceful = GracefulShutdown::new();
    let mut conn_builder = http1::Builder::new();
    conn_builder
        .keep_alive(true)
        .timer(TokioTimer::new())
        .header_read_timeout(Duration::from_secs(30));

    tokio::pin!(shutdown_signal);

    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, _peer) = match accepted {
                    Ok(c) => c,
                    Err(e) => {
                        // Transient accept errors (EMFILE etc.): back off
                        // briefly instead of a hot loop.
                        tracing::warn!("accept error: {e}");
                        tokio::time::sleep(Duration::from_millis(250)).await;
                        continue;
                    }
                };
                let state = state.clone();
                let io = TokioIo::new(stream);
                let conn = conn_builder.serve_connection(
                    io,
                    hyper::service::service_fn(move |req| {
                        handler::handle(state.clone(), req)
                    }),
                );
                // Watch the raw Connection future (it implements
                // GracefulConnection); it resolves to Result<(), hyper::Error>.
                let watched = graceful.watch(conn);
                tokio::spawn(async move {
                    if let Err(e) = watched.await {
                        // Client-side disconnects are ordinary operation.
                        tracing::debug!("connection closed: {e}");
                    }
                });
            }
            _ = &mut shutdown_signal => {
                tracing::info!(
                    "shutting down, waiting up to {SHUTDOWN_DEADLINE:?} for in-flight transfers"
                );
                drop(listener);
                break;
            }
        }
    }

    tokio::select! {
        _ = graceful.shutdown() => {
            tracing::info!("all connections closed");
        }
        _ = tokio::time::sleep(SHUTDOWN_DEADLINE) => {
            tracing::warn!("graceful shutdown deadline reached; dropping remaining connections");
        }
    }
    Ok(())
}

/// Resolve a bind address string to a `TcpListener`, with a clear error
/// for the common port-in-use case.
pub async fn bind(addr: &str) -> Result<TcpListener, ServeError> {
    TcpListener::bind(addr)
        .await
        .map_err(|e| classify_bind_error(addr, e))
}

fn classify_bind_error(addr: &str, e: std::io::Error) -> ServeError {
    match e.kind() {
        std::io::ErrorKind::AddrInUse | std::io::ErrorKind::AddrNotAvailable => {
            ServeError::BindFailed {
                addr: addr.to_string(),
                source: e,
            }
        }
        _ => ServeError::Io(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn binds_ephemeral_port() {
        let l = bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        assert_ne!(port, 0);
    }

    #[tokio::test]
    async fn bind_conflict_is_classified() {
        let a = bind("127.0.0.1:0").await.unwrap();
        let port = a.local_addr().unwrap().port();
        let second = bind(&format!("127.0.0.1:{port}")).await;
        match second {
            Err(ServeError::BindFailed { .. }) => {}
            other => panic!("expected BindFailed, got {other:?}"),
        }
    }
}
