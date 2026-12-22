//! Logging setup: `tracing` with three verbosity presets.
//!
//! `--quiet`   → ERROR only
//! default     → INFO  (startup banner, warnings, errors)
//! `--verbose` → DEBUG (one line per request)

use tracing_subscriber::EnvFilter;

/// Verbosity of the terminal output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Verbosity {
    Quiet,
    #[default]
    Normal,
    Verbose,
}

impl Verbosity {
    /// The `RUST_LOG`-style filter directive for this verbosity.
    fn filter_directive(self) -> &'static str {
        match self {
            Verbosity::Quiet => "error",
            Verbosity::Normal => "info",
            Verbosity::Verbose => "debug",
        }
    }
}

/// Install the global tracing subscriber.
///
/// `RUST_LOG` overrides the preset for debugging convenience; an
/// unparsable value falls back to the preset.
pub fn init(verbosity: Verbosity) {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(verbosity.filter_directive()));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .without_time()
        .with_writer(std::io::stderr)
        .init();
}
