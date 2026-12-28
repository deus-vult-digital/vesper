use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use vesper_common::protocol::{REMOTE_SSH_PORT, RemoteKey, RemoteNeed};

use crate::apps::ProcessProvider;

pub const DEFAULT_REMOTE_KEYS_DIR: &str = "/etc/vesper/authorized_keys";
pub const SSHD_REMOTE_CONF_PATH: &str = "/etc/ssh/sshd_config.d/90-vesper-remote.conf";

/// The assist helper installed next to `vesperd`, such as in /usr/local/bin, or else the packaged one.
pub fn remote_gliff_helper(vesperd: &Path) -> String {
    let beside = vesperd.with_file_name("vesper-remote-gliff");
    if beside.is_file() { beside.display().to_string() } else { "/usr/bin/vesper-remote-gliff".to_string() }
}

const ALLOWED_KEY_TYPES: &[&str] = &[
    "ssh-ed25519",
    "sk-ssh-ed25519@openssh.com",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "sk-ecdsa-sha2-nistp256@openssh.com",
    "ssh-rsa",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteEnvProbe {
    pub gliff_server_installed: bool,
    pub gliff_client_installed: bool,
    pub sshd_active: bool,
    pub sshd_config_installed: bool,
}

impl RemoteEnvProbe {
    /// What is missing here before a parent can connect to `host`. `service` says whether the screen service should
    /// run now, and whether it does. Tailscale lets its own traffic past the firewall, so the firewall only matters
    /// when `host` is the home network address.
    pub fn needs(&self, host: Option<&str>, lan_ip: Option<&str>, service: (bool, bool)) -> Vec<RemoteNeed> {
        let at_home = host.is_none() || host == lan_ip;
        let (wanted, runs) = service;
        [
            (!self.gliff_server_installed, RemoteNeed::GliffServer),
            (sshd_path().is_none() || (wanted && !runs), RemoteNeed::Sshd),
            (wanted && at_home && crate::firewall::blocks_screen(&lan_ip.map(ToOwned::to_owned).into_iter().collect::<Vec<_>>()), RemoteNeed::Firewall),
        ]
        .into_iter()
        .filter_map(|(missing, need)| missing.then_some(need))
        .collect()
    }

    /// Whether a parent whose Hub is older than the screen service can connect through this computer's own SSH.
    pub fn ready_for_older_hubs(&self, host: Option<&str>, lan_ip: Option<&str>) -> bool {
        let at_home = host.is_none() || host == lan_ip;
        self.gliff_server_installed && self.sshd_active && self.sshd_config_installed
            && !(at_home && crate::firewall::blocks_ssh(&lan_ip.map(ToOwned::to_owned).into_iter().collect::<Vec<_>>()))
    }
}

/// Vesper's own screen service: an `sshd` that only parents' keys open, only for children with Remote Screen Assist
/// on, and only to run the assist helper. The computer's own SSH stays as it is.
const SCREEN_UNIT: &str = "vesper-remote.service";

fn sshd_path() -> Option<PathBuf> {
    ["/usr/bin", "/usr/sbin", "/usr/local/sbin", "/run/current-system/sw/bin"].iter().map(|d| Path::new(d).join("sshd")).find(|p| p.is_file())
}

/// Without PAM, a parent's view is not a sign-in of the child: it uses none of their time and works at bedtime.
fn screen_config(dir: &Path, keys_dir: &Path, helper: &str, children: &[String]) -> String {
    format!(
        "# Written by vesperd for Remote Screen Assist. Changes here are overwritten.\n\
         Port {REMOTE_SSH_PORT}\nAddressFamily inet\nPidFile none\nHostKey {key}\n\
         AuthorizedKeysFile {keys}/%u\nAuthenticationMethods publickey\nPasswordAuthentication no\nKbdInteractiveAuthentication no\n\
         AllowUsers {children}\nPermitRootLogin no\nStrictModes yes\nUsePAM no\n\
         ForceCommand {helper} --from-key\nExposeAuthInfo yes\n\
         PermitTTY no\nDisableForwarding yes\nPermitUserEnvironment no\nPermitUserRC no\n\
         MaxAuthTries 3\nLoginGraceTime 20\nMaxStartups 4:50:10\nMaxSessions 1\nClientAliveInterval 10\nClientAliveCountMax 3\n",
        key = dir.join("host_key").display(),
        keys = keys_dir.display(),
        children = children.join(" "),
    )
}

/// Starts, updates or stops the screen service so that it lets in exactly `children`. Safe to repeat.
pub fn sync_screen_service(dir: &Path, keys_dir: &Path, helper: &str, children: &[String]) -> Result<(), String> {
    let config = dir.join("sshd_config");
    let children: Vec<String> = children.iter().filter(|c| is_safe_username(c)).cloned().collect();
    if children.is_empty() {
        if config.exists() {
            // Stopping it closes open views too.
            run("systemctl", &["stop", SCREEN_UNIT])?;
            fs::remove_file(&config).map_err(|e| e.to_string())?;
        }
        return Ok(());
    }
    let sshd = sshd_path().ok_or("OpenSSH is not installed")?;
    fs::create_dir_all(dir).and_then(|()| fs::set_permissions(dir, fs::Permissions::from_mode(0o700))).map_err(|e| e.to_string())?;
    let key = dir.join("host_key");
    if !key.is_file() {
        run("ssh-keygen", &["-q", "-t", "ed25519", "-N", "", "-C", "vesper", "-f", &key.display().to_string()])?;
    }
    let wanted = screen_config(dir, keys_dir, helper, &children);
    let changed = fs::read_to_string(&config).unwrap_or_default() != wanted;
    if changed {
        fs::write(&config, wanted).map_err(|e| e.to_string())?;
    }
    if screen_service_runs() {
        // It reads the new list of children, and views that are open stay open.
        return if changed { run("systemctl", &["kill", "--signal=HUP", "--kill-whom=main", SCREEN_UNIT]) } else { Ok(()) };
    }
    let _ = run("systemctl", &["stop", SCREEN_UNIT]);
    run("systemd-run", &[
        "--quiet", "--collect", &format!("--unit={SCREEN_UNIT}"), "--description=Vesper Remote Screen Assist",
        "--property=BindsTo=vesperd.service", "--property=After=vesperd.service", "--property=Restart=on-failure",
        // Debian's sshd needs this folder, which its own SSH service shares.
        "--property=RuntimeDirectory=sshd", "--property=RuntimeDirectoryMode=0755", "--property=RuntimeDirectoryPreserve=yes",
        &sshd.display().to_string(), "-D", "-e", "-f", &config.display().to_string(),
    ])?;
    // The firewall opens and the Hub hears of it only once the port is held.
    for _ in 0..30 {
        if screen_service_runs() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Err(format!("{SCREEN_UNIT} did not open port {REMOTE_SSH_PORT}"))
}

/// The screen service's public key, if the service runs.
pub fn screen_host_key(dir: &Path) -> Option<String> {
    if !dir.join("sshd_config").exists() || !screen_service_runs() {
        return None;
    }
    // Debian's own SSH service deletes this folder when it stops. Without it nobody can connect, and a reload ends the
    // screen service. vesperd's unit can't write there, so systemd makes it.
    if !Path::new("/run/sshd").is_dir()
        && let Err(e) = run("systemd-run", &["--quiet", "--collect", "--wait", "mkdir", "-p", "-m", "0755", "/run/sshd"])
    {
        tracing::warn!("could not restore /run/sshd: {e}");
    }
    validate_ssh_public_key(&fs::read_to_string(dir.join("host_key.pub")).ok()?).ok()
}

/// Whether `pid`, which says that a parent's view starts, can be part of one. The child's account runs the assist
/// helper, so the child could say it too. A view through the screen service is started by that service. One through
/// this computer's own SSH, as older Vesper versions use, looks like the child's own sign-in, so it is believed
/// where that SSH is set up for it.
pub fn can_start_view(pid: Option<i32>) -> bool {
    pid.zip(screen_service_pid()).is_some_and(|(pid, service)| crate::sessions::descends_from(Path::new("/proc"), pid, service))
        || (Path::new(SSHD_REMOTE_CONF_PATH).is_file() && sshd_is_active())
}

fn screen_service_pid() -> Option<u32> {
    let out = Command::new("systemctl").args(["show", "--property=MainPID", "--value", SCREEN_UNIT]).output().ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok().filter(|pid| *pid != 0)
}

/// Whether the service's own process holds the port, and not some other program.
fn screen_service_runs() -> bool {
    let Some(pid) = screen_service_pid() else { return false };
    let sockets = listening_sockets(&fs::read_to_string("/proc/net/tcp").unwrap_or_default(), REMOTE_SSH_PORT);
    let Ok(files) = fs::read_dir(format!("/proc/{pid}/fd")) else { return false };
    files.flatten().filter_map(|f| fs::read_link(f.path()).ok()).any(|l| sockets.iter().any(|s| l == Path::new(s)))
}

/// `/proc/net/tcp` rows look like `0: 00000000:0336 00000000:0000 0A … uid timeout inode`.
fn listening_sockets(table: &str, port: u16) -> Vec<String> {
    let port = format!(":{port:04X}");
    table.lines().map(|l| l.split_whitespace().collect::<Vec<_>>())
        .filter(|f| f.len() > 9 && f[1].ends_with(&port) && f[3] == "0A")
        .map(|f| format!("socket:[{}]", f[9]))
        .collect()
}

fn run(program: &str, args: &[&str]) -> Result<(), String> {
    let out = Command::new(program).args(args).output().map_err(|e| format!("could not run {program}: {e}"))?;
    if out.status.success() { Ok(()) } else { Err(format!("{program}: {}", String::from_utf8_lossy(&out.stderr).trim())) }
}

/// Why a parent can't see a screen on this computer, for them to read. `needs` is `None` from versions that
/// can't say.
pub fn remote_problem(name: &str, host: Option<&str>, needs: Option<&[RemoteNeed]>) -> Option<String> {
    let Some(needs) = needs else {
        return Some(format!("{name} can't share its screen yet. Update Vesper there to see what's missing."));
    };
    let parts: Vec<_> = needs
        .iter()
        .map(|n| match n {
            RemoteNeed::GliffServer => "Gliff isn't installed",
            RemoteNeed::Sshd => "OpenSSH isn't installed or didn't start",
            RemoteNeed::Firewall => "its firewall keeps parents out",
            RemoteNeed::Other => "it needs something this Hub is too old to name",
        })
        .chain(host.is_none().then_some("it has no network address"))
        .collect();
    (!parts.is_empty()).then(|| format!("{name} can't share its screen yet: {}.", parts.join(", ")))
}

/// Why a parent can't see this child's screen on a computer that could share it, and what to do about it.
pub fn locked_password_problem(computer: &str, name: &str, username: &str) -> String {
    format!("{name}'s password on {computer} is locked or was never set, so you can't see the screen there. To set one, open a terminal on {computer} as an administrator and run: sudo passwd {username}")
}

pub fn expired_account_problem(computer: &str, name: &str, username: &str) -> String {
    format!("{name}'s account on {computer} has expired, so you can't see the screen there. To keep the account, open a terminal on {computer} as an administrator and run: sudo chage -E -1 {username}")
}

/// Whether OpenSSH refuses this account because its password is locked or was never set, and because it has expired.
pub fn refused_account(username: &str) -> (bool, bool) {
    refused_in(&fs::read_to_string("/etc/shadow").unwrap_or_default(), username, chrono::Utc::now().timestamp() / 86400)
}

/// OpenSSH on Linux takes a leading `!` for a locked account. `*` and an empty password still let keys in. The
/// eighth field is the last day, counted from 1970, that the account works.
fn refused_in(shadow: &str, username: &str, today: i64) -> (bool, bool) {
    let Some(line) = shadow.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f[0] == username) else { return (false, false) };
    let last_day = line.get(7).and_then(|day| day.parse::<i64>().ok()).filter(|day| *day >= 0);
    (line.get(1).is_some_and(|p| p.starts_with('!')), last_day.is_some_and(|day| day < today))
}

/// Validates and normalizes a human-readable guardian name/label (e.g. "Dad", "Mom", "Jordan").
/// Restricted to safe display characters so it can be embedded safely inside an OpenSSH
/// forced-command line and displayed in the child's Omarchy bar without markup or shell injection.
pub fn validate_guardian_label(raw: &str) -> Result<String, String> {
    if raw.chars().any(|c| c.is_control()) {
        return Err("guardian name/label cannot contain control characters or newlines".to_string());
    }
    let normalized: String = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if normalized.is_empty() || normalized.len() > 48 {
        return Err("guardian name/label must be 1..=48 characters".to_string());
    }
    if !normalized
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '-' | '_'))
    {
        return Err(
            "guardian name/label may contain only letters, digits, spaces, '.', '-', and '_'"
                .to_string(),
        );
    }
    Ok(normalized)
}

