use chrono::{DateTime, Duration as ChronoDuration, Local, TimeZone, Utc};
use vesper_common::auth::{
    PeerIdentity, authorize, hash_pin, uid_for_username, username_is_admin, verify_pin,
};
use vesper_common::db::{DbError, NewAppRule, NewGrant, Store};
use vesper_common::policy::{clamp_tick_delta, evaluate_access_with_holiday, evaluate_app_rule};
use vesper_common::protocol::{
    ActiveRemoteSession, AppAction, AppDecision, AppMatchType, AuditSeverity, ChildBackupEntry,
    ChildRecord, ChildStatus, ConfigBackup, ErrorCode, Event, GrantKind, InstalledApp,
    LoginDecision, MaintAction, MaintJob, MaintJobStatus, MaintOverview, OmarchyTheme, OwnerRecord,
    PackageSource, RemoteChildAccess, RemoteStatus, Request, RequestKind, Response, ResponseData,
    RewardPreset, SetupStatus, SpokePairCodeInfo, SyncRole, UnclaimedDevice, WarningLevel,
    WebAccessStatus,
};
use vesper_common::{DEFAULT_WEB_SOCKET, MAX_GRANT_MINUTES, MAX_TEXT_LEN};
use rand_core::{OsRng, RngCore};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, watch};
use tracing::{info, warn};

use crate::apps::{ProcessProvider, RunningApp, discover_installed_apps, find_matching_rule};
use crate::maint::{
    DEFAULT_MAINT_DIR, describe_job_action, poll_local_maint_jobs, probe_local_maint_status,
    read_log_tail, validate_package_name,
};
use crate::notify::{NotificationConfig, validate_notification_config};
use crate::pair::{
    HubPairingRegistry, LocalPairSession, PairAnnounceBody, PairPollResponse, PairingGrantPayload,
};
use crate::remote::{
    DEFAULT_REMOTE_KEYS_DIR, REMOTE_GLIFF_HELPER, probe_remote_environment,
    sync_authorized_keys_dir, validate_guardian_label, validate_ssh_public_key,
};
use crate::sessions::{SessionInfo, SessionProvider};
use crate::setup::{
    configure_tailscale_serve, discover_candidate_accounts, probe_pam_status, probe_tailscale,
};
use crate::sync::SyncConfig;
use crate::theme::load_active_omarchy_theme;
use crate::webfilter::{apply_web_policies, validate_web_policy};

const SETTING_PARENT_PIN_HASH: &str = "parent_pin_hash";
const SETTING_NOTIFICATIONS: &str = "notification_config";
const SETTING_OWNER_RECORD: &str = "owner_record";
const SETTING_WEB_LAN_ENABLED: &str = "web_lan_enabled";
const SETTING_WEB_LOCAL_PORT: &str = "web_local_port";
const SETTING_HUB_ENABLED: &str = "sync_hub_enabled";
const SETTING_HUB_SYNC_TOKEN: &str = "sync_hub_token";
const SETTING_SPOKE_ENABLED: &str = "sync_spoke_enabled";
const SETTING_SPOKE_HUB_URL: &str = "sync_spoke_hub_url";
const SETTING_SPOKE_TOKEN: &str = "sync_spoke_token";
const SETTING_SPOKE_DEVICE_NAME: &str = "sync_spoke_device_name";
const SETTING_CO_GUARDIANS: &str = "co_guardians_json";
const SETTING_REWARD_PRESETS: &str = "reward_presets_json";

pub fn default_reward_presets() -> Vec<RewardPreset> {
    vec![
        RewardPreset {
            label: "Chores".to_string(),
            minutes: 30,
        },
        RewardPreset {
            label: "Reading".to_string(),
            minutes: 30,
        },
        RewardPreset {
            label: "Homework".to_string(),
            minutes: 15,
        },
    ]
}

pub const DEFAULT_LOCAL_WEB_PORT: u16 = 8480;
const WEB_TICKET_TTL_SECS: u64 = 30;
const WEB_SESSION_TTL_SECS: u64 = 24 * 60 * 60;
const WEB_AUTH_RATE_LIMIT_UID: u32 = 0;

#[derive(Debug, Clone, Default)]
pub struct SessionSnapshot {
    pub online: bool,
    pub locked: bool,
    pub idle: bool,
}

pub struct DaemonState {
    store: Mutex<Store>,
    started_at: Instant,
    events: broadcast::Sender<Event>,
    sessions: Mutex<HashMap<u32, SessionSnapshot>>,
    grace_deadlines: Mutex<HashMap<u32, Instant>>,
    last_warnings: Mutex<HashMap<u32, WarningLevel>>,
    last_app_warnings: Mutex<HashMap<(u32, String), WarningLevel>>,
    term_sent_at: Mutex<HashMap<u32, Instant>>,
    pub grace_secs: u64,
    pub app_kill_grace_secs: u64,
    pub max_tick_secs: u64,
    pub dry_run: bool,
    pub sync: SyncConfig,
    pub web_socket_path: PathBuf,
    pub remote_keys_dir: PathBuf,
    pub maint_dir: PathBuf,
    remote_sessions: Mutex<HashMap<u32, ActiveRemoteSession>>,
    web_tickets: Mutex<HashMap<String, (String, Instant)>>,
    web_sessions: Mutex<HashMap<String, (String, Instant)>>,
    tcp_web_reload: watch::Sender<(bool, u16)>,
    theme: Mutex<OmarchyTheme>,
    installed_apps_cache: Mutex<Option<(Instant, Vec<InstalledApp>)>>,
    hub_pairing: Mutex<HubPairingRegistry>,
    local_pair: Mutex<LocalPairSession>,
    pair_wakeup: watch::Sender<u64>,
    spoke_sync_wakeup: watch::Sender<u64>,
}

impl DaemonState {
    pub fn new(store: Store, grace_secs: u64, max_tick_secs: u64) -> Self {
        let (events, _) = broadcast::channel(256);
        let initial_theme = load_active_omarchy_theme(None);
        let initial_lan = store
            .get_setting(SETTING_WEB_LAN_ENABLED)
            .ok()
            .flatten()
            .is_some_and(|v| v == "true");
        let initial_port = store
            .get_setting(SETTING_WEB_LOCAL_PORT)
            .ok()
            .flatten()
            .and_then(|v| v.parse::<u16>().ok())
            .filter(|&p| p >= 1024 || p == 80)
            .unwrap_or(DEFAULT_LOCAL_WEB_PORT);
        let (tcp_web_reload, _) = watch::channel((initial_lan, initial_port));
        let (pair_wakeup, _) = watch::channel(0u64);
        let (spoke_sync_wakeup, _) = watch::channel(0u64);
        Self {
            store: Mutex::new(store),
            started_at: Instant::now(),
            events,
            sessions: Mutex::new(HashMap::new()),
            grace_deadlines: Mutex::new(HashMap::new()),
            last_warnings: Mutex::new(HashMap::new()),
            last_app_warnings: Mutex::new(HashMap::new()),
            term_sent_at: Mutex::new(HashMap::new()),
            grace_secs,
            app_kill_grace_secs: 5,
            max_tick_secs,
            dry_run: true,
            sync: SyncConfig::default(),
            web_socket_path: PathBuf::from(DEFAULT_WEB_SOCKET),
            remote_keys_dir: PathBuf::from(DEFAULT_REMOTE_KEYS_DIR),
            maint_dir: PathBuf::from(DEFAULT_MAINT_DIR),
            remote_sessions: Mutex::new(HashMap::new()),
            web_tickets: Mutex::new(HashMap::new()),
            web_sessions: Mutex::new(HashMap::new()),
            tcp_web_reload,
            theme: Mutex::new(initial_theme),
            installed_apps_cache: Mutex::new(None),
            hub_pairing: Mutex::new(HubPairingRegistry::default()),
            local_pair: Mutex::new(LocalPairSession::fresh()),
            pair_wakeup,
            spoke_sync_wakeup,
        }
    }

    pub fn subscribe_tcp_web_reload(&self) -> watch::Receiver<(bool, u16)> {
        self.tcp_web_reload.subscribe()
    }

    pub fn tcp_web_binding(&self) -> (bool, u16) {
        *self.tcp_web_reload.borrow()
    }

    pub fn effective_sync_role(&self) -> SyncRole {
        if self.sync.role != SyncRole::Standalone {
            return self.sync.role;
        }
        let store = self.store.lock().expect("store lock");
        if store
            .get_setting(SETTING_HUB_ENABLED)
            .ok()
            .flatten()
            .is_some_and(|v| v == "true")
        {
            SyncRole::Hub
        } else if store
            .get_setting(SETTING_SPOKE_ENABLED)
            .ok()
            .flatten()
            .is_some_and(|v| v == "true")
        {
            SyncRole::Spoke
        } else {
            SyncRole::Standalone
        }
    }

