//! Moving a Hub to another computer: the old Hub's side.
//!
//! The new computer asks as a parent's computer does (`sign_in.rs`), and a parent allows it here with the
//! Parent PIN. Then this Hub pauses, hands out one copy, and steps down with a single write before the new
//! one starts. Until that write, any failure or a restart leaves this Hub in charge.

use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use vesper_common::auth::PeerIdentity;
use vesper_common::crypto::hash_sync_device_key;
use vesper_common::protocol::{AuditSeverity, Event, HubMove, PendingSignIn, SignInProof, SignInStart, SignInStarted, SignedHubTerm, TrustedHub};

use crate::sign_in::{Polled, SignIns};
use crate::state::DaemonState;
use crate::sync::constant_time_eq;

/// How long this Hub waits for the new one once a parent allowed the move.
const PAUSE: Duration = Duration::from_secs(2 * 60);
type Refusal = (u16, &'static str);
const GONE: Refusal = (404, "this move expired. Start it again on the new computer");

/// Old Hub: set in the write that steps it down.
pub const SETTING_MOVED: &str = "hub_moved_to";

/// Why this Hub makes no changes at the moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    /// Another computer is the Hub now.
    Moved,
    /// The new computer is fetching its copy, which later changes would miss.
    Moving,
    /// This computer is about to be the Hub, and changes would be lost.
    Receiving,
    /// Another copy of this Hub took over, and a parent has to say which one is theirs.
    Replaced,
}

impl Stopped {
    pub fn message(self) -> &'static str {
        match self {
            Self::Moved => "This Hub moved to another computer, so this one makes no changes.",
            Self::Moving => "This Hub is moving to another computer. Try again in two minutes.",
            Self::Receiving => "Your Hub is moving to this computer. Try again in a moment.",
            Self::Replaced => crate::term::REPLACED,
        }
    }
}

/// Saved together with the new term when this Hub steps down.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Moved {
    pub computer: String,
    pub term: SignedHubTerm,
    pub lan_url: String,
    pub tailscale_url: String,
    request_id: String,
    /// The new computer proves who it is with the number behind this hash, also after a restart.
    nonce_hash: String,
}

impl Moved {
    /// Whether `proof` comes from the computer that this Hub moved to.
    pub fn is_for(&self, proof: &SignInProof) -> bool {
        self.request_id == proof.request_id && constant_time_eq(&self.nonce_hash, &hash_sync_device_key(&proof.nonce))
    }
}

struct Pause {
    proof: SignInProof,
    computer: String,
    by: String,
    until: Instant,
    copied: bool,
}

#[derive(Default)]
pub struct Moves {
    requests: SignIns,
    pause: Option<Pause>,
}

#[derive(Debug, PartialEq)]
pub enum Asked {
    Waiting,
    Refused,
    /// This Hub is paused and has a copy ready.
    Allowed,
}

impl Moves {
    /// `hub_key` is what the sign-in code covers. The prefix keeps a move's code from passing for a sign-in's.
    pub fn start(&mut self, body: SignInStart, address: &str, hub_key: &str, now: Instant) -> Result<SignInStarted, Refusal> {
        if self.is_paused(now) {
            return Err((409, "this Hub is already moving to another computer"));
        }
        self.requests.start(body, address, &code_key(hub_key), now)
    }

    pub fn confirm(&mut self, proof: &SignInProof, now: Instant) -> Result<String, Refusal> {
        self.requests.confirm(&proof.request_id, &proof.nonce, now)
    }

    pub fn waiting(&mut self, now: Instant) -> Vec<PendingSignIn> {
        self.requests.waiting(now)
    }

    /// The caller has checked the Parent PIN.
    pub fn resolve(&mut self, id: &str, allow: bool, by: &str, now: Instant) -> Option<String> {
        self.requests.resolve(id, allow, by, now)
    }

    /// The pause starts when the new computer hears that a parent allowed it, so it is there to use the time.
    pub fn poll(&mut self, proof: &SignInProof, now: Instant) -> Result<Asked, Refusal> {
        if self.pause_of(proof, now).is_ok() {
            return Ok(Asked::Allowed);
        }
        match self.requests.poll(&proof.request_id, &proof.nonce, now).map_err(|_| GONE)? {
            Polled::Waiting => Ok(Asked::Waiting),
            Polled::Refused => Ok(Asked::Refused),
            Polled::Approved { computer, by } => {
                if self.is_paused(now) {
                    return Err((409, "this Hub is already moving to another computer"));
                }
                self.pause = Some(Pause { proof: proof.clone(), computer, by, until: now + PAUSE, copied: false });
                Ok(Asked::Allowed)
            }
        }
    }

