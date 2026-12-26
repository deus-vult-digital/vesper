use chrono::{DateTime, Datelike, Local, NaiveTime, TimeZone, Utc, Weekday};
use std::time::Duration;

use crate::protocol::{
    AccessDecision, ALL_DAYS_MASK, AppAction, AppDecision, AppRule, ApprovedRequestCooldown,
    ChildRecord, DaySchedule, FUN_TIME, FocusWindow, FunTime, Grant, GrantKind, LockReason, RequestBlockReason,
    RequestEligibility, RequestKind, TimeRequest, TimeWindow, WarningLevel, WEEKDAY_MASK,
    WEEKEND_MASK,
};

/// Default schedules assigned when a child is enrolled:
/// Weekdays: 2h/day (07:00-20:00), Weekends: 4h/day (07:00-21:00).
pub fn default_schedules() -> Vec<DaySchedule> {
    vec![
        DaySchedule {
            day_mask: WEEKDAY_MASK,
            daily_limit_mins: Some(120),
            allowed_windows: vec![TimeWindow {
                start: NaiveTime::from_hms_opt(7, 0, 0).expect("valid time"),
                end: NaiveTime::from_hms_opt(20, 0, 0).expect("valid time"),
            }],
        },
        DaySchedule {
            day_mask: WEEKEND_MASK,
            daily_limit_mins: Some(240),
            allowed_windows: vec![TimeWindow {
                start: NaiveTime::from_hms_opt(7, 0, 0).expect("valid time"),
                end: NaiveTime::from_hms_opt(21, 0, 0).expect("valid time"),
            }],
        },
    ]
}

pub fn weekday_bit(weekday: Weekday) -> u8 {
    match weekday {
        Weekday::Mon => 1 << 0,
        Weekday::Tue => 1 << 1,
        Weekday::Wed => 1 << 2,
        Weekday::Thu => 1 << 3,
        Weekday::Fri => 1 << 4,
        Weekday::Sat => 1 << 5,
        Weekday::Sun => 1 << 6,
    }
}

/// Selects the schedule matching `weekday`. If multiple match, the more specific mask wins.
pub fn schedule_for_weekday(
    schedules: &[DaySchedule],
    weekday: Weekday,
) -> Option<&DaySchedule> {
    let bit = weekday_bit(weekday);
    schedules
        .iter()
        .filter(|s| (s.day_mask & bit) != 0)
        .min_by_key(|s| s.day_mask.count_ones())
}

/// Computes the safe tick delta in seconds, clamping sleep/suspend jumps.
///
/// If the machine sleeps overnight, wall-clock time jumps by hours while the user
/// wasn't actively using the PC. Comparing monotonic elapsed time and clamping to
/// `max_tick_secs` ensures suspend/resume never burns a child's budget.
pub fn clamp_tick_delta(monotonic_elapsed: Duration, max_tick_secs: u64) -> u64 {
    let secs = monotonic_elapsed.as_secs();
    if secs > max_tick_secs {
        0
    } else {
        secs
    }
}

/// Determines warning level from remaining seconds (if any limit is approaching).
pub fn warning_level_for(remaining_secs: Option<u64>) -> WarningLevel {
    match remaining_secs {
        None => WarningLevel::None,
        Some(0) => WarningLevel::None,
        Some(s) if s <= 60 => WarningLevel::OneMin,
        Some(s) if s <= 5 * 60 => WarningLevel::FiveMin,
        Some(s) if s <= 15 * 60 => WarningLevel::FifteenMin,
        Some(_) => WarningLevel::None,
    }
}

/// Seconds and formatted end time ("HH:MM") until the end of the currently active allowed window, if any.
fn active_window_end(now: NaiveTime, windows: &[TimeWindow]) -> Option<(u64, String)> {
    let mut best: Option<(u64, String)> = None;
    for w in windows {
        if w.contains(now) {
            let secs = if w.start < w.end {
                (w.end - now).num_seconds().max(0) as u64
            } else if now >= w.start {
                let to_midnight = (NaiveTime::from_hms_opt(23, 59, 59).unwrap() - now)
                    .num_seconds()
                    .max(0) as u64
                    + 1;
                let after_midnight =
                    (w.end - NaiveTime::from_hms_opt(0, 0, 0).unwrap()).num_seconds().max(0) as u64;
                to_midnight + after_midnight
            } else {
                (w.end - now).num_seconds().max(0) as u64
            };
            let label = w.end.format("%H:%M").to_string();
            if best.as_ref().is_none_or(|(prev, _)| secs > *prev) {
                best = Some((secs, label));
            }
        }
    }
    best
}

/// Seconds until the end of the currently active allowed window, if any.
fn secs_until_window_end(now: NaiveTime, windows: &[TimeWindow]) -> Option<u64> {
    active_window_end(now, windows).map(|(s, _)| s)
}

/// Returns the effective remaining seconds until bedtime/downtime (combining today's
/// allowed windows with any active `DowntimeBypass` grant), or `None` if no windows
/// are configured for today. Returns `Some(0)` when currently outside allowed hours.
pub fn effective_window_remaining_secs<Tz: TimeZone>(
    schedules: &[DaySchedule],
    active_grants: &[Grant],
    now_local: DateTime<Tz>,
    holiday_today: bool,
) -> Option<u64> {
    let now_utc: DateTime<Utc> = now_local.to_utc();
    let effective_weekday = if holiday_today { Weekday::Sat } else { now_local.weekday() };
    let sched = schedule_for_weekday(schedules, effective_weekday)?;
    if sched.allowed_windows.is_empty() {
        return None;
    }
    let window_secs = active_window_end(now_local.time(), &sched.allowed_windows).map(|(s, _)| s);
    let bypass_secs = active_grants
        .iter()
        .filter(|g| g.kind == GrantKind::DowntimeBypass && g.expires_at > now_utc)
        .map(|g| (g.expires_at - now_utc).num_seconds().max(0) as u64)
        .max();
    Some(match (window_secs, bypass_secs) {
        (Some(w), Some(b)) => w.max(b),
        (Some(w), None) => w,
        (None, Some(b)) => b,
        (None, None) => 0,
    })
}

