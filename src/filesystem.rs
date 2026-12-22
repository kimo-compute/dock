//! Filesystem access with root confinement (D1).
//!
//! On Unix, every request path is resolved by walking components from the
//! root directory using `openat` with `O_NOFOLLOW` at every step, so no
//! path string is ever re-derived from client input after validation, and
//! symlinks are never silently traversed. The final file is opened
//! relative to its parent directory fd, and its metadata comes from
//! `fstat` of that same handle — there is no window between check and
//! use. On Windows, components are resolved inside a canonicalized root
//! with `symlink_metadata` checks per component.
//!
//! Symlink policy: a component that *is* a symlink is followed only when
//! `--follow-symlinks` is on AND its canonicalized target stays inside
//! the root. Out-of-root targets are refused with 404 semantics (no
//! oracle about the filesystem is leaked).

use crate::config::Config;
use crate::error::RequestError;
use std::time::SystemTime;

/// What the walker found at the end of a component walk.
#[derive(Debug)]
pub enum Resolved {
    /// A directory under (or at) the root.
    Directory(DirEntry),
    /// A regular file under the root, already opened read-only.
    File(FileEntry),
}

/// A directory the walker reached.
#[derive(Debug)]
pub struct DirEntry {
    /// Canonical path (for listing generation).
    pub path: std::path::PathBuf,
    pub modified: Option<SystemTime>,
}

/// An opened regular file; size/mtime come from `fstat` of this very
/// handle, so metadata and bytes can never disagree.
#[derive(Debug)]
pub struct FileEntry {
    pub path: std::path::PathBuf,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// The opened read-only handle.
    pub file: std::fs::File,
}

/// Resolve `components` (already validated by
/// [`crate::security::split_components`]) under the server root.
pub fn resolve(config: &Config, components: &[String]) -> Result<Resolved, RequestError> {
    #[cfg(unix)]
    {
        unix_impl::walk(config, components)
    }
    #[cfg(not(unix))]
    {
        windows_impl::walk(config, components)
    }
}

