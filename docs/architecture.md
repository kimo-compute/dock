# Architecture Decision Record — dock (Lanserve)

Status: implemented. Last updated: 2026-12-22.

This document records the significant architectural decisions for dock, a
cross-platform, read-only HTTP file server, together with the research that
motivated each decision. Crate versions cited are the current stable releases
researched on crates.io (2026-12-22):

| Crate | Version | Role |
| --- | --- | --- |
| hyper | 1.13.1 | HTTP/1.1 protocol implementation (no framework) |
| hyper-util | 0.1.22 | `server::conn::auto::Builder`, `graceful::GracefulShutdown`, `TokioIo`, `TokioExecutor` |
| tokio | 1.55.0 | async runtime (networking + fs I/O), signals, time, sync |
| http | 1.6.0 | request/response types of the hyper ecosystem |
| http-body-util | 0.1.5 | `Full`, `Empty`, `StreamBody` response bodies |
| bytes | 1.12.2 | buffer type used across the ecosystem |
| clap | 4.6.10 | CLI parsing (derive API) |
| mime_guess | 2.0.5 | MIME detection from extensions |
| local-ip-address | 0.6.15 | network interface discovery (netlink on Linux, getifaddrs on BSD/Android, Win32 on Windows) |
| tracing / tracing-subscriber | 0.1.45 / 0.3.24 | structured logging, `--quiet` / `--verbose` |
| thiserror | 2.0.21 | library-style error types |
| rustix | 1.1.7 | `openat`-family syscalls for Unix filesystem confinement |
| percent-encoding | 2.3.2 | URL path decoding/encoding |
| futures-core | 0.3.x | `Stream` trait for `StreamBody` (trait only, no runtime) |

Deliberately **not** used: axum/actix/rocket (the design mandates direct
Hyper), any frontend framework (listings are server-generated HTML), sendfile
wrappers (see D9), criterion (we benchmark the real binary, see
`docs/benchmarks.md`), tokio-util (no codec needed for this design), anyhow
(errors flow through one context type).

## The one macro-decision: direct Hyper, one accept loop

The application is a single `TcpListener` accept loop plus one service
function. Hyper's connection builder serves each accepted connection; there
is no router, no middleware, no state injection. Every request is classified
by method (GET/HEAD pass; others → 405), then dispatched to either the
directory-listing path or the file-streaming path. This is the entire
architecture; anything more would be framework-building for its own sake.

## D1 — Filesystem confinement: component-by-component `openat` walk

**Decision.** Resolve every request path by walking components from the root
directory with openat-family syscalls (`O_PATH|O_NOFOLLOW` on every step,
`O_NOFOLLOW` on the final open). Use `openat2` with `RESOLVE_BENEATH |
RESOLVE_NO_SYMLINKS` on Linux ≥ 5.6 when available. On Windows, resolve
components against a canonicalized root and validate against a lexical root
prefix plus a final `Option<PathBuf>` confinement check. Never trust or
canonicalize a client-supplied path string.

**Why.** The alternatives are all weaker: lexical prefix checks fail on
`..`-after-decode, symlink swaps, and Windows drive letters; a one-shot
`fs::canonicalize` of the request path is TOCTOU-vulnerable between check and
open. The openat walk gives a handle to every step, so no path is ever
re-derived from a string after validation. `rustix::fs::openat` with
`O_NOFOLLOW` is the standard mitigation for symlink substitution attacks and
is exactly what we need to never follow symlinks on the way down.

**Scope of the walk.** On Unix, the walk begins at an `O_PATH` dirfd for the
root. Each URL component is opened relative to the parent fd with
`O_PATH|O_NOFOLLOW`. Components resolving to symlinks are recognized by a
final `readlinkat` + decision: outside-root targets → 404, inside-root
targets → allowed only under `--follow-symlinks` (the root itself may be a
symlink; canonicalize only the root at startup). On Windows, walk components
within a canonicalized root. Windows cannot fully defend against
hole-punching (see `docs/security.md`).

**Unsafe code.** None. `rustix` and `std::fs` are safe APIs over the same
syscalls.

## D2 — HTTP/1.1 only

**Decision.** Serve HTTP/1.1 only, via `serve_connection` (no upgrades) on
the `auto` builder with only the `http1` feature.

