//! Integration tests: filesystem security vectors against a live server.

mod common;

use common::{config_for, get, start};

#[tokio::test]
async fn plain_traversal_is_404() {
    let server = start(config_for("sec-plain", |_| {})).await;
    for path in ["/../", "/../../etc/passwd", "/..", "/a/../.."] {
        let (status, _, _) = get(&server.base, path, &[]).await;
        assert_eq!(status, 404, "{path} must be rejected");
    }
}

#[tokio::test]
async fn url_encoded_traversal_is_404() {
    let server = start(config_for("sec-enc", |_| {})).await;
    for path in [
        "/%2e%2e/",
        "/%2E%2E/etc/passwd",
        "/%2e%2e%2f%2e%2e%2fetc%2fpasswd",
        "/..%2F..%2Fetc%2Fpasswd",
    ] {
        let (status, _, _) = get(&server.base, path, &[]).await;
        assert_eq!(status, 404, "{path} must be rejected");
    }
}

#[tokio::test]
async fn double_encoded_traversal_is_404() {
    let server = start(config_for("sec-dbl", |_| {})).await;
    // %252e decodes to %2e (single decode), which then reads as '..' only
    // for the *string* — our walker validates components after ONE decode,
    // so "%252e%252e" yields the literal component "%2e%2e" (no file).
    // Either way it must never resolve to a parent directory.
    for path in ["/%252e%252e/", "/%252e%252e%252fetc%252fpasswd"] {
        let (status, _, _) = get(&server.base, path, &[]).await;
        assert!(
            status == 404 || status == 400,
            "{path} must not resolve outside the root (got {status})"
        );
    }
}

#[tokio::test]
async fn absolute_and_windows_paths_rejected() {
    let server = start(config_for("sec-abs", |_| {})).await;
    for path in [
        "//etc/passwd",
        "/C:/windows/system32",
        "/c%3A%2Fwindows",
        "/..%5C..%5Cwindows",    // backslash traversal (encoded)
        "/%5C%5Cserver%5Cshare", // encoded UNC
        "/nul",
        "/CON.txt",
        "/com1",
        "/a%00b", // NUL byte
    ] {
        let (status, _, _) = get(&server.base, path, &[]).await;
        assert!(
            status == 404 || status == 400,
            "{path} must be rejected (got {status})"
        );
    }
}

#[tokio::test]
async fn backslash_component_rejected() {
    let server = start(config_for("sec-bs", |_| {})).await;
    std::fs::create_dir(server.root.join("real")).unwrap();
    std::fs::write(server.root.join("real").join("f.txt"), b"x").unwrap();

    // A backslash inside a component is rejected outright.
    let (status, _, _) = get(&server.base, "/real\\f.txt", &[]).await;
    assert!(status == 400 || status == 404, "got {status}");
}

#[cfg(unix)]
#[tokio::test]
async fn symlink_escape_is_404() {
    use std::os::unix::fs::symlink;
    let config = config_for("sec-sym", |c| c.follow_symlinks = true);
    let server = start(config).await;
    std::fs::create_dir(server.root.join("files")).unwrap();
    std::fs::write(server.root.join("files").join("pub.txt"), b"pub").unwrap();
    // Escape attempts: absolute outside, relative outside, parent hop.
    symlink("/etc/passwd", server.root.join("abs")).unwrap();
    symlink("../../../etc/passwd", server.root.join("rel")).unwrap();
    symlink(server.root.join("files"), server.root.join("okdir")).unwrap();
    symlink("files/pub.txt", server.root.join("okfile")).unwrap();

    for path in ["/abs", "/rel"] {
        let (status, _, _) = get(&server.base, path, &[]).await;
        assert_eq!(status, 404, "{path} symlink escape must be refused");
    }
    // In-root symlinks work under --follow-symlinks.
    let (status, _, body) = get(&server.base, "/okfile", &[]).await;
    assert_eq!(status, 200);
    assert_eq!(body.as_ref(), b"pub");
    let (status, _, _) = get(&server.base, "/okdir/", &[]).await;
    assert_eq!(status, 200);
}

#[cfg(unix)]
#[tokio::test]
async fn symlinks_not_followed_by_default() {
    use std::os::unix::fs::symlink;
    let server = start(config_for("sec-sym2", |_| {})).await;
    std::fs::write(server.root.join("real.txt"), b"r").unwrap();
    symlink("real.txt", server.root.join("alias.txt")).unwrap();
    let (status, _, _) = get(&server.base, "/alias.txt", &[]).await;
    assert_eq!(status, 404, "default must not follow any symlink");
}

#[cfg(unix)]
#[tokio::test]
async fn symlink_loop_is_404() {
    use std::os::unix::fs::symlink;
    let config = config_for("sec-loop", |c| c.follow_symlinks = true);
    let server = start(config).await;
    symlink("loop", server.root.join("loop")).unwrap();
    let (status, _, _) = get(&server.base, "/loop", &[]).await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn intermediate_file_is_404() {
    let server = start(config_for("sec-mid", |_| {})).await;
    std::fs::write(server.root.join("plain.txt"), b"x").unwrap();
    // A file used as an intermediate directory component.
    let (status, _, _) = get(&server.base, "/plain.txt/nothing", &[]).await;
    assert_eq!(status, 404);
}