#[cfg(unix)]
mod unix_impl {
    use crate::config::Config;
    use crate::error::RequestError;
    use crate::filesystem::{DirEntry, FileEntry, Resolved};
    use rustix::fs::{fstat, openat, readlinkat, Mode, OFlags};
    use std::fs;
    use std::io;
    use std::os::unix::io::AsFd;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime};

    fn no_mode() -> Mode {
        // The mode argument is irrelevant: we never create files.
        Mode::from_raw_mode(0)
    }

    fn io_err(e: rustix::io::Errno) -> io::Error {
        io::Error::from(e)
    }

    /// `O_PATH`-style handle on a directory (or a plain O_RDONLY dir when
    /// O_PATH is unavailable); `O_NOFOLLOW` never traverses symlinks.
    fn open_dir_no_follow(parent: impl AsFd, name: &str) -> io::Result<fs::File> {
        #[cfg(any(target_os = "linux", target_os = "android", target_os = "fuchsia"))]
        let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::DIRECTORY;
        #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "fuchsia")))]
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::DIRECTORY;
        let fd: std::os::fd::OwnedFd = openat(parent, name, flags, no_mode()).map_err(io_err)?;
        // `File` takes sole ownership of the fd (From<OwnedFd>); it is
        // closed exactly once, on drop.
        Ok(fs::File::from(fd))
    }

    fn open_file_no_follow(parent: impl AsFd, name: &str) -> io::Result<fs::File> {
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW;
        let fd: std::os::fd::OwnedFd = openat(parent, name, flags, no_mode()).map_err(io_err)?;
        // Ownership transfer as above.
        Ok(fs::File::from(fd))
    }

    /// Open the root directory itself. The root was canonicalized at
    /// startup, so anything the path refers to now is either the intended
    /// directory or an attack that swapped it to a symlink.
    fn open_root(root: &Path) -> io::Result<fs::File> {
        #[cfg(any(target_os = "linux", target_os = "android", target_os = "fuchsia"))]
        let flags = OFlags::PATH | OFlags::DIRECTORY;
        #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "fuchsia")))]
        let flags = OFlags::RDONLY | OFlags::DIRECTORY;
        let fd: std::os::fd::OwnedFd = rustix::fs::open(root, flags, no_mode()).map_err(io_err)?;
        // Ownership transfer as above.
        Ok(fs::File::from(fd))
    }

    fn stat_to_systemtime(stat: &rustix::fs::Stat) -> Option<SystemTime> {
        let secs = stat.st_mtime;
        let nsecs = stat.st_mtime_nsec as u32;
        if secs >= 0 {
            SystemTime::UNIX_EPOCH.checked_add(Duration::new(secs as u64, nsecs))
        } else {
            SystemTime::UNIX_EPOCH.checked_sub(Duration::new(secs.unsigned_abs(), 0))
        }
    }

    fn stat_is_dir(stat: &rustix::fs::Stat) -> bool {
        (stat.st_mode & 0o170_000) == 0o040_000
    }

    fn stat_is_reg(stat: &rustix::fs::Stat) -> bool {
        (stat.st_mode & 0o170_000) == 0o100_000
    }

    fn readlink_under(parent: impl AsFd + Clone, name: &str) -> io::Result<PathBuf> {
        let mut buf = Vec::<u8>::with_capacity(256);
        loop {
            // `readlinkat` takes the reuse buffer by value and returns the
            // link text as a CString; a truncation is signalled by filling
            // the whole buffer, so we grow and retry.
            let c = readlinkat(parent.clone(), name, buf).map_err(io_err)?;
            let bytes = c.to_bytes();
            if bytes.len() < 256 {
                return Ok(PathBuf::from(String::from_utf8_lossy(bytes).into_owned()));
            }
            buf = bytes.to_vec();
            buf.reserve(256); // target longer than the buffer: grow, retry
        }
    }

    /// Decide whether a symlink may be followed, per policy (D1).
    fn symlink_target_allowed(config: &Config, link_path: &Path, target: &Path) -> bool {
        if !config.follow_symlinks {
            return false;
        }
        let joined = if target.is_absolute() {
            target.to_path_buf()
        } else {
            link_path.parent().unwrap_or(Path::new("/")).join(target)
        };
        match fs::canonicalize(&joined) {
            Ok(canonical) => {
                if canonical.starts_with(&config.root) {
                    true
                } else {
                    tracing::debug!(
                        "refusing out-of-root symlink {} -> {}",
                        link_path.display(),
                        target.display()
                    );
                    false
                }
            }
            Err(_) => false, // dangling or unreadable: treat as absent
        }
    }

    /// Map walk errors onto request errors with the right status codes.
    fn map_walk_err(e: io::Error) -> RequestError {
        match e.kind() {
            io::ErrorKind::NotFound => RequestError::NotFound,
            io::ErrorKind::PermissionDenied => RequestError::PermissionDenied,
            _ => {
                // ENOTDIR (20) = a file used as an intermediate directory;
                // ELOOP (40 Linux/62 BSD) = symlink component under
                // O_NOFOLLOW. Both are "no such path we will serve".
                if matches!(e.raw_os_error(), Some(20) | Some(40) | Some(62)) {
                    RequestError::NotFound
                } else {
                    RequestError::ReadFailed(e.to_string())
                }
            }
        }
    }

    /// ELOOP arrives as raw errno 40 (Linux/Android) or 62 (macOS/BSD).
    fn is_loop(e: &io::Error) -> bool {
        matches!(e.raw_os_error(), Some(40) | Some(62))
    }

    pub fn walk(config: &Config, components: &[String]) -> Result<Resolved, RequestError> {
        // Anchor on the root directory (already canonicalized at startup).
        let mut current = open_root(&config.root).map_err(map_walk_err)?;
        let mut current_path = config.root.clone();
        let last = components.len().saturating_sub(1);

        for (i, name) in components.iter().enumerate() {
            if !config.show_hidden && name.starts_with('.') {
                return Err(RequestError::NotFound);
            }

            if i == last {
                // Final component: open without following symlinks, then
                // classify by fstat of the handle itself.
                match open_file_no_follow(&current, name) {
                    Ok(file) => {
                        let stat = fstat(file.as_fd()).map_err(io_err).map_err(map_walk_err)?;
                        if stat_is_reg(&stat) {
                            return Ok(Resolved::File(FileEntry {
                                path: current_path.join(name),
                                size: stat.st_size as u64,
                                modified: stat_to_systemtime(&stat),
                                file,
                            }));
                        }
                        if stat_is_dir(&stat) {
                            return Ok(Resolved::Directory(DirEntry {
                                path: current_path.join(name),
                                modified: stat_to_systemtime(&stat),
                            }));
                        }
                        // FIFOs, sockets, devices: never served.
                        return Err(RequestError::NotFound);
                    }
                    Err(e) => {
                        if is_loop(&e) {
                            // Symlink component: policy decision.
                            let target = readlink_under(&current, name).map_err(map_walk_err)?;
                            let link_path = current_path.join(name);
                            if !symlink_target_allowed(config, &link_path, &target) {
                                return Err(RequestError::NotFound);
                            }
                            // Allowed: follow by canonical path (the chain
                            // is fully resolved by canonicalize).
                            let joined = if target.is_absolute() {
                                target
                            } else {
                                current_path.join(&target)
                            };
                            let canonical =
                                fs::canonicalize(&joined).map_err(|_| RequestError::NotFound)?;
                            // Open the target without the DIRECTORY flag so
                            // symlinked files work as well as directories.
                            let flags = OFlags::RDONLY;
                            let fd: std::os::fd::OwnedFd =
                                rustix::fs::open(&canonical, flags, no_mode())
                                    .map_err(io_err)
                                    .map_err(map_walk_err)?;
                            let file = fs::File::from(fd);
                            let stat = fstat(file.as_fd()).map_err(io_err).map_err(map_walk_err)?;
                            if stat_is_reg(&stat) {
                                return Ok(Resolved::File(FileEntry {
                                    path: canonical,
                                    size: stat.st_size as u64,
                                    modified: stat_to_systemtime(&stat),
                                    file,
                                }));
                            }
                            if stat_is_dir(&stat) {
                                return Ok(Resolved::Directory(DirEntry {
                                    path: canonical,
                                    modified: stat_to_systemtime(&stat),
                                }));
                            }
                            return Err(RequestError::NotFound);
                        }
                        return Err(map_walk_err(e));
                    }
                }
            }

            // Intermediate component: must be a directory we can enter
            // without following symlinks.
            match open_dir_no_follow(&current, name) {
                Ok(dir) => {
                    let stat = fstat(dir.as_fd()).map_err(io_err).map_err(map_walk_err)?;
                    if !stat_is_dir(&stat) {
                        // Enforced by the DIRECTORY flag; unreachable.
                        return Err(RequestError::NotFound);
                    }
                    current = dir;
                    current_path.push(name);
                }
                Err(e) => {
                    if is_loop(&e) && config.follow_symlinks {
                        let target = readlink_under(&current, name).map_err(map_walk_err)?;
                        let link_path = current_path.join(name);
                        if !symlink_target_allowed(config, &link_path, &target) {
                            return Err(RequestError::NotFound);
                        }
                        let joined = if target.is_absolute() {
                            target
                        } else {
                            current_path.join(&target)
                        };
                        let canonical =
                            fs::canonicalize(&joined).map_err(|_| RequestError::NotFound)?;
                        let dir = open_root(&canonical).map_err(map_walk_err)?;
                        let stat = fstat(dir.as_fd()).map_err(io_err).map_err(map_walk_err)?;
                        if !stat_is_dir(&stat) {
                            return Err(RequestError::NotFound);
                        }
                        current = dir;
                        current_path = canonical;
                        continue;
                    }
                    return Err(map_walk_err(e));
                }
            }
        }

        // Empty component list: the root itself.
        let stat = fstat(current.as_fd())
            .map_err(io_err)
            .map_err(map_walk_err)?;
        Ok(Resolved::Directory(DirEntry {
            path: current_path,
            modified: stat_to_systemtime(&stat),
        }))
    }
}

