//! Error types for lanserve.
//!
//! Startup errors ([`ServeError`]) abort the process with a diagnostic.
//! Request errors ([`RequestError`]) are mapped to HTTP status codes by the
//! handler and logged at an appropriate level; they never panic.

use std::fmt;

/// Errors that prevent the server from starting or keep it from serving.
#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    #[error("directory not found: {0}")]
    DirectoryNotFound(String),
    #[error("not a directory: {0}")]
    NotADirectory(String),
    #[error("no read permission for directory: {0}")]
    NoReadPermission(String),
    #[error("failed to bind {addr}: {source}")]
    BindFailed {
        addr: String,
        #[source]
        source: std::io::Error,
    },
    #[error("could not resolve host: {0}")]
    HostResolution(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl ServeError {
    /// The exit code the process should use for this startup error.
    pub fn exit_code(&self) -> i32 {
        1
    }
}

/// Errors raised while handling a single HTTP request.
///
/// Each variant maps onto one HTTP response status; the handler converts
/// with [`RequestError::status`] and a short human message with
/// [`RequestError::client_message`].
#[derive(Debug, thiserror::Error)]
pub enum RequestError {
    /// The request path is syntactically invalid (bad escape, NUL byte, ...).
    #[error("invalid request path")]
    InvalidPath,
    /// The resolved path escapes the shared root.
    #[error("path escapes the shared root")]
    Traversal,
    /// The path resolves to nothing under the root.
    #[error("not found")]
    NotFound,
    /// The OS denied access to a file or directory.
    #[error("permission denied")]
    PermissionDenied,
    /// The method is not implemented for this resource.
    #[error("method not allowed")]
    MethodNotAllowed,
    /// Directory listings are disabled (--no-index).
    #[error("directory listing disabled")]
    ListingDisabled,
    /// The Range header is syntactically valid but unsatisfiable.
    #[error("range not satisfiable")]
    RangeNotSatisfiable,
    /// Reading the file failed while streaming.
    #[error("file read error: {0}")]
    ReadFailed(String),
    /// The file disappeared or changed while it was being opened or read.
    #[error("file vanished mid-transfer")]
    FileVanished,
    /// Too many concurrent downloads; the stream permit was lost.
    #[error("server busy")]
    Busy,
}

impl RequestError {
    /// HTTP status code for this error.
    pub fn status(&self) -> http::StatusCode {
        match self {
            RequestError::InvalidPath => http::StatusCode::BAD_REQUEST,
            RequestError::Traversal => http::StatusCode::NOT_FOUND,
            RequestError::NotFound => http::StatusCode::NOT_FOUND,
            RequestError::PermissionDenied => http::StatusCode::FORBIDDEN,
            RequestError::MethodNotAllowed => http::StatusCode::METHOD_NOT_ALLOWED,
            RequestError::ListingDisabled => http::StatusCode::FORBIDDEN,
            RequestError::RangeNotSatisfiable => http::StatusCode::RANGE_NOT_SATISFIABLE,
            RequestError::ReadFailed(_) => http::StatusCode::INTERNAL_SERVER_ERROR,
            RequestError::FileVanished => http::StatusCode::NOT_FOUND,
            RequestError::Busy => http::StatusCode::SERVICE_UNAVAILABLE,
        }
    }

    /// Short human-readable line for the error page body.
    pub fn client_message(&self) -> &str {
        match self {
            RequestError::InvalidPath => "The request path is invalid.",
            RequestError::Traversal => "Not found.",
            RequestError::NotFound => "Not found.",
            RequestError::PermissionDenied => "Permission denied.",
            RequestError::MethodNotAllowed => "Method not allowed.",
            RequestError::ListingDisabled => "Directory listing is disabled on this server.",
            RequestError::RangeNotSatisfiable => "Requested range is not satisfiable.",
            RequestError::ReadFailed(_) => "Internal server error.",
            RequestError::FileVanished => "The file is no longer available.",
            RequestError::Busy => "The server is busy (too many concurrent downloads).",
        }
    }
}

impl From<std::io::Error> for RequestError {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::NotFound => RequestError::NotFound,
            std::io::ErrorKind::PermissionDenied => RequestError::PermissionDenied,
            _ => RequestError::ReadFailed(e.to_string()),
        }
    }
}

/// Enables printing a startup error without the noise of a full backtrace.
pub struct DisplayServeError<'a>(pub &'a ServeError);

impl fmt::Display for DisplayServeError<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}
