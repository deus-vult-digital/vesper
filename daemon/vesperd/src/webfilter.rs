use vesper_common::protocol::WebFilterPolicy;
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::net::IpAddr;
use std::path::Path;
use std::process::{Command, Stdio};
use tracing::{info, warn};

const MAX_DOMAINS: usize = 200;
const MAX_DOMAIN_LEN: usize = 128;

const CHROMIUM_POLICY_PATH: &str = "/etc/chromium/policies/managed/vesper.json";
const BRAVE_POLICY_PATH: &str = "/etc/brave/policies/managed/vesper.json";
const CHROME_POLICY_PATH: &str = "/etc/opt/chrome/policies/managed/vesper.json";
const VIVALDI_POLICY_PATH: &str = "/etc/vivaldi/policies/managed/vesper.json";
const FIREFOX_POLICY_PATH: &str = "/etc/firefox/policies/policies.json";

const CHROMIUM_FAMILY_POLICY_PATHS: &[&str] = &[
    CHROMIUM_POLICY_PATH,
    BRAVE_POLICY_PATH,
    CHROME_POLICY_PATH,
    VIVALDI_POLICY_PATH,
];

/// Strictly validates DNS server IPs and domain patterns before persistence or nftables rendering.
pub fn validate_web_policy(policy: &WebFilterPolicy) -> Result<(), String> {
    if let Some(ref dns) = policy.dns_server {
        let trimmed = dns.trim();
        if !trimmed.is_empty() && trimmed.parse::<IpAddr>().is_err() {
            return Err(format!(
                "dns_server '{trimmed}' must be a valid IPv4 or IPv6 address"
            ));
        }
    }
    if let Some(ref host) = policy.dns_hostname {
        let trimmed = host.trim();
        if !trimmed.is_empty() {
            validate_domain(trimmed)?;
        }
    }
    if policy.blocked_domains.len() > MAX_DOMAINS || policy.allowed_domains.len() > MAX_DOMAINS {
        return Err(format!("domain lists cannot exceed {MAX_DOMAINS} entries"));
    }
    for d in policy
        .blocked_domains
        .iter()
        .chain(policy.allowed_domains.iter())
    {
        validate_domain(d)?;
    }
    Ok(())
}

pub fn normalize_rule_domain(raw: &str) -> Result<String, String> {
    let mut s = raw.trim().to_ascii_lowercase();
    if let Some(rest) = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")) {
        s = rest.to_string();
    }
    if let Some((host, _)) = s.split_once(['/', '?', '#']) {
        s = host.to_string();
    }
    if let Some((host, _)) = s.split_once(':') {
        s = host.to_string();
    }
    if let Some(stripped) = s.strip_prefix("www.") {
        s = stripped.to_string();
    }
    validate_domain(&s)?;
    Ok(s)
}

/// Whether `domain` is `rule` or one of its subdomains, as browsers match their block lists.
pub fn domain_in(domain: &str, rule: &str) -> bool {
    domain.strip_suffix(rule).is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
}

/// Whether this policy blocks a website. As in browsers, an allowed one wins.
pub fn blocks(policy: &WebFilterPolicy, domain: &str) -> bool {
    let listed = |list: &[String]| list.iter().any(|d| domain_in(domain, d));
    listed(&policy.blocked_domains) && !listed(&policy.allowed_domains)
}

fn validate_domain(raw: &str) -> Result<(), String> {
    let d = raw.trim();
    if d.is_empty() || d.len() > MAX_DOMAIN_LEN {
        return Err(format!("invalid domain length: '{raw}'"));
    }
    if !d
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        || !d.contains('.')
        || d.starts_with('.')
        || d.ends_with('.')
        || d.contains("..")
    {
        return Err(format!("invalid domain hostname: '{raw}'"));
    }
    Ok(())
}

