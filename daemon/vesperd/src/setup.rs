use vesper_common::auth::{gid_for_group, groups_among, uid_for_username, username_is_admin};
use vesper_common::{has_login_gate, login_gate_files};
use vesper_common::protocol::{CandidateAccount, PamStatus, TailscaleInfo};
use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

/// Inspects local Tailscale status and `tailscale serve` state without ever failing hard.
pub fn probe_tailscale(web_socket: &Path) -> TailscaleInfo {
    let mut info = TailscaleInfo {
        installed: false,
        running: false,
        dns_name: None,
        login_name: None,
        serve_active: false,
        serve_url: None,
        serve_port: None,
        web_socket: web_socket.display().to_string(),
    };

    let Ok(status_out) = Command::new("tailscale").args(["status", "--json"]).output() else {
        return info;
    };
    info.installed = true;

    if status_out.status.success()
        && let Ok(val) = serde_json::from_slice::<Value>(&status_out.stdout)
    {
        parse_tailscale_status_json(&val, &mut info);
    }

    if let Ok(serve_out) = Command::new("tailscale")
        .args(["serve", "status", "--json"])
        .output()
        && serve_out.status.success()
        && let Ok(val) = serde_json::from_slice::<Value>(&serve_out.stdout)
    {
        parse_tailscale_serve_json(&val, web_socket, &mut info);
    }

    info
}

/// Runs `tailscale` for at most 10 seconds, because it waits for as long as its service hangs.
pub async fn tailscale(args: &[&str]) -> std::io::Result<std::process::Output> {
    let run = tokio::process::Command::new("tailscale").args(args).kill_on_drop(true).output();
    let late = |_| Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "no answer in 10 seconds"));
    tokio::time::timeout(std::time::Duration::from_secs(10), run).await.unwrap_or_else(late)
}

/// The port that opens this console to the tailnet. Unlike `probe_tailscale`, fails when Tailscale is installed but
/// doesn't say, because the address comes back when it runs again.
pub async fn tailscale_serve_port(web_socket: &Path) -> Result<Option<u16>, String> {
    let unclear = |why: String| format!("Tailscale doesn't answer ({why}). On this computer, start Tailscale, or remove it if you don't use it.");
    let out = match tailscale(&["serve", "status", "--json"]).await {
        Ok(out) => out,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(unclear(e.to_string())),
    };
    if !out.status.success() {
        return Err(unclear(String::from_utf8_lossy(&out.stderr).trim().to_string()));
    }
    let val: Value = serde_json::from_slice(&out.stdout).map_err(|e| unclear(e.to_string()))?;
    let mut info = TailscaleInfo { installed: true, running: true, dns_name: None, login_name: None, serve_active: false, serve_url: None, serve_port: None, web_socket: String::new() };
    parse_tailscale_serve_json(&val, web_socket, &mut info);
    Ok(info.serve_active.then_some(info.serve_port.unwrap_or(443)))
}

/// Runs `tailscale serve --bg --https=<port> unix:<web_socket>` (or disables it) as root.
pub fn configure_tailscale_serve(
    web_socket: &Path,
    https_port: u16,
    disable: bool,
    dry_run: bool,
) -> Result<TailscaleInfo, String> {
    if https_port != 443 && https_port < 1024 {
        return Err("https_port must be 443 or >= 1024".to_string());
    }

    if dry_run {
        return Ok(probe_tailscale(web_socket));
    }

    let output = if disable {
        Command::new("tailscale")
            .args(["serve", &format!("--https={https_port}"), "off"])
            .output()
            .map_err(|e| format!("failed to run tailscale serve off: {e}"))?
    } else {
        let target = format!("unix:{}", web_socket.display());
        Command::new("tailscale")
            .args(["serve", "--bg", &format!("--https={https_port}"), &target])
            .output()
            .map_err(|e| format!("failed to run tailscale serve: {e}"))?
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(format!("tailscale serve command failed: {detail}"));
    }

    Ok(probe_tailscale(web_socket))
}

