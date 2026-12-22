//! Network interface discovery and the startup banner (D19).

use local_ip_address::list_afinet_netifas;
use std::net::{IpAddr, SocketAddr};

/// A LAN-reachable address of this host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceAddr {
    pub ip: IpAddr,
    /// Interface name when available (e.g. `wlan0`, `en0`).
    pub name: String,
}

/// All LAN-reachable candidate addresses: non-loopback, non-link-local,
/// preferring IPv4. Loopback is never included (per spec).
pub fn lan_addresses() -> Vec<InterfaceAddr> {
    let mut out = Vec::new();
    if let Ok(list) = list_afinet_netifas() {
        for (name, ip) in list {
            let eligible = match ip {
                IpAddr::V4(v4) => !v4.is_loopback() && !v4.is_link_local(),
                IpAddr::V6(v6) => {
                    // link-local fe80::/10
                    let seg = v6.segments();
                    !(v6.is_loopback() || (seg[0] & 0xffc0) == 0xfe80)
                }
            };
            if eligible {
                out.push(InterfaceAddr { ip, name });
            }
        }
    }
    // IPv4 first (most LANs, most browsers' happy path), then IPv6.
    out.sort_by_key(|a| match a.ip {
        IpAddr::V4(_) => 0,
        IpAddr::V6(_) => 1,
    });
    out
}

/// Whether the listener is bound to loopback only.
fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host.eq_ignore_ascii_case("127.0.0.1")
        || host.eq_ignore_ascii_case("::1")
        || host.eq_ignore_ascii_case("[::1]")
}

/// Print the startup banner. `local` is the actually-bound socket addr
/// (which may differ from the requested one when port 0 was used).
pub fn print_banner(root: &str, host: &str, local: SocketAddr) {
    let version = env!("CARGO_PKG_VERSION");
    println!("Lanserve v{version}");
    println!();
    println!("Serving: {root}");
    println!();

    // Local line: use the bound port; if bound to wildcard, loopback is
    // always reachable.
    let local_ip = if local.ip().is_unspecified() {
        std::net::IpAddr::from(std::net::Ipv4Addr::LOCALHOST)
    } else {
        local.ip()
    };
    println!("Local:   http://{local_ip}:{}", local.port());

    if is_loopback_host(host) {
        println!();
        println!("Loopback-only. To share with your network, use --lan or --host 0.0.0.0");
    } else {
        if local.ip().is_unspecified() {
            let addrs = lan_addresses();
            if addrs.is_empty() {
                println!("Network: (no non-loopback interface found; reachable via loopback only)");
            } else {
                for a in addrs {
                    println!("Network: http://{}:{}  ({})", a.ip, local.port(), a.name);
                }
            }
        } else {
            println!("Network: http://{local_ip}:{}", local.port());
        }
    }

    println!();
    println!("Press Ctrl+C to stop.");
}

/// Wait for SIGINT or SIGTERM (Ctrl+C on Windows covers SIGINT).
pub async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm =
            signal(SignalKind::terminate()).expect("SIGTERM handler can be installed");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = sigterm.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c()
            .await
            .expect("ctrl_c handler can be installed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_never_advertised() {
        // The discovery list must never contain loopback.
        for a in lan_addresses() {
            assert!(!a.ip.is_loopback(), "{:?} is loopback", a.ip);
        }
    }

    #[test]
    fn ipv4_preferred() {
        let addrs = lan_addresses();
        let mut seen_v6 = false;
        for a in &addrs {
            match a.ip {
                IpAddr::V4(_) => assert!(!seen_v6, "IPv4 must sort before IPv6"),
                IpAddr::V6(_) => seen_v6 = true,
            }
        }
    }

    #[test]
    fn host_classification() {
        assert!(is_loopback_host("127.0.0.1"));
        assert!(is_loopback_host("::1"));
        assert!(!is_loopback_host("0.0.0.0"));
    }
}
