use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use vesper_common::protocol::{RemoteKey, RemoteNeed};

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
    /// What is missing here before a parent can connect to `host`. Tailscale lets its own traffic past the
    /// firewall, so the firewall only matters when `host` is the home network address.
    pub fn needs(&self, host: Option<&str>, lan_ip: Option<&str>) -> Vec<RemoteNeed> {
        let at_home = host.is_none() || host == lan_ip;
        [
            (!self.gliff_server_installed, RemoteNeed::GliffServer),
            (!self.sshd_active, RemoteNeed::Sshd),
            (!self.sshd_config_installed, RemoteNeed::SshdConfig),
            (at_home && crate::firewall::blocks_ssh(&lan_ip.map(ToOwned::to_owned).into_iter().collect::<Vec<_>>()), RemoteNeed::Firewall),
        ]
        .into_iter()
        .filter_map(|(missing, need)| missing.then_some(need))
        .collect()
    }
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
            RemoteNeed::Sshd => "SSH is off",
            RemoteNeed::SshdConfig => "Vesper's SSH settings are missing",
            RemoteNeed::Firewall => "its firewall keeps SSH out",
            RemoteNeed::Other => "it needs something this Hub is too old to name",
        })
        .chain(host.is_none().then_some("it has no network address"))
        .collect();
    (!parts.is_empty()).then(|| format!("{name} can't share its screen yet: {}.", parts.join(", ")))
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
