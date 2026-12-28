//! Finds Vesper Hubs on Home Wi-Fi and Tailscale. Each result is `(url, name)`.

use serde_json::Value;
use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::{TcpStream, UdpSocket};
use tokio::process::Command;
use tokio::sync::Semaphore;

pub const DISCOVERY_UDP_PORT: u16 = 8481;

/// What `program` printed, or `None` when it is missing or fails.
async fn output_of(program: &str, args: &[&str]) -> Option<Vec<u8>> {
    let output = Command::new(program).args(args).output().await.ok()?;
    output.status.success().then_some(output.stdout)
}

fn is_hub(answer: &Value) -> bool {
    answer.get("vesper_hub").and_then(Value::as_bool) == Some(true)
}

// Anything on the network can answer, so neither its name nor its address may control the terminal it is shown in.
fn hub_name(answer: &Value, fallback: &str) -> String {
    let name = answer.get("device_name").and_then(Value::as_str).unwrap_or_default();
    let name: String = name.trim().chars().filter(|c| !crate::is_hidden(*c)).take(64).collect();
    if name.is_empty() { fallback.to_string() } else { name }
}

fn hub_url(answer: &Value) -> Option<&str> {
    answer.get("hub_url").and_then(Value::as_str).filter(|url| !url.chars().any(|c| crate::is_hidden(c) || c.is_whitespace()))
}

async fn ask_hub(base: &str, timeout_secs: u64) -> Option<Value> {
    crate::http_client::http_get_json::<Value>(&format!("{base}/api/pair/hub"), timeout_secs).await.ok().filter(is_hub)
}

/// Runs the probes, at most `limit` at once, and returns the Hubs they found in the same order.
async fn probe_all<F>(probes: impl Iterator<Item = F>, limit: usize) -> Vec<(String, String)>
where
    F: Future<Output = Option<(String, String)>> + Send + 'static,
{
    let sem = Arc::new(Semaphore::new(limit));
    let tasks: Vec<_> = probes
        .map(|probe| {
            let sem = Arc::clone(&sem);
            tokio::spawn(async move {
                let _permit = sem.acquire().await.ok()?;
                probe.await
            })
        })
        .collect();
    let mut found = Vec::new();
    for task in tasks {
        found.extend(task.await.ok().flatten());
    }
    found
}

pub async fn discover_lan_hubs_udp() -> Vec<(String, String)> {
    let Ok(sock) = UdpSocket::bind("0.0.0.0:0").await else {
        return Vec::new();
    };
    if sock.set_broadcast(true).is_err() {
        return Vec::new();
    }
    let probe = br#"{"vesper_discover":1}"#;
    let mut targets = vec![Ipv4Addr::BROADCAST];
    for (_, bcast) in local_lan_ipv4_subnets().await {
        if let Some(b) = bcast
            && !targets.contains(&b)
        {
            targets.push(b);
        }
    }
    for addr in targets {
        let _ = sock
            .send_to(probe, SocketAddr::V4(SocketAddrV4::new(addr, DISCOVERY_UDP_PORT)))
            .await;
    }

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let deadline = Instant::now() + Duration::from_millis(350);
    let mut buf = [0u8; 512];
    while Instant::now() < deadline {
        let rem = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(rem, sock.recv_from(&mut buf)).await {
            Ok(Ok((len, _))) => {
                if let Ok(val) = serde_json::from_slice::<Value>(&buf[..len])
                    && is_hub(&val)
                    && let Some(url) = hub_url(&val)
                    && (url.starts_with("http://") || url.starts_with("https://"))
                    && seen.insert(url.to_string())
                {
                    out.push((url.to_string(), hub_name(&val, "Vesper Hub")));
                }
            }
            _ => break,
        }
    }
    out
}

fn is_rfc1918_lan(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168)
}

