use chrono::{DateTime, Duration, Local, NaiveDate, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::de::DeserializeOwned;
use std::collections::BTreeMap;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use thiserror::Error;
use uuid::Uuid;

use crate::policy::{default_schedules, validate_schedules};
use crate::protocol::{
    ALL_DAYS_MASK, AppAction, AppMatchType, AppRule, AppUsageDay, ApprovedRequestCooldown,
    AuditEntry, AuditSeverity, BankRedemption, CandidateAccount, ChildLocalAiPolicy, ChildPolicyBundle, ChildRecord,
    DaySchedule, DeviceMaintStatus, DevicePlatform, DeviceRecord, FUN_TIME, FUN_TIME_KEY,
    DeviceKeyRecord, FocusModeState, FocusWindow, FunTime, Grant, GrantKind, GuardianTokenRecord, InstalledApp, LocalAiHarness, LocalAiHostBundle, LocalAiKeyHolder,
    LocalAiModelInfo, LoginGate, MaintAction, MaintJob, MaintJobStatus, PackageSource, RemoteKey, RemoteNeed, RequestKind,
    RequestStatus, SpokePinUnlock, SyncRole, SyncedAuditEvent, TimeRequest, TimeWindow, UsageDay,
    UsageReport, WebDomainUsageDay, WebFilterPolicy, WebRule, WebRuleAction, WebVisitRecord,
};

#[derive(Debug, Error)]
pub enum DbError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("invalid input: {0}")]
    Invalid(String),
}

pub type DbResult<T> = Result<T, DbError>;

const PIN_ESCALATION_WINDOW_SECS: i64 = 15 * 60;
const PIN_ESCALATION_THRESHOLD: usize = 3;

const CHILD_COLS: &str = "uid, username, display_name, enabled, manual_lock_until, created_at";
const REQUEST_SELECT: &str = "SELECT r.id, r.child_uid, c.username, r.kind, r.target, r.requested_mins, r.note, r.status, r.created_at, r.resolved_at, r.resolved_by FROM requests r JOIN children c ON c.uid = r.child_uid";
const MAINT_JOB_COLS: &str = "id, device_id, device_name, action, source, package_name, requested_by, status, exit_code, summary, log_tail, created_at, started_at, finished_at";
const DEVICE_MAINT_COLS: &str = "device_id, device_name, platform, distro, is_omarchy, pkg_manager, has_flatpak, pending_system_updates, pending_flatpak_updates, pending_packages_json, reboot_required, last_checked_at, last_updated_at, active_job_id, tray_version";

#[derive(Debug, Clone)]
pub struct NewGrant<'a> {
    pub child_uid: u32,
    pub kind: GrantKind,
    pub delta_mins: u32,
    pub target: Option<String>,
    pub granted_by: &'a str,
    pub reason: Option<String>,
    pub expires_at: DateTime<Utc>,
}

/// This machine's own id. A Hub snapshot restore must not replace it with the old Hub's.
pub const SETTING_DEVICE_ID: &str = "device_id";
/// Set while this machine's id is the hostname it was known by before v0.18.2.
const SETTING_DEVICE_ID_FROM_HOSTNAME: &str = "device_id_from_hostname";

#[derive(Debug, Clone)]
pub struct NewAppRule<'a> {
    pub child_uid: u32,
    pub label: &'a str,
    pub match_type: AppMatchType,
    pub match_value: &'a str,
    pub action: AppAction,
    pub daily_limit_mins: Option<u32>,
    pub allowed_day_mask: Option<u8>,
    pub allowed_window: Option<TimeWindow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinFailureOutcome {
    pub recent_failures: usize,
    pub escalated_severe: bool,
    pub cooldown_secs: u64,
}

pub struct Store {
    conn: Connection,
}

/// Tells keys apart without keeping them.
fn local_ai_key_fingerprint(key: &str) -> String {
    crate::crypto::blake2b_hex(b"vesper-local-ai-key-fingerprint-v1", key.trim().as_bytes())
}

