use chrono::{DateTime, Duration as ChronoDuration, Local, NaiveDate, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;
use uuid::Uuid;

use crate::crypto::{
    compute_commitment, format_pair_code, generate_pair_code_digits, generate_random_hex,
    open_pairing_grant, verify_pin,
};
use crate::db::{NewGrant, Store};
use crate::policy::{
    fun_time_rule,
    active_focus_window, clamp_tick_delta, effective_window_remaining_secs,
    evaluate_access_with_holiday, evaluate_app_rule_at, evaluate_request_eligibility,
    grant_target_matches_app, window_end_utc,
};
use crate::protocol::{
    AccessDecision, AppAction, AppMatchType, AppRule, AuditSeverity, BankRedemption,
    CandidateAccount, ChildAppSyncUsage, ChildPolicyBundle, ChildRecord, ChildSyncUsage, DeviceMaintStatus,
    DevicePlatform, FUN_TIME, FUN_TIME_KEY, Grant, GrantKind, InstalledApp, PairAnnounceBody, PairLocalDecisionBody,
    PairPollResponse, RequestBlockReason, RequestEligibility, RequestKind, SpokePinUnlock,
    SyncHeartbeatRequest, SyncHeartbeatResponse, SyncedRequestResolution, TimeRequest, TrustedHub,
    WarningLevel, WebFilterPolicy, WebRuleAction,
};
use crate::{MAX_GRANT_MINUTES, MAX_TEXT_LEN};

const MOBILE_UID_BASE: u32 = 900_000;
const SETTING_DEVICE_ID: &str = "mobile_device_id";
const SETTING_DEVICE_NAME: &str = "mobile_device_name";
const SETTING_PLATFORM: &str = "mobile_platform";
const SETTING_APP_VERSION: &str = "mobile_app_version";
const SETTING_HUB_URL: &str = "mobile_hub_url";
const SETTING_TRUSTED_HUB: &str = "mobile_trusted_hub";
const SETTING_SYNC_TOKEN: &str = "mobile_sync_token";
const SETTING_BOUND_USERNAME: &str = "mobile_bound_username";
const SETTING_PARENT_PIN_HASH: &str = "parent_pin_hash";
const SETTING_LAST_SYNC_AT: &str = "mobile_last_sync_at";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MobileInstalledApp {
    pub package_id: String,
    pub label: String,
    pub category: Option<String>,
    #[serde(default)]
    pub is_browser: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaluatedPackageDecision {
    pub package_id: String,
    pub app_key: String,
    pub label: String,
    pub category: Option<String>,
    pub allowed: bool,
    pub used_secs_today: u64,
    pub remaining_secs: Option<u64>,
    pub warning_level: WarningLevel,
    pub reason: Option<String>,
    pub matched_rule_label: Option<String>,
    pub request_target: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpokeEnforcementState {
    pub paired: bool,
    pub device_id: String,
    pub device_name: String,
    pub platform: DevicePlatform,
    pub hub_url: Option<String>,
    pub last_sync_at: Option<DateTime<Utc>>,
    pub bound_username: Option<String>,
    pub display_name: Option<String>,
    pub available_children: Vec<String>,
    pub has_parent_pin: bool,
    pub access: AccessDecision,
    pub focus_active: bool,
    pub focus_pause_budget: bool,
    pub focus_reason: Option<String>,
    pub focus_until: Option<DateTime<Utc>>,
    pub holiday_today: bool,
    pub time_bank_mins: u32,
    pub request_eligibility: RequestEligibility,
    pub block_all_browsers: bool,
    pub blocked_packages: Vec<String>,
    pub app_decisions: Vec<EvaluatedPackageDecision>,
    pub web_policy: WebFilterPolicy,
    pub effective_blocked_domains: Vec<String>,
    pub effective_allowed_domains: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeartbeatPayload {
    pub endpoint_url: String,
    pub bearer_token: String,
    pub body_json: String,
    /// When set, the Hub must hold this key; see `TrustedHub`.
    pub hub_pin: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeartbeatApplyResult {
    pub state: SpokeEnforcementState,
    pub redirect_hub_url: Option<String>,
    /// A Hub key to try. Once an encrypted connection with it works, pass it to `trust_hub_pin`.
    pub offered_hub: Option<TrustedHub>,
    pub resolved_requests: Vec<SyncedRequestResolution>,
    pub hub_clock_skew_secs: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingQrConfig {
    pub hub_url: String,
    pub sync_token: String,
    #[serde(default)]
    pub device_name: Option<String>,
    #[serde(default)]
    pub child_username: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PairPollOutcome {
    Pending,
    Challenge {
        code_display: String,
        hub_name: String,
    },
    Approved {
        hub_url: String,
        device_name: String,
        kids: Vec<String>,
    },
}

#[derive(Debug, Default)]
struct PairSessionState {
    nonce: String,
    code_digits: Option<String>,
    challenge_hub_name: Option<String>,
}

pub struct SpokeEngine {
    store: Mutex<Store>,
    pair_state: Mutex<PairSessionState>,
}

impl SpokeEngine {
    pub fn open(
        db_path: &Path,
        device_id: &str,
        device_name: &str,
        platform: DevicePlatform,
        app_version: &str,
    ) -> Result<Self, String> {
        let store = Store::open(db_path).map_err(|e| format!("failed to open store: {e}"))?;
        Self::init_with_store(store, device_id, device_name, platform, app_version)
    }

    pub fn open_in_memory(
        device_id: &str,
        device_name: &str,
        platform: DevicePlatform,
        app_version: &str,
    ) -> Result<Self, String> {
        let store = Store::open_in_memory().map_err(|e| format!("failed to open memory store: {e}"))?;
        Self::init_with_store(store, device_id, device_name, platform, app_version)
    }

    fn init_with_store(
        store: Store,
        device_id: &str,
        device_name: &str,
        platform: DevicePlatform,
        app_version: &str,
    ) -> Result<Self, String> {
        let clean_id = device_id.trim();
        let clean_name = device_name.trim();
        if store
            .get_setting(SETTING_DEVICE_ID)
            .ok()
            .flatten()
            .is_none_or(|s| s.trim().is_empty())
        {
            let id = if clean_id.is_empty() {
                format!("vesper-{}", generate_random_hex(6))
            } else {
                clean_id.chars().take(96).collect()
            };
            store
                .set_setting(SETTING_DEVICE_ID, &id)
                .map_err(|e| e.to_string())?;
        }
        if store
            .get_setting(SETTING_DEVICE_NAME)
            .ok()
            .flatten()
            .is_none_or(|s| s.trim().is_empty())
        {
            let name = if clean_name.is_empty() {
                platform.display_name().to_string()
            } else {
                clean_name.chars().take(64).collect()
            };
            store
                .set_setting(SETTING_DEVICE_NAME, &name)
                .map_err(|e| e.to_string())?;
        }
        store
            .set_setting(SETTING_PLATFORM, platform.as_str())
            .map_err(|e| e.to_string())?;
        store
            .set_setting(SETTING_APP_VERSION, app_version.trim())
            .map_err(|e| e.to_string())?;

        Ok(Self {
            store: Mutex::new(store),
            pair_state: Mutex::new(PairSessionState {
                nonce: generate_random_hex(16),
                code_digits: None,
                challenge_hub_name: None,
            }),
        })
    }

    pub fn configure_manual_pairing(
        &self,
        hub_url: &str,
        sync_token: &str,
        device_name: Option<&str>,
        child_username: Option<&str>,
    ) -> Result<(), String> {
        let clean_url = normalize_hub_url(hub_url)?;
        let clean_token = sync_token.trim();
        if clean_token.len() < 16 {
            return Err("sync token must be at least 16 characters".to_string());
        }
        let store = self.store.lock().expect("spoke store lock");
        store
            .set_setting(SETTING_HUB_URL, &clean_url)
            .map_err(|e| e.to_string())?;
        store
            .set_setting(SETTING_SYNC_TOKEN, clean_token)
            .map_err(|e| e.to_string())?;
        if let Some(name) = device_name.map(str::trim).filter(|s| !s.is_empty()) {
            let capped: String = name.chars().take(64).collect();
            store
                .set_setting(SETTING_DEVICE_NAME, &capped)
                .map_err(|e| e.to_string())?;
        }
        if let Some(kid) = child_username.map(str::trim).filter(|s| !s.is_empty()) {
            let capped: String = kid.chars().take(64).collect();
            store
                .set_setting(SETTING_BOUND_USERNAME, &capped)
                .map_err(|e| e.to_string())?;
            ensure_local_child(&store, &capped, &capitalize_first(&capped))?;
        }
        let _ = store.append_audit(
            AuditSeverity::Info,
            "pairing",
            "spoke_paired",
            &format!("paired tablet with Hub {clean_url}"),
        );
        Ok(())
    }

    pub fn parse_pairing_qr_json(&self, raw: &str) -> Result<PairingQrConfig, String> {
        let trimmed = raw.trim();
        let val: serde_json::Value =
            serde_json::from_str(trimmed).map_err(|e| format!("invalid pairing QR JSON: {e}"))?;
        // Support direct Vesper QR payload or Android DPC provisioning extras wrapper.
        let obj = val
            .get("android.app.extra.PROVISIONING_ADMIN_EXTRAS_BUNDLE")
            .unwrap_or(&val);
        let hub_url = obj
            .get("hub_url")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "QR payload missing hub_url".to_string())?;
        let sync_token = obj
            .get("sync_token")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "QR payload missing sync_token".to_string())?;
        let clean_url = normalize_hub_url(hub_url)?;
        if sync_token.trim().len() < 16 {
            return Err("QR payload sync_token is too short".to_string());
        }
        let device_name = obj
            .get("device_name")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let child_username = obj
            .get("child_username")
            .or_else(|| obj.get("child"))
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Ok(PairingQrConfig {
            hub_url: clean_url,
            sync_token: sync_token.trim().to_string(),
            device_name,
            child_username,
        })
    }

    pub fn set_bound_child(&self, username: &str) -> Result<(), String> {
        let clean = username.trim();
        if clean.is_empty() || clean.len() > 64 {
            return Err("invalid child username".to_string());
        }
        let store = self.store.lock().expect("spoke store lock");
        store
            .set_setting(SETTING_BOUND_USERNAME, clean)
            .map_err(|e| e.to_string())?;
        ensure_local_child(&store, clean, &capitalize_first(clean))?;
        Ok(())
    }

    pub fn trust_hub_pin(&self, hub_url: &str, pin: &str) -> Result<(), String> {
        let hub = TrustedHub::new(hub_url, pin).ok_or_else(|| "not a Hub key for a home address".to_string())?;
        let store = self.store.lock().expect("spoke store lock");
        store.set_setting(SETTING_TRUSTED_HUB, &serde_json::json!(hub).to_string()).map_err(|e| e.to_string())
    }

    pub fn update_hub_url(&self, new_hub_url: &str) -> Result<(), String> {
        let clean = normalize_hub_url(new_hub_url)?;
        let store = self.store.lock().expect("spoke store lock");
        store
            .set_setting(SETTING_HUB_URL, &clean)
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn unpair(&self) -> Result<(), String> {
        let store = self.store.lock().expect("spoke store lock");
        for key in [
            SETTING_HUB_URL,
            SETTING_TRUSTED_HUB,
            SETTING_SYNC_TOKEN,
            SETTING_BOUND_USERNAME,
            SETTING_LAST_SYNC_AT,
        ] {
            let _ = store.delete_setting(key);
        }
        if let Ok(children) = store.list_children() {
            for c in children {
                let _ = store.remove_child(&c.username);
            }
        }
        let mut ps = self.pair_state.lock().expect("pair state lock");
        *ps = PairSessionState {
            nonce: generate_random_hex(16),
            code_digits: None,
            challenge_hub_name: None,
        };
        Ok(())
    }

    pub fn pairing_nonce(&self) -> String {
        self.pair_state.lock().expect("pair state lock").nonce.clone()
    }

    pub fn reset_pairing_session(&self) -> String {
        let mut ps = self.pair_state.lock().expect("pair state lock");
        ps.nonce = generate_random_hex(16);
        ps.code_digits = None;
        ps.challenge_hub_name = None;
        ps.nonce.clone()
    }

    pub fn build_pair_announce_json(
        &self,
        transport: &str,
        address: Option<&str>,
        candidate_username: Option<&str>,
        candidate_display_name: Option<&str>,
    ) -> Result<String, String> {
        let (device_id, device_name, version, platform) = self.read_identity();
        let (nonce, commitment) = {
            let ps = self.pair_state.lock().expect("pair state lock");
            let commit = ps
                .code_digits
                .as_deref()
                .map(|c| compute_commitment(&ps.nonce, c))
                .unwrap_or_default();
            (ps.nonce.clone(), commit)
        };
        let mut candidates = Vec::new();
        if let Some(u) = candidate_username.map(str::trim).filter(|s| !s.is_empty()) {
            let disp = candidate_display_name
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| capitalize_first(u));
            candidates.push(CandidateAccount {
                username: u.to_string(),
                uid: synthetic_mobile_uid(u),
                display_name: disp,
            });
        }
        let body = PairAnnounceBody {
            device_id,
            hostname: device_name,
            version,
            distro: platform.as_str().to_string(),
            is_omarchy: false,
            platform,
            transport: transport.trim().to_string(),
            address: address.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
            candidate_users: candidates,
            nonce,
            commitment,
        };
        serde_json::to_string(&body).map_err(|e| e.to_string())
    }

    pub fn handle_pair_poll_json(&self, poll_json: &str) -> Result<PairPollOutcome, String> {
        let poll: PairPollResponse =
            serde_json::from_str(poll_json).map_err(|e| format!("invalid poll JSON: {e}"))?;
        if poll.status == "challenge" {
            let hub_name = poll.hub_name.unwrap_or_else(|| "Vesper Hub".to_string());
            let digits = generate_pair_code_digits();
            let display = format_pair_code(&digits);
            let mut ps = self.pair_state.lock().expect("pair state lock");
            ps.code_digits = Some(digits);
            ps.challenge_hub_name = Some(hub_name.clone());
            return Ok(PairPollOutcome::Challenge {
                code_display: display,
                hub_name,
            });
        }
        if poll.status == "approved"
            && let Some(sealed) = poll.grant
        {
            let (nonce, code_digits) = {
                let ps = self.pair_state.lock().expect("pair state lock");
                (
                    ps.nonce.clone(),
                    ps.code_digits
                        .clone()
                        .ok_or_else(|| "no active pairing code to open grant".to_string())?,
                )
            };
            let grant = open_pairing_grant(&nonce, &code_digits, &sealed)?;
            let first_kid = grant.kids.first().map(String::as_str);
            self.configure_manual_pairing(
                &grant.hub_url,
                &grant.sync_token,
                Some(&grant.device_name),
                first_kid,
            )?;
            if let Some(pin) = grant.hub_pin.as_deref() {
                let _ = self.trust_hub_pin(&grant.hub_url, pin);
            }
            return Ok(PairPollOutcome::Approved {
                hub_url: grant.hub_url,
                device_name: grant.device_name,
                kids: grant.kids,
            });
        }
        Ok(PairPollOutcome::Pending)
    }

    pub fn build_local_accept_json(&self) -> Result<String, String> {
        let (device_id, _, _, _) = self.read_identity();
        let ps = self.pair_state.lock().expect("pair state lock");
        let code = ps
            .code_digits
            .clone()
            .ok_or_else(|| "no active pairing challenge to accept".to_string())?;
        let body = PairLocalDecisionBody {
            device_id,
            nonce: ps.nonce.clone(),
            code: Some(code),
        };
        serde_json::to_string(&body).map_err(|e| e.to_string())
    }

    pub fn build_local_reject_json(&self) -> Result<String, String> {
        let (device_id, _, _, _) = self.read_identity();
        let mut ps = self.pair_state.lock().expect("pair state lock");
        let body = PairLocalDecisionBody {
            device_id,
            nonce: ps.nonce.clone(),
            code: None,
        };
        ps.code_digits = None;
        ps.challenge_hub_name = None;
        serde_json::to_string(&body).map_err(|e| e.to_string())
    }

    pub fn build_heartbeat_payload(
        &self,
        installed_apps: &[MobileInstalledApp],
        screen_active: bool,
        lan_ip: Option<&str>,
    ) -> Result<HeartbeatPayload, String> {
        let now = Utc::now();
        let today = Local::now().date_naive();
        let today_s = today.format("%Y-%m-%d").to_string();
        let (device_id, device_name, version, platform) = self.read_identity();

        let (
            hub_url,
            sync_token,
            bound_username,
            usage_today,
            app_usage_today,
            recent_events,
            pending_requests,
            bank_redemptions,
            pin_unlocks,
            local_users,
        ) = {
            let store = self.store.lock().expect("spoke store lock");
            let hub_url = store
                .get_setting(SETTING_HUB_URL)
                .ok()
                .flatten()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| "spoke is not paired with a Hub".to_string())?;
            let sync_token = store
                .get_setting(SETTING_SYNC_TOKEN)
                .ok()
                .flatten()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| "spoke sync token is missing".to_string())?;
            let bound = store.get_setting(SETTING_BOUND_USERNAME).ok().flatten();

            let children = store.list_children().unwrap_or_default();
            let mut usage_today = Vec::with_capacity(children.len());
            let mut app_usage_today = Vec::new();
            let mut local_users = Vec::new();
            for child in &children {
                if bound.as_deref().is_some_and(|b| b != child.username) {
                    continue;
                }
                let (active_secs, idle_secs) =
                    store.daily_usage_on_date(child.uid, today).unwrap_or((0, 0));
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
                local_users.push(CandidateAccount {
                    username: child.username.clone(),
                    uid: child.uid,
                    display_name: child.display_name.clone(),
                });
            }
            let recent_events = store
                .recent_spoke_activity_events(&device_id, 20)
                .unwrap_or_default();
            let pending_requests: Vec<_> = store
                .list_requests(false)
                .unwrap_or_default()
                .into_iter()
                .take(50)
                .collect();
            let bank_redemptions = store.list_unsynced_bank_redemptions().unwrap_or_default();
            let mut pin_unlocks = Vec::new();
            let mut stale_unlock_ids = Vec::new();
            for u in store.list_unsynced_spoke_pin_unlocks().unwrap_or_default() {
                if u.grants.iter().any(|g| g.expires_at > now)
                    || u.cleared_manual_lock_until.is_some_and(|until| until > now)
                {
                    pin_unlocks.push(u);
                } else {
                    stale_unlock_ids.push(u.id);
                }
            }
            if !stale_unlock_ids.is_empty() {
                let _ = store.mark_spoke_pin_unlocks_synced(&stale_unlock_ids);
            }
            (
                hub_url,
                sync_token,
                bound,
                usage_today,
                app_usage_today,
                recent_events,
                pending_requests,
                bank_redemptions,
                pin_unlocks,
                local_users,
            )
        };

        let active_users = if screen_active {
            bound_username.into_iter().collect()
        } else {
            Vec::new()
        };

        let (match_type, source) = match platform {
            DevicePlatform::Android => (AppMatchType::AndroidPackage, "android"),
            DevicePlatform::Ipados | DevicePlatform::Ios => (AppMatchType::AppleBundleId, "ios"),
            _ => (AppMatchType::DesktopId, "desktop"),
        };
        let converted_apps: Vec<InstalledApp> = installed_apps
            .iter()
            .filter(|a| !a.package_id.trim().is_empty())
            .map(|a| InstalledApp {
                label: if a.label.trim().is_empty() {
                    a.package_id.clone()
                } else {
                    a.label.clone()
                },
                match_type,
                match_value: a.package_id.trim().to_string(),
                source: source.to_string(),
                category: if a.is_browser {
                    Some("browsers".to_string())
                } else {
                    a.category.clone()
                },
                device_name: Some(device_name.clone()),
            })
            .collect();

        let pkg_manager = match platform {
            DevicePlatform::Android => "apk",
            DevicePlatform::Ipados | DevicePlatform::Ios => "appstore",
            _ => "unknown",
        };
        let maint_status = Some(DeviceMaintStatus {
            device_id: device_id.clone(),
            device_name: device_name.clone(),
            is_local: false,
            online: true,
            platform,
            distro: platform.as_str().to_string(),
            is_omarchy: false,
            pkg_manager: pkg_manager.to_string(),
            has_flatpak: false,
            pending_system_updates: 0,
            pending_flatpak_updates: 0,
            pending_packages_sample: Vec::new(),
            reboot_required: false,
            last_checked_at: None,
            last_updated_at: None,
            active_job_id: None,
        });

        let req = SyncHeartbeatRequest {
            device_id,
            device_name,
            version,
            platform,
            usage_today,
            pending_requests,
            maint_status,
            maint_job_updates: Vec::new(),
            ssh_host: None,
            lan_ip: lan_ip.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
            active_users,
            local_users,
            gliff_ready: false,
            installed_apps: converted_apps,
            bank_redemptions,
            app_usage_today,
            recent_events,
            web_usage_today: Vec::new(),
            recent_web_visits: Vec::new(),
            pin_unlocks,
            local_ai_check: None,
        };
        let body_json = serde_json::to_string(&req).map_err(|e| e.to_string())?;
        let trusted = self.trusted_hub();
        let base = trusted.as_ref().map_or_else(|| hub_url.trim_end_matches('/').to_string(), TrustedHub::https_url);
        Ok(HeartbeatPayload {
            endpoint_url: format!("{base}/api/sync/heartbeat"),
            bearer_token: sync_token,
            body_json,
            hub_pin: trusted.map(|t| t.pin),
        })
    }

    /// The remembered key for the Hub this tablet is paired with now.
    fn trusted_hub(&self) -> Option<TrustedHub> {
        let store = self.store.lock().expect("spoke store lock");
        let hub_url = store.get_setting(SETTING_HUB_URL).ok()??;
        let raw = store.get_setting(SETTING_TRUSTED_HUB).ok()??;
        serde_json::from_str::<TrustedHub>(&raw).ok().filter(|t| t.hub_url == hub_url.trim().trim_end_matches('/'))
    }

    pub fn apply_heartbeat_response_json(
        &self,
        resp_json: &str,
        installed_apps: &[MobileInstalledApp],
    ) -> Result<HeartbeatApplyResult, String> {
        let mut resp: SyncHeartbeatResponse = serde_json::from_str(resp_json)
            .map_err(|e| format!("invalid heartbeat response JSON: {e}"))?;
        resp.children.iter_mut().for_each(ChildPolicyBundle::unpack_fun_time);
        let now = Utc::now();
        let now_local = Local::now();
        let today = now_local.date_naive();
        let today_s = today.format("%Y-%m-%d").to_string();
        let hub_clock_skew_secs = (resp.hub_time - now).num_seconds();
        let redirect_hub_url = resp.redirect_hub_url.clone();
        let resolved_requests = resp.resolved_requests.clone();

        {
            let store = self.store.lock().expect("spoke store lock");
            let _ = store.set_setting(SETTING_LAST_SYNC_AT, &now.to_rfc3339());
            if let Some(ref hash) = resp.parent_pin_hash {
                let _ = store.set_setting(SETTING_PARENT_PIN_HASH, hash);
            }
            if !resp.acked_pin_unlock_ids.is_empty() {
                let _ = store.mark_spoke_pin_unlocks_synced(&resp.acked_pin_unlock_ids);
            }
            if !resp.acked_bank_redemption_ids.is_empty() {
                let _ = store.mark_bank_redemptions_synced(&resp.acked_bank_redemption_ids);
            }
            for res in &resp.resolved_requests {
                let _ = store.apply_synced_request_resolution(
                    &res.id,
                    res.status,
                    res.resolved_at,
                    res.resolved_by.as_deref(),
                );
            }

            let unsynced_pin_unlocks = store.list_unsynced_spoke_pin_unlocks().unwrap_or_default();
            let unsynced_bank_redemptions = store
                .list_unsynced_bank_redemptions_with_grants()
                .unwrap_or_default();

            // Auto-bind if no child is explicitly bound yet and the Hub has exactly one child.
            let current_bound = store.get_setting(SETTING_BOUND_USERNAME).ok().flatten();
            if current_bound.as_deref().is_none_or(|s| s.trim().is_empty())
                && resp.children.len() == 1
            {
                let _ = store.set_setting(SETTING_BOUND_USERNAME, &resp.children[0].username);
            }

            for bundle in &resp.children {
                let local_child =
                    ensure_local_child(&store, &bundle.username, &bundle.display_name)?;

                let mut effective_manual_lock_until = bundle.manual_lock_until;
                let mut merged_grants = bundle.active_grants.clone();
                let mut seen_grant_ids: HashSet<String> =
                    merged_grants.iter().map(|g| g.id.clone()).collect();

                for u in unsynced_pin_unlocks
                    .iter()
                    .filter(|u| u.username == bundle.username)
                {
                    if effective_manual_lock_until.is_some()
                        && u.cleared_manual_lock_until == effective_manual_lock_until
                    {
                        effective_manual_lock_until = None;
                    }
                    for g in &u.grants {
                        if g.expires_at > now && seen_grant_ids.insert(g.id.clone()) {
                            merged_grants.push(g.clone());
                        }
                    }
                }

                let child_unsynced_banks: Vec<_> = unsynced_bank_redemptions
                    .iter()
                    .filter(|(r, _)| r.username == bundle.username)
                    .collect();
                let mut pending_bank_mins: u32 = 0;
                if !child_unsynced_banks.is_empty() {
                    let need_local_fallback =
                        child_unsynced_banks.iter().any(|(_, gs)| gs.is_empty());
                    let existing_local_grants = if need_local_fallback {
                        store.active_grants(local_child.uid, now).unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    for (red, local_grants) in child_unsynced_banks {
                        pending_bank_mins = pending_bank_mins.saturating_add(red.minutes);
                        if !local_grants.is_empty() {
                            for g in local_grants {
                                if g.expires_at > now && seen_grant_ids.insert(g.id.clone()) {
                                    merged_grants.push(g.clone());
                                }
                            }
                        } else if let Some(g) =
                            existing_local_grants.iter().find(|g| g.id == red.id)
                            && g.expires_at > now
                            && seen_grant_ids.insert(g.id.clone())
                        {
                            merged_grants.push(g.clone());
                        }
                    }
                }

                let _ = store.apply_synced_child_fields(
                    local_child.uid,
                    &bundle.display_name,
                    bundle.enabled,
                    effective_manual_lock_until,
                    &bundle.app_rules,
                    &merged_grants,
                );
                if !bundle.schedules.is_empty() {
                    let _ = store.set_schedules(local_child.uid, &bundle.schedules);
                }
                let _ = store.set_web_policy(local_child.uid, &bundle.web_policy);
                let _ = store.replace_synced_web_rules(local_child.uid, &bundle.web_rules);
                let _ = store.set_fun_time(local_child.uid, bundle.fun_time);
                let _ = store.set_child_focus(
                    local_child.uid,
                    bundle.focus_until,
                    bundle.focus_pause_budget,
                    bundle.focus_reason.as_deref(),
                );
                let _ = store
                    .set_child_holiday_date(local_child.uid, bundle.holiday_date.as_deref());
                let _ = store.replace_focus_windows(local_child.uid, &bundle.focus_windows);
                let effective_time_bank_mins =
                    bundle.time_bank_mins.saturating_sub(pending_bank_mins);
                let _ = store.set_time_bank_mins(local_child.uid, effective_time_bank_mins);
                let _ = store.set_child_request_sync_state(
                    local_child.uid,
                    bundle.has_pending_request,
                    bundle.request_cooldown.as_ref(),
                );
                let _ = store.upsert_remote_usage(
                    &bundle.username,
                    "hub-pool",
                    &today_s,
                    bundle.other_devices_active_secs,
                    0,
                );
                let _ = store.replace_remote_app_usage_for_device(
                    &bundle.username,
                    "hub-pool",
                    &today_s,
                    &bundle.other_devices_app_usage,
                );
            }

            let hub_usernames: HashSet<&str> =
                resp.children.iter().map(|b| b.username.as_str()).collect();
            if let Ok(local_children) = store.list_children() {
                for existing in local_children {
                    if !hub_usernames.contains(existing.username.as_str()) {
                        let _ = store.remove_child(&existing.username);
                    }
                }
            }
        }

        let state = self.evaluate_state_at(installed_apps, now_local);
        let offered_hub = match (resp.hub_pin.as_deref(), state.hub_url.as_deref(), self.trusted_hub()) {
            (Some(pin), Some(url), None) => TrustedHub::new(url, pin),
            _ => None,
        };
        Ok(HeartbeatApplyResult {
            state,
            redirect_hub_url,
            offered_hub,
            resolved_requests,
            hub_clock_skew_secs,
        })
    }

    pub fn record_tick(
        &self,
        delta_secs: u64,
        screen_active: bool,
        foreground_package: Option<&str>,
        foreground_label: Option<&str>,
        foreground_category: Option<&str>,
        installed_apps: &[MobileInstalledApp],
    ) -> SpokeEnforcementState {
        self.record_tick_at(
            delta_secs,
            screen_active,
            foreground_package,
            foreground_label,
            foreground_category,
            installed_apps,
            Local::now(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_tick_at<Tz: TimeZone>(
        &self,
        delta_secs: u64,
        screen_active: bool,
        foreground_package: Option<&str>,
        foreground_label: Option<&str>,
        foreground_category: Option<&str>,
        installed_apps: &[MobileInstalledApp],
        now_local: DateTime<Tz>,
    ) -> SpokeEnforcementState {
        let clamped = clamp_tick_delta(Duration::from_secs(delta_secs), 60);
        let (_, _, _, platform) = self.read_identity();
        if clamped > 0 {
            let store = self.store.lock().expect("spoke store lock");
            if let Some(child) = resolve_bound_child(&store) {
                let today = now_local.date_naive();
                let today_s = today.format("%Y-%m-%d").to_string();
                let now_utc = now_local.to_utc();
                let holiday = store
                    .get_child_holiday_date(child.uid)
                    .ok()
                    .flatten()
                    .as_deref()
                    == Some(today_s.as_str());
                let (focus_active, focus_pause_budget, _, _) =
                    effective_focus(&store, child.uid, &now_local, holiday);
                let schedules = store.get_schedules(child.uid).unwrap_or_default();
                let grants = store.active_grants(child.uid, now_utc).unwrap_or_default();
                let active_before = total_active_secs(&store, &child, today);
                let pre = evaluate_access_with_holiday(
                    &child,
                    &schedules,
                    active_before,
                    &grants,
                    now_local.clone(),
                    holiday,
                );
                let (act, idl) = if !screen_active || !pre.allowed || (focus_active && focus_pause_budget) {
                    (0, clamped)
                } else {
                    let capped = pre.remaining_secs.map_or(clamped, |rem| clamped.min(rem));
                    (capped, clamped.saturating_sub(capped))
                };
                let _ = store.record_usage(child.uid, today, act, idl);

                if act > 0
                    && let Some(pkg) = foreground_package.map(str::trim).filter(|s| !s.is_empty())
                {
                    let app_key = canonical_mobile_app_key(platform, pkg);
                    let lbl = foreground_label
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(pkg);
                    let _ = store.record_app_usage(
                        child.uid,
                        today,
                        &app_key,
                        lbl,
                        foreground_category,
                        act,
                    );
                    let category = if installed_apps.iter().any(|a| a.is_browser && a.package_id == pkg) { Some("browsers") } else { foreground_category };
                    let rules = store.list_app_rules(child.uid).unwrap_or_default();
                    if best_matching_rule(&rules, pkg, category, platform).is_some_and(AppRule::in_fun_time) {
                        let _ = store.record_app_usage(child.uid, today, FUN_TIME_KEY, "Fun time", Some(FUN_TIME), act);
                    }
                }
            }
        }
        self.evaluate_state_at(installed_apps, now_local)
    }

    pub fn evaluate_state(&self, installed_apps: &[MobileInstalledApp]) -> SpokeEnforcementState {
        self.evaluate_state_at(installed_apps, Local::now())
    }

    pub fn evaluate_state_at<Tz: TimeZone>(
        &self,
        installed_apps: &[MobileInstalledApp],
        now_local: DateTime<Tz>,
    ) -> SpokeEnforcementState {
        let (device_id, device_name, _, platform) = self.read_identity();
        let store = self.store.lock().expect("spoke store lock");
        let hub_url = store
            .get_setting(SETTING_HUB_URL)
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty());
        let has_token = store
            .get_setting(SETTING_SYNC_TOKEN)
            .ok()
            .flatten()
            .is_some_and(|s| !s.trim().is_empty());
        let paired = hub_url.is_some() && has_token;
        let last_sync_at = store
            .get_setting(SETTING_LAST_SYNC_AT)
            .ok()
            .flatten()
            .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
            .map(|d| d.with_timezone(&Utc));
        let has_parent_pin = store
            .get_setting(SETTING_PARENT_PIN_HASH)
            .ok()
            .flatten()
            .is_some_and(|s| !s.trim().is_empty());

        let available_children: Vec<String> = store
            .list_children()
            .unwrap_or_default()
            .into_iter()
            .map(|c| c.username)
            .collect();

        let Some(child) = resolve_bound_child(&store) else {
            return SpokeEnforcementState {
                paired,
                device_id,
                device_name,
                platform,
                hub_url,
                last_sync_at,
                // Once the Hub has listed its children, a name that is not among them was mistyped, renamed
                // or removed. Reporting it as unbound makes the tablet offer its child picker.
                bound_username: store.get_setting(SETTING_BOUND_USERNAME).ok().flatten().filter(|_| available_children.is_empty()),
                display_name: None,
                available_children,
                has_parent_pin,
                access: AccessDecision {
                    allowed: true,
                    active_secs_today: 0,
                    daily_limit_secs: None,
                    bonus_secs_today: 0,
                    remaining_secs: None,
                    lock_reason: None,
                    next_allowed: None,
                    warning_level: WarningLevel::None,
                    limited_by_window: false,
                    window_ends_at: None,
                },
                focus_active: false,
                focus_pause_budget: false,
                focus_reason: None,
                focus_until: None,
                holiday_today: false,
                time_bank_mins: 0,
                request_eligibility: RequestEligibility::default(),
                block_all_browsers: false,
                blocked_packages: Vec::new(),
                app_decisions: Vec::new(),
                web_policy: WebFilterPolicy::default(),
                effective_blocked_domains: Vec::new(),
                effective_allowed_domains: Vec::new(),
            };
        };

        let today = now_local.date_naive();
        let today_s = today.format("%Y-%m-%d").to_string();
        let now_utc = now_local.to_utc();
        let holiday_today = store
            .get_child_holiday_date(child.uid)
            .ok()
            .flatten()
            .as_deref()
            == Some(today_s.as_str());
        let (focus_active, focus_pause_budget, focus_reason, focus_until) =
            effective_focus(&store, child.uid, &now_local, holiday_today);
        let schedules = store.get_schedules(child.uid).unwrap_or_default();
        let grants = store.active_grants(child.uid, now_utc).unwrap_or_default();
        let active_secs = total_active_secs(&store, &child, today);
        let access = evaluate_access_with_holiday(
            &child,
            &schedules,
            active_secs,
            &grants,
            now_local.clone(),
            holiday_today,
        );
        let time_bank_mins = store.get_time_bank_mins(child.uid).unwrap_or(0);

        let local_pending = store
            .list_requests(false)
            .unwrap_or_default()
            .into_iter()
            .find(|r| r.child_uid == child.uid);
        let synced_has_pending = store
            .get_child_synced_has_pending_request(child.uid)
            .unwrap_or(false);
        let cooldown = store
            .get_child_request_cooldown(child.uid)
            .ok()
            .flatten();
        let request_eligibility = evaluate_request_eligibility(
            local_pending.as_ref(),
            synced_has_pending,
            cooldown.as_ref(),
            &schedules,
            active_secs,
            &grants,
            now_local.clone(),
            holiday_today,
        );

        let app_rules = store.list_app_rules(child.uid).unwrap_or_default();
        let fun_time = store.get_fun_time(child.uid);
        // This tablet's own usage plus what the Hub reports for the child's other devices.
        let used_secs = |rule: Option<&AppRule>, app_key: &str| store.app_rule_used_secs(&child, today, rule, app_key, "");

        let mut app_decisions = Vec::with_capacity(installed_apps.len());
        let mut blocked_packages = Vec::new();
        for app in installed_apps {
            let pkg = app.package_id.trim();
            if pkg.is_empty() {
                continue;
            }
            let app_key = canonical_mobile_app_key(platform, pkg);
            let eff_cat = if app.is_browser {
                Some("browsers")
            } else {
                app.category.as_deref()
            };
            let matched = best_matching_rule(&app_rules, pkg, eff_cat, platform);
            let used_secs_today = used_secs(matched, &app_key);
            let focus_blocks = focus_active
                && eff_cat.is_some_and(|c| c.eq_ignore_ascii_case("games") || c.eq_ignore_ascii_case("chat"))
                && matched.is_none_or(|r| r.action != AppAction::Allow)
                && !grants.iter().any(|g| {
                    g.kind == GrantKind::AppUnlock
                        && g.expires_at > now_utc
                        && g.target.as_deref().is_some_and(|t| grant_target_matches_app(t, &app_key, matched, eff_cat))
                });

            let (allowed, remaining_secs, warning_level, reason, matched_rule_label, request_target) =
                if focus_blocks {
                    let msg = match focus_reason.as_deref() {
                        Some(r) => format!("Paused during Focus Mode ({r})."),
                        None => "Paused during Focus Mode.".to_string(),
                    };
                    (
                        false,
                        Some(0),
                        WarningLevel::None,
                        Some(msg),
                        Some("Focus Mode".to_string()),
                        app_key.clone(),
                    )
                } else if let Some(rule) = matched {
                    let dec = evaluate_app_rule_at(
                        rule,
                        &app_key,
                        used_secs_today,
                        &grants,
                        now_local.clone(),
                        holiday_today,
                        fun_time,
                    );
                    let req_target = if rule.in_fun_time() {
                        FUN_TIME_KEY.to_string()
                    } else if rule.match_type == AppMatchType::Category {
                        format!("category:{}", rule.match_value.to_ascii_lowercase())
                    } else {
                        app_key.clone()
                    };
                    (
                        dec.allowed,
                        dec.remaining_secs,
                        dec.warning_level,
                        dec.reason,
                        Some(if rule.in_fun_time() { "Fun time".to_string() } else { rule.label.clone() }),
                        req_target,
                    )
                } else {
                    (true, None, WarningLevel::None, None, None, app_key.clone())
                };

            if !allowed {
                blocked_packages.push(pkg.to_string());
            }
            app_decisions.push(EvaluatedPackageDecision {
                package_id: pkg.to_string(),
                app_key,
                label: app.label.clone(),
                category: eff_cat.map(str::to_string),
                allowed,
                used_secs_today,
                remaining_secs,
                warning_level,
                reason,
                matched_rule_label,
                request_target,
            });
        }

        // Determine if all web browsers are blocked right now (via category:browsers rule).
        let block_all_browsers = app_rules
            .iter()
            .find(|r| {
                r.match_type == AppMatchType::Category
                    && r.match_value.eq_ignore_ascii_case("browsers")
            })
            .is_some_and(|rule| {
                !evaluate_app_rule_at(
                    rule,
                    "category:browsers",
                    used_secs(Some(rule), "category:browsers"),
                    &grants,
                    now_local.clone(),
                    holiday_today,
                    fun_time,
                )
                .allowed
            });

        let web_policy = store.get_web_policy(child.uid).unwrap_or_default();
        let web_rules = store.list_web_rules(child.uid).unwrap_or_default();
        let mut effective_blocked: Vec<String> = web_policy.blocked_domains.clone();
        let mut seen_blocked: HashSet<String> = effective_blocked
            .iter()
            .map(|d| d.to_ascii_lowercase())
            .collect();
        let fun = fun_time_rule();
        let fun_time_left = evaluate_app_rule_at(&fun, FUN_TIME_KEY, used_secs(Some(&fun), FUN_TIME_KEY), &grants, now_local.clone(), holiday_today, fun_time).allowed;
        for wr in &web_rules {
            let blocked_now = match wr.action {
                WebRuleAction::Block => true,
                WebRuleAction::Pause => wr.paused_until.is_none_or(|u| u > now_utc),
                // A tablet cannot time websites, so only Fun time running out blocks them here.
                WebRuleAction::Limit => wr.in_fun_time() && !fun_time_left,
            };
            if blocked_now && seen_blocked.insert(wr.domain.to_ascii_lowercase()) {
                effective_blocked.push(wr.domain.clone());
            }
        }
        let effective_allowed = web_policy.allowed_domains.clone();

        SpokeEnforcementState {
            paired,
            device_id,
            device_name,
            platform,
            hub_url,
            last_sync_at,
            bound_username: Some(child.username),
            display_name: Some(child.display_name),
            available_children,
            has_parent_pin,
            access,
            focus_active,
            focus_pause_budget,
            focus_reason,
            focus_until,
            holiday_today,
            time_bank_mins,
            request_eligibility,
            block_all_browsers,
            blocked_packages,
            app_decisions,
            web_policy,
            effective_blocked_domains: effective_blocked,
            effective_allowed_domains: effective_allowed,
        }
    }

    pub fn submit_request(
        &self,
        kind: RequestKind,
        target: Option<&str>,
        requested_mins: u32,
        note: Option<&str>,
    ) -> Result<TimeRequest, String> {
        if requested_mins == 0 || requested_mins > MAX_GRANT_MINUTES {
            return Err(format!(
                "requested_mins must be between 1 and {MAX_GRANT_MINUTES}"
            ));
        }
        let clean_target = target
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(MAX_TEXT_LEN).collect::<String>());
        let clean_note = note
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(MAX_TEXT_LEN).collect::<String>());

        let now_local = Local::now();
        let now_utc = now_local.to_utc();
        let today = now_local.date_naive();
        let today_s = today.format("%Y-%m-%d").to_string();

        let store = self.store.lock().expect("spoke store lock");
        let child = resolve_bound_child(&store)
            .ok_or_else(|| "no child account bound to this device yet".to_string())?;
        let holiday = store
            .get_child_holiday_date(child.uid)
            .ok()
            .flatten()
            .as_deref()
            == Some(today_s.as_str());
        let schedules = store.get_schedules(child.uid).unwrap_or_default();
        let grants = store.active_grants(child.uid, now_utc).unwrap_or_default();
        let active_secs = total_active_secs(&store, &child, today);
        let local_pending = store
            .list_requests(false)
            .unwrap_or_default()
            .into_iter()
            .find(|r| r.child_uid == child.uid);
        let synced_has_pending = store
            .get_child_synced_has_pending_request(child.uid)
            .unwrap_or(false);
        let cooldown = store.get_child_request_cooldown(child.uid).ok().flatten();
        let elig = evaluate_request_eligibility(
            local_pending.as_ref(),
            synced_has_pending,
            cooldown.as_ref(),
            &schedules,
            active_secs,
            &grants,
            now_local,
            holiday,
        );
        if !elig.allowed {
            let msg = elig.message.unwrap_or_else(|| match elig.reason {
                Some(RequestBlockReason::PendingRequest) => {
                    "A request is already pending parent approval.".to_string()
                }
                _ => "Please wait before submitting another request.".to_string(),
            });
            return Err(msg);
        }

        let req = store
            .create_request(
                child.uid,
                kind,
                clean_target,
                requested_mins,
                clean_note,
            )
            .map_err(|e| e.to_string())?;
        let _ = store.append_audit(
            AuditSeverity::Info,
            &child.username,
            "request_submitted",
            &format!("requested +{requested_mins}m ({kind:?})"),
        );
        Ok(req)
    }

    pub fn redeem_time_bank(&self, minutes: u32) -> Result<u32, String> {
        if minutes == 0 || minutes > MAX_GRANT_MINUTES {
            return Err(format!("minutes must be between 1 and {MAX_GRANT_MINUTES}"));
        }
        let now_local = Local::now();
        let now = now_local.to_utc();
        let store = self.store.lock().expect("spoke store lock");
        let child = resolve_bound_child(&store)
            .ok_or_else(|| "no child account bound to this device yet".to_string())?;
        let balance_mins = store
            .redeem_time_bank_mins(child.uid, minutes)
            .map_err(|e| e.to_string())?;

        let reason = format!("Redeemed {minutes}m from earned time bank");
        let end_of_day =
            end_of_local_day_utc(&now_local).max(now + ChronoDuration::minutes(i64::from(minutes)));
        let effective_mins = effective_screen_time_grant_mins(&store, &child, minutes, &now_local);
        let downtime_grant =
            maybe_extend_downtime_for_grant(&store, &child, minutes, &now_local, "time_bank", Some(reason.clone()));
        let grant = store
            .add_grant(NewGrant {
                child_uid: child.uid,
                kind: GrantKind::ScreenTime,
                delta_mins: effective_mins,
                target: None,
                granted_by: "time_bank",
                reason: Some(reason),
                expires_at: end_of_day,
            })
            .map_err(|e| e.to_string())?;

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
        let _ = store.append_audit(
            AuditSeverity::Info,
            &child.username,
            "time_bank_redeemed",
            &format!("redeemed {minutes}m ({balance_mins}m left in bank)"),
        );
        Ok(balance_mins)
    }

    pub fn verify_parent_pin_only(&self, pin: &str) -> Result<bool, String> {
        let now = Utc::now();
        let store = self.store.lock().expect("spoke store lock");
        let rate_uid = resolve_bound_child(&store).map(|c| c.uid).unwrap_or(0);
        if let Ok(rem) = store.pin_cooldown_remaining_secs(rate_uid, now)
            && rem > 0
        {
            return Err(format!("Too many failed PIN attempts. Try again in {rem}s."));
        }
        let stored_hash = store
            .get_setting(SETTING_PARENT_PIN_HASH)
            .map_err(|e| e.to_string())?
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| "Parent PIN has not been synced from Hub yet.".to_string())?;
        if !verify_pin(pin, &stored_hash) {
            let outcome = store
                .record_pin_failure(rate_uid, now)
                .map_err(|e| e.to_string())?;
            let sev = if outcome.escalated_severe {
                AuditSeverity::Severe
            } else {
                AuditSeverity::Warn
            };
            let _ = store.append_audit(
                sev,
                "parent-pin",
                "pin_unlock_failed",
                &format!(
                    "Failed parent PIN attempt on tablet ({} recent failures)",
                    outcome.recent_failures
                ),
            );
            return Ok(false);
        }
        let _ = store.clear_pin_failures(rate_uid);
        Ok(true)
    }

    pub fn verify_parent_pin_unlock(
        &self,
        pin: &str,
        grant_mins: u32,
        target_app: Option<&str>,
    ) -> Result<Grant, String> {
        if grant_mins == 0 || grant_mins > MAX_GRANT_MINUTES {
            return Err(format!(
                "grant_mins must be between 1 and {MAX_GRANT_MINUTES}"
            ));
        }
        if !self.verify_parent_pin_only(pin)? {
            return Err("Incorrect parent PIN.".to_string());
        }
        let now_local = Local::now();
        let now = now_local.to_utc();
        let clean_target = target_app
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(MAX_TEXT_LEN).collect::<String>());

        let store = self.store.lock().expect("spoke store lock");
        let child = resolve_bound_child(&store)
            .ok_or_else(|| "no child account bound to this device yet".to_string())?;

        let (primary_grant, synced_grants, cleared_manual_lock_until, detail) =
            if let Some(app_target) = clean_target {
                let expires_at = now + ChronoDuration::minutes(i64::from(grant_mins));
                let g = store
                    .add_grant(NewGrant {
                        child_uid: child.uid,
                        kind: GrantKind::AppUnlock,
                        delta_mins: grant_mins,
                        target: Some(app_target.clone()),
                        granted_by: "local-pin",
                        reason: Some("Parent local PIN unlock".to_string()),
                        expires_at,
                    })
                    .map_err(|e| e.to_string())?;
                let d = format!("+{grant_mins}m for {app_target} granted via local Parent PIN");
                (g.clone(), vec![g], None, d)
            } else {
                let cleared_manual = child.manual_lock_until.filter(|&u| u > now);
                let _ = store.set_manual_lock(child.uid, None);
                let expires_at = downtime_bypass_expires_at(&store, &child, grant_mins, &now_local);
                let end_of_day = end_of_local_day_utc(&now_local);
                let effective_mins =
                    effective_screen_time_grant_mins(&store, &child, grant_mins, &now_local);
                let downtime_grant = store
                    .add_grant(NewGrant {
                        child_uid: child.uid,
                        kind: GrantKind::DowntimeBypass,
                        delta_mins: grant_mins,
                        target: None,
                        granted_by: "local-pin",
                        reason: Some("Parent local PIN unlock".to_string()),
                        expires_at,
                    })
                    .map_err(|e| e.to_string())?;
                let screen_grant = store
                    .add_grant(NewGrant {
                        child_uid: child.uid,
                        kind: GrantKind::ScreenTime,
                        delta_mins: effective_mins,
                        target: None,
                        granted_by: "local-pin",
                        reason: Some("Parent local PIN unlock".to_string()),
                        expires_at: end_of_day.max(expires_at),
                    })
                    .map_err(|e| e.to_string())?;
                let d = format!("+{grant_mins}m granted via local Parent PIN");
                (
                    screen_grant.clone(),
                    vec![downtime_grant, screen_grant],
                    cleared_manual,
                    d,
                )
            };

        let _ = store.record_spoke_pin_unlock(
            &SpokePinUnlock {
                id: Uuid::new_v4().to_string(),
                username: child.username.clone(),
                grants: synced_grants,
                cleared_manual_lock_until,
                created_at: now,
            },
            false,
        );
        let _ = store.append_audit(AuditSeverity::Info, &child.username, "pin_unlock_granted", &detail);
        Ok(primary_grant)
    }

    pub fn record_audit_event(&self, severity: AuditSeverity, action: &str, details: &str) {
        let store = self.store.lock().expect("spoke store lock");
        let actor = resolve_bound_child(&store)
            .map(|c| c.username)
            .unwrap_or_else(|| "tablet".to_string());
        let _ = store.append_audit(severity, &actor, action.trim(), details.trim());
    }

    fn read_identity(&self) -> (String, String, String, DevicePlatform) {
        let store = self.store.lock().expect("spoke store lock");
        let id = store
            .get_setting(SETTING_DEVICE_ID)
            .ok()
            .flatten()
            .unwrap_or_else(|| "vesper-mobile".to_string());
        let name = store
            .get_setting(SETTING_DEVICE_NAME)
            .ok()
            .flatten()
            .unwrap_or_else(|| "Vesper Tablet".to_string());
        let ver = store
            .get_setting(SETTING_APP_VERSION)
            .ok()
            .flatten()
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
        let plat = store
            .get_setting(SETTING_PLATFORM)
            .ok()
            .flatten()
            .map(|s| DevicePlatform::parse_str(&s))
            .unwrap_or(DevicePlatform::Android);
        (id, name, ver, plat)
    }
}

pub fn canonical_mobile_app_key(platform: DevicePlatform, package_id: &str) -> String {
    let trimmed = package_id.trim();
    match platform {
        DevicePlatform::Android => {
            format!("android:{}", trimmed.strip_prefix("android:").unwrap_or(trimmed))
        }
        DevicePlatform::Ipados | DevicePlatform::Ios => {
            format!("ios:{}", trimmed.strip_prefix("ios:").unwrap_or(trimmed))
        }
        _ => format!("desktop:{}", trimmed.strip_prefix("desktop:").unwrap_or(trimmed)),
    }
}

fn synthetic_mobile_uid(username: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for b in username.as_bytes() {
        hash ^= u32::from(*b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    MOBILE_UID_BASE + (hash % 500_000)
}

fn ensure_local_child(store: &Store, username: &str, display_name: &str) -> Result<ChildRecord, String> {
    if let Ok(Some(existing)) = store.get_child_by_username(username) {
        return Ok(existing);
    }
    let mut uid = synthetic_mobile_uid(username);
    while store.get_child_by_uid(uid).ok().flatten().is_some() {
        uid = uid.saturating_add(1);
    }
    store
        .add_child(uid, username, display_name)
        .map_err(|e| e.to_string())
}

fn resolve_bound_child(store: &Store) -> Option<ChildRecord> {
    if let Ok(Some(bound)) = store.get_setting(SETTING_BOUND_USERNAME) {
        let trimmed = bound.trim();
        if !trimmed.is_empty()
            && let Ok(Some(c)) = store.get_child_by_username(trimmed)
        {
            return Some(c);
        }
    }
    let list = store.list_children().ok()?;
    if list.len() == 1 {
        list.into_iter().next()
    } else {
        None
    }
}

fn total_active_secs(store: &Store, child: &ChildRecord, today: NaiveDate) -> u64 {
    let local = store.active_secs_on_date(child.uid, today).unwrap_or(0);
    let remote = store
        .other_devices_active_secs(&child.username, "", today)
        .unwrap_or(0);
    local.saturating_add(remote)
}

fn best_matching_rule<'a>(
    rules: &'a [AppRule],
    package_id: &str,
    category: Option<&str>,
    platform: DevicePlatform,
) -> Option<&'a AppRule> {
    let mut best: Option<(u8, &'a AppRule)> = None;
    for r in rules {
        let score = match r.match_type {
            AppMatchType::AndroidPackage if platform == DevicePlatform::Android => {
                r.match_value.eq_ignore_ascii_case(package_id).then_some(5)
            }
            AppMatchType::AppleBundleId
                if matches!(platform, DevicePlatform::Ipados | DevicePlatform::Ios) =>
            {
                r.match_value.eq_ignore_ascii_case(package_id).then_some(5)
            }
            AppMatchType::Flatpak | AppMatchType::DesktopId => {
                r.match_value.eq_ignore_ascii_case(package_id).then_some(3)
            }
            AppMatchType::Category => category
                .is_some_and(|c| c.eq_ignore_ascii_case(&r.match_value))
                .then_some(1),
            _ => None,
        };
        if let Some(s) = score {
            let replace = match best {
                None => true,
                Some((prev_s, prev_r)) => {
                    s > prev_s
                        || (s == prev_s
                            && action_priority(r.action) > action_priority(prev_r.action))
                }
            };
            if replace {
                best = Some((s, r));
            }
        }
    }
    best.map(|(_, r)| r)
}

fn action_priority(a: AppAction) -> u8 {
    match a {
        AppAction::Block => 3,
        AppAction::Limit => 2,
        AppAction::Allow => 1,
    }
}

fn effective_focus<Tz: TimeZone>(
    store: &Store,
    uid: u32,
    now_local: &DateTime<Tz>,
    holiday_today: bool,
) -> (bool, bool, Option<String>, Option<DateTime<Utc>>) {
    let now_utc = now_local.to_utc();
    let manual = store.get_child_focus(uid, now_utc).unwrap_or_default();
    if manual.active {
        return (true, manual.pause_budget, manual.reason, manual.until);
    }
    let windows = store.list_focus_windows(uid).unwrap_or_default();
    if let Some(fw) = active_focus_window(&windows, now_local, holiday_today) {
        let until = window_end_utc(now_local, &fw.window);
        return (true, fw.pause_budget, Some(fw.label.clone()), Some(until));
    }
    (false, false, None, None)
}

fn end_of_local_day_utc<Tz: TimeZone>(now_local: &DateTime<Tz>) -> DateTime<Utc> {
    let tomorrow = now_local
        .date_naive()
        .succ_opt()
        .unwrap_or_else(|| now_local.date_naive());
    let naive = tomorrow.and_hms_opt(0, 0, 0).expect("midnight");
    now_local
        .timezone()
        .from_local_datetime(&naive)
        .earliest()
        .map(|d| d.to_utc())
        .unwrap_or_else(|| now_local.to_utc() + ChronoDuration::hours(24))
}

fn effective_screen_time_grant_mins<Tz: TimeZone>(
    store: &Store,
    child: &ChildRecord,
    requested_mins: u32,
    now_local: &DateTime<Tz>,
) -> u32 {
    let today = now_local.date_naive();
    let today_s = today.format("%Y-%m-%d").to_string();
    let now_utc = now_local.to_utc();
    let holiday = store
        .get_child_holiday_date(child.uid)
        .ok()
        .flatten()
        .as_deref()
        == Some(today_s.as_str());
    let schedules = store.get_schedules(child.uid).unwrap_or_default();
    let grants = store.active_grants(child.uid, now_utc).unwrap_or_default();
    let active_secs = total_active_secs(store, child, today);
    let dec = evaluate_access_with_holiday(
        child,
        &schedules,
        active_secs,
        &grants,
        now_local.clone(),
        holiday,
    );
    let Some(base) = dec.daily_limit_secs else {
        return requested_mins;
    };
    let total_budget = base.saturating_add(dec.bonus_secs_today);
    let deficit_secs = active_secs.saturating_sub(total_budget);
    let deficit_mins = deficit_secs.div_ceil(60) as u32;
    requested_mins
        .saturating_add(deficit_mins)
        .min(MAX_GRANT_MINUTES.saturating_mul(2))
}

fn downtime_bypass_expires_at<Tz: TimeZone>(
    store: &Store,
    child: &ChildRecord,
    grant_mins: u32,
    now_local: &DateTime<Tz>,
) -> DateTime<Utc> {
    let today_s = now_local.date_naive().format("%Y-%m-%d").to_string();
    let now_utc = now_local.to_utc();
    let holiday = store
        .get_child_holiday_date(child.uid)
        .ok()
        .flatten()
        .as_deref()
        == Some(today_s.as_str());
    let schedules = store.get_schedules(child.uid).unwrap_or_default();
    let grants = store.active_grants(child.uid, now_utc).unwrap_or_default();
    let rem = effective_window_remaining_secs(&schedules, &grants, now_local.clone(), holiday)
        .unwrap_or(0);
    now_utc + ChronoDuration::seconds(rem as i64) + ChronoDuration::minutes(i64::from(grant_mins))
}

fn maybe_extend_downtime_for_grant<Tz: TimeZone>(
    store: &Store,
    child: &ChildRecord,
    minutes: u32,
    now_local: &DateTime<Tz>,
    granted_by: &str,
    reason: Option<String>,
) -> Option<Grant> {
    let today_s = now_local.date_naive().format("%Y-%m-%d").to_string();
    let now_utc = now_local.to_utc();
    let holiday = store
        .get_child_holiday_date(child.uid)
        .ok()
        .flatten()
        .as_deref()
        == Some(today_s.as_str());
    let schedules = store.get_schedules(child.uid).unwrap_or_default();
    let grants = store.active_grants(child.uid, now_utc).unwrap_or_default();
    let win_rem = effective_window_remaining_secs(&schedules, &grants, now_local.clone(), holiday)?;
    let desired = u64::from(minutes) * 60;
    if win_rem >= desired {
        return None;
    }
    let expires_at = now_utc + ChronoDuration::seconds(desired as i64);
    store
        .add_grant(NewGrant {
            child_uid: child.uid,
            kind: GrantKind::DowntimeBypass,
            delta_mins: minutes,
            target: None,
            granted_by,
            reason,
            expires_at,
        })
        .ok()
}

fn normalize_hub_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return Err("Hub URL must start with https:// or http://".to_string());
    }
    if trimmed.len() > 256 || trimmed.chars().any(char::is_whitespace) {
        return Err("Hub URL is invalid".to_string());
    }
    Ok(trimmed.to_string())
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{hash_pin, seal_pairing_grant};
    use crate::protocol::{
        ALL_DAYS_MASK, ChildPolicyBundle, DaySchedule, LockReason, PairingGrantPayload, WebRule,
    };

    fn sample_apps() -> Vec<MobileInstalledApp> {
        vec![
            MobileInstalledApp {
                package_id: "com.android.chrome".into(),
                label: "Chrome".into(),
                category: Some("browsers".into()),
                is_browser: true,
            },
            MobileInstalledApp {
                package_id: "com.mattermost.rn".into(),
                label: "Mattermost".into(),
                category: Some("chat".into()),
                is_browser: false,
            },
            MobileInstalledApp {
                package_id: "com.mojang.minecraftpe".into(),
                label: "Minecraft".into(),
                category: Some("games".into()),
                is_browser: false,
            },
        ]
    }

    #[test]
    fn blocks_browsers_while_allowing_mattermost_and_syncs_pin_unlocks() {
        let engine = SpokeEngine::open_in_memory(
            "tablet-1",
            "Kids Tablet",
            DevicePlatform::Android,
            "0.15.2",
        )
        .unwrap();
        engine
            .configure_manual_pairing(
                "https://hub.example.ts.net:8443",
                "super-secret-sync-token-1234",
                Some("Kids Tablet"),
                Some("alex"),
            )
            .unwrap();

        let pin_hash = hash_pin("246824").unwrap();
        let now = Utc::now();
        let hub_resp = SyncHeartbeatResponse {
            hub_time: now,
            parent_pin_hash: Some(pin_hash),
            children: vec![ChildPolicyBundle {
                username: "alex".into(),
                display_name: "Alex".into(),
                enabled: true,
                manual_lock_until: None,
                schedules: vec![DaySchedule {
                    day_mask: ALL_DAYS_MASK,
                    daily_limit_mins: Some(60),
                    allowed_windows: vec![],
                }],
                app_rules: vec![
                    AppRule {
                        id: "r-browsers".into(),
                        child_uid: 1001,
                        label: "All Browsers".into(),
                        match_type: AppMatchType::Category,
                        match_value: "browsers".into(),
                        action: AppAction::Block,
                        daily_limit_mins: None,
                        allowed_day_mask: None,
                        allowed_window: None,
                    },
                    AppRule {
                        id: "r-mm".into(),
                        child_uid: 1001,
                        label: "Mattermost".into(),
                        match_type: AppMatchType::AndroidPackage,
                        match_value: "com.mattermost.rn".into(),
                        action: AppAction::Allow,
                        daily_limit_mins: None,
                        allowed_day_mask: None,
                        allowed_window: None,
                    },
                ],
                web_policy: WebFilterPolicy {
                    enabled: true,
                    dns_server: Some("1.1.1.3".into()),
                    dns_hostname: Some("family.cloudflare-dns.com".into()),
                    block_doh_dot: true,
                    apply_browser_policies: true,
                    force_safe_search: true,
                    disable_incognito: true,
                    disable_devtools: false,
                    blocked_domains: vec!["bad.example".into()],
                    allowed_domains: vec![],
                },
                active_grants: vec![],
                other_devices_active_secs: 20 * 60,
                remote_enabled: false,
                focus_until: None,
                focus_pause_budget: false,
                focus_reason: None,
                holiday_date: None,
                focus_windows: vec![],
                time_bank_mins: 30,
                web_rules: [
                    ("tiktok.com", WebRuleAction::Block, None),
                    ("no-end.example", WebRuleAction::Pause, None),
                    ("later.example", WebRuleAction::Pause, Some(now + ChronoDuration::hours(1))),
                    ("over.example", WebRuleAction::Pause, Some(now - ChronoDuration::hours(1))),
                ]
                .into_iter()
                .map(|(domain, action, paused_until)| WebRule {
                    id: domain.into(),
                    child_uid: 1001,
                    domain: domain.into(),
                    action,
                    daily_limit_mins: None,
                    paused_until,
                    created_at: now,
                })
                .collect(),
                other_devices_app_usage: vec![],
                fun_time: Default::default(),
                fun_time_rule_ids: vec![],
                has_pending_request: false,
                request_cooldown: None,
                local_ai: Default::default(),
            }],
            pending_maint_jobs: vec![],
            remote_keys: None,
            acked_pin_unlock_ids: vec![],
            resolved_requests: vec![],
            acked_bank_redemption_ids: vec![],
            acked_maint_job_ids: vec![],
            redirect_hub_url: None,
            hub_pin: None,
            local_ai_host: None,
        };

        let apps = sample_apps();
        let applied = engine
            .apply_heartbeat_response_json(&serde_json::to_string(&hub_resp).unwrap(), &apps)
            .unwrap();
        assert!(applied.state.paired);
        assert!(applied.state.block_all_browsers);
        assert_eq!(applied.state.blocked_packages, vec!["com.android.chrome"]);
        assert_eq!(applied.state.access.remaining_secs, Some(40 * 60));
        assert_eq!(
            applied.state.web_policy.dns_hostname.as_deref(),
            Some("family.cloudflare-dns.com")
        );
        for (domain, blocked) in [("tiktok.com", true), ("no-end.example", true), ("later.example", true), ("over.example", false)] {
            assert_eq!(applied.state.effective_blocked_domains.iter().any(|d| d == domain), blocked, "{domain}");
        }

        // Tick 30s in Mattermost -> active_secs_today increases from 1200 to 1230.
        let ticked = engine.record_tick(
            30,
            true,
            Some("com.mattermost.rn"),
            Some("Mattermost"),
            Some("chat"),
            &apps,
        );
        assert_eq!(ticked.access.active_secs_today, 20 * 60 + 30);

        // Parent PIN unlock for browsers temporarily unblocks Chrome and queues pin_unlocks.
        engine
            .verify_parent_pin_unlock("246824", 30, Some("category:browsers"))
            .unwrap();
        let after_pin = engine.evaluate_state(&apps);
        assert!(!after_pin.block_all_browsers);
        assert!(after_pin.blocked_packages.is_empty());

        let hb = engine
            .build_heartbeat_payload(&apps, true, Some("192.168.1.55"))
            .unwrap();
        let parsed_hb: SyncHeartbeatRequest = serde_json::from_str(&hb.body_json).unwrap();
        assert_eq!(parsed_hb.platform, DevicePlatform::Android);
        assert_eq!(parsed_hb.pin_unlocks.len(), 1);
        assert_eq!(parsed_hb.installed_apps.len(), 3);
        assert_eq!(
            parsed_hb.installed_apps[0].match_type,
            AppMatchType::AndroidPackage
        );
    }

    #[test]
    fn six_digit_code_pairing_flow_roundtrips_and_activates_spoke() {
        let engine = SpokeEngine::open_in_memory(
            "tablet-2",
            "Kids Tablet 2",
            DevicePlatform::Android,
            "0.15.2",
        )
        .unwrap();
        let ann1 = engine
            .build_pair_announce_json("lan", Some("192.168.1.99"), Some("maya"), Some("Maya"))
            .unwrap();
        let parsed: PairAnnounceBody = serde_json::from_str(&ann1).unwrap();
        assert_eq!(parsed.platform, DevicePlatform::Android);
        assert!(parsed.commitment.is_empty());

        let challenge_json = r#"{"status":"challenge","hub_name":"Family Hub"}"#;
        let code_display = match engine.handle_pair_poll_json(challenge_json).unwrap() {
            PairPollOutcome::Challenge {
                code_display,
                hub_name,
            } => {
                assert_eq!(hub_name, "Family Hub");
                code_display
            }
            other => panic!("expected challenge, got {other:?}"),
        };

        let pin = format!("sha256//{}=", "A".repeat(43));
        let digits: String = code_display.chars().filter(|c| c.is_ascii_digit()).collect();
        let nonce = engine.pairing_nonce();
        let sealed = seal_pairing_grant(
            &nonce,
            "0123456789abcdef0123456789abcdef",
            &digits,
            &PairingGrantPayload {
                hub_url: "http://192.168.1.10:8480".into(),
                sync_token: "sync-secret-token-abcdef123456".into(),
                device_name: "Maya Tablet".into(),
                kids: vec!["maya".into()],
                hub_pin: Some(pin.clone()),
            },
        )
        .unwrap();
        let poll_approved = serde_json::to_string(&PairPollResponse {
            status: "approved".into(),
            grant: Some(sealed),
            hub_name: None,
        })
        .unwrap();
        match engine.handle_pair_poll_json(&poll_approved).unwrap() {
            PairPollOutcome::Approved {
                hub_url,
                device_name,
                kids,
            } => {
                assert_eq!(hub_url, "http://192.168.1.10:8480");
                assert_eq!(device_name, "Maya Tablet");
                assert_eq!(kids, vec!["maya"]);
            }
            other => panic!("expected approved, got {other:?}"),
        }

        let state = engine.evaluate_state(&[]);
        assert!(state.paired);
        assert_eq!(state.bound_username.as_deref(), Some("maya"));

        // The key came with the pairing, so the first sync is already encrypted.
        let hb = engine.build_heartbeat_payload(&[], true, None).unwrap();
        assert_eq!(hb.endpoint_url, "https://192.168.1.10:8480/api/sync/heartbeat");
        assert_eq!(hb.hub_pin.as_ref(), Some(&pin));
        // The key belongs to that address. A new address offers its own with the next sync.
        engine.update_hub_url("http://192.168.1.20:8480").unwrap();
        let hb = engine.build_heartbeat_payload(&[], true, None).unwrap();
        assert_eq!((hb.endpoint_url.as_str(), hb.hub_pin), ("http://192.168.1.20:8480/api/sync/heartbeat", None));
        let reply = serde_json::json!({ "hub_time": Utc::now(), "parent_pin_hash": null, "children": [], "hub_pin": pin }).to_string();
        let offered = engine.apply_heartbeat_response_json(&reply, &[]).unwrap().offered_hub.unwrap();
        engine.trust_hub_pin(&offered.hub_url, &offered.pin).unwrap();
        assert_eq!(engine.build_heartbeat_payload(&[], true, None).unwrap().hub_pin, Some(pin));
        assert_eq!(engine.apply_heartbeat_response_json(&reply, &[]).unwrap().offered_hub, None);
        assert_eq!(state.device_name, "Maya Tablet");
    }

    #[test]
    fn a_tablet_set_up_for_an_unknown_child_offers_the_picker() {
        let engine = SpokeEngine::open_in_memory("tablet-4", "Tablet", DevicePlatform::Android, "0.18.1").unwrap();
        engine.configure_manual_pairing("https://hub.example.ts.net:8443", "super-secret-sync-token-1234", None, Some("alxe")).unwrap();
        assert_eq!(engine.evaluate_state(&[]).bound_username.as_deref(), Some("alxe"), "shown until the first sync");
        let child = |username: &str| serde_json::json!({
            "username": username, "display_name": username, "enabled": true, "manual_lock_until": null, "app_rules": [], "active_grants": [],
            "schedules": [{ "day_mask": 127, "daily_limit_mins": 45, "allowed_windows": [] }], "web_policy": WebFilterPolicy::default(), "other_devices_active_secs": 0,
        });
        let sync = |children: Vec<serde_json::Value>| {
            let reply = serde_json::json!({ "hub_time": Utc::now(), "parent_pin_hash": null, "children": children });
            engine.apply_heartbeat_response_json(&reply.to_string(), &[]).unwrap().state
        };
        let state = sync(vec![child("alex"), child("leo")]);
        assert_eq!((state.bound_username, state.available_children.len()), (None, 2));

        engine.set_bound_child("alex").unwrap();
        assert_eq!(engine.evaluate_state(&[]).access.remaining_secs, Some(45 * 60));
        // The Hub removes or renames that child later.
        assert_eq!(sync(vec![child("leo"), child("mia")]).bound_username, None);
    }

    #[test]
    fn enforces_offline_lock_and_time_bank_redemption() {
        let engine = SpokeEngine::open_in_memory(
            "tablet-3",
            "Kids Tablet 3",
            DevicePlatform::Android,
            "0.15.2",
        )
        .unwrap();
        engine
            .configure_manual_pairing(
                "http://192.168.1.10:8480",
                "super-secret-sync-token-1234",
                None,
                Some("sam"),
            )
            .unwrap();
        let hub_resp = SyncHeartbeatResponse {
            hub_time: Utc::now(),
            parent_pin_hash: None,
            children: vec![ChildPolicyBundle {
                username: "sam".into(),
                display_name: "Sam".into(),
                enabled: true,
                manual_lock_until: None,
                schedules: vec![DaySchedule {
                    day_mask: ALL_DAYS_MASK,
                    daily_limit_mins: Some(30),
                    allowed_windows: vec![],
                }],
                app_rules: vec![],
                web_policy: WebFilterPolicy::default(),
                active_grants: vec![],
                other_devices_active_secs: 30 * 60,
                remote_enabled: false,
                focus_until: None,
                focus_pause_budget: false,
                focus_reason: None,
                holiday_date: None,
                focus_windows: vec![],
                time_bank_mins: 45,
                web_rules: vec![],
                other_devices_app_usage: vec![],
                fun_time: Default::default(),
                fun_time_rule_ids: vec![],
                has_pending_request: false,
                request_cooldown: None,
                local_ai: Default::default(),
            }],
            pending_maint_jobs: vec![],
            remote_keys: None,
            acked_pin_unlock_ids: vec![],
            resolved_requests: vec![],
            acked_bank_redemption_ids: vec![],
            acked_maint_job_ids: vec![],
            redirect_hub_url: None,
            hub_pin: None,
            local_ai_host: None,
        };
        let res = engine
            .apply_heartbeat_response_json(&serde_json::to_string(&hub_resp).unwrap(), &[])
            .unwrap();
        assert!(!res.state.access.allowed);
        assert_eq!(
            res.state.access.lock_reason,
            Some(LockReason::DailyLimitReached)
        );

        let left = engine.redeem_time_bank(15).unwrap();
        assert_eq!(left, 30);
        let after = engine.evaluate_state(&[]);
        assert!(after.access.allowed);
        assert_eq!(after.access.remaining_secs, Some(15 * 60));
    }

    #[test]
    fn app_limits_and_focus_mode_match_the_laptop_rules() {
        let games = |action, daily_limit_mins| AppRule {
            id: "r-games".into(), child_uid: 1001, label: "All Games".into(), match_type: AppMatchType::Category, match_value: "games".into(),
            action, daily_limit_mins, allowed_day_mask: None, allowed_window: None,
        };
        // Evaluates a tablet with 10 minutes of Minecraft already played on a laptop and 40 on the tablet.
        let check = |app_rules: Vec<AppRule>, focus: bool, unlock: Option<&str>| {
            let engine = SpokeEngine::open_in_memory("tablet-4", "Kids Tablet 4", DevicePlatform::Android, "0.18.1").unwrap();
            engine.configure_manual_pairing("http://192.168.1.10:8480", "super-secret-sync-token-1234", None, Some("sam")).unwrap();
            let now = Utc::now();
            let resp = serde_json::json!({
                "hub_time": now, "parent_pin_hash": null, "pending_maint_jobs": [],
                "children": [{
                    "username": "sam", "display_name": "Sam", "enabled": true, "manual_lock_until": null,
                    "schedules": [{ "day_mask": ALL_DAYS_MASK, "daily_limit_mins": null, "allowed_windows": [] }],
                    "app_rules": app_rules, "web_policy": WebFilterPolicy::default(), "other_devices_active_secs": 600,
                    "focus_until": focus.then(|| now + ChronoDuration::hours(2)),
                    "active_grants": unlock.iter().map(|t| serde_json::json!({
                        "id": "g1", "child_uid": 1001, "kind": "app_unlock", "target": t, "delta_mins": 30,
                        "expires_at": now + ChronoDuration::minutes(30), "granted_by": "parent", "reason": null, "created_at": now,
                    })).collect::<Vec<_>>(),
                    "other_devices_app_usage": [{
                        "date": Local::now().date_naive().format("%Y-%m-%d").to_string(), "app_key": "android:com.mojang.minecraftpe",
                        "app_label": "Minecraft", "category": "games", "active_secs": 600, "blocked_attempts": 0,
                    }],
                }],
            });
            let apps = sample_apps();
            engine.apply_heartbeat_response_json(&resp.to_string(), &apps).unwrap();
            {
                let store = engine.store.lock().unwrap();
                let uid = resolve_bound_child(&store).unwrap().uid;
                store.record_app_usage(uid, Local::now().date_naive(), "android:com.mojang.minecraftpe", "Minecraft", Some("games"), 40 * 60).unwrap();
            }
            engine.evaluate_state(&apps).app_decisions.into_iter().find(|d| d.label == "Minecraft").unwrap()
        };

        // Time on this tablet counts once, plus time on other devices: 60 - (40 + 10) = 10 minutes left.
        let limited = check(vec![games(AppAction::Limit, Some(60))], false, None);
        assert_eq!((limited.allowed, limited.used_secs_today, limited.remaining_secs), (true, 50 * 60, Some(10 * 60)));
        assert_eq!(check(vec![], false, None).used_secs_today, 50 * 60);

        // Focus Mode pauses games with or without a limit, unless a parent allowed or unlocked them.
        assert!(!check(vec![], true, None).allowed);
        assert!(!check(vec![games(AppAction::Limit, Some(60))], true, None).allowed);
        assert!(check(vec![games(AppAction::Allow, None)], true, None).allowed);
        assert!(check(vec![], true, Some("android:com.mojang.minecraftpe")).allowed);
        assert!(check(vec![games(AppAction::Limit, Some(60))], true, Some("category:games")).allowed);
        assert!(!check(vec![], true, Some("android:com.example.other")).allowed);
    }

    #[test]
    fn tablet_games_use_fun_time_and_its_websites_close_with_it() {
        let engine = SpokeEngine::open_in_memory("tablet-5", "Kids Tablet 5", DevicePlatform::Android, "0.18.1").unwrap();
        engine.configure_manual_pairing("http://192.168.1.10:8480", "super-secret-sync-token-1234", None, Some("sam")).unwrap();
        let now = Utc::now();
        let resp = serde_json::json!({
            "hub_time": now, "parent_pin_hash": null, "pending_maint_jobs": [],
            "children": [{
                "username": "sam", "display_name": "Sam", "enabled": true, "manual_lock_until": null, "active_grants": [],
                "schedules": [{ "day_mask": ALL_DAYS_MASK, "daily_limit_mins": null, "allowed_windows": [] }],
                "app_rules": [{ "id": "a1", "child_uid": 1, "label": "All Games", "match_type": "category", "match_value": "games", "action": "limit", "daily_limit_mins": 10 }],
                "web_rules": [
                    { "id": "w1", "child_uid": 1, "domain": "youtube.com", "action": "limit", "daily_limit_mins": 10, "created_at": now },
                    { "id": "w2", "child_uid": 1, "domain": "chess.com", "action": "limit", "daily_limit_mins": 10, "created_at": now },
                ],
                "fun_time": { "weekday_mins": 10, "weekend_mins": 10 }, "fun_time_rule_ids": ["a1", "w1"],
                "web_policy": WebFilterPolicy::default(), "other_devices_active_secs": 0,
                "other_devices_app_usage": [{
                    "date": Local::now().date_naive().to_string(), "app_key": FUN_TIME_KEY, "app_label": "Fun time",
                    "category": FUN_TIME, "active_secs": 540, "blocked_attempts": 0,
                }],
            }],
        });
        let apps = sample_apps();
        engine.apply_heartbeat_response_json(&resp.to_string(), &apps).unwrap();
        let play = |secs| {
            let state = engine.record_tick_at(secs, true, Some("com.mojang.minecraftpe"), Some("Minecraft"), Some("games"), &apps, Local::now());
            let game = state.app_decisions.into_iter().find(|d| d.label == "Minecraft").unwrap();
            (game.allowed, game.remaining_secs, game.request_target, state.effective_blocked_domains)
        };
        assert_eq!(play(30), (true, Some(30), FUN_TIME_KEY.into(), vec![]));
        assert_eq!(play(30), (false, Some(0), FUN_TIME_KEY.into(), vec!["youtube.com".into()]));
    }
}