#[cfg(not(unix))]
mod windows_impl {
    use crate::config::Config;
    use crate::error::RequestError;
    use crate::filesystem::{DirEntry, FileEntry, Resolved};
    use std::fs;
    use std::path::PathBuf;
    use std::time::SystemTime;

    fn map_walk_err(e: std::io::Error) -> RequestError {
        match e.kind() {
            std::io::ErrorKind::NotFound => RequestError::NotFound,
            std::io::ErrorKind::PermissionDenied => RequestError::PermissionDenied,
            _ => RequestError::ReadFailed(e.to_string()),
        }
    }

    pub fn walk(config: &Config, components: &[String]) -> Result<Resolved, RequestError> {
        let mut current = config.root.clone();
        let last = components.len().saturating_sub(1);
        for (i, name) in components.iter().enumerate() {
            if !config.show_hidden && component_hidden(config, name) {
                return Err(RequestError::NotFound);
            }
            current.push(name);

            // Symlink detection without following.
            let lm = fs::symlink_metadata(&current).map_err(map_walk_err)?;
            if lm.file_type().is_symlink() {
                if !config.follow_symlinks {
                    return Err(RequestError::NotFound);
                }
                let target = fs::read_link(&current).map_err(map_walk_err)?;
                let joined = if target.is_absolute() {
                    target.clone()
                } else {
                    current.parent().unwrap().join(&target)
                };
                let canonical = fs::canonicalize(&joined).map_err(|_| RequestError::NotFound)?;
                if !canonical.starts_with(&config.root) {
                    tracing::debug!(
                        "refusing out-of-root symlink {} -> {}",
                        current.display(),
                        target.display()
                    );
                    return Err(RequestError::NotFound);
                }
                current = canonical;
            }

            let meta = fs::metadata(&current).map_err(map_walk_err)?;
            if meta.is_dir() {
                if i == last {
                    return Ok(Resolved::Directory(DirEntry {
                        path: current,
                        modified: meta.modified().ok(),
                    }));
                }
                continue;
            }
            if i == last {
                if !meta.is_file() {
                    return Err(RequestError::NotFound);
                }
                let file = fs::File::open(&current).map_err(map_walk_err)?;
                return Ok(Resolved::File(FileEntry {
                    path: current,
                    size: meta.len(),
                    modified: meta.modified().ok(),
                    file,
                }));
            }
            return Err(RequestError::NotFound); // file mid-path
        }
        // The root itself.
        let meta = fs::metadata(&config.root).map_err(map_walk_err)?;
        Ok(Resolved::Directory(DirEntry {
            path: config.root.clone(),
            modified: meta.modified().ok(),
        }))
    }

