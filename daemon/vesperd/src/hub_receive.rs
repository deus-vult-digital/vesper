//! Moving a Hub to another computer: the new computer's side. `hub_move.rs` is the old Hub's.
//!
//! A parent has allowed the move on the old Hub. This computer fetches the copy, checks it, and answers with
//! the old Hub's key so that the old Hub can find it. It takes over only once the old Hub says that it stepped
//! down, and keeps asking after a lost reply or a restart, because only that answer tells which one is the Hub.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};
use vesper_common::auth::PeerIdentity;
use vesper_common::db::Store;
use vesper_common::http_client::curl_request_raw;
use vesper_common::protocol::{ErrorCode, HubMove, Response, ResponseData, SignInProof, SignedHubTerm, SyncRole, TrustedHub, is_newer_semver};

use crate::hub_move::NewAddress;
use crate::state::{DaemonState, is_local_admin};

const SETTING_RECEIVING: &str = "hub_receiving";
const RETRY: Duration = Duration::from_secs(5);

/// The old Hub, and the number that proves a parent allowed this computer. Saved before the old Hub is asked
/// to step down, next to its copy. Taking over replaces the database, and this with it.
#[derive(Clone, Serialize, Deserialize)]
struct OldHub {
    url: String,
    /// `None` over Tailscale.
    key: Option<String>,
    proof: SignInProof,
    #[serde(default)]
    to: NewAddress,
}

impl OldHub {
    async fn call(&self, step: &str, extra: Value) -> Result<(u16, Vec<u8>), String> {
        let pinned = self.key.as_deref().and_then(|k| TrustedHub::new(&self.url, k));
        let base = pinned.as_ref().map_or_else(|| self.url.clone(), TrustedHub::https_url);
        if !base.starts_with("https://") {
            return Err("this address can't be encrypted".into());
        }
        let mut body = json!(self.proof);
        if let (Value::Object(body), Value::Object(extra)) = (&mut body, extra) {
            body.extend(extra);
        }
        let headers = [("Content-Type", "application/json".to_string())];
        let body = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
        let (status, reply, _) = curl_request_raw("POST", &format!("{base}/api/move/{step}"), 60, &headers, None, None, self.key.as_deref(), Some(&body)).await?;
        Ok((status, reply))
    }

    /// Asks until the old Hub answers. `Ok` once it stepped down. `Err` means it is still in charge and can't
    /// step down for this computer any more, however late an earlier request arrives.
    async fn step_down(&self) -> Result<SignedHubTerm, String> {
        let mut refused = None;
        loop {
            let step = if refused.is_none() { "step-down" } else { "cancel" };
            match self.call(step, json!(self.to)).await {
                Ok((200, reply)) => {
                    let term = serde_json::from_slice::<Value>(&reply).ok().and_then(|v| serde_json::from_value(v["term"].clone()).ok());
                    match (term, refused) {
                        (Some(term), _) => return Ok(term),
                        (None, Some(why)) => return Err(why),
                        (None, None) => refused = Some("the old Hub sent an unexpected answer".to_string()),
                    }
                }
                Ok((400..=499, reply)) if refused.is_none() => refused = Some(error_text(&reply)),
                Ok((status, _)) => warn!("the old Hub answered with HTTP {status}, asking again"),
                Err(e) => warn!("no answer from the old Hub, asking again: {e}"),
            }
            if refused.is_none() || step == "cancel" {
                tokio::time::sleep(RETRY).await;
            }
        }
    }
}

fn error_text(reply: &[u8]) -> String {
    let reply: Value = serde_json::from_slice(reply).unwrap_or_default();
    reply["error"].as_str().unwrap_or("the old Hub refused").to_string()
}

pub fn status(state: &DaemonState) -> Response {
    match state.receiving() {
        Some(stage) => Response::ok(ResponseData::HubMove(stage)),
        None => Response::err(ErrorCode::NotFound, "no Hub is moving to this computer"),
    }
}

/// `peer` is on this computer's control socket.
pub fn start(state: &Arc<DaemonState>, peer: &PeerIdentity, url: &str, key: Option<String>, proof: SignInProof) -> Response {
    if !is_local_admin(peer) {
        return Response::err(ErrorCode::Forbidden, "only an administrator on this computer can move a Hub here");
    }
    if state.effective_sync_role() == SyncRole::Spoke || !state.is_empty() || state.has_parent_pin() || !state.begin_receiving() {
        return Response::err(ErrorCode::Conflict, "this computer is already set up, so a Hub can't move to it");
    }
    let old = OldHub { url: url.trim().trim_end_matches('/').to_string(), key, proof, to: NewAddress::default() };
    let state = Arc::clone(state);
    tokio::spawn(async move {
        let done = match prepare(&state, old.clone()).await {
            Ok((old, db)) => take_over(&state, &old, &db).await,
            Err(e) => {
                // Lets the old Hub carry on at once. Without this it does so when its pause ends.
                let _ = old.call("cancel", json!({})).await;
                Err(e)
            }
        };
        finish(&state, done);
    });
    Response::ok(ResponseData::HubMove(HubMove::Copying))
}

