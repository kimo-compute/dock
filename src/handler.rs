//! Request handler: method dispatch, path resolution, conditionals,
//! ranges, and streaming (D2–D7).
//!
//! GET/HEAD are served; every other method gets `405` with `Allow`.
//! Paths are decoded, split, and validated before any filesystem access;
//! the resolver then walks components with openat confinement.

use crate::conditional::{self, ETag};
use crate::config::Config;
use crate::error::RequestError;
use crate::filesystem::{self, FileEntry, Resolved};
use crate::mime;
use crate::ranges::{self, RangeOutcome};
use crate::response;
use crate::security::{decode_path, split_components};
use crate::streaming;
use bytes::Bytes;
use http::{HeaderMap, HeaderValue, Method, Request, Response, StatusCode};
use http_body_util::{combinators::BoxBody, BodyExt, Full};
use std::sync::Arc;
use std::time::SystemTime;

/// The response body type of the service.
pub type RespBody = BoxBody<Bytes, std::io::Error>;

/// Shared service state (config + download semaphore).
#[derive(Clone)]
pub struct ServiceState {
    pub config: Arc<Config>,
    pub downloads: Arc<tokio::sync::Semaphore>,
}

impl ServiceState {
    pub fn new(config: Config) -> Self {
        let downloads = tokio::sync::Semaphore::new(config.concurrent_downloads);
        Self {
            config: Arc::new(config),
            downloads: Arc::new(downloads),
        }
    }
}

/// Handle one request.
///
/// Takes the state by value so the returned future is `'static` (the
/// connection builder requires it); `ServiceState` is two Arc clones.
pub async fn handle(
    state: ServiceState,
    req: Request<hyper::body::Incoming>,
) -> Result<Response<RespBody>, std::convert::Infallible> {
    let started = std::time::Instant::now();
    let method = req.method().clone();
    let uri = req.uri().clone();

    let result = inner(&state, &method, &uri, req.headers()).await;

    // Access log line (DEBUG level; only in --verbose mode).
    let (status, len) = match &result {
        Ok(resp) => (
            resp.status().as_u16(),
            resp.headers()
                .get(http::header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0),
        ),
        Err(e) => (e.status().as_u16(), 0),
    };
    tracing::debug!(
        "{} {} -> {} ({} bytes, {} ms)",
        method,
        uri.path(),
        status,
        len,
        started.elapsed().as_millis()
    );

    match result {
        Ok(resp) => Ok(resp),
        Err(e) => {
            if !is_expected_client_error(&e) {
                tracing::warn!("{} {}: {}", method, uri.path(), e);
            }
            let resp = response::html_status(e.status(), e.client_message());
            Ok(resp.map(|body| BoxBody::new(body.map_err(|never| match never {}))))
        }
    }
}

/// Errors that are part of normal operation and not worth a warning.
fn is_expected_client_error(e: &RequestError) -> bool {
    matches!(
        e,
        RequestError::NotFound
            | RequestError::Traversal
            | RequestError::MethodNotAllowed
            | RequestError::InvalidPath
            | RequestError::ListingDisabled
            | RequestError::RangeNotSatisfiable
    )
}

/// The actual dispatch after method classification.
async fn inner(
    state: &ServiceState,
    method: &Method,
    uri: &http::Uri,
    headers: &HeaderMap<HeaderValue>,
) -> Result<Response<RespBody>, RequestError> {
    if method != Method::GET && method != Method::HEAD {
        return Err(RequestError::MethodNotAllowed);
    }
    let head_only = method == Method::HEAD;

    // Query strings are not part of the file path.
    let raw_path = uri.path();

    // Decode + validate + split.
    let decoded = decode_path(raw_path)?;
    let components = split_components(&decoded)?;

    // Resolve under the root with confinement.
    let resolved = filesystem::resolve(&state.config, &components)?;

    match resolved {
        Resolved::Directory(dir) => {
            if !state.config.allow_index {
                return Err(RequestError::ListingDisabled);
            }
            serve_directory(state, &dir, &components, headers)
        }
        Resolved::File(file) => serve_file(state, file, headers, head_only).await,
    }
}

/// Serve a generated directory listing with its own validators.
fn serve_directory(
    state: &ServiceState,
    dir: &filesystem::DirEntry,
    components: &[String],
    headers: &HeaderMap<HeaderValue>,
) -> Result<Response<RespBody>, RequestError> {
    // Directory validators.
    let modified = dir.modified;
    let etag = ETag::for_file(0, modified);
    let cond = conditional::evaluate(
        get(headers, "if-none-match"),
        get(headers, "if-modified-since"),
        &etag,
        modified,
    );
    if cond == conditional::Conditional::NotModified {
        return Ok(not_modified(&etag, modified));
    }

    // Render listing.
    let url_path = components
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join("/");
    let html =
        crate::directory_listing::render_page(&dir.path, &url_path, state.config.show_hidden)?;

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header("Content-Type", "text/html; charset=utf-8")
        .header("Content-Length", html.len())
        .header("Accept-Ranges", "none")
        .header("Cache-Control", "private, max-age=0, must-revalidate");
    if let Some(m) = modified {
        builder = builder.header("Last-Modified", crate::util::http_date(m));
    }
    let body = Full::<Bytes>::new(Bytes::from(html)).map_err(|never| match never {});
    let resp = builder
        .body(BoxBody::new(body))
        .expect("listing headers are always valid");
    Ok(resp)
}

