use argon2::Argon2;
use blake2::digest::consts::U32;
use blake2::{Blake2b, Digest};
use chrono::{DateTime, Utc};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::net::UdpSocket;
use tokio::process::Command;
use tracing::{debug, info, warn};
use vesper_common::protocol::{CandidateAccount, Event, SpokePairCodeInfo, UnclaimedDevice};

use crate::maint::probe_local_maint_status;
use crate::setup::discover_candidate_accounts;
use crate::state::DaemonState;
use crate::sync::constant_time_eq;

pub const DISCOVERY_UDP_PORT: u16 = 8481;
pub const PAIR_CODE_TTL_SECS: u64 = 15 * 60;
const UNCLAIMED_TTL_SECS: i64 = 90;
const MAX_UNCLAIMED_DEVICES: usize = 32;
const MAX_CODE_ATTEMPTS: u8 = 5;

type Blake2b256 = Blake2b<U32>;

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
    pub transport: String,
    #[serde(default)]
    pub address: Option<String>,
    #[serde(default)]
    pub candidate_users: Vec<CandidateAccount>,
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
    #[serde(default)]
    pub grant: Option<SealedGrant>,
    #[serde(default)]
    pub hub_name: Option<String>,
}

#[derive(Debug, Clone)]
struct PendingUnclaimed {
    device: UnclaimedDevice,
    nonce: String,
    commitment: String,
    failed_attempts: u8,
    challenge_hub_name: Option<String>,
    approved_grant: Option<SealedGrant>,
}

#[derive(Debug, Default)]
pub struct HubPairingRegistry {
    entries: HashMap<String, PendingUnclaimed>,
}

impl HubPairingRegistry {
    fn prune(&mut self, now: DateTime<Utc>) {
        self.entries
            .retain(|_, e| (now - e.device.last_seen).num_seconds() <= UNCLAIMED_TTL_SECS);
    }

    pub fn record_announcement(&mut self, body: PairAnnounceBody) -> Result<(bool, usize), String> {
        let device_id = body.device_id.trim();
        if device_id.is_empty() || device_id.len() > 96 {
            return Err("invalid device_id".to_string());
        }
        if !is_hex_len(&body.nonce, 16, 64) || !is_hex_len(&body.commitment, 64, 64) {
            return Err("invalid pairing nonce or commitment".to_string());
        }
        let now = Utc::now();
        self.prune(now);

        let is_new = !self.entries.contains_key(device_id);
        if is_new && self.entries.len() >= MAX_UNCLAIMED_DEVICES {
            return Err("too many pending unclaimed devices".to_string());
        }

        let clean_hostname = sanitize_label(&body.hostname, "kids-pc", 64);
        let clean_distro = sanitize_label(&body.distro, "Linux", 48);
        let clean_version = sanitize_label(&body.version, "unknown", 24);
        let transport = match body.transport.trim() {
            "tailscale" => "tailscale",
            "lan" => "lan",
            _ => "manual",
        }
        .to_string();

        if let Some(existing) = self.entries.get_mut(device_id) {
            let nonce_changed = existing.nonce != body.nonce || existing.commitment != body.commitment;
            existing.device.hostname = clean_hostname;
            existing.device.version = clean_version;
            existing.device.distro = clean_distro;
            existing.device.is_omarchy = body.is_omarchy;
            existing.device.transport = transport;
            if body.address.is_some() {
                existing.device.address = body.address;
            }
            existing.device.candidate_users = body.candidate_users.into_iter().take(16).collect();
            existing.device.last_seen = now;
            if nonce_changed {
                existing.nonce = body.nonce;
                existing.commitment = body.commitment;
                existing.failed_attempts = 0;
                existing.challenge_hub_name = None;
                existing.approved_grant = None;
                existing.device.attempts_remaining = MAX_CODE_ATTEMPTS;
            }
        } else {
            self.entries.insert(
                device_id.to_string(),
                PendingUnclaimed {
                    device: UnclaimedDevice {
                        device_id: device_id.to_string(),
                        hostname: clean_hostname,
                        version: clean_version,
                        distro: clean_distro,
                        is_omarchy: body.is_omarchy,
                        transport,
                        address: body.address,
                        candidate_users: body.candidate_users.into_iter().take(16).collect(),
                        first_seen: now,
                        last_seen: now,
                        attempts_remaining: MAX_CODE_ATTEMPTS,
                    },
                    nonce: body.nonce,
                    commitment: body.commitment,
                    failed_attempts: 0,
                    challenge_hub_name: None,
                    approved_grant: None,
                },
            );
        }

        let visible_count = self
            .entries
            .values()
            .filter(|e| e.approved_grant.is_none() && e.failed_attempts < MAX_CODE_ATTEMPTS)
            .count();
        Ok((is_new, visible_count))
    }