    pub fn is_paused(&self, now: Instant) -> bool {
        self.pause.as_ref().is_some_and(|p| now < p.until)
    }

    fn pause_of(&mut self, proof: &SignInProof, now: Instant) -> Result<&mut Pause, Refusal> {
        self.pause
            .as_mut()
            .filter(|p| now < p.until && p.proof.request_id == proof.request_id && constant_time_eq(&p.proof.nonce, &proof.nonce))
            .ok_or(GONE)
    }

    /// Lets the new computer download the copy, once. Returns the parent who allowed it.
    pub fn take_copy(&mut self, proof: &SignInProof, now: Instant) -> Result<String, Refusal> {
        let pause = self.pause_of(proof, now)?;
        if std::mem::replace(&mut pause.copied, true) {
            return Err((409, "the copy was already downloaded. Start the move again"));
        }
        Ok(pause.by.clone())
    }

    /// What to save when stepping down. Fails before the copy was downloaded or once the pause is over.
    pub fn step_down(&mut self, proof: &SignInProof, term: SignedHubTerm, to: &NewAddress, now: Instant) -> Result<Moved, Refusal> {
        let pause = self.pause_of(proof, now)?;
        if !pause.copied {
            return Err((409, "the new computer has no copy yet"));
        }
        Ok(Moved { computer: pause.computer.clone(), term, lan_url: to.lan_url.clone(), tailscale_url: to.tailscale_url.clone(), request_id: proof.request_id.clone(), nonce_hash: hash_sync_device_key(&proof.nonce) })
    }

    /// The new computer gave up, or this Hub stepped down.
    pub fn end_pause(&mut self, proof: &SignInProof, now: Instant) -> bool {
        let ours = self.pause_of(proof, now).is_ok();
        if ours {
            self.pause = None;
        }
        ours
    }
}

/// Where the new computer can be reached. It has one address or both.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NewAddress {
    #[serde(default)]
    pub lan_url: String,
    #[serde(default)]
    pub tailscale_url: String,
}

