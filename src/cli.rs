//! Command-line interface (clap 4 derive).
//!
//! Mirrors the spec's argument surface exactly, plus the tuning flags
//! documented in the architecture record (D10).

use clap::{ArgGroup, Parser};
use std::path::PathBuf;

/// A fast, cross-platform, read-only HTTP file server for your local network.
#[derive(Debug, Clone, Parser)]
#[command(
    name = "lanserve",
    version,
    about = "Serve a directory over HTTP to your local network.",
    long_about = "lanserve serves the files of a directory over HTTP, with\n\
directory listings like Apache autoindex, Range and conditional requests,\n\
and bounded-memory streaming. Read-only by construction: there is no\n\
upload or delete endpoint. Default bind is loopback-only; use --lan or\n\
--host 0.0.0.0 to share with your network.",
    disable_help_flag = false,
    arg_required_else_help = false
)]
#[command(group(
    ArgGroup::new("lan-or-host").args(&["lan", "host"]),
))]
pub struct Cli {
    /// Directory to serve (default: current directory)
    #[arg(value_name = "DIRECTORY")]
    pub directory: Option<PathBuf>,

    /// Port to listen on (default: 8080)
    #[arg(short = 'p', long, value_name = "PORT", default_value_t = 8080u16)]
    pub port: u16,

    /// Address to bind (IP or hostname; default: 127.0.0.1)
    #[arg(short = 'H', long, value_name = "HOST", default_value = "127.0.0.1")]
    pub host: String,

    /// Share on the LAN: bind all interfaces (alias for --host 0.0.0.0)
    #[arg(long)]
    pub lan: bool,

    /// Do not generate directory listings (directories return 403)
    #[arg(long)]
    pub no_index: bool,

    /// Include hidden files in listings and allow fetching them
    #[arg(long)]
    pub hidden: bool,

    /// Follow in-root symlinks (out-of-root targets are always refused)
    #[arg(long)]
    pub follow_symlinks: bool,

    /// Accepted for CLI symmetry; the server is read-only by construction
    #[arg(long)]
    pub read_only: bool,

    /// File streaming buffer size in KiB (default: 64)
    #[arg(long, value_name = "KIB", default_value_t = 64u32)]
    pub buffer_size: u32,

    /// Maximum concurrent file streams (default: 16)
    #[arg(long, value_name = "N", default_value_t = 16u16)]
    pub concurrent_downloads: u16,

    /// Suppress log output (errors only)
    #[arg(short = 'q', long)]
    pub quiet: bool,

    /// Verbose logging (one line per request)
    #[arg(short = 'v', long)]
    pub verbose: bool,
}

impl Cli {
    /// Effective verbosity (quiet wins over verbose is rejected in
    /// Config::from_cli; here we only need a best-effort value).
    pub fn verbosity(&self) -> crate::logging::Verbosity {
        use crate::logging::Verbosity;
        if self.quiet {
            Verbosity::Quiet
        } else if self.verbose {
            Verbosity::Verbose
        } else {
            Verbosity::Normal
        }
    }
}
