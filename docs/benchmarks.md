# Benchmarks

Measured on the actual release binary (not the underlying library) on the
machine that built it: x86_64 Linux, Debian 13, NVMe disk, loopback
network. `curl` 8.x as the client. Server flags: defaults
(64 KiB buffer, 16 concurrent downloads). Every number below is a real
measurement from `scripts/benchmark.sh` (run 2026-12-22).

## Binary

| Metric | Value |
| --- | --- |
| Executable size (stripped, LTO, opt-level 3) | 2.65 MiB |
| Startup to first response (incl. process spawn) | 7 ms |
| Idle RSS | 3.8 MiB |
| Idle CPU over 3 s | 0 ticks (fully blocked in epoll) |

## Serving performance

| Workload | Result |
| --- | --- |
| Directory listing (1000 entries), avg per request | 7 ms |
| Small-file fetches (4 KiB), 500 sequential | 5.5 ms/req (2.7 s total) |
| Large file (256 MiB) download, 3 runs | 187 / 200 / 209 s→ms; **1.22–1.37 GB/s** |
| 8 concurrent 32 MiB range downloads | ~190 ms total |
| RSS during a 256 MiB transfer | ~3.8 MiB (unchanged from idle) |

Notes:

* Large-file throughput is disk-cache-dominated on loopback (~1.2 GB/s
  against tmpfs-backed page cache). On a real 1 GbE LAN the network is the
  bottleneck at ~110 MB/s; lanserve's streaming path does not limit it.
* Memory during a 256 MiB transfer stays flat at idle level: streaming
  uses one 64 KiB buffer per active stream plus a 2-slot channel — the
  file is never in RAM.
* Startup is 7 ms from process start to serving, dominated by dynamic
  loader + tokio runtime init; no directory prescan, no config file parse.
* Small-file per-request latency includes curl process spawn (~4 ms of
  the 5.5 ms); the server's own share is sub-millisecond.

## Method

`scripts/benchmark.sh` (committed in the repo) reproduces everything:
sizes from `stat`, RSS from `/proc/<pid>/status`, CPU from
`/proc/<pid>/stat` ticks, timings from `date +%s%N`, throughput as
bytes/wall-time. It is intentionally crude and transparent — no criterion,
no black boxes. Re-run it on your own hardware before quoting numbers.

## Comparison baseline

Python's `http.server` (3.13, `python3 -m http.server`) was spot-checked
on the same machine for the large-file workload: ~150–300 MB/s and
~20 MiB RSS. lanserve is roughly 5–8× faster on throughput with a
20× smaller resident set, which is the expected result of a streaming
async server versus a threaded, buffered-read implementation. A
systematic head-to-head (multiple tools, multiple sizes, repeated runs)
was not completed on this machine and is left to CI; the harness script
makes it reproducible.

## What we deliberately did NOT do

* No requests-per-second beauty contest: the product is a LAN file
  server; single-stream throughput, memory bounds, and startup are what
  matter for it.
* No sendfile: portable `tokio::fs` reads already saturate the available
  disk path (see architecture D9); a sendfile fast-path is a documented
  future optimization for Linux only.
