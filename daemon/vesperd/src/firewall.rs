//! Lets home networks through this computer's own firewall (`ufw`) while a parent has Home Wi-Fi on.
//!
//! `ufw` runs outside the service's sandbox, through `systemd-run`, so vesperd itself never needs write
//! access to the firewall's files. Vesper tags its own rules and removes only those.

use std::os::unix::fs::MetadataExt;
use std::process::Command;
use tokio::runtime::{Handle, RuntimeFlavor};
use vesper_common::discovery::DISCOVERY_UDP_PORT;
use vesper_common::protocol::REMOTE_SSH_PORT;

/// Private home networks. A rule never opens the Hub to any other address.
const HOME_NETWORKS: [&str; 3] = ["192.168.0.0/16", "10.0.0.0/8", "172.16.0.0/12"];
const TAG: &str = "Vesper Home Wi-Fi";
const SCREEN_TAG: &str = "Vesper Screen Assist";
const RULES: &str = "/etc/ufw/user.rules";

/// What one rule lets in: a home network, to one port.
type Opening = (&'static str, &'static str, u16);

/// Whether `ufw` is on and keeps out what no rule lets in.
fn is_on() -> bool {
    read("/etc/ufw/ufw.conf").lines().any(|l| l.trim().eq_ignore_ascii_case("ENABLED=yes"))
        && !read("/etc/default/ufw").lines().any(|l| l.trim() == "DEFAULT_INPUT_POLICY=\"ACCEPT\"")
}

/// Whether the firewall keeps phones and laptops on Home Wi-Fi from finding or opening this Hub. `addresses` are
/// this computer's own at home.
pub fn blocks_home_wifi(port: u16, addresses: &[String]) -> bool {
    is_on() && !lets_in(&read(RULES), port, addresses)
}

/// Whether the firewall keeps other computers at home from reaching this one over SSH.
pub fn blocks_ssh(addresses: &[String]) -> bool {
    is_on() && !lets_in_each(&read(RULES), &[("tcp", 22)], addresses)
}

/// Whether the firewall keeps parents' computers at home from Vesper's screen service.
pub fn blocks_screen(addresses: &[String]) -> bool {
    is_on() && !lets_in_each(&read(RULES), &[("tcp", REMOTE_SSH_PORT)], addresses)
}

/// Lets home networks reach Vesper's screen service, or removes the rules for it. Safe to repeat, which also finishes
/// a change that was interrupted. Returns how many rules changed.
pub fn set_screen(open: bool, addresses: &[String]) -> Result<usize, String> {
    let rules = read(RULES);
    if !open {
        return change(screen_openings().filter(|o| find(&rules, *o).is_some_and(|r| is_tagged(r, SCREEN_TAG))), &["delete"], &[]);
    }
    if !is_on() {
        return Ok(0);
    }
    change(missing_screen(&rules, addresses).into_iter(), &[], &["comment", SCREEN_TAG])
}

fn screen_openings() -> impl Iterator<Item = Opening> {
    HOME_NETWORKS.into_iter().map(|net| (net, "tcp", REMOTE_SSH_PORT))
}

/// As `missing`: none if a parent's own rules already let home networks in, and never one that a parent blocked.
fn missing_screen(rules: &str, addresses: &[String]) -> Vec<Opening> {
    let any_ours = screen_openings().any(|o| find(rules, o).is_some_and(|r| is_tagged(r, SCREEN_TAG)));
    if lets_in_each(rules, &[("tcp", REMOTE_SSH_PORT)], addresses) && !any_ours {
        return Vec::new();
    }
    screen_openings().filter(|o| find_any(rules, *o).is_none()).collect()
}

/// Adds the rules that are missing. Returns how many.
pub fn open(port: u16, addresses: &[String]) -> Result<usize, String> {
    // Lower ports belong to other services, so opening those stays a decision for the administrator.
    if port < 1024 || !is_on() {
        return Ok(0);
    }
    change(missing(&read(RULES), port, addresses).into_iter(), &[], &["comment", TAG])
}

/// None if a parent's own rules already let home networks in. Some of Vesper's rules without the others mean that
/// it was stopped while changing them, and may leave out the network this home uses.
fn missing(rules: &str, port: u16, addresses: &[String]) -> Vec<Opening> {
    let mut openings = openings(port);
    if lets_in(rules, port, addresses) && !openings.iter().any(|o| find(rules, *o).is_some_and(is_ours)) {
        return Vec::new();
    }
    // `ufw allow` would replace a parent's `deny` for the same opening.
    openings.retain(|o| find_any(rules, *o).is_none());
    openings
}

/// Removes the rules Vesper added for `port`. Returns how many.
pub fn close(port: u16) -> Result<usize, String> {
    let rules = read(RULES);
    change(openings(port).into_iter().filter(|o| find(&rules, *o).is_some_and(is_ours)), &["delete"], &[])
}