/// Validates an OpenSSH public key line and normalizes it to `<key-type> <base64-blob>`.
/// Rejects embedded key options, newlines, and control characters so arbitrary SSH options
/// can never be injected into `/etc/vesper/authorized_keys/<child>`.
pub fn validate_ssh_public_key(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 8192 {
        return Err("SSH public key must be 1..=8192 characters".to_string());
    }
    if trimmed.chars().any(|c| c == '\n' || c == '\r' || c.is_control()) {
        return Err("SSH public key must be a single line with no control characters".to_string());
    }
    let mut parts = trimmed.split_whitespace();
    let key_type = parts
        .next()
        .ok_or_else(|| "SSH public key is missing key type".to_string())?;
    if !ALLOWED_KEY_TYPES.contains(&key_type) {
        return Err(format!(
            "unsupported SSH key type '{key_type}' (expected ssh-ed25519, ecdsa-sha2-*, or ssh-rsa)"
        ));
    }
    let blob = parts
        .next()
        .ok_or_else(|| "SSH public key is missing base64 key data".to_string())?;
    if blob.len() < 32
        || blob.len() > 4096
        || !blob
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
    {
        return Err("SSH public key contains invalid base64 key data".to_string());
    }
    Ok(format!("{key_type} {blob}"))
}

/// Renders a root-owned OpenSSH authorized_keys file where every guardian key is forced
/// through `helper_bin` with `restrict` (no shell, PTY, or forwarding).
pub fn render_authorized_keys(keys: &[RemoteKey], helper_bin: &str) -> String {
    let mut out = String::from(
        "# Managed by vesperd for Gliff parent screen assist — do not edit manually.\n",
    );
    for key in keys {
        let Ok(label) = validate_guardian_label(&key.label) else {
            continue;
        };
        let Ok(pubkey) = validate_ssh_public_key(&key.public_key) else {
            continue;
        };
        out.push_str(&format!(
            "restrict,command=\"{helper_bin} --label '{label}'\" {pubkey}\n"
        ));
    }
    out
}

