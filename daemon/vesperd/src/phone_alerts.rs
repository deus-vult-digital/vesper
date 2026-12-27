//! Alerts sent straight to a parent's phone through the browser's own push service (Web Push).
//!
//! The phone maker's service passes an alert on but can't read it: each one is encrypted for that phone
//! (RFC 8291) and padded, so its size says little. The Hub's signing key and the phones are kept in the
//! database, which only root can read. Each phone belongs to the Tailscale login that added it, and gets
//! alerts only while that login is still a parent.

use aws_lc_rs::aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use aws_lc_rs::agreement::{self, ECDH_P256, PrivateKey, UnparsedPublicKey};
use aws_lc_rs::hkdf::{HKDF_SHA256, KeyType, Salt};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use tokio::task::JoinSet;
use tracing::warn;
use vesper_common::crypto::generate_random_hex;
use vesper_common::db::Store;
use vesper_common::http_client::curl_post_private;
use vesper_common::protocol::AuditSeverity;

use crate::state::DaemonState;
use crate::web::is_parent_login;

const SETTING_PHONES: &str = "alert_phones";
const SETTING_KEY: &str = "alert_push_key";
const MAX_PHONES: usize = 20;
/// A phone that is switched off gets the alert within a day, or not at all.
const KEEP_SECS: &str = "86400";
/// Alerts are padded to a multiple of this.
const PAD_TO: usize = 1024;
/// Apple refuses tokens valid for over a day, and asks for no more than one new token an hour.
const TOKEN_HOURS: i64 = 12;

#[derive(Clone, Serialize, Deserialize)]
struct Phone {
    id: String,
    name: String,
    login: String,
    endpoint: String,
    p256dh: String,
    auth: String,
    added_at: DateTime<Utc>,
}

/// What the browser's `PushSubscription` gives the console.
#[derive(Deserialize)]
pub struct NewPhone {
    name: String,
    endpoint: String,
    keys: PhoneKeys,
}

#[derive(Deserialize)]
struct PhoneKeys {
    p256dh: String,
    auth: String,
}

pub struct Alert<'a> {
    pub title: &'a str,
    pub body: &'a str,
    /// The console page that tapping it opens.
    pub route: &'a str,
}

/// An alert ready to send. It needs no more access to the Hub's state.
struct Letter {
    endpoint: String,
    authorization: String,
    body: Vec<u8>,
}

enum Failure {
    /// The push service no longer knows this phone.
    Gone,
    Other(String),
}

fn load(store: &Store) -> Vec<Phone> {
    store.get_setting(SETTING_PHONES).ok().flatten().and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or_default()
}

fn save(store: &Store, phones: &[Phone]) -> Result<(), String> {
    let raw = serde_json::to_string(phones).map_err(|e| e.to_string())?;
    store.set_setting(SETTING_PHONES, &raw).map_err(|e| e.to_string())
}

/// The phones that still belong to a parent. Forgets the others.
fn phones(state: &DaemonState) -> Vec<Phone> {
    let (owner, others) = (state.get_owner().and_then(|o| o.tailscale_login), state.get_co_guardians());
    let is_parent = |login: &str| is_parent_login(login, &state.allowed_parents, owner.as_deref(), &others);
    let store = state.lock_store();
    let all = load(&store);
    let (keep, gone): (Vec<_>, Vec<_>) = all.into_iter().partition(|p| is_parent(&p.login));
    if !gone.is_empty() && save(&store, &keep).is_ok() {
        for p in &gone {
            let _ = store.append_audit(AuditSeverity::Info, "alerts", "phone_alerts_off", &format!("stopped alerts on {} ({}), who is no longer a parent here", p.name, p.login));
        }
    }
    keep
}

pub fn any(state: &DaemonState) -> bool {
    !phones(state).is_empty()
}

pub fn list(state: &DaemonState) -> Vec<Value> {
    phones(state).iter().map(|p| json!({ "id": p.id, "name": p.name, "login": p.login, "added_at": p.added_at })).collect()
}