    pub fn list_unclaimed(&mut self) -> Vec<UnclaimedDevice> {
        self.prune(Utc::now());
        let mut out: Vec<UnclaimedDevice> = self
            .entries
            .values()
            .filter(|e| e.approved_grant.is_none() && e.failed_attempts < MAX_CODE_ATTEMPTS)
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
        self.prune(Utc::now());
        let digits = normalize_pair_code(raw_code).ok_or_else(|| {
            (
                400,
                "enter the 6-digit pair code shown on the kid's computer".to_string(),
            )
        })?;
        let Some(entry) = self.entries.get_mut(device_id.trim()) else {
            return Err((
                404,
                format!("unclaimed computer '{device_id}' not found or expired"),
            ));
        };
        if entry.failed_attempts >= MAX_CODE_ATTEMPTS {
            return Err((
                429,
                "too many wrong pair codes — refresh the pair code on the kid's computer"
                    .to_string(),
            ));
        }

        let expected = compute_commitment(&entry.nonce, &digits);
        if !constant_time_eq(&expected, &entry.commitment) {
            entry.failed_attempts = entry.failed_attempts.saturating_add(1);
            entry.device.attempts_remaining = MAX_CODE_ATTEMPTS.saturating_sub(entry.failed_attempts);
            let rem = entry.device.attempts_remaining;
            let msg = if rem == 0 {
                "wrong pair code — code invalidated; run `vesperctl setup pair-code --refresh` on the kid's PC"
                    .to_string()
            } else {
                format!("wrong pair code ({rem} attempt(s) remaining)")
            };
            return Err((400, msg));
        }

        let hub_nonce = random_hex(16);
        let sealed = seal_pairing_grant(&entry.nonce, &hub_nonce, &digits, &payload)
            .map_err(|e| (500, e))?;
        let final_name = payload.device_name.clone();
        entry.approved_grant = Some(sealed);

        let remaining_visible = self
            .entries
            .values()
            .filter(|e| e.approved_grant.is_none() && e.failed_attempts < MAX_CODE_ATTEMPTS)
            .count();
        Ok((final_name, remaining_visible))
    }

    pub fn challenge(&mut self, device_id: &str, hub_name: &str) -> Result<(), (u16, String)> {
        self.prune(Utc::now());
        let Some(entry) = self.entries.get_mut(device_id.trim()) else {
            return Err((
                404,
                format!("unclaimed computer '{device_id}' not found or expired"),
            ));
        };
        entry.challenge_hub_name = Some(sanitize_label(hub_name, "Vesper Hub", 64));
        Ok(())
    }

