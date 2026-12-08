use chrono::{DateTime, Duration, Local, NaiveDate, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use thiserror::Error;
use uuid::Uuid;

use crate::policy::{default_schedules, validate_schedules};
use crate::protocol::{
    AppAction, AppMatchType, AppRule, AppUsageDay, AuditEntry, AuditSeverity, ChildRecord,
    DaySchedule, DeviceMaintStatus, DeviceRecord, FocusModeState, Grant, GrantKind, InstalledApp,
    MaintAction, MaintJob, MaintJobStatus, PackageSource, RemoteKey, RequestKind, RequestStatus,
    SyncRole, TimeRequest, TimeWindow, UsageDay, UsageReport, WebFilterPolicy,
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

const PIN_ESCALATION_WINDOW_SECS: i64 = 5 * 60;
const PIN_ESCALATION_THRESHOLD: usize = 3;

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

#[derive(Debug, Clone)]
pub struct NewAppRule<'a> {
    pub child_uid: u32,
    pub label: &'a str,
    pub match_type: AppMatchType,
    pub match_value: &'a str,
    pub action: AppAction,
    pub daily_limit_mins: Option<u32>,
}

/// Result of recording a failed Parent PIN attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinFailureOutcome {
    pub recent_failures: usize,
    pub escalated_severe: bool,
    pub cooldown_secs: u64,
}

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> DbResult<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
        let conn = Connection::open(path)?;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        let store = Self { conn };
        store.init()?;
        Ok(store)
    }

    pub fn open_in_memory() -> DbResult<Self> {
        let conn = Connection::open_in_memory()?;
        let store = Self { conn };
        store.init()?;
        Ok(store)
    }

    fn init(&self) -> DbResult<()> {
        self.conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;
            PRAGMA busy_timeout = 5000;

            CREATE TABLE IF NOT EXISTS settings (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS children (
                uid               INTEGER PRIMARY KEY,
                username          TEXT NOT NULL UNIQUE,
                display_name      TEXT NOT NULL,
                enabled           INTEGER NOT NULL DEFAULT 1,
                manual_lock_until TEXT,
                created_at        TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS schedules (
                id               INTEGER PRIMARY KEY AUTOINCREMENT,
                child_uid        INTEGER NOT NULL REFERENCES children(uid) ON DELETE CASCADE,
                day_mask         INTEGER NOT NULL,
                daily_limit_mins INTEGER,
                allowed_windows  TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS app_rules (
                id               TEXT PRIMARY KEY,
                child_uid        INTEGER NOT NULL REFERENCES children(uid) ON DELETE CASCADE,
                label            TEXT NOT NULL,
                match_type       TEXT NOT NULL,
                match_value      TEXT NOT NULL,
                action           TEXT NOT NULL,
                daily_limit_mins INTEGER
            );

            CREATE TABLE IF NOT EXISTS grants (
                id          TEXT PRIMARY KEY,
                child_uid   INTEGER NOT NULL REFERENCES children(uid) ON DELETE CASCADE,
                kind        TEXT NOT NULL,
                target      TEXT,
                delta_mins  INTEGER NOT NULL,
                expires_at  TEXT NOT NULL,
                granted_by  TEXT NOT NULL,
                reason      TEXT,
                created_at  TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS requests (
                id             TEXT PRIMARY KEY,
                child_uid      INTEGER NOT NULL REFERENCES children(uid) ON DELETE CASCADE,
                kind           TEXT NOT NULL,
                target         TEXT,
                requested_mins INTEGER NOT NULL,
                note           TEXT,
                status         TEXT NOT NULL,
                created_at     TEXT NOT NULL,
                resolved_at    TEXT,
                resolved_by    TEXT
            );

            CREATE TABLE IF NOT EXISTS usage_daily (
                child_uid   INTEGER NOT NULL REFERENCES children(uid) ON DELETE CASCADE,
                date        TEXT NOT NULL,
                active_secs INTEGER NOT NULL DEFAULT 0,
                idle_secs   INTEGER NOT NULL DEFAULT 0,
                bonus_mins  INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (child_uid, date)
            );

            CREATE TABLE IF NOT EXISTS usage_app_daily (
                child_uid        INTEGER NOT NULL REFERENCES children(uid) ON DELETE CASCADE,
                date             TEXT NOT NULL,
                app_key          TEXT NOT NULL,
                app_label        TEXT NOT NULL,
                category         TEXT,
                active_secs      INTEGER NOT NULL DEFAULT 0,
                blocked_attempts INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (child_uid, date, app_key)
            );

            CREATE TABLE IF NOT EXISTS audit_log (
                id        INTEGER PRIMARY KEY AUTOINCREMENT,
                timestamp TEXT NOT NULL,
                severity  TEXT NOT NULL,
                actor     TEXT NOT NULL,
                action    TEXT NOT NULL,
                details   TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS pin_failures (
                id        INTEGER PRIMARY KEY AUTOINCREMENT,
                child_uid INTEGER NOT NULL,
                timestamp TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS web_policies (
                child_uid   INTEGER PRIMARY KEY REFERENCES children(uid) ON DELETE CASCADE,
                policy_json TEXT NOT NULL,
                updated_at  TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS sync_devices (
                device_id   TEXT PRIMARY KEY,
                device_name TEXT NOT NULL,
                role        TEXT NOT NULL,
                version     TEXT NOT NULL,
                last_seen   TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS sync_remote_usage (
                username    TEXT NOT NULL,
                device_id   TEXT NOT NULL,
                date        TEXT NOT NULL,
                active_secs INTEGER NOT NULL DEFAULT 0,
                idle_secs   INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (username, device_id, date)
            );

            CREATE TABLE IF NOT EXISTS remote_keys (
                id         TEXT PRIMARY KEY,
                label      TEXT NOT NULL,
                public_key TEXT NOT NULL UNIQUE,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS child_remote (
                child_uid INTEGER PRIMARY KEY REFERENCES children(uid) ON DELETE CASCADE,
                enabled   INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS maint_jobs (
                id           TEXT PRIMARY KEY,
                device_id    TEXT NOT NULL,
                device_name  TEXT NOT NULL,
                action       TEXT NOT NULL,
                source       TEXT,
                package_name TEXT,
                requested_by TEXT NOT NULL,
                status       TEXT NOT NULL,
                exit_code    INTEGER,
                summary      TEXT,
                log_tail     TEXT NOT NULL DEFAULT '',
                created_at   TEXT NOT NULL,
                started_at   TEXT,
                finished_at  TEXT
            );

            CREATE INDEX IF NOT EXISTS idx_maint_jobs_device_created
                ON maint_jobs(device_id, created_at DESC);

            CREATE TABLE IF NOT EXISTS device_maint_status (
                device_id               TEXT PRIMARY KEY,
                device_name             TEXT NOT NULL,
                distro                  TEXT NOT NULL,
                is_omarchy              INTEGER NOT NULL DEFAULT 0,
                pkg_manager             TEXT NOT NULL,
                has_flatpak             INTEGER NOT NULL DEFAULT 0,
                pending_system_updates  INTEGER NOT NULL DEFAULT 0,
                pending_flatpak_updates INTEGER NOT NULL DEFAULT 0,
                pending_packages_json   TEXT NOT NULL DEFAULT '[]',
                reboot_required         INTEGER NOT NULL DEFAULT 0,
                last_checked_at         TEXT,
                last_updated_at         TEXT,
                active_job_id           TEXT
            );
            "#,
        )?;
        self.ensure_column("sync_devices", "ssh_host", "TEXT")?;
        self.ensure_column("sync_devices", "lan_ip", "TEXT")?;
        self.ensure_column(
            "sync_devices",
            "active_users_json",
            "TEXT NOT NULL DEFAULT '[]'",
        )?;
        self.ensure_column(
            "sync_devices",
            "gliff_ready",
            "INTEGER NOT NULL DEFAULT 0",
        )?;
        self.ensure_column(
            "sync_devices",
            "installed_apps_json",
            "TEXT NOT NULL DEFAULT '[]'",
        )?;
        self.ensure_column("children", "focus_until", "TEXT")?;
        self.ensure_column(
            "children",
            "focus_pause_budget",
            "INTEGER NOT NULL DEFAULT 0",
        )?;
        self.ensure_column("children", "focus_reason", "TEXT")?;
        self.ensure_column("children", "holiday_date", "TEXT")?;
        Ok(())
    }

    fn ensure_column(&self, table: &str, column: &str, col_def: &str) -> DbResult<()> {
        let mut stmt = self
            .conn
            .prepare(&format!("PRAGMA table_info({table})"))?;
        let exists = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(Result::ok)
            .any(|name| name == column);
        if !exists {
            self.conn.execute(
                &format!("ALTER TABLE {table} ADD COLUMN {column} {col_def}"),
                [],
            )?;
        }
        Ok(())
    }

    // --- Children ---

    pub fn add_child(
        &self,
        uid: u32,
        username: &str,
        display_name: &str,
    ) -> DbResult<ChildRecord> {
        let now = Utc::now();
        let existing: Option<u32> = self
            .conn
            .query_row(
                "SELECT uid FROM children WHERE uid = ?1 OR username = ?2",
                params![uid, username],
                |row| row.get(0),
            )
            .optional()?;
        if existing.is_some() {
            return Err(DbError::Conflict(format!(
                "child '{username}' (uid {uid}) is already enrolled"
            )));
        }

        self.conn.execute(
            "INSERT INTO children (uid, username, display_name, enabled, manual_lock_until, created_at)
             VALUES (?1, ?2, ?3, 1, NULL, ?4)",
            params![uid, username, display_name, now.to_rfc3339()],
        )?;

        self.set_schedules(uid, &default_schedules())?;

        Ok(ChildRecord {
            uid,
            username: username.to_string(),
            display_name: display_name.to_string(),
            enabled: true,
            manual_lock_until: None,
            created_at: now,
        })
    }

    pub fn remove_child(&self, username: &str) -> DbResult<()> {
        let affected = self
            .conn
            .execute("DELETE FROM children WHERE username = ?1", params![username])?;
        if affected == 0 {
            return Err(DbError::NotFound(format!("child '{username}' not found")));
        }
        Ok(())
    }

    pub fn get_child_by_username(&self, username: &str) -> DbResult<Option<ChildRecord>> {
        self.conn
            .query_row(
                "SELECT uid, username, display_name, enabled, manual_lock_until, created_at
                 FROM children WHERE username = ?1",
                params![username],
                row_to_child,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn get_child_by_uid(&self, uid: u32) -> DbResult<Option<ChildRecord>> {
        self.conn
            .query_row(
                "SELECT uid, username, display_name, enabled, manual_lock_until, created_at
                 FROM children WHERE uid = ?1",
                params![uid],
                row_to_child,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn list_children(&self) -> DbResult<Vec<ChildRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT uid, username, display_name, enabled, manual_lock_until, created_at
             FROM children ORDER BY username ASC",
        )?;
        let rows = stmt.query_map([], row_to_child)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn set_manual_lock(
        &self,
        child_uid: u32,
        lock_until: Option<DateTime<Utc>>,
    ) -> DbResult<ChildRecord> {
        let val = lock_until.map(|dt| dt.to_rfc3339());
        let affected = self.conn.execute(
            "UPDATE children SET manual_lock_until = ?1 WHERE uid = ?2",
            params![val, child_uid],
        )?;
        if affected == 0 {
            return Err(DbError::NotFound(format!("child uid {child_uid} not found")));
        }
        self.get_child_by_uid(child_uid)?
            .ok_or_else(|| DbError::NotFound(format!("child uid {child_uid} not found")))
    }

    pub fn set_child_focus(
        &self,
        child_uid: u32,
        focus_until: Option<DateTime<Utc>>,
        pause_budget: bool,
        reason: Option<&str>,
    ) -> DbResult<FocusModeState> {
        let until_s = focus_until.map(|dt| dt.to_rfc3339());
        let affected = self.conn.execute(
            "UPDATE children SET focus_until = ?1, focus_pause_budget = ?2, focus_reason = ?3 WHERE uid = ?4",
            params![
                until_s,
                if pause_budget { 1 } else { 0 },
                reason.map(|s| s.to_string()),
                child_uid
            ],
        )?;
        if affected == 0 {
            return Err(DbError::NotFound(format!("child uid {child_uid} not found")));
        }
        self.get_child_focus(child_uid, Utc::now())
    }

    pub fn get_child_focus(&self, child_uid: u32, now: DateTime<Utc>) -> DbResult<FocusModeState> {
        let row: Option<(Option<String>, i64, Option<String>)> = self
            .conn
            .query_row(
                "SELECT focus_until, focus_pause_budget, focus_reason FROM children WHERE uid = ?1",
                params![child_uid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((until_raw, pause_i, reason)) = row else {
            return Ok(FocusModeState::default());
        };
        let until = until_raw.as_deref().map(parse_dt);
        let active = until.is_some_and(|dt| dt > now);
        if active {
            Ok(FocusModeState {
                active: true,
                until,
                pause_budget: pause_i != 0,
                reason,
            })
        } else {
            Ok(FocusModeState::default())
        }
    }

    pub fn set_child_holiday_date(
        &self,
        child_uid: u32,
        holiday_date: Option<&str>,
    ) -> DbResult<()> {
        let affected = self.conn.execute(
            "UPDATE children SET holiday_date = ?1 WHERE uid = ?2",
            params![holiday_date, child_uid],
        )?;
        if affected == 0 {
            return Err(DbError::NotFound(format!("child uid {child_uid} not found")));
        }
        Ok(())
    }

    pub fn get_child_holiday_date(&self, child_uid: u32) -> DbResult<Option<String>> {
        self.conn
            .query_row(
                "SELECT holiday_date FROM children WHERE uid = ?1",
                params![child_uid],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()
            .map(|opt| opt.flatten())
            .map_err(DbError::from)
    }

    // --- Schedules ---

    pub fn set_schedules(&self, child_uid: u32, schedules: &[DaySchedule]) -> DbResult<()> {
        validate_schedules(schedules).map_err(DbError::Invalid)?;
        self.conn
            .execute("DELETE FROM schedules WHERE child_uid = ?1", params![child_uid])?;
        for sched in schedules {
            let windows_json = serde_json::to_string(&sched.allowed_windows)?;
            self.conn.execute(
                "INSERT INTO schedules (child_uid, day_mask, daily_limit_mins, allowed_windows)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    child_uid,
                    i64::from(sched.day_mask),
                    sched.daily_limit_mins.map(i64::from),
                    windows_json
                ],
            )?;
        }
        Ok(())
    }

    pub fn get_schedules(&self, child_uid: u32) -> DbResult<Vec<DaySchedule>> {
        let mut stmt = self.conn.prepare(
            "SELECT day_mask, daily_limit_mins, allowed_windows
             FROM schedules WHERE child_uid = ?1 ORDER BY id ASC",
        )?;
        let rows = stmt.query_map(params![child_uid], |row| {
            let mask: i64 = row.get(0)?;
            let limit: Option<i64> = row.get(1)?;
            let windows_str: String = row.get(2)?;
            Ok((mask, limit, windows_str))
        })?;
        let mut out = Vec::new();
        for item in rows {
            let (mask, limit, windows_str) = item?;
            let allowed_windows: Vec<TimeWindow> = serde_json::from_str(&windows_str)?;
            out.push(DaySchedule {
                day_mask: mask as u8,
                daily_limit_mins: limit.map(|v| v as u32),
                allowed_windows,
            });
        }
        Ok(out)
    }

    // --- Grants ---

    pub fn add_grant(&self, new_grant: NewGrant<'_>) -> DbResult<Grant> {
        let NewGrant {
            child_uid,
            kind,
            delta_mins,
            target,
            granted_by,
            reason,
            expires_at,
        } = new_grant;
        let id = Uuid::new_v4().to_string();
        let now = Utc::now();
        let kind_str = serde_json::to_string(&kind)?;

        self.conn.execute(
            "INSERT INTO grants (id, child_uid, kind, target, delta_mins, expires_at, granted_by, reason, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                id,
                child_uid,
                kind_str,
                target,
                i64::from(delta_mins),
                expires_at.to_rfc3339(),
                granted_by,
                reason,
                now.to_rfc3339()
            ],
        )?;

        if kind == GrantKind::ScreenTime {
            let today = Local::now().format("%Y-%m-%d").to_string();
            self.conn.execute(
                "INSERT INTO usage_daily (child_uid, date, active_secs, idle_secs, bonus_mins)
                 VALUES (?1, ?2, 0, 0, ?3)
                 ON CONFLICT(child_uid, date) DO UPDATE SET bonus_mins = bonus_mins + excluded.bonus_mins",
                params![child_uid, today, i64::from(delta_mins)],
            )?;
        }

        Ok(Grant {
            id,
            child_uid,
            kind,
            target,
            delta_mins,
            expires_at,
            granted_by: granted_by.to_string(),
            reason,
            created_at: now,
        })
    }

    pub fn active_grants(&self, child_uid: u32, now: DateTime<Utc>) -> DbResult<Vec<Grant>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, child_uid, kind, target, delta_mins, expires_at, granted_by, reason, created_at
             FROM grants WHERE child_uid = ?1 AND expires_at > ?2 ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map(params![child_uid, now.to_rfc3339()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, u32>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, String>(8)?,
            ))
        })?;
        let mut out = Vec::new();
        for item in rows {
            let (id, cuid, kind_s, target, delta, exp_s, by, reason, created_s) = item?;
            out.push(Grant {
                id,
                child_uid: cuid,
                kind: serde_json::from_str(&kind_s)?,
                target,
                delta_mins: delta as u32,
                expires_at: parse_dt(&exp_s),
                granted_by: by,
                reason,
                created_at: parse_dt(&created_s),
            });
        }
        Ok(out)
    }

    // --- Time Requests ---

    pub fn create_request(
        &self,
        child_uid: u32,
        kind: RequestKind,
        target: Option<String>,
        requested_mins: u32,
        note: Option<String>,
    ) -> DbResult<TimeRequest> {
        let child = self
            .get_child_by_uid(child_uid)?
            .ok_or_else(|| DbError::NotFound(format!("child uid {child_uid} is not enrolled")))?;
        let id = Uuid::new_v4().to_string();
        let now = Utc::now();
        let kind_s = serde_json::to_string(&kind)?;
        let status_s = serde_json::to_string(&RequestStatus::Pending)?;

        self.conn.execute(
            "INSERT INTO requests (id, child_uid, kind, target, requested_mins, note, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                id,
                child_uid,
                kind_s,
                target,
                i64::from(requested_mins),
                note,
                status_s,
                now.to_rfc3339()
            ],
        )?;

        Ok(TimeRequest {
            id,
            child_uid,
            username: child.username,
            kind,
            target,
            requested_mins,
            note,
            status: RequestStatus::Pending,
            created_at: now,
            resolved_at: None,
            resolved_by: None,
        })
    }

    pub fn list_requests(&self, include_resolved: bool) -> DbResult<Vec<TimeRequest>> {
        let pending_s = serde_json::to_string(&RequestStatus::Pending)?;
        let sql = if include_resolved {
            "SELECT r.id, r.child_uid, c.username, r.kind, r.target, r.requested_mins, r.note,
                    r.status, r.created_at, r.resolved_at, r.resolved_by
             FROM requests r JOIN children c ON c.uid = r.child_uid
             ORDER BY r.created_at DESC LIMIT 100"
        } else {
            "SELECT r.id, r.child_uid, c.username, r.kind, r.target, r.requested_mins, r.note,
                    r.status, r.created_at, r.resolved_at, r.resolved_by
             FROM requests r JOIN children c ON c.uid = r.child_uid
             WHERE r.status = ?1
             ORDER BY r.created_at ASC"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let mut out = Vec::new();
        if include_resolved {
            let rows = stmt.query_map([], row_to_request_tuple)?;
            for item in rows {
                out.push(tuple_to_request(item?)?);
            }
        } else {
            let rows = stmt.query_map(params![pending_s], row_to_request_tuple)?;
            for item in rows {
                out.push(tuple_to_request(item?)?);
            }
        }
        Ok(out)
    }

    pub fn pending_request_count(&self, child_uid: u32) -> DbResult<usize> {
        let pending_s = serde_json::to_string(&RequestStatus::Pending)?;
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM requests WHERE child_uid = ?1 AND status = ?2",
            params![child_uid, pending_s],
            |row| row.get(0),
        )?;
        Ok(count.max(0) as usize)
    }

    pub fn resolve_request(
        &self,
        request_id: &str,
        approve: bool,
        resolved_by: &str,
    ) -> DbResult<TimeRequest> {
        let now = Utc::now();
        let new_status = if approve {
            RequestStatus::Approved
        } else {
            RequestStatus::Denied
        };
        let pending_s = serde_json::to_string(&RequestStatus::Pending)?;
        let new_status_s = serde_json::to_string(&new_status)?;

        let affected = self.conn.execute(
            "UPDATE requests SET status = ?1, resolved_at = ?2, resolved_by = ?3
             WHERE id = ?4 AND status = ?5",
            params![new_status_s, now.to_rfc3339(), resolved_by, request_id, pending_s],
        )?;
        if affected == 0 {
            return Err(DbError::NotFound(format!(
                "pending request '{request_id}' not found"
            )));
        }

        let tuple = self.conn.query_row(
            "SELECT r.id, r.child_uid, c.username, r.kind, r.target, r.requested_mins, r.note,
                    r.status, r.created_at, r.resolved_at, r.resolved_by
             FROM requests r JOIN children c ON c.uid = r.child_uid
             WHERE r.id = ?1",
            params![request_id],
            row_to_request_tuple,
        )?;
        tuple_to_request(tuple)
    }

    // --- App Rules & Per-App Usage ---

    pub fn add_app_rule(&self, new_rule: NewAppRule<'_>) -> DbResult<AppRule> {
        let NewAppRule {
            child_uid,
            label,
            match_type,
            match_value,
            action,
            daily_limit_mins,
        } = new_rule;
        let trimmed_val = match_value.trim();
        let trimmed_label = label.trim();
        if trimmed_val.is_empty() || trimmed_label.is_empty() {
            return Err(DbError::Invalid("app rule label and match_value are required".to_string()));
        }
        if action == AppAction::Limit && daily_limit_mins.unwrap_or(0) == 0 {
            return Err(DbError::Invalid("limit rules require daily_limit_mins > 0".to_string()));
        }
        let id = Uuid::new_v4().to_string();
        let mt_s = serde_json::to_string(&match_type)?;
        let act_s = serde_json::to_string(&action)?;
        self.conn.execute(
            "INSERT INTO app_rules (id, child_uid, label, match_type, match_value, action, daily_limit_mins)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                id,
                child_uid,
                trimmed_label,
                mt_s,
                trimmed_val,
                act_s,
                daily_limit_mins.map(i64::from)
            ],
        )?;
        Ok(AppRule {
            id,
            child_uid,
            label: trimmed_label.to_string(),
            match_type,
            match_value: trimmed_val.to_string(),
            action,
            daily_limit_mins,
        })
    }

    pub fn remove_app_rule(&self, rule_id: &str) -> DbResult<()> {
        let affected = self
            .conn
            .execute("DELETE FROM app_rules WHERE id = ?1", params![rule_id])?;
        if affected == 0 {
            return Err(DbError::NotFound(format!("app rule '{rule_id}' not found")));
        }
        Ok(())
    }

    pub fn list_app_rules(&self, child_uid: u32) -> DbResult<Vec<AppRule>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, child_uid, label, match_type, match_value, action, daily_limit_mins
             FROM app_rules WHERE child_uid = ?1 ORDER BY label ASC",
        )?;
        let rows = stmt.query_map(params![child_uid], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, u32>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, Option<i64>>(6)?,
            ))
        })?;
        let mut out = Vec::new();
        for item in rows {
            let (id, cuid, label, mt_s, mv, act_s, lim) = item?;
            out.push(AppRule {
                id,
                child_uid: cuid,
                label,
                match_type: serde_json::from_str(&mt_s)?,
                match_value: mv,
                action: serde_json::from_str(&act_s)?,
                daily_limit_mins: lim.map(|v| v.max(0) as u32),
            });
        }
        Ok(out)
    }

    pub fn record_app_usage(
        &self,
        child_uid: u32,
        date: NaiveDate,
        app_key: &str,
        app_label: &str,
        category: Option<&str>,
        active_delta_secs: u64,
    ) -> DbResult<()> {
        let date_s = date.format("%Y-%m-%d").to_string();
        self.conn.execute(
            "INSERT INTO usage_app_daily (child_uid, date, app_key, app_label, category, active_secs, blocked_attempts)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0)
             ON CONFLICT(child_uid, date, app_key) DO UPDATE SET
               app_label = excluded.app_label,
               category = COALESCE(excluded.category, usage_app_daily.category),
               active_secs = active_secs + excluded.active_secs",
            params![
                child_uid,
                date_s,
                app_key,
                app_label,
                category,
                active_delta_secs as i64
            ],
        )?;
        Ok(())
    }

    pub fn record_app_blocked(
        &self,
        child_uid: u32,
        date: NaiveDate,
        app_key: &str,
        app_label: &str,
        category: Option<&str>,
    ) -> DbResult<()> {
        let date_s = date.format("%Y-%m-%d").to_string();
        self.conn.execute(
            "INSERT INTO usage_app_daily (child_uid, date, app_key, app_label, category, active_secs, blocked_attempts)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, 1)
             ON CONFLICT(child_uid, date, app_key) DO UPDATE SET
               app_label = excluded.app_label,
               blocked_attempts = blocked_attempts + 1",
            params![child_uid, date_s, app_key, app_label, category],
        )?;
        Ok(())
    }

    pub fn app_active_secs_on_date(
        &self,
        child_uid: u32,
        date: NaiveDate,
        app_key: &str,
    ) -> DbResult<u64> {
        let date_s = date.format("%Y-%m-%d").to_string();
        let secs: Option<i64> = self
            .conn
            .query_row(
                "SELECT active_secs FROM usage_app_daily
                 WHERE child_uid = ?1 AND date = ?2 AND app_key = ?3",
                params![child_uid, date_s, app_key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(secs.unwrap_or(0).max(0) as u64)
    }

    pub fn app_usage_on_date(&self, child_uid: u32, date: NaiveDate) -> DbResult<Vec<AppUsageDay>> {
        let date_s = date.format("%Y-%m-%d").to_string();
        let mut stmt = self.conn.prepare(
            "SELECT date, app_key, app_label, category, active_secs, blocked_attempts
             FROM usage_app_daily
             WHERE child_uid = ?1 AND date = ?2
             ORDER BY active_secs DESC, blocked_attempts DESC
             LIMIT 32",
        )?;
        let rows = stmt.query_map(params![child_uid, date_s], row_to_app_usage)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn app_usage_since(&self, child_uid: u32, days: u32) -> DbResult<Vec<AppUsageDay>> {
        let days = days.clamp(1, 90);
        let start = (Local::now().date_naive() - Duration::days(i64::from(days - 1)))
            .format("%Y-%m-%d")
            .to_string();
        let mut stmt = self.conn.prepare(
            "SELECT date, app_key, app_label, category, active_secs, blocked_attempts
             FROM usage_app_daily
             WHERE child_uid = ?1 AND date >= ?2
             ORDER BY date DESC, active_secs DESC
             LIMIT 200",
        )?;
        let rows = stmt.query_map(params![child_uid, start], row_to_app_usage)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    // --- Web & DNS Filter Policies ---

    pub fn get_web_policy(&self, child_uid: u32) -> DbResult<WebFilterPolicy> {
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT policy_json FROM web_policies WHERE child_uid = ?1",
                params![child_uid],
                |r| r.get(0),
            )
            .optional()?;
        match raw {
            Some(s) => Ok(serde_json::from_str(&s)?),
            None => Ok(WebFilterPolicy::default()),
        }
    }

    pub fn set_web_policy(&self, child_uid: u32, policy: &WebFilterPolicy) -> DbResult<()> {
        let raw = serde_json::to_string(policy)?;
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO web_policies (child_uid, policy_json, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(child_uid) DO UPDATE SET
               policy_json = excluded.policy_json,
               updated_at = excluded.updated_at",
            params![child_uid, raw, now],
        )?;
        Ok(())
    }

    pub fn list_all_web_policies(&self) -> DbResult<Vec<(u32, WebFilterPolicy)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT child_uid, policy_json FROM web_policies ORDER BY child_uid ASC")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = Vec::new();
        for item in rows {
            let (uid, raw) = item?;
            let pol: WebFilterPolicy = serde_json::from_str(&raw)?;
            out.push((uid, pol));
        }
        Ok(out)
    }

    // --- Multi-Machine Homelab Sync ---

    pub fn upsert_sync_device(
        &self,
        device_id: &str,
        device_name: &str,
        role: SyncRole,
        version: &str,
        now: DateTime<Utc>,
    ) -> DbResult<()> {
        let role_s = serde_json::to_string(&role)?;
        self.conn.execute(
            "INSERT INTO sync_devices (device_id, device_name, role, version, last_seen)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(device_id) DO UPDATE SET
               device_name = excluded.device_name,
               role = excluded.role,
               version = excluded.version,
               last_seen = excluded.last_seen",
            params![device_id, device_name, role_s, version, now.to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn upsert_sync_device_meta(
        &self,
        device_id: &str,
        ssh_host: Option<&str>,
        lan_ip: Option<&str>,
        active_users: &[String],
        gliff_ready: bool,
        installed_apps: Option<&[InstalledApp]>,
    ) -> DbResult<()> {
        let users_json = serde_json::to_string(active_users)?;
        if let Some(apps) = installed_apps {
            let apps_json = serde_json::to_string(apps)?;
            self.conn.execute(
                "UPDATE sync_devices
                 SET ssh_host = ?2, lan_ip = ?3, active_users_json = ?4, gliff_ready = ?5, installed_apps_json = ?6
                 WHERE device_id = ?1",
                params![
                    device_id,
                    ssh_host,
                    lan_ip,
                    users_json,
                    if gliff_ready { 1 } else { 0 },
                    apps_json
                ],
            )?;
        } else {
            self.conn.execute(
                "UPDATE sync_devices
                 SET ssh_host = ?2, lan_ip = ?3, active_users_json = ?4, gliff_ready = ?5
                 WHERE device_id = ?1",
                params![
                    device_id,
                    ssh_host,
                    lan_ip,
                    users_json,
                    if gliff_ready { 1 } else { 0 }
                ],
            )?;
        }
        Ok(())
    }

    pub fn remove_sync_device(&self, device_id: &str) -> DbResult<bool> {
        let affected = self.conn.execute(
            "DELETE FROM sync_devices WHERE device_id = ?1",
            params![device_id],
        )?;
        let _ = self.conn.execute(
            "DELETE FROM device_maint_status WHERE device_id = ?1",
            params![device_id],
        );
        let _ = self.conn.execute(
            "DELETE FROM sync_remote_usage WHERE device_id = ?1",
            params![device_id],
        );
        Ok(affected > 0)
    }

    pub fn list_synced_installed_apps(&self) -> DbResult<Vec<InstalledApp>> {
        let mut stmt = self.conn.prepare(
            "SELECT device_name, installed_apps_json FROM sync_devices ORDER BY device_name ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for item in rows {
            let (device_name, apps_json) = item?;
            let apps: Vec<InstalledApp> = serde_json::from_str(&apps_json).unwrap_or_default();
            for mut app in apps {
                if app.device_name.is_none() {
                    app.device_name = Some(device_name.clone());
                }
                out.push(app);
            }
        }
        Ok(out)
    }

    pub fn list_sync_devices(&self, now: DateTime<Utc>) -> DbResult<Vec<DeviceRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT device_id, device_name, role, version, last_seen,
                    ssh_host, lan_ip, active_users_json, gliff_ready
             FROM sync_devices ORDER BY device_name ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, i64>(8)?,
            ))
        })?;
        let mut out = Vec::new();
        for item in rows {
            let (
                device_id,
                device_name,
                role_s,
                version,
                last_s,
                ssh_host,
                lan_ip,
                active_users_json,
                gliff_ready_i,
            ) = item?;
            let last_seen = parse_dt(&last_s);
            let online = (now - last_seen).num_seconds() <= 120;
            let active_users: Vec<String> =
                serde_json::from_str(&active_users_json).unwrap_or_default();
            out.push(DeviceRecord {
                device_id,
                device_name,
                role: serde_json::from_str(&role_s).unwrap_or(SyncRole::Spoke),
                version,
                last_seen,
                online,
                ssh_host,
                lan_ip,
                active_users,
                gliff_ready: gliff_ready_i != 0,
            });
        }
        Ok(out)
    }

    pub fn upsert_remote_usage(
        &self,
        username: &str,
        device_id: &str,
        date: &str,
        active_secs: u64,
        idle_secs: u64,
    ) -> DbResult<()> {
        self.conn.execute(
            "INSERT INTO sync_remote_usage (username, device_id, date, active_secs, idle_secs)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(username, device_id, date) DO UPDATE SET
               active_secs = excluded.active_secs,
               idle_secs = excluded.idle_secs",
            params![
                username,
                device_id,
                date,
                active_secs as i64,
                idle_secs as i64
            ],
        )?;
        Ok(())
    }

    /// Returns summed active seconds reported today by all *other* devices for `username`.
    pub fn other_devices_active_secs(
        &self,
        username: &str,
        exclude_device_id: &str,
        date: NaiveDate,
    ) -> DbResult<u64> {
        let date_s = date.format("%Y-%m-%d").to_string();
        let sum: Option<i64> = self.conn.query_row(
            "SELECT SUM(active_secs) FROM sync_remote_usage
             WHERE username = ?1 AND device_id != ?2 AND date = ?3",
            params![username, exclude_device_id, date_s],
            |r| r.get(0),
        )?;
        Ok(sum.unwrap_or(0).max(0) as u64)
    }

    /// Idempotently imports a spoke-originated pending request into the hub by request ID.
    pub fn upsert_synced_request(&self, child_uid: u32, req: &TimeRequest) -> DbResult<bool> {
        let kind_s = serde_json::to_string(&req.kind)?;
        let status_s = serde_json::to_string(&RequestStatus::Pending)?;
        let inserted = self.conn.execute(
            "INSERT OR IGNORE INTO requests
             (id, child_uid, kind, target, requested_mins, note, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                req.id,
                child_uid,
                kind_s,
                req.target,
                i64::from(req.requested_mins),
                req.note,
                status_s,
                req.created_at.to_rfc3339(),
            ],
        )?;
        Ok(inserted > 0)
    }

    /// Replaces a child's synced fields on a spoke node from the authoritative hub policy bundle.
    pub fn apply_synced_child_fields(
        &self,
        child_uid: u32,
        display_name: &str,
        enabled: bool,
        manual_lock_until: Option<DateTime<Utc>>,
        app_rules: &[AppRule],
        active_grants: &[Grant],
    ) -> DbResult<()> {
        self.conn.execute(
            "UPDATE children SET display_name = ?1, enabled = ?2, manual_lock_until = ?3 WHERE uid = ?4",
            params![
                display_name,
                if enabled { 1 } else { 0 },
                manual_lock_until.map(|d| d.to_rfc3339()),
                child_uid
            ],
        )?;
        self.conn
            .execute("DELETE FROM app_rules WHERE child_uid = ?1", params![child_uid])?;
        for r in app_rules {
            let mt_s = serde_json::to_string(&r.match_type)?;
            let act_s = serde_json::to_string(&r.action)?;
            self.conn.execute(
                "INSERT INTO app_rules (id, child_uid, label, match_type, match_value, action, daily_limit_mins)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    r.id,
                    child_uid,
                    r.label,
                    mt_s,
                    r.match_value,
                    act_s,
                    r.daily_limit_mins.map(i64::from)
                ],
            )?;
        }
        self.conn
            .execute("DELETE FROM grants WHERE child_uid = ?1", params![child_uid])?;
        for g in active_grants {
            let k_s = serde_json::to_string(&g.kind)?;
            self.conn.execute(
                "INSERT INTO grants (id, child_uid, kind, target, delta_mins, expires_at, granted_by, reason, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    g.id,
                    child_uid,
                    k_s,
                    g.target,
                    i64::from(g.delta_mins),
                    g.expires_at.to_rfc3339(),
                    g.granted_by,
                    g.reason,
                    g.created_at.to_rfc3339()
                ],
            )?;
        }
        Ok(())
    }

    // --- Usage Tracking & Reports ---

    pub fn record_usage(
        &self,
        child_uid: u32,
        date: NaiveDate,
        active_delta_secs: u64,
        idle_delta_secs: u64,
    ) -> DbResult<()> {
        let date_s = date.format("%Y-%m-%d").to_string();
        self.conn.execute(
            "INSERT INTO usage_daily (child_uid, date, active_secs, idle_secs, bonus_mins)
             VALUES (?1, ?2, ?3, ?4, 0)
             ON CONFLICT(child_uid, date) DO UPDATE SET
               active_secs = active_secs + excluded.active_secs,
               idle_secs = idle_secs + excluded.idle_secs",
            params![
                child_uid,
                date_s,
                active_delta_secs as i64,
                idle_delta_secs as i64
            ],
        )?;
        Ok(())
    }

    pub fn active_secs_on_date(&self, child_uid: u32, date: NaiveDate) -> DbResult<u64> {
        let date_s = date.format("%Y-%m-%d").to_string();
        let secs: Option<i64> = self
            .conn
            .query_row(
                "SELECT active_secs FROM usage_daily WHERE child_uid = ?1 AND date = ?2",
                params![child_uid, date_s],
                |row| row.get(0),
            )
            .optional()?;
        Ok(secs.unwrap_or(0).max(0) as u64)
    }

    pub fn usage_report(&self, child: &ChildRecord, days: u32) -> DbResult<UsageReport> {
        let days = days.clamp(1, 90);
        let today = Local::now().date_naive();
        let mut usage_days = Vec::with_capacity(days as usize);
        let mut total_active = 0u64;
        let mut total_idle = 0u64;

        for offset in (0..days).rev() {
            let date = today - Duration::days(i64::from(offset));
            let date_s = date.format("%Y-%m-%d").to_string();
            let row: Option<(i64, i64, i64)> = self
                .conn
                .query_row(
                    "SELECT active_secs, idle_secs, bonus_mins
                     FROM usage_daily WHERE child_uid = ?1 AND date = ?2",
                    params![child.uid, date_s],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let (active, idle, bonus) = row.unwrap_or((0, 0, 0));
            let active_u = active.max(0) as u64;
            let idle_u = idle.max(0) as u64;
            total_active = total_active.saturating_add(active_u);
            total_idle = total_idle.saturating_add(idle_u);
            usage_days.push(UsageDay {
                date: date_s,
                active_secs: active_u,
                idle_secs: idle_u,
                bonus_mins: bonus.max(0) as u32,
            });
        }

        Ok(UsageReport {
            child: child.clone(),
            days: usage_days,
            total_active_secs: total_active,
            total_idle_secs: total_idle,
        })
    }

    // --- Settings, PIN & 3-Strikes Escalation ---

    pub fn set_setting(&self, key: &str, value: &str) -> DbResult<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> DbResult<Option<String>> {
        self.conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(Into::into)
    }

    /// Checks whether a child UID is currently in PIN backoff cooldown.
    pub fn pin_cooldown_remaining_secs(&self, child_uid: u32, now: DateTime<Utc>) -> DbResult<u64> {
        let cutoff = now - Duration::seconds(PIN_ESCALATION_WINDOW_SECS);
        let mut stmt = self.conn.prepare(
            "SELECT timestamp FROM pin_failures
             WHERE child_uid = ?1 AND timestamp >= ?2
             ORDER BY timestamp DESC",
        )?;
        let timestamps: Vec<DateTime<Utc>> = stmt
            .query_map(params![child_uid, cutoff.to_rfc3339()], |r| {
                r.get::<_, String>(0)
            })?
            .filter_map(|r| r.ok())
            .map(|s| parse_dt(&s))
            .collect();

        if timestamps.len() < PIN_ESCALATION_THRESHOLD {
            return Ok(0);
        }
        let latest = timestamps[0];
        let exponent = (timestamps.len() - PIN_ESCALATION_THRESHOLD).min(4) as u32;
        let cooldown = 30u64.saturating_mul(1u64 << exponent); // 30s, 60s, 120s, 240s, 480s
        let elapsed = (now - latest).num_seconds().max(0) as u64;
        Ok(cooldown.saturating_sub(elapsed))
    }

    /// Records a failed Parent PIN attempt and returns escalation + cooldown details.
    pub fn record_pin_failure(
        &self,
        child_uid: u32,
        now: DateTime<Utc>,
    ) -> DbResult<PinFailureOutcome> {
        let prune_before = now - Duration::hours(24);
        self.conn.execute(
            "DELETE FROM pin_failures WHERE timestamp < ?1",
            params![prune_before.to_rfc3339()],
        )?;
        self.conn.execute(
            "INSERT INTO pin_failures (child_uid, timestamp) VALUES (?1, ?2)",
            params![child_uid, now.to_rfc3339()],
        )?;

        let cutoff = now - Duration::seconds(PIN_ESCALATION_WINDOW_SECS);
        let recent_failures: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM pin_failures WHERE child_uid = ?1 AND timestamp >= ?2",
            params![child_uid, cutoff.to_rfc3339()],
            |r| r.get(0),
        )?;
        let recent = recent_failures.max(0) as usize;
        let escalated_severe = recent >= PIN_ESCALATION_THRESHOLD;
        let cooldown_secs = if escalated_severe {
            let exponent = (recent - PIN_ESCALATION_THRESHOLD).min(4) as u32;
            30u64.saturating_mul(1u64 << exponent)
        } else {
            0
        };

        Ok(PinFailureOutcome {
            recent_failures: recent,
            escalated_severe,
            cooldown_secs,
        })
    }

    pub fn clear_pin_failures(&self, child_uid: u32) -> DbResult<()> {
        self.conn.execute(
            "DELETE FROM pin_failures WHERE child_uid = ?1",
            params![child_uid],
        )?;
        Ok(())
    }

    // --- Audit Log ---

    pub fn append_audit(
        &self,
        severity: AuditSeverity,
        actor: &str,
        action: &str,
        details: &str,
    ) -> DbResult<()> {
        let now = Utc::now();
        let sev_s = serde_json::to_string(&severity)?;
        self.conn.execute(
            "INSERT INTO audit_log (timestamp, severity, actor, action, details)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![now.to_rfc3339(), sev_s, actor, action, details],
        )?;
        Ok(())
    }

    pub fn recent_audit(&self, limit: u32) -> DbResult<Vec<AuditEntry>> {
        let limit = limit.clamp(1, 500);
        let mut stmt = self.conn.prepare(
            "SELECT id, timestamp, severity, actor, action, details
             FROM audit_log ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![i64::from(limit)], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for item in rows {
            let (id, ts_s, sev_s, actor, action, details) = item?;
            out.push(AuditEntry {
                id,
                timestamp: parse_dt(&ts_s),
                severity: serde_json::from_str(&sev_s)?,
                actor,
                action,
                details,
            });
        }
        Ok(out)
    }

    // --- Remote Gliff Screen Assist ---

    pub fn add_remote_key(&self, label: &str, public_key: &str) -> DbResult<RemoteKey> {
        let now = Utc::now();
        let id = Uuid::new_v4().to_string();
        let existing: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM remote_keys WHERE public_key = ?1",
                params![public_key],
                |r| r.get(0),
            )
            .optional()?;
        if existing.is_some() {
            return Err(DbError::Conflict(
                "SSH public key is already registered".to_string(),
            ));
        }
        self.conn.execute(
            "INSERT INTO remote_keys (id, label, public_key, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![id, label, public_key, now.to_rfc3339()],
        )?;
        Ok(RemoteKey {
            id,
            label: label.to_string(),
            public_key: public_key.to_string(),
            created_at: now,
        })
    }

    pub fn remove_remote_key(&self, key_id: &str) -> DbResult<String> {
        let label: Option<String> = self
            .conn
            .query_row(
                "SELECT label FROM remote_keys WHERE id = ?1",
                params![key_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(label) = label else {
            return Err(DbError::NotFound(format!(
                "remote SSH key '{key_id}' not found"
            )));
        };
        self.conn
            .execute("DELETE FROM remote_keys WHERE id = ?1", params![key_id])?;
        Ok(label)
    }

    pub fn list_remote_keys(&self) -> DbResult<Vec<RemoteKey>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, label, public_key, created_at FROM remote_keys ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let created_s: String = row.get(3)?;
            Ok(RemoteKey {
                id: row.get(0)?,
                label: row.get(1)?,
                public_key: row.get(2)?,
                created_at: parse_dt(&created_s),
            })
        })?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    /// Replaces all stored Guardian SSH keys on a Spoke with the Hub's authoritative list.
    pub fn replace_remote_keys(&self, keys: &[RemoteKey]) -> DbResult<()> {
        self.conn.execute("DELETE FROM remote_keys", [])?;
        for k in keys {
            self.conn.execute(
                "INSERT OR REPLACE INTO remote_keys (id, label, public_key, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![k.id, k.label, k.public_key, k.created_at.to_rfc3339()],
            )?;
        }
        Ok(())
    }

    pub fn set_child_remote_enabled(&self, child_uid: u32, enabled: bool) -> DbResult<()> {
        self.conn.execute(
            "INSERT INTO child_remote (child_uid, enabled) VALUES (?1, ?2)
             ON CONFLICT(child_uid) DO UPDATE SET enabled = excluded.enabled",
            params![child_uid, i64::from(enabled)],
        )?;
        Ok(())
    }

    pub fn is_child_remote_enabled(&self, child_uid: u32) -> DbResult<bool> {
        let v: Option<i64> = self
            .conn
            .query_row(
                "SELECT enabled FROM child_remote WHERE child_uid = ?1",
                params![child_uid],
                |r| r.get(0),
            )
            .optional()?;
        Ok(v.unwrap_or(0) != 0)
    }

    // --- Remote System & App Maintenance ---

    pub fn create_maint_job(&self, job: &MaintJob) -> DbResult<()> {
        let action_s = serde_json::to_string(&job.action)?;
        let source_s = job
            .source
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let status_s = serde_json::to_string(&job.status)?;
        self.conn.execute(
            "INSERT INTO maint_jobs (
                id, device_id, device_name, action, source, package_name,
                requested_by, status, exit_code, summary, log_tail,
                created_at, started_at, finished_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                job.id,
                job.device_id,
                job.device_name,
                action_s,
                source_s,
                job.package_name,
                job.requested_by,
                status_s,
                job.exit_code,
                job.summary,
                job.log_tail,
                job.created_at.to_rfc3339(),
                job.started_at.map(|d| d.to_rfc3339()),
                job.finished_at.map(|d| d.to_rfc3339()),
            ],
        )?;
        Ok(())
    }

    pub fn upsert_maint_job(&self, job: &MaintJob) -> DbResult<bool> {
        let existing = self.get_maint_job(&job.id)?;
        let action_s = serde_json::to_string(&job.action)?;
        let source_s = job
            .source
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let status_s = serde_json::to_string(&job.status)?;
        self.conn.execute(
            "INSERT INTO maint_jobs (
                id, device_id, device_name, action, source, package_name,
                requested_by, status, exit_code, summary, log_tail,
                created_at, started_at, finished_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
             ON CONFLICT(id) DO UPDATE SET
                status = excluded.status,
                exit_code = excluded.exit_code,
                summary = excluded.summary,
                log_tail = excluded.log_tail,
                started_at = COALESCE(excluded.started_at, maint_jobs.started_at),
                finished_at = COALESCE(excluded.finished_at, maint_jobs.finished_at)",
            params![
                job.id,
                job.device_id,
                job.device_name,
                action_s,
                source_s,
                job.package_name,
                job.requested_by,
                status_s,
                job.exit_code,
                job.summary,
                job.log_tail,
                job.created_at.to_rfc3339(),
                job.started_at.map(|d| d.to_rfc3339()),
                job.finished_at.map(|d| d.to_rfc3339()),
            ],
        )?;
        Ok(existing.is_none())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_maint_job(
        &self,
        job_id: &str,
        status: MaintJobStatus,
        exit_code: Option<i32>,
        summary: Option<&str>,
        log_tail: &str,
        started_at: Option<DateTime<Utc>>,
        finished_at: Option<DateTime<Utc>>,
    ) -> DbResult<MaintJob> {
        let status_s = serde_json::to_string(&status)?;
        let changed = self.conn.execute(
            "UPDATE maint_jobs SET
                status = ?2,
                exit_code = COALESCE(?3, exit_code),
                summary = COALESCE(?4, summary),
                log_tail = ?5,
                started_at = COALESCE(?6, started_at),
                finished_at = COALESCE(?7, finished_at)
             WHERE id = ?1",
            params![
                job_id,
                status_s,
                exit_code,
                summary,
                log_tail,
                started_at.map(|d| d.to_rfc3339()),
                finished_at.map(|d| d.to_rfc3339()),
            ],
        )?;
        if changed == 0 {
            return Err(DbError::NotFound(format!("maintenance job '{job_id}' not found")));
        }
        self.get_maint_job(job_id)?
            .ok_or_else(|| DbError::NotFound(format!("maintenance job '{job_id}' not found")))
    }

    pub fn get_maint_job(&self, job_id: &str) -> DbResult<Option<MaintJob>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, device_id, device_name, action, source, package_name,
                    requested_by, status, exit_code, summary, log_tail,
                    created_at, started_at, finished_at
             FROM maint_jobs WHERE id = ?1",
        )?;
        stmt.query_row(params![job_id], row_to_maint_job)
            .optional()
            .map_err(Into::into)
    }

    pub fn list_maint_jobs(&self, limit: u32) -> DbResult<Vec<MaintJob>> {
        let limit = limit.clamp(1, 200);
        let mut stmt = self.conn.prepare(
            "SELECT id, device_id, device_name, action, source, package_name,
                    requested_by, status, exit_code, summary, log_tail,
                    created_at, started_at, finished_at
             FROM maint_jobs ORDER BY created_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![i64::from(limit)], row_to_maint_job)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn list_maint_jobs_for_device(
        &self,
        device_id: &str,
        limit: u32,
    ) -> DbResult<Vec<MaintJob>> {
        let limit = limit.clamp(1, 100);
        let mut stmt = self.conn.prepare(
            "SELECT id, device_id, device_name, action, source, package_name,
                    requested_by, status, exit_code, summary, log_tail,
                    created_at, started_at, finished_at
             FROM maint_jobs
             WHERE device_id = ?1
             ORDER BY created_at DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![device_id, i64::from(limit)], row_to_maint_job)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn list_queued_maint_jobs_for_device(&self, device_id: &str) -> DbResult<Vec<MaintJob>> {
        let queued_s = serde_json::to_string(&MaintJobStatus::Queued)?;
        let mut stmt = self.conn.prepare(
            "SELECT id, device_id, device_name, action, source, package_name,
                    requested_by, status, exit_code, summary, log_tail,
                    created_at, started_at, finished_at
             FROM maint_jobs
             WHERE device_id = ?1 AND status = ?2
             ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map(params![device_id, queued_s], row_to_maint_job)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn list_running_maint_jobs_for_device(&self, device_id: &str) -> DbResult<Vec<MaintJob>> {
        let running_s = serde_json::to_string(&MaintJobStatus::Running)?;
        let mut stmt = self.conn.prepare(
            "SELECT id, device_id, device_name, action, source, package_name,
                    requested_by, status, exit_code, summary, log_tail,
                    created_at, started_at, finished_at
             FROM maint_jobs
             WHERE device_id = ?1 AND status = ?2
             ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map(params![device_id, running_s], row_to_maint_job)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn upsert_device_maint_status(&self, st: &DeviceMaintStatus) -> DbResult<()> {
        let pkgs_json = serde_json::to_string(&st.pending_packages_sample)?;
        self.conn.execute(
            "INSERT INTO device_maint_status (
                device_id, device_name, distro, is_omarchy, pkg_manager, has_flatpak,
                pending_system_updates, pending_flatpak_updates, pending_packages_json,
                reboot_required, last_checked_at, last_updated_at, active_job_id
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(device_id) DO UPDATE SET
                device_name = excluded.device_name,
                distro = excluded.distro,
                is_omarchy = excluded.is_omarchy,
                pkg_manager = excluded.pkg_manager,
                has_flatpak = excluded.has_flatpak,
                pending_system_updates = excluded.pending_system_updates,
                pending_flatpak_updates = excluded.pending_flatpak_updates,
                pending_packages_json = excluded.pending_packages_json,
                reboot_required = excluded.reboot_required,
                last_checked_at = COALESCE(excluded.last_checked_at, device_maint_status.last_checked_at),
                last_updated_at = COALESCE(excluded.last_updated_at, device_maint_status.last_updated_at),
                active_job_id = excluded.active_job_id",
            params![
                st.device_id,
                st.device_name,
                st.distro,
                i64::from(st.is_omarchy),
                st.pkg_manager,
                i64::from(st.has_flatpak),
                i64::from(st.pending_system_updates),
                i64::from(st.pending_flatpak_updates),
                pkgs_json,
                i64::from(st.reboot_required),
                st.last_checked_at.map(|d| d.to_rfc3339()),
                st.last_updated_at.map(|d| d.to_rfc3339()),
                st.active_job_id,
            ],
        )?;
        Ok(())
    }

    pub fn get_device_maint_status(&self, device_id: &str) -> DbResult<Option<DeviceMaintStatus>> {
        let mut stmt = self.conn.prepare(
            "SELECT device_id, device_name, distro, is_omarchy, pkg_manager, has_flatpak,
                    pending_system_updates, pending_flatpak_updates, pending_packages_json,
                    reboot_required, last_checked_at, last_updated_at, active_job_id
             FROM device_maint_status WHERE device_id = ?1",
        )?;
        stmt.query_row(params![device_id], row_to_device_maint_status)
            .optional()
            .map_err(Into::into)
    }

    pub fn list_device_maint_statuses(&self) -> DbResult<Vec<DeviceMaintStatus>> {
        let mut stmt = self.conn.prepare(
            "SELECT device_id, device_name, distro, is_omarchy, pkg_manager, has_flatpak,
                    pending_system_updates, pending_flatpak_updates, pending_packages_json,
                    reboot_required, last_checked_at, last_updated_at, active_job_id
             FROM device_maint_status ORDER BY device_name ASC",
        )?;
        let rows = stmt.query_map([], row_to_device_maint_status)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }
}

fn row_to_maint_job(row: &rusqlite::Row<'_>) -> rusqlite::Result<MaintJob> {
    let action_s: String = row.get(3)?;
    let source_s: Option<String> = row.get(4)?;
    let status_s: String = row.get(7)?;
    let created_s: String = row.get(11)?;
    let started_s: Option<String> = row.get(12)?;
    let finished_s: Option<String> = row.get(13)?;

    let action: MaintAction = serde_json::from_str(&action_s).unwrap_or(MaintAction::CheckUpdates);
    let source: Option<PackageSource> = source_s
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok());
    let status: MaintJobStatus = serde_json::from_str(&status_s).unwrap_or(MaintJobStatus::Failed);

    Ok(MaintJob {
        id: row.get(0)?,
        device_id: row.get(1)?,
        device_name: row.get(2)?,
        action,
        source,
        package_name: row.get(5)?,
        requested_by: row.get(6)?,
        status,
        exit_code: row.get(8)?,
        summary: row.get(9)?,
        log_tail: row.get(10)?,
        created_at: parse_dt(&created_s),
        started_at: started_s.as_deref().map(parse_dt),
        finished_at: finished_s.as_deref().map(parse_dt),
    })
}

fn row_to_device_maint_status(row: &rusqlite::Row<'_>) -> rusqlite::Result<DeviceMaintStatus> {
    let pkgs_json: String = row.get(8)?;
    let pending_packages_sample: Vec<String> =
        serde_json::from_str(&pkgs_json).unwrap_or_default();
    let last_checked_s: Option<String> = row.get(10)?;
    let last_updated_s: Option<String> = row.get(11)?;

    Ok(DeviceMaintStatus {
        device_id: row.get(0)?,
        device_name: row.get(1)?,
        is_local: false,
        online: false,
        distro: row.get(2)?,
        is_omarchy: row.get::<_, i64>(3)? != 0,
        pkg_manager: row.get(4)?,
        has_flatpak: row.get::<_, i64>(5)? != 0,
        pending_system_updates: row.get::<_, i64>(6)?.max(0) as u32,
        pending_flatpak_updates: row.get::<_, i64>(7)?.max(0) as u32,
        pending_packages_sample,
        reboot_required: row.get::<_, i64>(9)? != 0,
        last_checked_at: last_checked_s.as_deref().map(parse_dt),
        last_updated_at: last_updated_s.as_deref().map(parse_dt),
        active_job_id: row.get(12)?,
    })
}

fn row_to_app_usage(row: &rusqlite::Row<'_>) -> rusqlite::Result<AppUsageDay> {
    Ok(AppUsageDay {
        date: row.get(0)?,
        app_key: row.get(1)?,
        app_label: row.get(2)?,
        category: row.get(3)?,
        active_secs: row.get::<_, i64>(4)?.max(0) as u64,
        blocked_attempts: row.get::<_, i64>(5)?.max(0) as u32,
    })
}

fn parse_dt(raw: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(raw)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

fn row_to_child(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChildRecord> {
    let lock_s: Option<String> = row.get(4)?;
    let created_s: String = row.get(5)?;
    Ok(ChildRecord {
        uid: row.get(0)?,
        username: row.get(1)?,
        display_name: row.get(2)?,
        enabled: row.get::<_, i64>(3)? != 0,
        manual_lock_until: lock_s.as_deref().map(parse_dt),
        created_at: parse_dt(&created_s),
    })
}

type RequestRowTuple = (
    String,
    u32,
    String,
    String,
    Option<String>,
    i64,
    Option<String>,
    String,
    String,
    Option<String>,
    Option<String>,
);

fn row_to_request_tuple(row: &rusqlite::Row<'_>) -> rusqlite::Result<RequestRowTuple> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
        row.get(10)?,
    ))
}

fn tuple_to_request(t: RequestRowTuple) -> DbResult<TimeRequest> {
    let (id, child_uid, username, kind_s, target, mins, note, status_s, created_s, res_s, res_by) =
        t;
    Ok(TimeRequest {
        id,
        child_uid,
        username,
        kind: serde_json::from_str(&kind_s)?,
        target,
        requested_mins: mins.max(0) as u32,
        note,
        status: serde_json::from_str(&status_s)?,
        created_at: parse_dt(&created_s),
        resolved_at: res_s.as_deref().map(parse_dt),
        resolved_by: res_by,
    })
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

        let req = store
            .create_request(
                1001,
                RequestKind::MoreTime,
                None,
                30,
                Some("Finishing Minecraft castle".to_string()),
            )
            .unwrap();
        assert_eq!(store.pending_request_count(1001).unwrap(), 1);

        let resolved = store.resolve_request(&req.id, true, "parent").unwrap();
        assert_eq!(resolved.status, RequestStatus::Approved);
        assert_eq!(store.pending_request_count(1001).unwrap(), 0);

        let report = store.usage_report(&child, 7).unwrap();
        assert_eq!(report.days.len(), 7);
        assert_eq!(report.total_active_secs, 180);
    }

    #[test]
    fn three_pin_failures_escalate_and_enforce_cooldown() {
        let store = Store::open_in_memory().unwrap();
        let t0 = Utc::now();

        let o1 = store.record_pin_failure(1001, t0).unwrap();
        assert!(!o1.escalated_severe);
        assert_eq!(o1.cooldown_secs, 0);

        let o2 = store
            .record_pin_failure(1001, t0 + Duration::seconds(20))
            .unwrap();
        assert!(!o2.escalated_severe);

        let o3 = store
            .record_pin_failure(1001, t0 + Duration::seconds(40))
            .unwrap();
        assert!(o3.escalated_severe);
        assert_eq!(o3.cooldown_secs, 30);

        let remaining = store
            .pin_cooldown_remaining_secs(1001, t0 + Duration::seconds(50))
            .unwrap();
        assert_eq!(remaining, 20);

        // Cooldown expires after 30s
        let remaining_after = store
            .pin_cooldown_remaining_secs(1001, t0 + Duration::seconds(75))
            .unwrap();
        assert_eq!(remaining_after, 0);
    }
}