/// The Hub's signing key, made on first use. Phones accept alerts only from this key.
fn signing_key(store: &Store) -> Result<EcdsaKeyPair, String> {
    let der = match store.get_setting(SETTING_KEY).map_err(|e| e.to_string())? {
        // An unreadable key is an error, not a reason for a new one: phones would refuse the new one.
        Some(raw) => URL_SAFE_NO_PAD.decode(raw).map_err(|e| format!("saved alert key is unreadable: {e}"))?,
        None => {
            let made = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new()).map_err(|e| e.to_string())?;
            store.set_setting(SETTING_KEY, &URL_SAFE_NO_PAD.encode(made.as_ref())).map_err(|e| e.to_string())?;
            made.as_ref().to_vec()
        }
    };
    EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der).map_err(|e| format!("saved alert key is unreadable: {e}"))
}

pub fn public_key(state: &DaemonState) -> Result<String, String> {
    signing_key(&state.lock_store()).map(|k| URL_SAFE_NO_PAD.encode(k.public_key()))
}

/// The push service's origin. Only the services browsers use are allowed, so nobody can make the Hub
/// send requests to an address of their choice.
fn push_origin(endpoint: &str) -> Option<&str> {
    let host = endpoint.strip_prefix("https://")?.split_once('/')?.0;
    let known = host == "fcm.googleapis.com"
        || [".push.apple.com", ".push.services.mozilla.com", ".notify.windows.com"].iter().any(|s| host.ends_with(s));
    let plain = endpoint.len() <= 1024 && endpoint.chars().all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '\\'));
    let host_ok = host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'));
    (known && plain && host_ok).then(|| &endpoint[.."https://".len() + host.len()])
}

/// Turns alerts on for a phone, once a first alert to it was accepted. `login` is the parent's Tailscale login.
pub async fn add(state: &DaemonState, login: &str, new: NewPhone) -> Result<Value, String> {
    let name: String = new.name.trim().chars().filter(|c| !c.is_control()).take(40).collect();
    if push_origin(&new.endpoint).is_none() {
        return Err("Vesper can't send alerts to this browser. Try Chrome, Firefox or Safari.".to_string());
    }
    let phone = Phone {
        id: generate_random_hex(8),
        name: if name.is_empty() { "Phone".to_string() } else { name },
        login: login.to_string(),
        endpoint: new.endpoint,
        p256dh: new.keys.p256dh,
        auth: new.keys.auth,
        added_at: Utc::now(),
    };
    if phones(state).iter().filter(|p| p.endpoint != phone.endpoint).count() >= MAX_PHONES {
        return Err(format!("{MAX_PHONES} phones already get alerts. Remove one first."));
    }
    let first = Alert { title: "Alerts are on", body: "Vesper will tell you here when a child asks for time.", route: "settings/alerts" };
    let sent = match seal(state, &phone, &first) {
        Ok(letter) => post(letter).await,
        Err(e) => Err(e),
    };
    sent.map_err(|e| match e {
        Failure::Gone => "this phone's alert service refused it. Try again".to_string(),
        Failure::Other(e) => format!("the Hub could not send an alert: {e}"),
    })?;
    let store = state.lock_store();
    let mut all = load(&store);
    all.retain(|p| p.endpoint != phone.endpoint);
    let id = phone.id.clone();
    let _ = store.append_audit(AuditSeverity::Info, login, "phone_alerts_on", &format!("turned on alerts on {} ({login})", phone.name));
    all.push(phone);
    save(&store, &all)?;
    Ok(json!({ "ok": true, "id": id }))
}

/// Returns `false` when there is no such phone.
pub fn remove(state: &DaemonState, id: &str, actor: &str, why: &str) -> bool {
    let store = state.lock_store();
    let mut all = load(&store);
    let Some(at) = all.iter().position(|p| p.id == id) else { return false };
    let phone = all.remove(at);
    if save(&store, &all).is_err() {
        return false;
    }
    let _ = store.append_audit(AuditSeverity::Info, actor, "phone_alerts_off", &format!("{why} {} ({})", phone.name, phone.login));
    true
}

