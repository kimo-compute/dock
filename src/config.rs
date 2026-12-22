//! Runtime configuration derived from CLI arguments.

use crate::cli::Cli;
use crate::error::ServeError;
use crate::logging::Verbosity;
use std::path::{Path, PathBuf};

/// Fully validated server configuration.
#[derive(Debug, Clone)]
pub struct Config {
    /// Absolute, lexically-normalized root directory (the root itself may
    /// be a symlink — it is canonicalized once at startup; see D1).
    pub root: PathBuf,
    /// Bind host string exactly as given (or the `--lan` default).
    pub host: String,
    pub port: u16,
    pub allow_index: bool,
    pub show_hidden: bool,
    pub follow_symlinks: bool,
    /// Streaming buffer size in bytes (validated: 4 KiB ..= 16 MiB).
    pub buffer_size: usize,
    /// Maximum simultaneous file streams.
    pub concurrent_downloads: usize,
    pub verbosity: Verbosity,
    /// True when the listener binds to something other than loopback
    /// (used to decide whether to print the LAN banner).
    pub lan_exposed: bool,
}

impl Config {
    /// Build a validated configuration from parsed CLI arguments.
    pub fn from_cli(cli: &Cli) -> Result<Self, ServeError> {
        let directory = cli.directory.clone().unwrap_or_default();
        let root = validate_root(&directory)?;

        if cli.quiet && cli.verbose {
            return Err(ServeError::DirectoryNotFound(
                "--quiet and --verbose are mutually exclusive".into(),
            ));
        }

        // --lan is sugar for --host 0.0.0.0; an explicit --host wins
        // (they are in the same clap ArgGroup, so only one can be given).
        let host = if cli.lan {
            "0.0.0.0".to_string()
        } else {
            cli.host.clone()
        };

        let verbosity = if cli.quiet {
            Verbosity::Quiet
        } else if cli.verbose {
            Verbosity::Verbose
        } else {
            Verbosity::Normal
        };

        let buffer_size = (cli.buffer_size as usize) * 1024;
        if !(4..=16 * 1024).contains(&cli.buffer_size) {
            return Err(ServeError::DirectoryNotFound(format!(
                "--buffer-size must be between 4 and 16384 KiB (got {})",
                cli.buffer_size
            )));
        }
        if cli.concurrent_downloads == 0 {
            return Err(ServeError::DirectoryNotFound(
                "--concurrent-downloads must be at least 1".into(),
            ));
        }

        let lan_exposed = host_is_non_loopback(&host);

        Ok(Config {
            root,
            host,
            port: cli.port,
            allow_index: !cli.no_index,
            show_hidden: cli.hidden,
            follow_symlinks: cli.follow_symlinks,
            buffer_size,
            concurrent_downloads: cli.concurrent_downloads as usize,
            verbosity,
            lan_exposed,
        })
    }

    /// Bind address string (`host:port`) for the listener.
    pub fn bind_addr(&self) -> String {
        // Bracket IPv6 literals so `[::1]:8080` parses as one socket addr.
        if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

/// Validate the root directory: exists, is a directory, is readable,
/// and resolve it to an absolute path.
fn validate_root(dir: &Path) -> Result<PathBuf, ServeError> {
    let candidate = if dir.as_os_str().is_empty() {
        std::env::current_dir().map_err(|e| {
            ServeError::Io(std::io::Error::new(
                e.kind(),
                format!("cannot determine current directory: {e}"),
            ))
        })?
    } else {
        dir.to_path_buf()
    };

    let meta = std::fs::metadata(&candidate)
        .map_err(|_| ServeError::DirectoryNotFound(candidate.display().to_string()))?;
    if !meta.is_dir() {
        return Err(ServeError::NotADirectory(candidate.display().to_string()));
    }

    // Canonicalize once at startup; everything afterward opens relative to
    // this handle's path. On Unix the walker uses openat from an O_PATH fd
    // on this directory, so the canonical path is only used for display
    // and for the Windows walker.
    let canonical = std::fs::canonicalize(&candidate).map_err(|e| {
        ServeError::Io(std::io::Error::new(
            e.kind(),
            format!("cannot resolve {}: {e}", candidate.display()),
        ))
    })?;

    // Readability check: opening the dir for listing needs read permission.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if canonical
            .metadata()
            .map(|m| m.permissions().mode() & 0o400 == 0)
            .unwrap_or(false)
        {
            return Err(ServeError::NoReadPermission(
                canonical.display().to_string(),
            ));
        }
    }

    Ok(canonical)
}

/// True if the host string binds to anything other than loopback.
fn host_is_non_loopback(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost")
        || host.eq_ignore_ascii_case("127.0.0.1")
        || host.eq_ignore_ascii_case("::1")
        || host.eq_ignore_ascii_case("[::1]")
    {
        return false;
    }
    // Any other interface (including wildcard 0.0.0.0/::) counts as
    // potentially exposed; the banner will make the actual reachability
    // obvious.
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir() -> PathBuf {
        let d = std::env::temp_dir().join("lanserve-test-root");
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn missing_directory_is_rejected() {
        let e = validate_root(Path::new("/definitely/not/a/real/dir"));
        assert!(matches!(e, Err(ServeError::DirectoryNotFound(_))));
    }

    #[test]
    fn file_is_rejected_as_root() {
        let f = std::env::temp_dir().join("lanserve-test-notadir");
        std::fs::write(&f, b"x").unwrap();
        let e = validate_root(&f);
        assert!(matches!(e, Err(ServeError::NotADirectory(_))));
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn real_directory_is_accepted() {
        let d = test_dir();
        assert!(validate_root(&d).is_ok());
        let _ = std::fs::remove_dir(&d);
    }

    #[test]
    fn loopback_detection() {
        assert!(!host_is_non_loopback("127.0.0.1"));
        assert!(!host_is_non_loopback("::1"));
        assert!(!host_is_non_loopback("[::1]"));
        assert!(!host_is_non_loopback("localhost"));
        assert!(host_is_non_loopback("0.0.0.0"));
        assert!(host_is_non_loopback("::"));
        assert!(host_is_non_loopback("192.168.1.20"));
    }

    #[test]
    fn ipv6_bind_addr_bracketed() {
        let mut cfg = crate::config::Config {
            root: test_dir(),
            host: "::1".into(),
            port: 8080,
            allow_index: true,
            show_hidden: false,
            follow_symlinks: false,
            buffer_size: 65536,
            concurrent_downloads: 16,
            verbosity: Verbosity::Quiet,
            lan_exposed: false,
        };
        assert_eq!(cfg.bind_addr(), "[::1]:8080");
        cfg.host = "0.0.0.0".into();
        assert_eq!(cfg.bind_addr(), "0.0.0.0:8080");
        let _ = std::fs::remove_dir(cfg.root);
    }
}
