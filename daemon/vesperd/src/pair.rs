use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tracing::{debug, info, warn};
pub use vesper_common::crypto::{
    compute_commitment, format_pair_code, generate_pair_code_digits, normalize_pair_code,
    open_pairing_grant, seal_pairing_grant,
};
use vesper_common::auth::PeerIdentity;
use vesper_common::crypto::generate_random_hex;
use vesper_common::db::is_plain_host;
pub use vesper_common::discovery::DISCOVERY_UDP_PORT;
use vesper_common::discovery::{discover_lan_hubs_tcp, discover_lan_hubs_udp, discover_tailscale_hubs};
pub use vesper_common::protocol::{
    PairAnnounceBody, PairLocalDecisionBody, PairPollResponse, PairingGrantPayload, SealedGrant,
};
use vesper_common::protocol::{CandidateAccount, DevicePlatform, ErrorCode, Event, Request, Response, SpokePairCodeInfo, UnclaimedDevice};
use vesper_common::is_hidden;

use crate::local_ai::sanitize_label;
use crate::maint::probe_local_maint_status;
use crate::setup::discover_spoke_accounts;
use crate::state::{DEFAULT_LOCAL_WEB_PORT, DaemonState};
use crate::sync::constant_time_eq;

pub const PAIR_CODE_TTL_SECS: u64 = 10 * 60;
const CHALLENGE_TTL_SECS: i64 = 5 * 60;
const UNCLAIMED_TTL_SECS: i64 = 90;
const MAX_UNCLAIMED_DEVICES: usize = 32;
const MAX_CODE_ATTEMPTS: u8 = 5;
/// Shorter than the 16 seconds the tray waits for a command.
const ACCEPT_ANSWER_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Debug, Clone, Default)]
pub struct ChallengeOptions {
    pub device_name: Option<String>,
    /// `None` until a parent chooses.
    pub kids: Option<Vec<String>>,
    pub prefer_lan: bool,
}

#[derive(Debug, Clone)]
struct Challenge {
    hub_name: String,
    pending_poll: bool,
    expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
struct PendingUnclaimed {
    device: UnclaimedDevice,
    nonce: String,
    commitment: String,
    challenge: Option<Challenge>,
    challenge_options: ChallengeOptions,
    approved_grant: Option<SealedGrant>,
}

impl PendingUnclaimed {
    fn is_visible(&self) -> bool {
        self.approved_grant.is_none() && self.device.attempts_remaining > 0
    }

    fn end_challenge(&mut self) {
        self.challenge = None;
        self.device.challenged = false;
    }

    /// Starts over with a new commitment, or an empty one until the computer sends its code.
    fn restart(&mut self, commitment: String) {
        self.device.code_ready = !commitment.is_empty();
        self.device.attempts_remaining = MAX_CODE_ATTEMPTS;
        self.commitment = commitment;
        self.approved_grant = None;
    }

    /// Seals the grant when the code is right. A wrong code returns `None` and uses up an attempt.
    fn try_code(&mut self, digits: &str, payload: &PairingGrantPayload) -> Result<Option<SealedGrant>, (u16, String)> {
        if !constant_time_eq(&compute_commitment(&self.nonce, digits), &self.commitment) {
            self.device.attempts_remaining = self.device.attempts_remaining.saturating_sub(1);
            return Ok(None);
        }
        seal_pairing_grant(&self.nonce, &generate_random_hex(16), digits, payload)
            .map(Some)
            .map_err(|e| (500, e))
    }
}

#[derive(Debug, Default)]
pub struct HubPairingRegistry {
    entries: HashMap<String, PendingUnclaimed>,
}

impl HubPairingRegistry {
    fn prune(&mut self, now: DateTime<Utc>) {
        self.entries
            .retain(|_, e| (now - e.device.last_seen).num_seconds() <= UNCLAIMED_TTL_SECS);
        for e in self.entries.values_mut() {
            if e.challenge.as_ref().is_some_and(|c| c.expires_at <= now) {
                e.end_challenge();
            }
        }
    }

    fn visible_count(&self) -> usize {
        self.entries.values().filter(|e| e.is_visible()).count()
    }

    fn find(&mut self, device_id: &str) -> Result<&mut PendingUnclaimed, (u16, String)> {
        self.prune(Utc::now());
        self.entries
            .get_mut(device_id.trim())
            .ok_or_else(|| (404, format!("unclaimed computer '{device_id}' not found or expired")))
    }

