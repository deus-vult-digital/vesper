//! Which Hub is in charge, after a move or a restored backup.
//!
//! Each time a Hub takes charge it signs a higher term number with its own key, which moves with it.
//! Devices follow the highest term they have seen, and nobody acts on a term without a valid signature.

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P384_SHA384_ASN1, ECDSA_P384_SHA384_ASN1_SIGNING, EcdsaKeyPair, KeyPair, UnparsedPublicKey};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};
use vesper_common::auth::PeerIdentity;
use vesper_common::db::{DbResult, Store};
use vesper_common::protocol::{AuditSeverity, Event, Request, SignedHubTerm, SyncHeartbeatResponse, TrustedHub};

use crate::state::{DaemonState, is_local_admin};

/// Hub: its own current term.
const SETTING_HUB_TERM: &str = "sync_hub_term";
/// Hub: the newest term of another copy of it that a laptop has followed.
const SETTING_RIVAL_TERM: &str = "sync_hub_rival";
/// Laptop: the Hub's key, and the newest term it has followed. Pairing again clears both.
const SETTING_KNOWN_HUB_KEY: &str = "sync_spoke_hub_key";
const SETTING_FOLLOWED_TERM: &str = "sync_spoke_hub_term";

/// The Hub's key also signs TLS handshakes. In TLS 1.2 the other side picks the first 32 signed bytes and
/// the Hub's random number fills the next 32, so 64 fixed bytes keep a handshake from passing as a term.
const PREFIX: &[u8; 64] = b"VESPER HUB TERM v1\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";
const MAX_SIGNED: usize = 1024;
/// A P-384 public key in SPKI form: this header, then the 97-byte uncompressed point.
const SPKI_P384: [u8; 23] = [
    0x30, 0x76, 0x30, 0x10, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x05, 0x2b, 0x81, 0x04, 0x00, 0x22, 0x03, 0x62, 0x00,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubTerm {
    pub number: u64,
    /// Tells apart two Hubs that signed the same number, such as one backup restored twice.
    pub id: [u8; 16],
    /// For display only.
    pub signed_at: i64,
    pub lan_url: String,
    pub tailscale_url: String,
}

impl HubTerm {
    /// The term after `last`, or the first one. Fails past the largest number.
    pub fn after(last: Option<u64>, lan_url: &str, tailscale_url: &str) -> Result<Self, String> {
        let number = last.unwrap_or(0).checked_add(1).ok_or("this Hub can't take charge again: its term number is the largest possible")?;
        let term = Self {
            number,
            id: *uuid::Uuid::new_v4().as_bytes(),
            signed_at: chrono::Utc::now().timestamp(),
            lan_url: lan_url.into(),
            tailscale_url: tailscale_url.into(),
        };
        if term.to_bytes().len() > MAX_SIGNED {
            return Err("this Hub's addresses are too long".into());
        }
        Ok(term)
    }

    fn to_bytes(&self) -> Vec<u8> {
        let mut out = PREFIX.to_vec();
        out.extend(self.number.to_be_bytes());
        out.extend(self.id);
        out.extend(self.signed_at.to_be_bytes());
        for url in [&self.lan_url, &self.tailscale_url] {
            // Longer than a length can say is also longer than `MAX_SIGNED`, which `after` refuses.
            out.extend(u16::try_from(url.len()).unwrap_or(u16::MAX).to_be_bytes());
            out.extend(url.as_bytes());
        }
        out
    }

    fn from_bytes(raw: &[u8]) -> Option<Self> {
        fn url(raw: &mut &[u8]) -> Option<String> {
            let len = u16::from_be_bytes(*raw.split_off(..2)?.first_chunk()?);
            String::from_utf8(raw.split_off(..usize::from(len))?.to_vec()).ok()
        }
        let mut rest = raw.strip_prefix(PREFIX)?;
        let number = u64::from_be_bytes(*rest.split_off(..8)?.first_chunk()?);
        let id = *rest.split_off(..16)?.first_chunk()?;
        let signed_at = i64::from_be_bytes(*rest.split_off(..8)?.first_chunk()?);
        let (lan_url, tailscale_url) = (url(&mut rest)?, url(&mut rest)?);
        (number >= 1 && rest.is_empty()).then_some(Self { number, id, signed_at, lan_url, tailscale_url })
    }

    /// Whether a device that last followed `self` must refuse a Hub with `other`.
    pub fn outranks(&self, other: Option<&Self>) -> bool {
        other.is_none_or(|o| o.number < self.number || (o.number == self.number && o.id != self.id))
    }
}

/// Signs with the Hub's own key (PKCS#8).
pub fn sign(term: &HubTerm, key_der: &[u8]) -> Result<SignedHubTerm, String> {
    let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P384_SHA384_ASN1_SIGNING, key_der).map_err(|_| "the Hub's key can't sign")?;
    let signed = term.to_bytes();
    let sig = key.sign(&SystemRandom::new(), &signed).map_err(|_| "the Hub's key can't sign")?;
    let spki = [&SPKI_P384, key.public_key().as_ref()].concat();
    Ok(SignedHubTerm { signed: STANDARD.encode(signed), key: STANDARD.encode(spki), sig: STANDARD.encode(sig.as_ref()) })
}

