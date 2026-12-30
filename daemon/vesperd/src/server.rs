use vesper_common::MAX_WIRE_LINE_BYTES;
use vesper_common::auth::PeerIdentity;
use vesper_common::protocol::{ErrorCode, Event, Request, Response};
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Semaphore;
use tokio::sync::broadcast::error::RecvError;
use tracing::{debug, info, warn};

use crate::state::DaemonState;

pub async fn bind_ctl_socket(path: &Path) -> std::io::Result<UnixListener> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o755));
    }
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    let listener = UnixListener::bind(path)?;
    // Socket is connectible by local users; every operation is authorized via SO_PEERCRED.
    fs::set_permissions(path, fs::Permissions::from_mode(0o666))?;
    info!(socket = %path.display(), "listening on control Unix socket");
    Ok(listener)
}

/// Enough for a tray, a terminal and scripts. Without a limit, a child could use up vesperd's file
/// descriptors, and it could then no longer see the sessions and programs it has to stop.
const MAX_CONNECTIONS_PER_USER: usize = 32;
const FIRST_LINE_TIMEOUT: Duration = Duration::from_secs(10);

pub async fn serve_ctl(listener: UnixListener, state: Arc<DaemonState>) {
    let mut users: HashMap<u32, Arc<Semaphore>> = HashMap::new();
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let Ok(uid) = stream.peer_cred().map(|c| c.uid()) else { continue };
                let slots = users.entry(uid).or_insert_with(|| Arc::new(Semaphore::new(MAX_CONNECTIONS_PER_USER)));
                let Ok(slot) = Arc::clone(slots).try_acquire_owned() else {
                    debug!(uid, "too many control connections");
                    continue;
                };
                let state = Arc::clone(&state);
                tokio::spawn(async move {
                    handle_connection(stream, state).await;
                    drop(slot);
                });
            }
            Err(e) => {
                warn!("ctl socket accept error: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

async fn handle_connection(stream: UnixStream, state: Arc<DaemonState>) {
    let cred = match stream.peer_cred() {
        Ok(c) => c,
        Err(e) => {
            warn!("failed to read SO_PEERCRED: {e}");
            return;
        }
    };
    let peer = PeerIdentity::from_peer_cred(cred.uid(), cred.gid(), cred.pid());
    debug!(
        uid = peer.uid,
        user = %peer.username,
        admin = peer.is_admin,
        "accepted control connection"
    );

    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let mut buf = Vec::new();

    let first_line = tokio::time::timeout(FIRST_LINE_TIMEOUT, read_bounded_line(&mut reader, &mut buf, MAX_WIRE_LINE_BYTES));
    match first_line.await.unwrap_or(Ok(0)) {
        Ok(0) => return,
        Ok(_) => {}
        Err(msg) => {
            let _ = write_json_line(&mut write_half, &Response::err(ErrorCode::BadRequest, msg))
                .await;
            return;
        }
    }

    let req: Request = match serde_json::from_slice(&buf) {
        Ok(r) => r,
        Err(e) => {
            let _ = write_json_line(
                &mut write_half,
                &Response::err(ErrorCode::BadRequest, format!("invalid JSON request: {e}")),
            )
            .await;
            return;
        }
    };

    if let Request::EnterPin { grant_mins, target } = req {
        return crate::pin_entry::serve(state, peer, grant_mins, target, reader, write_half).await;
    }

    let is_subscribe = matches!(req, Request::SubscribeEvents);
    let resp = match req {
        Request::ReceiveHub { hub_url, hub_key, proof } => crate::hub_receive::start(&state, &peer, &hub_url, hub_key, proof),
        Request::AcceptPairingChallenge => crate::pair::accept(&state, &peer).await,
        req => state.handle_request(&peer, req),
    };
    if write_json_line(&mut write_half, &resp).await.is_err() {
        return;
    }

    if is_subscribe {
        let mut rx = state.subscribe();
        loop {
            match rx.recv().await {
                Ok(event) => {
                    let eff_peer = state.effective_peer(&peer);
                    if !event_visible_to(&event, &eff_peer) {
                        continue;
                    }
                    if write_json_line(&mut write_half, &event).await.is_err() {
                        break;
                    }
                }
                Err(RecvError::Lagged(skipped)) => {
                    debug!(uid = peer.uid, skipped, "event subscriber lagged");
                }
                Err(RecvError::Closed) => break,
            }
        }
    }
}

pub(crate) fn event_visible_to(event: &Event, peer: &PeerIdentity) -> bool {
    if peer.is_admin {
        return true;
    }
    match event {
        Event::StatusChanged { child_uid, .. }
        | Event::Warning { child_uid, .. }
        | Event::LockOverlay { child_uid, .. }
        | Event::AppWarning { child_uid, .. }
        | Event::AppBlocked { child_uid, .. }
        | Event::RemoteSessionChanged { child_uid, .. } => *child_uid == peer.uid,
        Event::LocalAiChanged { child_uid, .. } => {
            child_uid.is_none_or(|uid| uid == peer.uid)
        }
        Event::RequestCreated { request } | Event::RequestResolved { request } => {
            request.child_uid == peer.uid
        }
        Event::SecurityAlert { .. }
        | Event::MaintJobUpdated { .. }
        | Event::UnclaimedDevicesChanged { .. }
        | Event::SignInsChanged { .. }
        | Event::ReleaseChecked { .. } => false,
        Event::ThemeChanged { .. } | Event::PairCodeRequested { .. } => true,
    }
}

async fn read_bounded_line<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> Result<usize, String> {
    buf.clear();
    let mut total = 0usize;
    loop {
        let available = reader
            .fill_buf()
            .await
            .map_err(|e| format!("read error: {e}"))?;
        if available.is_empty() {
            return Ok(total);
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if total + take > max_bytes {
                return Err(format!("request exceeds {max_bytes} byte limit"));
            }
            buf.extend_from_slice(&available[..pos]);
            reader.consume(take);
            return Ok(total + take);
        }
        let len = available.len();
        if total + len > max_bytes {
            return Err(format!("request exceeds {max_bytes} byte limit"));
        }
        buf.extend_from_slice(available);
        total += len;
        reader.consume(len);
    }
}

pub(crate) async fn write_json_line<W: AsyncWriteExt + Unpin, T: serde::Serialize>(
    writer: &mut W,
    value: &T,
) -> std::io::Result<()> {
    let mut bytes = serde_json::to_vec(value)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    bytes.push(b'\n');
    writer.write_all(&bytes).await?;
    writer.flush().await
}
