use chrono::{DateTime, Datelike, Duration as ChronoDuration, Local, TimeZone, Utc};
use rand_core::{OsRng, RngCore};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::sync::{Notify, broadcast, watch};
use tracing::{info, warn};
use vesper_common::auth::{
    PeerIdentity, authorize, hash_pin, home_dir_for_uid, uid_for_username, username_for_uid, username_is_admin, verify_pin,
};
use vesper_common::db::{DbError, NewAppRule, NewGrant, SETTING_DEVICE_ID, Store};
use vesper_common::policy::{
    active_focus_window, clamp_tick_delta, effective_window_remaining_secs,
    evaluate_access_with_holiday, evaluate_app_rule_at, evaluate_request_eligibility,
    fun_time_rule, grant_target_matches_app, schedule_for_weekday, website_limit_rule, window_end_utc,
};
use vesper_common::protocol::{
    HubAnswer, HubMove, SignedHubTerm,
    ActiveRemoteSession, AppAction, AppDecision, AppLimitStatus, AppMatchType, AppRule,
    ApprovedRequestCooldown, AuditSeverity, AutoUpdatePolicy, BankRedemption, CandidateAccount, ChildBackupEntry,
    ChildLocalAiPolicy, ChildLocalAiStatus, ChildRecord, ChildStatus, ConfigBackup,
    DeviceMaintStatus, DevicePlatform, DeviceRecord, ErrorCode, Event, FUN_TIME, FUN_TIME_KEY, FocusModeState, FunTime, Grant, GrantKind,
    InstalledApp, LocalAiAdminStatus, LocalAiCheck, LocalAiHostReport, LocalAiLaptop, LocalAiModelInfo, LockDevice, LockReason, LoginDecision, MaintAction, LockScreenProblem,
    MaintJob, MaintJobStatus, MaintOverview, OmarchyTheme, OwnerRecord, PackageSource,
    RemoteChildAccess, RemoteComputer, RemoteStatus, Request, RequestEligibility, RequestKind, RequestableGame, PinEntryState,
    PendingSignIn, Response, ResponseData, RewardPreset, SetupStatus, SignInPoll, SignInProof, SignInStart, SignInStarted, SpokePairCodeInfo, SpokePinUnlock, SyncRole,
    TimeRequest, TimeWindow, TrustedHub, UnclaimedDevice, UpdateWait, VesperReleaseInfo, WarningLevel, WebAccessStatus, LanProblem,
    WebFilterPolicy, WebRule, WebRuleAction, build_outdated_devices, is_device_version_behind,
};
use vesper_common::{DEFAULT_WEB_SOCKET, MAX_GRANT_MINUTES, MAX_TEXT_LEN};

use crate::apps::{
    InstalledAppIndex, InstalledCatalog, LEGACY_INFRA_APP_KEYS, ONE_TIME_STALE_APP_KEYS, ProcessProvider, ProcfsProvider, RunningApp,
    STALE_APP_PRUNE_SETTING_KEY, canonical_installed_app_key, discover_installed_catalog,
    is_game_launcher, is_generic_game_store, is_steam_client, matching_rules,
    is_trackable_user_app_with_index,
};
use crate::login_gate;
use crate::local_ai::{
    build_child_grant, build_child_summary, omarchy_local_ai_installed, sanitize_label, sanitize_models,
    to_public_host, validate_child_policy, validate_dns, validate_host, validate_host_key,
};
use crate::maint::{
    DEFAULT_MAINT_DIR, VESPER_PACKAGE, describe_job_action, fetch_latest_vesper_release,
    DOCKER_UPDATE_COMMAND, is_declarative_pkg_manager, is_docker_pkg_manager, is_newer_semver, needs_system_update_for_vesper, parse_semver_triple, plain_version, poll_local_maint_jobs, probe_local_maint_status, supports_health_check,
    read_log_tail, updates_vesper, validate_package_name,
};
use crate::notify::{NotificationConfig, validate_notification_config};
use crate::openpages::{Look, Seen};
use crate::hub_move::Stopped;
use crate::idle_lock::{self, IdleLock, Places};
use crate::pin_entry::{self, Desktop, Kernel, Keyboards, Turns, session_active};
use crate::sign_in::{Polled, SignIns};
use crate::pair::{
    ChallengeOptions, HubPairingRegistry, LocalPairDecision, LocalPairSession, PairAnnounceBody,
    PairLocalDecisionBody, PairPollResponse, PairingGrantPayload, format_pair_code,
};
use crate::remote::{
    DEFAULT_REMOTE_KEYS_DIR, can_start_view, end_views, expired_account_problem, locked_password_problem, probe_remote_environment, refused_account, remote_gliff_helper, remote_problem,
    sync_authorized_keys_dir, validate_guardian_label, validate_ssh_public_key,
};
use crate::sessions::{SessionInfo, SessionProvider, desktop_shell_session, started_by_desktop_shell};
use crate::setup::{
    configure_tailscale_serve, discover_candidate_accounts, probe_pam_status, probe_tailscale,
};
use crate::tls::HubTls;
use crate::sync::SyncConfig;
use crate::theme::load_active_omarchy_theme;
use crate::webfilter::{apply_web_policies, blocks, domain_in, normalize_rule_domain, sync_firefox_live, validate_web_policy};

const SETTING_PARENT_PIN_HASH: &str = "parent_pin_hash";
/// The hash of the last PIN that was seen to have only digits. It says nothing about a PIN with another hash.
pub(crate) const SETTING_DIGITS_PIN_HASH: &str = "digits_pin_hash";
const SETTING_LOCAL_AI_HOST_REPORT: &str = "local_ai_host_report";
const SETTING_NOTIFICATIONS: &str = "notification_config";
const SETTING_OWNER_RECORD: &str = "owner_record";
/// A tray that has been silent for longer isn't running, or its child signed out.
const TRAY_REPORT_LASTS: Duration = Duration::from_secs(15 * 60);
const SETTING_WEB_LAN_ENABLED: &str = "web_lan_enabled";
const SETTING_WEB_LOCAL_PORT: &str = "web_local_port";
const SETTING_HUB_ENABLED: &str = "sync_hub_enabled";
const SETTING_HUB_SYNC_TOKEN: &str = "sync_hub_token";
const SETTING_MOVED_FROM: &str = "hub_moved_from";
/// When a backup with devices was restored, until a parent checked them.
const SETTING_RESTORED_AT: &str = "hub_restored_at";
/// Laptop: the address it used before its Hub moved.
const SETTING_SPOKE_PREVIOUS_HUB: &str = "sync_spoke_previous_hub";
const SETTING_HUB_REDIRECT_URL: &str = "sync_hub_redirect_url";
const SETTING_SPOKE_ENABLED: &str = "sync_spoke_enabled";
const SETTING_SPOKE_HUB_URL: &str = "sync_spoke_hub_url";
const SETTING_SPOKE_TRUSTED_HUB: &str = "sync_spoke_trusted_hub";
const SETTING_SPOKE_TOKEN: &str = "sync_spoke_token";
/// This laptop's own sync key, once the Hub gave it one; it replaces the household key.
const SETTING_SPOKE_DEVICE_KEY: &str = "sync_spoke_device_key";
const SETTING_SPOKE_DEVICE_NAME: &str = "sync_spoke_device_name";
const SETTING_CO_GUARDIANS: &str = "co_guardians_json";
const APP_BLOCKED_EVENT_COOLDOWN_SECS: u64 = 60;
const LOCK_RETRY_INTERVAL_SECS: u64 = 30;
/// On Omarchy, how long after the grace period Vesper's lock screen may go unconfirmed before a blocked
/// child's session ends. The tray confirms every 15 seconds, so a few missed ones don't end it. vesperd's clock
/// doesn't run while the computer sleeps, and after vesperd starts the whole time applies again.
const LOCK_SCREEN_MISSING_SECS: u64 = 120;
/// How long one of those confirmations counts when Vesper tells the Hub that a lock is on.
const LOCK_REPORT_LASTS_SECS: u64 = 45;
/// How soon a laptop whose open request ended syncs, unless the Hub can't be reached from it any more.
const SYNC_EXPECTED_WITHIN_SECS: u64 = 10;
/// How long to wait before trying again to stop a child's programs running on after sign-out.
const LINGER_RETRY_SECS: u64 = 300;
/// How long an update may wait for a blocked child to sign out, from when it was queued.
const MAX_UPDATE_WAIT_HOURS: i64 = 12;
/// How long a lock screen that a desktop reports, but Vesper can't confirm, is left alone after
/// Vesper locked it. Long enough to type a password there, short enough that a false report
/// doesn't keep a child going.
const REPORTED_LOCK_RELOCK_SECS: u64 = 120;
const SIGKILL_RETRY_INTERVAL_SECS: u64 = 30;
const SETTING_REWARD_PRESETS: &str = "reward_presets_json";
const SETTING_AUTO_UPDATE_POLICY: &str = "auto_update_policy_json";
const SETTING_LAST_AUTO_UPDATE_VER: &str = "auto_update_last_attempted_version";
/// The version auto-update last tried on each computer, by device ID.
const SETTING_AUTO_UPDATE_ATTEMPTS: &str = "auto_update_attempts";

pub const DEFAULT_LOCAL_WEB_PORT: u16 = 8480;
/// Synthetic UID range used on a Hub for child accounts that live on remote Spoke computers
/// rather than in this Hub's local `/etc/passwd`.
pub const REMOTE_UID_BASE: u32 = 1_000_000;
/// The screen service's key and settings.
const SCREEN_DIR: &str = "/var/lib/vesper/remote";

pub fn synthetic_remote_uid(username: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for b in username.trim().as_bytes() {
        hash ^= u32::from(b.to_ascii_lowercase());
        hash = hash.wrapping_mul(0x0100_0193);
    }
    REMOTE_UID_BASE + (hash % 500_000)
}

/// Home Wi-Fi access and the console's port, as saved.
fn web_binding_of(store: &Store) -> (bool, u16) {
    let get = |key| store.get_setting(key).ok().flatten();
    let port = get(SETTING_WEB_LOCAL_PORT).and_then(|p| p.parse().ok()).filter(|&p| p >= 1024 || p == 80);
    (get(SETTING_WEB_LAN_ENABLED).as_deref() == Some("true"), port.unwrap_or(DEFAULT_LOCAL_WEB_PORT))
}

/// Limits apply by user number, and another computer gives the same number to somebody else. Children with an
/// account of the same name here get its number, and the others one that no account has.
fn use_accounts_here(store: &mut Store) -> vesper_common::db::DbResult<()> {
    let children = store.list_children()?;
    let here = |name: &str| uid_for_username(name).filter(|uid| *uid > 0);
    // Out of the way first, in case two children swap numbers.
    for child in children.iter().filter(|c| here(&c.username) != Some(c.uid) && (c.uid < REMOTE_UID_BASE || here(&c.username).is_some())) {
        let free = next_remote_uid(store, &child.username);
        store.renumber_child(child.uid, free)?;
    }
    for child in store.list_children()? {
        if let Some(uid) = here(&child.username).filter(|uid| *uid != child.uid) {
            store.renumber_child(child.uid, uid)?;
        }
    }
    Ok(())
}

fn next_remote_uid(store: &Store, username: &str) -> u32 {
    let mut uid = synthetic_remote_uid(username);
    while store.get_child_by_uid(uid).ok().flatten().is_some() {
        uid = uid.saturating_add(1);
    }
    uid
}
const WEB_TICKET_TTL_SECS: u64 = 30;
const WEB_SESSION_TTL_SECS: u64 = 24 * 60 * 60;
/// Wrong console PINs are counted together under this ID, so many devices get no more guesses than one.
const WEB_AUTH_RATE_LIMIT_UID: i64 = 0;
/// Addresses a parent signed in from with the PIN, newest last. Each has its own count, so wrong
/// PINs from another device cannot lock parents out of the devices they use.
const SETTING_WEB_KNOWN_ADDRESSES: &str = "web_known_addresses";
const MAX_WEB_KNOWN_ADDRESSES: usize = 32;
/// The child's browser files say which websites are open, so they can list any number. Websites with a
/// rule always count. Of the others, a check counts this many and a day keeps this many.
const MAX_UNRULED_SITES_PER_CHECK: usize = 50;
const MAX_SITES_PER_DAY: usize = 500;

pub fn default_reward_presets() -> Vec<RewardPreset> {
    vec![
        RewardPreset { label: "Chores".to_string(), minutes: 30 },
        RewardPreset { label: "Reading".to_string(), minutes: 30 },
        RewardPreset { label: "Homework".to_string(), minutes: 15 },
    ]
}

#[derive(Debug, Clone, Default)]
pub struct SessionSnapshot {
    pub online: bool,
    pub locked: bool,
    pub idle: bool,
}

#[derive(Debug, Clone)]
struct CachedRelease {
    latest_version: Option<String>,
    release_url: Option<String>,
    source: Option<String>,
    checked_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy)]
struct GraceState {
    deadline: Instant,
    lock_attempted_at: Option<Instant>,
    /// The session showed as unlocked at some point since the last lock.
    unlocked_since_lock: bool,
    logs_out: bool,
    /// On Omarchy, seconds in use since the grace period without Vesper's lock screen: on the tray's own desktop
    /// since its last report,
    missing_on_desktop: u64,
    /// and on any other session, such as a text console, in total.
    missing_elsewhere: u64,
    /// The lock screen report `missing_on_desktop` counts from, or when the child was last seen away from that
    /// desktop. Only a later report starts the count again, so one sent while they were away doesn't.
    last_report: Option<Instant>,
}

#[derive(Debug, Clone, Copy)]
enum TermStage {
    TermSent(Instant),
    KillSent(Instant),
}

/// What a child's browsers are on, and the thread that is looking.
#[derive(Default)]
struct WebReading {
    job: Option<JoinHandle<Seen>>,
    in_use: BTreeSet<String>,
    scanned_signed_out: bool,
    /// Today, and for how many seconds not everything could be read.
    unread: (chrono::NaiveDate, u64),
}

pub struct DaemonState {
    store: Mutex<Store>,
    started_at: Instant,
    events: broadcast::Sender<Event>,
    /// Only what parents' phones are told about, kept apart from the many other events.
    alerts: broadcast::Sender<Event>,
    sessions: Mutex<HashMap<u32, SessionSnapshot>>,
    /// Why the last check couldn't tell which children are signed in here.
    sessions_error: Mutex<Option<String>>,
    grace_deadlines: Mutex<HashMap<u32, GraceState>>,
    /// Children already logged out this bedtime. Signing in again only locks the screen.
    logged_out: Mutex<HashSet<u32>>,
    last_warnings: Mutex<HashMap<u32, WarningLevel>>,
    last_app_warnings: Mutex<HashMap<(u32, String), WarningLevel>>,
    term_sent_at: Mutex<HashMap<u32, TermStage>>,
    last_app_blocked_emit: Mutex<HashMap<(u32, String), Instant>>,
    pub grace_secs: u64,
    pub app_kill_grace_secs: u64,
    pub app_blocked_cooldown_secs: u64,
    pub max_tick_secs: u64,
    pub dry_run: bool,
    pub sync: SyncConfig,
    pub web_socket_path: PathBuf,
    pub remote_keys_dir: PathBuf,
    pub maint_dir: PathBuf,
    /// Tailscale logins from `--allowed-parents`.
    pub allowed_parents: Vec<String>,
    /// Omarchy ignores requests to lock, so there Vesper's own lock screen is the only one.
    pub is_omarchy: bool,
    /// Whether a request came from a command the desktop shell started, as the tray's do.
    pub started_by_shell: fn(Option<i32>, u32) -> bool,
    /// The logind session whose desktop shell started a command, if it can be told.
    pub tray_session: fn(Option<i32>, u32) -> Option<String>,
    /// When each child's tray last said Vesper's lock screen was showing, and from which session.
    lock_screen_seen: Mutex<HashMap<u32, (Instant, Option<String>)>>,
    /// Blocked children on Omarchy, whose own lock may cover Vesper's.
    idle_locks: Mutex<HashMap<u32, IdleLock>>,
    pub idle_lock_places: Places,
    /// Why each child's tray can't confirm the lock screen in this block. Shown to parents and never used for limits.
    lock_screen_problems: Mutex<HashMap<u32, LockScreenProblem>>,
    pub keyboards: Arc<dyn Keyboards>,
    pub pin_turns: Arc<Turns>,
    /// Whether this user's session is the one on the screen.
    pub session_active: fn(&str, u32) -> bool,
    /// Whether this name has an administrator account on this computer.
    pub is_admin_here: fn(&str) -> bool,
    /// Whether this account is in the group `input` on this computer. Only for a warning to parents.
    pub in_input_group: fn(&str) -> bool,
    /// The version each child's tray last said it runs. Shown to parents and never used for limits.
    trays_running: Mutex<HashMap<u32, (Instant, String)>>,
    /// How the last sync with the Hub went.
    pub hub_answer: Mutex<HubAnswer>,
    /// Whether phones could open the console over Tailscale at the last look, once a minute.
    pub on_tailscale: AtomicBool,
    /// Where logind marks the accounts whose programs may run while they aren't signed in.
    pub linger_dir: PathBuf,
    /// The account name for a user number on this computer.
    pub account_name: fn(u32) -> Option<String>,
    /// Children for whom turning that off failed, and when to try again.
    linger_retry: Mutex<HashMap<u32, Instant>>,
    /// The day each child's turning off was last written to the audit log, which takes one entry a day.
    linger_logged: Mutex<HashMap<u32, chrono::NaiveDate>>,
    /// Another program has the Home Wi-Fi port.
    pub lan_port_taken: AtomicBool,
    /// Open views of each child's screen, newest last. Two parents can view at once, and a view that reconnects
    /// opens before the old one has closed.
    remote_sessions: Mutex<HashMap<u32, Vec<ActiveRemoteSession>>>,
    /// Hub: views open on paired laptops, by device id.
    device_views: Mutex<HashMap<String, Vec<ActiveRemoteSession>>>,
    /// Views written to Activity for each child since the hour began, because the child's account reports them.
    views_logged: Mutex<HashMap<u32, (Instant, u32)>>,
    web_tickets: Mutex<HashMap<String, (String, Instant)>>,
    web_sessions: Mutex<HashMap<String, (String, Instant)>>,
    web_pin_lock: Mutex<()>,
    /// Loaded on first use, and again after a restored Hub backup brings its own key.
    hub_tls: Mutex<Option<Arc<HubTls>>>,
    tcp_web_reload: watch::Sender<(bool, u16)>,
    /// Held while the firewall changes to match `tcp_web_reload`.
    firewall_change: Mutex<()>,
    theme: Mutex<OmarchyTheme>,
    installed_apps_cache: Mutex<Option<(Instant, InstalledCatalog)>>,
    local_ssh_host: Mutex<Option<String>>,
    hub_pairing: Mutex<HubPairingRegistry>,
    sign_ins: Mutex<SignIns>,
    pub moves: Mutex<crate::hub_move::Moves>,
    pub heard_terms: Mutex<crate::term::HeardTerms>,
    receiving: Mutex<Option<HubMove>>,
    local_pair: Mutex<LocalPairSession>,
    pair_wakeup: watch::Sender<u64>,
    /// Why the last accepted pairing did not happen, or `None` when it did.
    pair_answer: watch::Sender<Option<String>>,
    spoke_sync_wakeup: watch::Sender<u64>,
    /// See `SyncHeartbeatResponse::changes`.
    changes: watch::Sender<u64>,
    /// Makes the next check of limits and locks come at once.
    pub tick_wakeup: Notify,
    /// See `SyncHeartbeatRequest::locks_on`.
    locks_on: Mutex<BTreeMap<String, DateTime<Utc>>>,
    release_cache: Mutex<Option<CachedRelease>>,
    release_wakeup: watch::Sender<u64>,
    last_web_scan: Mutex<Option<Instant>>,
    web_readings: Mutex<HashMap<u32, WebReading>>,
    last_web_blocked_fingerprint: Mutex<String>,
    /// Hub: each laptop's last Local AI check, with the children enrolled on it. Laptops resend it every sync.
    local_ai_checks: Mutex<HashMap<String, (Vec<String>, LocalAiCheck)>>,
    /// Spoke: this laptop's own last Local AI check, and the host revision it was made with.
    pub local_ai_check: Mutex<Option<(u64, LocalAiCheck)>>,
    /// When a synced device last caused an alert about wrong PINs, by child or device.
    wrong_pin_alerts: Mutex<HashMap<String, Instant>>,
    #[cfg(test)]
    pub local_pkg_manager_override: Option<String>,
}