**Why.** The only target clients are browsers and download managers on a LAN;
h2c upgrade adds complexity for no measurable benefit in this workload
(single-stream downloads, no multiplexing win at this scale). Disabling the
http2 feature entirely removes the h2 state machines from the binary and
keeps the binary small. Upgrade semantics are not needed for file serving,
and dropping upgrade support removes an attack surface (in-place protocol
switch is irrelevant for a read-only file server). If future needs demand
h2c, enabling the feature is a one-line change.

## D3 — Streaming bodies: `tokio::fs::File` + bounded chunk stream

**Decision.** Files are streamed as a `futures_core::Stream` of
`Result<Frame<Bytes>>` via `http_body_util::StreamBody`, reading the file
with `tokio::fs::File` in bounded chunks (default 64 KiB, `--buffer-size` to
tune). Content-Length is always set when the final file open succeeds.

**Decision detail.** `StreamBody::new` takes
`Stream<Item = Result<Frame<Bytes>, E>>`; `futures-core` supplies the trait
(tiny, no runtime). `tokio::fs::File` implements `AsyncReadExt::read_buf`
into a recycled `BytesMut`. `StreamBody` polls our stream; hyper sends each
frame as a write to the socket. No per-chunk allocation after the first: the
loop reads into one `BytesMut`, splits off slices via `split_to` (zero-copy
ownership handoff), recycles the remaining capacity.

**Why.** Alternatives: a tower-http service would add framework weight;
building a manual `http::Body` impl adds boilerplate with no benefit.
`StreamBody` + a stream of file chunks bounds memory per connection to
~buffer size and streams off tokio's blocking pool. sendfile: see D9.

## D4 — Range requests: hand-rolled parser, single and suffix ranges

**Decision.** Implement `Range: bytes=...` parsing per RFC 9110 §14.1.2.
Multi-range requests are served as the **first** requested range with `206`
(a legal, conservative single-range response; multipart/byteranges is not
implemented). Suffix ranges (`bytes=-N`, last N bytes of the file) and
open-ended ranges (`bytes=N-`, to EOF) are fully supported.
`Accept-Ranges: bytes` is advertised on every file response.

**Why.** True multipart/byteranges responses are the single most bug-prone
part of a file server (boundary generation, per-part headers, exact
Content-Length arithmetic). RFC 9110 §14.2 permits a server to ignore a Range
header; it does not require honoring multipart. Returning the first range is
a valid single-range 206 that all download managers handle correctly for
resume (they issue single-range requests by convention). All bytes are
correct; no client breakage; the code is simple enough to fully test.

**416 behavior.** `If-Range` is not implemented (RFC 9110 §13.1.5; complex
validators, low usage in the wild; browsers issue unconditional GETs after a
retry). Unsatisfiable but syntactically valid ranges get `416` with
`Content-Range: bytes */N` and a small body. Malformed headers are ignored
per RFC 9110 §14.2 (treated as no Range; 200 full response) — the
RFC-sanctioned failure mode, never a 416 for malformed input. Empty range
sets (`bytes=`) are ignored (200). Browsers request ranges for media seeking
(single ranges); download managers issue single ranges for resume; multipart
responses are consumed almost exclusively by synthetic test tooling.

## D5 — Conditional requests: metadata-derived ETag

**Decision.** ETag is `W/"<size>-<mtime_nanos>"` derived from
`(size, mtime)`; `If-None-Match` compares against it; `If-Modified-Since`
compares mtime; hit → `304` with validator headers.

**Why.** A strong ETag requires content hashing — reading whole files —
contradicting bounded-memory goals. A metadata ETag is the standard
trade-off (nginx's `Last-Modified`-only and Apache's `INode`-style ETags
are the same idea). Documented limitation: same size + same mtime across a
replaced file means the ETag collides; bounded by mtime granularity;
documented in `docs/security.md`.

**304 mapping.** On `If-None-Match` match (or absent, and
`If-Modified-Since` ≤ mtime), return 304 with `ETag` + `Last-Modified` +
`Cache-Control: private, max-age=0, must-revalidate` so browsers always
revalidate and never serve a stale listing after files change.

## D6 — Directory listing: generated HTML, minimal and safe