    fn component_hidden(config: &Config, name: &str) -> bool {
        if name.starts_with('.') {
            return true;
        }
        #[cfg(windows)]
        {
            let full = config.root.join(name);
            if let Ok(meta) = fs::metadata(&full) {
                use std::os::windows::fs::MetadataExt;
                const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
                return meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0;
            }
        }
        false
    }
}

#[cfg(not(unix))]
use windows_impl::walk as windows_walk;

/// True when the name is a Unix dotfile (listings on Windows also consult
/// the hidden attribute).
pub fn is_hidden_name(name: &str) -> bool {
    name.starts_with('.')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::logging::Verbosity;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn temp_root(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lanserve-fs-{tag}"));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn cfg_for(root: &Path) -> Config {
        Config {
            root: root.to_path_buf(),
            host: "127.0.0.1".into(),
            port: 0,
            allow_index: true,
            show_hidden: false,
            follow_symlinks: false,
            buffer_size: 65536,
            concurrent_downloads: 16,
            verbosity: Verbosity::Quiet,
            lan_exposed: false,
        }
    }

    #[cfg(unix)]
    #[test]
    fn walk_serves_plain_files() {
        let root = temp_root("plain");
        fs::write(root.join("hello.txt"), b"hello").unwrap();
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(root.join("sub").join("inner.txt"), b"inner").unwrap();

        let config = cfg_for(&root);
        let r = crate::filesystem::resolve(&config, &["hello.txt".into()]).unwrap();
        match r {
            Resolved::File(f) => {
                assert_eq!(f.size, 5);
                assert!(f.path.ends_with("hello.txt"));
            }
            other => panic!("expected file, got {other:?}"),
        }
        let r = crate::filesystem::resolve(&config, &["sub".into()]).unwrap();
        assert!(matches!(r, Resolved::Directory(_)));
        let r = crate::filesystem::resolve(&config, &["sub".into(), "inner.txt".into()]).unwrap();
        assert!(matches!(r, Resolved::File(_)));
        fs::remove_dir_all(&root).ok();
    }

    #[cfg(unix)]
    #[test]
    fn walk_rejects_out_of_root_symlinks() {
        let outside = temp_root("outside");
        fs::write(outside.join("secret.txt"), b"secret").unwrap();
        let root = temp_root("oors");
        std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("leak")).unwrap();

        // Default: not followed at all.
        let config = cfg_for(&root);
        let r = crate::filesystem::resolve(&config, &["leak".into()]);
        assert!(matches!(r, Err(RequestError::NotFound)));

        // --follow-symlinks: still refused because target is outside root.
        let mut config = cfg_for(&root);
        config.follow_symlinks = true;
        let r = crate::filesystem::resolve(&config, &["leak".into()]);
        assert!(matches!(r, Err(RequestError::NotFound)));

        fs::remove_dir_all(&outside).ok();
        fs::remove_dir_all(&root).ok();
    }

    #[cfg(unix)]
    #[test]
    fn walk_follows_in_root_symlinks_when_allowed() {
        let root = temp_root("inroot");
        fs::write(root.join("real.txt"), b"real").unwrap();
        std::os::unix::fs::symlink("real.txt", root.join("alias.txt")).unwrap();

        let config = cfg_for(&root);
        let r = crate::filesystem::resolve(&config, &["alias.txt".into()]);
        assert!(
            matches!(r, Err(RequestError::NotFound)),
            "default must not follow"
        );

        let mut config = cfg_for(&root);
        config.follow_symlinks = true;
        let r = crate::filesystem::resolve(&config, &["alias.txt".into()]).unwrap();
        match r {
            Resolved::File(f) => assert_eq!(f.size, 4),
            other => panic!("expected file, got {other:?}"),
        }
        fs::remove_dir_all(&root).ok();
    }

    #[cfg(unix)]
    #[test]
    fn walk_rejects_symlink_loops() {
        let root = temp_root("loop");
        std::os::unix::fs::symlink("cycle", root.join("cycle")).unwrap();
        let mut config = cfg_for(&root);
        config.follow_symlinks = true;
        let r = crate::filesystem::resolve(&config, &["cycle".into()]);
        assert!(matches!(r, Err(RequestError::NotFound)));
        fs::remove_dir_all(&root).ok();
    }

    #[cfg(unix)]
    #[test]
    fn walk_hides_dotfiles_by_default() {
        let root = temp_root("hidden");
        fs::write(root.join(".env"), b"SECRETS").unwrap();
        let config = cfg_for(&root);
        let r = crate::filesystem::resolve(&config, &[".env".into()]);
        assert!(matches!(r, Err(RequestError::NotFound)));
        let mut config = cfg_for(&root);
        config.show_hidden = true;
        let r = crate::filesystem::resolve(&config, &[".env".into()]).unwrap();
        assert!(matches!(r, Resolved::File(_)));
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn hidden_names() {
        assert!(is_hidden_name(".secret"));
        assert!(!is_hidden_name("file.txt"));
    }
}