/// Probes whether Vesper's PAM login gate is configured on this system.
pub fn probe_pam_status() -> PamStatus {
    probe_pam_status_in(
        Path::new("/etc/pam.d"),
        Path::new("/usr/bin/vesper-pam-check"),
    )
}

pub fn probe_pam_status_in(pam_dir: &Path, helper_bin: &Path) -> PamStatus {
    let helper_present = helper_bin.exists()
        || Path::new("/usr/local/bin/vesper-pam-check").exists();
    let files = login_gate_files(pam_dir);
    PamStatus {
        gate: crate::login_gate::status(),
        installed: !files.is_empty() && files.iter().all(|f| has_login_gate(f)),
        helper_present,
        target_file: files.first().map(|f| f.display().to_string()),
    }
}

/// Parses `/etc/passwd` to suggest non-admin, unenrolled regular Linux accounts for 1-click enrollment.
pub fn discover_candidate_accounts(enrolled_usernames: &HashSet<String>) -> Vec<CandidateAccount> {
    let Ok(passwd) = std::fs::read_to_string("/etc/passwd") else {
        return Vec::new();
    };
    parse_passwd_candidates(&passwd, enrolled_usernames, |user| {
        username_is_admin(user).unwrap_or(false)
    })
}

/// The accounts people sign in with on a kid's computer, and its administrators apart from those. When all are
/// administrators, as on a new Omarchy laptop, they come first instead, marked as such.
pub fn discover_spoke_accounts() -> (Vec<CandidateAccount>, Vec<CandidateAccount>) {
    let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    let (mut first, mut admins) = spoke_accounts(&passwd, |user| username_is_admin(user).unwrap_or(false));
    first.iter_mut().chain(&mut admins).for_each(|c| c.input_group = in_input_group(&c.username));
    (first, admins)
}

/// Whether this account can read every key typed here. Programs that were running when it left the group keep the
/// group until the computer restarts, so they count too.
pub fn in_input_group(username: &str) -> bool {
    groups_among(username, &["input"]).is_some_and(|groups| !groups.is_empty())
        || uid_for_username(username).zip(gid_for_group("input")).is_some_and(|(uid, gid)| runs_with_group(Path::new("/proc"), uid, gid))
}

fn runs_with_group(proc: &Path, uid: u32, gid: u32) -> bool {
    let has = |status: &str, field: &str, id: u32| {
        status.lines().find_map(|l| l.strip_prefix(field)).is_some_and(|ids| ids.split_whitespace().any(|i| i == id.to_string()))
    };
    std::fs::read_dir(proc).into_iter().flatten().flatten()
        .filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|e| std::fs::read_to_string(e.path().join("status")).ok())
        .any(|status| has(&status, "Uid:", uid) && has(&status, "Groups:", gid))
}

fn spoke_accounts(passwd: &str, is_admin: impl Fn(&str) -> bool) -> (Vec<CandidateAccount>, Vec<CandidateAccount>) {
    let mut all = parse_passwd_candidates(passwd, &HashSet::new(), |_| false);
    all.iter_mut().for_each(|c| c.admin = is_admin(&c.username));
    let (admins, others): (Vec<_>, Vec<_>) = all.into_iter().partition(|c| c.admin);
    if others.is_empty() { (admins, others) } else { (others, admins) }
}

fn parse_tailscale_status_json(val: &Value, info: &mut TailscaleInfo) {
    let backend = val
        .get("BackendState")
        .and_then(Value::as_str)
        .unwrap_or_default();
    info.running = backend.eq_ignore_ascii_case("Running");

    if let Some(self_obj) = val.get("Self") {
        if let Some(dns) = self_obj.get("DNSName").and_then(Value::as_str) {
            let trimmed = dns.trim().trim_end_matches('.');
            if !trimmed.is_empty() {
                info.dns_name = Some(trimmed.to_string());
            }
        }
        if let Some(uid_val) = self_obj.get("UserID") {
            let uid_key = match uid_val {
                Value::Number(n) => Some(n.to_string()),
                Value::String(s) => Some(s.clone()),
                _ => None,
            };
            if let Some(key) = uid_key
                && let Some(login) = val
                    .get("User")
                    .and_then(|u| u.get(&key))
                    .and_then(|entry| entry.get("LoginName"))
                    .and_then(Value::as_str)
            {
                let trimmed = login.trim();
                if !trimmed.is_empty() {
                    info.login_name = Some(trimmed.to_string());
                }
            }
        }
    }
}

