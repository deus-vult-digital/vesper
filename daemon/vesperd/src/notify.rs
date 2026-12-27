use chrono::NaiveTime;
use vesper_common::protocol::{Event, RequestKind, TimeRequest};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast::error::RecvError;
use tracing::{debug, warn};

use vesper_common::http_client::http_post_text;
use crate::phone_alerts::{self, Alert};
use crate::state::DaemonState;

/// Optional outbound phone notification settings (ntfy or generic HTTPS webhook).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Optional local quiet-hours start (`HH:MM`) during which non-urgent request pushes are muted.
    #[serde(default)]
    pub quiet_start: Option<String>,
    /// Optional local quiet-hours end (`HH:MM`) during which non-urgent request pushes are muted.
    #[serde(default)]
    pub quiet_end: Option<String>,
    /// Minimum minutes between request push alerts for the same child (0 = instant).
    #[serde(default)]
    pub min_request_interval_mins: u32,
}

/// What applies until a parent saves this form.
impl Default for NotificationConfig {
    fn default() -> Self {
        Self {
            webhook_url: String::new(),
            pwa_url: String::new(),
            on_requests: true,
            on_security_alerts: true,
            weekly_digest: false,
            quiet_start: None,
            quiet_end: None,
            min_request_interval_mins: 0,
        }
    }
}

fn default_true() -> bool {
    true
}

fn parse_hhmm(raw: &str) -> Result<NaiveTime, String> {
    NaiveTime::parse_from_str(raw.trim(), "%H:%M")
        .map_err(|_| format!("invalid time '{raw}' (expected HH:MM)"))
}

pub fn is_in_quiet_hours(cfg: &NotificationConfig, now: NaiveTime) -> bool {
    let (Some(start_s), Some(end_s)) = (
        cfg.quiet_start.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        cfg.quiet_end.as_deref().map(str::trim).filter(|s| !s.is_empty()),
    ) else {
        return false;
    };
    let (Ok(start), Ok(end)) = (parse_hhmm(start_s), parse_hhmm(end_s)) else {
        return false;
    };
    if start == end {
        return false;
    }
    if start < end {
        now >= start && now < end
    } else {
        // Overnight span (e.g., 21:30 -> 07:00).
        now >= start || now < end
    }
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
    let qs = cfg.quiet_start.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let qe = cfg.quiet_end.as_deref().map(str::trim).filter(|s| !s.is_empty());
    match (qs, qe) {
        (Some(s), Some(e)) => {
            parse_hhmm(s)?;
            parse_hhmm(e)?;
        }
        (None, None) => {}
        _ => return Err("both quiet_start and quiet_end must be set (or both empty)".to_string()),
    }
    if cfg.min_request_interval_mins > 120 {
        return Err("min_request_interval_mins must be between 0 and 120".to_string());
    }
    Ok(())
}