fn is_ignored_lan_iface(iface: &str) -> bool {
    iface == "lo"
        || ["tailscale", "docker", "br-", "virbr", "veth", "cni", "podman", "wg"].iter().any(|prefix| iface.starts_with(prefix))
}

/// Returns `(local_ip, optional_broadcast_ip)` for each global RFC1918 LAN interface.
async fn local_lan_ipv4_subnets() -> Vec<(Ipv4Addr, Option<Ipv4Addr>)> {
    let Some(output) = output_of("ip", &["-4", "-o", "addr", "show", "scope", "global"]).await else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&output);
    let mut out = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 || is_ignored_lan_iface(cols[1]) {
            continue;
        }
        let Some(cidr) = cols.get(3) else { continue };
        let Some((ip_s, _prefix_s)) = cidr.split_once('/') else { continue };
        let Ok(ip) = ip_s.parse::<Ipv4Addr>() else { continue };
        if !is_rfc1918_lan(ip) {
            continue;
        }
        let bcast = cols
            .iter()
            .position(|&tok| tok == "brd")
            .and_then(|idx| cols.get(idx + 1))
            .and_then(|s| s.parse::<Ipv4Addr>().ok());
        out.push((ip, bcast));
    }
    out
}

/// Outbound TCP discovery for Home Wi-Fi Hubs (`:8480/api/pair/hub`).
/// Unlike UDP broadcast, outbound TCP is tracked as ESTABLISHED by Linux `nf_conntrack`
/// and passes cleanly through Omarchy's default `ufw` firewall on the kid's computer.
pub async fn discover_lan_hubs_tcp(port: u16) -> Vec<(String, String)> {
    let local_subnets = local_lan_ipv4_subnets().await;
    let self_ips: HashSet<Ipv4Addr> = local_subnets.iter().map(|(ip, _)| *ip).collect();

    // Pass 1: Fast probe of active ARP/neighbor table entries (~100ms).
    let mut neigh_ips = Vec::new();
    if let Some(output) = output_of("ip", &["-4", "neigh", "show"]).await {
        let text = String::from_utf8_lossy(&output);
        for line in text.lines() {
            let cols: Vec<&str> = line.split_whitespace().collect();
            let Some(ip_s) = cols.first() else { continue };
            if cols.last().is_some_and(|s| *s == "FAILED") {
                continue;
            }
            if let Some(dev_idx) = cols.iter().position(|&t| t == "dev")
                && cols.get(dev_idx + 1).is_some_and(|i| is_ignored_lan_iface(i))
            {
                continue;
            }
            if let Ok(ip) = ip_s.parse::<Ipv4Addr>()
                && is_rfc1918_lan(ip)
                && !self_ips.contains(&ip)
                && !neigh_ips.contains(&ip)
            {
                neigh_ips.push(ip);
            }
        }
    }

    let found = probe_lan_tcp_candidates(&neigh_ips, port).await;
    if !found.is_empty() {
        return found;
    }

    // Pass 2: Parallel /24 RFC1918 subnet sweep (capped at 2 unique /24s, ~0.8s total).
    let mut seen_prefixes = HashSet::new();
    let mut sweep_ips = Vec::new();
    let neigh_set: HashSet<Ipv4Addr> = neigh_ips.into_iter().collect();
    for (local_ip, _) in &local_subnets {
        let [a, b, c, _] = local_ip.octets();
        if !seen_prefixes.insert((a, b, c)) {
            continue;
        }
        for host in 1u8..=254u8 {
            let candidate = Ipv4Addr::new(a, b, c, host);
            if !self_ips.contains(&candidate) && !neigh_set.contains(&candidate) {
                sweep_ips.push(candidate);
            }
        }
        if seen_prefixes.len() >= 2 {
            break;
        }
    }

    probe_lan_tcp_candidates(&sweep_ips, port).await
}

