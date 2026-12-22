use argon2::Argon2;
use blake2::digest::consts::U32;
use blake2::{Blake2b, Digest};
use chrono::{DateTime, Utc};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::{TcpStream, UdpSocket};
use tokio::process::Command;
use tokio::sync::Semaphore;
use tracing::{debug, info, warn};
use vesper_common::protocol::{CandidateAccount, Event, SpokePairCodeInfo, UnclaimedDevice};

use crate::maint::probe_local_maint_status;
use crate::setup::discover_spoke_accounts;
use crate::state::{DEFAULT_LOCAL_WEB_PORT, DaemonState};
use crate::sync::constant_time_eq;

pub const DISCOVERY_UDP_PORT: u16 = 8481;
pub const PAIR_CODE_TTL_SECS: u64 = 10 * 60;
const CHALLENGE_TTL_SECS: i64 = 5 * 60;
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairLocalDecisionBody {
    pub device_id: String,
    pub nonce: String,
    #[serde(default)]
    pub code: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ChallengeOptions {
    pub device_name: Option<String>,
    pub kids: Vec<String>,
    pub prefer_lan: bool,
}

#[derive(Debug, Clone)]
struct PendingUnclaimed {
    device: UnclaimedDevice,
    nonce: String,
    commitment: String,
    failed_attempts: u8,
    challenge_hub_name: Option<String>,
    challenge_pending_poll: bool,
    challenge_expires_at: Option<DateTime<Utc>>,
    challenge_options: ChallengeOptions,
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
        for e in self.entries.values_mut() {
            if e.challenge_expires_at.is_some_and(|exp| exp <= now) {
                e.challenge_hub_name = None;
                e.challenge_pending_poll = false;
                e.challenge_expires_at = None;
                e.device.challenged = false;
            }
        }
    }

    pub fn record_announcement(&mut self, body: PairAnnounceBody) -> Result<(bool, usize), String> {
        let device_id = body.device_id.trim();
        if device_id.is_empty() || device_id.len() > 96 {
            return Err("invalid device_id".to_string());
        }
        let commitment = body.commitment.trim().to_string();
        let has_commit = !commitment.is_empty();
        if !is_hex_len(&body.nonce, 16, 64) || (has_commit && !is_hex_len(&commitment, 64, 64)) {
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

        let mut notify_change = is_new;
        if let Some(existing) = self.entries.get_mut(device_id) {
            let nonce_changed = existing.nonce != body.nonce;
            let commit_changed = existing.commitment != commitment;
            let challenge_active = existing.challenge_expires_at.is_some_and(|exp| exp > now);
            if !nonce_changed && commit_changed && challenge_active && !existing.commitment.is_empty() && !has_commit {
                return Err("cannot clear pairing commitment during active challenge".to_string());
            }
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
                existing.commitment = commitment;
                existing.failed_attempts = 0;
                existing.challenge_hub_name = None;
                existing.challenge_pending_poll = false;
                existing.challenge_expires_at = None;
                existing.approved_grant = None;
                existing.device.challenged = false;
                existing.device.code_ready = has_commit;
                existing.device.attempts_remaining = MAX_CODE_ATTEMPTS;
                notify_change = true;
            } else if commit_changed {
                let had_commit = !existing.commitment.is_empty();
                existing.commitment = commitment;
                existing.failed_attempts = 0;
                existing.approved_grant = None;
                existing.device.code_ready = has_commit;
                existing.device.attempts_remaining = MAX_CODE_ATTEMPTS;
                if had_commit {
                    existing.challenge_hub_name = None;
                    existing.challenge_pending_poll = false;
                    existing.challenge_expires_at = None;
                    existing.device.challenged = false;
                }
                notify_change = true;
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
                        challenged: false,
                        code_ready: has_commit,
                    },
                    nonce: body.nonce,
                    commitment,
                    failed_attempts: 0,
                    challenge_hub_name: None,
                    challenge_pending_poll: false,
                    challenge_expires_at: None,
                    challenge_options: ChallengeOptions::default(),
                    approved_grant: None,
                },
            );
        }

        let visible_count = self
            .entries
            .values()
            .filter(|e| e.approved_grant.is_none() && e.failed_attempts < MAX_CODE_ATTEMPTS)
            .count();
        Ok((notify_change, visible_count))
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

        if entry.commitment.is_empty() {
            return Err((
                409,
                "waiting for the kid's computer to generate its 6-digit code — try again in 2 seconds"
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

    pub fn challenge(
        &mut self,
        device_id: &str,
        hub_name: &str,
        options: ChallengeOptions,
    ) -> Result<usize, (u16, String)> {
        let now = Utc::now();
        self.prune(now);
        let Some(entry) = self.entries.get_mut(device_id.trim()) else {
            return Err((
                404,
                format!("unclaimed computer '{device_id}' not found or expired"),
            ));
        };
        entry.commitment.clear();
        entry.failed_attempts = 0;
        entry.approved_grant = None;
        entry.challenge_hub_name = Some(sanitize_label(hub_name, "Vesper Hub", 64));
        entry.challenge_pending_poll = true;
        entry.challenge_expires_at = Some(now + chrono::Duration::seconds(CHALLENGE_TTL_SECS));
        entry.challenge_options = options;
        entry.device.challenged = true;
        entry.device.code_ready = false;
        entry.device.attempts_remaining = MAX_CODE_ATTEMPTS;
        let visible = self
            .entries
            .values()
            .filter(|e| e.approved_grant.is_none() && e.failed_attempts < MAX_CODE_ATTEMPTS)
            .count();
        Ok(visible)
    }

    pub fn challenge_options_for(&mut self, device_id: &str) -> Option<(UnclaimedDevice, ChallengeOptions)> {
        self.prune(Utc::now());
        self.entries
            .get(device_id.trim())
            .map(|e| (e.device.clone(), e.challenge_options.clone()))
    }

    pub fn accept_local(
        &mut self,
        device_id: &str,
        nonce: &str,
        raw_code: &str,
        payload: PairingGrantPayload,
    ) -> Result<(SealedGrant, String, usize), (u16, String)> {
        let now = Utc::now();
        self.prune(now);
        let digits = normalize_pair_code(raw_code)
            .ok_or_else(|| (400, "invalid 6-digit code in local acceptance".to_string()))?;
        let key = device_id.trim();
        let Some(entry) = self.entries.get_mut(key) else {
            return Err((404, "no active pairing request for this computer".to_string()));
        };
        if entry.challenge_expires_at.is_none_or(|exp| exp <= now) {
            return Err((403, "no active Hub claim request to accept".to_string()));
        }
        if !constant_time_eq(&entry.nonce, nonce.trim()) {
            return Err((403, "pairing nonce mismatch".to_string()));
        }
        if entry.failed_attempts >= MAX_CODE_ATTEMPTS {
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
        let expected = compute_commitment(&entry.nonce, &digits);
        if !constant_time_eq(&expected, &entry.commitment) {
            entry.failed_attempts = entry.failed_attempts.saturating_add(1);
            entry.device.attempts_remaining = MAX_CODE_ATTEMPTS.saturating_sub(entry.failed_attempts);
            if entry.failed_attempts >= MAX_CODE_ATTEMPTS {
                entry.challenge_hub_name = None;
                entry.challenge_pending_poll = false;
                entry.challenge_expires_at = None;
                entry.device.challenged = false;
            }
            return Err((403, "pairing code commitment mismatch".to_string()));
        }
        let hub_nonce = random_hex(16);
        let sealed = seal_pairing_grant(&entry.nonce, &hub_nonce, &digits, &payload)
            .map_err(|e| (500, e))?;
        let final_name = payload.device_name;
        self.entries.remove(key);
        let remaining = self
            .entries
            .values()
            .filter(|e| e.approved_grant.is_none() && e.failed_attempts < MAX_CODE_ATTEMPTS)
            .count();
        Ok((sealed, final_name, remaining))
    }

    pub fn reject_local(&mut self, device_id: &str, nonce: &str) -> Result<usize, (u16, String)> {
        self.prune(Utc::now());
        let Some(entry) = self.entries.get_mut(device_id.trim()) else {
            return Err((404, "device not found".to_string()));
        };
        if !constant_time_eq(&entry.nonce, nonce.trim()) {
            return Err((403, "pairing nonce mismatch".to_string()));
        }
        entry.challenge_hub_name = None;
        entry.challenge_pending_poll = false;
        entry.challenge_expires_at = None;
        entry.commitment.clear();
        entry.device.challenged = false;
        entry.device.code_ready = false;
        let visible = self
            .entries
            .values()
            .filter(|e| e.approved_grant.is_none() && e.failed_attempts < MAX_CODE_ATTEMPTS)
            .count();
        Ok(visible)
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
            && entry.challenge_pending_poll
        {
            entry.challenge_pending_poll = false;
            return PairPollResponse {
                status: "challenge".to_string(),
                grant: None,
                hub_name: entry.challenge_hub_name.clone(),
            };
        }
        PairPollResponse {
            status: "pending".to_string(),
            grant: None,
            hub_name: None,
        }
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
    pub discovered_hubs: Vec<String>,
    pub challenge_hub_name: Option<String>,
    pub challenge_hub_url: Option<String>,
    pub pending_decision: Option<LocalPairDecision>,
}

impl LocalPairSession {
    pub fn fresh() -> Self {
        Self {
            code_digits: None,
            nonce: random_hex(16),
            code_expires_at: None,
            manual_hub_urls: Vec::new(),
            discovered_hubs: Vec::new(),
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
        let code = generate_pair_code_digits();
        self.code_digits = Some(code.clone());
        self.code_expires_at = Some(Instant::now() + Duration::from_secs(PAIR_CODE_TTL_SECS));
        code
    }

    pub fn activate_challenge(&mut self, hub_name: String, hub_url: String) -> String {
        let code = generate_pair_code_digits();
        self.code_digits = Some(code.clone());
        self.code_expires_at = Some(Instant::now() + Duration::from_secs(CHALLENGE_TTL_SECS as u64));
        self.challenge_hub_name = Some(hub_name);
        self.challenge_hub_url = Some(hub_url);
        self.pending_decision = None;
        code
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
            return SpokePairCodeInfo {
                eligible: false,
                code: None,
                expires_in_secs: 0,
                discovered_hubs: Vec::new(),
                reason,
                challenge_hub_name: None,
            };
        }
        let rem = self.remaining_secs();
        let active_code = (rem > 0)
            .then(|| self.code_digits.as_deref().map(format_pair_code))
            .flatten();
        SpokePairCodeInfo {
            eligible: true,
            code: active_code.clone(),
            expires_in_secs: rem,
            discovered_hubs: self.discovered_hubs.clone(),
            reason: if active_code.is_none() {
                Some("Ready to pair — click Claim on your parent Hub to generate a code".to_string())
            } else {
                None
            },
            challenge_hub_name: if active_code.is_some() {
                self.challenge_hub_name.clone()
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
                        if let Some(code_digits) = maybe_code {
                            let body = PairLocalDecisionBody {
                                device_id: state.sync.device_id.clone(),
                                nonce: nonce.clone(),
                                code: Some(code_digits.clone()),
                            };
                            match vesper_common::http_client::http_post_json::<_, PairPollResponse>(
                                &format!("{hub_url}/api/pair/local-accept"),
                                5,
                                None,
                                &body,
                            )
                            .await
                            {
                                Ok(resp) if resp.status == "approved" => {
                                    if let Some(sealed) = resp.grant {
                                        match open_pairing_grant(&nonce, &code_digits, &sealed) {
                                            Ok(grant) => {
                                                info!(hub = %grant.hub_url, name = %grant.device_name, "locally accepted Hub pairing; activating Spoke mode");
                                                if let Err(e) = state.activate_paired_spoke(
                                                    &grant.hub_url, &grant.sync_token, &grant.device_name, &grant.kids,
                                                ) {
                                                    warn!("failed to activate paired Spoke: {e}");
                                                } else {
                                                    state.emit_event(Event::UnclaimedDevicesChanged { count: 0 });
                                                    continue;
                                                }
                                            }
                                            Err(e) => warn!("rejected invalid grant after local accept: {e}"),
                                        }
                                    }
                                }
                                Ok(resp) => warn!("local accept returned status={}", resp.status),
                                Err(e) => warn!("local accept request to {hub_url} failed: {e}"),
                            }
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

            let mut targets: Vec<(String, String, String)> = Vec::new(); // (url, transport, label)
            let mut seen_urls: HashSet<String> = HashSet::new();

            for u in manual_urls {
                let clean = u.trim_end_matches('/').to_string();
                if seen_urls.insert(clean.clone()) {
                    targets.push((clean.clone(), "manual".to_string(), format!("{clean} (Manual)")));
                }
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
            for (hub_url, hub_name) in lan_hubs {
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
                let candidates = discover_spoke_accounts(&empty_set);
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
                        address: addr.clone(),
                        candidate_users: candidates.clone(),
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
                            let hub_name = poll.hub_name.unwrap_or_else(|| "Vesper Hub".to_string());
                            let (fresh_digits, display_code, expires_in_secs) =
                                state.activate_incoming_pair_challenge(&hub_name, hub_url);
                            let fresh_commit = compute_commitment(&nonce, &fresh_digits);
                            cached_commit = Some((nonce.clone(), fresh_digits.clone(), fresh_commit.clone()));
                            active_code = Some(fresh_digits);
                            commitment = fresh_commit.clone();

                            // Immediately announce the fresh on-demand commitment back to this Hub.
                            let mut commit_body = body.clone();
                            commit_body.commitment = fresh_commit;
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
                        {
                            match open_pairing_grant(&nonce, code_digits, &sealed) {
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
                    // Force fresh LAN TCP sweep & Tailscale scan on explicit wakeup
                    cached_lan_sweep.0 = Instant::now() - Duration::from_secs(600);
                    cached_ts_hubs.0 = Instant::now() - Duration::from_secs(600);
                }
            }
        }
    });
}

async fn discover_lan_hubs_udp() -> Vec<(String, String)> {
    let Ok(sock) = UdpSocket::bind("0.0.0.0:0").await else {
        return Vec::new();
    };
    if sock.set_broadcast(true).is_err() {
        return Vec::new();
    }
    let probe = br#"{"vesper_discover":1}"#;
    let mut targets = vec![Ipv4Addr::BROADCAST];
    for (_, bcast) in local_lan_ipv4_subnets().await {
        if let Some(b) = bcast
            && !targets.contains(&b)
        {
            targets.push(b);
        }
    }
    for addr in targets {
        let _ = sock
            .send_to(probe, SocketAddr::V4(SocketAddrV4::new(addr, DISCOVERY_UDP_PORT)))
            .await;
    }

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let deadline = Instant::now() + Duration::from_millis(350);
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

fn is_rfc1918_lan(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168)
}

fn is_ignored_lan_iface(iface: &str) -> bool {
    iface == "lo"
        || iface.starts_with("tailscale")
        || iface.starts_with("docker")
        || iface.starts_with("br-")
        || iface.starts_with("virbr")
        || iface.starts_with("veth")
        || iface.starts_with("cni")
        || iface.starts_with("podman")
        || iface.starts_with("wg")
}

/// Returns `(local_ip, optional_broadcast_ip)` for each global RFC1918 LAN interface.
async fn local_lan_ipv4_subnets() -> Vec<(Ipv4Addr, Option<Ipv4Addr>)> {
    let Ok(output) = Command::new("ip")
        .args(["-4", "-o", "addr", "show", "scope", "global"])
        .output()
        .await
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
        if cols.len() < 4 || is_ignored_lan_iface(cols[1]) {
            continue;
        }
        let Some(cidr) = cols.get(3) else { continue };
        let Some((ip_s, _prefix_s)) = cidr.split_once('/') else { continue };
        let Ok(ip) = ip_s.parse::<Ipv4Addr>() else { continue };
        if !is_rfc1918_lan(ip) {
            continue;
        }
        let bcast = cols
            .iter()
            .position(|&tok| tok == "brd")
            .and_then(|idx| cols.get(idx + 1))
            .and_then(|s| s.parse::<Ipv4Addr>().ok());
        out.push((ip, bcast));
    }
    out
}

/// Outbound TCP discovery for Home Wi-Fi Hubs (`:8480/api/pair/hub`).
/// Unlike UDP broadcast, outbound TCP is tracked as ESTABLISHED by Linux `nf_conntrack`
/// and passes cleanly through Omarchy's default `ufw` firewall on the kid's computer.
async fn discover_lan_hubs_tcp(port: u16) -> Vec<(String, String)> {
    let local_subnets = local_lan_ipv4_subnets().await;
    let self_ips: HashSet<Ipv4Addr> = local_subnets.iter().map(|(ip, _)| *ip).collect();

    // Pass 1: Fast probe of active ARP/neighbor table entries (~100ms).
    let mut neigh_ips = Vec::new();
    if let Ok(output) = Command::new("ip").args(["-4", "neigh", "show"]).output().await
        && output.status.success()
    {
        let text = String::from_utf8_lossy(&output.stdout);
        for line in text.lines() {
            let cols: Vec<&str> = line.split_whitespace().collect();
            let Some(ip_s) = cols.first() else { continue };
            if cols.last().is_some_and(|s| *s == "FAILED") {
                continue;
            }
            if let Some(dev_idx) = cols.iter().position(|&t| t == "dev")
                && cols.get(dev_idx + 1).is_some_and(|i| is_ignored_lan_iface(i))
            {
                continue;
            }
            if let Ok(ip) = ip_s.parse::<Ipv4Addr>()
                && is_rfc1918_lan(ip)
                && !self_ips.contains(&ip)
                && !neigh_ips.contains(&ip)
            {
                neigh_ips.push(ip);
            }
        }
    }

    let found = probe_lan_tcp_candidates(&neigh_ips, port).await;
    if !found.is_empty() {
        return found;
    }

    // Pass 2: Parallel /24 RFC1918 subnet sweep (capped at 2 unique /24s, ~0.8s total).
    let mut seen_prefixes = HashSet::new();
    let mut sweep_ips = Vec::new();
    let neigh_set: HashSet<Ipv4Addr> = neigh_ips.into_iter().collect();
    for (local_ip, _) in &local_subnets {
        let [a, b, c, _] = local_ip.octets();
        if !seen_prefixes.insert((a, b, c)) {
            continue;
        }
        for host in 1u8..=254u8 {
            let candidate = Ipv4Addr::new(a, b, c, host);
            if !self_ips.contains(&candidate) && !neigh_set.contains(&candidate) {
                sweep_ips.push(candidate);
            }
        }
        if seen_prefixes.len() >= 2 {
            break;
        }
    }

    probe_lan_tcp_candidates(&sweep_ips, port).await
}

async fn probe_lan_tcp_candidates(ips: &[Ipv4Addr], port: u16) -> Vec<(String, String)> {
    if ips.is_empty() {
        return Vec::new();
    }
    let sem = Arc::new(Semaphore::new(64));
    let mut handles = Vec::with_capacity(ips.len());
    for &ip in ips {
        let permit_sem = Arc::clone(&sem);
        handles.push(tokio::spawn(async move {
            let _permit = permit_sem.acquire().await.ok()?;
            let addr = SocketAddr::V4(SocketAddrV4::new(ip, port));
            let stream = tokio::time::timeout(Duration::from_millis(220), TcpStream::connect(addr))
                .await
                .ok()?
                .ok()?;
            drop(stream);
            let base = format!("http://{ip}:{port}");
            let info = vesper_common::http_client::http_get_json::<Value>(&format!("{base}/api/pair/hub"), 2)
                .await
                .ok()?;
            if info.get("vesper_hub").and_then(Value::as_bool) == Some(true) {
                let name = info
                    .get("device_name")
                    .and_then(Value::as_str)
                    .unwrap_or("Vesper Hub")
                    .to_string();
                Some((base, name))
            } else {
                None
            }
        }));
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for h in handles {
        if let Ok(Some((url, name))) = h.await
            && seen.insert(url.clone())
        {
            out.push((url, name));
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
        if candidates.len() >= 64 {
            break;
        }
    }

    let sem = Arc::new(Semaphore::new(8));
    let mut tasks = Vec::with_capacity(candidates.len());
    for host in candidates {
        let sem = Arc::clone(&sem);
        tasks.push(tokio::spawn(async move {
            let Ok(_permit) = sem.acquire_owned().await else {
                return None;
            };
            for base in [format!("https://{host}:8443"), format!("https://{host}")] {
                if let Ok(info) =
                    vesper_common::http_client::http_get_json::<Value>(&format!("{base}/api/pair/hub"), 3).await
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
                    return Some((hub_url, name));
                }
            }
            None
        }));
    }

    let mut found = Vec::new();
    for task in tasks {
        if let Ok(Some(item)) = task.await {
            found.push(item);
        }
    }
    found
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
            transport: "lan".to_string(),
            address: Some("192.168.1.42".to_string()),
            candidate_users: vec![CandidateAccount {
                username: "alex".to_string(),
                uid: 1001,
                display_name: "Alex".to_string(),
            }],
            nonce: nonce.clone(),
            commitment,
        };
        let grant = PairingGrantPayload {
            hub_url: "http://192.168.1.10:8480".to_string(),
            sync_token: "secret-hub-sync-token-0123456789".to_string(),
            device_name: "Alex Laptop".to_string(),
            kids: vec!["alex".to_string()],
        };

        // 1. Idle announce (empty commitment) + Hub challenge: accept_local MUST fail until committed.
        reg.record_announcement(make_announce(String::new())).expect("idle announce");
        reg.challenge("kid-pc-sec", "parent-hub", ChallengeOptions::default()).expect("challenge");
        let err = reg.accept_local("kid-pc-sec", &nonce, "123456", grant.clone()).unwrap_err();
        assert_eq!(err.0, 409);

        // 2. Spoke posts its legitimate on-demand commitment while challenge is active.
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
        let fresh_code = "739204";
        reg.record_announcement(make_announce(compute_commitment(&nonce, fresh_code))).expect("fresh commit");
        let (sealed, name, rem) = reg.accept_local("kid-pc-sec", &nonce, fresh_code, grant.clone()).expect("legit accept");
        assert_eq!((name.as_str(), rem), ("Alex Laptop", 0));
        assert_eq!(open_pairing_grant(&nonce, fresh_code, &sealed).expect("open"), grant);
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
        };
        reg.record_announcement(PairAnnounceBody {
            device_id: "kid-pc-rl".to_string(),
            hostname: "sam-pc".to_string(),
            version: "0.13.0".to_string(),
            distro: "Arch Linux".to_string(),
            is_omarchy: true,
            transport: "lan".to_string(),
            address: Some("192.168.1.43".to_string()),
            candidate_users: vec![],
            nonce: nonce.clone(),
            commitment: String::new(),
        })
        .expect("announce");
        reg.challenge("kid-pc-rl", "parent-hub", ChallengeOptions::default()).expect("challenge");
        reg.record_announcement(PairAnnounceBody {
            device_id: "kid-pc-rl".to_string(),
            hostname: "sam-pc".to_string(),
            version: "0.13.0".to_string(),
            distro: "Arch Linux".to_string(),
            is_omarchy: true,
            transport: "lan".to_string(),
            address: Some("192.168.1.43".to_string()),
            candidate_users: vec![],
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
}
