//! Lets home networks through this computer's own firewall (`ufw`) while a parent has Home Wi-Fi on.
//!
//! `ufw` runs outside the service's sandbox, through `systemd-run`, so vesperd itself never needs write
//! access to the firewall's files. Vesper tags its own rules and removes only those.

use std::os::unix::fs::MetadataExt;
use std::process::Command;
use tokio::runtime::{Handle, RuntimeFlavor};
use vesper_common::discovery::DISCOVERY_UDP_PORT;

/// Private home networks. A rule never opens the Hub to any other address.
const HOME_NETWORKS: [&str; 3] = ["192.168.0.0/16", "10.0.0.0/8", "172.16.0.0/12"];
const TAG: &str = "Vesper Home Wi-Fi";
const RULES: &str = "/etc/ufw/user.rules";

/// What one rule lets in: a home network, to one port.
type Opening = (&'static str, &'static str, u16);

fn is_on() -> bool {
    read("/etc/ufw/ufw.conf").lines().any(|l| l.trim().eq_ignore_ascii_case("ENABLED=yes"))
}

/// Whether the firewall keeps phones and laptops on Home Wi-Fi from finding or opening this Hub.
pub fn blocks_home_wifi(port: u16) -> bool {
    is_on() && !read("/etc/default/ufw").lines().any(|l| l.trim() == "DEFAULT_INPUT_POLICY=\"ACCEPT\"") && !lets_in(&read(RULES), port)
}

/// Adds the rules that are missing. Returns how many.
pub fn open(port: u16) -> Result<usize, String> {
    // Lower ports belong to other services, so opening those stays a decision for the administrator.
    if port < 1024 || !blocks_home_wifi(port) {
        return Ok(0);
    }
    let rules = read(RULES);
    change(openings(port).into_iter().filter(|o| find(&rules, *o).is_none()), &[], &["comment", TAG])
}

/// Removes the rules Vesper added for `port`. Returns how many.
pub fn close(port: u16) -> Result<usize, String> {
    let rules = read(RULES);
    change(openings(port).into_iter().filter(|o| find(&rules, *o).is_some_and(is_ours)), &["delete"], &[])
}

fn read(path: &str) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn openings(port: u16) -> Vec<Opening> {
    HOME_NETWORKS.into_iter().flat_map(|net| [(net, "tcp", port), (net, "udp", DISCOVERY_UDP_PORT)]).collect()
}

fn change(openings: impl Iterator<Item = Opening>, before: &[&str], after: &[&str]) -> Result<usize, String> {
    if !std::fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0) {
        return Ok(0);
    }
    let mut done = 0;
    for (net, proto, port) in openings {
        let run = || Command::new("systemd-run")
            .args(["--quiet", "--collect", "--wait", "--pipe", "--property=RuntimeMaxSec=20", "ufw"])
            .args(before)
            .args(["allow", "proto", proto, "from", net, "to", "any", "port", &port.to_string()])
            .args(after)
            .output();
        // `ufw` can take a second per rule. The console keeps answering meanwhile.
        let out = match Handle::try_current() {
            Ok(h) if h.runtime_flavor() == RuntimeFlavor::MultiThread => tokio::task::block_in_place(run),
            _ => run(),
        }
        .map_err(|e| format!("could not run ufw: {e}"))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        done += 1;
    }
    Ok(done)
}

/// The rules as `ufw` saves them, split into fields:
/// `### tuple ### allow tcp 8480 0.0.0.0/0 any 192.168.0.0/16 in comment=<hex>`.
fn saved(rules: &str) -> impl Iterator<Item = Vec<&str>> {
    rules.lines().filter_map(|l| l.strip_prefix("### tuple ### ")).map(|r| r.split_whitespace().collect())
}

/// The rule for exactly this opening. `ufw` keeps at most one.
fn find(rules: &str, (net, proto, port): Opening) -> Option<Vec<&str>> {
    let port = port.to_string();
    saved(rules).find(|f| f.len() >= 7 && f[..7] == ["allow", proto, &port, "0.0.0.0/0", "any", net, "in"])
}

fn is_ours(rule: Vec<&str>) -> bool {
    let tag: String = TAG.bytes().map(|b| format!("{b:02x}")).collect();
    rule.last().is_some_and(|f| f.strip_prefix("comment=") == Some(&tag))
}

/// Whether both the console and the search for a Hub get through. The first rule that matches decides.
fn lets_in(rules: &str, port: u16) -> bool {
    [("tcp", port), ("udp", DISCOVERY_UDP_PORT)].iter().all(|(proto, port)| {
        saved(rules)
            .find_map(|f| {
                let [action, p, to_port, _, _, from, "in", ..] = f[..] else { return None };
                let from_home = from == "0.0.0.0/0" || ["192.168.", "10.", "172."].iter().any(|n| from.starts_with(n));
                let matches = from_home && (p == *proto || p == "any") && (to_port == "any" || to_port.split(',').any(|x| x == port.to_string()));
                matches.then(|| action.starts_with("allow") || action.starts_with("limit"))
            })
            .unwrap_or(false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(r: &str) -> String {
        format!("### tuple ### {r}\n-A ufw-user-input -j ACCEPT\n")
    }

    #[test]
    fn knows_when_home_wifi_gets_through() {
        let ours = rule("allow tcp 8480 0.0.0.0/0 any 192.168.0.0/16 in") + &rule("allow udp 8481 0.0.0.0/0 any 192.168.0.0/16 in");
        assert!(lets_in(&ours, 8480));
        assert!(!lets_in(&ours, 8490), "another port");
        assert!(!lets_in(&rule("allow tcp 8480 0.0.0.0/0 any 192.168.0.0/16 in"), 8480), "tablets can't find the Hub");
        assert!(lets_in(&(rule("allow tcp 8480 0.0.0.0/0 any 0.0.0.0/0 in") + &rule("allow udp 8481 0.0.0.0/0 any 0.0.0.0/0 in")), 8480), "typed by hand");
        assert!(!lets_in(&(rule("deny tcp 8480 0.0.0.0/0 any 0.0.0.0/0 in") + &ours), 8480), "a parent's own block comes first");
        assert!(!lets_in(&rule("allow any any 0.0.0.0/0 any 100.64.0.0/10 in"), 8480), "Tailscale only");
        assert!(!lets_in(&rule("allow any any 0.0.0.0/0 any 192.168.0.0/16 out"), 8480));
        assert!(!lets_in("", 8480));
    }

    #[test]
    fn only_tagged_rules_for_the_exact_port_and_network_are_its_own() {
        let home = ("192.168.0.0/16", "tcp", 8480);
        let tagged = "allow tcp 8480 0.0.0.0/0 any 192.168.0.0/16 in comment=56657370657220486f6d652057692d4669";
        let own = |r: &str| find(&rule(r), home).is_some_and(is_ours);
        assert!(own(tagged));
        assert!(!own("allow tcp 8480 0.0.0.0/0 any 192.168.0.0/16 in"), "made by a parent");
        assert!(!own("allow tcp 8480 0.0.0.0/0 any 192.168.0.0/16 in comment=6d696e65"));
        assert!(!own(&tagged.replace("8480", "8490")));
        assert!(!own(&tagged.replace("192.168.0.0/16", "0.0.0.0/0")));
        assert!(!own(&tagged.replace("allow", "deny")));
    }
}