impl Store {
    pub fn open(path: &Path) -> DbResult<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
            #[cfg(unix)]
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
        let conn = Connection::open(path)?;
        #[cfg(unix)]
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        let store = Self { conn };
        store.init()?;
        Ok(store)
    }

    pub fn open_in_memory() -> DbResult<Self> {
        let store = Self { conn: Connection::open_in_memory()? };
        store.init()?;
        Ok(store)
    }

    /// This machine's id on the Hub. A new machine stores a unique one, because laptops often share a
    /// hostname. Machines set up before ids were stored keep using their hostname, which the Hub knows.
    /// This machine's id. It never changes while the machine is a Hub or paired with one. Machines
    /// set up before v0.18.2 were known by hostname, which a rename changes and two laptops can
    /// share, so they keep that hostname as their id from now on, and take an id of their own the
    /// next time they start unpaired.
    pub fn device_id(&self, hostname: &str, paired: bool) -> DbResult<String> {
        let stored = self.get_setting(SETTING_DEVICE_ID)?;
        let from_hostname = self.get_setting(SETTING_DEVICE_ID_FROM_HOSTNAME)?.is_some();
        if let Some(id) = stored.as_ref().filter(|_| paired || !from_hostname) {
            return Ok(id.clone());
        }
        let in_use: bool = self.conn.query_row("SELECT EXISTS (SELECT 1 FROM settings) OR EXISTS (SELECT 1 FROM children)", [], |r| r.get(0))?;
        let keep_hostname = stored.is_none() && in_use && paired;
        let id = if keep_hostname { hostname.to_string() } else { format!("{hostname}-{}", crate::crypto::generate_random_hex(3)) };
        self.atomically(|| {
            if keep_hostname {
                self.set_setting(SETTING_DEVICE_ID_FROM_HOSTNAME, "true")?;
            } else {
                self.delete_setting(SETTING_DEVICE_ID_FROM_HOSTNAME)?;
            }
            self.set_setting(SETTING_DEVICE_ID, &id)
        })?;
        Ok(id)
    }

    /// Applies every write in `f` or none, so a power cut cannot leave a child without rules. Does not nest.
    fn atomically(&self, f: impl FnOnce() -> DbResult<()>) -> DbResult<()> {
        let tx = self.conn.unchecked_transaction()?;
        f()?;
        Ok(tx.commit()?)
    }

    fn init(&self) -> DbResult<()> {
        self.conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;
            PRAGMA busy_timeout = 5000;

            CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS children (
                uid INTEGER PRIMARY KEY, username TEXT NOT NULL UNIQUE, display_name TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1, manual_lock_until TEXT, created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS schedules (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                child_uid INTEGER NOT NULL REFERENCES children(uid) ON DELETE CASCADE,
                day_mask INTEGER NOT NULL, daily_limit_mins INTEGER, allowed_windows TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS app_rules (
                id TEXT PRIMARY KEY,
                child_uid INTEGER NOT NULL REFERENCES children(uid) ON DELETE CASCADE,
                label TEXT NOT NULL, match_type TEXT NOT NULL, match_value TEXT NOT NULL,
                action TEXT NOT NULL, daily_limit_mins INTEGER
            );
            CREATE TABLE IF NOT EXISTS grants (
                id TEXT PRIMARY KEY,
                child_uid INTEGER NOT NULL REFERENCES children(uid) ON DELETE CASCADE,
                kind TEXT NOT NULL, target TEXT, delta_mins INTEGER NOT NULL, expires_at TEXT NOT NULL,
                granted_by TEXT NOT NULL, reason TEXT, created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS requests (
                id TEXT PRIMARY KEY,
                child_uid INTEGER NOT NULL REFERENCES children(uid) ON DELETE CASCADE,
                kind TEXT NOT NULL, target TEXT, requested_mins INTEGER NOT NULL, note TEXT,
                status TEXT NOT NULL, created_at TEXT NOT NULL, resolved_at TEXT, resolved_by TEXT
            );
            CREATE TABLE IF NOT EXISTS usage_daily (
                child_uid INTEGER NOT NULL REFERENCES children(uid) ON DELETE CASCADE,
                date TEXT NOT NULL, active_secs INTEGER NOT NULL DEFAULT 0,
                idle_secs INTEGER NOT NULL DEFAULT 0, bonus_mins INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (child_uid, date)
            );
            CREATE TABLE IF NOT EXISTS usage_app_daily (
                child_uid INTEGER NOT NULL REFERENCES children(uid) ON DELETE CASCADE,
                date TEXT NOT NULL, app_key TEXT NOT NULL, app_label TEXT NOT NULL, category TEXT,
                active_secs INTEGER NOT NULL DEFAULT 0, blocked_attempts INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (child_uid, date, app_key)
            );
            CREATE TABLE IF NOT EXISTS audit_log (
                id INTEGER PRIMARY KEY AUTOINCREMENT, timestamp TEXT NOT NULL, severity TEXT NOT NULL,
                actor TEXT NOT NULL, action TEXT NOT NULL, details TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS pin_failures (
                id INTEGER PRIMARY KEY AUTOINCREMENT, child_uid INTEGER NOT NULL, timestamp TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS web_policies (
                child_uid INTEGER PRIMARY KEY REFERENCES children(uid) ON DELETE CASCADE,
                policy_json TEXT NOT NULL, updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS sync_devices (
                device_id TEXT PRIMARY KEY, device_name TEXT NOT NULL, role TEXT NOT NULL,
                version TEXT NOT NULL, last_seen TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS sync_remote_usage (
                username TEXT NOT NULL, device_id TEXT NOT NULL, date TEXT NOT NULL,
                active_secs INTEGER NOT NULL DEFAULT 0, idle_secs INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (username, device_id, date)
            );
            CREATE TABLE IF NOT EXISTS sync_remote_app_usage (
                username TEXT NOT NULL, device_id TEXT NOT NULL, date TEXT NOT NULL,
                app_key TEXT NOT NULL, app_label TEXT NOT NULL, category TEXT,
                active_secs INTEGER NOT NULL DEFAULT 0, blocked_attempts INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (username, device_id, date, app_key)
            );
            CREATE TABLE IF NOT EXISTS sync_imported_events (
                event_key TEXT PRIMARY KEY
            );
            CREATE TABLE IF NOT EXISTS web_rules (
                id TEXT PRIMARY KEY,
                child_uid INTEGER NOT NULL REFERENCES children(uid) ON DELETE CASCADE,
                domain TEXT NOT NULL,
                action TEXT NOT NULL,
                daily_limit_mins INTEGER,
                paused_until TEXT,
                created_at TEXT NOT NULL,
                UNIQUE(child_uid, domain)
            );
            CREATE TABLE IF NOT EXISTS usage_web_daily (
                child_uid INTEGER NOT NULL REFERENCES children(uid) ON DELETE CASCADE,
                date TEXT NOT NULL,
                domain TEXT NOT NULL,
                visits INTEGER NOT NULL DEFAULT 0,
                active_secs INTEGER NOT NULL DEFAULT 0,
                last_url TEXT NOT NULL DEFAULT '',
                last_title TEXT NOT NULL DEFAULT '',
                last_visited_at TEXT,
                PRIMARY KEY (child_uid, date, domain)
            );
            CREATE TABLE IF NOT EXISTS web_visits (
                child_uid INTEGER NOT NULL REFERENCES children(uid) ON DELETE CASCADE,
                date TEXT NOT NULL,
                domain TEXT NOT NULL,
                url TEXT NOT NULL,
                title TEXT NOT NULL DEFAULT '',
                browser TEXT NOT NULL DEFAULT '',
                visited_at TEXT NOT NULL,
                PRIMARY KEY (child_uid, visited_at, url)
            );
            CREATE INDEX IF NOT EXISTS idx_web_visits_child_time ON web_visits(child_uid, visited_at DESC);
            CREATE TABLE IF NOT EXISTS sync_remote_web_usage (
                username TEXT NOT NULL,
                device_id TEXT NOT NULL,
                date TEXT NOT NULL,
                domain TEXT NOT NULL,
                visits INTEGER NOT NULL DEFAULT 0,
                active_secs INTEGER NOT NULL DEFAULT 0,
                last_url TEXT NOT NULL DEFAULT '',
                last_title TEXT NOT NULL DEFAULT '',
                last_visited_at TEXT,
                PRIMARY KEY (username, device_id, date, domain)
            );
            CREATE TABLE IF NOT EXISTS sync_remote_web_visits (
                username TEXT NOT NULL,
                device_id TEXT NOT NULL,
                date TEXT NOT NULL,
                domain TEXT NOT NULL,
                url TEXT NOT NULL,
                title TEXT NOT NULL DEFAULT '',
                browser TEXT NOT NULL DEFAULT '',
                visited_at TEXT NOT NULL,
                PRIMARY KEY (username, device_id, visited_at, url)
            );
            CREATE INDEX IF NOT EXISTS idx_remote_web_visits_user_time ON sync_remote_web_visits(username, visited_at DESC);
            CREATE TABLE IF NOT EXISTS remote_keys (
                id TEXT PRIMARY KEY, label TEXT NOT NULL, public_key TEXT NOT NULL UNIQUE, created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS child_remote (
                child_uid INTEGER PRIMARY KEY REFERENCES children(uid) ON DELETE CASCADE,
                enabled INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS maint_jobs (
                id TEXT PRIMARY KEY, device_id TEXT NOT NULL, device_name TEXT NOT NULL,
                action TEXT NOT NULL, source TEXT, package_name TEXT, requested_by TEXT NOT NULL,
                status TEXT NOT NULL, exit_code INTEGER, summary TEXT, log_tail TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL, started_at TEXT, finished_at TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_maint_jobs_device_created ON maint_jobs(device_id, created_at DESC);
            CREATE TABLE IF NOT EXISTS device_maint_status (
                device_id TEXT PRIMARY KEY, device_name TEXT NOT NULL, distro TEXT NOT NULL,
                is_omarchy INTEGER NOT NULL DEFAULT 0, pkg_manager TEXT NOT NULL,
                has_flatpak INTEGER NOT NULL DEFAULT 0, pending_system_updates INTEGER NOT NULL DEFAULT 0,
                pending_flatpak_updates INTEGER NOT NULL DEFAULT 0, pending_packages_json TEXT NOT NULL DEFAULT '[]',
                reboot_required INTEGER NOT NULL DEFAULT 0, last_checked_at TEXT, last_updated_at TEXT,
                active_job_id TEXT
            );
            CREATE TABLE IF NOT EXISTS focus_windows (
                id TEXT PRIMARY KEY,
                child_uid INTEGER NOT NULL REFERENCES children(uid) ON DELETE CASCADE,
                label TEXT NOT NULL, day_mask INTEGER NOT NULL,
                start_time TEXT NOT NULL, end_time TEXT NOT NULL,
                pause_budget INTEGER NOT NULL DEFAULT 1
            );
            CREATE TABLE IF NOT EXISTS bank_redemptions (
                id TEXT PRIMARY KEY,
                username TEXT NOT NULL,
                minutes INTEGER NOT NULL,
                created_at TEXT NOT NULL,
                synced INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS spoke_pin_unlocks (
                id TEXT PRIMARY KEY,
                username TEXT NOT NULL,
                payload_json TEXT NOT NULL,
                created_at TEXT NOT NULL,
                synced INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS guardian_tokens (
                id TEXT PRIMARY KEY,
                label TEXT NOT NULL,
                token_hash TEXT NOT NULL UNIQUE,
                created_by TEXT NOT NULL,
                created_at TEXT NOT NULL,
                last_used_at TEXT
            );
            CREATE TABLE IF NOT EXISTS sync_device_keys (
                id TEXT PRIMARY KEY,
                key_hash TEXT UNIQUE,
                device_id TEXT,
                device_name TEXT NOT NULL,
                children_json TEXT NOT NULL DEFAULT '[]',
                created_at TEXT NOT NULL,
                confirmed_at TEXT,
                revoked_at TEXT,
                expires_at TEXT
            );
            CREATE TABLE IF NOT EXISTS local_ai_host (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                host TEXT NOT NULL,
                dns TEXT NOT NULL,
                api_key TEXT NOT NULL,
                models_json TEXT NOT NULL DEFAULT '[]',
                revision INTEGER NOT NULL DEFAULT 1,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS child_local_ai (
                child_uid INTEGER PRIMARY KEY REFERENCES children(uid) ON DELETE CASCADE,
                enabled INTEGER NOT NULL DEFAULT 0,
                allowed_recipes_json TEXT NOT NULL DEFAULT '[]',
                preferred_harness TEXT NOT NULL DEFAULT 'auto',
                omp_auto_approve INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL
            );
            -- Who was given a Local AI host's key, by name so it outlasts removing the child. Holds a
            -- fingerprint of the key, never the key.
            CREATE TABLE IF NOT EXISTS local_ai_key_holders (
                username TEXT NOT NULL,
                display_name TEXT NOT NULL,
                host TEXT NOT NULL,
                key_fingerprint TEXT NOT NULL,
                given_at TEXT NOT NULL,
                PRIMARY KEY (username, host)
            );
            "#,
        )?;
        for (tbl, col, def) in [
            ("sync_devices", "platform", "TEXT NOT NULL DEFAULT 'linux'"),
            ("sync_devices", "ssh_host", "TEXT"),
            ("sync_devices", "lan_ip", "TEXT"),
            ("sync_devices", "active_users_json", "TEXT NOT NULL DEFAULT '[]'"),
            ("sync_devices", "local_users_json", "TEXT NOT NULL DEFAULT '[]'"),
            ("sync_devices", "gliff_ready", "INTEGER NOT NULL DEFAULT 0"),
            ("sync_devices", "remote_needs_json", "TEXT"),
            ("sync_devices", "remote_host_key", "TEXT"),
            ("remote_keys", "token_id", "TEXT"),
            ("sync_devices", "installed_apps_json", "TEXT NOT NULL DEFAULT '[]'"),
            ("sync_devices", "refused_at", "TEXT"),
            ("sync_devices", "refused_reason", "TEXT"),
            ("device_maint_status", "platform", "TEXT NOT NULL DEFAULT 'linux'"),
            ("device_maint_status", "tray_version", "TEXT"),
            ("children", "focus_until", "TEXT"),
            ("children", "focus_pause_budget", "INTEGER NOT NULL DEFAULT 0"),
            ("children", "focus_reason", "TEXT"),
            ("children", "holiday_date", "TEXT"),
            ("children", "time_bank_mins", "INTEGER NOT NULL DEFAULT 0"),
            ("children", "synced_has_pending_request", "INTEGER NOT NULL DEFAULT 0"),
            ("children", "request_cooldown_json", "TEXT"),
            ("children", "fun_time_weekday_mins", "INTEGER NOT NULL DEFAULT 60"),
            ("children", "fun_time_weekend_mins", "INTEGER NOT NULL DEFAULT 120"),
            ("children", "bedtime_logout", "INTEGER NOT NULL DEFAULT 0"),
            ("children", "tray_confirms_lock", "INTEGER NOT NULL DEFAULT 0"),
            ("children", "bedtime_no_login", "INTEGER NOT NULL DEFAULT 0"),
            ("sync_devices", "login_gate", "TEXT"),
            ("sync_devices", "sessions_unreadable", "INTEGER NOT NULL DEFAULT 0"),
            ("sync_devices", "admin_children_json", "TEXT NOT NULL DEFAULT '[]'"),
            ("sync_devices", "input_children_json", "TEXT NOT NULL DEFAULT '[]'"),
            ("sync_devices", "locks_on_json", "TEXT"),
            ("sync_devices", "gone", "INTEGER NOT NULL DEFAULT 0"),
            ("app_rules", "allowed_day_mask", "INTEGER"),
            ("app_rules", "allowed_window", "TEXT"),
            ("bank_redemptions", "grants_json", "TEXT NOT NULL DEFAULT '[]'"),
            ("maint_jobs", "hub_synced", "INTEGER NOT NULL DEFAULT 0"),
            ("maint_jobs", "send_now", "INTEGER NOT NULL DEFAULT 0"),
        ] {
            self.ensure_column(tbl, col, def)?;
        }
        Ok(())
    }

    fn ensure_column(&self, table: &str, column: &str, col_def: &str) -> DbResult<()> {
        let mut stmt = self.conn.prepare(&format!("PRAGMA table_info({table})"))?;
        let exists = stmt
            .query_map([], |r| r.get::<_, String>(1))?
            .filter_map(Result::ok)
            .any(|n| n == column);
        if !exists {
            self.conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {column} {col_def}"), [])?;
        }
        Ok(())
    }

    fn query_vec<T, P, F>(&self, sql: &str, params: P, f: F) -> DbResult<Vec<T>>
    where
        P: rusqlite::Params,
        F: FnMut(&Row<'_>) -> rusqlite::Result<T>,
    {
        let mut stmt = self.conn.prepare(sql)?;
        stmt.query_map(params, f)?.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    fn query_opt<T, P, F>(&self, sql: &str, params: P, f: F) -> DbResult<Option<T>>
    where
        P: rusqlite::Params,
        F: FnOnce(&Row<'_>) -> rusqlite::Result<T>,
    {
        self.conn.query_row(sql, params, f).optional().map_err(Into::into)
    }

    // --- Children ---

    pub fn add_child(&self, uid: u32, username: &str, display_name: &str) -> DbResult<ChildRecord> {
        let now = Utc::now();
        let exists: Option<u32> = self.query_opt("SELECT uid FROM children WHERE uid = ?1 OR username = ?2", params![uid, username], |r| r.get(0))?;
        if exists.is_some() {
            return Err(DbError::Conflict(format!("child '{username}' (uid {uid}) is already enrolled")));
        }
        self.conn.execute(
            "INSERT INTO children (uid, username, display_name, enabled, manual_lock_until, created_at) VALUES (?1, ?2, ?3, 1, NULL, ?4)",
            params![uid, username, display_name, now.to_rfc3339()],
        )?;
        self.set_schedules(uid, &default_schedules())?;
        Ok(ChildRecord { uid, username: username.to_string(), display_name: display_name.to_string(), enabled: true, manual_lock_until: None, created_at: now })
    }

    pub fn remove_child(&self, username: &str) -> DbResult<()> {
        if self.conn.execute("DELETE FROM children WHERE username = ?1", params![username])? == 0 {
            return Err(DbError::NotFound(format!("child '{username}' not found")));
        }
        Ok(())
    }

    pub fn get_child_by_username(&self, username: &str) -> DbResult<Option<ChildRecord>> {
        self.query_opt(&format!("SELECT {CHILD_COLS} FROM children WHERE username = ?1"), params![username], row_to_child)
    }

    pub fn get_child_by_uid(&self, uid: u32) -> DbResult<Option<ChildRecord>> {
        self.query_opt(&format!("SELECT {CHILD_COLS} FROM children WHERE uid = ?1"), params![uid], row_to_child)
    }

    pub fn list_children(&self) -> DbResult<Vec<ChildRecord>> {
        self.query_vec(&format!("SELECT {CHILD_COLS} FROM children ORDER BY username ASC"), [], row_to_child)
    }

    pub fn set_manual_lock(&self, child_uid: u32, lock_until: Option<DateTime<Utc>>) -> DbResult<ChildRecord> {
        let affected = self.conn.execute("UPDATE children SET manual_lock_until = ?1 WHERE uid = ?2", params![lock_until.map(|dt| dt.to_rfc3339()), child_uid])?;
        if affected == 0 {
            return Err(DbError::NotFound(format!("child uid {child_uid} not found")));
        }
        self.get_child_by_uid(child_uid)?.ok_or_else(|| DbError::NotFound(format!("child uid {child_uid} not found")))
    }

    pub fn set_child_focus(&self, child_uid: u32, focus_until: Option<DateTime<Utc>>, pause_budget: bool, reason: Option<&str>) -> DbResult<FocusModeState> {
        let affected = self.conn.execute(
            "UPDATE children SET focus_until = ?1, focus_pause_budget = ?2, focus_reason = ?3 WHERE uid = ?4",
            params![focus_until.map(|dt| dt.to_rfc3339()), i64::from(pause_budget), reason, child_uid],
        )?;
        if affected == 0 {
            return Err(DbError::NotFound(format!("child uid {child_uid} not found")));
        }
        self.get_child_focus(child_uid, Utc::now())
    }

    pub fn get_child_focus(&self, child_uid: u32, now: DateTime<Utc>) -> DbResult<FocusModeState> {
        let row: Option<(Option<String>, i64, Option<String>)> = self.query_opt("SELECT focus_until, focus_pause_budget, focus_reason FROM children WHERE uid = ?1", params![child_uid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let Some((until_raw, pause_i, reason)) = row else { return Ok(FocusModeState::default()); };
        let until = until_raw.as_deref().map(parse_dt);
        if until.is_some_and(|dt| dt > now) {
            Ok(FocusModeState { active: true, until, pause_budget: pause_i != 0, reason, scheduled: false })
        } else {
            Ok(FocusModeState::default())
        }
    }

    pub fn set_child_holiday_date(&self, child_uid: u32, holiday_date: Option<&str>) -> DbResult<()> {
        if self.conn.execute("UPDATE children SET holiday_date = ?1 WHERE uid = ?2", params![holiday_date, child_uid])? == 0 {
            return Err(DbError::NotFound(format!("child uid {child_uid} not found")));
        }
        Ok(())
    }

    pub fn get_child_holiday_date(&self, child_uid: u32) -> DbResult<Option<String>> {
        self.conn.query_row("SELECT holiday_date FROM children WHERE uid = ?1", params![child_uid], |r| r.get::<_, Option<String>>(0)).optional().map(Option::flatten).map_err(Into::into)
    }

    // --- Schedules ---

    pub fn set_schedules(&self, child_uid: u32, schedules: &[DaySchedule]) -> DbResult<()> {
        validate_schedules(schedules).map_err(DbError::Invalid)?;
        self.atomically(|| {
            self.conn.execute("DELETE FROM schedules WHERE child_uid = ?1", params![child_uid])?;
            for s in schedules {
                self.conn.execute(
                    "INSERT INTO schedules (child_uid, day_mask, daily_limit_mins, allowed_windows) VALUES (?1, ?2, ?3, ?4)",
                    params![child_uid, i64::from(s.day_mask), s.daily_limit_mins.map(i64::from), serde_json::to_string(&s.allowed_windows)?],
                )?;
            }
            Ok(())
        })
    }

    pub fn get_schedules(&self, child_uid: u32) -> DbResult<Vec<DaySchedule>> {
        self.query_vec(
            "SELECT day_mask, daily_limit_mins, allowed_windows FROM schedules WHERE child_uid = ?1 ORDER BY id ASC",
            params![child_uid],
            |r| {
                let allowed_windows: Vec<TimeWindow> = parse_json_col(r, 2)?;
                Ok(DaySchedule { day_mask: r.get::<_, i64>(0)? as u8, daily_limit_mins: r.get::<_, Option<i64>>(1)?.map(|v| v as u32), allowed_windows })
            },
        )
    }

    // --- Grants ---

    pub fn add_grant(&self, g: NewGrant<'_>) -> DbResult<Grant> {
        let (id, now) = (Uuid::new_v4().to_string(), Utc::now());
        self.conn.execute(
            "INSERT INTO grants (id, child_uid, kind, target, delta_mins, expires_at, granted_by, reason, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![id, g.child_uid, serde_json::to_string(&g.kind)?, g.target, i64::from(g.delta_mins), g.expires_at.to_rfc3339(), g.granted_by, g.reason, now.to_rfc3339()],
        )?;
        if g.kind == GrantKind::ScreenTime {
            let today = Local::now().format("%Y-%m-%d").to_string();
            self.conn.execute(
                "INSERT INTO usage_daily (child_uid, date, active_secs, idle_secs, bonus_mins) VALUES (?1, ?2, 0, 0, ?3) ON CONFLICT(child_uid, date) DO UPDATE SET bonus_mins = bonus_mins + excluded.bonus_mins",
                params![g.child_uid, today, i64::from(g.delta_mins)],
            )?;
        }
        Ok(Grant { id, child_uid: g.child_uid, kind: g.kind, target: g.target, delta_mins: g.delta_mins, expires_at: g.expires_at, granted_by: g.granted_by.to_string(), reason: g.reason, created_at: now })
    }

    /// Idempotently inserts a grant synced from a Spoke (preserving its UUID) and records
    /// ScreenTime bonus minutes on the first insert only.
    pub fn insert_synced_grant(&self, child_uid: u32, g: &Grant) -> DbResult<bool> {
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO grants (id, child_uid, kind, target, delta_mins, expires_at, granted_by, reason, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                g.id,
                child_uid,
                serde_json::to_string(&g.kind)?,
                g.target,
                i64::from(g.delta_mins),
                g.expires_at.to_rfc3339(),
                g.granted_by,
                g.reason,
                g.created_at.to_rfc3339(),
            ],
        )?;
        if n > 0 && g.kind == GrantKind::ScreenTime {
            let today = Local::now().format("%Y-%m-%d").to_string();
            self.conn.execute(
                "INSERT INTO usage_daily (child_uid, date, active_secs, idle_secs, bonus_mins) VALUES (?1, ?2, 0, 0, ?3) ON CONFLICT(child_uid, date) DO UPDATE SET bonus_mins = bonus_mins + excluded.bonus_mins",
                params![child_uid, today, i64::from(g.delta_mins)],
            )?;
        }
        Ok(n > 0)
    }

    pub fn active_grants(&self, child_uid: u32, now: DateTime<Utc>) -> DbResult<Vec<Grant>> {
        self.query_vec(
            "SELECT id, child_uid, kind, target, delta_mins, expires_at, granted_by, reason, created_at FROM grants WHERE child_uid = ?1 AND expires_at > ?2 ORDER BY created_at ASC",
            params![child_uid, now.to_rfc3339()],
            |r| Ok(Grant {
                id: r.get(0)?,
                child_uid: r.get(1)?,
                kind: parse_json_col(r, 2)?,
                target: r.get(3)?,
                delta_mins: r.get::<_, i64>(4)? as u32,
                expires_at: parse_dt(&r.get::<_, String>(5)?),
                granted_by: r.get(6)?,
                reason: r.get(7)?,
                created_at: parse_dt(&r.get::<_, String>(8)?),
            }),
        )
    }

    // --- Time Requests ---

    pub fn create_request(&self, child_uid: u32, kind: RequestKind, target: Option<String>, requested_mins: u32, note: Option<String>) -> DbResult<TimeRequest> {
        let child = self.get_child_by_uid(child_uid)?.ok_or_else(|| DbError::NotFound(format!("child uid {child_uid} is not enrolled")))?;
        let (id, now) = (Uuid::new_v4().to_string(), Utc::now());
        self.conn.execute(
            "INSERT INTO requests (id, child_uid, kind, target, requested_mins, note, status, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![id, child_uid, serde_json::to_string(&kind)?, target, i64::from(requested_mins), note, serde_json::to_string(&RequestStatus::Pending)?, now.to_rfc3339()],
        )?;
        Ok(TimeRequest { id, child_uid, username: child.username, kind, target, requested_mins, note, status: RequestStatus::Pending, created_at: now, resolved_at: None, resolved_by: None })
    }

    pub fn list_requests(&self, include_resolved: bool) -> DbResult<Vec<TimeRequest>> {
        if include_resolved {
            self.query_vec(&format!("{REQUEST_SELECT} ORDER BY r.created_at DESC LIMIT 100"), [], row_to_request)
        } else {
            let pending_s = serde_json::to_string(&RequestStatus::Pending)?;
            self.query_vec(&format!("{REQUEST_SELECT} WHERE r.status = ?1 ORDER BY r.created_at ASC"), params![pending_s], row_to_request)
        }
    }

    pub fn pending_request_count(&self, child_uid: u32) -> DbResult<usize> {
        let pending_s = serde_json::to_string(&RequestStatus::Pending)?;
        let count: i64 = self.conn.query_row("SELECT COUNT(*) FROM requests WHERE child_uid = ?1 AND status = ?2", params![child_uid, pending_s], |r| r.get(0))?;
        Ok(count.max(0) as usize)
    }

    pub fn first_pending_request_for_child(&self, child_uid: u32) -> DbResult<Option<TimeRequest>> {
        let pending_s = serde_json::to_string(&RequestStatus::Pending)?;
        self.query_opt(&format!("{REQUEST_SELECT} WHERE r.child_uid = ?1 AND r.status = ?2 ORDER BY r.created_at ASC LIMIT 1"), params![child_uid, pending_s], row_to_request)
    }

    pub fn get_child_request_cooldown(&self, child_uid: u32) -> DbResult<Option<ApprovedRequestCooldown>> {
        let raw: Option<String> = self.query_opt("SELECT request_cooldown_json FROM children WHERE uid = ?1", params![child_uid], |r| r.get(0))?
            .flatten();
        Ok(raw.and_then(|s| serde_json::from_str::<ApprovedRequestCooldown>(&s).ok()))
    }

    pub fn set_child_request_cooldown(
        &self,
        child_uid: u32,
        cooldown: Option<&ApprovedRequestCooldown>,
    ) -> DbResult<()> {
        let raw = cooldown.map(serde_json::to_string).transpose()?;
        self.conn.execute(
            "UPDATE children SET request_cooldown_json = ?1 WHERE uid = ?2",
            params![raw, child_uid],
        )?;
        Ok(())
    }

    pub fn get_child_synced_has_pending_request(&self, child_uid: u32) -> DbResult<bool> {
        let flag: Option<i64> = self.query_opt("SELECT synced_has_pending_request FROM children WHERE uid = ?1", params![child_uid], |r| r.get(0))?;
        Ok(flag.unwrap_or(0) != 0)
    }

    pub fn set_child_request_sync_state(
        &self,
        child_uid: u32,
        has_pending: bool,
        cooldown: Option<&ApprovedRequestCooldown>,
    ) -> DbResult<()> {
        let raw = cooldown.map(serde_json::to_string).transpose()?;
        self.conn.execute(
            "UPDATE children SET synced_has_pending_request = ?1, request_cooldown_json = ?2 WHERE uid = ?3",
            params![i64::from(has_pending), raw, child_uid],
        )?;
        Ok(())
    }

    pub fn get_request(&self, request_id: &str) -> DbResult<Option<TimeRequest>> {
        self.query_opt(&format!("{REQUEST_SELECT} WHERE r.id = ?1"), params![request_id], row_to_request)
    }

    pub fn resolve_request(&self, request_id: &str, approve: bool, resolved_by: &str) -> DbResult<TimeRequest> {
        let new_status = if approve { RequestStatus::Approved } else { RequestStatus::Denied };
        let affected = self.conn.execute(
            "UPDATE requests SET status = ?1, resolved_at = ?2, resolved_by = ?3 WHERE id = ?4 AND status = ?5",
            params![serde_json::to_string(&new_status)?, Utc::now().to_rfc3339(), resolved_by, request_id, serde_json::to_string(&RequestStatus::Pending)?],
        )?;
        if affected == 0 {
            return Err(DbError::NotFound(format!("pending request '{request_id}' not found")));
        }
        self.conn.query_row(&format!("{REQUEST_SELECT} WHERE r.id = ?1"), params![request_id], row_to_request).map_err(Into::into)
    }

    /// Transitions a locally `Pending` request on a Spoke to its Hub-resolved status
    /// (`Approved` or `Denied`). Returns `Ok(Some(req))` only when a row actually transitioned.
    pub fn apply_synced_request_resolution(
        &self,
        request_id: &str,
        status: RequestStatus,
        resolved_at: Option<DateTime<Utc>>,
        resolved_by: Option<&str>,
    ) -> DbResult<Option<TimeRequest>> {
        if status == RequestStatus::Pending {
            return Ok(None);
        }
        let status_s = serde_json::to_string(&status)?;
        let pending_s = serde_json::to_string(&RequestStatus::Pending)?;
        let ts = resolved_at.unwrap_or_else(Utc::now).to_rfc3339();
        let affected = self.conn.execute(
            "UPDATE requests SET status = ?1, resolved_at = ?2, resolved_by = ?3 WHERE id = ?4 AND status = ?5",
            params![status_s, ts, resolved_by, request_id, pending_s],
        )?;
        if affected == 0 {
            return Ok(None);
        }
        self.get_request(request_id)
    }

    // --- App Rules & Per-App Usage ---

    pub fn add_app_rule(&self, r: NewAppRule<'_>) -> DbResult<AppRule> {
        let (val, label) = (r.match_value.trim(), r.label.trim());
        if val.is_empty() || label.is_empty() {
            return Err(DbError::Invalid("app rule label and match_value are required".to_string()));
        }
        if r.action == AppAction::Limit && r.daily_limit_mins == Some(0) {
            return Err(DbError::Invalid("daily_limit_mins must be more than 0, or left out to use Fun time".to_string()));
        }
        if let Some(m) = r.allowed_day_mask
            && (m == 0 || (m & !ALL_DAYS_MASK) != 0)
        {
            return Err(DbError::Invalid(format!("invalid allowed_day_mask: {m}")));
        }
        let id = Uuid::new_v4().to_string();
        let win_s = r.allowed_window.as_ref().map(TimeWindow::format_range);
        self.conn.execute(
            "INSERT INTO app_rules (id, child_uid, label, match_type, match_value, action, daily_limit_mins, allowed_day_mask, allowed_window) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![id, r.child_uid, label, serde_json::to_string(&r.match_type)?, val, serde_json::to_string(&r.action)?, r.daily_limit_mins.map(i64::from), r.allowed_day_mask.map(i64::from), win_s],
        )?;
        Ok(AppRule {
            id, child_uid: r.child_uid, label: label.to_string(), match_type: r.match_type,
            match_value: val.to_string(), action: r.action, daily_limit_mins: r.daily_limit_mins,
            allowed_day_mask: r.allowed_day_mask, allowed_window: r.allowed_window,
        })
    }

    pub fn remove_app_rule(&self, rule_id: &str) -> DbResult<()> {
        if self.conn.execute("DELETE FROM app_rules WHERE id = ?1", params![rule_id])? == 0 {
            return Err(DbError::NotFound(format!("app rule '{rule_id}' not found")));
        }
        Ok(())
    }

    pub fn list_app_rules(&self, child_uid: u32) -> DbResult<Vec<AppRule>> {
        self.query_vec(
            "SELECT id, child_uid, label, match_type, match_value, action, daily_limit_mins, allowed_day_mask, allowed_window FROM app_rules WHERE child_uid = ?1 ORDER BY label ASC",
            params![child_uid],
            |r| {
                let win_raw: Option<String> = r.get(8)?;
                Ok(AppRule {
                    id: r.get(0)?,
                    child_uid: r.get(1)?,
                    label: r.get(2)?,
                    match_type: parse_json_col(r, 3)?,
                    match_value: r.get(4)?,
                    action: parse_json_col(r, 5)?,
                    daily_limit_mins: r.get::<_, Option<i64>>(6)?.map(|v| v.max(0) as u32),
                    allowed_day_mask: r.get::<_, Option<i64>>(7)?.map(|v| (v & 0x7f) as u8),
                    allowed_window: win_raw.and_then(|s| TimeWindow::parse(&s).ok()),
                })
            },
        )
    }

    // --- Scheduled Focus Windows ---

    pub fn add_focus_window(&self, child_uid: u32, label: &str, day_mask: u8, window: &TimeWindow, pause_budget: bool) -> DbResult<FocusWindow> {
        let label = label.trim();
        if label.is_empty() || label.len() > 64 {
            return Err(DbError::Invalid("focus window label must be 1..=64 chars".to_string()));
        }
        if day_mask == 0 || (day_mask & !ALL_DAYS_MASK) != 0 {
            return Err(DbError::Invalid(format!("invalid day_mask: {day_mask}")));
        }
        if window.start == window.end {
            return Err(DbError::Invalid("focus window start and end cannot be equal".to_string()));
        }
        let id = Uuid::new_v4().to_string();
        self.conn.execute(
            "INSERT INTO focus_windows (id, child_uid, label, day_mask, start_time, end_time, pause_budget) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, child_uid, label, i64::from(day_mask), window.start.format("%H:%M").to_string(), window.end.format("%H:%M").to_string(), i64::from(pause_budget)],
        )?;
        Ok(FocusWindow { id, child_uid, label: label.to_string(), day_mask, window: window.clone(), pause_budget })
    }

    pub fn list_focus_windows(&self, child_uid: u32) -> DbResult<Vec<FocusWindow>> {
        self.query_vec(
            "SELECT id, child_uid, label, day_mask, start_time, end_time, pause_budget FROM focus_windows WHERE child_uid = ?1 ORDER BY start_time ASC, label ASC",
            params![child_uid],
            |r| {
                let start_s: String = r.get(4)?;
                let end_s: String = r.get(5)?;
                let win = TimeWindow::parse(&format!("{start_s}-{end_s}"))
                    .map_err(|e| rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, e))))?;
                Ok(FocusWindow {
                    id: r.get(0)?,
                    child_uid: r.get(1)?,
                    label: r.get(2)?,
                    day_mask: (r.get::<_, i64>(3)? & 0x7f) as u8,
                    window: win,
                    pause_budget: r.get::<_, i64>(6)? != 0,
                })
            },
        )
    }

    pub fn remove_focus_window(&self, window_id: &str) -> DbResult<()> {
        if self.conn.execute("DELETE FROM focus_windows WHERE id = ?1", params![window_id])? == 0 {
            return Err(DbError::NotFound(format!("focus window '{window_id}' not found")));
        }
        Ok(())
    }

    pub fn replace_focus_windows(&self, child_uid: u32, windows: &[FocusWindow]) -> DbResult<()> {
        self.atomically(|| {
            self.conn.execute("DELETE FROM focus_windows WHERE child_uid = ?1", params![child_uid])?;
            for fw in windows {
                self.conn.execute(
                    "INSERT INTO focus_windows (id, child_uid, label, day_mask, start_time, end_time, pause_budget) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![fw.id, child_uid, fw.label, i64::from(fw.day_mask), fw.window.start.format("%H:%M").to_string(), fw.window.end.format("%H:%M").to_string(), i64::from(fw.pause_budget)],
                )?;
            }
            Ok(())
        })
    }

    // --- Earned Time Bank ---

    pub fn get_time_bank_mins(&self, child_uid: u32) -> DbResult<u32> {
        let v: i64 = self.query_opt("SELECT time_bank_mins FROM children WHERE uid = ?1", params![child_uid], |r| r.get(0))?.unwrap_or(0);
        Ok(v.max(0) as u32)
    }

    pub fn set_time_bank_mins(&self, child_uid: u32, mins: u32) -> DbResult<()> {
        self.conn.execute("UPDATE children SET time_bank_mins = ?1 WHERE uid = ?2", params![i64::from(mins.min(1440)), child_uid])?;
        Ok(())
    }

    pub fn adjust_time_bank_mins(&self, child_uid: u32, delta_mins: i32) -> DbResult<u32> {
        let cur = i64::from(self.get_time_bank_mins(child_uid)?);
        let next = (cur + i64::from(delta_mins)).clamp(0, 1440) as u32;
        self.set_time_bank_mins(child_uid, next)?;
        Ok(next)
    }

    pub fn redeem_time_bank_mins(&self, child_uid: u32, mins: u32) -> DbResult<u32> {
        if mins == 0 || mins > 240 {
            return Err(DbError::Invalid("redeem minutes must be between 1 and 240".to_string()));
        }
        let cur = self.get_time_bank_mins(child_uid)?;
        if cur < mins {
            return Err(DbError::Invalid(format!("only {cur}m available in earned time bank")));
        }
        let next = cur - mins;
        self.set_time_bank_mins(child_uid, next)?;
        Ok(next)
    }

    /// Atomically deducts up to `requested_mins` from the child's earned time bank.
    /// Returns `(granted_mins, remaining_balance_mins)` so a Hub can never over-grant
    /// when concurrent Spoke redemptions or parent adjustments exceed the available balance.
    pub fn redeem_up_to_time_bank_mins(&self, child_uid: u32, requested_mins: u32) -> DbResult<(u32, u32)> {
        if requested_mins == 0 || requested_mins > 240 {
            return Err(DbError::Invalid("redeem minutes must be between 1 and 240".to_string()));
        }
        let cur = self.get_time_bank_mins(child_uid)?;
        let granted = requested_mins.min(cur);
        let next = cur.saturating_sub(granted);
        if granted > 0 {
            self.set_time_bank_mins(child_uid, next)?;
        }
        Ok((granted, next))
    }

    pub fn record_bank_redemption(&self, r: &BankRedemption, synced: bool) -> DbResult<bool> {
        self.record_bank_redemption_with_grants(r, &[], synced)
    }

    pub fn record_bank_redemption_with_grants(
        &self,
        r: &BankRedemption,
        grants: &[Grant],
        synced: bool,
    ) -> DbResult<bool> {
        let grants_json = serde_json::to_string(grants)?;
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO bank_redemptions (id, username, minutes, created_at, synced, grants_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![r.id, r.username, i64::from(r.minutes), r.created_at.to_rfc3339(), i64::from(synced), grants_json],
        )?;
        Ok(n > 0)
    }

    pub fn list_unsynced_bank_redemptions(&self) -> DbResult<Vec<BankRedemption>> {
        self.query_vec(
            "SELECT id, username, minutes, created_at FROM bank_redemptions WHERE synced = 0 ORDER BY created_at ASC LIMIT 50",
            [],
            |r| Ok(BankRedemption {
                id: r.get(0)?,
                username: r.get(1)?,
                minutes: r.get::<_, i64>(2)?.max(0) as u32,
                created_at: parse_dt(&r.get::<_, String>(3)?),
            }),
        )
    }

    pub fn list_unsynced_bank_redemptions_with_grants(&self) -> DbResult<Vec<(BankRedemption, Vec<Grant>)>> {
        self.query_vec(
            "SELECT id, username, minutes, created_at, grants_json FROM bank_redemptions WHERE synced = 0 ORDER BY created_at ASC LIMIT 50",
            [],
            |r| {
                let red = BankRedemption {
                    id: r.get(0)?,
                    username: r.get(1)?,
                    minutes: r.get::<_, i64>(2)?.max(0) as u32,
                    created_at: parse_dt(&r.get::<_, String>(3)?),
                };
                let grants: Vec<Grant> = parse_json_col(r, 4).unwrap_or_default();
                Ok((red, grants))
            },
        )
    }

    pub fn mark_bank_redemptions_synced(&self, ids: &[String]) -> DbResult<()> {
        for id in ids {
            self.conn.execute("UPDATE bank_redemptions SET synced = 1 WHERE id = ?1", params![id])?;
        }
        Ok(())
    }

    pub fn record_spoke_pin_unlock(&self, u: &SpokePinUnlock, synced: bool) -> DbResult<bool> {
        let payload = serde_json::to_string(u)?;
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO spoke_pin_unlocks (id, username, payload_json, created_at, synced) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![u.id, u.username, payload, u.created_at.to_rfc3339(), i64::from(synced)],
        )?;
        Ok(n > 0)
    }

    pub fn list_unsynced_spoke_pin_unlocks(&self) -> DbResult<Vec<SpokePinUnlock>> {
        self.query_vec(
            "SELECT payload_json FROM spoke_pin_unlocks WHERE synced = 0 ORDER BY created_at ASC LIMIT 50",
            [],
            |r| parse_json_col(r, 0),
        )
    }

    pub fn mark_spoke_pin_unlocks_synced(&self, ids: &[String]) -> DbResult<()> {
        for id in ids {
            self.conn.execute("UPDATE spoke_pin_unlocks SET synced = 1 WHERE id = ?1", params![id])?;
        }
        Ok(())
    }

    pub fn record_app_usage(&self, child_uid: u32, date: NaiveDate, app_key: &str, app_label: &str, category: Option<&str>, active_delta_secs: u64) -> DbResult<()> {
        self.conn.execute(
            "INSERT INTO usage_app_daily (child_uid, date, app_key, app_label, category, active_secs, blocked_attempts) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0)
             ON CONFLICT(child_uid, date, app_key) DO UPDATE SET app_label = excluded.app_label, category = COALESCE(excluded.category, usage_app_daily.category), active_secs = active_secs + excluded.active_secs",
            params![child_uid, date.format("%Y-%m-%d").to_string(), app_key, app_label, category, active_delta_secs as i64],
        )?;
        Ok(())
    }

    pub fn record_app_blocked(&self, child_uid: u32, date: NaiveDate, app_key: &str, app_label: &str, category: Option<&str>) -> DbResult<()> {
        self.conn.execute(
            "INSERT INTO usage_app_daily (child_uid, date, app_key, app_label, category, active_secs, blocked_attempts) VALUES (?1, ?2, ?3, ?4, ?5, 0, 1)
             ON CONFLICT(child_uid, date, app_key) DO UPDATE SET app_label = excluded.app_label, category = COALESCE(excluded.category, usage_app_daily.category), blocked_attempts = blocked_attempts + 1",
            params![child_uid, date.format("%Y-%m-%d").to_string(), app_key, app_label, category],
        )?;
        Ok(())
    }

    pub fn app_active_secs_on_date(&self, child_uid: u32, date: NaiveDate, app_key: &str) -> DbResult<u64> {
        let secs: Option<i64> = self.query_opt("SELECT active_secs FROM usage_app_daily WHERE child_uid = ?1 AND date = ?2 AND app_key = ?3", params![child_uid, date.format("%Y-%m-%d").to_string(), app_key], |r| r.get(0))?;
        Ok(secs.unwrap_or(0).max(0) as u64)
    }

    pub fn category_active_secs_on_date(&self, child_uid: u32, date: NaiveDate, category: &str) -> DbResult<u64> {
        let secs: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(active_secs), 0) FROM usage_app_daily WHERE child_uid = ?1 AND date = ?2 AND LOWER(COALESCE(category, '')) = LOWER(?3)",
            params![child_uid, date.format("%Y-%m-%d").to_string(), category.trim()],
            |r| r.get(0),
        )?;
        Ok(secs.max(0) as u64)
    }

    pub fn app_usage_on_date(&self, child_uid: u32, date: NaiveDate) -> DbResult<Vec<AppUsageDay>> {
        self.query_vec(
            "SELECT date, app_key, app_label, category, active_secs, blocked_attempts FROM usage_app_daily WHERE child_uid = ?1 AND date = ?2 ORDER BY app_key = ?3 DESC, active_secs DESC, blocked_attempts DESC LIMIT 32",
            params![child_uid, date.format("%Y-%m-%d").to_string(), FUN_TIME_KEY],
            row_to_app_usage,
        )
    }

    pub fn app_usage_since(&self, child_uid: u32, days: u32) -> DbResult<Vec<AppUsageDay>> {
        let start = (Local::now().date_naive() - Duration::days(i64::from(days.clamp(1, 90) - 1))).format("%Y-%m-%d").to_string();
        self.query_vec(
            "SELECT date, app_key, app_label, category, active_secs, blocked_attempts FROM usage_app_daily WHERE child_uid = ?1 AND date >= ?2 ORDER BY date DESC, active_secs DESC LIMIT 200",
            params![child_uid, start],
            row_to_app_usage,
        )
    }

    // --- Web & DNS Filter Policies ---

    pub fn get_web_policy(&self, child_uid: u32) -> DbResult<WebFilterPolicy> {
        let raw: Option<String> = self.query_opt("SELECT policy_json FROM web_policies WHERE child_uid = ?1", params![child_uid], |r| r.get(0))?;
        raw.map_or_else(|| Ok(WebFilterPolicy::default()), |s| Ok(serde_json::from_str(&s)?))
    }

    pub fn set_web_policy(&self, child_uid: u32, policy: &WebFilterPolicy) -> DbResult<()> {
        self.conn.execute(
            "INSERT INTO web_policies (child_uid, policy_json, updated_at) VALUES (?1, ?2, ?3) ON CONFLICT(child_uid) DO UPDATE SET policy_json = excluded.policy_json, updated_at = excluded.updated_at",
            params![child_uid, serde_json::to_string(policy)?, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    // --- Website Rules (Ban / Pause / Daily Limit) & Browsing Activity ---

    pub fn list_web_rules(&self, child_uid: u32) -> DbResult<Vec<WebRule>> {
        self.query_vec(
            "SELECT id, child_uid, domain, action, daily_limit_mins, paused_until, created_at FROM web_rules WHERE child_uid = ?1 ORDER BY domain ASC",
            params![child_uid],
            row_to_web_rule,
        )
    }

    pub fn upsert_web_rule(
        &self,
        child_uid: u32,
        domain: &str,
        action: WebRuleAction,
        daily_limit_mins: Option<u32>,
        paused_until: Option<DateTime<Utc>>,
    ) -> DbResult<WebRule> {
        let now = Utc::now();
        let existing_id: Option<String> = self.query_opt("SELECT id FROM web_rules WHERE child_uid = ?1 AND domain = ?2", params![child_uid, domain], |r| r.get(0))?;
        let id = existing_id.unwrap_or_else(|| Uuid::new_v4().to_string());
        let paused_s = paused_until.map(|d| d.to_rfc3339());
        self.conn.execute(
            "INSERT INTO web_rules (id, child_uid, domain, action, daily_limit_mins, paused_until, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(child_uid, domain) DO UPDATE SET
               action = excluded.action,
               daily_limit_mins = excluded.daily_limit_mins,
               paused_until = excluded.paused_until",
            params![id, child_uid, domain, serde_json::to_string(&action)?, daily_limit_mins.map(i64::from), paused_s, now.to_rfc3339()],
        )?;
        Ok(WebRule {
            id,
            child_uid,
            domain: domain.to_string(),
            action,
            daily_limit_mins,
            paused_until,
            created_at: now,
        })
    }

    pub fn remove_web_rule(&self, rule_id: &str) -> DbResult<bool> {
        Ok(self.conn.execute("DELETE FROM web_rules WHERE id = ?1", params![rule_id])? > 0)
    }

    pub fn replace_synced_web_rules(&self, child_uid: u32, rules: &[WebRule]) -> DbResult<()> {
        self.atomically(|| {
            self.conn.execute("DELETE FROM web_rules WHERE child_uid = ?1", params![child_uid])?;
            for r in rules {
                self.conn.execute(
                    "INSERT INTO web_rules (id, child_uid, domain, action, daily_limit_mins, paused_until, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        r.id,
                        child_uid,
                        r.domain,
                        serde_json::to_string(&r.action)?,
                        r.daily_limit_mins.map(i64::from),
                        r.paused_until.map(|d| d.to_rfc3339()),
                        r.created_at.to_rfc3339()
                    ],
                )?;
            }
            Ok(())
        })
    }

    pub fn upsert_web_domain_usage(&self, child_uid: u32, u: &WebDomainUsageDay) -> DbResult<()> {
        self.conn.execute(
            "INSERT INTO usage_web_daily (child_uid, date, domain, visits, active_secs, last_url, last_title, last_visited_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(child_uid, date, domain) DO UPDATE SET
               visits = MAX(usage_web_daily.visits, excluded.visits),
               active_secs = MAX(usage_web_daily.active_secs, excluded.active_secs),
               last_url = CASE WHEN excluded.last_url != '' THEN excluded.last_url ELSE usage_web_daily.last_url END,
               last_title = CASE WHEN excluded.last_title != '' THEN excluded.last_title ELSE usage_web_daily.last_title END,
               last_visited_at = COALESCE(excluded.last_visited_at, usage_web_daily.last_visited_at)",
            params![
                child_uid,
                u.date,
                u.domain,
                i64::from(u.visits),
                u.active_secs as i64,
                u.last_url,
                u.last_title,
                u.last_visited_at.map(|d| d.to_rfc3339())
            ],
        )?;
        Ok(())
    }

    pub fn add_web_domain_secs(&self, child_uid: u32, date: NaiveDate, domain: &str, secs: u64) -> DbResult<()> {
        self.conn.execute(
            "INSERT INTO usage_web_daily (child_uid, date, domain, active_secs) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(child_uid, date, domain) DO UPDATE SET active_secs = active_secs + excluded.active_secs",
            params![child_uid, date.format("%Y-%m-%d").to_string(), domain, secs as i64],
        )?;
        Ok(())
    }

    /// Like `add_web_domain_secs`, but a website not yet listed today is added only while the child has
    /// fewer than `max_sites` today. Says whether the time was recorded.
    pub fn add_web_domain_secs_within(&self, child_uid: u32, date: NaiveDate, domain: &str, secs: u64, max_sites: usize) -> DbResult<bool> {
        let date = date.format("%Y-%m-%d").to_string();
        let changed = self.conn.execute(
            "UPDATE usage_web_daily SET active_secs = active_secs + ?4 WHERE child_uid = ?1 AND date = ?2 AND domain = ?3",
            params![child_uid, date, domain, secs as i64],
        )?;
        if changed > 0 {
            return Ok(true);
        }
        let added = self.conn.execute(
            "INSERT INTO usage_web_daily (child_uid, date, domain, active_secs)
             SELECT ?1, ?2, ?3, ?4 WHERE (SELECT COUNT(*) FROM usage_web_daily WHERE child_uid = ?1 AND date = ?2) < ?5",
            params![child_uid, date, domain, secs as i64, max_sites as i64],
        )?;
        Ok(added > 0)
    }

    pub fn record_web_visit(&self, child_uid: u32, v: &WebVisitRecord) -> DbResult<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO web_visits (child_uid, date, domain, url, title, browser, visited_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![child_uid, v.date, v.domain, v.url, v.title, v.browser, v.visited_at.to_rfc3339()],
        )?;
        let _ = self.conn.execute(
            "DELETE FROM web_visits WHERE child_uid = ?1 AND rowid NOT IN (SELECT rowid FROM web_visits WHERE child_uid = ?1 ORDER BY visited_at DESC LIMIT 500)",
            params![child_uid],
        );
        Ok(())
    }

    fn replace_remote_web_usage_for_device(&self, username: &str, device_id: &str, date: &str, entries: &[WebDomainUsageDay]) -> DbResult<()> {
        self.atomically(|| {
            self.conn.execute(
                "DELETE FROM sync_remote_web_usage WHERE username = ?1 AND device_id = ?2 AND date = ?3",
                params![username, device_id, date],
            )?;
            entries.iter().filter(|u| u.date == date).try_for_each(|u| self.upsert_remote_web_usage(username, device_id, u))
        })
    }

    pub fn upsert_remote_web_usage(&self, username: &str, device_id: &str, u: &WebDomainUsageDay) -> DbResult<()> {
        self.conn.execute(
            "INSERT INTO sync_remote_web_usage (username, device_id, date, domain, visits, active_secs, last_url, last_title, last_visited_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(username, device_id, date, domain) DO UPDATE SET
               visits = excluded.visits,
               active_secs = excluded.active_secs,
               last_url = excluded.last_url,
               last_title = excluded.last_title,
               last_visited_at = excluded.last_visited_at",
            params![
                username,
                device_id,
                u.date,
                u.domain,
                i64::from(u.visits),
                u.active_secs as i64,
                u.last_url,
                u.last_title,
                u.last_visited_at.map(|d| d.to_rfc3339())
            ],
        )?;
        Ok(())
    }

    pub fn upsert_remote_web_visit(&self, username: &str, device_id: &str, v: &WebVisitRecord) -> DbResult<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO sync_remote_web_visits (username, device_id, date, domain, url, title, browser, visited_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![username, device_id, v.date, v.domain, v.url, v.title, v.browser, v.visited_at.to_rfc3339()],
        )?;
        let _ = self.conn.execute(
            "DELETE FROM sync_remote_web_visits WHERE username = ?1 AND rowid NOT IN (SELECT rowid FROM sync_remote_web_visits WHERE username = ?1 ORDER BY visited_at DESC LIMIT 500)",
            params![username],
        );
        Ok(())
    }

    pub fn web_usage_on_date(&self, child_uid: u32, date: NaiveDate) -> DbResult<Vec<WebDomainUsageDay>> {
        self.query_vec(
            "SELECT date, domain, visits, active_secs, last_url, last_title, last_visited_at
             FROM usage_web_daily WHERE child_uid = ?1 AND date = ?2
             ORDER BY active_secs DESC, visits DESC LIMIT 60",
            params![child_uid, date.format("%Y-%m-%d").to_string()],
            row_to_web_usage,
        )
    }

    pub fn recent_web_visits_for_child(&self, child_uid: u32, limit: u32) -> DbResult<Vec<WebVisitRecord>> {
        self.query_vec(
            "SELECT date, domain, url, title, browser, visited_at FROM web_visits WHERE child_uid = ?1 ORDER BY visited_at DESC LIMIT ?2",
            params![child_uid, i64::from(limit.clamp(1, 200))],
            row_to_web_visit,
        )
    }

    pub fn pooled_web_usage_since(&self, child: &ChildRecord, days: u32, exclude_device_id: &str) -> DbResult<Vec<WebDomainUsageDay>> {
        let start = (Local::now().date_naive() - Duration::days(i64::from(days.clamp(1, 90) - 1))).format("%Y-%m-%d").to_string();
        let local = self.query_vec(
            "SELECT date, domain, visits, active_secs, last_url, last_title, last_visited_at
             FROM usage_web_daily WHERE child_uid = ?1 AND date >= ?2",
            params![child.uid, start],
            row_to_web_usage,
        )?;
        let remote = self.query_vec(
            "SELECT date, domain, visits, active_secs, last_url, last_title, last_visited_at
             FROM sync_remote_web_usage WHERE username = ?1 AND device_id != ?2 AND date >= ?3",
            params![child.username, exclude_device_id, start],
            row_to_web_usage,
        )?;
        let mut by_domain: std::collections::HashMap<String, WebDomainUsageDay> = std::collections::HashMap::new();
        for item in local.into_iter().chain(remote) {
            by_domain
                .entry(item.domain.clone())
                .and_modify(|e| {
                    e.visits = e.visits.saturating_add(item.visits);
                    e.active_secs = e.active_secs.saturating_add(item.active_secs);
                    if item.date > e.date {
                        e.date = item.date.clone();
                    }
                    let newer = match (item.last_visited_at, e.last_visited_at) {
                        (Some(a), Some(b)) => a > b,
                        (Some(_), None) => true,
                        _ => false,
                    };
                    if newer || e.last_url.is_empty() {
                        if !item.last_url.is_empty() { e.last_url = item.last_url.clone(); }
                        if !item.last_title.is_empty() { e.last_title = item.last_title.clone(); }
                        if item.last_visited_at.is_some() { e.last_visited_at = item.last_visited_at; }
                    }
                })
                .or_insert(item);
        }
        let mut merged: Vec<WebDomainUsageDay> = by_domain.into_values().collect();
        merged.sort_by(|a, b| b.active_secs.cmp(&a.active_secs).then_with(|| b.visits.cmp(&a.visits)).then_with(|| a.domain.cmp(&b.domain)));
        merged.truncate(60);
        Ok(merged)
    }

    pub fn pooled_web_usage_today_for_domain(&self, child: &ChildRecord, date: NaiveDate, domain: &str, exclude_device_id: &str) -> u64 {
        let date_s = date.format("%Y-%m-%d").to_string();
        let local: i64 = self
            .conn
            .query_row(
                "SELECT active_secs FROM usage_web_daily WHERE child_uid = ?1 AND date = ?2 AND domain = ?3",
                params![child.uid, date_s, domain],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(0);
        let remote: i64 = self
            .conn
            .query_row(
                "SELECT SUM(active_secs) FROM sync_remote_web_usage WHERE username = ?1 AND device_id != ?2 AND date = ?3 AND domain = ?4",
                params![child.username, exclude_device_id, date_s, domain],
                |r| r.get::<_, Option<i64>>(0),
            )
            .ok()
            .flatten()
            .unwrap_or(0);
        (local.max(0) as u64).saturating_add(remote.max(0) as u64)
    }

    pub fn pooled_web_visits_since(&self, child: &ChildRecord, days: u32, exclude_device_id: &str, limit: u32) -> DbResult<Vec<WebVisitRecord>> {
        let start = (Local::now().date_naive() - Duration::days(i64::from(days.clamp(1, 90) - 1))).format("%Y-%m-%d").to_string();
        let local = self.query_vec(
            "SELECT date, domain, url, title, browser, visited_at FROM web_visits WHERE child_uid = ?1 AND date >= ?2 ORDER BY visited_at DESC LIMIT 120",
            params![child.uid, start],
            row_to_web_visit,
        )?;
        let remote = self.query_vec(
            "SELECT date, domain, url, title, browser, visited_at FROM sync_remote_web_visits WHERE username = ?1 AND device_id != ?2 AND date >= ?3 ORDER BY visited_at DESC LIMIT 120",
            params![child.username, exclude_device_id, start],
            row_to_web_visit,
        )?;
        let mut seen: std::collections::HashSet<(String, String)> = std::collections::HashSet::new();
        let mut all: Vec<WebVisitRecord> = Vec::new();
        for v in local.into_iter().chain(remote) {
            if seen.insert((v.visited_at.to_rfc3339(), v.url.clone())) {
                all.push(v);
            }
        }
        all.sort_by_key(|a| std::cmp::Reverse(a.visited_at));
        all.truncate(limit.clamp(1, 200) as usize);
        Ok(all)
    }

    pub fn prune_infra_app_usage(&self, ignored_keys: &[&str]) -> DbResult<()> {
        for key in ignored_keys {
            let _ = self.conn.execute("DELETE FROM usage_app_daily WHERE LOWER(app_key) = LOWER(?1)", params![key]);
            let _ = self.conn.execute("DELETE FROM sync_remote_app_usage WHERE LOWER(app_key) = LOWER(?1)", params![key]);
        }
        const INFRA_PREDICATE: &str = "
            LOWER(app_key) LIKE 'bin:%crashpad%'
            OR LOWER(app_key) LIKE 'bin:gvfs%'
            OR LOWER(app_key) LIKE 'bin:dbus%'
            OR LOWER(app_key) LIKE 'bin:xdg-%'
            OR LOWER(app_key) LIKE 'bin:fcitx%'
            OR LOWER(app_key) LIKE 'bin:ibus-%'
            OR LOWER(app_key) LIKE 'bin:fusermount%'
            OR LOWER(app_key) LIKE 'bin:gnome-keyring%'
            OR LOWER(app_key) LIKE 'bin:at-spi%'
            OR LOWER(app_key) LIKE 'bin:hypr%'
            OR LOWER(app_key) LIKE 'bin:omarchy-%'
            OR LOWER(app_key) LIKE 'bin:wl-%'
            OR LOWER(app_key) LIKE 'bin:systemd-%'
            OR LOWER(app_key) LIKE 'bin:polkit%'
            OR LOWER(app_key) LIKE 'bin:pipewire%'
            OR LOWER(app_key) LIKE 'bin:pressure-vessel%'
            OR LOWER(app_key) LIKE 'bin:steam-runtime%'
            OR LOWER(app_key) LIKE 'bin:srt-%'
            OR LOWER(app_key) LIKE 'bin:flatpak-%'
            OR LOWER(app_key) LIKE 'bin:swayosd%'
            OR LOWER(app_key) LIKE 'bin:swaync%'
            OR LOWER(app_key) LIKE 'bin:kwallet%'
            OR LOWER(app_key) LIKE 'bin:gsd-%'
            OR LOWER(app_key) LIKE 'bin:goa-%'
            OR LOWER(app_key) LIKE 'bin:evolution-%'
            OR LOWER(app_key) LIKE 'bin:tracker-%'
            OR LOWER(app_key) LIKE 'bin:localsearch%'
            OR LOWER(app_key) LIKE 'bin:tinysparql%'
            OR LOWER(app_key) LIKE 'bin:pinentry%'
            OR LOWER(app_key) LIKE 'bin:uwsm%'
            OR LOWER(app_key) LIKE 'bin:elephant%'
            OR LOWER(app_key) LIKE 'bin:vesper%'
            OR LOWER(app_key) LIKE 'desktop:org.omarchy.%'
            OR LOWER(app_key) LIKE 'desktop:omarchy-%'
            OR LOWER(app_key) = 'desktop:foot-server'
            OR LOWER(app_key) LIKE 'desktop:vesper%'
            OR LOWER(app_key) LIKE 'desktop:dev.deusvult.vesper%'
            OR LOWER(app_key) LIKE 'desktop:xdg-%'
            OR LOWER(app_key) LIKE 'desktop:polkit%'
            OR LOWER(app_key) LIKE 'desktop:fcitx%'
            OR LOWER(app_key) LIKE 'desktop:org.fcitx.%'
            OR LOWER(app_key) LIKE 'desktop:blueman-%'
        ";
        let _ = self.conn.execute(&format!("DELETE FROM usage_app_daily WHERE {INFRA_PREDICATE}"), []);
        let _ = self.conn.execute(&format!("DELETE FROM sync_remote_app_usage WHERE {INFRA_PREDICATE}"), []);
        Ok(())
    }

    /// One-time cleanup for keys that previously collected false positives (e.g. `bin:foot` from
    /// Omarchy's screensaver / `foot --server` before cmdline filtering) without wiping future
    /// legitimate sessions on subsequent restarts.
    pub fn prune_app_usage_keys_once(&self, setting_key: &str, keys: &[&str]) -> DbResult<bool> {
        if self.get_setting(setting_key)?.is_some() {
            return Ok(false);
        }
        for key in keys {
            let _ = self.conn.execute("DELETE FROM usage_app_daily WHERE LOWER(app_key) = LOWER(?1)", params![key]);
            let _ = self.conn.execute("DELETE FROM sync_remote_app_usage WHERE LOWER(app_key) = LOWER(?1)", params![key]);
        }
        self.set_setting(setting_key, "1")?;
        Ok(true)
    }

    // --- Multi-Machine Homelab Sync ---

    pub fn upsert_sync_device(&self, device_id: &str, device_name: &str, role: SyncRole, version: &str, now: DateTime<Utc>) -> DbResult<()> {
        self.conn.execute(
            "INSERT INTO sync_devices (device_id, device_name, role, version, last_seen) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(device_id) DO UPDATE SET device_name = excluded.device_name, role = excluded.role, version = excluded.version, last_seen = excluded.last_seen",
            params![device_id, device_name, serde_json::to_string(&role)?, version, now.to_rfc3339()],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_sync_device_meta(
        &self,
        device_id: &str,
        ssh_host: Option<&str>,
        lan_ip: Option<&str>,
        active_users: &[String],
        local_users: Option<&[CandidateAccount]>,
        gliff_ready: bool,
        remote_needs: Option<&[RemoteNeed]>,
        remote_host_key: Option<&str>,
        installed_apps: Option<&[InstalledApp]>,
    ) -> DbResult<()> {
        let users_json = serde_json::to_string(active_users)?;
        let local_users_json = local_users.map(serde_json::to_string).transpose()?;
        let needs_json = remote_needs.map(serde_json::to_string).transpose()?;
        let apps_json = installed_apps.map(serde_json::to_string).transpose()?;
        self.conn.execute(
            "UPDATE sync_devices SET ssh_host = ?2, lan_ip = ?3, active_users_json = ?4, local_users_json = COALESCE(?5, local_users_json), gliff_ready = ?6, installed_apps_json = COALESCE(?7, installed_apps_json), remote_needs_json = ?8, remote_host_key = ?9 WHERE device_id = ?1",
            params![device_id, ssh_host, lan_ip, users_json, local_users_json, i64::from(gliff_ready), apps_json, needs_json, remote_host_key],
        )?;
        Ok(())
    }

    /// Notes why the Hub refused a computer syncing as a device it lists, for the console.
    pub fn record_sync_refusal(&self, device_id: &str, reason: &str, now: DateTime<Utc>) -> DbResult<()> {
        self.conn.execute(
            "UPDATE sync_devices SET refused_at = ?2, refused_reason = ?3 WHERE device_id = ?1",
            params![device_id, now.to_rfc3339(), reason],
        )?;
        Ok(())
    }

    pub fn remove_sync_device(&self, device_id: &str) -> DbResult<bool> {
        let affected = self.conn.execute("DELETE FROM sync_devices WHERE device_id = ?1", params![device_id])?;
        let _ = self.conn.execute("DELETE FROM device_maint_status WHERE device_id = ?1", params![device_id]);
        let _ = self.conn.execute("DELETE FROM sync_remote_usage WHERE device_id = ?1", params![device_id]);
        let _ = self.conn.execute("DELETE FROM sync_remote_app_usage WHERE device_id = ?1", params![device_id]);
        let _ = self.conn.execute("DELETE FROM sync_remote_web_usage WHERE device_id = ?1", params![device_id]);
        let _ = self.conn.execute("DELETE FROM sync_remote_web_visits WHERE device_id = ?1", params![device_id]);
        Ok(affected > 0)
    }

    pub fn list_synced_installed_apps(&self) -> DbResult<Vec<InstalledApp>> {
        let pairs: Vec<(String, String)> = self.query_vec("SELECT device_name, installed_apps_json FROM sync_devices ORDER BY device_name ASC", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let mut out = Vec::new();
        for (device_name, apps_json) in pairs {
            for mut app in serde_json::from_str::<Vec<InstalledApp>>(&apps_json).unwrap_or_default() {
                if app.device_name.is_none() { app.device_name = Some(device_name.clone()); }
                out.push(app);
            }
        }
        Ok(out)
    }

    pub fn set_sync_device_platform(&self, device_id: &str, platform: DevicePlatform) -> DbResult<()> {
        self.conn.execute(
            "UPDATE sync_devices SET platform = ?2 WHERE device_id = ?1",
            params![device_id, platform.as_str()],
        )?;
        Ok(())
    }

    pub fn set_sync_device_login_gate(&self, device_id: &str, gate: Option<LoginGate>) -> DbResult<()> {
        let gate = gate.map(|g| serde_json::to_string(&g)).transpose()?;
        self.conn.execute("UPDATE sync_devices SET login_gate = ?2 WHERE device_id = ?1", params![device_id, gate])?;
        Ok(())
    }

    pub fn set_sync_device_sessions_unreadable(&self, device_id: &str, unreadable: bool) -> DbResult<()> {
        self.conn.execute("UPDATE sync_devices SET sessions_unreadable = ?2 WHERE device_id = ?1", params![device_id, unreadable])?;
        Ok(())
    }

    pub fn set_sync_device_admin_children(&self, device_id: &str, children: &[String]) -> DbResult<()> {
        self.conn.execute("UPDATE sync_devices SET admin_children_json = ?2 WHERE device_id = ?1", params![device_id, serde_json::to_string(children)?])?;
        Ok(())
    }

    pub fn set_sync_device_input_children(&self, device_id: &str, children: &[String]) -> DbResult<()> {
        self.conn.execute("UPDATE sync_devices SET input_children_json = ?2 WHERE device_id = ?1", params![device_id, serde_json::to_string(children)?])?;
        Ok(())
    }

    /// Returns whether it differs from what the device reported before.
    pub fn set_sync_device_locks_on(&self, device_id: &str, locks: Option<&BTreeMap<String, DateTime<Utc>>>) -> DbResult<bool> {
        let json = locks.map(serde_json::to_string).transpose()?;
        Ok(self.conn.execute("UPDATE sync_devices SET locks_on_json = ?2 WHERE device_id = ?1 AND locks_on_json IS NOT ?2", params![device_id, json])? > 0)
    }

    /// Counts the device as offline until it syncs again, unless it has since `since`. Returns whether that changed anything.
    pub fn mark_sync_device_gone(&self, device_id: &str, since: DateTime<Utc>) -> DbResult<bool> {
        Ok(self.conn.execute("UPDATE sync_devices SET gone = 1 WHERE device_id = ?1 AND gone = 0 AND last_seen < ?2", params![device_id, since.to_rfc3339()])? > 0)
    }

    /// The opposite of `mark_sync_device_gone`, for a device that syncs again.
    pub fn mark_sync_device_back(&self, device_id: &str) -> DbResult<bool> {
        Ok(self.conn.execute("UPDATE sync_devices SET gone = 0 WHERE device_id = ?1 AND gone = 1", params![device_id])? > 0)
    }

    pub fn list_sync_devices(&self, now: DateTime<Utc>) -> DbResult<Vec<DeviceRecord>> {
        let mut devices = self.query_vec(
            "SELECT device_id, device_name, role, version, last_seen, platform, ssh_host, lan_ip, active_users_json, local_users_json, gliff_ready,
                    refused_at, refused_reason, login_gate, remote_needs_json, remote_host_key, sessions_unreadable, admin_children_json, input_children_json,
                    locks_on_json, gone
             FROM sync_devices ORDER BY device_name ASC",
            [],
            |r| {
                let last_seen = parse_dt(&r.get::<_, String>(4)?);
                let platform_raw: String = r.get(5)?;
                Ok(DeviceRecord {
                    device_id: r.get(0)?,
                    device_name: r.get(1)?,
                    role: serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or(SyncRole::Spoke),
                    version: r.get(3)?,
                    last_seen,
                    online: (now - last_seen).num_seconds() <= 120 && !r.get::<_, bool>(20)?,
                    platform: DevicePlatform::parse_str(&platform_raw),
                    ssh_host: r.get::<_, Option<String>>(6)?.filter(|h| is_plain_host(h)),
                    lan_ip: r.get::<_, Option<String>>(7)?.filter(|h| is_plain_host(h)),
                    active_users: serde_json::from_str(&r.get::<_, String>(8)?).unwrap_or_default(),
                    local_users: serde_json::from_str(&r.get::<_, String>(9)?).unwrap_or_default(),
                    gliff_ready: r.get::<_, i64>(10)? != 0,
                    remote_needs: r.get::<_, Option<String>>(14)?.and_then(|s| serde_json::from_str(&s).ok()),
                    remote_host_key: r.get(15)?,
                    // A refused computer retries every sync, so an older refusal means it stopped.
                    refused_at: r.get::<_, Option<String>>(11)?.map(|s| parse_dt(&s)).filter(|t| now - *t < chrono::Duration::days(1)),
                    refused_reason: r.get(12)?,
                    own_key: false,
                    unconfirmed_children: Vec::new(),
                    login_gate: r.get::<_, Option<String>>(13)?.and_then(|g| serde_json::from_str(&g).ok()),
                    sessions_unreadable: r.get(16)?,
                    admin_children: serde_json::from_str(&r.get::<_, String>(17)?).unwrap_or_default(),
                    input_children: serde_json::from_str(&r.get::<_, String>(18)?).unwrap_or_default(),
                    locks_on: r.get::<_, Option<String>>(19)?.and_then(|s| serde_json::from_str(&s).ok()),
                })
            },
        )?;
        let children: Vec<String> = self.list_children()?.into_iter().map(|c| c.username).collect();
        for d in &mut devices {
            let Some(key) = self.active_device_key(&d.device_id)?.filter(|k| k.confirmed_at.is_some()) else { continue };
            d.own_key = true;
            let reported = |name: &String| d.local_users.iter().any(|u| &u.username == name) || d.active_users.contains(name);
            d.unconfirmed_children = children.iter().filter(|c| !key.children.contains(c) && reported(c)).cloned().collect();
        }
        Ok(devices)
    }

    pub fn upsert_remote_usage(&self, username: &str, device_id: &str, date: &str, active_secs: u64, idle_secs: u64) -> DbResult<()> {
        self.conn.execute(
            "INSERT INTO sync_remote_usage (username, device_id, date, active_secs, idle_secs) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(username, device_id, date) DO UPDATE SET active_secs = excluded.active_secs, idle_secs = excluded.idle_secs",
            params![username, device_id, date, active_secs as i64, idle_secs as i64],
        )?;
        Ok(())
    }

    pub fn daily_usage_on_date(&self, child_uid: u32, date: NaiveDate) -> DbResult<(u64, u64)> {
        let row: Option<(i64, i64)> = self.query_opt("SELECT active_secs, idle_secs FROM usage_daily WHERE child_uid = ?1 AND date = ?2", params![child_uid, date.format("%Y-%m-%d").to_string()], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let (a, i) = row.unwrap_or((0, 0));
        Ok((a.max(0) as u64, i.max(0) as u64))
    }

    pub fn other_devices_usage_on_date(&self, username: &str, exclude_device_id: &str, date: NaiveDate) -> DbResult<(u64, u64)> {
        let (a, i): (Option<i64>, Option<i64>) = self.conn.query_row(
            "SELECT SUM(active_secs), SUM(idle_secs) FROM sync_remote_usage WHERE username = ?1 AND device_id != ?2 AND date = ?3",
            params![username, exclude_device_id, date.format("%Y-%m-%d").to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((a.unwrap_or(0).max(0) as u64, i.unwrap_or(0).max(0) as u64))
    }

    pub fn other_devices_active_secs(&self, username: &str, exclude_device_id: &str, date: NaiveDate) -> DbResult<u64> {
        Ok(self.other_devices_usage_on_date(username, exclude_device_id, date)?.0)
    }

    pub fn upsert_remote_app_usage(&self, username: &str, device_id: &str, u: &AppUsageDay) -> DbResult<()> {
        self.conn.execute(
            "INSERT INTO sync_remote_app_usage (username, device_id, date, app_key, app_label, category, active_secs, blocked_attempts)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(username, device_id, date, app_key) DO UPDATE SET
               app_label = excluded.app_label,
               category = COALESCE(excluded.category, sync_remote_app_usage.category),
               active_secs = excluded.active_secs,
               blocked_attempts = excluded.blocked_attempts",
            params![username, device_id, u.date, u.app_key, u.app_label, u.category, u.active_secs as i64, i64::from(u.blocked_attempts)],
        )?;
        Ok(())
    }

    pub fn replace_remote_app_usage_for_device(
        &self,
        username: &str,
        device_id: &str,
        date: &str,
        entries: &[AppUsageDay],
    ) -> DbResult<()> {
        self.atomically(|| {
            self.conn.execute(
                "DELETE FROM sync_remote_app_usage WHERE username = ?1 AND device_id = ?2 AND date = ?3",
                params![username, device_id, date],
            )?;
            for u in entries {
                if u.date == date && !u.app_key.trim().is_empty() {
                    self.upsert_remote_app_usage(username, device_id, u)?;
                }
            }
            Ok(())
        })
    }

    pub fn pooled_app_active_secs_on_date(
        &self,
        child: &ChildRecord,
        date: NaiveDate,
        app_key: &str,
        exclude_device_id: &str,
    ) -> DbResult<u64> {
        let local = self.app_active_secs_on_date(child.uid, date, app_key)?;
        let date_s = date.format("%Y-%m-%d").to_string();
        let remote: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(active_secs), 0) FROM sync_remote_app_usage
             WHERE username = ?1 AND device_id != ?2 AND date = ?3 AND app_key = ?4",
            params![child.username, exclude_device_id, date_s, app_key],
            |r| r.get(0),
        )?;
        Ok(local.saturating_add(remote.max(0) as u64))
    }

    pub fn pooled_category_active_secs_on_date(
        &self,
        child: &ChildRecord,
        date: NaiveDate,
        category: &str,
        exclude_device_id: &str,
    ) -> DbResult<u64> {
        let local = self.category_active_secs_on_date(child.uid, date, category)?;
        let date_s = date.format("%Y-%m-%d").to_string();
        let remote: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(active_secs), 0) FROM sync_remote_app_usage
             WHERE username = ?1 AND device_id != ?2 AND date = ?3 AND LOWER(COALESCE(category, '')) = LOWER(?4)",
            params![child.username, exclude_device_id, date_s, category.trim()],
            |r| r.get(0),
        )?;
        Ok(local.saturating_add(remote.max(0) as u64))
    }

    /// Seconds of Fun time used: its games and apps, counted once however many are open, plus its websites.
    pub fn fun_time_used_secs(&self, child: &ChildRecord, date: NaiveDate, exclude_device_id: &str) -> u64 {
        let sites: u64 = self
            .list_web_rules(child.uid)
            .unwrap_or_default()
            .iter()
            .filter(|r| r.in_fun_time())
            .map(|r| self.pooled_web_usage_today_for_domain(child, date, &r.domain, exclude_device_id))
            .sum();
        self.pooled_category_active_secs_on_date(child, date, FUN_TIME, exclude_device_id).unwrap_or(0).saturating_add(sites)
    }

    /// Seconds that count toward `rule` when it matches `app_key`.
    pub fn app_rule_used_secs(&self, child: &ChildRecord, date: NaiveDate, rule: Option<&AppRule>, app_key: &str, exclude_device_id: &str) -> u64 {
        match rule {
            Some(r) if r.in_fun_time() => self.fun_time_used_secs(child, date, exclude_device_id),
            Some(r) if r.match_type == AppMatchType::Category => {
                self.pooled_category_active_secs_on_date(child, date, &r.match_value, exclude_device_id).unwrap_or(0)
            }
            _ => self.pooled_app_active_secs_on_date(child, date, app_key, exclude_device_id).unwrap_or(0),
        }
    }

    pub fn get_fun_time(&self, child_uid: u32) -> FunTime {
        self.conn
            .query_row(
                "SELECT fun_time_weekday_mins, fun_time_weekend_mins FROM children WHERE uid = ?1",
                params![child_uid],
                |r| Ok(FunTime { weekday_mins: r.get(0)?, weekend_mins: r.get(1)? }),
            )
            .unwrap_or_default()
    }

    pub fn get_bedtime_logout(&self, child_uid: u32) -> bool {
        self.query_opt("SELECT bedtime_logout FROM children WHERE uid = ?1", params![child_uid], |r| r.get(0)).ok().flatten().unwrap_or(false)
    }

    pub fn set_bedtime_logout(&self, child_uid: u32, enabled: bool) -> DbResult<()> {
        self.conn.execute("UPDATE children SET bedtime_logout = ?1 WHERE uid = ?2", params![enabled, child_uid])?;
        Ok(())
    }

    /// Whether this child's tray has said that Vesper's lock screen was showing, at least once.
    pub fn tray_confirms_lock(&self, child_uid: u32) -> bool {
        self.query_opt("SELECT tray_confirms_lock FROM children WHERE uid = ?1", params![child_uid], |r| r.get(0)).ok().flatten().unwrap_or(false)
    }

    pub fn note_tray_confirms_lock(&self, child_uid: u32) -> DbResult<()> {
        self.conn.execute("UPDATE children SET tray_confirms_lock = 1 WHERE uid = ?1 AND tray_confirms_lock = 0", params![child_uid])?;
        Ok(())
    }

    pub fn get_bedtime_no_login(&self, child_uid: u32) -> bool {
        self.query_opt("SELECT bedtime_no_login FROM children WHERE uid = ?1", params![child_uid], |r| r.get(0)).ok().flatten().unwrap_or(false)
    }

    pub fn set_bedtime_no_login(&self, child_uid: u32, enabled: bool) -> DbResult<()> {
        self.conn.execute("UPDATE children SET bedtime_no_login = ?1 WHERE uid = ?2", params![enabled, child_uid])?;
        Ok(())
    }

    /// A restored backup turns these on for nobody.
    pub fn turn_off_bedtime_switches(&self) -> DbResult<()> {
        self.conn.execute("UPDATE children SET bedtime_logout = 0, bedtime_no_login = 0", [])?;
        Ok(())
    }

    /// Which trays confirm the lock screen belongs to the computer that saw them, not to a copy of its database.
    pub fn forget_confirming_trays(&self) -> DbResult<()> {
        self.conn.execute("UPDATE children SET tray_confirms_lock = 0", [])?;
        Ok(())
    }

    pub fn set_fun_time(&self, child_uid: u32, f: FunTime) -> DbResult<()> {
        self.conn.execute(
            "UPDATE children SET fun_time_weekday_mins = ?1, fun_time_weekend_mins = ?2 WHERE uid = ?3",
            params![f.weekday_mins, f.weekend_mins, child_uid],
        )?;
        Ok(())
    }

    pub fn pooled_app_usage_on_date(&self, child: &ChildRecord, date: NaiveDate, exclude_device_id: &str) -> DbResult<Vec<AppUsageDay>> {
        let date_s = date.format("%Y-%m-%d").to_string();
        let local = self.app_usage_on_date(child.uid, date)?;
        let remote = self.query_vec(
            "SELECT date, app_key, MAX(app_label), MAX(category), SUM(active_secs), SUM(blocked_attempts)
             FROM sync_remote_app_usage
             WHERE username = ?1 AND device_id != ?2 AND date = ?3
             GROUP BY date, app_key",
            params![child.username, exclude_device_id, date_s],
            row_to_app_usage,
        )?;
        Ok(merge_app_usage_rows(local, remote, 32))
    }

    pub fn pooled_app_usage_since(&self, child: &ChildRecord, days: u32, exclude_device_id: &str) -> DbResult<Vec<AppUsageDay>> {
        let start = (Local::now().date_naive() - Duration::days(i64::from(days.clamp(1, 90) - 1))).format("%Y-%m-%d").to_string();
        let local = self.app_usage_since(child.uid, days)?;
        let remote = self.query_vec(
            "SELECT date, app_key, MAX(app_label), MAX(category), SUM(active_secs), SUM(blocked_attempts)
             FROM sync_remote_app_usage
             WHERE username = ?1 AND device_id != ?2 AND date >= ?3
             GROUP BY date, app_key",
            params![child.username, exclude_device_id, start],
            row_to_app_usage,
        )?;
        Ok(merge_app_usage_rows(local, remote, 200))
    }

    pub fn upsert_synced_request(&self, child_uid: u32, req: &TimeRequest) -> DbResult<bool> {
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO requests (id, child_uid, kind, target, requested_mins, note, status, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![req.id, child_uid, serde_json::to_string(&req.kind)?, req.target, i64::from(req.requested_mins), req.note, serde_json::to_string(&RequestStatus::Pending)?, req.created_at.to_rfc3339()],
        )?;
        Ok(n > 0)
    }

    /// Applies what the Hub sent for one child on this laptop or tablet.
    pub fn apply_child_policy(&self, child_uid: u32, b: &ChildPolicyBundle, now: DateTime<Utc>, today: &str) {
        // Keep any Parent PIN unlock or Time Bank redemption the Hub has not acknowledged yet
        // (e.g. triggered while a heartbeat was in flight).
        let mut manual_lock_until = b.manual_lock_until;
        let mut unsynced_grants = Vec::new();
        for u in self.list_unsynced_spoke_pin_unlocks().unwrap_or_default().into_iter().filter(|u| u.username == b.username) {
            if u.cleared_manual_lock_until == manual_lock_until {
                manual_lock_until = None;
            }
            unsynced_grants.extend(u.grants);
        }
        let mut unsynced_bank_mins: u32 = 0;
        for (r, grants) in self.list_unsynced_bank_redemptions_with_grants().unwrap_or_default().into_iter().filter(|(r, _)| r.username == b.username) {
            unsynced_bank_mins = unsynced_bank_mins.saturating_add(r.minutes);
            if grants.is_empty() {
                unsynced_grants.extend(self.active_grants(child_uid, now).unwrap_or_default().into_iter().filter(|g| g.id == r.id));
            } else {
                unsynced_grants.extend(grants);
            }
        }
        let mut grants = b.active_grants.clone();
        for g in unsynced_grants {
            if g.expires_at > now && grants.iter().all(|known| known.id != g.id) {
                grants.push(g);
            }
        }

        let _ = self.apply_synced_child_fields(child_uid, &b.display_name, b.enabled, manual_lock_until, &b.app_rules, &grants);
        if !b.schedules.is_empty() {
            let _ = self.set_schedules(child_uid, &b.schedules);
        }
        let _ = self.set_web_policy(child_uid, &b.web_policy);
        let _ = self.replace_synced_web_rules(child_uid, &b.web_rules);
        let _ = self.set_fun_time(child_uid, b.fun_time);
        let _ = self.set_bedtime_logout(child_uid, b.bedtime_logout);
        let _ = self.set_bedtime_no_login(child_uid, b.bedtime_no_login);
        let _ = self.set_child_focus(child_uid, b.focus_until, b.focus_pause_budget, b.focus_reason.as_deref());
        let _ = self.set_child_holiday_date(child_uid, b.holiday_date.as_deref());
        let _ = self.replace_focus_windows(child_uid, &b.focus_windows);
        let _ = self.set_time_bank_mins(child_uid, b.time_bank_mins.saturating_sub(unsynced_bank_mins));
        let _ = self.set_child_request_sync_state(child_uid, b.has_pending_request, b.request_cooldown.as_ref());
        let _ = self.upsert_remote_usage(&b.username, "hub-pool", today, b.other_devices_active_secs, 0);
        let _ = self.replace_remote_app_usage_for_device(&b.username, "hub-pool", today, &b.other_devices_app_usage);
        let _ = self.replace_remote_web_usage_for_device(&b.username, "hub-pool", today, &b.other_devices_web_usage);
    }

    pub fn apply_synced_child_fields(&self, child_uid: u32, display_name: &str, enabled: bool, manual_lock_until: Option<DateTime<Utc>>, app_rules: &[AppRule], active_grants: &[Grant]) -> DbResult<()> {
        self.atomically(|| {
            self.conn.execute("UPDATE children SET display_name = ?1, enabled = ?2, manual_lock_until = ?3 WHERE uid = ?4", params![display_name, i64::from(enabled), manual_lock_until.map(|d| d.to_rfc3339()), child_uid])?;
            self.conn.execute("DELETE FROM app_rules WHERE child_uid = ?1", params![child_uid])?;
            for r in app_rules {
                let win_s = r.allowed_window.as_ref().map(TimeWindow::format_range);
                self.conn.execute(
                    "INSERT INTO app_rules (id, child_uid, label, match_type, match_value, action, daily_limit_mins, allowed_day_mask, allowed_window) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![r.id, child_uid, r.label, serde_json::to_string(&r.match_type)?, r.match_value, serde_json::to_string(&r.action)?, r.daily_limit_mins.map(i64::from), r.allowed_day_mask.map(i64::from), win_s],
                )?;
            }
            self.conn.execute("DELETE FROM grants WHERE child_uid = ?1", params![child_uid])?;
            for g in active_grants {
                self.conn.execute(
                    "INSERT INTO grants (id, child_uid, kind, target, delta_mins, expires_at, granted_by, reason, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![g.id, child_uid, serde_json::to_string(&g.kind)?, g.target, i64::from(g.delta_mins), g.expires_at.to_rfc3339(), g.granted_by, g.reason, g.created_at.to_rfc3339()],
                )?;
            }
            Ok(())
        })
    }

    // --- Usage Tracking & Reports ---

    pub fn record_usage(&self, child_uid: u32, date: NaiveDate, active_delta_secs: u64, idle_delta_secs: u64) -> DbResult<()> {
        self.conn.execute(
            "INSERT INTO usage_daily (child_uid, date, active_secs, idle_secs, bonus_mins) VALUES (?1, ?2, ?3, ?4, 0)
             ON CONFLICT(child_uid, date) DO UPDATE SET active_secs = active_secs + excluded.active_secs, idle_secs = idle_secs + excluded.idle_secs",
            params![child_uid, date.format("%Y-%m-%d").to_string(), active_delta_secs as i64, idle_delta_secs as i64],
        )?;
        Ok(())
    }

    pub fn active_secs_on_date(&self, child_uid: u32, date: NaiveDate) -> DbResult<u64> {
        let secs: Option<i64> = self.query_opt("SELECT active_secs FROM usage_daily WHERE child_uid = ?1 AND date = ?2", params![child_uid, date.format("%Y-%m-%d").to_string()], |r| r.get(0))?;
        Ok(secs.unwrap_or(0).max(0) as u64)
    }

    pub fn usage_report(&self, child: &ChildRecord, days: u32) -> DbResult<UsageReport> {
        self.usage_report_for_device(child, days, None)
    }

    pub fn usage_report_for_device(&self, child: &ChildRecord, days: u32, local_device_id: Option<&str>) -> DbResult<UsageReport> {
        let days = days.clamp(1, 90);
        let today = Local::now().date_naive();
        let exclude_id = local_device_id.unwrap_or("");
        let (mut usage_days, mut total_active, mut total_idle) = (Vec::with_capacity(days as usize), 0u64, 0u64);
        for offset in (0..days).rev() {
            let day = today - Duration::days(i64::from(offset));
            let date_s = day.format("%Y-%m-%d").to_string();
            let (a, i, b): (i64, i64, i64) = self.query_opt("SELECT active_secs, idle_secs, bonus_mins FROM usage_daily WHERE child_uid = ?1 AND date = ?2", params![child.uid, date_s], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .unwrap_or((0, 0, 0));
            let (rem_a, rem_i) = self.other_devices_usage_on_date(&child.username, exclude_id, day).unwrap_or((0, 0));
            let active_secs = (a.max(0) as u64).saturating_add(rem_a);
            let idle_secs = (i.max(0) as u64).saturating_add(rem_i);
            total_active = total_active.saturating_add(active_secs);
            total_idle = total_idle.saturating_add(idle_secs);
            usage_days.push(UsageDay { date: date_s, active_secs, idle_secs, bonus_mins: b.max(0) as u32 });
        }
        Ok(UsageReport { child: child.clone(), days: usage_days, total_active_secs: total_active, total_idle_secs: total_idle })
    }

    // --- Settings, PIN & 3-Strikes Escalation ---

    pub fn set_setting(&self, key: &str, value: &str) -> DbResult<()> {
        self.conn.execute("INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, value])?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> DbResult<Option<String>> {
        self.query_opt("SELECT value FROM settings WHERE key = ?1", params![key], |r| r.get(0))
    }

    pub fn delete_setting(&self, key: &str) -> DbResult<()> {
        self.conn.execute("DELETE FROM settings WHERE key = ?1", params![key])?;
        Ok(())
    }

    pub fn pin_cooldown_remaining_secs(&self, child_uid: impl Into<i64>, now: DateTime<Utc>) -> DbResult<u64> {
        let child_uid = child_uid.into();
        let cutoff = (now - Duration::seconds(PIN_ESCALATION_WINDOW_SECS)).to_rfc3339();
        let timestamps: Vec<DateTime<Utc>> = self.query_vec(
            "SELECT timestamp FROM pin_failures WHERE child_uid = ?1 AND timestamp >= ?2 ORDER BY timestamp DESC",
            params![child_uid, cutoff],
            |r| Ok(parse_dt(&r.get::<_, String>(0)?)),
        )?;
        if timestamps.len() < PIN_ESCALATION_THRESHOLD { return Ok(0); }
        let cooldown = 30u64.saturating_mul(1u64 << (timestamps.len() - PIN_ESCALATION_THRESHOLD).min(4) as u32);
        Ok(cooldown.saturating_sub((now - timestamps[0]).num_seconds().max(0) as u64))
    }

    pub fn record_pin_failure(&self, child_uid: impl Into<i64>, now: DateTime<Utc>) -> DbResult<PinFailureOutcome> {
        let child_uid = child_uid.into();
        self.conn.execute("DELETE FROM pin_failures WHERE timestamp < ?1", params![(now - Duration::hours(24)).to_rfc3339()])?;
        self.conn.execute("INSERT INTO pin_failures (child_uid, timestamp) VALUES (?1, ?2)", params![child_uid, now.to_rfc3339()])?;
        let cutoff = (now - Duration::seconds(PIN_ESCALATION_WINDOW_SECS)).to_rfc3339();
        let recent = self.conn.query_row("SELECT COUNT(*) FROM pin_failures WHERE child_uid = ?1 AND timestamp >= ?2", params![child_uid, cutoff], |r| r.get::<_, i64>(0))?.max(0) as usize;
        let escalated_severe = recent >= PIN_ESCALATION_THRESHOLD;
        let cooldown_secs = if escalated_severe { 30u64.saturating_mul(1u64 << (recent - PIN_ESCALATION_THRESHOLD).min(4) as u32) } else { 0 };
        Ok(PinFailureOutcome { recent_failures: recent, escalated_severe, cooldown_secs })
    }

    pub fn clear_pin_failures(&self, child_uid: impl Into<i64>) -> DbResult<()> {
        self.conn.execute("DELETE FROM pin_failures WHERE child_uid = ?1", params![child_uid.into()])?;
        Ok(())
    }

    // --- Audit Log ---

    pub fn append_audit(&self, severity: AuditSeverity, actor: &str, action: &str, details: &str) -> DbResult<()> {
        self.conn.execute(
            "INSERT INTO audit_log (timestamp, severity, actor, action, details) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![Utc::now().to_rfc3339(), serde_json::to_string(&severity)?, actor, action, details],
        )?;
        Ok(())
    }

    pub fn recent_audit(&self, limit: u32) -> DbResult<Vec<AuditEntry>> {
        self.query_vec(
            "SELECT id, timestamp, severity, actor, action, details FROM audit_log ORDER BY timestamp DESC, id DESC LIMIT ?1",
            params![i64::from(limit.clamp(1, 500))],
            |r| Ok(AuditEntry {
                id: r.get(0)?,
                timestamp: parse_dt(&r.get::<_, String>(1)?),
                severity: parse_json_col(r, 2)?,
                actor: r.get(3)?,
                action: r.get(4)?,
                details: r.get(5)?,
            }),
        )
    }

    pub fn recent_spoke_activity_events(&self, device_id: &str, limit: u32) -> DbResult<Vec<SyncedAuditEvent>> {
        let dev = device_id.to_string();
        let lim = i64::from(limit.clamp(1, 50));
        let severe_lim = (lim / 4).max(1);
        let rest_lim = (lim - severe_lim).max(0);
        self.query_vec(
            "SELECT id, timestamp, severity, actor, action, details FROM (
                SELECT id, timestamp, severity, actor, action, details FROM audit_log
                WHERE action IN ('pin_unlock_failed', 'web_pin_failed') AND severity = '\"severe\"'
                ORDER BY id DESC LIMIT ?1
             )
             UNION
             SELECT id, timestamp, severity, actor, action, details FROM (
                SELECT id, timestamp, severity, actor, action, details FROM audit_log
                WHERE action IN ('app_blocked', 'login_denied', 'pin_unlock_failed', 'web_pin_failed', 'pin_unlock_granted', 'website_time_incomplete',
                                 'bedtime_logged_out', 'logged_out_no_lock_screen', 'lingering_stopped')
                ORDER BY id DESC LIMIT ?2
             )
             ORDER BY id DESC",
            params![severe_lim, rest_lim],
            |r| {
                let id: i64 = r.get(0)?;
                Ok(SyncedAuditEvent {
                    event_key: format!("{dev}:{id}"),
                    timestamp: parse_dt(&r.get::<_, String>(1)?),
                    severity: parse_json_col(r, 2)?,
                    actor: r.get(3)?,
                    action: r.get(4)?,
                    details: r.get(5)?,
                })
            },
        )
    }

    pub fn import_synced_audit_event(&self, ev: &SyncedAuditEvent, device_name: &str) -> DbResult<bool> {
        let key = ev.event_key.trim();
        if key.is_empty() || key.len() > 128 {
            return Ok(false);
        }
        let inserted = self.conn.execute(
            "INSERT OR IGNORE INTO sync_imported_events (event_key) VALUES (?1)",
            params![key],
        )?;
        if inserted == 0 {
            return Ok(false);
        }
        let details = if device_name.trim().is_empty() || ev.details.contains(device_name.trim()) {
            ev.details.clone()
        } else {
            format!("{} (on {})", ev.details, device_name.trim())
        };
        self.conn.execute(
            "INSERT INTO audit_log (timestamp, severity, actor, action, details) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![ev.timestamp.to_rfc3339(), serde_json::to_string(&ev.severity)?, ev.actor, ev.action, details],
        )?;
        Ok(true)
    }

    // --- Remote Gliff Screen Assist ---

    pub fn add_remote_key(&self, label: &str, public_key: &str) -> DbResult<RemoteKey> {
        let (id, now) = (Uuid::new_v4().to_string(), Utc::now());
        if self.query_opt("SELECT id FROM remote_keys WHERE public_key = ?1", params![public_key], |r| r.get::<_, String>(0))?.is_some() {
            return Err(DbError::Conflict("SSH public key is already registered".to_string()));
        }
        self.conn.execute("INSERT INTO remote_keys (id, label, public_key, created_at) VALUES (?1, ?2, ?3, ?4)", params![id, label, public_key, now.to_rfc3339()])?;
        Ok(RemoteKey { id, label: label.to_string(), public_key: public_key.to_string(), created_at: now })
    }

    /// Notes which parent's computer added a key, so that signing it out removes the key as well.
    pub fn link_remote_key(&self, key_id: &str, token_id: &str) -> DbResult<()> {
        self.conn.execute("UPDATE remote_keys SET token_id = ?2 WHERE id = ?1", params![key_id, token_id])?;
        Ok(())
    }

    pub fn remove_remote_key(&self, key_id: &str) -> DbResult<String> {
        let label: String = self.query_opt("SELECT label FROM remote_keys WHERE id = ?1", params![key_id], |r| r.get(0))?
            .ok_or_else(|| DbError::NotFound(format!("remote SSH key '{key_id}' not found")))?;
        self.conn.execute("DELETE FROM remote_keys WHERE id = ?1", params![key_id])?;
        Ok(label)
    }

    pub fn list_remote_keys(&self) -> DbResult<Vec<RemoteKey>> {
        self.query_vec("SELECT id, label, public_key, created_at FROM remote_keys ORDER BY created_at ASC", [], |r| {
            Ok(RemoteKey { id: r.get(0)?, label: r.get(1)?, public_key: r.get(2)?, created_at: parse_dt(&r.get::<_, String>(3)?) })
        })
    }

    pub fn replace_remote_keys(&self, keys: &[RemoteKey]) -> DbResult<()> {
        self.atomically(|| {
            self.conn.execute("DELETE FROM remote_keys", [])?;
            for k in keys {
                self.conn.execute("INSERT OR REPLACE INTO remote_keys (id, label, public_key, created_at) VALUES (?1, ?2, ?3, ?4)", params![k.id, k.label, k.public_key, k.created_at.to_rfc3339()])?;
            }
            Ok(())
        })
    }

    pub fn set_child_remote_enabled(&self, child_uid: u32, enabled: bool) -> DbResult<()> {
        self.conn.execute("INSERT INTO child_remote (child_uid, enabled) VALUES (?1, ?2) ON CONFLICT(child_uid) DO UPDATE SET enabled = excluded.enabled", params![child_uid, i64::from(enabled)])?;
        Ok(())
    }

    pub fn is_child_remote_enabled(&self, child_uid: u32) -> DbResult<bool> {
        Ok(self.query_opt("SELECT enabled FROM child_remote WHERE child_uid = ?1", params![child_uid], |r| r.get::<_, i64>(0))?.unwrap_or(0) != 0)
    }

    // --- Omarchy Local AI Sharing ---

    pub fn get_local_ai_host(&self) -> DbResult<Option<LocalAiHostBundle>> {
        self.conn
            .query_row(
                "SELECT host, dns, api_key, models_json, revision, updated_at FROM local_ai_host WHERE id = 1",
                [],
                |r| {
                    let models_raw: String = r.get(3)?;
                    let models: Vec<LocalAiModelInfo> =
                        serde_json::from_str(&models_raw).unwrap_or_default();
                    Ok(LocalAiHostBundle {
                        host: r.get(0)?,
                        dns: r.get(1)?,
                        key: r.get(2)?,
                        models,
                        revision: r.get::<_, i64>(4)?.max(0) as u64,
                        updated_at: parse_dt(&r.get::<_, String>(5)?),
                    })
                },
            )
            .optional()
            .map_err(DbError::from)
    }

    /// Upserts the Hub's published Local AI host bundle, bumping `revision` only when
    /// host, dns, key, or models actually changed (so periodic refreshes stay idempotent).
    pub fn upsert_local_ai_host(
        &self,
        host: &str,
        dns: &str,
        key: &str,
        models: &[LocalAiModelInfo],
    ) -> DbResult<(LocalAiHostBundle, bool)> {
        let prev = self.get_local_ai_host()?;
        let unchanged = prev.as_ref().is_some_and(|p| p.host == host && p.dns == dns && p.key == key && p.models == models);
        let bundle = LocalAiHostBundle {
            host: host.to_string(),
            dns: dns.to_string(),
            key: key.to_string(),
            revision: prev.map_or(1, |p| if unchanged { p.revision } else { p.revision.saturating_add(1).max(1) }),
            models: models.to_vec(),
            updated_at: Utc::now(),
        };
        self.write_local_ai_host(&bundle)?;
        Ok((bundle, !unchanged))
    }

    /// Replaces the cached Local AI host bundle on a Spoke from a Hub sync heartbeat.
    /// Returns `true` if the stored state changed.
    pub fn replace_synced_local_ai_host(&self, bundle: Option<&LocalAiHostBundle>) -> DbResult<bool> {
        let Some(b) = bundle else { return self.clear_local_ai_host() };
        if self.get_local_ai_host()?.is_some_and(|p| LocalAiHostBundle { updated_at: b.updated_at, ..p } == *b) {
            return Ok(false);
        }
        self.write_local_ai_host(b)?;
        Ok(true)
    }

    fn write_local_ai_host(&self, b: &LocalAiHostBundle) -> DbResult<()> {
        self.conn.execute(
            "INSERT INTO local_ai_host (id, host, dns, api_key, models_json, revision, updated_at)
             VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
               host = excluded.host,
               dns = excluded.dns,
               api_key = excluded.api_key,
               models_json = excluded.models_json,
               revision = excluded.revision,
               updated_at = excluded.updated_at",
            params![b.host, b.dns, b.key, serde_json::to_string(&b.models)?, b.revision as i64, b.updated_at.to_rfc3339()],
        )?;
        // A new key on that host makes every saved copy of the old one useless.
        self.conn.execute(
            "DELETE FROM local_ai_key_holders WHERE host = ?1 AND key_fingerprint != ?2",
            params![b.host, local_ai_key_fingerprint(&b.key)],
        )?;
        Ok(())
    }

    /// Notes that this child was given the host's key. Writes only when that is new.
    pub fn record_local_ai_key_holder(&self, username: &str, display_name: &str, host: &LocalAiHostBundle) -> DbResult<()> {
        let fingerprint = local_ai_key_fingerprint(&host.key);
        let known = self.query_opt(
            "SELECT 1 FROM local_ai_key_holders WHERE username = ?1 AND display_name = ?2 AND host = ?3 AND key_fingerprint = ?4",
            params![username, display_name, host.host, fingerprint],
            |r| r.get::<_, i64>(0),
        )?;
        if known.is_some() {
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO local_ai_key_holders (username, display_name, host, key_fingerprint, given_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(username, host) DO UPDATE SET display_name = excluded.display_name,
               key_fingerprint = excluded.key_fingerprint, given_at = excluded.given_at",
            params![username, display_name, host.host, fingerprint, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    /// Everyone who was given a key that still works: their host has not published a different one since.
    pub fn local_ai_key_holders(&self) -> DbResult<Vec<LocalAiKeyHolder>> {
        self.query_vec(
            "SELECT username, display_name, host FROM local_ai_key_holders ORDER BY display_name, host",
            [],
            |r| Ok(LocalAiKeyHolder { username: r.get(0)?, display_name: r.get(1)?, host: r.get(2)? }),
        )
    }

    pub fn clear_local_ai_host(&self) -> DbResult<bool> {
        let rows = self.conn.execute("DELETE FROM local_ai_host WHERE id = 1", [])?;
        Ok(rows > 0)
    }

    pub fn get_child_local_ai(&self, child_uid: u32) -> DbResult<ChildLocalAiPolicy> {
        let row = self
            .conn
            .query_row(
                "SELECT enabled, allowed_recipes_json, preferred_harness, omp_auto_approve
                 FROM child_local_ai WHERE child_uid = ?1",
                params![child_uid],
                |r| {
                    let enabled = r.get::<_, i64>(0)? != 0;
                    let recipes_raw: String = r.get(1)?;
                    let allowed_recipes: Vec<String> =
                        serde_json::from_str(&recipes_raw).unwrap_or_default();
                    let harness_raw: String = r.get(2)?;
                    let preferred_harness = match harness_raw.as_str() {
                        "pi" => LocalAiHarness::Pi,
                        "omp" => LocalAiHarness::Omp,
                        _ => LocalAiHarness::Auto,
                    };
                    let omp_auto_approve = r.get::<_, i64>(3)? != 0;
                    Ok(ChildLocalAiPolicy {
                        enabled,
                        allowed_recipes,
                        preferred_harness,
                        omp_auto_approve,
                    })
                },
            )
            .optional()?;
        Ok(row.unwrap_or_default())
    }

    /// Saves a child's Local AI policy. Returns `true` if the policy changed.
    pub fn set_child_local_ai(
        &self,
        child_uid: u32,
        policy: &ChildLocalAiPolicy,
    ) -> DbResult<bool> {
        let prev = self.get_child_local_ai(child_uid)?;
        if &prev == policy {
            return Ok(false);
        }
        let recipes_json = serde_json::to_string(&policy.allowed_recipes)?;
        let harness_str = match policy.preferred_harness {
            LocalAiHarness::Auto => "auto",
            LocalAiHarness::Pi => "pi",
            LocalAiHarness::Omp => "omp",
        };
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO child_local_ai (child_uid, enabled, allowed_recipes_json, preferred_harness, omp_auto_approve, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(child_uid) DO UPDATE SET
               enabled = excluded.enabled,
               allowed_recipes_json = excluded.allowed_recipes_json,
               preferred_harness = excluded.preferred_harness,
               omp_auto_approve = excluded.omp_auto_approve,
               updated_at = excluded.updated_at",
            params![
                child_uid,
                i64::from(policy.enabled),
                recipes_json,
                harness_str,
                i64::from(policy.omp_auto_approve),
                now
            ],
        )?;
        Ok(true)
    }

    // --- Remote System & App Maintenance ---

    pub fn create_maint_job(&self, job: &MaintJob) -> DbResult<()> {
        self.upsert_maint_job(job)?;
        Ok(())
    }

    pub fn upsert_maint_job(&self, job: &MaintJob) -> DbResult<bool> {
        let existed = self.get_maint_job(&job.id)?.is_some();
        let source_s = job.source.as_ref().map(serde_json::to_string).transpose()?;
        self.conn.execute(
            &format!("INSERT INTO maint_jobs ({MAINT_JOB_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)
             ON CONFLICT(id) DO UPDATE SET status=excluded.status, exit_code=excluded.exit_code, summary=excluded.summary, log_tail=excluded.log_tail,
             started_at=COALESCE(excluded.started_at, maint_jobs.started_at), finished_at=COALESCE(excluded.finished_at, maint_jobs.finished_at)"),
            params![
                job.id, job.device_id, job.device_name, serde_json::to_string(&job.action)?, source_s, job.package_name,
                job.requested_by, serde_json::to_string(&job.status)?, job.exit_code, job.summary, job.log_tail,
                job.created_at.to_rfc3339(), job.started_at.map(|d| d.to_rfc3339()), job.finished_at.map(|d| d.to_rfc3339()),
            ],
        )?;
        Ok(!existed)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_maint_job(&self, job_id: &str, status: MaintJobStatus, exit_code: Option<i32>, summary: Option<&str>, log_tail: &str, started_at: Option<DateTime<Utc>>, finished_at: Option<DateTime<Utc>>) -> DbResult<MaintJob> {
        let changed = self.conn.execute(
            "UPDATE maint_jobs SET status=?2, exit_code=COALESCE(?3, exit_code), summary=COALESCE(?4, summary), log_tail=?5, started_at=COALESCE(?6, started_at), finished_at=COALESCE(?7, finished_at), hub_synced=0 WHERE id=?1",
            params![job_id, serde_json::to_string(&status)?, exit_code, summary, log_tail, started_at.map(|d| d.to_rfc3339()), finished_at.map(|d| d.to_rfc3339())],
        )?;
        if changed == 0 {
            return Err(DbError::NotFound(format!("maintenance job '{job_id}' not found")));
        }
        self.get_maint_job(job_id)?.ok_or_else(|| DbError::NotFound(format!("maintenance job '{job_id}' not found")))
    }

    pub fn get_maint_job(&self, job_id: &str) -> DbResult<Option<MaintJob>> {
        self.query_opt(&format!("SELECT {MAINT_JOB_COLS} FROM maint_jobs WHERE id = ?1"), params![job_id], row_to_maint_job)
    }

    pub fn list_maint_jobs(&self, limit: u32) -> DbResult<Vec<MaintJob>> {
        self.query_vec(&format!("SELECT {MAINT_JOB_COLS} FROM maint_jobs ORDER BY created_at DESC LIMIT ?1"), params![i64::from(limit.clamp(1, 200))], row_to_maint_job)
    }

    pub fn list_unsynced_maint_jobs_for_device(&self, device_id: &str, limit: u32) -> DbResult<Vec<MaintJob>> {
        self.query_vec(
            &format!("SELECT {MAINT_JOB_COLS} FROM maint_jobs WHERE device_id = ?1 AND hub_synced = 0 ORDER BY created_at DESC LIMIT ?2"),
            params![device_id, i64::from(limit.clamp(1, 100))],
            row_to_maint_job,
        )
    }

    pub fn mark_maint_jobs_hub_synced(&self, ids: &[String]) -> DbResult<()> {
        for id in ids {
            self.conn.execute(
                "UPDATE maint_jobs SET hub_synced = 1 WHERE id = ?1",
                params![id],
            )?;
        }
        Ok(())
    }

    fn list_maint_jobs_by_status(&self, device_id: &str, status: MaintJobStatus) -> DbResult<Vec<MaintJob>> {
        self.query_vec(&format!("SELECT {MAINT_JOB_COLS} FROM maint_jobs WHERE device_id = ?1 AND status = ?2 ORDER BY created_at ASC"), params![device_id, serde_json::to_string(&status)?], row_to_maint_job)
    }

    pub fn list_queued_maint_jobs_for_device(&self, device_id: &str) -> DbResult<Vec<MaintJob>> {
        self.list_maint_jobs_by_status(device_id, MaintJobStatus::Queued)
    }

    /// A parent chose not to let this job wait.
    pub fn send_maint_job_now(&self, job_id: &str) -> DbResult<()> {
        self.conn.execute("UPDATE maint_jobs SET send_now = 1 WHERE id = ?1", params![job_id])?;
        Ok(())
    }

    pub fn maint_job_sent_now(&self, job_id: &str) -> bool {
        self.query_opt("SELECT send_now FROM maint_jobs WHERE id = ?1", params![job_id], |r| r.get(0)).ok().flatten().unwrap_or(false)
    }

    pub fn list_running_maint_jobs_for_device(&self, device_id: &str) -> DbResult<Vec<MaintJob>> {
        self.list_maint_jobs_by_status(device_id, MaintJobStatus::Running)
    }

    pub fn upsert_device_maint_status(&self, st: &DeviceMaintStatus) -> DbResult<()> {
        self.conn.execute(
            &format!("INSERT INTO device_maint_status ({DEVICE_MAINT_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)
             ON CONFLICT(device_id) DO UPDATE SET device_name=excluded.device_name, platform=excluded.platform, distro=excluded.distro, is_omarchy=excluded.is_omarchy,
             pkg_manager=excluded.pkg_manager, has_flatpak=excluded.has_flatpak, pending_system_updates=excluded.pending_system_updates,
             pending_flatpak_updates=excluded.pending_flatpak_updates, pending_packages_json=excluded.pending_packages_json,
             reboot_required=excluded.reboot_required, last_checked_at=COALESCE(excluded.last_checked_at, device_maint_status.last_checked_at),
             last_updated_at=COALESCE(excluded.last_updated_at, device_maint_status.last_updated_at), active_job_id=excluded.active_job_id, tray_version=excluded.tray_version"),
            params![
                st.device_id, st.device_name, st.platform.as_str(), st.distro, i64::from(st.is_omarchy), st.pkg_manager, i64::from(st.has_flatpak),
                i64::from(st.pending_system_updates), i64::from(st.pending_flatpak_updates), serde_json::to_string(&st.pending_packages_sample)?,
                i64::from(st.reboot_required), st.last_checked_at.map(|d| d.to_rfc3339()), st.last_updated_at.map(|d| d.to_rfc3339()), st.active_job_id, st.tray_version,
            ],
        )?;
        Ok(())
    }

    pub fn get_device_maint_status(&self, device_id: &str) -> DbResult<Option<DeviceMaintStatus>> {
        self.query_opt(&format!("SELECT {DEVICE_MAINT_COLS} FROM device_maint_status WHERE device_id = ?1"), params![device_id], row_to_device_maint_status)
    }

    pub fn list_device_maint_statuses(&self) -> DbResult<Vec<DeviceMaintStatus>> {
        self.query_vec(&format!("SELECT {DEVICE_MAINT_COLS} FROM device_maint_status ORDER BY device_name ASC"), [], row_to_device_maint_status)
    }

    /// Removes stale maintenance status rows for hosts that are neither this host nor paired Spokes
    /// (for example, the old Hub's local row carried over inside a migrated Hub snapshot).
    pub fn prune_orphaned_device_maint_statuses(&self, local_device_id: &str) -> DbResult<usize> {
        let affected = self.conn.execute(
            "DELETE FROM device_maint_status
             WHERE device_id != ?1
               AND device_id NOT IN (SELECT device_id FROM sync_devices)",
            params![local_device_id],
        )?;
        Ok(affected)
    }
}

fn parse_json_col<T: DeserializeOwned>(row: &Row<'_>, idx: usize) -> rusqlite::Result<T> {
    let raw: String = row.get(idx)?;
    serde_json::from_str(&raw).map_err(|e| rusqlite::Error::FromSqlConversionFailure(idx, rusqlite::types::Type::Text, Box::new(e)))
}

fn parse_dt(raw: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(raw).map(|d| d.with_timezone(&Utc)).unwrap_or_else(|_| Utc::now())
}

fn row_to_child(row: &Row<'_>) -> rusqlite::Result<ChildRecord> {
    Ok(ChildRecord {
        uid: row.get(0)?,
        username: row.get(1)?,
        display_name: row.get(2)?,
        enabled: row.get::<_, i64>(3)? != 0,
        manual_lock_until: row.get::<_, Option<String>>(4)?.as_deref().map(parse_dt),
        created_at: parse_dt(&row.get::<_, String>(5)?),
    })
}

fn row_to_request(row: &Row<'_>) -> rusqlite::Result<TimeRequest> {
    Ok(TimeRequest {
        id: row.get(0)?,
        child_uid: row.get(1)?,
        username: row.get(2)?,
        kind: parse_json_col(row, 3)?,
        target: row.get(4)?,
        requested_mins: row.get::<_, i64>(5)?.max(0) as u32,
        note: row.get(6)?,
        status: parse_json_col(row, 7)?,
        created_at: parse_dt(&row.get::<_, String>(8)?),
        resolved_at: row.get::<_, Option<String>>(9)?.as_deref().map(parse_dt),
        resolved_by: row.get(10)?,
    })
}

fn row_to_app_usage(row: &Row<'_>) -> rusqlite::Result<AppUsageDay> {
    Ok(AppUsageDay {
        date: row.get(0)?,
        app_key: row.get(1)?,
        app_label: row.get(2)?,
        category: row.get(3)?,
        active_secs: row.get::<_, i64>(4)?.max(0) as u64,
        blocked_attempts: row.get::<_, i64>(5)?.max(0) as u32,
    })
}

fn row_to_web_rule(row: &Row<'_>) -> rusqlite::Result<WebRule> {
    Ok(WebRule {
        id: row.get(0)?,
        child_uid: row.get::<_, i64>(1)? as u32,
        domain: row.get(2)?,
        action: parse_json_col(row, 3)?,
        daily_limit_mins: row.get::<_, Option<i64>>(4)?.map(|v| v.max(0) as u32),
        paused_until: row.get::<_, Option<String>>(5)?.as_deref().map(parse_dt),
        created_at: parse_dt(&row.get::<_, String>(6)?),
    })
}

fn row_to_web_usage(row: &Row<'_>) -> rusqlite::Result<WebDomainUsageDay> {
    Ok(WebDomainUsageDay {
        date: row.get(0)?,
        domain: row.get(1)?,
        visits: row.get::<_, i64>(2)?.max(0) as u32,
        active_secs: row.get::<_, i64>(3)?.max(0) as u64,
        last_url: row.get(4)?,
        last_title: row.get(5)?,
        last_visited_at: row.get::<_, Option<String>>(6)?.as_deref().map(parse_dt),
    })
}

fn row_to_web_visit(row: &Row<'_>) -> rusqlite::Result<WebVisitRecord> {
    Ok(WebVisitRecord {
        date: row.get(0)?,
        domain: row.get(1)?,
        url: row.get(2)?,
        title: row.get(3)?,
        browser: row.get(4)?,
        visited_at: parse_dt(&row.get::<_, String>(5)?),
    })
}

/// Whether a name or address that another computer reports is only that.
pub fn is_plain_host(host: &str) -> bool {
    host.len() <= 253
        && host.starts_with(|c: char| c.is_ascii_alphanumeric())
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':'))
}

fn merge_app_usage_rows(local: Vec<AppUsageDay>, remote: Vec<AppUsageDay>, limit: usize) -> Vec<AppUsageDay> {
    let mut by_key: std::collections::HashMap<(String, String), AppUsageDay> = std::collections::HashMap::new();
    for item in local.into_iter().chain(remote) {
        let key = (item.date.clone(), item.app_key.clone());
        by_key
            .entry(key)
            .and_modify(|e| {
                e.active_secs = e.active_secs.saturating_add(item.active_secs);
                e.blocked_attempts = e.blocked_attempts.saturating_add(item.blocked_attempts);
                if e.category.is_none() {
                    e.category = item.category.clone();
                }
            })
            .or_insert(item);
    }
    let mut merged: Vec<AppUsageDay> = by_key.into_values().collect();
    merged.sort_by(|a, b| {
        b.date
            .cmp(&a.date)
            .then_with(|| b.active_secs.cmp(&a.active_secs))
            .then_with(|| b.blocked_attempts.cmp(&a.blocked_attempts))
            .then_with(|| a.app_key.cmp(&b.app_key))
    });
    merged.truncate(limit);
    merged
}

const TOKEN_COLS: &str = "id, label, created_by, created_at, last_used_at";

fn row_to_guardian_token(r: &Row<'_>) -> rusqlite::Result<GuardianTokenRecord> {
    Ok(GuardianTokenRecord {
        id: r.get(0)?,
        label: r.get(1)?,
        created_by: r.get(2)?,
        created_at: parse_dt(&r.get::<_, String>(3)?),
        last_used_at: r.get::<_, Option<String>>(4)?.map(|s| parse_dt(&s)),
    })
}

const DEVICE_KEY_COLS: &str = "id, device_id, device_name, children_json, created_at, confirmed_at, revoked_at, expires_at";

fn row_to_device_key(r: &Row<'_>) -> rusqlite::Result<DeviceKeyRecord> {
    Ok(DeviceKeyRecord {
        id: r.get(0)?,
        device_id: r.get(1)?,
        device_name: r.get(2)?,
        children: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
        created_at: parse_dt(&r.get::<_, String>(4)?),
        confirmed_at: r.get::<_, Option<String>>(5)?.map(|s| parse_dt(&s)),
        revoked_at: r.get::<_, Option<String>>(6)?.map(|s| parse_dt(&s)),
        expires_at: r.get::<_, Option<String>>(7)?.map(|s| parse_dt(&s)),
    })
}

fn row_to_maint_job(row: &Row<'_>) -> rusqlite::Result<MaintJob> {
    Ok(MaintJob {
        id: row.get(0)?,
        device_id: row.get(1)?,
        device_name: row.get(2)?,
        action: serde_json::from_str(&row.get::<_, String>(3)?).unwrap_or(MaintAction::CheckUpdates),
        source: row.get::<_, Option<String>>(4)?.as_deref().and_then(|s| serde_json::from_str::<PackageSource>(s).ok()),
        package_name: row.get(5)?,
        requested_by: row.get(6)?,
        status: serde_json::from_str(&row.get::<_, String>(7)?).unwrap_or(MaintJobStatus::Failed),
        exit_code: row.get(8)?,
        summary: row.get(9)?,
        log_tail: row.get(10)?,
        created_at: parse_dt(&row.get::<_, String>(11)?),
        started_at: row.get::<_, Option<String>>(12)?.as_deref().map(parse_dt),
        finished_at: row.get::<_, Option<String>>(13)?.as_deref().map(parse_dt),
        waits_for: None,
    })
}

fn row_to_device_maint_status(row: &Row<'_>) -> rusqlite::Result<DeviceMaintStatus> {
    let platform_raw: String = row.get(2)?;
    Ok(DeviceMaintStatus {
        device_id: row.get(0)?,
        device_name: row.get(1)?,
        is_local: false,
        online: false,
        platform: DevicePlatform::parse_str(&platform_raw),
        distro: row.get(3)?,
        is_omarchy: row.get::<_, i64>(4)? != 0,
        pkg_manager: row.get(5)?,
        has_flatpak: row.get::<_, i64>(6)? != 0,
        pending_system_updates: row.get::<_, i64>(7)?.max(0) as u32,
        pending_flatpak_updates: row.get::<_, i64>(8)?.max(0) as u32,
        pending_packages_sample: serde_json::from_str(&row.get::<_, String>(9)?).unwrap_or_default(),
        reboot_required: row.get::<_, i64>(10)? != 0,
        last_checked_at: row.get::<_, Option<String>>(11)?.as_deref().map(parse_dt),
        last_updated_at: row.get::<_, Option<String>>(12)?.as_deref().map(parse_dt),
        active_job_id: row.get(13)?,
        tray_version: row.get(14)?,
    })
}

impl Store {
    // ── Guardian API tokens & online Hub snapshots ──────────────────────

    pub fn create_guardian_token(
        &self,
        label: &str,
        token_hash: &str,
        created_by: &str,
    ) -> DbResult<GuardianTokenRecord> {
        let id = Uuid::new_v4().to_string();
        let created_at = Utc::now();
        self.conn.execute(
            "INSERT INTO guardian_tokens (id, label, token_hash, created_by, created_at, last_used_at)
             VALUES (?1, ?2, ?3, ?4, ?5, NULL)",
            params![id, label, token_hash, created_by, created_at.to_rfc3339()],
        )?;
        Ok(GuardianTokenRecord {
            id,
            label: label.to_string(),
            created_by: created_by.to_string(),
            created_at,
            last_used_at: None,
        })
    }

    pub fn list_guardian_tokens(&self) -> DbResult<Vec<GuardianTokenRecord>> {
        self.query_vec(&format!("SELECT {TOKEN_COLS} FROM guardian_tokens ORDER BY created_at DESC"), [], row_to_guardian_token)
    }

    pub fn revoke_guardian_token(&self, token_id: &str) -> DbResult<Option<String>> {
        self.conn.execute("DELETE FROM remote_keys WHERE token_id = ?1", params![token_id])?;
        self.query_opt("DELETE FROM guardian_tokens WHERE id = ?1 RETURNING label", params![token_id], |r| r.get(0))
    }

    pub fn authenticate_guardian_token_hash(
        &self,
        token_hash: &str,
        now: DateTime<Utc>,
    ) -> DbResult<Option<GuardianTokenRecord>> {
        let found = self.query_opt(&format!("SELECT {TOKEN_COLS} FROM guardian_tokens WHERE token_hash = ?1"), params![token_hash], row_to_guardian_token)?;
        Ok(found.map(|rec| {
            let _ = self.conn.execute("UPDATE guardian_tokens SET last_used_at = ?2 WHERE id = ?1", params![rec.id, now.to_rfc3339()]);
            GuardianTokenRecord { last_used_at: Some(now), ..rec }
        }))
    }

    /// Stores a new device key by its hash and returns the record. Of the keys the same device
    /// was given but never used, only the newest stays, in case two replies crossed. Unused keys
    /// past `expires_at` are deleted.
    pub fn insert_device_key(
        &self,
        key_hash: &str,
        device_id: Option<&str>,
        device_name: &str,
        children: &[String],
        now: DateTime<Utc>,
        expires_at: Option<DateTime<Utc>>,
    ) -> DbResult<DeviceKeyRecord> {
        self.conn.execute(
            "DELETE FROM sync_device_keys WHERE confirmed_at IS NULL AND revoked_at IS NULL AND expires_at < ?1",
            params![now.to_rfc3339()],
        )?;
        if let Some(dev) = device_id {
            self.conn.execute(
                "DELETE FROM sync_device_keys WHERE device_id = ?1 AND confirmed_at IS NULL AND revoked_at IS NULL
                 AND id NOT IN (SELECT id FROM sync_device_keys WHERE device_id = ?1 AND confirmed_at IS NULL
                                AND revoked_at IS NULL ORDER BY created_at DESC, rowid DESC LIMIT 1)",
                params![dev],
            )?;
        }
        let id = Uuid::new_v4().to_string();
        self.conn.execute(
            "INSERT INTO sync_device_keys (id, key_hash, device_id, device_name, children_json, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, key_hash, device_id, device_name, serde_json::to_string(children)?, now.to_rfc3339(), expires_at.map(|t| t.to_rfc3339())],
        )?;
        Ok(DeviceKeyRecord {
            id,
            device_id: device_id.map(str::to_string),
            device_name: device_name.to_string(),
            children: children.to_vec(),
            created_at: now,
            confirmed_at: None,
            revoked_at: None,
            expires_at,
        })
    }

    /// Finds the device key with this hash, whatever its state.
    pub fn find_device_key(&self, key_hash: &str) -> DbResult<Option<DeviceKeyRecord>> {
        self.query_opt(
            &format!("SELECT {DEVICE_KEY_COLS} FROM sync_device_keys WHERE key_hash = ?1"),
            params![key_hash],
            row_to_device_key,
        )
    }

    /// The key a device syncs with now: its newest key that is not revoked.
    pub fn active_device_key(&self, device_id: &str) -> DbResult<Option<DeviceKeyRecord>> {
        self.query_opt(
            &format!(
                "SELECT {DEVICE_KEY_COLS} FROM sync_device_keys WHERE device_id = ?1 AND revoked_at IS NULL
                 ORDER BY confirmed_at IS NULL, created_at DESC LIMIT 1"
            ),
            params![device_id],
            row_to_device_key,
        )
    }

    /// True for a device on the Hub's list of synced devices.
    pub fn is_sync_device(&self, device_id: &str) -> DbResult<bool> {
        Ok(self.query_opt("SELECT 1 FROM sync_devices WHERE device_id = ?1", params![device_id], |r| r.get::<_, i64>(0))?.is_some())
    }

    /// True once a device has synced with its own key or been removed, after which the
    /// household's shared key no longer works for it.
    pub fn device_left_shared_key(&self, device_id: &str) -> DbResult<bool> {
        Ok(self
            .query_opt(
                "SELECT 1 FROM sync_device_keys WHERE device_id = ?1 AND (confirmed_at IS NOT NULL OR revoked_at IS NOT NULL) LIMIT 1",
                params![device_id],
                |r| r.get::<_, i64>(0),
            )?
            .is_some())
    }

    /// Records a sync with this key from `device_id`. A key not yet tied to a device is tied to
    /// this one. Its first use revokes the device's other keys, since a device uses only its
    /// newest key. Returns false when the key is revoked or belongs to another device.
    pub fn confirm_device_key(&self, key_id: &str, device_id: &str, now: DateTime<Utc>) -> DbResult<bool> {
        let now = now.to_rfc3339();
        let first_use = self.conn.execute(
            "UPDATE sync_device_keys SET device_id = ?2, confirmed_at = ?3
             WHERE id = ?1 AND revoked_at IS NULL AND confirmed_at IS NULL AND (device_id IS NULL OR device_id = ?2)",
            params![key_id, device_id, now],
        )? > 0;
        if first_use {
            self.conn.execute(
                "UPDATE sync_device_keys SET revoked_at = ?3 WHERE device_id = ?2 AND id <> ?1 AND revoked_at IS NULL",
                params![key_id, device_id, now],
            )?;
            return Ok(true);
        }
        Ok(self
            .query_opt(
                "SELECT 1 FROM sync_device_keys WHERE id = ?1 AND device_id = ?2 AND revoked_at IS NULL",
                params![key_id, device_id],
                |r| r.get::<_, i64>(0),
            )?
            .is_some())
    }

    pub fn set_device_key_children(&self, key_id: &str, children: &[String]) -> DbResult<()> {
        self.conn.execute(
            "UPDATE sync_device_keys SET children_json = ?2 WHERE id = ?1",
            params![key_id, serde_json::to_string(children)?],
        )?;
        Ok(())
    }

    /// Revokes every key a device has. A device that never had its own key gets a revoked
    /// marker, so the shared key stops working for it too.
    pub fn revoke_device_keys(&self, device_id: &str, device_name: &str, now: DateTime<Utc>) -> DbResult<()> {
        let changed = self.conn.execute(
            "UPDATE sync_device_keys SET revoked_at = ?2 WHERE device_id = ?1 AND revoked_at IS NULL",
            params![device_id, now.to_rfc3339()],
        )?;
        if changed == 0 && !self.device_left_shared_key(device_id)? {
            self.conn.execute(
                "INSERT INTO sync_device_keys (id, key_hash, device_id, device_name, created_at, revoked_at) VALUES (?1, NULL, ?2, ?3, ?4, ?4)",
                params![Uuid::new_v4().to_string(), device_id, device_name, now.to_rfc3339()],
            )?;
        }
        Ok(())
    }

    /// The database file. `None` in memory.
    pub fn path(&self) -> Option<std::path::PathBuf> {
        self.conn.path().filter(|p| !p.is_empty()).map(Into::into)
    }

    /// Gives a child another user number, with everything saved under it.
    pub fn renumber_child(&mut self, from: u32, to: u32) -> DbResult<()> {
        let tables = self.query_vec("SELECT m.name FROM sqlite_master m JOIN pragma_table_info(m.name) c WHERE m.type = 'table' AND c.name = 'child_uid'", [], |r| r.get::<_, String>(0))?;
        let tx = self.conn.transaction()?;
        tx.execute_batch("PRAGMA defer_foreign_keys = ON")?;
        for table in tables {
            tx.execute(&format!("UPDATE {table} SET child_uid = ?2 WHERE child_uid = ?1"), params![from, to])?;
        }
        tx.execute("UPDATE children SET uid = ?2 WHERE uid = ?1", params![from, to])?;
        tx.commit()?;
        Ok(())
    }

    /// Writes a WAL-consistent, self-contained SQLite snapshot of the live store to `dest_path`.
    pub fn export_sqlite_snapshot(&self, dest_path: &Path) -> DbResult<()> {
        if dest_path.exists() {
            let _ = fs::remove_file(dest_path);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(dest_path)?;
        }
        let mut dest = Connection::open(dest_path)?;
        {
            let backup = rusqlite::backup::Backup::new(&self.conn, &mut dest)?;
            backup.run_to_completion(100, std::time::Duration::from_millis(5), None)?;
        }
        // Checkpoint and switch snapshot to DELETE journal mode so a single file is completely portable.
        let _ = dest.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA journal_mode = DELETE;");
        Ok(())
    }

    /// After a restore, the database's files still hold the old contents until this.
    pub fn drop_old_pages(&self) -> DbResult<()> {
        Ok(self.conn.execute_batch("PRAGMA secure_delete = ON; VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")?)
    }

    /// Validates a SQLite snapshot at `src_path` and atomically restores it into this live Store.
    pub fn restore_sqlite_snapshot(&mut self, src_path: &Path) -> DbResult<()> {
        let src = Connection::open_with_flags(
            src_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let integrity: String = src
            .query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))
            .unwrap_or_default();
        if !integrity.eq_ignore_ascii_case("ok") {
            return Err(DbError::Invalid(format!(
                "SQLite integrity check failed: {integrity}"
            )));
        }
        for required_table in ["settings", "children", "schedules"] {
            let exists: bool = src
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                    params![required_table],
                    |r| r.get::<_, i64>(0).map(|v| v != 0),
                )
                .unwrap_or(false);
            if !exists {
                return Err(DbError::Invalid(format!(
                    "snapshot is not a valid Vesper database (missing table '{required_table}')"
                )));
            }
        }
        {
            let backup = rusqlite::backup::Backup::new(&src, &mut self.conn)?;
            backup.run_to_completion(100, std::time::Duration::from_millis(5), None)?;
        }
        // Run schema migrations/init so snapshots from older Vesper versions upgrade cleanly.
        self.init()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_lifecycle_usage_and_requests() {
        let store = Store::open_in_memory().unwrap();
        let child = store.add_child(1001, "leo", "Leo").unwrap();
        assert_eq!(child.username, "leo");
        assert_eq!(store.get_schedules(1001).unwrap().len(), 2);

        let today = Local::now().date_naive();
        store.record_usage(1001, today, 120, 30).unwrap();
        store.record_usage(1001, today, 60, 10).unwrap();
        assert_eq!(store.active_secs_on_date(1001, today).unwrap(), 180);

        let req = store.create_request(1001, RequestKind::MoreTime, None, 30, Some("Finishing Minecraft castle".into())).unwrap();
        assert_eq!(store.pending_request_count(1001).unwrap(), 1);
        assert_eq!(store.resolve_request(&req.id, true, "parent").unwrap().status, RequestStatus::Approved);
        assert_eq!(store.pending_request_count(1001).unwrap(), 0);

        let report = store.usage_report(&child, 7).unwrap();
        assert_eq!((report.days.len(), report.total_active_secs), (7, 180));
    }

    #[test]
    fn three_pin_failures_escalate_and_enforce_cooldown() {
        let store = Store::open_in_memory().unwrap();
        let t0 = Utc::now();
        let o1 = store.record_pin_failure(1001, t0).unwrap();
        assert!(!o1.escalated_severe && o1.cooldown_secs == 0);
        assert!(!store.record_pin_failure(1001, t0 + Duration::seconds(20)).unwrap().escalated_severe);
        let o3 = store.record_pin_failure(1001, t0 + Duration::seconds(40)).unwrap();
        assert!(o3.escalated_severe && o3.cooldown_secs == 30);
        assert_eq!(store.pin_cooldown_remaining_secs(1001, t0 + Duration::seconds(50)).unwrap(), 20);
        assert_eq!(store.pin_cooldown_remaining_secs(1001, t0 + Duration::seconds(75)).unwrap(), 0);
    }

    #[test]
    fn request_cooldown_and_synced_pending_state_roundtrip() {
        let store = Store::open_in_memory().unwrap();
        store.add_child(1001, "alex", "Alex").unwrap();

        assert_eq!(store.first_pending_request_for_child(1001).unwrap(), None);
        assert!(!store.get_child_synced_has_pending_request(1001).unwrap());
        assert_eq!(store.get_child_request_cooldown(1001).unwrap(), None);

        let req = store
            .create_request(1001, RequestKind::UnlockApp, Some("steam:413150".into()), 30, None)
            .unwrap();
        assert_eq!(
            store.first_pending_request_for_child(1001).unwrap().unwrap().id,
            req.id
        );

        let now = Utc::now();
        let cd = ApprovedRequestCooldown {
            request_id: req.id.clone(),
            kind: RequestKind::UnlockApp,
            target: Some("steam:413150".into()),
            approved_at: now,
            expires_at: now + Duration::minutes(30),
            budget_date: None,
            budget_target_secs: None,
        };
        store.set_child_request_sync_state(1001, true, Some(&cd)).unwrap();
        assert!(store.get_child_synced_has_pending_request(1001).unwrap());
        assert_eq!(store.get_child_request_cooldown(1001).unwrap().as_ref(), Some(&cd));

        store.set_child_request_sync_state(1001, false, None).unwrap();
        assert!(!store.get_child_synced_has_pending_request(1001).unwrap());
        assert_eq!(store.get_child_request_cooldown(1001).unwrap(), None);
    }

    #[test]
    fn guardian_tokens_and_online_sqlite_snapshot_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let snap_path = dir.path().join("hub-snapshot.db");

        let src = Store::open_in_memory().unwrap();
        src.add_child(1001, "alex", "Alex").unwrap();
        src.set_setting("sync_hub_token", "hub-secret-token-123456").unwrap();
        let tok_hash = crate::crypto::hash_guardian_token("vgt_test_secret_token");
        let rec = src.create_guardian_token("Parent Laptop", &tok_hash, "parent").unwrap();
        assert_eq!(src.list_guardian_tokens().unwrap().len(), 1);
        let authed = src.authenticate_guardian_token_hash(&tok_hash, Utc::now()).unwrap().unwrap();
        assert_eq!(authed.id, rec.id);
        assert!(authed.last_used_at.is_some());

        src.export_sqlite_snapshot(&snap_path).unwrap();
        assert!(snap_path.is_file());

        let mut dst = Store::open_in_memory().unwrap();
        dst.restore_sqlite_snapshot(&snap_path).unwrap();
        assert_eq!(dst.get_setting("sync_hub_token").unwrap().as_deref(), Some("hub-secret-token-123456"));
        assert_eq!(dst.list_children().unwrap().len(), 1);
        assert_eq!(dst.list_guardian_tokens().unwrap().len(), 1);

        // Revoking removes the token immediately.
        assert_eq!(dst.revoke_guardian_token(&rec.id).unwrap().as_deref(), Some("Parent Laptop"));
        assert!(dst.authenticate_guardian_token_hash(&tok_hash, Utc::now()).unwrap().is_none());

        // Non-Vesper SQLite file is rejected before overwriting dst.
        let bad_path = dir.path().join("not-vesper.db");
        let bad = Connection::open(&bad_path).unwrap();
        bad.execute("CREATE TABLE unrelated (id INTEGER PRIMARY KEY)", []).unwrap();
        drop(bad);
        assert!(dst.restore_sqlite_snapshot(&bad_path).is_err());
        assert_eq!(dst.list_children().unwrap().len(), 1);
    }

    #[test]
    fn interrupted_policy_writes_keep_the_old_limits() {
        let store = Store::open_in_memory().unwrap();
        store.add_child(1001, "alex", "Alex").unwrap();
        let window = TimeWindow::parse("15:00-17:00").unwrap();
        store.add_app_rule(NewAppRule {
            child_uid: 1001, label: "Steam", match_type: AppMatchType::Binary, match_value: "steam",
            action: AppAction::Block, daily_limit_mins: None, allowed_day_mask: None, allowed_window: None,
        }).unwrap();
        store.add_focus_window(1001, "Homework", 31, &window, true).unwrap();
        store.upsert_web_rule(1001, "example.com", WebRuleAction::Block, None, None).unwrap();
        let (schedules, apps) = (store.get_schedules(1001).unwrap(), store.list_app_rules(1001).unwrap());
        let (focus, web) = (store.list_focus_windows(1001).unwrap(), store.list_web_rules(1001).unwrap());

        // The new rows cannot be written, as when the power goes between the delete and the insert.
        for table in ["schedules", "app_rules", "focus_windows", "web_rules"] {
            store.conn.execute_batch(&format!("CREATE TRIGGER fail_{table} BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT, 'power cut'); END;")).unwrap();
        }
        assert!(store.set_schedules(1001, &schedules).is_err());
        assert!(store.apply_synced_child_fields(1001, "Alex", true, None, &apps, &[]).is_err());
        assert!(store.replace_focus_windows(1001, &focus).is_err());
        assert!(store.replace_synced_web_rules(1001, &web).is_err());
        assert_eq!(store.get_schedules(1001).unwrap().len(), schedules.len());
        assert_eq!(store.list_app_rules(1001).unwrap().len(), 1);
        assert_eq!(store.list_focus_windows(1001).unwrap().len(), 1);
        assert_eq!(store.list_web_rules(1001).unwrap().len(), 1);
    }

    #[test]
    fn new_machines_get_unique_ids_and_existing_ones_keep_their_hostname() {
        let (a, b) = (Store::open_in_memory().unwrap(), Store::open_in_memory().unwrap());
        let (id_a, id_b) = (a.device_id("omarchy", false).unwrap(), b.device_id("omarchy", true).unwrap());
        assert_ne!(id_a, id_b, "two new machines with one hostname must not share an id");
        assert!(id_a.starts_with("omarchy-"));
        assert_eq!(a.device_id("renamed", false).unwrap(), id_a);
        assert_eq!(b.device_id("renamed", false).unwrap(), id_b, "an id of its own never changes");

        // Databases from before ids were stored are known to the Hub by hostname. A paired machine
        // keeps that id through renames and restarts, so the Hub and its queued jobs still match.
        let (with_setting, with_child) = (Store::open_in_memory().unwrap(), Store::open_in_memory().unwrap());
        with_setting.set_setting("owner_record", "{}").unwrap();
        with_child.add_child(1001, "alex", "Alex").unwrap();
        for old in [&with_setting, &with_child] {
            assert_eq!(old.device_id("omarchy", true).unwrap(), "omarchy");
            assert_eq!(old.device_id("renamed", true).unwrap(), "omarchy", "a rename does not change a paired machine's id");
        }
        // Started unpaired, such a machine takes an id of its own, so a second laptop with the
        // same hostname can pair as itself.
        let own = with_child.device_id("omarchy", false).unwrap();
        assert!(own.starts_with("omarchy-"), "{own}");
        assert_eq!(with_child.device_id("omarchy", true).unwrap(), own);
        assert_eq!(with_child.device_id("omarchy", false).unwrap(), own);
    }

    #[test]
    fn escalated_pin_lockout_holds_for_full_480s_cooldown() {
        let store = Store::open_in_memory().unwrap();
        let t0 = Utc::now();
        // 7 failures escalate cooldown to 480s (30 * 2^4).
        let mut last = t0;
        for i in 0..7 {
            last = t0 + Duration::seconds(i * 10);
            let o = store.record_pin_failure(1001, last).unwrap();
            if i == 6 {
                assert_eq!(o.cooldown_secs, 480);
            }
        }
        // At +310s after the 7th failure, 170s of the 480s cooldown must still remain.
        let rem = store.pin_cooldown_remaining_secs(1001, last + Duration::seconds(310)).unwrap();
        assert_eq!(rem, 170, "480s lockout must not expire early at 300s");
    }

    #[test]
    fn app_blocked_burst_does_not_evict_severe_pin_alert_from_sync() {
        let store = Store::open_in_memory().unwrap();
        store
            .append_audit(
                AuditSeverity::Severe,
                "alex",
                "pin_unlock_failed",
                "Failed parent PIN attempt for alex (3 recent failures)",
            )
            .unwrap();
        store.append_audit(AuditSeverity::Severe, "web-login", "web_pin_failed", "failed Guardian Console PIN attempt").unwrap();
        for i in 0..25 {
            store
                .append_audit(
                    AuditSeverity::Info,
                    "alex",
                    "app_blocked",
                    &format!("blocked browser link #{i}"),
                )
                .unwrap();
        }
        let events = store.recent_spoke_activity_events("tablet-1", 20).unwrap();
        assert!(
            events.iter().any(|e| e.action == "pin_unlock_failed" && e.severity == AuditSeverity::Severe),
            "severe wrong-PIN alert must not be evicted by normal app_blocked entries"
        );
        assert!(events.iter().any(|e| e.action == "web_pin_failed"), "{events:?}");
    }

    #[test]
    fn the_hub_hears_when_vesper_ends_a_childs_session_or_programs() {
        let store = Store::open_in_memory().unwrap();
        for action in ["logged_out_no_lock_screen", "bedtime_logged_out", "lingering_stopped", "schedule_updated"] {
            store.append_audit(AuditSeverity::Warn, "vesperd", action, "alex").unwrap();
        }
        let sent: Vec<String> = store.recent_spoke_activity_events("laptop-1", 20).unwrap().into_iter().map(|e| e.action).collect();
        assert_eq!(sent, ["lingering_stopped", "bedtime_logged_out", "logged_out_no_lock_screen"]);
    }
}