/// Spawns a background task that listens to daemon events and dispatches phone alerts.
pub fn spawn_notification_dispatcher(state: Arc<DaemonState>) {
    let state_digest = Arc::clone(&state);
    tokio::spawn(async move {
        let mut rx = state.subscribe_alerts();
        let mut last_req_push: HashMap<String, Instant> = HashMap::new();
        // Each alert is sent in its own task, so a slow alert service doesn't hold up the next one.
        loop {
            match rx.recv().await {
                Ok(evt) => {
                    let cfg = state.get_notification_config();
                    if !has_destination(&state, &cfg) {
                        continue;
                    }
                    match evt {
                        Event::RequestCreated { request } if cfg.on_requests => {
                            if is_in_quiet_hours(&cfg, chrono::Local::now().time()) {
                                debug!(username = %request.username, "muted request push during quiet hours");
                                continue;
                            }
                            if cfg.min_request_interval_mins > 0 {
                                let cooldown = Duration::from_secs(u64::from(cfg.min_request_interval_mins) * 60);
                                let key = request.username.to_lowercase();
                                if let Some(prev) = last_req_push.get(&key)
                                    && prev.elapsed() < cooldown
                                {
                                    debug!(username = %request.username, "skipped request push within cooldown");
                                    continue;
                                }
                                last_req_push.insert(key, Instant::now());
                            }
                            let display_name = state
                                .lock_store()
                                .get_child_by_username(&request.username)
                                .ok()
                                .flatten()
                                .map(|c| c.display_name)
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or_else(|| request.username.clone());
                            let target_override = request
                                .target
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(|t| state.resolve_target_label(Some(request.child_uid), t));
                            let (title, body) = format_request_notification_with_target(
                                &display_name,
                                &request,
                                target_override.as_deref(),
                            );
                            let state = Arc::clone(&state);
                            tokio::spawn(async move {
                                // A phone's lock screen shows what was asked for, but not the child's own words.
                                let for_app = format!("For {} minutes. Tap to answer.", request.requested_mins);
                                let phone = Alert {
                                    title: title.trim_start_matches("Vesper: "),
                                    body: if request.kind == RequestKind::UnlockApp { &for_app } else { "Tap to answer." },
                                    route: "requests",
                                };
                                if let Err(e) = deliver(&state, &cfg, &title, &body, "high", &phone).await {
                                    warn!("outbound notification failed: {e}");
                                }
                            });
                        }
                        Event::SecurityAlert { message, .. } if cfg.on_security_alerts => {
                            let state = Arc::clone(&state);
                            tokio::spawn(async move {
                                let phone = Alert { title: "Security Alert", body: &message, route: "activity/all/security" };
                                if let Err(e) = deliver(&state, &cfg, "Vesper Security Alert", &message, "urgent", &phone).await {
                                    warn!("outbound security alert failed: {e}");
                                }
                            });
                        }
                        _ => {}
                    }
                }
                Err(RecvError::Lagged(n)) => warn!(skipped = n, "too many alerts at once; some were not sent"),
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
        if let Ok(rep) = store.usage_report_for_device(child, 7, Some(&state.sync.device_id)) {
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
    if !has_destination(state, &cfg) {
        return Err(NOWHERE.to_string());
    }
    let body = build_weekly_digest_text(state);
    let phone = Alert { title: "Weekly Family Summary", body: "This week's screen time is ready. Tap to see it.", route: "activity" };
    deliver(state, &cfg, "Vesper Weekly Family Summary", &body, "default", &phone).await
}

async fn maybe_send_scheduled_weekly_digest(state: &DaemonState) {
    use chrono::{Datelike, Local, Timelike, Weekday};
    let cfg = state.get_notification_config();
    if !cfg.weekly_digest || !has_destination(state, &cfg) {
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

pub async fn dispatch_test_notification(state: &DaemonState) -> Result<(), String> {
    let cfg = state.get_notification_config();
    validate_notification_config(&cfg)?;
    if !has_destination(state, &cfg) {
        return Err(NOWHERE.to_string());
    }
    let body = "Phone approvals and alerts are connected.";
    let phone = Alert { title: "Test Alert", body, route: "settings/alerts" };
    deliver(state, &cfg, "Vesper Test Notification", body, "default", &phone).await
}

const NOWHERE: &str = "alerts are not turned on for any phone or alert service";

fn has_destination(state: &DaemonState, cfg: &NotificationConfig) -> bool {
    !cfg.webhook_url.trim().is_empty() || phone_alerts::any(state)
}

/// Sends to the family's alert service, if they set one up, and to parents' phones. One failing doesn't stop the other.
async fn deliver(state: &DaemonState, cfg: &NotificationConfig, title: &str, body: &str, priority: &str, phone: &Alert<'_>) -> Result<(), String> {
    let service = async {
        if cfg.webhook_url.trim().is_empty() { Ok(()) } else { post_notification(cfg, title, body, priority, Some(phone.route)).await }
    };
    let (service, phones) = tokio::join!(service, phone_alerts::send(state, phone));
    match (service, phones) {
        (Err(a), Err(b)) => Err(format!("{a}; {b}")),
        (a, b) => a.and(b),
    }
}

async fn post_notification(
    cfg: &NotificationConfig,
    title: &str,
    body: &str,
    priority: &str,
    deep_route: Option<&str>,
) -> Result<(), String> {
    let mut headers = vec![
        ("Title", sanitize_header(title)),
        ("Priority", sanitize_header(priority)),
        ("Content-Type", "text/plain; charset=utf-8".to_string()),
    ];
    let base_pwa = cfg.pwa_url.trim();
    if !base_pwa.is_empty() {
        let click_url = match deep_route {
            Some(r) if !r.is_empty() => format!("{}#{}", base_pwa.split('#').next().unwrap_or(base_pwa), r.trim_start_matches('#')),
            _ => base_pwa.to_string(),
        };
        headers.push(("Click", sanitize_header(&click_url)));
    }
    http_post_text(cfg.webhook_url.trim(), 5, &headers, body)
        .await
        .map_err(|e| format!("webhook returned error: {e}"))
}

/// Formats a raw request/grant target (e.g. `category:games`, `flatpak:org.vinegarhq.Sober`,
/// `bin:steam`, `steam:413150`) into a parent-readable app or category label.
pub fn format_request_target(raw: &str) -> String {
    let t = raw.trim();
    if let Some(cat) = t.strip_prefix("category:").or_else(|| t.strip_prefix("CATEGORY:")) {
        return match cat.trim().to_ascii_lowercase().as_str() {
            "games" => "All Games".to_string(),
            vesper_common::protocol::FUN_TIME => "Fun time".to_string(),
            "chat" => "Chat & Social Apps".to_string(),
            "browsers" => "Web Browsers".to_string(),
            "terminals" => "Terminals".to_string(),
            other if !other.is_empty() => title_case_token(other),
            _ => "Apps".to_string(),
        };
    }
    if let Some(fp) = t.strip_prefix("flatpak:") {
        let clean = fp.trim();
        if !clean.is_empty() {
            return crate::apps::friendly_flatpak_fallback(clean);
        }
    }
    if let Some(bin) = t.strip_prefix("bin:") {
        let clean = bin.trim();
        if !clean.is_empty() {
            return crate::apps::friendly_binary_label(clean)
                .unwrap_or_else(|| title_case_token(clean));
        }
    }
    if let Some(dt) = t.strip_prefix("desktop:") {
        let clean = dt.trim().trim_end_matches(".desktop");
        if let Some(label) = crate::apps::friendly_binary_label(clean) {
            return label;
        }
        let tail = clean.rsplit('.').next().unwrap_or(clean);
        if let Some(label) = crate::apps::friendly_binary_label(tail) {
            return label;
        }
        if !tail.is_empty() {
            return title_case_token(tail);
        }
    }
    if let Some(sid) = t.strip_prefix("steam:") {
        let clean = sid.trim();
        if !clean.is_empty() {
            return format!("Steam Game #{clean}");
        }
    }
    t.to_string()
}

fn title_case_token(s: &str) -> String {
    s.split(['-', '_', ' '])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
pub fn format_request_notification(display_name: &str, request: &TimeRequest) -> (String, String) {
    format_request_notification_with_target(display_name, request, None)
}

pub fn format_request_notification_with_target(
    display_name: &str,
    request: &TimeRequest,
    resolved_target_label: Option<&str>,
) -> (String, String) {
    let name = if display_name.trim().is_empty() {
        request.username.as_str()
    } else {
        display_name.trim()
    };
    let mins = request.requested_mins;
    let note_part = request
        .note
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|n| format!(" — \"{n}\""))
        .unwrap_or_default();
    match request.kind {
        RequestKind::MoreTime => (
            format!("Vesper: {name} asked for +{mins}m"),
            format!("{name} requested +{mins}m of screen time{note_part}"),
        ),
        RequestKind::DowntimeBypass => (
            format!("Vesper: {name} asked for +{mins}m bedtime bypass"),
            format!("{name} requested +{mins}m past bedtime/downtime{note_part}"),
        ),
        RequestKind::UnlockApp => {
            if let Some(target) = request.target.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let label = resolved_target_label
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| format_request_target(target));
                (
                    format!("Vesper: {name} asked to unlock {label}"),
                    format!("{name} requested +{mins}m for {label}{note_part}"),
                )
            } else {
                (
                    format!("Vesper: {name} asked to unlock an app"),
                    format!("{name} requested +{mins}m to unlock an app{note_part}"),
                )
            }
        }
    }
}

fn sanitize_header(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .take(180)
        .collect::<String>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use vesper_common::protocol::RequestStatus;

    fn sample_req(kind: RequestKind, target: Option<&str>, note: Option<&str>) -> TimeRequest {
        TimeRequest {
            id: "req-1".into(),
            child_uid: 1001,
            username: "maya".into(),
            kind,
            target: target.map(ToOwned::to_owned),
            requested_mins: 20,
            note: note.map(ToOwned::to_owned),
            status: RequestStatus::Pending,
            created_at: Utc::now(),
            resolved_at: None,
            resolved_by: None,
        }
    }

    #[test]
    fn request_notifications_use_display_name_and_plain_english() {
        let (t1, b1) = format_request_notification("Maya", &sample_req(RequestKind::MoreTime, None, Some("Finishing homework")));
        assert_eq!(t1, "Vesper: Maya asked for +20m");
        assert_eq!(b1, "Maya requested +20m of screen time — \"Finishing homework\"");
        assert!(!b1.contains("MoreTime"));

        let (t2, b2) = format_request_notification("Maya", &sample_req(RequestKind::DowntimeBypass, None, None));
        assert_eq!(t2, "Vesper: Maya asked for +20m bedtime bypass");
        assert_eq!(b2, "Maya requested +20m past bedtime/downtime");

        let (t3, b3) = format_request_notification("Maya", &sample_req(RequestKind::UnlockApp, Some("Minecraft"), None));
        assert_eq!(t3, "Vesper: Maya asked to unlock Minecraft");
        assert_eq!(b3, "Maya requested +20m for Minecraft");

        let (t4, b4) = format_request_notification(
            "Maya",
            &sample_req(RequestKind::UnlockApp, Some("category:games"), Some("Finished chores")),
        );
        assert_eq!(t4, "Vesper: Maya asked to unlock All Games");
        assert_eq!(b4, "Maya requested +20m for All Games — \"Finished chores\"");

        let (t5, _) = format_request_notification(
            "Maya",
            &sample_req(RequestKind::UnlockApp, Some("flatpak:org.vinegarhq.Sober"), None),
        );
        assert_eq!(t5, "Vesper: Maya asked to unlock Sober");
    }

    #[test]
    fn quiet_hours_handles_overnight_and_validation() {
        let mut cfg = NotificationConfig {
            webhook_url: "https://ntfy.example.ts.net/vesper".into(),
            pwa_url: "https://hub.example.ts.net:8443".into(),
            on_requests: true,
            on_security_alerts: true,
            weekly_digest: false,
            quiet_start: Some("21:30".into()),
            quiet_end: Some("07:00".into()),
            min_request_interval_mins: 5,
        };
        assert!(validate_notification_config(&cfg).is_ok());
        assert!(is_in_quiet_hours(&cfg, NaiveTime::from_hms_opt(22, 15, 0).unwrap()));
        assert!(is_in_quiet_hours(&cfg, NaiveTime::from_hms_opt(6, 59, 0).unwrap()));
        assert!(!is_in_quiet_hours(&cfg, NaiveTime::from_hms_opt(7, 0, 0).unwrap()));
        assert!(!is_in_quiet_hours(&cfg, NaiveTime::from_hms_opt(15, 30, 0).unwrap()));

        // Partial quiet hours rejected
        cfg.quiet_end = None;
        assert!(validate_notification_config(&cfg).is_err());

        // Excessive cooldown rejected
        cfg.quiet_start = None;
        cfg.min_request_interval_mins = 180;
        assert!(validate_notification_config(&cfg).is_err());
    }

    /// Alerts arrive while the alert service is slow and other things happen.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_security_alert_gets_through_while_an_earlier_one_is_still_sending() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let state = Arc::new(DaemonState::new(vesper_common::db::Store::open_in_memory().unwrap(), 0, 60));
        let service = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cfg = NotificationConfig { webhook_url: format!("http://{}/family", service.local_addr().unwrap()), ..Default::default() };
        state.set_notification_config(&cfg, "pat").unwrap();
        let (got, mut posts) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((mut conn, _)) = service.accept().await {
                let got = got.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0; 4096];
                    let n = conn.read(&mut buf).await.unwrap_or(0);
                    let _ = got.send(String::from_utf8_lossy(&buf[..n]).to_string());
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    let _ = conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await;
                });
            }
        });
        spawn_notification_dispatcher(Arc::clone(&state));
        tokio::time::sleep(Duration::from_millis(200)).await;
        state.emit_event(Event::RequestCreated { request: sample_req(RequestKind::MoreTime, None, None) });
        assert!(posts.recv().await.unwrap().contains("asked for"));
        state.emit_event(Event::SecurityAlert { child_uid: None, severity: vesper_common::protocol::AuditSeverity::Severe, action: "web_pin_failed".into(), message: "wrong PINs".into() });
        for _ in 0..300 {
            state.emit_event(Event::UnclaimedDevicesChanged { count: 1 });
        }
        let alert = tokio::time::timeout(Duration::from_secs(5), posts.recv()).await.expect("the security alert was dropped").unwrap();
        assert!(alert.contains("Security Alert"), "{alert}");
    }
}
