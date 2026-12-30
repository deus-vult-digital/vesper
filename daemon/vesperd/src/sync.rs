use chrono::{DateTime, Datelike, Local, Utc};
use vesper_common::protocol::{
    AppMatchType, AppUsageDay, AuditSeverity, FUN_TIME, FUN_TIME_KEY, ChildAppSyncUsage, ChildPolicyBundle, ChildSyncUsage, ChildWebSyncUsage,
    ChildWebSyncVisit, DeviceMaintStatus, DevicePlatform, Event, Grant, GrantKind, HubAnswer, HubMovedTo, MaintJobStatus, RequestStatus,
    SpokePinUnlock, SyncHeartbeatRequest, SyncHeartbeatResponse, SyncRole, SyncWaitReply, TrustedHub,
    SyncedRequestResolution, WebDomainUsageDay, WebRuleAction, is_newer_semver, plain_version,
};
use vesper_common::{MAX_GRANT_MINUTES, MAX_TEXT_LEN};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tracing::{debug, info, warn};
use vesper_common::auth::uid_for_username;

use crate::local_ai::{check_local_ai_if_due, sanitize_label};
use crate::login_gate;
use crate::maint::{describe_job_action, probe_local_maint_status};
use crate::remote::probe_remote_environment;
use crate::setup::discover_spoke_accounts;
use crate::state::{DaemonState, end_of_local_day_utc};

#[derive(Debug, Clone)]
pub struct SyncConfig {
    pub role: SyncRole,
    pub device_id: String,
    pub device_name: String,
    pub hub_url: Option<String>,
    pub sync_token: Option<String>,
    pub interval_secs: u64,
}

impl Default for SyncConfig {
    fn default() -> Self {
        let host = hostname();
        Self {
            role: SyncRole::Standalone,
            device_id: host.clone(),
            device_name: host,
            hub_url: None,
            sync_token: None,
            interval_secs: 30,
        }
    }
}

pub fn load_sync_token(path: &Path) -> Result<String, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("failed to read sync token {}: {e}", path.display()))?;
    let trimmed = raw.trim().to_string();
    if trimmed.len() < 16 {
        return Err("sync token must be at least 16 characters".to_string());
    }
    Ok(trimmed)
}

/// Constant-time string comparison for Bearer sync tokens.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn hostname() -> String {
    fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "omarchy-host".to_string())
}

fn is_pin_unlock_relevant(u: &SpokePinUnlock, now: DateTime<Utc>) -> bool {
    u.grants.iter().any(|g| g.expires_at > now)
        || u.cleared_manual_lock_until.is_some_and(|until| until > now)
}

/// Processes a spoke's heartbeat on the Hub: stores spoke device metadata,
/// merges spoke usage and pending requests, and returns the authoritative policy bundle.
/// Takes in what a device reports and builds its reply. `bound` lists the children a device with
/// its own key enforces; `None` means the household key, which sees every child. A child the
/// device reports but a parent has not confirmed for it gets its limits only, and what the device
/// reports for that child (usage, requests, unlocks) is held back until then.
pub fn handle_hub_heartbeat(
    state: &DaemonState,
    mut req: SyncHeartbeatRequest,
    bound: Option<&[String]>,
) -> Result<SyncHeartbeatResponse, String> {
    if req.device_id.trim().is_empty() || req.device_id.len() > 96 {
        return Err("invalid device_id".to_string());
    }
    if let Some(term) = &req.hub_term {
        state.notice_hub_term(term, Some(&req.device_name));
    }
    if let Some(why) = state.stopped() {
        return Err(why.message().to_string());
    }
    // A device counts at most the time that passes in one day, and the day clocks go back lasts 25
    // hours. Two days leaves room for that and a clock set back by hand. A larger number would be
    // stored as a negative one and cancel the time other devices reported.
    const DAY_SECS: u64 = 2 * 86_400;
    for u in &mut req.usage_today {
        u.active_secs = u.active_secs.min(DAY_SECS);
        u.idle_secs = u.idle_secs.min(DAY_SECS);
    }
    for a in &mut req.app_usage_today {
        a.usage.active_secs = a.usage.active_secs.min(DAY_SECS);
    }
    for w in &mut req.web_usage_today {
        w.usage.active_secs = w.usage.active_secs.min(DAY_SECS);
    }
    let reported: HashSet<String> = req
        .usage_today
        .iter()
        .map(|u| u.username.clone())
        .chain(req.local_users.iter().map(|u| u.username.clone()))
        .chain(req.active_users.iter().cloned())
        .collect();
    let confirmed = |username: &str| bound.is_none_or(|b| b.iter().any(|c| c == username));
    // Time counts toward shared limits at once, as it did before devices had their own keys. It can
    // only use up a child's time, never add to it. What a parent reads or approves waits for them:
    // the pages behind website time, visits, requests, unlocks and Time Bank use.
    for w in req.web_usage_today.iter_mut().filter(|w| !confirmed(&w.username)) {
        w.usage.last_url.clear();
        w.usage.last_title.clear();
    }
    req.recent_web_visits.retain(|v| confirmed(&v.username));
    req.pending_requests.retain(|r| confirmed(&r.username));
    req.pin_unlocks.retain(|u| confirmed(&u.username));
    req.remote_views.retain(|v| confirmed(&v.username));
    req.bank_redemptions.retain(|r| confirmed(&r.username));
    let now = Utc::now();
    let today = Local::now().date_naive();
    let today_s = today.format("%Y-%m-%d").to_string();

    let store = state.lock_store();

    let mut news = store.mark_sync_device_back(req.device_id.trim()).unwrap_or(false);
    store
        .upsert_sync_device(
            req.device_id.trim(),
            req.device_name.trim(),
            SyncRole::Spoke,
            req.version.trim(),
            now,
        )
        .map_err(|e| e.to_string())?;
    let _ = store.set_sync_device_platform(req.device_id.trim(), req.platform);
    let _ = store.set_sync_device_login_gate(req.device_id.trim(), req.login_gate);
    let _ = store.set_sync_device_sessions_unreadable(req.device_id.trim(), req.sessions_unreadable);
    let _ = store.set_sync_device_admin_children(req.device_id.trim(), &req.admin_children);
    let _ = store.set_sync_device_input_children(req.device_id.trim(), &req.input_children);
    news |= store.set_sync_device_locks_on(req.device_id.trim(), req.locks_on.as_ref()).unwrap_or(false);
    let apps_opt = if req.installed_apps.is_empty() {
        None
    } else {
        Some(req.installed_apps.as_slice())
    };
    let local_users_opt = if req.local_users.is_empty() {
        None
    } else {
        Some(req.local_users.as_slice())
    };
    let _ = store.upsert_sync_device_meta(
        req.device_id.trim(),
        req.ssh_host.as_deref(),
        req.lan_ip.as_deref(),
        &req.active_users,
        local_users_opt,
        req.gliff_ready,
        req.remote_needs.as_deref(),
        req.remote_host_key.as_deref().and_then(|k| crate::remote::validate_ssh_public_key(k).ok()).as_deref(),
        apps_opt,
    );

    // Persist spoke maintenance capabilities & pending update counts.
    if let Some(mut st) = req.maint_status {
        st.device_id = req.device_id.trim().to_string();
        st.device_name = req.device_name.trim().to_string();
        st.platform = req.platform;
        st.is_local = false;
        st.online = true;
        st.tray_version = st.tray_version.as_deref().and_then(plain_version);
        let _ = store.upsert_device_maint_status(&st);
    }

    // Merge progress/results for maintenance jobs originally queued on this Hub for this spoke.
    let mut updated_maint_jobs = Vec::new();
    let mut acked_maint_job_ids = Vec::new();
    for remote_job in &req.maint_job_updates {
        if remote_job.device_id != req.device_id.trim() {
            continue;
        }
        let is_terminal = matches!(
            remote_job.status,
            MaintJobStatus::Succeeded | MaintJobStatus::Failed
        );
        let Ok(Some(existing)) = store.get_maint_job(&remote_job.id) else {
            // Ack orphaned terminal jobs so the Spoke stops resending them indefinitely.
            if is_terminal {
                acked_maint_job_ids.push(remote_job.id.clone());
            }
            continue;
        };
        if existing.device_id != req.device_id.trim() {
            continue;
        }
        if existing.status != remote_job.status || existing.log_tail != remote_job.log_tail {
            let transitioned_done = is_terminal && existing.status != remote_job.status;
            if let Ok(saved) = store.update_maint_job(
                &remote_job.id,
                remote_job.status,
                remote_job.exit_code,
                remote_job.summary.as_deref(),
                &remote_job.log_tail,
                remote_job.started_at,
                remote_job.finished_at,
            ) {
                if transitioned_done {
                    let _ = store.append_audit(
                        if saved.status == MaintJobStatus::Succeeded {
                            AuditSeverity::Info
                        } else {
                            AuditSeverity::Warn
                        },
                        &saved.requested_by,
                        if saved.status == MaintJobStatus::Succeeded {
                            "maint_job_succeeded"
                        } else {
                            "maint_job_failed"
                        },
                        &format!(
                            "{} on {}: {}",
                            describe_job_action(&saved),
                            saved.device_name,
                            saved.summary.as_deref().unwrap_or("completed")
                        ),
                    );
                }
                if is_terminal {
                    acked_maint_job_ids.push(remote_job.id.clone());
                }
                updated_maint_jobs.push(saved);
            }
        } else if is_terminal {
            acked_maint_job_ids.push(remote_job.id.clone());
        }
    }

    // Idempotently apply earned time-bank redemptions made on the spoke, capping each
    // redemption to the Hub's available balance so concurrent Spokes cannot double-spend.
    // This runs before the usage below is recorded, and as of the moment of redemption: minutes
    // the child already played on this redemption must not be granted again.
    let mut acked_bank_redemption_ids = Vec::new();
    let mut status_changed_uids: HashSet<u32> = HashSet::new();
    for red in req.bank_redemptions.iter().take(50) {
        let red_id = red.id.trim();
        if red_id.is_empty() || red_id.len() > 64 {
            continue;
        }
        if red.minutes == 0 || red.minutes > MAX_GRANT_MINUTES {
            acked_bank_redemption_ids.push(red_id.to_string());
            continue;
        }
        let Ok(Some(child)) = store.get_child_by_username(red.username.trim()) else {
            continue;
        };
        match store.record_bank_redemption(red, true) {
            Ok(true) => {
                let Ok((granted_mins, remaining_mins)) =
                    store.redeem_up_to_time_bank_mins(child.uid, red.minutes)
                else {
                    continue;
                };
                if granted_mins > 0 {
                    let redeemed_at = red.created_at.min(now).with_timezone(&Local);
                    let reason = format!("Redeemed {granted_mins}m on {}", req.device_name);
                    let _ = state.maybe_extend_downtime_for_grant(
                        &store,
                        &child,
                        granted_mins,
                        redeemed_at,
                        "time_bank",
                        Some(reason.clone()),
                    );
                    let effective_mins = state.effective_screen_time_grant_mins(
                        &store,
                        &child,
                        granted_mins,
                        redeemed_at,
                    );
                    let expires_at = end_of_local_day_utc(redeemed_at)
                        .max(redeemed_at.to_utc() + chrono::Duration::minutes(i64::from(granted_mins)));
                    let grant = Grant {
                        id: red_id.to_string(),
                        child_uid: child.uid,
                        kind: GrantKind::ScreenTime,
                        target: None,
                        delta_mins: effective_mins,
                        expires_at,
                        granted_by: "time_bank".to_string(),
                        reason: Some(reason),
                        created_at: red.created_at,
                    };
                    let _ = store.insert_synced_grant(child.uid, &grant);
                    let detail = if granted_mins < red.minutes {
                        format!(
                            "synced {}m bank redemption from {} (capped from {}m; {}m left in bank)",
                            granted_mins, req.device_name, red.minutes, remaining_mins
                        )
                    } else {
                        format!(
                            "synced {}m bank redemption from {} ({}m left in bank)",
                            granted_mins, req.device_name, remaining_mins
                        )
                    };
                    let _ = store.append_audit(
                        AuditSeverity::Info,
                        &child.username,
                        "time_bank_synced",
                        &detail,
                    );
                    status_changed_uids.insert(child.uid);
                } else {
                    let _ = store.append_audit(
                        AuditSeverity::Warn,
                        &child.username,
                        "time_bank_redemption_rejected",
                        &format!(
                            "rejected {}m bank redemption from {} (0m available in time bank)",
                            red.minutes, req.device_name
                        ),
                    );
                }
                acked_bank_redemption_ids.push(red_id.to_string());
            }
            Ok(false) => {
                acked_bank_redemption_ids.push(red_id.to_string());
            }
            Err(_) => {}
        }
    }

    // Record remote device's reported usage for today.
    for u in &req.usage_today {
        if u.date == today_s {
            let _ = store.upsert_remote_usage(
                &u.username,
                req.device_id.trim(),
                &u.date,
                u.active_secs,
                u.idle_secs,
            );
        }
    }

    // Record remote device's per-app usage for today (filtering out infra/plumbing keys
    // in case a Spoke is still on an older release).
    for au in &req.app_usage_today {
        if au.usage.date == today_s
            && !au.username.trim().is_empty()
            && !au.usage.app_key.trim().is_empty()
            && !crate::apps::is_ignored_app_key(&au.usage.app_key)
        {
            let _ = store.upsert_remote_app_usage(
                &au.username,
                req.device_id.trim(),
                &au.usage,
            );
        }
    }

    // Idempotently import child activity/security audit events from the spoke (app_blocked, login_denied, PIN unlocks, log-outs).
    let mut status_events = Vec::new();
    for ev in req.recent_events.iter().take(25) {
        let is_new = store.import_synced_audit_event(ev, &req.device_name).unwrap_or(false);
        // A Hub restored from a backup sees old events again, so only the last day can alert.
        if !is_new || ev.severity != AuditSeverity::Severe || now - ev.timestamp >= chrono::Duration::days(1) {
            continue;
        }
        // The Hub words the alert, so a device can put only its name in it.
        let device = sanitize_label(&req.device_name, "a child's device", 64);
        let child = store.get_child_by_username(&ev.actor).ok().flatten().filter(|c| confirmed(&c.username));
        let (child_uid, message) = match (ev.action.as_str(), child) {
            ("pin_unlock_failed", Some(child)) => (Some(child.uid), format!("Several wrong PIN tries on a computer {} uses", child.display_name)),
            // A tablet whose child isn't chosen yet, and every tablet up to version 0.18.7.
            ("pin_unlock_failed", None) if matches!(ev.actor.as_str(), "tablet" | "parent-pin") => (None, format!("Several wrong PIN tries on the tablet {device}")),
            ("web_pin_failed", _) => (None, format!("Several wrong PIN tries on the parent page of {device}")),
            _ => continue,
        };
        if state.may_alert_wrong_pins(child_uid.map_or_else(|| format!("device {}", req.device_id.trim()), |uid| format!("child {uid}"))) {
            status_events.push(Event::SecurityAlert { child_uid, severity: ev.severity, action: ev.action.clone(), message });
        }
    }

    // Record remote device's per-domain web usage and recent visited URLs.
    // Bound per child (rather than a small flat cap across the whole heartbeat) so
    // multi-kid Spokes do not starve later children's browsing history on the Hub.
    let mut usage_per_child: HashMap<&str, usize> = HashMap::new();
    for wu in req.web_usage_today.iter().take(600) {
        let uname = wu.username.trim();
        if wu.usage.date == today_s && !uname.is_empty() && !wu.usage.domain.trim().is_empty() {
            let count = usage_per_child.entry(uname).or_insert(0);
            if *count < 40 {
                *count += 1;
                let _ = store.upsert_remote_web_usage(uname, req.device_id.trim(), &wu.usage);
            }
        }
    }
    let mut visits_per_child: HashMap<&str, usize> = HashMap::new();
    for wv in req.recent_web_visits.iter().take(800) {
        let uname = wv.username.trim();
        if !uname.is_empty() && !wv.visit.url.trim().is_empty() {
            let count = visits_per_child.entry(uname).or_insert(0);
            if *count < 50 {
                *count += 1;
                let _ = store.upsert_remote_web_visit(uname, req.device_id.trim(), &wv.visit);
            }
        }
    }

    // Idempotently import pending requests created on the spoke while enforcing the
    // Hub's authoritative rate limits (at most one pending request per child, and no
    // new requests until 10m before an approved grant expires). Return Hub-side
    // resolutions (including rate-limit rejections) so the Spoke clears them locally.
    let now_local = Local::now();
    let mut newly_imported_requests = Vec::new();
    let mut resolved_requests = Vec::new();
    let mut seen_resolved_ids: HashSet<String> = HashSet::new();
    for pending in req.pending_requests.iter().take(50) {
        let Ok(Some(child)) = store.get_child_by_username(&pending.username) else {
            continue;
        };
        if let Ok(Some(hub_req)) = store.get_request(&pending.id) {
            if hub_req.status != RequestStatus::Pending
                && seen_resolved_ids.insert(hub_req.id.clone())
            {
                resolved_requests.push(SyncedRequestResolution {
                    id: hub_req.id,
                    status: hub_req.status,
                    resolved_at: hub_req.resolved_at,
                    resolved_by: hub_req.resolved_by,
                });
            }
            continue;
        }
        let eligibility = state.evaluate_child_request_eligibility(&store, &child, now_local);
        if !eligibility.allowed {
            let reason = eligibility
                .message
                .as_deref()
                .unwrap_or("request rate limit active");
            let _ = store.append_audit(
                AuditSeverity::Info,
                &pending.username,
                "request_rate_limited",
                &format!(
                    "rejected synced request {} (+{}m) from {}: {reason}",
                    pending.id, pending.requested_mins, req.device_name
                ),
            );
            if seen_resolved_ids.insert(pending.id.clone()) {
                resolved_requests.push(SyncedRequestResolution {
                    id: pending.id.clone(),
                    status: RequestStatus::Expired,
                    resolved_at: Some(now),
                    resolved_by: Some("rate-limit".to_string()),
                });
            }
            continue;
        }
        if store.upsert_synced_request(child.uid, pending).unwrap_or(false) {
            let _ = store.append_audit(
                AuditSeverity::Info,
                &pending.username,
                "request_synced",
                &format!(
                    "synced request {} (+{}m) from {}",
                    pending.id, pending.requested_mins, req.device_name
                ),
            );
            newly_imported_requests.push(pending.clone());
        }
    }

    // Idempotently apply local Parent PIN unlocks made on the spoke so the Hub persists
    // their grants (and clears matching manual locks) instead of overwriting them on sync.
    let mut acked_pin_unlock_ids = Vec::new();
    let max_expiry = now + chrono::Duration::hours(48);
    let max_delta = MAX_GRANT_MINUTES.saturating_mul(2);
    for unlock in req.pin_unlocks.iter().take(25) {
        let unlock_id = unlock.id.trim();
        if unlock_id.is_empty() || unlock_id.len() > 64 || unlock.username.trim().is_empty() {
            continue;
        }
        let Ok(Some(child)) = store.get_child_by_username(unlock.username.trim()) else {
            continue;
        };
        match store.record_spoke_pin_unlock(unlock, true) {
            Ok(true) => {
                for g in unlock.grants.iter().take(5) {
                    let gid = g.id.trim();
                    if gid.is_empty()
                        || gid.len() > 64
                        || g.expires_at <= now
                        || g.expires_at > max_expiry
                        || g.delta_mins == 0
                        || g.delta_mins > max_delta
                    {
                        continue;
                    }
                    if !matches!(
                        g.kind,
                        GrantKind::ScreenTime | GrantKind::DowntimeBypass | GrantKind::AppUnlock
                    ) {
                        continue;
                    }
                    let clean_target = g
                        .target
                        .as_deref()
                        .map(str::trim)
                        .filter(|t| !t.is_empty())
                        .map(|t| t.chars().take(MAX_TEXT_LEN).collect::<String>());
                    if g.kind == GrantKind::AppUnlock && clean_target.is_none() {
                        continue;
                    }
                    let clean_reason = g
                        .reason
                        .as_deref()
                        .map(str::trim)
                        .filter(|r| !r.is_empty())
                        .map(|r| r.chars().take(MAX_TEXT_LEN).collect::<String>())
                        .unwrap_or_else(|| format!("Parent PIN unlock on {}", req.device_name));
                    let sanitized = Grant {
                        id: gid.to_string(),
                        child_uid: child.uid,
                        kind: g.kind,
                        target: clean_target,
                        delta_mins: g.delta_mins,
                        expires_at: g.expires_at,
                        granted_by: "local-pin".to_string(),
                        reason: Some(clean_reason),
                        created_at: g.created_at,
                    };
                    let _ = store.insert_synced_grant(child.uid, &sanitized);
                }
                if unlock.cleared_manual_lock_until.is_some()
                    && child.manual_lock_until == unlock.cleared_manual_lock_until
                {
                    let _ = store.set_manual_lock(child.uid, None);
                }
                status_changed_uids.insert(child.uid);
                acked_pin_unlock_ids.push(unlock_id.to_string());
            }
            Ok(false) => {
                acked_pin_unlock_ids.push(unlock_id.to_string());
            }
            Err(_) => {}
        }
    }

    // Spokes before 0.16.0 do not know these rule types, and reject the whole response over one of them.
    let lacks_mobile_app_rules = is_newer_semver("0.16.0", &req.version);
    let children = store.list_children().map_err(|e| e.to_string())?;
    let mut bundles = Vec::with_capacity(children.len());
    for child in children {
        let full = confirmed(&child.username);
        if !full && !reported.contains(&child.username) {
            continue;
        }
        if (status_changed_uids.contains(&child.uid) || news && reported.contains(&child.username))
            && let Some(ev) = state.build_child_status_event(&store, &child)
        {
            status_events.push(ev);
        }
        let schedules = store.get_schedules(child.uid).unwrap_or_default();
        let mut app_rules = store.list_app_rules(child.uid).unwrap_or_default();
        if lacks_mobile_app_rules {
            app_rules.retain(|r| !matches!(r.match_type, AppMatchType::AndroidPackage | AppMatchType::AppleBundleId));
        }
        let web_policy = store.get_web_policy(child.uid).unwrap_or_default();
        let active_grants = store.active_grants(child.uid, now).unwrap_or_default();

        // Other-devices usage for THIS spoke = Hub's own local usage + all OTHER spokes' usage.
        let hub_local = store.active_secs_on_date(child.uid, today).unwrap_or(0);
        let other_spokes = store
            .other_devices_active_secs(&child.username, req.device_id.trim(), today)
            .unwrap_or(0);
        let other_devices_active_secs = hub_local.saturating_add(other_spokes);
        let mut other_devices_app_usage = store
            .pooled_app_usage_on_date(&child, today, req.device_id.trim())
            .unwrap_or_default();
        // One Fun time total for the other devices, with its websites. Only websites with their own limit are sent on their own.
        other_devices_app_usage.retain(|u| u.app_key != FUN_TIME_KEY);
        let fun_secs = store.fun_time_used_secs(&child, today, req.device_id.trim());
        if fun_secs > 0 {
            other_devices_app_usage.push(AppUsageDay {
                date: today.format("%Y-%m-%d").to_string(), app_key: FUN_TIME_KEY.to_string(), app_label: "Fun time".to_string(),
                category: Some(FUN_TIME.to_string()), active_secs: fun_secs, blocked_attempts: 0,
            });
        }

        let focus = store.get_child_focus(child.uid, now).unwrap_or_default();
        let focus_windows = store.list_focus_windows(child.uid).unwrap_or_default();
        let time_bank_mins = store.get_time_bank_mins(child.uid).unwrap_or(0);
        let web_rules = store.list_web_rules(child.uid).unwrap_or_default();
        let other_devices_web_usage = web_rules
            .iter()
            .filter(|r| r.action == WebRuleAction::Limit && !r.in_fun_time())
            .map(|r| WebDomainUsageDay {
                date: today.format("%Y-%m-%d").to_string(), domain: r.domain.clone(), visits: 0,
                active_secs: store.pooled_web_usage_today_for_domain(&child, today, &r.domain, req.device_id.trim()),
                last_url: String::new(), last_title: String::new(), last_visited_at: None,
            })
            .filter(|u| u.active_secs > 0)
            .collect();
        let has_pending_request = store.pending_request_count(child.uid).unwrap_or(0) > 0;
        let request_cooldown = state.active_request_cooldown_for_sync(&store, &child, now_local);
        let holiday_date = store.get_child_holiday_date(child.uid).ok().flatten();
        let day = if holiday_date.as_deref() == Some(today.format("%Y-%m-%d").to_string().as_str()) { chrono::Weekday::Sat } else { today.weekday() };
        let mut bundle = ChildPolicyBundle {
            username: child.username,
            display_name: child.display_name,
            enabled: child.enabled,
            manual_lock_until: child.manual_lock_until,
            schedules,
            app_rules,
            web_policy,
            active_grants,
            other_devices_active_secs,
            remote_enabled: store.is_child_remote_enabled(child.uid).unwrap_or(false),
            focus_until: if focus.active { focus.until } else { None },
            focus_pause_budget: focus.active && focus.pause_budget,
            focus_reason: if focus.active { focus.reason } else { None },
            holiday_date,
            focus_windows,
            time_bank_mins,
            web_rules,
            other_devices_app_usage,
            other_devices_web_usage,
            has_pending_request,
            request_cooldown,
            local_ai: store.get_child_local_ai(child.uid).unwrap_or_default(),
            bedtime_logout: store.get_bedtime_logout(child.uid),
            bedtime_no_login: store.get_bedtime_no_login(child.uid),
            fun_time: store.get_fun_time(child.uid),
            fun_time_rule_ids: Vec::new(),
        };
        if !full {
            bundle.local_ai = Default::default();
            bundle.has_pending_request = false;
            bundle.request_cooldown = None;
        }
        bundle.pack_fun_time(day);
        bundles.push(bundle);
    }

    let parent_pin_hash = store.get_setting("parent_pin_hash").ok().flatten();
    // Only an Omarchy tray has a use for it.
    let parent_pin_only_digits = req.platform == DevicePlatform::Linux && crate::state::pin_has_only_digits(&store);
    let mut pending_maint_jobs = store
        .list_queued_maint_jobs_for_device(req.device_id.trim())
        .unwrap_or_default();
    state.mark_waiting_updates(&store, req.device_id.trim(), &req.active_users, pending_maint_jobs.iter_mut());
    pending_maint_jobs.retain(|j| j.waits_for.is_none());
    let remote_keys = Some(store.list_remote_keys().unwrap_or_default());
    // Spokes report usage for every enrolled child, idle or not, so `usage_today` lists who
    // is enrolled on this device. (`local_users` omits admin accounts.)
    let device_has_local_ai_child = bundles
        .iter()
        .any(|b| b.local_ai.enabled && req.usage_today.iter().any(|u| u.username == b.username));
    let local_ai_host = if req.platform == DevicePlatform::Linux && device_has_local_ai_child {
        store.get_local_ai_host().ok().flatten()
    } else {
        None
    };
    if let Some(host) = &local_ai_host {
        for b in bundles.iter().filter(|b| b.local_ai.enabled && req.usage_today.iter().any(|u| u.username == b.username)) {
            let _ = store.record_local_ai_key_holder(&b.username, &b.display_name, host);
        }
    }
    drop(store);

    for uid in status_changed_uids {
        state.clear_grace_deadline(uid);
    }
    for ev in status_events {
        state.emit_event(ev);
    }
    for r in newly_imported_requests {
        state.emit_event(Event::RequestCreated { request: r });
    }
    for j in updated_maint_jobs {
        state.emit_event(Event::MaintJobUpdated { job: Box::new(j) });
    }

    state.record_device_views(req.device_id.trim(), &req.remote_views);
    state.record_local_ai_check(
        req.device_id.trim(),
        req.usage_today.into_iter().map(|u| u.username).collect(),
        req.local_ai_check,
    );

    let redirect_hub_url = state.effective_redirect_hub_url();
    Ok(SyncHeartbeatResponse {
        hub_time: now,
        parent_pin_hash,
        parent_pin_only_digits,
        children: bundles,
        pending_maint_jobs,
        remote_keys,
        acked_pin_unlock_ids,
        resolved_requests,
        acked_bank_redemption_ids,
        acked_maint_job_ids,
        redirect_hub_url,
        local_ai_host,
        hub_pin: state.hub_pin(),
        device_sync_key: None,
        hub_term: state.signed_hub_term(),
        changes: None,
    })
}