/// Finds a human-friendly next-allowed time label ("07:00" or "Tomorrow 07:00").
fn next_allowed_label<Tz: TimeZone>(
    now_local: &DateTime<Tz>,
    schedules: &[DaySchedule],
) -> Option<String> {
    let current_time = now_local.time();
    if let Some(today_sched) = schedule_for_weekday(schedules, now_local.weekday())
        && let Some(next_today) = today_sched
            .allowed_windows
            .iter()
            .filter(|w| w.start > current_time)
            .min_by_key(|w| w.start)
    {
        return Some(next_today.start.format("%H:%M").to_string());
    }

    // Look ahead up to 7 days for the next opening window.
    let mut weekday = now_local.weekday().succ();
    for day_offset in 1..=7 {
        if let Some(sched) = schedule_for_weekday(schedules, weekday) {
            if let Some(first) = sched.allowed_windows.iter().min_by_key(|w| w.start) {
                let time_str = first.start.format("%H:%M");
                if day_offset == 1 {
                    return Some(format!("tomorrow {time_str}"));
                }
                return Some(format!("{weekday} {time_str}"));
            }
            if sched.allowed_windows.is_empty() {
                if day_offset == 1 {
                    return Some("tomorrow 00:00".to_string());
                }
                return Some(format!("{weekday} 00:00"));
            }
        }
        weekday = weekday.succ();
    }
    None
}

/// Evaluates whether a child account is currently allowed to use the computer.
pub fn evaluate_access<Tz: TimeZone>(
    child: &ChildRecord,
    schedules: &[DaySchedule],
    active_secs_today: u64,
    active_grants: &[Grant],
    now_local: DateTime<Tz>,
) -> AccessDecision {
    evaluate_access_with_holiday(
        child,
        schedules,
        active_secs_today,
        active_grants,
        now_local,
        false,
    )
}

/// Evaluates access with an optional "No School Today" (holiday) override that applies
/// the weekend schedule for today without mutating saved weekday rules.
pub fn evaluate_access_with_holiday<Tz: TimeZone>(
    child: &ChildRecord,
    schedules: &[DaySchedule],
    active_secs_today: u64,
    active_grants: &[Grant],
    now_local: DateTime<Tz>,
    holiday_today: bool,
) -> AccessDecision {
    let now_utc: DateTime<Utc> = now_local.to_utc();
    let local_time = now_local.time();

    // Bonus screen time accumulated from grants valid today/now.
    let bonus_secs_today: u64 = active_grants
        .iter()
        .filter(|g| g.kind == GrantKind::ScreenTime && g.expires_at > now_utc)
        .map(|g| u64::from(g.delta_mins) * 60)
        .sum();

    // Active downtime bypass grant extends access outside scheduled windows.
    let downtime_bypass_until = active_grants
        .iter()
        .filter(|g| g.kind == GrantKind::DowntimeBypass && g.expires_at > now_utc)
        .map(|g| g.expires_at)
        .max();

    let effective_weekday = if holiday_today {
        Weekday::Sat
    } else {
        now_local.weekday()
    };
    let today_sched = schedule_for_weekday(schedules, effective_weekday);
    let daily_limit_secs = today_sched
        .and_then(|s| s.daily_limit_mins)
        .map(|m| u64::from(m) * 60);

    // 1. Account explicitly disabled.
    if !child.enabled {
        return AccessDecision {
            allowed: false,
            active_secs_today,
            daily_limit_secs,
            bonus_secs_today,
            remaining_secs: Some(0),
            lock_reason: Some(LockReason::Disabled),
            next_allowed: None,
            warning_level: WarningLevel::None,
            limited_by_window: false,
            window_ends_at: None,
        };
    }

    // 2. Manual parent lock active.
    if let Some(lock_until) = child.manual_lock_until
        && lock_until > now_utc
    {
        return AccessDecision {
            allowed: false,
            active_secs_today,
            daily_limit_secs,
            bonus_secs_today,
            remaining_secs: Some(0),
            lock_reason: Some(LockReason::ManualLock),
            next_allowed: Some(lock_until.with_timezone(&Local).format("%H:%M").to_string()),
            warning_level: WarningLevel::None,
            limited_by_window: false,
            window_ends_at: None,
        };
    }

    // 3. Allowed hours / downtime check (combined with any active downtime bypass grant).
    let bypass_info = downtime_bypass_until.map(|u| {
        let secs = (u - now_utc).num_seconds().max(0) as u64;
        let label = u.with_timezone(&now_local.timezone()).time().format("%H:%M").to_string();
        (secs, label)
    });
    let (window_remaining, window_ends_at) = if let Some(sched) = today_sched {
        if sched.allowed_windows.is_empty() {
            (None, None)
        } else {
            let scheduled = active_window_end(local_time, &sched.allowed_windows);
            match (scheduled, bypass_info) {
                (Some((ws, wl)), Some((bs, bl))) => {
                    if bs > ws { (Some(bs), Some(bl)) } else { (Some(ws), Some(wl)) }
                }
                (Some((ws, wl)), None) => (Some(ws), Some(wl)),
                (None, Some((bs, bl))) => (Some(bs), Some(bl)),
                (None, None) => {
                    return AccessDecision {
                        allowed: false,
                        active_secs_today,
                        daily_limit_secs,
                        bonus_secs_today,
                        remaining_secs: Some(0),
                        lock_reason: Some(LockReason::OutsideAllowedHours),
                        next_allowed: next_allowed_label(&now_local, schedules),
                        warning_level: WarningLevel::None,
                        limited_by_window: true,
                        window_ends_at: None,
                    };
                }
            }
        }
    } else {
        (None, None)
    };

    // 4. Daily budget check (base limit + bonus grants).
    let budget_remaining = daily_limit_secs.map(|base| {
        let total_budget = base.saturating_add(bonus_secs_today);
        total_budget.saturating_sub(active_secs_today)
    });

    if budget_remaining == Some(0) {
        return AccessDecision {
            allowed: false,
            active_secs_today,
            daily_limit_secs,
            bonus_secs_today,
            remaining_secs: Some(0),
            lock_reason: Some(LockReason::DailyLimitReached),
            next_allowed: next_allowed_label(&now_local, schedules),
            warning_level: WarningLevel::None,
            limited_by_window: false,
            window_ends_at,
        };
    }

    // Effective remaining time is the tighter of daily budget and upcoming bedtime cutoff.
    let (remaining_secs, limited_by_window) = match (budget_remaining, window_remaining) {
        (Some(b), Some(w)) => (Some(b.min(w)), w < b),
        (Some(b), None) => (Some(b), false),
        (None, Some(w)) => (Some(w), true),
        (None, None) => (None, false),
    };

    AccessDecision {
        allowed: true,
        active_secs_today,
        daily_limit_secs,
        bonus_secs_today,
        remaining_secs,
        lock_reason: None,
        next_allowed: None,
        warning_level: warning_level_for(remaining_secs),
        limited_by_window,
        window_ends_at,
    }
}

/// Finds an active recurring FocusWindow for `now_local` (if any).
/// On a "No School Today" holiday, weekday-only school/homework focus windows are skipped.
pub fn active_focus_window<'a, Tz: TimeZone>(
    windows: &'a [FocusWindow],
    now_local: &DateTime<Tz>,
    holiday_today: bool,
) -> Option<&'a FocusWindow> {
    let day = if holiday_today { Weekday::Sat } else { now_local.weekday() };
    let bit = weekday_bit(day);
    let now_time = now_local.time();
    windows.iter().find(|fw| (fw.day_mask & bit) != 0 && fw.window.contains(now_time))
}

