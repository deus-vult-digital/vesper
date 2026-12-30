use chrono::{DateTime, NaiveTime, Utc, Weekday};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::net::Ipv4Addr;

/// Stable error codes returned over the Unix socket JSON protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    BadRequest,
    Forbidden,
    NotFound,
    Conflict,
    RateLimited,
    PinNotConfigured,
    InvalidPin,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockReason {
    DailyLimitReached,
    OutsideAllowedHours,
    ManualLock,
    Disabled,
}

impl LockReason {
    pub fn user_message(&self, next_allowed: Option<&str>) -> String {
        match self {
            LockReason::DailyLimitReached => match next_allowed {
                Some(next) => format!("Daily screen time limit reached. Next allowed at {next}."),
                None => "Daily screen time limit reached.".to_string(),
            },
            LockReason::OutsideAllowedHours => match next_allowed {
                Some(next) => format!("Screen time is paused for downtime until {next}."),
                None => "Screen time is paused for downtime.".to_string(),
            },
            LockReason::ManualLock => "Account is locked by a parent.".to_string(),
            LockReason::Disabled => "Account access is currently disabled.".to_string(),
        }
    }
}

/// Time window in local wall-clock time, e.g. 07:00 to 20:00.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeWindow {
    pub start: NaiveTime,
    pub end: NaiveTime,
}

impl TimeWindow {
    pub fn parse(spec: &str) -> Result<Self, String> {
        let (start_s, end_s) = spec
            .split_once('-')
            .ok_or_else(|| format!("expected HH:MM-HH:MM, got '{spec}'"))?;
        let start = NaiveTime::parse_from_str(start_s.trim(), "%H:%M")
            .map_err(|e| format!("invalid start time '{start_s}': {e}"))?;
        let end = NaiveTime::parse_from_str(end_s.trim(), "%H:%M")
            .map_err(|e| format!("invalid end time '{end_s}': {e}"))?;
        if start == end {
            return Err("window start and end cannot be equal".to_string());
        }
        Ok(Self { start, end })
    }

    pub fn format_range(&self) -> String {
        format!(
            "{}-{}",
            self.start.format("%H:%M"),
            self.end.format("%H:%M")
        )
    }

    /// Returns true if `now` falls within `[start, end)`.
    /// Supports both daytime windows (07:00-20:00) and wrap-around windows (22:00-02:00).
    pub fn contains(&self, now: NaiveTime) -> bool {
        if self.start < self.end {
            now >= self.start && now < self.end
        } else {
            now >= self.start || now < self.end
        }
    }
}

/// Schedule rule for a subset of weekdays (`day_mask` bit 0 = Mon .. bit 6 = Sun).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaySchedule {
    pub day_mask: u8,
    /// Daily active budget in minutes. `None` means unlimited budget (windows still apply).
    pub daily_limit_mins: Option<u32>,
    /// Allowed local-time windows. Empty means all day is allowed.
    pub allowed_windows: Vec<TimeWindow>,
}