fn is_safe_username(u: &str) -> bool {
    !u.is_empty()
        && u.len() <= 64
        && u.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Synchronizes `/etc/vesper/authorized_keys/<child>` files for all enrolled children.
/// Enabled children receive `0644 root:root` forced-command key files; disabled or removed
/// children have their files removed immediately. Returns the accounts that a key no longer opens.
pub fn sync_authorized_keys_dir(
    dir: &Path,
    children: &[(String, bool)],
    keys: &[RemoteKey],
    helper_bin: &str,
) -> Result<Vec<String>, String> {
    fs::create_dir_all(dir)
        .map_err(|e| format!("failed to create {}: {e}", dir.display()))?;
    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o755));

    let rendered = render_authorized_keys(keys, helper_bin);
    let mut keep = std::collections::HashSet::new();
    let mut lost = Vec::new();

    for (username, enabled) in children {
        if !is_safe_username(username) {
            continue;
        }
        let target = dir.join(username);
        if *enabled && !keys.is_empty() {
            let before = fs::read_to_string(&target).unwrap_or_default();
            if before.lines().any(|key| !rendered.lines().any(|l| l == key)) {
                lost.push(username.clone());
            }
            let tmp = dir.join(format!(".{username}.tmp"));
            fs::write(&tmp, &rendered)
                .map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o644));
            fs::rename(&tmp, &target)
                .map_err(|e| format!("failed to install {}: {e}", target.display()))?;
            keep.insert(username.clone());
        }
    }

    // Remove stale files for unenrolled/removed users.
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            if !keep.contains(&name) {
                let _ = fs::remove_file(entry.path());
                lost.push(name);
            }
        }
    }

    Ok(lost)
}