/// Computes the UTC end time of a `TimeWindow` containing `now_local`.
pub fn window_end_utc<Tz: TimeZone>(now_local: &DateTime<Tz>, window: &TimeWindow) -> DateTime<Utc> {
    let secs = secs_until_window_end(now_local.time(), std::slice::from_ref(window)).unwrap_or(0);
    now_local.to_utc() + chrono::Duration::seconds(secs as i64)
}

/// Fun time itself as a rule, for the websites in it and the child's list of rules.
pub fn fun_time_rule() -> AppRule {
    AppRule {
        id: String::new(), child_uid: 0, label: "Fun time".to_string(), match_type: crate::protocol::AppMatchType::Category,
        match_value: FUN_TIME.to_string(), action: AppAction::Limit, daily_limit_mins: None, allowed_day_mask: None, allowed_window: None,
    }
}

/// Evaluates a matched per-app rule against today's usage and active app grants.
pub fn evaluate_app_rule(
    rule: &AppRule,
    app_key: &str,
    used_secs_today: u64,
    active_grants: &[Grant],
    now_utc: DateTime<Utc>,
) -> AppDecision {
    evaluate_app_rule_at(rule, app_key, used_secs_today, active_grants, now_utc.with_timezone(&Local), false, FunTime::default())
}

/// Returns true if a grant target (e.g. `"category:games"`, `"games"`, `"steam:413150"`,
/// or a rule ID) matches an app key or rule.
pub fn grant_target_matches_app(target: &str, app_key: &str, rule: Option<&AppRule>, category: Option<&str>) -> bool {
    let t = target.trim();
    if t.is_empty() {
        return false;
    }
    if t.eq_ignore_ascii_case(app_key) {
        return true;
    }
    // Allow a `desktop:org.example.App` unlock grant to match a running `bin:app` process
    // (and vice versa) when launched with or without GIO_LAUNCHED_DESKTOP_FILE.
    fn strip_desktop(s: &str) -> Option<&str> {
        s.strip_prefix("desktop:").or_else(|| s.strip_prefix("DESKTOP:"))
    }
    fn strip_bin(s: &str) -> Option<&str> {
        s.strip_prefix("bin:").or_else(|| s.strip_prefix("BIN:"))
    }
    if let Some((dt, bin)) = strip_desktop(t)
        .zip(strip_bin(app_key))
        .or_else(|| strip_desktop(app_key).zip(strip_bin(t)))
    {
        let dt_clean = dt.trim().trim_end_matches(".desktop");
        let dt_tail = dt_clean.rsplit('.').next().unwrap_or(dt_clean);
        if dt_clean.eq_ignore_ascii_case(bin) || dt_tail.eq_ignore_ascii_case(bin) {
            return true;
        }
    }
    let t_cat = t.strip_prefix("category:").or_else(|| t.strip_prefix("CATEGORY:"));
    let t_android = t.strip_prefix("android:").or_else(|| t.strip_prefix("ANDROID:"));
    let t_ios = t.strip_prefix("ios:").or_else(|| t.strip_prefix("IOS:"));
    if let Some(r) = rule {
        if r.in_fun_time() && t_cat.is_some_and(|c| c.eq_ignore_ascii_case(FUN_TIME)) {
            return true;
        }
        if t == r.id || t.eq_ignore_ascii_case(&r.match_value) {
            return true;
        }
        if r.match_type == crate::protocol::AppMatchType::Category
            && t_cat.is_some_and(|c| c.eq_ignore_ascii_case(&r.match_value))
        {
            return true;
        }
        if r.match_type == crate::protocol::AppMatchType::AndroidPackage
            && t_android.is_some_and(|p| p.eq_ignore_ascii_case(&r.match_value))
        {
            return true;
        }
        if r.match_type == crate::protocol::AppMatchType::AppleBundleId
            && t_ios.is_some_and(|p| p.eq_ignore_ascii_case(&r.match_value))
        {
            return true;
        }
    }
    if let Some(cat) = category
        && (t.eq_ignore_ascii_case(cat) || t_cat.is_some_and(|c| c.eq_ignore_ascii_case(cat)))
    {
        return true;
    }
    false
}