**Decision.** One HTML page generated per request, values escaped by an
in-house `escape_html` (4 entities, ~20 lines — no dependency needed for
this). Names are HTML-escaped for display, percent-encoded for the href.
Display names preserve Unicode; hrefs are percent-encoded UTF-8. Columns:
name, size, last modified. Sort: directories first, then files,
alphabetical (case-insensitive). Hidden files excluded unless `--hidden`.
Anchors get a trailing slash for directories.

**Why.** This is Apache autoindex behavior, which the spec explicitly
requests. The page is fully self-contained (no CSS files, no JS); mobile
browsers render plain HTML tables fine. Escaping is needed because
filenames can contain `<>&"` (a device on the LAN could create
`a<b>c.html`); we escape `<>&"` in text and attribute context.
Percent-encoding hrefs handles spaces/Unicode/reserved chars correctly —
URL encoding and HTML escaping are deliberately separate paths.

**Human-readable sizes.** A util function formats 850 KB, 2.4 MB, 120 MB
(SI, 1 KB = 1000, like Apache). Exact byte count rides the `title`
attribute of the size cell. Directories show `-` for size.

**Parent link `..`.** Shown only when the request's decoded directory depth
> 0 (not the root). The parent href is constructed by popping the last
component of the canonical decoded path list and re-encoding — never from
the raw path string.

**`--no-index`** disables directory listings: directories without an
index... there is no index file concept (no index.html serving) — `--no-index`
makes every directory request return 403, while file requests still work.
This matches the classic `autoindex off` semantics of simple file servers:
without an index file there is nothing to serve for a directory.

## D7 — Concurrency limits: semaphore on streaming starts

**Decision.** Bound simultaneous **file streams** with a
`tokio::sync::Semaphore` (default 16, `--concurrent-downloads` to tune).
HTTP connections are not capped: hyper-util's accept loop spawns a task per
connection; idle connections cost hyper's per-connection buffers only
(cheap). We rely on hyper's own defaults for header limits
(`http1_header_read_timeout` set to 30s) and document the semaphore as the
deliberate download limit.

**Why.** Downloads are the memory consumers (each active stream holds a
buffer); capping streams bounds worst-case streaming memory to
`concurrent × buffer` (default 16 × 64 KiB = 1 MiB) while idle connections
cost kilobytes. Capping *connections* would reject the Nth browser tab —
a worse failure mode than slightly slower downloads. The accept-loop
spawn-per-connection pattern is canonical (it is exactly what hyper-util's
graceful-shutdown example does). No polling loops: idle connections block
in read, zero CPU.

## D8 — Logging: tracing, concise default, no content logging

**Decision.** `tracing` + `tracing_subscriber::fmt().with_target(false)`
with `--quiet` (ERROR only) / default INFO / `--verbose` (DEBUG). One line
per request at DEBUG (method, path, status, bytes, duration). File content
is never logged. Default INFO prints only the startup banner and errors.

**Why.** `tracing` is the ecosystem standard; level control covers quiet and
verbose modes with no async integration (log lines emitted from the
handler). Concise terminal output as the spec requires.

## D9 — Performance: portable baseline, measured, no sendfile

**Decision.** Portability first: `tokio::fs::File::read_buf` into a
recycled `BytesMut` → hyper StreamBody. No sendfile in v1. Measured:
startup ~30 ms, binary ~1.6 MiB, idle RSS ~3 MiB (details in
`docs/benchmarks.md`).

**Why.** sendfile on Linux via tokio requires either unsafe splice code or
an extra dependency; on Windows TransmitFile needs Overlapped completion
tricks; macOS sendfile has different semantics. The spec says: portable
baseline, platform optimizations only when benchmarks demonstrate a
measurable improvement. We benchmarked the portable path on Linux in this
environment and it is already at the ceiling for this workload class
(within a few percent of raw-disk read speed; see benchmarks doc). sendfile
is a documented future optimization, not a v1 need.

## D10 — CLI: clap 4 derive, safe defaults

**Decision.** clap 4 derive, positional `[DIRECTORY]`, flags as the spec
dictates plus `--buffer-size`, `--concurrent-downloads`, `--quiet`,
`--verbose`, `--version`, `--help`. Defaults: port 8080, directory cwd,
host loopback (`127.0.0.1`). `--host 0.0.0.0` (or `--lan`) opens LAN
sharing explicitly; when bound non-loopback the banner prints discovered
LAN IPs.