/// The term, if the Hub whose key hash is `pin` (`sha256//<base64>`) signed exactly these bytes.
pub fn verify(term: &SignedHubTerm, pin: &str) -> Option<HubTerm> {
    // Four base64 characters hold three bytes. No key or signature here is near this long either.
    if [&term.signed, &term.key, &term.sig].iter().any(|s| s.len() > MAX_SIGNED.div_ceil(3) * 4) {
        return None;
    }
    let key = STANDARD.decode(&term.key).ok()?;
    if crate::tls::pin_of(&key) != pin {
        return None;
    }
    let point = key.strip_prefix(&SPKI_P384)?;
    let signed = STANDARD.decode(&term.signed).ok().filter(|s| s.len() <= MAX_SIGNED)?;
    UnparsedPublicKey::new(&ECDSA_P384_SHA384_ASN1, point).verify(&signed, &STANDARD.decode(&term.sig).ok()?).ok()?;
    HubTerm::from_bytes(&signed)
}

fn read_term(store: &Store, setting: &str) -> Option<SignedHubTerm> {
    store.get_setting(setting).ok().flatten().and_then(|raw| serde_json::from_str(&raw).ok())
}

fn read_rival(store: &Store) -> Option<Rival> {
    store.get_setting(SETTING_RIVAL_TERM).ok().flatten().and_then(|raw| serde_json::from_str(&raw).ok())
}

fn save_term(store: &Store, setting: &str, term: &SignedHubTerm) -> Result<(), String> {
    store.set_setting(setting, &serde_json::json!(term).to_string()).map_err(|e| e.to_string())
}

/// Another copy of this Hub that a laptop has followed instead.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Rival {
    term: SignedHubTerm,
    device_name: String,
}

/// Signs the term after the ones this Hub has held. `before` is the database an import replaces: when a
/// parent goes back to a backup on the same Hub, laptops already follow a later term than the backup's.
/// It leaves out another copy's term, so a Hub that ranks below one still asks a parent.
pub fn take_charge(store: &Store, before: Option<&Store>, lan_url: Option<&str>, tailscale_url: Option<&str>) -> Result<(), String> {
    let held = [read_term(store, SETTING_HUB_TERM), before.and_then(|s| read_term(s, SETTING_HUB_TERM))];
    sign_after(store, held, lan_url, tailscale_url)
}

/// Saves the term that the old Hub signed for this computer when it stepped down.
pub fn take_over(store: &Store, term: &SignedHubTerm) -> Result<(), String> {
    let tls = crate::tls::load_or_create(store)?;
    verify(term, &tls.pin).ok_or("the old Hub's answer isn't signed with its key")?;
    save_term(store, SETTING_HUB_TERM, term)
}

fn sign_after(store: &Store, terms: [Option<SignedHubTerm>; 2], lan_url: Option<&str>, tailscale_url: Option<&str>) -> Result<(), String> {
    let tls = crate::tls::load_or_create(store)?;
    let last = terms
        .into_iter()
        .flatten()
        .filter_map(|t| verify(&t, &tls.pin))
        .map(|t| t.number)
        .max();
    let term = HubTerm::after(last, lan_url.unwrap_or(""), tailscale_url.unwrap_or(""))?;
    save_term(store, SETTING_HUB_TERM, &sign(&term, &tls.key_der)?)
}

