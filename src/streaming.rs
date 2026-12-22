//! Bounded-memory file streaming (D3).
//!
//! A spawned reader task reads the file in `buffer_size` chunks with
//! `AsyncReadExt::read_buf` (safe, uninit-capacity aware) and sends `Bytes`
//! chunks through a bounded channel; the response body is a `StreamBody`
//! over the receiver. Peak memory per download is bounded by the channel
//! capacity (2) plus the in-flight chunk — a few × the configured buffer,
//! never the file size. No unsafe code.

use bytes::{Bytes, BytesMut};
use futures_core::Stream;
use http_body_util::StreamBody;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::sync::mpsc;

/// Receiver side of the chunk stream; implements `Stream` of data frames
/// for `StreamBody`.
pub struct ChunkStream {
    receiver: mpsc::Receiver<Result<Bytes, io::Error>>,
    /// Holds the reader task's semaphore permit alive until the stream
    /// ends; dropped when this struct drops (client disconnect included).
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl Stream for ChunkStream {
    type Item = Result<http_body::Frame<Bytes>, io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.receiver
            .poll_recv(cx)
            .map(|opt| opt.map(|res| res.map(http_body::Frame::data)))
    }
}

/// Spawn the reader task for `[start, length]` bytes of an open file and
/// return the streaming body. `permit` bounds concurrent downloads (D7).
pub fn stream_window(
    file: std::fs::File,
    start: u64,
    length: u64,
    chunk: usize,
    permit: tokio::sync::OwnedSemaphorePermit,
) -> StreamBody<ChunkStream> {
    let (tx, rx) = mpsc::channel::<Result<Bytes, io::Error>>(2);
    tokio::spawn(reader_task(file, start, length, chunk, tx));
    StreamBody::new(ChunkStream {
        receiver: rx,
        _permit: permit,
    })
}

/// The reader task: seek, then read `chunk`-sized buffers until the window
/// is exhausted, sending each downstream. Ends when the channel closes
/// (client gone), the window completes, or a read fails.
async fn reader_task(
    file: std::fs::File,
    start: u64,
    length: u64,
    chunk: usize,
    tx: mpsc::Sender<Result<Bytes, io::Error>>,
) {
    if let Err(e) = reader_task_inner(file, start, length, chunk, tx).await {
        // Broken pipe / connection reset are ordinary client disconnects.
        match e.kind() {
            io::ErrorKind::BrokenPipe
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::UnexpectedEof => {
                tracing::debug!("client disconnected mid-transfer: {e}")
            }
            _ => tracing::warn!("download stream ended with error: {e}"),
        }
    }
}

async fn reader_task_inner(
    file: std::fs::File,
    start: u64,
    length: u64,
    chunk: usize,
    tx: mpsc::Sender<Result<Bytes, io::Error>>,
) -> io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let mut file = tokio::fs::File::from_std(file);
    if start > 0 {
        file.seek(io::SeekFrom::Start(start)).await?;
    }
    let mut remaining = length;
    let mut buffer = BytesMut::with_capacity(chunk);
    while remaining > 0 {
        buffer.clear();
        buffer.reserve(chunk);
        let want = chunk.min(remaining as usize);
        let mut read = 0usize;
        while read < want {
            let n = file.read_buf(&mut buffer).await?;
            if n == 0 {
                // File truncated mid-transfer: send what we have, then end.
                break;
            }
            read += n;
        }
        if read == 0 {
            break;
        }
        let out = buffer.split().freeze();
        remaining = remaining.saturating_sub(out.len() as u64);
        if tx.send(Ok(out)).await.is_err() {
            // Client dropped the body: stop reading immediately.
            return Ok(());
        }
    }
    Ok(())
}