/// After a restart. A copy without the note that goes with it is from a move that never got to asking.
pub fn resume(state: &Arc<DaemonState>) {
    let path = state.incoming_copy();
    let saved = state.get_json_setting::<OldHub>(SETTING_RECEIVING);
    let (Some(old), Ok(db)) = (saved, std::fs::read(&path)) else {
        let _ = std::fs::remove_file(&path);
        let _ = state.lock_store().delete_setting(SETTING_RECEIVING);
        return;
    };
    info!(old_hub = %old.url, "a Hub was moving here when this computer stopped, asking the old one again");
    state.begin_receiving();
    let state = Arc::clone(state);
    tokio::spawn(async move {
        // The network may not be up yet. Only the old Hub's answer decides whether to give up, because it may
        // have stepped down already.
        if let Err(e) = answer_as_old_hub(&state, &db, &old) {
            warn!("the old Hub can't check this computer yet: {e}");
        }
        let done = take_over(&state, &old, &db).await;
        finish(&state, done);
    });
}

fn finish(state: &DaemonState, done: Result<(), String>) {
    if done.is_err() {
        state.stop_answering_as_old_hub();
    }
    let _ = state.lock_store().delete_setting(SETTING_RECEIVING);
    let _ = std::fs::remove_file(state.incoming_copy());
    state.set_receiving(match done {
        Ok(()) => HubMove::Done,
        Err(message) => {
            warn!("the Hub did not move here: {message}");
            HubMove::Failed { message }
        }
    });
}

/// Everything that can fail without the old Hub stepping down.
async fn prepare(state: &DaemonState, mut old: OldHub) -> Result<(OldHub, Vec<u8>), String> {
    let (status, reply) = old.call("version", json!({})).await?;
    let version = serde_json::from_slice::<Value>(&reply).unwrap_or_default()["version"].as_str().unwrap_or_default().to_string();
    if status != 200 || is_newer_semver(&version, env!("CARGO_PKG_VERSION")) {
        return Err(format!("the old Hub runs Vesper {version}. Update Vesper on this computer first"));
    }
    let (status, db) = old.call("copy", json!({})).await?;
    if status != 200 {
        return Err(error_text(&db));
    }
    old.to = answer_as_old_hub(state, &db, &old)?;
    // The copy first: without it the note would promise something this computer can't do.
    write_private(&state.incoming_copy(), &db)?;
    state.lock_store().set_setting(SETTING_RECEIVING, &json!(old).to_string()).map_err(|e| e.to_string())?;
    Ok((old, db))
}

/// Opens the copy, and from now on proves to callers that this computer holds the old Hub's key. The old Hub
/// checks that before it steps down. Returns the addresses to check.
fn answer_as_old_hub(state: &DaemonState, db: &[u8], old: &OldHub) -> Result<NewAddress, String> {
    let copy = open_copy(db)?;
    let tls = crate::tls::load_or_create(&copy)?;
    if old.key.as_ref().is_some_and(|k| *k != tls.pin) {
        return Err("the copy is from a different Hub".into());
    }
    state.answer_with(tls, &copy, old.key.is_some())
}

fn open_copy(db: &[u8]) -> Result<Store, String> {
    let path = std::env::temp_dir().join(format!("vesper-move-{}.db", uuid::Uuid::new_v4()));
    write_private(&path, db)?;
    let copy = Store::open_in_memory().and_then(|mut s| s.restore_sqlite_snapshot(&path).map(|()| s));
    let _ = std::fs::remove_file(&path);
    copy.map_err(|e| format!("the copy can't be used: {e}"))
}

fn write_private(path: &PathBuf, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let _ = std::fs::remove_file(path);
    let mut file = std::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(path).map_err(|e| e.to_string())?;
    // Synced, because the old Hub may step down right after this.
    file.write_all(bytes).and_then(|()| file.sync_all()).map_err(|e| format!("can't save the copy: {e}"))
}

async fn take_over(state: &DaemonState, old: &OldHub, db: &[u8]) -> Result<(), String> {
    state.set_receiving(HubMove::Asking);
    state.open_firewall_for_move();
    let term = old.step_down().await?;
    // The old Hub has stepped down, so giving up is no longer an option.
    while let Err(e) = state.replace_database(db, "move", Some((&term, &old.url))) {
        warn!("could not take over yet, trying again: {e}");
        tokio::time::sleep(RETRY).await;
    }
    info!(old_hub = %old.url, "this computer is the Hub now");
    Ok(())
}