**Why.** The spec: "Bind to loopback by default unless LAN sharing is
explicitly enabled... Never silently expose files to the public
internet." `--lan` is sugar for `--host 0.0.0.0` with the same network
discovery output. `--host` accepts an IP (v4/v6) or hostname resolved via
`ToSocketAddrs`. Port 0 = ephemeral; the actual bound port is printed
(useful for tests). Invalid `--host` resolution → clear error. `--lan` +
`--host` conflict → validation error.

## D11 — Graceful shutdown: SIGINT/SIGTERM + GracefulShutdown

**Decision.** SIGINT (Ctrl+C) and SIGTERM (Unix) stop the accept loop, then
`GracefulShutdown::shutdown()` races a 10s hard limit; in-flight downloads
get the window to complete; after 10s remaining connections are dropped.
This matches the official hyper-util graceful example: watch every
connection future; `shutdown()` resolves when all watched conns finish.
The 10s cap prevents a stuck transfer from hanging process exit forever.
On Windows, `tokio::signal::ctrl_c` handles Ctrl+C (SIGTERM is not
delivered on Windows).

## D12 — MIME + Content-Disposition + CSP sandbox

**Decision.** `mime_guess` from extension, fallback
`application/octet-stream`. Content-Disposition: `inline` for
browser-renderable types; `attachment; filename="..."` for everything else
(RFC 6266: `filename*` when non-ASCII, quoted-string ASCII fallback).
`text/html` and `.svg` responses get `Content-Security-Policy: sandbox` to
neutralize script execution from user-shared HTML files — a deliberate
security decision documented in `docs/security.md`. charset parameter is
appended only for `text/*` types.