/// Sends to every parent's phone at once.
pub async fn send(state: &DaemonState, alert: &Alert<'_>) -> Result<(), String> {
    let mut sending = JoinSet::new();
    for phone in phones(state) {
        let letter = seal(state, &phone, alert);
        sending.spawn(async move {
            match letter {
                Ok(letter) => (phone, post(letter).await),
                Err(e) => (phone, Err(e)),
            }
        });
    }
    let mut errors = Vec::new();
    while let Some(done) = sending.join_next().await {
        match done {
            Ok((_, Ok(()))) => {}
            Ok((phone, Err(Failure::Gone))) => {
                remove(state, &phone.id, "alerts", "alerts were turned off or expired on");
            }
            Ok((phone, Err(Failure::Other(e)))) => {
                warn!(phone = %phone.name, "phone alert failed: {e}");
                errors.push(format!("{}: {e}", phone.name));
            }
            Err(e) => errors.push(e.to_string()),
        }
    }
    if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
}

fn seal(state: &DaemonState, phone: &Phone, alert: &Alert<'_>) -> Result<Letter, Failure> {
    let bad = |what: &str| Failure::Other(what.to_string());
    let origin = push_origin(&phone.endpoint).ok_or_else(|| bad("unknown alert service"))?;
    let cut = |s: &str, max: usize| s.chars().filter(|c| !c.is_control()).take(max).collect::<String>();
    let text = json!({ "title": cut(alert.title, 120), "body": cut(alert.body, 300), "route": alert.route }).to_string();
    let decode = |s: &str| URL_SAFE_NO_PAD.decode(s.trim_end_matches('=')).map_err(|_| bad("the phone's key is unreadable"));
    let ours = PrivateKey::generate(&ECDH_P256).map_err(|_| bad("could not make a key"))?;
    let mut salt = [0u8; 16];
    aws_lc_rs::rand::fill(&mut salt).map_err(|_| bad("could not make a key"))?;
    let padded = (text.len() + 1).next_multiple_of(PAD_TO);
    let body = encrypt(text.as_bytes(), padded, &decode(&phone.p256dh)?, &decode(&phone.auth)?, &ours, salt)
        .ok_or_else(|| bad("the phone's key is not valid"))?;
    let authorization = {
        let key = signing_key(&state.lock_store()).map_err(Failure::Other)?;
        token(&key, origin, Utc::now()).ok_or_else(|| bad("could not sign the alert"))?
    };
    Ok(Letter { endpoint: phone.endpoint.clone(), authorization, body })
}

async fn post(letter: Letter) -> Result<(), Failure> {
    let headers = [
        ("Authorization", letter.authorization.as_str()),
        ("TTL", KEEP_SECS),
        ("Urgency", "high"),
        ("Content-Encoding", "aes128gcm"),
        ("Content-Type", "application/octet-stream"),
    ];
    match curl_post_private(&letter.endpoint, 10, &headers, &letter.body).await {
        Ok(200..=202) => Ok(()),
        Ok(404 | 410) => Err(Failure::Gone),
        Ok(status) => Err(Failure::Other(format!("the alert service answered with HTTP {status}"))),
        Err(e) => Err(Failure::Other(e)),
    }
}

/// When each token was made, by signing key and push service.
type Tokens = HashMap<String, (DateTime<Utc>, String)>;

/// Proves to the push service that the alert comes from this Hub (RFC 8292). Reused for half its life.
fn token(key: &EcdsaKeyPair, origin: &str, now: DateTime<Utc>) -> Option<String> {
    static MADE: LazyLock<Mutex<Tokens>> = LazyLock::new(Mutex::default);
    let public = URL_SAFE_NO_PAD.encode(key.public_key());
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    let slot = format!("{public} {origin}");
    if let Some((at, token)) = made.get(&slot)
        && (0..TOKEN_HOURS / 2).contains(&(now - at).num_hours())
        && now >= *at
    {
        return Some(token.clone());
    }
    let part = |v: Value| URL_SAFE_NO_PAD.encode(v.to_string());
    let claims = json!({ "aud": origin, "exp": (now + chrono::Duration::hours(TOKEN_HOURS)).timestamp(), "sub": "https://github.com/deus-vult-digital/vesper" });
    let signed = format!("{}.{}", part(json!({ "typ": "JWT", "alg": "ES256" })), part(claims));
    let sig = key.sign(&SystemRandom::new(), signed.as_bytes()).ok()?;
    let token = format!("vapid t={signed}.{}, k={public}", URL_SAFE_NO_PAD.encode(sig));
    made.insert(slot, (now, token.clone()));
    Some(token)
}

struct Len(usize);
impl KeyType for Len {
    fn len(&self) -> usize { self.0 }
}

