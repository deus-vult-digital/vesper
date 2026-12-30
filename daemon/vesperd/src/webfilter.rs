use vesper_common::protocol::WebFilterPolicy;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Write};
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::process::{Command, Stdio};
use tracing::{info, warn};

const MAX_DOMAINS: usize = 200;
const MAX_DOMAIN_LEN: usize = 128;

const CHROMIUM_FAMILY_POLICY_PATHS: &[&str] = &[
    "/etc/chromium/policies/managed/vesper.json",
    "/etc/brave/policies/managed/vesper.json",
    "/etc/opt/chrome/policies/managed/vesper.json",
    "/etc/vivaldi/policies/managed/vesper.json",
];
const FIREFOX_POLICY_PATH: &str = "/etc/firefox/policies/policies.json";
/// Where a parent's own Firefox policy file waits, untouched, while Vesper's is in its place.
const FIREFOX_KEPT_NAME: &str = "policies.json.before-vesper";
/// Firefox reads only `policies` in its file. This entry beside it holds what Vesper put in, and marks the file as Vesper's.
const FIREFOX_MARK: &str = "vesper";
/// The Firefox policies that Vesper sets or, for the last one, takes out.
const FIREFOX_KEYS: [&str; 5] = ["DisablePrivateBrowsing", "DisableDeveloperTools", "DNSOverHTTPS", "WebsiteFilter", "PrivateBrowsingModeAvailability"];
const FIREFOX_CONFIG_DIR: &str = "/etc/firefox";
/// Has an open Firefox follow a change of the blocked websites. The first file's name is explained in the second one.
/// Where Firefox has no empty file with that name, it shows an error if it finds only the second one, so that one is
/// written last and removed first.
const FIREFOX_LIVE_FILES: [(&str, &str); 2] = [
    ("removed-files", include_str!("../../../packaging/firefox/vesper.cfg")),
    ("defaults/pref/vesper.js", include_str!("../../../packaging/firefox/vesper-pref.js")),
];
/// Older ones look for the first file in their own folder only, where some distributions leave it out.
const FIREFOX_LIVE_SINCE: u32 = 150;
/// Where Firefox is installed. A parent's own configuration may be in there too.
const FIREFOX_PROGRAM_DIRS: [&str; 5] = ["/usr/lib/firefox", "/usr/lib64/firefox", "/usr/lib/firefox-esr", "/usr/lib64/firefox-esr", "/opt/firefox"];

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
    let mut nat_rules = String::new();
    let mut filter_rules = String::new();

    for (uid, pol) in entries.iter().filter(|(_, pol)| pol.enabled) {
        if let Some(Ok(ip)) = pol.dns_server.as_deref().map(|dns| dns.trim().parse::<IpAddr>()) {
            let family = if ip.is_ipv4() { "ip" } else { "ip6" };
            let server = SocketAddr::new(ip, 53);
            for proto in ["udp", "tcp"] {
                nat_rules += &format!("    meta skuid {uid} {proto} dport 53 dnat {family} to {server}\n");
            }
        }
        if pol.block_doh_dot {
            for proto in ["tcp", "udp"] {
                filter_rules += &format!("    meta skuid {uid} {proto} dport 853 reject\n");
            }
        }
    }

    if nat_rules.is_empty() && filter_rules.is_empty() {
        return None;
    }

    let mut script = String::from("table inet vesper\ndelete table inet vesper\n\ntable inet vesper {\n");
    for (kind, priority, rules) in [("nat", -100, nat_rules), ("filter", 0, filter_rules)] {
        if !rules.is_empty() {
            script += &format!("  chain output_{kind} {{\n    type {kind} hook output priority {priority}; policy accept;\n{rules}  }}\n");
        }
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
    for (key, domains) in [("URLBlocklist", &policy.blocked_domains), ("URLAllowlist", &policy.allowed_domains)] {
        if !domains.is_empty() {
            let list: Vec<String> = domains.iter().map(|d| d.trim().to_ascii_lowercase()).collect();
            obj.insert(key.to_string(), json!(list));
        }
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
    let mut filter = serde_json::Map::new();
    for (key, domains) in [("Block", &policy.blocked_domains), ("Exceptions", &policy.allowed_domains)] {
        if !domains.is_empty() {
            let clean = domains.iter().map(|d| d.trim().to_ascii_lowercase());
            let list: Vec<String> = clean.flat_map(|d| [format!("*://{d}/*"), format!("*://*.{d}/*")]).collect();
            filter.insert(key.to_string(), json!(list));
        }
    }
    if !filter.is_empty() {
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
                .stderr(Stdio::null())
                .status();
        }
    }

    // 2. System browser policies (enabled via apply_browser_policies, DoH blocking, OR active blocked_domains).
    let active_browser: Vec<&WebFilterPolicy> = entries
        .iter()
        .map(|(_, p)| p)
        .filter(|p| p.apply_browser_policies || !p.blocked_domains.is_empty() || (p.enabled && p.block_doh_dot))
        .collect();

    let merged = merge_browser_policies(&active_browser);
    if let Err(e) = apply_firefox_policy(Path::new(FIREFOX_POLICY_PATH), &policies_in(&render_firefox_policy(&merged))) {
        warn!(path = FIREFOX_POLICY_PATH, "failed to change managed browser policy: {e}");
    }
    if active_browser.is_empty() {
        for path in CHROMIUM_FAMILY_POLICY_PATHS {
            let _ = fs::remove_file(path);
        }
        return;
    }

    let chromium_json = render_chromium_policy(&merged);
    for path in CHROMIUM_FAMILY_POLICY_PATHS {
        if let Err(e) = write_json_atomic(Path::new(path), &chromium_json) {
            warn!(path, "failed to write managed browser policy: {e}");
        }
    }
}