/// logind's file name for an account under its linger directory. It escapes the name as C would, so an accented
/// name such as `zoé` is `zo\303\251` there.
pub(crate) fn linger_file_name(username: &str) -> String {
    let mut out = String::new();
    for b in username.bytes() {
        match b {
            b'\\' => out.push_str("\\\\"),
            b'"' => out.push_str("\\\""),
            b'\'' => out.push_str("\\'"),
            0x07 => out.push_str("\\a"),
            0x08 => out.push_str("\\b"),
            0x0c => out.push_str("\\f"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x0b => out.push_str("\\v"),
            b if !(b' '..0x7f).contains(&b) => out.push_str(&format!("\\{b:03o}")),
            b => out.push(b as char),
        }
    }
    out
}

/// Sent with a request to copy or replace a Hub.
#[derive(Default, serde::Deserialize)]
pub struct HubProof {
    pin: Option<String>,
    ticket: Option<String>,
}

/// Callers from the console and `/api/rpc` have a `:` in their name (`tailscale:…`, `local:…`, `token:…`), which
/// account names can't. An account without a name is `uid:…` and doesn't pass either.
pub(crate) fn is_local_admin(peer: &PeerIdentity) -> bool {
    peer.is_admin && !peer.username.contains(':')
}

/// Signed in to the console on this computer or its home network, with the PIN or an administrator's ticket.
fn is_console_here(peer: &PeerIdentity) -> bool {
    peer.username.strip_prefix("local:").is_some_and(|actor| !actor.contains(':'))
}

/// A missing PIN is `InvalidPin` too, because older versions can't read a new code.
fn owner_refusal((status, message): (u16, String)) -> Response {
    let code = match status {
        429 => ErrorCode::RateLimited,
        403 => ErrorCode::Forbidden,
        _ => ErrorCode::InvalidPin,
    };
    Response::err(code, message)
}

impl DaemonState {
    pub fn new(store: Store, grace_secs: u64, max_tick_secs: u64) -> Self {
        let _ = store.prune_infra_app_usage(LEGACY_INFRA_APP_KEYS);
        let _ = store.prune_app_usage_keys_once(STALE_APP_PRUNE_SETTING_KEY, ONE_TIME_STALE_APP_KEYS);
        let (events, _) = broadcast::channel(256);
        let (alerts, _) = broadcast::channel(256);
        let initial_theme = load_active_omarchy_theme(None);
        let (tcp_web_reload, _) = watch::channel(web_binding_of(&store));
        let (pair_wakeup, _) = watch::channel(0u64);
        let (pair_answer, _) = watch::channel(None);
        let (spoke_sync_wakeup, _) = watch::channel(0u64);
        let (release_wakeup, _) = watch::channel(0u64);
        // Starts elsewhere after each restart, so a laptop that waited meanwhile asks again.
        let (changes, _) = watch::channel(u64::try_from(Utc::now().timestamp_micros()).unwrap_or(0));
        Self {
            store: Mutex::new(store),
            started_at: Instant::now(),
            events,
            alerts,
            sessions: Mutex::new(HashMap::new()),
            sessions_error: Mutex::new(None),
            grace_deadlines: Mutex::new(HashMap::new()),
            logged_out: Mutex::new(HashSet::new()),
            last_warnings: Mutex::new(HashMap::new()),
            last_app_warnings: Mutex::new(HashMap::new()),
            term_sent_at: Mutex::new(HashMap::new()),
            last_app_blocked_emit: Mutex::new(HashMap::new()),
            local_ai_checks: Mutex::new(HashMap::new()),
            local_ai_check: Mutex::new(None),
            wrong_pin_alerts: Mutex::new(HashMap::new()),
            grace_secs,
            app_kill_grace_secs: 5,
            app_blocked_cooldown_secs: APP_BLOCKED_EVENT_COOLDOWN_SECS,
            max_tick_secs,
            dry_run: true,
            sync: SyncConfig::default(),
            web_socket_path: PathBuf::from(DEFAULT_WEB_SOCKET),
            remote_keys_dir: PathBuf::from(DEFAULT_REMOTE_KEYS_DIR),
            maint_dir: PathBuf::from(DEFAULT_MAINT_DIR),
            allowed_parents: Vec::new(),
            is_omarchy: std::path::Path::new("/usr/share/omarchy/bin/omarchy-update").exists(),
            started_by_shell: started_by_desktop_shell,
            tray_session: desktop_shell_session,
            lock_screen_seen: Mutex::new(HashMap::new()),
            idle_locks: Mutex::default(),
            idle_lock_places: Places::default(),
            lock_screen_problems: Mutex::default(),
            keyboards: Arc::new(Kernel),
            pin_turns: Arc::default(),
            session_active,
            is_admin_here: |name| username_is_admin(name) == Some(true),
            in_input_group: crate::setup::in_input_group,
            trays_running: Mutex::default(),
            hub_answer: Mutex::new(HubAnswer::Waiting),
            on_tailscale: AtomicBool::new(false),
            linger_dir: PathBuf::from("/var/lib/systemd/linger"),
            account_name: username_for_uid,
            linger_retry: Mutex::new(HashMap::new()),
            linger_logged: Mutex::new(HashMap::new()),
            lan_port_taken: AtomicBool::new(false),
            remote_sessions: Mutex::new(HashMap::new()),
            device_views: Mutex::new(HashMap::new()),
            views_logged: Mutex::new(HashMap::new()),
            web_tickets: Mutex::new(HashMap::new()),
            web_sessions: Mutex::new(HashMap::new()),
            web_pin_lock: Mutex::new(()),
            hub_tls: Mutex::new(None),
            tcp_web_reload,
            firewall_change: Mutex::new(()),
            theme: Mutex::new(initial_theme),
            installed_apps_cache: Mutex::new(None),
            local_ssh_host: Mutex::new(None),
            hub_pairing: Mutex::new(HubPairingRegistry::default()),
            sign_ins: Mutex::default(),
            moves: Mutex::default(),
            heard_terms: Mutex::default(),
            receiving: Mutex::default(),
            local_pair: Mutex::new(LocalPairSession::fresh()),
            pair_wakeup,
            pair_answer,
            spoke_sync_wakeup,
            changes,
            tick_wakeup: Notify::new(),
            locks_on: Mutex::new(BTreeMap::new()),
            release_cache: Mutex::new(None),
            release_wakeup,
            last_web_scan: Mutex::new(None),
            web_readings: Mutex::new(HashMap::new()),
            last_web_blocked_fingerprint: Mutex::new(String::new()),
            #[cfg(test)]
            local_pkg_manager_override: None,
        }
    }

    pub fn lock_store(&self) -> std::sync::MutexGuard<'_, Store> { self.store.lock().expect("store lock") }
    pub fn subscribe(&self) -> broadcast::Receiver<Event> { self.events.subscribe() }
    pub fn subscribe_alerts(&self) -> broadcast::Receiver<Event> { self.alerts.subscribe() }
    pub fn emit_event(&self, event: Event) { self.emit(event); }
    fn emit(&self, event: Event) {
        if matches!(event, Event::RequestCreated { .. } | Event::SecurityAlert { .. }) {
            let _ = self.alerts.send(event.clone());
        }
        let _ = self.events.send(event);
    }
    pub fn subscribe_tcp_web_reload(&self) -> watch::Receiver<(bool, u16)> { self.tcp_web_reload.subscribe() }
    pub fn tcp_web_binding(&self) -> (bool, u16) { *self.tcp_web_reload.borrow() }
    pub fn subscribe_pair_wakeup(&self) -> watch::Receiver<u64> { self.pair_wakeup.subscribe() }
    pub fn subscribe_pair_answer(&self) -> watch::Receiver<Option<String>> { self.pair_answer.subscribe() }
    pub fn answer_pair_accept(&self, refusal: Option<String>) { self.pair_answer.send_replace(refusal); }
    pub fn subscribe_spoke_sync_wakeup(&self) -> watch::Receiver<u64> { self.spoke_sync_wakeup.subscribe() }
    pub fn subscribe_release_wakeup(&self) -> watch::Receiver<u64> { self.release_wakeup.subscribe() }
    fn wake_pair_loop(&self) { self.pair_wakeup.send_modify(|v| *v = v.wrapping_add(1)); }
    pub(crate) fn wake_spoke_sync(&self) { self.spoke_sync_wakeup.send_modify(|v| *v = v.wrapping_add(1)); }
    pub fn subscribe_changes(&self) -> watch::Receiver<u64> { self.changes.subscribe() }
    pub fn changes(&self) -> u64 { *self.changes.borrow() }
    fn note_change(&self) {
        self.changes.send_modify(|v| *v = v.wrapping_add(1));
        self.tick_wakeup.notify_one();
    }
    pub fn locks_on(&self) -> BTreeMap<String, DateTime<Utc>> { self.locks_on.lock().expect("locks lock").clone() }
    pub fn wake_release_check(&self) { self.release_wakeup.send_modify(|v| *v = v.wrapping_add(1)); }

    fn get_setting_str(&self, key: &str) -> Option<String> {
        self.lock_store().get_setting(key).ok().flatten()
    }

    pub(crate) fn get_json_setting<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        self.get_setting_str(key).and_then(|raw| serde_json::from_str(&raw).ok())
    }

    #[allow(clippy::result_large_err)]
    fn save_json_setting<T: Serialize>(
        &self,
        key: &str,
        val: &T,
        actor: &str,
        audit_action: &str,
        audit_detail: &str,
    ) -> Result<(), Response> {
        let raw = serde_json::to_string(val).map_err(|e| Response::err(ErrorCode::Internal, e.to_string()))?;
        let store = self.lock_store();
        store.set_setting(key, &raw).map_err(db_err)?;
        let _ = store.append_audit(AuditSeverity::Info, actor, audit_action, audit_detail);
        Ok(())
    }

    pub(crate) fn clear_grace_deadline(&self, child_uid: u32) {
        self.grace_deadlines.lock().expect("grace lock").remove(&child_uid);
    }

    /// A child's programs stop when they sign out. Linux lets any account keep them running, and start them at
    /// boot, which Vesper wouldn't see. Only a child whose account on this computer still has the enrolled name.
    fn stop_children_lingering(&self, provider: &dyn SessionProvider, children: &[ChildRecord], now: Instant, today: chrono::NaiveDate) {
        if self.dry_run {
            return;
        }
        for child in children {
            if !self.linger_dir.join(linger_file_name(&child.username)).exists() || (self.account_name)(child.uid).as_deref() != Some(child.username.as_str()) {
                continue;
            }
            let mut retry = self.linger_retry.lock().expect("linger lock");
            if retry.get(&child.uid).is_some_and(|at| now < *at) {
                continue;
            }
            match provider.stop_lingering(&child.username) {
                Ok(()) => {
                    retry.remove(&child.uid);
                    drop(retry);
                    info!(user = %child.username, "stopped programs running on after sign-out");
                    if self.linger_logged.lock().expect("linger lock").insert(child.uid, today) == Some(today) {
                        continue;
                    }
                    let _ = self.lock_store().append_audit(AuditSeverity::Warn, "vesperd", "lingering_stopped", &format!("{}'s programs no longer run after they sign out", child.username));
                }
                Err(e) => {
                    if retry.insert(child.uid, now + Duration::from_secs(LINGER_RETRY_SECS)).is_none() {
                        warn!("could not stop {}'s programs running on after sign-out, trying again every few minutes: {e}", child.username);
                    }
                }
            }
        }
    }

    /// Moves the next try to stop this child's programs running on back by `by`, as if that time had passed.
    #[cfg(test)]
    pub(crate) fn backdate_linger_retry(&self, child_uid: u32, by: Duration) {
        if let Some(at) = self.linger_retry.lock().expect("linger lock").get_mut(&child_uid) {
            *at -= by;
        }
    }

    /// Moves the last lock attempt for this child back by `by`, as if that time had passed.
    #[cfg(test)]
    pub(crate) fn backdate_lock_attempt(&self, child_uid: u32, by: Duration) {
        if let Some(gs) = self.grace_deadlines.lock().expect("grace lock").get_mut(&child_uid) {
            gs.deadline -= by;
            gs.lock_attempted_at = gs.lock_attempted_at.map(|t| t - by);
            gs.last_report = gs.last_report.map(|t| t - by);
        }
        if let Some((t, _)) = self.lock_screen_seen.lock().expect("lock screen lock").get_mut(&child_uid) {
            *t -= by;
        }
        if let Some(desktop) = self.idle_locks.lock().expect("idle locks").get_mut(&child_uid) {
            desktop.backdate(by);
        }
    }

    /// Waits for the look at each child's desktop that the last tick started.
    #[cfg(test)]
    pub(crate) fn finish_idle_looks(&self) {
        self.idle_locks.lock().expect("idle locks").values_mut().for_each(IdleLock::finish_look);
    }

    pub(crate) fn build_child_status_event(&self, store: &Store, child: &ChildRecord) -> Option<Event> {
        self.build_child_status(store, child, Local::now()).ok().map(|status| Event::StatusChanged {
            child_uid: child.uid,
            username: child.username.clone(),
            access: status.access,
        })
    }

    fn emit_child_status(&self, store: &Store, child: &ChildRecord) {
        if let Some(event) = self.build_child_status_event(store, child) {
            self.emit(event);
        }
    }

    pub fn probe_hub_urls(&self) -> (Option<String>, Option<String>) {
        let ts = probe_tailscale(&self.web_socket_path);
        let web = self.get_web_access_status();
        let lan_url = web.lan_enabled.then(|| web.lan_urls.first().cloned()).flatten();
        (ts.serve_url, lan_url)
    }

    #[allow(clippy::result_large_err)]
    fn ensure_hub_token_and_enable(&self) -> Result<String, Response> {
        let token = match self.effective_sync_token() {
            Some(existing) => existing,
            None => {
                let fresh = generate_random_hex(24);
                self.lock_store().set_setting(SETTING_HUB_SYNC_TOKEN, &fresh).map_err(db_err)?;
                fresh
            }
        };
        self.lock_store().set_setting(SETTING_HUB_ENABLED, "true").map_err(db_err)?;
        Ok(token)
    }

    /// Creates a sync key for one laptop or tablet that enforces `children`, and returns it.
    /// The Hub stores only its hash. `device_id` is `None` for a key printed before the device
    /// exists; such a key binds to the first device that syncs with it. A key with `valid_for`
    /// must be used within that time, and its first sync replaces it with a key of the device's own.
    pub fn issue_device_key(
        &self,
        device_id: Option<&str>,
        device_name: &str,
        children: &[String],
        valid_for: Option<ChronoDuration>,
    ) -> Result<String, String> {
        let raw = format!("vsk_{}", generate_random_hex(24));
        let hash = vesper_common::crypto::hash_sync_device_key(&raw);
        let now = Utc::now();
        let store = self.lock_store();
        store
            .insert_device_key(&hash, device_id, device_name, children, now, valid_for.map(|d| now + d))
            .map_err(|e| e.to_string())?;
        Ok(raw)
    }

    pub fn effective_sync_role(&self) -> SyncRole {
        if self.sync.role != SyncRole::Standalone {
            return self.sync.role;
        }
        let store = self.lock_store();
        self.effective_sync_role_with_store(&store)
    }

    fn effective_sync_role_with_store(&self, store: &Store) -> SyncRole {
        if self.sync.role != SyncRole::Standalone {
            return self.sync.role;
        }
        if store.get_setting(SETTING_HUB_ENABLED).ok().flatten().as_deref() == Some("true") {
            SyncRole::Hub
        } else if store.get_setting(SETTING_SPOKE_ENABLED).ok().flatten().as_deref() == Some("true") {
            SyncRole::Spoke
        } else {
            SyncRole::Standalone
        }
    }

    pub fn effective_sync_hub_url(&self) -> Option<String> {
        self.sync.hub_url.clone().or_else(|| {
            self.get_setting_str(SETTING_SPOKE_HUB_URL).filter(|s| !s.trim().is_empty())
        })
    }

    /// The remembered key for the Hub at `hub_url`; with it, this laptop connects only encrypted.
    pub fn trusted_hub(&self, hub_url: &str) -> Option<TrustedHub> {
        self.get_json_setting::<TrustedHub>(SETTING_SPOKE_TRUSTED_HUB)
            .filter(|t| t.hub_url == hub_url.trim().trim_end_matches('/'))
    }

    /// This laptop's own key, once the Hub gave it one.
    pub fn get_spoke_device_key(&self) -> Option<String> {
        self.get_setting_str(SETTING_SPOKE_DEVICE_KEY).filter(|k| k.starts_with("vsk_"))
    }

    /// Saves the key the Hub gave this laptop, in place of any earlier one.
    pub fn set_spoke_device_key(&self, key: &str) {
        let _ = self.lock_store().set_setting(SETTING_SPOKE_DEVICE_KEY, key.trim());
    }

    pub fn trust_hub(&self, hub: &TrustedHub) -> Result<(), String> {
        let store = self.lock_store();
        store.set_setting(SETTING_SPOKE_TRUSTED_HUB, &serde_json::json!(hub).to_string()).map_err(|e| e.to_string())?;
        let _ = store.append_audit(AuditSeverity::Info, "sync", "hub_connection_encrypted", &format!("now encrypts its connection to the Hub at {}", hub.hub_url));
        Ok(())
    }

    /// This Hub's own TLS key, made on first use. `None` when it can't be read or saved.
    pub fn hub_tls(&self) -> Option<Arc<HubTls>> {
        let mut slot = self.hub_tls.lock().expect("hub tls lock");
        if slot.is_none() {
            *slot = crate::tls::load_or_create(&self.lock_store())
                .map_err(|e| warn!("encrypted Home Wi-Fi connections are off: {e}"))
                .ok()
                .map(Arc::new);
        }
        slot.clone()
    }

    pub fn hub_pin(&self) -> Option<String> {
        self.hub_tls().map(|t| t.pin.clone())
    }

    pub fn effective_redirect_hub_url(&self) -> Option<String> {
        self.get_setting_str(SETTING_HUB_REDIRECT_URL)
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
    }

    pub fn previous_hub_url(&self) -> Option<String> {
        self.get_setting_str(SETTING_SPOKE_PREVIOUS_HUB).filter(|u| !u.is_empty())
    }

    pub fn persist_spoke_hub_url(
        &self,
        new_hub_url: &str,
        actor: &str,
        old_hub_url: &str,
    ) -> Result<(), String> {
        let clean = new_hub_url.trim().trim_end_matches('/');
        if !(clean.starts_with("https://") || clean.starts_with("http://"))
            || clean.len() > 256
            || clean.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err("invalid Hub URL (expected http(s)://<host>[:port])".to_string());
        }
        let store = self.lock_store();
        store
            .set_setting(SETTING_SPOKE_HUB_URL, clean)
            .map_err(|e| e.to_string())?;
        let _ = store.set_setting(SETTING_SPOKE_PREVIOUS_HUB, old_hub_url);
        let _ = store.append_audit(
            AuditSeverity::Info,
            actor,
            "spoke_hub_migrated",
            &format!("updated Spoke Hub URL from {old_hub_url} to {clean}"),
        );
        Ok(())
    }

    pub fn authenticate_guardian_token(
        &self,
        raw_token: &str,
    ) -> Option<vesper_common::protocol::GuardianTokenRecord> {
        let trimmed = raw_token.trim();
        if trimmed.len() < 16 {
            return None;
        }
        let hash = vesper_common::crypto::hash_guardian_token(trimmed);
        self.lock_store()
            .authenticate_guardian_token_hash(&hash, Utc::now())
            .ok()
            .flatten()
    }

    pub fn list_guardian_tokens(&self) -> Vec<vesper_common::protocol::GuardianTokenRecord> {
        self.lock_store().list_guardian_tokens().unwrap_or_default()
    }

    pub fn export_hub_snapshot_bytes(&self) -> Result<Vec<u8>, String> {
        let tmp = std::env::temp_dir().join(format!(
            "vesper-snap-export-{}.db",
            uuid::Uuid::new_v4()
        ));
        {
            let store = self.lock_store();
            store
                .export_sqlite_snapshot(&tmp)
                .map_err(|e| format!("failed to export SQLite snapshot: {e}"))?;
        }
        let bytes = std::fs::read(&tmp)
            .map_err(|e| format!("failed to read exported snapshot: {e}"));
        let _ = std::fs::remove_file(&tmp);
        bytes
    }

    pub fn receiving(&self) -> Option<HubMove> {
        self.receiving.lock().expect("receiving lock").clone()
    }

    pub fn set_receiving(&self, stage: HubMove) {
        *self.receiving.lock().expect("receiving lock") = Some(stage);
    }

    /// `false` when a Hub is already moving here.
    pub fn begin_receiving(&self) -> bool {
        let mut stage = self.receiving.lock().expect("receiving lock");
        let free = matches!(*stage, None | Some(HubMove::Failed { .. }));
        if free {
            *stage = Some(HubMove::Copying);
        }
        free
    }

    /// Next to the database, which only root can read.
    pub fn incoming_copy(&self) -> std::path::PathBuf {
        let db = self.lock_store().path();
        db.map_or_else(|| std::env::temp_dir().join(format!("vesper-incoming-{}.db", self.sync.device_id)), |p| p.with_file_name("incoming-hub.db"))
    }

    /// Holds the old Hub's key and opens the console port that its settings name, without saving either.
    pub fn answer_with(&self, tls: HubTls, copy: &Store, home_wifi: bool) -> Result<crate::hub_move::NewAddress, String> {
        let (lan_on, port) = web_binding_of(copy);
        let mut to = crate::hub_move::NewAddress { lan_url: String::new(), tailscale_url: probe_tailscale(&self.web_socket_path).serve_url.unwrap_or_default() };
        if lan_on || home_wifi {
            self.tcp_web_reload.send_replace((true, port));
            to.lan_url = self.lan_address().map_or_else(String::new, |ip| format!("http://{ip}:{port}"));
        }
        if to.lan_url.is_empty() && to.tailscale_url.is_empty() {
            return Err("this computer has no address that the old Hub and your devices can reach".into());
        }
        *self.hub_tls.lock().expect("hub tls lock") = Some(Arc::new(tls));
        Ok(to)
    }

    /// Only once the move is saved, so that a restart in between still closes it again if the move fails.
    pub fn open_firewall_for_move(&self) {
        let (lan_on, port) = self.tcp_web_binding();
        if lan_on {
            self.open_firewall("move", port);
        }
    }

    /// Vesper may have been stopped while it changed the firewall. A move that is still going on does this itself.
    pub fn finish_firewall(&self) {
        let _changing = self.firewall_change.lock().expect("firewall lock");
        let (lan_on, port) = self.tcp_web_binding();
        let wanted = (lan_on && port >= 1024).then_some(port); // Lower ports never get rules.
        if self.effective_sync_role() == SyncRole::Spoke || self.receiving().is_some() || !crate::firewall::is_unfinished(wanted) {
            return;
        }
        self.audit_firewall("system", port, "firewall_closed", "removed leftover firewall rules, because the console uses", crate::firewall::close_others(wanted));
        if lan_on {
            self.open_firewall("system", port);
        }
    }

    pub fn stop_answering_as_old_hub(&self) {
        *self.hub_tls.lock().expect("hub tls lock") = None;
        self.apply_web_binding("move", self.tcp_web_binding());
    }

    /// Moves the console and Vesper's firewall rules from the old port to the saved one.
    fn apply_web_binding(&self, actor: &str, (old_lan, old_port): (bool, u16)) {
        let _changing = self.firewall_change.lock().expect("firewall lock");
        let (lan_on, port) = web_binding_of(&self.lock_store());
        self.tcp_web_reload.send_replace((lan_on, port));
        if old_lan && (!lan_on || port != old_port) {
            self.close_firewall(actor, old_port);
        }
        if lan_on {
            self.open_firewall(actor, port);
        }
    }

    fn lan_address(&self) -> Option<String> {
        probe_lan_ipv4_addrs().into_iter().next()
    }

    /// Call `restore_hub`, which asks for the owner first.
    pub(crate) fn restore_hub_snapshot_bytes(&self, bytes: &[u8], actor: &str) -> Result<(), String> {
        if let Some(why) = self.stopped() {
            return Err(why.message().into());
        }
        self.replace_database(bytes, actor, None)
    }

    /// The old Hub's address, after a move.
    pub fn moved_here_from(&self) -> Option<String> {
        self.get_setting_str(SETTING_MOVED_FROM)
    }

    /// Makes this computer the Hub that `bytes` describes. After a move, `moved` is the term the old Hub signed
    /// for it, and that Hub's address. After a restore this Hub signs its own.
    pub(crate) fn replace_database(&self, bytes: &[u8], actor: &str, moved: Option<(&SignedHubTerm, &str)>) -> Result<(), String> {
        if self.sync.role == SyncRole::Spoke {
            return Err("cannot restore a Hub snapshot onto a machine pinned to --sync-role spoke".to_string());
        }
        let old_binding = web_binding_of(&self.lock_store());
        const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";
        if bytes.len() < SQLITE_MAGIC.len() || &bytes[..16] != SQLITE_MAGIC {
            return Err("uploaded file is not a valid SQLite database".to_string());
        }
        let tmp = std::env::temp_dir().join(format!(
            "vesper-snap-import-{}.db",
            uuid::Uuid::new_v4()
        ));
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&tmp)
                .map_err(|e| format!("failed to stage snapshot: {e}"))?;
            f.write_all(bytes)
                .map_err(|e| format!("failed to write staged snapshot: {e}"))?;
        }
        #[cfg(not(unix))]
        {
            std::fs::write(&tmp, bytes).map_err(|e| format!("failed to stage snapshot: {e}"))?;
        }

        // Prepared in memory first, so the live database changes in one write: a Hub is never in charge
        // with a backup's old term.
        let ready = tmp.with_extension("ready");
        let res = (|| {
            let failed = |e| format!("failed to restore Hub snapshot: {e}");
            let mut store = Store::open_in_memory().map_err(failed)?;
            store.restore_sqlite_snapshot(&tmp).map_err(failed)?;
            {
                let _ = store.set_setting(SETTING_HUB_ENABLED, "true");
                let _ = store.set_setting(SETTING_DEVICE_ID, &self.sync.device_id);
                // A move carries what the parents chose until now. A backup may be older than that.
                if moved.is_none() {
                    store.turn_off_bedtime_switches().map_err(failed)?;
                }
                let _ = store.forget_confirming_trays();
                let _ = store.delete_setting(SETTING_HUB_REDIRECT_URL);
                let _ = store.delete_setting(crate::hub_move::SETTING_MOVED);
                let _ = store.prune_orphaned_device_maint_statuses(&self.sync.device_id);
                let _ = store.append_audit(
                    AuditSeverity::Warn,
                    actor,
                    "hub_snapshot_restored",
                    "restored full Hub database snapshot (migrated state, policies, and sync credentials)",
                );
            }
            use_accounts_here(&mut store).map_err(failed)?;
            let (lan_on, mut port) = web_binding_of(&store);
            // Stay where the console works, and say why there. It doesn't undo the restore. After a move, the old Hub
            // has checked the address already.
            if moved.is_none() && port != old_binding.1 && !port_is_free(port) {
                store.set_setting(SETTING_WEB_LOCAL_PORT, &old_binding.1.to_string()).map_err(failed)?;
                let _ = store.append_audit(AuditSeverity::Warn, actor, "web_port_kept", &format!("the imported Hub used port {port}, but another program has it here, so Vesper stays on port {}", old_binding.1));
                port = old_binding.1;
            }
            let lan_url = self.lan_address().filter(|_| lan_on).map(|ip| format!("http://{ip}:{port}"));
            let tailscale_url = probe_tailscale(&self.web_socket_path).serve_url;
            let mut live = self.lock_store();
            let _ = store.delete_setting(SETTING_MOVED_FROM);
            match moved {
                Some((term, from)) => {
                    store.set_setting(SETTING_MOVED_FROM, from).map_err(failed)?;
                    crate::term::take_over(&store, term)?;
                }
                None => {
                    crate::term::take_charge(&store, Some(&live), lan_url.as_deref(), tailscale_url.as_deref())?;
                    if !store.list_sync_devices(Utc::now()).map_err(failed)?.is_empty() {
                        store.set_setting(SETTING_RESTORED_AT, &Utc::now().to_rfc3339()).map_err(failed)?;
                    }
                }
            }
            store.export_sqlite_snapshot(&ready).map_err(failed)?;
            live.restore_sqlite_snapshot(&ready).map_err(failed)
        })();
        let _ = std::fs::remove_file(&tmp);
        let _ = std::fs::remove_file(&ready);
        res?;

        self.use_new_database(actor, old_binding);
        if moved.is_none() && self.restored_at().is_some() {
            self.alert_parents("hub_snapshot_restored", "Vesper was restored from a backup. Open it to check which devices it allows.");
        }
        Ok(())
    }

    pub fn restored_at(&self) -> Option<String> {
        self.get_setting_str(SETTING_RESTORED_AT)
    }

    /// A parent went through the devices that the backup allows.
    pub fn devices_checked(&self, actor: &str) -> Result<(), String> {
        let store = self.lock_store();
        store.delete_setting(SETTING_RESTORED_AT).map_err(|e| e.to_string())?;
        let _ = store.append_audit(AuditSeverity::Info, actor, "restored_devices_checked", "a parent checked the devices that the backup allows");
        Ok(())
    }

    /// Its settings make this computer a Hub, whatever the database says.
    pub fn is_pinned_hub(&self) -> bool {
        self.sync.role == SyncRole::Hub
    }

    /// Leaves this computer as if Vesper was just installed. One that stays a Hub keeps its owner and PIN, because
    /// a Hub without an owner lets in everyone on the tailnet.
    pub(crate) fn start_over(&self, actor: &str) -> Result<(), String> {
        let old_binding = web_binding_of(&self.lock_store());
        let empty = std::env::temp_dir().join(format!("vesper-empty-{}.db", uuid::Uuid::new_v4()));
        let res = (|| {
            let store = Store::open_in_memory()?;
            store.set_setting(SETTING_DEVICE_ID, &self.sync.device_id)?;
            let mut live = self.lock_store();
            for key in [SETTING_OWNER_RECORD, SETTING_PARENT_PIN_HASH] {
                if let Some(value) = live.get_setting(key)?.filter(|_| self.is_pinned_hub()) {
                    store.set_setting(key, &value)?;
                }
            }
            store.append_audit(AuditSeverity::Warn, actor, "hub_erased", "erased this Hub after it moved to another computer")?;
            store.export_sqlite_snapshot(&empty)?;
            live.restore_sqlite_snapshot(&empty)?;
            live.drop_old_pages()
        })();
        let _ = std::fs::remove_file(&empty);
        res.map_err(|e| format!("failed to erase this Hub: {e}"))?;
        self.use_new_database(actor, old_binding);
        self.wake_pair_loop();
        Ok(())
    }

    /// Drops what this process remembers from the database it had before.
    fn use_new_database(&self, actor: &str, old_binding: (bool, u16)) {
        // The backup carries the old Hub's key, which its laptops expect here.
        *self.hub_tls.lock().expect("hub tls lock") = None;
        self.clear_all_web_sessions();
        self.web_tickets.lock().expect("web tickets lock").clear();
        self.apply_web_binding(actor, old_binding);
        self.sync_web_policies();
        self.sync_remote_authorized_keys();
    }

    /// Children with an account on this computer.
    pub fn children_here(&self) -> Vec<String> {
        self.lock_store().list_children().unwrap_or_default().into_iter().filter(|c| c.uid < REMOTE_UID_BASE).map(|c| c.display_name).collect()
    }

    pub fn effective_device_name(&self) -> String {
        self.get_setting_str(SETTING_SPOKE_DEVICE_NAME)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| self.sync.device_name.clone())
    }

    pub fn effective_sync_token(&self) -> Option<String> {
        if let Some(ref t) = self.sync.sync_token {
            return Some(t.clone());
        }
        let store = self.lock_store();
        store
            .get_setting(SETTING_HUB_SYNC_TOKEN)
            .ok()
            .flatten()
            .or_else(|| store.get_setting(SETTING_SPOKE_TOKEN).ok().flatten())
            .filter(|s| s.len() >= 16)
    }

    /// True only on a fresh, unclaimed computer (no owner, no children, not Hub/Spoke).
    pub fn is_unclaimed_for_pairing(&self) -> bool {
        self.effective_sync_role() == SyncRole::Standalone && self.is_empty()
    }

    /// No owner and no children. The installer already gives a new Hub its role.
    pub fn is_empty(&self) -> bool {
        let store = self.lock_store();
        let has_owner = store.get_setting(SETTING_OWNER_RECORD).ok().flatten().is_some_and(|s| !s.trim().is_empty());
        !has_owner && store.list_children().map(|v| v.is_empty()).unwrap_or(false)
    }

    /// A Hub that isn't in charge gives out no keys: its devices and parents couldn't use them.
    pub fn can_accept_spoke_pairing(&self) -> bool {
        self.stopped().is_none() && match self.effective_sync_role() {
            SyncRole::Spoke => false,
            SyncRole::Hub => true,
            SyncRole::Standalone => self.get_owner().is_some(),
        }
    }

    pub fn local_pair_params(&self) -> (Option<String>, String, Vec<String>) {
        let g = self.local_pair.lock().expect("local pair lock");
        (g.active_code().map(str::to_string), g.nonce.clone(), g.manual_hub_urls.clone())
    }

    pub fn activate_incoming_pair_challenge(&self, hub_name: &str, hub_url: &str) -> (String, String, u64) {
        let mut g = self.local_pair.lock().expect("local pair lock");
        if g.pending_decision == Some(LocalPairDecision::Accept) {
            // That was for the claim before this one.
            self.answer_pair_accept(Some("The Hub sent a new code. Accept again.".to_string()));
        }
        let digits = g.activate_challenge(hub_name.to_string(), hub_url.to_string());
        let display = format_pair_code(&digits);
        let rem = g.remaining_secs();
        (digits, display, rem)
    }

    pub fn take_local_pair_decision(&self) -> Option<(LocalPairDecision, String, String, Option<String>)> {
        let mut g = self.local_pair.lock().expect("local pair lock");
        let decision = g.pending_decision.take()?;
        let hub_url = g.challenge_hub_url.clone()?;
        let nonce = g.nonce.clone();
        let code = g.active_code().map(str::to_string);
        if decision == LocalPairDecision::Reject {
            g.clear_challenge();
        }
        Some((decision, hub_url, nonce, code))
    }

    pub fn update_discovered_hubs(&self, hubs: Vec<String>) {
        let found = Some(!hubs.is_empty());
        let before = self.local_pair.lock().expect("local pair lock").discovered_hubs.replace(hubs);
        // The tray and the console ask what this computer is for as soon as a Hub is found.
        // No device changed. This event makes both load the setup status again, which has the Hubs.
        if before.map(|h| !h.is_empty()) != found {
            self.emit(Event::UnclaimedDevicesChanged { count: 0 });
        }
    }

    pub fn get_pair_code_info(&self, ensure_or_refresh: bool) -> SpokePairCodeInfo {
        if !self.is_unclaimed_for_pairing() {
            let reason = match self.effective_sync_role() {
                SyncRole::Spoke => "Already paired as a kid's Spoke machine",
                SyncRole::Hub => "This machine is configured as a Sync Hub",
                SyncRole::Standalone => "Primary Guardian owner or child accounts are already configured",
            };
            return self.local_pair.lock().expect("local pair lock").to_info(false, Some(reason.to_string()));
        }
        let mut g = self.local_pair.lock().expect("local pair lock");
        if ensure_or_refresh {
            g.ensure_code(true);
            drop(g);
            self.wake_pair_loop();
            return self.local_pair.lock().expect("local pair lock").to_info(true, None);
        }
        g.to_info(true, None)
    }

    fn sign_ins(&self) -> std::sync::MutexGuard<'_, SignIns> {
        self.sign_ins.lock().expect("sign-ins lock")
    }

    /// The Hub's own Tailscale name, as Tailscale reports it, never as a caller names it.
    pub fn tailscale_sign_in_key(&self) -> Option<String> {
        crate::setup::probe_tailscale(&self.web_socket_path).dns_name.filter(|n| !n.trim().is_empty()).map(|n| vesper_common::crypto::tailscale_sign_in_key(&n))
    }

    /// `hub_key` is this Hub's own key on Home Wi-Fi, and `tailscale_sign_in_key` over Tailscale.
    pub fn start_sign_in(&self, body: SignInStart, address: &str, hub_key: &str) -> Result<SignInStarted, (u16, &'static str)> {
        if let Some(why) = self.stopped() {
            return Err((409, why.message()));
        }
        if !self.can_accept_spoke_pairing() {
            return Err((403, "this computer is not a Vesper Hub"));
        }
        if self.lock_store().get_child_by_username(body.username.trim()).ok().flatten().is_some() {
            return Err((403, "this is a child's account. Sign in from a parent's account"));
        }
        self.sign_ins().start(body, address, hub_key, Instant::now())
    }

    pub fn confirm_sign_in(&self, proof: &SignInProof) -> Result<(), (u16, &'static str)> {
        let computer = self.sign_ins().confirm(&proof.request_id, &proof.nonce, Instant::now())?;
        self.emit(Event::SignInsChanged { computer: Some(computer) });
        Ok(())
    }

    pub fn poll_sign_in(&self, proof: &SignInProof) -> Result<SignInPoll, (u16, &'static str)> {
        // One that was allowed just before a move would get a token that the new Hub doesn't know.
        if let Some(why) = self.stopped() {
            return Err((409, why.message()));
        }
        let polled = self.sign_ins().poll(&proof.request_id, &proof.nonce, Instant::now())?;
        Ok(match polled {
            Polled::Waiting => SignInPoll::Waiting,
            Polled::Refused => SignInPoll::Refused,
            Polled::Approved { computer, by } => {
                let created = self.handle_create_guardian_token(&PeerIdentity::synthetic(0, by, true), &computer);
                self.emit(Event::SignInsChanged { computer: None });
                match created {
                    Response::Ok { data: ResponseData::GuardianTokenCreated { token, .. } } => SignInPoll::Approved { token },
                    _ => return Err((500, "the Hub could not save this sign-in. Start it again")),
                }
            }
        })
    }

    pub fn list_sign_ins(&self) -> Vec<PendingSignIn> {
        self.sign_ins().waiting(Instant::now())
    }

    fn handle_resolve_sign_in(&self, peer: &PeerIdentity, request_id: &str, approve: bool) -> Response {
        let Some(computer) = self.sign_ins().resolve(request_id, approve, &peer.username, Instant::now()) else {
            return Response::err(ErrorCode::NotFound, "This sign-in expired. Start it again on that computer.");
        };
        let (severity, action, verb) = if approve {
            (AuditSeverity::Info, "sign_in_allowed", "allowed")
        } else {
            (AuditSeverity::Warn, "sign_in_refused", "refused")
        };
        let _ = self.lock_store().append_audit(severity, &peer.username, action, &format!("{verb} a parent sign-in from '{computer}'"));
        self.emit(Event::SignInsChanged { computer: None });
        Response::ok(ResponseData::SignInResolved { computer, approved: approve })
    }

    pub fn record_unclaimed_announcement(&self, body: PairAnnounceBody) -> Result<(), String> {
        if !self.can_accept_spoke_pairing() {
            return Err("this machine is not accepting spoke pairing".to_string());
        }
        let (changed, count) = self.hub_pairing.lock().expect("hub pairing lock").record_announcement(body)?;
        if changed {
            self.emit(Event::UnclaimedDevicesChanged { count });
        }
        Ok(())
    }

    pub fn handle_pair_local_accept(&self, body: PairLocalDecisionBody) -> Result<PairPollResponse, (u16, String)> {
        if !self.can_accept_spoke_pairing() {
            return Err((403, "this machine is not accepting spoke pairing".to_string()));
        }
        let Some(code) = body.code.as_deref() else {
            return Err((400, "missing 6-digit code".to_string()));
        };
        if self.ensure_hub_token_and_enable().is_err() {
            return Err((500, "failed to prepare Hub sync token".to_string()));
        }
        // This can take seconds, so it comes before reading what the parent chose.
        let (ts_url, lan_url) = self.probe_hub_urls();
        let Some((dev, opts)) = self.hub_pairing.lock().expect("hub pairing lock").challenge_options_for(&body.device_id) else {
            return Err((404, "no active pairing request for this computer".to_string()));
        };
        let hub_url = if opts.prefer_lan || dev.transport == "lan" { lan_url.or(ts_url) } else { ts_url.or(lan_url) }
            .ok_or_else(|| (400, "Hub has no active LAN or Tailscale URL".to_string()))?;
        let device_name = opts
            .device_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 64)
            .unwrap_or(&dev.hostname)
            .to_string();
        let kids = self.children_to_connect(opts.kids, &dev.candidate_users).map_err(|e| (409, e))?;
        let sync_token = self
            .issue_device_key(Some(body.device_id.trim()), &device_name, &kids, None)
            .map_err(|e| (500, format!("failed to create this computer's sync key: {e}")))?;
        let payload = PairingGrantPayload { hub_url, sync_token, device_name, kids: kids.clone(), hub_pin: self.hub_pin() };
        let (sealed, approved_name, remaining) = self
            .hub_pairing
            .lock()
            .expect("hub pairing lock")
            .accept_local(&body.device_id, &body.nonce, code, payload)?;
        let auto_enrolled = {
            let store = self.lock_store();
            let added = self.enroll_hub_children_from_pairing(&store, &kids, &dev.candidate_users, "local-accept");
            let _ = store.append_audit(
                AuditSeverity::Info,
                "local-accept",
                "spoke_pairing_approved",
                &format!("kid's computer '{approved_name}' ({}) accepted Hub pairing request directly (kids: {kids:?}, auto_enrolled: {added:?})", body.device_id),
            );
            added
        };
        if !auto_enrolled.is_empty() {
            info!(device = %approved_name, enrolled = ?auto_enrolled, "auto-enrolled remote kid account(s) on Hub");
        }
        self.emit(Event::UnclaimedDevicesChanged { count: remaining });
        Ok(PairPollResponse { status: "approved".to_string(), grant: Some(sealed), hub_name: None })
    }

    pub fn handle_pair_local_reject(&self, body: PairLocalDecisionBody) -> Result<(), (u16, String)> {
        let count = self.hub_pairing.lock().expect("hub pairing lock").reject_local(&body.device_id, &body.nonce)?;
        self.emit(Event::UnclaimedDevicesChanged { count });
        Ok(())
    }

    pub fn poll_unclaimed_grant(&self, device_id: &str, nonce: &str) -> PairPollResponse {
        self.hub_pairing.lock().expect("hub pairing lock").poll(device_id, nonce)
    }

    /// Never offers a parent's account for a child.
    pub fn list_unclaimed_devices(&self) -> Vec<UnclaimedDevice> {
        let mut devices = self.hub_pairing.lock().expect("hub pairing lock").list_unclaimed();
        devices.iter_mut().for_each(|d| d.candidate_users.retain(|c| !self.is_parent_account(&c.username)));
        devices
    }

    /// Whether this name is a parent's: the owner, a co-guardian or an administrator of this Hub. A child who is
    /// already enrolled stays one.
    fn is_parent_account(&self, name: &str) -> bool {
        let name = name.trim();
        if self.lock_store().get_child_by_username(name).ok().flatten().is_some() {
            return false;
        }
        self.is_guardian(name) || (self.is_admin_here)(name)
    }

    /// Whether this name is the owner's or a co-guardian's.
    fn is_guardian(&self, name: &str) -> bool {
        let co_guardian = |login: &String| login.eq_ignore_ascii_case(name) || login.split('@').next().is_some_and(|user| user.eq_ignore_ascii_case(name));
        self.get_owner().is_some_and(|o| o.username.eq_ignore_ascii_case(name)) || self.get_co_guardians().iter().any(co_guardian)
    }

    /// The children a claim connects, never a parent. Without a choice these are the accounts that are no
    /// administrator's.
    fn children_to_connect(&self, chosen: Option<Vec<String>>, candidates: &[CandidateAccount]) -> Result<Vec<String>, String> {
        let nobody_to_choose = chosen.is_none() && candidates.is_empty();
        let names = chosen.unwrap_or_else(|| candidates.iter().filter(|c| !c.admin).map(|c| c.username.clone()).collect());
        let kids: Vec<String> = names.into_iter().filter(|name| name != "root" && !self.is_parent_account(name)).collect();
        if kids.is_empty() && !nobody_to_choose {
            return Err("Choose your child's account on that computer first. Vesper never chooses an administrator or a parent for you.".to_string());
        }
        Ok(kids)
    }

    pub fn activate_paired_spoke(&self, grant: &PairingGrantPayload) -> Result<(), String> {
        let PairingGrantPayload { hub_url, sync_token, device_name, kids, hub_pin } = grant;
        if !self.is_unclaimed_for_pairing() {
            return Err("machine is no longer unclaimed".to_string());
        }
        let clean_url = hub_url.trim().trim_end_matches('/');
        if !(clean_url.starts_with("https://") || clean_url.starts_with("http://")) {
            return Err("invalid hub_url in pairing grant".to_string());
        }
        if sync_token.trim().len() < 16 {
            return Err("invalid sync_token in pairing grant".to_string());
        }
        let clean_name = if device_name.trim().is_empty() {
            self.sync.device_name.clone()
        } else {
            device_name.trim().to_string()
        };

        {
            let store = self.lock_store();
            for (k, v) in [
                (SETTING_SPOKE_HUB_URL, clean_url),
                (SETTING_SPOKE_TOKEN, sync_token.trim()),
                (SETTING_SPOKE_DEVICE_NAME, clean_name.as_str()),
                (SETTING_SPOKE_ENABLED, "true"),
            ] {
                store.set_setting(k, v).map_err(|e| e.to_string())?;
            }
            store.delete_setting(SETTING_SPOKE_DEVICE_KEY).map_err(|e| e.to_string())?;
            crate::term::forget_hub(&store).map_err(|e| e.to_string())?;
            if let Some(hub) = hub_pin.as_deref().and_then(|pin| TrustedHub::new(clean_url, pin)) {
                store.set_setting(SETTING_SPOKE_TRUSTED_HUB, &serde_json::json!(hub).to_string()).map_err(|e| e.to_string())?;
            }
            for kid in kids {
                let k = kid.trim();
                if k.is_empty() || k == "root" {
                    continue;
                }
                if let Some(uid) = uid_for_username(k)
                    && uid > 0
                    && store.get_child_by_username(k).ok().flatten().is_none()
                {
                    let _ = store.add_child(uid, k, &capitalize_first(k));
                }
            }
            let _ = store.append_audit(
                AuditSeverity::Info,
                "pairing",
                "spoke_paired_to_hub",
                &format!("paired as Spoke '{clean_name}' to Hub {clean_url}"),
            );
        }
        self.wake_spoke_sync();
        Ok(())
    }

    pub fn get_web_access_status(&self) -> WebAccessStatus {
        let (lan_enabled, local_port) = self.tcp_web_binding();
        let addresses = probe_lan_ipv4_addrs();
        let mut lan_urls: Vec<String> = addresses
            .iter()
            .map(|ip| format!("http://{ip}:{local_port}"))
            .collect();
        if lan_urls.is_empty() && self.dry_run && lan_enabled {
            lan_urls.push(format!("http://127.0.0.1:{local_port}"));
        }
        let lan_problem = if !lan_enabled {
            None
        } else if self.lan_port_taken.load(Ordering::Relaxed) {
            Some(LanProblem::PortInUse)
        } else {
            crate::firewall::blocks_home_wifi(local_port, &addresses).then_some(LanProblem::Firewall)
        };
        WebAccessStatus {
            local_port,
            local_url: format!("http://127.0.0.1:{local_port}"),
            lan_enabled,
            lan_urls,
            lan_problem,
        }
    }

    pub fn issue_web_ticket(&self, actor: &str) -> (String, String) {
        let (_, port) = self.tcp_web_binding();
        let ticket = generate_random_hex(32);
        let now = Instant::now();
        let mut map = self.web_tickets.lock().expect("web tickets lock");
        map.retain(|_, (_, exp)| *exp > now);
        map.insert(ticket.clone(), (actor.to_string(), now + Duration::from_secs(WEB_TICKET_TTL_SECS)));
        let url = format!("http://127.0.0.1:{port}/#ticket={ticket}");
        (ticket, url)
    }

    /// Uses up a ticket and returns who asked for it.
    fn take_web_ticket(&self, ticket: &str) -> Option<String> {
        let now = Instant::now();
        let mut map = self.web_tickets.lock().expect("web tickets lock");
        map.retain(|_, (_, exp)| *exp > now);
        map.remove(ticket.trim()).map(|(a, _)| a)
    }

    pub fn consume_web_ticket(&self, ticket: &str) -> Option<(String, String)> {
        let actor = self.take_web_ticket(ticket)?;
        Some((self.create_web_session(&actor), actor))
    }

    /// Whether an administrator on this computer just asked for `ticket`. The console can ask for one too.
    fn is_local_admin_ticket(&self, ticket: &str) -> bool {
        self.take_web_ticket(ticket).is_some_and(|actor| !actor.contains(':'))
    }

    pub fn create_web_session(&self, actor: &str) -> String {
        let token = generate_random_hex(32);
        let now = Instant::now();
        let mut map = self.web_sessions.lock().expect("web sessions lock");
        map.retain(|_, (_, exp)| *exp > now);
        map.insert(token.clone(), (actor.to_string(), now + Duration::from_secs(WEB_SESSION_TTL_SECS)));
        token
    }

    pub fn validate_web_session(&self, token: &str) -> Option<String> {
        let now = Instant::now();
        let mut map = self.web_sessions.lock().expect("web sessions lock");
        map.retain(|_, (_, exp)| *exp > now);
        map.get(token.trim()).map(|(actor, _)| actor.clone())
    }

    pub fn revoke_web_session(&self, token: &str) {
        self.web_sessions.lock().expect("web sessions lock").remove(token.trim());
    }

    pub fn clear_all_web_sessions(&self) {
        self.web_sessions.lock().expect("web sessions lock").clear();
    }

    pub fn verify_web_pin_login(&self, pin: &str, address: Option<Ipv4Addr>) -> Result<(String, String), (u16, String)> {
        let owner_name = self.check_parent_pin(pin, address)?;
        let _ = self.lock_store().append_audit(AuditSeverity::Info, &owner_name, "web_pin_login", "guardian signed into local/LAN console with Parent PIN");
        Ok((self.create_web_session(&owner_name), owner_name))
    }

    pub fn has_parent_pin(&self) -> bool {
        self.get_setting_str(SETTING_PARENT_PIN_HASH).is_some_and(|v| !v.trim().is_empty())
    }

    /// Neither an owner nor a PIN is set, so there is nobody to ask yet.
    fn is_new_hub(&self) -> bool {
        self.get_owner().is_none() && !self.has_parent_pin()
    }

    /// The owner's own Tailscale login, and not a co-guardian or a parent's computer that was allowed in.
    fn is_owner_on_tailscale(&self, peer: &PeerIdentity) -> bool {
        let owner = self.get_owner().and_then(|o| o.tailscale_login);
        let login = peer.username.strip_prefix("tailscale:");
        owner.as_deref().zip(login).is_some_and(|(owner, login)| owner.eq_ignore_ascii_case(login.trim()))
    }

    /// Being signed in isn't enough to copy or replace this Hub, or to change its PIN or owner. That takes the
    /// Parent PIN, an administrator on this computer, or without a PIN the owner's own Tailscale sign-in.
    /// Fails with 428 when `pin` is missing, which doesn't count as a wrong one.
    pub(crate) fn confirm_owner(&self, peer: &PeerIdentity, pin: Option<&str>) -> Result<(), (u16, String)> {
        if is_local_admin(peer) {
            return Ok(());
        }
        if self.has_parent_pin() {
            let pin = pin.ok_or((428, "This needs the current Parent PIN. If you aren't asked for it, update Vesper on this computer.".to_string()))?;
            return self.check_parent_pin(pin, None).map(|_| ());
        }
        if self.is_owner_on_tailscale(peer) {
            return Ok(());
        }
        Err((403, "This Hub has no Parent PIN, so only its owner can do this, over Tailscale. Or run `vesperctl pin set` on the Hub, then use that PIN.".to_string()))
    }

    /// `ticket` is one that `vesperctl` on this computer just got for its administrator.
    fn confirm_owner_or_ticket(&self, peer: &PeerIdentity, proof: &HubProof) -> Result<(), (u16, String)> {
        if proof.ticket.as_deref().is_some_and(|t| self.is_local_admin_ticket(t)) {
            return Ok(());
        }
        self.confirm_owner(peer, proof.pin.as_deref())
    }

    pub fn export_hub(&self, peer: &PeerIdentity, proof: &HubProof) -> Result<Vec<u8>, (u16, String)> {
        self.confirm_owner_or_ticket(peer, proof)?;
        self.export_hub_snapshot_bytes().map_err(|e| (500, e))
    }

    pub fn restore_hub(&self, peer: &PeerIdentity, proof: &HubProof, db: &[u8]) -> Result<(), (u16, String)> {
        if !self.is_new_hub() {
            self.confirm_owner_or_ticket(peer, proof)?;
        }
        self.restore_hub_snapshot_bytes(db, &peer.username).map_err(|e| (400, e))
    }

    /// Checks the Parent PIN and returns the owner's name. Wrong ones count toward the console's lockout.
    pub fn check_parent_pin(&self, pin: &str, address: Option<Ipv4Addr>) -> Result<String, (u16, String)> {
        // Serialize cooldown check + Argon2id verification + failure recording so concurrent
        // HTTP bursts cannot test more than 3 guesses before the lockout activates.
        let _pin_guard = self.web_pin_lock.lock().expect("web pin lock");
        let now = Utc::now();
        let mut known: Vec<Ipv4Addr> = self.get_json_setting(SETTING_WEB_KNOWN_ADDRESSES).unwrap_or_default();
        let limit_id = match address {
            // Above every user ID, which these counts share a table with.
            Some(ip) if known.contains(&ip) => (1 << 32) + i64::from(u32::from(ip)),
            _ => WEB_AUTH_RATE_LIMIT_UID,
        };
        let (stored_hash, owner_name) = {
            let store = self.lock_store();
            let cooldown = store.pin_cooldown_remaining_secs(limit_id, now).unwrap_or(0);
            if cooldown > 0 {
                return Err((429, format!("Too many failed PIN attempts. Try again in {cooldown}s.")));
            }
            let hash = store.get_setting(SETTING_PARENT_PIN_HASH).ok().flatten();
            let owner = store
                .get_setting(SETTING_OWNER_RECORD)
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str::<OwnerRecord>(&raw).ok())
                .map(|o| o.username)
                .unwrap_or_else(|| "guardian".to_string());
            (hash, owner)
        };

        let Some(hash) = stored_hash else {
            return Err((400, "Parent PIN is not configured yet. Set one with `vesperctl pin set` or from the Guardian Console.".to_string()));
        };

        if verify_pin(pin, &hash) {
            {
                let store = self.lock_store();
                let _ = store.clear_pin_failures(limit_id);
                note_digits(&store, pin, &hash);
                if let Some(ip) = address {
                    known.retain(|k| *k != ip);
                    known.push(ip);
                    known.drain(..known.len().saturating_sub(MAX_WEB_KNOWN_ADDRESSES));
                    let _ = store.set_setting(SETTING_WEB_KNOWN_ADDRESSES, &serde_json::json!(known).to_string());
                }
            }
            return Ok(owner_name);
        }

        let outcome = {
            let store = self.lock_store();
            let out = store.record_pin_failure(limit_id, now);
            if let Ok(ref o) = out {
                let sev = if o.escalated_severe { AuditSeverity::Severe } else { AuditSeverity::Warn };
                let _ = store.append_audit(sev, "web-login", "web_pin_failed", &format!("failed Guardian Console PIN attempt ({} recent; cooldown {}s)", o.recent_failures, o.cooldown_secs));
            }
            out
        };

        if let Ok(o) = outcome
            && o.escalated_severe
        {
            self.emit(Event::SecurityAlert {
                child_uid: None,
                severity: AuditSeverity::Severe,
                action: "web_pin_failed".to_string(),
                message: format!("{} failed Guardian Console PIN attempts (locked out for {}s)", o.recent_failures, o.cooldown_secs),
            });
            return Err((429, format!("Incorrect Parent PIN. Locked out for {}s.", o.cooldown_secs)));
        }
        Err((401, "Incorrect Parent PIN.".to_string()))
    }

    pub fn get_theme(&self) -> OmarchyTheme {
        self.theme.lock().expect("theme lock").clone()
    }

    pub fn refresh_theme_if_changed(&self) -> bool {
        let owner_user = self.get_owner().map(|o| o.username);
        let next = load_active_omarchy_theme(owner_user.as_deref());
        let mut guard = self.theme.lock().expect("theme lock");
        if *guard != next {
            info!(theme = %next.name, mode = %next.mode, accent = %next.o2, "Omarchy theme changed");
            *guard = next.clone();
            drop(guard);
            self.emit(Event::ThemeChanged { theme: Box::new(next) });
            true
        } else {
            false
        }
    }

    pub fn get_owner(&self) -> Option<OwnerRecord> { self.get_json_setting(SETTING_OWNER_RECORD) }
    pub fn get_co_guardians(&self) -> Vec<String> { self.get_json_setting(SETTING_CO_GUARDIANS).unwrap_or_default() }
    /// Allows one alert about wrong PINs in ten minutes for each child, whichever laptops they were on, and for
    /// each device where Vesper can't tell who typed them.
    pub fn may_alert_wrong_pins(&self, about: String) -> bool {
        let mut last = self.wrong_pin_alerts.lock().expect("wrong pin alerts lock");
        last.retain(|_, at| at.elapsed() < Duration::from_secs(600));
        let quiet = !last.contains_key(&about);
        if quiet {
            last.insert(about, Instant::now());
        }
        quiet
    }

    pub fn get_notification_config(&self) -> NotificationConfig { self.get_json_setting(SETTING_NOTIFICATIONS).unwrap_or_default() }
    pub fn get_reward_presets(&self) -> Vec<RewardPreset> {
        self.get_json_setting::<Vec<RewardPreset>>(SETTING_REWARD_PRESETS)
            .filter(|v| !v.is_empty())
            .unwrap_or_else(default_reward_presets)
    }

    pub fn set_notification_config(&self, cfg: &NotificationConfig, actor: &str) -> Result<(), String> {
        validate_notification_config(cfg)?;
        let raw = serde_json::to_string(cfg).map_err(|e| e.to_string())?;
        let store = self.lock_store();
        store.set_setting(SETTING_NOTIFICATIONS, &raw).map_err(|e| e.to_string())?;
        let detail = if cfg.webhook_url.trim().is_empty() { "cleared outbound webhook URL" } else { "updated outbound notification webhook URL" };
        let _ = store.append_audit(AuditSeverity::Info, actor, "notifications_updated", detail);
        Ok(())
    }

    /// Runs `tailscale` and `ip`, which can take seconds, so never call it while holding the store.
    pub fn local_ssh_host_and_lan_ip(&self) -> (Option<String>, Option<String>) {
        let ts = probe_tailscale(&self.web_socket_path);
        let lan_ip = probe_lan_ipv4_addrs().into_iter().next();
        self.on_tailscale.store(ts.running && ts.serve_active, Ordering::Relaxed);
        let host = ts.dns_name.or_else(|| lan_ip.clone());
        self.local_ssh_host.lock().expect("ssh host lock").clone_from(&host);
        (host, lan_ip)
    }

    pub fn local_active_child_usernames(&self) -> Vec<String> {
        let children = self.lock_store().list_children().unwrap_or_default();
        let sessions = self.sessions.lock().expect("sessions lock");
        children.into_iter().filter(|c| sessions.get(&c.uid).is_some_and(|s| s.online && !s.locked)).map(|c| c.username).collect()
    }

    pub fn cached_local_installed_catalog(&self) -> InstalledCatalog {
        let now = Instant::now();
        {
            let guard = self.installed_apps_cache.lock().expect("installed apps cache lock");
            if let Some((at, ref catalog)) = *guard
                && now.saturating_duration_since(at) < Duration::from_secs(300)
            {
                return catalog.clone();
            }
        }
        let fresh = discover_installed_catalog();
        *self.installed_apps_cache.lock().expect("installed apps cache lock") = Some((now, fresh.clone()));
        fresh
    }

    pub fn cached_local_installed_apps(&self) -> Vec<InstalledApp> {
        self.cached_local_installed_catalog().apps
    }

    #[cfg(test)]
    pub fn set_installed_catalog_for_test(&self, catalog: InstalledCatalog) {
        *self.installed_apps_cache.lock().expect("installed apps cache lock") = Some((Instant::now(), catalog));
    }

    #[cfg(test)]
    pub fn set_installed_apps_cache_for_test(&self, apps: Vec<InstalledApp>) {
        self.set_installed_catalog_for_test(InstalledCatalog::from_apps(apps));
    }

    /// Resolves a raw grant/request target (e.g. `steam:413150`, `category:games`,
    /// `flatpak:org.vinegarhq.Sober`) to a friendly display name using the child's
    /// app rules and discovered/synced installed apps.
    pub fn resolve_target_label(&self, child_uid: Option<u32>, target: &str) -> String {
        let raw = target.trim();
        if raw.is_empty() {
            return String::new();
        }
        if let Some(uid) = child_uid {
            let rules = self.lock_store().list_app_rules(uid).unwrap_or_default();
            for r in &rules {
                let key = canonical_rule_app_key(r);
                if raw.eq_ignore_ascii_case(&key)
                    || raw == r.id
                    || raw.eq_ignore_ascii_case(&r.match_value)
                {
                    return r.label.clone();
                }
            }
        }
        for app in self.cached_local_installed_apps() {
            if canonical_installed_app_key(&app).eq_ignore_ascii_case(raw) {
                return app.label;
            }
        }
        let synced = self.lock_store().list_synced_installed_apps().unwrap_or_default();
        for app in synced {
            if canonical_installed_app_key(&app).eq_ignore_ascii_case(raw) {
                return app.label;
            }
        }
        crate::notify::format_request_target(raw)
    }

    pub fn sessions_error(&self) -> Option<String> { self.sessions_error.lock().expect("sessions error lock").clone() }

    pub fn build_setup_status(&self) -> SetupStatus { self.build_setup_status_for(None) }

    pub fn build_setup_status_for(&self, current_user: Option<&str>) -> SetupStatus {
        let (owner, pin_configured, enrolled, remote_users) = {
            let store = self.lock_store();
            let owner = store.get_setting(SETTING_OWNER_RECORD).ok().flatten().and_then(|r| serde_json::from_str::<OwnerRecord>(&r).ok());
            let pin = store.get_setting(SETTING_PARENT_PIN_HASH).ok().flatten().is_some_and(|v| !v.trim().is_empty());
            let names: HashSet<String> = store.list_children().unwrap_or_default().into_iter().map(|c| c.username).collect();
            let remote: Vec<CandidateAccount> = store
                .list_sync_devices(Utc::now())
                .unwrap_or_default()
                .into_iter()
                .flat_map(|d| d.local_users)
                .collect();
            (owner, pin, names, remote)
        };
        let mut candidate_accounts = discover_candidate_accounts(&enrolled);
        let mut seen: HashSet<String> = candidate_accounts.iter().map(|c| c.username.clone()).collect();
        for cand in remote_users {
            if cand.username.trim().is_empty()
                || cand.username == "root"
                || enrolled.contains(&cand.username)
                || self.is_parent_account(&cand.username)
            {
                continue;
            }
            if seen.insert(cand.username.clone()) {
                candidate_accounts.push(cand);
            }
        }
        candidate_accounts.sort_by(|a, b| a.username.cmp(&b.username));
        SetupStatus {
            owner,
            current_user: current_user.map(ToOwned::to_owned),
            pin_configured,
            child_count: enrolled.len(),
            tailscale: probe_tailscale(&self.web_socket_path),
            web_access: self.get_web_access_status(),
            candidate_accounts,
            dry_run: self.dry_run,
            co_guardians: self.get_co_guardians(),
            pam: probe_pam_status(),
            reward_presets: self.get_reward_presets(),
            pair_code: self.is_unclaimed_for_pairing().then(|| self.get_pair_code_info(false)),
            sessions_error: self.sessions_error(),
            hub_answer: (self.effective_sync_role() == SyncRole::Spoke).then(|| *self.hub_answer.lock().expect("hub answer lock")),
        }
    }

    /// The website policy of each child on this computer, and a fingerprint that changes when one does.
    pub(crate) fn current_web_policies(&self) -> (Vec<(u32, WebFilterPolicy)>, String) {
        let now_local = Local::now();
        let now_utc = now_local.to_utc();
        let today = now_local.date_naive();
        let today_s = today.format("%Y-%m-%d").to_string();
        let store = self.lock_store();
        let children = store.list_children().unwrap_or_default();
        let mut out = Vec::new();
        let mut fp_parts = Vec::new();
        for child in &children {
            if child.uid >= REMOTE_UID_BASE {
                continue;
            }
            fp_parts.push(child.uid.to_string());
            let mut pol = store.get_web_policy(child.uid).unwrap_or_default();
            let rules = store.list_web_rules(child.uid).unwrap_or_default();
            let holiday = store.get_child_holiday_date(child.uid).ok().flatten().as_deref() == Some(today_s.as_str());
            let (grants, fun_time) = (store.active_grants(child.uid, now_utc).unwrap_or_default(), store.get_fun_time(child.uid));
            let time_left = |rule: &AppRule, key: &str, used| evaluate_app_rule_at(rule, key, used, &grants, now_local, holiday, fun_time).allowed;
            let fun_time_left = time_left(&fun_time_rule(), FUN_TIME_KEY, store.fun_time_used_secs(child, today, &self.sync.device_id));
            for r in &rules {
                let should_block = match r.action {
                    WebRuleAction::Block => true,
                    WebRuleAction::Pause => r.paused_until.is_none_or(|t| t > now_utc),
                    WebRuleAction::Limit if r.in_fun_time() => !fun_time_left,
                    WebRuleAction::Limit => {
                        let used = store.pooled_web_usage_today_for_domain(child, today, &r.domain, &self.sync.device_id);
                        !time_left(&website_limit_rule(r), &r.domain, used)
                    }
                };
                if should_block && !pol.blocked_domains.iter().any(|d| d.eq_ignore_ascii_case(&r.domain)) {
                    pol.blocked_domains.push(r.domain.clone());
                }
            }
            pol.blocked_domains.sort();
            if pol.enabled || pol.apply_browser_policies || !pol.blocked_domains.is_empty() {
                fp_parts.push(format!(
                    "{}:{}:{}:{}:{}:{}:{}:{}",
                    child.uid,
                    pol.enabled,
                    pol.apply_browser_policies,
                    pol.block_doh_dot,
                    pol.force_safe_search,
                    pol.disable_incognito,
                    pol.disable_devtools,
                    pol.blocked_domains.join(",")
                ));
                out.push((child.uid, pol));
            }
        }
        (out, fp_parts.join("|"))
    }

    pub fn sync_web_policies(&self) {
        let (policies, fingerprint) = self.current_web_policies();
        *self.last_web_blocked_fingerprint.lock().expect("web fp lock") = fingerprint;
        apply_web_policies(&policies, self.dry_run);
        // Before the first limit too: a Firefox that opens without it follows none.
        let has_child = self.lock_store().list_children().is_ok_and(|c| c.iter().any(|c| c.uid < REMOTE_UID_BASE));
        sync_firefox_live(has_child, self.dry_run);
    }

    pub fn sync_remote_authorized_keys(&self) {
        if self.dry_run && self.remote_keys_dir == std::path::Path::new(DEFAULT_REMOTE_KEYS_DIR) {
            return;
        }
        let (entries, keys) = {
            let store = self.lock_store();
            let entries: Vec<(String, bool)> = store
                .list_children()
                .unwrap_or_default()
                .into_iter()
                .filter(|c| c.uid < REMOTE_UID_BASE)
                .map(|c| {
                    let en = store.is_child_remote_enabled(c.uid).unwrap_or(false);
                    (c.username, en)
                })
                .collect();
            (entries, store.list_remote_keys().unwrap_or_default())
        };
        let helper = remote_gliff_helper(&std::env::current_exe().unwrap_or_default());
        match sync_authorized_keys_dir(&self.remote_keys_dir, &entries, &keys, &helper) {
            Ok(lost) => lost.iter().filter_map(|name| uid_for_username(name)).for_each(|uid| self.end_remote_views(uid)),
            Err(e) => warn!("failed to sync remote authorized_keys: {e}"),
        }
        let let_in: Vec<String> = entries.into_iter().filter(|(_, on)| *on && !keys.is_empty()).map(|(name, _)| name).collect();
        self.sync_screen_service(&helper, &let_in);
    }

    /// Runs Vesper's screen service while a parent can view somebody here, with the firewall open to homes for it.
    fn sync_screen_service(&self, helper: &str, let_in: &[String]) {
        if self.dry_run {
            return;
        }
        let _changing = self.firewall_change.lock().expect("firewall lock");
        let ran = self.screen_host_key().is_some();
        if let Err(e) = crate::remote::sync_screen_service(std::path::Path::new(SCREEN_DIR), &self.remote_keys_dir, helper, let_in) {
            warn!("could not change the screen service: {e}");
        }
        let runs = self.screen_host_key().is_some();
        let (action, what) = if runs { ("firewall_opened", "let home networks through the firewall to") } else { ("firewall_closed", "removed Vesper's firewall rules for") };
        self.audit_firewall("system", vesper_common::protocol::REMOTE_SSH_PORT, action, what, crate::firewall::set_screen(runs, &probe_lan_ipv4_addrs()));
        if runs && !ran {
            self.wake_spoke_sync(); // A parent may be waiting for the key.
        } else if ran && !runs {
            // A view that was just opening may have closed without saying so.
            let children = self.lock_store().list_children().unwrap_or_default();
            children.iter().for_each(|c| self.end_remote_views(c.uid));
        }
    }

    /// A parent's computer added this key itself. Signing it out removes the key too.
    pub fn link_remote_key(&self, key_id: &str, token: &str) {
        if let Some(rec) = self.authenticate_guardian_token(token) {
            let _ = self.lock_store().link_remote_key(key_id, &rec.id);
        }
    }

    pub fn screen_host_key(&self) -> Option<String> {
        if self.dry_run { None } else { crate::remote::screen_host_key(std::path::Path::new(SCREEN_DIR)) }
    }

    pub fn screen_service_wanted(&self) -> bool {
        let store = self.lock_store();
        !store.list_remote_keys().unwrap_or_default().is_empty()
            && store.list_children().unwrap_or_default().iter().any(|c| c.uid < REMOTE_UID_BASE && store.is_child_remote_enabled(c.uid).unwrap_or(false))
    }

    /// Ends open views of a child's screen, for access that a parent took away. The notice on the child's bar goes
    /// once the view has closed.
    pub fn end_remote_views(&self, uid: u32) {
        if !end_views(uid, &ProcfsProvider { dry_run: self.dry_run }) {
            while self.forget_remote_session(uid, None).is_some() {}
        }
    }

    /// Takes one view off the record: this parent's oldest, or any. The child's bar then names whoever is left.
    fn forget_remote_session(&self, uid: u32, from: Option<(&str, Option<&str>)>) -> Option<ActiveRemoteSession> {
        let (ended, left) = {
            let mut all = self.remote_sessions.lock().expect("remote sessions lock");
            let views = all.get_mut(&uid)?;
            let which = views.iter().position(|v| from.is_none_or(|f| f == (v.guardian_name.as_str(), v.peer.as_deref())))?;
            (views.remove(which), views.last().cloned())
        };
        let shown = left.as_ref().unwrap_or(&ended);
        self.emit(Event::RemoteSessionChanged {
            child_uid: uid, username: shown.username.clone(), active: left.is_some(),
            guardian_name: shown.guardian_name.clone(), peer: shown.peer.clone(),
        });
        Some(ended)
    }

    /// Writes that a view opened or closed to Activity, at most 40 times an hour for each child.
    fn log_view(&self, store: &Store, uid: u32, guardian: &str, action: &str, detail: &str) {
        let mut all = self.views_logged.lock().expect("views logged lock");
        let (since, count) = all.entry(uid).or_insert((Instant::now(), 0));
        if since.elapsed() >= Duration::from_secs(3600) {
            (*since, *count) = (Instant::now(), 0);
        }
        *count = count.saturating_add(1);
        if *count <= 40 {
            let more = if *count == 40 { ". More views in the next hour aren't listed" } else { "" };
            let _ = store.append_audit(AuditSeverity::Info, guardian, action, &format!("{detail}{more}"));
        }
    }

    /// Who is viewing each child's screen on this computer.
    pub fn open_remote_views(&self) -> Vec<ActiveRemoteSession> {
        self.remote_sessions.lock().expect("remote sessions lock").values().filter_map(|v| v.last().cloned()).collect()
    }

    /// Hub: remembers who is viewing a child's screen on a laptop, and tells the console when that changes.
    /// Only parents see this. The child's bar on another computer must not say that its screen is being viewed.
    pub fn record_device_views(&self, device_id: &str, reported: &[ActiveRemoteSession]) {
        let children = self.lock_store().list_children().unwrap_or_default();
        let views: Vec<_> = children
            .into_iter()
            .filter_map(|c| {
                let v = reported.iter().find(|v| v.username == c.username)?;
                Some(ActiveRemoteSession {
                    child_uid: c.uid,
                    username: c.username,
                    guardian_name: validate_guardian_label(&v.guardian_name).unwrap_or_else(|_| "Guardian".to_string()),
                    peer: sanitize_remote_peer(v.peer.clone()),
                    started_at: v.started_at,
                })
            })
            .collect();
        let previous = {
            let mut all = self.device_views.lock().expect("device views lock");
            if views.is_empty() { all.remove(device_id) } else { all.insert(device_id.to_string(), views.clone()) }
        }
        .unwrap_or_default();
        for (these, others, active) in [(&previous, &views, false), (&views, &previous, true)] {
            for v in these.iter().filter(|v| !others.iter().any(|o| (o.child_uid, &o.guardian_name) == (v.child_uid, &v.guardian_name))) {
                self.emit(Event::RemoteSessionChanged {
                    child_uid: v.child_uid, username: v.username.clone(), active,
                    guardian_name: v.guardian_name.clone(), peer: v.peer.clone(),
                });
            }
        }
    }

    pub fn build_remote_status(&self) -> RemoteStatus {
        let env = probe_remote_environment();
        let (host, lan_ip) = self.local_ssh_host_and_lan_ip();
        let host_key_here = self.screen_host_key();
        let needs_here = env.needs(host.as_deref(), lan_ip.as_deref(), (self.screen_service_wanted(), host_key_here.is_some()));
        let using_here = self.local_active_child_usernames();
        let name_here = self.effective_device_name();
        let (keys, rows, devices) = {
            let store = self.lock_store();
            let keys = store.list_remote_keys().unwrap_or_default();
            let rows: Vec<(ChildRecord, bool)> = store
                .list_children()
                .unwrap_or_default()
                .into_iter()
                .map(|c| {
                    let en = store.is_child_remote_enabled(c.uid).unwrap_or(false);
                    (c, en)
                })
                .collect();
            (keys, rows, store.list_sync_devices(Utc::now()).unwrap_or_default())
        };
        let newest_key = keys.iter().map(|k| k.created_at).max();
        let account_problem = |(locked, expired): (bool, bool), computer: &str, c: &ChildRecord| {
            locked.then(|| locked_password_problem(computer, &c.display_name, &c.username))
                .or_else(|| expired.then(|| expired_account_problem(computer, &c.display_name, &c.username)))
        };
        let computers = |c: &ChildRecord, enabled: bool| {
            let here = (c.uid < REMOTE_UID_BASE).then(|| RemoteComputer {
                device_name: name_here.clone(),
                host: host.clone(),
                online: true,
                in_use: using_here.contains(&c.username),
                problem: remote_problem(&name_here, host.as_deref(), Some(&needs_here))
                    .or_else(|| account_problem(refused_account(&c.username), &name_here, c)),
                getting_ready: enabled && host_key_here.is_none(),
                host_key: host_key_here.clone(),
            });
            let has_child = |d: &&DeviceRecord| {
                d.platform == DevicePlatform::Linux
                    && !d.unconfirmed_children.contains(&c.username)
                    && (d.active_users.contains(&c.username) || d.local_users.iter().any(|u| u.username == c.username))
            };
            let paired = devices.iter().filter(has_child).map(|d| {
                let host = d.ssh_host.clone().or_else(|| d.lan_ip.clone());
                let needs = d.remote_needs.clone().or_else(|| d.gliff_ready.then(Vec::new));
                let behind = d.remote_host_key.is_none() || newest_key.is_some_and(|t| d.last_seen <= t);
                RemoteComputer {
                    getting_ready: enabled && d.remote_needs.is_some() && behind,
                    host_key: d.remote_host_key.clone(),
                    device_name: d.device_name.clone(),
                    problem: remote_problem(&d.device_name, host.as_deref(), needs.as_deref()).or_else(|| {
                        let account = d.local_users.iter().find(|u| u.username == c.username)?;
                        account_problem((account.password_locked, account.account_expired), &d.device_name, c)
                    }),
                    host,
                    online: d.online,
                    in_use: d.online && d.active_users.contains(&c.username),
                }
            });
            let mut all: Vec<_> = here.into_iter().chain(paired).collect();
            all.sort_by_key(|p| (!p.in_use, !p.online));
            all
        };
        let active_map = self.remote_sessions.lock().expect("remote sessions lock");
        let device_views = self.device_views.lock().expect("device views lock");
        let viewed_elsewhere = |c: &ChildRecord| {
            devices.iter().filter(|d| d.online).find_map(|d| device_views.get(&d.device_id)?.iter().find(|v| v.child_uid == c.uid).cloned())
        };
        let children = rows
            .into_iter()
            .map(|(c, enabled)| RemoteChildAccess {
                computers: Some(computers(&c, enabled)),
                active_session: active_map.get(&c.uid).and_then(|v| v.last().cloned()).or_else(|| viewed_elsewhere(&c)),
                username: c.username,
                display_name: c.display_name,
                enabled,
            })
            .collect();
        RemoteStatus {
            gliff_server_installed: env.gliff_server_installed,
            gliff_client_installed: env.gliff_client_installed,
            sshd_active: env.sshd_active,
            sshd_config_installed: env.sshd_config_installed,
            tailscale_host: host.filter(|h| Some(h) != lan_ip.as_ref()),
            keys,
            children,
        }
    }

    /// On a paired Spoke, scopes a non-root enrolled child (such as a single-user Omarchy laptop
    /// user in `wheel`) down to child privileges so both IPC requests and event subscriptions stay
    /// isolated to that child's own account.
    pub fn effective_peer(&self, peer: &PeerIdentity) -> PeerIdentity {
        if peer.is_admin
            && peer.uid != 0
            && self.effective_sync_role() == SyncRole::Spoke
            && !matches!(self.lock_store().get_child_by_uid(peer.uid), Ok(None))
        {
            PeerIdentity { is_admin: false, ..peer.clone() }
        } else {
            peer.clone()
        }
    }

    pub fn handle_request(&self, peer: &PeerIdentity, req: Request) -> Response {
        let effective_peer = self.effective_peer(peer);
        let peer = &effective_peer;
        if let Err(msg) = authorize(peer, &req) {
            warn!(uid = peer.uid, user = %peer.username, "denied unauthorized IPC request: {msg}");
            return Response::err(ErrorCode::Forbidden, msg);
        }
        if !crate::term::only_reads(&req)
            && let Some(why) = self.stopped()
            && !(why == Stopped::Replaced && crate::term::allowed_when_replaced(peer, &req))
        {
            return Response::err(ErrorCode::Conflict, why.message());
        }

        let changes = peer.is_admin && !crate::term::only_reads(&req);
        let response = self.answer(peer, req);
        if changes && matches!(response, Response::Ok { .. }) {
            self.note_change();
        }
        response
    }

    fn answer(&self, peer: &PeerIdentity, req: Request) -> Response {
        match req {
            Request::Ping => Response::ok(ResponseData::Pong {
                version: env!("CARGO_PKG_VERSION").to_string(),
                uptime_secs: self.started_at.elapsed().as_secs(),
            }),
            Request::SubscribeEvents => Response::ok(ResponseData::Subscribed),
            Request::GetStatus { username } => self.handle_get_status(peer, username),
            Request::CheckLogin { username } => self.handle_check_login(&username),
            Request::SubmitRequest { kind, target, requested_mins, note } => {
                self.handle_submit_request(peer, kind, target, requested_mins, note)
            }
            Request::VerifyPinUnlock { pin, grant_mins, username, target } => {
                self.handle_verify_pin_unlock(peer, &pin, grant_mins, username.as_deref(), target.as_deref())
            }
            Request::AddChild { username, uid, display_name } => self.handle_add_child(peer, &username, uid, display_name),
            Request::RemoveChild { username } => self.handle_remove_child(peer, &username),
            Request::ListChildren => self.lock_store().list_children().map_or_else(db_err, |children| Response::ok(ResponseData::Children { children })),
            Request::CheckRootAccess => {
                let children = self.lock_store().list_children().unwrap_or_default();
                let children = children.into_iter().filter_map(|c| Some((c.username.clone(), crate::root_access::check(&c.username)?))).collect();
                Response::ok(ResponseData::RootAccess { children })
            }
            Request::SetSchedule { username, schedules } => self.handle_set_schedule(peer, &username, &schedules),
            Request::GetSchedule { username } => self.with_child(&username, |store, c| {
                store.get_schedules(c.uid).map(|schedules| ResponseData::Schedules { username: c.username, schedules })
            }),
            Request::GrantTime { username, kind, minutes, target, reason } => {
                self.handle_grant_time(peer, &username, kind, minutes, target, reason)
            }
            Request::LockChild { username, minutes } => self.handle_lock_child(peer, &username, minutes),
            Request::UnlockChild { username } => self.handle_unlock_child(peer, &username),
            Request::ListRequests { include_resolved } => {
                self.lock_store().list_requests(include_resolved).map_or_else(db_err, |requests| Response::ok(ResponseData::Requests { requests }))
            }
            Request::ResolveRequest { request_id, approve, override_mins } => {
                self.handle_resolve_request(peer, &request_id, approve, override_mins)
            }
            Request::SetParentPin { pin, current_pin } => self.handle_set_pin(peer, &pin, current_pin.as_deref()),
            Request::GetReport { username, days } => self.with_child(&username, |store, c| {
                store.usage_report_for_device(&c, days, Some(&self.sync.device_id)).map(ResponseData::Report)
            }),
            Request::GetAudit { limit } => {
                self.lock_store().recent_audit(limit).map_or_else(db_err, |entries| Response::ok(ResponseData::Audit { entries }))
            }
            Request::AddAppRule { username, label, match_type, match_value, action, daily_limit_mins, allowed_day_mask, allowed_window } => {
                self.handle_add_app_rule(peer, &username, &label, match_type, &match_value, action, daily_limit_mins, allowed_day_mask, allowed_window)
            }
            Request::RemoveAppRule { rule_id } => {
                let store = self.lock_store();
                match store.remove_app_rule(&rule_id) {
                    Ok(()) => {
                        let _ = store.append_audit(AuditSeverity::Info, &peer.username, "app_rule_removed", &format!("removed app rule {rule_id}"));
                        Response::ok(ResponseData::AppRuleRemoved { rule_id })
                    }
                    Err(e) => db_err(e),
                }
            }
            Request::ListAppRules { username } => self.with_child(&username, |store, c| {
                store.list_app_rules(c.uid).map(|rules| ResponseData::AppRules { username: c.username, rules })
            }),
            Request::GetAppUsage { username, days } => self.with_child(&username, |store, c| {
                store.pooled_app_usage_since(&c, days, &self.sync.device_id).map(|mut usage| {
                    usage.retain(|u| u.app_key != FUN_TIME_KEY);
                    ResponseData::AppUsage { username: c.username, days: usage }
                })
            }),
            Request::DiscoverApps => self.handle_discover_apps(),
            Request::GetWebPolicy { username } => self.with_child(&username, |store, c| {
                store.get_web_policy(c.uid).map(|policy| ResponseData::WebPolicy { username: c.username, policy })
            }),
            Request::SetWebPolicy { username, policy } => self.handle_set_web_policy(peer, &username, policy),
            Request::ListWebRules { username } => self.with_child(&username, |store, c| {
                store.list_web_rules(c.uid).map(|rules| ResponseData::WebRules { username: c.username, rules })
            }),
            Request::UpsertWebRule { username, domain, action, daily_limit_mins, pause_mins } => {
                self.handle_upsert_web_rule(peer, &username, &domain, action, daily_limit_mins, pause_mins)
            }
            Request::SetBedtimeLogout { username, enabled } => self.handle_set_bedtime_logout(peer, username, enabled),
            Request::SetBedtimeNoLogin { username, enabled } => self.handle_set_bedtime_no_login(peer, username, enabled),
            Request::SetFunTime { username, fun_time } => self.handle_set_fun_time(peer, username, fun_time),
            Request::RemoveWebRule { rule_id } => {
                let removed = match self.lock_store().remove_web_rule(&rule_id) {
                    Ok(ok) => ok,
                    Err(e) => return db_err(e),
                };
                if removed {
                    let _ = self.lock_store().append_audit(AuditSeverity::Info, &peer.username, "web_rule_removed", &format!("removed website rule {rule_id}"));
                    self.sync_web_policies();
                    Response::ok(ResponseData::WebRuleRemoved { rule_id })
                } else {
                    Response::err(ErrorCode::NotFound, format!("web rule '{rule_id}' not found"))
                }
            }
            Request::GetWebActivity { username, days } => self.with_child(&username, |store, c| {
                let domains = store.pooled_web_usage_since(&c, days, &self.sync.device_id)?;
                let visits = store.pooled_web_visits_since(&c, days, &self.sync.device_id, 120)?;
                let rules = store.list_web_rules(c.uid)?;
                Ok(ResponseData::WebActivity { username: c.username, domains, visits, rules })
            }),
            Request::SyncStatus => {
                let (role, hub_url, device_name) = (self.effective_sync_role(), self.effective_sync_hub_url(), self.effective_device_name());
                let mut devices = self.lock_store().list_sync_devices(Utc::now()).unwrap_or_default();
                // The parent page offers these accounts as children.
                devices.iter_mut().for_each(|d| d.local_users.retain(|u| !self.is_parent_account(&u.username)));
                let redirect_hub_url = self.effective_redirect_hub_url();
                Response::ok(ResponseData::SyncStatus {
                    role,
                    device_id: self.sync.device_id.clone(),
                    device_name,
                    hub_url,
                    devices,
                    redirect_hub_url,
                })
            }
            Request::GetSetupStatus => Response::ok(ResponseData::SetupStatus(Box::new(self.build_setup_status_for(Some(&peer.username))))),
            Request::ConfigureTailscale { https_port, disable } => match configure_tailscale_serve(&self.web_socket_path, https_port, disable, self.dry_run) {
                Ok(_) => {
                    let _ = self.lock_store().append_audit(
                        AuditSeverity::Info,
                        &peer.username,
                        if disable { "tailscale_serve_disabled" } else { "tailscale_serve_configured" },
                        &format!("{} Tailscale Serve on HTTPS port {https_port}", if disable { "disabled" } else { "enabled" }),
                    );
                    Response::ok(ResponseData::SetupStatus(Box::new(self.build_setup_status_for(Some(&peer.username)))))
                }
                Err(e) => Response::err(ErrorCode::BadRequest, e),
            },
            Request::ClaimOwner { display_name, tailscale_login, pin, enable_tailscale, https_port, current_pin } => {
                self.handle_claim_owner(peer, display_name, tailscale_login, pin, enable_tailscale.then_some(https_port), current_pin.as_deref())
            }
            Request::GetRemoteStatus => Response::ok(ResponseData::RemoteStatus(Box::new(self.build_remote_status()))),
            Request::AddRemoteKey { label, public_key } => self.handle_add_remote_key(peer, &label, &public_key),
            Request::RemoveRemoteKey { key_id } => self.handle_remove_remote_key(peer, &key_id),
            Request::SetChildRemote { username, enabled } => self.handle_set_child_remote(peer, &username, enabled),
            Request::RemoteSessionStart { guardian_name, peer: p } => self.handle_remote_session_start(peer, &guardian_name, p),
            Request::RemoteSessionEnd { guardian_name, peer: p } => self.handle_remote_session_end(peer, &guardian_name, p),
            Request::GetMaintStatus => Response::ok(ResponseData::MaintStatus(Box::new(self.build_maint_overview()))),
            Request::RunMaintJob { device_id, action, source, package_name } => {
                self.handle_run_maint_job(peer, device_id, action, source, package_name)
            }
            Request::SendMaintJobNow { job_id } => self.handle_send_maint_job_now(peer, &job_id),
            Request::GetMaintJobLog { job_id } => self.handle_get_maint_job_log(&job_id),
            Request::EnterPin { .. } => Response::err(ErrorCode::Forbidden, "only Vesper's tray can ask for this"),
            Request::ReceiveHub { .. } => Response::err(ErrorCode::Forbidden, "run this on the computer that becomes the Hub"),
            Request::GetHubMove => crate::hub_receive::status(self),
            Request::IssueWebTicket => {
                let (ticket, url) = self.issue_web_ticket(&peer.username);
                Response::ok(ResponseData::WebTicket { ticket, url })
            }
            Request::SetLanWeb { enabled, port } => self.handle_set_lan_web(peer, enabled, port),
            Request::PrepareHubPairing { device_name, kids } => self.handle_prepare_hub_pairing(peer, device_name.as_deref(), &kids),
            Request::RemoveSyncDevice { device_id } => self.handle_remove_sync_device(peer, &device_id),
            Request::ConfirmDeviceChild { device_id, username } => self.handle_confirm_device_child(peer, &device_id, &username),
            Request::RotateSyncToken => self.handle_rotate_sync_token(peer),
            Request::LockAllChildren { minutes, reason } => self.handle_lock_all_children(peer, minutes, reason),
            Request::UnlockAllChildren => self.handle_unlock_all_children(peer),
            Request::SetFocusMode { username, minutes, pause_budget, reason } => {
                self.handle_set_focus_mode(peer, &username, minutes, pause_budget, reason)
            }
            Request::AddCoGuardian { login } => self.handle_add_co_guardian(peer, &login),
            Request::RemoveCoGuardian { login } => self.handle_remove_co_guardian(peer, &login),
            Request::SetRewardPresets { presets } => self.handle_set_reward_presets(peer, presets),
            Request::SetHolidayToday { username, enabled } => self.handle_set_holiday_today(peer, username.as_deref(), enabled),
            Request::ExportConfig => self.handle_export_config(peer),
            Request::ImportConfig { backup } => self.handle_import_config(peer, *backup),
            Request::GetPairCode { refresh } => Response::ok(ResponseData::PairCode(self.get_pair_code_info(refresh))),
            Request::JoinHubManual { hub_url } => self.handle_join_hub_manual(&hub_url),
            Request::ListUnclaimedDevices => Response::ok(ResponseData::UnclaimedDevices { devices: self.list_unclaimed_devices() }),
            Request::ChallengeUnclaimedDevice { device_id, device_name, kids, prefer_lan, keep_code, kids_chosen } => {
                let hub_name = self.effective_device_name();
                let opts = ChallengeOptions { device_name, kids: (kids_chosen || keep_code || !kids.is_empty()).then_some(kids), prefer_lan };
                let result = {
                    let mut pairing = self.hub_pairing.lock().expect("hub pairing lock");
                    if keep_code { pairing.change_options(&device_id, opts) } else { pairing.challenge(&device_id, &hub_name, opts) }
                };
                match result {
                    Ok(count) => {
                        self.emit(Event::UnclaimedDevicesChanged { count });
                        Response::ok(ResponseData::PairingChallenged { device_id })
                    }
                    Err((404, msg)) => Response::err(ErrorCode::NotFound, msg),
                    Err((_, msg)) => Response::err(ErrorCode::BadRequest, msg),
                }
            }
            Request::AcceptPairingChallenge => self.handle_accept_pairing_challenge(),
            Request::RejectPairingChallenge => self.handle_reject_pairing_challenge(),
            Request::ApproveUnclaimedDevice { device_id, code, device_name, kids, prefer_lan } => {
                self.handle_approve_unclaimed_device(peer, &device_id, &code, device_name.as_deref(), kids, prefer_lan)
            }
            Request::ListFocusWindows { username } => self.with_child(&username, |store, c| {
                store.list_focus_windows(c.uid).map(|windows| ResponseData::FocusWindows { username: c.username, windows })
            }),
            Request::AddFocusWindow { username, label, day_mask, window, pause_budget } => {
                self.handle_add_focus_window(peer, &username, &label, day_mask, &window, pause_budget)
            }
            Request::RemoveFocusWindow { window_id } => {
                let store = self.lock_store();
                match store.remove_focus_window(&window_id) {
                    Ok(()) => {
                        let _ = store.append_audit(AuditSeverity::Info, &peer.username, "focus_window_removed", &format!("removed focus window {window_id}"));
                        Response::ok(ResponseData::FocusWindowRemoved { window_id })
                    }
                    Err(e) => db_err(e),
                }
            }
            Request::AdjustTimeBank { username, delta_mins, reason } => {
                self.handle_adjust_time_bank(peer, &username, delta_mins, reason)
            }
            Request::RedeemTimeBank { minutes, username } => {
                self.handle_redeem_time_bank(peer, username.as_deref(), minutes)
            }
            Request::UpdateAllDevices { only_outdated } => self.handle_update_all_devices(peer, only_outdated),
            Request::SetAutoUpdate { enabled, only_when_idle, include_spokes } => {
                self.handle_set_auto_update(peer, AutoUpdatePolicy { enabled, only_when_idle, include_spokes })
            }
            Request::CheckVesperRelease => self.handle_check_vesper_release(),
            Request::UnpairSpoke { keep_children } => self.handle_unpair_spoke(peer, keep_children),
            Request::CreateGuardianToken { label } => self.handle_create_guardian_token(peer, &label),
            Request::ListGuardianTokens => self.lock_store().list_guardian_tokens().map_or_else(
                db_err,
                |tokens| Response::ok(ResponseData::GuardianTokens { tokens }),
            ),
            Request::RevokeGuardianToken { token_id } => self.handle_revoke_guardian_token(peer, &token_id),
            Request::ResolveSignIn { request_id, approve } => self.handle_resolve_sign_in(peer, &request_id, approve),
            Request::SetSpokeRedirect { new_hub_url } => self.handle_set_spoke_redirect(peer, new_hub_url.as_deref()),
            Request::SetSpokeHubUrl { hub_url } => self.handle_set_spoke_hub_url(peer, &hub_url),
            Request::PublishLocalAiHost { host, dns, key, models } => {
                self.handle_publish_local_ai_host(peer, &host, &dns, &key, &models)
            }
            Request::ReportLocalAiHost { report } => self.handle_report_local_ai_host(&report),
            Request::ClearLocalAiHost => self.handle_clear_local_ai_host(peer),
            Request::SetChildLocalAi { username, policy } => {
                self.handle_set_child_local_ai(peer, &username, &policy)
            }
            Request::GetLocalAiAdminStatus => {
                Response::ok(ResponseData::LocalAiAdminStatus(Box::new(self.build_local_ai_admin_status())))
            }
            Request::GetMyLocalAiGrant => self.handle_get_my_local_ai_grant(peer),
            Request::LockScreenShown => self.handle_lock_screen_shown(peer),
            Request::LockScreenWaiting { reason } => self.handle_lock_screen_waiting(peer, reason),
            Request::TrayRunning { version } => self.handle_tray_running(peer, &version),
        }
    }

    /// The child whose own tray is asking: a command the desktop shell started, running as that child.
    fn child_of_tray(&self, peer: &PeerIdentity) -> Result<ChildRecord, Box<Response>> {
        let child = self.lock_store().get_child_by_uid(peer.uid).ok().flatten().filter(|c| c.uid < REMOTE_UID_BASE && c.username == peer.username);
        let child = child.ok_or_else(|| Box::new(Response::err(ErrorCode::Forbidden, "only a child's own Vesper tray can report this")))?;
        if !(self.started_by_shell)(peer.pid, peer.uid) {
            return Err(Box::new(Response::err(ErrorCode::Forbidden, "only Vesper's tray can report this")));
        }
        Ok(child)
    }

    fn handle_tray_running(&self, peer: &PeerIdentity, version: &str) -> Response {
        let child = match self.child_of_tray(peer) {
            Ok(child) => child,
            Err(refusal) => return *refusal,
        };
        let Some(version) = plain_version(version) else {
            return Response::err(ErrorCode::BadRequest, "that is not a version");
        };
        self.trays_running.lock().expect("trays lock").insert(child.uid, (Instant::now(), version));
        Response::ok(ResponseData::LockScreenNoted)
    }

    /// The oldest version among the trays that reported lately. Trays report every five minutes.
    pub fn running_tray(&self) -> Option<String> {
        let mut trays = self.trays_running.lock().expect("trays lock");
        trays.retain(|_, (at, _)| at.elapsed() < TRAY_REPORT_LASTS);
        trays.values().map(|(_, v)| v).min_by_key(|v| parse_semver_triple(v)).cloned()
    }

    fn handle_lock_screen_shown(&self, peer: &PeerIdentity) -> Response {
        let child = match self.child_of_tray(peer) {
            Ok(child) => child,
            Err(refusal) => return *refusal,
        };
        let session = (self.tray_session)(peer.pid, peer.uid);
        self.lock_screen_seen.lock().expect("lock screen lock").insert(child.uid, (Instant::now(), session));
        self.lock_screen_problems.lock().expect("lock problems lock").remove(&child.uid);
        if let Err(e) = self.lock_store().note_tray_confirms_lock(child.uid) {
            return db_err(e);
        }
        Response::ok(ResponseData::LockScreenNoted)
    }

    fn handle_lock_screen_waiting(&self, peer: &PeerIdentity, reason: LockScreenProblem) -> Response {
        let child = match self.child_of_tray(peer) {
            Ok(child) => child,
            Err(refusal) => return *refusal,
        };
        self.lock_screen_problems.lock().expect("lock problems lock").insert(child.uid, reason);
        Response::ok(ResponseData::LockScreenNoted)
    }

    fn with_child<F>(&self, username: &str, f: F) -> Response
    where
        F: FnOnce(&Store, ChildRecord) -> Result<ResponseData, DbError>,
    {
        let store = self.lock_store();
        let child = match require_child(&store, username) {
            Ok(c) => c,
            Err(resp) => return *resp,
        };
        f(&store, child).map_or_else(db_err, Response::ok)
    }

    fn handle_discover_apps(&self) -> Response {
        let fresh = discover_installed_catalog();
        *self.installed_apps_cache.lock().expect("installed apps cache lock") =
            Some((Instant::now(), fresh.clone()));
        let mut apps = fresh.apps;
        let mut seen: HashSet<(AppMatchType, String, Option<String>)> = apps
            .iter()
            .map(|a| (a.match_type, a.match_value.clone(), a.device_name.clone()))
            .collect();
        let synced = self.lock_store().list_synced_installed_apps().unwrap_or_default();
        for app in synced {
            let local_key = (app.match_type, app.match_value.clone(), None);
            let spoke_key = (app.match_type, app.match_value.clone(), app.device_name.clone());
            if !seen.contains(&local_key) && seen.insert(spoke_key) {
                apps.push(app);
            }
        }
        apps.sort_by_key(|a| a.label.to_ascii_lowercase());
        Response::ok(ResponseData::InstalledApps { apps })
    }

    fn handle_set_web_policy(
        &self,
        peer: &PeerIdentity,
        username: &str,
        policy: vesper_common::protocol::WebFilterPolicy,
    ) -> Response {
        if let Err(msg) = validate_web_policy(&policy) {
            return Response::err(ErrorCode::BadRequest, msg);
        }
        let child_username = {
            let store = self.lock_store();
            let child = match require_child(&store, username) {
                Ok(c) => c,
                Err(resp) => return *resp,
            };
            if let Err(e) = store.set_web_policy(child.uid, &policy) {
                return db_err(e);
            }
            let _ = store.append_audit(
                AuditSeverity::Info,
                &peer.username,
                "web_policy_updated",
                &format!("enabled={} dns={} for {}", policy.enabled, policy.dns_server.as_deref().unwrap_or("none"), child.username),
            );
            child.username
        };
        self.sync_web_policies();
        Response::ok(ResponseData::WebPolicy { username: child_username, policy })
    }

    fn handle_upsert_web_rule(
        &self,
        peer: &PeerIdentity,
        username: &str,
        domain: &str,
        action: WebRuleAction,
        daily_limit_mins: Option<u32>,
        pause_mins: Option<u32>,
    ) -> Response {
        let clean_domain = match normalize_rule_domain(domain) {
            Ok(d) => d,
            Err(e) => return Response::err(ErrorCode::BadRequest, e),
        };
        if action == WebRuleAction::Limit && daily_limit_mins.is_some_and(|m| m == 0 || m > 1440) {
            return Response::err(ErrorCode::BadRequest, "daily_limit_mins must be between 1 and 1440, or left out to use Fun time");
        }
        let paused_until = match action {
            WebRuleAction::Pause => pause_mins
                .filter(|&m| m > 0)
                .map(|m| Utc::now() + ChronoDuration::minutes(i64::from(m.min(7 * 24 * 60)))),
            _ => None,
        };
        let limit_mins = if action == WebRuleAction::Limit { daily_limit_mins } else { None };
        let rule = {
            let store = self.lock_store();
            let child = match require_child(&store, username) { Ok(c) => c, Err(r) => return *r };
            let r = match store.upsert_web_rule(child.uid, &clean_domain, action, limit_mins, paused_until) {
                Ok(r) => r,
                Err(e) => return db_err(e),
            };
            let detail = match action {
                WebRuleAction::Block => format!("banned {clean_domain} for {}", child.username),
                WebRuleAction::Pause => match pause_mins {
                    Some(m) => format!("paused {clean_domain} for {m}m for {}", child.username),
                    None => format!("paused {clean_domain} for {}", child.username),
                },
                WebRuleAction::Limit => match limit_mins {
                    Some(m) => format!("limited {clean_domain} to {m}m/day for {}", child.username),
                    None => format!("put {clean_domain} in Fun time for {}", child.username),
                },
            };
            let _ = store.append_audit(AuditSeverity::Info, &peer.username, "web_rule_updated", &detail);
            r
        };
        self.sync_web_policies();
        Response::ok(ResponseData::WebRule(rule))
    }

    fn handle_set_bedtime_logout(&self, peer: &PeerIdentity, username: String, enabled: bool) -> Response {
        {
            let store = self.lock_store();
            let child = match require_child(&store, &username) { Ok(c) => c, Err(r) => return *r };
            if let Err(e) = store.set_bedtime_logout(child.uid, enabled) {
                return db_err(e);
            }
            let detail = format!("turned bedtime log-out {} for {username}", if enabled { "on" } else { "off" });
            let _ = store.append_audit(AuditSeverity::Info, &peer.username, "bedtime_logout_updated", &detail);
        }
        self.handle_get_status(peer, Some(username))
    }

    fn handle_set_bedtime_no_login(&self, peer: &PeerIdentity, username: String, enabled: bool) -> Response {
        {
            let store = self.lock_store();
            let child = match require_child(&store, &username) { Ok(c) => c, Err(r) => return *r };
            if let Err(e) = store.set_bedtime_no_login(child.uid, enabled) {
                return db_err(e);
            }
            let detail = format!("turned stopping {username} from signing in at bedtime {}", if enabled { "on" } else { "off" });
            let _ = store.append_audit(AuditSeverity::Info, &peer.username, "bedtime_no_login_updated", &detail);
        }
        self.handle_get_status(peer, Some(username))
    }

    fn handle_set_fun_time(&self, peer: &PeerIdentity, username: String, fun_time: FunTime) -> Response {
        if fun_time.weekday_mins > 1440 || fun_time.weekend_mins > 1440 {
            return Response::err(ErrorCode::BadRequest, "Fun time must be between 0 and 1440 minutes a day");
        }
        {
            let store = self.lock_store();
            let child = match require_child(&store, &username) { Ok(c) => c, Err(r) => return *r };
            if let Err(e) = store.set_fun_time(child.uid, fun_time) {
                return db_err(e);
            }
            let detail = format!("set Fun time to {}m on weekdays and {}m on weekends for {username}", fun_time.weekday_mins, fun_time.weekend_mins);
            let _ = store.append_audit(AuditSeverity::Info, &peer.username, "fun_time_updated", &detail);
        }
        self.sync_web_policies();
        self.handle_get_status(peer, Some(username))
    }

    fn build_child_status(&self, store: &Store, child: &ChildRecord, now_local: DateTime<Local>) -> Result<ChildStatus, DbError> {
        let schedules = store.get_schedules(child.uid)?;
        let today = now_local.date_naive();
        let active_secs = store
            .active_secs_on_date(child.uid, today)?
            .saturating_add(store.other_devices_active_secs(&child.username, &self.sync.device_id, today).unwrap_or(0));
        let now_utc: DateTime<Utc> = now_local.into();
        let active_grants = store.active_grants(child.uid, now_utc)?;
        let local_pending = store.pending_request_count(child.uid)?;
        let pending_req = store.first_pending_request_for_child(child.uid).ok().flatten();
        let synced_has_pending = store.get_child_synced_has_pending_request(child.uid).unwrap_or(false);
        let pending_requests = local_pending.max(usize::from(synced_has_pending));
        let cooldown = store.get_child_request_cooldown(child.uid).ok().flatten();
        let mut app_usage_today = store.pooled_app_usage_on_date(child, today, &self.sync.device_id)?;
        app_usage_today.retain(|u| u.app_key != FUN_TIME_KEY);
        let today_s = today.format("%Y-%m-%d").to_string();
        let holiday_today = store.get_child_holiday_date(child.uid).ok().flatten().as_deref() == Some(today_s.as_str());
        let access = evaluate_access_with_holiday(child, &schedules, active_secs, &active_grants, now_local, holiday_today);
        let request_eligibility = evaluate_request_eligibility(
            pending_req.as_ref(),
            synced_has_pending,
            cooldown.as_ref(),
            &schedules,
            active_secs,
            &active_grants,
            now_local,
            holiday_today,
        );

        let snap = self.sessions.lock().expect("sessions lock").get(&child.uid).cloned().unwrap_or_default();
        let remote_enabled = store.is_child_remote_enabled(child.uid).unwrap_or(false);
        let active_remote_session = self.remote_sessions.lock().expect("remote sessions lock").get(&child.uid).and_then(|v| v.last().cloned());
        let focus_state = effective_focus(store, child.uid, &now_local, holiday_today);
        let focus_active = focus_state.active;
        let focus_mode = focus_active.then_some(focus_state);
        let time_bank_mins = store.get_time_bank_mins(child.uid).unwrap_or(0);
        let active_app_limits = self.build_active_app_limits(store, child, today, &active_grants, now_local, holiday_today);
        let requestable_games = self.build_requestable_games(store, child, today, &active_grants, now_local, holiday_today, focus_active);
        let active_web_rules_count = store
            .list_web_rules(child.uid)
            .unwrap_or_default()
            .iter()
            .filter(|r| match r.action {
                WebRuleAction::Block => true,
                // Listed with the limits on apps.
                WebRuleAction::Limit => false,
                WebRuleAction::Pause => r.paused_until.is_none_or(|t| t > now_utc),
            })
            .count();
        let local_ai_host = store.get_local_ai_host().ok().flatten();
        let local_ai_policy = store.get_child_local_ai(child.uid).unwrap_or_default();
        let local_ai = build_child_summary(local_ai_host.as_ref(), &local_ai_policy);

        let devices = store.list_sync_devices(now_utc).unwrap_or_default();
        let lock_devices = self.lock_devices(child, &devices, now_utc);
        let (mut online, mut active_device_name, mut active_ssh_host) = (snap.online, None, None);
        if snap.online && !snap.locked {
            active_device_name = Some(self.sync.device_name.clone());
            active_ssh_host = self.local_ssh_host.lock().expect("ssh host lock").clone();
        } else if let Some(dev) = devices.into_iter().find(|d| d.online && d.active_users.iter().any(|u| u == &child.username))
        {
            online = true;
            active_device_name = Some(dev.device_name);
            active_ssh_host = dev.ssh_host.or(dev.lan_ip);
        }

        Ok(ChildStatus {
            child: child.clone(),
            online,
            session_locked: snap.locked,
            idle: snap.idle,
            access,
            active_grants,
            pending_requests,
            app_usage_today,
            remote_enabled,
            active_remote_session,
            active_device_name,
            active_ssh_host,
            focus_mode,
            holiday_today,
            time_bank_mins,
            active_app_limits,
            active_web_rules_count,
            requestable_games,
            request_eligibility,
            local_ai,
            fun_time: store.get_fun_time(child.uid),
            bedtime_logout: store.get_bedtime_logout(child.uid),
            bedtime_no_login: store.get_bedtime_no_login(child.uid),
            lock_devices,
        })
    }

    /// Where the child's lock from a parent is on, and where it still has to come on or go off.
    fn lock_devices(&self, child: &ChildRecord, devices: &[DeviceRecord], now: DateTime<Utc>) -> Vec<LockDevice> {
        let wanted = child.manual_lock_until.filter(|t| *t > now);
        let device = |device_name: String, online, reports, on: Option<DateTime<Utc>>| {
            LockDevice { device_name, online, reports, done: on.filter(|t| *t > now) == wanted }
        };
        let mut all = Vec::new();
        if child.uid < REMOTE_UID_BASE {
            all.push(device(self.sync.device_name.clone(), true, true, self.locks_on.lock().expect("locks lock").get(&child.username).copied()));
        }
        all.extend(devices.iter().filter(|d| d.has_account(&child.username)).map(|d| {
            let on = d.locks_on.as_ref().and_then(|l| l.get(&child.username)).copied();
            device(d.device_name.clone(), d.online, d.locks_on.is_some(), on)
        }));
        // An older version never says that it is still locked, so only a set lock lists it.
        if wanted.is_none() && all.iter().all(|d| d.done) { Vec::new() } else { all }
    }

    /// Whether the child can't use this session, because a lock screen that Vesper asked for or can confirm covers it,
    /// or because it isn't the one on the screen.
    fn lock_holds(&self, child_uid: u32, session: Option<&SessionInfo>) -> bool {
        let Some(s) = session.filter(|s| s.active && !s.locked) else { return true };
        let now = Instant::now();
        let deadlines = self.grace_deadlines.lock().expect("grace lock");
        let Some(gs) = deadlines.get(&child_uid).filter(|gs| now >= gs.deadline) else { return false };
        let tray_shows_it = !s.text_console
            && self.lock_screen_seen.lock().expect("lock screen lock").get(&child_uid)
                .is_some_and(|(t, _)| *t >= gs.deadline && now.saturating_duration_since(*t) < Duration::from_secs(LOCK_REPORT_LASTS_SECS));
        tray_shows_it || s.reports_lock && gs.lock_attempted_at.is_some() && !gs.unlocked_since_lock
    }

    /// Notes which of the parents' locks are on, and tells the Hub or the parent page about a change.
    fn note_locks_on(&self, children: &[ChildRecord], sessions: &HashMap<u32, SessionInfo>, sessions_known: bool, now: DateTime<Utc>) {
        let on: BTreeMap<String, DateTime<Utc>> = children.iter()
            .filter(|c| sessions_known && c.uid < REMOTE_UID_BASE && self.lock_holds(c.uid, sessions.get(&c.uid)))
            .filter_map(|c| Some((c.username.clone(), c.manual_lock_until.filter(|t| *t > now)?)))
            .collect();
        let before = std::mem::replace(&mut *self.locks_on.lock().expect("locks lock"), on.clone());
        if before == on {
            return;
        }
        self.wake_spoke_sync();
        let store = self.lock_store();
        for c in children.iter().filter(|c| before.get(&c.username) != on.get(&c.username)) {
            self.emit_child_status(&store, c);
        }
    }

    /// Called when a laptop's open request, begun at `opened`, ends. The laptop syncs right after, so one that hasn't
    /// synced since then is out of reach.
    pub fn expect_sync_from(self: &Arc<Self>, device_id: String, opened: DateTime<Utc>) {
        let state = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(SYNC_EXPECTED_WITHIN_SECS)).await;
            let store = state.lock_store();
            if !store.mark_sync_device_gone(&device_id, opened).unwrap_or(false) {
                return;
            }
            let device = store.list_sync_devices(Utc::now()).unwrap_or_default().into_iter().find(|d| d.device_id == device_id);
            for c in store.list_children().unwrap_or_default().iter().filter(|c| device.as_ref().is_some_and(|d| d.has_account(&c.username))) {
                state.emit_child_status(&store, c);
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn build_requestable_games(
        &self,
        store: &Store,
        child: &ChildRecord,
        today: chrono::NaiveDate,
        active_grants: &[vesper_common::protocol::Grant],
        now_local: DateTime<Local>,
        holiday_today: bool,
        focus_active: bool,
    ) -> Vec<RequestableGame> {
        let rules = store.list_app_rules(child.uid).unwrap_or_default();
        let games_rule = rules
            .iter()
            .find(|r| r.match_type == AppMatchType::Category && r.match_value.eq_ignore_ascii_case("games"));
        let games_cat_restricted = games_rule.is_some_and(|r| {
            r.action != AppAction::Allow || r.allowed_day_mask.is_some() || r.allowed_window.is_some()
        });
        let has_specific_restricted = rules.iter().any(|r| {
            r.match_type != AppMatchType::Category
                && (r.action != AppAction::Allow || r.allowed_day_mask.is_some() || r.allowed_window.is_some())
        });
        if !focus_active && !games_cat_restricted && !has_specific_restricted {
            return Vec::new();
        }

        let is_spoke = self.sync.role == SyncRole::Spoke
            || (self.sync.role == SyncRole::Standalone
                && store.get_setting(SETTING_SPOKE_ENABLED).ok().flatten().as_deref() == Some("true"));
        let mut candidates = self.cached_local_installed_apps();
        if !is_spoke {
            candidates.extend(store.list_synced_installed_apps().unwrap_or_default());
        }

        let fun_time = store.get_fun_time(child.uid);
        let now_utc: DateTime<Utc> = now_local.into();
        let index = self.app_index(store);
        let mut seen: HashSet<String> = HashSet::new();
        let mut out: Vec<RequestableGame> = Vec::new();

        for app in candidates {
            if app.category.as_deref() != Some("games") || is_generic_game_store(&app) {
                continue;
            }
            let app_key = canonical_installed_app_key(&app);
            let norm_key = app_key.to_ascii_lowercase();
            if !seen.insert(norm_key) {
                continue;
            }

            let specific_rule = rules.iter().find(|r| {
                r.match_type == app.match_type
                    && canonical_rule_app_key(r).eq_ignore_ascii_case(&app_key)
            });
            let matched_rule = specific_rule.or(games_rule);

            let app_unlocked_until = active_grants
                .iter()
                .filter(|g| g.kind == GrantKind::AppUnlock && g.expires_at > now_utc)
                .filter(|g| {
                    g.target
                        .as_deref()
                        .is_some_and(|t| grant_target_matches_app(t, &app_key, matched_rule, Some("games")))
                })
                .map(|g| g.expires_at)
                .max();

            let (allowed_now, remaining_secs) = if focus_active
                && app_unlocked_until.is_none()
                && !matches!(matched_rule.map(|r| r.action), Some(AppAction::Allow))
            {
                (false, Some(0))
            } else if let Some(rule) = matched_rule {
                let used_secs = self.rule_used_secs(store, child, today, rule, &app_key, &index);
                let dec = evaluate_app_rule_at(rule, &app_key, used_secs, active_grants, now_local, holiday_today, fun_time);
                (dec.allowed, dec.remaining_secs)
            } else if let Some(until) = app_unlocked_until {
                (true, Some((until - now_utc).num_seconds().max(0) as u64))
            } else {
                continue;
            };

            if allowed_now && remaining_secs.is_none() {
                continue;
            }

            out.push(RequestableGame {
                app_key,
                label: app.label,
                source: app.source,
                allowed_now,
                remaining_secs,
            });
        }

        out.sort_by(|a, b| {
            b.allowed_now
                .cmp(&a.allowed_now)
                .then_with(|| a.label.to_ascii_lowercase().cmp(&b.label.to_ascii_lowercase()))
        });
        out.truncate(32);
        out
    }

    /// The apps installed here and on the family's other computers.
    fn app_index(&self, store: &Store) -> InstalledAppIndex {
        let mut index = self.cached_local_installed_catalog().index;
        index.merge_installed(&store.list_synced_installed_apps().unwrap_or_default());
        index
    }

    /// The time that counts toward `rule` for the app `app_key`. A rule on one app counts it under all its names.
    fn rule_used_secs(&self, store: &Store, child: &ChildRecord, today: chrono::NaiveDate, rule: &AppRule, app_key: &str, index: &InstalledAppIndex) -> u64 {
        if rule.in_fun_time() || rule.match_type == AppMatchType::Category {
            return store.app_rule_used_secs(child, today, Some(rule), app_key, &self.sync.device_id);
        }
        let mut keys = index.keys_of(&canonical_rule_app_key(rule));
        keys.insert(app_key.to_string());
        keys.iter().map(|key| store.app_rule_used_secs(child, today, None, key, &self.sync.device_id)).sum()
    }

    fn build_active_app_limits(
        &self,
        store: &Store,
        child: &ChildRecord,
        today: chrono::NaiveDate,
        active_grants: &[vesper_common::protocol::Grant],
        now_local: DateTime<Local>,
        holiday_today: bool,
    ) -> Vec<AppLimitStatus> {
        let fun_time = store.get_fun_time(child.uid);
        let day = if holiday_today { chrono::Weekday::Sat } else { today.weekday() };
        let (shared, mut rules): (Vec<_>, Vec<_>) = store.list_app_rules(child.uid).unwrap_or_default().into_iter().partition(AppRule::in_fun_time);
        let mut members: Vec<String> = shared.into_iter().map(|r| r.label).collect();
        let (shared_sites, mut sites): (Vec<_>, Vec<_>) = store.list_web_rules(child.uid).unwrap_or_default().into_iter().partition(WebRule::in_fun_time);
        members.extend(shared_sites.into_iter().map(|r| r.domain));
        if !members.is_empty() {
            rules.push(fun_time_rule());
        }
        sites.retain(|r| r.action == WebRuleAction::Limit);
        let first_site = rules.len();
        rules.extend(sites.iter().map(website_limit_rule));
        let index = self.app_index(store);
        let mut out = Vec::new();
        for (i, rule) in rules.iter().enumerate() {
            if rule.action == AppAction::Allow
                && rule.allowed_day_mask.is_none()
                && rule.allowed_window.is_none()
            {
                continue;
            }
            let app_key = canonical_rule_app_key(rule);
            let used_secs_today = if i >= first_site {
                store.pooled_web_usage_today_for_domain(child, today, &rule.match_value, &self.sync.device_id)
            } else {
                self.rule_used_secs(store, child, today, rule, &app_key, &index)
            };
            let decision = evaluate_app_rule_at(rule, &app_key, used_secs_today, active_grants, now_local, holiday_today, fun_time);
            out.push(AppLimitStatus {
                label: rule.label.clone(),
                match_type: rule.match_type,
                match_value: rule.match_value.clone(),
                action: rule.action,
                used_secs_today,
                daily_limit_secs: rule.daily_limit_mins.or_else(|| rule.in_fun_time().then(|| fun_time.mins_on(day))).map(|m| u64::from(m) * 60),
                remaining_secs: decision.remaining_secs,
                allowed_now: decision.allowed,
                reason: decision.reason,
                members: if rule.in_fun_time() { std::mem::take(&mut members) } else { Vec::new() },
            });
        }
        out.sort_by(|a, b| {
            let rank = |s: &AppLimitStatus| match (s.action, s.allowed_now) {
                (AppAction::Limit, false) => 0,
                (AppAction::Limit, true) => 1,
                (AppAction::Block, false) => 2,
                (AppAction::Block, true) => 3,
                (AppAction::Allow, false) => 4,
                (AppAction::Allow, true) => 5,
            };
            rank(a)
                .cmp(&rank(b))
                .then_with(|| a.remaining_secs.unwrap_or(u64::MAX).cmp(&b.remaining_secs.unwrap_or(u64::MAX)))
                .then_with(|| a.label.to_ascii_lowercase().cmp(&b.label.to_ascii_lowercase()))
        });
        out
    }

    fn handle_get_status(&self, peer: &PeerIdentity, username: Option<String>) -> Response {
        let moved_to = self.moved().map(|m| m.computer);
        let phone_can_approve = match self.effective_sync_role() {
            SyncRole::Hub | SyncRole::Standalone => self.stopped().is_none() && (self.tcp_web_binding().0 || self.on_tailscale.load(Ordering::Relaxed)),
            // A laptop that has just started expects the Hub to answer.
            SyncRole::Spoke => matches!(*self.hub_answer.lock().expect("hub answer lock"), HubAnswer::Waiting | HubAnswer::Accepted),
        };
        let store = self.lock_store();
        let now_local = Local::now();
        let ver = Some(env!("CARGO_PKG_VERSION").to_string());
        if !peer.is_admin {
            return match store.get_child_by_uid(peer.uid) {
                Ok(Some(child)) => self.build_child_status(&store, &child, now_local).map_or_else(db_err, |s| {
                    Response::ok(ResponseData::Status { managed: true, is_admin: false, caller_is_child: true, daemon_version: ver.clone(), client_version: None, remote_hub: false, moved_to: None, children: vec![s], pending_requests: Vec::new(), release: None, local_ai_published: false, local_ai_wanted: false, phone_can_approve, reads_pin: true })
                }),
                Ok(None) => Response::ok(ResponseData::Status { managed: false, is_admin: false, caller_is_child: false, daemon_version: ver, client_version: None, remote_hub: false, moved_to: None, children: Vec::new(), pending_requests: Vec::new(), release: None, local_ai_published: false, local_ai_wanted: false, phone_can_approve, reads_pin: true }),
                Err(e) => db_err(e),
            };
        }
        // A failed lookup must not look like a child whom a parent removed, because the tray then takes the lock screen down.
        let own = match store.get_child_by_uid(peer.uid) {
            Ok(child) => child,
            Err(e) => return db_err(e),
        };
        let caller_is_child = own.is_some();
        let targets = match username {
            Some(ref u) => match require_child(&store, u) {
                Ok(c) => vec![c],
                Err(r) => return *r,
            },
            // The tray takes the first child for the one signed in, so a child with administrator rights gets only their own.
            None => match own.map_or_else(|| store.list_children(), |c| Ok(vec![c])) {
                Ok(l) => l,
                Err(e) => return db_err(e),
            },
        };
        let mut statuses = Vec::with_capacity(targets.len());
        for child in &targets {
            match self.build_child_status(&store, child, now_local) {
                Ok(s) => statuses.push(s),
                Err(e) => return db_err(e),
            }
        }
        let pending_requests = if caller_is_child {
            Vec::new()
        } else {
            store.list_requests(false).unwrap_or_default()
        };
        let release = if caller_is_child {
            None
        } else {
            Some(Box::new(self.build_release_info(&store)))
        };
        let local_ai_published = !caller_is_child && store.get_local_ai_host().ok().flatten().is_some();
        let local_ai_wanted = !caller_is_child
            && self.effective_sync_role_with_store(&store) != SyncRole::Spoke
            && targets.iter().any(|c| store.get_child_local_ai(c.uid).is_ok_and(|p| p.enabled));
        Response::ok(ResponseData::Status { managed: !statuses.is_empty(), is_admin: true, caller_is_child, daemon_version: ver, client_version: None, remote_hub: false, moved_to: moved_to.filter(|_| !caller_is_child), children: statuses, pending_requests, release, local_ai_published, local_ai_wanted, phone_can_approve, reads_pin: true })
    }

    fn handle_check_login(&self, username: &str) -> Response {
        let allow_unmanaged = || Response::ok(ResponseData::Login(LoginDecision { managed: false, allowed: true, message: None, reason: None }));
        if username == "root" {
            return allow_unmanaged();
        }
        let store = self.lock_store();
        let child = match store.get_child_by_username(username) {
            Ok(Some(c)) => c,
            Ok(None) => return allow_unmanaged(),
            Err(e) => return db_err(e),
        };
        let status = match self.build_child_status(&store, &child, Local::now()) {
            Ok(s) => s,
            Err(e) => return db_err(e),
        };
        let message = status.access.lock_reason.as_ref().map(|r| r.user_message(status.access.next_allowed.as_deref()));
        if !status.access.allowed {
            let _ = store.append_audit(AuditSeverity::Info, username, "login_denied", message.as_deref().unwrap_or("blocked"));
        }
        Response::ok(ResponseData::Login(LoginDecision { managed: true, allowed: status.access.allowed, message, reason: status.access.lock_reason }))
    }

    pub(crate) fn evaluate_child_request_eligibility(
        &self,
        store: &Store,
        child: &ChildRecord,
        now_local: DateTime<Local>,
    ) -> RequestEligibility {
        let today = now_local.date_naive();
        let today_s = today.format("%Y-%m-%d").to_string();
        let now_utc: DateTime<Utc> = now_local.into();
        let schedules = store.get_schedules(child.uid).unwrap_or_default();
        let active_secs = store
            .active_secs_on_date(child.uid, today)
            .unwrap_or(0)
            .saturating_add(
                store
                    .other_devices_active_secs(&child.username, &self.sync.device_id, today)
                    .unwrap_or(0),
            );
        let active_grants = store.active_grants(child.uid, now_utc).unwrap_or_default();
        let holiday_today = store
            .get_child_holiday_date(child.uid)
            .ok()
            .flatten()
            .as_deref()
            == Some(today_s.as_str());
        let pending_req = store.first_pending_request_for_child(child.uid).ok().flatten();
        let synced_has_pending = store.get_child_synced_has_pending_request(child.uid).unwrap_or(false);
        let cooldown = store.get_child_request_cooldown(child.uid).ok().flatten();
        evaluate_request_eligibility(
            pending_req.as_ref(),
            synced_has_pending,
            cooldown.as_ref(),
            &schedules,
            active_secs,
            &active_grants,
            now_local,
            holiday_today,
        )
    }

    pub(crate) fn active_request_cooldown_for_sync(
        &self,
        store: &Store,
        child: &ChildRecord,
        now_local: DateTime<Local>,
    ) -> Option<ApprovedRequestCooldown> {
        let cd = store.get_child_request_cooldown(child.uid).ok().flatten()?;
        let now_utc: DateTime<Utc> = now_local.into();
        if cd.expires_at <= now_utc {
            return None;
        }
        if let Some(target_secs) = cd.budget_target_secs {
            let today = now_local.date_naive();
            let today_s = today.format("%Y-%m-%d").to_string();
            if cd.budget_date.as_deref() != Some(today_s.as_str()) {
                return None;
            }
            let active_secs = store
                .active_secs_on_date(child.uid, today)
                .unwrap_or(0)
                .saturating_add(
                    store
                        .other_devices_active_secs(&child.username, &self.sync.device_id, today)
                        .unwrap_or(0),
                );
            if active_secs >= target_secs {
                return None;
            }
        }
        Some(cd)
    }

    fn handle_submit_request(
        &self,
        peer: &PeerIdentity,
        kind: RequestKind,
        target: Option<String>,
        requested_mins: u32,
        note: Option<String>,
    ) -> Response {
        if requested_mins == 0 || requested_mins > MAX_GRANT_MINUTES {
            return Response::err(ErrorCode::BadRequest, format!("requested_mins must be between 1 and {MAX_GRANT_MINUTES}"));
        }
        if note.as_ref().is_some_and(|n| n.len() > MAX_TEXT_LEN) || target.as_ref().is_some_and(|t| t.len() > MAX_TEXT_LEN) {
            return Response::err(ErrorCode::BadRequest, format!("request text exceeds {MAX_TEXT_LEN} bytes"));
        }
        let req = {
            let store = self.lock_store();
            let child = match store.get_child_by_uid(peer.uid) {
                Ok(Some(c)) => c,
                Ok(None) => return Response::err(ErrorCode::NotFound, format!("child uid {} is not enrolled", peer.uid)),
                Err(e) => return db_err(e),
            };
            let eligibility = self.evaluate_child_request_eligibility(&store, &child, Local::now());
            if !eligibility.allowed {
                let msg = eligibility.message.unwrap_or_else(|| {
                    "You cannot submit another time request right now.".to_string()
                });
                let _ = store.append_audit(
                    AuditSeverity::Info,
                    &peer.username,
                    "request_rate_limited",
                    &format!("{:?} +{}m blocked: {msg}", kind, requested_mins),
                );
                return Response::err(ErrorCode::RateLimited, msg);
            }
            let req = match store.create_request(peer.uid, kind, target, requested_mins, note) {
                Ok(r) => r,
                Err(e) => return db_err(e),
            };
            let _ = store.append_audit(AuditSeverity::Info, &peer.username, "request_created", &format!("{:?} +{}m (id={})", req.kind, req.requested_mins, req.id));
            req
        };
        self.emit(Event::RequestCreated { request: req.clone() });
        self.wake_spoke_sync();
        Response::ok(ResponseData::Request(req))
    }

    /// The desktop whose tray opened the PIN box.
    pub fn pin_box_desktop(&self, peer: &PeerIdentity) -> Result<Desktop, Box<Response>> {
        let child = self.child_of_tray(peer)?;
        let session = (self.tray_session)(peer.pid, peer.uid).ok_or_else(|| Box::new(pin_entry::entry(PinEntryState::Unavailable, 0)))?;
        Ok(Desktop { session, uid: child.uid, blocked: self.is_blocked(child.uid) })
    }

    fn is_blocked(&self, uid: u32) -> bool {
        let store = self.lock_store();
        let status = store.get_child_by_uid(uid).ok().flatten().and_then(|c| self.build_child_status(&store, &c, Local::now()).ok());
        status.is_some_and(|s| !s.access.allowed)
    }

    /// Whether the PIN box can still be in use: its desktop is on the screen, no other lock covers it, and nobody let
    /// the child back in meanwhile.
    pub fn pin_box_in_front(&self, desktop: &Desktop) -> bool {
        (self.session_active)(&desktop.session, desktop.uid) && !idle_lock::locked(desktop.uid, &self.idle_lock_places) && (!desktop.blocked || self.is_blocked(desktop.uid))
    }

    pub fn pin_has_only_digits(&self) -> bool {
        pin_has_only_digits(&self.lock_store())
    }

    pub fn try_pin(&self, peer: &PeerIdentity, pin: &str, grant_mins: u32, target: Option<&str>) -> Response {
        self.handle_verify_pin_unlock(peer, pin, grant_mins, None, target)
    }

    fn handle_verify_pin_unlock(
        &self,
        peer: &PeerIdentity,
        pin: &str,
        grant_mins: u32,
        target_username: Option<&str>,
        target_app: Option<&str>,
    ) -> Response {
        if grant_mins == 0 || grant_mins > MAX_GRANT_MINUTES {
            return Response::err(ErrorCode::BadRequest, format!("grant_mins must be between 1 and {MAX_GRANT_MINUTES}"));
        }
        let target_app = target_app
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if target_app.as_ref().is_some_and(|t| t.len() > MAX_TEXT_LEN) {
            return Response::err(ErrorCode::BadRequest, format!("target exceeds {MAX_TEXT_LEN} bytes"));
        }
        let is_spoke = self.effective_sync_role() == SyncRole::Spoke;
        let now = Utc::now();
        let grant = {
            let store = self.lock_store();
            let child = if let Some(uname) = target_username.filter(|s| !s.trim().is_empty()) {
                match require_child(&store, uname.trim()) { Ok(c) => c, Err(r) => return *r }
            } else {
                match store.get_child_by_uid(peer.uid) {
                    Ok(Some(c)) => c,
                    Ok(None) => return Response::err(ErrorCode::NotFound, "caller is not an enrolled child account"),
                    Err(e) => return db_err(e),
                }
            };

            match store.pin_cooldown_remaining_secs(child.uid, now) {
                Ok(rem) if rem > 0 => return Response::err(ErrorCode::RateLimited, format!("Too many failed PIN attempts. Try again in {rem}s.")),
                Err(e) => return db_err(e),
                Ok(_) => {}
            }

            let Some(stored_hash) = (match store.get_setting(SETTING_PARENT_PIN_HASH) { Ok(v) => v, Err(e) => return db_err(e) }) else {
                return Response::err(ErrorCode::PinNotConfigured, "Parent PIN has not been configured yet.");
            };

            if !verify_pin(pin, &stored_hash) {
                let outcome = match store.record_pin_failure(child.uid, now) { Ok(o) => o, Err(e) => return db_err(e) };
                let sev = if outcome.escalated_severe { AuditSeverity::Severe } else { AuditSeverity::Warn };
                let msg = format!("Failed parent PIN attempt for {} ({} recent failures)", child.username, outcome.recent_failures);
                let _ = store.append_audit(sev, &child.username, "pin_unlock_failed", &msg);
                if outcome.escalated_severe {
                    self.emit(Event::SecurityAlert { child_uid: Some(child.uid), severity: AuditSeverity::Severe, action: "pin_unlock_failed".to_string(), message: msg });
                }
                return Response::err(ErrorCode::InvalidPin, "Incorrect parent PIN.");
            }

            let _ = store.clear_pin_failures(child.uid);
            note_digits(&store, pin, &stored_hash);
            let (child, grant, synced_grants, cleared_manual_lock_until, audit_detail) = if let Some(app_target) = target_app {
                let expires_at = self.app_unlock_expires_at(&store, &child, Some(app_target.as_str()), grant_mins, now);
                let app_grant = match store.add_grant(NewGrant {
                    child_uid: child.uid,
                    kind: GrantKind::AppUnlock,
                    delta_mins: grant_mins,
                    target: Some(app_target.clone()),
                    granted_by: "local-pin",
                    reason: Some("Parent local PIN unlock".to_string()),
                    expires_at,
                }) {
                    Ok(g) => g,
                    Err(e) => return db_err(e),
                };
                let detail = format!("+{grant_mins}m for {app_target} granted via local Parent PIN");
                (child, app_grant.clone(), vec![app_grant], None, detail)
            } else {
                let cleared_manual_lock_until = child.manual_lock_until.filter(|&until| until > now);
                let child = store.set_manual_lock(child.uid, None).unwrap_or(child);
                let now_local = Local::now();
                let expires_at = self.downtime_bypass_expires_at(&store, &child, grant_mins, now_local);
                let end_of_day = end_of_local_day_utc(now_local);
                let effective_mins = self.effective_screen_time_grant_mins(&store, &child, grant_mins, now_local);
                let downtime_grant = match store.add_grant(NewGrant {
                    child_uid: child.uid, kind: GrantKind::DowntimeBypass, delta_mins: grant_mins, target: None,
                    granted_by: "local-pin", reason: Some("Parent local PIN unlock".to_string()), expires_at,
                }) {
                    Ok(g) => g,
                    Err(e) => return db_err(e),
                };
                let screen_grant = match store.add_grant(NewGrant {
                    child_uid: child.uid, kind: GrantKind::ScreenTime, delta_mins: effective_mins, target: None,
                    granted_by: "local-pin", reason: Some("Parent local PIN unlock".to_string()), expires_at: end_of_day.max(expires_at),
                }) {
                    Ok(g) => g,
                    Err(e) => return db_err(e),
                };
                self.clear_grace_deadline(child.uid);
                let detail = format!("+{grant_mins}m granted via local Parent PIN");
                (child, screen_grant.clone(), vec![downtime_grant, screen_grant], cleared_manual_lock_until, detail)
            };

            if is_spoke {
                let _ = store.record_spoke_pin_unlock(
                    &SpokePinUnlock {
                        id: uuid::Uuid::new_v4().to_string(),
                        username: child.username.clone(),
                        grants: synced_grants,
                        cleared_manual_lock_until,
                        created_at: now,
                    },
                    false,
                );
            }
            let _ = store.append_audit(AuditSeverity::Info, &child.username, "pin_unlock_granted", &audit_detail);
            self.emit_child_status(&store, &child);
            grant
        };
        if is_spoke {
            self.wake_spoke_sync();
        }
        Response::ok(ResponseData::PinUnlocked { grant })
    }

    fn handle_claim_owner(
        &self,
        peer: &PeerIdentity,
        display_name: Option<String>,
        tailscale_login: Option<String>,
        pin: Option<String>,
        serve_port: Option<u16>,
        current_pin: Option<&str>,
    ) -> Response {
        let existing = self.get_owner();
        let caller_ts = peer.username.strip_prefix("tailscale:").map(str::trim);
        let caller_local = if caller_ts.is_none() {
            Some(peer.username.strip_prefix("local:").unwrap_or(&peer.username).trim())
                .filter(|s| !s.is_empty())
        } else {
            None
        };
        if let Some(ref cur) = existing {
            let same_local = caller_local.is_some_and(|u| peer.uid == 0 || cur.username.eq_ignore_ascii_case(u));
            let same_ts = caller_ts.is_some_and(|t| cur.tailscale_login.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(t)));
            if !same_local && !same_ts {
                return Response::err(ErrorCode::Forbidden, format!("household owner is already claimed by '{}' ({})", cur.display_name, cur.username));
            }
        }
        let hashed_pin = match pin.as_deref() {
            Some(raw) => match hash_pin(raw) { Ok(h) => Some(h), Err(e) => return Response::err(ErrorCode::BadRequest, e) },
            None => None,
        };
        let tailscale_login = tailscale_login
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| caller_ts.map(ToOwned::to_owned));
        let same_login = existing.as_ref().is_some_and(|o| match (&o.tailscale_login, &tailscale_login) {
            (_, None) => true,
            (Some(cur), Some(new)) => cur.eq_ignore_ascii_case(new),
            (None, Some(_)) => false,
        });
        let allowed = if hashed_pin.is_some() && same_login {
            self.confirm_pin_change(peer, current_pin)
        } else if hashed_pin.is_none() && same_login || self.is_new_hub() {
            Ok(())
        } else {
            self.confirm_owner(peer, current_pin)
        };
        if let Err(refusal) = allowed {
            return owner_refusal(refusal);
        }
        if let Some(https_port) = serve_port
            && let Err(e) = configure_tailscale_serve(&self.web_socket_path, https_port, false, self.dry_run)
        {
            return Response::err(ErrorCode::BadRequest, e);
        }

        let ts_probe = probe_tailscale(&self.web_socket_path);
        let resolved_ts_login = tailscale_login
            .or_else(|| existing.as_ref().and_then(|o| o.tailscale_login.clone()))
            // A parent's computer can't give an owner without a login this computer's own.
            .or(ts_probe.login_name.filter(|_| existing.is_none() || is_local_admin(peer) || is_console_here(peer)));

        // The console and parents' computers edit the owner they find. Only an account on this computer replaces it.
        let (owner_username, owner_uid) = if let Some(cur) = existing.as_ref().filter(|_| !is_local_admin(peer)) {
            (cur.username.clone(), cur.uid)
        } else if let Some(local_user) = caller_local {
            let resolved_uid = if peer.uid != 0 {
                peer.uid
            } else {
                uid_for_username(local_user)
                    .or_else(|| existing.as_ref().filter(|o| o.username.eq_ignore_ascii_case(local_user)).map(|o| o.uid))
                    .unwrap_or(0)
            };
            (local_user.to_string(), resolved_uid)
        } else {
            let fallback = resolved_ts_login.as_deref().and_then(|s| s.split('@').next()).filter(|s| !s.is_empty()).unwrap_or("guardian");
            (fallback.to_string(), peer.uid)
        };

        let resolved_display = display_name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| existing.as_ref().map(|o| o.display_name.clone()))
            .unwrap_or_else(|| capitalize_first(&owner_username));

        let owner = OwnerRecord {
            username: owner_username,
            uid: owner_uid,
            display_name: resolved_display,
            tailscale_login: resolved_ts_login,
            claimed_at: existing.as_ref().map_or_else(Utc::now, |o| o.claimed_at),
        };
        let detail = format!("primary guardian '{}' (@{}, tailscale={})", owner.display_name, owner.username, owner.tailscale_login.as_deref().unwrap_or("none"));
        if let Err(resp) = self.save_json_setting(SETTING_OWNER_RECORD, &owner, &peer.username, "owner_claimed", &detail) {
            return resp;
        }
        if existing.is_some() && !same_login {
            self.alert_parents("owner_claimed", "Vesper has a new owner. If that wasn't you, open Vesper now.");
        }
        if let (Some(pin), Some(hashed)) = (pin, hashed_pin)
            && let Err(e) = self.save_parent_pin(peer, &pin, &hashed, current_pin)
        {
            return db_err(e);
        }
        Response::ok(ResponseData::SetupStatus(Box::new(self.build_setup_status_for(Some(&peer.username)))))
    }

    fn enroll_hub_children_from_pairing(
        &self,
        store: &Store,
        kids: &[String],
        candidates: &[CandidateAccount],
        actor: &str,
    ) -> Vec<String> {
        let mut added = Vec::new();
        for raw_kid in kids {
            let username = raw_kid.trim();
            if username.is_empty() || username.len() > 64 {
                continue;
            }
            if store.get_child_by_username(username).ok().flatten().is_some() {
                continue;
            }
            let uid = uid_for_username(username)
                .filter(|&u| u > 0)
                .unwrap_or_else(|| next_remote_uid(store, username));
            let display = candidates
                .iter()
                .find(|c| c.username == username)
                .map(|c| c.display_name.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| capitalize_first(username));
            if store.add_child(uid, username, &display).is_ok() {
                let _ = store.append_audit(
                    AuditSeverity::Info,
                    actor,
                    "child_added",
                    &format!("auto-enrolled {username} (uid {uid}) from paired computer"),
                );
                added.push(username.to_string());
            }
        }
        added
    }

    fn handle_add_child(&self, peer: &PeerIdentity, username: &str, explicit_uid: Option<u32>, display_name: Option<String>) -> Response {
        let username = username.trim();
        if username.is_empty() || username.len() > 64 || username == "root" {
            return Response::err(ErrorCode::BadRequest, "invalid child username");
        }
        if self.is_guardian(username) {
            return Response::err(ErrorCode::BadRequest, format!("cannot enroll '{username}' as a child: that is a parent's account"));
        }
        let is_hub = self.effective_sync_role() == SyncRole::Hub;
        let local_uid = explicit_uid.or_else(|| uid_for_username(username)).filter(|&u| u > 0);
        let display = display_name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| capitalize_first(username));
        let store = self.lock_store();
        let Some(uid) = local_uid.or_else(|| is_hub.then(|| next_remote_uid(&store, username))) else {
            return Response::err(ErrorCode::NotFound, format!("Linux user '{username}' not found (create the user account first or pass --uid for testing)"));
        };
        match store.add_child(uid, username, &display) {
            Ok(child) => {
                let _ = store.append_audit(AuditSeverity::Info, &peer.username, "child_added", &format!("enrolled {username} (uid {uid})"));
                info!(username = %child.username, uid = child.uid, "enrolled child");
                Response::ok(ResponseData::Child(child))
            }
            Err(e) => db_err(e),
        }
    }

    fn handle_remove_child(&self, peer: &PeerIdentity, username: &str) -> Response {
        let res = {
            let store = self.lock_store();
            store.remove_child(username).inspect(|()| {
                let _ = store.append_audit(AuditSeverity::Info, &peer.username, "child_removed", &format!("removed {username}"));
            })
        };
        match res {
            Ok(()) => {
                self.sync_web_policies();
                self.sync_remote_authorized_keys();
                Response::ok(ResponseData::Removed { username: username.to_string() })
            }
            Err(e) => db_err(e),
        }
    }

    fn handle_add_remote_key(&self, peer: &PeerIdentity, label: &str, public_key: &str) -> Response {
        let clean_label = match validate_guardian_label(label) { Ok(v) => v, Err(e) => return Response::err(ErrorCode::BadRequest, e) };
        let clean_key = match validate_ssh_public_key(public_key) { Ok(v) => v, Err(e) => return Response::err(ErrorCode::BadRequest, e) };
        let added = {
            let store = self.lock_store();
            store.add_remote_key(&clean_label, &clean_key).inspect(|_| {
                let _ = store.append_audit(AuditSeverity::Info, &peer.username, "remote_key_added", &format!("added Gliff guardian SSH key '{clean_label}'"));
            })
        };
        match added {
            Ok(key) => { self.sync_remote_authorized_keys(); Response::ok(ResponseData::RemoteKey(key)) }
            Err(e) => db_err(e),
        }
    }

    fn handle_remove_remote_key(&self, peer: &PeerIdentity, key_id: &str) -> Response {
        let removed = {
            let store = self.lock_store();
            store.remove_remote_key(key_id.trim()).inspect(|label| {
                let _ = store.append_audit(AuditSeverity::Info, &peer.username, "remote_key_removed", &format!("removed Gliff guardian SSH key '{label}'"));
            })
        };
        match removed {
            Ok(_) => { self.sync_remote_authorized_keys(); Response::ok(ResponseData::RemoteKeyRemoved { key_id: key_id.trim().to_string() }) }
            Err(e) => db_err(e),
        }
    }

    fn handle_set_child_remote(&self, peer: &PeerIdentity, username: &str, enabled: bool) -> Response {
        let child = {
            let store = self.lock_store();
            let child = match require_child(&store, username) { Ok(c) => c, Err(r) => return *r };
            if let Err(e) = store.set_child_remote_enabled(child.uid, enabled) {
                return db_err(e);
            }
            let _ = store.append_audit(
                AuditSeverity::Info,
                &peer.username,
                if enabled { "remote_enabled" } else { "remote_disabled" },
                &format!("{} Gliff screen assist for {}", if enabled { "enabled" } else { "disabled" }, child.username),
            );
            child
        };
        self.sync_remote_authorized_keys();
        Response::ok(ResponseData::RemoteChildUpdated { username: child.username, enabled })
    }

    pub fn build_local_ai_admin_status(&self) -> LocalAiAdminStatus {
        let ts = probe_tailscale(&self.web_socket_path);
        let installed = omarchy_local_ai_installed();
        let store = self.lock_store();
        let host = store
            .get_local_ai_host()
            .ok()
            .flatten()
            .map(|b| to_public_host(&b));
        let host_report = store
            .get_setting(SETTING_LOCAL_AI_HOST_REPORT)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str(&raw).ok());
        let devices = store.list_sync_devices(Utc::now()).unwrap_or_default();
        let checks = self.local_ai_checks.lock().unwrap_or_else(|e| e.into_inner());
        let children = store
            .list_children()
            .unwrap_or_default()
            .into_iter()
            .map(|c| {
                let policy = store.get_child_local_ai(c.uid).unwrap_or_default();
                let laptops = devices
                    .iter()
                    .filter_map(|d| {
                        let (users, check) = checks.get(&d.device_id)?;
                        users.contains(&c.username).then(|| LocalAiLaptop {
                            device_name: d.device_name.clone(),
                            online: d.online,
                            check: check.clone(),
                        })
                    })
                    .collect();
                ChildLocalAiStatus {
                    laptops,
                    username: c.username,
                    display_name: c.display_name,
                    policy,
                }
            })
            .collect();
        LocalAiAdminStatus {
            omarchy_local_ai_installed: installed,
            tailscale_running: ts.running,
            tailscale_dns: ts.dns_name,
            host,
            host_report,
            children,
            key_holders: store.local_ai_key_holders().unwrap_or_default(),
        }
    }

    fn handle_publish_local_ai_host(
        &self,
        peer: &PeerIdentity,
        host: &str,
        dns: &str,
        key: &str,
        models: &[LocalAiModelInfo],
    ) -> Response {
        let clean_host = match validate_host(host) {
            Ok(v) => v,
            Err(e) => return Response::err(ErrorCode::BadRequest, e),
        };
        let clean_dns = match validate_dns(dns) {
            Ok(v) => v,
            Err(e) => return Response::err(ErrorCode::BadRequest, e),
        };
        let clean_key = match validate_host_key(key) {
            Ok(v) => v,
            Err(e) => return Response::err(ErrorCode::BadRequest, e),
        };
        let clean_models = match sanitize_models(models) {
            Ok(v) => v,
            Err(e) => return Response::err(ErrorCode::BadRequest, e),
        };
        let (saved, changed) = {
            let store = self.lock_store();
            match store.upsert_local_ai_host(&clean_host, &clean_dns, &clean_key, &clean_models) {
                Ok(res) => {
                    if res.1 {
                        let _ = store.append_audit(
                            AuditSeverity::Info,
                            &peer.username,
                            "local_ai_host_published",
                            &format!(
                                "published Local AI host {} ({} shared model(s), rev {})",
                                clean_host,
                                clean_models.len(),
                                res.0.revision
                            ),
                        );
                    }
                    res
                }
                Err(e) => return db_err(e),
            }
        };
        if changed {
            self.emit(Event::LocalAiChanged {
                child_uid: None,
                username: None,
                revision: saved.revision,
            });
        }
        Response::ok(ResponseData::LocalAiAdminStatus(Box::new(
            self.build_local_ai_admin_status(),
        )))
    }

    /// Keeps what the computer running the model says about sharing, for the console to show.
    /// Once a host is published, only that host may report.
    fn handle_report_local_ai_host(&self, report: &LocalAiHostReport) -> Response {
        let host = match validate_host(&report.host) {
            Ok(v) => v,
            Err(e) => return Response::err(ErrorCode::BadRequest, e),
        };
        let clean = LocalAiHostReport {
            problem: report.problem.as_deref().map(|p| sanitize_label(p, "Sharing did not work.", 300)),
            tailscale_ip: report.tailscale_ip,
            host,
        };
        let changed = {
            let store = self.lock_store();
            if store.get_local_ai_host().ok().flatten().is_some_and(|h| h.host != clean.host) {
                return Response::err(ErrorCode::Conflict, "another computer shares the household's model");
            }
            let raw = serde_json::to_string(&clean).unwrap_or_default();
            let changed = store.get_setting(SETTING_LOCAL_AI_HOST_REPORT).ok().flatten().as_deref() != Some(raw.as_str());
            if changed && let Err(e) = store.set_setting(SETTING_LOCAL_AI_HOST_REPORT, &raw) {
                return db_err(e);
            }
            changed
        };
        if changed {
            self.emit(Event::LocalAiChanged { child_uid: None, username: None, revision: 0 });
        }
        Response::ok(ResponseData::LocalAiAdminStatus(Box::new(self.build_local_ai_admin_status())))
    }

    /// Hub: remembers whether a laptop can use the shared model, and tells the console when that changes.
    pub fn record_local_ai_check(&self, device_id: &str, users: Vec<String>, check: Option<LocalAiCheck>) {
        let result = check.as_ref().map(|c| c.result);
        let previous = {
            let mut checks = self.local_ai_checks.lock().unwrap_or_else(|e| e.into_inner());
            match check {
                Some(c) => checks.insert(device_id.to_string(), (users, c)),
                None => checks.remove(device_id),
            }
        };
        if previous.map(|(_, c)| c.result) != result {
            self.emit(Event::LocalAiChanged { child_uid: None, username: None, revision: 0 });
        }
    }

    fn handle_clear_local_ai_host(&self, peer: &PeerIdentity) -> Response {
        let cleared = {
            let store = self.lock_store();
            // A child left on would make the parent's tray share the model again.
            for c in store.list_children().unwrap_or_default() {
                let policy = store.get_child_local_ai(c.uid).unwrap_or_default();
                if policy.enabled
                    && let Err(e) = store.set_child_local_ai(c.uid, &ChildLocalAiPolicy { enabled: false, ..policy })
                {
                    return db_err(e);
                }
            }
            let _ = store.delete_setting(SETTING_LOCAL_AI_HOST_REPORT);
            match store.clear_local_ai_host() {
                Ok(was_present) => {
                    if was_present {
                        let _ = store.append_audit(
                            AuditSeverity::Info,
                            &peer.username,
                            "local_ai_host_cleared",
                            "stopped sharing Local AI host with household",
                        );
                    }
                    was_present
                }
                Err(e) => return db_err(e),
            }
        };
        if cleared {
            self.emit(Event::LocalAiChanged {
                child_uid: None,
                username: None,
                revision: 0,
            });
        }
        Response::ok(ResponseData::LocalAiAdminStatus(Box::new(
            self.build_local_ai_admin_status(),
        )))
    }

    fn handle_set_child_local_ai(
        &self,
        peer: &PeerIdentity,
        username: &str,
        raw_policy: &ChildLocalAiPolicy,
    ) -> Response {
        let policy = match validate_child_policy(raw_policy) {
            Ok(p) => p,
            Err(e) => return Response::err(ErrorCode::BadRequest, e),
        };
        let (child, changed, rev) = {
            let store = self.lock_store();
            let child = match require_child(&store, username) {
                Ok(c) => c,
                Err(r) => return *r,
            };
            let changed = match store.set_child_local_ai(child.uid, &policy) {
                Ok(c) => c,
                Err(e) => return db_err(e),
            };
            let rev = store
                .get_local_ai_host()
                .ok()
                .flatten()
                .map(|h| h.revision)
                .unwrap_or(0);
            if changed {
                let _ = store.append_audit(
                    AuditSeverity::Info,
                    &peer.username,
                    if policy.enabled {
                        "local_ai_child_enabled"
                    } else {
                        "local_ai_child_disabled"
                    },
                    &format!(
                        "{} Local AI for {} (recipes={}, harness={:?}, omp_auto_approve={})",
                        if policy.enabled { "enabled" } else { "disabled" },
                        child.username,
                        if policy.allowed_recipes.is_empty() {
                            "all".to_string()
                        } else {
                            policy.allowed_recipes.join(",")
                        },
                        policy.preferred_harness,
                        policy.omp_auto_approve
                    ),
                );
            }
            (child, changed, rev)
        };
        if changed {
            self.emit(Event::LocalAiChanged {
                child_uid: Some(child.uid),
                username: Some(child.username.clone()),
                revision: rev,
            });
        }
        Response::ok(ResponseData::LocalAiChildUpdated {
            username: child.username,
            policy,
        })
    }

    fn handle_get_my_local_ai_grant(&self, peer: &PeerIdentity) -> Response {
        let store = self.lock_store();
        let Ok(Some(child)) = store.get_child_by_uid(peer.uid) else {
            return Response::ok(ResponseData::LocalAiGrant(Box::new(None)));
        };
        let policy = store.get_child_local_ai(child.uid).unwrap_or_default();
        let host = store.get_local_ai_host().ok().flatten();
        let grant = build_child_grant(host.as_ref(), &policy);
        // A child on this computer gets the key here rather than through a sync.
        if grant.is_some() && let Some(host) = &host {
            let _ = store.record_local_ai_key_holder(&child.username, &child.display_name, host);
        }
        Response::ok(ResponseData::LocalAiGrant(Box::new(grant)))
    }

    fn handle_remote_session_start(&self, peer: &PeerIdentity, guardian_name: &str, remote_peer: Option<String>) -> Response {
        let clean_guardian = validate_guardian_label(guardian_name).unwrap_or_else(|_| "Guardian".to_string());
        let clean_peer = sanitize_remote_peer(remote_peer);
        if !self.dry_run && !can_start_view(peer.pid) {
            return Response::err(ErrorCode::Forbidden, "no parent is connected to this screen");
        }
        let child = {
            let store = self.lock_store();
            let child = match store.get_child_by_uid(peer.uid) {
                Ok(Some(c)) => c,
                Ok(None) => return Response::err(ErrorCode::Forbidden, "caller is not an enrolled child account"),
                Err(e) => return db_err(e),
            };
            if !store.is_child_remote_enabled(child.uid).unwrap_or(false) {
                return Response::err(ErrorCode::Forbidden, "remote Gliff screen assist is not enabled for this account");
            }
            let peer_note = clean_peer.as_deref().map(|p| format!(" from {p}")).unwrap_or_default();
            self.log_view(&store, child.uid, &clean_guardian, "remote_session_started", &format!("{clean_guardian} started Gliff screen assist for {}{peer_note}", child.username));
            child
        };
        {
            let mut all = self.remote_sessions.lock().expect("remote sessions lock");
            let views = all.entry(child.uid).or_default();
            // The child's account reports these, so it could report them without end.
            if views.len() >= 8 {
                views.remove(0);
            }
            views.push(ActiveRemoteSession { child_uid: child.uid, username: child.username.clone(), guardian_name: clean_guardian.clone(), peer: clean_peer.clone(), started_at: Utc::now() });
        }
        self.emit(Event::RemoteSessionChanged { child_uid: child.uid, username: child.username, active: true, guardian_name: clean_guardian.clone(), peer: clean_peer });
        Response::ok(ResponseData::RemoteSessionRecorded { active: true, guardian_name: clean_guardian })
    }

    /// Works for any account with a view on record, also after a parent turned access off or removed the child.
    /// Otherwise the notice would stay on their bar after the view closed.
    fn handle_remote_session_end(&self, peer: &PeerIdentity, guardian_name: &str, remote_peer: Option<String>) -> Response {
        let clean_guardian = validate_guardian_label(guardian_name).unwrap_or_else(|_| "Guardian".to_string());
        let clean_peer = sanitize_remote_peer(remote_peer);
        if let Some(prev) = self.forget_remote_session(peer.uid, Some((clean_guardian.as_str(), clean_peer.as_deref()))) {
            let secs = (Utc::now() - prev.started_at).num_seconds().max(0);
            self.log_view(&self.lock_store(), peer.uid, &clean_guardian, "remote_session_ended", &format!("{clean_guardian} ended Gliff screen assist for {} ({secs}s)", prev.username));
        } else if !peer.is_admin && !matches!(self.lock_store().get_child_by_uid(peer.uid), Ok(Some(_))) {
            return Response::err(ErrorCode::Forbidden, "caller is not an enrolled child account");
        }
        Response::ok(ResponseData::RemoteSessionRecorded { active: false, guardian_name: clean_guardian })
    }

    fn collect_fleet_maint_devices(
        &self,
        store: &Store,
        probe_fresh_local: bool,
    ) -> (Vec<DeviceMaintStatus>, Vec<DeviceRecord>) {
        let _ = store.prune_orphaned_device_maint_statuses(&self.sync.device_id);
        let sync_devices = store.list_sync_devices(Utc::now()).unwrap_or_default();
        let online_map: HashMap<String, bool> = sync_devices.iter().map(|d| (d.device_id.clone(), d.online)).collect();

        let active_job_for = |dev_id: &str| -> Option<String> {
            store
                .list_running_maint_jobs_for_device(dev_id)
                .ok()
                .and_then(|v| v.into_iter().next().map(|j| j.id))
                .or_else(|| {
                    store
                        .list_queued_maint_jobs_for_device(dev_id)
                        .ok()
                        .and_then(|v| v.into_iter().next().map(|j| j.id))
                })
        };

        let existing_local = store.get_device_maint_status(&self.sync.device_id).ok().flatten();
        let local_active = active_job_for(&self.sync.device_id);
        let had_existing_local = existing_local.is_some();
        let mut local_status = match (probe_fresh_local, existing_local) {
            (false, Some(mut st)) => {
                st.device_name = self.sync.device_name.clone();
                st.is_local = true;
                st.online = true;
                st.active_job_id = local_active;
                st
            }
            (_, existing) => probe_local_maint_status(
                &self.sync.device_id,
                &self.sync.device_name,
                existing.as_ref(),
                local_active,
            ),
        };
        #[cfg(test)]
        if let Some(ref pm) = self.local_pkg_manager_override {
            local_status.pkg_manager = pm.clone();
            if is_declarative_pkg_manager(pm) {
                local_status.distro = pm.to_ascii_lowercase();
                local_status.is_omarchy = false;
            }
        }
        if probe_fresh_local || !had_existing_local {
            let _ = store.upsert_device_maint_status(&local_status);
        }
        local_status.tray_version = self.running_tray();

        let mut devices = vec![local_status];
        let mut seen = HashSet::from([self.sync.device_id.clone()]);
        for mut st in store.list_device_maint_statuses().unwrap_or_default() {
            if let Some(&online) = online_map.get(&st.device_id)
                && seen.insert(st.device_id.clone())
            {
                st.is_local = false;
                st.online = online;
                if st.active_job_id.is_none() {
                    st.active_job_id = active_job_for(&st.device_id);
                }
                devices.push(st);
            }
        }
        for sd in &sync_devices {
            if seen.insert(sd.device_id.clone()) {
                let (distro, pkg_manager) = match sd.platform {
                    vesper_common::protocol::DevicePlatform::Android => ("android", "apk"),
                    vesper_common::protocol::DevicePlatform::Ipados => ("ipados", "appstore"),
                    vesper_common::protocol::DevicePlatform::Ios => ("ios", "appstore"),
                    vesper_common::protocol::DevicePlatform::Macos => ("macos", "brew"),
                    _ => ("linux", "unknown"),
                };
                devices.push(DeviceMaintStatus {
                    device_id: sd.device_id.clone(), device_name: sd.device_name.clone(), is_local: false, online: sd.online,
                    platform: sd.platform, distro: distro.to_string(), is_omarchy: false, pkg_manager: pkg_manager.to_string(),
                    has_flatpak: false, pending_system_updates: 0, pending_flatpak_updates: 0,
                    pending_packages_sample: Vec::new(), reboot_required: false,
                    last_checked_at: None, last_updated_at: None, active_job_id: active_job_for(&sd.device_id), tray_version: None,
                });
            }
        }
        (devices, sync_devices)
    }

    pub fn build_maint_overview(&self) -> MaintOverview {
        let store = self.lock_store();
        let (devices, sync_devices) = self.collect_fleet_maint_devices(&store, true);
        let release = self.build_release_info_with_fleet(&store, &devices, &sync_devices);
        let mut jobs = store.list_maint_jobs(30).unwrap_or_default();
        for device in sync_devices.iter().filter(|d| d.online) {
            self.mark_waiting_updates(&store, &device.device_id, &device.active_users, jobs.iter_mut().filter(|j| j.device_id == device.device_id));
        }
        MaintOverview { devices, jobs, release: Some(release) }
    }

    /// Updating Vesper behind its lock screen could log a child out on Omarchy and lose their work, so an update
    /// waits while a blocked child is among those `signed_in`, unless a parent chose to send it anyway. It never waits
    /// longer than `MAX_UPDATE_WAIT_HOURS`, so a blocked child can't keep a security fix away.
    pub(crate) fn mark_waiting_updates<'a>(&self, store: &Store, device_id: &str, signed_in: &[String], jobs: impl Iterator<Item = &'a mut MaintJob>) {
        let until = |j: &MaintJob| j.created_at + chrono::Duration::hours(MAX_UPDATE_WAIT_HOURS);
        let mut waiting = jobs
            .filter(|j| j.status == MaintJobStatus::Queued && updates_vesper(j) && Utc::now() < until(j) && !store.maint_job_sent_now(&j.id))
            .peekable();
        if waiting.peek().is_none() || !store.get_device_maint_status(device_id).ok().flatten().is_some_and(|d| d.is_omarchy) {
            return;
        }
        let blocked = store.list_children().unwrap_or_default().into_iter().find(|c| {
            signed_in.contains(&c.username) && self.build_child_status(store, c, Local::now()).is_ok_and(|s| !s.access.allowed)
        });
        if let Some(child) = blocked {
            waiting.for_each(|j| j.waits_for = Some(UpdateWait { child: child.display_name.clone(), until: until(j) }));
        }
    }

    fn handle_send_maint_job_now(&self, peer: &PeerIdentity, job_id: &str) -> Response {
        let job = {
            let store = self.lock_store();
            let job = match store.get_maint_job(job_id) {
                Ok(Some(job)) => job,
                Ok(None) => return Response::err(ErrorCode::NotFound, format!("maintenance job '{job_id}' not found")),
                Err(e) => return db_err(e),
            };
            if job.status != MaintJobStatus::Queued {
                return Response::err(ErrorCode::BadRequest, "this job is no longer waiting");
            }
            if let Err(e) = store.send_maint_job_now(job_id) {
                return db_err(e);
            }
            let _ = store.append_audit(AuditSeverity::Info, &peer.username, "maint_job_sent_now", &format!("{} on {}, without waiting for a blocked child to sign out", describe_job_action(&job), job.device_name));
            job
        };
        self.emit(Event::MaintJobUpdated { job: Box::new(job.clone()) });
        Response::ok(ResponseData::MaintJob(Box::new(job)))
    }

    fn build_release_info(&self, store: &Store) -> VesperReleaseInfo {
        let (devices, sync_devices) = self.collect_fleet_maint_devices(store, false);
        self.build_release_info_with_fleet(store, &devices, &sync_devices)
    }

    fn build_release_info_with_fleet(
        &self,
        store: &Store,
        maint_devices: &[DeviceMaintStatus],
        sync_devices: &[DeviceRecord],
    ) -> VesperReleaseInfo {
        let current_version = env!("CARGO_PKG_VERSION").to_string();
        let auto_update = store
            .get_setting(SETTING_AUTO_UPDATE_POLICY)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<AutoUpdatePolicy>(&raw).ok())
            .unwrap_or_default();
        let last_auto_attempted_version = store
            .get_setting(SETTING_LAST_AUTO_UPDATE_VER)
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty());
        let cached = self.release_cache.lock().expect("release cache lock").clone();
        let (latest_version, release_url, source, checked_at) = match cached {
            Some(c) => (c.latest_version, c.release_url, c.source, Some(c.checked_at)),
            None => (None, None, None, None),
        };
        let update_available = latest_version
            .as_deref()
            .is_some_and(|latest| is_newer_semver(latest, &current_version));
        let local_is_hub = self.effective_sync_role_with_store(store) != SyncRole::Spoke;
        let hub_device_name = local_is_hub
            .then(|| self.sync.device_name.trim().to_string())
            .filter(|s| !s.is_empty());
        let outdated_devices = build_outdated_devices(
            &current_version,
            latest_version.as_deref(),
            maint_devices,
            sync_devices,
            local_is_hub,
        );
        VesperReleaseInfo {
            current_version,
            latest_version,
            update_available,
            release_url,
            source,
            checked_at,
            auto_update,
            last_auto_attempted_version,
            hub_device_name,
            fleet_checked: true,
            outdated_devices,
        }
    }

    pub fn get_release_info(&self) -> VesperReleaseInfo {
        let store = self.lock_store();
        self.build_release_info(&store)
    }

    pub fn record_release_check(
        &self,
        latest_version: Option<String>,
        release_url: Option<String>,
        source: Option<String>,
    ) -> VesperReleaseInfo {
        *self.release_cache.lock().expect("release cache lock") = Some(CachedRelease {
            latest_version,
            release_url,
            source,
            checked_at: Utc::now(),
        });
        let info = self.get_release_info();
        self.emit(Event::ReleaseChecked {
            latest_version: info.latest_version.clone(),
            update_available: info.update_available,
        });
        info
    }

    pub fn any_child_actively_using_pc(&self) -> bool {
        let store = self.lock_store();
        let local_kids = store.list_children().unwrap_or_default();
        {
            let sessions = self.sessions.lock().expect("sessions lock");
            if local_kids.iter().any(|c| {
                sessions
                    .get(&c.uid)
                    .is_some_and(|s| s.online && !s.locked && !s.idle)
            }) {
                return true;
            }
        }
        store
            .list_sync_devices(Utc::now())
            .unwrap_or_default()
            .into_iter()
            .any(|d| d.online && !d.active_users.is_empty())
    }

    /// Evaluates opt-in auto-update policy & guardrails and dispatches safe updates when eligible.
    pub fn maybe_trigger_auto_update(&self) -> Vec<MaintJob> {
        if self.effective_sync_role() == SyncRole::Spoke {
            return Vec::new();
        }
        let overview = self.build_maint_overview();
        let Some(info) = overview.release else { return Vec::new() };
        let Some(latest) = info.latest_version.as_deref().filter(|_| info.auto_update.enabled) else {
            return Vec::new();
        };
        let sync_devices = self.lock_store().list_sync_devices(Utc::now()).unwrap_or_default();
        let ver_by_id: HashMap<String, String> = sync_devices.into_iter().map(|d| (d.device_id, d.version)).collect();
        let mut attempted: HashMap<String, String> = self.get_json_setting(SETTING_AUTO_UPDATE_ATTEMPTS).unwrap_or_default();
        // A computer that couldn't download it hasn't tried it yet. 75 is that exit code of vesper-self-update.
        let jobs = self.lock_store().list_maint_jobs(200).unwrap_or_default();
        attempted.retain(|id, _| jobs.iter().find(|j| j.device_id == *id && j.requested_by == "auto-update").is_none_or(|j| j.exit_code != Some(75)));

        // A computer that is off now is picked up by a later check, once it is back.
        let mut targets: Vec<DeviceMaintStatus> = overview.devices.into_iter().filter(|dev| {
            let behind = if dev.is_local {
                info.update_available
            } else {
                info.auto_update.include_spokes && ver_by_id.get(&dev.device_id).is_none_or(|v| is_newer_semver(latest, v))
            };
            behind
                && dev.online && dev.active_job_id.is_none() && dev.platform.is_linux() && !is_declarative_pkg_manager(&dev.pkg_manager)
                && attempted.get(&dev.device_id).is_none_or(|v| v != latest)
        }).collect();
        if targets.is_empty() {
            return Vec::new();
        }
        if info.auto_update.only_when_idle && self.any_child_actively_using_pc() {
            info!(version = %latest, "deferring auto-update while a child is actively using a computer");
            return Vec::new();
        }

        // Persist the attempts BEFORE queueing jobs so an upgrade that fails to install never retry-loops.
        attempted.retain(|_, v| v == latest);
        attempted.extend(targets.iter().map(|d| (d.device_id.clone(), latest.to_string())));
        {
            let store = self.lock_store();
            let _ = store.set_setting(SETTING_LAST_AUTO_UPDATE_VER, latest);
            let _ = store.set_setting(SETTING_AUTO_UPDATE_ATTEMPTS, &serde_json::json!(attempted).to_string());
            let names: Vec<&str> = targets.iter().map(|d| d.device_name.as_str()).collect();
            let _ = store.append_audit(
                AuditSeverity::Info,
                "auto-update",
                "auto_update_triggered",
                &format!("auto-update triggered for Vesper v{latest} on {}", names.join(", ")),
            );
        }

        // Dispatch Spokes first so the Hub queues their updates before restarting itself.
        targets.sort_by_key(|d| i32::from(d.is_local));
        let actor = PeerIdentity::synthetic(0, "auto-update", true);
        let mut queued = Vec::new();
        for dev in targets {
            let target = if dev.is_local { None } else { Some(dev.device_id) };
            if let Response::Ok { data: ResponseData::MaintJob(job) } =
                self.queue_vesper_update(&actor, target)
            {
                queued.push(*job);
            }
        }
        queued
    }

    fn handle_set_auto_update(&self, peer: &PeerIdentity, policy: AutoUpdatePolicy) -> Response {
        let detail = format!(
            "{} automatic Vesper updates (only_when_idle={}, include_spokes={})",
            if policy.enabled { "enabled" } else { "disabled" },
            policy.only_when_idle,
            policy.include_spokes
        );
        if let Err(resp) = self.save_json_setting(
            SETTING_AUTO_UPDATE_POLICY,
            &policy,
            &peer.username,
            "auto_update_policy_updated",
            &detail,
        ) {
            return resp;
        }
        if policy.enabled {
            let _ = self.maybe_trigger_auto_update();
            self.wake_release_check();
        }
        Response::ok(ResponseData::ReleaseInfo(Box::new(self.get_release_info())))
    }

    fn handle_check_vesper_release(&self) -> Response {
        if !self.dry_run
            && let Some((ver, url, src)) = fetch_latest_vesper_release()
        {
            let info = self.record_release_check(Some(ver), Some(url), Some(src));
            let _ = self.maybe_trigger_auto_update();
            return Response::ok(ResponseData::ReleaseInfo(Box::new(info)));
        }
        self.wake_release_check();
        Response::ok(ResponseData::ReleaseInfo(Box::new(self.get_release_info())))
    }

    fn handle_unpair_spoke(&self, peer: &PeerIdentity, keep_children: bool) -> Response {
        if self.sync.role == SyncRole::Spoke {
            return Response::err(
                ErrorCode::BadRequest,
                "Spoke mode is pinned via CLI flags / /etc/vesper/vesperd.env — edit vesperd.env and restart vesperd to unpair.",
            );
        }
        if self.effective_sync_role() != SyncRole::Spoke {
            return Response::err(ErrorCode::BadRequest, "This machine is not currently paired as a Spoke.");
        }
        let children_cleared = {
            let store = self.lock_store();
            for k in [
                SETTING_SPOKE_ENABLED,
                SETTING_SPOKE_HUB_URL,
                SETTING_SPOKE_TRUSTED_HUB,
                SETTING_SPOKE_TOKEN,
                SETTING_SPOKE_DEVICE_KEY,
                SETTING_SPOKE_DEVICE_NAME,
            ] {
                if let Err(e) = store.delete_setting(k) {
                    return db_err(e);
                }
            }
            if let Err(e) = crate::term::forget_hub(&store) {
                return db_err(e);
            }
            let mut cleared = 0usize;
            if !keep_children {
                for c in store.list_children().unwrap_or_default() {
                    if store.remove_child(&c.username).is_ok() {
                        cleared += 1;
                    }
                }
            }
            let _ = store.clear_local_ai_host();
            let _ = store.append_audit(
                AuditSeverity::Warn,
                &peer.username,
                "spoke_unpaired",
                &format!("unpaired Spoke from parent Hub (children_cleared={cleared}, keep_children={keep_children})"),
            );
            cleared
        };
        *self.hub_answer.lock().expect("hub answer lock") = HubAnswer::Waiting;
        *self.local_pair.lock().expect("local pair lock") = LocalPairSession::fresh();
        self.sync_web_policies();
        self.sync_remote_authorized_keys();
        self.wake_pair_loop();
        info!(children_cleared, keep_children, "unpaired Spoke machine");
        Response::ok(ResponseData::SpokeUnpaired { children_cleared })
    }

    fn queue_vesper_update(&self, peer: &PeerIdentity, device_id: Option<String>) -> Response {
        self.handle_run_maint_job(
            peer,
            device_id,
            MaintAction::InstallPackage,
            Some(PackageSource::System),
            Some(VESPER_PACKAGE.to_string()),
        )
    }

    fn handle_run_maint_job(
        &self,
        peer: &PeerIdentity,
        device_id: Option<String>,
        action: MaintAction,
        source: Option<PackageSource>,
        package_name: Option<String>,
    ) -> Response {
        let (clean_source, clean_pkg) = match action {
            MaintAction::InstallPackage | MaintAction::RemovePackage => {
                let src = source.unwrap_or(PackageSource::System);
                let Some(raw_pkg) = package_name.as_deref() else {
                    return Response::err(ErrorCode::BadRequest, "package_name is required for install/remove actions");
                };
                match validate_package_name(src, raw_pkg) {
                    Ok(valid) => (Some(src), Some(valid)),
                    Err(e) => return Response::err(ErrorCode::BadRequest, e),
                }
            }
            _ => (None, None),
        };

        let (target_id, target_name, is_local, target_platform, target_version) = match device_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            None => (self.sync.device_id.clone(), self.sync.device_name.clone(), true, vesper_common::protocol::DevicePlatform::Linux, env!("CARGO_PKG_VERSION").to_string()),
            Some(id) if id == self.sync.device_id || id == "local" => (self.sync.device_id.clone(), self.sync.device_name.clone(), true, vesper_common::protocol::DevicePlatform::Linux, env!("CARGO_PKG_VERSION").to_string()),
            Some(id) => {
                let devices = self.lock_store().list_sync_devices(Utc::now()).unwrap_or_default();
                let named = devices.iter().filter(|d| d.device_name == id).count() + usize::from(self.sync.device_name == id);
                let found = devices.iter().find(|d| d.device_id == id).or_else(|| devices.iter().find(|d| named == 1 && d.device_name == id));
                match (found, named) {
                    (Some(d), _) => (d.device_id.clone(), d.device_name.clone(), false, d.platform, d.version.clone()),
                    (None, 0) => return Response::err(ErrorCode::NotFound, format!("unknown target device '{id}'")),
                    (None, 1) => (self.sync.device_id.clone(), self.sync.device_name.clone(), true, vesper_common::protocol::DevicePlatform::Linux, env!("CARGO_PKG_VERSION").to_string()),
                    (None, _) => return Response::err(ErrorCode::BadRequest, format!("more than one device is named '{id}'; use its ID from `vesperctl sync status`")),
                }
            }
        };

        let target_maint = self.lock_store().get_device_maint_status(&target_id).ok().flatten();
        let effective_platform = target_maint.as_ref().map(|st| st.platform).filter(|p| !p.is_linux()).unwrap_or(target_platform);
        if !effective_platform.is_linux() {
            return Response::err(
                ErrorCode::BadRequest,
                format!(
                    "'{target_name}' is a {} device and does not support Linux maintenance jobs (it updates via the app).",
                    effective_platform.display_name()
                ),
            );
        }
        if target_maint.as_ref().is_some_and(|st| is_docker_pkg_manager(&st.pkg_manager)) && action != MaintAction::HealthCheck {
            return Response::err(
                ErrorCode::BadRequest,
                format!("'{target_name}' runs in Docker, so Vesper can't update or restart it. On its server, in the folder with compose.yaml, run: {DOCKER_UPDATE_COMMAND}"),
            );
        }
        if let Some(ref st) = target_maint
            && is_declarative_pkg_manager(&st.pkg_manager)
            && !matches!(action, MaintAction::Reboot | MaintAction::HealthCheck)
            && !(matches!(action, MaintAction::InstallPackage | MaintAction::RemovePackage)
                && clean_source == Some(PackageSource::Flatpak)
                && st.has_flatpak)
        {
            return Response::err(
                ErrorCode::BadRequest,
                format!("'{target_name}' runs declarative NixOS; update or install system packages via nixos-rebuild / your NixOS config instead."),
            );
        }
        if let Some(ref st) = target_maint
            && !is_local
            && action == MaintAction::InstallPackage
            && clean_source == Some(PackageSource::System)
            && clean_pkg.as_deref() == Some(VESPER_PACKAGE)
            && needs_system_update_for_vesper(&st.pkg_manager, &target_version)
        {
            return Response::err(
                ErrorCode::BadRequest,
                format!("'{target_name}' (v{target_version}) needs one full system update first. After that, Update Now works."),
            );
        }

        if action == MaintAction::HealthCheck && !is_local && !supports_health_check(&target_version) {
            return Response::err(
                ErrorCode::BadRequest,
                format!("'{target_name}' (v{target_version}) needs a newer Vesper to run health checks. Use Update Now first."),
            );
        }

        let job = MaintJob {
            id: uuid::Uuid::new_v4().to_string(),
            device_id: target_id,
            device_name: target_name.clone(),
            action,
            source: clean_source,
            package_name: clean_pkg,
            requested_by: peer.username.clone(),
            status: MaintJobStatus::Queued,
            exit_code: None,
            summary: Some(if is_local { "Queued locally".to_string() } else { format!("Queued for {target_name} (runs on next spoke sync)") }),
            log_tail: String::new(),
            created_at: Utc::now(),
            started_at: None,
            finished_at: None,
            waits_for: None,
        };
        {
            let store = self.lock_store();
            if let Err(e) = store.create_maint_job(&job) {
                return db_err(e);
            }
            let _ = store.append_audit(AuditSeverity::Info, &peer.username, "maint_job_queued", &format!("{} on {}", describe_job_action(&job), job.device_name));
        }
        self.emit(Event::MaintJobUpdated { job: Box::new(job.clone()) });
        if is_local {
            poll_local_maint_jobs(self);
            if let Ok(Some(fresh)) = self.lock_store().get_maint_job(&job.id) {
                return Response::ok(ResponseData::MaintJob(Box::new(fresh)));
            }
        }
        Response::ok(ResponseData::MaintJob(Box::new(job)))
    }

    fn handle_get_maint_job_log(&self, job_id: &str) -> Response {
        match self.lock_store().get_maint_job(job_id) {
            Ok(Some(mut job)) => {
                if job.device_id == self.sync.device_id {
                    let live = read_log_tail(&self.maint_dir, &job.id);
                    if !live.is_empty() {
                        job.log_tail = live;
                    }
                }
                Response::ok(ResponseData::MaintJob(Box::new(job)))
            }
            Ok(None) => Response::err(ErrorCode::NotFound, format!("maintenance job '{job_id}' not found")),
            Err(e) => db_err(e),
        }
    }

    fn handle_set_schedule(&self, peer: &PeerIdentity, username: &str, schedules: &[vesper_common::protocol::DaySchedule]) -> Response {
        let store = self.lock_store();
        let child = match require_child(&store, username) { Ok(c) => c, Err(r) => return *r };
        if let Err(e) = store.set_schedules(child.uid, schedules) { return db_err(e); }
        let _ = store.append_audit(AuditSeverity::Info, &peer.username, "schedule_updated", &format!("updated {} schedule entries for {username}", schedules.len()));
        self.emit_child_status(&store, &child);
        Response::ok(ResponseData::Schedules { username: child.username, schedules: schedules.to_vec() })
    }

    /// When a child's `active_secs_today` already exceeds `daily_limit + bonus` (e.g. after lowering
    /// a schedule mid-day or an earlier overshoot), top up a ScreenTime grant by the deficit so
    /// granting `+30m` always gives the child a full 30 minutes of usable time from right now.
    pub(crate) fn effective_screen_time_grant_mins(
        &self,
        store: &Store,
        child: &ChildRecord,
        requested_mins: u32,
        now_local: DateTime<Local>,
    ) -> u32 {
        let today = now_local.date_naive();
        let today_s = today.format("%Y-%m-%d").to_string();
        let schedules = store.get_schedules(child.uid).unwrap_or_default();
        let active_secs = store
            .active_secs_on_date(child.uid, today)
            .unwrap_or(0)
            .saturating_add(
                store
                    .other_devices_active_secs(&child.username, &self.sync.device_id, today)
                    .unwrap_or(0),
            );
        let grants = store.active_grants(child.uid, now_local.to_utc()).unwrap_or_default();
        let holiday = store
            .get_child_holiday_date(child.uid)
            .ok()
            .flatten()
            .as_deref()
            == Some(today_s.as_str());
        let decision = evaluate_access_with_holiday(child, &schedules, active_secs, &grants, now_local, holiday);
        let deficit_mins = match decision.daily_limit_secs {
            Some(lim) => {
                let budget = lim.saturating_add(decision.bonus_secs_today);
                active_secs.saturating_sub(budget).div_ceil(60).min(u64::from(u32::MAX)) as u32
            }
            None => 0,
        };
        requested_mins.saturating_add(deficit_mins)
    }

    /// Computes a stacking expiry time for a `DowntimeBypass` grant: adds `requested_mins`
    /// on top of any currently remaining allowed-window or existing bypass time.
    fn downtime_bypass_expires_at(
        &self,
        store: &Store,
        child: &ChildRecord,
        requested_mins: u32,
        now_local: DateTime<Local>,
    ) -> DateTime<Utc> {
        let now_utc: DateTime<Utc> = now_local.to_utc();
        let today_s = now_local.date_naive().format("%Y-%m-%d").to_string();
        let schedules = store.get_schedules(child.uid).unwrap_or_default();
        let grants = store.active_grants(child.uid, now_utc).unwrap_or_default();
        let holiday = store
            .get_child_holiday_date(child.uid)
            .ok()
            .flatten()
            .as_deref()
            == Some(today_s.as_str());
        let base_secs = effective_window_remaining_secs(&schedules, &grants, now_local, holiday).unwrap_or(0);
        now_utc
            + ChronoDuration::seconds(base_secs.min(i64::MAX as u64) as i64)
            + ChronoDuration::minutes(i64::from(requested_mins))
    }

    /// When a parent grants `ScreenTime` right before or during bedtime/downtime, adds a
    /// companion `DowntimeBypass` so the granted minutes actually take effect immediately.
    /// Does nothing mid-day when bedtime is farther away than `requested_mins`.
    pub(crate) fn maybe_extend_downtime_for_grant(
        &self,
        store: &Store,
        child: &ChildRecord,
        requested_mins: u32,
        now_local: DateTime<Local>,
        granted_by: &str,
        reason: Option<String>,
    ) -> Option<Grant> {
        let now_utc: DateTime<Utc> = now_local.to_utc();
        let today = now_local.date_naive();
        let today_s = today.format("%Y-%m-%d").to_string();
        let schedules = store.get_schedules(child.uid).unwrap_or_default();
        let grants = store.active_grants(child.uid, now_utc).unwrap_or_default();
        let holiday = store
            .get_child_holiday_date(child.uid)
            .ok()
            .flatten()
            .as_deref()
            == Some(today_s.as_str());
        let window_secs = effective_window_remaining_secs(&schedules, &grants, now_local, holiday)?;
        let active_secs = store
            .active_secs_on_date(child.uid, today)
            .unwrap_or(0)
            .saturating_add(
                store
                    .other_devices_active_secs(&child.username, &self.sync.device_id, today)
                    .unwrap_or(0),
            );
        let decision = evaluate_access_with_holiday(child, &schedules, active_secs, &grants, now_local, holiday);
        let req_secs = u64::from(requested_mins) * 60;
        let expires_at = if decision.lock_reason == Some(LockReason::OutsideAllowedHours) || decision.limited_by_window {
            // Bedtime is already the active bottleneck: stack +requested_mins past the current window/bypass end.
            now_utc
                + ChronoDuration::seconds(window_secs.min(i64::MAX as u64) as i64)
                + ChronoDuration::minutes(i64::from(requested_mins))
        } else if window_secs < req_secs {
            // Daily budget ran out shortly before bedtime: ensure the full requested_mins are usable now.
            now_utc + ChronoDuration::minutes(i64::from(requested_mins))
        } else {
            return None;
        };
        store
            .add_grant(NewGrant {
                child_uid: child.uid,
                kind: GrantKind::DowntimeBypass,
                delta_mins: requested_mins,
                target: None,
                granted_by,
                reason,
                expires_at,
            })
            .ok()
    }

    fn handle_grant_time(&self, peer: &PeerIdentity, username: &str, kind: GrantKind, minutes: u32, target: Option<String>, reason: Option<String>) -> Response {
        if minutes == 0 || minutes > MAX_GRANT_MINUTES {
            return Response::err(ErrorCode::BadRequest, format!("minutes must be between 1 and {MAX_GRANT_MINUTES}"));
        }
        if reason.as_ref().is_some_and(|r| r.len() > MAX_TEXT_LEN) {
            return Response::err(ErrorCode::BadRequest, format!("reason exceeds {MAX_TEXT_LEN} bytes"));
        }
        let store = self.lock_store();
        let child = match require_child(&store, username) { Ok(c) => c, Err(r) => return *r };
        let now = Utc::now();
        let now_local = Local::now();
        let effective_mins = if kind == GrantKind::ScreenTime {
            self.effective_screen_time_grant_mins(&store, &child, minutes, now_local)
        } else {
            minutes
        };
        let expires_at = match kind {
            GrantKind::ScreenTime => end_of_local_day_utc(now_local).max(now + ChronoDuration::minutes(i64::from(minutes))),
            GrantKind::DowntimeBypass => self.downtime_bypass_expires_at(&store, &child, minutes, now_local),
            GrantKind::AppUnlock => self.app_unlock_expires_at(&store, &child, target.as_deref(), minutes, now),
            _ => now + ChronoDuration::minutes(i64::from(minutes)),
        };
        if kind == GrantKind::ScreenTime {
            self.maybe_extend_downtime_for_grant(&store, &child, minutes, now_local, &peer.username, reason.clone());
        }
        let grant = match store.add_grant(NewGrant {
            child_uid: child.uid, kind, delta_mins: effective_mins, target, granted_by: &peer.username, reason: reason.clone(), expires_at,
        }) {
            Ok(g) => g,
            Err(e) => return db_err(e),
        };
        let _ = store.append_audit(AuditSeverity::Info, &peer.username, "grant_added", &format!("{:?} +{}m to {} ({})", kind, minutes, child.username, reason.as_deref().unwrap_or("no reason")));
        self.grace_deadlines.lock().expect("grace lock").remove(&child.uid);
        self.emit_child_status(&store, &child);
        Response::ok(ResponseData::Grant(grant))
    }

    fn handle_lock_child(&self, peer: &PeerIdentity, username: &str, minutes: Option<u32>) -> Response {
        let store = self.lock_store();
        let child = match require_child(&store, username) { Ok(c) => c, Err(r) => return *r };
        let lock_until = match minutes {
            Some(m) if m > 0 && m <= 7 * 24 * 60 => Utc::now() + ChronoDuration::minutes(i64::from(m)),
            Some(_) => return Response::err(ErrorCode::BadRequest, "invalid lock duration"),
            None => Utc::now() + ChronoDuration::days(3650),
        };
        let updated = match store.set_manual_lock(child.uid, Some(lock_until)) { Ok(c) => c, Err(e) => return db_err(e) };
        let _ = store.append_audit(AuditSeverity::Info, &peer.username, "child_locked", &format!("locked {} until {}", updated.username, lock_until.to_rfc3339()));
        self.emit_child_status(&store, &updated);
        Response::ok(ResponseData::Child(updated))
    }

    fn handle_unlock_child(&self, peer: &PeerIdentity, username: &str) -> Response {
        let store = self.lock_store();
        let child = match require_child(&store, username) { Ok(c) => c, Err(r) => return *r };
        let updated = match store.set_manual_lock(child.uid, None) { Ok(c) => c, Err(e) => return db_err(e) };
        let _ = store.append_audit(AuditSeverity::Info, &peer.username, "child_unlocked", &format!("cleared manual lock for {}", updated.username));
        self.grace_deadlines.lock().expect("grace lock").remove(&updated.uid);
        self.emit_child_status(&store, &updated);
        Response::ok(ResponseData::Child(updated))
    }

    fn handle_resolve_request(&self, peer: &PeerIdentity, request_id: &str, approve: bool, override_mins: Option<u32>) -> Response {
        let store = self.lock_store();
        let resolved = match store.resolve_request(request_id, approve, &peer.username) { Ok(r) => r, Err(e) => return db_err(e) };
        if approve {
            let mins = override_mins.unwrap_or(resolved.requested_mins).clamp(1, MAX_GRANT_MINUTES);
            let now_local = Local::now();
            let now: DateTime<Utc> = now_local.into();
            let dur = ChronoDuration::minutes(i64::from(mins));
            let child_opt = store.get_child_by_uid(resolved.child_uid).ok().flatten();
            let (kind, expires_at) = match resolved.kind {
                RequestKind::MoreTime => (GrantKind::ScreenTime, end_of_local_day_utc(now_local).max(now + dur)),
                RequestKind::DowntimeBypass => {
                    let exp = child_opt.as_ref().map_or_else(
                        || now + dur,
                        |c| self.downtime_bypass_expires_at(&store, c, mins, now_local),
                    );
                    (GrantKind::DowntimeBypass, exp)
                }
                RequestKind::UnlockApp => {
                    let exp = child_opt.as_ref().map_or_else(
                        || now + dur,
                        |c| self.app_unlock_expires_at(&store, c, resolved.target.as_deref(), mins, now),
                    );
                    (GrantKind::AppUnlock, exp)
                }
            };
            let grant_reason = Some(format!("Approved request {}", resolved.id));
            let mut companion_downtime_expires_at = None;
            let effective_mins = if kind == GrantKind::ScreenTime
                && let Some(ref child) = child_opt
            {
                companion_downtime_expires_at = self
                    .maybe_extend_downtime_for_grant(&store, child, mins, now_local, &peer.username, grant_reason.clone())
                    .map(|g| g.expires_at);
                self.effective_screen_time_grant_mins(&store, child, mins, now_local)
            } else {
                mins
            };
            let _ = store.add_grant(NewGrant {
                child_uid: resolved.child_uid, kind, delta_mins: effective_mins, target: resolved.target.clone(),
                granted_by: &peer.username, reason: grant_reason, expires_at,
            });
            if let Some(ref child) = child_opt {
                self.record_approved_request_cooldown(
                    &store,
                    child,
                    &resolved,
                    mins,
                    expires_at,
                    companion_downtime_expires_at,
                    now_local,
                );
            }
            self.grace_deadlines.lock().expect("grace lock").remove(&resolved.child_uid);
        }
        let _ = store.append_audit(
            AuditSeverity::Info,
            &peer.username,
            if approve { "request_approved" } else { "request_denied" },
            &format!("request {} for {}", resolved.id, resolved.username),
        );
        self.emit(Event::RequestResolved { request: resolved.clone() });
        if let Ok(Some(child)) = store.get_child_by_uid(resolved.child_uid) {
            self.emit_child_status(&store, &child);
        }
        Response::ok(ResponseData::Request(resolved))
    }

    #[allow(clippy::too_many_arguments)]
    fn record_approved_request_cooldown(
        &self,
        store: &Store,
        child: &ChildRecord,
        resolved: &TimeRequest,
        approved_mins: u32,
        grant_expires_at: DateTime<Utc>,
        companion_downtime_expires_at: Option<DateTime<Utc>>,
        now_local: DateTime<Local>,
    ) {
        let now_utc: DateTime<Utc> = now_local.into();
        let today = now_local.date_naive();
        let today_s = today.format("%Y-%m-%d").to_string();
        let schedules = store.get_schedules(child.uid).unwrap_or_default();
        let holiday_today = store
            .get_child_holiday_date(child.uid)
            .ok()
            .flatten()
            .as_deref()
            == Some(today_s.as_str());
        let active_grants = store.active_grants(child.uid, now_utc).unwrap_or_default();
        let active_secs = store
            .active_secs_on_date(child.uid, today)
            .unwrap_or(0)
            .saturating_add(
                store
                    .other_devices_active_secs(&child.username, &self.sync.device_id, today)
                    .unwrap_or(0),
            );

        let new_cd = if resolved.kind == RequestKind::MoreTime {
            let eff_day = if holiday_today {
                chrono::Weekday::Sat
            } else {
                now_local.weekday()
            };
            let daily_limit_mins = schedule_for_weekday(&schedules, eff_day)
                .and_then(|s| s.daily_limit_mins);
            if let Some(base_mins) = daily_limit_mins {
                let bonus_secs_today: u64 = active_grants
                    .iter()
                    .filter(|g| g.kind == GrantKind::ScreenTime && g.expires_at > now_utc)
                    .map(|g| u64::from(g.delta_mins) * 60)
                    .sum();
                let budget_target_secs = (u64::from(base_mins) * 60).saturating_add(bonus_secs_today);
                ApprovedRequestCooldown {
                    request_id: resolved.id.clone(),
                    kind: resolved.kind,
                    target: resolved.target.clone(),
                    approved_at: now_utc,
                    expires_at: grant_expires_at,
                    budget_date: Some(today_s),
                    budget_target_secs: Some(budget_target_secs),
                }
            } else {
                let wall_exp = companion_downtime_expires_at
                    .unwrap_or_else(|| now_utc + ChronoDuration::minutes(i64::from(approved_mins)));
                ApprovedRequestCooldown {
                    request_id: resolved.id.clone(),
                    kind: resolved.kind,
                    target: resolved.target.clone(),
                    approved_at: now_utc,
                    expires_at: wall_exp,
                    budget_date: None,
                    budget_target_secs: None,
                }
            }
        } else {
            ApprovedRequestCooldown {
                request_id: resolved.id.clone(),
                kind: resolved.kind,
                target: resolved.target.clone(),
                approved_at: now_utc,
                expires_at: grant_expires_at,
                budget_date: None,
                budget_target_secs: None,
            }
        };

        // Keep whichever cooldown produces the longer remaining wait so approving a short
        // request cannot shorten an already-longer active cooldown.
        let existing_cd = store.get_child_request_cooldown(child.uid).ok().flatten();
        let existing_wait = existing_cd.as_ref().map_or(0, |cd| {
            evaluate_request_eligibility(
                None,
                false,
                Some(cd),
                &schedules,
                active_secs,
                &active_grants,
                now_local,
                holiday_today,
            )
            .wait_secs
        });
        let new_wait = evaluate_request_eligibility(
            None,
            false,
            Some(&new_cd),
            &schedules,
            active_secs,
            &active_grants,
            now_local,
            holiday_today,
        )
        .wait_secs;
        if existing_wait == 0 || new_wait >= existing_wait {
            let _ = store.set_child_request_cooldown(child.uid, Some(&new_cd));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_add_app_rule(
        &self,
        peer: &PeerIdentity,
        username: &str,
        label: &str,
        match_type: AppMatchType,
        match_value: &str,
        action: AppAction,
        daily_limit_mins: Option<u32>,
        allowed_day_mask: Option<u8>,
        allowed_window: Option<TimeWindow>,
    ) -> Response {
        if label.len() > MAX_TEXT_LEN || match_value.len() > MAX_TEXT_LEN {
            return Response::err(ErrorCode::BadRequest, "app rule fields exceed length limit");
        }
        if daily_limit_mins.is_some_and(|m| m > MAX_GRANT_MINUTES) {
            return Response::err(ErrorCode::BadRequest, format!("daily_limit_mins exceeds {MAX_GRANT_MINUTES}"));
        }
        let store = self.lock_store();
        let child = match require_child(&store, username) { Ok(c) => c, Err(r) => return *r };
        match store.add_app_rule(NewAppRule {
            child_uid: child.uid, label, match_type, match_value, action, daily_limit_mins,
            allowed_day_mask, allowed_window,
        }) {
            Ok(rule) => {
                let _ = store.append_audit(AuditSeverity::Info, &peer.username, "app_rule_added", &format!("{:?} {:?}:{} ({}) for {}", rule.action, rule.match_type, rule.match_value, rule.label, child.username));
                Response::ok(ResponseData::AppRule(rule))
            }
            Err(e) => db_err(e),
        }
    }

    fn handle_add_focus_window(
        &self,
        peer: &PeerIdentity,
        username: &str,
        label: &str,
        day_mask: u8,
        window: &TimeWindow,
        pause_budget: bool,
    ) -> Response {
        let store = self.lock_store();
        let child = match require_child(&store, username) { Ok(c) => c, Err(r) => return *r };
        match store.add_focus_window(child.uid, label, day_mask, window, pause_budget) {
            Ok(fw) => {
                let _ = store.append_audit(AuditSeverity::Info, &peer.username, "focus_window_added", &format!("{} ({}) for {}", fw.label, fw.window.format_range(), child.username));
                Response::ok(ResponseData::FocusWindow(fw))
            }
            Err(e) => db_err(e),
        }
    }

    fn handle_adjust_time_bank(&self, peer: &PeerIdentity, username: &str, delta_mins: i32, reason: Option<String>) -> Response {
        if delta_mins == 0 || delta_mins.abs() > 480 {
            return Response::err(ErrorCode::BadRequest, "delta_mins must be non-zero and within ±480 minutes");
        }
        let store = self.lock_store();
        let child = match require_child(&store, username) { Ok(c) => c, Err(r) => return *r };
        match store.adjust_time_bank_mins(child.uid, delta_mins) {
            Ok(balance_mins) => {
                let r = reason.as_deref().unwrap_or("guardian adjustment");
                let _ = store.append_audit(AuditSeverity::Info, &peer.username, "time_bank_adjusted", &format!("{delta_mins:+}m for {} -> {balance_mins}m ({r})", child.username));
                Response::ok(ResponseData::TimeBank { username: child.username, balance_mins, grant: None })
            }
            Err(e) => db_err(e),
        }
    }

    fn handle_redeem_time_bank(&self, peer: &PeerIdentity, username: Option<&str>, minutes: u32) -> Response {
        let target = username.unwrap_or(&peer.username);
        let now_local = Local::now();
        let is_spoke = self.effective_sync_role() == SyncRole::Spoke;
        let (child, balance_mins, grant, access) = {
            let store = self.lock_store();
            let child = match require_child(&store, target) { Ok(c) => c, Err(r) => return *r };
            let balance_mins = match store.redeem_time_bank_mins(child.uid, minutes) {
                Ok(b) => b,
                Err(e) => return db_err(e),
            };
            let now = Utc::now();
            let end_of_day = end_of_local_day_utc(now_local)
                .max(now + ChronoDuration::minutes(i64::from(minutes)));
            let reason = format!("Redeemed {minutes}m from earned time bank");
            let downtime_grant = self.maybe_extend_downtime_for_grant(
                &store,
                &child,
                minutes,
                now_local,
                "time_bank",
                Some(reason.clone()),
            );
            let effective_mins = self.effective_screen_time_grant_mins(&store, &child, minutes, now_local);
            let grant = match store.add_grant(NewGrant {
                child_uid: child.uid,
                kind: GrantKind::ScreenTime,
                delta_mins: effective_mins,
                target: None,
                granted_by: "time_bank",
                reason: Some(reason),
                expires_at: end_of_day,
            }) {
                Ok(g) => g,
                Err(e) => return db_err(e),
            };
            if is_spoke {
                let mut local_grants = vec![grant.clone()];
                if let Some(dg) = downtime_grant {
                    local_grants.push(dg);
                }
                let _ = store.record_bank_redemption_with_grants(
                    &BankRedemption {
                        id: grant.id.clone(),
                        username: child.username.clone(),
                        minutes,
                        created_at: now,
                    },
                    &local_grants,
                    false,
                );
            }
            let _ = store.append_audit(AuditSeverity::Info, &peer.username, "time_bank_redeemed", &format!("redeemed {minutes}m for {} ({balance_mins}m left in bank)", child.username));
            let access = self.build_child_status(&store, &child, now_local).map(|s| s.access).ok();
            (child, balance_mins, grant, access)
        };
        if let Some(access) = access {
            self.emit(Event::StatusChanged { child_uid: child.uid, username: child.username.clone(), access });
        }
        self.wake_spoke_sync();
        Response::ok(ResponseData::TimeBank { username: child.username, balance_mins, grant: Some(grant) })
    }

    fn handle_update_all_devices(&self, peer: &PeerIdentity, only_outdated: bool) -> Response {
        let hub_ver = env!("CARGO_PKG_VERSION");
        let overview = self.build_maint_overview();
        let latest_ver = overview
            .release
            .as_ref()
            .and_then(|r| r.latest_version.as_deref());
        let sync_devices = self.lock_store().list_sync_devices(Utc::now()).unwrap_or_default();
        let ver_by_id: HashMap<String, String> = sync_devices.into_iter().map(|d| (d.device_id, d.version)).collect();

        // Update Spokes first, Hub last so Spoke jobs are queued cleanly before the Hub restarts.
        let mut devices = overview.devices;
        devices.sort_by_key(|d| i32::from(d.is_local));

        let mut queued = Vec::new();
        for dev in devices {
            if !dev.online || dev.active_job_id.is_some() || !dev.platform.is_linux() || is_declarative_pkg_manager(&dev.pkg_manager) {
                continue;
            }
            let version_behind = if dev.is_local {
                is_device_version_behind(hub_ver, true, hub_ver, latest_ver)
            } else {
                ver_by_id
                    .get(&dev.device_id)
                    .is_some_and(|v| is_device_version_behind(v, false, hub_ver, latest_ver))
            };
            if only_outdated && !version_behind { continue; }
            let target = if dev.is_local { None } else { Some(dev.device_id) };
            if let Response::Ok { data: ResponseData::MaintJob(job) } = self.queue_vesper_update(peer, target) {
                queued.push(*job);
            }
        }
        Response::ok(ResponseData::MaintBatch { jobs: queued })
    }

    /// For changes that let someone else run this Hub.
    pub(crate) fn alert_parents(&self, action: &str, message: &str) {
        self.emit(Event::SecurityAlert { child_uid: None, severity: AuditSeverity::Severe, action: action.into(), message: message.into() });
    }

    /// Who may set the PIN, from the console or `vesperctl`.
    fn confirm_pin_change(&self, peer: &PeerIdentity, current_pin: Option<&str>) -> Result<(), (u16, String)> {
        // Until there is a PIN, only an administrator on this computer can open its console without Tailscale, and
        // setting up there means claiming the Hub and then choosing the PIN.
        // The owner's Tailscale login replaces a forgotten PIN, for a Hub without a screen.
        if self.is_new_hub() || (is_console_here(peer) && !self.has_parent_pin()) || self.is_owner_on_tailscale(peer) {
            return Ok(());
        }
        self.confirm_owner(peer, current_pin)
    }

    fn handle_set_pin(&self, peer: &PeerIdentity, pin: &str, current_pin: Option<&str>) -> Response {
        let hash = match hash_pin(pin) { Ok(h) => h, Err(m) => return Response::err(ErrorCode::BadRequest, m) };
        if let Err(refusal) = self.confirm_pin_change(peer, current_pin) {
            return owner_refusal(refusal);
        }
        self.save_parent_pin(peer, pin, &hash, current_pin).map_or_else(db_err, |()| Response::ok(ResponseData::PinUpdated))
    }

    /// Saves a PIN that `peer` may set, and tells parents when it replaces another. The owner over Tailscale and an
    /// administrator on this computer don't need the old one, so a wrong one from them counts as none.
    fn save_parent_pin(&self, peer: &PeerIdentity, pin: &str, hash: &str, current_pin: Option<&str>) -> Result<(), DbError> {
        let old = self.get_setting_str(SETTING_PARENT_PIN_HASH).filter(|h| !h.trim().is_empty());
        let without_old = old.as_deref().is_some_and(|h| !current_pin.is_some_and(|pin| verify_pin(pin, h)));
        let (severity, details) = if !without_old {
            (AuditSeverity::Info, "updated Argon2id Parent PIN hash".to_string())
        } else if self.is_owner_on_tailscale(peer) {
            (AuditSeverity::Severe, format!("the owner ({}) replaced the Parent PIN over Tailscale without the old one", peer.username.trim_start_matches("tailscale:")))
        } else {
            (AuditSeverity::Severe, format!("an administrator ({}) replaced the Parent PIN at the Hub computer without the old one", peer.username))
        };
        {
            let store = self.lock_store();
            store.set_setting(SETTING_PARENT_PIN_HASH, hash)?;
            note_digits(&store, pin, hash);
            let _ = store.append_audit(severity, &peer.username, "parent_pin_updated", &details);
        }
        self.clear_all_web_sessions();
        if old.is_some() {
            let what = if without_old { "replaced without the old one" } else { "changed" };
            self.alert_parents("parent_pin_updated", &format!("The Parent PIN was {what}. If that wasn't you, open Vesper now."));
        }
        Ok(())
    }

    /// Only a Hub needs to be reached by other computers. If another program has the port, opening it would
    /// let home networks into that program instead.
    fn open_firewall(&self, actor: &str, port: u16) {
        if self.effective_sync_role() != SyncRole::Spoke && port_is_free(port) {
            self.audit_firewall(actor, port, "firewall_opened", "let home networks through the firewall to", crate::firewall::open(port, &probe_lan_ipv4_addrs()));
        }
    }

    fn close_firewall(&self, actor: &str, port: u16) {
        self.audit_firewall(actor, port, "firewall_closed", "removed Vesper's firewall rules for", crate::firewall::close(port));
    }

    fn audit_firewall(&self, actor: &str, port: u16, action: &str, what: &str, done: Result<usize, String>) {
        let (severity, action, detail) = match done {
            Ok(0) => return,
            Ok(n) => (AuditSeverity::Info, action, format!("{what} port {port} ({n} rules)")),
            Err(e) => {
                warn!("firewall change for port {port} failed: {e}");
                (AuditSeverity::Warn, "firewall_failed", format!("could not change the firewall for port {port}: {e}"))
            }
        };
        let _ = self.lock_store().append_audit(severity, actor, action, &detail);
    }

    fn handle_set_lan_web(&self, peer: &PeerIdentity, enabled: bool, port_opt: Option<u16>) -> Response {
        let old_binding = self.tcp_web_binding();
        let next_port = port_opt.unwrap_or(old_binding.1);
        if next_port < 1024 && next_port != 80 {
            return Response::err(ErrorCode::BadRequest, "LAN port must be 80 or between 1024 and 65535");
        }
        if next_port != old_binding.1 && !port_is_free(next_port) {
            return Response::err(ErrorCode::BadRequest, format!("Port {next_port} is used by another program on this computer. Choose another one."));
        }
        {
            let store = self.lock_store();
            if enabled && !store.get_setting(SETTING_PARENT_PIN_HASH).ok().flatten().is_some_and(|v| !v.trim().is_empty()) {
                return Response::err(ErrorCode::PinNotConfigured, "Set a Parent PIN before enabling Home Wi-Fi (LAN) console access");
            }
            if let Err(e) = store.set_setting(SETTING_WEB_LAN_ENABLED, if enabled { "true" } else { "false" }) { return db_err(e); }
            if let Err(e) = store.set_setting(SETTING_WEB_LOCAL_PORT, &next_port.to_string()) { return db_err(e); }
            let _ = store.append_audit(
                AuditSeverity::Info,
                &peer.username,
                if enabled { "web_lan_enabled" } else { "web_lan_disabled" },
                &format!("{} Home Wi-Fi (LAN) web console on port {next_port}", if enabled { "enabled" } else { "disabled" }),
            );
        }
        self.apply_web_binding(&peer.username, old_binding);
        Response::ok(ResponseData::SetupStatus(Box::new(self.build_setup_status_for(Some(&peer.username)))))
    }

    fn handle_prepare_hub_pairing(&self, peer: &PeerIdentity, device_name: Option<&str>, kids: &[String]) -> Response {
        if self.effective_sync_role() == SyncRole::Spoke {
            return Response::err(ErrorCode::BadRequest, "This machine is configured as a Spoke. Generate pairing commands on your Hub machine.");
        }
        if let Err(r) = self.ensure_hub_token_and_enable() { return r; }
        let name = device_name.map(str::trim).filter(|s| !s.is_empty() && s.len() <= 64).unwrap_or("kids-pc");
        let kids: Vec<String> = kids.iter().map(|k| k.trim().to_string()).filter(|k| !k.is_empty() && k.len() <= 32).collect();
        let sync_token = match self.issue_device_key(None, name, &kids, Some(ChronoDuration::hours(24))) {
            Ok(key) => key,
            Err(e) => return Response::err(ErrorCode::Internal, format!("failed to create a setup key: {e}")),
        };
        let _ = self.lock_store().append_audit(AuditSeverity::Info, &peer.username, "hub_pairing_prepared", "enabled Sync Hub mode and generated kid machine pairing command");
        let (hub_url, lan_hub_url) = self.probe_hub_urls();
        Response::ok(ResponseData::HubPairing { hub_url, lan_hub_url, sync_token })
    }

    fn handle_remove_sync_device(&self, peer: &PeerIdentity, device_id: &str) -> Response {
        let clean = device_id.trim();
        if clean.is_empty() {
            return Response::err(ErrorCode::BadRequest, "device_id cannot be empty");
        }
        let store = self.lock_store();
        match store.remove_sync_device(clean) {
            Ok(true) => {
                // It must be paired again to come back, with its own key or the household one.
                if let Err(e) = store.revoke_device_keys(clean, clean, Utc::now()) {
                    return db_err(e);
                }
                let _ = store.append_audit(AuditSeverity::Info, &peer.username, "sync_device_removed", &format!("removed synced spoke device '{clean}'"));
                drop(store);
                self.record_device_views(clean, &[]);
                Response::ok(ResponseData::SyncDeviceRemoved { device_id: clean.to_string() })
            }
            Ok(false) => Response::err(ErrorCode::NotFound, format!("synced device '{clean}' not found")),
            Err(e) => db_err(e),
        }
    }

    fn handle_confirm_device_child(&self, peer: &PeerIdentity, device_id: &str, username: &str) -> Response {
        let store = self.lock_store();
        let Some(key) = store.active_device_key(device_id.trim()).ok().flatten().filter(|k| k.confirmed_at.is_some()) else {
            return Response::err(ErrorCode::NotFound, "this device syncs with the household key, which already sees every child");
        };
        let Some(child) = store.get_child_by_username(username.trim()).ok().flatten() else {
            return Response::err(ErrorCode::NotFound, format!("no child named '{}'", username.trim()));
        };
        let mut children = key.children.clone();
        if !children.contains(&child.username) {
            children.push(child.username.clone());
        }
        if let Err(e) = store.set_device_key_children(&key.id, &children) {
            return db_err(e);
        }
        let _ = store.append_audit(
            AuditSeverity::Info,
            &peer.username,
            "device_child_confirmed",
            &format!("let '{}' fully manage {}", key.device_name, child.display_name),
        );
        Response::ok(ResponseData::DeviceChildConfirmed { device_id: device_id.trim().to_string(), username: child.username })
    }

    fn handle_rotate_sync_token(&self, peer: &PeerIdentity) -> Response {
        if self.effective_sync_role() == SyncRole::Spoke {
            return Response::err(ErrorCode::BadRequest, "Cannot rotate Hub sync token on a Spoke machine.");
        }
        if self.sync.sync_token.is_some() {
            return Response::err(ErrorCode::BadRequest, "Sync token is configured via --sync-token-file; rotate that file and restart vesperd.");
        }
        let fresh = generate_random_hex(24);
        {
            let store = self.lock_store();
            if let Err(e) = store.set_setting(SETTING_HUB_SYNC_TOKEN, &fresh) { return db_err(e); }
            if let Err(e) = store.set_setting(SETTING_HUB_ENABLED, "true") { return db_err(e); }
            let _ = store.append_audit(AuditSeverity::Warn, &peer.username, "hub_sync_token_rotated", "rotated Hub sync token (existing spokes must update /etc/vesper/sync.token)");
        }
        let (hub_url, lan_hub_url) = self.probe_hub_urls();
        Response::ok(ResponseData::HubPairing { hub_url, lan_hub_url, sync_token: fresh })
    }

    fn handle_lock_all_children(&self, peer: &PeerIdentity, minutes: Option<u32>, reason: Option<String>) -> Response {
        if minutes.is_some_and(|m| m == 0 || m > MAX_GRANT_MINUTES) {
            return Response::err(ErrorCode::BadRequest, format!("minutes must be between 1 and {MAX_GRANT_MINUTES}"));
        }
        let until = minutes.map_or_else(|| Utc::now() + ChronoDuration::days(3650), |m| Utc::now() + ChronoDuration::minutes(i64::from(m)));
        let clean_reason = reason.map(|r| r.trim().to_string()).filter(|r| !r.is_empty());
        let (count, updates) = {
            let store = self.lock_store();
            let kids = match store.list_children() { Ok(v) => v, Err(e) => return db_err(e) };
            let now_local = Local::now();
            let mut ups = Vec::new();
            for kid in &kids {
                if let Ok(updated) = store.set_manual_lock(kid.uid, Some(until))
                    && let Ok(st) = self.build_child_status(&store, &updated, now_local)
                {
                    ups.push((updated.uid, updated.username, st.access));
                }
            }
            let dur_desc = minutes.map_or_else(|| "until resumed".to_string(), |m| format!("{m}m"));
            let reason_desc = clean_reason.as_deref().map(|r| format!(" ({r})")).unwrap_or_default();
            let _ = store.append_audit(AuditSeverity::Info, &peer.username, "family_paused", &format!("paused {} child account(s) for {dur_desc}{reason_desc}", ups.len()));
            (ups.len(), ups)
        };
        for (child_uid, username, access) in updates {
            self.emit(Event::StatusChanged { child_uid, username, access });
        }
        Response::ok(ResponseData::FamilyLockUpdated { locked: true, count })
    }

    fn handle_unlock_all_children(&self, peer: &PeerIdentity) -> Response {
        let (count, updates) = {
            let store = self.lock_store();
            let kids = match store.list_children() { Ok(v) => v, Err(e) => return db_err(e) };
            let now_local = Local::now();
            let mut ups = Vec::new();
            for kid in &kids {
                if kid.manual_lock_until.is_some()
                    && let Ok(updated) = store.set_manual_lock(kid.uid, None)
                    && let Ok(st) = self.build_child_status(&store, &updated, now_local)
                {
                    ups.push((updated.uid, updated.username, st.access));
                }
            }
            let _ = store.append_audit(AuditSeverity::Info, &peer.username, "family_resumed", &format!("resumed {} locked child account(s)", ups.len()));
            (ups.len(), ups)
        };
        for (child_uid, username, access) in updates {
            self.emit(Event::StatusChanged { child_uid, username, access });
        }
        Response::ok(ResponseData::FamilyLockUpdated { locked: false, count })
    }

    fn handle_set_focus_mode(&self, peer: &PeerIdentity, username: &str, minutes: Option<u32>, pause_budget: bool, reason: Option<String>) -> Response {
        if minutes.is_some_and(|m| m == 0 || m > MAX_GRANT_MINUTES) {
            return Response::err(ErrorCode::BadRequest, format!("focus minutes must be between 1 and {MAX_GRANT_MINUTES}"));
        }
        let clean_reason = reason.map(|r| r.trim().to_string()).filter(|r| !r.is_empty());
        if clean_reason.as_ref().is_some_and(|r| r.len() > MAX_TEXT_LEN) {
            return Response::err(ErrorCode::BadRequest, "reason is too long");
        }
        let until = minutes.map(|m| Utc::now() + ChronoDuration::minutes(i64::from(m)));
        let store = self.lock_store();
        let child = match require_child(&store, username) { Ok(c) => c, Err(r) => return *r };
        let focus = match store.set_child_focus(child.uid, until, pause_budget && until.is_some(), clean_reason.as_deref()) {
            Ok(f) => f,
            Err(e) => return db_err(e),
        };
        let desc = match minutes {
            Some(m) => format!(
                "enabled Focus Mode for {} ({m}m, pause_budget={}{})",
                child.username,
                pause_budget,
                clean_reason.as_deref().map(|r| format!(", reason={r}")).unwrap_or_default()
            ),
            None => format!("ended Focus Mode for {}", child.username),
        };
        let _ = store.append_audit(AuditSeverity::Info, &peer.username, "focus_mode_updated", &desc);
        self.emit_child_status(&store, &child);
        Response::ok(ResponseData::FocusModeUpdated { username: child.username, focus })
    }

    fn handle_add_co_guardian(&self, peer: &PeerIdentity, raw_login: &str) -> Response {
        let login = raw_login.trim().to_ascii_lowercase();
        if login.is_empty() || login.len() > 128 || login.chars().any(|c| c.is_whitespace() || c.is_control()) || !login.contains('@') {
            return Response::err(ErrorCode::BadRequest, "invalid Tailscale login (expected an email-style Tailscale login like parent2@example.com)");
        }
        let mut list = self.get_co_guardians();
        if !list.iter().any(|e| e.eq_ignore_ascii_case(&login)) {
            list.push(login.clone());
            list.sort();
        }
        if let Err(r) = self.save_json_setting(SETTING_CO_GUARDIANS, &list, &peer.username, "co_guardian_added", &format!("added Co-Guardian Tailscale login '{login}'")) {
            return r;
        }
        Response::ok(ResponseData::CoGuardiansUpdated { co_guardians: list })
    }

    fn handle_remove_co_guardian(&self, peer: &PeerIdentity, raw_login: &str) -> Response {
        let target = raw_login.trim().to_ascii_lowercase();
        let mut list = self.get_co_guardians();
        let before = list.len();
        list.retain(|e| !e.eq_ignore_ascii_case(&target));
        if list.len() == before {
            return Response::err(ErrorCode::NotFound, format!("Co-Guardian '{target}' not found"));
        }
        if let Err(r) = self.save_json_setting(SETTING_CO_GUARDIANS, &list, &peer.username, "co_guardian_removed", &format!("removed Co-Guardian Tailscale login '{target}'")) {
            return r;
        }
        Response::ok(ResponseData::CoGuardiansUpdated { co_guardians: list })
    }

    fn handle_set_reward_presets(&self, peer: &PeerIdentity, presets: Vec<RewardPreset>) -> Response {
        if presets.is_empty() || presets.len() > 8 {
            return Response::err(ErrorCode::BadRequest, "provide between 1 and 8 reward presets");
        }
        let mut cleaned = Vec::with_capacity(presets.len());
        for p in presets {
            let label = p.label.trim().to_string();
            if label.is_empty() || label.len() > 32 || label.chars().any(char::is_control) {
                return Response::err(ErrorCode::BadRequest, "each reward preset label must be 1..=32 safe characters");
            }
            if p.minutes == 0 || p.minutes > MAX_GRANT_MINUTES {
                return Response::err(ErrorCode::BadRequest, format!("each reward preset must grant 1..={MAX_GRANT_MINUTES} minutes"));
            }
            cleaned.push(RewardPreset { label, minutes: p.minutes });
        }
        if let Err(r) = self.save_json_setting(SETTING_REWARD_PRESETS, &cleaned, &peer.username, "reward_presets_updated", &format!("updated {} quick-grant reward preset(s)", cleaned.len())) {
            return r;
        }
        Response::ok(ResponseData::RewardPresetsUpdated { presets: cleaned })
    }

    fn handle_set_holiday_today(&self, peer: &PeerIdentity, username: Option<&str>, enabled: bool) -> Response {
        let now_local = Local::now();
        let today_s = now_local.date_naive().format("%Y-%m-%d").to_string();
        let val = enabled.then_some(today_s.as_str());
        let (count, updates) = {
            let store = self.lock_store();
            let targets = match username {
                Some(u) => match require_child(&store, u) { Ok(c) => vec![c], Err(r) => return *r },
                None => match store.list_children() { Ok(l) => l, Err(e) => return db_err(e) },
            };
            let mut ups = Vec::new();
            for kid in &targets {
                if store.set_child_holiday_date(kid.uid, val).is_ok()
                    && let Ok(st) = self.build_child_status(&store, kid, now_local)
                {
                    ups.push((kid.uid, kid.username.clone(), st.access));
                }
            }
            let _ = store.append_audit(
                AuditSeverity::Info,
                &peer.username,
                "holiday_override_updated",
                &format!("{} 'No School Today' weekend schedule for {} child account(s)", if enabled { "enabled" } else { "cleared" }, ups.len()),
            );
            (ups.len(), ups)
        };
        for (child_uid, username, access) in updates {
            self.emit(Event::StatusChanged { child_uid, username, access });
        }
        Response::ok(ResponseData::HolidayUpdated { enabled, count })
    }

    fn handle_export_config(&self, peer: &PeerIdentity) -> Response {
        let (co_guardians, reward_presets) = (self.get_co_guardians(), self.get_reward_presets());
        let children = {
            let store = self.lock_store();
            let kids = match store.list_children() { Ok(v) => v, Err(e) => return db_err(e) };
            let out: Vec<ChildBackupEntry> = kids
                .into_iter()
                .map(|kid| ChildBackupEntry {
                    username: kid.username,
                    display_name: kid.display_name,
                    enabled: kid.enabled,
                    schedules: store.get_schedules(kid.uid).unwrap_or_default(),
                    app_rules: store.list_app_rules(kid.uid).unwrap_or_default(),
                    web_policy: store.get_web_policy(kid.uid).unwrap_or_default(),
                    web_rules: store.list_web_rules(kid.uid).unwrap_or_default(),
                    remote_enabled: store.is_child_remote_enabled(kid.uid).unwrap_or(false),
                    focus_windows: store.list_focus_windows(kid.uid).unwrap_or_default(),
                    time_bank_mins: store.get_time_bank_mins(kid.uid).unwrap_or(0),
                    fun_time: store.get_fun_time(kid.uid),
                })
                .collect();
            let _ = store.append_audit(AuditSeverity::Info, &peer.username, "config_exported", &format!("exported household config backup ({} children)", out.len()));
            out
        };
        Response::ok(ResponseData::ConfigExport(Box::new(ConfigBackup {
            version: env!("CARGO_PKG_VERSION").to_string(),
            exported_at: Utc::now(),
            co_guardians,
            reward_presets,
            children,
        })))
    }

    fn handle_import_config(&self, peer: &PeerIdentity, backup: ConfigBackup) -> Response {
        let mut normalized_web_rules: Vec<Vec<vesper_common::protocol::WebRule>> = Vec::with_capacity(backup.children.len());
        for c in &backup.children {
            if let Err(msg) = validate_web_policy(&c.web_policy) {
                return Response::err(ErrorCode::BadRequest, format!("invalid web policy for '{}': {msg}", c.username));
            }
            let mut clean_rules = Vec::with_capacity(c.web_rules.len());
            for rule in &c.web_rules {
                let clean_domain = match normalize_rule_domain(&rule.domain) {
                    Ok(d) => d,
                    Err(msg) => return Response::err(ErrorCode::BadRequest, format!("invalid web rule for '{}': {msg}", c.username)),
                };
                if rule.action == WebRuleAction::Limit && rule.daily_limit_mins.is_some_and(|m| m == 0 || m > 1440) {
                    return Response::err(ErrorCode::BadRequest, format!("invalid web rule daily_limit_mins for '{}' ({clean_domain})", c.username));
                }
                let mut r = rule.clone();
                r.domain = clean_domain;
                clean_rules.push(r);
            }
            normalized_web_rules.push(clean_rules);
        }
        if !backup.reward_presets.is_empty()
            && let err @ Response::Error { .. } = self.handle_set_reward_presets(peer, backup.reward_presets.clone())
        {
            return err;
        }
        for cg in &backup.co_guardians {
            let _ = self.handle_add_co_guardian(peer, cg);
        }
        let allow_remote = self.effective_sync_role() != SyncRole::Spoke;
        let (mut children_updated, mut children_skipped, mut imported_remote) = (0usize, 0usize, false);
        {
            let store = self.lock_store();
            for (entry, web_rules) in backup.children.iter().zip(normalized_web_rules.iter()) {
                if entry.username.trim().is_empty() || entry.username.trim() == "root" {
                    children_skipped += 1;
                    continue;
                }
                let child = match store.get_child_by_username(&entry.username).ok().flatten() {
                    Some(c) => c,
                    None => {
                        let local_uid = uid_for_username(&entry.username).filter(|&u| u > 0);
                        let resolved_uid = match local_uid {
                            Some(uid) => Some(uid),
                            None if allow_remote => {
                                imported_remote = true;
                                Some(next_remote_uid(&store, &entry.username))
                            }
                            None => None,
                        };
                        match resolved_uid.and_then(|uid| store.add_child(uid, &entry.username, &entry.display_name).ok()) {
                            Some(added) => added,
                            None => { children_skipped += 1; continue; }
                        }
                    }
                };
                if !entry.schedules.is_empty() {
                    let _ = store.set_schedules(child.uid, &entry.schedules);
                }
                let _ = store.apply_synced_child_fields(
                    child.uid, &entry.display_name, entry.enabled, child.manual_lock_until,
                    &entry.app_rules, &store.active_grants(child.uid, Utc::now()).unwrap_or_default(),
                );
                let _ = store.set_web_policy(child.uid, &entry.web_policy);
                let _ = store.replace_synced_web_rules(child.uid, web_rules);
                let _ = store.set_child_remote_enabled(child.uid, entry.remote_enabled);
                let _ = store.replace_focus_windows(child.uid, &entry.focus_windows);
                let _ = store.set_time_bank_mins(child.uid, entry.time_bank_mins);
                let _ = store.set_fun_time(child.uid, entry.fun_time);
                children_updated += 1;
            }
            if imported_remote && self.sync.role == SyncRole::Standalone {
                let _ = store.set_setting(SETTING_HUB_ENABLED, "true");
            }
            let _ = store.append_audit(AuditSeverity::Info, &peer.username, "config_imported", &format!("imported household config backup ({children_updated} updated, {children_skipped} skipped)"));
        }
        self.sync_web_policies();
        self.sync_remote_authorized_keys();
        Response::ok(ResponseData::ConfigImported { children_updated, children_skipped })
    }

    fn handle_create_guardian_token(&self, peer: &PeerIdentity, raw_label: &str) -> Response {
        if self.effective_sync_role() == SyncRole::Spoke {
            return Response::err(
                ErrorCode::BadRequest,
                "Create Guardian API tokens on your Hub machine, not on a Spoke.",
            );
        }
        let label = raw_label.trim();
        if label.is_empty() || label.len() > 64 || label.chars().any(char::is_control) {
            return Response::err(
                ErrorCode::BadRequest,
                "token label must be 1..=64 printable characters",
            );
        }
        let raw_token = format!("vgt_{}", vesper_common::crypto::generate_random_hex(24));
        let token_hash = vesper_common::crypto::hash_guardian_token(&raw_token);
        let store = self.lock_store();
        match store.create_guardian_token(label, &token_hash, &peer.username) {
            Ok(record) => {
                let _ = store.append_audit(
                    AuditSeverity::Info,
                    &peer.username,
                    "guardian_token_created",
                    &format!("created Guardian API token '{}' ({})", record.label, record.id),
                );
                Response::ok(ResponseData::GuardianTokenCreated {
                    token: raw_token,
                    record,
                })
            }
            Err(e) => db_err(e),
        }
    }

    fn handle_revoke_guardian_token(&self, peer: &PeerIdentity, token_id: &str) -> Response {
        let clean = token_id.trim();
        if clean.is_empty() {
            return Response::err(ErrorCode::BadRequest, "token_id cannot be empty");
        }
        let store = self.lock_store();
        match store.revoke_guardian_token(clean) {
            Ok(Some(label)) => {
                let _ = store.append_audit(
                    AuditSeverity::Warn,
                    &peer.username,
                    "guardian_token_revoked",
                    &format!("revoked Guardian API token '{label}' ({clean})"),
                );
                drop(store);
                self.sync_remote_authorized_keys(); // The computer's key for viewing screens went with it.
                Response::ok(ResponseData::GuardianTokenRevoked {
                    token_id: clean.to_string(),
                })
            }
            Ok(None) => Response::err(ErrorCode::NotFound, format!("Guardian token '{clean}' not found")),
            Err(e) => db_err(e),
        }
    }

    fn handle_set_spoke_redirect(&self, peer: &PeerIdentity, raw_url: Option<&str>) -> Response {
        if self.effective_sync_role() == SyncRole::Spoke {
            return Response::err(
                ErrorCode::BadRequest,
                "Set Spoke migration redirects on your old Hub, not on a Spoke.",
            );
        }
        let clean = raw_url
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty());
        if let Some(ref url) = clean
            && (!(url.starts_with("https://") || url.starts_with("http://"))
                || url.len() > 256
                || url.chars().any(|c| c.is_whitespace() || c.is_control()))
        {
            return Response::err(
                ErrorCode::BadRequest,
                "invalid Hub URL (expected http(s)://<new-hub-host>[:port])",
            );
        }
        let store = self.lock_store();
        match clean {
            Some(ref url) => {
                if let Err(e) = store.set_setting(SETTING_HUB_REDIRECT_URL, url) {
                    return db_err(e);
                }
                let _ = store.append_audit(
                    AuditSeverity::Warn,
                    &peer.username,
                    "spoke_redirect_set",
                    &format!("advertising Hub migration redirect to {url} for paired Spokes"),
                );
            }
            None => {
                if let Err(e) = store.delete_setting(SETTING_HUB_REDIRECT_URL) {
                    return db_err(e);
                }
                let _ = store.append_audit(
                    AuditSeverity::Info,
                    &peer.username,
                    "spoke_redirect_cleared",
                    "cleared Hub migration redirect for paired Spokes",
                );
            }
        }
        Response::ok(ResponseData::SpokeRedirectUpdated {
            redirect_hub_url: clean,
        })
    }

    fn handle_set_spoke_hub_url(&self, peer: &PeerIdentity, raw_url: &str) -> Response {
        if self.sync.role == SyncRole::Spoke {
            return Response::err(
                ErrorCode::BadRequest,
                "Spoke Hub URL is pinned via CLI flags / /etc/vesper/vesperd.env — update --sync-hub-url in vesperd.env and restart vesperd.",
            );
        }
        if self.effective_sync_role() != SyncRole::Spoke {
            return Response::err(
                ErrorCode::BadRequest,
                "This machine is not currently paired as a Spoke.",
            );
        }
        let old = self.effective_sync_hub_url().unwrap_or_else(|| "none".to_string());
        let clean = raw_url.trim().trim_end_matches('/').to_string();
        if let Err(msg) = self.persist_spoke_hub_url(&clean, &peer.username, &old) {
            return Response::err(ErrorCode::BadRequest, msg);
        }
        self.wake_spoke_sync();
        Response::ok(ResponseData::SpokeHubUrlUpdated { hub_url: clean })
    }

    fn handle_join_hub_manual(&self, raw_url: &str) -> Response {
        if !self.is_unclaimed_for_pairing() {
            return Response::err(ErrorCode::Conflict, "This machine is already claimed or paired.");
        }
        let clean = raw_url.trim().trim_end_matches('/');
        if !(clean.starts_with("https://") || clean.starts_with("http://")) || clean.len() > 256 || clean.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Response::err(ErrorCode::BadRequest, "invalid Hub URL (expected http(s)://<hub-host>:<port>)");
        }
        {
            let mut g = self.local_pair.lock().expect("local pair lock");
            if !g.manual_hub_urls.iter().any(|u| u == clean) {
                g.manual_hub_urls.push(clean.to_string());
            }
        }
        self.wake_pair_loop();
        Response::ok(ResponseData::PairCode(self.get_pair_code_info(false)))
    }

    fn handle_accept_pairing_challenge(&self) -> Response {
        if !self.is_unclaimed_for_pairing() {
            return Response::err(ErrorCode::Conflict, "This machine is already claimed or paired.");
        }
        let hub_name = {
            let mut g = self.local_pair.lock().expect("local pair lock");
            if g.active_code().is_none() || g.challenge_hub_url.is_none() {
                return Response::err(ErrorCode::BadRequest, "No active pairing request from a parent Hub to accept.");
            }
            g.pending_decision = Some(LocalPairDecision::Accept);
            g.challenge_hub_name.clone().unwrap_or_else(|| "Vesper Hub".to_string())
        };
        self.wake_pair_loop();
        Response::ok(ResponseData::PairingAccepted { hub_name })
    }

    fn handle_reject_pairing_challenge(&self) -> Response {
        let has_hub = {
            let mut g = self.local_pair.lock().expect("local pair lock");
            if g.challenge_hub_url.is_some() {
                g.pending_decision = Some(LocalPairDecision::Reject);
                true
            } else {
                g.clear_challenge();
                false
            }
        };
        if has_hub {
            self.wake_pair_loop();
        }
        Response::ok(ResponseData::PairingRejected)
    }

    fn handle_approve_unclaimed_device(
        &self,
        peer: &PeerIdentity,
        device_id: &str,
        code: &str,
        device_name: Option<&str>,
        kids: Vec<String>,
        prefer_lan: bool,
    ) -> Response {
        if self.effective_sync_role() == SyncRole::Spoke {
            return Response::err(ErrorCode::BadRequest, "This machine is a Spoke. Approve kid computers from your Hub.");
        }
        if let Err(r) = self.ensure_hub_token_and_enable() { return r; }
        let (ts_url, lan_url) = self.probe_hub_urls();

        let dev_opt = self
            .list_unclaimed_devices()
            .into_iter()
            .find(|d| d.device_id == device_id.trim());
        let (default_name, dev_transport, dev_candidates) = dev_opt.map_or_else(
            || (device_id.trim().to_string(), "lan".to_string(), Vec::new()),
            |d| (d.hostname, d.transport, d.candidate_users),
        );

        let hub_url = if prefer_lan || dev_transport == "lan" { lan_url.or(ts_url) } else { ts_url.or(lan_url) };
        let Some(hub_url) = hub_url else {
            return Response::err(ErrorCode::BadRequest, "Enable Home Wi-Fi (LAN) or Tailscale Serve on this Hub before pairing kid computers.");
        };

        let final_name = device_name.map(str::trim).filter(|s| !s.is_empty() && s.len() <= 64).unwrap_or(&default_name).to_string();
        let clean_kids: Vec<String> = kids.into_iter().map(|k| k.trim().to_string()).filter(|k| !k.is_empty() && k.len() <= 32).collect();
        let chosen = if clean_kids.is_empty() {
            self.hub_pairing.lock().expect("hub pairing lock").challenge_options_for(device_id).and_then(|(_, claim)| claim.kids)
        } else {
            Some(clean_kids)
        };
        let clean_kids = match self.children_to_connect(chosen, &dev_candidates) {
            Ok(kids) => kids,
            Err(e) => return Response::err(ErrorCode::BadRequest, e),
        };
        let sync_token = match self.issue_device_key(Some(device_id.trim()), &final_name, &clean_kids, None) {
            Ok(key) => key,
            Err(e) => return Response::err(ErrorCode::Internal, format!("failed to create this computer's sync key: {e}")),
        };
        let payload = PairingGrantPayload { hub_url, sync_token, device_name: final_name, kids: clean_kids.clone(), hub_pin: self.hub_pin() };

        match self.hub_pairing.lock().expect("hub pairing lock").approve(device_id, code, payload) {
            Ok((approved_name, remaining)) => {
                let auto_enrolled = {
                    let store = self.lock_store();
                    let added = self.enroll_hub_children_from_pairing(&store, &clean_kids, &dev_candidates, &peer.username);
                    let _ = store.append_audit(
                        AuditSeverity::Info,
                        &peer.username,
                        "spoke_pairing_approved",
                        &format!("approved unclaimed computer '{approved_name}' ({device_id}) via 6-digit pair code (kids: {clean_kids:?}, auto_enrolled: {added:?})"),
                    );
                    added
                };
                if !auto_enrolled.is_empty() {
                    info!(device = %approved_name, enrolled = ?auto_enrolled, "auto-enrolled remote kid account(s) on Hub");
                }
                self.emit(Event::UnclaimedDevicesChanged { count: remaining });
                Response::ok(ResponseData::PairingApproved { device_id: device_id.trim().to_string(), device_name: approved_name })
            }
            Err((404, msg)) => Response::err(ErrorCode::NotFound, msg),
            Err((429, msg)) => Response::err(ErrorCode::RateLimited, msg),
            Err((_, msg)) => Response::err(ErrorCode::BadRequest, msg),
        }
    }

    /// Periodic enforcement & screen-time accounting tick.
    pub fn tick<Tz: TimeZone>(
        &self,
        provider: &dyn SessionProvider,
        proc_provider: &dyn ProcessProvider,
        elapsed: Duration,
        now_local: DateTime<Tz>,
    ) {
        let delta_secs = clamp_tick_delta(elapsed, self.max_tick_secs);
        let mut by_uid: HashMap<u32, SessionInfo> = HashMap::new();
        let mut ids_by_uid: HashMap<u32, Vec<String>> = HashMap::new();
        let (sessions, sessions_error) = provider.list_sessions();
        for s in sessions {
            ids_by_uid.entry(s.uid).or_default().push(s.id.clone());
            // One in use comes first. Between those, one on the screen beats a terminal without a seat, such as
            // SSH, whatever order they are listed in.
            let rank = |s: &SessionInfo| (s.active && !s.locked, s.on_screen);
            by_uid
                .entry(s.uid)
                .and_modify(|e| {
                    if rank(&s) > rank(e) {
                        *e = s.clone();
                    }
                })
                .or_insert(s);
        }

        let children = match self.lock_store().list_children() {
            Ok(list) => list,
            Err(e) => {
                warn!("failed to list children on tick: {e}");
                // Without its rules, Vesper refuses nobody's sign-in.
                login_gate::write_list(&self.web_socket_path.with_file_name("no-login"), &[]);
                return;
            }
        };
        // A Hub without children of its own, such as one in Docker, has no sign-ins to miss.
        let sessions_error = sessions_error.filter(|_| children.iter().any(|c| c.uid < REMOTE_UID_BASE));
        let sessions_known = sessions_error.is_none();
        let before = std::mem::replace(&mut *self.sessions_error.lock().expect("sessions error lock"), sessions_error.clone());
        if let Some(e) = sessions_error.filter(|_| before.is_none()) {
            warn!("can't tell who is signed in, so time limits, bedtime and locks may not work: {e}");
        }
        let (today, now_utc, now_mono) = (now_local.date_naive(), now_local.to_utc(), Instant::now());
        let today_s = today.format("%Y-%m-%d").to_string();
        self.stop_children_lingering(provider, &children, now_mono, today);
        let mut allowed_active_uids: HashSet<u32> = HashSet::new();
        let mut asked_desktops: HashSet<u32> = HashSet::new();
        let gate_mode = login_gate::mode();
        let all_locks = matches!(gate_mode, login_gate::Mode::AllLocks | login_gate::Mode::OldAllLocks);
        let (mut switch_on, mut no_login) = (false, Vec::new());

        for child in &children {
            let maybe_session = by_uid.get(&child.uid);
            let snapshot = maybe_session.map_or_else(SessionSnapshot::default, |s| SessionSnapshot { online: true, locked: s.locked, idle: s.idle });
            self.sessions.lock().expect("sessions lock").insert(child.uid, snapshot);

            let (schedules, active_secs, grants, holiday_today, bedtime_logout, bedtime_no_login) = {
                let store = self.lock_store();
                let holiday = store.get_child_holiday_date(child.uid).ok().flatten().as_deref() == Some(today_s.as_str());
                let focus = effective_focus(&store, child.uid, &now_local, holiday);
                let schedules = store.get_schedules(child.uid).unwrap_or_default();
                let grants = store.active_grants(child.uid, now_utc).unwrap_or_default();
                let active_before = store.active_secs_on_date(child.uid, today).unwrap_or(0)
                    .saturating_add(store.other_devices_active_secs(&child.username, &self.sync.device_id, today).unwrap_or(0));
                if delta_secs > 0 && let Some(s) = maybe_session && s.active && !s.locked {
                    let pre = evaluate_access_with_holiday(child, &schedules, active_before, &grants, now_local.clone(), holiday);
                    let (act, idl) = if !pre.allowed || s.idle || (focus.active && focus.pause_budget) {
                        (0, delta_secs)
                    } else {
                        allowed_active_uids.insert(child.uid);
                        let capped = pre.remaining_secs.map_or(delta_secs, |rem| delta_secs.min(rem));
                        (capped, delta_secs.saturating_sub(capped))
                    };
                    if let Err(e) = store.record_usage(child.uid, today, act, idl) {
                        warn!("failed to record usage for {}: {e}", child.username);
                    }
                }
                let active = store.active_secs_on_date(child.uid, today).unwrap_or(0)
                    .saturating_add(store.other_devices_active_secs(&child.username, &self.sync.device_id, today).unwrap_or(0));
                (schedules, active, grants, holiday, store.get_bedtime_logout(child.uid), store.get_bedtime_no_login(child.uid))
            };

            let decision = evaluate_access_with_holiday(child, &schedules, active_secs, &grants, now_local.clone(), holiday_today);
            if child.uid < REMOTE_UID_BASE {
                switch_on |= bedtime_no_login;
                if all_locks && !decision.allowed
                    || bedtime_no_login && decision.lock_reason == Some(LockReason::OutsideAllowedHours)
                {
                    no_login.push(child.username.as_str());
                }
            }
            let logs_out = bedtime_logout
                && decision.lock_reason == Some(LockReason::OutsideAllowedHours)
                && !self.logged_out.lock().expect("logged out lock").contains(&child.uid);
            if decision.allowed || maybe_session.is_none() {
                self.lock_screen_problems.lock().expect("lock problems lock").remove(&child.uid);
            }
            if decision.allowed {
                self.grace_deadlines.lock().expect("grace lock").remove(&child.uid);
                self.logged_out.lock().expect("logged out lock").remove(&child.uid);
                let session_visible = maybe_session.is_some_and(|s| s.active && !s.locked);
                let mut last_warn = self.last_warnings.lock().expect("warn lock");
                let prev = last_warn.get(&child.uid).copied().unwrap_or(WarningLevel::None);
                if decision.warning_level != prev {
                    last_warn.insert(child.uid, decision.warning_level);
                    if session_visible && decision.warning_level != WarningLevel::None {
                        let rem = decision.remaining_secs.unwrap_or(0);
                        let mins = rem.div_ceil(60);
                        let bedtime = decision.window_ends_at.as_deref().filter(|_| bedtime_logout);
                        let message = if let Some(end) = bedtime {
                            let left = if decision.limited_by_window { "until bedtime" } else { "of screen time remaining" };
                            format!("{mins} minute(s) {left}. You will be logged out at {end}, so save your work.")
                        } else if decision.limited_by_window {
                            match decision.window_ends_at.as_deref() {
                                Some(end) => format!("{mins} minute(s) until bedtime ({end})."),
                                None => format!("{mins} minute(s) until downtime."),
                            }
                        } else {
                            format!("{mins} minute(s) of screen time remaining.")
                        };
                        self.emit(Event::Warning {
                            child_uid: child.uid, username: child.username.clone(), level: decision.warning_level,
                            remaining_secs: rem, message,
                        });
                    }
                }
            } else if let Some(s) = maybe_session && (logs_out || s.active && !s.locked) {
                // On Omarchy, Vesper's lock screen is the only lock. If it stays away for two minutes in use, the
                // session ends. Only a child whose tray has confirmed before can be logged out, so an older tray
                // never causes it. Its reports count only for the desktop the tray runs in: not for a text console,
                // and, when the tray's session is one of the child's, not for any other session either, so a text
                // console that claims a desktop's type isn't kept. Without that, the type decides.
                let (seen, tray) = self.lock_screen_seen.lock().expect("lock screen lock").get(&child.uid).cloned().unzip();
                let theirs = tray.flatten().filter(|id| ids_by_uid.get(&child.uid).is_some_and(|ids| ids.contains(id)));
                let on_tray_desktop = !s.text_console && theirs.is_none_or(|id| id == s.id);
                let reason = decision.lock_reason.clone().unwrap_or(LockReason::DailyLimitReached);
                let mut deadlines = self.grace_deadlines.lock().expect("grace lock");
                if deadlines.get(&child.uid).is_some_and(|gs| gs.logs_out != logs_out) {
                    deadlines.remove(&child.uid);
                }
                let mut end_session = false;
                match deadlines.get_mut(&child.uid) {
                    None => {
                        if s.active && !s.locked {
                            let msg = reason.user_message(decision.next_allowed.as_deref());
                            self.emit(Event::LockOverlay { child_uid: child.uid, username: child.username.clone(), reason, grace_secs: self.grace_secs, logs_out, message: msg });
                        }
                        let mut lock_attempted_at = None;
                        if self.grace_secs == 0 {
                            end_session = true;
                            lock_attempted_at = Some(now_mono);
                        }
                        deadlines.insert(child.uid, GraceState {
                            deadline: now_mono + Duration::from_secs(self.grace_secs),
                            lock_attempted_at,
                            unlocked_since_lock: false,
                            logs_out,
                            missing_on_desktop: 0,
                            missing_elsewhere: 0,
                            last_report: None,
                        });
                    }
                    Some(gs) if now_mono >= gs.deadline => {
                        gs.unlocked_since_lock |= !s.reports_lock;
                        let since_lock = gs.lock_attempted_at.map(|t| now_mono.saturating_duration_since(t));
                        let should_retry = since_lock.is_none_or(|d| d >= Duration::from_secs(LOCK_RETRY_INTERVAL_SECS));
                        // Locking again resets a lock screen someone may be typing at. A desktop's own report
                        // that it shows one can't be checked, so it only spaces out the locks after Vesper's
                        // own, and only while the session hasn't shown as unlocked since.
                        let left_locked = s.reports_lock
                            && !gs.unlocked_since_lock
                            && since_lock.is_some_and(|d| d < Duration::from_secs(REPORTED_LOCK_RELOCK_SECS));
                        if should_retry && !left_locked {
                            info!(user = %child.username, session = %s.id, logs_out, "grace period elapsed; ending the session");
                            end_session = true;
                            gs.lock_attempted_at = Some(now_mono);
                            gs.unlocked_since_lock = false;
                        }
                    }
                    Some(_) => {}
                }
                // Only time in use after the grace period counts, by the clamped tick time, so sleep doesn't count.
                // On the tray's desktop a new report starts the count again; time anywhere else adds up. Behind
                // Omarchy's own lock, with nobody at the computer, it stands still.
                let mut lock_screen_missing = false;
                if let Some(gs) = deadlines.get_mut(&child.uid) && s.active && !s.locked {
                    let mut counted = delta_secs.min(now_mono.saturating_duration_since(gs.deadline).as_secs());
                    if !on_tray_desktop {
                        gs.missing_elsewhere += counted;
                        gs.last_report = Some(now_mono);
                    } else {
                        if let Some(t) = seen.filter(|t| gs.last_report.is_none_or(|r| *t > r)) {
                            gs.last_report = Some(t);
                            gs.missing_on_desktop = 0;
                            counted = counted.min(now_mono.saturating_duration_since(t).as_secs());
                        }
                        let untouched = self.is_omarchy && !logs_out && {
                            asked_desktops.insert(child.uid);
                            self.idle_locks.lock().expect("idle locks").entry(child.uid).or_default().untouched(child.uid, &self.idle_lock_places)
                        };
                        gs.missing_on_desktop += if untouched { 0 } else { counted };
                    }
                    lock_screen_missing = gs.missing_on_desktop.max(gs.missing_elsewhere) >= LOCK_SCREEN_MISSING_SECS;
                }
                // A parent's grant waits for this while it holds the store.
                drop(deadlines);
                if self.is_omarchy && !logs_out && s.active && lock_screen_missing && s.username == child.username
                    && self.lock_store().tray_confirms_lock(child.uid)
                {
                    match provider.log_out(child.uid) {
                        Ok(()) => {
                            let why = match self.lock_screen_problems.lock().expect("lock problems lock").remove(&child.uid) {
                                Some(LockScreenProblem::Away) => " (the tray reported another screen or account in use)",
                                Some(LockScreenProblem::NotDrawn) => " (the tray reported that it wasn't drawn on every monitor)",
                                Some(LockScreenProblem::NoKeyboard) => " (the tray reported that it didn't have the keyboard)",
                                Some(LockScreenProblem::NoPointer) => " (the tray reported that it didn't have the pointer)",
                                Some(LockScreenProblem::NoAnswer) => " (the tray reported no answer from the desktop)",
                                None => "",
                            };
                            // Signing in again starts a fresh grace period.
                            self.grace_deadlines.lock().expect("grace lock").remove(&child.uid);
                            let _ = self.lock_store().append_audit(AuditSeverity::Warn, "vesperd", "logged_out_no_lock_screen", &format!("logged out {}: Vesper's lock screen wasn't showing{why}", child.username));
                            continue;
                        }
                        Err(e) => warn!("failed to log out {}: {e}", child.username),
                    }
                }
                // Logging out goes by account number, which Linux gives to a new account once the old one is
                // deleted. Only the child's own account is logged out; any other session with that number only locks.
                if end_session && logs_out && s.username != child.username {
                    warn!(session = %s.id, "{}'s account number now belongs to {}, so the screen locks instead", child.username, s.username);
                } else if end_session && logs_out {
                    match provider.log_out(child.uid) {
                        Ok(()) => {
                            self.logged_out.lock().expect("logged out lock").insert(child.uid);
                            let _ = self.lock_store().append_audit(AuditSeverity::Info, "vesperd", "bedtime_logged_out", &format!("logged out {} at bedtime", child.username));
                            continue;
                        }
                        Err(e) => warn!("failed to log out {}, so the screen locks: {e}", child.username),
                    }
                }
                if end_session && let Err(e) = provider.lock_session(&s.id) {
                    warn!("failed to lock session {}: {e}", s.id);
                }
            } else if maybe_session.is_none_or(|s| s.locked) {
                // Locked or signed out; clear grace state so a later unlock or sign-in while still
                // blocked presents one fresh LockOverlay instead of looping while unlocked. A session in the
                // background, such as while a text console is on the screen, keeps it, so switching back
                // never brings a new warning or a new grace period.
                self.grace_deadlines.lock().expect("grace lock").remove(&child.uid);
            } else if let Some(gs) = self.grace_deadlines.lock().expect("grace lock").get_mut(&child.uid) {
                gs.last_report = Some(now_mono);
            }
        }

        self.note_locks_on(&children, &by_uid, sessions_known, now_utc);
        self.idle_locks.lock().expect("idle locks").retain(|uid, _| asked_desktops.contains(uid));
        login_gate::write_list(&self.web_socket_path.with_file_name("no-login"), &no_login);
        if !self.dry_run {
            login_gate::apply(gate_mode, switch_on);
        }
        self.tick_apps(&children, &by_uid, &allowed_active_uids, proc_provider, delta_secs, today, now_local, now_mono);
    }

    /// Counts the websites each child is on or playing, and stops the ones that are blocked.
    /// Returns the children whose Fun time a website used.
    #[allow(clippy::too_many_arguments)]
    fn tick_websites(&self, children: &[ChildRecord], proc_provider: &dyn ProcessProvider, running: &[RunningApp], sessions_by_uid: &HashMap<u32, SessionInfo>, allowed_active_uids: &HashSet<u32>, delta_secs: u64, today: chrono::NaiveDate, now_mono: Instant) -> HashSet<u32> {
        // A Limit may have been reached, a Pause may have ended, or a request may have been approved.
        let (policies, fingerprint) = self.current_web_policies();
        if *self.last_web_blocked_fingerprint.lock().expect("web fp lock") != fingerprint {
            self.sync_web_policies();
        }
        let scan_due = {
            let mut last = self.last_web_scan.lock().expect("web scan lock");
            let due = last.is_none_or(|prev| now_mono.duration_since(prev) >= Duration::from_secs(30));
            if due {
                *last = Some(now_mono);
            }
            due
        };
        let mut fun_time_counted = HashSet::new();
        let mut readings = self.web_readings.lock().expect("web readings lock");
        for uid in children.iter().map(|c| c.uid).filter(|uid| *uid < REMOTE_UID_BASE) {
            let session = sessions_by_uid.get(&uid);
            let visible = session.is_some_and(|s| s.active && !s.locked);
            let policy = policies.iter().find(|(u, _)| *u == uid).map(|(_, p)| p);
            let reading = readings.entry(uid).or_default();

            // Each check uses what the reading started by the one before it found. While a reading takes
            // longer, the last websites keep counting, so holding it up gains a child nothing.
            if reading.job.as_ref().is_some_and(JoinHandle::is_finished)
                && let Some(Ok(seen)) = reading.job.take().map(JoinHandle::join)
            {
                reading.in_use = seen.in_use;
                let store = self.lock_store();
                if seen.incomplete {
                    let before = if reading.unread.0 == today { reading.unread.1 } else { 0 };
                    reading.unread = (today, before + delta_secs);
                    if before < 60 && before + delta_secs >= 60 {
                        let name = children.iter().find(|c| c.uid == uid).map_or("", |c| c.username.as_str());
                        let _ = store.append_audit(AuditSeverity::Warn, "vesperd", "website_time_incomplete", &format!("could not read all of {name}'s open websites, so today's website time may be too low"));
                    }
                }
                for dom in seen.history.iter().flat_map(|h| &h.domains_today) {
                    let _ = store.upsert_web_domain_usage(uid, dom);
                }
                for vis in seen.history.iter().flat_map(|h| &h.recent_visits) {
                    let _ = store.record_web_visit(uid, vis);
                }
            }
            if !visible {
                reading.in_use.clear();
            }
            if reading.job.is_none() {
                // Scan while signed in, and once after, so visits made right before logout are not missed.
                let scan = scan_due && (session.is_some() || !reading.scanned_signed_out);
                if scan {
                    reading.scanned_signed_out = session.is_none();
                }
                if visible || scan {
                    // Known apps first, so a browser among them is not kept waiting by many other programs.
                    let mut pids: Vec<u32> = Vec::new();
                    if visible {
                        pids.extend(running.iter().filter(|a| a.uid == uid).map(|a| a.pid));
                        let apps: HashSet<u32> = pids.iter().copied().collect();
                        pids.extend(proc_provider.list_pids(uid).into_iter().filter(|pid| !apps.contains(pid)));
                    }
                    let look = Look {
                        uid,
                        pids,
                        pause: policy.filter(|_| !self.dry_run).cloned(),
                        history_in: home_dir_for_uid(uid).filter(|_| scan).map(PathBuf::from),
                    };
                    reading.job = std::thread::Builder::new().name("websites".into()).spawn(|| look.run()).ok();
                }
            }

            if !visible || delta_secs == 0 || session.is_some_and(|s| s.idle) || !allowed_active_uids.contains(&uid) {
                continue;
            }
            let store = self.lock_store();
            let rules = store.list_web_rules(uid).unwrap_or_default();
            let mut counted = HashSet::new();
            let mut unruled = 0;
            for domain in reading.in_use.iter().filter(|d| !policy.is_some_and(|p| blocks(p, d))) {
                // Time on a subdomain counts toward the rule that covers it.
                let rule = rules.iter().filter(|r| domain_in(domain, &r.domain)).max_by_key(|r| r.domain.len());
                let name = rule.map_or(domain.as_str(), |r| r.domain.as_str());
                if rule.is_none() && unruled >= MAX_UNRULED_SITES_PER_CHECK
                    || !counted.insert(name)
                    || rule.is_some_and(WebRule::in_fun_time) && !fun_time_counted.insert(uid)
                {
                    continue;
                }
                let recorded = match rule {
                    Some(_) => store.add_web_domain_secs(uid, today, name, delta_secs).map(|()| true),
                    None => store.add_web_domain_secs_within(uid, today, name, delta_secs, MAX_SITES_PER_DAY),
                };
                match recorded {
                    Ok(true) => unruled += usize::from(rule.is_none()),
                    Ok(false) => unruled = MAX_UNRULED_SITES_PER_CHECK,
                    Err(e) => warn!("failed to record website time: {e}"),
                }
            }
        }
        fun_time_counted
    }

    #[cfg(test)]
    pub fn finish_web_readings(&self) {
        while self.web_readings.lock().unwrap().values().any(|r| r.job.as_ref().is_some_and(|j| !j.is_finished())) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn tick_apps<Tz: TimeZone>(
        &self,
        children: &[ChildRecord],
        sessions_by_uid: &HashMap<u32, SessionInfo>,
        allowed_active_uids: &HashSet<u32>,
        proc_provider: &dyn ProcessProvider,
        delta_secs: u64,
        today: chrono::NaiveDate,
        now_local: DateTime<Tz>,
        now_mono: Instant,
    ) {
        if children.is_empty() { return; }
        let now_utc = now_local.to_utc();
        let today_s = today.format("%Y-%m-%d").to_string();
        let child_by_uid: HashMap<u32, &ChildRecord> = children.iter().map(|c| (c.uid, c)).collect();
        let uids: Vec<u32> = children.iter().map(|c| c.uid).collect();
        let mut running = proc_provider.list_user_apps(&uids);
        // Fun time runs once per child however many of its websites and apps are open.
        let mut fun_time_counted = self.tick_websites(children, proc_provider, &running, sessions_by_uid, allowed_active_uids, delta_secs, today, now_mono);
        let index = self.app_index(&self.lock_store());
        for app in &mut running {
            index.enrich_running_app(app);
        }

        let live_pids: HashSet<u32> = running.iter().map(|a| a.pid).collect();
        self.term_sent_at.lock().expect("term lock").retain(|pid, _| live_pids.contains(pid));

        let mut grouped: HashMap<(u32, String, Option<String>), Vec<RunningApp>> = HashMap::new();
        for app in running {
            grouped.entry((app.uid, app.app_key.clone(), app.also_entry.clone())).or_default().push(app);
        }
        let mut counted: HashSet<(u32, String)> = HashSet::new();

        // The open app that each limit stops first: its time left, and the warning it may bring.
        let mut ends_first: HashMap<(u32, String), ((bool, u64), Event)> = HashMap::new();
        for ((uid, app_key, _), instances) in grouped {
            let Some(child) = child_by_uid.get(&uid) else { continue };
            let rep = instances
                .iter()
                .find(|a| a.category.is_some())
                .unwrap_or(&instances[0]);
            let session_active = sessions_by_uid.get(&uid).is_some_and(|s| s.active && !s.locked && !s.idle);
            let can_accrue = session_active && allowed_active_uids.contains(&uid);

            let (rules, grants, holiday_today, focus, fun_time) = {
                let store = self.lock_store();
                let holiday = store.get_child_holiday_date(uid).ok().flatten().as_deref() == Some(today_s.as_str());
                (
                    store.list_app_rules(uid).unwrap_or_default(),
                    store.active_grants(uid, now_utc).unwrap_or_default(),
                    holiday,
                    effective_focus(&store, uid, &now_local, holiday),
                    store.get_fun_time(uid),
                )
            };

            // The strictest of them decides: a launcher's mark never frees a program from a limit.
            let (matched_rule, used_before) = matching_rules(&rules, rep)
                .into_iter()
                .map(|rule| (rule, self.rule_used_secs(&self.lock_store(), child, today, rule, &app_key, &index)))
                .min_by_key(|(rule, used)| {
                    let d = evaluate_app_rule_at(rule, &app_key, *used, &grants, now_local.clone(), holiday_today, fun_time);
                    (d.allowed, d.remaining_secs.unwrap_or(u64::MAX))
                })
                .map_or((None, 0), |(rule, used)| (Some(rule), used));
            if !is_trackable_user_app_with_index(rep, matched_rule.is_some(), &index) {
                continue;
            }
            let in_fun_time = matched_rule.is_some_and(AppRule::in_fun_time);
            let resolved_label = index.friendly_label(rep);
            // Category rules (e.g. "All Games", "Web Browsers") must still record and display each
            // individual game/app's resolved name rather than collapsing every game into "All Games".
            let display_label = match matched_rule {
                Some(r) if r.match_type != AppMatchType::Category => r.label.as_str(),
                _ => resolved_label.as_str(),
            };
            let steam_game_unlock_until = if is_steam_client(rep)
                && matched_rule.is_none_or(|r| r.match_type == AppMatchType::Category)
            {
                grants
                    .iter()
                    .filter(|g| g.kind == GrantKind::AppUnlock && g.expires_at > now_utc)
                    .filter(|g| {
                        g.target
                            .as_deref()
                            .map(str::trim)
                            .is_some_and(|t| {
                                t.get(..6)
                                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("steam:"))
                                    && t.get(6..).is_some_and(|rest| !rest.trim().is_empty())
                            })
                    })
                    .map(|g| g.expires_at)
                    .max()
            } else {
                None
            };
            let app_unlocked = steam_game_unlock_until.is_some()
                || grants.iter().any(|g| {
                    g.kind == GrantKind::AppUnlock
                        && g.expires_at > now_utc
                        && g.target.as_deref().is_some_and(|t| {
                            grant_target_matches_app(t, &app_key, matched_rule, rep.category.as_deref())
                        })
                });
            let focus_blocks = focus.active
                && !app_unlocked
                && matches!(rep.category.as_deref(), Some("games" | "chat"))
                && !matches!(matched_rule.map(|r| r.action), Some(AppAction::Allow));

            let decision_before = if focus_blocks {
                Some(AppDecision {
                    allowed: false, remaining_secs: Some(0), warning_level: WarningLevel::None,
                    reason: Some(focus.reason.as_deref().map_or_else(
                        || "Blocked during Homework / Focus Mode.".to_string(),
                        |r| format!("Blocked during Focus Mode ({r})."),
                    )),
                })
            } else if let Some(until) = steam_game_unlock_until {
                let rem = (until - now_utc).num_seconds().max(0) as u64;
                Some(AppDecision {
                    allowed: true,
                    remaining_secs: Some(rem),
                    warning_level: WarningLevel::None,
                    reason: None,
                })
            } else {
                matched_rule.map(|r| evaluate_app_rule_at(r, &app_key, used_before, &grants, now_local.clone(), holiday_today, fun_time))
            };

            let used_after = if delta_secs > 0 && can_accrue && decision_before.as_ref().is_none_or(|d| d.allowed) {
                // Programs that share an app's name or its rule use up time once, and `used_before` has it already.
                let one_app = matched_rule.filter(|r| r.match_type != AppMatchType::Category).map(|r| format!("rule {}", r.id));
                let first = counted.insert((uid, app_key.clone())) & one_app.is_none_or(|rule| counted.insert((uid, rule)));
                if first
                    && let Err(e) = self.lock_store().record_app_usage(uid, today, &app_key, display_label, rep.category.as_deref(), delta_secs)
                {
                    warn!("failed to record app usage for {app_key}: {e}");
                }
                if !in_fun_time {
                    used_before.saturating_add(if first { delta_secs } else { 0 })
                } else if !is_steam_client(rep) && fun_time_counted.insert(uid) {
                    // Steam often starts with the computer, so only its games use up Fun time.
                    if let Err(e) = self.lock_store().record_app_usage(uid, today, FUN_TIME_KEY, "Fun time", Some(FUN_TIME), delta_secs) {
                        warn!("failed to record Fun time: {e}");
                    }
                    used_before.saturating_add(delta_secs)
                } else {
                    used_before
                }
            } else {
                used_before
            };

            let decision = if focus_blocks || steam_game_unlock_until.is_some() {
                decision_before.expect("focus or steam host decision")
            } else if let Some(rule) = matched_rule {
                evaluate_app_rule_at(rule, &app_key, used_after, &grants, now_local.clone(), holiday_today, fun_time)
            } else {
                continue;
            };

            let session_visible = sessions_by_uid.get(&uid).is_some_and(|s| s.active && !s.locked);
            if decision.allowed {
                // One warning for Fun time, not one for each thing in it.
                let warn_target = if in_fun_time { FUN_TIME_KEY.to_string() } else { matched_rule.map(|r| r.id.clone()).unwrap_or_else(|| app_key.clone()) };
                let warn_label = if in_fun_time { "Fun time" } else { display_label };
                let rem = decision.remaining_secs.unwrap_or(u64::MAX);
                // A game shares its time with the launcher that started it, and the warning names the game.
                let order = (is_game_launcher(rep), rem);
                let limit = (uid, warn_target);
                if session_visible && steam_game_unlock_until.is_none() && ends_first.get(&limit).is_none_or(|(o, _)| order < *o) {
                    ends_first.insert(limit, (order, Event::AppWarning {
                        child_uid: uid, username: child.username.clone(), app_key: app_key.clone(),
                        app_label: warn_label.to_string(), level: decision.warning_level,
                        remaining_secs: rem, message: format!("{} minute(s) left for {warn_label}.", rem.div_ceil(60)),
                    }));
                }
                continue;
            }

            let mut newly_signaled = false;
            {
                let mut term_map = self.term_sent_at.lock().expect("term lock");
                for inst in &instances {
                    match term_map.get(&inst.pid).copied() {
                        None => {
                            newly_signaled = true;
                            if let Err(e) = proc_provider.terminate_pid(inst.pid, false) { warn!("SIGTERM pid {} failed: {e}", inst.pid); }
                            term_map.insert(inst.pid, TermStage::TermSent(now_mono));
                        }
                        Some(TermStage::TermSent(sent_at)) if now_mono.saturating_duration_since(sent_at) >= Duration::from_secs(self.app_kill_grace_secs) => {
                            info!(pid = inst.pid, app = %app_key, "app survived SIGTERM grace; sending SIGKILL");
                            if let Err(e) = proc_provider.terminate_pid(inst.pid, true) { warn!("SIGKILL pid {} failed: {e}", inst.pid); }
                            term_map.insert(inst.pid, TermStage::KillSent(now_mono));
                        }
                        Some(TermStage::KillSent(sent_at)) if now_mono.saturating_duration_since(sent_at) >= Duration::from_secs(SIGKILL_RETRY_INTERVAL_SECS) => {
                            if let Err(e) = proc_provider.terminate_pid(inst.pid, true) { warn!("SIGKILL retry pid {} failed: {e}", inst.pid); }
                            term_map.insert(inst.pid, TermStage::KillSent(now_mono));
                        }
                        Some(_) => {}
                    }
                }
            }

            if newly_signaled {
                let (blocked_app_key, blocked_app_label) = if focus_blocks {
                    if is_game_launcher(rep) {
                        ("category:games".to_string(), "All Games".to_string())
                    } else {
                        (app_key.clone(), resolved_label.clone())
                    }
                } else if in_fun_time {
                    (FUN_TIME_KEY.to_string(), "Fun time".to_string())
                } else if let Some(rule) = matched_rule {
                    if rule.match_type == AppMatchType::Category {
                        if is_game_launcher(rep) {
                            (canonical_rule_app_key(rule), rule.label.clone())
                        } else {
                            (app_key.clone(), resolved_label.clone())
                        }
                    } else {
                        (canonical_rule_app_key(rule), rule.label.clone())
                    }
                } else {
                    (app_key.clone(), resolved_label.clone())
                };
                if session_visible {
                    let cooldown = Duration::from_secs(self.app_blocked_cooldown_secs);
                    let cooldown_elapsed = {
                        let mut recent = self.last_app_blocked_emit.lock().expect("app blocked cooldown lock");
                        let ck = (uid, blocked_app_key.clone());
                        let allow = recent
                            .get(&ck)
                            .is_none_or(|prev| cooldown.is_zero() || now_mono.saturating_duration_since(*prev) >= cooldown);
                        if allow {
                            recent.insert(ck, now_mono);
                        }
                        allow
                    };
                    if cooldown_elapsed {
                        let reason = decision.reason.unwrap_or_else(|| format!("{blocked_app_label} is not allowed right now."));
                        {
                            let store = self.lock_store();
                            let _ = store.record_app_blocked(uid, today, &app_key, display_label, rep.category.as_deref());
                            let _ = store.append_audit(AuditSeverity::Info, &child.username, "app_blocked", &format!("{app_key} ({blocked_app_label}): {reason}"));
                        }
                        self.emit(Event::AppBlocked {
                            child_uid: uid, username: child.username.clone(), app_key: blocked_app_key,
                            app_label: blocked_app_label, reason: reason.clone(), message: reason,
                        });
                    }
                }
            }
        }

        let mut last = self.last_app_warnings.lock().expect("app warn lock");
        for (limit, (_, warning)) in ends_first {
            let Event::AppWarning { level, .. } = warning else { continue };
            // More time, or a new day, sets the level back, so the warning comes again when that runs down.
            if last.insert(limit, level) != Some(level) && matches!(level, WarningLevel::FiveMin | WarningLevel::OneMin) {
                self.emit(warning);
            }
        }
    }

    /// Computes the expiry timestamp for an `AppUnlock` grant so granting additional
    /// minutes for the same app/category extends an active unexpired unlock instead of
    /// resetting it back to `now + minutes`.
    fn app_unlock_expires_at(
        &self,
        store: &Store,
        child: &ChildRecord,
        target: Option<&str>,
        minutes: u32,
        now: DateTime<Utc>,
    ) -> DateTime<Utc> {
        let dur = ChronoDuration::minutes(i64::from(minutes));
        let Some(t) = target.map(str::trim).filter(|s| !s.is_empty()) else {
            return now + dur;
        };
        let t_cat = t.strip_prefix("category:").or_else(|| t.strip_prefix("CATEGORY:"));
        let active_until = store
            .active_grants(child.uid, now)
            .unwrap_or_default()
            .into_iter()
            .filter(|g| g.kind == GrantKind::AppUnlock && g.expires_at > now)
            .filter(|g| {
                g.target.as_deref().map(str::trim).is_some_and(|gt| {
                    if gt.eq_ignore_ascii_case(t) {
                        return true;
                    }
                    let gt_cat = gt.strip_prefix("category:").or_else(|| gt.strip_prefix("CATEGORY:"));
                    match (gt_cat, t_cat) {
                        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                        (Some(a), None) => a.eq_ignore_ascii_case(t),
                        (None, Some(b)) => gt.eq_ignore_ascii_case(b),
                        (None, None) => false,
                    }
                })
            })
            .map(|g| g.expires_at)
            .max();
        active_until.map_or(now + dur, |u| u + dur)
    }
}