/// Applies the Hub's authoritative policy bundle locally on a Spoke node.
pub fn apply_spoke_bundle(state: &DaemonState, mut resp: SyncHeartbeatResponse) -> Result<(), String> {
    resp.children.iter_mut().for_each(ChildPolicyBundle::unpack_fun_time);
    let now = Utc::now();
    let today = Local::now().date_naive();
    let today_s = today.format("%Y-%m-%d").to_string();

    let (newly_resolved_requests, status_events, local_ai_events) = {
        let store = state.lock_store();
        if let Some(ref hash) = resp.parent_pin_hash {
            let _ = store.set_setting("parent_pin_hash", hash);
            if resp.parent_pin_only_digits {
                let _ = store.set_setting(crate::state::SETTING_DIGITS_PIN_HASH, hash);
            }
        }
        if !resp.acked_pin_unlock_ids.is_empty() {
            let _ = store.mark_spoke_pin_unlocks_synced(&resp.acked_pin_unlock_ids);
        }
        if !resp.acked_bank_redemption_ids.is_empty() {
            let _ = store.mark_bank_redemptions_synced(&resp.acked_bank_redemption_ids);
        }
        if !resp.acked_maint_job_ids.is_empty() {
            let _ = store.mark_maint_jobs_hub_synced(&resp.acked_maint_job_ids);
        }
        let mut resolved_events = Vec::new();
        let mut status_events = Vec::new();
        let mut local_ai_events = Vec::new();
        let host_changed = store
            .replace_synced_local_ai_host(resp.local_ai_host.as_ref())
            .unwrap_or(false);
        let synced_ai_rev = resp
            .local_ai_host
            .as_ref()
            .map(|h| h.revision)
            .unwrap_or(0);
        if host_changed {
            local_ai_events.push(Event::LocalAiChanged {
                child_uid: None,
                username: None,
                revision: synced_ai_rev,
            });
        }
        for res in &resp.resolved_requests {
            if let Ok(Some(updated)) = store.apply_synced_request_resolution(
                &res.id,
                res.status,
                res.resolved_at,
                res.resolved_by.as_deref(),
            ) {
                resolved_events.push(updated);
            }
        }
        for bundle in &resp.children {
            let local_child = match store.get_child_by_username(&bundle.username).ok().flatten() {
                Some(c) => c,
                None => {
                    // Auto-enroll if this Hub-managed child's Linux account exists locally on this Spoke.
                    let Some(uid) = (bundle.username != "root")
                        .then(|| uid_for_username(&bundle.username))
                        .flatten()
                        .filter(|&u| u > 0)
                    else {
                        continue;
                    };
                    match store.add_child(uid, &bundle.username, &bundle.display_name) {
                        Ok(added) => {
                            let _ = store.append_audit(
                                AuditSeverity::Info,
                                "sync",
                                "child_added",
                                &format!("auto-enrolled {} (uid {uid}) from Hub policy sync", added.username),
                            );
                            info!(username = %added.username, uid = added.uid, "auto-enrolled local child from Hub policy sync");
                            added
                        }
                        Err(_) => continue,
                    }
                }
            };

            let prev_has_pending = store
                .get_child_synced_has_pending_request(local_child.uid)
                .unwrap_or(false);
            let prev_cooldown = store
                .get_child_request_cooldown(local_child.uid)
                .ok()
                .flatten();
            store.apply_child_policy(local_child.uid, bundle, now, &today_s);
            let _ = store.set_child_remote_enabled(local_child.uid, bundle.remote_enabled);
            if store
                .set_child_local_ai(local_child.uid, &bundle.local_ai)
                .unwrap_or(false)
                && !host_changed
            {
                local_ai_events.push(Event::LocalAiChanged {
                    child_uid: Some(local_child.uid),
                    username: Some(local_child.username.clone()),
                    revision: synced_ai_rev,
                });
            }
            if (prev_has_pending != bundle.has_pending_request
                || prev_cooldown != bundle.request_cooldown)
                && let Some(ev) = state.build_child_status_event(&store, &local_child)
            {
                status_events.push(ev);
            }
        }

        // Remove local children that were deleted on the Hub so stale limits/policies do not linger.
        let hub_usernames: std::collections::HashSet<&str> = resp.children.iter().map(|b| b.username.as_str()).collect();
        if let Ok(local_children) = store.list_children() {
            for existing in local_children {
                if !hub_usernames.contains(existing.username.as_str())
                    && store.remove_child(&existing.username).is_ok()
                {
                    let _ = store.append_audit(
                        AuditSeverity::Info,
                        "sync",
                        "child_removed",
                        &format!("removed {} (deleted on Hub)", existing.username),
                    );
                    info!(username = %existing.username, "removed local child deleted on Hub");
                }
            }
        }

        if let Some(ref keys) = resp.remote_keys {
            let _ = store.replace_remote_keys(keys);
        }

        // Enqueue any unseen maintenance jobs dispatched by the Hub for this spoke.
        for mut job in resp.pending_maint_jobs {
            if job.device_id != state.sync.device_id {
                continue;
            }
            if store.get_maint_job(&job.id).ok().flatten().is_none() {
                job.status = MaintJobStatus::Queued;
                let _ = store.create_maint_job(&job);
            }
        }
        (resolved_events, status_events, local_ai_events)
    };

    for request in newly_resolved_requests {
        state.emit_event(Event::RequestResolved { request });
    }
    for ev in status_events {
        state.emit_event(ev);
    }
    for ev in local_ai_events {
        state.emit_event(ev);
    }
    state.sync_web_policies();
    state.sync_remote_authorized_keys();
    Ok(())
}