fn parse_tailscale_serve_json(val: &Value, web_socket: &Path, info: &mut TailscaleInfo) {
    let expected_proxy = format!("unix:{}", web_socket.display());
    let Some(web_map) = val.get("Web").and_then(Value::as_object) else {
        return;
    };

    for (host_port, entry) in web_map {
        let Some(handlers) = entry.get("Handlers").and_then(Value::as_object) else {
            continue;
        };
        let matches = handlers.values().any(|h| {
            h.get("Proxy")
                .and_then(Value::as_str)
                .is_some_and(|p| p == expected_proxy)
        });
        if matches {
            let (host, port) = match host_port.rsplit_once(':') {
                Some((h, p)) => (h.trim_end_matches('.'), p.parse::<u16>().ok()),
                None => (host_port.trim_end_matches('.'), Some(443)),
            };
            info.serve_active = true;
            info.serve_port = port;
            info.serve_url = Some(match port {
                Some(443) | None => format!("https://{host}"),
                Some(p) => format!("https://{host}:{p}"),
            });
            return;
        }
    }
}

fn parse_passwd_candidates<F>(
    passwd: &str,
    enrolled_usernames: &HashSet<String>,
    is_admin_fn: F,
) -> Vec<CandidateAccount>
where
    F: Fn(&str) -> bool,
{
    let mut out = Vec::new();
    for line in passwd.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = trimmed.split(':').collect();
        if parts.len() < 7 {
            continue;
        }
        let username = parts[0].trim();
        let Ok(uid) = parts[2].trim().parse::<u32>() else {
            continue;
        };
        let gecos = parts[4].trim();
        let shell = parts[6].trim();

        if !(1000..65534).contains(&uid) {
            continue;
        }
        if shell.is_empty()
            || shell.ends_with("/nologin")
            || shell.ends_with("/false")
            || shell.ends_with("/sync")
            || shell.ends_with("/halt")
            || shell.ends_with("/shutdown")
        {
            continue;
        }
        if enrolled_usernames.contains(username) || is_admin_fn(username) {
            continue;
        }

        let display_name = gecos
            .split(',')
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| title_case(username));

        out.push(CandidateAccount {
            username: username.to_string(),
            uid,
            display_name,
            admin: false,
            password_locked: false,
            account_expired: false,
            input_group: false,
        });
    }
    out.sort_by(|a, b| a.username.cmp(&b.username));
    out
}

