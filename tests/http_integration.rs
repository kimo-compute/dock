//! Integration tests: real server, real HTTP requests.

mod common;

use common::{config_for, get, method, start};

async fn serve_default(tag: &str) -> common::TestServer {
    let config = config_for(tag, |_| {});
    start(config).await
}

#[tokio::test]
async fn root_listing_lists_files_and_dirs() {
    let server = serve_default("listing").await;
    std::fs::write(server.root.join("hello.txt"), b"hello").unwrap();
    std::fs::create_dir(server.root.join("sub")).unwrap();

    let (status, headers, body) = get(&server.base, "/", &[]).await;
    assert_eq!(status, 200);
    assert!(headers
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("text/html"));
    let html = String::from_utf8(body.to_vec()).unwrap();
    assert!(html.contains("hello.txt"));
    assert!(html.contains("sub/"));
    assert!(
        !html.contains("Parent directory"),
        "root has no parent link"
    );
}

#[tokio::test]
async fn nested_listing_has_parent_link() {
    let server = serve_default("nested").await;
    std::fs::create_dir_all(server.root.join("docs")).unwrap();
    std::fs::write(server.root.join("docs").join("a.txt"), b"a").unwrap();

    let (status, _, body) = get(&server.base, "/docs", &[]).await;
    assert_eq!(status, 200);
    let html = String::from_utf8(body.to_vec()).unwrap();
    assert!(html.contains("Parent directory"));
    assert!(html.contains("a.txt"));
}

#[tokio::test]
async fn empty_directory_listing_is_valid_html() {
    let server = serve_default("empty").await;
    let (status, headers, body) = get(&server.base, "/", &[]).await;
    assert_eq!(status, 200);
    assert!(headers.get("content-length").is_some());
    let html = String::from_utf8(body.to_vec()).unwrap();
    assert!(html.contains("<!DOCTYPE html>"));
    assert!(html.contains("<table>"));
}

#[tokio::test]
async fn unicode_and_special_filenames_roundtrip() {
    let server = serve_default("unicode").await;
    std::fs::write(
        server.root.join("文件 名.txt"),
        "unicode content".repeat(50).as_bytes(),
    )
    .unwrap();
    std::fs::write(server.root.join("a<b>&c.txt"), b"escaped").unwrap();

    // Listing displays the names escaped and links encoded.
    let (_, _, body) = get(&server.base, "/", &[]).await;
    let html = String::from_utf8(body.to_vec()).unwrap();
    assert!(html.contains("文件 名.txt"), "display name must survive");
    assert!(html.contains("a&lt;b&gt;&amp;c.txt"));
    assert!(html.contains("%E6%96%87%E4%BB%B6%20%E5%90%8D.txt"));

    // The file itself is fetchable via the encoded href.
    let (status, _, body) = get(&server.base, "/%E6%96%87%E4%BB%B6%20%E5%90%8D.txt", &[]).await;
    assert_eq!(status, 200);
    assert_eq!(body.len(), "unicode content".repeat(50).len());
}

#[tokio::test]
async fn get_file_content_and_headers() {
    let server = serve_default("getfile").await;
    std::fs::write(server.root.join("data.bin"), b"\x00\x01\x02binary!").unwrap();

    let (status, headers, body) = get(&server.base, "/data.bin", &[]).await;
    assert_eq!(status, 200);
    assert_eq!(body.as_ref(), b"\x00\x01\x02binary!");
    assert_eq!(headers.get("content-length").unwrap(), "10");
    assert_eq!(
        headers.get("content-type").unwrap(),
        "application/octet-stream"
    );
    assert_eq!(headers.get("accept-ranges").unwrap(), "bytes");
    assert!(headers.get("etag").is_some());
    assert!(headers.get("last-modified").is_some());
    // Unknown binary type: attachment.
    assert!(headers
        .get("content-disposition")
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("attachment"));
}

#[tokio::test]
async fn head_has_headers_and_empty_body() {
    let server = serve_default("head").await;
    std::fs::write(server.root.join("x.txt"), b"0123456789").unwrap();

    let (status, headers, body) = method(&server.base, "/x.txt", "HEAD").await;
    assert_eq!(status, 200);
    assert_eq!(headers.get("content-length").unwrap(), "10");
    assert!(body.is_empty(), "HEAD must not serve content");
}

#[tokio::test]
async fn method_not_allowed_for_post_put_delete() {
    let server = serve_default("methods").await;
    for m in ["POST", "PUT", "DELETE", "PATCH", "OPTIONS"] {
        let (status, headers, _) = method(&server.base, "/x", m).await;
        assert_eq!(status, 405, "{m} must be rejected");
        assert_eq!(headers.get("allow").unwrap(), "GET, HEAD");
    }
}

#[tokio::test]
async fn not_found_for_missing() {
    let server = serve_default("missing").await;
    let (status, _, body) = get(&server.base, "/definitely-not-here.txt", &[]).await;
    assert_eq!(status, 404);
    assert!(String::from_utf8_lossy(&body).contains("404"));
}

#[tokio::test]
async fn html_content_is_sandboxed() {
    let server = serve_default("csp").await;
    std::fs::write(
        server.root.join("page.html"),
        b"<h1>hi</h1><script>alert(1)</script>",
    )
    .unwrap();
    let (status, headers, _) = get(&server.base, "/page.html", &[]).await;
    assert_eq!(status, 200);
    assert_eq!(headers.get("content-security-policy").unwrap(), "sandbox");
    // text/html served inline but inert.
    assert!(headers
        .get("content-disposition")
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("inline"));
}

