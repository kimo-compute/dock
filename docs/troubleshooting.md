# Troubleshooting

## "It doesn't show up on my phone"

1. **Did you pass `--lan` or `--host 0.0.0.0`?** The default bind is
   loopback-only (your machine only). The banner says so explicitly.
2. **Same network?** Phone on 5 GHz guest Wi-Fi and laptop on the main
   SSID are often different subnets. Check the printed Network URL
   matches your phone's subnet.
3. **AP/client isolation** ("wireless isolation", "AP isolation") on
   routers and *all public/hotel Wi-Fi* blocks device-to-device traffic.
   Use a hotspot from one of the devices instead.
4. **Firewall on the serving machine**:
   * Linux: `sudo ufw allow 8080/tcp` (ufw) or add the port in
     firewalld/iptables.
   * Windows: allow `lanserve.exe` through Windows Defender Firewall
     (it prompts on first `--lan` run — allow on Private networks).
   * macOS: System Settings → Network → Firewall → Options → allow
     `lanserve`.
5. **Android hotspot**: the phone (server) is reachable at the gateway
   address printed in the banner; client isolation is off by default on
   hotspots, so this usually works when router Wi-Fi doesn't.
6. **Address ambiguity**: the banner prints *every* LAN interface —
   laptops with Ethernet + Wi-Fi + docker bridges show several URLs;
   only the one on your client's subnet will respond.

## Port already in use

`lanserve: failed to bind 0.0.0.0:8080: Address already in use (os error 98)`
→ pass `--port` with a free port, or stop the other server. Port 0 picks
an ephemeral port and the banner prints it.

## Downloads stall or abort on resume

* lanserve advertises `Accept-Ranges: bytes`; curl/wget resume works:
  `curl -C - http://host:8080/file`.
* Multi-range requests get the *first* range as a single 206 (documented
  in architecture.md D4); download managers issue single ranges, so
  resume is unaffected.

## Permission errors

The server process needs read access to the directory you serve. The
error `403 Permission denied` means the OS denied a read. Serving a
directory you can `ls` is sufficient.

## Symlinks return 404

Symlinks are never followed by default. `--follow-symlinks` follows only
targets inside the served root; anything else stays 404 by design.

## Hidden files missing

Dotfiles are hidden by default; add `--hidden`.

## Windows: `\\server\share` paths

Serve a local directory. UNC roots are not supported as the shared root;
map the share to a drive letter first.

## It's slow

Read `docs/performance.md` first (buffer-size guidance). On LAN, check
Wi-Fi signal before blaming the server: 1 GbE saturates ~110 MB/s,
which lanserve exceeds locally (see `docs/benchmarks.md`).