/// Evaluates a matched per-app rule including optional per-app allowed days/time window.
pub fn evaluate_app_rule_at<Tz: TimeZone>(
    rule: &AppRule,
    app_key: &str,
    used_secs_today: u64,
    active_grants: &[Grant],
    now_local: DateTime<Tz>,
    holiday_today: bool,
    fun_time: FunTime,
) -> AppDecision {
    let now_utc = now_local.to_utc();
    let eff_day = if holiday_today { Weekday::Sat } else { now_local.weekday() };
    let rule_cat = (rule.match_type == crate::protocol::AppMatchType::Category)
        .then_some(rule.match_value.as_str());
    let matches_target = |g: &Grant| -> bool {
        g.target
            .as_deref()
            .is_some_and(|t| grant_target_matches_app(t, app_key, Some(rule), rule_cat))
    };

    let unlocked_until = active_grants
        .iter()
        .filter(|g| g.kind == GrantKind::AppUnlock && g.expires_at > now_utc && matches_target(g))
        .map(|g| g.expires_at)
        .max();

    let bonus_app_secs: u64 = active_grants
        .iter()
        .filter(|g| g.kind == GrantKind::AppTime && g.expires_at > now_utc && matches_target(g))
        .map(|g| u64::from(g.delta_mins) * 60)
        .sum();

    let mut window_rem: Option<u64> = None;
    let mut outside_schedule_reason: Option<String> = None;
    if rule.action != AppAction::Block {
        if rule.allowed_day_mask.is_some_and(|mask| (mask & weekday_bit(eff_day)) == 0) {
            outside_schedule_reason = Some(format!("{} is not allowed on this day.", rule.label));
        }
        if outside_schedule_reason.is_none()
            && let Some(win) = &rule.allowed_window
        {
            if let Some(rem) = secs_until_window_end(now_local.time(), std::slice::from_ref(win)) {
                window_rem = Some(rem);
            } else {
                outside_schedule_reason = Some(format!("{} is only allowed during {}.", rule.label, win.format_range()));
            }
        }
        if let Some(reason) = outside_schedule_reason.as_ref()
            && unlocked_until.is_none()
        {
            return AppDecision {
                allowed: false,
                remaining_secs: Some(0),
                warning_level: WarningLevel::None,
                reason: Some(reason.clone()),
            };
        }
    }

    match rule.action {
        AppAction::Allow => {
            let rem = if outside_schedule_reason.is_some() {
                unlocked_until.map(|u| (u - now_utc).num_seconds().max(0) as u64)
            } else {
                match (window_rem, unlocked_until.map(|u| (u - now_utc).num_seconds().max(0) as u64)) {
                    (Some(w), Some(u)) => Some(w.max(u)),
                    (Some(w), None) => Some(w),
                    (None, _) => None,
                }
            };
            AppDecision {
                allowed: true,
                remaining_secs: rem,
                warning_level: warning_level_for(rem),
                reason: None,
            }
        }
        AppAction::Block => {
            if let Some(until) = unlocked_until {
                let rem = (until - now_utc).num_seconds().max(0) as u64;
                AppDecision {
                    allowed: true,
                    remaining_secs: Some(rem),
                    warning_level: warning_level_for(Some(rem)),
                    reason: None,
                }
            } else {
                AppDecision {
                    allowed: false,
                    remaining_secs: Some(0),
                    warning_level: WarningLevel::None,
                    reason: Some(format!("{} is blocked by parent policy.", rule.label)),
                }
            }
        }
        AppAction::Limit => {
            let unlock_secs = unlocked_until
                .map(|u| (u - now_utc).num_seconds().max(0) as u64)
                .unwrap_or(0);
            let effective_rem = if outside_schedule_reason.is_some() {
                // Outside allowed days/hours: only the active AppUnlock grant time applies.
                unlock_secs
            } else {
                let base_secs = u64::from(rule.daily_limit_mins.unwrap_or_else(|| fun_time.mins_on(eff_day))) * 60;
                let total_budget = base_secs.saturating_add(bonus_app_secs);
                let budget_rem = total_budget.saturating_sub(used_secs_today);
                let mut rem = budget_rem.max(unlock_secs);
                if let Some(wr) = window_rem {
                    rem = rem.min(wr.max(unlock_secs));
                }
                rem
            };
            if effective_rem == 0 {
                AppDecision {
                    allowed: false,
                    remaining_secs: Some(0),
                    warning_level: WarningLevel::None,
                    reason: Some(format!("Daily limit reached for {}.", if rule.in_fun_time() { "Fun time" } else { &rule.label })),
                }
            } else {
                AppDecision {
                    allowed: true,
                    remaining_secs: Some(effective_rem),
                    warning_level: warning_level_for(Some(effective_rem)),
                    reason: None,
                }
            }
        }
    }
}

/// Validates a list of schedules before saving them to SQLite.
pub fn validate_schedules(schedules: &[DaySchedule]) -> Result<(), String> {
    if schedules.is_empty() {
        return Err("at least one schedule entry is required".to_string());
    }
    for s in schedules {
        if s.day_mask == 0 || (s.day_mask & !ALL_DAYS_MASK) != 0 {
            return Err(format!("invalid day_mask: {}", s.day_mask));
        }
        if let Some(mins) = s.daily_limit_mins
            && mins > 24 * 60
        {
            return Err(format!("daily_limit_mins {mins} exceeds 1440"));
        }
        for w in &s.allowed_windows {
            if w.start == w.end {
                return Err("window start and end cannot be equal".to_string());
            }
        }
    }
    Ok(())
}

/// Formats a wait duration in seconds compactly (`"20m"`, `"1h 05m"`, `"1m"`).
pub fn format_wait_duration_compact(secs: u64) -> String {
    let total_mins = secs.div_ceil(60).max(1);
    let hours = total_mins / 60;
    let mins = total_mins % 60;
    if hours > 0 {
        format!("{hours}h {mins:02}m")
    } else {
        format!("{mins}m")
    }
}