    pub fn poll(&mut self, device_id: &str, nonce: &str) -> PairPollResponse {
        self.prune(Utc::now());
        let key = device_id.trim();
        let ready = self.entries.get(key).is_some_and(|e| {
            e.approved_grant.is_some() && constant_time_eq(&e.nonce, nonce.trim())
        });
        if ready
            && let Some(mut entry) = self.entries.remove(key)
            && let Some(grant) = entry.approved_grant.take()
        {
            return PairPollResponse {
                status: "approved".to_string(),
                grant: Some(grant),
                hub_name: None,
            };
        }
        if let Some(entry) = self.entries.get_mut(key)
            && constant_time_eq(&entry.nonce, nonce.trim())
            && let Some(hub_name) = entry.challenge_hub_name.take()
        {
            return PairPollResponse {
                status: "challenge".to_string(),
                grant: None,
                hub_name: Some(hub_name),
            };
        }
        PairPollResponse {
            status: "pending".to_string(),
            grant: None,
            hub_name: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct LocalPairSession {
    pub code_digits: String,
    pub nonce: String,
    pub expires_at: Instant,
    pub manual_hub_urls: Vec<String>,
    pub discovered_hubs: Vec<String>,
}

impl LocalPairSession {
    pub fn fresh() -> Self {
        Self {
            code_digits: generate_pair_code_digits(),
            nonce: random_hex(16),
            expires_at: Instant::now() + Duration::from_secs(PAIR_CODE_TTL_SECS),
            manual_hub_urls: Vec::new(),
            discovered_hubs: Vec::new(),
        }
    }

    pub fn is_active(&self) -> bool {
        self.expires_at > Instant::now()
    }

    pub fn remaining_secs(&self) -> u64 {
        self.expires_at
            .saturating_duration_since(Instant::now())
            .as_secs()
    }

    pub fn to_info(&self, eligible: bool, reason: Option<String>) -> SpokePairCodeInfo {
        if !eligible {
            return SpokePairCodeInfo {
                eligible: false,
                code: None,
                expires_in_secs: 0,
                discovered_hubs: Vec::new(),
                reason,
            };
        }
        let rem = self.remaining_secs();
        SpokePairCodeInfo {
            eligible: true,
            code: if rem > 0 {
                Some(format_pair_code(&self.code_digits))
            } else {
                None
            },
            expires_in_secs: rem,
            discovered_hubs: self.discovered_hubs.clone(),
            reason: if rem == 0 {
                Some("Pair code expired — click Refresh or run `vesperctl setup pair-code --refresh`".to_string())
            } else {
                None
            },
        }
    }
}

pub fn generate_pair_code_digits() -> String {
    let mut bytes = [0u8; 4];
    OsRng.fill_bytes(&mut bytes);
    let n = u32::from_le_bytes(bytes) % 1_000_000;
    format!("{n:06}")
}

pub fn format_pair_code(digits: &str) -> String {
    if digits.len() == 6 {
        format!("{}-{}", &digits[..3], &digits[3..])
    } else {
        digits.to_string()
    }
}

pub fn normalize_pair_code(raw: &str) -> Option<String> {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() == 6 {
        Some(digits)
    } else {
        None
    }
}

/// Derives a slow, memory-hard 32-byte pairing secret via Argon2id(code, spoke_nonce)
/// so even an active Wi-Fi sniffer capturing the commitment cannot offline-crack 6-digit codes.
fn derive_base_secret(spoke_nonce: &str, code_digits: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    // `spoke_nonce` is always 32 hex chars (>= 8 bytes required by Argon2 salt).
    let salt = if spoke_nonce.len() >= 8 {
        spoke_nonce.as_bytes()
    } else {
        b"vesper-pair-salt"
    };
    if Argon2::default()
        .hash_password_into(code_digits.as_bytes(), salt, &mut out)
        .is_err()
    {
        let mut fallback = Blake2b256::new();
        fallback.update(b"vesper-pair-fallback:");
        fallback.update(salt);
        fallback.update(code_digits.as_bytes());
        out.copy_from_slice(&fallback.finalize());
    }
    out
}

pub fn compute_commitment(nonce_hex: &str, code_digits: &str) -> String {
    let base = derive_base_secret(nonce_hex, code_digits);
    let mut hasher = Blake2b256::new();
    hasher.update(b"vesper-pair-commit-v2:");
    hasher.update(base);
    hex_encode(&hasher.finalize())
}

fn derive_key(domain: &[u8], base_secret: &[u8; 32], hub_nonce: &str) -> [u8; 32] {
    let mut hasher = Blake2b256::new();
    hasher.update(domain);
    hasher.update(b":");
    hasher.update(base_secret);
    hasher.update(b":");
    hasher.update(hub_nonce.as_bytes());
    let out = hasher.finalize();
    let mut key = [0u8; 32];
    key.copy_from_slice(&out);
    key
}

fn xor_keystream(enc_key: &[u8; 32], input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    for (idx, chunk) in input.chunks(32).enumerate() {
        let mut h = Blake2b256::new();
        h.update(b"vesper-pair-ks-v1:");
        h.update(enc_key);
        h.update((idx as u32).to_le_bytes());
        let block = h.finalize();
        for (b, k) in chunk.iter().zip(block.iter()) {
            out.push(b ^ k);
        }
    }
    out
}

fn compute_mac(mac_key: &[u8; 32], spoke_nonce: &str, hub_nonce: &str, ciphertext: &[u8]) -> String {
    let mut h = Blake2b256::new();
    h.update(b"vesper-pair-mac-v1:");
    h.update(mac_key);
    h.update(spoke_nonce.as_bytes());
    h.update(b":");
    h.update(hub_nonce.as_bytes());
    h.update(b":");
    h.update(ciphertext);
    hex_encode(&h.finalize())
}

pub fn seal_pairing_grant(
    spoke_nonce: &str,
    hub_nonce: &str,
    code_digits: &str,
    payload: &PairingGrantPayload,
) -> Result<SealedGrant, String> {
    let plain = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
    let base = derive_base_secret(spoke_nonce, code_digits);
    let enc_key = derive_key(b"vesper-pair-enc-v2", &base, hub_nonce);
    let mac_key = derive_key(b"vesper-pair-auth-v2", &base, hub_nonce);
    let ciphertext = xor_keystream(&enc_key, &plain);
    let mac_hex = compute_mac(&mac_key, spoke_nonce, hub_nonce, &ciphertext);
    Ok(SealedGrant {
        hub_nonce: hub_nonce.to_string(),
        ciphertext_hex: hex_encode(&ciphertext),
        mac_hex,
    })
}

pub fn open_pairing_grant(
    spoke_nonce: &str,
    code_digits: &str,
    sealed: &SealedGrant,
) -> Result<PairingGrantPayload, String> {
    let ciphertext = hex_decode(&sealed.ciphertext_hex)
        .ok_or_else(|| "invalid ciphertext hex in pairing grant".to_string())?;
    let base = derive_base_secret(spoke_nonce, code_digits);
    let mac_key = derive_key(b"vesper-pair-auth-v2", &base, &sealed.hub_nonce);
    let expected_mac = compute_mac(&mac_key, spoke_nonce, &sealed.hub_nonce, &ciphertext);
    if !constant_time_eq(&expected_mac, &sealed.mac_hex) {
        return Err("pairing grant authentication failed (wrong code or tampered payload)".to_string());
    }
    let enc_key = derive_key(b"vesper-pair-enc-v2", &base, &sealed.hub_nonce);
    let plain = xor_keystream(&enc_key, &ciphertext);
    serde_json::from_slice(&plain).map_err(|e| format!("invalid pairing grant payload: {e}"))
}

fn random_hex(bytes_len: usize) -> String {
    let mut buf = vec![0u8; bytes_len];
    OsRng.fill_bytes(&mut buf);
    hex_encode(&buf)
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn hex_decode(raw: &str) -> Option<Vec<u8>> {
    let s = raw.trim();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for i in (0..s.len()).step_by(2) {
        let byte = u8::from_str_radix(&s[i..i + 2], 16).ok()?;
        out.push(byte);
    }
    Some(out)
}

fn is_hex_len(raw: &str, min_len: usize, max_len: usize) -> bool {
    let s = raw.trim();
    s.len() >= min_len && s.len() <= max_len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn sanitize_label(raw: &str, fallback: &str, max_len: usize) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(max_len)
        .collect();
    if cleaned.is_empty() {
        fallback.to_string()
    } else {
        cleaned
    }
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

/// Background task running on an unclaimed machine that discovers Hubs on Home Wi-Fi (LAN)
/// and Tailscale, announces its commitment + candidate accounts, and polls until approved.
pub fn spawn_unclaimed_pairing_loop(state: Arc<DaemonState>) {
    tokio::spawn(async move {
        let mut wakeup = state.subscribe_pair_wakeup();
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

            let Some((code_digits, nonce, manual_urls)) = state.active_local_pair_params() else {
                if wakeup.changed().await.is_err() {
                    return;
                }
                continue;
            };

            let mut targets: Vec<(String, String, String)> = Vec::new(); // (url, transport, label)
            let mut seen_urls: HashSet<String> = HashSet::new();

            for u in manual_urls {
                let clean = u.trim_end_matches('/').to_string();
                if seen_urls.insert(clean.clone()) {
                    targets.push((clean.clone(), "manual".to_string(), format!("{clean} (Manual)")));
                }
            }

            // 1. LAN UDP broadcast discovery (passes outbound through ufw!)
            for (hub_url, hub_name) in discover_lan_hubs().await {
                let clean = hub_url.trim_end_matches('/').to_string();
                if seen_urls.insert(clean.clone()) {
                    targets.push((
                        clean,
                        "lan".to_string(),
                        format!("{hub_name} (Home Wi-Fi)"),
                    ));
                }
            }

            // 2. Tailscale peer Hub discovery (refreshed every 30s)
            if cached_ts_hubs.0.elapsed() >= Duration::from_secs(30) {
                let found = discover_tailscale_hubs().await;
                cached_ts_hubs = (Instant::now(), found);
            }
            for (hub_url, hub_name) in &cached_ts_hubs.1 {
                let clean = hub_url.trim_end_matches('/').to_string();
                if seen_urls.insert(clean.clone()) {
                    targets.push((
                        clean,
                        "tailscale".to_string(),
                        format!("{hub_name} (Tailscale)"),
                    ));
                }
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
                let empty_set = HashSet::new();
                let candidates = discover_candidate_accounts(&empty_set);
                let (ssh_host, lan_ip) = state.local_ssh_host_and_lan_ip();
                let commitment = match cached_commit.as_ref() {
                    Some((n, c, com)) if n == &nonce && c == &code_digits => com.clone(),
                    _ => {
                        let com = compute_commitment(&nonce, &code_digits);
                        cached_commit = Some((nonce.clone(), code_digits.clone(), com.clone()));
                        com
                    }
                };

                for (hub_url, transport, _) in &targets {
                    let addr = if transport == "tailscale" {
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
                        transport: transport.clone(),
                        address: addr,
                        candidate_users: candidates.clone(),
                        nonce: nonce.clone(),
                        commitment: commitment.clone(),
                    };

                    if let Err(e) = http_post_json(&format!("{hub_url}/api/pair/announce"), &body).await
                    {
                        debug!(hub = %hub_url, "pair announce failed: {e}");
                        continue;
                    }

                    let poll_url = format!(
                        "{hub_url}/api/pair/poll?device_id={}&nonce={nonce}",
                        state.sync.device_id
                    );
                    if let Ok(poll) = http_get_json::<PairPollResponse>(&poll_url).await {
                        if poll.status == "challenge" {
                            let info = state.get_pair_code_info(false);
                            if let Some(display_code) = info.code {
                                let hub_name = poll
                                    .hub_name
                                    .unwrap_or_else(|| "Vesper Hub".to_string());
                                info!(
                                    hub = %hub_name,
                                    "Hub requested pairing confirmation; displaying 6-digit code on screen"
                                );
                                state.emit_event(Event::PairCodeRequested {
                                    code: display_code,
                                    hub_name,
                                    expires_in_secs: info.expires_in_secs,
                                });
                            }
                        } else if poll.status == "approved"
                            && let Some(sealed) = poll.grant
                        {
                            match open_pairing_grant(&nonce, &code_digits, &sealed) {
                                Ok(grant) => {
                                    info!(
                                        hub = %grant.hub_url,
                                        name = %grant.device_name,
                                        kids = ?grant.kids,
                                        "received authenticated pairing grant from Hub; activating Spoke mode"
                                    );
                                    if let Err(e) = state.activate_paired_spoke(
                                        &grant.hub_url,
                                        &grant.sync_token,
                                        &grant.device_name,
                                        &grant.kids,
                                    ) {
                                        warn!("failed to activate paired Spoke: {e}");
                                    } else {
                                        state.emit_event(Event::UnclaimedDevicesChanged { count: 0 });
                                        break;
                                    }
                                }
                                Err(e) => warn!("rejected invalid pairing grant from {hub_url}: {e}"),
                            }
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
                    // Force fresh Tailscale scan on explicit wakeup
                    cached_ts_hubs.0 = Instant::now() - Duration::from_secs(600);
                }
            }
        }
    });
}

async fn discover_lan_hubs() -> Vec<(String, String)> {
    let Ok(sock) = UdpSocket::bind("0.0.0.0:0").await else {
        return Vec::new();
    };
    if sock.set_broadcast(true).is_err() {
        return Vec::new();
    }
    let probe = br#"{"vesper_discover":1}"#;
    let target = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::BROADCAST, DISCOVERY_UDP_PORT));
    let _ = sock.send_to(probe, target).await;

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let deadline = Instant::now() + Duration::from_millis(600);
    let mut buf = [0u8; 512];
    while Instant::now() < deadline {
        let rem = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(rem, sock.recv_from(&mut buf)).await {
            Ok(Ok((len, _))) => {
                if let Ok(val) = serde_json::from_slice::<Value>(&buf[..len])
                    && val.get("vesper_hub").and_then(Value::as_bool) == Some(true)
                    && let Some(url) = val.get("hub_url").and_then(Value::as_str)
                    && (url.starts_with("http://") || url.starts_with("https://"))
                    && seen.insert(url.to_string())
                {
                    let name = val
                        .get("device_name")
                        .and_then(Value::as_str)
                        .unwrap_or("Vesper Hub")
                        .to_string();
                    out.push((url.to_string(), name));
                }
            }
            _ => break,
        }
    }
    out
}

async fn discover_tailscale_hubs() -> Vec<(String, String)> {
    let Ok(output) = Command::new("tailscale")
        .args(["status", "--json"])
        .output()
        .await
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let Ok(val) = serde_json::from_slice::<Value>(&output.stdout) else {
        return Vec::new();
    };
    let Some(peers) = val.get("Peer").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    for peer in peers.values() {
        if peer.get("Online").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        if let Some(dns) = peer.get("DNSName").and_then(Value::as_str) {
            let host = dns.trim().trim_end_matches('.');
            if !host.is_empty() {
                candidates.push(host.to_string());
            }
        }
        if candidates.len() >= 16 {
            break;
        }
    }

    let mut found = Vec::new();
    for host in candidates {
        let base = format!("https://{host}:8443");
        if let Ok(info) = http_get_json::<Value>(&format!("{base}/api/pair/hub")).await
            && info.get("vesper_hub").and_then(Value::as_bool) == Some(true)
        {
            let name = info
                .get("device_name")
                .and_then(Value::as_str)
                .unwrap_or(&host)
                .to_string();
            let hub_url = info
                .get("hub_url")
                .and_then(Value::as_str)
                .filter(|u| u.starts_with("https://"))
                .unwrap_or(&base)
                .to_string();
            found.push((hub_url, name));
        }
    }
    found
}

async fn http_post_json<T: Serialize>(url: &str, body: &T) -> Result<(), String> {
    let payload = serde_json::to_vec(body).map_err(|e| e.to_string())?;
    let mut cmd = Command::new("curl");
    cmd.args([
        "-fsS",
        "--max-time",
        "4",
        "-X",
        "POST",
        "-H",
        "Content-Type: application/json",
        "--data-binary",
        "@-",
        "--",
        url,
    ]);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&payload).await;
    }
    let out = child.wait_with_output().await.map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

async fn http_get_json<T: serde::de::DeserializeOwned>(url: &str) -> Result<T, String> {
    let out = Command::new("curl")
        .args(["-fsS", "--max-time", "3", "--", url])
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())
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
                transport: "lan".to_string(),
                address: Some("192.168.1.42".to_string()),
                candidate_users: vec![CandidateAccount {
                    username: "alex".to_string(),
                    uid: 1001,
                    display_name: "Alex".to_string(),
                }],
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
}