impl DaemonState {
    fn moves(&self) -> std::sync::MutexGuard<'_, Moves> {
        self.moves.lock().expect("moves lock")
    }

    pub fn moved(&self) -> Option<Moved> {
        serde_json::from_str(&self.lock_store().get_setting(SETTING_MOVED).ok().flatten()?).ok()
    }

    pub fn stopped(&self) -> Option<Stopped> {
        if matches!(self.receiving(), Some(HubMove::Copying | HubMove::Asking)) {
            return Some(Stopped::Receiving);
        }
        if self.moved().is_some() {
            return Some(Stopped::Moved);
        }
        if self.moves().is_paused(Instant::now()) {
            return Some(Stopped::Moving);
        }
        self.replaced_by().map(|_| Stopped::Replaced)
    }

    /// The new computer died before devices followed it, or a parent changed their mind.
    pub async fn take_charge_again(&self, peer: &PeerIdentity, pin: Option<&str>) -> Result<(), (u16, String)> {
        let moved = self.moved().ok_or((409, "This Hub is already in charge.".to_string()))?;
        self.confirm_owner(peer, pin)?;
        let at = NewAddress { lan_url: moved.lan_url.clone(), tailscale_url: moved.tailscale_url.clone() };
        crate::term::remember_other_copy(&self.lock_store(), &moved.computer, at).map_err(|e| (500, e))?;
        self.sign_above(&moved.term).map_err(|e| (500, e))?;
        // The new computer stops before this one starts. If it doesn't answer, it is broken or off, and this Hub
        // tells it as soon as it is back.
        self.stop_other_copy().await;
        // Until this is gone the Hub stays stopped, so it is never in charge without its new term.
        let store = self.lock_store();
        store.delete_setting(SETTING_MOVED).map_err(|e| (500, e.to_string()))?;
        let _ = store.append_audit(AuditSeverity::Warn, &peer.username, "hub_took_charge", &format!("a parent took the Hub back from '{}'", moved.computer));
        drop(store);
        self.alert_parents("hub_took_charge", "A parent moved Vesper back to its old computer. If that wasn't you, open Vesper now.");
        Ok(())
    }

    /// Empties this computer once the new Hub runs, so it can be used for something else or connected as a
    /// child's computer. Devices that haven't followed by then must be paired again.
    pub async fn erase_moved(&self, peer: &PeerIdentity, pin: Option<&str>) -> Result<(), (u16, String)> {
        let moved = self.moved().ok_or((409, "Only a Hub that moved to another computer can be erased.".to_string()))?;
        self.confirm_owner(peer, pin)?;
        let key = self.hub_pin().ok_or((500, "this Hub's key can't be read".to_string()))?;
        let mut runs = false;
        for url in [&moved.lan_url, &moved.tailscale_url].into_iter().filter(|u| !u.is_empty()) {
            runs = runs || holds_key(url, &key).await;
        }
        if !runs {
            return Err((409, format!("Vesper on {} doesn't answer, and this computer has the only other copy. Turn it on first.", moved.computer)));
        }
        let port = close_tailscale(&self.web_socket_path, self.dry_run).await.map_err(|e| (409, format!("Nothing was erased, because this computer's Tailscale address is still open: {e} Then click Erase This Old Hub again.")))?;
        self.alert_parents("hub_erased", "A parent is erasing Vesper on its old computer. If that wasn't you, open Vesper now.");
        // The phones to tell are in the database that goes away.
        tokio::time::sleep(Duration::from_secs(1)).await;
        self.start_over(&peer.username).map_err(|e| {
            // Still the old Hub, so its devices have to reach it.
            if let Some(port) = port {
                let _ = crate::setup::configure_tailscale_serve(&self.web_socket_path, port, false, self.dry_run);
            }
            (500, e)
        })
    }

    pub fn start_move(&self, body: SignInStart, address: &str, hub_key: &str) -> Result<SignInStarted, Refusal> {
        if self.stopped().is_some() {
            return Err((409, "this Hub is not in charge, so it can't be moved"));
        }
        if !self.can_accept_spoke_pairing() {
            return Err((403, "this computer is not a Vesper Hub"));
        }
        self.moves().start(body, address, hub_key, Instant::now())
    }

    pub fn confirm_move(&self, proof: &SignInProof) -> Result<(), Refusal> {
        self.moves().confirm(proof, Instant::now())?;
        // Without a name, because the console would announce a sign-in. Overview shows the request.
        self.emit_event(Event::SignInsChanged { computer: None });
        Ok(())
    }

    pub fn list_moves(&self) -> Vec<PendingSignIn> {
        self.moves().waiting(Instant::now())
    }

    /// Being signed in isn't enough to allow a move. Refusing one needs nothing more.
    pub fn resolve_move(&self, peer: &PeerIdentity, id: &str, allow: bool, pin: Option<&str>) -> Result<(), (u16, String)> {
        if allow {
            self.confirm_owner(peer, pin)?;
        }
        let computer = self.moves().resolve(id, allow, &peer.username, Instant::now()).ok_or((404, "This move expired. Start it again on the new computer.".to_string()))?;
        let (severity, action, text) = if allow {
            (AuditSeverity::Severe, "hub_move_allowed", format!("allowed '{computer}' to become the Hub"))
        } else {
            (AuditSeverity::Warn, "hub_move_refused", format!("refused to move the Hub to '{computer}'"))
        };
        let _ = self.lock_store().append_audit(severity, &peer.username, action, &text);
        self.emit_event(Event::SignInsChanged { computer: None });
        if allow {
            self.alert_parents(action, "A parent allowed Vesper to move to another computer. If that wasn't you, open Vesper now.");
        }
        Ok(())
    }

    /// Answers `moved` for good once this Hub stepped down, so the new one can ask again after a lost reply.
    pub fn poll_move(&self, proof: &SignInProof) -> Result<(Asked, Option<SignedHubTerm>), Refusal> {
        if let Some(moved) = self.moved().filter(|m| m.is_for(proof)) {
            return Ok((Asked::Allowed, Some(moved.term)));
        }
        self.moves().poll(proof, Instant::now()).map(|asked| (asked, None))
    }

    pub fn copy_for_move(&self, proof: &SignInProof) -> Result<Vec<u8>, (u16, String)> {
        let by = self.moves().take_copy(proof, Instant::now()).map_err(|(s, e)| (s, e.to_string()))?;
        let _ = self.lock_store().append_audit(AuditSeverity::Warn, &by, "hub_move_copied", "sent the Hub's data to the new computer");
        self.export_hub_snapshot_bytes().map_err(|e| (500, e))
    }

    /// The new computer gives up. Ends the pause, so this Hub can't step down for it any more. If it already
    /// has, returns the term, because then the new computer is the Hub.
    pub fn cancel_move(&self, proof: &SignInProof) -> Option<SignedHubTerm> {
        let mut moves = self.moves();
        moves.end_pause(proof, Instant::now());
        self.moved().filter(|m| m.is_for(proof)).map(|m| m.term)
    }

    /// The new computer has checked its copy. Steps down only if every address it names answers with this
    /// Hub's key, because devices will be sent there.
    pub async fn step_down(&self, proof: &SignInProof, to: NewAddress) -> Result<SignedHubTerm, (u16, String)> {
        if let Some(moved) = self.moved().filter(|m| m.is_for(proof)) {
            return Ok(moved.term);
        }
        let pin = self.hub_pin().ok_or((500, "this Hub's key can't be read".to_string()))?;
        if to.lan_url.is_empty() && to.tailscale_url.is_empty() {
            return Err((400, "the new computer has no address".to_string()));
        }
        for url in [&to.lan_url, &to.tailscale_url].into_iter().filter(|u| !u.is_empty()) {
            if !holds_key(url, &pin).await {
                return Err((409, format!("this Hub can't reach the new computer at {url}")));
            }
        }
        // Held to the end, so the pause can't run out between the check and the write.
        let mut moves = self.moves();
        if let Some(moved) = self.moved().filter(|m| m.is_for(proof)) {
            return Ok(moved.term); // The same request arrived twice.
        }
        let term = self.next_term(&to.lan_url, &to.tailscale_url).map_err(|e| (500, e))?;
        let moved = moves.step_down(proof, term.clone(), &to, Instant::now()).map_err(|(s, e)| (s, e.to_string()))?;
        {
            // One setting holds the term too: this Hub either stepped down or it didn't.
            let store = self.lock_store();
            store.set_setting(SETTING_MOVED, &serde_json::json!(moved).to_string()).map_err(|e| (500, e.to_string()))?;
            let _ = store.append_audit(AuditSeverity::Warn, "system", "hub_moved", &format!("'{}' is the Hub now", moved.computer));
        }
        moves.end_pause(proof, Instant::now());
        drop(moves);
        self.clear_all_web_sessions();
        Ok(term)
    }
}

