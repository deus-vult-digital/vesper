use vesper_common::protocol::Event;
use serde::{Deserialize, Serialize};
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::broadcast::error::RecvError;
use tracing::{debug, warn};

use crate::state::DaemonState;

/// Optional outbound phone notification settings (ntfy or generic HTTPS webhook).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationConfig {
    /// Outbound HTTPS/HTTP webhook or ntfy topic URL (e.g. `https://ntfy.example.ts.net/vesper`).
    pub webhook_url: String,
    /// Optional clickable PWA URL attached to notifications (e.g. `https://host.tailnet.ts.net:8443`).
    pub pwa_url: String,
    /// Send notifications for kid time/app requests.
    #[serde(default = "default_true")]
    pub on_requests: bool,
    /// Send notifications for severe security alerts (e.g. 3 failed PIN attempts).
    #[serde(default = "default_true")]
    pub on_security_alerts: bool,
    /// Send an automated weekly 7-day family screen-time summary every Sunday evening.
    #[serde(default)]
    pub weekly_digest: bool,
}

fn default_true() -> bool {
    true
}

pub fn validate_notification_config(cfg: &NotificationConfig) -> Result<(), String> {
    let url = cfg.webhook_url.trim();
    if !url.is_empty() {
        if url.len() > 512 {
            return Err("webhook_url exceeds 512 characters".to_string());
        }
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err("webhook_url must start with https:// or http://".to_string());
        }
        if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err("webhook_url cannot contain whitespace or control characters".to_string());
        }
    }
    let pwa = cfg.pwa_url.trim();
    if !pwa.is_empty() {
        if pwa.len() > 256 || !(pwa.starts_with("https://") || pwa.starts_with("http://")) {
            return Err("pwa_url must be a valid http(s):// URL".to_string());
        }
        if pwa.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err("pwa_url cannot contain whitespace or control characters".to_string());
        }
    }
    Ok(())
}

/// Spawns a background task that listens to daemon events and dispatches phone alerts.
pub fn spawn_notification_dispatcher(state: Arc<DaemonState>) {
    let state_digest = Arc::clone(&state);
    tokio::spawn(async move {
        let mut rx = state.subscribe();
        loop {
            match rx.recv().await {
                Ok(evt) => {
                    let cfg = state.get_notification_config();
                    if cfg.webhook_url.trim().is_empty() {
                        continue;
                    }
                    match evt {
                        Event::RequestCreated { request } if cfg.on_requests => {
                            let title = format!("Vesper: {} asked for time", request.username);
                            let note_part = request
                                .note
                                .as_deref()
                                .filter(|s| !s.is_empty())
                                .map(|n| format!(" — \"{n}\""))
                                .unwrap_or_default();
                            let body = format!(
                                "{} requested +{}m ({:?}){}",
                                request.username, request.requested_mins, request.kind, note_part
                            );
                            if let Err(e) =
                                post_notification(&cfg, &title, &body, "high").await
                            {
                                warn!("outbound notification failed: {e}");
                            }
                        }
                        Event::SecurityAlert { message, .. } if cfg.on_security_alerts => {
                            if let Err(e) =
                                post_notification(&cfg, "Vesper Security Alert", &message, "urgent")
                                    .await
                            {
                                warn!("outbound security alert failed: {e}");
                            }
                        }
                        _ => {}
                    }
                }
                Err(RecvError::Lagged(n)) => debug!(skipped = n, "notification dispatcher lagged"),
                Err(RecvError::Closed) => break,
            }
        }
    });

    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(30 * 60));
        loop {
            ticker.tick().await;
            maybe_send_scheduled_weekly_digest(&state_digest).await;
        }
    });
}

pub fn build_weekly_digest_text(state: &DaemonState) -> String {
    let store = state.lock_store();
    let children = store.list_children().unwrap_or_default();
    if children.is_empty() {
        return "No enrolled children yet.".to_string();
    }
    let mut lines = vec!["7-Day Family Screen Time Summary:".to_string()];
    for child in &children {
        if let Ok(rep) = store.usage_report(child, 7) {
            let total_mins = rep.total_active_secs / 60;
            let hrs = total_mins / 60;
            let rem = total_mins % 60;
            let avg = total_mins / 7;
            lines.push(format!(
                "- {} ({}): {}h {}m total (~{}m/day)",
                child.display_name, child.username, hrs, rem, avg
            ));
        }
    }
    lines.join("\n")
}

pub async fn dispatch_weekly_digest(state: &DaemonState) -> Result<(), String> {
    let cfg = state.get_notification_config();
    validate_notification_config(&cfg)?;
    if cfg.webhook_url.trim().is_empty() {
        return Err("webhook_url is not configured".to_string());
    }
    let body = build_weekly_digest_text(state);
    post_notification(&cfg, "Vesper Weekly Family Summary", &body, "default").await
}

async fn maybe_send_scheduled_weekly_digest(state: &DaemonState) {
    use chrono::{Datelike, Local, Timelike, Weekday};
    let cfg = state.get_notification_config();
    if !cfg.weekly_digest || cfg.webhook_url.trim().is_empty() {
        return;
    }
    let now = Local::now();
    if now.weekday() != Weekday::Sun || now.hour() < 18 {
        return;
    }
    let iso_week = format!("{}-W{:02}", now.iso_week().year(), now.iso_week().week());
    let already_sent = {
        let store = state.lock_store();
        store
            .get_setting("last_weekly_digest_week")
            .ok()
            .flatten()
            .as_deref()
            == Some(iso_week.as_str())
    };
    if already_sent {
        return;
    }
    match dispatch_weekly_digest(state).await {
        Ok(()) => {
            let store = state.lock_store();
            let _ = store.set_setting("last_weekly_digest_week", &iso_week);
        }
        Err(e) => warn!("scheduled weekly digest failed: {e}"),
    }
}

pub async fn dispatch_test_notification(cfg: &NotificationConfig) -> Result<(), String> {
    validate_notification_config(cfg)?;
    if cfg.webhook_url.trim().is_empty() {
        return Err("webhook_url is not configured".to_string());
    }
    post_notification(
        cfg,
        "Vesper Test Notification",
        "Phone approvals and alerts are connected.",
        "default",
    )
    .await
}

async fn post_notification(
    cfg: &NotificationConfig,
    title: &str,
    body: &str,
    priority: &str,
) -> Result<(), String> {
    let url = cfg.webhook_url.trim();
    let mut cmd = Command::new("curl");
    cmd.args([
        "-fsS",
        "--max-time",
        "5",
        "-X",
        "POST",
        "-H",
        &format!("Title: {}", sanitize_header(title)),
        "-H",
        &format!("Priority: {}", sanitize_header(priority)),
        "-H",
        "Content-Type: text/plain; charset=utf-8",
        "--data-binary",
        "@-",
    ]);
    if !cfg.pwa_url.trim().is_empty() {
        cmd.args(["-H", &format!("Click: {}", sanitize_header(&cfg.pwa_url))]);
    }
    cmd.arg("--").arg(url);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to launch curl for notification: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(body.as_bytes()).await;
    }
    let output = child
        .wait_with_output()
        .await
        .map_err(|e| format!("notification wait error: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "webhook returned error: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn sanitize_header(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .take(180)
        .collect::<String>()
}
