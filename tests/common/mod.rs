//! Shared integration-test harness: starts the real server on an
//! ephemeral loopback port and hands out a base URL plus a hyper client.

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use lanserve::config::Config;
use lanserve::handler::ServiceState;
use lanserve::logging::Verbosity;
use std::path::PathBuf;

/// A running test server: base URL string and its config root.
pub struct TestServer {
    pub base: String,
    pub root: PathBuf,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Configure a server for `tag` with the given config overrides.
pub fn config_for(tag: &str, customize: impl FnOnce(&mut Config)) -> Config {
    let root = std::env::temp_dir().join(format!("lanserve-it-{tag}"));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut config = Config {
        root,
        host: "127.0.0.1".into(),
        port: 0,
        allow_index: true,
        show_hidden: false,
        follow_symlinks: false,
        buffer_size: 65536,
        concurrent_downloads: 16,
        verbosity: Verbosity::Quiet,
        lan_exposed: false,
    };
    customize(&mut config);
    config
}

/// Spawn the server on an ephemeral port; returns the base URL.
pub async fn start(config: Config) -> TestServer {
    let root = config.root.clone();
    let state = ServiceState::new(config);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(lanserve::server::run(
        state,
        listener,
        std::future::pending(),
    ));
    // Keep the server task alive for the lifetime of the TestServer.
    std::mem::forget(server);
    TestServer {
        base: format!("http://127.0.0.1:{port}"),
        root,
    }
}

/// HTTP GET returning (status, headers, body bytes) for a path + headers.
pub async fn get(
    base: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> (u16, http::HeaderMap, Bytes) {
    let client: Client<_, Full<Bytes>> = Client::builder(TokioExecutor::new()).build_http();
    let uri: hyper::Uri = format!("{base}{path}").parse().unwrap();
    let mut req = hyper::Request::builder().uri(uri);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = client
        .request(req.body(Full::<Bytes>::new(Bytes::new())).unwrap())
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let header_map = resp.headers().clone();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, header_map, bytes)
}

/// Issue a request with an arbitrary method.
// Each test binary compiles this module; only some binaries use `method`.
#[allow(dead_code)]
pub async fn method(base: &str, path: &str, method: &str) -> (u16, http::HeaderMap, Bytes) {
    let client: Client<_, Full<Bytes>> = Client::builder(TokioExecutor::new()).build_http();
    let uri: hyper::Uri = format!("{base}{path}").parse().unwrap();
    let resp = client
        .request(
            hyper::Request::builder()
                .method(method)
                .uri(uri)
                .body(Full::<Bytes>::new(Bytes::new()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let header_map = resp.headers().clone();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, header_map, bytes)
}