/// Evaluates whether a child account is currently allowed to submit a new time or app-unlock request.
///
/// Enforces:
/// 1. At most one pending request at a time (local or synced from Hub).
/// 2. After a request is approved, no new requests until `REQUEST_REASK_WINDOW_SECS` (10 minutes)
///    before the approved time/grant would expire.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_request_eligibility<Tz: TimeZone>(
    pending_request: Option<&TimeRequest>,
    synced_has_pending: bool,
    cooldown: Option<&ApprovedRequestCooldown>,
    schedules: &[DaySchedule],
    active_secs_today: u64,
    active_grants: &[Grant],
    now_local: DateTime<Tz>,
    holiday_today: bool,
) -> RequestEligibility {
    if pending_request.is_some() || synced_has_pending {
        return RequestEligibility {
            allowed: false,
            reason: Some(RequestBlockReason::PendingRequest),
            wait_secs: 0,
            retry_at: None,
            grant_expires_at: None,
            active_kind: pending_request.map(|r| r.kind),
            active_target: pending_request.and_then(|r| r.target.clone()),
            message: Some("A time request is already pending parent approval.".to_string()),
        };
    }

    let Some(cd) = cooldown else {
        return RequestEligibility::default();
    };

    let now_utc: DateTime<Utc> = now_local.to_utc();
    let reask_window = crate::REQUEST_REASK_WINDOW_SECS;

    // Capped daily screen-time grants (`MoreTime` with a daily budget) tick down with active usage
    // and are also bounded by any bedtime/downtime window or end-of-day expiry.
    if cd.kind == RequestKind::MoreTime
        && let Some(target_secs) = cd.budget_target_secs
    {
        let today_s = now_local.date_naive().format("%Y-%m-%d").to_string();
        if cd.budget_date.as_deref() != Some(today_s.as_str()) || now_utc >= cd.expires_at {
            return RequestEligibility::default();
        }
        let approved_budget_rem = target_secs.saturating_sub(active_secs_today);
        if approved_budget_rem == 0 {
            return RequestEligibility::default();
        }

        let effective_weekday = if holiday_today {
            Weekday::Sat
        } else {
            now_local.weekday()
        };
        let today_sched = schedule_for_weekday(schedules, effective_weekday);
        let bonus_secs_today: u64 = active_grants
            .iter()
            .filter(|g| g.kind == GrantKind::ScreenTime && g.expires_at > now_utc)
            .map(|g| u64::from(g.delta_mins) * 60)
            .sum();
        let schedule_budget_rem = today_sched.and_then(|s| s.daily_limit_mins).map(|m| {
            (u64::from(m) * 60)
                .saturating_add(bonus_secs_today)
                .saturating_sub(active_secs_today)
        });
        let budget_rem = match schedule_budget_rem {
            Some(sr) => approved_budget_rem.min(sr),
            None => approved_budget_rem,
        };

        let wall_rem_ms = (cd.expires_at - now_utc).num_milliseconds().max(0) as u64;
        let wall_rem_secs = wall_rem_ms.div_ceil(1000);
        let window_rem_secs =
            effective_window_remaining_secs(schedules, active_grants, now_local, holiday_today);
        let clock_cap_secs = match window_rem_secs {
            Some(w) => w.min(wall_rem_secs),
            None => wall_rem_secs,
        };

        let effective_rem_secs = budget_rem.min(clock_cap_secs);
        if effective_rem_secs <= reask_window {
            return RequestEligibility::default();
        }

        let wait_secs = effective_rem_secs - reask_window;
        let wait_lbl = format_wait_duration_compact(wait_secs);
        let limited_by_clock = clock_cap_secs < budget_rem;
        let (retry_at, grant_expires_at, message) = if limited_by_clock {
            let exp = now_utc + chrono::Duration::seconds(clock_cap_secs.min(i64::MAX as u64) as i64);
            let retry = now_utc + chrono::Duration::seconds(wait_secs.min(i64::MAX as u64) as i64);
            (
                Some(retry),
                Some(exp),
                format!(
                    "You can request again in {wait_lbl} (10m before your approved time expires)."
                ),
            )
        } else {
            (
                None,
                None,
                format!(
                    "You can request again after {wait_lbl} of screen time (10m before your approved time expires)."
                ),
            )
        };

        return RequestEligibility {
            allowed: false,
            reason: Some(RequestBlockReason::ApprovedCooldown),
            wait_secs,
            retry_at,
            grant_expires_at,
            active_kind: Some(cd.kind),
            active_target: cd.target.clone(),
            message: Some(message),
        };
    }

    // Wall-clock grants (`DowntimeBypass`, `UnlockApp`, or unlimited-daytime `MoreTime`).
    let reask_dur = chrono::Duration::seconds(reask_window as i64);
    let retry_at = cd.expires_at - reask_dur;
    let wait_ms = (retry_at - now_utc).num_milliseconds();
    if wait_ms <= 0 {
        return RequestEligibility::default();
    }
    let wait_secs = (wait_ms as u64).div_ceil(1000);
    let wait_lbl = format_wait_duration_compact(wait_secs);
    RequestEligibility {
        allowed: false,
        reason: Some(RequestBlockReason::ApprovedCooldown),
        wait_secs,
        retry_at: Some(retry_at),
        grant_expires_at: Some(cd.expires_at),
        active_kind: Some(cd.kind),
        active_target: cd.target.clone(),
        message: Some(format!(
            "You can request again in {wait_lbl} (10m before your approved time expires)."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn sample_child() -> ChildRecord {
        ChildRecord {
            uid: 1001,
            username: "leo".to_string(),
            display_name: "Leo".to_string(),
            enabled: true,
            manual_lock_until: None,
            created_at: Utc::now(),
        }
    }

    fn dt(year: i32, month: u32, day: u32, hour: u32, min: u32) -> DateTime<FixedOffset> {
        let tz = FixedOffset::west_opt(7 * 3600).unwrap();
        tz.with_ymd_and_hms(year, month, day, hour, min, 0).unwrap()
    }

    #[test]
    fn weekday_budget_and_warnings() {
        let child = sample_child();
        let scheds = default_schedules();
        // Thursday 2026-12-03 15:00 (weekday: 120m limit, 07:00-20:00)
        let now = dt(2026, 12, 3, 15, 0);

        let d = evaluate_access(&child, &scheds, 60 * 60, &[], now);
        assert!(d.allowed);
        assert_eq!(d.remaining_secs, Some(60 * 60));
        assert_eq!(d.warning_level, WarningLevel::None);

        // 10 minutes left -> FifteenMin warning
        let d = evaluate_access(&child, &scheds, 110 * 60, &[], now);
        assert!(d.allowed);
        assert_eq!(d.remaining_secs, Some(10 * 60));
        assert_eq!(d.warning_level, WarningLevel::FifteenMin);

        // 4 minutes left -> FiveMin warning
        let d = evaluate_access(&child, &scheds, 116 * 60, &[], now);
        assert_eq!(d.warning_level, WarningLevel::FiveMin);

        // 45 seconds left -> OneMin warning
        let d = evaluate_access(&child, &scheds, 120 * 60 - 45, &[], now);
        assert_eq!(d.warning_level, WarningLevel::OneMin);

        // Exhausted -> blocked
        let d = evaluate_access(&child, &scheds, 120 * 60, &[], now);
        assert!(!d.allowed);
        assert_eq!(d.lock_reason, Some(LockReason::DailyLimitReached));
    }

    #[test]
    fn bedtime_cutoff_and_bypass_grant() {
        let child = sample_child();
        let scheds = default_schedules();
        // Thursday 20:05 (past 20:00 bedtime)
        let now = dt(2026, 12, 3, 20, 5);

        let d = evaluate_access(&child, &scheds, 30 * 60, &[], now);
        assert!(!d.allowed);
        assert_eq!(d.lock_reason, Some(LockReason::OutsideAllowedHours));
        assert_eq!(d.next_allowed.as_deref(), Some("tomorrow 07:00"));

        // Granting 30m downtime bypass unlocks it!
        let now_utc: DateTime<Utc> = now.into();
        let grant = Grant {
            id: "g1".to_string(),
            child_uid: 1001,
            kind: GrantKind::DowntimeBypass,
            target: None,
            delta_mins: 30,
            expires_at: now_utc + chrono::Duration::minutes(30),
            granted_by: "parent".to_string(),
            reason: Some("Finish homework".to_string()),
            created_at: now_utc,
        };
        let d = evaluate_access(&child, &scheds, 30 * 60, &[grant], now);
        assert!(d.allowed);
        assert_eq!(d.remaining_secs, Some(30 * 60));
    }

    #[test]
    fn bonus_screen_time_extends_daily_budget() {
        let child = sample_child();
        let scheds = default_schedules();
        let now = dt(2026, 12, 3, 16, 0);
        let now_utc: DateTime<Utc> = now.into();

        let grant = Grant {
            id: "g2".to_string(),
            child_uid: 1001,
            kind: GrantKind::ScreenTime,
            target: None,
            delta_mins: 30,
            expires_at: now_utc + chrono::Duration::hours(6),
            granted_by: "parent".to_string(),
            reason: None,
            created_at: now_utc,
        };

        // Used full 120m base, but +30m bonus leaves 30m!
        let d = evaluate_access(&child, &scheds, 120 * 60, &[grant], now);
        assert!(d.allowed);
        assert_eq!(d.bonus_secs_today, 30 * 60);
        assert_eq!(d.remaining_secs, Some(30 * 60));
    }

    #[test]
    fn bedtime_tighter_than_daily_budget() {
        let child = sample_child();
        let scheds = default_schedules();
        // Thursday 19:50: 10m before 20:00 bedtime, 110m of daily budget still unused
        let now = dt(2026, 12, 3, 19, 50);
        let d = evaluate_access(&child, &scheds, 10 * 60, &[], now);
        assert!(d.allowed);
        assert_eq!(d.remaining_secs, Some(10 * 60));
        assert_eq!(d.warning_level, WarningLevel::FifteenMin);
        assert!(d.limited_by_window);
        assert_eq!(d.window_ends_at.as_deref(), Some("20:00"));

        // A DowntimeBypass granted BEFORE 20:00 extends the countdown immediately (does not stay stuck at 10m).
        let now_utc: DateTime<Utc> = now.into();
        let bypass = Grant {
            id: "g-ext".to_string(),
            child_uid: 1001,
            kind: GrantKind::DowntimeBypass,
            target: None,
            delta_mins: 60,
            expires_at: now_utc + chrono::Duration::minutes(70), // 21:00
            granted_by: "parent".to_string(),
            reason: Some("Stay up an extra hour".to_string()),
            created_at: now_utc,
        };
        let d2 = evaluate_access(&child, &scheds, 10 * 60, &[bypass], now);
        assert!(d2.allowed);
        assert_eq!(d2.remaining_secs, Some(70 * 60));
        assert!(d2.limited_by_window);
        assert_eq!(d2.window_ends_at.as_deref(), Some("21:00"));
        assert_eq!(d2.warning_level, WarningLevel::None);
    }

    #[test]
    fn holiday_override_applies_weekend_schedule_on_weekday() {
        let child = sample_child();
        let scheds = default_schedules();
        // Thursday 20:15 (after weekday 20:00 cutoff, but inside weekend 21:00 cutoff)
        let now = dt(2026, 12, 3, 20, 15);
        let normal = evaluate_access_with_holiday(&child, &scheds, 130 * 60, &[], now, false);
        assert!(!normal.allowed);
        assert_eq!(normal.daily_limit_secs, Some(120 * 60));

        // With holiday_today = true, uses weekend 240m limit & 21:00 bedtime!
        let holiday = evaluate_access_with_holiday(&child, &scheds, 130 * 60, &[], now, true);
        assert!(holiday.allowed);
        assert_eq!(holiday.daily_limit_secs, Some(240 * 60));
        assert_eq!(holiday.remaining_secs, Some(45 * 60));
    }

    #[test]
    fn weekend_gets_weekend_schedule() {
        let child = sample_child();
        let scheds = default_schedules();
        // Saturday 2026-12-05 20:30 (weekend: 240m limit, 07:00-21:00)
        let now = dt(2026, 12, 5, 20, 30);
        let d = evaluate_access(&child, &scheds, 180 * 60, &[], now);
        assert!(d.allowed);
        // 60m budget left, 30m until 21:00 bedtime -> 30m remaining
        assert_eq!(d.remaining_secs, Some(30 * 60));
    }

    #[test]
    fn single_day_override_takes_precedence_over_weekday_default() {
        let child = sample_child();
        let mut scheds = default_schedules();
        // Friday override (bit 4): 3h daily budget and 22:30 late bedtime.
        scheds.push(DaySchedule {
            day_mask: 1 << 4,
            daily_limit_mins: Some(180),
            allowed_windows: vec![TimeWindow {
                start: NaiveTime::from_hms_opt(7, 0, 0).unwrap(),
                end: NaiveTime::from_hms_opt(22, 30, 0).unwrap(),
            }],
        });

        // Thursday 2026-12-03 20:15 -> still uses weekday 20:00 bedtime (locked).
        let thu = dt(2026, 12, 3, 20, 15);
        let d_thu = evaluate_access(&child, &scheds, 60 * 60, &[], thu);
        assert!(!d_thu.allowed);
        assert_eq!(d_thu.lock_reason, Some(LockReason::OutsideAllowedHours));

        // Friday 2026-12-04 20:15 -> uses Friday override (allowed, 180m limit, 22:30 bedtime).
        let fri = dt(2026, 12, 4, 20, 15);
        let d_fri = evaluate_access(&child, &scheds, 120 * 60, &[], fri);
        assert!(d_fri.allowed);
        assert_eq!(d_fri.daily_limit_secs, Some(180 * 60));
        assert_eq!(d_fri.remaining_secs, Some(60 * 60));
    }

    #[test]
    fn sleep_gap_clamping_ignores_suspend() {
        assert_eq!(clamp_tick_delta(Duration::from_secs(5), 30), 5);
        assert_eq!(clamp_tick_delta(Duration::from_secs(30), 30), 30);
        // Suspended for 8 hours -> clamped to 0 so budget is not burned.
        assert_eq!(clamp_tick_delta(Duration::from_secs(8 * 3600), 30), 0);
    }

    #[test]
    fn unlimited_daytime_enforces_bedtime_without_daily_cap() {
        let child = sample_child();
        let scheds = vec![
            DaySchedule {
                day_mask: WEEKDAY_MASK,
                daily_limit_mins: None,
                allowed_windows: vec![TimeWindow {
                    start: NaiveTime::from_hms_opt(7, 0, 0).unwrap(),
                    end: NaiveTime::from_hms_opt(20, 30, 0).unwrap(),
                }],
            },
            DaySchedule {
                day_mask: WEEKEND_MASK,
                daily_limit_mins: None,
                allowed_windows: vec![TimeWindow {
                    start: NaiveTime::from_hms_opt(7, 30, 0).unwrap(),
                    end: NaiveTime::from_hms_opt(21, 30, 0).unwrap(),
                }],
            },
        ];

        // Even after 8 hours of active usage on Thursday 15:00, general daytime stays open until 20:30.
        let afternoon = dt(2026, 12, 3, 15, 0);
        let d = evaluate_access(&child, &scheds, 8 * 3600, &[], afternoon);
        assert!(d.allowed);
        assert_eq!(d.daily_limit_secs, None);
        assert_eq!(d.remaining_secs, Some(330 * 60));
        assert!(d.limited_by_window);
        assert_eq!(d.window_ends_at.as_deref(), Some("20:30"));
        assert_eq!(d.warning_level, WarningLevel::None);

        // 10 minutes before bedtime -> FifteenMin warning still fires.
        let near_bedtime = dt(2026, 12, 3, 20, 20);
        let d_warn = evaluate_access(&child, &scheds, 10 * 3600, &[], near_bedtime);
        assert!(d_warn.allowed);
        assert_eq!(d_warn.remaining_secs, Some(10 * 60));
        assert_eq!(d_warn.warning_level, WarningLevel::FifteenMin);
        assert!(d_warn.limited_by_window);

        // Past 20:30 bedtime -> locked with OutsideAllowedHours.
        let bedtime = dt(2026, 12, 3, 20, 35);
        let d_bed = evaluate_access(&child, &scheds, 10 * 3600, &[], bedtime);
        assert!(!d_bed.allowed);
        assert_eq!(d_bed.lock_reason, Some(LockReason::OutsideAllowedHours));
        assert_eq!(d_bed.next_allowed.as_deref(), Some("tomorrow 07:00"));

        // DowntimeBypass extends past bedtime cleanly.
        let now_utc: DateTime<Utc> = bedtime.into();
        let bypass = Grant {
            id: "g-bed".into(),
            child_uid: 1001,
            kind: GrantKind::DowntimeBypass,
            target: None,
            delta_mins: 30,
            expires_at: now_utc + chrono::Duration::minutes(30),
            granted_by: "parent".into(),
            reason: Some("Finish essay".into()),
            created_at: now_utc,
        };
        let d_ext = evaluate_access(&child, &scheds, 10 * 3600, &[bypass], bedtime);
        assert!(d_ext.allowed);
        assert_eq!(d_ext.remaining_secs, Some(30 * 60));
        assert!(d_ext.limited_by_window);

        // Truly 24/7 unlimited (no daily limit and no allowed windows) stays open with None remaining.
        let open_all = vec![DaySchedule {
            day_mask: ALL_DAYS_MASK,
            daily_limit_mins: None,
            allowed_windows: vec![],
        }];
        let d_open = evaluate_access(&child, &open_all, 14 * 3600, &[], bedtime);
        assert!(d_open.allowed);
        assert_eq!(d_open.daily_limit_secs, None);
        assert_eq!(d_open.remaining_secs, None);
        assert!(!d_open.limited_by_window);
        assert_eq!(d_open.warning_level, WarningLevel::None);
    }

    #[test]
    fn app_rules_enforce_block_and_weekend_limit_independently() {
        let block_games = AppRule {
            id: "r-games".into(),
            child_uid: 1001,
            label: "All Games".into(),
            match_type: crate::protocol::AppMatchType::Category,
            match_value: "games".into(),
            action: AppAction::Block,
            daily_limit_mins: None,
            allowed_day_mask: None,
            allowed_window: None,
        };
        let thu = dt(2026, 12, 3, 15, 0);
        let d_blk = evaluate_app_rule_at(&block_games, "steam:413150", 0, &[], thu, false, FunTime::default());
        assert!(!d_blk.allowed);

        // Weekend-only game limit (120m/d): blocked on Thursday, allowed on Saturday up to 120m.
        let weekend_games = AppRule {
            id: "r-wknd".into(),
            child_uid: 1001,
            label: "All Games".into(),
            match_type: crate::protocol::AppMatchType::Category,
            match_value: "games".into(),
            action: AppAction::Limit,
            daily_limit_mins: Some(120),
            allowed_day_mask: Some(WEEKEND_MASK),
            allowed_window: None,
        };
        let d_thu = evaluate_app_rule_at(&weekend_games, "steam:413150", 0, &[], thu, false, FunTime::default());
        assert!(!d_thu.allowed);
        let sat = dt(2026, 12, 5, 14, 0);
        let d_sat = evaluate_app_rule_at(&weekend_games, "steam:413150", 30 * 60, &[], sat, false, FunTime::default());
        assert!(d_sat.allowed);
        assert_eq!(d_sat.remaining_secs, Some(90 * 60));
        let d_sat_done = evaluate_app_rule_at(&weekend_games, "steam:413150", 120 * 60, &[], sat, false, FunTime::default());
        assert!(!d_sat_done.allowed);

        // Category unlock grant ("category:games") unlocks All Games block rule AND matches weekend-only
        // limit outside allowed days for ONLY the granted unlock duration (30m, not the 120m weekend cap).
        let now_thu_utc = thu.to_utc();
        let games_unlock = Grant {
            id: "g-games".into(),
            child_uid: 1001,
            kind: GrantKind::AppUnlock,
            target: Some("category:games".into()),
            delta_mins: 30,
            expires_at: now_thu_utc + chrono::Duration::minutes(30),
            granted_by: "parent".into(),
            reason: Some("Chores done".into()),
            created_at: now_thu_utc,
        };
        let d_blk_unlocked = evaluate_app_rule_at(&block_games, "steam:413150", 0, std::slice::from_ref(&games_unlock), thu, false, FunTime::default());
        assert!(d_blk_unlocked.allowed);
        assert_eq!(d_blk_unlocked.remaining_secs, Some(30 * 60));

        let d_wknd_on_thu = evaluate_app_rule_at(&weekend_games, "steam:413150", 0, &[games_unlock], thu, false, FunTime::default());
        assert!(d_wknd_on_thu.allowed);
        assert_eq!(d_wknd_on_thu.remaining_secs, Some(30 * 60));

        // Per-app unlock grant ("flatpak:org.vinegarhq.Sober") unlocks ONLY Sober, leaving Steam games blocked.
        let sober_unlock = Grant {
            id: "g-sober".into(),
            child_uid: 1001,
            kind: GrantKind::AppUnlock,
            target: Some("flatpak:org.vinegarhq.Sober".into()),
            delta_mins: 20,
            expires_at: now_thu_utc + chrono::Duration::minutes(20),
            granted_by: "parent".into(),
            reason: Some("Roblox with sibling".into()),
            created_at: now_thu_utc,
        };
        let d_sober = evaluate_app_rule_at(&block_games, "flatpak:org.vinegarhq.Sober", 0, std::slice::from_ref(&sober_unlock), thu, false, FunTime::default());
        assert!(d_sober.allowed);
        assert_eq!(d_sober.remaining_secs, Some(20 * 60));
        let d_other = evaluate_app_rule_at(&block_games, "steam:413150", 0, &[sober_unlock], thu, false, FunTime::default());
        assert!(!d_other.allowed);
    }

    #[test]
    fn request_eligibility_enforces_single_pending_and_ten_min_reask_window() {
        let scheds = default_schedules();
        // Thursday 2026-12-03 15:00 (weekday: 120m daily limit, 07:00-20:00)
        let now = dt(2026, 12, 3, 15, 0);
        let now_utc = now.to_utc();

        // Eligible by default
        let e0 = evaluate_request_eligibility(None, false, None, &scheds, 0, &[], now, false);
        assert!(e0.allowed);
        assert_eq!(e0.reason, None);
        assert_eq!(e0.wait_secs, 0);

        // Local pending request blocks
        let pending = TimeRequest {
            id: "req-1".into(),
            child_uid: 1001,
            username: "leo".into(),
            kind: RequestKind::MoreTime,
            target: None,
            requested_mins: 30,
            note: None,
            status: crate::protocol::RequestStatus::Pending,
            created_at: now_utc,
            resolved_at: None,
            resolved_by: None,
        };
        let ep = evaluate_request_eligibility(Some(&pending), false, None, &scheds, 0, &[], now, false);
        assert!(!ep.allowed);
        assert_eq!(ep.reason, Some(RequestBlockReason::PendingRequest));
        assert_eq!(ep.active_kind, Some(RequestKind::MoreTime));

        // Hub-synced pending request also blocks even without a local row
        let esp = evaluate_request_eligibility(None, true, None, &scheds, 0, &[], now, false);
        assert!(!esp.allowed);
        assert_eq!(esp.reason, Some(RequestBlockReason::PendingRequest));

        // Approved AppUnlock (+30m -> expires 15:30): blocked until 15:20 (exact 10m boundary)
        let app_cd = ApprovedRequestCooldown {
            request_id: "req-app".into(),
            kind: RequestKind::UnlockApp,
            target: Some("steam:413150".into()),
            approved_at: now_utc,
            expires_at: now_utc + chrono::Duration::minutes(30),
            budget_date: None,
            budget_target_secs: None,
        };
        let e_at_start = evaluate_request_eligibility(None, false, Some(&app_cd), &scheds, 0, &[], now, false);
        assert!(!e_at_start.allowed);
        assert_eq!(e_at_start.reason, Some(RequestBlockReason::ApprovedCooldown));
        assert_eq!(e_at_start.wait_secs, 20 * 60);
        assert_eq!(e_at_start.retry_at, Some(now_utc + chrono::Duration::minutes(20)));
        assert_eq!(e_at_start.grant_expires_at, Some(now_utc + chrono::Duration::minutes(30)));

        // 10m01s before expiry -> still blocked (1s wait)
        let before_boundary = now + chrono::Duration::seconds(20 * 60 - 1);
        let e_before = evaluate_request_eligibility(None, false, Some(&app_cd), &scheds, 0, &[], before_boundary, false);
        assert!(!e_before.allowed);
        assert_eq!(e_before.wait_secs, 1);

        // Exactly 10m00s before expiry -> allowed!
        let at_boundary = now + chrono::Duration::minutes(20);
        let e_at = evaluate_request_eligibility(None, false, Some(&app_cd), &scheds, 0, &[], at_boundary, false);
        assert!(e_at.allowed);

        // Approved <=10m grant (e.g. +10m DowntimeBypass) is immediately eligible
        let short_cd = ApprovedRequestCooldown {
            request_id: "req-short".into(),
            kind: RequestKind::DowntimeBypass,
            target: None,
            approved_at: now_utc,
            expires_at: now_utc + chrono::Duration::minutes(10),
            budget_date: None,
            budget_target_secs: None,
        };
        assert!(evaluate_request_eligibility(None, false, Some(&short_cd), &scheds, 0, &[], now, false).allowed);
    }

    #[test]
    fn request_eligibility_tracks_capped_screen_time_usage_bedtime_and_day_rollover() {
        let scheds = default_schedules(); // 120m daily limit, 07:00-20:00
        let now = dt(2026, 12, 3, 15, 0);
        let now_utc = now.to_utc();
        let eod = dt(2026, 12, 4, 0, 0).to_utc();

        // Child used 120m (7200s) and received approved +30m MoreTime -> budget target 9000s (150m).
        let bonus_grant = Grant {
            id: "g-bonus".into(),
            child_uid: 1001,
            kind: GrantKind::ScreenTime,
            target: None,
            delta_mins: 30,
            expires_at: eod,
            granted_by: "parent".into(),
            reason: Some("Approved request req-mt".into()),
            created_at: now_utc,
        };
        let mt_cd = ApprovedRequestCooldown {
            request_id: "req-mt".into(),
            kind: RequestKind::MoreTime,
            target: None,
            approved_at: now_utc,
            expires_at: eod,
            budget_date: Some("2026-12-03".into()),
            budget_target_secs: Some(150 * 60),
        };

        // Immediately after approval (7200s used -> 30m left): must wait 20m of screen time
        let e1 = evaluate_request_eligibility(
            None, false, Some(&mt_cd), &scheds, 120 * 60, std::slice::from_ref(&bonus_grant), now, false,
        );
        assert!(!e1.allowed);
        assert_eq!(e1.reason, Some(RequestBlockReason::ApprovedCooldown));
        assert_eq!(e1.wait_secs, 20 * 60);
        assert_eq!(e1.retry_at, None); // active-usage based

        // After 19m59s of active usage (10m01s left): still blocked with 1s wait
        let e2 = evaluate_request_eligibility(
            None, false, Some(&mt_cd), &scheds, 120 * 60 + 19 * 60 + 59, std::slice::from_ref(&bonus_grant), now, false,
        );
        assert!(!e2.allowed);
        assert_eq!(e2.wait_secs, 1);

        // After 20m of active usage (10m00s left): eligible!
        let e3 = evaluate_request_eligibility(
            None, false, Some(&mt_cd), &scheds, 140 * 60, std::slice::from_ref(&bonus_grant), now, false,
        );
        assert!(e3.allowed);

        // Once all 30m are consumed (150m used), a later direct parent grant (+60m) must NOT re-trigger old request cooldown
        let extra_direct = Grant {
            id: "g-direct".into(),
            child_uid: 1001,
            kind: GrantKind::ScreenTime,
            target: None,
            delta_mins: 60,
            expires_at: eod,
            granted_by: "parent".into(),
            reason: Some("Chores".into()),
            created_at: now_utc,
        };
        let e_consumed = evaluate_request_eligibility(
            None, false, Some(&mt_cd), &scheds, 150 * 60, &[bonus_grant.clone(), extra_direct], now, false,
        );
        assert!(e_consumed.allowed);

        // Bedtime cutoff closer than remaining active budget: at 19:45 (15m before 20:00 bedtime),
        // even with 30m of unused budget, wait is only 5m wall-clock (and at 19:50 it is allowed!).
        let near_bed = dt(2026, 12, 3, 19, 45);
        let e_bed = evaluate_request_eligibility(
            None, false, Some(&mt_cd), &scheds, 120 * 60, std::slice::from_ref(&bonus_grant), near_bed, false,
        );
        assert!(!e_bed.allowed);
        assert_eq!(e_bed.wait_secs, 5 * 60);
        assert!(e_bed.retry_at.is_some());

        let ten_before_bed = dt(2026, 12, 3, 19, 50);
        let e_bed_ok = evaluate_request_eligibility(
            None, false, Some(&mt_cd), &scheds, 120 * 60, std::slice::from_ref(&bonus_grant), ten_before_bed, false,
        );
        assert!(e_bed_ok.allowed);

        // Next day rollover clears the previous day's cooldown
        let next_day = dt(2026, 12, 4, 9, 0);
        assert!(evaluate_request_eligibility(None, false, Some(&mt_cd), &scheds, 0, &[], next_day, false).allowed);
    }
}