/// Puts in or takes out what an open Firefox needs to follow website limits.
pub fn sync_firefox_live(wanted: bool, dry_run: bool) {
    // The installer makes the folder, except on a server without a screen.
    if dry_run || !Path::new(FIREFOX_CONFIG_DIR).is_dir() {
        return;
    }
    let programs = FIREFOX_PROGRAM_DIRS.map(Path::new);
    if let Err(e) = set_firefox_live(Path::new(FIREFOX_CONFIG_DIR), &programs, wanted) {
        warn!("an open Firefox will not follow website limits until it is restarted: {e}");
    }
}

fn set_firefox_live(dir: &Path, programs: &[&Path], wanted: bool) -> Result<(), String> {
    let [config, start] = FIREFOX_LIVE_FILES.map(|(name, text)| (dir.join(name), text));
    // Firefox runs only one such configuration, so a parent's own one stays the one.
    let in_the_way = if !wanted {
        None
    } else if programs.iter().any(|d| firefox_version(d).is_some_and(|v| v < FIREFOX_LIVE_SINCE)) {
        Some(format!("it is older than Firefox {FIREFOX_LIVE_SINCE}"))
    } else if programs.iter().chain([&dir]).any(|d| has_own_config(&d.join("defaults/pref"), &start.0)) {
        Some("it already has a configuration of its own".to_string())
    } else {
        None
    };
    if wanted && in_the_way.is_none() {
        for (path, text) in [config, start] {
            if fs::read(&path).ok().as_deref() != Some(text.as_bytes()) {
                write_atomic(&path, text.as_bytes())?;
            }
        }
        return Ok(());
    }
    for path in [&start.0, &config.0] {
        fs::remove_file(path).or_else(|e| if e.kind() == ErrorKind::NotFound { Ok(()) } else { Err(e.to_string()) })?;
    }
    // Only goes if empty.
    let _ = fs::remove_dir(dir.join("defaults/pref")).and_then(|()| fs::remove_dir(dir.join("defaults")));
    in_the_way.map_or(Ok(()), Err)
}

/// 0 if Firefox is there but doesn't say.
fn firefox_version(program: &Path) -> Option<u32> {
    let about = program.join("application.ini");
    let text = fs::read_to_string(&about).ok().or_else(|| about.exists().then(String::new))?;
    let version = text.lines().find_map(|l| l.strip_prefix("Version=")).unwrap_or_default();
    Some(version.split('.').next().and_then(|v| v.parse().ok()).unwrap_or(0))
}

fn has_own_config(prefs: &Path, ours: &Path) -> bool {
    let files = fs::read_dir(prefs).into_iter().flatten().flatten().map(|f| f.path());
    files.filter(|f| f != ours).any(|f| fs::read(f).is_ok_and(|text| String::from_utf8_lossy(&text).contains("general.config.filename")))
}