    pub fn effective_sync_hub_url(&self) -> Option<String> {
        if let Some(ref u) = self.sync.hub_url {
            return Some(u.clone());
        }
        let store = self.store.lock().expect("store lock");
        store
            .get_setting(SETTING_SPOKE_HUB_URL)
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty())
    }

    pub fn effective_device_name(&self) -> String {
        let store = self.store.lock().expect("store lock");
        if let Some(custom) = store
            .get_setting(SETTING_SPOKE_DEVICE_NAME)
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty())
        {
            return custom;
        }
        self.sync.device_name.clone()
    }

    pub fn effective_sync_token(&self) -> Option<String> {
        if let Some(ref t) = self.sync.sync_token {
            return Some(t.clone());
        }
        let store = self.store.lock().expect("store lock");
        store
            .get_setting(SETTING_HUB_SYNC_TOKEN)
            .ok()
            .flatten()
            .or_else(|| store.get_setting(SETTING_SPOKE_TOKEN).ok().flatten())
            .filter(|s| s.len() >= 16)
    }

    /// True only on a fresh, unclaimed computer (no owner, no children, not Hub/Spoke).
    pub fn is_unclaimed_for_pairing(&self) -> bool {
        if self.effective_sync_role() != SyncRole::Standalone {
            return false;
        }
        let store = self.store.lock().expect("store lock");
        let has_owner = store
            .get_setting(SETTING_OWNER_RECORD)
            .ok()
            .flatten()
            .is_some_and(|s| !s.trim().is_empty());
        if has_owner {
            return false;
        }
        store.list_children().map(|v| v.is_empty()).unwrap_or(false)
    }

    /// True if this machine can answer Hub discovery probes and accept unclaimed Spoke announcements.
    pub fn can_accept_spoke_pairing(&self) -> bool {
        let role = self.effective_sync_role();
        if role == SyncRole::Spoke {
            return false;
        }
        role == SyncRole::Hub || self.get_owner().is_some()
    }

    pub fn subscribe_pair_wakeup(&self) -> watch::Receiver<u64> {
        self.pair_wakeup.subscribe()
    }

    pub fn subscribe_spoke_sync_wakeup(&self) -> watch::Receiver<u64> {
        self.spoke_sync_wakeup.subscribe()
    }

    fn wake_pair_loop(&self) {
        let next = self.pair_wakeup.borrow().wrapping_add(1);
        self.pair_wakeup.send_replace(next);
    }

    fn wake_spoke_sync(&self) {
        let next = self.spoke_sync_wakeup.borrow().wrapping_add(1);
        self.spoke_sync_wakeup.send_replace(next);
    }

    pub fn active_local_pair_params(&self) -> Option<(String, String, Vec<String>)> {
        let guard = self.local_pair.lock().expect("local pair lock");
        if guard.is_active() {
            Some((
                guard.code_digits.clone(),
                guard.nonce.clone(),
                guard.manual_hub_urls.clone(),
            ))
        } else {
            None
        }
    }

    pub fn update_discovered_hubs(&self, hubs: Vec<String>) {
        let mut guard = self.local_pair.lock().expect("local pair lock");
        guard.discovered_hubs = hubs;
    }

    pub fn get_pair_code_info(&self, refresh: bool) -> SpokePairCodeInfo {
        if !self.is_unclaimed_for_pairing() {
            let reason = match self.effective_sync_role() {
                SyncRole::Spoke => "Already paired as a kid's Spoke machine".to_string(),
                SyncRole::Hub => "This machine is configured as a Sync Hub".to_string(),
                SyncRole::Standalone => "Primary Guardian owner or child accounts are already configured".to_string(),
            };
            let guard = self.local_pair.lock().expect("local pair lock");
            return guard.to_info(false, Some(reason));
        }
        let mut guard = self.local_pair.lock().expect("local pair lock");
        if refresh || !guard.is_active() {
            let prev_manual = guard.manual_hub_urls.clone();
            *guard = LocalPairSession::fresh();
            guard.manual_hub_urls = prev_manual;
            drop(guard);
            self.wake_pair_loop();
            let guard2 = self.local_pair.lock().expect("local pair lock");
            return guard2.to_info(true, None);
        }
        guard.to_info(true, None)
    }

    pub fn record_unclaimed_announcement(&self, body: PairAnnounceBody) -> Result<(), String> {
        if !self.can_accept_spoke_pairing() {
            return Err("this machine is not accepting spoke pairing".to_string());
        }
        let (is_new, count) = {
            let mut reg = self.hub_pairing.lock().expect("hub pairing lock");
            reg.record_announcement(body)?
        };
        if is_new {
            self.emit(Event::UnclaimedDevicesChanged { count });
        }
        Ok(())
    }

    pub fn poll_unclaimed_grant(&self, device_id: &str, nonce: &str) -> PairPollResponse {
        let mut reg = self.hub_pairing.lock().expect("hub pairing lock");
        reg.poll(device_id, nonce)
    }

    pub fn list_unclaimed_devices(&self) -> Vec<UnclaimedDevice> {
        let mut reg = self.hub_pairing.lock().expect("hub pairing lock");
        reg.list_unclaimed()
    }

    pub fn activate_paired_spoke(
        &self,
        hub_url: &str,
        sync_token: &str,
        device_name: &str,
        kids: &[String],
    ) -> Result<(), String> {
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
            let store = self.store.lock().expect("store lock");
            store
                .set_setting(SETTING_SPOKE_HUB_URL, clean_url)
                .map_err(|e| e.to_string())?;
            store
                .set_setting(SETTING_SPOKE_TOKEN, sync_token.trim())
                .map_err(|e| e.to_string())?;
            store
                .set_setting(SETTING_SPOKE_DEVICE_NAME, &clean_name)
                .map_err(|e| e.to_string())?;
            store
                .set_setting(SETTING_SPOKE_ENABLED, "true")
                .map_err(|e| e.to_string())?;

            for kid in kids {
                let k = kid.trim();
                if k.is_empty() || username_is_admin(k).unwrap_or(false) {
                    continue;
                }
                if let Some(uid) = uid_for_username(k)
                    && store.get_child_by_username(k).ok().flatten().is_none()
                {
                    let display = k
                        .chars()
                        .next()
                        .map(|c| c.to_uppercase().collect::<String>() + &k[c.len_utf8()..])
                        .unwrap_or_else(|| k.to_string());
                    let _ = store.add_child(uid, k, &display);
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
        let lan_urls = probe_lan_ipv4_addrs()
            .into_iter()
            .map(|ip| format!("http://{ip}:{local_port}"))
            .collect();
        WebAccessStatus {
            local_port,
            local_url: format!("http://127.0.0.1:{local_port}"),
            lan_enabled,
            lan_urls,
            ufw_active: probe_ufw_active(),
        }
    }

    pub fn issue_web_ticket(&self, actor: &str) -> (String, String) {
        let (_, port) = self.tcp_web_binding();
        let ticket = generate_random_hex(32);
        let now = Instant::now();
        {
            let mut map = self.web_tickets.lock().expect("web tickets lock");
            map.retain(|_, (_, exp)| *exp > now);
            map.insert(
                ticket.clone(),
                (
                    actor.to_string(),
                    now + Duration::from_secs(WEB_TICKET_TTL_SECS),
                ),
            );
        }
        let url = format!("http://127.0.0.1:{port}/#ticket={ticket}");
        (ticket, url)
    }

    pub fn consume_web_ticket(&self, ticket: &str) -> Option<(String, String)> {
        let now = Instant::now();
        let actor = {
            let mut map = self.web_tickets.lock().expect("web tickets lock");
            map.retain(|_, (_, exp)| *exp > now);
            map.remove(ticket.trim()).map(|(a, _)| a)
        }?;
        let session = self.create_web_session(&actor);
        Some((session, actor))
    }

    pub fn create_web_session(&self, actor: &str) -> String {
        let token = generate_random_hex(32);
        let now = Instant::now();
        let mut map = self.web_sessions.lock().expect("web sessions lock");
        map.retain(|_, (_, exp)| *exp > now);
        map.insert(
            token.clone(),
            (
                actor.to_string(),
                now + Duration::from_secs(WEB_SESSION_TTL_SECS),
            ),
        );
        token
    }

    pub fn validate_web_session(&self, token: &str) -> Option<String> {
        let now = Instant::now();
        let mut map = self.web_sessions.lock().expect("web sessions lock");
        map.retain(|_, (_, exp)| *exp > now);
        map.get(token.trim()).map(|(actor, _)| actor.clone())
    }

    pub fn revoke_web_session(&self, token: &str) {
        self.web_sessions
            .lock()
            .expect("web sessions lock")
            .remove(token.trim());
    }

    pub fn clear_all_web_sessions(&self) {
        self.web_sessions
            .lock()
            .expect("web sessions lock")
            .clear();
    }

    pub fn verify_web_pin_login(&self, pin: &str) -> Result<(String, String), (u16, String)> {
        let now = Utc::now();
        let (stored_hash, owner_name) = {
            let store = self.store.lock().expect("store lock");
            let cooldown = store
                .pin_cooldown_remaining_secs(WEB_AUTH_RATE_LIMIT_UID, now)
                .unwrap_or(0);
            if cooldown > 0 {
                return Err((
                    429,
                    format!("Too many failed PIN attempts. Try again in {cooldown}s."),
                ));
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
            return Err((
                400,
                "Parent PIN is not configured yet. Open Vesper from the host desktop to set a Parent PIN first."
                    .to_string(),
            ));
        };

        if verify_pin(pin, &hash) {
            {
                let store = self.store.lock().expect("store lock");
                let _ = store.clear_pin_failures(WEB_AUTH_RATE_LIMIT_UID);
                let _ = store.append_audit(
                    AuditSeverity::Info,
                    &owner_name,
                    "web_pin_login",
                    "guardian signed into local/LAN console with Parent PIN",
                );
            }
            let session = self.create_web_session(&owner_name);
            return Ok((session, owner_name));
        }

        let outcome = {
            let store = self.store.lock().expect("store lock");
            let out = store.record_pin_failure(WEB_AUTH_RATE_LIMIT_UID, now);
            if let Ok(ref o) = out {
                let sev = if o.escalated_severe {
                    AuditSeverity::Severe
                } else {
                    AuditSeverity::Warn
                };
                let _ = store.append_audit(
                    sev,
                    "web-login",
                    "web_pin_failed",
                    &format!(
                        "failed Guardian Console PIN attempt ({} recent; cooldown {}s)",
                        o.recent_failures, o.cooldown_secs
                    ),
                );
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
                message: format!(
                    "{} failed Guardian Console PIN attempts (locked out for {}s)",
                    o.recent_failures, o.cooldown_secs
                ),
            });
            return Err((
                429,
                format!(
                    "Incorrect Parent PIN. Locked out for {}s.",
                    o.cooldown_secs
                ),
            ));
        }
        Err((401, "Incorrect Parent PIN.".to_string()))
    }

    pub fn get_theme(&self) -> OmarchyTheme {
        self.theme.lock().expect("theme lock").clone()
    }

    /// Re-reads the active Omarchy theme and broadcasts `Event::ThemeChanged` when it changes.
    pub fn refresh_theme_if_changed(&self) -> bool {
        let owner_user = self.get_owner().map(|o| o.username);
        let next = load_active_omarchy_theme(owner_user.as_deref());
        let mut guard = self.theme.lock().expect("theme lock");
        if *guard != next {
            info!(theme = %next.name, mode = %next.mode, accent = %next.o2, "Omarchy theme changed");
            *guard = next.clone();
            drop(guard);
            self.emit(Event::ThemeChanged {
                theme: Box::new(next),
            });
            true
        } else {
            false
        }
    }

    pub fn get_owner(&self) -> Option<OwnerRecord> {
        let store = self.store.lock().expect("store lock");
        store
            .get_setting(SETTING_OWNER_RECORD)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str(&raw).ok())
    }

    pub fn get_co_guardians(&self) -> Vec<String> {
        let store = self.store.lock().expect("store lock");
        store
            .get_setting(SETTING_CO_GUARDIANS)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
            .unwrap_or_default()
    }

    pub fn get_reward_presets(&self) -> Vec<RewardPreset> {
        let store = self.store.lock().expect("store lock");
        store
            .get_setting(SETTING_REWARD_PRESETS)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<Vec<RewardPreset>>(&raw).ok())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(default_reward_presets)
    }

    pub fn local_ssh_host_and_lan_ip(&self) -> (Option<String>, Option<String>) {
        let ts = probe_tailscale(&self.web_socket_path);
        let lan_ip = probe_lan_ipv4_addrs().into_iter().next();
        let ssh_host = ts.dns_name.or_else(|| lan_ip.clone());
        (ssh_host, lan_ip)
    }

    pub fn local_active_child_usernames(&self) -> Vec<String> {
        let children = {
            let store = self.store.lock().expect("store lock");
            store.list_children().unwrap_or_default()
        };
        let sessions = self.sessions.lock().expect("sessions lock");
        children
            .into_iter()
            .filter(|c| {
                sessions
                    .get(&c.uid)
                    .is_some_and(|s| s.online && !s.locked)
            })
            .map(|c| c.username)
            .collect()
    }

    pub fn local_gliff_ready(&self) -> bool {
        let env = probe_remote_environment();
        env.gliff_server_installed && env.sshd_active && env.sshd_config_installed
    }

    pub fn cached_local_installed_apps(&self) -> Vec<InstalledApp> {
        let now = Instant::now();
        {
            let guard = self
                .installed_apps_cache
                .lock()
                .expect("installed apps cache lock");
            if let Some((fetched_at, ref apps)) = *guard
                && now.saturating_duration_since(fetched_at) < Duration::from_secs(300)
            {
                return apps.clone();
            }
        }
        let fresh = discover_installed_apps();
        let mut guard = self
            .installed_apps_cache
            .lock()
            .expect("installed apps cache lock");
        *guard = Some((now, fresh.clone()));
        fresh
    }

    pub fn build_setup_status(&self) -> SetupStatus {
        self.build_setup_status_for(None)
    }

    pub fn build_setup_status_for(&self, current_user: Option<&str>) -> SetupStatus {
        let (owner, pin_configured, enrolled_usernames) = {
            let store = self.store.lock().expect("store lock");
            let owner: Option<OwnerRecord> = store
                .get_setting(SETTING_OWNER_RECORD)
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str(&raw).ok());
            let pin = store
                .get_setting(SETTING_PARENT_PIN_HASH)
                .ok()
                .flatten()
                .is_some_and(|v| !v.trim().is_empty());
            let names: HashSet<String> = store
                .list_children()
                .unwrap_or_default()
                .into_iter()
                .map(|c| c.username)
                .collect();
            (owner, pin, names)
        };
        let tailscale = probe_tailscale(&self.web_socket_path);
        let web_access = self.get_web_access_status();
        let candidate_accounts = discover_candidate_accounts(&enrolled_usernames);
        let co_guardians = self.get_co_guardians();
        let pam = probe_pam_status();
        let reward_presets = self.get_reward_presets();
        let pair_code = if self.is_unclaimed_for_pairing() {
            Some(self.get_pair_code_info(false))
        } else {
            None
        };
        SetupStatus {
            owner,
            current_user: current_user.map(ToOwned::to_owned),
            pin_configured,
            child_count: enrolled_usernames.len(),
            tailscale,
            web_access,
            candidate_accounts,
            dry_run: self.dry_run,
            co_guardians,
            pam,
            reward_presets,
            pair_code,
        }
    }

    pub fn lock_store(&self) -> std::sync::MutexGuard<'_, Store> {
        self.store.lock().expect("store lock")
    }

    pub fn emit_event(&self, event: Event) {
        self.emit(event);
    }

    pub fn sync_web_policies(&self) {
        let policies = {
            let store = self.store.lock().expect("store lock");
            store.list_all_web_policies().unwrap_or_default()
        };
        apply_web_policies(&policies, self.dry_run);
    }

    pub fn sync_remote_authorized_keys(&self) {
        if self.dry_run && self.remote_keys_dir == std::path::Path::new(DEFAULT_REMOTE_KEYS_DIR) {
            return;
        }
        let (entries, keys) = {
            let store = self.store.lock().expect("store lock");
            let children = store.list_children().unwrap_or_default();
            let entries: Vec<(String, bool)> = children
                .into_iter()
                .map(|c| {
                    let en = store.is_child_remote_enabled(c.uid).unwrap_or(false);
                    (c.username, en)
                })
                .collect();
            let keys = store.list_remote_keys().unwrap_or_default();
            (entries, keys)
        };
        if let Err(e) =
            sync_authorized_keys_dir(&self.remote_keys_dir, &entries, &keys, REMOTE_GLIFF_HELPER)
        {
            warn!("failed to sync remote authorized_keys: {e}");
        }
    }

    pub fn build_remote_status(&self) -> RemoteStatus {
        let env = probe_remote_environment();
        let ts = probe_tailscale(&self.web_socket_path);
        let (keys, children_rows) = {
            let store = self.store.lock().expect("store lock");
            let keys = store.list_remote_keys().unwrap_or_default();
            let kids = store.list_children().unwrap_or_default();
            let rows: Vec<(ChildRecord, bool)> = kids
                .into_iter()
                .map(|c| {
                    let en = store.is_child_remote_enabled(c.uid).unwrap_or(false);
                    (c, en)
                })
                .collect();
            (keys, rows)
        };
        let active_map = self.remote_sessions.lock().expect("remote sessions lock");
        let children = children_rows
            .into_iter()
            .map(|(c, enabled)| RemoteChildAccess {
                username: c.username,
                display_name: c.display_name,
                enabled,
                active_session: active_map.get(&c.uid).cloned(),
            })
            .collect();
        RemoteStatus {
            gliff_server_installed: env.gliff_server_installed,
            gliff_client_installed: env.gliff_client_installed,
            sshd_active: env.sshd_active,
            sshd_config_installed: env.sshd_config_installed,
            tailscale_host: ts.dns_name,
            keys,
            children,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    pub fn get_notification_config(&self) -> NotificationConfig {
        let store = self.store.lock().expect("store lock");
        store
            .get_setting(SETTING_NOTIFICATIONS)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn set_notification_config(
        &self,
        cfg: &NotificationConfig,
        actor: &str,
    ) -> Result<(), String> {
        validate_notification_config(cfg)?;
        let raw = serde_json::to_string(cfg).map_err(|e| e.to_string())?;
        let store = self.store.lock().expect("store lock");
        store
            .set_setting(SETTING_NOTIFICATIONS, &raw)
            .map_err(|e| e.to_string())?;
        let _ = store.append_audit(
            AuditSeverity::Info,
            actor,
            "notifications_updated",
            if cfg.webhook_url.trim().is_empty() {
                "cleared outbound webhook URL"
            } else {
                "updated outbound notification webhook URL"
            },
        );
        Ok(())
    }

    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    /// Processes a single authenticated IPC request and returns a structured Response.
    pub fn handle_request(&self, peer: &PeerIdentity, req: Request) -> Response {
        if let Err(msg) = authorize(peer, &req) {
            warn!(
                uid = peer.uid,
                user = %peer.username,
                "denied unauthorized IPC request: {msg}"
            );
            return Response::err(ErrorCode::Forbidden, msg);
        }

        match req {
            Request::Ping => Response::ok(ResponseData::Pong {
                version: env!("CARGO_PKG_VERSION").to_string(),
                uptime_secs: self.started_at.elapsed().as_secs(),
            }),

            Request::SubscribeEvents => Response::ok(ResponseData::Subscribed),

            Request::GetStatus { username } => self.handle_get_status(peer, username),

            Request::CheckLogin { username } => self.handle_check_login(&username),

            Request::SubmitRequest {
                kind,
                target,
                requested_mins,
                note,
            } => self.handle_submit_request(peer, kind, target, requested_mins, note),

            Request::VerifyPinUnlock {
                pin,
                grant_mins,
                username,
            } => self.handle_verify_pin_unlock(peer, &pin, grant_mins, username.as_deref()),

            Request::AddChild {
                username,
                uid,
                display_name,
            } => self.handle_add_child(peer, &username, uid, display_name),

            Request::RemoveChild { username } => self.handle_remove_child(peer, &username),

            Request::ListChildren => {
                let store = self.store.lock().expect("store lock");
                match store.list_children() {
                    Ok(children) => Response::ok(ResponseData::Children { children }),
                    Err(e) => db_err(e),
                }
            }

            Request::SetSchedule {
                username,
                schedules,
            } => self.handle_set_schedule(peer, &username, &schedules),

            Request::GetSchedule { username } => {
                let store = self.store.lock().expect("store lock");
                let child = match require_child(&store, &username) {
                    Ok(c) => c,
                    Err(resp) => return *resp,
                };
                match store.get_schedules(child.uid) {
                    Ok(schedules) => Response::ok(ResponseData::Schedules {
                        username: child.username,
                        schedules,
                    }),
                    Err(e) => db_err(e),
                }
            }

            Request::GrantTime {
                username,
                kind,
                minutes,
                target,
                reason,
            } => self.handle_grant_time(peer, &username, kind, minutes, target, reason),

            Request::LockChild { username, minutes } => {
                self.handle_lock_child(peer, &username, minutes)
            }

            Request::UnlockChild { username } => self.handle_unlock_child(peer, &username),

            Request::ListRequests { include_resolved } => {
                let store = self.store.lock().expect("store lock");
                match store.list_requests(include_resolved) {
                    Ok(requests) => Response::ok(ResponseData::Requests { requests }),
                    Err(e) => db_err(e),
                }
            }

            Request::ResolveRequest {
                request_id,
                approve,
                override_mins,
            } => self.handle_resolve_request(peer, &request_id, approve, override_mins),

            Request::SetParentPin { pin } => self.handle_set_pin(peer, &pin),

            Request::GetReport { username, days } => {
                let store = self.store.lock().expect("store lock");
                let child = match require_child(&store, &username) {
                    Ok(c) => c,
                    Err(resp) => return *resp,
                };
                match store.usage_report(&child, days) {
                    Ok(report) => Response::ok(ResponseData::Report(report)),
                    Err(e) => db_err(e),
                }
            }

            Request::GetAudit { limit } => {
                let store = self.store.lock().expect("store lock");
                match store.recent_audit(limit) {
                    Ok(entries) => Response::ok(ResponseData::Audit { entries }),
                    Err(e) => db_err(e),
                }
            }

            Request::AddAppRule {
                username,
                label,
                match_type,
                match_value,
                action,
                daily_limit_mins,
            } => self.handle_add_app_rule(
                peer,
                &username,
                &label,
                match_type,
                &match_value,
                action,
                daily_limit_mins,
            ),

            Request::RemoveAppRule { rule_id } => {
                let store = self.store.lock().expect("store lock");
                match store.remove_app_rule(&rule_id) {
                    Ok(()) => {
                        let _ = store.append_audit(
                            AuditSeverity::Info,
                            &peer.username,
                            "app_rule_removed",
                            &format!("removed app rule {rule_id}"),
                        );
                        Response::ok(ResponseData::AppRuleRemoved { rule_id })
                    }
                    Err(e) => db_err(e),
                }
            }

            Request::ListAppRules { username } => {
                let store = self.store.lock().expect("store lock");
                let child = match require_child(&store, &username) {
                    Ok(c) => c,
                    Err(resp) => return *resp,
                };
                match store.list_app_rules(child.uid) {
                    Ok(rules) => Response::ok(ResponseData::AppRules {
                        username: child.username,
                        rules,
                    }),
                    Err(e) => db_err(e),
                }
            }

            Request::GetAppUsage { username, days } => {
                let store = self.store.lock().expect("store lock");
                let child = match require_child(&store, &username) {
                    Ok(c) => c,
                    Err(resp) => return *resp,
                };
                match store.app_usage_since(child.uid, days) {
                    Ok(usage) => Response::ok(ResponseData::AppUsage {
                        username: child.username,
                        days: usage,
                    }),
                    Err(e) => db_err(e),
                }
            }

            Request::DiscoverApps => {
                let mut apps = discover_installed_apps();
                let mut seen: HashSet<(AppMatchType, String, Option<String>)> = apps
                    .iter()
                    .map(|a| (a.match_type, a.match_value.clone(), a.device_name.clone()))
                    .collect();
                let synced = {
                    let store = self.store.lock().expect("store lock");
                    store.list_synced_installed_apps().unwrap_or_default()
                };
                for app in synced {
                    // Only include spoke-discovered apps not already installed locally with the same key.
                    let local_key = (app.match_type, app.match_value.clone(), None);
                    let spoke_key = (
                        app.match_type,
                        app.match_value.clone(),
                        app.device_name.clone(),
                    );
                    if !seen.contains(&local_key) && seen.insert(spoke_key) {
                        apps.push(app);
                    }
                }
                apps.sort_by(|a, b| {
                    a.label
                        .to_ascii_lowercase()
                        .cmp(&b.label.to_ascii_lowercase())
                });
                Response::ok(ResponseData::InstalledApps { apps })
            }

            Request::GetWebPolicy { username } => {
                let store = self.store.lock().expect("store lock");
                let child = match require_child(&store, &username) {
                    Ok(c) => c,
                    Err(resp) => return *resp,
                };
                match store.get_web_policy(child.uid) {
                    Ok(policy) => Response::ok(ResponseData::WebPolicy {
                        username: child.username,
                        policy,
                    }),
                    Err(e) => db_err(e),
                }
            }

            Request::SetWebPolicy { username, policy } => {
                if let Err(msg) = validate_web_policy(&policy) {
                    return Response::err(ErrorCode::BadRequest, msg);
                }
                let child_username = {
                    let store = self.store.lock().expect("store lock");
                    let child = match require_child(&store, &username) {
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
                        &format!(
                            "enabled={} dns={} for {}",
                            policy.enabled,
                            policy.dns_server.as_deref().unwrap_or("none"),
                            child.username
                        ),
                    );
                    child.username
                };
                self.sync_web_policies();
                Response::ok(ResponseData::WebPolicy {
                    username: child_username,
                    policy,
                })
            }

            Request::SyncStatus => {
                let role = self.effective_sync_role();
                let hub_url = self.effective_sync_hub_url();
                let device_name = self.effective_device_name();
                let store = self.store.lock().expect("store lock");
                let devices = store.list_sync_devices(Utc::now()).unwrap_or_default();
                Response::ok(ResponseData::SyncStatus {
                    role,
                    device_id: self.sync.device_id.clone(),
                    device_name,
                    hub_url,
                    devices,
                })
            }

            Request::GetSetupStatus => Response::ok(ResponseData::SetupStatus(Box::new(
                self.build_setup_status_for(Some(&peer.username)),
            ))),

            Request::ConfigureTailscale {
                https_port,
                disable,
            } => {
                match configure_tailscale_serve(
                    &self.web_socket_path,
                    https_port,
                    disable,
                    self.dry_run,
                ) {
                    Ok(_) => {
                        {
                            let store = self.store.lock().expect("store lock");
                            let _ = store.append_audit(
                                AuditSeverity::Info,
                                &peer.username,
                                if disable {
                                    "tailscale_serve_disabled"
                                } else {
                                    "tailscale_serve_configured"
                                },
                                &format!(
                                    "{} Tailscale Serve on HTTPS port {https_port}",
                                    if disable { "disabled" } else { "enabled" }
                                ),
                            );
                        }
                        Response::ok(ResponseData::SetupStatus(Box::new(
                            self.build_setup_status_for(Some(&peer.username)),
                        )))
                    }
                    Err(e) => Response::err(ErrorCode::BadRequest, e),
                }
            }

            Request::ClaimOwner {
                display_name,
                tailscale_login,
                pin,
                enable_tailscale,
                https_port,
            } => self.handle_claim_owner(
                peer,
                display_name,
                tailscale_login,
                pin,
                enable_tailscale,
                https_port,
            ),

            Request::GetRemoteStatus => {
                Response::ok(ResponseData::RemoteStatus(Box::new(self.build_remote_status())))
            }
            Request::AddRemoteKey { label, public_key } => {
                self.handle_add_remote_key(peer, &label, &public_key)
            }
            Request::RemoveRemoteKey { key_id } => self.handle_remove_remote_key(peer, &key_id),
            Request::SetChildRemote { username, enabled } => {
                self.handle_set_child_remote(peer, &username, enabled)
            }
            Request::RemoteSessionStart {
                guardian_name,
                peer: remote_peer,
            } => self.handle_remote_session_start(peer, &guardian_name, remote_peer),
            Request::RemoteSessionEnd {
                guardian_name,
                peer: remote_peer,
            } => self.handle_remote_session_end(peer, &guardian_name, remote_peer),

            Request::GetMaintStatus => Response::ok(ResponseData::MaintStatus(Box::new(
                self.build_maint_overview(),
            ))),
            Request::RunMaintJob {
                device_id,
                action,
                source,
                package_name,
            } => self.handle_run_maint_job(peer, device_id, action, source, package_name),
            Request::GetMaintJobLog { job_id } => self.handle_get_maint_job_log(&job_id),

            Request::IssueWebTicket => {
                let (ticket, url) = self.issue_web_ticket(&peer.username);
                Response::ok(ResponseData::WebTicket { ticket, url })
            }
            Request::SetLanWeb { enabled, port } => self.handle_set_lan_web(peer, enabled, port),
            Request::PrepareHubPairing => self.handle_prepare_hub_pairing(peer),
            Request::RemoveSyncDevice { device_id } => {
                self.handle_remove_sync_device(peer, &device_id)
            }
            Request::RotateSyncToken => self.handle_rotate_sync_token(peer),
            Request::LockAllChildren { minutes, reason } => {
                self.handle_lock_all_children(peer, minutes, reason)
            }
            Request::UnlockAllChildren => self.handle_unlock_all_children(peer),
            Request::SetFocusMode {
                username,
                minutes,
                pause_budget,
                reason,
            } => self.handle_set_focus_mode(peer, &username, minutes, pause_budget, reason),
            Request::AddCoGuardian { login } => self.handle_add_co_guardian(peer, &login),
            Request::RemoveCoGuardian { login } => self.handle_remove_co_guardian(peer, &login),
            Request::SetRewardPresets { presets } => self.handle_set_reward_presets(peer, presets),
            Request::SetHolidayToday { username, enabled } => {
                self.handle_set_holiday_today(peer, username.as_deref(), enabled)
            }
            Request::ExportConfig => self.handle_export_config(peer),
            Request::ImportConfig { backup } => self.handle_import_config(peer, *backup),
            Request::GetPairCode { refresh } => {
                Response::ok(ResponseData::PairCode(self.get_pair_code_info(refresh)))
            }
            Request::JoinHubManual { hub_url } => self.handle_join_hub_manual(&hub_url),
            Request::ListUnclaimedDevices => Response::ok(ResponseData::UnclaimedDevices {
                devices: self.list_unclaimed_devices(),
            }),
            Request::ChallengeUnclaimedDevice { device_id } => {
                let hub_name = self.effective_device_name();
                let res = {
                    let mut reg = self.hub_pairing.lock().expect("hub pairing lock");
                    reg.challenge(&device_id, &hub_name)
                };
                match res {
                    Ok(()) => Response::ok(ResponseData::PairingChallenged { device_id }),
                    Err((404, msg)) => Response::err(ErrorCode::NotFound, msg),
                    Err((_, msg)) => Response::err(ErrorCode::BadRequest, msg),
                }
            }
            Request::ApproveUnclaimedDevice {
                device_id,
                code,
                device_name,
                kids,
                prefer_lan,
            } => self.handle_approve_unclaimed_device(
                peer,
                &device_id,
                &code,
                device_name.as_deref(),
                kids,
                prefer_lan,
            ),
        }
    }

    fn build_child_status(
        &self,
        store: &Store,
        child: &ChildRecord,
        now_local: DateTime<Local>,
    ) -> Result<ChildStatus, DbError> {
        let schedules = store.get_schedules(child.uid)?;
        let today = now_local.date_naive();
        let local_active_secs = store.active_secs_on_date(child.uid, today)?;
        let remote_active_secs = store
            .other_devices_active_secs(&child.username, &self.sync.device_id, today)
            .unwrap_or(0);
        let active_secs = local_active_secs.saturating_add(remote_active_secs);
        let now_utc: DateTime<Utc> = now_local.into();
        let active_grants = store.active_grants(child.uid, now_utc)?;
        let pending_requests = store.pending_request_count(child.uid)?;
        let app_usage_today = store.app_usage_on_date(child.uid, today)?;
        let today_s = today.format("%Y-%m-%d").to_string();
        let holiday_today = store
            .get_child_holiday_date(child.uid)
            .ok()
            .flatten()
            .as_deref()
            == Some(today_s.as_str());
        let access = evaluate_access_with_holiday(
            child,
            &schedules,
            active_secs,
            &active_grants,
            now_local,
            holiday_today,
        );

        let snap = self
            .sessions
            .lock()
            .expect("sessions lock")
            .get(&child.uid)
            .cloned()
            .unwrap_or_default();
        let remote_enabled = store.is_child_remote_enabled(child.uid).unwrap_or(false);
        let active_remote_session = self
            .remote_sessions
            .lock()
            .expect("remote sessions lock")
            .get(&child.uid)
            .cloned();
        let focus_state = store.get_child_focus(child.uid, now_utc).unwrap_or_default();
        let focus_mode = if focus_state.active {
            Some(focus_state)
        } else {
            None
        };

        let mut online = snap.online;
        let mut active_device_name: Option<String> = None;
        let mut active_ssh_host: Option<String> = None;
        if snap.online && !snap.locked {
            active_device_name = Some(self.sync.device_name.clone());
            active_ssh_host = self.local_ssh_host_and_lan_ip().0;
        } else if let Ok(devices) = store.list_sync_devices(now_utc)
            && let Some(dev) = devices
                .into_iter()
                .find(|d| d.online && d.active_users.iter().any(|u| u == &child.username))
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
        })
    }

    fn handle_get_status(&self, peer: &PeerIdentity, username: Option<String>) -> Response {
        let store = self.store.lock().expect("store lock");
        let now_local = Local::now();

        if !peer.is_admin {
            return match store.get_child_by_uid(peer.uid) {
                Ok(Some(child)) => match self.build_child_status(&store, &child, now_local) {
                    Ok(status) => Response::ok(ResponseData::Status {
                        managed: true,
                        is_admin: false,
                        caller_is_child: true,
                        children: vec![status],
                    }),
                    Err(e) => db_err(e),
                },
                Ok(None) => Response::ok(ResponseData::Status {
                    managed: false,
                    is_admin: false,
                    caller_is_child: false,
                    children: Vec::new(),
                }),
                Err(e) => db_err(e),
            };
        }

        let caller_is_child = store
            .get_child_by_uid(peer.uid)
            .ok()
            .flatten()
            .is_some();

        let target_children = match username {
            Some(ref u) => match require_child(&store, u) {
                Ok(c) => vec![c],
                Err(resp) => return *resp,
            },
            None => match store.list_children() {
                Ok(list) => list,
                Err(e) => return db_err(e),
            },
        };

        let mut statuses = Vec::with_capacity(target_children.len());
        for child in &target_children {
            match self.build_child_status(&store, child, now_local) {
                Ok(s) => statuses.push(s),
                Err(e) => return db_err(e),
            }
        }
        Response::ok(ResponseData::Status {
            managed: !statuses.is_empty(),
            is_admin: true,
            caller_is_child,
            children: statuses,
        })
    }

    fn handle_check_login(&self, username: &str) -> Response {
        // Never block root under any circumstance.
        if username == "root" {
            return Response::ok(ResponseData::Login(LoginDecision {
                managed: false,
                allowed: true,
                message: None,
                reason: None,
            }));
        }
        let store = self.store.lock().expect("store lock");
        let child = match store.get_child_by_username(username) {
            Ok(Some(c)) => c,
            Ok(None) => {
                return Response::ok(ResponseData::Login(LoginDecision {
                    managed: false,
                    allowed: true,
                    message: None,
                    reason: None,
                }));
            }
            Err(e) => return db_err(e),
        };

        let now_local = Local::now();
        let status = match self.build_child_status(&store, &child, now_local) {
            Ok(s) => s,
            Err(e) => return db_err(e),
        };

        let message = status
            .access
            .lock_reason
            .as_ref()
            .map(|r| r.user_message(status.access.next_allowed.as_deref()));

        if !status.access.allowed {
            let _ = store.append_audit(
                AuditSeverity::Info,
                username,
                "login_denied",
                message.as_deref().unwrap_or("blocked"),
            );
        }

        Response::ok(ResponseData::Login(LoginDecision {
            managed: true,
            allowed: status.access.allowed,
            message,
            reason: status.access.lock_reason,
        }))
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
            return Response::err(
                ErrorCode::BadRequest,
                format!("requested_mins must be between 1 and {MAX_GRANT_MINUTES}"),
            );
        }
        if let Some(ref n) = note
            && n.len() > MAX_TEXT_LEN
        {
            return Response::err(
                ErrorCode::BadRequest,
                format!("note exceeds {MAX_TEXT_LEN} bytes"),
            );
        }
        if let Some(ref t) = target
            && t.len() > MAX_TEXT_LEN
        {
            return Response::err(
                ErrorCode::BadRequest,
                format!("target exceeds {MAX_TEXT_LEN} bytes"),
            );
        }

        let store = self.store.lock().expect("store lock");
        let req = match store.create_request(peer.uid, kind, target, requested_mins, note) {
            Ok(r) => r,
            Err(e) => return db_err(e),
        };
        let _ = store.append_audit(
            AuditSeverity::Info,
            &peer.username,
            "request_created",
            &format!("{:?} +{}m (id={})", req.kind, req.requested_mins, req.id),
        );
        self.emit(Event::RequestCreated {
            request: req.clone(),
        });
        Response::ok(ResponseData::Request(req))
    }

    fn handle_verify_pin_unlock(
        &self,
        peer: &PeerIdentity,
        pin: &str,
        grant_mins: u32,
        target_username: Option<&str>,
    ) -> Response {
        if grant_mins == 0 || grant_mins > MAX_GRANT_MINUTES {
            return Response::err(
                ErrorCode::BadRequest,
                format!("grant_mins must be between 1 and {MAX_GRANT_MINUTES}"),
            );
        }

        let now = Utc::now();
        let store = self.store.lock().expect("store lock");
        let child = if let Some(uname) = target_username.filter(|s| !s.trim().is_empty()) {
            match require_child(&store, uname.trim()) {
                Ok(c) => c,
                Err(resp) => return *resp,
            }
        } else {
            match store.get_child_by_uid(peer.uid) {
                Ok(Some(c)) => c,
                Ok(None) => {
                    return Response::err(
                        ErrorCode::NotFound,
                        "caller is not an enrolled child account",
                    );
                }
                Err(e) => return db_err(e),
            }
        };

        // Enforce rate-limit cooldown before running Argon2id.
        match store.pin_cooldown_remaining_secs(child.uid, now) {
            Ok(rem) if rem > 0 => {
                return Response::err(
                    ErrorCode::RateLimited,
                    format!("Too many failed PIN attempts. Try again in {rem}s."),
                );
            }
            Err(e) => return db_err(e),
            Ok(_) => {}
        }

        let Some(stored_hash) = (match store.get_setting(SETTING_PARENT_PIN_HASH) {
            Ok(v) => v,
            Err(e) => return db_err(e),
        }) else {
            return Response::err(
                ErrorCode::PinNotConfigured,
                "Parent PIN has not been configured yet.",
            );
        };

        if !verify_pin(pin, &stored_hash) {
            let outcome = match store.record_pin_failure(child.uid, now) {
                Ok(o) => o,
                Err(e) => return db_err(e),
            };
            let severity = if outcome.escalated_severe {
                AuditSeverity::Severe
            } else {
                AuditSeverity::Warn
            };
            let msg = format!(
                "Failed parent PIN attempt for {} ({} recent failures)",
                child.username, outcome.recent_failures
            );
            let _ = store.append_audit(severity, &child.username, "pin_unlock_failed", &msg);

            if outcome.escalated_severe {
                self.emit(Event::SecurityAlert {
                    child_uid: Some(child.uid),
                    severity: AuditSeverity::Severe,
                    action: "pin_unlock_failed".to_string(),
                    message: msg,
                });
            }
            return Response::err(ErrorCode::InvalidPin, "Incorrect parent PIN.");
        }

        let _ = store.clear_pin_failures(child.uid);

        // Clear any manual lock and grant both extra screen time + downtime bypass for `grant_mins`.
        let _ = store.set_manual_lock(child.uid, None);
        let expires_at = now + ChronoDuration::minutes(i64::from(grant_mins));
        let end_of_day_expires = end_of_local_day_utc(Local::now());
        let _ = store.add_grant(NewGrant {
            child_uid: child.uid,
            kind: GrantKind::DowntimeBypass,
            delta_mins: grant_mins,
            target: None,
            granted_by: "local-pin",
            reason: Some("Parent local PIN unlock".to_string()),
            expires_at,
        });
        let grant = match store.add_grant(NewGrant {
            child_uid: child.uid,
            kind: GrantKind::ScreenTime,
            delta_mins: grant_mins,
            target: None,
            granted_by: "local-pin",
            reason: Some("Parent local PIN unlock".to_string()),
            expires_at: end_of_day_expires.max(expires_at),
        }) {
            Ok(g) => g,
            Err(e) => return db_err(e),
        };

        let _ = store.append_audit(
            AuditSeverity::Info,
            &child.username,
            "pin_unlock_granted",
            &format!("+{grant_mins}m granted via local Parent PIN"),
        );

        self.grace_deadlines
            .lock()
            .expect("grace lock")
            .remove(&child.uid);

        if let Ok(status) = self.build_child_status(&store, &child, Local::now()) {
            self.emit(Event::StatusChanged {
                child_uid: child.uid,
                username: child.username.clone(),
                access: status.access,
            });
        }

        Response::ok(ResponseData::PinUnlocked { grant })
    }

    fn handle_claim_owner(
        &self,
        peer: &PeerIdentity,
        display_name: Option<String>,
        tailscale_login: Option<String>,
        pin: Option<String>,
        enable_tailscale: bool,
        https_port: u16,
    ) -> Response {
        let existing = self.get_owner();
        let caller_ts = peer.username.strip_prefix("tailscale:").map(str::trim);
        if let Some(ref cur) = existing {
            let is_same_local = !peer.username.starts_with("tailscale:")
                && (peer.uid == 0 || cur.username.eq_ignore_ascii_case(&peer.username));
            let is_same_ts = caller_ts.is_some_and(|t| {
                cur.tailscale_login
                    .as_deref()
                    .is_some_and(|o| o.eq_ignore_ascii_case(t))
            });
            if !is_same_local && !is_same_ts {
                return Response::err(
                    ErrorCode::Forbidden,
                    format!(
                        "household owner is already claimed by '{}' ({})",
                        cur.display_name, cur.username
                    ),
                );
            }
        }

        if let Some(ref raw_pin) = pin
            && let Err(e) = hash_pin(raw_pin)
        {
            return Response::err(ErrorCode::BadRequest, e);
        }

        if enable_tailscale
            && let Err(e) = configure_tailscale_serve(
                &self.web_socket_path,
                https_port,
                false,
                self.dry_run,
            )
        {
            return Response::err(ErrorCode::BadRequest, e);
        }

        let ts_probe = probe_tailscale(&self.web_socket_path);
        let resolved_ts_login = tailscale_login
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| caller_ts.map(ToOwned::to_owned))
            .or_else(|| existing.as_ref().and_then(|o| o.tailscale_login.clone()))
            .or(ts_probe.login_name);

        let (owner_username, owner_uid) = if !peer.username.starts_with("tailscale:") {
            (peer.username.clone(), peer.uid)
        } else if let Some(ref cur) = existing {
            (cur.username.clone(), cur.uid)
        } else {
            let fallback_name = resolved_ts_login
                .as_deref()
                .and_then(|s| s.split('@').next())
                .filter(|s| !s.is_empty())
                .unwrap_or("guardian")
                .to_string();
            (fallback_name, peer.uid)
        };

        let resolved_display = display_name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| existing.as_ref().map(|o| o.display_name.clone()))
            .unwrap_or_else(|| {
                let mut chars = owner_username.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                    None => "Guardian".to_string(),
                }
            });

        let owner = OwnerRecord {
            username: owner_username.clone(),
            uid: owner_uid,
            display_name: resolved_display,
            tailscale_login: resolved_ts_login,
            claimed_at: existing
                .as_ref()
                .map(|o| o.claimed_at)
                .unwrap_or_else(Utc::now),
        };

        let raw_owner = match serde_json::to_string(&owner) {
            Ok(s) => s,
            Err(e) => return Response::err(ErrorCode::Internal, e.to_string()),
        };

        {
            let store = self.store.lock().expect("store lock");
            if let Err(e) = store.set_setting(SETTING_OWNER_RECORD, &raw_owner) {
                return db_err(e);
            }
            if let Some(ref raw_pin) = pin
                && let Ok(hashed) = hash_pin(raw_pin)
                && let Err(e) = store.set_setting(SETTING_PARENT_PIN_HASH, &hashed)
            {
                return db_err(e);
            }
            let _ = store.append_audit(
                AuditSeverity::Info,
                &peer.username,
                "owner_claimed",
                &format!(
                    "primary guardian '{}' (@{}, tailscale={})",
                    owner.display_name,
                    owner.username,
                    owner.tailscale_login.as_deref().unwrap_or("none")
                ),
            );
        }

        Response::ok(ResponseData::SetupStatus(Box::new(
            self.build_setup_status_for(Some(&peer.username)),
        )))
    }

    fn handle_add_child(
        &self,
        peer: &PeerIdentity,
        username: &str,
        explicit_uid: Option<u32>,
        display_name: Option<String>,
    ) -> Response {
        let username = username.trim();
        if username.is_empty() || username.len() > 64 || username == "root" {
            return Response::err(ErrorCode::BadRequest, "invalid child username");
        }
        if let Some(owner) = self.get_owner()
            && owner.username.eq_ignore_ascii_case(username)
        {
            return Response::err(
                ErrorCode::BadRequest,
                format!("cannot enroll the household owner '{username}' as a child account"),
            );
        }
        let uid = match explicit_uid.or_else(|| uid_for_username(username)) {
            Some(u) if u > 0 => u,
            _ => {
                return Response::err(
                    ErrorCode::NotFound,
                    format!(
                        "Linux user '{username}' not found (create the user account first or pass --uid for testing)"
                    ),
                );
            }
        };
        let display = display_name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| username.to_string());

        let store = self.store.lock().expect("store lock");
        match store.add_child(uid, username, &display) {
            Ok(child) => {
                let _ = store.append_audit(
                    AuditSeverity::Info,
                    &peer.username,
                    "child_added",
                    &format!("enrolled {username} (uid {uid})"),
                );
                info!(username = %child.username, uid = child.uid, "enrolled child");
                Response::ok(ResponseData::Child(child))
            }
            Err(e) => db_err(e),
        }
    }

    fn handle_remove_child(&self, peer: &PeerIdentity, username: &str) -> Response {
        let removed_ok = {
            let store = self.store.lock().expect("store lock");
            match store.remove_child(username) {
                Ok(()) => {
                    let _ = store.append_audit(
                        AuditSeverity::Info,
                        &peer.username,
                        "child_removed",
                        &format!("removed {username}"),
                    );
                    Ok(())
                }
                Err(e) => Err(e),
            }
        };
        match removed_ok {
            Ok(()) => {
                self.sync_remote_authorized_keys();
                Response::ok(ResponseData::Removed {
                    username: username.to_string(),
                })
            }
            Err(e) => db_err(e),
        }
    }

    fn handle_add_remote_key(
        &self,
        peer: &PeerIdentity,
        label: &str,
        public_key: &str,
    ) -> Response {
        let clean_label = match validate_guardian_label(label) {
            Ok(v) => v,
            Err(e) => return Response::err(ErrorCode::BadRequest, e),
        };
        let clean_key = match validate_ssh_public_key(public_key) {
            Ok(v) => v,
            Err(e) => return Response::err(ErrorCode::BadRequest, e),
        };
        let added = {
            let store = self.store.lock().expect("store lock");
            match store.add_remote_key(&clean_label, &clean_key) {
                Ok(key) => {
                    let _ = store.append_audit(
                        AuditSeverity::Info,
                        &peer.username,
                        "remote_key_added",
                        &format!("added Gliff guardian SSH key '{clean_label}'"),
                    );
                    Ok(key)
                }
                Err(e) => Err(e),
            }
        };
        match added {
            Ok(key) => {
                self.sync_remote_authorized_keys();
                Response::ok(ResponseData::RemoteKey(key))
            }
            Err(e) => db_err(e),
        }
    }

    fn handle_remove_remote_key(&self, peer: &PeerIdentity, key_id: &str) -> Response {
        let removed = {
            let store = self.store.lock().expect("store lock");
            match store.remove_remote_key(key_id.trim()) {
                Ok(label) => {
                    let _ = store.append_audit(
                        AuditSeverity::Info,
                        &peer.username,
                        "remote_key_removed",
                        &format!("removed Gliff guardian SSH key '{label}'"),
                    );
                    Ok(())
                }
                Err(e) => Err(e),
            }
        };
        match removed {
            Ok(()) => {
                self.sync_remote_authorized_keys();
                Response::ok(ResponseData::RemoteKeyRemoved {
                    key_id: key_id.trim().to_string(),
                })
            }
            Err(e) => db_err(e),
        }
    }

    fn handle_set_child_remote(
        &self,
        peer: &PeerIdentity,
        username: &str,
        enabled: bool,
    ) -> Response {
        let updated = {
            let store = self.store.lock().expect("store lock");
            let child = match require_child(&store, username) {
                Ok(c) => c,
                Err(resp) => return *resp,
            };
            match store.set_child_remote_enabled(child.uid, enabled) {
                Ok(()) => {
                    let _ = store.append_audit(
                        AuditSeverity::Info,
                        &peer.username,
                        if enabled {
                            "remote_enabled"
                        } else {
                            "remote_disabled"
                        },
                        &format!(
                            "{} Gliff screen assist for {}",
                            if enabled { "enabled" } else { "disabled" },
                            child.username
                        ),
                    );
                    Ok(child)
                }
                Err(e) => Err(e),
            }
        };
        match updated {
            Ok(child) => {
                if !enabled {
                    let prev = self
                        .remote_sessions
                        .lock()
                        .expect("remote sessions lock")
                        .remove(&child.uid);
                    if let Some(sess) = prev {
                        self.emit(Event::RemoteSessionChanged {
                            child_uid: child.uid,
                            username: child.username.clone(),
                            active: false,
                            guardian_name: sess.guardian_name,
                            peer: sess.peer,
                        });
                    }
                }
                self.sync_remote_authorized_keys();
                Response::ok(ResponseData::RemoteChildUpdated {
                    username: child.username,
                    enabled,
                })
            }
            Err(e) => db_err(e),
        }
    }

    fn handle_remote_session_start(
        &self,
        peer: &PeerIdentity,
        guardian_name: &str,
        remote_peer: Option<String>,
    ) -> Response {
        let clean_guardian = validate_guardian_label(guardian_name)
            .unwrap_or_else(|_| "Guardian".to_string());
        let clean_peer = remote_peer
            .map(|p| {
                p.trim()
                    .chars()
                    .filter(|c| !c.is_control() && !c.is_whitespace())
                    .take(64)
                    .collect::<String>()
            })
            .filter(|p| !p.is_empty());

        let child = {
            let store = self.store.lock().expect("store lock");
            let child = match store.get_child_by_uid(peer.uid) {
                Ok(Some(c)) => c,
                Ok(None) => {
                    return Response::err(
                        ErrorCode::Forbidden,
                        "caller is not an enrolled child account",
                    );
                }
                Err(e) => return db_err(e),
            };
            if !store.is_child_remote_enabled(child.uid).unwrap_or(false) {
                return Response::err(
                    ErrorCode::Forbidden,
                    "remote Gliff screen assist is not enabled for this account",
                );
            }
            let peer_note = clean_peer
                .as_deref()
                .map(|p| format!(" from {p}"))
                .unwrap_or_default();
            let _ = store.append_audit(
                AuditSeverity::Info,
                &clean_guardian,
                "remote_session_started",
                &format!(
                    "{clean_guardian} started Gliff screen assist for {}{peer_note}",
                    child.username
                ),
            );
            child
        };

        let session = ActiveRemoteSession {
            child_uid: child.uid,
            username: child.username.clone(),
            guardian_name: clean_guardian.clone(),
            peer: clean_peer.clone(),
            started_at: Utc::now(),
        };
        self.remote_sessions
            .lock()
            .expect("remote sessions lock")
            .insert(child.uid, session);

        self.emit(Event::RemoteSessionChanged {
            child_uid: child.uid,
            username: child.username,
            active: true,
            guardian_name: clean_guardian.clone(),
            peer: clean_peer,
        });

        Response::ok(ResponseData::RemoteSessionRecorded {
            active: true,
            guardian_name: clean_guardian,
        })
    }

    fn handle_remote_session_end(
        &self,
        peer: &PeerIdentity,
        guardian_name: &str,
        remote_peer: Option<String>,
    ) -> Response {
        let clean_guardian = validate_guardian_label(guardian_name)
            .unwrap_or_else(|_| "Guardian".to_string());
        let clean_peer = remote_peer
            .map(|p| {
                p.trim()
                    .chars()
                    .filter(|c| !c.is_control() && !c.is_whitespace())
                    .take(64)
                    .collect::<String>()
            })
            .filter(|p| !p.is_empty());

        let prev = self
            .remote_sessions
            .lock()
            .expect("remote sessions lock")
            .remove(&peer.uid);

        let child_username = {
            let store = self.store.lock().expect("store lock");
            let uname = store
                .get_child_by_uid(peer.uid)
                .ok()
                .flatten()
                .map(|c| c.username)
                .unwrap_or_else(|| peer.username.clone());
            let dur_note = prev
                .as_ref()
                .map(|s| {
                    let secs = (Utc::now() - s.started_at).num_seconds().max(0);
                    format!(" ({secs}s)")
                })
                .unwrap_or_default();
            let _ = store.append_audit(
                AuditSeverity::Info,
                &clean_guardian,
                "remote_session_ended",
                &format!(
                    "{clean_guardian} ended Gliff screen assist for {uname}{dur_note}"
                ),
            );
            uname
        };

        self.emit(Event::RemoteSessionChanged {
            child_uid: peer.uid,
            username: child_username,
            active: false,
            guardian_name: clean_guardian.clone(),
            peer: clean_peer,
        });

        Response::ok(ResponseData::RemoteSessionRecorded {
            active: false,
            guardian_name: clean_guardian,
        })
    }

    pub fn build_maint_overview(&self) -> MaintOverview {
        let now = Utc::now();
        let store = self.store.lock().expect("store lock");
        let sync_devices = store.list_sync_devices(now).unwrap_or_default();
        let online_map: HashMap<String, bool> = sync_devices
            .iter()
            .map(|d| (d.device_id.clone(), d.online))
            .collect();

        let existing_local = store
            .get_device_maint_status(&self.sync.device_id)
            .ok()
            .flatten();
        let local_active = store
            .list_running_maint_jobs_for_device(&self.sync.device_id)
            .ok()
            .and_then(|v| v.into_iter().next().map(|j| j.id));
        let local_status = probe_local_maint_status(
            &self.sync.device_id,
            &self.sync.device_name,
            existing_local.as_ref(),
            local_active,
        );
        let _ = store.upsert_device_maint_status(&local_status);

        let mut devices = vec![local_status];
        let mut seen = HashSet::new();
        seen.insert(self.sync.device_id.clone());

        for mut st in store.list_device_maint_statuses().unwrap_or_default() {
            if seen.contains(&st.device_id) {
                continue;
            }
            st.is_local = false;
            st.online = online_map.get(&st.device_id).copied().unwrap_or(false);
            seen.insert(st.device_id.clone());
            devices.push(st);
        }

        // Also include synced spoke devices that haven't reported maint capabilities yet.
        for sd in sync_devices {
            if seen.contains(&sd.device_id) {
                continue;
            }
            seen.insert(sd.device_id.clone());
            devices.push(vesper_common::protocol::DeviceMaintStatus {
                device_id: sd.device_id,
                device_name: sd.device_name,
                is_local: false,
                online: sd.online,
                distro: "linux".to_string(),
                is_omarchy: false,
                pkg_manager: "unknown".to_string(),
                has_flatpak: false,
                pending_system_updates: 0,
                pending_flatpak_updates: 0,
                pending_packages_sample: Vec::new(),
                reboot_required: false,
                last_checked_at: None,
                last_updated_at: None,
                active_job_id: None,
            });
        }

        let jobs = store.list_maint_jobs(30).unwrap_or_default();
        MaintOverview { devices, jobs }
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
                    return Response::err(
                        ErrorCode::BadRequest,
                        "package_name is required for install/remove actions",
                    );
                };
                match validate_package_name(src, raw_pkg) {
                    Ok(valid) => (Some(src), Some(valid)),
                    Err(e) => return Response::err(ErrorCode::BadRequest, e),
                }
            }
            MaintAction::CheckUpdates | MaintAction::SystemUpdate | MaintAction::Reboot => {
                (None, None)
            }
        };

        let requested_id = device_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let (target_id, target_name, is_local) = match requested_id {
            None => (
                self.sync.device_id.clone(),
                self.sync.device_name.clone(),
                true,
            ),
            Some(id) if id == self.sync.device_id || id == "local" => (
                self.sync.device_id.clone(),
                self.sync.device_name.clone(),
                true,
            ),
            Some(id) => {
                let store = self.store.lock().expect("store lock");
                let sync_match = store
                    .list_sync_devices(Utc::now())
                    .unwrap_or_default()
                    .into_iter()
                    .find(|d| d.device_id == id || d.device_name == id);
                let maint_match = store.get_device_maint_status(id).ok().flatten();
                if let Some(d) = sync_match {
                    (d.device_id, d.device_name, false)
                } else if let Some(m) = maint_match {
                    (m.device_id, m.device_name, false)
                } else {
                    return Response::err(
                        ErrorCode::NotFound,
                        format!("unknown target device '{id}'"),
                    );
                }
            }
        };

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
            summary: Some(if is_local {
                "Queued locally".to_string()
            } else {
                format!("Queued for {target_name} (runs on next spoke sync)")
            }),
            log_tail: String::new(),
            created_at: Utc::now(),
            started_at: None,
            finished_at: None,
        };

        {
            let store = self.store.lock().expect("store lock");
            if let Err(e) = store.create_maint_job(&job) {
                return db_err(e);
            }
            let _ = store.append_audit(
                AuditSeverity::Info,
                &peer.username,
                "maint_job_queued",
                &format!("{} on {}", describe_job_action(&job), job.device_name),
            );
        }

        self.emit(Event::MaintJobUpdated {
            job: Box::new(job.clone()),
        });

        if is_local {
            poll_local_maint_jobs(self);
            let store = self.store.lock().expect("store lock");
            if let Ok(Some(fresh)) = store.get_maint_job(&job.id) {
                return Response::ok(ResponseData::MaintJob(Box::new(fresh)));
            }
        }

        Response::ok(ResponseData::MaintJob(Box::new(job)))
    }

    fn handle_get_maint_job_log(&self, job_id: &str) -> Response {
        let store = self.store.lock().expect("store lock");
        match store.get_maint_job(job_id) {
            Ok(Some(mut job)) => {
                if job.device_id == self.sync.device_id {
                    let live = read_log_tail(&self.maint_dir, &job.id);
                    if !live.is_empty() {
                        job.log_tail = live;
                    }
                }
                Response::ok(ResponseData::MaintJob(Box::new(job)))
            }
            Ok(None) => Response::err(
                ErrorCode::NotFound,
                format!("maintenance job '{job_id}' not found"),
            ),
            Err(e) => db_err(e),
        }
    }

    fn handle_set_schedule(
        &self,
        peer: &PeerIdentity,
        username: &str,
        schedules: &[vesper_common::protocol::DaySchedule],
    ) -> Response {
        let store = self.store.lock().expect("store lock");
        let child = match require_child(&store, username) {
            Ok(c) => c,
            Err(resp) => return *resp,
        };
        if let Err(e) = store.set_schedules(child.uid, schedules) {
            return db_err(e);
        }
        let _ = store.append_audit(
            AuditSeverity::Info,
            &peer.username,
            "schedule_updated",
            &format!("updated {} schedule entries for {username}", schedules.len()),
        );
        if let Ok(status) = self.build_child_status(&store, &child, Local::now()) {
            self.emit(Event::StatusChanged {
                child_uid: child.uid,
                username: child.username.clone(),
                access: status.access,
            });
        }
        Response::ok(ResponseData::Schedules {
            username: child.username,
            schedules: schedules.to_vec(),
        })
    }

    fn handle_grant_time(
        &self,
        peer: &PeerIdentity,
        username: &str,
        kind: GrantKind,
        minutes: u32,
        target: Option<String>,
        reason: Option<String>,
    ) -> Response {
        if minutes == 0 || minutes > MAX_GRANT_MINUTES {
            return Response::err(
                ErrorCode::BadRequest,
                format!("minutes must be between 1 and {MAX_GRANT_MINUTES}"),
            );
        }
        if let Some(ref r) = reason
            && r.len() > MAX_TEXT_LEN
        {
            return Response::err(
                ErrorCode::BadRequest,
                format!("reason exceeds {MAX_TEXT_LEN} bytes"),
            );
        }
        let store = self.store.lock().expect("store lock");
        let child = match require_child(&store, username) {
            Ok(c) => c,
            Err(resp) => return *resp,
        };

        let now = Utc::now();
        let expires_at = match kind {
            GrantKind::ScreenTime => {
                end_of_local_day_utc(Local::now()).max(now + ChronoDuration::minutes(i64::from(minutes)))
            }
            GrantKind::DowntimeBypass | GrantKind::AppTime | GrantKind::AppUnlock => {
                now + ChronoDuration::minutes(i64::from(minutes))
            }
        };

        let grant = match store.add_grant(NewGrant {
            child_uid: child.uid,
            kind,
            delta_mins: minutes,
            target,
            granted_by: &peer.username,
            reason: reason.clone(),
            expires_at,
        }) {
            Ok(g) => g,
            Err(e) => return db_err(e),
        };

        let _ = store.append_audit(
            AuditSeverity::Info,
            &peer.username,
            "grant_added",
            &format!(
                "{:?} +{}m to {} ({})",
                kind,
                minutes,
                child.username,
                reason.as_deref().unwrap_or("no reason")
            ),
        );

        self.grace_deadlines
            .lock()
            .expect("grace lock")
            .remove(&child.uid);

        if let Ok(status) = self.build_child_status(&store, &child, Local::now()) {
            self.emit(Event::StatusChanged {
                child_uid: child.uid,
                username: child.username.clone(),
                access: status.access,
            });
        }
        Response::ok(ResponseData::Grant(grant))
    }

    fn handle_lock_child(
        &self,
        peer: &PeerIdentity,
        username: &str,
        minutes: Option<u32>,
    ) -> Response {
        let store = self.store.lock().expect("store lock");
        let child = match require_child(&store, username) {
            Ok(c) => c,
            Err(resp) => return *resp,
        };
        let lock_until = match minutes {
            Some(m) if m > 0 && m <= 7 * 24 * 60 => Utc::now() + ChronoDuration::minutes(i64::from(m)),
            Some(_) => {
                return Response::err(ErrorCode::BadRequest, "invalid lock duration");
            }
            None => Utc::now() + ChronoDuration::days(3650),
        };
        let updated = match store.set_manual_lock(child.uid, Some(lock_until)) {
            Ok(c) => c,
            Err(e) => return db_err(e),
        };
        let _ = store.append_audit(
            AuditSeverity::Info,
            &peer.username,
            "child_locked",
            &format!("locked {} until {}", updated.username, lock_until.to_rfc3339()),
        );
        if let Ok(status) = self.build_child_status(&store, &updated, Local::now()) {
            self.emit(Event::StatusChanged {
                child_uid: updated.uid,
                username: updated.username.clone(),
                access: status.access,
            });
        }
        Response::ok(ResponseData::Child(updated))
    }

    fn handle_unlock_child(&self, peer: &PeerIdentity, username: &str) -> Response {
        let store = self.store.lock().expect("store lock");
        let child = match require_child(&store, username) {
            Ok(c) => c,
            Err(resp) => return *resp,
        };
        let updated = match store.set_manual_lock(child.uid, None) {
            Ok(c) => c,
            Err(e) => return db_err(e),
        };
        let _ = store.append_audit(
            AuditSeverity::Info,
            &peer.username,
            "child_unlocked",
            &format!("cleared manual lock for {}", updated.username),
        );
        self.grace_deadlines
            .lock()
            .expect("grace lock")
            .remove(&updated.uid);
        if let Ok(status) = self.build_child_status(&store, &updated, Local::now()) {
            self.emit(Event::StatusChanged {
                child_uid: updated.uid,
                username: updated.username.clone(),
                access: status.access,
            });
        }
        Response::ok(ResponseData::Child(updated))
    }

    fn handle_resolve_request(
        &self,
        peer: &PeerIdentity,
        request_id: &str,
        approve: bool,
        override_mins: Option<u32>,
    ) -> Response {
        let store = self.store.lock().expect("store lock");
        let resolved = match store.resolve_request(request_id, approve, &peer.username) {
            Ok(r) => r,
            Err(e) => return db_err(e),
        };

        if approve {
            let mins = override_mins.unwrap_or(resolved.requested_mins).clamp(1, MAX_GRANT_MINUTES);
            let now = Utc::now();
            let (grant_kind, expires_at) = match resolved.kind {
                RequestKind::MoreTime => (
                    GrantKind::ScreenTime,
                    end_of_local_day_utc(Local::now()).max(now + ChronoDuration::minutes(i64::from(mins))),
                ),
                RequestKind::DowntimeBypass => (
                    GrantKind::DowntimeBypass,
                    now + ChronoDuration::minutes(i64::from(mins)),
                ),
                RequestKind::UnlockApp => (
                    GrantKind::AppUnlock,
                    now + ChronoDuration::minutes(i64::from(mins)),
                ),
            };
            let _ = store.add_grant(NewGrant {
                child_uid: resolved.child_uid,
                kind: grant_kind,
                delta_mins: mins,
                target: resolved.target.clone(),
                granted_by: &peer.username,
                reason: Some(format!("Approved request {}", resolved.id)),
                expires_at,
            });
            self.grace_deadlines
                .lock()
                .expect("grace lock")
                .remove(&resolved.child_uid);
        }

        let _ = store.append_audit(
            AuditSeverity::Info,
            &peer.username,
            if approve {
                "request_approved"
            } else {
                "request_denied"
            },
            &format!("request {} for {}", resolved.id, resolved.username),
        );

        self.emit(Event::RequestResolved {
            request: resolved.clone(),
        });

        if let Ok(Some(child)) = store.get_child_by_uid(resolved.child_uid)
            && let Ok(status) = self.build_child_status(&store, &child, Local::now())
        {
            self.emit(Event::StatusChanged {
                child_uid: child.uid,
                username: child.username,
                access: status.access,
            });
        }

        Response::ok(ResponseData::Request(resolved))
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
    ) -> Response {
        if label.len() > MAX_TEXT_LEN || match_value.len() > MAX_TEXT_LEN {
            return Response::err(ErrorCode::BadRequest, "app rule fields exceed length limit");
        }
        if let Some(m) = daily_limit_mins
            && m > MAX_GRANT_MINUTES
        {
            return Response::err(
                ErrorCode::BadRequest,
                format!("daily_limit_mins exceeds {MAX_GRANT_MINUTES}"),
            );
        }
        let store = self.store.lock().expect("store lock");
        let child = match require_child(&store, username) {
            Ok(c) => c,
            Err(resp) => return *resp,
        };
        match store.add_app_rule(NewAppRule {
            child_uid: child.uid,
            label,
            match_type,
            match_value,
            action,
            daily_limit_mins,
        }) {
            Ok(rule) => {
                let _ = store.append_audit(
                    AuditSeverity::Info,
                    &peer.username,
                    "app_rule_added",
                    &format!(
                        "{:?} {:?}:{} ({}) for {}",
                        rule.action, rule.match_type, rule.match_value, rule.label, child.username
                    ),
                );
                Response::ok(ResponseData::AppRule(rule))
            }
            Err(e) => db_err(e),
        }
    }

    fn handle_set_pin(&self, peer: &PeerIdentity, pin: &str) -> Response {
        let hash = match hash_pin(pin) {
            Ok(h) => h,
            Err(msg) => return Response::err(ErrorCode::BadRequest, msg),
        };
        let store = self.store.lock().expect("store lock");
        if let Err(e) = store.set_setting(SETTING_PARENT_PIN_HASH, &hash) {
            return db_err(e);
        }
        let _ = store.append_audit(
            AuditSeverity::Info,
            &peer.username,
            "parent_pin_updated",
            "updated Argon2id Parent PIN hash",
        );
        drop(store);
        self.clear_all_web_sessions();
        Response::ok(ResponseData::PinUpdated)
    }

    fn handle_set_lan_web(
        &self,
        peer: &PeerIdentity,
        enabled: bool,
        port_opt: Option<u16>,
    ) -> Response {
        let (_, cur_port) = self.tcp_web_binding();
        let next_port = port_opt.unwrap_or(cur_port);
        if next_port < 1024 && next_port != 80 {
            return Response::err(
                ErrorCode::BadRequest,
                "LAN port must be 80 or between 1024 and 65535",
            );
        }
        {
            let store = self.store.lock().expect("store lock");
            if enabled {
                let has_pin = store
                    .get_setting(SETTING_PARENT_PIN_HASH)
                    .ok()
                    .flatten()
                    .is_some_and(|v| !v.trim().is_empty());
                if !has_pin {
                    return Response::err(
                        ErrorCode::PinNotConfigured,
                        "Set a Parent PIN before enabling Home Wi-Fi (LAN) console access",
                    );
                }
            }
            if let Err(e) = store.set_setting(
                SETTING_WEB_LAN_ENABLED,
                if enabled { "true" } else { "false" },
            ) {
                return db_err(e);
            }
            if let Err(e) = store.set_setting(SETTING_WEB_LOCAL_PORT, &next_port.to_string()) {
                return db_err(e);
            }
            let _ = store.append_audit(
                AuditSeverity::Info,
                &peer.username,
                if enabled {
                    "web_lan_enabled"
                } else {
                    "web_lan_disabled"
                },
                &format!(
                    "{} Home Wi-Fi (LAN) web console on port {next_port}",
                    if enabled { "enabled" } else { "disabled" }
                ),
            );
        }
        self.tcp_web_reload.send_replace((enabled, next_port));
        Response::ok(ResponseData::SetupStatus(Box::new(
            self.build_setup_status_for(Some(&peer.username)),
        )))
    }

    fn handle_prepare_hub_pairing(&self, peer: &PeerIdentity) -> Response {
        if self.sync.role == SyncRole::Spoke {
            return Response::err(
                ErrorCode::BadRequest,
                "This machine is configured as a Spoke. Generate pairing commands on your Hub machine.",
            );
        }
        let token = if let Some(existing) = self.effective_sync_token() {
            existing
        } else {
            let fresh = generate_random_hex(24);
            let store = self.store.lock().expect("store lock");
            if let Err(e) = store.set_setting(SETTING_HUB_SYNC_TOKEN, &fresh) {
                return db_err(e);
            }
            fresh
        };
        {
            let store = self.store.lock().expect("store lock");
            if let Err(e) = store.set_setting(SETTING_HUB_ENABLED, "true") {
                return db_err(e);
            }
            let _ = store.append_audit(
                AuditSeverity::Info,
                &peer.username,
                "hub_pairing_prepared",
                "enabled Sync Hub mode and generated kid machine pairing command",
            );
        }
        let ts = probe_tailscale(&self.web_socket_path);
        let web = self.get_web_access_status();
        let lan_hub_url = if web.lan_enabled {
            web.lan_urls.first().cloned()
        } else {
            None
        };
        Response::ok(ResponseData::HubPairing {
            hub_url: ts.serve_url,
            lan_hub_url,
            sync_token: token,
        })
    }

    fn handle_remove_sync_device(&self, peer: &PeerIdentity, device_id: &str) -> Response {
        let clean = device_id.trim();
        if clean.is_empty() {
            return Response::err(ErrorCode::BadRequest, "device_id cannot be empty");
        }
        let store = self.store.lock().expect("store lock");
        match store.remove_sync_device(clean) {
            Ok(true) => {
                let _ = store.append_audit(
                    AuditSeverity::Info,
                    &peer.username,
                    "sync_device_removed",
                    &format!("removed synced spoke device '{clean}'"),
                );
                Response::ok(ResponseData::SyncDeviceRemoved {
                    device_id: clean.to_string(),
                })
            }
            Ok(false) => Response::err(
                ErrorCode::NotFound,
                format!("synced device '{clean}' not found"),
            ),
            Err(e) => db_err(e),
        }
    }

    fn handle_rotate_sync_token(&self, peer: &PeerIdentity) -> Response {
        if self.sync.role == SyncRole::Spoke {
            return Response::err(
                ErrorCode::BadRequest,
                "Cannot rotate Hub sync token on a Spoke machine.",
            );
        }
        if self.sync.sync_token.is_some() {
            return Response::err(
                ErrorCode::BadRequest,
                "Sync token is configured via --sync-token-file; rotate that file and restart vesperd.",
            );
        }
        let fresh = generate_random_hex(24);
        {
            let store = self.store.lock().expect("store lock");
            if let Err(e) = store.set_setting(SETTING_HUB_SYNC_TOKEN, &fresh) {
                return db_err(e);
            }
            if let Err(e) = store.set_setting(SETTING_HUB_ENABLED, "true") {
                return db_err(e);
            }
            let _ = store.append_audit(
                AuditSeverity::Warn,
                &peer.username,
                "hub_sync_token_rotated",
                "rotated Hub sync token (existing spokes must update /etc/vesper/sync.token)",
            );
        }
        let ts = probe_tailscale(&self.web_socket_path);
        let web = self.get_web_access_status();
        let lan_hub_url = if web.lan_enabled {
            web.lan_urls.first().cloned()
        } else {
            None
        };
        Response::ok(ResponseData::HubPairing {
            hub_url: ts.serve_url,
            lan_hub_url,
            sync_token: fresh,
        })
    }

    fn handle_lock_all_children(
        &self,
        peer: &PeerIdentity,
        minutes: Option<u32>,
        reason: Option<String>,
    ) -> Response {
        if let Some(m) = minutes
            && (m == 0 || m > MAX_GRANT_MINUTES)
        {
            return Response::err(
                ErrorCode::BadRequest,
                format!("minutes must be between 1 and {MAX_GRANT_MINUTES}"),
            );
        }
        let until = match minutes {
            Some(m) => Utc::now() + ChronoDuration::minutes(i64::from(m)),
            None => Utc::now() + ChronoDuration::days(3650),
        };
        let clean_reason = reason
            .map(|r| r.trim().to_string())
            .filter(|r| !r.is_empty());
        let (count, updates) = {
            let store = self.store.lock().expect("store lock");
            let kids = match store.list_children() {
                Ok(v) => v,
                Err(e) => return db_err(e),
            };
            let now_local = Local::now();
            let mut ups = Vec::new();
            for kid in &kids {
                if let Ok(updated) = store.set_manual_lock(kid.uid, Some(until))
                    && let Ok(st) = self.build_child_status(&store, &updated, now_local)
                {
                    ups.push((updated.uid, updated.username, st.access));
                }
            }
            let dur_desc = minutes
                .map(|m| format!("{m}m"))
                .unwrap_or_else(|| "until resumed".to_string());
            let reason_desc = clean_reason
                .as_deref()
                .map(|r| format!(" ({r})"))
                .unwrap_or_default();
            let _ = store.append_audit(
                AuditSeverity::Info,
                &peer.username,
                "family_paused",
                &format!("paused {} child account(s) for {dur_desc}{reason_desc}", ups.len()),
            );
            (ups.len(), ups)
        };
        for (uid, username, access) in updates {
            self.emit(Event::StatusChanged {
                child_uid: uid,
                username,
                access,
            });
        }
        Response::ok(ResponseData::FamilyLockUpdated {
            locked: true,
            count,
        })
    }

    fn handle_unlock_all_children(&self, peer: &PeerIdentity) -> Response {
        let (count, updates) = {
            let store = self.store.lock().expect("store lock");
            let kids = match store.list_children() {
                Ok(v) => v,
                Err(e) => return db_err(e),
            };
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
            let _ = store.append_audit(
                AuditSeverity::Info,
                &peer.username,
                "family_resumed",
                &format!("resumed {} locked child account(s)", ups.len()),
            );
            (ups.len(), ups)
        };
        for (uid, username, access) in updates {
            self.emit(Event::StatusChanged {
                child_uid: uid,
                username,
                access,
            });
        }
        Response::ok(ResponseData::FamilyLockUpdated {
            locked: false,
            count,
        })
    }

    fn handle_set_focus_mode(
        &self,
        peer: &PeerIdentity,
        username: &str,
        minutes: Option<u32>,
        pause_budget: bool,
        reason: Option<String>,
    ) -> Response {
        if let Some(m) = minutes
            && (m == 0 || m > MAX_GRANT_MINUTES)
        {
            return Response::err(
                ErrorCode::BadRequest,
                format!("focus minutes must be between 1 and {MAX_GRANT_MINUTES}"),
            );
        }
        let clean_reason = reason
            .map(|r| r.trim().to_string())
            .filter(|r| !r.is_empty());
        if let Some(ref r) = clean_reason
            && r.len() > MAX_TEXT_LEN
        {
            return Response::err(ErrorCode::BadRequest, "reason is too long");
        }
        let until = minutes.map(|m| Utc::now() + ChronoDuration::minutes(i64::from(m)));
        let (child_uid, child_username, focus, access) = {
            let store = self.store.lock().expect("store lock");
            let child = match require_child(&store, username) {
                Ok(c) => c,
                Err(resp) => return *resp,
            };
            let focus = match store.set_child_focus(
                child.uid,
                until,
                pause_budget && until.is_some(),
                clean_reason.as_deref(),
            ) {
                Ok(f) => f,
                Err(e) => return db_err(e),
            };
            let desc = if let Some(m) = minutes {
                format!(
                    "enabled Focus Mode for {} ({m}m, pause_budget={}{})",
                    child.username,
                    pause_budget,
                    clean_reason
                        .as_deref()
                        .map(|r| format!(", reason={r}"))
                        .unwrap_or_default()
                )
            } else {
                format!("ended Focus Mode for {}", child.username)
            };
            let _ = store.append_audit(AuditSeverity::Info, &peer.username, "focus_mode_updated", &desc);
            let access = self
                .build_child_status(&store, &child, Local::now())
                .map(|s| s.access)
                .ok();
            (child.uid, child.username, focus, access)
        };
        if let Some(acc) = access {
            self.emit(Event::StatusChanged {
                child_uid,
                username: child_username.clone(),
                access: acc,
            });
        }
        Response::ok(ResponseData::FocusModeUpdated {
            username: child_username,
            focus,
        })
    }

    fn handle_add_co_guardian(&self, peer: &PeerIdentity, raw_login: &str) -> Response {
        let login = raw_login.trim().to_ascii_lowercase();
        if login.is_empty()
            || login.len() > 128
            || login.chars().any(|c| c.is_whitespace() || c.is_control())
            || !login.contains('@')
        {
            return Response::err(
                ErrorCode::BadRequest,
                "invalid Tailscale login (expected an email-style Tailscale login like parent2@example.com)",
            );
        }
        let mut list = self.get_co_guardians();
        if !list.iter().any(|existing| existing.eq_ignore_ascii_case(&login)) {
            list.push(login.clone());
            list.sort();
        }
        let raw = match serde_json::to_string(&list) {
            Ok(s) => s,
            Err(e) => return Response::err(ErrorCode::Internal, e.to_string()),
        };
        {
            let store = self.store.lock().expect("store lock");
            if let Err(e) = store.set_setting(SETTING_CO_GUARDIANS, &raw) {
                return db_err(e);
            }
            let _ = store.append_audit(
                AuditSeverity::Info,
                &peer.username,
                "co_guardian_added",
                &format!("added Co-Guardian Tailscale login '{login}'"),
            );
        }
        Response::ok(ResponseData::CoGuardiansUpdated { co_guardians: list })
    }

    fn handle_remove_co_guardian(&self, peer: &PeerIdentity, raw_login: &str) -> Response {
        let target = raw_login.trim().to_ascii_lowercase();
        let mut list = self.get_co_guardians();
        let before = list.len();
        list.retain(|existing| !existing.eq_ignore_ascii_case(&target));
        if list.len() == before {
            return Response::err(
                ErrorCode::NotFound,
                format!("Co-Guardian '{target}' not found"),
            );
        }
        let raw = match serde_json::to_string(&list) {
            Ok(s) => s,
            Err(e) => return Response::err(ErrorCode::Internal, e.to_string()),
        };
        {
            let store = self.store.lock().expect("store lock");
            if let Err(e) = store.set_setting(SETTING_CO_GUARDIANS, &raw) {
                return db_err(e);
            }
            let _ = store.append_audit(
                AuditSeverity::Info,
                &peer.username,
                "co_guardian_removed",
                &format!("removed Co-Guardian Tailscale login '{target}'"),
            );
        }
        Response::ok(ResponseData::CoGuardiansUpdated { co_guardians: list })
    }

    fn handle_set_reward_presets(
        &self,
        peer: &PeerIdentity,
        presets: Vec<RewardPreset>,
    ) -> Response {
        if presets.is_empty() || presets.len() > 8 {
            return Response::err(
                ErrorCode::BadRequest,
                "provide between 1 and 8 reward presets",
            );
        }
        let mut cleaned = Vec::with_capacity(presets.len());
        for p in presets {
            let label = p.label.trim().to_string();
            if label.is_empty() || label.len() > 32 || label.chars().any(char::is_control) {
                return Response::err(
                    ErrorCode::BadRequest,
                    "each reward preset label must be 1..=32 safe characters",
                );
            }
            if p.minutes == 0 || p.minutes > MAX_GRANT_MINUTES {
                return Response::err(
                    ErrorCode::BadRequest,
                    format!("each reward preset must grant 1..={MAX_GRANT_MINUTES} minutes"),
                );
            }
            cleaned.push(RewardPreset {
                label,
                minutes: p.minutes,
            });
        }
        let raw = match serde_json::to_string(&cleaned) {
            Ok(s) => s,
            Err(e) => return Response::err(ErrorCode::Internal, e.to_string()),
        };
        {
            let store = self.store.lock().expect("store lock");
            if let Err(e) = store.set_setting(SETTING_REWARD_PRESETS, &raw) {
                return db_err(e);
            }
            let _ = store.append_audit(
                AuditSeverity::Info,
                &peer.username,
                "reward_presets_updated",
                &format!("updated {} quick-grant reward preset(s)", cleaned.len()),
            );
        }
        Response::ok(ResponseData::RewardPresetsUpdated { presets: cleaned })
    }

    fn handle_set_holiday_today(
        &self,
        peer: &PeerIdentity,
        username: Option<&str>,
        enabled: bool,
    ) -> Response {
        let now_local = Local::now();
        let today_s = now_local.date_naive().format("%Y-%m-%d").to_string();
        let val = if enabled { Some(today_s.as_str()) } else { None };
        let (count, updates) = {
            let store = self.store.lock().expect("store lock");
            let targets = match username {
                Some(u) => match require_child(&store, u) {
                    Ok(c) => vec![c],
                    Err(resp) => return *resp,
                },
                None => match store.list_children() {
                    Ok(list) => list,
                    Err(e) => return db_err(e),
                },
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
                &format!(
                    "{} 'No School Today' weekend schedule for {} child account(s)",
                    if enabled { "enabled" } else { "cleared" },
                    ups.len()
                ),
            );
            (ups.len(), ups)
        };
        for (uid, uname, access) in updates {
            self.emit(Event::StatusChanged {
                child_uid: uid,
                username: uname,
                access,
            });
        }
        Response::ok(ResponseData::HolidayUpdated { enabled, count })
    }

    fn handle_export_config(&self, peer: &PeerIdentity) -> Response {
        let co_guardians = self.get_co_guardians();
        let reward_presets = self.get_reward_presets();
        let entries = {
            let store = self.store.lock().expect("store lock");
            let kids = match store.list_children() {
                Ok(v) => v,
                Err(e) => return db_err(e),
            };
            let mut out = Vec::with_capacity(kids.len());
            for kid in kids {
                out.push(ChildBackupEntry {
                    username: kid.username,
                    display_name: kid.display_name,
                    enabled: kid.enabled,
                    schedules: store.get_schedules(kid.uid).unwrap_or_default(),
                    app_rules: store.list_app_rules(kid.uid).unwrap_or_default(),
                    web_policy: store.get_web_policy(kid.uid).unwrap_or_default(),
                    remote_enabled: store.is_child_remote_enabled(kid.uid).unwrap_or(false),
                });
            }
            let _ = store.append_audit(
                AuditSeverity::Info,
                &peer.username,
                "config_exported",
                &format!("exported household config backup ({} children)", out.len()),
            );
            out
        };
        Response::ok(ResponseData::ConfigExport(Box::new(ConfigBackup {
            version: env!("CARGO_PKG_VERSION").to_string(),
            exported_at: Utc::now(),
            co_guardians,
            reward_presets,
            children: entries,
        })))
    }

    fn handle_import_config(&self, peer: &PeerIdentity, backup: ConfigBackup) -> Response {
        // Validate all web policies & reward presets up front before mutating state.
        for c in &backup.children {
            if let Err(msg) = validate_web_policy(&c.web_policy) {
                return Response::err(
                    ErrorCode::BadRequest,
                    format!("invalid web policy for '{}': {msg}", c.username),
                );
            }
        }
        if !backup.reward_presets.is_empty() {
            match self.handle_set_reward_presets(peer, backup.reward_presets.clone()) {
                Response::Ok { .. } => {}
                err => return err,
            }
        }
        for cg in &backup.co_guardians {
            let _ = self.handle_add_co_guardian(peer, cg);
        }

        let mut children_updated = 0usize;
        let mut children_skipped = 0usize;
        {
            let store = self.store.lock().expect("store lock");
            for entry in &backup.children {
                let existing = store.get_child_by_username(&entry.username).ok().flatten();
                let child = match existing {
                    Some(c) => c,
                    None => {
                        if let Some(uid) = uid_for_username(&entry.username)
                            && let Ok(added) =
                                store.add_child(uid, &entry.username, &entry.display_name)
                        {
                            added
                        } else {
                            children_skipped += 1;
                            continue;
                        }
                    }
                };
                if !entry.schedules.is_empty() {
                    let _ = store.set_schedules(child.uid, &entry.schedules);
                }
                let _ = store.apply_synced_child_fields(
                    child.uid,
                    &entry.display_name,
                    entry.enabled,
                    child.manual_lock_until,
                    &entry.app_rules,
                    &store.active_grants(child.uid, Utc::now()).unwrap_or_default(),
                );
                let _ = store.set_web_policy(child.uid, &entry.web_policy);
                let _ = store.set_child_remote_enabled(child.uid, entry.remote_enabled);
                children_updated += 1;
            }
            let _ = store.append_audit(
                AuditSeverity::Info,
                &peer.username,
                "config_imported",
                &format!(
                    "imported household config backup ({children_updated} updated, {children_skipped} skipped)"
                ),
            );
        }
        self.sync_web_policies();
        self.sync_remote_authorized_keys();
        Response::ok(ResponseData::ConfigImported {
            children_updated,
            children_skipped,
        })
    }

    fn handle_join_hub_manual(&self, raw_url: &str) -> Response {
        if !self.is_unclaimed_for_pairing() {
            return Response::err(
                ErrorCode::Conflict,
                "This machine is already claimed or paired.",
            );
        }
        let clean = raw_url.trim().trim_end_matches('/');
        if !(clean.starts_with("https://") || clean.starts_with("http://"))
            || clean.len() > 256
            || clean.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Response::err(
                ErrorCode::BadRequest,
                "invalid Hub URL (expected http(s)://<hub-host>:<port>)",
            );
        }
        {
            let mut guard = self.local_pair.lock().expect("local pair lock");
            if !guard.is_active() {
                let prev = guard.manual_hub_urls.clone();
                *guard = LocalPairSession::fresh();
                guard.manual_hub_urls = prev;
            }
            if !guard.manual_hub_urls.iter().any(|u| u == clean) {
                guard.manual_hub_urls.push(clean.to_string());
            }
        }
        self.wake_pair_loop();
        Response::ok(ResponseData::PairCode(self.get_pair_code_info(false)))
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
            return Response::err(
                ErrorCode::BadRequest,
                "This machine is a Spoke. Approve kid computers from your Hub.",
            );
        }

        // Ensure Hub mode & sync token exist automatically!
        let sync_token = if let Some(existing) = self.effective_sync_token() {
            existing
        } else {
            let fresh = generate_random_hex(24);
            let store = self.store.lock().expect("store lock");
            if let Err(e) = store.set_setting(SETTING_HUB_SYNC_TOKEN, &fresh) {
                return db_err(e);
            }
            fresh
        };
        {
            let store = self.store.lock().expect("store lock");
            if let Err(e) = store.set_setting(SETTING_HUB_ENABLED, "true") {
                return db_err(e);
            }
        }

        let ts = probe_tailscale(&self.web_socket_path);
        let web = self.get_web_access_status();
        let lan_url = if web.lan_enabled {
            web.lan_urls.first().cloned()
        } else {
            None
        };

        // Pick the best reachable Hub URL matching the device's transport (or caller preference).
        let (default_name, dev_transport) = {
            let mut reg = self.hub_pairing.lock().expect("hub pairing lock");
            let found = reg
                .list_unclaimed()
                .into_iter()
                .find(|d| d.device_id == device_id.trim());
            match found {
                Some(d) => (d.hostname, d.transport),
                None => (device_id.trim().to_string(), "lan".to_string()),
            }
        };

        let hub_url = if prefer_lan || dev_transport == "lan" {
            lan_url.or(ts.serve_url)
        } else {
            ts.serve_url.or(lan_url)
        };
        let Some(hub_url) = hub_url else {
            return Response::err(
                ErrorCode::BadRequest,
                "Enable Home Wi-Fi (LAN) or Tailscale Serve on this Hub before pairing kid computers.",
            );
        };

        let final_name = device_name
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 64)
            .unwrap_or(&default_name)
            .to_string();

        // Also ensure any selected kids exist on the Hub so policies sync immediately.
        let clean_kids: Vec<String> = kids
            .into_iter()
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty() && k.len() <= 32)
            .collect();

        let payload = PairingGrantPayload {
            hub_url: hub_url.clone(),
            sync_token,
            device_name: final_name.clone(),
            kids: clean_kids.clone(),
        };

        let approve_res = {
            let mut reg = self.hub_pairing.lock().expect("hub pairing lock");
            reg.approve(device_id, code, payload)
        };

        match approve_res {
            Ok((approved_name, remaining_unclaimed)) => {
                {
                    let store = self.store.lock().expect("store lock");
                    let _ = store.append_audit(
                        AuditSeverity::Info,
                        &peer.username,
                        "spoke_pairing_approved",
                        &format!(
                            "approved unclaimed computer '{approved_name}' ({device_id}) via 6-digit pair code (kids: {:?})",
                            clean_kids
                        ),
                    );
                }
                self.emit(Event::UnclaimedDevicesChanged {
                    count: remaining_unclaimed,
                });
                Response::ok(ResponseData::PairingApproved {
                    device_id: device_id.trim().to_string(),
                    device_name: approved_name,
                })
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
        let live_sessions = provider.list_sessions();

        let mut by_uid: HashMap<u32, SessionInfo> = HashMap::new();
        for s in live_sessions {
            by_uid
                .entry(s.uid)
                .and_modify(|existing| {
                    // Prefer an active, unlocked graphical session if the user has multiple.
                    if (s.active && !s.locked) && (!existing.active || existing.locked) {
                        *existing = s.clone();
                    }
                })
                .or_insert(s);
        }

        let children = {
            let store = self.store.lock().expect("store lock");
            match store.list_children() {
                Ok(list) => list,
                Err(e) => {
                    warn!("failed to list children on tick: {e}");
                    return;
                }
            }
        };

        let today = now_local.date_naive();
        let now_utc: DateTime<Utc> = now_local.to_utc();
        let now_mono = Instant::now();

        for child in &children {
            let maybe_session = by_uid.get(&child.uid);
            let snapshot = match maybe_session {
                Some(s) => SessionSnapshot {
                    online: true,
                    locked: s.locked,
                    idle: s.idle,
                },
                None => SessionSnapshot::default(),
            };
            self.sessions
                .lock()
                .expect("sessions lock")
                .insert(child.uid, snapshot.clone());

            let (schedules, active_secs, grants, holiday_today) = {
                let store = self.store.lock().expect("store lock");
                let focus = store.get_child_focus(child.uid, now_utc).unwrap_or_default();
                if delta_secs > 0
                    && let Some(s) = maybe_session
                    && s.active
                    && !s.locked
                {
                    let (act, idl) = if s.idle || (focus.active && focus.pause_budget) {
                        (0, delta_secs)
                    } else {
                        (delta_secs, 0)
                    };
                    if let Err(e) = store.record_usage(child.uid, today, act, idl) {
                        warn!("failed to record usage for {}: {e}", child.username);
                    }
                }
                let schedules = store.get_schedules(child.uid).unwrap_or_default();
                let local_active = store.active_secs_on_date(child.uid, today).unwrap_or(0);
                let remote_active = store
                    .other_devices_active_secs(&child.username, &self.sync.device_id, today)
                    .unwrap_or(0);
                let active_secs = local_active.saturating_add(remote_active);
                let grants = store.active_grants(child.uid, now_utc).unwrap_or_default();
                let today_s = today.format("%Y-%m-%d").to_string();
                let holiday_today = store
                    .get_child_holiday_date(child.uid)
                    .ok()
                    .flatten()
                    .as_deref()
                    == Some(today_s.as_str());
                (schedules, active_secs, grants, holiday_today)
            };

            let decision = evaluate_access_with_holiday(
                child,
                &schedules,
                active_secs,
                &grants,
                now_local.clone(),
                holiday_today,
            );

            // Emit warning transitions once per threshold crossing.
            if decision.allowed {
                self.grace_deadlines
                    .lock()
                    .expect("grace lock")
                    .remove(&child.uid);

                let mut last_warn = self.last_warnings.lock().expect("warn lock");
                let prev = last_warn
                    .get(&child.uid)
                    .copied()
                    .unwrap_or(WarningLevel::None);
                if decision.warning_level != prev {
                    last_warn.insert(child.uid, decision.warning_level);
                    if decision.warning_level != WarningLevel::None {
                        let rem = decision.remaining_secs.unwrap_or(0);
                        let mins = rem.div_ceil(60);
                        self.emit(Event::Warning {
                            child_uid: child.uid,
                            username: child.username.clone(),
                            level: decision.warning_level,
                            remaining_secs: rem,
                            message: format!("{mins} minute(s) of screen time remaining."),
                        });
                    }
                }
            } else if let Some(s) = maybe_session
                && s.active
                && !s.locked
            {
                let reason = decision
                    .lock_reason
                    .clone()
                    .unwrap_or(vesper_common::protocol::LockReason::DailyLimitReached);
                let mut deadlines = self.grace_deadlines.lock().expect("grace lock");
                match deadlines.get(&child.uid).copied() {
                    None => {
                        let deadline = now_mono + Duration::from_secs(self.grace_secs);
                        deadlines.insert(child.uid, deadline);
                        let msg = reason.user_message(decision.next_allowed.as_deref());
                        self.emit(Event::LockOverlay {
                            child_uid: child.uid,
                            username: child.username.clone(),
                            reason,
                            grace_secs: self.grace_secs,
                            message: msg,
                        });
                        if self.grace_secs == 0
                            && let Err(e) = provider.lock_session(&s.id)
                        {
                            warn!("failed to lock session {}: {e}", s.id);
                        }
                    }
                    Some(deadline) if now_mono >= deadline => {
                        info!(
                            user = %child.username,
                            session = %s.id,
                            "grace period elapsed; enforcing session lock"
                        );
                        if let Err(e) = provider.lock_session(&s.id) {
                            warn!("failed to lock session {}: {e}", s.id);
                        } else {
                            deadlines.remove(&child.uid);
                        }
                    }
                    Some(_) => {}
                }
            }
        }

        self.tick_apps(&children, &by_uid, proc_provider, delta_secs, today, now_utc, now_mono);
    }

    #[allow(clippy::too_many_arguments)]
    fn tick_apps(
        &self,
        children: &[ChildRecord],
        sessions_by_uid: &HashMap<u32, SessionInfo>,
        proc_provider: &dyn ProcessProvider,
        delta_secs: u64,
        today: chrono::NaiveDate,
        now_utc: DateTime<Utc>,
        now_mono: Instant,
    ) {
        if children.is_empty() {
            return;
        }
        let child_by_uid: HashMap<u32, &ChildRecord> =
            children.iter().map(|c| (c.uid, c)).collect();
        let uids: Vec<u32> = children.iter().map(|c| c.uid).collect();
        let running = proc_provider.list_user_apps(&uids);

        let live_pids: HashSet<u32> = running.iter().map(|a| a.pid).collect();
        self.term_sent_at
            .lock()
            .expect("term lock")
            .retain(|pid, _| live_pids.contains(pid));

        // Group running PIDs by (uid, app_key) so multi-process apps only count 1x per tick.
        let mut grouped: HashMap<(u32, String), Vec<RunningApp>> = HashMap::new();
        for app in running {
            grouped
                .entry((app.uid, app.app_key.clone()))
                .or_default()
                .push(app);
        }

        for ((uid, app_key), instances) in grouped {
            let Some(child) = child_by_uid.get(&uid) else {
                continue;
            };
            let rep = &instances[0];
            let session_active = sessions_by_uid
                .get(&uid)
                .map(|s| s.active && !s.locked && !s.idle)
                .unwrap_or(false);

            let (rules, grants, used_before, focus) = {
                let store = self.store.lock().expect("store lock");
                let rules = store.list_app_rules(uid).unwrap_or_default();
                let grants = store.active_grants(uid, now_utc).unwrap_or_default();
                let used = store
                    .app_active_secs_on_date(uid, today, &app_key)
                    .unwrap_or(0);
                let focus = store.get_child_focus(uid, now_utc).unwrap_or_default();
                (rules, grants, used, focus)
            };

            let matched_rule = find_matching_rule(&rules, rep);
            let display_label = matched_rule
                .map(|r| r.label.as_str())
                .unwrap_or(rep.app_label.as_str());

            let focus_blocks_app = focus.active
                && matches!(rep.category.as_deref(), Some("games" | "chat"))
                && !matches!(matched_rule.map(|r| r.action), Some(AppAction::Allow));

            let decision_before = if focus_blocks_app {
                Some(AppDecision {
                    allowed: false,
                    remaining_secs: Some(0),
                    warning_level: WarningLevel::None,
                    reason: Some(
                        focus
                            .reason
                            .as_deref()
                            .map(|r| format!("Blocked during Focus Mode ({r})."))
                            .unwrap_or_else(|| "Blocked during Homework / Focus Mode.".to_string()),
                    ),
                })
            } else {
                matched_rule.map(|r| evaluate_app_rule(r, &app_key, used_before, &grants, now_utc))
            };

            let should_count_usage = delta_secs > 0
                && session_active
                && decision_before.as_ref().map(|d| d.allowed).unwrap_or(true);

            let used_after = if should_count_usage {
                let store = self.store.lock().expect("store lock");
                if let Err(e) = store.record_app_usage(
                    uid,
                    today,
                    &app_key,
                    display_label,
                    rep.category.as_deref(),
                    delta_secs,
                ) {
                    warn!("failed to record app usage for {}: {e}", app_key);
                }
                used_before.saturating_add(delta_secs)
            } else {
                used_before
            };

            let decision = if focus_blocks_app {
                decision_before.expect("focus decision")
            } else {
                let Some(rule) = matched_rule else {
                    continue;
                };
                evaluate_app_rule(rule, &app_key, used_after, &grants, now_utc)
            };

            if decision.allowed {
                if matches!(
                    decision.warning_level,
                    WarningLevel::FiveMin | WarningLevel::OneMin
                ) {
                    let key = (uid, app_key.clone());
                    let mut warn_map = self.last_app_warnings.lock().expect("app warn lock");
                    let prev = warn_map.get(&key).copied().unwrap_or(WarningLevel::None);
                    if decision.warning_level != prev {
                        warn_map.insert(key, decision.warning_level);
                        let rem = decision.remaining_secs.unwrap_or(0);
                        let mins = rem.div_ceil(60);
                        self.emit(Event::AppWarning {
                            child_uid: uid,
                            username: child.username.clone(),
                            app_key: app_key.clone(),
                            app_label: display_label.to_string(),
                            level: decision.warning_level,
                            remaining_secs: rem,
                            message: format!(
                                "{mins} minute(s) left for {display_label}."
                            ),
                        });
                    }
                }
                continue;
            }

            // App is blocked or hit its daily limit: SIGTERM -> grace -> SIGKILL.
            let mut newly_signaled = false;
            {
                let mut term_map = self.term_sent_at.lock().expect("term lock");
                for inst in &instances {
                    match term_map.get(&inst.pid).copied() {
                        None => {
                            newly_signaled = true;
                            if let Err(e) = proc_provider.terminate_pid(inst.pid, false) {
                                warn!("SIGTERM pid {} failed: {e}", inst.pid);
                            }
                            term_map.insert(inst.pid, now_mono);
                        }
                        Some(sent_at)
                            if now_mono.saturating_duration_since(sent_at)
                                >= Duration::from_secs(self.app_kill_grace_secs) =>
                        {
                            info!(
                                pid = inst.pid,
                                app = %app_key,
                                "app survived SIGTERM grace; sending SIGKILL"
                            );
                            if let Err(e) = proc_provider.terminate_pid(inst.pid, true) {
                                warn!("SIGKILL pid {} failed: {e}", inst.pid);
                            }
                            term_map.remove(&inst.pid);
                        }
                        Some(_) => {}
                    }
                }
            }

            if newly_signaled {
                let reason = decision
                    .reason
                    .unwrap_or_else(|| format!("{display_label} is not allowed right now."));
                {
                    let store = self.store.lock().expect("store lock");
                    let _ = store.record_app_blocked(
                        uid,
                        today,
                        &app_key,
                        display_label,
                        rep.category.as_deref(),
                    );
                    let _ = store.append_audit(
                        AuditSeverity::Info,
                        &child.username,
                        "app_blocked",
                        &format!("{app_key} ({display_label}): {reason}"),
                    );
                }
                self.emit(Event::AppBlocked {
                    child_uid: uid,
                    username: child.username.clone(),
                    app_key: app_key.clone(),
                    app_label: display_label.to_string(),
                    reason: reason.clone(),
                    message: reason,
                });
            }
        }
    }
}

