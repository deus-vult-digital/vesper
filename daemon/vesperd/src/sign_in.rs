//! A parent's computer asks to sign in, both screens show the same code, and a signed-in parent allows it.
//! The computer then gets its own Guardian token, which a parent can revoke. Nothing here is saved.

use std::time::{Duration, Instant};
use vesper_common::crypto::{generate_random_hex, sign_in_code, sign_in_commitment};
use vesper_common::protocol::{PendingSignIn, SignInStart, SignInStarted};

use crate::sync::constant_time_eq;

const TTL: Duration = Duration::from_secs(5 * 60);
/// Starts allowed from one address within `TTL`.
const MAX_STARTS: usize = 5;
/// Starts allowed from all addresses together, so nobody can keep asking until two codes happen to match.
const MAX_TOTAL: usize = 20;

#[derive(PartialEq)]
enum Stage {
    Started,
    Waiting { nonce: String, code: String },
    Approved { nonce: String, by: String },
    Refused { nonce: String },
    /// Replaced by a newer request or handed its token. Still counts toward the limits.
    Closed,
}

struct SignIn {
    id: String,
    address: String,
    computer: String,
    hub_key: String,
    commitment: String,
    hub_nonce: String,
    started: Instant,
    stage: Stage,
}

#[derive(Default)]
pub struct SignIns(Vec<SignIn>);

pub enum Polled {
    Waiting,
    Refused,
    /// Give the computer a token, on behalf of the parent who allowed it.
    Approved { computer: String, by: String },
}