/// Renders an isolated `table inet vesper` nftables ruleset enforcing per-UID DNS
/// redirection and DoT/DoQ blocking without touching host UFW or other tables.
pub fn render_nftables_rules(entries: &[(u32, WebFilterPolicy)]) -> Option<String> {
    let mut nat_rules = Vec::new();
    let mut filter_rules = Vec::new();

    for (uid, pol) in entries {
        if !pol.enabled {
            continue;
        }
        if let Some(ref raw_dns) = pol.dns_server {
            let trimmed = raw_dns.trim();
            if let Ok(ip) = trimmed.parse::<IpAddr>() {
                match ip {
                    IpAddr::V4(v4) => {
                        nat_rules.push(format!(
                            "    meta skuid {uid} udp dport 53 dnat ip to {v4}:53"
                        ));
                        nat_rules.push(format!(
                            "    meta skuid {uid} tcp dport 53 dnat ip to {v4}:53"
                        ));
                    }
                    IpAddr::V6(v6) => {
                        nat_rules.push(format!(
                            "    meta skuid {uid} udp dport 53 dnat ip6 to [{v6}]:53"
                        ));
                        nat_rules.push(format!(
                            "    meta skuid {uid} tcp dport 53 dnat ip6 to [{v6}]:53"
                        ));
                    }
                }
            }
        }
        if pol.block_doh_dot {
            filter_rules.push(format!("    meta skuid {uid} tcp dport 853 reject"));
            filter_rules.push(format!("    meta skuid {uid} udp dport 853 reject"));
        }
    }

    if nat_rules.is_empty() && filter_rules.is_empty() {
        return None;
    }

    let mut script = String::from("table inet vesper\ndelete table inet vesper\n\ntable inet vesper {\n");
    if !nat_rules.is_empty() {
        script.push_str("  chain output_nat {\n    type nat hook output priority -100; policy accept;\n");
        for line in nat_rules {
            script.push_str(&line);
            script.push('\n');
        }
        script.push_str("  }\n");
    }
    if !filter_rules.is_empty() {
        script.push_str("  chain output_filter {\n    type filter hook output priority 0; policy accept;\n");
        for line in filter_rules {
            script.push_str(&line);
            script.push('\n');
        }
        script.push_str("  }\n");
    }
    script.push_str("}\n");
    Some(script)
}

/// Renders Chromium / Brave managed enterprise policy JSON.
pub fn render_chromium_policy(policy: &WebFilterPolicy) -> Value {
    let mut obj = serde_json::Map::new();
    if policy.force_safe_search {
        obj.insert("ForceGoogleSafeSearch".to_string(), json!(true));
        obj.insert("ForceYouTubeRestrict".to_string(), json!(1));
    }
    if policy.disable_incognito {
        obj.insert("IncognitoModeAvailability".to_string(), json!(1));
        obj.insert("BrowserGuestModeEnabled".to_string(), json!(false));
    }
    if policy.disable_devtools {
        obj.insert("DeveloperToolsAvailability".to_string(), json!(2));
    }
    if policy.block_doh_dot {
        obj.insert("DnsOverHttpsMode".to_string(), json!("off"));
    }
    if !policy.blocked_domains.is_empty() {
        let list: Vec<String> = policy
            .blocked_domains
            .iter()
            .map(|d| d.trim().to_ascii_lowercase())
            .collect();
        obj.insert("URLBlocklist".to_string(), json!(list));
    }
    if !policy.allowed_domains.is_empty() {
        let list: Vec<String> = policy
            .allowed_domains
            .iter()
            .map(|d| d.trim().to_ascii_lowercase())
            .collect();
        obj.insert("URLAllowlist".to_string(), json!(list));
    }
    Value::Object(obj)
}

/// Renders Firefox managed enterprise policy JSON (`/etc/firefox/policies/policies.json`).
pub fn render_firefox_policy(policy: &WebFilterPolicy) -> Value {
    let mut policies = serde_json::Map::new();
    if policy.disable_incognito {
        policies.insert("DisablePrivateBrowsing".to_string(), json!(true));
    }
    if policy.disable_devtools {
        policies.insert("DisableDeveloperTools".to_string(), json!(true));
    }
    if policy.block_doh_dot {
        policies.insert(
            "DNSOverHTTPS".to_string(),
            json!({ "Enabled": false, "Locked": true }),
        );
    }
    if !policy.blocked_domains.is_empty() || !policy.allowed_domains.is_empty() {
        let mut filter = serde_json::Map::new();
        if !policy.blocked_domains.is_empty() {
            let mut blocked: Vec<String> = Vec::new();
            for d in &policy.blocked_domains {
                let clean = d.trim().to_ascii_lowercase();
                blocked.push(format!("*://{clean}/*"));
                blocked.push(format!("*://*.{clean}/*"));
            }
            filter.insert("Block".to_string(), json!(blocked));
        }
        if !policy.allowed_domains.is_empty() {
            let mut allowed: Vec<String> = Vec::new();
            for d in &policy.allowed_domains {
                let clean = d.trim().to_ascii_lowercase();
                allowed.push(format!("*://{clean}/*"));
                allowed.push(format!("*://*.{clean}/*"));
            }
            filter.insert("Exceptions".to_string(), json!(allowed));
        }
        policies.insert("WebsiteFilter".to_string(), Value::Object(filter));
    }
    json!({ "policies": Value::Object(policies) })
}