/// Takes the console off the tailnet, where everyone would be a parent on a Hub without an owner. Fails unless it
/// is surely off. Returns the port it had. The message says what to do.
async fn close_tailscale(web_socket: &std::path::Path, dry_run: bool) -> Result<Option<u16>, String> {
    let Some(port) = crate::setup::tailscale_serve_port(web_socket).await? else { return Ok(None) };
    if dry_run {
        return Err(format!("A test run changes nothing in Tailscale. In a terminal on this computer, run: sudo tailscale serve --https={port} off."));
    }
    let done = crate::setup::tailscale(&["serve", &format!("--https={port}"), "off"]).await;
    if crate::setup::tailscale_serve_port(web_socket).await?.is_none() {
        return Ok(Some(port));
    }
    let why = done.map_or_else(|e| e.to_string(), |o| String::from_utf8_lossy(&o.stderr).trim().to_string());
    Err(format!("Tailscale did not close it ({why}). In a terminal on this computer, run: sudo tailscale serve --https={port} off."))
}

/// The encrypted address of a copy of this Hub, and the key to check there. Home Wi-Fi addresses prove the key in the
/// TLS handshake. Over Tailscale the certificate proves the name instead.
pub fn encrypted<'a>(url: &str, pin: &'a str) -> Option<(String, Option<&'a str>)> {
    match TrustedHub::new(url, pin) {
        Some(home) => Some((home.https_url(), Some(pin))),
        None => url.starts_with("https://").then(|| (url.trim_end_matches('/').to_string(), None)),
    }
}

/// Whether the Hub key is behind `url`. Over Tailscale the computer there says which key it holds.
async fn holds_key(url: &str, pin: &str) -> bool {
    #[derive(Deserialize)]
    struct Holder {
        hub_pin: String,
    }
    let Some((base, key)) = encrypted(url, pin) else { return false };
    let reply = vesper_common::http_client::curl_request_ext("GET", &format!("{base}/api/move/check"), 10, &[], None, None, key, None).await;
    reply.ok().and_then(|raw| serde_json::from_slice::<Holder>(&raw).ok()).is_some_and(|h| h.hub_pin == pin)
}

