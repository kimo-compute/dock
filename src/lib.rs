//! lanserve — a fast, cross-platform, read-only HTTP file server.
//!
//! Library surface used by the binary and the integration tests.

pub mod cli;
pub mod conditional;
pub mod config;
pub mod directory_listing;
pub mod error;
pub mod filename;
pub mod filesystem;
pub mod handler;
pub mod logging;
pub mod mime;
pub mod network;
pub mod ranges;
pub mod response;
pub mod security;
pub mod server;
pub mod streaming;
pub mod util;

/// Version of the package (from Cargo).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