/// Pairing again, or unpairing, lets a laptop follow any Hub.
pub fn forget_hub(store: &Store) -> DbResult<()> {
    store.delete_setting(SETTING_KNOWN_HUB_KEY)?;
    store.delete_setting(SETTING_FOLLOWED_TERM)
}

impl DaemonState {
    pub fn signed_hub_term(&self) -> Option<SignedHubTerm> {
        read_term(&self.lock_store(), SETTING_HUB_TERM)
    }

    /// Takes charge with a term after `other` and this Hub's own.
    pub fn sign_above(&self, other: &SignedHubTerm) -> Result<(), String> {
        let (tailscale_url, lan_url) = self.probe_hub_urls();
        let store = self.lock_store();
        let terms = [read_term(&store, SETTING_HUB_TERM), Some(other.clone())];
        sign_after(&store, terms, lan_url.as_deref(), tailscale_url.as_deref())
    }

    /// When this Hub took charge, for what it shows parents.
    pub fn in_charge_since(&self) -> Option<i64> {
        self.signed_hub_term().and_then(|t| verify(&t, &self.hub_pin()?)).map(|t| t.signed_at)
    }

    /// Signs the term after this Hub's own for the computer it moves to, without saving it.
    pub fn next_term(&self, lan_url: &str, tailscale_url: &str) -> Result<SignedHubTerm, String> {
        let tls = self.hub_tls().ok_or("this Hub's key can't be read")?;
        let own = self.signed_hub_term().and_then(|t| verify(&t, &tls.pin)).map(|t| t.number);
        sign(&HubTerm::after(own, lan_url, tailscale_url)?, &tls.key_der)
    }

    /// The other copy of this Hub that a laptop follows, with that laptop's name. While there is one, this
    /// Hub changes nothing until a parent says which is theirs: two Hubs giving orders is worse than none.
    pub fn replaced_by(&self) -> Option<(HubTerm, String)> {
        let rival = read_rival(&self.lock_store())?;
        let pin = self.hub_pin()?;
        let term = verify(&rival.term, &pin)?;
        let own = self.signed_hub_term().and_then(|t| verify(&t, &pin));
        term.outranks(own.as_ref()).then_some((term, rival.device_name))
    }

    /// A laptop sent back the term it follows. Only one signed with this Hub's own key counts.
    pub fn notice_hub_term(&self, seen: &SignedHubTerm, device_name: &str) {
        let Some(pin) = self.hub_pin() else { return };
        let Some(term) = verify(seen, &pin) else {
            debug!(device = %device_name, "ignored a Hub term this Hub didn't sign");
            return;
        };
        let own = self.signed_hub_term().and_then(|t| verify(&t, &pin));
        let known = self.replaced_by().map(|(t, _)| t);
        if !term.outranks(own.as_ref()) || known.is_some_and(|k| !term.outranks(Some(&k))) {
            return;
        }
        let device_name: String = device_name.trim().chars().take(64).collect();
        {
            let store = self.lock_store();
            let rival = Rival { term: seen.clone(), device_name };
            if let Err(e) = store.set_setting(SETTING_RIVAL_TERM, &serde_json::json!(rival).to_string()) {
                warn!("could not save which Hub is in charge: {e}");
                return;
            }
            let _ = store.append_audit(AuditSeverity::Severe, "sync", "hub_replaced", &format!("{} follows another copy of this Hub, so this one stopped making changes", rival.device_name));
        }
        self.emit_event(Event::SecurityAlert { child_uid: None, severity: AuditSeverity::Severe, action: "hub_replaced".into(), message: "A computer follows another copy of this Hub. Open Vesper to say which one is yours.".into() });
    }

