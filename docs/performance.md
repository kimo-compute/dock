# Performance engineering notes

## What we optimized (and measured — see benchmarks.md)

* **Streaming path**: one spawned reader task per download, reading into a
  recycled `BytesMut` (default 64 KiB), handing zero-copy `Bytes` slices
  through a 2-slot channel to hyper's `StreamBody`. Peak per-stream
  memory ≈ 3 × buffer. Measured: RSS stays at idle level during a 256 MiB
  transfer.
* **Concurrency bound**: a `Semaphore(16)` on stream *starts* (not
  connections) — browsers' idle connections cost kilobytes; downloads are
  the memory carriers. Worst-case streaming memory: 16 × 64 KiB ≈ 1 MiB.
* **Startup**: no config files, no directory prescan, no thread pools
  beyond tokio defaults. Measured 7 ms to first response.
* **Idle**: all tasks park in epoll; measured 0 CPU ticks over 3 s idle.
* **Binary**: fat LTO, single codegen unit, stripped → 2.65 MiB.

## What we deliberately did NOT do

* **sendfile** — needs unsafe splice code or a new dependency; the
  portable `tokio::fs` path already saturates the disk path measured
  (~1.2 GB/s). Revisit only with benchmarks showing a LAN-limiting gap.
* **opt-level "z"** — runtime beats size for a server; 2.65 MiB is fine.
* **panic=abort** — one panicking request must not kill every connected
  client. unwind + task isolation: task dies, server lives. (Cost after
  strip/LTO: negligible.)

## Buffer sizing guidance

64 KiB default is the sweet spot for NVMe sequential reads and LAN MTU
amortization. If serving from spinning disks or very high concurrency,
`--buffer-size 16` reduces memory pressure; on 10 GbE, `--buffer-size 256`
can help tail latency. Profile before assuming.

## Limits

* Header size/timeout: hyper's defaults (100 headers, 30 s read timeout
  configured) — deliberate: robust defaults over arbitrary tiny caps.
* Directory listings render in memory proportional to entry count; a
  ~100k-entry directory renders ~10 MB of HTML. Acceptable for the LAN
  use case; a paginated listing is future work.