fn canonical_rule_app_key(rule: &AppRule) -> String {
    let val = rule.match_value.trim();
    match rule.match_type {
        AppMatchType::SteamAppId => format!("steam:{}", val.strip_prefix("steam:").unwrap_or(val)),
        AppMatchType::Flatpak => format!("flatpak:{}", val.strip_prefix("flatpak:").unwrap_or(val)),
        AppMatchType::DesktopId => format!(
            "desktop:{}",
            val.strip_prefix("desktop:").unwrap_or(val).trim_end_matches(".desktop")
        ),
        AppMatchType::Binary => format!("bin:{}", val.strip_prefix("bin:").unwrap_or(val).to_ascii_lowercase()),
        AppMatchType::Category => format!("category:{}", val.strip_prefix("category:").unwrap_or(val).to_ascii_lowercase()),
        AppMatchType::AndroidPackage => format!("android:{}", val.strip_prefix("android:").unwrap_or(val)),
        AppMatchType::AppleBundleId => format!("ios:{}", val.strip_prefix("ios:").unwrap_or(val)),
    }
}

/// Remembers that the PIN with this hash has only digits.
fn note_digits(store: &Store, pin: &str, hash: &str) {
    if pin.trim().bytes().all(|b| b.is_ascii_digit()) {
        let _ = store.set_setting(SETTING_DIGITS_PIN_HASH, hash);
    }
}

