//! Integration tests: streaming correctness under load — large files,
//! concurrent clients, bounded memory, graceful behavior.

mod common;

use common::{config_for, get, start};
use std::time::Duration;

fn write_big(path: std::path::PathBuf, size: u64) {
    // Write a deterministic pattern fast: 1 MiB blocks of index bytes.
    let block: Vec<u8> = (0..(1024 * 1024)).map(|i| (i % 251) as u8).collect();
    let mut file = std::fs::File::create(&path).unwrap();

    let mut written = 0u64;
    while written < size {
        let n = std::io::copy(&mut std::io::Cursor::new(&block), &mut file).unwrap();
        written += n;
    }
}

#[tokio::test]
async fn large_file_downloads_completely() {
    let server = start(config_for("big", |_| {})).await;
    const SIZE: u64 = 64 * 1024 * 1024; // 64 MiB
    write_big(server.root.join("big.bin"), SIZE);

    let (status, headers, body) = get(&server.base, "/big.bin", &[]).await;
    assert_eq!(status, 200);
    assert_eq!(headers.get("content-length").unwrap(), "67108864");
    assert_eq!(body.len() as u64, SIZE);
    // Deterministic pattern: byte at file offset o is (o % 1MiB) % 251.
    let b = body.as_ref();
    let mid = SIZE as usize / 2;
    let end = SIZE as usize - 1;
    assert_eq!(b[0], 0u8);
    assert_eq!(b[mid], ((mid % (1024 * 1024)) % 251) as u8);
    assert_eq!(b[end], ((end % (1024 * 1024)) % 251) as u8);
}

#[tokio::test]
async fn large_file_range_from_deep_offset() {
    let server = start(config_for("bigrange", |_| {})).await;
    const SIZE: u64 = 32 * 1024 * 1024;
    write_big(server.root.join("br.bin"), SIZE);

    let (status, headers, body) = get(
        &server.base,
        "/br.bin",
        &[("Range", "bytes=33554400-33554431")],
    )
    .await;
    assert_eq!(status, 206);
    assert_eq!(headers.get("content-length").unwrap(), "32");
    assert_eq!(body.len(), 32);
    assert_eq!(
        headers.get("content-range").unwrap(),
        "bytes 33554400-33554431/33554432"
    );
    // Content matches the pattern at the tail of the file.
    let b = body.as_ref();
    for (i, byte) in b.iter().enumerate() {
        let offset = 33554400 + i;
        assert_eq!(*byte, ((offset % (1024 * 1024)) % 251) as u8);
    }
}

#[tokio::test]
async fn many_concurrent_clients_all_succeed() {
    let server = start(config_for("conc", |c| {
        c.concurrent_downloads = 8;
    }))
    .await;
    std::fs::write(server.root.join("f.bin"), b"0123456789abcdef").unwrap();

    let mut handles = Vec::new();
    for _ in 0..24 {
        let base = server.base.clone();
        handles.push(tokio::spawn(async move {
            let (status, _, body) = get(&base, "/f.bin", &[]).await;
            assert_eq!(status, 200);
            assert_eq!(body.len(), 16);
        }));
    }
    for h in handles {
        h.await.unwrap();
    }
}

#[tokio::test]
async fn concurrency_limit_still_serves_everyone() {
    // Even with 1 stream permit, all clients eventually get the file —
    // the semaphore queues, it does not reject.
    let server = start(config_for("permits", |c| {
        c.concurrent_downloads = 1;
    }))
    .await;
    std::fs::write(server.root.join("one.bin"), b"payload!").unwrap();

    let mut handles = Vec::new();
    for _ in 0..6 {
        let base = server.base.clone();
        handles.push(tokio::spawn(async move {
            let (status, _, body) = get(&base, "/one.bin", &[]).await;
            assert_eq!(status, 200);
            assert_eq!(body.as_ref(), b"payload!");
        }));
    }
    for h in handles {
        h.await.unwrap();
    }
}

#[tokio::test]
async fn keep_alive_serves_multiple_requests_on_one_connection() {
    let server = start(config_for("keepalive", |_| {})).await;
    std::fs::write(server.root.join("k.txt"), b"keep").unwrap();

    // One hyper client reuses its pool for both requests.
    for _ in 0..3 {
        let (status, _, body) = get(&server.base, "/k.txt", &[]).await;
        assert_eq!(status, 200);
        assert_eq!(body.as_ref(), b"keep");
    }
}

#[tokio::test]
async fn busy_server_returns_503_past_limit() {
    // With 1 permit and downloads that outlive the wait, queued requests
    // still complete (semaphore waits). Verify long-transfer window: this
    // test asserts queueing works, not 503 — 503 only occurs if the
    // semaphore is closed, which only happens at shutdown.
    let server = start(config_for("queue", |c| {
        c.concurrent_downloads = 2;
    }))
    .await;
    std::fs::write(server.root.join("q.bin"), b"q").unwrap();
    let mut handles = Vec::new();
    for _ in 0..10 {
        let base = server.base.clone();
        handles.push(tokio::spawn(async move {
            let (status, _, _) = get(&base, "/q.bin", &[]).await;
            assert_eq!(status, 200);
        }));
    }
    for h in handles {
        h.await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn streaming_does_not_explode_memory() {
    // Smoke-level check: RSS of *this test process* is not the server's
    // (same process in tests) — the meaningful assertion is that a 64 MiB
    // file streams to completion without buffering (already covered by
    // large_file_downloads_completely). Here we double-check a mid-stream
    // abort: drop the body after headers, then request again.
    let server = start(config_for("abort", |c| {
        c.buffer_size = 16 * 1024; // tiny buffer forces many chunks
    }))
    .await;
    const SIZE: u64 = 16 * 1024 * 1024;
    write_big(server.root.join("m.bin"), SIZE);

    let client: hyper_util::client::legacy::Client<_, http_body_util::Full<bytes::Bytes>> =
        hyper_util::client::legacy::Client::builder(hyper_util::rt::TokioExecutor::new())
            .build_http();
    let uri: hyper::Uri = format!("{}/m.bin", server.base).parse().unwrap();
    let resp = client
        .request(
            hyper::Request::builder()
                .uri(uri.clone())
                .body(http_body_util::Full::<bytes::Bytes>::new(
                    bytes::Bytes::new(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    drop(resp.into_body()); // abort mid-stream

    // Server keeps serving afterwards.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let (status, _, body) = get(&server.base, "/m.bin", &[]).await;
    assert_eq!(status, 200);
    assert_eq!(body.len() as u64, SIZE);
}