    /// A parent says this Hub is theirs, with the Parent PIN. Without one, only the owner can say so, over
    /// Tailscale. Laptops follow it from their next sync.
    pub fn use_this_hub(&self, peer: &PeerIdentity, pin: Option<&str>) -> Result<(), (u16, String)> {
        if self.replaced_by().is_none() {
            return Err((409, "This Hub is already in charge.".into()));
        }
        self.confirm_owner(peer, pin)?;
        let (tailscale_url, lan_url) = self.probe_hub_urls();
        let store = self.lock_store();
        let terms = [read_term(&store, SETTING_HUB_TERM), read_rival(&store).map(|r| r.term)];
        sign_after(&store, terms, lan_url.as_deref(), tailscale_url.as_deref()).map_err(|e| (500, e))?;
        let _ = store.append_audit(AuditSeverity::Warn, &peer.username, "hub_took_charge", "a parent chose this Hub over another copy of it");
        Ok(())
    }

    pub fn followed_hub_term(&self) -> Option<SignedHubTerm> {
        read_term(&self.lock_store(), SETTING_FOLLOWED_TERM)
    }

    /// The Hub key this laptop learned at its first encrypted sync, also over Tailscale.
    pub fn known_hub_key(&self) -> Option<String> {
        self.lock_store().get_setting(SETTING_KNOWN_HUB_KEY).ok().flatten()
    }

    /// Checks a Hub's reply before the laptop uses any of it. Fails when the laptop has followed a newer
    /// term, so a Hub that was replaced can't change its rules.
    pub fn follow_hub_term(&self, hub_url: &str, trusted: Option<&TrustedHub>, resp: &SyncHeartbeatResponse) -> Result<(), String> {
        let encrypted = trusted.is_some() || hub_url.starts_with("https://");
        let key = match self.known_hub_key() {
            Some(key) => key,
            None => {
                let Some(key) = trusted.map(|t| &t.pin).or(resp.hub_pin.as_ref()).filter(|k| encrypted && k.starts_with("sha256//")) else {
                    return Ok(());
                };
                self.lock_store().set_setting(SETTING_KNOWN_HUB_KEY, key).map_err(|e| e.to_string())?;
                key.clone()
            }
        };
        let offered = resp.hub_term.as_ref().and_then(|t| verify(t, &key));
        let followed = self.followed_hub_term().and_then(|t| verify(&t, &key));
        if followed.as_ref().is_some_and(|f| f.outranks(offered.as_ref())) {
            return Err("another Hub took over from this one, so its rules are ignored".into());
        }
        match &resp.hub_term {
            Some(signed) if offered.is_some() && offered != followed => save_term(&self.lock_store(), SETTING_FOLLOWED_TERM, signed),
            _ => Ok(()),
        }
    }
}

/// What a Hub that another copy replaced still answers, besides what every stopped Hub does: taking access
/// away. An administrator on the Hub computer can also set the PIN that choosing this Hub asks for.
pub fn allowed_when_replaced(peer: &PeerIdentity, req: &Request) -> bool {
    match req {
        Request::RevokeGuardianToken { .. } | Request::RemoveSyncDevice { .. } | Request::RemoveRemoteKey { .. } | Request::RemoveCoGuardian { .. } => true,
        Request::SetParentPin { .. } => is_local_admin(peer),
        _ => only_reads(req),
    }
}

/// What a stopped Hub still answers: reading, signing in, letting a child in with the Parent PIN on this computer,
/// and hearing that the lock screen shows, without which it logs the child out.
pub fn only_reads(req: &Request) -> bool {
    matches!(
        req,
        Request::Ping
            | Request::SubscribeEvents
            | Request::GetStatus { .. }
            | Request::CheckLogin { .. }
            | Request::VerifyPinUnlock { .. }
            | Request::LockScreenShown
            | Request::ListChildren
            | Request::GetSchedule { .. }
            | Request::ListRequests { .. }
            | Request::GetReport { .. }
            | Request::GetAudit { .. }
            | Request::ListAppRules { .. }
            | Request::GetAppUsage { .. }
            | Request::DiscoverApps
            | Request::GetWebPolicy { .. }
            | Request::ListWebRules { .. }
            | Request::GetWebActivity { .. }
            | Request::ListFocusWindows { .. }
            | Request::SyncStatus
            | Request::GetSetupStatus
            | Request::GetHubMove
            | Request::GetRemoteStatus
            | Request::GetMaintStatus
            | Request::GetMaintJobLog { .. }
            | Request::GetLocalAiAdminStatus
            | Request::GetMyLocalAiGrant
            | Request::ListUnclaimedDevices
            | Request::ListGuardianTokens
            | Request::IssueWebTicket
            | Request::ExportConfig
    )
}

