//! HTTP response construction helpers.

use crate::directory_listing::status_page;
use http::{HeaderValue, StatusCode};
use http_body_util::Full;
use std::io;

/// The body type used across all non-streaming responses.
pub type Body = Full<bytes::Bytes>;

/// Build an HTML status page response (404, 405, ...).
pub fn html_status(status: StatusCode, message: &str) -> http::Response<Body> {
    let page = status_page(status.as_str(), message);
    let mut resp = http::Response::builder()
        .status(status)
        .header("Content-Type", "text/html; charset=utf-8")
        .body(Full::new(bytes::Bytes::from(page)))
        .expect("static headers are always valid");
    if status == StatusCode::METHOD_NOT_ALLOWED {
        resp.headers_mut()
            .insert("Allow", HeaderValue::from_static("GET, HEAD"));
    }
    resp
}

/// A `204`-style empty response (for HEAD bodies).
pub fn empty(status: StatusCode) -> http::Response<Body> {
    http::Response::builder()
        .status(status)
        .body(Full::new(bytes::Bytes::new()))
        .expect("static response is always valid")
}

/// Log a stream failure at the right level (client disconnects are not
/// errors).
pub fn log_stream_error(io_err: &io::Error) {
    match io_err.kind() {
        io::ErrorKind::BrokenPipe
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::UnexpectedEof => {
            tracing::debug!("client disconnected mid-transfer: {io_err}")
        }
        _ => tracing::warn!("download stream failed: {io_err}"),
    }
}