    pub fn record_announcement(&mut self, body: PairAnnounceBody) -> Result<(bool, usize), String> {
        let device_id = body.device_id.trim();
        if device_id.len() > 96 || !is_plain_host(device_id) {
            return Err("invalid device_id".to_string());
        }
        let commitment = body.commitment.trim().to_string();
        let has_commit = !commitment.is_empty();
        if !is_hex_len(&body.nonce, 16, 64) || (has_commit && !is_hex_len(&commitment, 64, 64)) {
            return Err("invalid pairing nonce or commitment".to_string());
        }
        let now = Utc::now();
        self.prune(now);

        if !self.entries.contains_key(device_id) && self.entries.len() >= MAX_UNCLAIMED_DEVICES {
            return Err("too many pending unclaimed devices".to_string());
        }

        let device = UnclaimedDevice {
            device_id: device_id.to_string(),
            hostname: sanitize_label(&body.hostname, "kids-pc", 64),
            version: sanitize_label(&body.version, "unknown", 24),
            distro: sanitize_label(&body.distro, "Linux", 48),
            is_omarchy: body.is_omarchy,
            platform: body.platform,
            transport: match body.transport.trim() {
                known @ ("tailscale" | "lan") => known,
                _ => "manual",
            }
            .to_string(),
            address: body.address.filter(|a| is_plain_host(a)),
            // Left out rather than shortened, which could turn one child's name into another's. On a tablet a parent
            // types the name, so it need not be one that Linux allows.
            candidate_users: body
                .candidate_users
                .into_iter()
                .chain(body.admin_users.into_iter().map(|u| CandidateAccount { admin: true, ..u }))
                .filter(|u| u.username.chars().any(char::is_alphanumeric) && u.username.chars().count() <= 32 && !u.username.chars().any(is_hidden))
                .map(|u| CandidateAccount { display_name: sanitize_label(&u.display_name, "", 64), ..u })
                .take(16)
                .collect(),
            first_seen: now,
            last_seen: now,
            attempts_remaining: MAX_CODE_ATTEMPTS,
            challenged: false,
            code_ready: has_commit,
        };
        let Some(existing) = self.entries.get_mut(device_id) else {
            let entry = PendingUnclaimed {
                device,
                nonce: body.nonce,
                commitment,
                challenge: None,
                challenge_options: ChallengeOptions::default(),
                approved_grant: None,
            };
            self.entries.insert(device_id.to_string(), entry);
            return Ok((true, self.visible_count()));
        };

        let nonce_changed = existing.nonce != body.nonce;
        let commit_changed = existing.commitment != commitment;
        let had_commit = !existing.commitment.is_empty();
        if !nonce_changed && had_commit && !has_commit && existing.challenge.is_some() {
            return Err("cannot clear pairing commitment during active challenge".to_string());
        }
        let known = &existing.device;
        existing.device = UnclaimedDevice {
            address: device.address.or_else(|| known.address.clone()),
            first_seen: known.first_seen,
            attempts_remaining: known.attempts_remaining,
            challenged: known.challenged,
            code_ready: known.code_ready,
            ..device
        };
        // Until the computer has seen a claim, a code it sends belongs to an earlier claim. Its new
        // code follows once it polls.
        let awaiting_poll = existing.challenge.as_ref().is_some_and(|c| c.pending_poll);
        let restarted = nonce_changed || (commit_changed && !awaiting_poll);
        if restarted {
            existing.nonce = body.nonce;
            existing.restart(commitment);
            if nonce_changed || had_commit {
                existing.end_challenge();
            }
        }
        Ok((restarted, self.visible_count()))
    }

    pub fn list_unclaimed(&mut self) -> Vec<UnclaimedDevice> {
        self.prune(Utc::now());
        let mut out: Vec<UnclaimedDevice> = self
            .entries
            .values()
            .filter(|e| e.is_visible())
            .map(|e| e.device.clone())
            .collect();
        out.sort_by(|a, b| a.hostname.cmp(&b.hostname));
        out
    }

    pub fn approve(
        &mut self,
        device_id: &str,
        raw_code: &str,
        payload: PairingGrantPayload,
    ) -> Result<(String, usize), (u16, String)> {
        let digits = normalize_pair_code(raw_code)
            .ok_or_else(|| (400, "enter the 6-digit pair code shown on the kid's computer".to_string()))?;
        let entry = self.find(device_id)?;
        if entry.device.attempts_remaining == 0 {
            return Err((
                429,
                "too many wrong pair codes — refresh the pair code on the kid's computer"
                    .to_string(),
            ));
        }
        if entry.commitment.is_empty() {
            return Err((
                409,
                "waiting for the kid's computer to generate its 6-digit code — try again in 2 seconds"
                    .to_string(),
            ));
        }
        let Some(sealed) = entry.try_code(&digits, &payload)? else {
            let msg = match entry.device.attempts_remaining {
                0 => "wrong pair code — code invalidated; run `vesperctl setup pair-code --refresh` on the kid's PC"
                    .to_string(),
                rem => format!("wrong pair code ({rem} attempt(s) remaining)"),
            };
            return Err((400, msg));
        };
        entry.approved_grant = Some(sealed);
        Ok((payload.device_name, self.visible_count()))
    }

    pub fn challenge(
        &mut self,
        device_id: &str,
        hub_name: &str,
        mut options: ChallengeOptions,
    ) -> Result<usize, (u16, String)> {
        let entry = self.find(device_id)?;
        // An older parent page doesn't say that a parent unticked everyone. It sends no children after it sent some.
        if options.kids.is_none() && entry.challenge_options.kids.is_some() {
            options.kids = Some(Vec::new());
        }
        entry.restart(String::new());
        entry.challenge = Some(Challenge {
            hub_name: sanitize_label(hub_name, "Vesper Hub", 64),
            pending_poll: true,
            expires_at: Utc::now() + chrono::Duration::seconds(CHALLENGE_TTL_SECS),
        });
        entry.challenge_options = options;
        entry.device.challenged = true;
        Ok(self.visible_count())
    }

    /// Changes what a claim under way connects, and keeps its code.
    pub fn change_options(&mut self, device_id: &str, options: ChallengeOptions) -> Result<usize, (u16, String)> {
        let entry = self.find(device_id)?;
        if entry.challenge.is_none() {
            return Err((409, "this claim has ended — click Claim again".to_string()));
        }
        entry.challenge_options = options;
        Ok(self.visible_count())
    }

    pub fn challenge_options_for(&mut self, device_id: &str) -> Option<(UnclaimedDevice, ChallengeOptions)> {
        let entry = self.find(device_id).ok()?;
        Some((entry.device.clone(), entry.challenge_options.clone()))
    }

    pub fn accept_local(
        &mut self,
        device_id: &str,
        nonce: &str,
        raw_code: &str,
        payload: PairingGrantPayload,
    ) -> Result<(SealedGrant, String, usize), (u16, String)> {
        let digits = normalize_pair_code(raw_code)
            .ok_or_else(|| (400, "invalid 6-digit code in local acceptance".to_string()))?;
        let entry = self
            .find(device_id)
            .map_err(|_| (404, "no active pairing request for this computer".to_string()))?;
        if entry.challenge.is_none() {
            return Err((403, "no active Hub claim request to accept".to_string()));
        }
        if !constant_time_eq(&entry.nonce, nonce.trim()) {
            return Err((403, "pairing nonce mismatch".to_string()));
        }
        if entry.device.attempts_remaining == 0 {
            return Err((
                429,
                "too many wrong pair codes — request a new pairing challenge from the Hub"
                    .to_string(),
            ));
        }
        if entry.commitment.is_empty() {
            return Err((
                409,
                "waiting for the kid's computer to commit its 6-digit code — try again in 2 seconds"
                    .to_string(),
            ));
        }
        let Some(sealed) = entry.try_code(&digits, &payload)? else {
            if entry.device.attempts_remaining == 0 {
                entry.end_challenge();
            }
            return Err((403, "pairing code commitment mismatch".to_string()));
        };
        self.entries.remove(device_id.trim());
        Ok((sealed, payload.device_name, self.visible_count()))
    }

