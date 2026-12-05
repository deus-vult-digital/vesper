use serde::Deserialize;
use std::collections::HashMap;
use std::process::Command;
use tracing::{debug, warn};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: String,
    pub uid: u32,
    pub username: String,
    pub active: bool,
    pub locked: bool,
    pub idle: bool,
}

pub trait SessionProvider: Send + Sync {
    fn list_sessions(&self) -> Vec<SessionInfo>;
    fn lock_session(&self, session_id: &str) -> Result<(), String>;
}

/// Real systemd-logind provider using `loginctl` with argv-only invocations.
pub struct LogindProvider {
    pub dry_run: bool,
}

#[derive(Debug, Deserialize)]
struct LoginctlListEntry {
    session: String,
    uid: u32,
    user: String,
}

impl SessionProvider for LogindProvider {
    fn list_sessions(&self) -> Vec<SessionInfo> {
        let output = match Command::new("loginctl")
            .args(["list-sessions", "--json=short"])
            .output()
        {
            Ok(o) if o.status.success() => o.stdout,
            Ok(o) => {
                debug!(
                    "loginctl list-sessions failed: {}",
                    String::from_utf8_lossy(&o.stderr)
                );
                return Vec::new();
            }
            Err(e) => {
                debug!("loginctl unavailable: {e}");
                return Vec::new();
            }
        };

        let entries: Vec<LoginctlListEntry> = match serde_json::from_slice(&output) {
            Ok(v) => v,
            Err(e) => {
                warn!("failed to parse loginctl list-sessions JSON: {e}");
                return Vec::new();
            }
        };

        let mut sessions = Vec::with_capacity(entries.len());
        for entry in entries {
            if let Some(props) = show_session_props(&entry.session) {
                let state = props.get("State").map(String::as_str).unwrap_or("");
                let active_prop = props.get("Active").map(String::as_str).unwrap_or("no");
                let locked_prop = props.get("LockedHint").map(String::as_str).unwrap_or("no");
                let idle_prop = props.get("IdleHint").map(String::as_str).unwrap_or("no");
                let session_type = props.get("Type").map(String::as_str).unwrap_or("");

                // Track graphical and tty interactive sessions; ignore background user managers.
                if matches!(session_type, "wayland" | "x11" | "tty") {
                    sessions.push(SessionInfo {
                        id: entry.session,
                        uid: entry.uid,
                        username: entry.user,
                        active: active_prop == "yes" || state == "active",
                        locked: locked_prop == "yes",
                        idle: idle_prop == "yes",
                    });
                }
            }
        }
        sessions
    }

    fn lock_session(&self, session_id: &str) -> Result<(), String> {
        if self.dry_run {
            warn!("dry-run: would lock session {session_id}");
            return Ok(());
        }
        let status = Command::new("loginctl")
            .args(["lock-session", session_id])
            .status()
            .map_err(|e| format!("failed to run loginctl lock-session: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!(
                "loginctl lock-session {session_id} exited with {status}"
            ))
        }
    }
}

fn show_session_props(session_id: &str) -> Option<HashMap<String, String>> {
    let output = Command::new("loginctl")
        .args([
            "show-session",
            session_id,
            "-p",
            "Active",
            "-p",
            "State",
            "-p",
            "LockedHint",
            "-p",
            "IdleHint",
            "-p",
            "Type",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut map = HashMap::new();
    for line in text.lines() {
        if let Some((k, v)) = line.split_once('=') {
            map.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    Some(map)
}