#[tokio::test]
async fn range_requests_single_suffix_open() {
    let server = serve_default("ranges").await;
    std::fs::write(server.root.join("r.bin"), b"0123456789").unwrap();

    // Single range.
    let (status, headers, body) = get(&server.base, "/r.bin", &[("Range", "bytes=0-3")]).await;
    assert_eq!(status, 206);
    assert_eq!(body.as_ref(), b"0123");
    assert_eq!(headers.get("content-range").unwrap(), "bytes 0-3/10");
    assert_eq!(headers.get("content-length").unwrap(), "4");

    // Suffix range.
    let (status, headers, body) = get(&server.base, "/r.bin", &[("Range", "bytes=-4")]).await;
    assert_eq!(status, 206);
    assert_eq!(body.as_ref(), b"6789");
    assert_eq!(headers.get("content-range").unwrap(), "bytes 6-9/10");

    // Open-ended range.
    let (status, headers, body) = get(&server.base, "/r.bin", &[("Range", "bytes=7-")]).await;
    assert_eq!(status, 206);
    assert_eq!(body.as_ref(), b"789");
    assert_eq!(headers.get("content-range").unwrap(), "bytes 7-9/10");

    // End clamped to EOF.
    let (_, _, body) = get(&server.base, "/r.bin", &[("Range", "bytes=8-9999")]).await;
    assert_eq!(body.as_ref(), b"89");

    // Multi-range: first range served as 206 (documented behavior).
    let (status, headers, body) = get(&server.base, "/r.bin", &[("Range", "bytes=0-1,4-5")]).await;
    assert_eq!(status, 206);
    assert_eq!(body.as_ref(), b"01");
    assert_eq!(headers.get("content-range").unwrap(), "bytes 0-1/10");
}

#[tokio::test]
async fn range_416_and_malformed() {
    let server = serve_default("range416").await;
    std::fs::write(server.root.join("s.bin"), b"0123456789").unwrap();

    // Unsatisfiable start.
    let (status, headers, _) = get(&server.base, "/s.bin", &[("Range", "bytes=100-")]).await;
    assert_eq!(status, 416);
    assert_eq!(headers.get("content-range").unwrap(), "bytes */10");

    // `bytes=-0` unsatisfiable.
    let (status, _, _) = get(&server.base, "/s.bin", &[("Range", "bytes=-0")]).await;
    assert_eq!(status, 416);

    // Malformed: ignored per RFC 9110 → full 200.
    let (status, _, body) = get(&server.base, "/s.bin", &[("Range", "bytes=zz-aa")]).await;
    assert_eq!(status, 200);
    assert_eq!(body.len(), 10);
}

#[tokio::test]
async fn conditional_requests_etag_and_ims() {
    let server = serve_default("cond").await;
    std::fs::write(server.root.join("c.txt"), b"cond").unwrap();

    let (_, headers, _) = get(&server.base, "/c.txt", &[]).await;
    let etag = headers.get("etag").unwrap().to_str().unwrap().to_string();
    let lm = headers
        .get("last-modified")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();

    // If-None-Match hit.
    let (status, _, body) = get(&server.base, "/c.txt", &[("If-None-Match", etag.as_str())]).await;
    assert_eq!(status, 304);
    assert!(body.is_empty());

    // If-Modified-Since with the same mtime → 304.
    let (status, _, _) = get(
        &server.base,
        "/c.txt",
        &[("If-Modified-Since", lm.as_str())],
    )
    .await;
    assert_eq!(status, 304);

    // Old date → 200.
    let (status, _, body) = get(
        &server.base,
        "/c.txt",
        &[("If-Modified-Since", "Mon, 01 Jan 2001 00:00:00 GMT")],
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body.as_ref(), b"cond");
}

#[tokio::test]
async fn no_index_returns_403_for_directories() {
    let config = config_for("noindex", |c| c.allow_index = false);
    let server = start(config).await;
    std::fs::create_dir(server.root.join("d")).unwrap();
    std::fs::write(server.root.join("f.txt"), b"x").unwrap();

    let (status, _, _) = get(&server.base, "/", &[]).await;
    assert_eq!(status, 403);
    let (status, _, _) = get(&server.base, "/d", &[]).await;
    assert_eq!(status, 403);
    // Files still served.
    let (status, _, body) = get(&server.base, "/f.txt", &[]).await;
    assert_eq!(status, 200);
    assert_eq!(body.as_ref(), b"x");
}

#[tokio::test]
async fn hidden_files_hidden_unless_enabled() {
    let server = serve_default("hidden1").await;
    std::fs::write(server.root.join(".secret"), b"s").unwrap();

    // Hidden by default.
    let (_, _, body) = get(&server.base, "/", &[]).await;
    assert!(!String::from_utf8_lossy(&body).contains(".secret"));
    let (status, _, _) = get(&server.base, "/.secret", &[]).await;
    assert_eq!(status, 404);

    let config = config_for("hidden2", |c| c.show_hidden = true);
    let server = start(config).await;
    std::fs::write(server.root.join(".secret"), b"s").unwrap();
    let (_, _, body) = get(&server.base, "/", &[]).await;
    assert!(String::from_utf8_lossy(&body).contains(".secret"));
    let (status, _, body) = get(&server.base, "/.secret", &[]).await;
    assert_eq!(status, 200);
    assert_eq!(body.as_ref(), b"s");
}

#[tokio::test]
async fn zero_byte_file_serves_empty() {
    let server = serve_default("zerobyte").await;
    std::fs::write(server.root.join("empty.txt"), b"").unwrap();
    let (status, headers, body) = get(&server.base, "/empty.txt", &[]).await;
    assert_eq!(status, 200);
    assert_eq!(headers.get("content-length").unwrap(), "0");
    assert!(body.is_empty());
}
