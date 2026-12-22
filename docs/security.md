# Security model

## Threat model

lanserve exposes the contents of one directory to devices on a LAN. The
threats we defend against, in order:

1. **Path traversal** — a hostile client reading files outside the root.
2. **Symlink attacks** — symlinks that resolve outside the root, symlink
   substitution races (TOCTOU).
3. **XSS via shared files** — another device plants `evil.html`; your
   browser opens it from your server.
4. **Resource exhaustion** — many clients, huge files, fast requests.

Not in scope: authentication/authorization (read-only LAN utility by
design), HTTPS (LAN plaintext; use a tunnel if you need confidentiality),
and protecting against a user with local shell access (they can already
read the files).

## Filesystem confinement (Unix)

Every request is resolved by a component-by-component `openat` walk from
the root directory with `O_NOFOLLOW` at every step:

* Components are percent-decoded once, then validated (`.`/`..`, empty,
  NUL, backslash, Windows drive prefixes and device names all rejected).
* Intermediate components are opened as directories relative to the
  parent fd — a string path is never reassembled and handed to the OS.
* The final component is opened `O_NOFOLLOW` and classified with `fstat`
  of the same handle, so metadata and bytes cannot disagree (no TOCTOU
  between stat and read).
* Symlink components fail with `ELOOP`; only then is `readlinkat` called,
  the target canonicalized, and — only under `--follow-symlinks` and only
  if the canonical target lies under the canonical root — followed.
  Out-of-root targets and dangling links → 404. Loops → 404.
* FIFOs, sockets, and devices are never served.

**Windows note:** the Windows walker uses per-component
`symlink_metadata` checks within a canonicalized root. NTFS 8.3 short
names and FAT "hole punching" cannot be fully defended against without
handle-based APIs beyond std; component validation rejects the classic
vectors (`..`, drive prefixes, device names, backslashes, trailing dots).

Known limitation (both platforms): an attacker with *write* access to the
shared tree could race a directory swap at the moment of opening. The
openat walk bounds this to the leaf component, and the fstat-after-open
pattern means the served bytes always belong to the opened inode.

## ETag weakness

`W/"size-mtime"` is a metadata-derived weak validator: two files with
identical size and mtime share a tag. Consequence: a 304 in place of a
200 after a same-size, same-mtime replacement. Acceptable for a LAN file
server (nginx's Last-Modified-only approach has the same property with
second granularity). Content hashing would require reading whole files —
rejected for bounded memory.

## HTML/SVG sandbox

`text/html` and `image/svg+xml` responses carry
`Content-Security-Policy: sandbox`: the file renders, but scripts,
plugins, and same-origin access are disabled. This is why serving a
shared HTML file is not equivalent to executing it in your browser.

## Log hygiene

Log lines contain method, path, status, size, duration — never file
contents, query strings, or client data. Errors for expected client
disconnects are DEBUG, not WARN.

## Dependency audit

`cargo audit` was attempted in the build sandbox but the RustSec
advisory DB was unreachable from that network; no advisory scan could
run. Manual review of the 17-crate runtime tree: hyper/tokio/http/clap/
rustix ecosystem, all widely-audited crates, no transitive oddities in
`Cargo.lock`. Re-run `cargo audit` in CI where the advisory DB is
reachable before shipping a release.