/// Serve an opened file: validators, ranges, streaming.
async fn serve_file(
    state: &ServiceState,
    file: FileEntry,
    headers: &HeaderMap<HeaderValue>,
    head_only: bool,
) -> Result<Response<RespBody>, RequestError> {
    let config = &state.config;
    let FileEntry {
        path,
        size,
        modified,
        file,
    } = file;
    if size == 0 {
        return serve_empty_file(path, modified, headers);
    }

    let etag = ETag::for_file(size, modified);
    let cond = conditional::evaluate(
        get(headers, "if-none-match"),
        get(headers, "if-modified-since"),
        &etag,
        modified,
    );
    if cond == conditional::Conditional::NotModified {
        return Ok(not_modified(&etag, modified));
    }

    // Ranges.
    let range_header = get(headers, "range");
    let outcome = match range_header {
        Some(raw) => ranges::parse(raw, size),
        None => RangeOutcome::None,
    };

    let mime = mime::resolve(&path);

    // RFC 9110 §14.4: a 416 must carry `Content-Range: bytes */size`.
    if let RangeOutcome::Unsatisfiable = outcome {
        return Ok(Response::builder()
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header("Content-Range", format!("bytes */{size}"))
            .header("Accept-Ranges", "bytes")
            .header("Cache-Control", "private, max-age=0, must-revalidate")
            .header("ETag", etag.header_value())
            .body(BoxBody::new(
                Full::<Bytes>::new(Bytes::new()).map_err(|never| match never {}),
            ))
            .expect("416 headers are always valid"));
    }

    // Acquire a download permit BEFORE building the response body so
    // overload is bounded (D7). The permit is held for the stream's life.
    let permit = state
        .downloads
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| RequestError::Busy)?;

    let (start, length, status, content_range_header) = match outcome {
        RangeOutcome::None => (0, size, StatusCode::OK, None),
        RangeOutcome::Satisfiable(r) => (
            r.start,
            r.len(),
            StatusCode::PARTIAL_CONTENT,
            Some(r.content_range()),
        ),
        RangeOutcome::Unsatisfiable => unreachable!("handled above"),
    };

    let mut builder = Response::builder()
        .status(status)
        .header("Content-Type", &mime.content_type)
        .header("Content-Length", length)
        .header("Accept-Ranges", "bytes")
        .header(
            "Content-Disposition",
            crate::filename::content_disposition(
                if mime.inline { "inline" } else { "attachment" },
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
                    .as_str(),
            ),
        )
        .header("Cache-Control", "private, max-age=0, must-revalidate")
        .header("ETag", etag.header_value());
    if let Some(m) = modified {
        builder = builder.header("Last-Modified", crate::util::http_date(m));
    }
    if let Some(cr) = content_range_header {
        builder = builder.header("Content-Range", cr);
    }
    if mime.sandbox {
        builder = builder.header("Content-Security-Policy", "sandbox");
    }

    if head_only {
        // HEAD: same headers, empty body. The permit is released with the
        // body drop below — no stream is created.
        drop(permit);
        let body = Full::<Bytes>::new(Bytes::new()).map_err(|never| match never {});
        return builder
            .body(BoxBody::new(body))
            .map_err(|e| RequestError::ReadFailed(e.to_string()));
    }

    let body = streaming::stream_window(file, start, length, config.buffer_size, permit);
    builder
        .body(BoxBody::new(body))
        .map_err(|e| RequestError::ReadFailed(e.to_string()))
}

/// Zero-byte files: 200 with Content-Length: 0 and no stream.
fn serve_empty_file(
    path: std::path::PathBuf,
    modified: Option<SystemTime>,
    headers: &HeaderMap<HeaderValue>,
) -> Result<Response<RespBody>, RequestError> {
    let etag = ETag::for_file(0, modified);
    let cond = conditional::evaluate(
        get(headers, "if-none-match"),
        get(headers, "if-modified-since"),
        &etag,
        modified,
    );
    if cond == conditional::Conditional::NotModified {
        return Ok(not_modified(&etag, modified));
    }

    let mime = mime::resolve(&path);
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header("Content-Type", &mime.content_type)
        .header("Content-Length", 0u64)
        .header("Accept-Ranges", "none")
        .header("ETag", etag.header_value())
        .header("Cache-Control", "private, max-age=0, must-revalidate")
        .header(
            "Content-Disposition",
            crate::filename::content_disposition(
                if mime.inline { "inline" } else { "attachment" },
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
                    .as_str(),
            ),
        );
    if let Some(m) = modified {
        builder = builder.header("Last-Modified", crate::util::http_date(m));
    }
    if mime.sandbox {
        builder = builder.header("Content-Security-Policy", "sandbox");
    }
    let body = Full::<Bytes>::new(Bytes::new()).map_err(|never| match never {});
    builder
        .body(BoxBody::new(body))
        .map_err(|e| RequestError::ReadFailed(e.to_string()))
}

/// 304 Not Modified with validators.
fn not_modified(etag: &ETag, modified: Option<SystemTime>) -> Response<RespBody> {
    let mut builder = Response::builder()
        .status(StatusCode::NOT_MODIFIED)
        .header("ETag", etag.header_value())
        .header("Cache-Control", "private, max-age=0, must-revalidate");
    if let Some(m) = modified {
        builder = builder.header("Last-Modified", crate::util::http_date(m));
    }
    let body = Full::<Bytes>::new(Bytes::new()).map_err(|never| match never {});
    builder
        .body(BoxBody::new(body))
        .expect("304 headers are always valid")
}

/// Read a header value as &str, if present.
fn get<'a>(headers: &'a HeaderMap<HeaderValue>, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}