pub const REPLACED: &str = "Another copy of this Hub took over, so this one makes no changes. Open Overview in Vesper to say which one is yours.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::{SyncConfig, build_spoke_heartbeat, handle_hub_heartbeat};
    use vesper_common::protocol::{Response, ResponseData, SyncHeartbeatRequest, SyncRole};

    struct Hub {
        key: Vec<u8>,
        pin: String,
    }

    fn hub() -> Hub {
        let tls = crate::tls::load_or_create(&Store::open_in_memory().unwrap()).unwrap();
        Hub { pin: tls.pin.clone(), key: tls.key_der }
    }

    /// Signs any bytes with the Hub's key, as TLS does.
    fn sign_raw(hub: &Hub, signed: &[u8]) -> SignedHubTerm {
        let mut out = sign(&HubTerm::after(None, "", "").unwrap(), &hub.key).unwrap();
        let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P384_SHA384_ASN1_SIGNING, &hub.key).unwrap();
        out.sig = STANDARD.encode(key.sign(&SystemRandom::new(), signed).unwrap());
        out.signed = STANDARD.encode(signed);
        out
    }

    #[test]
    fn a_term_signed_by_the_hub_reads_back_and_any_other_is_refused() {
        let (ours, other) = (hub(), hub());
        let term = HubTerm::after(Some(6), "http://192.168.1.20:8480", "https://hub.example.ts.net").unwrap();
        assert_eq!(term.number, 7);
        let good = sign(&term, &ours.key).unwrap();
        assert_eq!(verify(&good, &ours.pin), Some(term.clone()));

        assert_eq!(verify(&good, &other.pin), None, "another Hub's key");
        assert_eq!(verify(&SignedHubTerm { key: sign(&term, &other.key).unwrap().key, ..good.clone() }, &other.pin), None, "another Hub's key with our signature");
        assert_eq!(verify(&SignedHubTerm { sig: String::new(), ..good.clone() }, &ours.pin), None, "no signature");
        let mut huge = term.to_bytes();
        huge[64..72].copy_from_slice(&u64::MAX.to_be_bytes());
        assert_eq!(verify(&SignedHubTerm { signed: STANDARD.encode(&huge), ..good }, &ours.pin), None, "a number changed after signing");
        assert_eq!(verify(&sign_raw(&ours, &huge), &ours.pin).unwrap().number, u64::MAX, "the same bytes pass once the Hub signs them");
    }

    #[test]
    fn a_signature_the_hub_made_over_anything_else_is_not_a_term() {
        let hub = hub();
        let term = HubTerm::after(None, "http://192.168.1.20:8480", "").unwrap().to_bytes();
        assert!(verify(&sign_raw(&hub, &term), &hub.pin).is_some());

        // TLS 1.2: 32 bytes the other side picks, the Hub's 32 random ones, then the key exchange.
        let mut handshake = term.clone();
        handshake[32..64].fill(0x5a);
        assert_eq!(verify(&sign_raw(&hub, &handshake), &hub.pin), None);
        assert_eq!(verify(&sign_raw(&hub, &[&term[..], b"x"].concat()), &hub.pin), None, "extra bytes at the end");
        for cut in 0..term.len() {
            assert_eq!(verify(&sign_raw(&hub, &term[..cut]), &hub.pin), None, "cut to {cut} bytes");
        }
        let mut zero = term.clone();
        zero[64..72].fill(0);
        assert_eq!(verify(&sign_raw(&hub, &zero), &hub.pin), None, "terms start at 1");
        let long = |n: usize| HubTerm { number: 1, id: [1; 16], signed_at: 0, lan_url: "a".repeat(n), tailscale_url: String::new() }.to_bytes();
        let fits = MAX_SIGNED - long(0).len();
        assert!(verify(&sign_raw(&hub, &long(fits)), &hub.pin).is_some());
        assert_eq!(verify(&sign_raw(&hub, &long(fits + 1)), &hub.pin), None, "longer than allowed");
    }

    #[test]
    fn a_device_follows_only_its_own_term_or_a_higher_one() {
        let term = |number, id| HubTerm { number, id: [id; 16], signed_at: 0, lan_url: String::new(), tailscale_url: String::new() };
        let saved = term(5, 1);
        assert!(!saved.outranks(Some(&term(5, 1))));
        assert!(!saved.outranks(Some(&term(6, 2))));
        assert!(saved.outranks(Some(&term(5, 2))), "the same number from another copy");
        assert!(saved.outranks(Some(&term(4, 1))));
        assert!(saved.outranks(None), "a Hub that sends none");
    }

    fn node(role: SyncRole, id: &str) -> DaemonState {
        let mut state = DaemonState::new(Store::open_in_memory().unwrap(), 0, 60);
        state.sync = SyncConfig { role, device_id: id.into(), device_name: id.into(), ..state.sync };
        state
    }

    /// What the Hub answers when this laptop syncs, unless the laptop refuses it.
    fn sync(laptop: &DaemonState, hub: &DaemonState, url: &str) -> Result<SyncHeartbeatResponse, String> {
        let resp = handle_hub_heartbeat(hub, build_spoke_heartbeat(laptop), None)?;
        let trusted = laptop.trusted_hub(url);
        laptop.follow_hub_term(url, trusted.as_ref(), &resp).map(|()| resp)
    }

    fn on_tailscale(login: &str) -> PeerIdentity {
        PeerIdentity::synthetic(0, format!("tailscale:{login}"), true)
    }

    fn set_owner(hub: &DaemonState) {
        let owner = serde_json::json!({ "username": "pat", "uid": 1000, "display_name": "Pat", "tailscale_login": "pat@example.com", "claimed_at": "2026-01-01T00:00:00Z" });
        hub.lock_store().set_setting("owner_record", &owner.to_string()).unwrap();
    }

    fn restored(backup: &[u8], id: &str) -> DaemonState {
        let hub = node(SyncRole::Standalone, id);
        hub.restore_hub_snapshot_bytes(backup, "pat").unwrap();
        hub
    }

    #[test]
    fn a_laptop_follows_a_restored_hub_and_then_refuses_the_one_it_replaced() {
        const URL: &str = "https://hub.example.ts.net";
        let old = node(SyncRole::Hub, "old-hub");
        old.lock_store().add_child(1001, "alex", "Alex").unwrap();
        let laptop = node(SyncRole::Spoke, "laptop");
        assert_eq!(sync(&laptop, &old, URL).unwrap().hub_term, None, "a Hub that never moved sends none");
        assert!(sync(&laptop, &old, URL).is_ok());

        let backup = old.export_hub_snapshot_bytes().unwrap();
        let new = restored(&backup, "new-hub");
        assert_eq!(new.hub_pin(), old.hub_pin());
        assert!(new.lock_store().get_child_by_username("alex").unwrap().is_some());
        for _ in 0..2 {
            sync(&laptop, &new, URL).unwrap();
        }
        assert_eq!(laptop.followed_hub_term(), new.signed_hub_term());
        assert!(sync(&laptop, &old, URL).is_err(), "the old Hub sends no term");

        // The same backup restored a second time has the same number, but is another copy.
        let copy = restored(&backup, "copy");
        assert!(sync(&laptop, &copy, URL).is_err());
        // Both of them heard from the laptop which Hub it follows.
        assert!(old.replaced_by().is_some() && copy.replaced_by().is_some());
        // A later backup of the Hub in charge is one above it.
        let newer = restored(&new.export_hub_snapshot_bytes().unwrap(), "newer-hub");
        sync(&laptop, &newer, URL).unwrap();
        assert!(sync(&laptop, &new, URL).is_err());
        assert_eq!(laptop.followed_hub_term(), newer.signed_hub_term(), "a refused Hub changes nothing");

        forget_hub(&laptop.lock_store()).unwrap();
        sync(&laptop, &node(SyncRole::Hub, "another-hub"), URL).expect("pairing again lets a laptop follow any Hub");
    }

    #[test]
    fn a_replaced_hub_changes_nothing_until_a_parent_chooses_it_with_the_pin() {
        const URL: &str = "https://hub.example.ts.net";
        let parent = PeerIdentity::synthetic(1000, "pat", true);
        let phone = PeerIdentity::synthetic(0, "local:pat", true);
        let pause = || Request::LockChild { username: "alex".into(), minutes: Some(5) };
        let ok = |r: Response| matches!(r, Response::Ok { .. });
        let first = node(SyncRole::Hub, "first");
        first.lock_store().add_child(1001, "alex", "Alex").unwrap();
        assert!(ok(first.handle_request(&parent, Request::SetParentPin { pin: "482915".into(), current_pin: None })));
        first.hub_pin().expect("a Hub makes its key at its first sync");
        let backup = first.export_hub_snapshot_bytes().unwrap();
        let (one, two) = (restored(&backup, "one"), restored(&backup, "two"));
        let laptop = node(SyncRole::Spoke, "laptop");
        sync(&laptop, &one, URL).unwrap();

        assert!(ok(two.handle_request(&parent, pause())), "nobody has told it about the other copy yet");
        let mut alerts = two.subscribe_alerts();
        for _ in 0..3 {
            assert!(sync(&laptop, &two, URL).is_err());
        }
        assert!(matches!(alerts.try_recv(), Ok(Event::SecurityAlert { .. })));
        assert!(alerts.try_recv().is_err(), "parents are told once");
        assert!(!ok(two.handle_request(&parent, pause())));
        assert!(ok(two.handle_request(&parent, Request::GetStatus { username: None })), "reading still works");
        assert!(handle_hub_heartbeat(&two, build_spoke_heartbeat(&node(SyncRole::Spoke, "other-laptop")), None).is_err(), "no device gets orders from it");

        assert_eq!(two.use_this_hub(&phone, Some("111111")).unwrap_err().0, 401);
        // The owner's Tailscale sign-in doesn't stand in for a PIN that is set.
        set_owner(&two);
        assert_eq!(two.use_this_hub(&on_tailscale("pat@example.com"), None).unwrap_err().0, 428);
        // Restoring is no way around the PIN, however often and whichever backup.
        for bytes in [&backup, &two.export_hub_snapshot_bytes().unwrap()] {
            assert!(two.restore_hub_snapshot_bytes(bytes, "pat").is_err());
        }
        assert!(two.replaced_by().is_some());
        two.use_this_hub(&phone, Some("482915")).unwrap();
        assert!(ok(two.handle_request(&parent, pause())));
        sync(&laptop, &two, URL).expect("the laptop follows it without pairing again");
        assert!(sync(&laptop, &one, URL).is_err());
        assert!(one.replaced_by().is_some(), "now the other copy stops");
        assert_eq!(two.use_this_hub(&phone, Some("482915")).unwrap_err().0, 409);

        two.restore_hub_snapshot_bytes(&backup, "pat").unwrap();
        sync(&laptop, &two, URL).expect("going back to an old backup on the Hub in charge keeps its laptops");
    }

    #[test]
    fn a_replaced_hub_without_a_pin_is_chosen_by_its_owner_and_still_takes_access_away() {
        const URL: &str = "https://hub.example.ts.net";
        let first = node(SyncRole::Hub, "first");
        set_owner(&first);
        let console = on_tailscale("sam@example.com");
        let (token, record) = match first.handle_request(&console, Request::CreateGuardianToken { label: "old-phone".into() }) {
            Response::Ok { data: ResponseData::GuardianTokenCreated { token, record } } => (token, record),
            other => panic!("{other:?}"),
        };
        first.hub_pin().unwrap();
        let backup = first.export_hub_snapshot_bytes().unwrap();
        let (one, two, three) = (restored(&backup, "one"), restored(&backup, "two"), restored(&backup, "three"));
        let laptop = node(SyncRole::Spoke, "laptop");
        sync(&laptop, &one, URL).unwrap();
        for hub in [&two, &three] {
            sync(&laptop, hub, URL).unwrap_err();
        }

        let ok = |r: Response| matches!(r, Response::Ok { .. });
        assert!(ok(two.handle_request(&console, Request::RevokeGuardianToken { token_id: record.id })));
        assert!(two.authenticate_guardian_token(&token).is_none());
        for peer in [&console, &PeerIdentity::synthetic(0, "token:pat@example.com", true)] {
            assert_eq!(two.use_this_hub(peer, Some("")).unwrap_err().0, 403);
        }
        two.use_this_hub(&on_tailscale("Pat@Example.com"), Some("")).unwrap();
        sync(&laptop, &two, URL).unwrap();

        // Without the owner's sign-in, an administrator on the Hub computer sets the PIN to choose with.
        let pin = || Request::SetParentPin { pin: "482915".into(), current_pin: None };
        assert!(!ok(three.handle_request(&console, pin())), "the console can't set the PIN that it is asked for");
        assert!(ok(three.handle_request(&PeerIdentity::synthetic(1000, "pat", true), pin())));
        sync(&laptop, &three, URL).unwrap_err();
        three.use_this_hub(&console, Some("482915")).unwrap();
        sync(&laptop, &three, URL).unwrap();
    }

    #[test]
    fn only_a_term_the_hub_signed_itself_can_stop_it() {
        let hub = node(SyncRole::Hub, "hub");
        let fake = node(SyncRole::Hub, "fake");
        take_charge(&fake.lock_store(), None, None, None).unwrap();
        let hb = |term: SignedHubTerm| SyncHeartbeatRequest { hub_term: Some(term), ..build_spoke_heartbeat(&node(SyncRole::Spoke, "laptop")) };
        let theirs = fake.signed_hub_term().unwrap();
        handle_hub_heartbeat(&hub, hb(theirs.clone()), None).unwrap();
        let mut unsigned = sign(&HubTerm::after(Some(u64::MAX - 1), "", "").unwrap(), &hub.hub_tls().unwrap().key_der).unwrap();
        unsigned.sig = theirs.sig;
        handle_hub_heartbeat(&hub, hb(unsigned), None).unwrap();
        assert!(hub.replaced_by().is_none());

        let replaced = restored(&hub.export_hub_snapshot_bytes().unwrap(), "hub-2").signed_hub_term().unwrap();
        assert!(handle_hub_heartbeat(&hub, hb(replaced), None).is_err());
    }

    #[test]
    fn a_fake_hub_cannot_make_a_laptop_follow_or_forget_a_term() {
        const HOME: &str = "http://192.168.1.20:8480";
        let hub = restored(&node(SyncRole::Hub, "hub").export_hub_snapshot_bytes().unwrap(), "hub");
        let fake = node(SyncRole::Hub, "fake");
        {
            let store = fake.lock_store();
            (0..50).for_each(|_| take_charge(&store, None, None, None).unwrap());
        }

        let laptop = node(SyncRole::Spoke, "laptop");
        sync(&laptop, &fake, HOME).unwrap();
        assert_eq!((laptop.known_hub_key(), laptop.followed_hub_term()), (None, None), "nothing is learned over an unencrypted connection");

        laptop.trust_hub(&TrustedHub::new(HOME, &hub.hub_pin().unwrap()).unwrap()).unwrap();
        sync(&laptop, &hub, HOME).unwrap();
        assert!(laptop.followed_hub_term().is_some());
        assert!(sync(&laptop, &fake, "http://192.168.1.66:8480").is_err(), "a higher number signed with another key");
        let mut resp = handle_hub_heartbeat(&hub, build_spoke_heartbeat(&laptop), None).unwrap();
        resp.hub_term.as_mut().unwrap().sig = fake.signed_hub_term().unwrap().sig;
        assert!(laptop.follow_hub_term(HOME, laptop.trusted_hub(HOME).as_ref(), &resp).is_err(), "a bad signature counts as no term");
        sync(&laptop, &hub, HOME).expect("the laptop still follows its own Hub");
    }

    #[test]
    fn the_largest_number_is_the_last_one() {
        assert_eq!(HubTerm::after(Some(u64::MAX - 1), "", "").unwrap().number, u64::MAX);
        assert!(HubTerm::after(Some(u64::MAX), "", "").is_err());
        assert!(HubTerm::after(None, &"a".repeat(2000), "").is_err());
    }
}