pub(crate) fn pin_has_only_digits(store: &Store) -> bool {
    let read = |key| store.get_setting(key).ok().flatten();
    read(SETTING_PARENT_PIN_HASH).is_some_and(|hash| read(SETTING_DIGITS_PIN_HASH) == Some(hash))
}

fn require_child(store: &Store, username: &str) -> Result<ChildRecord, Box<Response>> {
    match store.get_child_by_username(username) {
        Ok(Some(c)) => Ok(c),
        Ok(None) => Err(Box::new(Response::err(ErrorCode::NotFound, format!("child '{username}' is not enrolled")))),
        Err(e) => Err(Box::new(db_err(e))),
    }
}

fn db_err(err: DbError) -> Response {
    match err {
        DbError::NotFound(m) => Response::err(ErrorCode::NotFound, m),
        DbError::Conflict(m) => Response::err(ErrorCode::Conflict, m),
        DbError::Invalid(m) => Response::err(ErrorCode::BadRequest, m),
        other => Response::err(ErrorCode::Internal, other.to_string()),
    }
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "Guardian".to_string(),
    }
}

fn sanitize_remote_peer(raw: Option<String>) -> Option<String> {
    raw.map(|p| p.trim().chars().filter(|c| !c.is_control() && !c.is_whitespace()).take(64).collect::<String>())
        .filter(|p| !p.is_empty())
}