/// Ends every open view of this account's screen. The helper then stops Gliff and tells vesperd, which takes the
/// notice off the child's bar. Returns whether there was one.
pub fn end_views(uid: u32, processes: &dyn ProcessProvider) -> bool {
    let is_helper = |pid: &u32| {
        let args = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        args.split(|b| *b == 0).any(|arg| arg.ends_with(b"/vesper-remote-gliff"))
    };
    let views: Vec<u32> = processes.list_pids(uid).into_iter().filter(is_helper).collect();
    for pid in &views {
        if let Err(e) = processes.terminate_pid(*pid, false) {
            tracing::warn!("could not end a view of the screen of user {uid}: {e}");
        }
    }
    !views.is_empty()
}

fn binary_exists(name: &str) -> bool {
    for dir in ["/usr/bin", "/usr/local/bin", "/bin"] {
        let p = Path::new(dir).join(name);
        if p.is_file() {
            return true;
        }
    }
    Command::new("which")
        .arg(name)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn sshd_is_active() -> bool {
    for unit in ["sshd.service", "ssh.service", "sshd.socket", "ssh.socket"] {
        if Command::new("systemctl")
            .args(["is-active", "--quiet", unit])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
        {
            return true;
        }
    }
    false
}

pub fn probe_remote_environment() -> RemoteEnvProbe {
    RemoteEnvProbe {
        gliff_server_installed: binary_exists("gliff-server"),
        gliff_client_installed: binary_exists("gliff"),
        sshd_active: sshd_is_active(),
        sshd_config_installed: Path::new(SSHD_REMOTE_CONF_PATH).is_file(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn validates_guardian_labels_and_rejects_shell_chars() {
        assert_eq!(validate_guardian_label("  Dad  ").unwrap(), "Dad");
        assert_eq!(
            validate_guardian_label("Mom   Laptop").unwrap(),
            "Mom Laptop"
        );
        assert!(validate_guardian_label("").is_err());
        assert!(validate_guardian_label("Dad' && rm -rf /").is_err());
        assert!(validate_guardian_label("Dad\"$(id)").is_err());
        assert!(validate_guardian_label("Dad\nEvil").is_err());
    }

    #[test]
    fn validates_ssh_keys_and_strips_untrusted_comments() {
        let raw = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockTestKeyForVesperUnitTests0000000000001 dad@desktop";
        let norm = validate_ssh_public_key(raw).unwrap();
        assert_eq!(
            norm,
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockTestKeyForVesperUnitTests0000000000001"
        );
        // Rejects embedded SSH options before the key type
        assert!(validate_ssh_public_key("command=\"/bin/sh\" ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockTestKeyForVesperUnitTests0000000000001").is_err());
        assert!(validate_ssh_public_key("ssh-ed25519 short").is_err());
        assert!(validate_ssh_public_key("ssh-ed25519 AAAA\nssh-ed25519 BBBB").is_err());
    }

    #[test]
    fn syncs_and_cleans_authorized_keys_files() {
        let dir = tempfile::tempdir().unwrap();
        let keys = vec![RemoteKey {
            id: "k1".to_string(),
            label: "Dad".to_string(),
            public_key: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockTestKeyForVesperUnitTests0000000000001".to_string(),
            created_at: Utc::now(),
        }];
        let bin = tempfile::tempdir().unwrap();
        let helper = remote_gliff_helper(&bin.path().join("vesperd"));
        assert_eq!(helper, "/usr/bin/vesper-remote-gliff");
        fs::write(bin.path().join("vesper-remote-gliff"), "").unwrap();
        assert_eq!(remote_gliff_helper(&bin.path().join("vesperd")), bin.path().join("vesper-remote-gliff").display().to_string());

        sync_authorized_keys_dir(
            dir.path(),
            &[("alex".to_string(), true), ("sam".to_string(), false)],
            &keys,
            &helper,
        )
        .unwrap();

        let alex = fs::read_to_string(dir.path().join("alex")).unwrap();
        assert!(alex.contains("restrict,command=\"/usr/bin/vesper-remote-gliff --label 'Dad'\" ssh-ed25519 "));
        assert!(!dir.path().join("sam").exists());

        // Access that goes away also ends open views; a key that is added doesn't.
        let sync = |alex: bool, keys: &[RemoteKey]| sync_authorized_keys_dir(dir.path(), &[("alex".to_string(), alex)], keys, &helper).unwrap();
        let mom = RemoteKey { id: "k2".into(), label: "Mom".into(), ..keys[0].clone() };
        let both = [keys[0].clone(), mom];
        assert!(sync(true, &both).is_empty() && sync(true, &both).is_empty());
        assert_eq!(sync(true, &keys), ["alex"], "Mom's key is gone");
        assert_eq!(sync(false, &keys), ["alex"]);
        assert!(!dir.path().join("alex").exists());
        assert!(sync(false, &keys).is_empty());
    }

    #[test]
    fn the_screen_service_lets_in_only_children_with_assist_on() {
        let config = screen_config(Path::new("/var/lib/vesper/remote"), Path::new("/etc/vesper/authorized_keys"), "/usr/bin/vesper-remote-gliff", &["alex".into(), "maya".into()]);
        for line in ["Port 822", "AllowUsers alex maya", "ForceCommand /usr/bin/vesper-remote-gliff --from-key", "UsePAM no", "PermitRootLogin no", "DisableForwarding yes", "StrictModes yes", "PasswordAuthentication no"] {
            assert!(config.lines().any(|l| l == line), "{line}\n{config}");
        }
        assert!(!config.contains("Subsystem"));
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
            0: 00000000:0336 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 4711 1 0\n\
            1: 0100007F:0336 0100007F:D2F0 01 00000000:00000000 00:00000000 00000000     0        0 4712 1 0\n\
            2: 00000000:0016 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 4713 1 0\n";
        assert_eq!(listening_sockets(table, 822), ["socket:[4711]"]);
    }

    #[test]
    fn a_locked_password_and_a_past_expiry_date_are_what_openssh_refuses() {
        let shadow = "alex:!$y$j9T$x:20000:0:99999:7:::\nalexa:$y$j9T$x:20000::::::\nmaya:!:20000::::::\nleo:*:20000::::::\nsam::20000::::::\n";
        let locked: Vec<_> = ["alex", "alexa", "maya", "leo", "sam", "nobody"].into_iter().filter(|u| refused_in(shadow, u, 20_500).0).collect();
        assert_eq!(locked, ["alex", "maya"]);
        // The seventh field, days after the password ages out, is another setting.
        let shadow = "alex:x:20000:0:99999:7::20499:\nalexa:x:20000:0:99999:7::20500:\nmaya:x:20000:0:99999:7:1::\nleo:x:20000:0:99999:7::-1:\nsam:!:20000:0:99999:7::0:\n";
        let expired: Vec<_> = ["alex", "alexa", "maya", "leo", "sam", "nobody"].into_iter().filter(|u| refused_in(shadow, u, 20_500).1).collect();
        assert_eq!(expired, ["alex", "sam"], "an account still works on its last day");
    }

    #[test]
    fn ends_only_open_views() {
        // SAFETY: `getuid` has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        let processes = crate::apps::ProcfsProvider { dry_run: false };
        let start = |name: &str| Command::new("sh").args(["-c", "sleep 60; :", name]).spawn().unwrap();
        let (mut view, mut other) = (start("/opt/test/vesper-remote-gliff"), start("/opt/test/something-else"));
        assert!(end_views(uid, &processes));
        assert!(!view.wait().unwrap().success());
        assert!(other.try_wait().unwrap().is_none());
        assert!(!end_views(uid, &processes));
        other.kill().unwrap();
        other.wait().unwrap();
    }
}