/// Whether Vesper was stopped before its rules matched `port`, or before the last one was gone if that is `None`.
pub fn is_unfinished(port: Option<u16>) -> bool {
    unfinished(&read(RULES), port)
}

fn unfinished(rules: &str, port: Option<u16>) -> bool {
    let wanted = port.map_or_else(Vec::new, openings);
    let ours = ours(rules);
    !ours.is_empty() && (ours.iter().any(|o| !wanted.contains(o)) || wanted.iter().any(|o| find_any(rules, *o).is_none()))
}

/// Removes the rules Vesper added, except those for `port`. Returns how many.
pub fn close_others(port: Option<u16>) -> Result<usize, String> {
    let keep = port.map_or_else(Vec::new, openings);
    change(ours(&read(RULES)).into_iter().filter(|o| !keep.contains(o)), &["delete"], &[])
}

fn ours(rules: &str) -> Vec<Opening> {
    let ports = saved(rules).filter_map(|f| f.get(2)?.parse().ok());
    let mut all: Vec<Opening> = ports.flat_map(openings).filter(|o| find(rules, *o).is_some_and(is_ours)).collect();
    all.sort_unstable();
    all.dedup();
    all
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
            let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(if said.is_empty() { "ufw took too long".to_string() } else { said });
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

/// The rule for exactly this opening, whether it allows or blocks. `ufw` keeps at most one.
fn find_any(rules: &str, (net, proto, port): Opening) -> Option<Vec<&str>> {
    let port = port.to_string();
    saved(rules).find(|f| f.len() >= 7 && f[1..7] == [proto, &port, "0.0.0.0/0", "any", net, "in"])
}

fn find(rules: &str, opening: Opening) -> Option<Vec<&str>> {
    find_any(rules, opening).filter(|f| f[0] == "allow")
}

fn is_ours(rule: Vec<&str>) -> bool {
    is_tagged(rule, TAG)
}

fn is_tagged(rule: Vec<&str>, tag: &str) -> bool {
    let tag: String = tag.bytes().map(|b| format!("{b:02x}")).collect();
    rule.last().is_some_and(|f| f.strip_prefix("comment=") == Some(&tag))
}

/// Whether both the console and the search for a Hub get through from this computer's own home network, or from
/// any if its address isn't known. The first rule that matches decides.
fn lets_in(rules: &str, port: u16, addresses: &[String]) -> bool {
    lets_in_each(rules, &[("tcp", port), ("udp", DISCOVERY_UDP_PORT)], addresses)
}

fn lets_in_each(rules: &str, wanted: &[(&str, u16)], addresses: &[String]) -> bool {
    let at_home = |n: &&str| addresses.is_empty() || addresses.iter().any(|a| a.starts_with(n));
    ["192.168.", "10.", "172."].iter().filter(|n| at_home(n)).any(|home| {
        wanted.iter().all(|(proto, port)| {
            saved(rules)
                .find_map(|f| {
                    // `ufw allow OpenSSH` saves the names of its services before the direction.
                    let ([action, p, to_port, _, _, from, "in", ..] | [action, p, to_port, _, _, from, _, _, "in", ..]) = f[..] else { return None };
                    let matches = (from == "0.0.0.0/0" || from.starts_with(home)) && (p == *proto || p == "any") && (to_port == "any" || to_port.split(',').any(|x| x == port.to_string()));
                    matches.then(|| action.starts_with("allow") || action.starts_with("limit"))
                })
                .unwrap_or(false)
        })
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
        assert!(lets_in(&ours, 8480, &[]));
        assert!(!lets_in(&ours, 8490, &[]), "another port");
        assert!(!lets_in(&rule("allow tcp 8480 0.0.0.0/0 any 192.168.0.0/16 in"), 8480, &[]), "tablets can't find the Hub");
        assert!(lets_in(&(rule("allow tcp 8480 0.0.0.0/0 any 0.0.0.0/0 in") + &rule("allow udp 8481 0.0.0.0/0 any 0.0.0.0/0 in")), 8480, &[]), "typed by hand");
        assert!(!lets_in(&(rule("deny tcp 8480 0.0.0.0/0 any 0.0.0.0/0 in") + &ours), 8480, &[]), "a parent's own block comes first");
        assert!(!lets_in(&rule("allow any any 0.0.0.0/0 any 100.64.0.0/10 in"), 8480, &[]), "Tailscale only");
        assert!(!lets_in(&rule("allow any any 0.0.0.0/0 any 192.168.0.0/16 out"), 8480, &[]));
        assert!(!lets_in("", 8480, &[]));
    }

    #[test]
    fn knows_when_ssh_gets_through() {
        let ssh = |r: &str| lets_in_each(&rule(r), &[("tcp", 22)], &["192.168.1.7".into()]);
        assert!(!ssh("allow tcp 8480 0.0.0.0/0 any 192.168.0.0/16 in"));
        assert!(ssh("limit tcp 22 0.0.0.0/0 any 0.0.0.0/0 in"), "typed as `ufw limit 22/tcp`");
        assert!(ssh("allow tcp 22 0.0.0.0/0 any 0.0.0.0/0 OpenSSH - in"), "typed as `ufw allow OpenSSH`");
        assert!(!ssh("deny tcp 22 0.0.0.0/0 any 0.0.0.0/0 OpenSSH - in"));
        assert!(!ssh("allow tcp 22 0.0.0.0/0 any 10.0.0.0/8 in"), "another network");
    }

    #[test]
    fn adds_the_rest_of_its_own_rules_and_leaves_a_parents_alone() {
        let line = |action: &str, (net, proto, port): Opening, tag: &str| rule(&format!("{action} {proto} {port} 0.0.0.0/0 any {net} in{tag}"));
        let ours = |o: &[Opening]| o.iter().map(|o| line("allow", *o, " comment=56657370657220486f6d652057692d4669")).collect::<String>();
        let all = openings(8480);
        assert_eq!(missing("", 8480, &[]), all);
        assert_eq!(missing(&ours(&all), 8480, &[]), []);
        for stopped_at in 1..6 {
            assert_eq!(missing(&ours(&all[..stopped_at]), 8480, &[]), all[stopped_at..], "stopped while adding");
            assert_eq!(missing(&ours(&all[stopped_at..]), 8480, &[]), all[..stopped_at], "stopped while removing");
        }

        let by_hand = line("allow", all[0], "") + &line("allow", all[1], "");
        assert_eq!(missing(&by_hand, 8480, &[]), [], "a parent let one network in");
        assert_eq!(missing(&(by_hand + &ours(&all[2..3])), 8480, &[]), all[3..], "a parent's rules count as there");
        for action in ["deny", "reject", "limit", "deny_log"] {
            assert_eq!(missing(&(ours(&all[..2]) + &line(action, all[2], "")), 8480, &[]), all[3..], "a parent's {action} stays");
        }
        let everywhere = rule("deny tcp 8480 0.0.0.0/0 any 0.0.0.0/0 in");
        assert!(!lets_in(&(everywhere + &ours(&all)), 8480, &[]), "a parent's block is still reported");
    }

    #[test]
    fn opens_the_screen_port_to_homes_only_and_respects_a_parents_block() {
        let all: Vec<_> = screen_openings().collect();
        let tag: String = SCREEN_TAG.bytes().map(|b| format!("{b:02x}")).collect();
        let ours = |o: &[Opening]| o.iter().map(|(net, proto, port)| rule(&format!("allow {proto} {port} 0.0.0.0/0 any {net} in comment={tag}"))).collect::<String>();
        assert_eq!(missing_screen("", &[]), all);
        assert_eq!(missing_screen(&ours(&all), &[]), []);
        assert_eq!(missing_screen(&ours(&all[1..]), &[]), all[..1], "stopped while adding");
        let denied = rule("deny tcp 822 0.0.0.0/0 any 192.168.0.0/16 in");
        assert_eq!(missing_screen(&denied, &[]), all[1..]);
        assert_eq!(missing_screen(&rule("allow tcp 822 0.0.0.0/0 any 0.0.0.0/0 in"), &[]), [], "a parent's own rule is enough");
        assert!(!unfinished(&ours(&all), Some(8480)) && super::ours(&ours(&all)).is_empty(), "Home Wi-Fi leaves these alone");
    }

    #[test]
    fn notices_that_it_was_stopped_and_which_home_is_kept_out() {
        let ours = |o: &[Opening]| o.iter().map(|(net, proto, port)| rule(&format!("allow {proto} {port} 0.0.0.0/0 any {net} in comment=56657370657220486f6d652057692d4669"))).collect::<String>();
        let all = openings(8480);
        assert!(!unfinished("", Some(8480)) && !unfinished("", None), "Vesper has no rules, so a parent decides");
        assert!(!unfinished(&ours(&all), Some(8480)));
        for stopped_at in 1..6 {
            assert!(unfinished(&ours(&all[..stopped_at]), Some(8480)) && unfinished(&ours(&all[stopped_at..]), None));
        }
        let old_port = ours(&openings(8490)[4..]);
        assert!(unfinished(&(old_port + &ours(&all)), Some(8480)), "the old port is still open");
        let denied = ours(&all[1..]) + &rule("deny tcp 8480 0.0.0.0/0 any 192.168.0.0/16 in");
        assert!(!unfinished(&denied, Some(8480)), "a parent blocked one network");

        let at = |ip: &str| [ip.to_string()];
        assert!(!lets_in(&ours(&all[1..]), 8480, &at("192.168.1.7")) && lets_in(&ours(&all[1..]), 8480, &at("10.0.0.7")));
        assert!(!lets_in(&ours(&all[..4]), 8480, &at("172.16.0.7")) && lets_in(&ours(&all[..4]), 8480, &at("192.168.1.7")));
        assert!(!lets_in(&denied, 8480, &at("192.168.1.7")));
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