fn effective_focus<Tz: TimeZone>(
    store: &Store,
    child_uid: u32,
    now_local: &DateTime<Tz>,
    holiday_today: bool,
) -> FocusModeState {
    let manual = store.get_child_focus(child_uid, now_local.to_utc()).unwrap_or_default();
    if manual.active {
        return manual;
    }
    let windows = store.list_focus_windows(child_uid).unwrap_or_default();
    if let Some(fw) = active_focus_window(&windows, now_local, holiday_today) {
        return FocusModeState {
            active: true,
            until: Some(window_end_utc(now_local, &fw.window)),
            pause_budget: fw.pause_budget,
            reason: Some(fw.label.clone()),
            scheduled: true,
        };
    }
    FocusModeState::default()
}

pub(crate) fn end_of_local_day_utc(now_local: DateTime<Local>) -> DateTime<Utc> {
    (now_local.date_naive() + ChronoDuration::days(1))
        .and_hms_opt(0, 0, 0)
        .and_then(|ndt| Local.from_local_datetime(&ndt).earliest())
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|| Utc::now() + ChronoDuration::hours(12))
}

fn generate_random_hex(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    OsRng.fill_bytes(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

fn probe_lan_ipv4_addrs() -> Vec<String> {
    let Ok(output) = std::process::Command::new("ip").args(["-4", "-o", "addr", "show", "scope", "global"]).output() else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 { continue; }
        let iface = cols[1];
        if iface == "lo" || ["tailscale", "docker", "virbr", "br-", "veth"].iter().any(|p| iface.starts_with(p)) {
            continue;
        }
        let ip = cols[3].split('/').next().unwrap_or("");
        if let Ok(addr) = ip.parse::<std::net::Ipv4Addr>() {
            let o = addr.octets();
            let is_rfc1918 = o[0] == 10 || (o[0] == 192 && o[1] == 168) || (o[0] == 172 && (16..=31).contains(&o[1]));
            if is_rfc1918 && !out.iter().any(|x| x == ip) {
                out.push(ip.to_string());
            }
        }
    }
    out
}

/// Whether this Hub has the port or could have it. Uses the console's own socket options, so its own listener doesn't count.
fn port_is_free(port: u16) -> bool {
    let bind = || {
        let socket = tokio::net::TcpSocket::new_v4()?;
        socket.set_reuseaddr(true)?;
        socket.set_reuseport(true)?;
        socket.bind((Ipv4Addr::UNSPECIFIED, port).into())
    };
    bind().is_ok()
}