fn require_child(store: &Store, username: &str) -> Result<ChildRecord, Box<Response>> {
    match store.get_child_by_username(username) {
        Ok(Some(c)) => Ok(c),
        Ok(None) => Err(Box::new(Response::err(
            ErrorCode::NotFound,
            format!("child '{username}' is not enrolled"),
        ))),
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

fn end_of_local_day_utc(now_local: DateTime<Local>) -> DateTime<Utc> {
    let tomorrow = now_local.date_naive() + ChronoDuration::days(1);
    tomorrow
        .and_hms_opt(0, 0, 0)
        .and_then(|ndt| Local.from_local_datetime(&ndt).earliest())
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|| Utc::now() + ChronoDuration::hours(12))
}

fn generate_random_hex(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    OsRng.fill_bytes(&mut buf);
    let mut out = String::with_capacity(num_bytes * 2);
    for b in buf {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn probe_lan_ipv4_addrs() -> Vec<String> {
    let Ok(output) = std::process::Command::new("ip")
        .args(["-4", "-o", "addr", "show", "scope", "global"])
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut out = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 {
            continue;
        }
        let iface = cols[1];
        if iface == "lo"
            || iface.starts_with("tailscale")
            || iface.starts_with("docker")
            || iface.starts_with("virbr")
            || iface.starts_with("br-")
            || iface.starts_with("veth")
        {
            continue;
        }
        let ip = cols[3].split('/').next().unwrap_or("");
        if let Ok(addr) = ip.parse::<std::net::Ipv4Addr>() {
            let octets = addr.octets();
            let is_rfc1918 = octets[0] == 10
                || (octets[0] == 192 && octets[1] == 168)
                || (octets[0] == 172 && (16..=31).contains(&octets[1]));
            if is_rfc1918 && !out.iter().any(|x| x == ip) {
                out.push(ip.to_string());
            }
        }
    }
    out
}

fn probe_ufw_active() -> bool {
    std::fs::read_to_string("/etc/ufw/ufw.conf")
        .ok()
        .is_some_and(|s| {
            s.lines()
                .any(|l| l.trim().eq_ignore_ascii_case("ENABLED=yes"))
        })
}