fn title_case(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_program_that_still_has_the_input_group_counts_until_it_ends() {
        let proc = tempfile::tempdir().unwrap();
        let program = |pid: &str, uid: u32, groups: &str| {
            std::fs::create_dir_all(proc.path().join(pid)).unwrap();
            std::fs::write(proc.path().join(pid).join("status"), format!("Name:\tsh\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\nGid:\t{uid}\t{uid}\t{uid}\t{uid}\nGroups:\t{groups} \nVmPeak:\t 994 kB\n")).unwrap();
        };
        let alex = || runs_with_group(proc.path(), 1001, 994);
        std::fs::write(proc.path().join("uptime"), "994 994").unwrap();
        std::fs::create_dir(proc.path().join("77")).unwrap(); // It ended while Vesper looked.
        program("100", 1000, "994 1000");
        program("101", 1001, "");
        program("102", 1001, "99 1001 9940");
        program("self", 1001, "994");
        assert!(!alex(), "another account's, or another group");
        program("103", 1001, "992 994 1001");
        assert!(alex());
        std::fs::remove_dir_all(proc.path().join("103")).unwrap();
        assert!(!alex());
    }

    #[test]
    fn parses_tailscale_status_and_serve_json() {
        let status_json = json!({
            "BackendState": "Running",
            "Self": {
                "DNSName": "family-box.example.ts.net.",
                "Online": true,
                "UserID": 123456
            },
            "User": {
                "123456": {
                    "LoginName": "parent@example.com"
                }
            }
        });
        let serve_json = json!({
            "TCP": { "8443": { "HTTPS": true } },
            "Web": {
                "family-box.example.ts.net:8443": {
                    "Handlers": {
                        "/": { "Proxy": "unix:/run/vesper/web.sock" }
                    }
                }
            }
        });

        let mut info = TailscaleInfo {
            installed: true,
            running: false,
            dns_name: None,
            login_name: None,
            serve_active: false,
            serve_url: None,
            serve_port: None,
            web_socket: "/run/vesper/web.sock".to_string(),
        };
        parse_tailscale_status_json(&status_json, &mut info);
        parse_tailscale_serve_json(&serve_json, Path::new("/run/vesper/web.sock"), &mut info);

        assert!(info.running);
        assert_eq!(info.dns_name.as_deref(), Some("family-box.example.ts.net"));
        assert_eq!(info.login_name.as_deref(), Some("parent@example.com"));
        assert!(info.serve_active);
        assert_eq!(info.serve_port, Some(8443));
        assert_eq!(
            info.serve_url.as_deref(),
            Some("https://family-box.example.ts.net:8443")
        );
    }

    #[test]
    fn filters_passwd_candidates_excluding_admins_system_and_enrolled() {
        let passwd = "\
root:x:0:0:root:/root:/bin/bash
nobody:x:65534:65534:Kernel Overflow User:/:/usr/bin/nologin
parent:x:1000:1000:Parent User,,,:/home/parent:/bin/bash
alex:x:1001:1001:Alex Kid,,,:/home/alex:/bin/bash
sam:x:1002:1002::/home/sam:/usr/bin/zsh
svc:x:1003:1003:Service:/var/lib/svc:/usr/bin/nologin
";
        let enrolled: HashSet<String> = ["alex".to_string()].into_iter().collect();
        let candidates = parse_passwd_candidates(passwd, &enrolled, |u| u == "parent");
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].username, "sam");
        assert_eq!(candidates[0].display_name, "Sam");
        assert_eq!(candidates[0].uid, 1002);
    }

    #[test]
    fn administrators_on_a_kids_computer_are_marked() {
        let passwd = "\
sam:x:1000:1000::/home/sam:/bin/bash
alex:x:1001:1001::/home/alex:/bin/bash
";
        let names = |list: Vec<CandidateAccount>| list.into_iter().map(|c| (c.username, c.admin)).collect::<Vec<_>>();
        let accounts = |admins: &'static [&'static str]| {
            let (first, second) = spoke_accounts(passwd, |u| admins.contains(&u));
            (names(first), names(second))
        };
        let (sam, alex) = (|admin| ("sam".to_string(), admin), |admin| ("alex".to_string(), admin));
        assert_eq!(accounts(&["sam"]), (vec![alex(false)], vec![sam(true)]));
        assert_eq!(accounts(&["sam", "alex"]), (vec![alex(true), sam(true)], vec![]));
        assert_eq!(accounts(&[]), (vec![alex(false), sam(false)], vec![]));
    }

    #[test]
    fn probes_pam_status_in_temp_dir() {
        let dir = tempfile::tempdir().unwrap();
        let helper = dir.path().join("vesper-pam-check");
        std::fs::write(&helper, "bin").unwrap();
        let pam_file = dir.path().join("system-auth");
        std::fs::write(&pam_file, "account required pam_unix.so\n").unwrap();

        let before = probe_pam_status_in(dir.path(), &helper);
        assert!(!before.installed);
        assert!(before.helper_present);
        assert_eq!(
            before.target_file.as_deref(),
            Some(pam_file.to_string_lossy().as_ref())
        );

        std::fs::write(
            &pam_file,
            "account requisite pam_deny.so # vesper-login-gate\naccount required pam_unix.so\n",
        )
        .unwrap();
        let after = probe_pam_status_in(dir.path(), &helper);
        assert!(after.installed);
    }
}