/// Builds a spoke heartbeat payload from local SQLite state.
pub fn build_spoke_heartbeat(state: &DaemonState) -> SyncHeartbeatRequest {
    let now = Utc::now();
    let today = Local::now().date_naive();
    let today_s = today.format("%Y-%m-%d").to_string();
    let dev_name = state.effective_device_name();
    let hub_term = state.followed_hub_term();
    let store = state.lock_store();

    let children = store.list_children().unwrap_or_default();
    let mut usage_today = Vec::with_capacity(children.len());
    let mut app_usage_today = Vec::new();
    let mut web_usage_today = Vec::new();
    let mut recent_web_visits = Vec::new();
    let admin_children = children.iter().map(|c| c.username.clone()).filter(|c| (state.is_admin_here)(c)).collect();
    let input_children = children.iter().map(|c| c.username.clone()).filter(|c| (state.in_input_group)(c)).collect();
    for child in children {
        let (active_secs, idle_secs) = store.daily_usage_on_date(child.uid, today).unwrap_or((0, 0));
        usage_today.push(ChildSyncUsage {
            username: child.username.clone(),
            date: today_s.clone(),
            active_secs,
            idle_secs,
        });
        for usage in store.app_usage_on_date(child.uid, today).unwrap_or_default() {
            app_usage_today.push(ChildAppSyncUsage {
                username: child.username.clone(),
                usage,
            });
        }
        for usage in store.web_usage_on_date(child.uid, today).unwrap_or_default().into_iter().take(40) {
            web_usage_today.push(ChildWebSyncUsage {
                username: child.username.clone(),
                usage,
            });
        }
        for visit in store.recent_web_visits_for_child(child.uid, 50).unwrap_or_default() {
            recent_web_visits.push(ChildWebSyncVisit {
                username: child.username.clone(),
                visit,
            });
        }
    }
    let recent_events = store
        .recent_spoke_activity_events(&state.sync.device_id, 20)
        .unwrap_or_default();
    let pending_requests: Vec<_> = store
        .list_requests(false)
        .unwrap_or_default()
        .into_iter()
        .take(50)
        .collect();
    let existing_maint = store
        .get_device_maint_status(&state.sync.device_id)
        .ok()
        .flatten();
    let running_job_id = store
        .list_running_maint_jobs_for_device(&state.sync.device_id)
        .ok()
        .and_then(|v| v.into_iter().next().map(|j| j.id));
    let maint_status = Some(DeviceMaintStatus {
        tray_version: state.running_tray(),
        ..probe_local_maint_status(&state.sync.device_id, &dev_name, existing_maint.as_ref(), running_job_id)
    });
    let maint_job_updates = store
        .list_unsynced_maint_jobs_for_device(&state.sync.device_id, 5)
        .unwrap_or_default();
    let bank_redemptions = store.list_unsynced_bank_redemptions().unwrap_or_default();
    let mut pin_unlocks = Vec::new();
    let mut stale_unlock_ids = Vec::new();
    for u in store.list_unsynced_spoke_pin_unlocks().unwrap_or_default() {
        if is_pin_unlock_relevant(&u, now) {
            pin_unlocks.push(u);
        } else {
            stale_unlock_ids.push(u.id);
        }
    }
    if !stale_unlock_ids.is_empty() {
        let _ = store.mark_spoke_pin_unlocks_synced(&stale_unlock_ids);
    }
    drop(store);

    let (ssh_host, lan_ip) = state.local_ssh_host_and_lan_ip();
    let active_users = state.local_active_child_usernames();
    let (mut local_users, _) = discover_spoke_accounts();
    local_users.iter_mut().for_each(|u| (u.password_locked, u.account_expired) = crate::remote::refused_account(&u.username));
    let env = probe_remote_environment();
    let gliff_ready = env.ready_for_older_hubs(ssh_host.as_deref(), lan_ip.as_deref());
    let remote_host_key = state.screen_host_key();
    let remote_needs = env.needs(ssh_host.as_deref(), lan_ip.as_deref(), (state.screen_service_wanted(), remote_host_key.is_some()));
    let installed_apps = state.cached_local_installed_apps();

    SyncHeartbeatRequest {
        device_id: state.sync.device_id.clone(),
        device_name: state.effective_device_name(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        platform: DevicePlatform::Linux,
        usage_today,
        pending_requests,
        maint_status,
        maint_job_updates,
        ssh_host,
        lan_ip,
        active_users,
        local_users,
        gliff_ready,
        remote_needs: Some(remote_needs),
        remote_host_key,
        installed_apps,
        bank_redemptions,
        app_usage_today,
        recent_events,
        web_usage_today,
        recent_web_visits,
        pin_unlocks,
        remote_views: state.open_remote_views(),
        local_ai_check: state.local_ai_check.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|(_, c)| c.clone()),
        hub_term,
        login_gate: Some(login_gate::status()),
        sessions_unreadable: state.sessions_error().is_some(),
        admin_children,
        input_children,
        locks_on: Some(state.locks_on()),
    }
}

/// Spawns the periodic spoke -> hub sync task.
/// Runs dormant when standalone/hub and wakes up immediately when dynamic pairing activates Spoke mode.
pub fn spawn_spoke_sync_loop(state: Arc<DaemonState>) {
    let interval_secs = state.sync.interval_secs.max(10);
    tokio::spawn(async move {
        let mut wakeup = state.subscribe_spoke_sync_wakeup();
        let mut announced = false;
        // The Hub has something new, which then also counts here at once.
        let mut told = false;
        loop {
            if state.effective_sync_role() != SyncRole::Spoke {
                if wakeup.changed().await.is_err() {
                    return;
                }
                continue;
            }
            let Some(hub_url) = state.effective_sync_hub_url() else {
                warn!("sync-role is spoke but hub_url is not set; waiting for configuration");
                if wakeup.changed().await.is_err() {
                    return;
                }
                continue;
            };
            if !announced {
                info!(hub = %hub_url, interval_secs, "starting spoke sync loop");
                announced = true;
            }
            let payload = build_spoke_heartbeat(&state);
            let trusted = state.trusted_hub(&hub_url);
            let key = state.get_spoke_device_key();
            let synced = sync_with_hub(&state, &hub_url, trusted.as_ref(), &payload).await;
            let changes = synced.as_ref().ok().and_then(|r| r.changes);
            match synced {
                Ok(mut resp) => {
                    note_hub_answer(&state, key.as_deref(), HubAnswer::Accepted);
                    if let Some(key) = resp.device_sync_key.take().filter(|k| k.starts_with("vsk_"))
                        && (trusted.is_some() || hub_url.starts_with("https://"))
                    {
                        state.set_spoke_device_key(&key);
                    }
                    let redirect_target = resp
                        .redirect_hub_url
                        .as_deref()
                        .map(|u| u.trim().trim_end_matches('/').to_string())
                        .filter(|u| {
                            (u.starts_with("https://") || u.starts_with("http://"))
                                && u != hub_url.trim_end_matches('/')
                        });
                    let offered = resp.hub_pin.as_deref().filter(|pin| trusted.is_none() && state.known_hub_key().is_none_or(|k| k == *pin)).and_then(|pin| TrustedHub::new(&hub_url, pin));
                    if let Err(e) = apply_spoke_bundle(&state, resp) {
                        warn!("failed to apply hub sync bundle: {e}");
                    } else {
                        debug!("applied hub sync bundle");
                        if std::mem::take(&mut told) {
                            state.tick_wakeup.notify_one();
                        }
                    }
                    if let Some(hub) = offered {
                        encrypt_hub_connection(&state, &hub).await;
                    }
                    if let Some(new_hub_url) = redirect_target {
                        try_cutover_spoke_hub(&state, &hub_url, &new_hub_url).await;
                    }
                    if check_local_ai_if_due(&state).await {
                        continue; // Tell the Hub now, so a parent watching the switch sees the result.
                    }
                }
                Err(e) => {
                    warn!("hub sync heartbeat failed (continuing offline enforcement): {e}");
                    // Or a parent took charge again on the computer it moved from. Without a higher term from there,
                    // `try_cutover_spoke_hub` stays with this one.
                    let moved = where_hub_moved(&state, &hub_url, trusted.as_ref()).await;
                    // On an unencrypted connection, anyone on the Wi-Fi could answer for the Hub.
                    let removed = e.contains("returned error: 410") && moved.is_none() && (trusted.is_some() || hub_url.starts_with("https://"));
                    note_hub_answer(&state, key.as_deref(), if removed { HubAnswer::Removed } else { HubAnswer::Failed });
                    if let Some(new_hub_url) = moved.or_else(|| state.previous_hub_url()).filter(|u| *u != hub_url) {
                        try_cutover_spoke_hub(&state, &hub_url, &new_hub_url).await;
                    }
                }
            }
            tokio::select! {
                news = wait_for_hub(&state, &hub_url, changes, interval_secs) => told |= news,
                res = wakeup.changed() => {
                    if res.is_err() {
                        return;
                    }
                }
            }
        }
    });
}

/// Waits until it is time to sync again: after `secs`, or as soon as the Hub has something new. Returns whether it has, or may have.
/// Only over a connection that proves which Hub answers. Otherwise, and with an older Hub, it just waits.
async fn wait_for_hub(state: &DaemonState, hub_url: &str, since: Option<u64>, secs: u64) -> bool {
    let started = tokio::time::Instant::now();
    let trusted = state.trusted_hub(hub_url);
    let base = trusted.as_ref().map_or_else(|| hub_url.trim_end_matches('/').to_string(), TrustedHub::https_url);
    if let (Some(since), Some(key), true) = (since, state.get_spoke_device_key().or_else(|| state.effective_sync_token()), base.starts_with("https://")) {
        let url = format!("{base}/api/sync/wait?since={since}&secs={secs}");
        let pin = trusted.as_ref().map(|t| t.pin.as_str());
        match vesper_common::http_client::curl_request_ext("GET", &url, secs + 10, &[], Some(&key), None, pin, None).await {
            Ok(body) => match serde_json::from_slice::<SyncWaitReply>(&body) {
                Ok(reply) => return reply.changes != since,
                Err(e) => debug!("the Hub's answer to an open request makes no sense: {e}"),
            },
            Err(e) => {
                debug!("the Hub ended an open request: {e}");
                // It was open for a while, so the Hub is probably restarting. One that refuses it at once is asked at the usual time.
                if started.elapsed() > Duration::from_secs(1) {
                    tokio::time::sleep_until((started + Duration::from_secs(secs)).min(tokio::time::Instant::now() + Duration::from_secs(5))).await;
                    return true;
                }
            }
        }
    }
    tokio::time::sleep_until(started + Duration::from_secs(secs)).await;
    false
}

/// Ignored when this laptop was unpaired or paired again meanwhile, because the answer was about its old key.
fn note_hub_answer(state: &DaemonState, key: Option<&str>, answer: HubAnswer) {
    let mut last = state.hub_answer.lock().expect("hub answer lock");
    if state.effective_sync_role() == SyncRole::Spoke && state.get_spoke_device_key().as_deref() == key {
        *last = answer;
    }
}

/// Safely verifies that a Hub-advertised `redirect_hub_url` accepts our existing sync token
/// before atomically updating this Spoke's persisted Hub URL. A bad or offline URL never strands the Spoke.
async fn try_cutover_spoke_hub(
    state: &DaemonState,
    old_hub_url: &str,
    new_hub_url: &str,
) {
    if state.sync.role == SyncRole::Spoke {
        warn!(
            new_hub = %new_hub_url,
            "old Hub advertised migration redirect, but this Spoke is pinned via /etc/vesper/vesperd.env; update --sync-hub-url manually"
        );
        return;
    }
    let probe_payload = build_spoke_heartbeat(state);
    // A Hub moved by export and import keeps its key. A laptop that encrypts its connection to the
    // old Hub expects that key at the new address too, and never sends its keys there unencrypted.
    let current = state.trusted_hub(old_hub_url);
    let key = current.map(|t| t.pin).or_else(|| state.known_hub_key());
    let trusted = state.trusted_hub(new_hub_url).or_else(|| key.as_deref().and_then(|k| TrustedHub::new(new_hub_url, k)));
    if key.is_some() && trusted.is_none() && !new_hub_url.starts_with("https://") {
        warn!(new_hub = %new_hub_url, "not following the Hub move: the new address cannot be encrypted (keeping {old_hub_url})");
        return;
    }
    match sync_with_hub(state, new_hub_url, trusted.as_ref(), &probe_payload).await {
        Ok(new_resp) => {
            if let Some(hub) = trusted.as_ref().filter(|_| state.trusted_hub(new_hub_url).is_none())
                && let Err(e) = state.trust_hub(hub)
            {
                warn!(new_hub = %new_hub_url, "moved, but could not remember the Hub's key: {e}");
            }
            if let Err(e) = state.persist_spoke_hub_url(new_hub_url, "sync-redirect", old_hub_url) {
                warn!(new_hub = %new_hub_url, "verified new Hub but failed to persist URL: {e}");
                return;
            }
            info!(old_hub = %old_hub_url, new_hub = %new_hub_url, "migrated Spoke automatically to new Hub");
            if let Err(e) = apply_spoke_bundle(state, new_resp) {
                warn!("failed to apply new Hub sync bundle after cutover: {e}");
            }
        }
        Err(e) => {
            warn!(
                new_hub = %new_hub_url,
                "Hub migration redirect probe failed (keeping current Hub {old_hub_url}): {e}"
            );
        }
    }
}

/// Asks a Hub that refused this laptop whether it moved. Only over a connection that proves which Hub answers,
/// and only a move signed with the Hub's own key counts.
async fn where_hub_moved(state: &DaemonState, hub_url: &str, trusted: Option<&TrustedHub>) -> Option<String> {
    let base = trusted.map_or_else(|| hub_url.trim_end_matches('/').to_string(), TrustedHub::https_url);
    if !base.starts_with("https://") {
        return None;
    }
    let reply = vesper_common::http_client::curl_request_ext("GET", &format!("{base}/api/move/moved"), 5, &[], None, None, trusted.map(|t| t.pin.as_str()), None).await.ok()?;
    let moved: HubMovedTo = serde_json::from_slice(&reply).ok()?;
    let term = crate::term::verify(&moved.term, &state.known_hub_key().or_else(|| trusted.map(|t| t.pin.clone()))?)?;
    // The same kind of address as now, because this laptop may not have the other. The signed one counts.
    let (same, other) = if hub_url.starts_with("https://") { (term.tailscale_url, term.lan_url) } else { (term.lan_url, term.tailscale_url) };
    Some(if same.is_empty() { other } else { same }).filter(|u| !u.is_empty())
}

/// Remembers the Hub's key once an encrypted connection with it works. Until then, for example behind
/// a proxy that speaks only HTTP, the laptop keeps syncing as before.
async fn encrypt_hub_connection(state: &DaemonState, hub: &TrustedHub) {
    let url = format!("{}/api/pair/hub", hub.https_url());
    match vesper_common::http_client::curl_request_ext("GET", &url, 5, &[], None, None, Some(&hub.pin), None).await {
        Ok(_) => match state.trust_hub(hub) {
            Ok(()) => info!(hub = %hub.hub_url, "the connection to the Hub is now encrypted"),
            Err(e) => warn!("failed to save the Hub's key: {e}"),
        },
        Err(e) => debug!("the Hub offered encryption, but it does not work yet: {e}"),
    }
}

/// Syncs with this laptop's own key, or with the household key while the Hub refuses that one: a Hub
/// restored from a backup older than the key, or put back to a version without device keys. The
/// laptop keeps its own key, because once the Hub knows it again, it takes no other.
async fn sync_with_hub(
    state: &DaemonState,
    hub_url: &str,
    trusted: Option<&TrustedHub>,
    payload: &SyncHeartbeatRequest,
) -> Result<SyncHeartbeatResponse, String> {
    let household = state.effective_sync_token();
    let resp = match state.get_spoke_device_key() {
        None => post_heartbeat(hub_url, trusted, household.as_deref(), payload).await?,
        Some(own) => match post_heartbeat(hub_url, trusted, Some(&own), payload).await {
            Err(e) if e.contains("returned error: 403") && household.is_some() => {
                post_heartbeat(hub_url, trusted, household.as_deref(), payload).await.map_err(|_| e)?
            }
            result => result?,
        },
    };
    state.follow_hub_term(hub_url, trusted, &resp)?;
    Ok(resp)
}

