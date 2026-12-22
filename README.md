# dock / lanserve

A fast, cross-platform, **read-only** HTTP file server for your local
network. One binary, no dependencies, no frontend framework — Apache-style
directory listings, streaming downloads with HTTP Range support, and
bounded memory (3.8 MiB RSS while streaming a 256 MiB file).

```
$ cd ~/Downloads
$ lanserve --lan

Lanserve v1.0.0

Serving: /home/user/Downloads

Local:   http://127.0.0.1:8080
Network: http://192.168.1.10:8080  (wlan0)

Press Ctrl+C to stop.
```

Open the Network URL on any device on the same Wi-Fi. That's it.

## Install

Download a prebuilt binary from [Releases](https://github.com/kimo-compute/dock/releases)
for your platform, or build from source:

```bash
git clone https://github.com/kimo-compute/dock.git
cd dock
cargo build --release
# binary: target/release/lanserve
```

Termux (Android): `cargo install --path .` inside Termux, or build with
the NDK (see `docs/cross-compilation.md`).

## Usage

```
lanserve [DIRECTORY] [OPTIONS]

Arguments:
  [DIRECTORY]             Directory to serve (default: current)

Options:
  -p, --port <PORT>       Port (default: 8080)
  -H, --host <HOST>       Bind address (default: 127.0.0.1)
      --lan               Share on LAN: bind all interfaces
      --no-index          Disable directory listings (403)
      --hidden            Include hidden files
      --follow-symlinks   Follow in-root symlinks only
      --read-only         Accepted for symmetry (server is always read-only)
      --buffer-size <KiB> Streaming buffer (default: 64)
      --concurrent-downloads <N>  Max simultaneous streams (default: 16)
  -q, --quiet             Errors only
  -v, --verbose           One line per request
  -h, --help              Help
  -V, --version           Version
```

**Default bind is loopback-only.** Nothing is exposed to your network
until you pass `--lan` or `--host 0.0.0.0` explicitly.

## Features

* Apache autoindex-style directory listings — plain HTML, no JavaScript,
  works on mobile browsers, dark-mode aware.
* HTTP Range requests (single, suffix, open-ended; resume downloads).
* Conditional requests (ETag, If-None-Match, If-Modified-Since → 304).
* HEAD, GET; other methods → 405.
* Streaming with bounded memory: a 64 KiB buffer per download, never the
  whole file.
* Unicode filenames, spaces, `%`-encoding all round-trip.
* `text/html` and SVG responses carry `Content-Security-Policy: sandbox`
  so shared HTML cannot execute scripts in your browser.
* Graceful shutdown (SIGINT/SIGTERM, 10 s drain window).

## Security defaults

* Root confinement: every request path is resolved with an `openat`
  component walk (`O_NOFOLLOW`); traversal, encoded traversal, absolute
  paths, Windows device names, backslashes, and NUL bytes are refused.
* Symlinks are NOT followed by default. With `--follow-symlinks`, only
  targets inside the shared root are honored.
* Hidden (dot) files are excluded unless `--hidden`.
* Read-only by construction: no upload/delete endpoints exist.
* Loopback-only bind unless `--lan`/`--host` is given.

Details: `docs/security.md`.

## Supported platforms

| Platform | Status |
| --- | --- |
| Linux x86_64 / ARM64 | built and tested (CI) |
| Windows x64 / ARM64 | built by CI (MSVC) |
| macOS Intel / Apple Silicon | built by CI |
| Android ARM64 (Termux) | built by CI with NDK; Termux build documented |

## Documentation

* `docs/architecture.md` — design decisions (openat confinement, HTTP/1.1
  only, streaming model, panic=unwind rationale, ...)
* `docs/security.md` — threat model and guarantees
* `docs/performance.md` — engineering notes
* `docs/benchmarks.md` — measured numbers (startup 7 ms, RSS 3.8 MiB,
  ~1.2 GB/s local streaming)
* `docs/cross-compilation.md` — per-target build instructions
* `docs/troubleshooting.md` — firewalls, client isolation, hotspots

## Development

```bash
cargo fmt && cargo clippy --all-targets -- -D warnings && cargo test
```

97 tests: 66 unit + 31 integration (real server, real HTTP, security
vectors, 64 MiB streaming, concurrency, symlink escapes).

MIT license. Contributions welcome.