pub const WEEKDAY_MASK: u8 = 0b001_1111; // Mon..Fri
pub const WEEKEND_MASK: u8 = 0b110_0000; // Sat..Sun
pub const ALL_DAYS_MASK: u8 = 0b111_1111;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildRecord {
    pub uid: u32,
    pub username: String,
    pub display_name: String,
    pub enabled: bool,
    pub manual_lock_until: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantKind {
    ScreenTime,
    DowntimeBypass,
    AppTime,
    AppUnlock,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub id: String,
    pub child_uid: u32,
    pub kind: GrantKind,
    pub target: Option<String>,
    pub delta_mins: u32,
    pub expires_at: DateTime<Utc>,
    pub granted_by: String,
    pub reason: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestKind {
    MoreTime,
    UnlockApp,
    DowntimeBypass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestStatus {
    Pending,
    Approved,
    Denied,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeRequest {
    pub id: String,
    pub child_uid: u32,
    pub username: String,
    pub kind: RequestKind,
    pub target: Option<String>,
    pub requested_mins: u32,
    pub note: Option<String>,
    pub status: RequestStatus,
    pub created_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub resolved_by: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestBlockReason {
    PendingRequest,
    ApprovedCooldown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestEligibility {
    pub allowed: bool,
    pub reason: Option<RequestBlockReason>,
    /// Seconds until the child can submit another request (`0` when allowed or waiting on a pending request).
    #[serde(default)]
    pub wait_secs: u64,
    /// Wall-clock timestamp when the child can request again (for wall-clock grants or bedtime cutoffs).
    pub retry_at: Option<DateTime<Utc>>,
    /// Expiration timestamp of the active approved grant when wall-clock based.
    pub grant_expires_at: Option<DateTime<Utc>>,
    /// Kind of the active pending request or approved grant causing the wait, if known.
    pub active_kind: Option<RequestKind>,
    /// Target app/category of the active pending request or approved grant, if any.
    pub active_target: Option<String>,
    /// Human-readable explanation for CLI errors and UI notices.
    pub message: Option<String>,
}

impl Default for RequestEligibility {
    fn default() -> Self {
        Self {
            allowed: true,
            reason: None,
            wait_secs: 0,
            retry_at: None,
            grant_expires_at: None,
            active_kind: None,
            active_target: None,
            message: None,
        }
    }
}

/// Persisted and Hub->Spoke-synced expiry boundary of a child's approved request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovedRequestCooldown {
    pub request_id: String,
    pub kind: RequestKind,
    pub target: Option<String>,
    pub approved_at: DateTime<Utc>,
    /// Wall-clock expiration of the approved grant (or end-of-day ceiling for capped `MoreTime`).
    pub expires_at: DateTime<Utc>,
    /// Local YYYY-MM-DD date for capped `MoreTime` grants whose expiry tracks daily active usage.
    pub budget_date: Option<String>,
    /// Total active-seconds ceiling today at which the approved `MoreTime` grant expires.
    pub budget_target_secs: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageDay {
    pub date: String,
    pub active_secs: u64,
    pub idle_secs: u64,
    pub bonus_mins: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageReport {
    pub child: ChildRecord,
    pub days: Vec<UsageDay>,
    pub total_active_secs: u64,
    pub total_idle_secs: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditSeverity {
    Info,
    Warn,
    Severe,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub id: i64,
    pub timestamp: DateTime<Utc>,
    pub severity: AuditSeverity,
    pub actor: String,
    pub action: String,
    pub details: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarningLevel {
    None,
    FifteenMin,
    FiveMin,
    OneMin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessDecision {
    pub allowed: bool,
    pub active_secs_today: u64,
    pub daily_limit_secs: Option<u64>,
    pub bonus_secs_today: u64,
    pub remaining_secs: Option<u64>,
    pub lock_reason: Option<LockReason>,
    pub next_allowed: Option<String>,
    pub warning_level: WarningLevel,
    #[serde(default)]
    pub limited_by_window: bool,
    pub window_ends_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppMatchType {
    Binary,
    Flatpak,
    SteamAppId,
    DesktopId,
    Category,
    AndroidPackage,
    AppleBundleId,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DevicePlatform {
    #[default]
    Linux,
    Android,
    Ipados,
    Ios,
    Macos,
    #[serde(other)]
    Unknown,
}

impl DevicePlatform {
    pub fn is_linux(self) -> bool {
        self == Self::Linux
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::Android => "android",
            Self::Ipados => "ipados",
            Self::Ios => "ios",
            Self::Macos => "macos",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse_str(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "linux" | "" => Self::Linux,
            "android" => Self::Android,
            "ipados" => Self::Ipados,
            "ios" => Self::Ios,
            "macos" => Self::Macos,
            _ => Self::Unknown,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Linux => "Linux",
            Self::Android => "Android",
            Self::Ipados => "iPadOS",
            Self::Ios => "iOS",
            Self::Macos => "macOS",
            Self::Unknown => "Unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppAction {
    Allow,
    Block,
    Limit,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncRole {
    #[default]
    Standalone,
    Hub,
    Spoke,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRecord {
    pub device_id: String,
    pub device_name: String,
    pub role: SyncRole,
    pub version: String,
    pub last_seen: DateTime<Utc>,
    pub online: bool,
    #[serde(default)]
    pub platform: DevicePlatform,
    pub ssh_host: Option<String>,
    pub lan_ip: Option<String>,
    #[serde(default)]
    pub active_users: Vec<String>,
    #[serde(default)]
    pub local_users: Vec<CandidateAccount>,
    #[serde(default)]
    pub gliff_ready: bool,
    /// What Remote Screen Assist still needs there. `None` from versions that report only `gliff_ready`.
    pub remote_needs: Option<Vec<RemoteNeed>>,
    /// The public key of Vesper's screen service, while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_host_key: Option<String>,
    /// The device syncs with its own key rather than the household's shared one.
    #[serde(default)]
    pub own_key: bool,
    /// Children it reports that a parent has not confirmed for it; it gets only their limits.
    #[serde(default)]
    pub unconfirmed_children: Vec<String>,
    /// When the Hub last refused another computer syncing under this device's id, in the last day.
    #[serde(default)]
    pub refused_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub refused_reason: Option<String>,
    /// `None` on laptops from before this setting.
    pub login_gate: Option<LoginGate>,
    /// It can't tell who is signed in, so time limits, bedtime and locks may not work there.
    #[serde(default)]
    pub sessions_unreadable: bool,
    /// The children whose account there is an administrator.
    #[serde(default)]
    pub admin_children: Vec<String>,
    /// The children whose account there is in the group `input`.
    #[serde(default)]
    pub input_children: Vec<String>,
    /// See `SyncHeartbeatRequest::locks_on`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locks_on: Option<BTreeMap<String, DateTime<Utc>>>,
}

/// Whether this computer refuses a child's sign-in at bedtime.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginGate {
    /// Real sign-ins were never tested on this system, so it is not offered here.
    #[default]
    Untested,
    Off,
    On,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusModeState {
    pub active: bool,
    pub until: Option<DateTime<Utc>>,
    pub pause_budget: bool,
    pub reason: Option<String>,
    #[serde(default)]
    pub scheduled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusWindow {
    pub id: String,
    pub child_uid: u32,
    pub label: String,
    pub day_mask: u8,
    pub window: TimeWindow,
    #[serde(default = "default_true_flag")]
    pub pause_budget: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BankRedemption {
    pub id: String,
    pub username: String,
    pub minutes: u32,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RewardPreset {
    pub label: String,
    pub minutes: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PamStatus {
    #[serde(default)]
    pub gate: LoginGate,
    pub installed: bool,
    pub helper_present: bool,
    pub target_file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnclaimedDevice {
    pub device_id: String,
    pub hostname: String,
    pub version: String,
    pub distro: String,
    pub is_omarchy: bool,
    #[serde(default)]
    pub platform: DevicePlatform,
    pub transport: String,
    pub address: Option<String>,
    #[serde(default)]
    pub candidate_users: Vec<CandidateAccount>,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    pub attempts_remaining: u8,
    #[serde(default)]
    pub challenged: bool,
    #[serde(default)]
    pub code_ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairAnnounceBody {
    pub device_id: String,
    pub hostname: String,
    pub version: String,
    #[serde(default)]
    pub distro: String,
    #[serde(default)]
    pub is_omarchy: bool,
    #[serde(default)]
    pub platform: DevicePlatform,
    #[serde(default)]
    pub transport: String,
    pub address: Option<String>,
    #[serde(default)]
    pub candidate_users: Vec<CandidateAccount>,
    /// Its administrators, when it also has other accounts. Apart from those, because an older Hub picks everyone in
    /// `candidate_users`.
    #[serde(default)]
    pub admin_users: Vec<CandidateAccount>,
    pub nonce: String,
    pub commitment: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingGrantPayload {
    pub hub_url: String,
    pub sync_token: String,
    pub device_name: String,
    #[serde(default)]
    pub kids: Vec<String>,
    /// See `SyncHeartbeatResponse::hub_pin`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub_pin: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedGrant {
    pub hub_nonce: String,
    pub ciphertext_hex: String,
    pub mac_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairPollResponse {
    pub status: String,
    pub grant: Option<SealedGrant>,
    pub hub_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairLocalDecisionBody {
    pub device_id: String,
    pub nonce: String,
    pub code: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpokePairCodeInfo {
    pub eligible: bool,
    pub code: Option<String>,
    pub expires_in_secs: u64,
    #[serde(default)]
    pub discovered_hubs: Vec<String>,
    /// The first search for Hubs is still running, so an empty list means nothing yet.
    #[serde(default)]
    pub searching: bool,
    pub reason: Option<String>,
    pub challenge_hub_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildSyncUsage {
    pub username: String,
    pub date: String,
    pub active_secs: u64,
    pub idle_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildAppSyncUsage {
    pub username: String,
    pub usage: AppUsageDay,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedAuditEvent {
    pub event_key: String,
    pub timestamp: DateTime<Utc>,
    pub severity: AuditSeverity,
    pub actor: String,
    pub action: String,
    pub details: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebRuleAction {
    Block,
    Pause,
    Limit,
}

/// Category name that Fun time's usage and unlocks are kept under, next to `games` and `chat`.
pub const FUN_TIME: &str = "fun-time";
pub const FUN_TIME_KEY: &str = "category:fun-time";

/// The daily minutes a child's games, apps and websites in Fun time share.
/// A limit rule with no minutes of its own is in Fun time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunTime {
    pub weekday_mins: u32,
    pub weekend_mins: u32,
}

impl Default for FunTime {
    fn default() -> Self {
        Self { weekday_mins: 60, weekend_mins: 120 }
    }
}

impl FunTime {
    pub fn mins_on(self, day: Weekday) -> u32 {
        if matches!(day, Weekday::Sat | Weekday::Sun) { self.weekend_mins } else { self.weekday_mins }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebRule {
    pub id: String,
    pub child_uid: u32,
    pub domain: String,
    pub action: WebRuleAction,
    pub daily_limit_mins: Option<u32>,
    pub paused_until: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

impl WebRule {
    pub fn in_fun_time(&self) -> bool {
        self.action == WebRuleAction::Limit && self.daily_limit_mins.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebDomainUsageDay {
    pub date: String,
    pub domain: String,
    pub visits: u32,
    pub active_secs: u64,
    #[serde(default)]
    pub last_url: String,
    #[serde(default)]
    pub last_title: String,
    pub last_visited_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebVisitRecord {
    pub date: String,
    pub domain: String,
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub browser: String,
    pub visited_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildWebSyncUsage {
    pub username: String,
    pub usage: WebDomainUsageDay,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildWebSyncVisit {
    pub username: String,
    pub visit: WebVisitRecord,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildPolicyBundle {
    pub username: String,
    pub display_name: String,
    pub enabled: bool,
    pub manual_lock_until: Option<DateTime<Utc>>,
    pub schedules: Vec<DaySchedule>,
    pub app_rules: Vec<AppRule>,
    pub web_policy: WebFilterPolicy,
    pub active_grants: Vec<Grant>,
    /// Active seconds used today across all *other* devices in the family Tailnet.
    pub other_devices_active_secs: u64,
    /// Whether Gliff remote screen assist is enabled for this child on synced spokes.
    #[serde(default)]
    pub remote_enabled: bool,
    /// Optional active Homework / Focus Mode expiration synced from Hub to Spokes.
    pub focus_until: Option<DateTime<Utc>>,
    #[serde(default)]
    pub focus_pause_budget: bool,
    pub focus_reason: Option<String>,
    /// Optional YYYY-MM-DD holiday / "No School Today" override synced from Hub to Spokes.
    pub holiday_date: Option<String>,
    /// Recurring scheduled Focus windows synced from Hub to Spokes.
    #[serde(default)]
    pub focus_windows: Vec<FocusWindow>,
    /// Earned Time Bank balance (minutes) synced from Hub to Spokes.
    #[serde(default)]
    pub time_bank_mins: u32,
    /// Per-website Ban / Pause / Daily Limit rules synced from Hub to Spokes.
    #[serde(default)]
    pub web_rules: Vec<WebRule>,
    /// Per-app usage accumulated today across all *other* devices (Hub + other Spokes),
    /// enabling household-wide enforcement of per-app and category daily limits.
    #[serde(default)]
    pub other_devices_app_usage: Vec<AppUsageDay>,
    /// Today's time on all *other* devices for each website with its own limit, without page names.
    #[serde(default)]
    pub other_devices_web_usage: Vec<WebDomainUsageDay>,
    /// Whether this child currently has an unresolved pending request on the Hub.
    #[serde(default)]
    pub has_pending_request: bool,
    /// Active approved-request cooldown state synced from Hub to Spokes so the
    /// 10-minute-before-expiry re-request limit is enforced uniformly across devices.
    pub request_cooldown: Option<ApprovedRequestCooldown>,
    /// Per-child Omarchy Local AI sharing access synced from Hub to Spokes.
    #[serde(default)]
    pub local_ai: ChildLocalAiPolicy,
    #[serde(default)]
    pub bedtime_logout: bool,
    #[serde(default)]
    pub bedtime_no_login: bool,
    #[serde(default)]
    pub fun_time: FunTime,
    /// The app and website rules in Fun time. They are sent with today's Fun time as their own limit,
    /// so a device that does not know Fun time still limits each of them.
    #[serde(default)]
    pub fun_time_rule_ids: Vec<String>,
}

impl ChildPolicyBundle {
    pub fn pack_fun_time(&mut self, today: Weekday) {
        let mins = Some(self.fun_time.mins_on(today));
        for r in self.app_rules.iter_mut().filter(|r| r.in_fun_time()) {
            r.daily_limit_mins = mins;
            self.fun_time_rule_ids.push(r.id.clone());
        }
        for r in self.web_rules.iter_mut().filter(|r| r.in_fun_time()) {
            r.daily_limit_mins = mins;
            self.fun_time_rule_ids.push(r.id.clone());
        }
    }

    pub fn unpack_fun_time(&mut self) {
        let ids = &self.fun_time_rule_ids;
        self.app_rules.iter_mut().filter(|r| ids.contains(&r.id)).for_each(|r| r.daily_limit_mins = None);
        self.web_rules.iter_mut().filter(|r| ids.contains(&r.id)).for_each(|r| r.daily_limit_mins = None);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpokePinUnlock {
    pub id: String,
    pub username: String,
    pub grants: Vec<Grant>,
    pub cleared_manual_lock_until: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncHeartbeatRequest {
    pub device_id: String,
    pub device_name: String,
    pub version: String,
    #[serde(default)]
    pub platform: DevicePlatform,
    pub usage_today: Vec<ChildSyncUsage>,
    #[serde(default)]
    pub pending_requests: Vec<TimeRequest>,
    pub maint_status: Option<DeviceMaintStatus>,
    #[serde(default)]
    pub maint_job_updates: Vec<MaintJob>,
    pub ssh_host: Option<String>,
    pub lan_ip: Option<String>,
    #[serde(default)]
    pub active_users: Vec<String>,
    #[serde(default)]
    pub local_users: Vec<CandidateAccount>,
    #[serde(default)]
    pub gliff_ready: bool,
    pub remote_needs: Option<Vec<RemoteNeed>>,
    /// The public key of Vesper's screen service, while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_host_key: Option<String>,
    #[serde(default)]
    pub installed_apps: Vec<InstalledApp>,
    #[serde(default)]
    pub bank_redemptions: Vec<BankRedemption>,
    #[serde(default)]
    pub app_usage_today: Vec<ChildAppSyncUsage>,
    #[serde(default)]
    pub recent_events: Vec<SyncedAuditEvent>,
    #[serde(default)]
    pub web_usage_today: Vec<ChildWebSyncUsage>,
    #[serde(default)]
    pub recent_web_visits: Vec<ChildWebSyncVisit>,
    #[serde(default)]
    pub pin_unlocks: Vec<SpokePinUnlock>,
    /// Whether this laptop can use the shared Local AI model (`None` when no child here has it).
    pub local_ai_check: Option<LocalAiCheck>,
    /// Parents viewing a child's screen on this laptop now, one for each child.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remote_views: Vec<ActiveRemoteSession>,
    /// The newest Hub term this device has followed, sent back unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub_term: Option<SignedHubTerm>,
    pub login_gate: Option<LoginGate>,
    #[serde(default)]
    pub sessions_unreadable: bool,
    #[serde(default)]
    pub admin_children: Vec<String>,
    #[serde(default)]
    pub input_children: Vec<String>,
    /// The parent locks that hold on this laptop now, by child, with when each ends. `None` from a device that
    /// can't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locks_on: Option<BTreeMap<String, DateTime<Utc>>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedRequestResolution {
    pub id: String,
    pub status: RequestStatus,
    pub resolved_at: Option<DateTime<Utc>>,
    pub resolved_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncHeartbeatResponse {
    pub hub_time: DateTime<Utc>,
    pub parent_pin_hash: Option<String>,
    /// The Hub knows that the PIN has only digits. It doesn't until that PIN was set or used on this version.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub parent_pin_only_digits: bool,
    pub children: Vec<ChildPolicyBundle>,
    #[serde(default)]
    pub pending_maint_jobs: Vec<MaintJob>,
    /// Authorized Guardian SSH keys synced from Hub to Spokes for Gliff screen assist (`None` on older hubs).
    pub remote_keys: Option<Vec<RemoteKey>>,
    /// IDs of `SpokePinUnlock` records accepted and persisted by the Hub.
    #[serde(default)]
    pub acked_pin_unlock_ids: Vec<String>,
    /// Resolutions (approved/denied) for Spoke-originated `pending_requests` resolved on the Hub.
    #[serde(default)]
    pub resolved_requests: Vec<SyncedRequestResolution>,
    /// IDs of `BankRedemption` records accepted and persisted by the Hub.
    #[serde(default)]
    pub acked_bank_redemption_ids: Vec<String>,
    /// IDs of terminal maintenance jobs (`succeeded`/`failed`) persisted by the Hub.
    #[serde(default)]
    pub acked_maint_job_ids: Vec<String>,
    /// Optional Hub migration redirect URL. When set by the Hub admin, Spokes verify
    /// connectivity to the new Hub with their existing sync token and switch over automatically.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect_hub_url: Option<String>,
    /// Optional Omarchy Local AI host bundle synced to a Linux Spoke when a child enrolled on it is enabled.
    /// `None` clears any cached host key on Spokes.
    pub local_ai_host: Option<LocalAiHostBundle>,
    /// The Hub's own key (`sha256//<base64>`). A device that reaches the Hub over `http://` switches
    /// to an encrypted connection with exactly this key, and never goes back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub_pin: Option<String>,
    /// This laptop's own sync key, offered to a laptop still on the household key once its
    /// connection is encrypted. The laptop uses it from its next sync on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_sync_key: Option<String>,
    /// Which Hub is in charge. `None` until a Hub first moves or is restored from a backup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub_term: Option<SignedHubTerm>,
    /// Changes whenever a parent changes something. A laptop sends it to `/api/sync/wait`, which answers at the
    /// next change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<u64>,
}

/// The answer to `/api/sync/wait`. See `SyncHeartbeatResponse::changes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncWaitReply {
    pub changes: u64,
}

/// A Hub's term, signed with its own key. All three fields are base64.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedHubTerm {
    pub signed: String,
    /// The Hub's public key (SPKI, DER).
    pub key: String,
    pub sig: String,
}

/// The Hub key a device remembers, for one Hub address only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedHub {
    pub hub_url: String,
    pub pin: String,
}

impl TrustedHub {
    /// `None` unless `hub_url` is a plain `http://` address and `pin` is a SHA-256 key hash.
    pub fn new(hub_url: &str, pin: &str) -> Option<Self> {
        let hub_url = hub_url.trim().trim_end_matches('/');
        let hash = pin.strip_prefix("sha256//")?;
        let is_hash = hash.len() == 44
            && hash.ends_with('=')
            && hash[..43].bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'));
        (hub_url.starts_with("http://") && is_hash).then(|| Self { hub_url: hub_url.to_string(), pin: pin.to_string() })
    }

    /// The same Hub address, encrypted.
    pub fn https_url(&self) -> String {
        self.hub_url.replacen("http://", "https://", 1)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebFilterPolicy {
    pub enabled: bool,
    /// Filtered DNS server IPv4/IPv6 (e.g. 1.1.1.3 or local AdGuard Home IP).
    pub dns_server: Option<String>,
    /// Optional DNS-over-TLS / DNS-over-HTTPS hostname for mobile Spokes
    /// (e.g. `family.cloudflare-dns.com` for Android Private DNS or Apple managed DNS).
    pub dns_hostname: Option<String>,
    /// Enforce per-UID nftables DNS redirect + reject DoT (853) and disable browser DoH.
    #[serde(default = "default_true_flag")]
    pub block_doh_dot: bool,
    /// Opt-in system browser policies (SafeSearch, Incognito, URLBlocklist).
    #[serde(default)]
    pub apply_browser_policies: bool,
    #[serde(default = "default_true_flag")]
    pub force_safe_search: bool,
    #[serde(default = "default_true_flag")]
    pub disable_incognito: bool,
    #[serde(default)]
    pub disable_devtools: bool,
    #[serde(default)]
    pub blocked_domains: Vec<String>,
    #[serde(default)]
    pub allowed_domains: Vec<String>,
}

fn default_true_flag() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppRule {
    pub id: String,
    pub child_uid: u32,
    pub label: String,
    pub match_type: AppMatchType,
    pub match_value: String,
    pub action: AppAction,
    pub daily_limit_mins: Option<u32>,
    pub allowed_day_mask: Option<u8>,
    pub allowed_window: Option<TimeWindow>,
}

impl AppRule {
    pub fn in_fun_time(&self) -> bool {
        self.action == AppAction::Limit && self.daily_limit_mins.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppUsageDay {
    pub date: String,
    pub app_key: String,
    pub app_label: String,
    pub category: Option<String>,
    pub active_secs: u64,
    pub blocked_attempts: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledApp {
    pub label: String,
    pub match_type: AppMatchType,
    pub match_value: String,
    pub source: String,
    pub category: Option<String>,
    pub device_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppDecision {
    pub allowed: bool,
    pub remaining_secs: Option<u64>,
    pub warning_level: WarningLevel,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestableGame {
    pub app_key: String,
    pub label: String,
    pub source: String,
    pub allowed_now: bool,
    pub remaining_secs: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppLimitStatus {
    pub label: String,
    pub match_type: AppMatchType,
    pub match_value: String,
    pub action: AppAction,
    pub used_secs_today: u64,
    pub daily_limit_secs: Option<u64>,
    pub remaining_secs: Option<u64>,
    pub allowed_now: bool,
    pub reason: Option<String>,
    /// What is in Fun time, on its own entry only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteKey {
    pub id: String,
    pub label: String,
    pub public_key: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveRemoteSession {
    pub child_uid: u32,
    pub username: String,
    pub guardian_name: String,
    pub peer: Option<String>,
    pub started_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteChildAccess {
    pub username: String,
    pub display_name: String,
    pub enabled: bool,
    pub active_session: Option<ActiveRemoteSession>,
    /// The child's computers, the one they are using first. Tablets can't share their screen, so they are
    /// left out. `None` from Hubs that don't list them.
    pub computers: Option<Vec<RemoteComputer>>,
}

impl RemoteChildAccess {
    /// The computer a parent would see now, or why there is none.
    pub fn viewable(&self) -> Result<&RemoteComputer, String> {
        let name = &self.display_name;
        let Some(pc) = self.computers.iter().flatten().next() else {
            return Err(format!("{name} has no computer that can share its screen. Tablets can't."));
        };
        if !pc.in_use {
            return Err(format!("{name} isn't using a computer now."));
        }
        pc.problem.clone().map_or(Ok(pc), Err)
    }
}

/// Where Vesper's own screen service listens. A child's program can't take a port below 1024.
pub const REMOTE_SSH_PORT: u16 = 822;

/// Something a computer still needs before a parent can see a child's screen on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteNeed {
    GliffServer,
    /// OpenSSH isn't installed, or Vesper's screen service didn't start.
    Sshd,
    /// The computer's firewall keeps parents out, and it has no Tailscale to come in through.
    Firewall,
    /// Reported by a newer version.
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteComputer {
    pub device_name: String,
    pub host: Option<String>,
    pub online: bool,
    /// The child is using it now, with the screen unlocked.
    pub in_use: bool,
    /// Why a parent can't see a screen there, for them to read. `None` if it is ready.
    pub problem: Option<String>,
    /// The key that Vesper's screen service there proves itself with. `None` from versions that use the computer's
    /// own SSH, and until the service runs.
    #[serde(default)]
    pub host_key: Option<String>,
    /// It hasn't fetched the newest key or started its screen service yet, which takes until its next sync.
    #[serde(default)]
    pub getting_ready: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteStatus {
    pub gliff_server_installed: bool,
    pub gliff_client_installed: bool,
    pub sshd_active: bool,
    pub sshd_config_installed: bool,
    pub tailscale_host: Option<String>,
    pub keys: Vec<RemoteKey>,
    pub children: Vec<RemoteChildAccess>,
}

// --- Omarchy Local AI tailnet sharing (Option A: zero-SSH Hub-Spoke provisioning) ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LocalAiHarness {
    #[default]
    Auto,
    Pi,
    Omp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalAiModelInfo {
    pub recipe: String,
    pub name: String,
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub unit: String,
    pub ctx: Option<u32>,
    pub max_tokens: Option<u32>,
    #[serde(default)]
    pub input: Vec<String>,
}

/// Host sharing credentials & metadata stored in `vesperd`'s `0600` SQLite DB and synced
/// to authorized Spokes. Never serialized into Status, Event, or HTTP overview responses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalAiHostBundle {
    pub host: String,
    pub dns: String,
    pub key: String,
    pub revision: u64,
    #[serde(default)]
    pub models: Vec<LocalAiModelInfo>,
    pub updated_at: DateTime<Utc>,
}

/// Secret-free host metadata shown in Guardian Console and admin CLI status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalAiHostPublic {
    pub host: String,
    pub dns: String,
    pub revision: u64,
    #[serde(default)]
    pub models: Vec<LocalAiModelInfo>,
    pub updated_at: DateTime<Utc>,
}

/// Per-child Local AI sharing policy synced from Hub to Spokes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildLocalAiPolicy {
    pub enabled: bool,
    /// Empty means all shared text models on the published host; non-empty restricts to listed recipes.
    #[serde(default)]
    pub allowed_recipes: Vec<String>,
    #[serde(default)]
    pub preferred_harness: LocalAiHarness,
    /// Whether `omp` launches with `--auto-approve`. Defaults to `false`.
    #[serde(default)]
    pub omp_auto_approve: bool,
}

/// Secret-free summary exposed on `ChildStatus` for QML bar rendering and revision tracking.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalAiSummary {
    pub enabled: bool,
    pub host: Option<String>,
    pub dns: Option<String>,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub preferred_harness: LocalAiHarness,
    #[serde(default)]
    pub omp_auto_approve: bool,
    #[serde(default)]
    pub models: Vec<LocalAiModelInfo>,
}

/// Caller-scoped Local AI grant returned strictly by `Request::GetMyLocalAiGrant` over
/// local `/run/vesper/ctl.sock` (`SO_PEERCRED`) for user-session `vesperctl ai apply`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalAiGrant {
    pub host: String,
    pub dns: String,
    pub key: String,
    pub revision: u64,
    #[serde(default)]
    pub allowed_recipes: Vec<String>,
    #[serde(default)]
    pub models: Vec<LocalAiModelInfo>,
    #[serde(default)]
    pub preferred_harness: LocalAiHarness,
    #[serde(default)]
    pub omp_auto_approve: bool,
}

/// What a Linux Spoke found when its `vesperd` last asked the shared model for an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalAiCheckResult {
    Ok,
    /// Tailscale is not running on the laptop.
    NoTailscale,
    /// The host is off, or a Tailscale access rule blocks this laptop.
    Unreachable,
    /// The host answers but the model is not running.
    ModelOff,
    /// The host refuses the key.
    Refused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalAiCheck {
    pub result: LocalAiCheckResult,
    pub tailscale_ip: Option<Ipv4Addr>,
    pub checked_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalAiLaptop {
    pub device_name: String,
    pub online: bool,
    pub check: LocalAiCheck,
}

/// What the parent computer running the model last said about sharing it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalAiHostReport {
    pub host: String,
    pub tailscale_ip: Option<Ipv4Addr>,
    /// `None` when sharing works.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildLocalAiStatus {
    pub username: String,
    pub display_name: String,
    pub policy: ChildLocalAiPolicy,
    #[serde(default)]
    pub laptops: Vec<LocalAiLaptop>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalAiAdminStatus {
    pub omarchy_local_ai_installed: bool,
    pub tailscale_running: bool,
    pub tailscale_dns: Option<String>,
    pub host: Option<LocalAiHostPublic>,
    pub host_report: Option<LocalAiHostReport>,
    pub children: Vec<ChildLocalAiStatus>,
    /// Children given a Local AI key that still works, removed children included. A copy they saved
    /// works until the key is changed, even after their switch is off.
    #[serde(default)]
    pub key_holders: Vec<LocalAiKeyHolder>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalAiKeyHolder {
    pub username: String,
    pub display_name: String,
    /// The computer whose key it is.
    pub host: String,
}

// --- Remote system & app maintenance ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaintAction {
    CheckUpdates,
    SystemUpdate,
    InstallPackage,
    RemovePackage,
    Reboot,
    /// Fixed read-only health check. Send it only to devices where `supports_health_check` is true.
    HealthCheck,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageSource {
    System,
    Flatpak,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaintJobStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaintJob {
    pub id: String,
    pub device_id: String,
    pub device_name: String,
    pub action: MaintAction,
    pub source: Option<PackageSource>,
    pub package_name: Option<String>,
    pub requested_by: String,
    pub status: MaintJobStatus,
    pub exit_code: Option<i32>,
    pub summary: Option<String>,
    #[serde(default)]
    pub log_tail: String,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    /// Why a queued update waits. Worked out by the Hub when asked, never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits_for: Option<UpdateWait>,
}

/// An update waits until this blocked child may use the computer or signs out, but never longer than `until`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateWait {
    pub child: String,
    pub until: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceMaintStatus {
    pub device_id: String,
    pub device_name: String,
    #[serde(default)]
    pub is_local: bool,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub platform: DevicePlatform,
    pub distro: String,
    pub is_omarchy: bool,
    pub pkg_manager: String,
    pub has_flatpak: bool,
    pub pending_system_updates: u32,
    pub pending_flatpak_updates: u32,
    #[serde(default)]
    pub pending_packages_sample: Vec<String>,
    pub reboot_required: bool,
    pub last_checked_at: Option<DateTime<Utc>>,
    pub last_updated_at: Option<DateTime<Utc>>,
    pub active_job_id: Option<String>,
    /// The oldest tray version that children's trays there say they run. Only for showing to parents: a child can
    /// change their tray. `None` when no tray has said so lately.
    pub tray_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoUpdatePolicy {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_true_flag")]
    pub only_when_idle: bool,
    #[serde(default = "default_true_flag")]
    pub include_spokes: bool,
}

impl Default for AutoUpdatePolicy {
    fn default() -> Self {
        Self {
            enabled: false,
            only_when_idle: true,
            include_spokes: true,
        }
    }
}

/// Parses a `major.minor.patch` tuple (tolerating a leading `v` or trailing `-pkgrel`/`-pre`).
pub fn parse_semver_triple(raw: &str) -> Option<(u64, u64, u64)> {
    let cleaned = raw.trim().trim_start_matches('v').trim_start_matches('V');
    let core = cleaned.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    Some((major, minor, patch))
}

/// `raw` as its three numbers only, without anything else that was sent along.
pub fn plain_version(raw: &str) -> Option<String> {
    parse_semver_triple(raw).map(|(major, minor, patch)| format!("{major}.{minor}.{patch}"))
}

/// True when `candidate` is strictly newer than `current` by semantic version.
pub fn is_newer_semver(candidate: &str, current: &str) -> bool {
    match (parse_semver_triple(candidate), parse_semver_triple(current)) {
        (Some(c), Some(cur)) => c > cur,
        _ => false,
    }
}

/// How a parent updates a Hub that runs in Docker, in the folder with its `compose.yaml`. The container can't do it.
pub const DOCKER_UPDATE_COMMAND: &str = "docker compose pull && docker compose up -d --wait";

/// Returns true when a host is updated from outside (NixOS through its configuration, a Hub in Docker through
/// a new image), so `pacman`/`apt`/`dnf` remote update and package install jobs do not apply.
pub fn is_declarative_pkg_manager(pkg_manager: &str) -> bool {
    pkg_manager.eq_ignore_ascii_case("nixos") || is_docker_pkg_manager(pkg_manager)
}

pub fn is_docker_pkg_manager(pkg_manager: &str) -> bool {
    pkg_manager.eq_ignore_ascii_case("docker")
}

/// True when a machine can't update only Vesper yet. Releases up to 0.17.1 look for a `vesper`
/// package in apt or dnf, which doesn't exist; there, only a full system update brings a newer Vesper.
pub fn needs_system_update_for_vesper(pkg_manager: &str, device_version: &str) -> bool {
    matches!(pkg_manager, "apt" | "dnf") && !is_newer_semver(device_version, "0.17.1")
}

/// True when a laptop knows the `HealthCheck` job. Releases up to 0.18.3 can't parse it, and one
/// queued job would make them reject every sync from the Hub, including new limits.
pub fn supports_health_check(device_version: &str) -> bool {
    is_newer_semver(device_version, "0.18.3")
}

/// True when a device keeps the sync key a Hub sends it. Tablet apps up to 0.18.7 ignore it and keep
/// syncing with the key they were paired with.
pub fn keeps_offered_sync_key(platform: DevicePlatform, version: &str) -> bool {
    platform == DevicePlatform::Linux || is_newer_semver(version, "0.18.7")
}

/// True when a fleet machine's installed Vesper version is strictly behind the target version.
///
/// A machine already on (or ahead of) the latest release is never treated as behind merely
/// because its version differs from an older Hub.
pub fn is_device_version_behind(
    device_version: &str,
    is_hub: bool,
    hub_version: &str,
    latest_version: Option<&str>,
) -> bool {
    if latest_version.is_some_and(|lv| is_newer_semver(lv, device_version)) {
        return true;
    }
    !is_hub && is_newer_semver(hub_version, device_version)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutdatedDeviceInfo {
    pub device_id: String,
    pub device_name: String,
    pub current_version: String,
    #[serde(default)]
    pub is_hub: bool,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub platform: DevicePlatform,
    #[serde(default)]
    pub pkg_manager: String,
    #[serde(default)]
    pub declarative: bool,
    #[serde(default)]
    pub can_remote_update: bool,
    #[serde(default)]
    pub updating: bool,
}

/// Computes the list of Hub/Spoke fleet machines whose Vesper version is strictly behind.
pub fn build_outdated_devices(
    hub_version: &str,
    latest_version: Option<&str>,
    maint_devices: &[DeviceMaintStatus],
    sync_devices: &[DeviceRecord],
    local_is_hub: bool,
) -> Vec<OutdatedDeviceInfo> {
    let ver_by_id: std::collections::HashMap<&str, &str> = sync_devices
        .iter()
        .map(|d| (d.device_id.as_str(), d.version.as_str()))
        .collect();
    let mut out = Vec::new();
    for dev in maint_devices {
        let is_hub = dev.is_local && local_is_hub;
        let current_version = if dev.is_local {
            hub_version
        } else {
            ver_by_id.get(dev.device_id.as_str()).copied().unwrap_or("")
        };
        if !is_device_version_behind(current_version, is_hub, hub_version, latest_version) {
            continue;
        }
        let declarative =
            is_declarative_pkg_manager(&dev.pkg_manager) || dev.distro.eq_ignore_ascii_case("nixos");
        let can_remote_update = dev.online
            && dev.platform.is_linux()
            && !declarative
            && (dev.is_local || !needs_system_update_for_vesper(&dev.pkg_manager, current_version));
        out.push(OutdatedDeviceInfo {
            device_id: dev.device_id.clone(),
            device_name: dev.device_name.clone(),
            current_version: current_version.to_string(),
            is_hub,
            online: dev.online,
            platform: dev.platform,
            pkg_manager: dev.pkg_manager.clone(),
            declarative,
            can_remote_update,
            updating: dev.active_job_id.is_some(),
        });
    }
    out.sort_by(|a, b| {
        b.is_hub
            .cmp(&a.is_hub)
            .then_with(|| a.device_name.to_ascii_lowercase().cmp(&b.device_name.to_ascii_lowercase()))
    });
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VesperReleaseInfo {
    pub current_version: String,
    pub latest_version: Option<String>,
    #[serde(default)]
    pub update_available: bool,
    pub release_url: Option<String>,
    pub source: Option<String>,
    pub checked_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub auto_update: AutoUpdatePolicy,
    pub last_auto_attempted_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub_device_name: Option<String>,
    #[serde(default)]
    pub fleet_checked: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outdated_devices: Vec<OutdatedDeviceInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaintOverview {
    pub devices: Vec<DeviceMaintStatus>,
    pub jobs: Vec<MaintJob>,
    pub release: Option<VesperReleaseInfo>,
}

/// Where the Parent PIN box on a child's screen stands. All but the first are the end of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinEntryState {
    /// vesperd reads the PIN, and this many digits are in.
    Reading,
    /// A letter was typed, so the box has to read this PIN itself.
    Letter,
    Escape,
    /// Nobody typed for a while.
    Waited,
    /// vesperd can't read the PIN now, or no longer. Asking again later may work.
    Unavailable,
}

impl DeviceRecord {
    pub fn has_account(&self, username: &str) -> bool {
        self.local_users.iter().any(|u| u.username == username) || self.active_users.iter().chain(&self.admin_children).any(|u| u == username)
    }
}

/// A computer that a parent's lock or unlock is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockDevice {
    pub device_name: String,
    pub online: bool,
    /// It reported that the lock is on or, after an unlock, off.
    pub done: bool,
    /// Its version can report that.
    pub reports: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildStatus {
    pub child: ChildRecord,
    pub online: bool,
    pub session_locked: bool,
    pub idle: bool,
    pub access: AccessDecision,
    pub active_grants: Vec<Grant>,
    pub pending_requests: usize,
    #[serde(default)]
    pub app_usage_today: Vec<AppUsageDay>,
    #[serde(default)]
    pub remote_enabled: bool,
    pub active_remote_session: Option<ActiveRemoteSession>,
    pub active_device_name: Option<String>,
    pub active_ssh_host: Option<String>,
    pub focus_mode: Option<FocusModeState>,
    #[serde(default)]
    pub holiday_today: bool,
    #[serde(default)]
    pub time_bank_mins: u32,
    #[serde(default)]
    pub active_app_limits: Vec<AppLimitStatus>,
    #[serde(default)]
    pub active_web_rules_count: usize,
    #[serde(default)]
    pub requestable_games: Vec<RequestableGame>,
    #[serde(default)]
    pub request_eligibility: RequestEligibility,
    #[serde(default)]
    pub local_ai: LocalAiSummary,
    #[serde(default)]
    pub fun_time: FunTime,
    #[serde(default)]
    pub bedtime_logout: bool,
    #[serde(default)]
    pub bedtime_no_login: bool,
    /// The child's computers, while a parent's lock is set or one of them is still locked after an unlock.
    #[serde(default)]
    pub lock_devices: Vec<LockDevice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildBackupEntry {
    pub username: String,
    pub display_name: String,
    pub enabled: bool,
    pub schedules: Vec<DaySchedule>,
    pub app_rules: Vec<AppRule>,
    pub web_policy: WebFilterPolicy,
    #[serde(default)]
    pub web_rules: Vec<WebRule>,
    #[serde(default)]
    pub remote_enabled: bool,
    #[serde(default)]
    pub focus_windows: Vec<FocusWindow>,
    #[serde(default)]
    pub time_bank_mins: u32,
    #[serde(default)]
    pub fun_time: FunTime,
}

/// Portable, secret-free household configuration snapshot for backup & migration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigBackup {
    pub version: String,
    pub exported_at: DateTime<Utc>,
    #[serde(default)]
    pub co_guardians: Vec<String>,
    #[serde(default)]
    pub reward_presets: Vec<RewardPreset>,
    #[serde(default)]
    pub children: Vec<ChildBackupEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateAccount {
    pub username: String,
    pub uid: u32,
    pub display_name: String,
    /// An administrator on that computer. Never picked for a parent.
    #[serde(default)]
    pub admin: bool,
    /// OpenSSH refuses the account, so no parent can see its screen. Only a paired laptop says so, to its Hub.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub password_locked: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub account_expired: bool,
    /// Is in the group `input`, which makes nobody an administrator.
    #[serde(default)]
    pub input_group: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TailscaleInfo {
    pub installed: bool,
    pub running: bool,
    pub dns_name: Option<String>,
    pub login_name: Option<String>,
    pub serve_active: bool,
    pub serve_url: Option<String>,
    pub serve_port: Option<u16>,
    pub web_socket: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmarchyTheme {
    pub name: String,
    pub mode: String,
    pub bg: String,
    pub panel: String,
    pub panel2: String,
    pub surface: String,
    pub fg: String,
    pub mute: String,
    pub dim: String,
    pub o1: String,
    pub o2: String,
    pub o3: String,
    pub on_accent: String,
    pub ok: String,
    pub warn: String,
    pub danger: String,
    pub plan: String,
}

impl OmarchyTheme {
    pub fn spritehawk_default() -> Self {
        Self {
            name: "default".to_string(),
            mode: "dark".to_string(),
            bg: "#09080a".to_string(),
            panel: "#131113".to_string(),
            panel2: "#1a171a".to_string(),
            surface: "#161317".to_string(),
            fg: "#f5f0ea".to_string(),
            mute: "#aaa29b".to_string(),
            dim: "#7c746d".to_string(),
            o1: "#ffb020".to_string(),
            o2: "#ff5a1f".to_string(),
            o3: "#ff1f4b".to_string(),
            on_accent: "#1b0a05".to_string(),
            ok: "#3ee07a".to_string(),
            warn: "#ffb020".to_string(),
            danger: "#ff5c6c".to_string(),
            plan: "#8a7dff".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerRecord {
    pub username: String,
    pub uid: u32,
    pub display_name: String,
    pub tailscale_login: Option<String>,
    pub claimed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebAccessStatus {
    pub local_port: u16,
    pub local_url: String,
    pub lan_enabled: bool,
    #[serde(default)]
    pub lan_urls: Vec<String>,
    /// Why Home Wi-Fi doesn't work although it is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lan_problem: Option<LanProblem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LanProblem {
    /// This computer's firewall keeps home networks out.
    Firewall,
    /// Another program uses the port.
    PortInUse,
}

/// Whether a child's account can become root without being in the groups that make it a parent for Vesper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum RootAccess {
    None,
    Found { ways: Vec<String> },
    /// The check failed, so nobody may call the account safe.
    Unknown { why: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupStatus {
    pub owner: Option<OwnerRecord>,
    pub current_user: Option<String>,
    pub pin_configured: bool,
    pub child_count: usize,
    pub tailscale: TailscaleInfo,
    #[serde(default)]
    pub web_access: WebAccessStatus,
    pub candidate_accounts: Vec<CandidateAccount>,
    pub dry_run: bool,
    #[serde(default)]
    pub co_guardians: Vec<String>,
    #[serde(default)]
    pub pam: PamStatus,
    #[serde(default)]
    pub reward_presets: Vec<RewardPreset>,
    pub pair_code: Option<SpokePairCodeInfo>,
    /// Why this computer can't tell which of its children are signed in. Without that, time limits may not work here.
    pub sessions_error: Option<String>,
    /// On a child's computer that is paired with a Hub.
    pub hub_answer: Option<HubAnswer>,
}

/// What a child's computer last heard from its Hub.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HubAnswer {
    /// Nothing yet, since Vesper started or was paired.
    Waiting,
    Accepted,
    /// No answer, or a refusal that can have other reasons than a parent removing this computer.
    Failed,
    /// A parent removed this computer. Only the Hub it is paired with can say so.
    Removed,
}

/// A computer that wants to sign in as a parent, asking `POST /api/sign-in/start`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignInStart {
    pub commitment: String,
    /// Shown to the parent, such as "robin-desktop (robin)".
    pub computer: String,
    pub username: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignInStarted {
    pub request_id: String,
    pub hub_nonce: String,
}

/// Sent to `/api/sign-in/confirm` once, then to `/api/sign-in/poll` until a parent decides.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignInProof {
    pub request_id: String,
    pub nonce: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SignInPoll {
    Waiting,
    Refused,
    Approved { token: String },
}

/// How far a new computer is in taking over from the old Hub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum HubMove {
    /// Fetching the old Hub's data and checking it.
    Copying,
    /// The old Hub is asked to step down. From here on only its answer decides.
    Asking,
    Done,
    /// The old Hub is still in charge, and nothing was kept here.
    Failed { message: String },
}

/// Where a Hub moved to, as the old one tells devices.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HubMovedTo {
    pub lan_url: String,
    pub tailscale_url: String,
    pub term: SignedHubTerm,
}

/// A sign-in waiting for a parent, as the console shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingSignIn {
    pub request_id: String,
    pub computer: String,
    pub address: String,
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuardianTokenRecord {
    pub id: String,
    pub label: String,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

/// A laptop's or tablet's own sync key, as the Hub records it. The key itself is never stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceKeyRecord {
    pub id: String,
    /// `None` until the key's first sync, for keys printed for a manual install.
    pub device_id: Option<String>,
    pub device_name: String,
    /// Usernames of the children this device enforces; it receives only their rules.
    pub children: Vec<String>,
    pub created_at: DateTime<Utc>,
    /// When the device first synced with this key. Until then it may still use the shared key.
    pub confirmed_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    /// Set for a printed key, which must be used before then. Its first sync replaces it.
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginDecision {
    pub managed: bool,
    pub allowed: bool,
    pub message: Option<String>,
    pub reason: Option<LockReason>,
}

/// Client -> Daemon request enum (newline-delimited JSON).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    /// Health check (allowed for all local users).
    Ping,

    /// Query own status (child) or specific/all children (admin).
    GetStatus { username: Option<String> },

    /// PAM login check (root only).
    CheckLogin { username: String },

    /// Subscribe to real-time event stream (scoped to caller's UID unless admin).
    SubscribeEvents,

    /// Child submits a request for extra time or downtime bypass.
    SubmitRequest {
        kind: RequestKind,
        target: Option<String>,
        requested_mins: u32,
        note: Option<String>,
    },

    /// Child-side overlay (or admin testing locally) submits parent PIN for a narrow local time grant.
    VerifyPinUnlock {
        pin: String,
        grant_mins: u32,
        username: Option<String>,
        target: Option<String>,
    },
    /// The PIN box in a child's tray opened. vesperd reads the PIN itself and answers until the box closes.
    EnterPin {
        grant_mins: u32,
        target: Option<String>,
    },

    // --- Admin-only operations ---
    AddChild {
        username: String,
        uid: Option<u32>,
        display_name: Option<String>,
    },
    RemoveChild {
        username: String,
    },
    ListChildren,
    SetSchedule {
        username: String,
        schedules: Vec<DaySchedule>,
    },
    GetSchedule {
        username: String,
    },
    GrantTime {
        username: String,
        kind: GrantKind,
        minutes: u32,
        target: Option<String>,
        reason: Option<String>,
    },
    LockChild {
        username: String,
        /// Duration in minutes; `None` locks until manually unlocked.
        minutes: Option<u32>,
    },
    UnlockChild {
        username: String,
    },
    ListRequests {
        include_resolved: bool,
    },
    ResolveRequest {
        request_id: String,
        approve: bool,
        override_mins: Option<u32>,
    },
    /// Once an owner or a PIN is set, only the owner may change either. See `confirm_owner` in vesperd.
    SetParentPin {
        pin: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current_pin: Option<String>,
    },
    GetReport {
        username: String,
        days: u32,
    },
    GetAudit {
        limit: u32,
    },
    AddAppRule {
        username: String,
        label: String,
        match_type: AppMatchType,
        match_value: String,
        action: AppAction,
        daily_limit_mins: Option<u32>,
        allowed_day_mask: Option<u8>,
        allowed_window: Option<TimeWindow>,
    },
    RemoveAppRule {
        rule_id: String,
    },
    ListAppRules {
        username: String,
    },
    GetAppUsage {
        username: String,
        days: u32,
    },
    DiscoverApps,
    GetWebPolicy {
        username: String,
    },
    SetWebPolicy {
        username: String,
        policy: WebFilterPolicy,
    },
    ListWebRules {
        username: String,
    },
    UpsertWebRule {
        username: String,
        domain: String,
        action: WebRuleAction,
        daily_limit_mins: Option<u32>,
        pause_mins: Option<u32>,
    },
    RemoveWebRule {
        rule_id: String,
    },
    SetBedtimeLogout {
        username: String,
        enabled: bool,
    },
    SetBedtimeNoLogin {
        username: String,
        enabled: bool,
    },
    SetFunTime {
        username: String,
        fun_time: FunTime,
    },
    GetWebActivity {
        username: String,
        days: u32,
    },
    SyncStatus,
    /// Checks now whether a child's account on this computer can become root.
    CheckRootAccess,
    GetSetupStatus,
    ConfigureTailscale {
        https_port: u16,
        disable: bool,
    },
    ClaimOwner {
        display_name: Option<String>,
        tailscale_login: Option<String>,
        pin: Option<String>,
        enable_tailscale: bool,
        https_port: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current_pin: Option<String>,
    },

    /// An administrator on a new computer takes over from the old Hub, once a parent allowed it there.
    /// Only the control socket on that computer takes it.
    ReceiveHub {
        hub_url: String,
        /// `None` over Tailscale.
        hub_key: Option<String>,
        proof: SignInProof,
    },
    /// How far `ReceiveHub` is.
    GetHubMove,

    // --- Remote Gliff screen assist ---
    /// Admin queries Gliff remote screen assist readiness, keys, and per-child state.
    GetRemoteStatus,
    /// Admin registers a Guardian SSH public key for Gliff remote screen assist.
    AddRemoteKey {
        label: String,
        public_key: String,
    },
    /// Admin removes a registered Guardian SSH public key.
    RemoveRemoteKey {
        key_id: String,
    },
    /// Admin enables or disables Gliff remote screen assist for a child account.
    SetChildRemote {
        username: String,
        enabled: bool,
    },
    /// Forced-command helper (`vesper-remote-gliff`, running as the child's UID) validates policy and announces session start.
    RemoteSessionStart {
        guardian_name: String,
        peer: Option<String>,
    },
    /// Forced-command helper (`vesper-remote-gliff`) announces session end.
    RemoteSessionEnd {
        guardian_name: String,
        peer: Option<String>,
    },

    // --- Remote system & app maintenance ---
    /// Admin queries maintenance status across this host and any synced spokes.
    GetMaintStatus,
    /// Admin queues a system update, package install/remove, update check, or reboot on a device.
    RunMaintJob {
        device_id: Option<String>,
        action: MaintAction,
        source: Option<PackageSource>,
        package_name: Option<String>,
    },
    /// Admin sends an update that waits for a blocked child to sign out, without waiting any longer.
    SendMaintJobNow {
        job_id: String,
    },
    /// Admin fetches full status and latest log tail for a maintenance job.
    GetMaintJobLog {
        job_id: String,
    },

    // --- Local / LAN web console & Spoke pairing ---
    /// Admin mints a single-use 30s ticket to open the local Guardian Console without a password prompt.
    IssueWebTicket,
    /// Admin enables or disables Home Wi-Fi (LAN) TCP access for the Guardian Console.
    SetLanWeb {
        enabled: bool,
        port: Option<u16>,
    },
    /// Admin prepares this machine as a Sync Hub and returns details for a setup command, with a
    /// key for one new computer that enforces `kids`. The key must be used within a day.
    PrepareHubPairing {
        #[serde(default)]
        device_name: Option<String>,
        #[serde(default)]
        kids: Vec<String>,
    },
    /// Admin removes/unpairs a Spoke device record from the Hub.
    RemoveSyncDevice {
        device_id: String,
    },
    /// Admin lets a device with its own key fully manage a child it reports.
    ConfirmDeviceChild {
        device_id: String,
        username: String,
    },
    /// Admin rotates the Hub sync token (invalidating previous tokens) and returns fresh pairing info.
    RotateSyncToken,

    // --- Everyday family controls (Pause All, Focus Mode, Co-Guardians, Reward Presets) ---
    /// Admin locks all managed children at once (e.g. Dinner / Family Time).
    LockAllChildren {
        minutes: Option<u32>,
        reason: Option<String>,
    },
    /// Admin resumes (unlocks) all manually locked children at once.
    UnlockAllChildren,
    /// Admin starts (`minutes: Some(m)`) or ends (`minutes: None`) Homework / Focus Mode for a child.
    SetFocusMode {
        username: String,
        minutes: Option<u32>,
        #[serde(default)]
        pause_budget: bool,
        reason: Option<String>,
    },
    /// Admin adds a secondary Tailscale Co-Guardian login (e.g. Mom / Dad).
    AddCoGuardian {
        login: String,
    },
    /// Admin removes a secondary Tailscale Co-Guardian login.
    RemoveCoGuardian {
        login: String,
    },
    /// Admin saves custom quick-grant reward presets (e.g. Chores +30m, Reading +30m).
    SetRewardPresets {
        presets: Vec<RewardPreset>,
    },
    /// Admin toggles "No School Today" (uses weekend schedule for today only) for one child or all children.
    SetHolidayToday {
        username: Option<String>,
        enabled: bool,
    },
    /// Admin exports a portable, secret-free JSON snapshot of household rules and settings.
    ExportConfig,
    /// Admin imports a previously exported household configuration backup.
    ImportConfig {
        backup: Box<ConfigBackup>,
    },

    // --- Auto-discovery & 6-digit code Spoke pairing ---
    /// Admin inspects (or refreshes) this unclaimed machine's 6-digit pairing code.
    GetPairCode {
        #[serde(default)]
        refresh: bool,
    },
    /// Admin tells an unclaimed machine to announce itself to a specific Hub URL (fallback when LAN UDP/Tailscale discovery isn't available).
    JoinHubManual {
        hub_url: String,
    },
    /// Admin lists unclaimed Vesper computers discovered on Home Wi-Fi or Tailscale.
    ListUnclaimedDevices,
    /// Admin sends a pairing challenge so the target unclaimed computer generates & shows a fresh 6-digit code on screen.
    ChallengeUnclaimedDevice {
        device_id: String,
        device_name: Option<String>,
        #[serde(default)]
        kids: Vec<String>,
        #[serde(default)]
        prefer_lan: bool,
        /// Only changes the choice of children in a claim that is under way. The code stays the same, and with no
        /// children nobody is connected.
        #[serde(default)]
        keep_code: bool,
        /// A parent chose `kids`, also when it is empty. Without this, an empty list means no choice yet, as from an
        /// older parent page.
        #[serde(default)]
        kids_chosen: bool,
    },
    /// Admin on an unclaimed kid's PC directly accepts an active Hub pairing request (dual approval).
    AcceptPairingChallenge,
    /// Admin on an unclaimed kid's PC declines an active Hub pairing request.
    RejectPairingChallenge,
    /// Admin confirms pairing an unclaimed computer by entering the 6-digit code displayed on it.
    ApproveUnclaimedDevice {
        device_id: String,
        code: String,
        device_name: Option<String>,
        #[serde(default)]
        kids: Vec<String>,
        #[serde(default)]
        prefer_lan: bool,
    },

    // --- v0.8.0: Scheduled Focus Windows, Earned Time Bank, and Fleet Update All ---
    ListFocusWindows {
        username: String,
    },
    AddFocusWindow {
        username: String,
        label: String,
        day_mask: u8,
        window: TimeWindow,
        #[serde(default = "default_true_flag")]
        pause_budget: bool,
    },
    RemoveFocusWindow {
        window_id: String,
    },
    /// Admin awards or adjusts a child's earned time-bank balance (minutes).
    AdjustTimeBank {
        username: String,
        delta_mins: i32,
        reason: Option<String>,
    },
    /// Child (for themselves via SO_PEERCRED) or admin redeems banked minutes into screen time today.
    RedeemTimeBank {
        minutes: u32,
        username: Option<String>,
    },
    /// Admin queues system updates across all online machines (or only outdated/pending ones).
    UpdateAllDevices {
        #[serde(default)]
        only_outdated: bool,
    },
    /// Admin configures safe opt-in auto-updates when a new signed Vesper release is published.
    SetAutoUpdate {
        enabled: bool,
        #[serde(default = "default_true_flag")]
        only_when_idle: bool,
        #[serde(default = "default_true_flag")]
        include_spokes: bool,
    },
    /// Admin triggers an immediate read-only upstream Vesper release check.
    CheckVesperRelease,
    /// Admin unpairs a dynamically paired Spoke machine back to unclaimed (or standalone) mode.
    UnpairSpoke {
        #[serde(default)]
        keep_children: bool,
    },
    /// Admin mints a revocable per-device Guardian API token (used by remote parent desktops/CLIs).
    CreateGuardianToken {
        label: String,
    },
    /// Admin lists active revocable Guardian API tokens (metadata only; secrets are never returned).
    ListGuardianTokens,
    /// Admin revokes a Guardian API token by ID.
    RevokeGuardianToken {
        token_id: String,
    },
    /// Admin allows or refuses a computer that asked to sign in as a parent, after comparing the code on both screens.
    ResolveSignIn {
        request_id: String,
        approve: bool,
    },
    /// Hub admin sets or clears a migration redirect URL sent to connected Spokes.
    SetSpokeRedirect {
        new_hub_url: Option<String>,
    },
    /// Spoke admin updates the Hub URL without unpairing or clearing children/sync token.
    SetSpokeHubUrl {
        hub_url: String,
    },
    /// Admin publishes the parent host's Omarchy Local AI share bundle (from `vesperctl ai publish`).
    PublishLocalAiHost {
        host: String,
        dns: String,
        key: String,
        #[serde(default)]
        models: Vec<LocalAiModelInfo>,
    },
    /// The parent computer running the model says whether sharing it works.
    ReportLocalAiHost {
        report: LocalAiHostReport,
    },
    /// Admin stops sharing: clears the published host (triggers Spoke key wipe) and turns every child off.
    ClearLocalAiHost,
    /// Admin updates a child's Local AI sharing policy.
    SetChildLocalAi {
        username: String,
        policy: ChildLocalAiPolicy,
    },
    /// Admin queries secret-free Local AI sharing status for Guardian Console and CLI.
    GetLocalAiAdminStatus,
    /// Local user-session query (SO_PEERCRED) returning the calling child's authorized Local AI grant.
    GetMyLocalAiGrant,
    /// The tray says Vesper's lock screen is showing for the calling child now.
    LockScreenShown,
    /// The tray says why it can't confirm that its lock screen is showing. Shown to parents and never used for limits.
    LockScreenWaiting { reason: LockScreenProblem },
    /// The tray says which version of it is running, which an update doesn't change until the desktop shell restarts.
    TrayRunning { version: String },
}

/// Why a tray can't confirm that its lock screen is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockScreenProblem {
    Away,
    NotDrawn,
    NoKeyboard,
    NoPointer,
    NoAnswer,
}

/// Daemon -> Client response enum.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Ok { data: ResponseData },
    Error { code: ErrorCode, message: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
pub enum ResponseData {
    Pong {
        version: String,
        uptime_secs: u64,
    },
    Status {
        managed: bool,
        #[serde(default)]
        is_admin: bool,
        #[serde(default)]
        caller_is_child: bool,
        daemon_version: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_version: Option<String>,
        #[serde(default)]
        remote_hub: bool,
        /// The computer this Hub moved to. Only parents hear it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        moved_to: Option<String>,
        children: Vec<ChildStatus>,
        #[serde(default)]
        pending_requests: Vec<TimeRequest>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        release: Option<Box<VesperReleaseInfo>>,
        #[serde(default)]
        local_ai_published: bool,
        /// A child has Local AI turned on, so the parent computer with the model should share it.
        #[serde(default)]
        local_ai_wanted: bool,
        /// This computer is a Hub that phones can open, or its Hub answered last time, so a parent's phone can approve a request.
        #[serde(default)]
        phone_can_approve: bool,
        /// vesperd reads the Parent PIN from the keyboard when a child's tray asks with `EnterPin`. An older one can't.
        #[serde(default)]
        reads_pin: bool,
    },
    Login(LoginDecision),
    Subscribed,
    LockScreenNoted,
    Child(ChildRecord),
    Children {
        children: Vec<ChildRecord>,
    },
    Removed {
        username: String,
    },
    Schedules {
        username: String,
        schedules: Vec<DaySchedule>,
    },
    Grant(Grant),
    Request(TimeRequest),
    Requests {
        requests: Vec<TimeRequest>,
    },
    PinUpdated,
    PinEntry {
        state: PinEntryState,
        digits: u32,
    },
    PinUnlocked {
        grant: Grant,
    },
    Report(UsageReport),
    Audit {
        entries: Vec<AuditEntry>,
    },
    AppRule(AppRule),
    AppRules {
        username: String,
        rules: Vec<AppRule>,
    },
    AppRuleRemoved {
        rule_id: String,
    },
    AppUsage {
        username: String,
        days: Vec<AppUsageDay>,
    },
    InstalledApps {
        apps: Vec<InstalledApp>,
    },
    WebPolicy {
        username: String,
        policy: WebFilterPolicy,
    },
    WebRule(WebRule),
    WebRules {
        username: String,
        rules: Vec<WebRule>,
    },
    WebRuleRemoved {
        rule_id: String,
    },
    WebActivity {
        username: String,
        domains: Vec<WebDomainUsageDay>,
        visits: Vec<WebVisitRecord>,
        rules: Vec<WebRule>,
    },
    SyncStatus {
        role: SyncRole,
        device_id: String,
        device_name: String,
        hub_url: Option<String>,
        devices: Vec<DeviceRecord>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        redirect_hub_url: Option<String>,
    },
    RootAccess {
        children: BTreeMap<String, RootAccess>,
    },
    SetupStatus(Box<SetupStatus>),
    RemoteStatus(Box<RemoteStatus>),
    RemoteKey(RemoteKey),
    RemoteKeyRemoved {
        key_id: String,
    },
    RemoteChildUpdated {
        username: String,
        enabled: bool,
    },
    RemoteSessionRecorded {
        active: bool,
        guardian_name: String,
    },
    MaintStatus(Box<MaintOverview>),
    MaintJob(Box<MaintJob>),
    WebTicket {
        ticket: String,
        url: String,
    },
    HubPairing {
        hub_url: Option<String>,
        lan_hub_url: Option<String>,
        sync_token: String,
    },
    SyncDeviceRemoved {
        device_id: String,
    },
    DeviceChildConfirmed {
        device_id: String,
        username: String,
    },
    FamilyLockUpdated {
        locked: bool,
        count: usize,
    },
    FocusModeUpdated {
        username: String,
        focus: FocusModeState,
    },
    CoGuardiansUpdated {
        co_guardians: Vec<String>,
    },
    RewardPresetsUpdated {
        presets: Vec<RewardPreset>,
    },
    HolidayUpdated {
        enabled: bool,
        count: usize,
    },
    ConfigExport(Box<ConfigBackup>),
    ConfigImported {
        children_updated: usize,
        children_skipped: usize,
    },
    PairCode(SpokePairCodeInfo),
    UnclaimedDevices {
        devices: Vec<UnclaimedDevice>,
    },
    PairingChallenged {
        device_id: String,
    },
    PairingAccepted {
        hub_name: String,
    },
    PairingRejected,
    PairingApproved {
        device_id: String,
        device_name: String,
    },
    FocusWindow(FocusWindow),
    FocusWindows {
        username: String,
        windows: Vec<FocusWindow>,
    },
    FocusWindowRemoved {
        window_id: String,
    },
    TimeBank {
        username: String,
        balance_mins: u32,
        grant: Option<Grant>,
    },
    MaintBatch {
        jobs: Vec<MaintJob>,
    },
    ReleaseInfo(Box<VesperReleaseInfo>),
    SpokeUnpaired {
        children_cleared: usize,
    },
    HubMove(HubMove),
    GuardianTokenCreated {
        token: String,
        record: GuardianTokenRecord,
    },
    GuardianTokens {
        tokens: Vec<GuardianTokenRecord>,
    },
    GuardianTokenRevoked {
        token_id: String,
    },
    SignInResolved {
        computer: String,
        approved: bool,
    },
    SpokeRedirectUpdated {
        redirect_hub_url: Option<String>,
    },
    SpokeHubUrlUpdated {
        hub_url: String,
    },
    LocalAiAdminStatus(Box<LocalAiAdminStatus>),
    LocalAiChildUpdated {
        username: String,
        policy: ChildLocalAiPolicy,
    },
    LocalAiGrant(Box<Option<LocalAiGrant>>),
}

/// Daemon -> Subscribed clients real-time event frame.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    StatusChanged {
        child_uid: u32,
        username: String,
        access: AccessDecision,
    },
    Warning {
        child_uid: u32,
        username: String,
        level: WarningLevel,
        remaining_secs: u64,
        message: String,
    },
    LockOverlay {
        child_uid: u32,
        username: String,
        reason: LockReason,
        grace_secs: u64,
        /// The child is logged out when the grace time ends, instead of locked.
        #[serde(default)]
        logs_out: bool,
        message: String,
    },
    RequestCreated {
        request: TimeRequest,
    },
    RequestResolved {
        request: TimeRequest,
    },
    SecurityAlert {
        child_uid: Option<u32>,
        severity: AuditSeverity,
        action: String,
        message: String,
    },
    AppWarning {
        child_uid: u32,
        username: String,
        app_key: String,
        app_label: String,
        level: WarningLevel,
        remaining_secs: u64,
        message: String,
    },
    AppBlocked {
        child_uid: u32,
        username: String,
        app_key: String,
        app_label: String,
        reason: String,
        message: String,
    },
    ThemeChanged {
        theme: Box<OmarchyTheme>,
    },
    RemoteSessionChanged {
        child_uid: u32,
        username: String,
        active: bool,
        guardian_name: String,
        peer: Option<String>,
    },
    MaintJobUpdated {
        job: Box<MaintJob>,
    },
    UnclaimedDevicesChanged {
        count: usize,
    },
    SignInsChanged {
        /// A computer now waiting for a parent. `None` when one was decided on or finished signing in.
        computer: Option<String>,
    },
    PairCodeRequested {
        code: String,
        hub_name: String,
        expires_in_secs: u64,
    },
    ReleaseChecked {
        latest_version: Option<String>,
        update_available: bool,
    },
    LocalAiChanged {
        child_uid: Option<u32>,
        username: Option<String>,
        revision: u64,
    },
}

impl Response {
    pub fn ok(data: ResponseData) -> Self {
        Self::Ok { data }
    }

    pub fn err(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::Error {
            code,
            message: message.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn response_variants_roundtrip_without_tag_collisions() {
        let now = Utc::now();
        let grant = Grant {
            id: "g1".to_string(),
            child_uid: 1001,
            kind: GrantKind::DowntimeBypass,
            target: None,
            delta_mins: 30,
            expires_at: now,
            granted_by: "parent".to_string(),
            reason: Some("homework".to_string()),
            created_at: now,
        };
        let req = TimeRequest {
            id: "r1".to_string(),
            child_uid: 1001,
            username: "leo".to_string(),
            kind: RequestKind::MoreTime,
            target: None,
            requested_mins: 15,
            note: Some("almost done".to_string()),
            status: RequestStatus::Pending,
            created_at: now,
            resolved_at: None,
            resolved_by: None,
        };

        let samples = vec![
            Response::ok(ResponseData::Grant(grant.clone())),
            Response::ok(ResponseData::Request(req.clone())),
            Response::ok(ResponseData::PinUnlocked { grant }),
            Response::ok(ResponseData::PinUpdated),
            Response::err(ErrorCode::Forbidden, "denied"),
        ];

        for sample in samples {
            let json = serde_json::to_string(&sample).expect("serialize");
            let parsed: Response = serde_json::from_str(&json).expect("deserialize");
            let json2 = serde_json::to_string(&parsed).expect("re-serialize");
            assert_eq!(json, json2);
        }

        // Legacy wire payloads without pin_unlocks / acked_pin_unlock_ids / target must still deserialize.
        let legacy_pin: Request = serde_json::from_str(
            r#"{"cmd":"verify_pin_unlock","pin":"1234","grant_mins":30}"#,
        )
        .expect("legacy verify_pin_unlock");
        assert!(matches!(
            legacy_pin,
            Request::VerifyPinUnlock { grant_mins: 30, username: None, target: None, .. }
        ));
        let legacy_hb: SyncHeartbeatRequest = serde_json::from_str(
            r#"{"device_id":"kid-pc","device_name":"Kid PC","version":"0.12.1","usage_today":[]}"#,
        )
        .expect("legacy heartbeat request");
        assert!(legacy_hb.pin_unlocks.is_empty());
        let legacy_resp: SyncHeartbeatResponse = serde_json::from_str(
            r#"{"hub_time":"2026-12-11T12:00:00Z","parent_pin_hash":null,"children":[]}"#,
        )
        .expect("legacy heartbeat response");
        assert!(legacy_resp.acked_pin_unlock_ids.is_empty());
        assert!(legacy_resp.resolved_requests.is_empty());
        assert!(legacy_resp.acked_bank_redemption_ids.is_empty());
        assert!(legacy_resp.acked_maint_job_ids.is_empty());

        let legacy_child_status: ChildStatus = serde_json::from_str(
            r#"{"child":{"uid":1001,"username":"alex","display_name":"Alex","enabled":true,"manual_lock_until":null,"created_at":"2026-12-11T12:00:00Z"},"online":true,"session_locked":false,"idle":false,"access":{"allowed":true,"active_secs_today":600,"daily_limit_secs":null,"bonus_secs_today":0,"remaining_secs":3600,"lock_reason":null,"next_allowed":null,"warning_level":"none","limited_by_window":true,"window_ends_at":"20:30"},"active_grants":[],"pending_requests":0}"#,
        )
        .expect("legacy child status without active_app_limits");
        assert!(legacy_child_status.active_app_limits.is_empty());
        assert_eq!(legacy_child_status.active_web_rules_count, 0);
        assert_eq!(legacy_child_status.access.daily_limit_secs, None);
        assert!(legacy_child_status.request_eligibility.allowed);
        assert_eq!(legacy_child_status.request_eligibility.reason, None);
        assert_eq!(legacy_child_status.request_eligibility.wait_secs, 0);
    }
}