fn derive<const N: usize>(salt: &[u8], secret: &[u8], info: &[&[u8]]) -> Option<[u8; N]> {
    let mut out = [0u8; N];
    Salt::new(HKDF_SHA256, salt).extract(secret).expand(info, Len(N)).ok()?.fill(&mut out).ok()?;
    Some(out)
}

/// RFC 8291. `padded` is the length of the text with its end mark and padding.
fn encrypt(text: &[u8], padded: usize, phone_key: &[u8], auth: &[u8], ours: &PrivateKey, salt: [u8; 16]) -> Option<Vec<u8>> {
    if phone_key.len() != 65 || auth.len() != 16 || padded <= text.len() || padded > 3994 {
        return None;
    }
    let our_key = ours.compute_public_key().ok()?;
    let secret = agreement::agree(ours, UnparsedPublicKey::new(&ECDH_P256, phone_key), (), |s| {
        derive::<32>(auth, s, &[b"WebPush: info\0", phone_key, our_key.as_ref()]).ok_or(())
    }).ok()?;
    let key = derive::<16>(&salt, &secret, &[b"Content-Encoding: aes128gcm\0"])?;
    let nonce = derive::<12>(&salt, &secret, &[b"Content-Encoding: nonce\0"])?;

    let mut sealed = text.to_vec();
    sealed.push(2);
    sealed.resize(padded, 0);
    LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &key).ok()?)
        .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut sealed)
        .ok()?;

    let mut out = salt.to_vec();
    out.extend(4096u32.to_be_bytes());
    out.push(65);
    out.extend(our_key.as_ref());
    out.extend(sealed);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example in RFC 8291, section 5.
    #[test]
    fn encrypts_as_the_standard_does() {
        let d = |s: &str| URL_SAFE_NO_PAD.decode(s).unwrap();
        let text = b"When I grow up, I want to be a watermelon";
        let ours = PrivateKey::from_private_key(&ECDH_P256, &d("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw")).unwrap();
        let phone = d("BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4");
        let auth = d("BTBZMqHH6r4Tts7J_aSIgg");
        let salt = d("DGv6ra1nlYgDCS1FRnbzlw").try_into().unwrap();
        let out = encrypt(text, text.len() + 1, &phone, &auth, &ours, salt).unwrap();
        assert_eq!(
            URL_SAFE_NO_PAD.encode(out),
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
        );
        let mut off_curve = phone;
        off_curve[64] ^= 1;
        assert!(encrypt(text, 64, &off_curve, &auth, &ours, salt).is_none());
    }

    #[test]
    fn sends_only_to_the_services_browsers_use() {
        for ok in ["https://fcm.googleapis.com/fcm/send/a:b", "https://web.push.apple.com/Qx", "https://updates.push.services.mozilla.com/wpush/v2/g", "https://wns2-am3p.notify.windows.com/w/?token=B"] {
            assert_eq!(push_origin(ok), Some(&ok[..ok[8..].find('/').unwrap() + 8]), "{ok}");
        }
        for bad in [
            "http://fcm.googleapis.com/x", "https://fcm.googleapis.com", "https://fcm.googleapis.com:8443/x", "https://a@web.push.apple.com/x",
            "https://192.168.1.1/x", "https://evilpush.apple.com/x", "https://fcm.googleapis.com.example.com/x", "https://localhost/?.push.apple.com/",
            "https://example.com#.push.apple.com/x", "https://web.push.apple.com/a\"\nurl = \"http://192.168.1.1", "https://web.push.apple.com/a b",
        ] {
            assert_eq!(push_origin(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_token_is_reused_and_then_replaced() {
        let der = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new()).unwrap();
        let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, der.as_ref()).unwrap();
        let now = Utc::now();
        let at = |hours, origin| token(&key, origin, now + chrono::Duration::hours(hours)).unwrap();
        let first = at(0, "https://web.push.apple.com");
        assert_eq!(first, at(5, "https://web.push.apple.com"));
        assert_ne!(first, at(0, "https://fcm.googleapis.com"), "each service gets its own");
        assert_ne!(first, at(7, "https://web.push.apple.com"));
        assert_ne!(first, at(-24, "https://web.push.apple.com"), "after the clock was set back");
    }
}