    pub fn reject_local(&mut self, device_id: &str, nonce: &str) -> Result<usize, (u16, String)> {
        let entry = self.find(device_id).map_err(|_| (404, "device not found".to_string()))?;
        if !constant_time_eq(&entry.nonce, nonce.trim()) {
            return Err((403, "pairing nonce mismatch".to_string()));
        }
        entry.end_challenge();
        entry.commitment.clear();
        entry.device.code_ready = false;
        Ok(self.visible_count())
    }

    pub fn poll(&mut self, device_id: &str, nonce: &str) -> PairPollResponse {
        let mut reply = PairPollResponse { status: "pending".to_string(), grant: None, hub_name: None };
        let Ok(entry) = self.find(device_id) else { return reply };
        if !constant_time_eq(&entry.nonce, nonce.trim()) {
            return reply;
        }
        if let Some(grant) = entry.approved_grant.take() {
            self.entries.remove(device_id.trim());
            reply.status = "approved".to_string();
            reply.grant = Some(grant);
        } else if let Some(challenge) = entry.challenge.as_mut().filter(|c| c.pending_poll) {
            challenge.pending_poll = false;
            reply.status = "challenge".to_string();
            reply.hub_name = Some(challenge.hub_name.clone());
        }
        reply
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalPairDecision {
    Accept,
    Reject,
}

#[derive(Debug, Clone)]
pub struct LocalPairSession {
    pub code_digits: Option<String>,
    pub nonce: String,
    pub code_expires_at: Option<Instant>,
    pub manual_hub_urls: Vec<String>,
    /// `None` until the first search ends.
    pub discovered_hubs: Option<Vec<String>>,
    pub challenge_hub_name: Option<String>,
    pub challenge_hub_url: Option<String>,
    pub pending_decision: Option<LocalPairDecision>,
}

impl LocalPairSession {
    pub fn fresh() -> Self {
        Self {
            code_digits: None,
            nonce: generate_random_hex(16),
            code_expires_at: None,
            manual_hub_urls: Vec::new(),
            discovered_hubs: None,
            challenge_hub_name: None,
            challenge_hub_url: None,
            pending_decision: None,
        }
    }

    pub fn active_code(&self) -> Option<&str> {
        let exp = self.code_expires_at?;
        if exp > Instant::now() {
            self.code_digits.as_deref()
        } else {
            None
        }
    }

    pub fn ensure_code(&mut self, force_new: bool) -> String {
        if !force_new && let Some(existing) = self.active_code() {
            return existing.to_string();
        }
        self.new_code(PAIR_CODE_TTL_SECS)
    }

    fn new_code(&mut self, ttl_secs: u64) -> String {
        let code = generate_pair_code_digits();
        self.code_digits = Some(code.clone());
        self.code_expires_at = Some(Instant::now() + Duration::from_secs(ttl_secs));
        code
    }

    pub fn activate_challenge(&mut self, hub_name: String, hub_url: String) -> String {
        self.challenge_hub_name = Some(hub_name);
        self.challenge_hub_url = Some(hub_url);
        self.pending_decision = None;
        self.new_code(CHALLENGE_TTL_SECS as u64)
    }

    pub fn clear_challenge(&mut self) {
        self.code_digits = None;
        self.code_expires_at = None;
        self.challenge_hub_name = None;
        self.challenge_hub_url = None;
        self.pending_decision = None;
    }

    pub fn remaining_secs(&self) -> u64 {
        self.code_expires_at
            .map(|e| e.saturating_duration_since(Instant::now()).as_secs())
            .unwrap_or(0)
    }

    pub fn to_info(&self, eligible: bool, reason: Option<String>) -> SpokePairCodeInfo {
        if !eligible {
            return SpokePairCodeInfo { reason, ..Default::default() };
        }
        let rem = self.remaining_secs();
        let active_code = (rem > 0)
            .then(|| self.code_digits.as_deref().map(format_pair_code))
            .flatten();
        SpokePairCodeInfo {
            eligible: true,
            expires_in_secs: rem,
            discovered_hubs: self.discovered_hubs.clone().unwrap_or_default(),
            searching: self.discovered_hubs.is_none(),
            reason: active_code
                .is_none()
                .then(|| "Ready to pair — click Claim on your parent Hub to generate a code".to_string()),
            challenge_hub_name: self.challenge_hub_name.clone().filter(|_| active_code.is_some()),
            code: active_code,
        }
    }
}

fn is_hex_len(raw: &str, min_len: usize, max_len: usize) -> bool {
    let s = raw.trim();
    s.len() >= min_len && s.len() <= max_len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Spawns the lightweight LAN UDP discovery responder on the Hub (`8481/udp`).
/// Replies only when this host is eligible to act as a Hub and LAN access is enabled.
pub fn spawn_hub_udp_responder(state: Arc<DaemonState>) {
    tokio::spawn(async move {
        let socket = match UdpSocket::bind(SocketAddr::V4(SocketAddrV4::new(
            Ipv4Addr::UNSPECIFIED,
            DISCOVERY_UDP_PORT,
        )))
        .await
        {
            Ok(s) => {
                info!(port = DISCOVERY_UDP_PORT, "listening for LAN spoke discovery beacons");
                s
            }
            Err(e) => {
                warn!("could not bind UDP discovery responder on :{DISCOVERY_UDP_PORT}: {e}");
                return;
            }
        };

        let mut buf = [0u8; 512];
        loop {
            let Ok((len, peer)) = socket.recv_from(&mut buf).await else {
                continue;
            };
            if !state.can_accept_spoke_pairing() {
                continue;
            }
            let web = state.get_web_access_status();
            if !web.lan_enabled {
                continue;
            }
            let Some(lan_url) = web.lan_urls.first() else {
                continue;
            };
            let Ok(req) = serde_json::from_slice::<Value>(&buf[..len]) else {
                continue;
            };
            if req.get("vesper_discover").is_none() {
                continue;
            }
            let reply = serde_json::json!({
                "vesper_hub": true,
                "device_name": state.effective_device_name(),
                "hub_url": lan_url,
            });
            if let Ok(bytes) = serde_json::to_vec(&reply) {
                let _ = socket.send_to(&bytes, peer).await;
            }
        }
    });
}

/// Opens the grant that a Hub sealed with this computer's code, and starts syncing with that Hub.
fn join_hub(state: &DaemonState, nonce: &str, code: &str, sealed: &SealedGrant) -> bool {
    let grant = match open_pairing_grant(nonce, code, sealed) {
        Ok(grant) => grant,
        Err(e) => {
            warn!("rejected invalid pairing grant: {e}");
            return false;
        }
    };
    info!(hub = %grant.hub_url, name = %grant.device_name, kids = ?grant.kids, "received authenticated pairing grant from Hub; activating Spoke mode");
    if let Err(e) = state.activate_paired_spoke(&grant) {
        warn!("failed to activate paired Spoke: {e}");
        return false;
    }
    state.emit_event(Event::UnclaimedDevicesChanged { count: 0 });
    true
}

/// Accepts the Hub's request and waits for its answer, so a refusal reaches the person who accepted.
/// The pairing loop asks the Hub, because it would announce this computer again while it joins.
pub async fn accept(state: &DaemonState, peer: &PeerIdentity) -> Response {
    let mut answer = state.subscribe_pair_answer();
    let accepted = state.handle_request(peer, Request::AcceptPairingChallenge);
    if matches!(accepted, Response::Ok { .. })
        && let Ok(Ok(())) = tokio::time::timeout(ACCEPT_ANSWER_TIMEOUT, answer.changed()).await
        && let Some(why) = answer.borrow_and_update().clone()
    {
        return Response::err(ErrorCode::Conflict, why);
    }
    accepted
}

async fn accept_on_hub(state: &DaemonState, hub_url: &str, nonce: &str, code: Option<String>) -> Result<(), String> {
    let code = code.ok_or("The code ran out. Claim this computer on the Hub again.")?;
    let body = PairLocalDecisionBody { device_id: state.sync.device_id.clone(), nonce: nonce.to_string(), code: Some(code.clone()) };
    let body = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
    let headers = [("Content-Type", "application/json".to_string())];
    let url = format!("{hub_url}/api/pair/local-accept");
    let (status, reply, _) = vesper_common::http_client::curl_request_raw("POST", &url, 5, &headers, None, None, None, Some(&body))
        .await
        .map_err(|e| format!("The Hub did not answer: {e}"))?;
    if status != 200 {
        let reply: Value = serde_json::from_slice(&reply).unwrap_or_default();
        return Err(format!("The Hub says: {}", sanitize_label(reply["error"].as_str().unwrap_or(""), "not now", 160)));
    }
    let sealed = serde_json::from_slice::<PairPollResponse>(&reply).ok().and_then(|r| r.grant);
    if sealed.is_some_and(|sealed| join_hub(state, nonce, &code, &sealed)) {
        Ok(())
    } else {
        Err("The Hub's answer could not be used. Claim this computer on the Hub again.".to_string())
    }
}

/// Background task running on an unclaimed machine that discovers Hubs on Home Wi-Fi (LAN)
/// and Tailscale, announces its commitment + candidate accounts, and polls until approved.
pub fn spawn_unclaimed_pairing_loop(state: Arc<DaemonState>) {
    tokio::spawn(async move {
        let mut wakeup = state.subscribe_pair_wakeup();
        let mut cached_lan_sweep: (Instant, Vec<(String, String)>) =
            (Instant::now() - Duration::from_secs(600), Vec::new());
        let mut cached_ts_hubs: (Instant, Vec<(String, String)>) =
            (Instant::now() - Duration::from_secs(600), Vec::new());
        let mut cached_commit: Option<(String, String, String)> = None;

        loop {
            if !state.is_unclaimed_for_pairing() {
                // Already claimed as owner or paired as Hub/Spoke; sleep until woken (if ever).
                if wakeup.changed().await.is_err() {
                    return;
                }
                continue;
            }

            // Handle any pending Accept / Reject decision clicked locally on this kid's PC.
            if let Some((decision, hub_url, nonce, maybe_code)) = state.take_local_pair_decision() {
                match decision {
                    LocalPairDecision::Accept => {
                        let joined = accept_on_hub(&state, &hub_url, &nonce, maybe_code).await;
                        if let Err(why) = &joined {
                            warn!("pairing with {hub_url} was accepted here but did not happen: {why}");
                        }
                        let done = joined.is_ok();
                        state.answer_pair_accept(joined.err());
                        if done {
                            continue;
                        }
                    }
                    LocalPairDecision::Reject => {
                        let body = PairLocalDecisionBody {
                            device_id: state.sync.device_id.clone(),
                            nonce,
                            code: None,
                        };
                        let _ = vesper_common::http_client::http_post_json_unit(
                            &format!("{hub_url}/api/pair/local-reject"),
                            4,
                            &body,
                        )
                        .await;
                    }
                }
            }

            let (code_digits_opt, nonce, manual_urls) = state.local_pair_params();

            let mut targets: Vec<(String, &str, String)> = Vec::new(); // (url, transport, label)
            let mut seen_urls: HashSet<String> = HashSet::new();
            let mut add_target = |url: &str, transport, name: Option<&str>, via: &str| {
                let clean = url.trim_end_matches('/').to_string();
                if seen_urls.insert(clean.clone()) {
                    let label = format!("{} ({via})", name.unwrap_or(&clean));
                    targets.push((clean, transport, label));
                }
            };

            for u in manual_urls {
                add_target(&u, "manual", None, "Manual");
            }

            // 1. Home Wi-Fi (LAN) discovery: UDP broadcast (fast when no client UFW) + UFW-safe outbound TCP :8480 probe.
            let mut lan_hubs = discover_lan_hubs_udp().await;
            if lan_hubs.is_empty() {
                if cached_lan_sweep.0.elapsed() >= Duration::from_secs(20) {
                    let found = discover_lan_hubs_tcp(DEFAULT_LOCAL_WEB_PORT).await;
                    cached_lan_sweep = (Instant::now(), found);
                }
                lan_hubs = cached_lan_sweep.1.clone();
            } else {
                cached_lan_sweep = (Instant::now(), lan_hubs.clone());
            }
            for (hub_url, hub_name) in &lan_hubs {
                add_target(hub_url, "lan", Some(hub_name), "Home Wi-Fi");
            }

            // 2. Tailscale peer Hub discovery (refreshed every 30s)
            if cached_ts_hubs.0.elapsed() >= Duration::from_secs(30) {
                let found = discover_tailscale_hubs().await;
                cached_ts_hubs = (Instant::now(), found);
            }
            for (hub_url, hub_name) in &cached_ts_hubs.1 {
                add_target(hub_url, "tailscale", Some(hub_name), "Tailscale");
            }

            let labels: Vec<String> = targets.iter().map(|(_, _, l)| l.clone()).collect();
            state.update_discovered_hubs(labels);

            if !targets.is_empty() {
                let maint = probe_local_maint_status(
                    &state.sync.device_id,
                    &state.effective_device_name(),
                    None,
                    None,
                );
                let (candidates, admins) = discover_spoke_accounts();
                let (ssh_host, lan_ip) = state.local_ssh_host_and_lan_ip();
                let mut active_code = code_digits_opt;
                let mut commitment = match (&active_code, cached_commit.as_ref()) {
                    (Some(c), Some((n, cc, com))) if n == &nonce && cc == c => com.clone(),
                    (Some(c), _) => {
                        let com = compute_commitment(&nonce, c);
                        cached_commit = Some((nonce.clone(), c.clone(), com.clone()));
                        com
                    }
                    (None, _) => String::new(),
                };

                for (hub_url, transport, _) in &targets {
                    let addr = if *transport == "tailscale" {
                        ssh_host.clone().or_else(|| lan_ip.clone())
                    } else {
                        lan_ip.clone().or_else(|| ssh_host.clone())
                    };
                    let body = PairAnnounceBody {
                        device_id: state.sync.device_id.clone(),
                        hostname: state.effective_device_name(),
                        version: env!("CARGO_PKG_VERSION").to_string(),
                        distro: maint.distro.clone(),
                        is_omarchy: maint.is_omarchy,
                        platform: DevicePlatform::Linux,
                        transport: transport.to_string(),
                        address: addr.clone(),
                        candidate_users: candidates.clone(),
                        admin_users: admins.clone(),
                        nonce: nonce.clone(),
                        commitment: commitment.clone(),
                    };

                    if let Err(e) =
                        vesper_common::http_client::http_post_json_unit(&format!("{hub_url}/api/pair/announce"), 4, &body)
                            .await
                    {
                        debug!(hub = %hub_url, "pair announce failed: {e}");
                        continue;
                    }

                    let poll_url = format!(
                        "{hub_url}/api/pair/poll?device_id={}&nonce={nonce}",
                        state.sync.device_id
                    );
                    if let Ok(poll) =
                        vesper_common::http_client::http_get_json::<PairPollResponse>(&poll_url, 3).await
                    {
                        if poll.status == "challenge" {
                            let hub_name = sanitize_label(poll.hub_name.as_deref().unwrap_or(""), "Vesper Hub", 64);
                            let (fresh_digits, display_code, expires_in_secs) =
                                state.activate_incoming_pair_challenge(&hub_name, hub_url);
                            let fresh_commit = compute_commitment(&nonce, &fresh_digits);
                            cached_commit = Some((nonce.clone(), fresh_digits.clone(), fresh_commit.clone()));
                            active_code = Some(fresh_digits);
                            commitment = fresh_commit.clone();

                            // Immediately announce the fresh on-demand commitment back to this Hub.
                            let commit_body = PairAnnounceBody { commitment: fresh_commit, ..body };
                            let _ = vesper_common::http_client::http_post_json_unit(
                                &format!("{hub_url}/api/pair/announce"),
                                4,
                                &commit_body,
                            )
                            .await;

                            info!(hub = %hub_name, "Hub requested pairing; generated on-demand 6-digit code");
                            state.emit_event(Event::PairCodeRequested {
                                code: display_code,
                                hub_name,
                                expires_in_secs,
                            });
                        } else if poll.status == "approved"
                            && let Some(sealed) = poll.grant
                            && let Some(ref code_digits) = active_code
                            && join_hub(&state, &nonce, code_digits, &sealed)
                        {
                            break;
                        }
                    }
                }
            }

            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                res = wakeup.changed() => {
                    if res.is_err() {
                        return;
                    }
                    // Force fresh LAN TCP sweep & Tailscale scan on explicit wakeup
                    cached_lan_sweep.0 = Instant::now() - Duration::from_secs(600);
                    cached_ts_hubs.0 = Instant::now() - Duration::from_secs(600);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_and_open_grant_authenticates_code_and_detects_tampering() {
        let nonce = "0123456789abcdef0123456789abcdef";
        let hub_nonce = "fedcba9876543210fedcba9876543210";
        let code = "482917";
        let grant = PairingGrantPayload {
            hub_url: "http://192.168.1.10:8480".to_string(),
            sync_token: "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6".to_string(),
            device_name: "alex-laptop".to_string(),
            kids: vec!["alex".to_string()],
            hub_pin: None,
        };

        let sealed = seal_pairing_grant(nonce, hub_nonce, code, &grant).expect("seal");
        // Ciphertext must not contain plaintext token.
        assert!(!sealed.ciphertext_hex.contains(&grant.sync_token));

        let opened = open_pairing_grant(nonce, code, &sealed).expect("open");
        assert_eq!(opened, grant);

        // Wrong code must fail authentication.
        assert!(open_pairing_grant(nonce, "000000", &sealed).is_err());

        // Tampered ciphertext must fail MAC verification.
        let mut tampered = sealed.clone();
        tampered.ciphertext_hex.replace_range(0..2, "ff");
        if tampered.ciphertext_hex == sealed.ciphertext_hex {
            tampered.ciphertext_hex.replace_range(0..2, "00");
        }
        assert!(open_pairing_grant(nonce, code, &tampered).is_err());
    }

    #[test]
    fn hub_registry_rate_limits_wrong_codes_and_delivers_single_use_grant() {
        let mut reg = HubPairingRegistry::default();
        let nonce = "abcdef0123456789abcdef0123456789".to_string();
        let code = "654321";
        let commitment = compute_commitment(&nonce, code);

        let (is_new, count) = reg
            .record_announcement(PairAnnounceBody {
                device_id: "kid-pc-1".to_string(),
                hostname: "alex-laptop".to_string(),
                version: "0.6.0".to_string(),
                distro: "Arch Linux".to_string(),
                is_omarchy: true,
                platform: DevicePlatform::Linux,
                transport: "lan".to_string(),
                address: Some("192.168.1.42".to_string()),
                candidate_users: vec![CandidateAccount {
                    username: "alex".to_string(),
                    uid: 1001,
                    display_name: "Alex".to_string(),
                    admin: false,
                    password_locked: false,
                    account_expired: false,
                    input_group: false,
                }],
                admin_users: vec![],
                nonce: nonce.clone(),
                commitment,
            })
            .expect("announce");
        assert!(is_new);
        assert_eq!(count, 1);

        let grant = PairingGrantPayload {
            hub_url: "http://192.168.1.10:8480".to_string(),
            sync_token: "super-secret-token-1234567890".to_string(),
            device_name: "alex-laptop".to_string(),
            kids: vec!["alex".to_string()],
            hub_pin: None,
        };

        // Wrong code decrements attempts_remaining.
        let err = reg.approve("kid-pc-1", "111-111", grant.clone()).unwrap_err();
        assert_eq!(err.0, 400);
        assert_eq!(reg.list_unclaimed()[0].attempts_remaining, 4);

        // Correct code succeeds and queues single-use sealed grant.
        let (name, rem) = reg.approve("kid-pc-1", "654-321", grant.clone()).expect("approve");
        assert_eq!(name, "alex-laptop");
        assert_eq!(rem, 0);

        // Wrong nonce poll returns pending; matching nonce delivers grant once.
        assert_eq!(reg.poll("kid-pc-1", "0000000000000000").status, "pending");
        let delivered = reg.poll("kid-pc-1", &nonce);
        assert_eq!(delivered.status, "approved");
        let opened = open_pairing_grant(&nonce, code, &delivered.grant.unwrap()).expect("open");
        assert_eq!(opened, grant);

        // Second poll returns pending (single-use!).
        assert_eq!(reg.poll("kid-pc-1", &nonce).status, "pending");
    }

    #[test]
    fn accept_local_requires_commitment_and_blocks_commitment_clearing_or_swap() {
        let mut reg = HubPairingRegistry::default();
        let nonce = "0123456789abcdef0123456789abcdef".to_string();
        let make_announce = |commitment: String| PairAnnounceBody {
            device_id: "kid-pc-sec".to_string(),
            hostname: "alex-laptop".to_string(),
            version: "0.13.0".to_string(),
            distro: "Arch Linux".to_string(),
            is_omarchy: true,
            platform: DevicePlatform::Linux,
            transport: "lan".to_string(),
            address: Some("192.168.1.42".to_string()),
            candidate_users: vec![CandidateAccount {
                username: "alex".to_string(),
                uid: 1001,
                display_name: "Alex".to_string(),
                admin: false,
                password_locked: false,
                account_expired: false,
                input_group: false,
            }],
            admin_users: vec![],
            nonce: nonce.clone(),
            commitment,
        };
        let grant = PairingGrantPayload {
            hub_url: "http://192.168.1.10:8480".to_string(),
            sync_token: "secret-hub-sync-token-0123456789".to_string(),
            device_name: "Alex Laptop".to_string(),
            kids: vec!["alex".to_string()],
            hub_pin: None,
        };

        // 1. Idle announce (empty commitment) + Hub challenge: accept_local MUST fail until committed.
        reg.record_announcement(make_announce(String::new())).expect("idle announce");
        reg.challenge("kid-pc-sec", "parent-hub", ChallengeOptions::default()).expect("challenge");
        let err = reg.accept_local("kid-pc-sec", &nonce, "123456", grant.clone()).unwrap_err();
        assert_eq!(err.0, 409);

        // 2. Spoke polls, then posts its legitimate on-demand commitment while challenge is active.
        assert_eq!(reg.poll("kid-pc-sec", &nonce).status, "challenge");
        let spoke_code = "482917";
        let spoke_commit = compute_commitment(&nonce, spoke_code);
        reg.record_announcement(make_announce(spoke_commit)).expect("commit announce");

        // 3. Attacker tries to clear existing.commitment to "" during the active challenge -> rejected!
        assert!(reg.record_announcement(make_announce(String::new())).is_err());
        // Attacker trying an arbitrary code still fails with 403 commitment mismatch.
        let err = reg.accept_local("kid-pc-sec", &nonce, "999999", grant.clone()).unwrap_err();
        assert_eq!(err.0, 403);

        // 4. Attacker tries to swap commitment to their own code -> invalidates the active challenge!
        let attacker_code = "111222";
        let attacker_commit = compute_commitment(&nonce, attacker_code);
        reg.record_announcement(make_announce(attacker_commit)).expect("commit swap clears challenge");
        let err = reg.accept_local("kid-pc-sec", &nonce, attacker_code, grant.clone()).unwrap_err();
        assert_eq!(err.0, 403);

        // 5. Fresh challenge clears stale commitment, then legitimate commit + matching code succeeds.
        reg.challenge("kid-pc-sec", "parent-hub", ChallengeOptions::default()).expect("re-challenge");
        assert_eq!(reg.accept_local("kid-pc-sec", &nonce, attacker_code, grant.clone()).unwrap_err().0, 409);
        assert_eq!(reg.poll("kid-pc-sec", &nonce).status, "challenge");
        let fresh_code = "739204";
        reg.record_announcement(make_announce(compute_commitment(&nonce, fresh_code))).expect("fresh commit");
        let (sealed, name, rem) = reg.accept_local("kid-pc-sec", &nonce, fresh_code, grant.clone()).expect("legit accept");
        assert_eq!((name.as_str(), rem), ("Alex Laptop", 0));
        assert_eq!(open_pairing_grant(&nonce, fresh_code, &sealed).expect("open"), grant);
    }

    #[test]
    fn checks_ids_and_addresses_of_new_computers() {
        let mut reg = HubPairingRegistry::default();
        let mut announce = |device_id: &str, address: &str| {
            let body = serde_json::json!({ "device_id": device_id, "hostname": "alex-laptop", "version": "0.18.15", "distro": "Arch Linux", "is_omarchy": true,
                "transport": "lan", "address": address, "candidate_users": [], "nonce": "00112233445566778899aabbccddeeff", "commitment": "" });
            reg.record_announcement(serde_json::from_value(body).unwrap()).map(|_| reg.list_unclaimed().into_iter().find(|d| d.device_id == device_id).unwrap().address)
        };
        // Laptops send their hostname, with six hex digits after it since v0.18.2, and tablets their Android ID.
        let released = ["alex-laptop", "Alex-Laptop.home.arpa", "alex_pc", "7", "omarchy-host", "alex-laptop-db23a8", "android-9774d56d682e", "android-tablet"];
        for id in released.map(String::from).into_iter().chain([format!("{}-db23a8", "a".repeat(64))]) {
            assert_eq!(announce(&id, "192.168.1.8").unwrap().as_deref(), Some("192.168.1.8"), "{id}");
        }
        assert_eq!(announce("alex-pc", "alex;laptop").unwrap(), None);
        for id in ["", "alex laptop", "alex;laptop", "-alex", "alex$laptop", "alex\nlaptop"] {
            assert!(announce(id, "192.168.1.8").is_err(), "{id:?}");
        }

        let long = "a".repeat(33);
        let names = ["alex", "alex.smith", "Zoë", "sam\nalex", "\u{1b}[2Ksam", "sam\u{202e}xela", "sam\u{2028}alex", "sam\u{200b}", "علی\u{200c}رضا", "", " ", "\u{200d}", long.as_str(), &long[1..]];
        let accounts: Vec<_> = names.iter().map(|n| serde_json::json!({ "username": n, "uid": 1001, "display_name": "Alex\n\u{202e}\u{2028}Smith" })).collect();
        let body = serde_json::json!({ "device_id": "alex-tablet", "hostname": "alex-tablet", "version": "0.18.15", "distro": "android", "is_omarchy": false,
            "transport": "lan", "address": null, "candidate_users": accounts, "nonce": "00112233445566778899aabbccddeeff", "commitment": "" });
        reg.record_announcement(serde_json::from_value(body).unwrap()).unwrap();
        let users = reg.list_unclaimed().into_iter().find(|d| d.device_id == "alex-tablet").unwrap().candidate_users;
        assert_eq!(users.iter().map(|u| u.username.as_str()).collect::<Vec<_>>(), ["alex", "alex.smith", "Zoë", "علی\u{200c}رضا", &long[1..]]);
        assert!(users.iter().all(|u| u.display_name == "AlexSmith"));
    }

    #[test]
    fn a_second_claim_accepts_the_code_made_for_it() {
        let mut reg = HubPairingRegistry::default();
        let nonce = "00112233445566778899aabbccddeeff".to_string();
        let announce = |commitment: String| PairAnnounceBody {
            device_id: "kid-pc-again".to_string(),
            hostname: "alex-laptop".to_string(),
            version: "0.18.7".to_string(),
            distro: "Arch Linux".to_string(),
            is_omarchy: true,
            platform: DevicePlatform::Linux,
            transport: "lan".to_string(),
            address: None,
            candidate_users: Vec::new(),
            admin_users: vec![],
            nonce: nonce.clone(),
            commitment,
        };
        let grant = PairingGrantPayload {
            hub_url: "http://192.168.1.10:8480".to_string(),
            sync_token: "secret-hub-sync-token-0123456789".to_string(),
            device_name: "Alex Laptop".to_string(),
            kids: vec!["alex".to_string()],
            hub_pin: None,
        };
        let (first, second) = ("482917", "739204");

        reg.record_announcement(announce(String::new())).unwrap();
        reg.challenge("kid-pc-again", "parent-hub", ChallengeOptions::default()).unwrap();
        assert_eq!(reg.poll("kid-pc-again", &nonce).status, "challenge");
        reg.record_announcement(announce(compute_commitment(&nonce, first))).unwrap();
        // The parent clicks Claim again. The laptop's next round announces the first code before it polls.
        reg.challenge("kid-pc-again", "parent-hub", ChallengeOptions::default()).unwrap();
        reg.record_announcement(announce(compute_commitment(&nonce, first))).unwrap();
        assert_eq!(reg.poll("kid-pc-again", &nonce).status, "challenge");
        reg.record_announcement(announce(compute_commitment(&nonce, second))).unwrap();

        assert_eq!(reg.accept_local("kid-pc-again", &nonce, first, grant.clone()).unwrap_err().0, 403, "the first code is gone");
        let (sealed, _, _) = reg.accept_local("kid-pc-again", &nonce, second, grant.clone()).expect("Accept & Connect works");
        assert_eq!(open_pairing_grant(&nonce, second, &sealed).unwrap(), grant);
    }

    #[test]
    fn accept_local_rate_limits_wrong_codes_and_revokes_challenge() {
        let mut reg = HubPairingRegistry::default();
        let nonce = "fedcba9876543210fedcba9876543210".to_string();
        let code = "551199";
        let grant = PairingGrantPayload {
            hub_url: "http://192.168.1.10:8480".to_string(),
            sync_token: "secret-hub-sync-token-abcdef".to_string(),
            device_name: "Sam PC".to_string(),
            kids: vec!["sam".to_string()],
            hub_pin: None,
        };
        reg.record_announcement(PairAnnounceBody {
            device_id: "kid-pc-rl".to_string(),
            hostname: "sam-pc".to_string(),
            version: "0.13.0".to_string(),
            distro: "Arch Linux".to_string(),
            is_omarchy: true,
            platform: DevicePlatform::Linux,
            transport: "lan".to_string(),
            address: Some("192.168.1.43".to_string()),
            candidate_users: vec![],
            admin_users: vec![],
            nonce: nonce.clone(),
            commitment: String::new(),
        })
        .expect("announce");
        reg.challenge("kid-pc-rl", "parent-hub", ChallengeOptions::default()).expect("challenge");
        assert_eq!(reg.poll("kid-pc-rl", &nonce).status, "challenge");
        reg.record_announcement(PairAnnounceBody {
            device_id: "kid-pc-rl".to_string(),
            hostname: "sam-pc".to_string(),
            version: "0.13.0".to_string(),
            distro: "Arch Linux".to_string(),
            is_omarchy: true,
            platform: DevicePlatform::Linux,
            transport: "lan".to_string(),
            address: Some("192.168.1.43".to_string()),
            candidate_users: vec![],
            admin_users: vec![],
            nonce: nonce.clone(),
            commitment: compute_commitment(&nonce, code),
        })
        .expect("commit");

        for _ in 0..MAX_CODE_ATTEMPTS {
            let err = reg.accept_local("kid-pc-rl", &nonce, "000000", grant.clone()).unwrap_err();
            assert_eq!(err.0, 403);
        }
        // After MAX_CODE_ATTEMPTS wrong guesses, challenge is revoked even for the real code.
        let err = reg.accept_local("kid-pc-rl", &nonce, code, grant).unwrap_err();
        assert_eq!(err.0, 403);
    }

    #[test]
    fn wrong_codes_and_refused_claims_need_a_new_code_from_the_computer() {
        let mut reg = HubPairingRegistry::default();
        let nonces = ["00112233445566778899aabbccddeeff", "ffeeddccbbaa99887766554433221100"];
        let announce = |nonce: &str, commitment: String, address: Option<&str>| PairAnnounceBody {
            device_id: "kid-pc-new".to_string(),
            hostname: "alex-laptop".to_string(),
            version: "0.18.10".to_string(),
            distro: "Arch Linux".to_string(),
            is_omarchy: true,
            platform: DevicePlatform::Linux,
            transport: "lan".to_string(),
            address: address.map(str::to_string),
            candidate_users: Vec::new(),
            admin_users: vec![],
            nonce: nonce.to_string(),
            commitment,
        };
        let grant = PairingGrantPayload {
            hub_url: "http://192.168.1.10:8480".to_string(),
            sync_token: "secret-hub-sync-token-0123456789".to_string(),
            device_name: "Alex Laptop".to_string(),
            kids: vec!["alex".to_string()],
            hub_pin: None,
        };
        let code = "482917";

        // Before the computer sends a code there is nothing to check a guess against.
        assert_eq!(reg.record_announcement(announce(nonces[0], String::new(), Some("192.168.1.42"))), Ok((true, 1)));
        assert_eq!(reg.approve("kid-pc-new", code, grant.clone()).unwrap_err().0, 409);

        // Five wrong codes hide the computer, and then even the right code is refused.
        reg.record_announcement(announce(nonces[0], compute_commitment(nonces[0], code), None)).unwrap();
        assert_eq!(reg.list_unclaimed()[0].address.as_deref(), Some("192.168.1.42"), "a later announcement keeps the address");
        for left in (0..MAX_CODE_ATTEMPTS).rev() {
            assert_eq!(reg.approve("kid-pc-new", "000000", grant.clone()).unwrap_err().0, 400);
            assert_eq!(reg.list_unclaimed().first().map_or(0, |d| d.attempts_remaining), left);
        }
        assert!(reg.list_unclaimed().is_empty());
        assert_eq!(reg.approve("kid-pc-new", code, grant.clone()).unwrap_err().0, 429);

        // A new session on the computer starts over.
        assert_eq!(reg.record_announcement(announce(nonces[1], compute_commitment(nonces[1], code), None)), Ok((true, 1)));
        assert_eq!(reg.list_unclaimed()[0].attempts_remaining, MAX_CODE_ATTEMPTS);

        // Refusing on the computer ends the claim, but only with that computer's session.
        assert_eq!(reg.challenge("kid-pc-new", "parent-hub", ChallengeOptions::default()), Ok(1));
        reg.poll("kid-pc-new", nonces[1]);
        reg.record_announcement(announce(nonces[1], compute_commitment(nonces[1], code), None)).unwrap();
        assert_eq!(reg.reject_local("kid-pc-new", nonces[0]).unwrap_err().0, 403);
        assert!(reg.list_unclaimed()[0].challenged);
        assert_eq!(reg.reject_local("kid-pc-new", nonces[1]), Ok(1));
        let device = reg.list_unclaimed().remove(0);
        assert!(!device.challenged && !device.code_ready);
        assert_eq!(reg.accept_local("kid-pc-new", nonces[1], code, grant.clone()).unwrap_err().0, 403);
        assert_eq!(reg.approve("kid-pc-new", code, grant).unwrap_err().0, 409);
    }
}