/// Adds the limits to the Firefox policies a parent set themselves. Without limits, puts the parent's file back.
fn apply_firefox_policy(path: &Path, limits: &Map<String, Value>) -> Result<(), String> {
    let kept = path.with_file_name(FIREFOX_KEPT_NAME);
    let bytes = fs::read(path).unwrap_or_default();
    let current: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    if let Some(mark) = current.get(FIREFOX_MARK).and_then(Value::as_object) {
        keep_edits(&kept, &current, mark)?;
    } else if is_from_older_vesper(&bytes, &current) {
        fs::remove_file(path).map_err(|e| e.to_string())?;
    } else if path.symlink_metadata().is_ok() {
        if limits.is_empty() {
            let _ = fs::remove_file(&kept);
            return Ok(());
        }
        // A rename also keeps a link, the owner and the permissions.
        fs::rename(path, &kept).map_err(|e| e.to_string())?;
    }
    // From here on the parent's file is the kept one, if they have any.
    if !limits.is_empty() {
        let mut policies = json!({ "policies": add_limits(&policies_in(&read_json(&kept)), limits) });
        policies[FIREFOX_MARK] = json!(limits);
        return if policies == current && path.exists() { Ok(()) } else { write_json_atomic(path, &policies) };
    }
    let done = if kept.symlink_metadata().is_ok() { fs::rename(&kept, path) } else { fs::remove_file(path) };
    done.or_else(|e| if e.kind() == ErrorKind::NotFound { Ok(()) } else { Err(e.to_string()) })
}

/// A parent, or a program of theirs, may change the file while Vesper's limits are in it. Moves those changes to the kept file.
fn keep_edits(kept: &Path, current: &Value, mark: &Map<String, Value>) -> Result<(), String> {
    let own_file = read_json(kept);
    if kept.symlink_metadata().is_ok() && !own_file["policies"].is_object() {
        return Ok(()); // Vesper can't read the parent's file, so it doesn't write to it either.
    }
    let own = policies_in(&own_file);
    let written = add_limits(&own, mark);
    let mut policies = policies_in(current);
    if policies == written {
        return Ok(());
    }
    for key in FIREFOX_KEYS {
        if policies.get(key) != written.get(key) {
            if key == "WebsiteFilter" && let Some(filter) = policies.get_mut(key) {
                *filter = json!(["Block", "Exceptions"].into_iter().map(|list| {
                    let (ours, theirs) = (strings(mark.get(key), list), strings(own.get(key), list));
                    let rest = strings(Some(filter), list).into_iter().filter(|p| !ours.contains(p) || theirs.contains(p)).collect();
                    (list, rest)
                }).collect::<BTreeMap<_, Vec<_>>>());
            }
        } else if let Some(value) = own.get(key) {
            policies.insert(key.to_string(), value.clone());
        } else {
            policies.remove(key);
        }
    }
    if policies.is_empty() && own.is_empty() {
        return Ok(());
    }
    let mut file = current.clone();
    file["policies"] = Value::Object(policies);
    if let Some(entries) = file.as_object_mut() {
        entries.remove(FIREFOX_MARK);
    }
    write_json_atomic(kept, &file)
}

/// Where the two conflict, the limit wins.
fn add_limits(own: &Map<String, Value>, limits: &Map<String, Value>) -> Map<String, Value> {
    let mut all = own.clone();
    all.extend(limits.clone());
    if limits.contains_key("DisablePrivateBrowsing") {
        all.remove("PrivateBrowsingModeAvailability");
    }
    if let (Some(theirs), Some(ours)) = (own.get("WebsiteFilter"), limits.get("WebsiteFilter")) {
        let lists = |filter| (strings(Some(filter), "Block"), strings(Some(filter), "Exceptions"));
        let ((mut block, ours_open), (theirs_block, theirs_open)) = (lists(ours), lists(theirs));
        // In Firefox an exception beats any block, so neither side's may open what the other blocks.
        let mut open: Vec<String> = ours_open.into_iter().filter(|e| !theirs_block.iter().any(|b| overlap(e, b))).collect();
        open.extend(theirs_open.into_iter().filter(|e| !block.iter().any(|b| overlap(e, b))));
        // Firefox reads the first 1000 entries, so Vesper's come first.
        block.extend(theirs_block);
        all.insert("WebsiteFilter".to_string(), json!({ "Block": block, "Exceptions": open }));
    }
    all
}

/// Whether two of Firefox's address patterns can match the same website.
fn overlap(a: &str, b: &str) -> bool {
    let host = |pattern: &str| {
        let host = pattern.split_once("://").map_or("", |(_, rest)| rest).split('/').next().unwrap_or_default().to_ascii_lowercase();
        let host = host.rsplit_once(':').filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit() || b == b'*')).map_or(&*host, |(name, _)| name);
        host.trim_start_matches('*').trim_start_matches('.').to_string()
    };
    let (a, b) = (host(a), host(b));
    a.is_empty() || b.is_empty() || domain_in(&a, &b) || domain_in(&b, &a)
}