/// Applies all enabled per-UID nftables rules and opt-in managed browser policies.
pub fn apply_web_policies(entries: &[(u32, WebFilterPolicy)], dry_run: bool) {
    let nft_script = render_nftables_rules(entries);
    if dry_run {
        match nft_script {
            Some(ref s) => info!("dry-run: would apply nftables ruleset ({} bytes)", s.len()),
            None => info!("dry-run: no active per-UID nftables web filter rules"),
        }
        return;
    }

    // 1. Apply or remove isolated nftables table.
    match nft_script {
        Some(script) => {
            if let Err(e) = apply_nft_stdin(&script) {
                warn!("failed to apply nftables vesper table: {e}");
            } else {
                info!("applied per-UID nftables vesper web filter rules");
            }
        }
        None => {
            // Best-effort cleanup if the table exists.
            let _ = Command::new("nft")
                .args(["delete", "table", "inet", "vesper"])
                .status();
        }
    }

    // 2. System browser policies (enabled via apply_browser_policies, DoH blocking, OR active blocked_domains).
    let active_browser: Vec<&WebFilterPolicy> = entries
        .iter()
        .map(|(_, p)| p)
        .filter(|p| p.apply_browser_policies || !p.blocked_domains.is_empty() || (p.enabled && p.block_doh_dot))
        .collect();

    if active_browser.is_empty() {
        for path in CHROMIUM_FAMILY_POLICY_PATHS.iter().copied().chain([FIREFOX_POLICY_PATH]) {
            let _ = fs::remove_file(path);
        }
        return;
    }

    let merged = merge_browser_policies(&active_browser);
    let chromium_json = render_chromium_policy(&merged);
    let firefox_json = render_firefox_policy(&merged);

    for path in CHROMIUM_FAMILY_POLICY_PATHS {
        if let Err(e) = write_json_atomic(Path::new(path), &chromium_json) {
            warn!(path, "failed to write managed Chromium/Brave/Chrome/Vivaldi policy: {e}");
        }
    }
    if let Err(e) = write_json_atomic(Path::new(FIREFOX_POLICY_PATH), &firefox_json) {
        warn!(
            path = FIREFOX_POLICY_PATH,
            "failed to write managed Firefox policy: {e}"
        );
    }
}

fn merge_browser_policies(policies: &[&WebFilterPolicy]) -> WebFilterPolicy {
    let mut out = WebFilterPolicy {
        enabled: true,
        dns_server: None,
        dns_hostname: None,
        block_doh_dot: false,
        apply_browser_policies: true,
        force_safe_search: false,
        disable_incognito: false,
        disable_devtools: false,
        blocked_domains: Vec::new(),
        allowed_domains: Vec::new(),
    };
    for p in policies {
        if p.enabled || p.apply_browser_policies {
            out.block_doh_dot |= p.block_doh_dot;
        }
        if p.apply_browser_policies {
            out.force_safe_search |= p.force_safe_search;
            out.disable_incognito |= p.disable_incognito;
            out.disable_devtools |= p.disable_devtools;
        }
        for d in &p.blocked_domains {
            if !out.blocked_domains.contains(d) {
                out.blocked_domains.push(d.clone());
            }
        }
        for d in &p.allowed_domains {
            if !out.allowed_domains.contains(d) {
                out.allowed_domains.push(d.clone());
            }
        }
    }
    out
}