type Refusal = (u16, &'static str);
const GONE: Refusal = (404, "this sign-in expired. Start it again");

impl SignIns {
    fn prune(&mut self, now: Instant) {
        self.0.retain(|s| now.duration_since(s.started) < TTL);
    }

    pub fn start(&mut self, body: SignInStart, address: &str, hub_key: &str, now: Instant) -> Result<SignInStarted, Refusal> {
        self.prune(now);
        let computer = body.computer.trim();
        if computer.is_empty() || computer.len() > 64 || computer.chars().any(crate::local_ai::is_hidden) {
            return Err((400, "the computer's name must be 1 to 64 printable characters"));
        }
        if body.commitment.len() != 64 {
            return Err((400, "invalid sign-in request"));
        }
        let mine = || self.0.iter().filter(|s| s.address == address);
        if mine().any(|s| matches!(s.stage, Stage::Refused { .. })) {
            return Err((429, "a parent refused this computer. Wait 5 minutes before asking again"));
        }
        if mine().count() >= MAX_STARTS {
            return Err((429, "too many sign-ins from this address. Wait 5 minutes"));
        }
        for old in self.0.iter_mut().filter(|s| s.address == address && !matches!(s.stage, Stage::Approved { .. })) {
            old.stage = Stage::Closed;
        }
        if self.0.len() >= MAX_TOTAL {
            return Err((429, "too many computers are signing in. Wait 5 minutes"));
        }
        let sign_in = SignIn {
            id: generate_random_hex(16),
            address: address.to_string(),
            computer: computer.to_string(),
            hub_key: hub_key.to_string(),
            commitment: body.commitment,
            hub_nonce: generate_random_hex(16),
            started: now,
            stage: Stage::Started,
        };
        let reply = SignInStarted { request_id: sign_in.id.clone(), hub_nonce: sign_in.hub_nonce.clone() };
        self.0.push(sign_in);
        Ok(reply)
    }

    /// The computer shows its number. Only now does the request appear to parents. Returns the computer's name.
    pub fn confirm(&mut self, id: &str, nonce: &str, now: Instant) -> Result<String, Refusal> {
        self.prune(now);
        let s = self.0.iter_mut().find(|s| s.id == id && s.stage == Stage::Started).ok_or(GONE)?;
        if !constant_time_eq(&sign_in_commitment(nonce), &s.commitment) {
            s.stage = Stage::Closed;
            return Err((403, "invalid sign-in request"));
        }
        let code = sign_in_code(&s.hub_key, nonce, &s.hub_nonce, &s.computer);
        s.stage = Stage::Waiting { nonce: nonce.to_string(), code };
        Ok(s.computer.clone())
    }

    pub fn poll(&mut self, id: &str, nonce: &str, now: Instant) -> Result<Polled, Refusal> {
        self.prune(now);
        let s = self.0.iter_mut().find(|s| s.id == id).ok_or(GONE)?;
        let known = match &s.stage {
            Stage::Waiting { nonce, .. } | Stage::Approved { nonce, .. } | Stage::Refused { nonce } => nonce,
            Stage::Started | Stage::Closed => return Err(GONE),
        };
        if !constant_time_eq(known, nonce) {
            return Err(GONE);
        }
        match &s.stage {
            Stage::Approved { by, .. } => {
                let approved = Polled::Approved { computer: s.computer.clone(), by: by.clone() };
                s.stage = Stage::Closed;
                Ok(approved)
            }
            Stage::Refused { .. } => Ok(Polled::Refused),
            _ => Ok(Polled::Waiting),
        }
    }

    pub fn resolve(&mut self, id: &str, approve: bool, by: &str, now: Instant) -> Option<String> {
        self.prune(now);
        let s = self.0.iter_mut().find(|s| s.id == id)?;
        let Stage::Waiting { nonce, .. } = &s.stage else { return None };
        let nonce = nonce.clone();
        s.stage = if approve { Stage::Approved { nonce, by: by.to_string() } } else { Stage::Refused { nonce } };
        Some(s.computer.clone())
    }

    pub fn waiting(&mut self, now: Instant) -> Vec<PendingSignIn> {
        self.prune(now);
        let pending = |s: &SignIn| match &s.stage {
            Stage::Waiting { code, .. } => Some(PendingSignIn {
                request_id: s.id.clone(),
                computer: s.computer.clone(),
                address: s.address.clone(),
                code: code.clone(),
            }),
            _ => None,
        };
        self.0.iter().filter_map(pending).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(s: &mut SignIns, address: &str, now: Instant) -> Result<(SignInStarted, String), Refusal> {
        let nonce = generate_random_hex(16);
        let body = SignInStart { commitment: sign_in_commitment(&nonce), computer: "robin-desktop (robin)".into(), username: "robin".into() };
        s.start(body, address, "sha256//hub", now).map(|started| (started, nonce))
    }

    fn ask_and_confirm(s: &mut SignIns, address: &str, now: Instant) -> (String, String) {
        let (started, nonce) = ask(s, address, now).unwrap();
        s.confirm(&started.request_id, &nonce, now).unwrap();
        (started.request_id, nonce)
    }

    #[test]
    fn an_allowed_sign_in_hands_over_access_once_and_only_to_the_computer_that_asked() {
        let (mut s, now) = (SignIns::default(), Instant::now());
        let (started, nonce) = ask(&mut s, "192.168.1.9", now).unwrap();
        let id = started.request_id;
        assert!(s.waiting(now).is_empty(), "parents see nothing before the computer shows its number");
        assert!(s.resolve(&id, true, "pat", now).is_none(), "and can't allow it yet");
        s.confirm(&id, &nonce, now).unwrap();
        assert_eq!(s.waiting(now)[0].code, sign_in_code("sha256//hub", &nonce, &started.hub_nonce, "robin-desktop (robin)"));
        assert!(matches!(s.poll(&id, &nonce, now), Ok(Polled::Waiting)));
        assert!(s.resolve(&id, true, "pat", now).is_some());
        assert!(s.poll(&id, "someone else's number", now).is_err());
        assert!(matches!(s.poll(&id, &nonce, now), Ok(Polled::Approved { by, .. }) if by == "pat"));
        assert!(s.poll(&id, &nonce, now).is_err());
    }

    #[test]
    fn a_name_that_could_read_as_another_computers_is_refused() {
        let (mut s, now) = (SignIns::default(), Instant::now());
        let mut start = |computer: &str| {
            let body = SignInStart { commitment: sign_in_commitment("n"), computer: computer.into(), username: "robin".into() };
            s.start(body, computer, "sha256//hub", now).map(|_| ()).map_err(|e| e.0)
        };
        for name in ["robin\u{202e}potksed", "robin\u{2028}desktop", "robin\u{200b}", "robin\ndesktop", ""] {
            assert_eq!(start(name), Err(400), "{name:?}");
        }
        assert_eq!(start("Zoë's desktop"), Ok(()));
    }

    #[test]
    fn a_number_that_was_not_committed_to_ends_the_sign_in() {
        let (mut s, now) = (SignIns::default(), Instant::now());
        let (started, nonce) = ask(&mut s, "192.168.1.9", now).unwrap();
        assert_eq!(s.confirm(&started.request_id, "another number", now).unwrap_err().0, 403);
        assert!(s.confirm(&started.request_id, &nonce, now).is_err(), "no second try");
        assert!(s.waiting(now).is_empty());
    }

    #[test]
    fn requests_expire_and_a_refusal_blocks_only_that_address() {
        let (mut s, now) = (SignIns::default(), Instant::now());
        let (id, nonce) = ask_and_confirm(&mut s, "192.168.1.9", now);
        s.resolve(&id, false, "pat", now).unwrap();
        assert!(matches!(s.poll(&id, &nonce, now), Ok(Polled::Refused)));
        assert_eq!(ask(&mut s, "192.168.1.9", now).unwrap_err().0, 429);
        let (other, _) = ask_and_confirm(&mut s, "192.168.1.10", now);
        assert!(s.resolve(&other, true, "pat", now + TTL).is_none(), "an expired request can't be allowed");
        assert!(ask(&mut s, "192.168.1.9", now + TTL).is_ok());
    }

    #[test]
    fn starts_are_limited_per_address_and_in_total_even_when_replaced() {
        let (mut s, now) = (SignIns::default(), Instant::now());
        for _ in 0..MAX_STARTS {
            ask_and_confirm(&mut s, "192.168.1.9", now);
            assert_eq!(s.waiting(now).len(), 1, "a new request replaces the last one");
        }
        assert_eq!(ask(&mut s, "192.168.1.9", now).unwrap_err().0, 429);
        for i in MAX_STARTS..MAX_TOTAL {
            assert!(ask(&mut s, &format!("192.168.2.{i}"), now).is_ok());
        }
        assert_eq!(ask(&mut s, "192.168.3.1", now).unwrap_err().0, 429);
    }
}