/// What both computers' codes cover for a move, from what they cover for a sign-in.
pub fn code_key(hub_key: &str) -> String {
    format!("move {hub_key}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use vesper_common::crypto::{generate_random_hex, sign_in_code, sign_in_commitment};

    const KEY: &str = "sha256//hub";

    fn ask(m: &mut Moves, address: &str, now: Instant) -> SignInProof {
        let nonce = generate_random_hex(16);
        let body = SignInStart { commitment: sign_in_commitment(&nonce), computer: "new-server".into(), username: String::new() };
        let started = m.start(body, address, KEY, now).unwrap();
        let proof = SignInProof { request_id: started.request_id, nonce };
        m.confirm(&proof, now).unwrap();
        let shown = m.waiting(now).pop().unwrap().code;
        assert_eq!(shown, sign_in_code(&code_key(KEY), &proof.nonce, &started.hub_nonce, "new-server"));
        proof
    }

    fn allowed(m: &mut Moves, now: Instant) -> SignInProof {
        let proof = ask(m, "192.168.1.9", now);
        assert_eq!(m.poll(&proof, now), Ok(Asked::Waiting));
        assert!(!m.is_paused(now), "asking changes nothing");
        m.resolve(&proof.request_id, true, "pat", now).unwrap();
        assert_eq!(m.poll(&proof, now), Ok(Asked::Allowed));
        proof
    }

    fn term() -> SignedHubTerm {
        SignedHubTerm { signed: "s".into(), key: "k".into(), sig: "g".into() }
    }

    #[test]
    fn only_the_computer_a_parent_allowed_gets_the_copy_and_only_once() {
        let (mut m, now) = (Moves::default(), Instant::now());
        let waiting = ask(&mut m, "192.168.1.8", now);
        assert!(m.take_copy(&waiting, now).is_err(), "not before a parent allows it");
        let proof = allowed(&mut m, now);
        let guess = SignInProof { nonce: "another number".into(), ..proof.clone() };
        for other in [&waiting, &guess] {
            assert!(m.take_copy(other, now).is_err());
            assert!(m.step_down(other, term(), &NewAddress::default(), now).is_err());
            assert!(!m.end_pause(other, now), "nor can it end the pause");
        }
        assert!(m.step_down(&proof, term(), &NewAddress::default(), now).is_err(), "this Hub never steps down before the copy is out");
        assert_eq!(m.poll(&proof, now), Ok(Asked::Allowed), "a lost reply can be asked for again");
        assert_eq!(m.take_copy(&proof, now).unwrap(), "pat");
        assert!(m.take_copy(&proof, now).is_err());

        let moved = m.step_down(&proof, term(), &NewAddress::default(), now).unwrap();
        assert!(moved.is_for(&proof));
        assert!(!moved.is_for(&guess) && !moved.is_for(&waiting));
    }

    #[test]
    fn a_pause_that_runs_out_leaves_this_hub_in_charge() {
        let (mut m, now) = (Moves::default(), Instant::now());
        let proof = allowed(&mut m, now);
        m.take_copy(&proof, now).unwrap();
        let last = now + PAUSE - Duration::from_millis(1);
        assert!(m.is_paused(last) && m.step_down(&proof, term(), &NewAddress::default(), last).is_ok());
        let over = now + PAUSE;
        assert!(!m.is_paused(over));
        assert!(m.step_down(&proof, term(), &NewAddress::default(), over).is_err(), "a late answer can't step it down");
        assert!(m.poll(&proof, over).is_err(), "nor start the pause again");
    }

    #[test]
    fn one_move_at_a_time_and_a_refused_one_never_pauses() {
        let (mut m, now) = (Moves::default(), Instant::now());
        let second = ask(&mut m, "192.168.1.8", now);
        m.resolve(&second.request_id, true, "pat", now).unwrap();
        let first = allowed(&mut m, now);
        assert_eq!(m.poll(&second, now).unwrap_err().0, 409);
        assert!(m.end_pause(&first, now) && !m.is_paused(now));

        let refused = ask(&mut m, "192.168.1.7", now);
        m.resolve(&refused.request_id, false, "pat", now).unwrap();
        assert_eq!(m.poll(&refused, now), Ok(Asked::Refused));
        assert!(!m.is_paused(now) && m.take_copy(&refused, now).is_err());
    }
}
