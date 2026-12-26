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
                    && val.get("vesper_hub").and_then(Value::as_bool) == Some(true)
                    && let Some(url) = val.get("hub_url").and_then(Value::as_str)
                    && (url.starts_with("http://") || url.starts_with("https://"))
                    && seen.insert(url.to_string())
                {
                    let name = val
                        .get("device_name")
                        .and_then(Value::as_str)
                        .unwrap_or("Vesper Hub")
                        .to_string();
                    out.push((url.to_string(), name));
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
        || iface.starts_with("tailscale")
        || iface.starts_with("docker")
        || iface.starts_with("br-")
        || iface.starts_with("virbr")
        || iface.starts_with("veth")
        || iface.starts_with("cni")
        || iface.starts_with("podman")
        || iface.starts_with("wg")
}

/// Returns `(local_ip, optional_broadcast_ip)` for each global RFC1918 LAN interface.
async fn local_lan_ipv4_subnets() -> Vec<(Ipv4Addr, Option<Ipv4Addr>)> {
    let Ok(output) = Command::new("ip")
        .args(["-4", "-o", "addr", "show", "scope", "global"])
        .output()
        .await
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&output.stdout);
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
    if let Ok(output) = Command::new("ip").args(["-4", "neigh", "show"]).output().await
        && output.status.success()
    {
        let text = String::from_utf8_lossy(&output.stdout);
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
    if ips.is_empty() {
        return Vec::new();
    }
    let sem = Arc::new(Semaphore::new(64));
    let mut handles = Vec::with_capacity(ips.len());
    for &ip in ips {
        let permit_sem = Arc::clone(&sem);
        handles.push(tokio::spawn(async move {
            let _permit = permit_sem.acquire().await.ok()?;
            let addr = SocketAddr::V4(SocketAddrV4::new(ip, port));
            let stream = tokio::time::timeout(Duration::from_millis(220), TcpStream::connect(addr))
                .await
                .ok()?
                .ok()?;
            drop(stream);
            let base = format!("http://{ip}:{port}");
            let info = crate::http_client::http_get_json::<Value>(&format!("{base}/api/pair/hub"), 2)
                .await
                .ok()?;
            if info.get("vesper_hub").and_then(Value::as_bool) == Some(true) {
                let name = info
                    .get("device_name")
                    .and_then(Value::as_str)
                    .unwrap_or("Vesper Hub")
                    .to_string();
                Some((base, name))
            } else {
                None
            }
        }));
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for h in handles {
        if let Ok(Some((url, name))) = h.await
            && seen.insert(url.clone())
        {
            out.push((url, name));
        }
    }
    out
}

pub async fn discover_tailscale_hubs() -> Vec<(String, String)> {
    let Ok(output) = Command::new("tailscale")
        .args(["status", "--json"])
        .output()
        .await
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let Ok(val) = serde_json::from_slice::<Value>(&output.stdout) else {
        return Vec::new();
    };
    let Some(peers) = val.get("Peer").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    for peer in peers.values() {
        if peer.get("Online").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        if let Some(dns) = peer.get("DNSName").and_then(Value::as_str) {
            let host = dns.trim().trim_end_matches('.');
            if !host.is_empty() {
                candidates.push(host.to_string());
            }
        }
        if candidates.len() >= 64 {
            break;
        }
    }

    let sem = Arc::new(Semaphore::new(8));
    let mut tasks = Vec::with_capacity(candidates.len());
    for host in candidates {
        let sem = Arc::clone(&sem);
        tasks.push(tokio::spawn(async move {
            let Ok(_permit) = sem.acquire_owned().await else {
                return None;
            };
            for base in [format!("https://{host}:8443"), format!("https://{host}")] {
                if let Ok(info) =
                    crate::http_client::http_get_json::<Value>(&format!("{base}/api/pair/hub"), 3).await
                    && info.get("vesper_hub").and_then(Value::as_bool) == Some(true)
                {
                    let name = info
                        .get("device_name")
                        .and_then(Value::as_str)
                        .unwrap_or(&host)
                        .to_string();
                    let hub_url = info
                        .get("hub_url")
                        .and_then(Value::as_str)
                        .filter(|u| u.starts_with("https://"))
                        .unwrap_or(&base)
                        .to_string();
                    return Some((hub_url, name));
                }
            }
            None
        }));
    }

    let mut found = Vec::new();
    for task in tasks {
        if let Ok(Some(item)) = task.await {
            found.push(item);
        }
    }
    found
}