/// Vesper before 0.18.22 replaced the whole file and left no mark. It wrote only its four policies, always in this form.
fn is_from_older_vesper(bytes: &[u8], file: &Value) -> bool {
    file.as_object().is_some_and(|f| f.len() == 1)
        && file["policies"].as_object().is_some_and(|p| p.keys().all(|k| FIREFOX_KEYS[..4].contains(&k.as_str())))
        && serde_json::to_vec_pretty(file).is_ok_and(|written| written == bytes)
}

fn read_json(path: &Path) -> Value {
    fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

fn policies_in(file: &Value) -> Map<String, Value> {
    file.get("policies").and_then(Value::as_object).cloned().unwrap_or_default()
}

fn strings(filter: Option<&Value>, list: &str) -> Vec<String> {
    let entries = filter.and_then(|f| f.get(list)).and_then(Value::as_array);
    entries.into_iter().flatten().filter_map(|e| e.as_str().map(str::to_string)).collect()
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
        for (merged, domains) in [(&mut out.blocked_domains, &p.blocked_domains), (&mut out.allowed_domains, &p.allowed_domains)] {
            for d in domains {
                if !merged.contains(d) {
                    merged.push(d.clone());
                }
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
    write_atomic(path, &serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Applies a child's limits, or none, the way `apply_web_policies` does, and returns what Firefox then reads.
    fn firefox(path: &Path, policy: Option<&WebFilterPolicy>) -> Value {
        let limits = policy.map(|p| policies_in(&render_firefox_policy(p))).unwrap_or_default();
        apply_firefox_policy(path, &limits).unwrap();
        read_json(path)["policies"].clone()
    }

    fn child_limits() -> WebFilterPolicy {
        WebFilterPolicy {
            disable_incognito: true,
            block_doh_dot: true,
            disable_devtools: false,
            blocked_domains: vec!["tiktok.com".into()],
            allowed_domains: vec!["news.example".into()],
            ..WebFilterPolicy::default()
        }
    }

    #[test]
    fn a_parents_own_firefox_policies_stay_under_vespers_limits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policies.json");
        let own = r#"{ "policies": { "Homepage": {"URL": "https://home.example"}, "PrivateBrowsingModeAvailability": 2,
            "DNSOverHTTPS": {"Enabled": true, "ProviderURL": "https://dns.example"},
            "WebsiteFilter": {"Block": ["*://news.example/*", "*://games.example/*"],
                "Exceptions": ["*://school.example/*", "*://m.tiktok.com/*", "*://tiktok.com:443/*", "*://*/*", "<all_urls>"]} } }"#;
        // A link stays a link, as on systems that keep /etc elsewhere.
        fs::write(dir.path().join("mine"), own).unwrap();
        std::os::unix::fs::symlink("mine", &path).unwrap();
        for _ in 0..2 {
            assert_eq!(firefox(&path, Some(&child_limits())), json!({
                "Homepage": {"URL": "https://home.example"},
                "DisablePrivateBrowsing": true,
                "DNSOverHTTPS": {"Enabled": false, "Locked": true},
                "WebsiteFilter": {
                    "Block": ["*://tiktok.com/*", "*://*.tiktok.com/*", "*://news.example/*", "*://games.example/*"],
                    "Exceptions": ["*://school.example/*"]
                }
            }));
        }
        assert_eq!(fs::read_to_string(dir.path().join("mine")).unwrap(), own);
        firefox(&path, None);
        assert_eq!(fs::read_link(&path).unwrap(), Path::new("mine"));
        assert_eq!(fs::read_to_string(&path).unwrap(), own);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        // Starting without any web rules changes nothing.
        firefox(&path, None);
        assert_eq!(fs::read_to_string(&path).unwrap(), own);
    }

    #[test]
    fn firefox_limits_leave_nothing_behind_without_a_file_of_the_parents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policies.json");
        assert_eq!(firefox(&path, Some(&child_limits())), render_firefox_policy(&child_limits())["policies"]);
        firefox(&path, None);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        firefox(&path, None);
    }

    #[test]
    fn firefox_limits_from_before_the_mark_are_cleaned_up() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policies.json");
        let old = render_firefox_policy(&WebFilterPolicy { blocked_domains: vec!["old.example".into()], ..child_limits() });
        write_json_atomic(&path, &old).unwrap();
        assert_eq!(firefox(&path, Some(&child_limits())), render_firefox_policy(&child_limits())["policies"]);
        firefox(&path, None);
        assert!(!path.exists());
        write_json_atomic(&path, &old).unwrap();
        firefox(&path, None);
        assert!(!path.exists());
        // The same policies typed by a parent aren't Vesper's.
        fs::write(&path, r#"{"policies": {"DisableDeveloperTools": true}}"#).unwrap();
        assert_eq!(firefox(&path, None), json!({"DisableDeveloperTools": true}));
    }

    #[test]
    fn a_firefox_policy_file_vesper_cannot_read_is_kept() {
        for own in [&b"{ \"policies\": { // a comment\n } }"[..], b"\xff\xfe", b"[]", br#"{"policies": 3}"#, b""] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("policies.json");
            fs::write(&path, own).unwrap();
            for _ in 0..2 {
                assert_eq!(firefox(&path, Some(&child_limits())), render_firefox_policy(&child_limits())["policies"]);
            }
            firefox(&path, None);
            assert_eq!(fs::read(&path).unwrap(), own);
        }
    }

    #[test]
    fn changes_a_parent_makes_while_firefox_limits_are_on_stay() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policies.json");
        fs::write(&path, r#"{"policies": {"DisableTelemetry": true, "WebsiteFilter": {"Block": ["*://games.example/*"]}}}"#).unwrap();
        firefox(&path, Some(&child_limits()));
        let mut file = read_json(&path);
        file["policies"]["Homepage"] = json!({"URL": "https://home.example"});
        file["policies"].as_object_mut().unwrap().remove("DisableTelemetry");
        file["policies"]["WebsiteFilter"]["Block"].as_array_mut().unwrap().push(json!("*://ads.example/*"));
        write_json_atomic(&path, &file).unwrap();

        let limited = firefox(&path, Some(&WebFilterPolicy { blocked_domains: vec!["new.example".into()], ..child_limits() }));
        assert_eq!(limited["WebsiteFilter"]["Block"], json!(["*://new.example/*", "*://*.new.example/*", "*://games.example/*", "*://ads.example/*"]));
        let after = firefox(&path, None);
        assert_eq!(after["Homepage"]["URL"], "https://home.example");
        assert_eq!(after["WebsiteFilter"]["Block"], json!(["*://games.example/*", "*://ads.example/*"]));
        assert!(["DisableTelemetry", "DisablePrivateBrowsing", "DNSOverHTTPS"].iter().all(|k| after.get(k).is_none()));

        // A file the parent replaced completely is theirs again.
        firefox(&path, Some(&child_limits()));
        fs::write(&path, r#"{"policies": {"BlockAboutConfig": true}}"#).unwrap();
        assert_eq!(firefox(&path, None), json!({"BlockAboutConfig": true}));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn firefox_gets_both_live_files_or_none() {
        let dir = tempfile::tempdir().unwrap();
        let (etc, program) = (dir.path().join("etc"), dir.path().join("program"));
        fs::create_dir_all(etc.join("policies")).unwrap();
        fs::create_dir_all(program.join("defaults/pref")).unwrap();
        fs::write(program.join("defaults/pref/channel-prefs.js"), "pref(\"app.update.channel\", \"release\");").unwrap();
        let there = || FIREFOX_LIVE_FILES.map(|(name, _)| etc.join(name).exists());
        let set = |wanted| set_firefox_live(&etc, &[&program], wanted);

        for _ in 0..2 {
            set(true).unwrap();
            assert_eq!(there(), [true, true]);
        }
        set(false).unwrap();
        assert_eq!(fs::read_dir(&etc).unwrap().count(), 1);

        // A Firefox before 150 can show an error with these files.
        for (version, fits) in [("149.0.2", false), ("150.0", true), ("99.0", false), ("153.9.0", true), ("", false)] {
            fs::write(program.join("application.ini"), format!("[App]\nName=Firefox\nVersion={version}\n")).unwrap();
            assert_eq!(set(true).is_ok(), fits, "{version}");
            assert_eq!(there(), [fits, fits], "{version}");
        }
        fs::remove_file(program.join("application.ini")).unwrap();

        for theirs in [program.join("defaults/pref/autoconfig.js"), etc.join("defaults/pref/autoconfig.js")] {
            set(true).unwrap();
            fs::write(&theirs, "pref(\"general.config.filename\", \"mine.cfg\");").unwrap();
            assert!(set(true).is_err());
            assert_eq!(there(), [false, false]);
            assert!(theirs.exists());
            fs::remove_file(&theirs).unwrap();
        }
    }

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
        assert!(CHROMIUM_FAMILY_POLICY_PATHS.contains(&"/etc/vivaldi/policies/managed/vesper.json"));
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