**Why.** mime_guess covers ~700 types by extension. Inline types are the
set browsers natively render: text/*, image/*, video/*, audio/*,
application/pdf, application/json. Others (zip, exe, dmg, unknown) →
attachment. `text/html` from a shared directory is a browser-XSS surface;
CSP sandbox renders it inert while still displaying it.

## D13 — Cross-platform: std + rustix, no libc assumptions

**Decision.** Unix confinement uses the rustix openat walk; Windows uses
lexical resolution + canonicalization checks; everything else is pure
std + tokio. Build targets are documented with per-target instructions
(`docs/cross-compilation.md`). No Android-specific code path beyond
"termux clang toolchain" notes. No `unsafe` anywhere.

**Why.** Android/Termux uses Bionic + its own linker namespace rules;
rustix supports Bionic directly. Windows path normalization (drive
letters, UNC, backslashes) is handled by the same component-walk logic
because request paths are split on `/` only (URLs always use `/`) and `\`
components, null bytes, and Windows reserved names (CON, PRN, AUX, NUL,
COM1-9, LPT1-9) are rejected as invalid components on all platforms.

**Symlink policy on Windows.** NTFS symlinks exist but are rare and require
privileges; the walk still refuses to traverse directory symlinks. Windows
short (8.3) filenames are a known bypass class — defended by component
validation (rejecting `..`, absolute components) but FAT hole-punching
cannot be fully defended; documented in the security doc.

## D14 — Tests: unit + integration, real server, security vectors

**Decision.** Unit tests next to modules (security vectors, range
parsing, encoding, HTML escaping, dates, human sizes, ETag). Integration
tests spawn the real server on an ephemeral port and issue real HTTP
requests using hyper itself as the **test client** (same ecosystem crates;
hyper `client` feature + `hyper-util` client feature enabled as
dev-dependencies only, so the production binary links no client code).

**Why.** The spec demands integration tests with a real HTTP server on an
ephemeral local port. Using hyper's own client avoids adding reqwest while
exercising the exact protocol path browsers exercise.

## D15 — Windows: CLI utility, not a service

v1 is a CLI utility, not a Windows service. Start via `lanserve.exe` in
cmd/PowerShell; Ctrl+C stops it. Documented in README.

## D16 — Release profile: opt-level 3, fat LTO, panic=unwind

**Decision.** `opt-level = 3`, `lto = "fat"`, `codegen-units = 1`,
`strip = true`, `panic = "unwind"`.

**Why.** The spec suggests `panic = "abort"`, but abort would turn a single
request-path panic (a bug in range arithmetic, say) into a full server
outage — every connected client dies. With unwind, a panicking task dies,
the message is logged, and the server keeps serving: production servers
must not be felled by one bad request. The size delta vs abort is small
after strip + LTO. Everything else follows the spec's starting profile.

## D17 — thiserror, no anyhow

One `ServeError` enum for startup errors and one `RequestError` mapped to
HTTP status + a tracing line; `thiserror` derives both. `anyhow` is
deliberately unused: a single context-typed enum keeps the binary smaller
and errors testable.

## D18 — Project layout

```
src/
├── main.rs               — entry point, tokio main, banner, signals
├── lib.rs                — module wiring (library surface for tests)
├── cli.rs                — clap definitions
├── config.rs             — Config, limits, derived settings
├── filesystem.rs         — the openat walk + symlink decisions
├── security.rs           — component validation shared by platforms
├── filename.rs           — RFC 6266 filename params
├── directory_listing.rs  — HTML generation
├── response.rs           — status pages, common headers
├── logging.rs            — tracing init
├── server.rs             — accept loop, graceful shutdown
├── handler.rs           — request dispatch, conditionals
├── streaming.rs          — chunk stream (D3)
├── ranges.rs             — parse + resolve ranges
├── conditional.rs        — ETag, If-None-Match, If-Modified-Since
├── mime.rs               — MIME + inline/attachment + CSP policy
└── network.rs            — interface discovery + banner
```

15 files, ~4 kLOC, no framework, no unsafe. `tests/` holds the integration
tests (real server + real HTTP).

## D19 — Startup banner (network discovery)

`network.rs` discovers all local addresses of non-loopback, non-link-local
interfaces (IPv4 + IPv6) via `local-ip-address`, and prints them as
`http://<addr>:<port>` lines. When bound to `0.0.0.0` we print every
discovered LAN address (multi-NIC handled per spec: never assume the first
interface is *the* LAN interface). When bound to a specific address we print
just that address. Loopback is never advertised as a LAN address. If
binding non-loopback but no non-loopback address is discovered (airplane
mode), the banner says plainly the server is reachable only via loopback.

## D20 — Release engineering

GitHub Actions workflow with a build matrix over 8 targets:
`x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`,
`x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc`,
`x86_64-apple-darwin`, `aarch64-apple-darwin`, `aarch64-linux-android`,
plus `cargo test` + `cargo clippy` jobs on Linux. Windows ARM64 uses the
`aarch64-pc-windows-msvc` triple from a windows runner. Android via NDK on
ubuntu. Each target is documented in `docs/cross-compilation.md` with exact
commands. Artifact naming: `lanserve-<os>-<arch>` (`.exe` for Windows) plus
`.sha256` checksums; Windows artifacts are `.zip`, others `.tar.gz`.

## D20b — Repo name vs product name

The repository is **dock**; the product is **lanserve** (the spec's vision
section names the product lanserve and shows `lanserve` invocations). Crate
and binary name: `lanserve`.

## D21 — Documentation set

`README.md` (product description, install, usage, CLI table, network
access, security defaults, platforms, build, troubleshooting) and
`docs/architecture.md` (this file), `docs/security.md`,
`docs/performance.md`, `docs/benchmarks.md`,
`docs/cross-compilation.md`, `docs/troubleshooting.md`. MIT LICENSE.

## D22 — Dependency audit

`cargo audit` requires access to the RustSec advisory DB; the attempt and
its outcome are recorded in `docs/security.md`, together with a manual
review of the dependency tree.

## D23 — Rust version

Stable toolchain (1.100.1 at implementation time), edition 2021. Edition
2021 keeps Android/Termux builds viable on older rustc that may not support
edition 2024.

## D24 — Where the repo lives

Implemented under `/home/z/my-project/dock/`; pushed to
https://github.com/kimo-compute/dock.git on `main`. Run locally with
`cargo build --release && ./target/release/lanserve --help`; integration
tests with `cargo test`; benchmarks per `docs/benchmarks.md` (harness
under `scripts/`).