fn apply_nft_stdin(script: &str) -> Result<(), String> {
    let mut child = Command::new("nft")
        .args(["-f", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to launch nft: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(script.as_bytes())
            .map_err(|e| format!("nft stdin write error: {e}"))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("nft wait error: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

fn write_json_atomic(path: &Path, value: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_dns_and_rejects_malicious_domains() {
        let mut pol = WebFilterPolicy {
            enabled: true,
            dns_server: Some("1.1.1.3".to_string()),
            dns_hostname: None,
            block_doh_dot: true,
            apply_browser_policies: true,
            force_safe_search: true,
            disable_incognito: true,
            disable_devtools: false,
            blocked_domains: vec!["tiktok.com".to_string(), "reddit.com".to_string()],
            allowed_domains: vec!["khanacademy.org".to_string()],
        };
        assert!(validate_web_policy(&pol).is_ok());

        pol.dns_server = Some("1.1.1.3; rm -rf /".to_string());
        assert!(validate_web_policy(&pol).is_err());

        pol.dns_server = Some("1.1.1.3".to_string());
        pol.blocked_domains = vec!["bad;domain.com".to_string()];
        assert!(validate_web_policy(&pol).is_err());
    }

    #[test]
    fn renders_per_uid_nftables_and_browser_policies() {
        let pol = WebFilterPolicy {
            enabled: true,
            dns_server: Some("1.1.1.3".to_string()),
            dns_hostname: None,
            block_doh_dot: true,
            apply_browser_policies: true,
            force_safe_search: true,
            disable_incognito: true,
            disable_devtools: false,
            blocked_domains: vec!["tiktok.com".to_string()],
            allowed_domains: vec!["wikipedia.org".to_string()],
        };

        let nft = render_nftables_rules(&[(2001, pol.clone())]).expect("nft script");
        assert!(nft.contains("table inet vesper"));
        assert!(nft.contains("meta skuid 2001 udp dport 53 dnat ip to 1.1.1.3:53"));
        assert!(nft.contains("meta skuid 2001 tcp dport 853 reject"));

        let chr = render_chromium_policy(&pol);
        assert_eq!(chr["ForceGoogleSafeSearch"], json!(true));
        assert_eq!(chr["DnsOverHttpsMode"], json!("off"));
        assert_eq!(chr["IncognitoModeAvailability"], json!(1));
        assert_eq!(chr["URLBlocklist"], json!(["tiktok.com"]));

        let ff = render_firefox_policy(&pol);
        assert_eq!(ff["policies"]["DisablePrivateBrowsing"], json!(true));
        assert_eq!(ff["policies"]["DNSOverHTTPS"]["Enabled"], json!(false));
        assert_eq!(
            ff["policies"]["WebsiteFilter"]["Block"],
            json!(["*://tiktok.com/*", "*://*.tiktok.com/*"])
        );
        assert_eq!(
            ff["policies"]["WebsiteFilter"]["Exceptions"],
            json!(["*://wikipedia.org/*", "*://*.wikipedia.org/*"])
        );
    }

    #[test]
    fn web_rule_only_policy_does_not_force_safesearch_or_incognito() {
        // Default WebFilterPolicy has apply_browser_policies=false, force_safe_search=true, disable_incognito=true.
        // Adding a blocked domain from a per-site WebRule must NOT implicitly turn on SafeSearch or No-Incognito.
        let pol = WebFilterPolicy {
            blocked_domains: vec!["youtube.com".to_string()],
            ..WebFilterPolicy::default()
        };

        let merged = merge_browser_policies(&[&pol]);
        assert!(!merged.force_safe_search);
        assert!(!merged.disable_incognito);
        assert!(!merged.disable_devtools);
        assert!(!merged.block_doh_dot);
        assert_eq!(merged.blocked_domains, vec!["youtube.com".to_string()]);
    }

    #[test]
    fn router_dns_mode_keeps_existing_dns_without_dnat_redirect() {
        // Router/Network DNS with DoT bypass blocking: rejects port 853, NEVER redirects port 53.
        let router_with_dot_block = WebFilterPolicy {
            enabled: true,
            dns_server: None,
            dns_hostname: None,
            block_doh_dot: true,
            apply_browser_policies: false,
            force_safe_search: false,
            disable_incognito: false,
            disable_devtools: false,
            blocked_domains: vec![],
            allowed_domains: vec![],
        };
        let nft = render_nftables_rules(&[(1001, router_with_dot_block)]).expect("dot filter script");
        assert!(!nft.contains("dnat"), "router DNS mode must not DNAT port 53");
        assert!(nft.contains("meta skuid 1001 tcp dport 853 reject"));

        // Router/Network DNS with everything off: produces no nftables table at all.
        let passthrough = WebFilterPolicy {
            enabled: false,
            dns_server: None,
            dns_hostname: None,
            block_doh_dot: false,
            apply_browser_policies: true,
            force_safe_search: true,
            disable_incognito: true,
            disable_devtools: false,
            blocked_domains: vec![],
            allowed_domains: vec![],
        };
        assert!(render_nftables_rules(&[(1001, passthrough)]).is_none());
        assert!(CHROMIUM_FAMILY_POLICY_PATHS.contains(&VIVALDI_POLICY_PATH));
    }

    #[test]
    fn each_child_gets_firewall_rules_for_their_own_dns_server() {
        let pol = |dns: &str, block_doh_dot| WebFilterPolicy {
            enabled: true,
            dns_server: Some(dns.to_string()),
            block_doh_dot,
            ..WebFilterPolicy::default()
        };
        let off = WebFilterPolicy { enabled: false, ..pol("9.9.9.9", true) };
        let entries = [(2001, pol(" 1.1.1.3 ", false)), (2002, pol("2606:4700:4700::1113", true)), (2003, off)];
        assert_eq!(render_nftables_rules(&entries).unwrap(), "\
table inet vesper
delete table inet vesper

table inet vesper {
  chain output_nat {
    type nat hook output priority -100; policy accept;
    meta skuid 2001 udp dport 53 dnat ip to 1.1.1.3:53
    meta skuid 2001 tcp dport 53 dnat ip to 1.1.1.3:53
    meta skuid 2002 udp dport 53 dnat ip6 to [2606:4700:4700::1113]:53
    meta skuid 2002 tcp dport 53 dnat ip6 to [2606:4700:4700::1113]:53
  }
  chain output_filter {
    type filter hook output priority 0; policy accept;
    meta skuid 2002 tcp dport 853 reject
    meta skuid 2002 udp dport 853 reject
  }
}
");
    }
}