async fn probe_lan_tcp_candidates(ips: &[Ipv4Addr], port: u16) -> Vec<(String, String)> {
    let probes = ips.iter().copied().map(|ip| async move {
        let addr = SocketAddr::V4(SocketAddrV4::new(ip, port));
        drop(tokio::time::timeout(Duration::from_millis(220), TcpStream::connect(addr)).await.ok()?.ok()?);
        let base = format!("http://{ip}:{port}");
        let answer = ask_hub(&base, 2).await?;
        Some((base, hub_name(&answer, "Vesper Hub")))
    });
    probe_all(probes, 64).await
}

/// Online Tailscale computers to ask, at most 64.
fn online_tailscale_hosts(status: &Value) -> Vec<String> {
    let peers = status.get("Peer").and_then(Value::as_object);
    peers
        .into_iter()
        .flat_map(|peers| peers.values())
        .filter(|peer| peer.get("Online").and_then(Value::as_bool) == Some(true))
        .filter_map(|peer| peer.get("DNSName")?.as_str())
        .map(|dns| dns.trim().trim_end_matches('.').to_string())
        .filter(|host| !host.is_empty())
        .take(64)
        .collect()
}

pub async fn discover_tailscale_hubs() -> Vec<(String, String)> {
    let status = output_of("tailscale", &["status", "--json"]).await.and_then(|out| serde_json::from_slice::<Value>(&out).ok());
    let hosts = status.map(|status| online_tailscale_hosts(&status)).unwrap_or_default();
    let probes = hosts.into_iter().map(|host| async move {
        for base in [format!("https://{host}:8443"), format!("https://{host}")] {
            if let Some(answer) = ask_hub(&base, 3).await {
                let url = hub_url(&answer).filter(|u| u.starts_with("https://")).unwrap_or(&base);
                return Some((url.to_string(), hub_name(&answer, &host)));
            }
        }
        None
    });
    probe_all(probes, 8).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn finds_only_hubs_among_the_computers_on_the_network() {
        let answer = |ip: &str| match ip {
            "127.0.0.2" => r#"{"vesper_hub":true,"device_name":"Den"}"#,
            "127.0.0.3" => r#"{"vesper_hub":true}"#,
            "127.0.0.4" => r#"{"vesper_hub":false,"device_name":"Kid's laptop"}"#,
            "127.0.0.5" => r#"{"vesper_hub":true,"device_name":"\u001b[31m\u202eStudy\r\n\u0007"}"#,
            _ => "a printer",
        };
        let listener = tokio::net::TcpListener::bind("0.0.0.0:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let body = answer(&sock.local_addr().unwrap().ip().to_string());
                let _ = sock.read(&mut [0; 1024]).await;
                let _ = sock.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
            }
        });
        let ips: Vec<Ipv4Addr> = (2..=6).map(|n| Ipv4Addr::new(127, 0, 0, n)).collect();
        let hub = |ip: &str, name: &str| (format!("http://{ip}:{port}"), name.to_string());
        assert_eq!(probe_lan_tcp_candidates(&ips, port).await, [hub("127.0.0.2", "Den"), hub("127.0.0.3", "Vesper Hub"), hub("127.0.0.5", "[31mStudy")]);
        for hidden in ["\u{1b}[2J", "\u{202e}"] {
            assert_eq!(hub_url(&serde_json::json!({ "hub_url": format!("http://10.0.0.2:8480/{hidden}") })), None);
        }
    }

    #[test]
    fn asks_only_tailscale_computers_that_are_online() {
        let status = serde_json::json!({ "Peer": {
            "a": { "DNSName": "hub.example.ts.net.", "Online": true },
            "b": { "DNSName": "laptop.example.ts.net.", "Online": false },
            "c": { "DNSName": "", "Online": true },
            "d": { "Online": true },
        } });
        assert_eq!(online_tailscale_hosts(&status), ["hub.example.ts.net"]);
        assert!(online_tailscale_hosts(&serde_json::json!({ "Peer": null })).is_empty());
    }
}