async fn post_heartbeat(
    hub_url: &str,
    trusted: Option<&TrustedHub>,
    token: Option<&str>,
    payload: &SyncHeartbeatRequest,
) -> Result<SyncHeartbeatResponse, String> {
    let base = trusted.map_or_else(|| hub_url.trim_end_matches('/').to_string(), TrustedHub::https_url);
    let pin = trusted.map(|t| t.pin.as_str());
    vesper_common::http_client::http_post_json(&format!("{base}/api/sync/heartbeat"), 10, token, pin, payload).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use vesper_common::auth::PeerIdentity;
    use vesper_common::db::{NewAppRule, Store};
    use vesper_common::protocol::{ALL_DAYS_MASK, AppAction, AppMatchType, DaySchedule, FunTime, LocalAiKeyHolder, Request, Response, ResponseData};

    /// A Hub on a real port, behind a relay that records every byte a laptop sends to it.
    async fn hub_on_recorded_wifi(token: &str) -> (Arc<DaemonState>, String, Arc<std::sync::Mutex<Vec<u8>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut hub = DaemonState::new(Store::open_in_memory().unwrap(), 15, 15);
        hub.sync.role = SyncRole::Hub;
        hub.sync.sync_token = Some(token.into());
        let hub = Arc::new(hub);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hub_addr = listener.local_addr().unwrap();
        tokio::spawn(crate::web::serve_tcp_listener(listener, Arc::clone(&hub), Arc::new(crate::web::WebConfig { allowed_parents: vec![], allow_dev_unauth: false })));
        let wifi = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", wifi.local_addr().unwrap());
        let sent = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = Arc::clone(&sent);
        tokio::spawn(async move {
            while let Ok((laptop, _)) = wifi.accept().await {
                let (mut from_laptop, mut to_laptop) = laptop.into_split();
                let (mut from_hub, mut to_hub) = tokio::net::TcpStream::connect(hub_addr).await.unwrap().into_split();
                let log = Arc::clone(&log);
                tokio::spawn(async move { tokio::io::copy(&mut from_hub, &mut to_laptop).await });
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    while let Ok(n @ 1..) = from_laptop.read(&mut buf).await {
                        log.lock().unwrap().extend_from_slice(&buf[..n]);
                        if to_hub.write_all(&buf[..n]).await.is_err() { break; }
                    }
                });
            }
        });
        (hub, url, sent)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn banked_time_spent_before_a_parent_allows_the_child_is_taken_off_once_they_do() {
        let token = "0123456789abcdef0123456789abcdef";
        let (hub, url, _) = hub_on_recorded_wifi(token).await;
        hub.lock_store().add_child(1001, "alex", "Alex").unwrap();
        hub.lock_store().set_time_bank_mins(1001, 30).unwrap();
        let spoke = Arc::new(DaemonState::new(Store::open_in_memory().unwrap(), 15, 15));
        {
            let store = spoke.lock_store();
            store.set_setting("sync_spoke_enabled", "true").unwrap();
            store.set_setting("sync_spoke_hub_url", &url).unwrap();
            store.set_setting("sync_spoke_token", token).unwrap();
            store.add_child(2001, "alex", "Alex").unwrap();
            store.set_time_bank_mins(2001, 30).unwrap();
        }
        let device = spoke.sync.device_id.clone();
        hub.lock_store().upsert_sync_device(&device, "laptop", SyncRole::Spoke, "0.0.1", Utc::now()).unwrap();
        // This laptop's key doesn't cover Alex yet, so the Hub holds back what it sends for him.
        spoke.set_spoke_device_key(&hub.issue_device_key(Some(&device), "laptop", &[], None).unwrap());
        let kid = PeerIdentity::synthetic(2001, "alex", false);
        assert!(matches!(
            spoke.handle_request(&kid, Request::RedeemTimeBank { username: None, minutes: 15 }),
            Response::Ok { data: ResponseData::TimeBank { balance_mins: 15, .. } }
        ));

        spawn_spoke_sync_loop(Arc::clone(&spoke));
        for _ in 0..4 {
            spoke.wake_spoke_sync();
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        assert!(hub.lock_store().list_sync_devices(Utc::now()).unwrap().iter().any(|d| d.device_id == device && d.version != "0.0.1"), "the laptop syncs");
        assert_eq!(hub.lock_store().get_time_bank_mins(1001).unwrap(), 30, "held back until a parent allows Alex here");
        assert_eq!(spoke.lock_store().list_unsynced_bank_redemptions().unwrap().len(), 1, "the laptop keeps it to send again");
        assert_eq!(spoke.lock_store().get_time_bank_mins(2001).unwrap(), 15, "and the bank doesn't refill meanwhile");

        let admin = PeerIdentity::synthetic(1000, "parent", true);
        assert!(matches!(hub.handle_request(&admin, Request::ConfirmDeviceChild { device_id: device.clone(), username: "alex".into() }), Response::Ok { .. }));
        for _ in 0..20 {
            spoke.wake_spoke_sync();
            tokio::time::sleep(Duration::from_millis(200)).await;
            if hub.lock_store().get_time_bank_mins(1001).unwrap() == 15 && spoke.lock_store().list_unsynced_bank_redemptions().unwrap().is_empty() {
                return;
            }
        }
        panic!("the redemption should reach the Hub once Alex is allowed: Hub bank {}", hub.lock_store().get_time_bank_mins(1001).unwrap());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_laptop_encrypts_home_wifi_once_it_knows_the_hubs_key() {
        let token = "0123456789abcdef0123456789abcdef";
        let (hub, url, sent) = hub_on_recorded_wifi(token).await;
        let spoke = DaemonState::new(Store::open_in_memory().unwrap(), 15, 15);
        hub.lock_store().upsert_sync_device(&spoke.sync.device_id, "laptop", SyncRole::Spoke, "0.18.4", Utc::now()).unwrap();
        let saw_token = || { let mut b = sent.lock().unwrap(); let seen = String::from_utf8_lossy(&b).contains(token); b.clear(); seen };
        let sync = async |trusted: Option<&TrustedHub>, at: &str| post_heartbeat(at, trusted, Some(token), &build_spoke_heartbeat(&spoke)).await;

        // A laptop from an older version, or before its first sync, still connects as it always did.
        let resp = sync(None, &url).await.expect("plain sync");
        assert!(saw_token());

        encrypt_hub_connection(&spoke, &TrustedHub::new(&url, &resp.hub_pin.unwrap()).unwrap()).await;
        let trusted = spoke.trusted_hub(&url).expect("the key is remembered");
        assert_eq!(trusted.pin, hub.hub_pin().unwrap());
        assert!(!saw_token());
        sync(Some(&trusted), &url).await.expect("encrypted sync");
        assert!(!saw_token(), "the household token crossed the Wi-Fi readable");

        // Another machine at the Hub's address gets nothing, and the laptop does not fall back to HTTP.
        let (_other, other_url, other_sent) = hub_on_recorded_wifi(token).await;
        let moved = TrustedHub { hub_url: other_url.clone(), ..trusted.clone() };
        assert!(sync(Some(&moved), &other_url).await.is_err());
        assert!(!String::from_utf8_lossy(&other_sent.lock().unwrap()).contains(token));
        assert_eq!(spoke.trusted_hub(&other_url), None, "a key belongs to one address");
        encrypt_hub_connection(&spoke, &moved).await;
        assert_eq!(spoke.trusted_hub(&url), Some(trusted), "a key that does not work is not remembered");
    }

    /// A laptop paired before devices had their own keys moves to one by itself, without re-pairing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_laptop_on_the_household_key_moves_to_its_own_key() {
        let token = "0123456789abcdef0123456789abcdef";
        let (hub, url, sent) = hub_on_recorded_wifi(token).await;
        let spoke = Arc::new(DaemonState::new(Store::open_in_memory().unwrap(), 15, 15));
        {
            let store = spoke.lock_store();
            store.set_setting("sync_spoke_enabled", "true").unwrap();
            store.set_setting("sync_spoke_hub_url", &url).unwrap();
            store.set_setting("sync_spoke_token", token).unwrap();
        }
        let device = spoke.sync.device_id.clone();
        hub.lock_store().upsert_sync_device(&device, "laptop", SyncRole::Spoke, "0.18.4", Utc::now()).unwrap();
        let own_key = || spoke.get_spoke_device_key();
        let until = async |what: &str, done: &dyn Fn() -> bool| {
            for _ in 0..100 {
                if done() { return; }
                spoke.wake_spoke_sync();
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            panic!("timed out waiting until {what}");
        };
        hub.hub_tls().expect("the Hub's TLS key");
        let backup = tempfile::tempdir().unwrap();
        let backup = backup.path().join("hub.sqlite");
        hub.lock_store().export_sqlite_snapshot(&backup).unwrap();
        spawn_spoke_sync_loop(Arc::clone(&spoke));

        until("the connection is encrypted", &|| spoke.trusted_hub(&url).is_some()).await;
        until("the laptop has its own key", &|| own_key().is_some()).await;
        let first = own_key().unwrap();
        until("the Hub saw it used", &|| hub.lock_store().active_device_key(&device).unwrap().is_some_and(|k| k.confirmed_at.is_some())).await;
        assert!(hub.lock_store().device_left_shared_key(&device).unwrap());
        assert!(!String::from_utf8_lossy(&sent.lock().unwrap()).contains("vsk_"), "a key crossed the Wi-Fi readable");

        // The Hub restored from a backup older than the key: the laptop falls back and gets a new one.
        hub.lock_store().restore_sqlite_snapshot(&backup).unwrap();
        until("the laptop has a new key", &|| own_key().is_some_and(|k| k != first)).await;
        until("the Hub saw the new key used", &|| hub.lock_store().active_device_key(&device).unwrap().is_some_and(|k| k.confirmed_at.is_some())).await;

        // A removed laptop cannot come back on the household key, and a refusal alone never
        // makes a laptop drop its own key.
        hub.lock_store().revoke_device_keys(&device, "laptop", Utc::now()).unwrap();
        let seen = |h: &DaemonState| h.lock_store().list_sync_devices(Utc::now()).unwrap().iter().find(|d| d.device_id == device).map(|d| d.last_seen);
        let before = seen(&hub);
        for _ in 0..5 {
            spoke.wake_spoke_sync();
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        assert_eq!(seen(&hub), before, "a removed laptop still synced");
        assert!(own_key().is_some(), "the laptop dropped its key after a refusal");
        assert!(hub.lock_store().active_device_key(&device).unwrap().is_none());

        // Only its own Hub, in charge and over an encrypted connection, can say that a parent removed the laptop.
        let answer = || *spoke.hub_answer.lock().unwrap();
        assert_eq!(answer(), HubAnswer::Failed, "a refused key alone doesn't mean removed");
        hub.lock_store().remove_sync_device(&device).unwrap();
        until("the laptop knows it was removed", &|| answer() == HubAnswer::Removed).await;
        assert_eq!(spoke.effective_sync_hub_url().as_deref(), Some(url.as_str()), "it stays paired until someone installs Vesper again");
        let trusted = spoke.trusted_hub(&url).unwrap();
        spoke.lock_store().delete_setting("sync_spoke_trusted_hub").unwrap();
        until("an unencrypted answer doesn't count", &|| answer() == HubAnswer::Failed).await;
        spoke.trust_hub(&trusted).unwrap();
        until("the encrypted one does", &|| answer() == HubAnswer::Removed).await;
        // A Hub restored from a backup made before the laptop was paired doesn't know the key.
        hub.lock_store().restore_sqlite_snapshot(&backup).unwrap();
        hub.lock_store().remove_sync_device(&device).unwrap();
        until("a restored Hub can't tell", &|| answer() == HubAnswer::Failed).await;
    }

    /// A laptop with its own key could not move to a new Hub made from a backup older than the key.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_laptop_moves_to_a_hub_restored_from_before_its_own_key() {
        let token = "0123456789abcdef0123456789abcdef";
        let (old_hub, old_url, _) = hub_on_recorded_wifi(token).await;
        let (new_hub, new_url, new_sent) = hub_on_recorded_wifi(token).await;
        let (_stranger, stranger_url, stranger_sent) = hub_on_recorded_wifi(token).await;
        // The new Hub was imported from the old one, so it has the same key; the stranger does not.
        let pin = old_hub.hub_pin().unwrap();
        let tls = old_hub.lock_store().get_setting("hub_tls_identity").unwrap().unwrap();
        new_hub.lock_store().set_setting("hub_tls_identity", &tls).unwrap();
        assert_eq!(new_hub.hub_pin().as_deref(), Some(pin.as_str()));
        let spoke = DaemonState::new(Store::open_in_memory().unwrap(), 15, 15);
        spoke.trust_hub(&TrustedHub::new(&old_url, &pin).unwrap()).unwrap();
        {
            let store = spoke.lock_store();
            store.set_setting("sync_spoke_enabled", "true").unwrap();
            store.set_setting("sync_spoke_hub_url", &old_url).unwrap();
            store.set_setting("sync_spoke_token", token).unwrap();
        }
        let device = spoke.sync.device_id.clone();
        for hub in [&old_hub, &new_hub] {
            hub.lock_store().upsert_sync_device(&device, "laptop", SyncRole::Spoke, "0.18.5", Utc::now()).unwrap();
        }
        let own = old_hub.issue_device_key(Some(&device), "laptop", &[], None).unwrap();
        spoke.set_spoke_device_key(&own);
        let sync_with_old_hub = async || sync_with_hub(&spoke, &old_url, spoke.trusted_hub(&old_url).as_ref(), &build_spoke_heartbeat(&spoke)).await;
        sync_with_old_hub().await.expect("the old Hub knows the laptop's own key");
        let readable = |sent: &std::sync::Mutex<Vec<u8>>| { let b = String::from_utf8_lossy(&sent.lock().unwrap()).to_string(); b.contains("vsk_") || b.contains(token) };

        // Pointed at a machine with another key, the laptop stays and sends nothing readable.
        try_cutover_spoke_hub(&spoke, &old_url, &stranger_url).await;
        assert_eq!(spoke.effective_sync_hub_url().as_deref(), Some(old_url.as_str()));
        assert!(!readable(&stranger_sent), "a key crossed the Wi-Fi readable");

        try_cutover_spoke_hub(&spoke, &old_url, &new_url).await;
        assert!(!readable(&new_sent), "a key crossed the Wi-Fi readable on the way to the new Hub");
        assert_eq!(spoke.trusted_hub(&new_url).map(|t| t.pin), Some(pin), "the laptop keeps encrypting at the new address");
        assert_eq!(spoke.effective_sync_hub_url().as_deref(), Some(new_url.as_str()), "the laptop moved");
        // From then on the old Hub takes no other key, as when a Hub goes back a version and forward again.
        sync_with_old_hub().await.expect("the laptop kept its own key");
    }

    #[test]
    fn hub_key_survives_a_restart_and_only_plain_addresses_use_it() {
        let store = Store::open_in_memory().unwrap();
        let pin = crate::tls::load_or_create(&store).unwrap().pin;
        assert_eq!(crate::tls::load_or_create(&store).unwrap().pin, pin);
        assert_eq!(TrustedHub::new("http://192.168.1.10:8480/", &pin).unwrap().https_url(), "https://192.168.1.10:8480");
        assert_eq!(TrustedHub::new("https://hub.example.ts.net:8443", &pin), None);
        assert_eq!(TrustedHub::new("http://192.168.1.10:8480", "/etc/passwd"), None);
    }

    #[test]
    fn a_device_reporting_impossible_time_cannot_cancel_other_devices_time() {
        let make = |role: SyncRole, id: &str| {
            let mut s = DaemonState::new(Store::open_in_memory().unwrap(), 15, 30);
            s.sync = SyncConfig { role, device_id: id.into(), device_name: id.into(), hub_url: None, sync_token: Some("super-secret-sync-token-1234".into()), interval_secs: 30 };
            s
        };
        let (hub, honest, tampered) = (make(SyncRole::Hub, "hub-pc"), make(SyncRole::Spoke, "laptop-a"), make(SyncRole::Spoke, "laptop-b"));
        let admin = PeerIdentity::synthetic(0, "parent", true);
        for node in [&hub, &honest, &tampered] {
            node.handle_request(&admin, Request::AddChild { username: "alex".into(), uid: Some(2001), display_name: Some("Alex".into()) });
        }
        let today = Local::now().date_naive();
        // Laptop A was on all through the 25-hour day when clocks go back.
        let long_day = 25 * 3600;
        honest.lock_store().record_usage(2001, today, long_day, 0).unwrap();
        honest.lock_store().record_app_usage(2001, today, "steam:413150", "Stardew Valley", Some(FUN_TIME), long_day).unwrap();
        tampered.lock_store().record_usage(2001, today, 20 * 60, 0).unwrap();
        tampered.lock_store().record_app_usage(2001, today, "steam:413150", "Stardew Valley", Some(FUN_TIME), 20 * 60).unwrap();
        let active_on_hub = || match hub.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => children[0].access.active_secs_today,
            other => panic!("unexpected: {other:?}"),
        };
        handle_hub_heartbeat(&hub, build_spoke_heartbeat(&honest), None).unwrap();
        assert_eq!(active_on_hub(), long_day, "a real 25-hour day is not cut short");
        let mut beat = build_spoke_heartbeat(&tampered);
        beat.usage_today.iter_mut().for_each(|u| u.active_secs = 1 << 63);
        beat.app_usage_today.iter_mut().for_each(|a| a.usage.active_secs = 1 << 63);
        handle_hub_heartbeat(&hub, beat, None).unwrap();

        let child = hub.lock_store().get_child_by_username("alex").unwrap().unwrap();
        assert!(hub.lock_store().fun_time_used_secs(&child, today, "") >= long_day, "laptop A's Fun time still counts in full");
        assert!(active_on_hub() >= long_day, "laptop A's screen time still counts");
    }

    #[test]
    fn time_on_a_laptop_waiting_for_a_parents_ok_still_counts_on_the_other_laptop() {
        let make = |role: SyncRole, id: &str| {
            let mut s = DaemonState::new(Store::open_in_memory().unwrap(), 15, 30);
            s.sync = SyncConfig { role, device_id: id.into(), device_name: id.into(), hub_url: None, sync_token: Some("super-secret-sync-token-1234".into()), interval_secs: 30 };
            s
        };
        let (hub, waiting, allowed) = (make(SyncRole::Hub, "hub-pc"), make(SyncRole::Spoke, "laptop-a"), make(SyncRole::Spoke, "laptop-b"));
        let admin = PeerIdentity::synthetic(0, "parent", true);
        for node in [&hub, &waiting, &allowed] {
            node.handle_request(&admin, Request::AddChild { username: "alex".into(), uid: Some(2001), display_name: Some("Alex".into()) });
            node.handle_request(&admin, Request::SetSchedule { username: "alex".into(), schedules: vec![DaySchedule { day_mask: ALL_DAYS_MASK, daily_limit_mins: Some(60), allowed_windows: vec![] }] });
        }
        let today = Local::now().date_naive();
        waiting.lock_store().record_usage(2001, today, 20 * 60, 0).unwrap();
        waiting.lock_store().record_app_usage(2001, today, "flatpak:com.mojang.Minecraft", "Minecraft", Some("games"), 20 * 60).unwrap();
        let alex = vec!["alex".to_string()];

        // Laptop A's key doesn't cover Alex yet; laptop B's does.
        handle_hub_heartbeat(&hub, build_spoke_heartbeat(&waiting), Some(&[])).unwrap();
        let resp = handle_hub_heartbeat(&hub, build_spoke_heartbeat(&allowed), Some(&alex)).unwrap();
        apply_spoke_bundle(&allowed, resp).unwrap();
        match allowed.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => {
                assert_eq!(children[0].access.remaining_secs, Some(40 * 60), "laptop A's 20 minutes count on laptop B");
            }
            other => panic!("unexpected: {other:?}"),
        }
        match hub.handle_request(&admin, Request::GetAppUsage { username: "alex".into(), days: 1 }) {
            Response::Ok { data } => assert!(format!("{data:?}").contains("Minecraft"), "app time counts too: {data:?}"),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn hub_and_spoke_pool_screen_time_without_double_counting() {
        let hub_store = Store::open_in_memory().unwrap();
        let mut hub = DaemonState::new(hub_store, 15, 30);
        hub.sync = SyncConfig {
            role: SyncRole::Hub,
            device_id: "hub-pc".to_string(),
            device_name: "Living Room".to_string(),
            hub_url: None,
            sync_token: Some("super-secret-sync-token-1234".to_string()),
            interval_secs: 30,
        };

        let spoke_store = Store::open_in_memory().unwrap();
        let mut spoke = DaemonState::new(spoke_store, 15, 30);
        spoke.sync = SyncConfig {
            role: SyncRole::Spoke,
            device_id: "laptop-1".to_string(),
            device_name: "Kid Laptop".to_string(),
            hub_url: Some("https://hub.example.ts.net:8443".to_string()),
            sync_token: Some("super-secret-sync-token-1234".to_string()),
            interval_secs: 30,
        };

        let admin = PeerIdentity::synthetic(0, "parent", true);
        // Enroll child on both hub & spoke (60m daily limit)
        for node in [&hub, &spoke] {
            node.handle_request(
                &admin,
                Request::AddChild {
                    username: "alex".to_string(),
                    uid: Some(2001),
                    display_name: Some("Alex".to_string()),
                },
            );
            node.handle_request(
                &admin,
                Request::SetSchedule {
                    username: "alex".to_string(),
                    schedules: vec![DaySchedule {
                        day_mask: ALL_DAYS_MASK,
                        daily_limit_mins: Some(60),
                        allowed_windows: vec![],
                    }],
                },
            );
        }

        // Hub used 20m locally; spoke used 25m locally (+ 15m in Minecraft) -> pooled total should be 45m (15m remaining)!
        let today = Local::now().date_naive();
        hub.lock_store().record_usage(2001, today, 20 * 60, 0).unwrap();
        spoke
            .lock_store()
            .record_usage(2001, today, 25 * 60, 60)
            .unwrap();
        spoke
            .lock_store()
            .record_app_usage(2001, today, "flatpak:com.mojang.Minecraft", "Minecraft", Some("games"), 15 * 60)
            .unwrap();
        spoke
            .lock_store()
            .append_audit(AuditSeverity::Info, "alex", "app_blocked", "flatpak:com.mojang.Minecraft (Minecraft): blocked")
            .unwrap();

        let hb = build_spoke_heartbeat(&spoke);
        let resp = handle_hub_heartbeat(&hub, hb.clone(), None).expect("hub heartbeat");
        // Re-sending the same heartbeat is idempotent (no duplicate audit rows).
        let _ = handle_hub_heartbeat(&hub, hb, None).expect("hub heartbeat replay");
        apply_spoke_bundle(&spoke, resp).expect("apply spoke bundle");

        // Both Hub and Spoke now see 45m active today -> 15m remaining!
        for node in [&hub, &spoke] {
            match node.handle_request(
                &admin,
                Request::GetStatus {
                    username: Some("alex".to_string()),
                },
            ) {
                Response::Ok {
                    data: ResponseData::Status { children, .. },
                } => {
                    assert_eq!(children[0].access.active_secs_today, 45 * 60);
                    assert_eq!(children[0].access.remaining_secs, Some(15 * 60));
                }
                other => panic!("unexpected: {other:?}"),
            }
        }

        // Hub's 7-day Activity Report & App Usage also pool Spoke usage cleanly!
        match hub.handle_request(&admin, Request::GetReport { username: "alex".to_string(), days: 7 }) {
            Response::Ok { data: ResponseData::Report(rep) } => {
                assert_eq!(rep.total_active_secs, 45 * 60);
                assert_eq!(rep.total_idle_secs, 60);
                assert_eq!(rep.days.last().unwrap().active_secs, 45 * 60);
            }
            other => panic!("unexpected report: {other:?}"),
        }
        match hub.handle_request(&admin, Request::GetAppUsage { username: "alex".to_string(), days: 7 }) {
            Response::Ok { data: ResponseData::AppUsage { days, .. } } => {
                assert_eq!(days.len(), 1);
                assert_eq!(days[0].app_label, "Minecraft");
                assert_eq!(days[0].active_secs, 15 * 60);
            }
            other => panic!("unexpected app usage: {other:?}"),
        }
        match hub.handle_request(&admin, Request::GetAudit { limit: 25 }) {
            Response::Ok { data: ResponseData::Audit { entries } } => {
                let blocked: Vec<_> = entries.iter().filter(|e| e.action == "app_blocked").collect();
                assert_eq!(blocked.len(), 1, "expected exactly 1 deduplicated app_blocked audit entry");
                assert!(blocked[0].details.contains("Kid Laptop"));
            }
            other => panic!("unexpected audit: {other:?}"),
        }

        // Website rules sync Hub -> Spoke, and website visits/usage sync Spoke -> Hub!
        let _ = hub.handle_request(
            &admin,
            Request::UpsertWebRule {
                username: "alex".to_string(),
                domain: "https://www.youtube.com/watch?v=123".to_string(),
                action: vesper_common::protocol::WebRuleAction::Limit,
                daily_limit_mins: Some(30),
                pause_mins: None,
            },
        );
        let now = Utc::now();
        let today_str = today.format("%Y-%m-%d").to_string();
        spoke
            .lock_store()
            .upsert_web_domain_usage(
                2001,
                &vesper_common::protocol::WebDomainUsageDay {
                    date: today_str.clone(),
                    domain: "youtube.com".to_string(),
                    visits: 4,
                    active_secs: 12 * 60,
                    last_url: "https://www.youtube.com/watch?v=abc123".to_string(),
                    last_title: "Science Experiments".to_string(),
                    last_visited_at: Some(now),
                },
            )
            .unwrap();
        spoke
            .lock_store()
            .record_web_visit(
                2001,
                &vesper_common::protocol::WebVisitRecord {
                    date: today_str,
                    domain: "youtube.com".to_string(),
                    url: "https://www.youtube.com/watch?v=abc123".to_string(),
                    title: "Science Experiments".to_string(),
                    browser: "Brave".to_string(),
                    visited_at: now,
                },
            )
            .unwrap();

        let hb2 = build_spoke_heartbeat(&spoke);
        let resp2 = handle_hub_heartbeat(&hub, hb2, None).expect("hub heartbeat 2");
        apply_spoke_bundle(&spoke, resp2).expect("apply spoke bundle 2");

        // Spoke received the normalized website rule from Hub
        match spoke.handle_request(&admin, Request::ListWebRules { username: "alex".to_string() }) {
            Response::Ok { data: ResponseData::WebRules { rules, .. } } => {
                assert_eq!(rules.len(), 1);
                assert_eq!(rules[0].domain, "youtube.com");
                assert_eq!(rules[0].daily_limit_mins, Some(30));
            }
            other => panic!("unexpected spoke web rules: {other:?}"),
        }

        // Hub sees pooled domain usage + exact URL visits from Spoke
        match hub.handle_request(&admin, Request::GetWebActivity { username: "alex".to_string(), days: 7 }) {
            Response::Ok { data: ResponseData::WebActivity { domains, visits, rules, .. } } => {
                assert_eq!(rules.len(), 1);
                assert_eq!(domains.len(), 1);
                assert_eq!(domains[0].domain, "youtube.com");
                assert_eq!(domains[0].active_secs, 12 * 60);
                assert_eq!(visits.len(), 1);
                assert_eq!(visits[0].url, "https://www.youtube.com/watch?v=abc123");
                assert_eq!(visits[0].browser, "Brave");
            }
            other => panic!("unexpected hub web activity: {other:?}"),
        }
    }

    #[test]
    fn hub_imports_web_visits_and_domains_for_all_kids_on_multi_kid_spoke() {
        let hub_store = Store::open_in_memory().unwrap();
        let mut hub = DaemonState::new(hub_store, 0, 60);
        hub.sync = SyncConfig {
            role: SyncRole::Hub,
            device_id: "hub-multi".into(),
            device_name: "Hub".into(),
            hub_url: None,
            sync_token: Some("tok".into()),
            interval_secs: 15,
        };
        let spoke_store = Store::open_in_memory().unwrap();
        let mut spoke = DaemonState::new(spoke_store, 0, 60);
        spoke.sync = SyncConfig {
            role: SyncRole::Spoke,
            device_id: "spoke-multi".into(),
            device_name: "Family PC".into(),
            hub_url: Some("http://127.0.0.1:1".into()),
            sync_token: Some("tok".into()),
            interval_secs: 15,
        };
        let admin = PeerIdentity::synthetic(0, "parent", true);
        let today_str = Local::now().date_naive().format("%Y-%m-%d").to_string();
        let now = Utc::now();

        for i in 1..=5u32 {
            let uname = format!("kid{i}");
            hub.lock_store().add_child(2000 + i, &uname, &format!("Kid {i}")).unwrap();
            spoke.lock_store().add_child(3000 + i, &uname, &format!("Kid {i}")).unwrap();
            for d in 0..25u32 {
                let dom = format!("site{d}-kid{i}.example.org");
                spoke
                    .lock_store()
                    .upsert_web_domain_usage(
                        3000 + i,
                        &vesper_common::protocol::WebDomainUsageDay {
                            date: today_str.clone(),
                            domain: dom.clone(),
                            visits: 1,
                            active_secs: 60,
                            last_url: format!("https://{dom}/page"),
                            last_title: format!("Page {d}"),
                            last_visited_at: Some(now),
                        },
                    )
                    .unwrap();
            }
            for v in 0..40i64 {
                let dom = format!("visit-kid{i}.example.org");
                spoke
                    .lock_store()
                    .record_web_visit(
                        3000 + i,
                        &vesper_common::protocol::WebVisitRecord {
                            date: today_str.clone(),
                            domain: dom.clone(),
                            url: format!("https://{dom}/item/{v}"),
                            title: format!("Visit {v}"),
                            browser: "Brave Origin".to_string(),
                            visited_at: now - chrono::Duration::seconds(v),
                        },
                    )
                    .unwrap();
            }
        }

        // 5 kids * 25 domains = 125 domains (> old 100 cap); 5 kids * 40 visits = 200 visits (> old 120 cap).
        let hb = build_spoke_heartbeat(&spoke);
        assert_eq!(hb.web_usage_today.len(), 125);
        assert_eq!(hb.recent_web_visits.len(), 200);
        let _ = handle_hub_heartbeat(&hub, hb, None).expect("hub multi-kid heartbeat");

        for i in 1..=5u32 {
            let uname = format!("kid{i}");
            match hub.handle_request(&admin, Request::GetWebActivity { username: uname.clone(), days: 7 }) {
                Response::Ok { data: ResponseData::WebActivity { domains, visits, .. } } => {
                    assert_eq!(domains.len(), 25, "kid{i} lost domains on Hub sync");
                    assert_eq!(visits.len(), 40, "kid{i} lost visits on Hub sync");
                    assert_eq!(visits[0].browser, "Brave Origin");
                }
                other => panic!("unexpected web activity for {uname}: {other:?}"),
            }
        }
    }

    /// Every device saw every child's rules, usage and Local AI access.
    #[test]
    fn a_device_with_its_own_key_sees_only_its_own_children() {
        let mut hub = DaemonState::new(Store::open_in_memory().unwrap(), 0, 60);
        hub.sync.role = SyncRole::Hub;
        let mut spoke = DaemonState::new(Store::open_in_memory().unwrap(), 0, 60);
        spoke.sync.device_id = "laptop-a".into();
        let admin = PeerIdentity::synthetic(0, "parent", true);
        let today = Local::now().date_naive().format("%Y-%m-%d").to_string();
        let ai = vesper_common::protocol::ChildLocalAiPolicy { enabled: true, ..Default::default() };
        for (i, name) in ["alex", "sam", "kim"].into_iter().enumerate() {
            let uid = 2001 + i as u32;
            hub.lock_store().add_child(uid, name, name).unwrap();
            hub.lock_store().set_child_local_ai(uid, &ai).unwrap();
            if name == "kim" { continue; }
            spoke.lock_store().add_child(uid, name, name).unwrap();
            let usage = vesper_common::protocol::WebDomainUsageDay {
                date: today.clone(), domain: format!("{name}.example.org"), visits: 1, active_secs: 60,
                last_url: format!("https://{name}.example.org/"), last_title: String::new(), last_visited_at: Some(Utc::now()),
            };
            spoke.lock_store().upsert_web_domain_usage(uid, &usage).unwrap();
        }
        let domains = |name: &str| match hub.handle_request(&admin, Request::GetWebActivity { username: name.into(), days: 7 }) {
            Response::Ok { data: ResponseData::WebActivity { domains, .. } } => domains.len(),
            other => panic!("{other:?}"),
        };

        let reply = handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), Some(&["alex".to_string()])).unwrap();
        let seen: Vec<(&str, bool)> = reply.children.iter().map(|b| (b.username.as_str(), b.local_ai.enabled)).collect();
        assert_eq!(seen, [("alex", true), ("sam", false)], "a child the device reports gets limits only; others nothing");
        assert_eq!((domains("alex"), domains("sam")), (1, 1), "time reported for an unconfirmed child counts at once");
        let sam = format!("{:?}", hub.handle_request(&admin, Request::GetWebActivity { username: "sam".into(), days: 7 }));
        assert!(!sam.contains("https://sam.example.org/"), "but which pages waits for a parent's OK: {sam}");

        // The Console lists the child as waiting, and one confirmation lets the laptop manage it fully.
        hub.issue_device_key(Some("laptop-a"), "Laptop A", &["alex".into()], None).unwrap();
        let key = hub.lock_store().active_device_key("laptop-a").unwrap().unwrap();
        assert!(hub.lock_store().confirm_device_key(&key.id, "laptop-a", Utc::now()).unwrap());
        let mut beat = build_spoke_heartbeat(&spoke);
        beat.local_users = vec![vesper_common::protocol::CandidateAccount { username: "sam".into(), uid: 2002, display_name: "Sam".into(), admin: false, password_locked: false, account_expired: false, input_group: false }];
        handle_hub_heartbeat(&hub, beat.clone(), Some(&key.children)).unwrap();
        let waiting = || {
            let devices = hub.lock_store().list_sync_devices(Utc::now()).unwrap();
            let d = devices.iter().find(|d| d.device_id == "laptop-a").unwrap();
            (d.own_key, d.unconfirmed_children.clone())
        };
        assert_eq!(waiting(), (true, vec!["sam".to_string()]));
        let confirm = Request::ConfirmDeviceChild { device_id: "laptop-a".into(), username: "sam".into() };
        assert!(matches!(hub.handle_request(&admin, confirm), Response::Ok { .. }));
        assert_eq!(waiting(), (true, vec![]));
        let key = hub.lock_store().active_device_key("laptop-a").unwrap().unwrap();
        let reply = handle_hub_heartbeat(&hub, beat, Some(&key.children)).unwrap();
        assert!(reply.children.iter().any(|b| b.username == "sam" && b.local_ai.enabled));
        assert_eq!(domains("sam"), 1);

        let reply = handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap();
        assert_eq!(reply.children.len(), 3, "the household key still sees every child");
    }

    #[test]
    fn spoke_requests_clear_and_emit_resolved_event_after_hub_resolution() {
        let hub_store = Store::open_in_memory().unwrap();
        let mut hub = DaemonState::new(hub_store, 0, 60);
        hub.sync = SyncConfig {
            role: SyncRole::Hub,
            device_id: "hub-req".into(),
            device_name: "Hub".into(),
            hub_url: None,
            sync_token: Some("tok-req-1234567890".into()),
            interval_secs: 15,
        };
        let spoke_store = Store::open_in_memory().unwrap();
        let mut spoke = DaemonState::new(spoke_store, 0, 60);
        spoke.sync = SyncConfig {
            role: SyncRole::Spoke,
            device_id: "spoke-req".into(),
            device_name: "Kids PC".into(),
            hub_url: Some("http://127.0.0.1:1".into()),
            sync_token: Some("tok-req-1234567890".into()),
            interval_secs: 15,
        };
        let admin = PeerIdentity::synthetic(0, "parent", true);
        let kid1 = PeerIdentity::synthetic(2001, "alex", false);
        let kid2 = PeerIdentity::synthetic(2002, "maya", false);
        hub.lock_store().add_child(1001, "alex", "Alex").unwrap();
        hub.lock_store().add_child(1002, "maya", "Maya").unwrap();
        spoke.lock_store().add_child(2001, "alex", "Alex").unwrap();
        spoke.lock_store().add_child(2002, "maya", "Maya").unwrap();

        let req1_id = match spoke.handle_request(
            &kid1,
            Request::SubmitRequest {
                kind: vesper_common::protocol::RequestKind::MoreTime,
                target: None,
                requested_mins: 15,
                note: Some("almost done".into()),
            },
        ) {
            Response::Ok { data: ResponseData::Request(r) } => r.id,
            other => panic!("expected Request, got {other:?}"),
        };
        let req2_id = match spoke.handle_request(
            &kid2,
            Request::SubmitRequest {
                kind: vesper_common::protocol::RequestKind::MoreTime,
                target: None,
                requested_mins: 30,
                note: None,
            },
        ) {
            Response::Ok { data: ResponseData::Request(r) } => r.id,
            other => panic!("expected Request, got {other:?}"),
        };

        // Heartbeat 1: requests sync to Hub and remain Pending on both sides.
        let hb1 = build_spoke_heartbeat(&spoke);
        assert_eq!(hb1.pending_requests.len(), 2);
        let resp1 = handle_hub_heartbeat(&hub, hb1, None).unwrap();
        assert!(resp1.resolved_requests.is_empty());
        apply_spoke_bundle(&spoke, resp1).unwrap();
        assert_eq!(spoke.lock_store().pending_request_count(2001).unwrap(), 1);
        assert_eq!(spoke.lock_store().pending_request_count(2002).unwrap(), 1);

        // Parent approves req1 and denies req2 on the Hub.
        assert!(matches!(
            hub.handle_request(&admin, Request::ResolveRequest { request_id: req1_id.clone(), approve: true, override_mins: None }),
            Response::Ok { .. }
        ));
        assert!(matches!(
            hub.handle_request(&admin, Request::ResolveRequest { request_id: req2_id.clone(), approve: false, override_mins: None }),
            Response::Ok { .. }
        ));

        // Subscribe to Spoke events and run Heartbeat 2.
        let mut rx = spoke.subscribe();
        let hb2 = build_spoke_heartbeat(&spoke);
        assert_eq!(hb2.pending_requests.len(), 2);
        let resp2 = handle_hub_heartbeat(&hub, hb2, None).unwrap();
        assert_eq!(resp2.resolved_requests.len(), 2);
        apply_spoke_bundle(&spoke, resp2).unwrap();

        // Spoke clears pending counts and stops resending resolved requests.
        assert_eq!(spoke.lock_store().pending_request_count(2001).unwrap(), 0);
        assert_eq!(spoke.lock_store().pending_request_count(2002).unwrap(), 0);
        assert!(build_spoke_heartbeat(&spoke).pending_requests.is_empty());
        assert_eq!(spoke.lock_store().get_request(&req1_id).unwrap().unwrap().status, RequestStatus::Approved);
        assert_eq!(spoke.lock_store().get_request(&req2_id).unwrap().unwrap().status, RequestStatus::Denied);

        // Both Event::RequestResolved notifications were emitted on the Spoke.
        let mut resolved_seen = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if let Event::RequestResolved { request } = ev {
                resolved_seen.push((request.id, request.status));
            }
        }
        assert!(resolved_seen.contains(&(req1_id, RequestStatus::Approved)));
        assert!(resolved_seen.contains(&(req2_id, RequestStatus::Denied)));
    }

    #[test]
    fn terminal_maint_jobs_are_acked_and_bounded_per_heartbeat() {
        let hub_store = Store::open_in_memory().unwrap();
        let mut hub = DaemonState::new(hub_store, 0, 60);
        hub.sync = SyncConfig {
            role: SyncRole::Hub,
            device_id: "hub-maint".into(),
            device_name: "Hub".into(),
            hub_url: None,
            sync_token: Some("tok-maint-1234567890".into()),
            interval_secs: 15,
        };
        let spoke_store = Store::open_in_memory().unwrap();
        let mut spoke = DaemonState::new(spoke_store, 0, 60);
        spoke.sync = SyncConfig {
            role: SyncRole::Spoke,
            device_id: "spoke-maint".into(),
            device_name: "Kids PC".into(),
            hub_url: Some("http://127.0.0.1:1".into()),
            sync_token: Some("tok-maint-1234567890".into()),
            interval_secs: 15,
        };
        let now = Utc::now();
        for idx in 0..7u32 {
            let job = vesper_common::protocol::MaintJob {
                id: format!("job-{idx}"),
                device_id: "spoke-maint".into(),
                device_name: "Kids PC".into(),
                action: vesper_common::protocol::MaintAction::CheckUpdates,
                source: None,
                package_name: None,
                requested_by: "parent".into(),
                status: MaintJobStatus::Queued,
                exit_code: None,
                summary: None,
                log_tail: String::new(),
                created_at: now + chrono::Duration::seconds(i64::from(idx)),
                started_at: None,
                finished_at: None,
                waits_for: None,
            };
            hub.lock_store().create_maint_job(&job).unwrap();
            spoke.lock_store().create_maint_job(&job).unwrap();
            let big_log = "x".repeat(4096);
            spoke
                .lock_store()
                .update_maint_job(
                    &job.id,
                    MaintJobStatus::Succeeded,
                    Some(0),
                    Some("ok"),
                    &big_log,
                    Some(now),
                    Some(now),
                )
                .unwrap();
        }

        // First heartbeat caps at 5 jobs and Hub acks all 5 terminal jobs.
        let hb1 = build_spoke_heartbeat(&spoke);
        assert_eq!(hb1.maint_job_updates.len(), 5);
        let resp1 = handle_hub_heartbeat(&hub, hb1, None).unwrap();
        assert_eq!(resp1.acked_maint_job_ids.len(), 5);
        apply_spoke_bundle(&spoke, resp1).unwrap();

        // Second heartbeat sends only the remaining 2 unacked jobs.
        let hb2 = build_spoke_heartbeat(&spoke);
        assert_eq!(hb2.maint_job_updates.len(), 2);
        let resp2 = handle_hub_heartbeat(&hub, hb2, None).unwrap();
        assert_eq!(resp2.acked_maint_job_ids.len(), 2);
        apply_spoke_bundle(&spoke, resp2).unwrap();

        // Third heartbeat sends 0 maint jobs (no more repeated 8 KB log_tails).
        let hb3 = build_spoke_heartbeat(&spoke);
        assert!(hb3.maint_job_updates.is_empty());
    }

    #[test]
    fn time_bank_prevents_double_spend_and_preserves_inflight_redemption() {
        let hub_store = Store::open_in_memory().unwrap();
        let mut hub = DaemonState::new(hub_store, 0, 60);
        hub.sync = SyncConfig {
            role: SyncRole::Hub,
            device_id: "hub-bank".into(),
            device_name: "Hub".into(),
            hub_url: None,
            sync_token: Some("tok-bank-1234567890".into()),
            interval_secs: 15,
        };
        let make_spoke = |id: &str, name: &str| {
            let store = Store::open_in_memory().unwrap();
            let mut s = DaemonState::new(store, 0, 60);
            s.sync = SyncConfig {
                role: SyncRole::Spoke,
                device_id: id.into(),
                device_name: name.into(),
                hub_url: Some("http://127.0.0.1:1".into()),
                sync_token: Some("tok-bank-1234567890".into()),
                interval_secs: 15,
            };
            s.lock_store().add_child(2001, "alex", "Alex").unwrap();
            s
        };
        let spoke_a = make_spoke("spoke-a", "Laptop A");
        let spoke_b = make_spoke("spoke-b", "Desktop B");
        let spoke_c = make_spoke("spoke-c", "Tablet C");

        let kid_peer = PeerIdentity::synthetic(2001, "alex", false);
        let sched = vec![DaySchedule { day_mask: ALL_DAYS_MASK, daily_limit_mins: Some(60), allowed_windows: vec![] }];
        hub.lock_store().add_child(1001, "alex", "Alex").unwrap();
        hub.lock_store().set_schedules(1001, &sched).unwrap();
        hub.lock_store().set_time_bank_mins(1001, 30).unwrap();

        // Initial sync gives all three Spokes the 30m balance and schedule.
        for s in [&spoke_a, &spoke_b, &spoke_c] {
            let resp = handle_hub_heartbeat(&hub, build_spoke_heartbeat(s), None).unwrap();
            apply_spoke_bundle(s, resp).unwrap();
            assert_eq!(s.lock_store().get_time_bank_mins(2001).unwrap(), 30);
        }

        // 1. In-flight heartbeat race on Spoke A: capture stale response before kid redeems 15m.
        let inflight_resp = handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke_a), None).unwrap();
        assert!(matches!(
            spoke_a.handle_request(&kid_peer, Request::RedeemTimeBank { username: None, minutes: 15 }),
            Response::Ok { data: ResponseData::TimeBank { balance_mins: 15, .. } }
        ));
        // Applying the stale in-flight Hub bundle must NOT wipe the local grant or restore 30m.
        apply_spoke_bundle(&spoke_a, inflight_resp).unwrap();
        assert_eq!(spoke_a.lock_store().get_time_bank_mins(2001).unwrap(), 15);
        assert_eq!(spoke_a.lock_store().active_grants(2001, Utc::now()).unwrap().len(), 1);

        // Give kid a 10m overshoot deficit on Hub before Spoke A syncs its 15m redemption,
        // verifying Hub applies effective_screen_time_grant_mins (15 + 10 = 25m).
        let today = Local::now().date_naive();
        hub.lock_store().record_usage(1001, today, 70 * 60, 0).unwrap();
        let resp_a2 = handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke_a), None).unwrap();
        assert_eq!(resp_a2.acked_bank_redemption_ids.len(), 1);
        apply_spoke_bundle(&spoke_a, resp_a2).unwrap();
        assert_eq!(hub.lock_store().get_time_bank_mins(1001).unwrap(), 15);
        let hub_grants_after_a = hub.lock_store().active_grants(1001, Utc::now()).unwrap();
        assert_eq!(hub_grants_after_a.len(), 1);
        assert_eq!(hub_grants_after_a[0].delta_mins, 25);

        // 2. Partial cap on Spoke B: offline Spoke B still thinks balance is 30m and redeems 30m,
        // but Hub only has 15m left -> Hub caps grant to 15m and zeroes balance.
        assert!(matches!(
            spoke_b.handle_request(&kid_peer, Request::RedeemTimeBank { username: None, minutes: 30 }),
            Response::Ok { data: ResponseData::TimeBank { balance_mins: 0, .. } }
        ));
        let resp_b = handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke_b), None).unwrap();
        assert_eq!(resp_b.acked_bank_redemption_ids.len(), 1);
        apply_spoke_bundle(&spoke_b, resp_b).unwrap();
        assert_eq!(hub.lock_store().get_time_bank_mins(1001).unwrap(), 0);
        let hub_grants_after_b = hub.lock_store().active_grants(1001, Utc::now()).unwrap();
        assert_eq!(hub_grants_after_b.len(), 2);
        let b_grant = hub_grants_after_b.iter().find(|g| g.id != hub_grants_after_a[0].id).unwrap();
        assert_eq!(b_grant.delta_mins, 15);

        // 3. Full double-spend rejection on Spoke C: Hub balance is now 0m; Spoke C redeems 15m offline.
        // Hub rejects (0m granted), acks the redemption ID, and Spoke C converges to Hub's grants.
        assert!(matches!(
            spoke_c.handle_request(&kid_peer, Request::RedeemTimeBank { username: None, minutes: 15 }),
            Response::Ok { data: ResponseData::TimeBank { balance_mins: 15, .. } }
        ));
        let resp_c = handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke_c), None).unwrap();
        assert_eq!(resp_c.acked_bank_redemption_ids.len(), 1);
        apply_spoke_bundle(&spoke_c, resp_c).unwrap();
        assert_eq!(hub.lock_store().get_time_bank_mins(1001).unwrap(), 0);
        assert_eq!(spoke_c.lock_store().get_time_bank_mins(2001).unwrap(), 0);
        assert_eq!(hub.lock_store().active_grants(1001, Utc::now()).unwrap().len(), 2);
        assert_eq!(spoke_c.lock_store().active_grants(2001, Utc::now()).unwrap().len(), 2);
        assert!(build_spoke_heartbeat(&spoke_c).bank_redemptions.is_empty());
    }

    #[test]
    fn wrong_pins_on_a_laptop_alert_the_parent_once() {
        let mut hub = DaemonState::new(Store::open_in_memory().unwrap(), 0, 60);
        hub.sync.role = SyncRole::Hub;
        let mut spoke = DaemonState::new(Store::open_in_memory().unwrap(), 0, 60);
        spoke.sync = SyncConfig { role: SyncRole::Spoke, device_id: "laptop".into(), device_name: "Den PC".into(), ..spoke.sync };
        hub.lock_store().add_child(1001, "alex", "Alex").unwrap();
        spoke.lock_store().add_child(2001, "alex", "Alex").unwrap();
        let parent = PeerIdentity::synthetic(1000, "pat", true);
        assert!(matches!(spoke.handle_request(&parent, Request::SetParentPin { pin: "246810".into(), current_pin: None }), Response::Ok { .. }));
        let mut events = hub.subscribe();
        let mut alerts = || {
            handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap();
            std::iter::from_fn(|| events.try_recv().ok())
                .filter_map(|e| match e { Event::SecurityAlert { message, .. } => Some(message), _ => None })
                .collect::<Vec<_>>()
        };
        let kid = PeerIdentity::synthetic(2001, "alex", false);
        let guess = || spoke.handle_request(&kid, Request::VerifyPinUnlock { pin: "000000".into(), grant_mins: 30, username: None, target: None });
        guess();
        guess();
        assert!(alerts().is_empty(), "two typos are not an alert");
        guess();
        let sent = alerts();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].contains("Alex"), "{}", sent[0]);
        assert!(alerts().is_empty(), "the next sync must not repeat it");
        // The laptop's own parent page names no child.
        for _ in 0..3 {
            assert!(spoke.verify_web_pin_login("000000", None).is_err());
        }
        assert_eq!(alerts(), ["Several wrong PIN tries on the parent page of Den PC"]);
        assert!(alerts().is_empty(), "the next sync must not repeat it");
    }

    #[test]
    fn wrong_pin_alerts_are_worded_by_the_hub_and_come_once_per_child() {
        let mut hub = DaemonState::new(Store::open_in_memory().unwrap(), 0, 60);
        hub.sync.role = SyncRole::Hub;
        hub.lock_store().add_child(1001, "alex", "Alex").unwrap();
        hub.lock_store().add_child(1002, "sam", "Sam").unwrap();
        let mut events = hub.subscribe();
        let mut sync = |device: &str, name: &str, actor: &str, bound: Option<&[String]>| {
            let action = if actor == "web-login" { "web_pin_failed" } else { "pin_unlock_failed" };
            let mut spoke = DaemonState::new(Store::open_in_memory().unwrap(), 0, 60);
            spoke.sync = SyncConfig { role: SyncRole::Spoke, device_id: device.into(), device_name: name.into(), ..spoke.sync };
            let mut hb = build_spoke_heartbeat(&spoke);
            hb.recent_events = (0..25).map(|i| vesper_common::protocol::SyncedAuditEvent {
                event_key: format!("{device}-{actor}-{i}"),
                timestamp: Utc::now(),
                severity: AuditSeverity::Severe,
                actor: actor.into(),
                action: action.into(),
                details: "the laptop's own details".into(),
            }).collect();
            handle_hub_heartbeat(&hub, hb, bound).unwrap();
            std::iter::from_fn(|| events.try_recv().ok())
                .filter_map(|e| match e { Event::SecurityAlert { message, .. } => Some(message), _ => None })
                .collect::<Vec<_>>()
        };
        let alex = ["alex".to_string()];
        assert_eq!(sync("a", "Den PC", "sam", Some(&alex)), [""; 0], "Sam isn't allowed on this laptop");
        assert_eq!(sync("a", "Den PC", "nobody", None), [""; 0]);
        assert_eq!(sync("a", "Den PC", "alex", Some(&alex)), ["Several wrong PIN tries on a computer Alex uses"]);
        assert_eq!(sync("b", "Den PC", "alex", None), [""; 0], "one alert per child in ten minutes, from any laptop");
        assert_eq!(sync("b", "Loft PC", "sam", None), ["Several wrong PIN tries on a computer Sam uses"]);
        // Without a child in the entry, the alert names the device, once in ten minutes for each.
        assert_eq!(sync("a", "Den PC", "web-login", Some(&alex)), ["Several wrong PIN tries on the parent page of Den PC"]);
        assert_eq!(sync("a", "Den PC", "tablet", None), [""; 0]);
        assert_eq!(sync("t", "Tab\n one", "tablet", None), ["Several wrong PIN tries on the tablet Tab one"]);
        assert_eq!(sync("old", &"x".repeat(200), "parent-pin", None), [format!("Several wrong PIN tries on the tablet {}", "x".repeat(64))], "as tablets up to 0.18.7 name it");
    }

    #[test]
    fn fun_time_is_pooled_across_laptops_and_older_versions_still_limit_each_app() {
        let mut hub = DaemonState::new(Store::open_in_memory().unwrap(), 0, 60);
        hub.sync.role = SyncRole::Hub;
        hub.sync.device_id = "hub".into();
        let laptop = |id: &str| {
            let mut s = DaemonState::new(Store::open_in_memory().unwrap(), 0, 60);
            s.sync = SyncConfig { role: SyncRole::Spoke, device_id: id.into(), ..s.sync };
            s.lock_store().add_child(2001, "alex", "Alex").unwrap();
            s
        };
        let (a, b, old) = (laptop("a"), laptop("b"), laptop("old"));
        hub.lock_store().add_child(1001, "alex", "Alex").unwrap();
        hub.lock_store().set_fun_time(1001, FunTime { weekday_mins: 45, weekend_mins: 45 }).unwrap();
        hub.lock_store().add_app_rule(NewAppRule {
            child_uid: 1001, label: "All Games", match_type: AppMatchType::Category, match_value: "games",
            action: AppAction::Limit, daily_limit_mins: None, allowed_day_mask: None, allowed_window: None,
        }).unwrap();
        for (domain, mins) in [("youtube.com", None), ("chess.com", Some(10))] {
            hub.lock_store().upsert_web_rule(1001, domain, WebRuleAction::Limit, mins, None).unwrap();
        }
        let sync = |spoke: &DaemonState| {
            let resp = handle_hub_heartbeat(&hub, build_spoke_heartbeat(spoke), None).unwrap();
            apply_spoke_bundle(spoke, resp).unwrap();
        };
        let today = Local::now().date_naive();
        let used = |s: &DaemonState| {
            let store = s.lock_store();
            store.fun_time_used_secs(&store.list_children().unwrap()[0], today, &s.sync.device_id)
        };
        [&a, &b].into_iter().for_each(&sync);
        a.lock_store().record_app_usage(2001, today, FUN_TIME_KEY, "Fun time", Some(FUN_TIME), 600).unwrap();
        for domain in ["youtube.com", "chess.com"] {
            let visit = serde_json::json!({ "date": today.to_string(), "domain": domain, "visits": 1, "active_secs": 120 });
            a.lock_store().upsert_web_domain_usage(2001, &serde_json::from_value(visit).unwrap()).unwrap();
        }
        b.lock_store().record_app_usage(2001, today, FUN_TIME_KEY, "Fun time", Some(FUN_TIME), 300).unwrap();
        for _ in 0..2 {
            [&a, &b].into_iter().for_each(&sync);
        }
        assert_eq!([&a, &b, &hub].map(used), [1020; 3], "10m of games and 2m of YouTube on one laptop, 5m of games on the other");
        let store = b.lock_store();
        assert_eq!(store.get_fun_time(2001).weekday_mins, 45);
        assert!(store.list_app_rules(2001).unwrap()[0].in_fun_time());
        assert_eq!(store.list_web_rules(2001).unwrap().iter().map(|r| r.daily_limit_mins).collect::<Vec<_>>(), [Some(10), None]);
        drop(store);

        // An older laptop does not know the Fun time fields, and an older Hub does not send them.
        let mut reply = serde_json::to_value(handle_hub_heartbeat(&hub, build_spoke_heartbeat(&old), None).unwrap()).unwrap();
        let child = reply["children"][0].as_object_mut().unwrap();
        assert!(child.remove("fun_time").is_some() && child.remove("fun_time_rule_ids").is_some());
        apply_spoke_bundle(&old, serde_json::from_value(reply).unwrap()).unwrap();
        let store = old.lock_store();
        assert_eq!(store.list_app_rules(2001).unwrap()[0].daily_limit_mins, Some(45));
        assert_eq!(store.list_web_rules(2001).unwrap().iter().map(|r| r.daily_limit_mins).collect::<Vec<_>>(), [Some(10), Some(45)]);
    }

    #[test]
    fn a_websites_own_limit_is_shared_by_a_childs_laptops_and_an_older_one_limits_alone() {
        let mut hub = DaemonState::new(Store::open_in_memory().unwrap(), 0, 60);
        hub.sync.role = SyncRole::Hub;
        hub.sync.device_id = "hub".into();
        let laptop = |id: &str| {
            let mut s = DaemonState::new(Store::open_in_memory().unwrap(), 0, 60);
            s.sync = SyncConfig { role: SyncRole::Spoke, device_id: id.into(), ..s.sync };
            s.lock_store().add_child(2001, "alex", "Alex").unwrap();
            s
        };
        let (a, b, old) = (laptop("a"), laptop("b"), laptop("old"));
        hub.lock_store().add_child(1001, "alex", "Alex").unwrap();
        hub.lock_store().add_child(1002, "sam", "Sam").unwrap();
        hub.lock_store().set_fun_time(1001, FunTime { weekday_mins: 45, weekend_mins: 45 }).unwrap();
        for (domain, mins) in [("chess.com", Some(5)), ("youtube.com", None)] {
            hub.lock_store().upsert_web_rule(1001, domain, WebRuleAction::Limit, mins, None).unwrap();
        }
        let today = Local::now().date_naive();
        let visit = |s: &DaemonState, uid: u32, domain: &str, secs: u64| {
            let u = serde_json::json!({ "date": today.to_string(), "domain": domain, "visits": 1, "active_secs": secs, "last_url": "https://chess.com/play", "last_title": "Chess" });
            s.lock_store().upsert_web_domain_usage(uid, &serde_json::from_value(u).unwrap()).unwrap();
        };
        let sync = |spoke: &DaemonState| {
            let resp = handle_hub_heartbeat(&hub, build_spoke_heartbeat(spoke), None).unwrap();
            apply_spoke_bundle(spoke, resp).unwrap();
        };
        let site = |s: &DaemonState| {
            let status = s.handle_request(&PeerIdentity::synthetic(0, "parent", true), Request::GetStatus { username: Some("alex".into()) });
            let Response::Ok { data: ResponseData::Status { children, .. } } = status else { panic!("{status:?}") };
            let limit = children[0].active_app_limits.iter().find(|l| l.match_value == "chess.com").unwrap();
            (limit.used_secs_today, limit.allowed_now)
        };
        [&a, &b, &old].into_iter().for_each(&sync);
        visit(&a, 2001, "chess.com", 120);
        visit(&a, 2001, "youtube.com", 60);
        visit(&b, 2001, "chess.com", 90);
        visit(&hub, 1001, "chess.com", 30);
        visit(&hub, 1002, "chess.com", 1000);
        for _ in 0..3 {
            [&a, &b].into_iter().for_each(&sync);
        }
        assert_eq!([&a, &b, &hub].map(site), [(240, true); 3], "each device's time counts once, and a sister's not at all");

        // An older laptop doesn't know the time from the others. Its own still counts.
        let mut reply = serde_json::to_value(handle_hub_heartbeat(&hub, build_spoke_heartbeat(&old), None).unwrap()).unwrap();
        let sent = reply["children"].as_array_mut().unwrap().iter_mut().find(|c| c["username"] == "alex").unwrap().as_object_mut().unwrap();
        assert_eq!(sent.remove("other_devices_web_usage").unwrap(), serde_json::json!([
            { "date": today.to_string(), "domain": "chess.com", "visits": 0, "active_secs": 240, "last_url": "", "last_title": "", "last_visited_at": null }
        ]), "only the time, and only for a website with its own limit");
        apply_spoke_bundle(&old, serde_json::from_value(reply).unwrap()).unwrap();
        visit(&old, 2001, "chess.com", 60);
        assert_eq!(site(&old), (60, true));

        // Its minute is the last one of the five: the others stop too, and the older laptop goes on until its own five are used.
        let _ = handle_hub_heartbeat(&hub, build_spoke_heartbeat(&old), None).unwrap();
        [&a, &b].into_iter().for_each(&sync);
        assert_eq!([&a, &b, &hub].map(site), [(300, false); 3]);
        visit(&old, 2001, "chess.com", 300);
        assert_eq!(site(&old), (300, false));

        // Moved to Fun time, its time from the other devices counts there once.
        let _ = handle_hub_heartbeat(&hub, build_spoke_heartbeat(&old), None).unwrap();
        hub.lock_store().upsert_web_rule(1001, "chess.com", WebRuleAction::Limit, None, None).unwrap();
        [&a, &b, &a].into_iter().for_each(&sync);
        for s in [&a, &b, &hub] {
            let store = s.lock_store();
            let child = store.list_children().unwrap().remove(0);
            assert_eq!(store.fun_time_used_secs(&child, today, &s.sync.device_id), 120 + 60 + 90 + 30 + 300, "{}", s.sync.device_id);
        }
    }

    #[test]
    fn laptops_older_than_mobile_app_rules_are_not_sent_them() {
        let mut hub = DaemonState::new(Store::open_in_memory().unwrap(), 0, 60);
        hub.sync.role = SyncRole::Hub;
        let mut spoke = DaemonState::new(Store::open_in_memory().unwrap(), 0, 60);
        spoke.sync.role = SyncRole::Spoke;
        spoke.sync.device_id = "laptop".into();
        hub.lock_store().add_child(1001, "alex", "Alex").unwrap();
        for (match_type, match_value) in [(AppMatchType::Binary, "steam"), (AppMatchType::AndroidPackage, "com.example.game"), (AppMatchType::AppleBundleId, "com.example.Game")] {
            hub.lock_store().add_app_rule(NewAppRule {
                child_uid: 1001, label: match_value, match_type, match_value,
                action: AppAction::Block, daily_limit_mins: None, allowed_day_mask: None, allowed_window: None,
            }).unwrap();
        }
        // Up to 0.15.2, one rule type a laptop does not know makes it reject the whole update.
        for (version, rules) in [("0.15.2", 1), ("0.16.0", 3), (env!("CARGO_PKG_VERSION"), 3)] {
            let mut beat = build_spoke_heartbeat(&spoke);
            beat.version = version.into();
            assert_eq!(handle_hub_heartbeat(&hub, beat, None).unwrap().children[0].app_rules.len(), rules, "{version}");
        }
    }

    #[test]
    fn time_bank_minutes_redeemed_and_played_offline_count_once() {
        let config = |role, id: &str| SyncConfig {
            role, device_id: id.into(), device_name: id.into(), hub_url: Some("http://127.0.0.1:1".into()),
            sync_token: Some("tok-offline-1234567890".into()), interval_secs: 15,
        };
        let mut hub = DaemonState::new(Store::open_in_memory().unwrap(), 0, 60);
        hub.sync = config(SyncRole::Hub, "hub");
        let mut spoke = DaemonState::new(Store::open_in_memory().unwrap(), 0, 60);
        spoke.sync = config(SyncRole::Spoke, "laptop");
        spoke.lock_store().add_child(2001, "alex", "Alex").unwrap();
        let sched = vec![DaySchedule { day_mask: ALL_DAYS_MASK, daily_limit_mins: Some(60), allowed_windows: vec![] }];
        hub.lock_store().add_child(1001, "alex", "Alex").unwrap();
        hub.lock_store().set_schedules(1001, &sched).unwrap();
        hub.lock_store().set_time_bank_mins(1001, 30).unwrap();
        let sync = || apply_spoke_bundle(&spoke, handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap()).unwrap();
        sync();

        // Offline: use the 60 minute limit, redeem 30 minutes and play 25 of them.
        let today = Local::now().date_naive();
        spoke.lock_store().record_usage(2001, today, 60 * 60, 0).unwrap();
        let kid = PeerIdentity::synthetic(2001, "alex", false);
        assert!(matches!(
            spoke.handle_request(&kid, Request::RedeemTimeBank { username: None, minutes: 30 }),
            Response::Ok { data: ResponseData::TimeBank { balance_mins: 0, .. } }
        ));
        spoke.lock_store().record_usage(2001, today, 25 * 60, 0).unwrap();
        sync();

        for (state, uid) in [(&hub, 1001), (&spoke, 2001)] {
            let grants = state.lock_store().active_grants(uid, Utc::now()).unwrap();
            assert_eq!(grants.iter().map(|g| g.delta_mins).collect::<Vec<_>>(), [30], "5 of the 30 minutes are left, not 30");
        }
    }

    #[test]
    fn request_rate_limits_sync_across_hub_and_multiple_spokes_and_block_bypass() {
        let hub_store = Store::open_in_memory().unwrap();
        let mut hub = DaemonState::new(hub_store, 0, 60);
        hub.sync = SyncConfig {
            role: SyncRole::Hub,
            device_id: "hub-rl".into(),
            device_name: "Hub".into(),
            hub_url: None,
            sync_token: Some("tok-rl-1234567890".into()),
            interval_secs: 15,
        };
        let make_spoke = |id: &str, name: &str| {
            let store = Store::open_in_memory().unwrap();
            let mut s = DaemonState::new(store, 0, 60);
            s.sync = SyncConfig {
                role: SyncRole::Spoke,
                device_id: id.into(),
                device_name: name.into(),
                hub_url: Some("http://127.0.0.1:1".into()),
                sync_token: Some("tok-rl-1234567890".into()),
                interval_secs: 15,
            };
            s.lock_store().add_child(2001, "alex", "Alex").unwrap();
            s
        };
        let spoke_a = make_spoke("spoke-a", "Laptop A");
        let spoke_b = make_spoke("spoke-b", "Desktop B");

        let admin = PeerIdentity::synthetic(0, "parent", true);
        let kid_spoke = PeerIdentity::synthetic(2001, "alex", false);
        let kid_hub = PeerIdentity::synthetic(1001, "alex", false);
        let sched = vec![DaySchedule {
            day_mask: ALL_DAYS_MASK,
            daily_limit_mins: Some(60),
            allowed_windows: vec![],
        }];
        hub.lock_store().add_child(1001, "alex", "Alex").unwrap();
        hub.lock_store().set_schedules(1001, &sched).unwrap();
        let today = Local::now().date_naive();
        hub.lock_store().record_usage(1001, today, 60 * 60, 0).unwrap();

        // Initial sync so both Spokes have the 60m schedule and pooled 60m usage.
        for s in [&spoke_a, &spoke_b] {
            let resp = handle_hub_heartbeat(&hub, build_spoke_heartbeat(s), None).unwrap();
            apply_spoke_bundle(s, resp).unwrap();
        }

        // 1. Kid submits req1 (+30m) on Spoke A -> Spoke A immediately blocks a second local request.
        let req1_id = match spoke_a.handle_request(
            &kid_spoke,
            Request::SubmitRequest {
                kind: vesper_common::protocol::RequestKind::MoreTime,
                target: None,
                requested_mins: 30,
                note: Some("Finishing quest".into()),
            },
        ) {
            Response::Ok { data: ResponseData::Request(r) } => r.id,
            other => panic!("expected Spoke A request ok, got {other:?}"),
        };
        assert!(matches!(
            spoke_a.handle_request(
                &kid_spoke,
                Request::SubmitRequest {
                    kind: vesper_common::protocol::RequestKind::MoreTime,
                    target: None,
                    requested_mins: 15,
                    note: None,
                },
            ),
            Response::Error { code: vesper_common::protocol::ErrorCode::RateLimited, .. }
        ));

        // 2. While Spoke B is still offline (before syncing), kid also submits req2 on Spoke B.
        let req2_id = match spoke_b.handle_request(
            &kid_spoke,
            Request::SubmitRequest {
                kind: vesper_common::protocol::RequestKind::MoreTime,
                target: None,
                requested_mins: 30,
                note: Some("Offline bypass attempt".into()),
            },
        ) {
            Response::Ok { data: ResponseData::Request(r) } => r.id,
            other => panic!("expected offline Spoke B local request ok, got {other:?}"),
        };

        // 3. Spoke A syncs first -> Hub accepts req1.
        let resp_a1 = handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke_a), None).unwrap();
        assert!(resp_a1.children[0].has_pending_request);
        apply_spoke_bundle(&spoke_a, resp_a1).unwrap();

        // Hub itself now rejects a local request from the same kid.
        assert!(matches!(
            hub.handle_request(
                &kid_hub,
                Request::SubmitRequest {
                    kind: vesper_common::protocol::RequestKind::MoreTime,
                    target: None,
                    requested_mins: 15,
                    note: None,
                },
            ),
            Response::Error { code: vesper_common::protocol::ErrorCode::RateLimited, .. }
        ));

        // 4. Spoke B syncs next -> Hub REJECTS duplicate req2, returns Expired resolution, and
        //    sets has_pending_request=true on Spoke B so Spoke B also blocks further requests!
        let resp_b1 = handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke_b), None).unwrap();
        assert_eq!(hub.lock_store().pending_request_count(1001).unwrap(), 1);
        assert!(hub.lock_store().get_request(&req2_id).unwrap().is_none());
        assert!(resp_b1.resolved_requests.iter().any(|r| {
            r.id == req2_id
                && r.status == RequestStatus::Expired
                && r.resolved_by.as_deref() == Some("rate-limit")
        }));
        assert!(resp_b1.children[0].has_pending_request);
        apply_spoke_bundle(&spoke_b, resp_b1).unwrap();
        assert_eq!(spoke_b.lock_store().get_request(&req2_id).unwrap().unwrap().status, RequestStatus::Expired);
        assert!(build_spoke_heartbeat(&spoke_b).pending_requests.is_empty());
        assert!(matches!(
            spoke_b.handle_request(
                &kid_spoke,
                Request::SubmitRequest {
                    kind: vesper_common::protocol::RequestKind::MoreTime,
                    target: None,
                    requested_mins: 15,
                    note: None,
                },
            ),
            Response::Error { code: vesper_common::protocol::ErrorCode::RateLimited, .. }
        ));

        // 5. Parent approves req1 (+30m MoreTime) on Hub -> syncs cooldown to both Spoke A and Spoke B.
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::ResolveRequest {
                    request_id: req1_id.clone(),
                    approve: true,
                    override_mins: None,
                },
            ),
            Response::Ok { .. }
        ));
        for s in [&spoke_a, &spoke_b] {
            let resp = handle_hub_heartbeat(&hub, build_spoke_heartbeat(s), None).unwrap();
            assert!(!resp.children[0].has_pending_request);
            assert!(resp.children[0].request_cooldown.is_some());
            apply_spoke_bundle(s, resp).unwrap();
            // Both Spokes now block requests locally with ApprovedCooldown!
            match s.handle_request(&kid_spoke, Request::GetStatus { username: None }) {
                Response::Ok { data: ResponseData::Status { children, .. } } => {
                    let elig = &children[0].request_eligibility;
                    assert!(!elig.allowed);
                    assert_eq!(
                        elig.reason,
                        Some(vesper_common::protocol::RequestBlockReason::ApprovedCooldown)
                    );
                    assert_eq!(elig.wait_secs, 20 * 60);
                }
                other => panic!("unexpected spoke status: {other:?}"),
            }
            assert!(matches!(
                s.handle_request(
                    &kid_spoke,
                    Request::SubmitRequest {
                        kind: vesper_common::protocol::RequestKind::UnlockApp,
                        target: Some("steam:413150".into()),
                        requested_mins: 30,
                        note: None,
                    },
                ),
                Response::Error { code: vesper_common::protocol::ErrorCode::RateLimited, .. }
            ));
        }

        // 6. Forged/older-Spoke heartbeat trying to sneak a new pending request during cooldown is rejected on Hub.
        let mut forged_hb = build_spoke_heartbeat(&spoke_a);
        forged_hb.pending_requests.push(vesper_common::protocol::TimeRequest {
            id: "forged-during-cooldown".into(),
            child_uid: 2001,
            username: "alex".into(),
            kind: vesper_common::protocol::RequestKind::UnlockApp,
            target: Some("category:games".into()),
            requested_mins: 30,
            note: None,
            status: RequestStatus::Pending,
            created_at: Utc::now(),
            resolved_at: None,
            resolved_by: None,
        });
        let forged_resp = handle_hub_heartbeat(&hub, forged_hb, None).unwrap();
        assert_eq!(hub.lock_store().pending_request_count(1001).unwrap(), 0);
        assert!(forged_resp.resolved_requests.iter().any(|r| {
            r.id == "forged-during-cooldown" && r.status == RequestStatus::Expired
        }));

        // 7. Kid uses 20m of active time on Spoke A (now 10m left of the +30m grant) -> eligible again on BOTH Spoke A and Hub!
        spoke_a.lock_store().record_usage(2001, today, 20 * 60, 0).unwrap();
        let req3_id = match spoke_a.handle_request(
            &kid_spoke,
            Request::SubmitRequest {
                kind: vesper_common::protocol::RequestKind::UnlockApp,
                target: Some("steam:413150".into()),
                requested_mins: 30,
                note: Some("10m left now".into()),
            },
        ) {
            Response::Ok { data: ResponseData::Request(r) } => r.id,
            other => panic!("expected request at 10m remaining on Spoke A, got {other:?}"),
        };
        let resp_a_after = handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke_a), None).unwrap();
        assert!(resp_a_after.resolved_requests.is_empty());
        assert_eq!(hub.lock_store().pending_request_count(1001).unwrap(), 1);
        assert!(hub.lock_store().get_request(&req3_id).unwrap().is_some());

        // 8. Parent approves the UnlockApp (+30m) on Hub -> wall-clock cooldown syncs to Spoke B too.
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::ResolveRequest {
                    request_id: req3_id.clone(),
                    approve: true,
                    override_mins: None,
                },
            ),
            Response::Ok { .. }
        ));
        let resp_b_unlock = handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke_b), None).unwrap();
        let synced_cd = resp_b_unlock.children[0]
            .request_cooldown
            .as_ref()
            .expect("wall-clock UnlockApp cooldown synced to Spoke B");
        assert_eq!(synced_cd.kind, vesper_common::protocol::RequestKind::UnlockApp);
        assert_eq!(synced_cd.target.as_deref(), Some("steam:413150"));
        apply_spoke_bundle(&spoke_b, resp_b_unlock).unwrap();
        match spoke_b.handle_request(&kid_spoke, Request::GetStatus { username: None }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => {
                let elig = &children[0].request_eligibility;
                assert!(!elig.allowed);
                assert_eq!(
                    elig.reason,
                    Some(vesper_common::protocol::RequestBlockReason::ApprovedCooldown)
                );
                assert!(elig.retry_at.is_some());
                assert!(elig.wait_secs >= 19 * 60 && elig.wait_secs <= 20 * 60);
            }
            other => panic!("unexpected spoke_b status after unlock approval: {other:?}"),
        }

        // 9. Older/rogue Spoke sending two pending requests for one child in a SINGLE heartbeat:
        //    Hub accepts at most one and rejects the second with Expired (rate-limit).
        hub.lock_store().set_child_request_cooldown(1001, None).unwrap();
        let mut multi_hb = build_spoke_heartbeat(&spoke_b);
        let now_ts = Utc::now();
        multi_hb.pending_requests = vec![
            vesper_common::protocol::TimeRequest {
                id: "burst-1".into(),
                child_uid: 2001,
                username: "alex".into(),
                kind: vesper_common::protocol::RequestKind::DowntimeBypass,
                target: None,
                requested_mins: 15,
                note: None,
                status: RequestStatus::Pending,
                created_at: now_ts,
                resolved_at: None,
                resolved_by: None,
            },
            vesper_common::protocol::TimeRequest {
                id: "burst-2".into(),
                child_uid: 2001,
                username: "alex".into(),
                kind: vesper_common::protocol::RequestKind::DowntimeBypass,
                target: None,
                requested_mins: 30,
                note: None,
                status: RequestStatus::Pending,
                created_at: now_ts,
                resolved_at: None,
                resolved_by: None,
            },
        ];
        let multi_resp = handle_hub_heartbeat(&hub, multi_hb, None).unwrap();
        assert_eq!(hub.lock_store().pending_request_count(1001).unwrap(), 1);
        assert!(hub.lock_store().get_request("burst-1").unwrap().is_some());
        assert!(hub.lock_store().get_request("burst-2").unwrap().is_none());
        assert!(multi_resp.resolved_requests.iter().any(|r| {
            r.id == "burst-2"
                && r.status == RequestStatus::Expired
                && r.resolved_by.as_deref() == Some("rate-limit")
        }));
    }

    #[test]
    fn local_ai_hub_spoke_sync_enforces_key_isolation_wheel_demotion_and_spoke_wipe() {
        use vesper_common::auth::PeerIdentity;
        use vesper_common::protocol::{
            ChildLocalAiPolicy, ErrorCode, LocalAiHarness, LocalAiModelInfo, Request, Response,
            ResponseData,
        };

        let hub_store = vesper_common::db::Store::open_in_memory().unwrap();
        let spoke_store = vesper_common::db::Store::open_in_memory().unwrap();
        let mut hub = DaemonState::new(hub_store, 15, 30);
        hub.sync = SyncConfig {
            role: SyncRole::Hub,
            device_id: "hub-1".into(),
            device_name: "Parent Hub".into(),
            hub_url: None,
            sync_token: Some("0123456789abcdef0123456789abcdef".into()),
            interval_secs: 30,
        };
        let mut spoke = DaemonState::new(spoke_store, 15, 30);
        spoke.sync = SyncConfig {
            role: SyncRole::Spoke,
            device_id: "spoke-1".into(),
            device_name: "Kid Laptop".into(),
            hub_url: Some("https://hub.example.ts.net:8443".into()),
            sync_token: Some("0123456789abcdef0123456789abcdef".into()),
            interval_secs: 30,
        };

        hub.lock_store().add_child(1001, "alex", "Alex").unwrap();
        hub.lock_store().add_child(1002, "maya", "Maya").unwrap();
        spoke.lock_store().add_child(2001, "alex", "Alex").unwrap();
        spoke.lock_store().add_child(2002, "maya", "Maya").unwrap();

        let parent = PeerIdentity::synthetic(1000, "parent", true);
        let alex_wheel_spoke = PeerIdentity::synthetic(2001, "alex", true);
        let maya_spoke = PeerIdentity::synthetic(2002, "maya", false);

        let secret_key = "top_secret_omarchy_key_9876543210";
        let pub_resp = hub.handle_request(
            &parent,
            Request::PublishLocalAiHost {
                host: "dad-spark".into(),
                dns: "dad-spark.tail1234.ts.net".into(),
                key: secret_key.into(),
                models: vec![
                    LocalAiModelInfo {
                        recipe: "qwen3.8-27b-gufo".into(),
                        name: "Qwen3.8 27B".into(),
                        vendor: "qwen".into(),
                        unit: "active".into(),
                        ctx: Some(131072),
                        max_tokens: Some(16384),
                        input: vec!["text".into()],
                    },
                    LocalAiModelInfo {
                        recipe: "inkling-2-mini".into(),
                        name: "Inkling 2 Mini".into(),
                        vendor: "thinking-machines".into(),
                        unit: "active".into(),
                        ctx: Some(262144),
                        max_tokens: Some(16384),
                        input: vec!["text".into()],
                    },
                ],
            },
        );
        // Secret key must never appear in admin status JSON.
        assert!(!serde_json::to_string(&pub_resp).unwrap().contains(secret_key));

        // Before enabling any child, Hub heartbeat must NOT send the host key to Spokes.
        let hb0 = build_spoke_heartbeat(&spoke);
        let resp0 = handle_hub_heartbeat(&hub, hb0, None).unwrap();
        assert!(resp0.local_ai_host.is_none());

        // Enable only Alex (restricted to qwen3.8-27b-gufo); Maya stays disabled.
        let en = hub.handle_request(
            &parent,
            Request::SetChildLocalAi {
                username: "alex".into(),
                policy: ChildLocalAiPolicy {
                    enabled: true,
                    allowed_recipes: vec!["qwen3.8-27b-gufo".into()],
                    preferred_harness: LocalAiHarness::Omp,
                    omp_auto_approve: false,
                },
            },
        );
        assert!(matches!(en, Response::Ok { .. }));

        // Sync Hub -> Spoke: now Linux Spoke receives the host bundle + per-child policy.
        let hb1 = build_spoke_heartbeat(&spoke);
        let resp1 = handle_hub_heartbeat(&hub, hb1, None).unwrap();
        assert!(resp1.local_ai_host.is_some());

        // Non-Linux (Android) Spokes must NEVER receive the Omarchy host API key.
        let mut hb_android = build_spoke_heartbeat(&spoke);
        hb_android.device_id = "tablet-android-1".into();
        hb_android.device_name = "Alex Tablet".into();
        hb_android.platform = DevicePlatform::Android;
        let resp_android = handle_hub_heartbeat(&hub, hb_android, None).unwrap();
        assert!(resp_android.local_ai_host.is_none(), "Android Spokes must not receive Omarchy Local AI host key");

        apply_spoke_bundle(&spoke, resp1).unwrap();

        // Spoke wheel-child (alex) is demoted: cannot call PublishLocalAiHost or ClearLocalAiHost.
        assert!(matches!(
            spoke.handle_request(&alex_wheel_spoke, Request::ClearLocalAiHost),
            Response::Error { code: ErrorCode::Forbidden, .. }
        ));
        assert!(matches!(
            spoke.handle_request(
                &alex_wheel_spoke,
                Request::PublishLocalAiHost {
                    host: "evil".into(),
                    dns: "evil.tail.ts.net".into(),
                    key: "evil_key_1234567890".into(),
                    models: vec![],
                }
            ),
            Response::Error { code: ErrorCode::Forbidden, .. }
        ));

        // Status JSON for Alex never exposes the secret key, only filtered non-secret models.
        let status_alex = spoke.handle_request(&alex_wheel_spoke, Request::GetStatus { username: None });
        let status_json = serde_json::to_string(&status_alex).unwrap();
        assert!(!status_json.contains(secret_key));
        match status_alex {
            Response::Ok { data: ResponseData::Status { children, local_ai_published, .. } } => {
                assert!(!local_ai_published);
                assert!(children[0].local_ai.enabled);
                assert_eq!(children[0].local_ai.models.len(), 1);
                assert_eq!(children[0].local_ai.models[0].recipe, "qwen3.8-27b-gufo");
            }
            other => panic!("unexpected status: {other:?}"),
        }

        // GetMyLocalAiGrant returns the key strictly to Alex, and None to Maya.
        match spoke.handle_request(&alex_wheel_spoke, Request::GetMyLocalAiGrant) {
            Response::Ok { data: ResponseData::LocalAiGrant(grant) } => {
                let g = grant.expect("alex grant");
                assert_eq!(g.key, secret_key);
                assert_eq!(g.models.len(), 1);
                assert!(!g.omp_auto_approve);
            }
            other => panic!("unexpected alex grant: {other:?}"),
        }
        match spoke.handle_request(&maya_spoke, Request::GetMyLocalAiGrant) {
            Response::Ok { data: ResponseData::LocalAiGrant(grant) } => {
                assert!(grant.is_none());
            }
            other => panic!("unexpected maya grant: {other:?}"),
        }

        // Disabling Alex on Hub causes next heartbeat to send local_ai_host: None and wipe Spoke DB.
        hub.handle_request(
            &parent,
            Request::SetChildLocalAi {
                username: "alex".into(),
                policy: ChildLocalAiPolicy::default(),
            },
        );
        let hb2 = build_spoke_heartbeat(&spoke);
        let resp2 = handle_hub_heartbeat(&hub, hb2, None).unwrap();
        assert!(resp2.local_ai_host.is_none());
        apply_spoke_bundle(&spoke, resp2).unwrap();
        assert!(spoke.lock_store().get_local_ai_host().unwrap().is_none());
        match spoke.handle_request(&alex_wheel_spoke, Request::GetMyLocalAiGrant) {
            Response::Ok { data: ResponseData::LocalAiGrant(grant) } => assert!(grant.is_none()),
            other => panic!("unexpected post-revoke grant: {other:?}"),
        }
    }

    #[test]
    fn local_ai_key_goes_only_to_laptops_with_an_enabled_child() {
        use vesper_common::protocol::{ChildLocalAiPolicy, LocalAiModelInfo};

        let hub = DaemonState::new(vesper_common::db::Store::open_in_memory().unwrap(), 15, 30);
        let laptop = |device_id: &str, uid: u32, username: &str| {
            let store = vesper_common::db::Store::open_in_memory().unwrap();
            store.add_child(uid, username, username).unwrap();
            let mut spoke = DaemonState::new(store, 15, 30);
            spoke.sync.role = SyncRole::Spoke;
            spoke.sync.device_id = device_id.into();
            spoke
        };
        let alex_laptop = laptop("spoke-alex", 2001, "alex");
        let maya_laptop = laptop("spoke-maya", 2002, "maya");
        let set_enabled = |uid: u32, enabled: bool| {
            let policy = ChildLocalAiPolicy { enabled, ..Default::default() };
            hub.lock_store().set_child_local_ai(uid, &policy).unwrap();
        };
        // Neither child has any usage today, so an idle child must still count as enrolled.
        let has_key_after_sync = |spoke: &DaemonState| {
            let resp = handle_hub_heartbeat(&hub, build_spoke_heartbeat(spoke), None).unwrap();
            apply_spoke_bundle(spoke, resp).unwrap();
            spoke.lock_store().get_local_ai_host().unwrap().is_some()
        };

        {
            let store = hub.lock_store();
            store.add_child(1001, "alex", "Alex").unwrap();
            store.add_child(1002, "maya", "Maya").unwrap();
            let model = LocalAiModelInfo {
                recipe: "qwen3.8-27b-gufo".into(),
                name: "Qwen3.8 27B".into(),
                vendor: "qwen".into(),
                unit: "active".into(),
                ctx: None,
                max_tokens: None,
                input: vec!["text".into()],
            };
            store
                .upsert_local_ai_host("dad-spark", "dad-spark.tail1234.ts.net", "host_key_1234567890", &[model])
                .unwrap();
        }

        set_enabled(1001, true);
        assert!(has_key_after_sync(&alex_laptop));
        assert!(!has_key_after_sync(&maya_laptop), "no enabled child is enrolled on Maya's laptop");

        // Moving access from Alex to Maya wipes Alex's laptop even though a child is still enabled.
        set_enabled(1001, false);
        set_enabled(1002, true);
        assert!(!has_key_after_sync(&alex_laptop));
        assert!(has_key_after_sync(&maya_laptop));

        // Alex's laptop had the key, so a copy saved there still works. That outlasts removing Alex and
        // sharing the same key again, and ends only when the host's key changes.
        let holders = || hub.build_local_ai_admin_status().key_holders.into_iter().map(|h| h.username).collect::<Vec<_>>();
        assert_eq!(holders(), ["alex", "maya"]);
        let admin = PeerIdentity::synthetic(0, "parent", true);
        assert!(matches!(hub.handle_request(&admin, Request::RemoveChild { username: "alex".into() }), Response::Ok { .. }));
        let host = hub.lock_store().get_local_ai_host().unwrap().unwrap();
        hub.lock_store().clear_local_ai_host().unwrap();
        hub.lock_store().upsert_local_ai_host(&host.host, &host.dns, &host.key, &host.models).unwrap();
        assert_eq!(hub.build_local_ai_admin_status().key_holders, [
            LocalAiKeyHolder { username: "alex".into(), display_name: "Alex".into(), host: host.host.clone() },
            LocalAiKeyHolder { username: "maya".into(), display_name: "Maya".into(), host: host.host.clone() },
        ]);
        // Sharing from another computer leaves the first one's key working.
        hub.lock_store().upsert_local_ai_host("mom-desk", "mom-desk.example.ts.net", "other_host_key_12345", &host.models).unwrap();
        assert!(has_key_after_sync(&maya_laptop));
        let on = |h: &str| hub.build_local_ai_admin_status().key_holders.into_iter().filter(|k| k.host == h).map(|k| k.username).collect::<Vec<_>>();
        assert_eq!((on(&host.host), on("mom-desk")), (vec!["alex".to_string(), "maya".into()], vec!["maya".to_string()]));
        hub.lock_store().upsert_local_ai_host(&host.host, &host.dns, "new_host_key_0987654321", &host.models).unwrap();
        assert!(on(&host.host).is_empty(), "a new key ends every saved copy");

        // A child signed in to the Hub computer gets the key without a sync.
        hub.lock_store().add_child(1003, "sam", "Sam").unwrap();
        set_enabled(1003, true);
        let sam = PeerIdentity::synthetic(1003, "sam", false);
        assert!(matches!(hub.handle_request(&sam, Request::GetMyLocalAiGrant), Response::Ok { data: ResponseData::LocalAiGrant(g) } if g.is_some()));
        assert_eq!(on(&host.host), ["sam"]);
    }
}
