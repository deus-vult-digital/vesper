use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpSocket, TcpStream, UnixListener};
use tokio::sync::Semaphore;
use tokio::sync::broadcast::error::RecvError;
use tracing::{debug, info, warn};
use vesper_common::auth::PeerIdentity;
use vesper_common::protocol::{
    ChildLocalAiPolicy, ConfigBackup, DaySchedule, DeviceKeyRecord, DevicePlatform, ErrorCode, FocusWindow, GrantKind, HubMovedTo,
    LocalAiHarness, Request, Response, ResponseData, SignInProof, SignedHubTerm, SyncHeartbeatRequest, SyncRole, SyncWaitReply, TimeWindow,
    WebFilterPolicy,
};

use crate::phone_alerts;
use crate::notify::{NotificationConfig, dispatch_test_notification, dispatch_weekly_digest};
use crate::pair::{PairAnnounceBody, PairLocalDecisionBody};
use crate::hub_move::{Asked, NewAddress, Stopped};
use crate::state::{DaemonState, HubProof};
use crate::sync::{constant_time_eq, handle_hub_heartbeat};

const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
const MAX_HTTP_BODY_BYTES: usize = 256 * 1024;
const MAX_SYNC_HTTP_BODY_BYTES: usize = 2 * 1024 * 1024;
const MAX_SNAPSHOT_HTTP_BODY_BYTES: usize = 64 * 1024 * 1024;
/// Per address, so one device on the Wi-Fi cannot shut parents and syncing laptops out.
const MAX_TCP_CONNECTIONS_PER_ADDRESS: usize = 64;
/// Leaves most of vesperd's file descriptors (`LimitNOFILE`) for watching sessions and programs.
const MAX_TCP_CONNECTIONS: usize = 1024;
const SESSION_COOKIE_NAME: &str = "vesper_session";

const ASSET_INDEX_HTML: &str = include_str!("../../../web/index.html");
const ASSET_APP_CSS: &str = include_str!("../../../web/app.css");
const ASSET_APP_JS: &str = include_str!("../../../web/app.js");
const ASSET_MANIFEST: &str = include_str!("../../../web/manifest.webmanifest");
const ASSET_SW_JS: &str = include_str!("../../../web/sw.js");
const ASSET_ICON_SVG: &str = include_str!("../../../web/icon.svg");

#[derive(Debug, Clone)]
pub struct WebConfig {
    /// Allowed `Tailscale-User-Login` emails/logins. Empty = any Tailnet identity forwarded by `tailscale serve`.
    pub allowed_parents: Vec<String>,
    /// Allow requests without `Tailscale-User-Login` (for local offline dev/tests only).
    pub allow_dev_unauth: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebTransport {
    UnixSocket,
    Tcp,
}

pub async fn bind_web_socket(path: &Path) -> std::io::Result<UnixListener> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    let listener = UnixListener::bind(path)?;
    // Strictly owner-only (0600): local non-root users (kids) are blocked by the kernel at connect(2).
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    info!(socket = %path.display(), "listening on Tailscale-only web Unix socket (mode 0600)");
    Ok(listener)
}

fn spawn_conn<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    stream: S,
    transport: WebTransport,
    state: &Arc<DaemonState>,
    config: &Arc<WebConfig>,
) {
    let (st, cfg) = (Arc::clone(state), Arc::clone(config));
    // The Unix socket is reached only through `tailscale serve`, which arrives encrypted.
    let encrypted = transport == WebTransport::UnixSocket;
    tokio::spawn(async move { handle_http_connection(stream, transport, encrypted, None, st, cfg).await });
}

/// Open TCP connections per address. An address is dropped once its last connection closes.
#[derive(Default)]
struct TcpSlots(HashMap<IpAddr, Arc<Semaphore>>);

impl TcpSlots {
    fn spawn(&mut self, stream: TcpStream, addr: IpAddr, state: &Arc<DaemonState>, config: &Arc<WebConfig>) {
        self.0.retain(|_, s| s.available_permits() < MAX_TCP_CONNECTIONS_PER_ADDRESS);
        let open: usize = self.0.values().map(|s| MAX_TCP_CONNECTIONS_PER_ADDRESS - s.available_permits()).sum();
        let slots = self.0.entry(addr).or_insert_with(|| Arc::new(Semaphore::new(MAX_TCP_CONNECTIONS_PER_ADDRESS)));
        let slot = match Arc::clone(slots).try_acquire_owned() {
            Ok(slot) if open < MAX_TCP_CONNECTIONS => slot,
            _ => {
                debug!(%addr, "too many TCP web connections");
                return;
            }
        };
        let (st, cfg) = (Arc::clone(state), Arc::clone(config));
        tokio::spawn(async move {
            serve_tcp_connection(stream, addr, st, cfg).await;
            drop(slot);
        });
    }
}

/// Serves HTTP and HTTPS on the same port. A TLS connection always starts with byte 0x16, which HTTP never does.
async fn serve_tcp_connection(stream: TcpStream, addr: IpAddr, state: Arc<DaemonState>, config: Arc<WebConfig>) {
    let wait = std::time::Duration::from_secs(10);
    let mut first = [0u8];
    if !matches!(tokio::time::timeout(wait, stream.peek(&mut first)).await, Ok(Ok(1))) {
        return;
    }
    if first[0] != 0x16 {
        return handle_http_connection(stream, WebTransport::Tcp, false, Some(addr), state, config).await;
    }
    let Some(tls) = state.hub_tls() else { return };
    match tokio::time::timeout(wait, tls.acceptor.accept(stream)).await {
        Ok(Ok(stream)) => handle_http_connection(stream, WebTransport::Tcp, true, Some(addr), Arc::clone(&state), config).await,
        Ok(Err(e)) => debug!(%addr, "TLS connection failed: {e}"),
        Err(_) => debug!(%addr, "TLS connection timed out"),
    }
}

pub async fn serve_web(listener: UnixListener, state: Arc<DaemonState>, config: Arc<WebConfig>) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => spawn_conn(stream, WebTransport::UnixSocket, &state, &config),
            Err(e) => warn!("web socket accept error: {e}"),
        }
    }
}

#[cfg(test)]
pub async fn serve_tcp_listener(
    listener: TcpListener,
    state: Arc<DaemonState>,
    config: Arc<WebConfig>,
) {
    let mut slots = TcpSlots::default();
    loop {
        match listener.accept().await {
            Ok((stream, addr)) => slots.spawn(stream, addr.ip(), &state, &config),
            Err(e) => warn!("TCP web accept error: {e}"),
        }
    }
}

/// A console listener and the port it is bound to. SO_REUSEPORT lets the one for this computer stay open next
/// to the Home Wi-Fi one on the same port. Linux gives connections to 127.0.0.1 to the more specific listener.
struct ConsoleListener(Option<(u16, TcpListener)>);

impl ConsoleListener {
    /// Opens, moves or closes the listener. Leaves one that is already right alone. Returns `false` when it can't bind.
    fn set(&mut self, ip: Ipv4Addr, port: Option<u16>) -> bool {
        if self.0.as_ref().map(|(p, _)| *p) == port {
            return true;
        }
        self.0 = None;
        let Some(port) = port else { return true };
        let bind = || {
            let socket = TcpSocket::new_v4()?;
            socket.set_reuseaddr(true)?;
            socket.set_reuseport(true)?;
            socket.bind((ip, port).into())?;
            socket.listen(1024)
        };
        match bind() {
            Ok(l) => {
                info!(addr = %ip, port, "listening on Guardian Console TCP endpoint");
                self.0 = Some((port, l));
                true
            }
            Err(e) => {
                warn!(addr = %ip, port, "failed to bind TCP Guardian Console: {e}");
                false
            }
        }
    }

    async fn accept(&self) -> std::io::Result<(TcpStream, SocketAddr)> {
        match &self.0 {
            Some((_, l)) => l.accept().await,
            None => std::future::pending().await,
        }
    }
}

/// Runs the Guardian Console on this computer (`127.0.0.1:<port>`) and, while the parent has Home Wi-Fi on, on the LAN.
pub async fn serve_tcp_web(state: Arc<DaemonState>, config: Arc<WebConfig>) {
    let mut reload_rx = state.subscribe_tcp_web_reload();
    let mut slots = TcpSlots::default();
    let (mut local, mut lan) = (ConsoleListener(None), ConsoleListener(None));
    loop {
        let (lan_enabled, port) = *reload_rx.borrow_and_update();
        let local_ok = local.set(Ipv4Addr::LOCALHOST, Some(port));
        let lan_ok = lan.set(Ipv4Addr::UNSPECIFIED, lan_enabled.then_some(port));
        state.lan_port_taken.store(!lan_ok, std::sync::atomic::Ordering::Relaxed);
        let bound = lan_ok && local_ok;
        loop {
            let accepted = tokio::select! {
                accepted = local.accept() => accepted,
                accepted = lan.accept() => accepted,
                changed = reload_rx.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    break;
                }
                _ = tokio::time::sleep(std::time::Duration::from_secs(10)), if !bound => break,
            };
            match accepted {
                Ok((stream, addr)) => slots.spawn(stream, addr.ip(), &state, &config),
                Err(e) => warn!("TCP web accept error: {e}"),
            }
        }
    }
}

struct HttpHead {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    content_len: usize,
}

struct HttpRequest {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl HttpHead {
    fn into_request(self, body: Vec<u8>) -> HttpRequest {
        HttpRequest {
            method: self.method,
            path: self.path,
            query: self.query,
            headers: self.headers,
            body,
        }
    }
}

async fn finish_body<R: AsyncReadExt + Unpin, W: AsyncWrite + Unpin>(
    reader: &mut R,
    write_half: &mut W,
    head: HttpHead,
    max_body: usize,
) -> Option<HttpRequest> {
    let content_len = head.content_len;
    match tokio::time::timeout(
        std::time::Duration::from_secs(15),
        read_http_body(reader, content_len, max_body),
    )
    .await
    {
        Ok(Ok(body)) => Some(head.into_request(body)),
        Ok(Err((status, msg))) => {
            let _ = write_json(write_half, status, &json!({ "error": msg }), None).await;
            None
        }
        Err(_) => {
            let _ = write_json(write_half, 408, &json!({ "error": "request timeout" }), None).await;
            None
        }
    }
}

async fn handle_http_connection<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    transport: WebTransport,
    encrypted: bool,
    address: Option<IpAddr>,
    state: Arc<DaemonState>,
    config: Arc<WebConfig>,
) {
    let (read_half, mut write_half) = tokio::io::split(stream);
    let mut reader = BufReader::new(read_half);

    let head = match tokio::time::timeout(
        std::time::Duration::from_secs(15),
        read_http_head(&mut reader),
    )
    .await
    {
        Ok(Ok(Some(h))) => h,
        Ok(Ok(None)) => return,
        Ok(Err((status, msg))) => {
            let _ = write_json(&mut write_half, status, &json!({ "error": msg }), None).await;
            return;
        }
        Err(_) => {
            let _ = write_json(&mut write_half, 408, &json!({ "error": "request timeout" }), None).await;
            return;
        }
    };

    // Machine-to-machine spoke sync heartbeat: verify Bearer token BEFORE reading up to 2 MiB body.
    if head.method == "POST" && head.path == "/api/sync/heartbeat" {
        let caller = match authorize_sync_headers(&head.headers, &state) {
            Ok(caller) => caller,
            Err((status, payload)) => {
                let _ = write_json(&mut write_half, status, &payload, None).await;
                return;
            }
        };
        let Some(req) = finish_body(&mut reader, &mut write_half, head, MAX_SYNC_HTTP_BODY_BYTES).await else {
            return;
        };
        let (status, payload) = handle_sync_http(&req, &state, &caller, encrypted);
        let _ = write_json(&mut write_half, status, &payload, None).await;
        return;
    }

    // A laptop waiting for the next change. It syncs when this ends, so its request carries no news of its own.
    if head.method == "GET" && head.path == "/api/sync/wait" {
        let device_id = match authorize_sync_headers(&head.headers, &state) {
            Ok(SyncCaller::DeviceKey(DeviceKeyRecord { device_id: Some(id), .. })) => id,
            Ok(_) => {
                let _ = write_json(&mut write_half, 403, &json!({ "error": "only a device with its own sync key can wait" }), None).await;
                return;
            }
            Err((status, payload)) => {
                let _ = write_json(&mut write_half, status, &payload, None).await;
                return;
            }
        };
        let number = |name: &str| head.query.get(name).and_then(|v| v.parse::<u64>().ok());
        let since = number("since").unwrap_or(0);
        let wait = std::time::Duration::from_secs(number("secs").unwrap_or(30).clamp(1, 300));
        let mut changes = state.subscribe_changes();
        let opened = chrono::Utc::now();
        tokio::select! {
            _ = tokio::time::timeout(wait, async { let _ = changes.wait_for(|now| *now != since).await; }) => {
                let _ = write_json(&mut write_half, 200, &json!(SyncWaitReply { changes: state.changes() }), None).await;
            }
            // The laptop sends nothing more, so this ends only when it hangs up.
            _ = reader.read_u8() => {}
        }
        state.expect_sync_from(device_id, opened);
        return;
    }

    // Machine-to-machine unclaimed Spoke discovery & on-demand 6-digit code pairing endpoints.
    if matches!(
        head.path.as_str(),
        "/api/pair/hub"
            | "/api/pair/announce"
            | "/api/pair/poll"
            | "/api/pair/local-accept"
            | "/api/pair/local-reject"
    ) {
        let Some(req) = finish_body(&mut reader, &mut write_half, head, MAX_HTTP_BODY_BYTES).await else {
            return;
        };
        let (status, payload) = handle_pair_public_http(&req, &state);
        let _ = write_json(&mut write_half, status, &payload, None).await;
        return;
    }

    // A parent's computer asking to sign in. It has no credentials yet, and web pages may not ask.
    if head.method == "POST" && head.path.starts_with("/api/sign-in/") {
        let from_page = head.headers.contains_key("origin") || head.headers.contains_key("sec-fetch-site");
        let Some(req) = finish_body(&mut reader, &mut write_half, head, MAX_HTTP_HEADER_BYTES).await else {
            return;
        };
        let (status, payload) = if from_page { (403, json!({ "error": "not available to web pages" })) } else { handle_sign_in_http(&req, address, &state) };
        let _ = write_json(&mut write_half, status, &payload, None).await;
        return;
    }

    // A new computer asking to become the Hub. Everything here crosses an encrypted connection.
    if head.path.starts_with("/api/move/") {
        let from_page = head.headers.contains_key("origin") || head.headers.contains_key("sec-fetch-site");
        let Some(req) = finish_body(&mut reader, &mut write_half, head, MAX_HTTP_HEADER_BYTES).await else {
            return;
        };
        if from_page || !(encrypted || transport == WebTransport::UnixSocket) {
            let _ = write_json(&mut write_half, 403, &json!({ "error": "a Hub moves only over an encrypted connection" }), None).await;
            return;
        }
        match handle_move_http(&req, address, &state).await {
            Ok(MoveReply::Json(v)) => { let _ = write_json(&mut write_half, 200, &v, None).await; }
            Ok(MoveReply::Copy(bytes)) => { let _ = write_download(&mut write_half, "application/vnd.sqlite3", "vesper-hub.db", &bytes).await; }
            Err((status, e)) => { let _ = write_json(&mut write_half, status, &json!({ "error": e }), None).await; }
        }
        return;
    }

    // On TCP transport, serve static PWA assets before auth so the Sign-In gate renders cleanly.
    if transport == WebTransport::Tcp
        && matches!(head.method.as_str(), "GET" | "HEAD")
        && try_serve_static(&mut write_half, &head.path, head.method == "HEAD").await
    {
        return;
    }

    // Reject CORS preflight requests explicitly without Access-Control-Allow-* headers.
    if head.method == "OPTIONS" {
        let _ = write_json(&mut write_half, 405, &json!({ "error": "method not allowed" }), None).await;
        return;
    }

    // Protect all state-changing Guardian Console and auth requests against cross-site CSRF
    // (critical on Tailscale Serve UnixSocket where identity comes from proxy headers, not SameSite cookies).
    if !matches!(head.method.as_str(), "GET" | "HEAD")
        && let Err((status, payload)) = validate_csrf(&head.method, &head.path, &head.headers, transport)
    {
        let _ = write_json(&mut write_half, status, &payload, None).await;
        return;
    }

    if head.path.starts_with("/api/auth/") {
        let Some(req) = finish_body(&mut reader, &mut write_half, head, MAX_HTTP_BODY_BYTES).await else {
            return;
        };
        handle_auth_endpoint(&mut write_half, &req, transport, address, &state, &config).await;
        return;
    }

    // Authenticate BEFORE reading request bodies (prevents unauthenticated 64 MiB snapshot uploads).
    let (parent_actor, admin_prefix, auth_mode) = match authenticate_headers(&head.headers, transport, &state, &config) {
        Ok(v) => v,
        Err((status, payload)) => {
            let _ = write_json(&mut write_half, status, &payload, None).await;
            return;
        }
    };

    debug!(method = %head.method, path = %head.path, actor = %parent_actor, "web request");

    // A parent's computer would show what this Hub knew before it moved. It follows instead.
    if auth_mode == "token" && let Some(m) = state.moved() {
        let to = HubMovedTo { lan_url: m.lan_url, tailscale_url: m.tailscale_url, term: m.term };
        let _ = write_json(&mut write_half, 410, &json!({ "error": Stopped::Moved.message(), "moved": to }), None).await;
        return;
    }

    if head.method == "GET" && head.path == "/api/events" {
        let headers = head.headers;
        // A parent's computer that listened when this Hub moved asks again, and hears where it went.
        let signed_in = || authenticate_headers(&headers, transport, &state, &config).is_ok_and(|(_, _, mode)| mode != "token" || state.moved().is_none());
        handle_sse(&mut write_half, &state, signed_in).await;
        return;
    }

    if transport == WebTransport::UnixSocket
        && matches!(head.method.as_str(), "GET" | "HEAD")
        && try_serve_static(&mut write_half, &head.path, head.method == "HEAD").await
    {
        return;
    }

    let max_body = if head.method == "POST" && head.path == "/api/hub/snapshot" {
        MAX_SNAPSHOT_HTTP_BODY_BYTES
    } else {
        MAX_HTTP_BODY_BYTES
    };
    let Some(req) = finish_body(&mut reader, &mut write_half, head, max_body).await else {
        return;
    };

    let admin = PeerIdentity::synthetic(0, format!("{admin_prefix}:{parent_actor}"), true);

    // Guardian RPC endpoint for remote `vesperctl` and parent Omarchy bar clients.
    if req.method == "POST" && req.path == "/api/rpc" {
        match parse_json::<Request>(&req.body) {
            Ok(Request::SubscribeEvents) => {
                let _ = write_json(
                    &mut write_half,
                    400,
                    &json!({ "error": "use GET /api/events for streaming events" }),
                    None,
                )
                .await;
            }
            Ok(Request::GetMyLocalAiGrant) => {
                let _ = write_json(
                    &mut write_half,
                    403,
                    &json!({ "error": "GetMyLocalAiGrant is only available over the local Unix control socket" }),
                    None,
                )
                .await;
            }
            Ok(rpc_req) => {
                let resp = state.handle_request(&admin, rpc_req);
                if let Response::Ok { data: ResponseData::RemoteKey(key) } = &resp
                    && let Some(token) = req.headers.get("authorization").and_then(|v| v.strip_prefix("Bearer "))
                {
                    state.link_remote_key(&key.id, token);
                }
                match serde_json::to_value(resp) {
                    Ok(v) => {
                        let _ = write_json(&mut write_half, 200, &v, None).await;
                    }
                    Err(e) => {
                        let _ = write_json(&mut write_half, 500, &json!({ "error": e.to_string() }), None).await;
                    }
                }
            }
            Err(e) => {
                let _ = write_json(&mut write_half, 400, &json!({ "error": e }), None).await;
            }
        }
        return;
    }

    // Full Hub SQLite snapshot export / restore for Hub migration. It holds the Hub's key and every setting,
    // so both ask for the Parent PIN.
    if req.path == "/api/hub/snapshot/export" && req.method == "POST" {
        match export_snapshot(&req, &state, &admin) {
            Ok(bytes) => {
                let _ = write_download(&mut write_half, "application/vnd.sqlite3", "vesper-hub.db", &bytes).await;
            }
            Err((status, payload)) => {
                let _ = write_json(&mut write_half, status, &payload, None).await;
            }
        }
        return;
    }
    if req.method == "GET" && req.path == "/api/hub/snapshot" {
        let _ = write_json(&mut write_half, 403, &json!({ "error": "Exporting this Hub now asks for the Parent PIN. Update Vesper on this computer, then run the export again." }), None).await;
        return;
    }
    if req.method == "POST" && req.path == "/api/hub/snapshot" {
        let (status, payload) = match restore_snapshot(&req, &state, &admin) {
            Ok(()) => (200, json!({ "ok": true })),
            Err(refusal) => refusal,
        };
        let _ = write_json(&mut write_half, status, &payload, None).await;
        return;
    }

    // Download endpoints (CSV report & JSON config backup).
    if req.method == "GET" && try_handle_download(&mut write_half, &req, &state, &admin).await {
        return;
    }

    let (status, payload) = route_api(&req, &state, &admin, &parent_actor, auth_mode).await;
    let _ = write_json(&mut write_half, status, &payload, None).await;
}

fn authenticate_headers(
    headers: &HashMap<String, String>,
    transport: WebTransport,
    state: &DaemonState,
    config: &WebConfig,
) -> Result<(String, &'static str, &'static str), (u16, Value)> {
    // Revocable per-device Guardian API token (valid on both Tailscale and LAN transports;
    // completely separate from kid Spoke `sync_token`, which is never stored in `guardian_tokens`).
    if let Some(bearer) = headers
        .get("authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return match state.authenticate_guardian_token(bearer) {
            Some(rec) => Ok((rec.label, "token", "token")),
            None => Err((
                401,
                json!({ "error": "Invalid or revoked Guardian API token", "auth_required": true }),
            )),
        };
    }

    match transport {
        WebTransport::UnixSocket => {
            let owner_login = state.get_owner().and_then(|o| o.tailscale_login);
            let co_guardians = state.get_co_guardians();
            authenticate_tailscale_parent(headers, config, owner_login.as_deref(), &co_guardians)
                .map(|actor| (actor, "tailscale", "tailscale"))
                .map_err(|msg| (403, json!({ "error": msg })))
        }
        WebTransport::Tcp => {
            if let Some(cookie) = extract_cookie(headers, SESSION_COOKIE_NAME)
                && let Some(actor) = state.validate_web_session(&cookie)
            {
                Ok((actor, "local", "cookie"))
            } else if config.allow_dev_unauth {
                Ok(("local-dev".to_string(), "local", "cookie"))
            } else {
                Err((401, json!({ "error": "Sign in required", "auth_required": true })))
            }
        }
    }
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

fn build_kid_report_json(
    state: &DaemonState,
    admin: &PeerIdentity,
    username: &str,
    days: u32,
) -> Result<Value, (u16, Value)> {
    let screen = match state.handle_request(admin, Request::GetReport { username: username.to_string(), days }) {
        Response::Ok { data: ResponseData::Report(r) } => r,
        other => return Err(response_to_http(other)),
    };
    let apps = match state.handle_request(admin, Request::GetAppUsage { username: username.to_string(), days }) {
        Response::Ok { data: ResponseData::AppUsage { days, .. } } => days,
        _ => Vec::new(),
    };
    let (web_domains, web_visits, web_rules) = match state.handle_request(admin, Request::GetWebActivity { username: username.to_string(), days }) {
        Response::Ok { data: ResponseData::WebActivity { domains, visits, rules, .. } } => (domains, visits, rules),
        _ => (Vec::new(), Vec::new(), Vec::new()),
    };
    Ok(json!({
        "report": screen,
        "app_usage": apps,
        "web_domains": web_domains,
        "web_visits": web_visits,
        "web_rules": web_rules,
    }))
}

fn refuse(status: u16, e: impl Into<String>) -> (u16, Value) {
    (status, json!({ "error": e.into() }))
}

/// `pin_required` tells `vesperctl` to ask for the PIN.
fn refuse_without_owner((status, e): (u16, String)) -> (u16, Value) {
    if status == 428 { (403, json!({ "error": e, "pin_required": true })) } else { refuse(status, e) }
}

fn parse_proof(raw: &[u8]) -> Result<HubProof, (u16, Value)> {
    if raw.is_empty() { Ok(HubProof::default()) } else { parse_json(raw).map_err(|e| refuse(400, e)) }
}

fn export_snapshot(req: &HttpRequest, state: &DaemonState, admin: &PeerIdentity) -> Result<Vec<u8>, (u16, Value)> {
    state.export_hub(admin, &parse_proof(&req.body)?).map_err(refuse_without_owner)
}

/// The body is the database, or a line with the proof and then the database.
fn restore_snapshot(req: &HttpRequest, state: &DaemonState, admin: &PeerIdentity) -> Result<(), (u16, Value)> {
    let line_end = req.body.iter().position(|b| *b == b'\n').filter(|_| req.body.starts_with(b"{"));
    let (proof, db) = line_end.map_or((&[][..], &req.body[..]), |i| (&req.body[..i], &req.body[i + 1..]));
    state.restore_hub(admin, &parse_proof(proof)?, db).map_err(refuse_without_owner)
}

async fn try_handle_download<W: AsyncWrite + Unpin>(
    w: &mut W,
    req: &HttpRequest,
    state: &DaemonState,
    admin: &PeerIdentity,
) -> bool {
    if req.path == "/api/backup/export" {
        match state.handle_request(admin, Request::ExportConfig) {
            Response::Ok { data: ResponseData::ConfigExport(backup) } => {
                if let Ok(body) = serde_json::to_string_pretty(&backup) {
                    let _ = write_download(w, "application/json; charset=utf-8", "vesper-backup.json", body.as_bytes()).await;
                    return true;
                }
            }
            other => {
                let (st, payload) = response_to_http(other);
                let _ = write_json(w, st, &payload, None).await;
                return true;
            }
        }
    }

    let decoded_segs: Vec<String> = req
        .path
        .trim_matches('/')
        .split('/')
        .map(url_decode_segment)
        .collect();
    let segs: Vec<&str> = decoded_segs.iter().map(String::as_str).collect();
    if let ["api", "activity", "report.csv"] = segs.as_slice() {
        let days = req.query.get("days").and_then(|v| v.parse::<u32>().ok()).unwrap_or(7).clamp(1, 90);
        match state.handle_request(admin, Request::ListChildren) {
            Response::Ok { data: ResponseData::Children { children } } => {
                let mut csv = String::from("child,username,date,active_minutes,idle_minutes,bonus_minutes\n");
                for child in &children {
                    if let Response::Ok { data: ResponseData::Report(report) } =
                        state.handle_request(admin, Request::GetReport { username: child.username.clone(), days })
                    {
                        let name = csv_escape(&child.display_name);
                        let user = csv_escape(&child.username);
                        for d in &report.days {
                            csv.push_str(&format!(
                                "{name},{user},{},{},{},{}\n",
                                d.date,
                                d.active_secs / 60,
                                d.idle_secs / 60,
                                d.bonus_mins
                            ));
                        }
                    }
                }
                let filename = format!("vesper-all-kids-{days}d.csv");
                let _ = write_download(w, "text/csv; charset=utf-8", &filename, csv.as_bytes()).await;
            }
            other => {
                let (st, payload) = response_to_http(other);
                let _ = write_json(w, st, &payload, None).await;
            }
        }
        return true;
    }
    if let ["api", "kids", username, "report.csv"] = segs.as_slice() {
        let days = req.query.get("days").and_then(|v| v.parse::<u32>().ok()).unwrap_or(7).clamp(1, 90);
        match state.handle_request(admin, Request::GetReport { username: (*username).to_string(), days }) {
            Response::Ok { data: ResponseData::Report(report) } => {
                let mut csv = String::from("date,active_minutes,idle_minutes,bonus_minutes\n");
                for d in &report.days {
                    csv.push_str(&format!("{},{},{},{}\n", d.date, d.active_secs / 60, d.idle_secs / 60, d.bonus_mins));
                }
                let safe: String = username.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect();
                let filename = format!("vesper-{safe}-{days}d.csv");
                let _ = write_download(w, "text/csv; charset=utf-8", &filename, csv.as_bytes()).await;
            }
            other => {
                let (st, payload) = response_to_http(other);
                let _ = write_json(w, st, &payload, None).await;
            }
        }
        return true;
    }
    false
}

async fn try_serve_static<W: AsyncWrite + Unpin>(w: &mut W, path: &str, head_only: bool) -> bool {
    let asset: Option<(&str, &[u8])> = match path {
        "/" | "/index.html" => Some(("text/html; charset=utf-8", ASSET_INDEX_HTML.as_bytes())),
        "/app.css" => Some(("text/css; charset=utf-8", ASSET_APP_CSS.as_bytes())),
        "/app.js" => Some(("application/javascript; charset=utf-8", ASSET_APP_JS.as_bytes())),
        "/manifest.webmanifest" => Some(("application/manifest+json; charset=utf-8", ASSET_MANIFEST.as_bytes())),
        "/sw.js" => Some(("application/javascript; charset=utf-8", ASSET_SW_JS.as_bytes())),
        "/icon.svg" => Some(("image/svg+xml", ASSET_ICON_SVG.as_bytes())),
        _ => None,
    };
    if let Some((ct, body)) = asset {
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = w.write_all(head.as_bytes()).await;
        if !head_only {
            let _ = w.write_all(body).await;
        }
        let _ = w.flush().await;
        true
    } else {
        false
    }
}

async fn handle_auth_endpoint<W: AsyncWrite + Unpin>(
    w: &mut W,
    req: &HttpRequest,
    transport: WebTransport,
    address: Option<IpAddr>,
    state: &DaemonState,
    config: &WebConfig,
) {
    let cookie_hdr = |val: &str, max_age: u32| {
        format!("{SESSION_COOKIE_NAME}={val}; HttpOnly; SameSite=Strict; Path=/; Max-Age={max_age}")
    };
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/auth/status") => {
            let setup = state.build_setup_status();
            let mode = if transport == WebTransport::UnixSocket { "tailscale" } else { "cookie" };
            let actor = authenticate_headers(&req.headers, transport, state, config).ok().map(|(a, _, _)| a);
            let _ = write_json(
                w,
                200,
                &json!({ "authenticated": actor.is_some(), "auth_mode": mode, "actor": actor, "pin_configured": setup.pin_configured }),
                None,
            )
            .await;
        }
        ("POST", "/api/auth/ticket") => {
            let v = match parse_value(&req.body) {
                Ok(v) => v,
                Err(e) => { let _ = write_json(w, 400, &json!({ "error": e }), None).await; return; }
            };
            let ticket = match req_field::<String>(&v, "ticket") {
                Ok(t) => t,
                Err(e) => { let _ = write_json(w, 400, &json!({ "error": e }), None).await; return; }
            };
            match state.consume_web_ticket(&ticket) {
                Some((session, actor)) => {
                    let _ = write_json(w, 200, &json!({ "ok": true, "actor": actor }), Some(&cookie_hdr(&session, 86400))).await;
                }
                None => {
                    let _ = write_json(w, 401, &json!({ "error": "Invalid or expired launch ticket" }), None).await;
                }
            }
        }
        ("POST", "/api/auth/login") => {
            let v = match parse_value(&req.body) {
                Ok(v) => v,
                Err(e) => { let _ = write_json(w, 400, &json!({ "error": e }), None).await; return; }
            };
            let pin = match req_field::<String>(&v, "pin") {
                Ok(p) => p,
                Err(e) => { let _ = write_json(w, 400, &json!({ "error": e }), None).await; return; }
            };
            // The console listens on IPv4 only.
            let ipv4 = match address { Some(IpAddr::V4(ip)) => Some(ip), _ => None };
            match state.verify_web_pin_login(&pin, ipv4) {
                Ok((session, actor)) => {
                    let _ = write_json(w, 200, &json!({ "ok": true, "actor": actor }), Some(&cookie_hdr(&session, 86400))).await;
                }
                Err((code, msg)) => {
                    let _ = write_json(w, code, &json!({ "error": msg }), None).await;
                }
            }
        }
        ("POST", "/api/auth/logout") => {
            if let Some(c) = extract_cookie(&req.headers, SESSION_COOKIE_NAME) {
                state.revoke_web_session(&c);
            }
            let _ = write_json(w, 200, &json!({ "ok": true }), Some(&cookie_hdr("", 0))).await;
        }
        _ => {
            let _ = write_json(w, 404, &json!({ "error": "not found" }), None).await;
        }
    }
}

fn normalize_host_port(raw: &str, scheme: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    let default_port = if scheme.eq_ignore_ascii_case("https") {
        Some("443")
    } else if scheme.eq_ignore_ascii_case("http") {
        Some("80")
    } else {
        None
    };
    let Some(port) = default_port else {
        return lower;
    };
    if lower.starts_with('[') {
        let suffix = format!("]:{port}");
        if let Some(prefix) = lower.strip_suffix(&suffix) {
            return format!("{prefix}]");
        }
        return lower;
    }
    if let Some((host, p)) = lower.split_once(':')
        && !host.is_empty()
        && !p.contains(':')
        && p == port
    {
        return host.to_string();
    }
    lower
}

fn validate_csrf(
    method: &str,
    path: &str,
    headers: &HashMap<String, String>,
    transport: WebTransport,
) -> Result<(), (u16, Value)> {
    // 1. Fetch Metadata: reject any browser request explicitly marked non-same-origin.
    if let Some(sfs) = headers.get("sec-fetch-site")
        && !sfs.trim().eq_ignore_ascii_case("same-origin")
    {
        return Err((403, json!({ "error": "cross-site request blocked" })));
    }

    // 2. Origin header: when present, must strictly match the effective request host (and forwarded proto).
    if let Some(raw_origin) = headers.get("origin") {
        let origin = raw_origin.trim();
        let Some((scheme, authority)) = origin.split_once("://") else {
            return Err((403, json!({ "error": "cross-origin request blocked" })));
        };
        if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
            || authority.is_empty()
            || authority.contains(['/', '?', '#', '@'])
            || authority.chars().any(char::is_whitespace)
        {
            return Err((403, json!({ "error": "cross-origin request blocked" })));
        }
        if transport == WebTransport::UnixSocket
            && let Some(proto) = headers
                .get("x-forwarded-proto")
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            && !scheme.eq_ignore_ascii_case(proto)
        {
            return Err((403, json!({ "error": "cross-origin scheme mismatch" })));
        }
        // `tailscale serve` rewrites `Host` to `localhost` on Unix sockets and puts the external
        // Tailnet host in `X-Forwarded-Host` (`ipn/ipnlocal/serve.go`). On unproxied TCP, trust only `Host`.
        let expected_host = match transport {
            WebTransport::UnixSocket => headers
                .get("x-forwarded-host")
                .and_then(|v| v.split(',').next())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| headers.get("host").map(|s| s.trim()).filter(|s| !s.is_empty())),
            WebTransport::Tcp => headers.get("host").map(|s| s.trim()).filter(|s| !s.is_empty()),
        };
        let Some(expected_host) = expected_host else {
            return Err((403, json!({ "error": "cross-origin request blocked: missing Host" })));
        };
        if normalize_host_port(authority, scheme) != normalize_host_port(expected_host, scheme) {
            return Err((403, json!({ "error": "cross-origin request blocked" })));
        }
    }

    // 3. Enforce non-simple `Content-Type: application/json` on body-bearing mutations so browsers
    //    cannot issue CORS-safelisted `text/plain`, form-encoded, or headerless `POST` requests
    //    without triggering a blocked CORS preflight.
    if matches!(method, "POST" | "PUT" | "PATCH") {
        let ct = headers
            .get("content-type")
            .and_then(|v| v.split(';').next())
            .map(str::trim)
            .unwrap_or("");
        let allowed_ct = if path == "/api/hub/snapshot" {
            ct.eq_ignore_ascii_case("application/octet-stream")
                || ct.eq_ignore_ascii_case("application/vnd.sqlite3")
        } else {
            ct.eq_ignore_ascii_case("application/json")
        };
        if !allowed_ct {
            let expected = if path == "/api/hub/snapshot" {
                "application/octet-stream or application/vnd.sqlite3"
            } else {
                "application/json"
            };
            return Err((415, json!({ "error": format!("Content-Type must be {expected}") })));
        }
    }

    Ok(())
}

fn extract_cookie(headers: &HashMap<String, String>, name: &str) -> Option<String> {
    headers.get("cookie")?.split(';').find_map(|part| {
        let (k, v) = part.trim().split_once('=')?;
        let val = v.trim();
        (k.trim() == name && !val.is_empty()).then(|| val.to_string())
    })
}

/// Whether this Tailscale login may manage the Hub.
pub fn is_parent_login(login: &str, allowed_parents: &[String], owner_login: Option<&str>, co_guardians: &[String]) -> bool {
    let mut parents = allowed_parents.iter().chain(co_guardians).map(String::as_str).chain(owner_login).peekable();
    parents.peek().is_none() || parents.any(|p| p.eq_ignore_ascii_case(login))
}

fn authenticate_tailscale_parent(
    headers: &HashMap<String, String>,
    config: &WebConfig,
    owner_login: Option<&str>,
    co_guardians: &[String],
) -> Result<String, String> {
    let login = headers
        .get("tailscale-user-login")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    match login {
        Some(user) => {
            if !is_parent_login(&user, &config.allowed_parents, owner_login, co_guardians) {
                return Err(format!("Tailscale user '{user}' is not an authorized household guardian"));
            }
            Ok(user)
        }
        None if config.allow_dev_unauth => Ok("local-dev".to_string()),
        None => Err("Tailscale identity header missing; access must come through tailscale serve".to_string()),
    }
}

/// Streams events until the client leaves or `signed_in` turns false, which is checked before each write.
async fn handle_sse<W: AsyncWrite + Unpin>(w: &mut W, state: &DaemonState, signed_in: impl Fn() -> bool) {
    let headers = concat!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n",
        "Connection: keep-alive\r\nX-Accel-Buffering: no\r\n\r\n: connected\n\n"
    );
    if w.write_all(headers.as_bytes()).await.is_err() {
        return;
    }
    let _ = w.flush().await;

    let mut rx = state.subscribe();
    let mut keepalive = tokio::time::interval(std::time::Duration::from_secs(25));
    loop {
        tokio::select! {
            recv = rx.recv() => match recv {
                Ok(evt) => if let Ok(s) = serde_json::to_string(&evt) {
                    if !signed_in() { break; }
                    if w.write_all(format!("event: vesper\ndata: {s}\n\n").as_bytes()).await.is_err() { break; }
                    let _ = w.flush().await;
                },
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            },
            _ = keepalive.tick() => {
                if !signed_in() { break; }
                if w.write_all(b": ping\n\n").await.is_err() { break; }
                let _ = w.flush().await;
            }
        }
    }
}

#[derive(Debug, Serialize)]
struct OverviewChild {
    status: vesper_common::protocol::ChildStatus,
    schedules: Vec<DaySchedule>,
    app_rules: Vec<vesper_common::protocol::AppRule>,
    web_policy: WebFilterPolicy,
    web_rules: Vec<vesper_common::protocol::WebRule>,
    focus_windows: Vec<FocusWindow>,
    /// The child has an administrator account on this Hub, so Vesper takes them for a parent.
    hub_admin: bool,
    /// Whether that account can become root in another way. `None` without an account here.
    hub_root_access: Option<vesper_common::protocol::RootAccess>,
    /// Whether that account is in the group `input`.
    hub_input_group: bool,
}

fn parse_json<T: DeserializeOwned>(body: &[u8]) -> Result<T, String> {
    serde_json::from_slice(body).map_err(|e| format!("invalid JSON body: {e}"))
}

fn parse_value(body: &[u8]) -> Result<Value, String> {
    if body.is_empty() {
        Ok(Value::Object(Default::default()))
    } else {
        parse_json(body)
    }
}

fn req_field<T: DeserializeOwned>(v: &Value, key: &str) -> Result<T, String> {
    let val = v.get(key).ok_or_else(|| format!("invalid JSON body: missing field `{key}`"))?;
    serde_json::from_value(val.clone()).map_err(|e| format!("invalid field `{key}`: {e}"))
}

fn opt_field<T: DeserializeOwned>(v: &Value, key: &str) -> Result<Option<T>, String> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(val) => serde_json::from_value(val.clone())
            .map(Some)
            .map_err(|e| format!("invalid field `{key}`: {e}")),
    }
}

fn def_field<T: DeserializeOwned>(v: &Value, key: &str, default: T) -> Result<T, String> {
    Ok(opt_field(v, key)?.unwrap_or(default))
}

async fn route_api(
    req: &HttpRequest,
    state: &DaemonState,
    admin: &PeerIdentity,
    actor: &str,
    auth_mode: &str,
) -> (u16, Value) {
    let decoded_segs: Vec<String> = req
        .path
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .map(url_decode_segment)
        .collect();
    let segs: Vec<&str> = decoded_segs.iter().map(String::as_str).collect();
    let run = |r: Request| response_to_http(state.handle_request(admin, r));
    let bad = |e: String| (400, json!({ "error": e }));

    macro_rules! json_body {
        () => {
            match parse_value(&req.body) {
                Ok(v) => v,
                Err(e) => return bad(e),
            }
        };
    }
    macro_rules! field {
        ($v:expr, $k:expr) => {
            match req_field(&$v, $k) {
                Ok(val) => val,
                Err(e) => return bad(e),
            }
        };
    }
    macro_rules! opt {
        ($v:expr, $k:expr) => {
            match opt_field(&$v, $k) {
                Ok(val) => val,
                Err(e) => return bad(e),
            }
        };
    }
    macro_rules! def {
        ($v:expr, $k:expr, $d:expr) => {
            match def_field(&$v, $k, $d) {
                Ok(val) => val,
                Err(e) => return bad(e),
            }
        };
    }

    // Another copy of this Hub took over: only choosing this one and taking access away still work.
    let allowed_when_replaced = matches!(
        (req.method.as_str(), segs.as_slice()),
        ("POST", ["api", "hub", "use"])
            | ("DELETE", ["api", "tokens", _])
            | ("DELETE", ["api", "remote", "keys", _])
            | ("DELETE", ["api", "sync", "devices", _])
            | ("DELETE", ["api", "setup", "guardians", _])
            | ("DELETE", ["api", "settings", "notifications", "phones", _])
    );
    if req.method != "GET"
        && let Some(why) = state.stopped()
        && !(why == Stopped::Replaced && allowed_when_replaced)
        && !(why == Stopped::Moved && matches!(segs.as_slice(), ["api", "hub", "take-back" | "erase"]))
    {
        return (409, json!({ "error": why.message() }));
    }

    match (req.method.as_str(), segs.as_slice()) {
        ("POST", ["api", "hub", "use"]) => {
            let v = json_body!();
            let pin: String = field!(v, "pin");
            if let Err(refusal) = state.use_this_hub(admin, Some(&pin)) {
                return refuse_without_owner(refusal);
            }
            state.stop_other_copy().await;
            (200, json!({ "ok": true }))
        }
        ("POST", ["api", "hub", "other-is-off"]) => match state.hide_other_copy(&admin.username) {
            Ok(()) => (200, json!({ "ok": true })),
            Err(e) => (500, json!({ "error": e })),
        },
        ("POST", ["api", "hub", "take-back"]) => {
            let v = json_body!();
            let pin: Option<String> = opt!(v, "pin");
            match state.take_charge_again(admin, pin.as_deref()).await {
                Ok(()) => (200, json!({ "ok": true })),
                Err(refusal) => refuse_without_owner(refusal),
            }
        }
        ("POST", ["api", "hub", "devices-checked"]) => match state.devices_checked(&admin.username) {
            Ok(()) => (200, json!({ "ok": true })),
            Err(e) => (500, json!({ "error": e })),
        },
        ("POST", ["api", "hub", "erase"]) => {
            let v = json_body!();
            let pin: Option<String> = opt!(v, "pin");
            if let Err(refusal) = state.erase_moved(admin, pin.as_deref()).await {
                return refuse_without_owner(refusal);
            }
            (200, json!({ "ok": true }))
        }
        ("POST", ["api", "moves", id]) => {
            let v = json_body!();
            let (allow, pin): (bool, Option<String>) = (field!(v, "approve"), opt!(v, "pin"));
            match state.resolve_move(admin, id, allow, pin.as_deref()) {
                Ok(()) => (200, json!({ "ok": true })),
                Err(refusal) => refuse_without_owner(refusal),
            }
        }
        ("GET", ["api", "overview"]) => build_overview_json(state, admin, actor, auth_mode),

        ("POST", ["api", "kids"]) => {
            let v = json_body!();
            run(Request::AddChild { username: field!(v, "username"), uid: opt!(v, "uid"), display_name: opt!(v, "display_name") })
        }
        ("DELETE", ["api", "kids", u]) => run(Request::RemoveChild { username: (*u).to_string() }),
        ("POST", ["api", "kids", u, "grant"]) => {
            let v = json_body!();
            run(Request::GrantTime {
                username: (*u).to_string(),
                kind: def!(v, "kind", GrantKind::ScreenTime),
                minutes: field!(v, "minutes"),
                target: opt!(v, "target"),
                reason: opt!(v, "reason"),
            })
        }
        ("POST", ["api", "kids", u, "lock"]) => {
            let v = json_body!();
            run(Request::LockChild { username: (*u).to_string(), minutes: opt!(v, "minutes") })
        }
        ("POST", ["api", "kids", u, "unlock"]) => run(Request::UnlockChild { username: (*u).to_string() }),
        ("PUT", ["api", "kids", u, "schedule"]) => {
            let v = json_body!();
            run(Request::SetSchedule { username: (*u).to_string(), schedules: field!(v, "schedules") })
        }
        ("POST", ["api", "kids", u, "apps"]) => {
            let v = json_body!();
            let win_str: Option<String> = opt!(v, "allowed_window");
            let allowed_window = match win_str.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(s) => match TimeWindow::parse(s) { Ok(w) => Some(w), Err(e) => return bad(e) },
                None => None,
            };
            run(Request::AddAppRule {
                username: (*u).to_string(),
                label: field!(v, "label"),
                match_type: field!(v, "match_type"),
                match_value: field!(v, "match_value"),
                action: field!(v, "action"),
                daily_limit_mins: opt!(v, "daily_limit_mins"),
                allowed_day_mask: opt!(v, "allowed_day_mask"),
                allowed_window,
            })
        }
        ("DELETE", ["api", "apps", id]) => run(Request::RemoveAppRule { rule_id: (*id).to_string() }),
        ("GET", ["api", "apps", "installed"]) => match state.handle_request(admin, Request::DiscoverApps) {
            Response::Ok { data: ResponseData::InstalledApps { apps } } => (200, json!({ "apps": apps })),
            other => response_to_http(other),
        },
        ("GET", ["api", "kids", u, "web-filter"]) => run(Request::GetWebPolicy { username: (*u).to_string() }),
        ("PUT", ["api", "kids", u, "web-filter"]) => match parse_json::<WebFilterPolicy>(&req.body) {
            Ok(policy) => run(Request::SetWebPolicy { username: (*u).to_string(), policy }),
            Err(e) => bad(e),
        },
        ("GET", ["api", "kids", u, "web-rules"]) => run(Request::ListWebRules { username: (*u).to_string() }),
        ("POST", ["api", "kids", u, "web-rules"]) => {
            let v = json_body!();
            run(Request::UpsertWebRule {
                username: (*u).to_string(),
                domain: field!(v, "domain"),
                action: field!(v, "action"),
                daily_limit_mins: opt!(v, "daily_limit_mins"),
                pause_mins: opt!(v, "pause_mins"),
            })
        }
        ("PUT", ["api", "kids", u, "bedtime-logout"]) => {
            let v = json_body!();
            run(Request::SetBedtimeLogout { username: (*u).to_string(), enabled: field!(v, "enabled") })
        }
        ("PUT", ["api", "kids", u, "bedtime-no-login"]) => {
            let v = json_body!();
            run(Request::SetBedtimeNoLogin { username: (*u).to_string(), enabled: field!(v, "enabled") })
        }
        ("PUT", ["api", "kids", u, "fun-time"]) => match parse_json(&req.body) {
            Ok(fun_time) => run(Request::SetFunTime { username: (*u).to_string(), fun_time }),
            Err(e) => bad(e),
        },
        ("DELETE", ["api", "web-rules", id]) => run(Request::RemoveWebRule { rule_id: (*id).to_string() }),
        ("GET", ["api", "kids", u, "web-activity"]) => {
            let days = req.query.get("days").and_then(|v| v.parse::<u32>().ok()).unwrap_or(7);
            run(Request::GetWebActivity { username: (*u).to_string(), days })
        }
        ("GET", ["api", "activity", "report"]) => {
            let days = req.query.get("days").and_then(|v| v.parse::<u32>().ok()).unwrap_or(7).clamp(1, 90);
            let children = match state.handle_request(admin, Request::ListChildren) {
                Response::Ok { data: ResponseData::Children { children } } => children,
                other => return response_to_http(other),
            };
            let mut by_kid = serde_json::Map::new();
            for child in children {
                if let Ok(payload) = build_kid_report_json(state, admin, &child.username, days) {
                    by_kid.insert(child.username, payload);
                }
            }
            (200, json!({ "days": days, "children": by_kid }))
        }
        ("GET", ["api", "kids", u, "report"]) => {
            let days = req.query.get("days").and_then(|v| v.parse::<u32>().ok()).unwrap_or(7).clamp(1, 90);
            match build_kid_report_json(state, admin, u, days) {
                Ok(payload) => (200, payload),
                Err(err) => err,
            }
        }
        ("POST", ["api", "requests", id, "resolve"]) => {
            let v = json_body!();
            run(Request::ResolveRequest { request_id: (*id).to_string(), approve: field!(v, "approve"), override_mins: opt!(v, "override_mins") })
        }
        ("POST", ["api", "settings", "pin"]) => {
            let v = json_body!();
            run(Request::SetParentPin { pin: field!(v, "pin"), current_pin: opt!(v, "current_pin") })
        }
        ("GET", ["api", "settings", "notifications"]) => (200, json!(state.get_notification_config())),
        ("PUT", ["api", "settings", "notifications"]) => match parse_json::<NotificationConfig>(&req.body) {
            Ok(cfg) => match state.set_notification_config(&cfg, &admin.username) {
                Ok(()) => (200, json!({ "ok": true, "notifications": cfg })),
                Err(e) => bad(e),
            },
            Err(e) => bad(e),
        },
        ("POST", ["api", "settings", "notifications", "test"]) => {
            match dispatch_test_notification(state).await {
                Ok(()) => (200, json!({ "ok": true })),
                Err(e) => bad(e),
            }
        }
        ("GET", ["api", "settings", "notifications", "phones"]) => match phone_alerts::public_key(state) {
            Ok(key) => (200, json!({ "key": key, "phones": phone_alerts::list(state) })),
            Err(e) => (500, json!({ "error": e })),
        },
        ("POST", ["api", "settings", "notifications", "phones"]) => {
            // A phone's alerts belong to a Tailscale login, so they end when that parent is removed.
            if auth_mode != "tailscale" {
                return bad("open Vesper over Tailscale to get alerts on this device".to_string());
            }
            match parse_json(&req.body) {
                Ok(phone) => phone_alerts::add(state, actor, phone).await.map_or_else(bad, |v| (200, v)),
                Err(e) => bad(e),
            }
        }
        ("DELETE", ["api", "settings", "notifications", "phones", id]) => {
            if phone_alerts::remove(state, id, actor, "turned off alerts on") { (200, json!({ "ok": true })) } else { (404, json!({ "error": "that phone is not on the list" })) }
        }
        ("POST", ["api", "settings", "notifications", "digest"]) => match dispatch_weekly_digest(state).await {
            Ok(()) => (200, json!({ "ok": true })),
            Err(e) => bad(e),
        },
        ("GET", ["api", "setup", "status"]) => (200, json!(state.build_setup_status())),
        ("GET", ["api", "theme"]) => (200, json!(state.get_theme())),
        ("POST", ["api", "setup", "tailscale"]) => {
            let v = json_body!();
            run(Request::ConfigureTailscale { https_port: def!(v, "https_port", 8443), disable: def!(v, "disable", false) })
        }
        ("POST", ["api", "setup", "claim-owner"]) => {
            let v = json_body!();
            let ts_login: Option<String> = opt!(v, "tailscale_login");
            let effective_ts_login = if auth_mode == "tailscale" {
                ts_login.or_else(|| Some(actor.to_string()))
            } else {
                ts_login
            };
            run(Request::ClaimOwner {
                display_name: opt!(v, "display_name"),
                tailscale_login: effective_ts_login,
                pin: opt!(v, "pin"),
                enable_tailscale: def!(v, "enable_tailscale", false),
                https_port: def!(v, "https_port", 8443),
                current_pin: opt!(v, "current_pin"),
            })
        }
        ("POST", ["api", "setup", "lan"]) => {
            let v = json_body!();
            run(Request::SetLanWeb { enabled: field!(v, "enabled"), port: opt!(v, "port") })
        }
        ("GET", ["api", "remote"]) => (200, json!(state.build_remote_status())),
        ("POST", ["api", "remote", "keys"]) => {
            let v = json_body!();
            run(Request::AddRemoteKey { label: field!(v, "label"), public_key: field!(v, "public_key") })
        }
        ("DELETE", ["api", "remote", "keys", id]) => run(Request::RemoveRemoteKey { key_id: (*id).to_string() }),
        ("POST", ["api", "kids", u, "remote"]) => {
            let v = json_body!();
            run(Request::SetChildRemote { username: (*u).to_string(), enabled: field!(v, "enabled") })
        }
        ("GET", ["api", "local-ai"]) => (200, json!(state.build_local_ai_admin_status())),
        ("POST", ["api", "local-ai", "clear"]) => run(Request::ClearLocalAiHost),
        ("POST", ["api", "kids", u, "local-ai"]) => {
            let v = json_body!();
            let policy = ChildLocalAiPolicy {
                enabled: field!(v, "enabled"),
                allowed_recipes: def!(v, "allowed_recipes", Vec::new()),
                preferred_harness: def!(v, "preferred_harness", LocalAiHarness::Auto),
                omp_auto_approve: def!(v, "omp_auto_approve", false),
            };
            run(Request::SetChildLocalAi { username: (*u).to_string(), policy })
        }
        ("GET", ["api", "maint"]) => (200, json!(state.build_maint_overview())),
        ("POST", ["api", "maint", "jobs"]) => {
            let v = json_body!();
            run(Request::RunMaintJob {
                device_id: opt!(v, "device_id"),
                action: field!(v, "action"),
                source: opt!(v, "source"),
                package_name: opt!(v, "package_name"),
            })
        }
        ("POST", ["api", "maint", "update-all"]) => {
            let v = json_body!();
            run(Request::UpdateAllDevices { only_outdated: def!(v, "only_outdated", true) })
        }
        ("POST", ["api", "maint", "jobs", id, "now"]) => run(Request::SendMaintJobNow { job_id: (*id).to_string() }),
        ("GET", ["api", "maint", "jobs", id]) => run(Request::GetMaintJobLog { job_id: (*id).to_string() }),
        ("POST", ["api", "sync", "pairing"]) => {
            let v = json_body!();
            run(Request::PrepareHubPairing { device_name: opt!(v, "device_name"), kids: def!(v, "kids", Vec::new()) })
        }
        ("POST", ["api", "sync", "rotate-token"]) => run(Request::RotateSyncToken),
        ("POST", ["api", "sync", "redirect"]) => {
            let v = json_body!();
            run(Request::SetSpokeRedirect { new_hub_url: opt!(v, "new_hub_url") })
        }
        ("DELETE", ["api", "sync", "devices", id]) => run(Request::RemoveSyncDevice { device_id: (*id).to_string() }),
        ("POST", ["api", "sync", "devices", id, "children"]) => {
            let v = json_body!();
            run(Request::ConfirmDeviceChild { device_id: (*id).to_string(), username: field!(v, "username") })
        }
        ("GET", ["api", "tokens"]) => run(Request::ListGuardianTokens),
        ("POST", ["api", "tokens"]) => {
            let v = json_body!();
            run(Request::CreateGuardianToken { label: field!(v, "label") })
        }
        ("POST", ["api", "sign-ins", id]) => {
            let v = json_body!();
            run(Request::ResolveSignIn { request_id: (*id).to_string(), approve: field!(v, "approve") })
        }
        ("DELETE", ["api", "tokens", id]) => run(Request::RevokeGuardianToken { token_id: (*id).to_string() }),
        ("POST", ["api", "family", "pause"]) => {
            let v = json_body!();
            let minutes = if req.body.is_empty() { Some(60) } else { opt!(v, "minutes") };
            run(Request::LockAllChildren { minutes, reason: opt!(v, "reason") })
        }
        ("POST", ["api", "family", "resume"]) => run(Request::UnlockAllChildren),
        ("POST", ["api", "kids", u, "focus"]) => {
            let v = json_body!();
            run(Request::SetFocusMode {
                username: (*u).to_string(),
                minutes: opt!(v, "minutes"),
                pause_budget: def!(v, "pause_budget", false),
                reason: opt!(v, "reason"),
            })
        }
        ("POST", ["api", "kids", u, "focus-windows"]) => {
            let v = json_body!();
            let win_str: String = field!(v, "window");
            let window = match TimeWindow::parse(&win_str) { Ok(w) => w, Err(e) => return bad(e) };
            run(Request::AddFocusWindow {
                username: (*u).to_string(),
                label: field!(v, "label"),
                day_mask: def!(v, "day_mask", 0b001_1111),
                window,
                pause_budget: def!(v, "pause_budget", true),
            })
        }
        ("DELETE", ["api", "focus-windows", id]) => run(Request::RemoveFocusWindow { window_id: (*id).to_string() }),
        ("POST", ["api", "kids", u, "bank", "adjust"]) => {
            let v = json_body!();
            run(Request::AdjustTimeBank {
                username: (*u).to_string(),
                delta_mins: field!(v, "delta_mins"),
                reason: opt!(v, "reason"),
            })
        }
        ("POST", ["api", "kids", u, "bank", "redeem"]) => {
            let v = json_body!();
            run(Request::RedeemTimeBank {
                minutes: field!(v, "minutes"),
                username: Some((*u).to_string()),
            })
        }
        ("POST", ["api", "setup", "guardians"]) => {
            let v = json_body!();
            run(Request::AddCoGuardian { login: field!(v, "login") })
        }
        ("DELETE", ["api", "setup", "guardians", login]) => run(Request::RemoveCoGuardian { login: (*login).to_string() }),
        ("PUT", ["api", "settings", "rewards"]) => {
            let v = json_body!();
            run(Request::SetRewardPresets { presets: field!(v, "presets") })
        }
        ("POST", ["api", "family", "holiday"]) => {
            let v = json_body!();
            run(Request::SetHolidayToday { username: None, enabled: field!(v, "enabled") })
        }
        ("POST", ["api", "kids", u, "holiday"]) => {
            let v = json_body!();
            run(Request::SetHolidayToday { username: Some((*u).to_string()), enabled: field!(v, "enabled") })
        }
        ("POST", ["api", "backup", "import"]) => match parse_json::<ConfigBackup>(&req.body) {
            Ok(b) => run(Request::ImportConfig { backup: Box::new(b) }),
            Err(e) => bad(e),
        },
        ("POST", ["api", "maint", "auto-update"]) => {
            let v = json_body!();
            run(Request::SetAutoUpdate {
                enabled: field!(v, "enabled"),
                only_when_idle: def!(v, "only_when_idle", true),
                include_spokes: def!(v, "include_spokes", true),
            })
        }
        ("POST", ["api", "maint", "check-release"]) => {
            if !state.dry_run
                && let Ok(Some((ver, url, src))) =
                    tokio::task::spawn_blocking(crate::maint::fetch_latest_vesper_release).await
            {
                let info = state.record_release_check(Some(ver), Some(url), Some(src));
                let _ = state.maybe_trigger_auto_update();
                return (200, json!({ "ok": true, "data": { "kind": "release_info", "payload": info } }));
            }
            run(Request::CheckVesperRelease)
        }
        ("POST", ["api", "setup", "unpair"]) => {
            let v = json_body!();
            run(Request::UnpairSpoke { keep_children: def!(v, "keep_children", false) })
        }
        ("GET", ["api", "pair", "unclaimed"]) => run(Request::ListUnclaimedDevices),
        ("POST", ["api", "pair", "challenge"]) => {
            let v = json_body!();
            run(Request::ChallengeUnclaimedDevice {
                device_id: field!(v, "device_id"),
                device_name: opt!(v, "device_name"),
                kids: def!(v, "kids", Vec::new()),
                prefer_lan: def!(v, "prefer_lan", false),
                keep_code: def!(v, "keep_code", false),
                kids_chosen: def!(v, "kids_chosen", false),
            })
        }
        ("POST", ["api", "pair", "approve"]) => {
            let v = json_body!();
            run(Request::ApproveUnclaimedDevice {
                device_id: field!(v, "device_id"),
                code: field!(v, "code"),
                device_name: opt!(v, "device_name"),
                kids: def!(v, "kids", Vec::new()),
                prefer_lan: def!(v, "prefer_lan", false),
            })
        }
        _ => (404, json!({ "error": "not found" })),
    }
}

fn build_overview_json(state: &DaemonState, admin: &PeerIdentity, actor: &str, auth_mode: &str) -> (u16, Value) {
    let children_status = match state.handle_request(admin, Request::GetStatus { username: None }) {
        Response::Ok { data: ResponseData::Status { children, .. } } => children,
        other => return response_to_http(other),
    };
    let is_hub = state.effective_sync_role() != SyncRole::Spoke;
    let enriched: Vec<OverviewChild> = children_status
        .into_iter()
        .map(|st| {
            let u = &st.child.username;
            let schedules = match state.handle_request(admin, Request::GetSchedule { username: u.clone() }) {
                Response::Ok { data: ResponseData::Schedules { schedules, .. } } => schedules,
                _ => Vec::new(),
            };
            let app_rules = match state.handle_request(admin, Request::ListAppRules { username: u.clone() }) {
                Response::Ok { data: ResponseData::AppRules { rules, .. } } => rules,
                _ => Vec::new(),
            };
            let web_policy = match state.handle_request(admin, Request::GetWebPolicy { username: u.clone() }) {
                Response::Ok { data: ResponseData::WebPolicy { policy, .. } } => policy,
                _ => WebFilterPolicy::default(),
            };
            let web_rules = match state.handle_request(admin, Request::ListWebRules { username: u.clone() }) {
                Response::Ok { data: ResponseData::WebRules { rules, .. } } => rules,
                _ => Vec::new(),
            };
            let focus_windows = match state.handle_request(admin, Request::ListFocusWindows { username: u.clone() }) {
                Response::Ok { data: ResponseData::FocusWindows { windows, .. } } => windows,
                _ => Vec::new(),
            };
            let hub_admin = is_hub && vesper_common::auth::username_is_admin(u) == Some(true);
            let hub_root_access = if is_hub && !hub_admin { crate::root_access::check(u) } else { None };
            let hub_input_group = is_hub && (state.in_input_group)(u);
            OverviewChild { status: st, schedules, app_rules, web_policy, web_rules, focus_windows, hub_admin, hub_root_access, hub_input_group }
        })
        .collect();

    let requests = match state.handle_request(admin, Request::ListRequests { include_resolved: false }) {
        Response::Ok { data: ResponseData::Requests { requests } } => requests,
        _ => Vec::new(),
    };
    let audit = match state.handle_request(admin, Request::GetAudit { limit: 150 }) {
        Response::Ok { data: ResponseData::Audit { entries } } => entries,
        _ => Vec::new(),
    };
    let mut sync_info = match state.handle_request(admin, Request::SyncStatus) {
        Response::Ok {
            data: ResponseData::SyncStatus { role, device_id, device_name, hub_url, devices, redirect_hub_url },
        } => json!({ "role": role, "device_id": device_id, "device_name": device_name, "hub_url": hub_url, "devices": devices, "redirect_hub_url": redirect_hub_url }),
        _ => json!({ "role": "standalone", "devices": [] }),
    };
    if let Some(obj) = sync_info.as_object_mut() {
        obj.insert("unclaimed".to_string(), json!(state.list_unclaimed_devices()));
    }

    (
        200,
        json!({
            "actor": actor,
            "auth_mode": auth_mode,
            "version": env!("CARGO_PKG_VERSION"),
            "children": enriched,
            "pending_requests": requests,
            "audit": audit,
            "notifications": state.get_notification_config(),
            "alert_phones": phone_alerts::list(state),
            "sync": sync_info,
            "replaced_by": state.replaced_by().map(|(term, device)| json!({
                "device": device,
                "url": if term.lan_url.is_empty() { term.tailscale_url } else { term.lan_url },
                "since": term.signed_at,
            })),
            "setup": state.build_setup_status(),
            "remote": state.build_remote_status(),
            "local_ai": state.build_local_ai_admin_status(),
            "maint": state.build_maint_overview(),
            "guardian_tokens": state.list_guardian_tokens(),
            "sign_ins": state.list_sign_ins(),
            "moves": state.list_moves(),
            "restored_at": state.restored_at(),
            "other_copy_on": state.other_copy_on(),
            "moved": state.moved().map(|m| json!({ "computer": m.computer, "lan_url": m.lan_url, "tailscale_url": m.tailscale_url, "children_here": state.children_here(), "pinned": state.is_pinned_hub() })),
            "moved_here": state.moved_here_from().map(|from| json!({ "from": from, "since": state.in_charge_since() })),
            "theme": state.get_theme(),
        }),
    )
}

/// Who asks, and what their code covers. `address` is `None` over Tailscale, where the proxy names the caller.
fn caller_and_key(req: &HttpRequest, address: Option<IpAddr>, state: &DaemonState) -> Result<(String, String), (u16, &'static str)> {
    Ok(match address {
        Some(ip) => (ip.to_string(), state.hub_pin().ok_or((503, "this Hub has no key for encrypted connections"))?),
        None => (
            req.headers.get("x-forwarded-for").cloned().unwrap_or_else(|| "Tailscale".to_string()),
            state.tailscale_sign_in_key().ok_or((503, "this Hub can't tell its own Tailscale name"))?,
        ),
    })
}

enum MoveReply {
    Json(Value),
    Copy(Vec<u8>),
}

async fn handle_move_http(req: &HttpRequest, address: Option<IpAddr>, state: &DaemonState) -> Result<MoveReply, (u16, String)> {
    #[derive(serde::Deserialize)]
    struct StepDown {
        #[serde(flatten)]
        proof: SignInProof,
        #[serde(flatten)]
        to: NewAddress,
    }
    #[derive(serde::Deserialize)]
    struct Followed {
        term: SignedHubTerm,
    }
    fn body<T: DeserializeOwned>(req: &HttpRequest) -> Result<T, (u16, String)> {
        parse_json(&req.body).map_err(|e| (400, e))
    }
    let text = |(status, e): (u16, &'static str)| (status, e.to_string());
    Ok(MoveReply::Json(match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/move/check") => json!({ "hub_pin": state.hub_pin() }),
        // Another copy of this Hub took charge. The signature in the term is the only proof it needs.
        ("POST", "/api/move/followed") => {
            let Followed { term } = body(req)?;
            let caller = address.map_or_else(|| req.headers.get("x-forwarded-for").cloned().unwrap_or_default(), |ip| ip.to_string());
            json!(state.hear_other_copy(&term, &caller).map_err(text)?)
        }
        ("POST", "/api/move/version") => json!({ "version": env!("CARGO_PKG_VERSION") }),
        // Devices and parents' computers ask where the Hub went. A signed term is no secret.
        ("GET", "/api/move/moved") => match state.moved() {
            Some(m) => json!(HubMovedTo { lan_url: m.lan_url, tailscale_url: m.tailscale_url, term: m.term }),
            None => return Err((404, "this Hub has not moved".to_string())),
        },
        ("POST", "/api/move/start") => {
            let start = body(req)?;
            let (caller, key) = caller_and_key(req, address, state).map_err(text)?;
            json!(state.start_move(start, &caller, &key).map_err(text)?)
        }
        ("POST", "/api/move/confirm") => state.confirm_move(&body(req)?).map(|()| json!({ "ok": true })).map_err(text)?,
        ("POST", "/api/move/poll") => match state.poll_move(&body(req)?).map_err(text)? {
            (Asked::Waiting, _) => json!({ "status": "waiting" }),
            (Asked::Refused, _) => json!({ "status": "refused" }),
            (Asked::Allowed, term) => json!({ "status": "allowed", "term": term }),
        },
        ("POST", "/api/move/copy") => return state.copy_for_move(&body(req)?).map(MoveReply::Copy),
        ("POST", "/api/move/step-down") => {
            let StepDown { proof, to } = body(req)?;
            json!({ "term": state.step_down(&proof, to).await? })
        }
        ("POST", "/api/move/cancel") => json!({ "term": state.cancel_move(&body(req)?) }),
        _ => return Err((404, "not found".to_string())),
    }))
}

fn handle_sign_in_http(req: &HttpRequest, address: Option<IpAddr>, state: &DaemonState) -> (u16, Value) {
    let reply = match req.path.as_str() {
        "/api/sign-in/start" => parse_json(&req.body).map(|body| {
            let (caller, hub_key) = caller_and_key(req, address, state)?;
            state.start_sign_in(body, &caller, &hub_key).map(|r| json!(r))
        }),
        "/api/sign-in/confirm" => parse_json(&req.body).map(|proof| state.confirm_sign_in(&proof).map(|()| json!({ "ok": true }))),
        "/api/sign-in/poll" => parse_json(&req.body).map(|proof| state.poll_sign_in(&proof).map(|r| json!(r))),
        _ => return (404, json!({ "error": "not found" })),
    };
    match reply {
        Ok(Ok(v)) => (200, v),
        Ok(Err((status, msg))) => (status, json!({ "error": msg })),
        Err(e) => (400, json!({ "error": e })),
    }
}

fn handle_pair_public_http(req: &HttpRequest, state: &DaemonState) -> (u16, Value) {
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/pair/hub") => {
            if !state.can_accept_spoke_pairing() {
                return (404, json!({ "vesper_hub": false }));
            }
            let ts = crate::setup::probe_tailscale(&state.web_socket_path);
            let web = state.get_web_access_status();
            let lan_url = web.lan_enabled.then(|| web.lan_urls.first().cloned()).flatten();
            let hub_url = ts.serve_url.or_else(|| lan_url.clone());
            (200, json!({ "vesper_hub": true, "device_name": state.effective_device_name(), "hub_url": hub_url, "lan_url": lan_url, "hub_pin": state.hub_pin() }))
        }
        ("POST", "/api/pair/announce") => {
            if !state.can_accept_spoke_pairing() {
                return (403, json!({ "error": "hub pairing not available on this host" }));
            }
            match parse_json::<PairAnnounceBody>(&req.body) {
                Ok(b) => match state.record_unclaimed_announcement(b) {
                    Ok(()) => (200, json!({ "ok": true })),
                    Err(e) => (400, json!({ "error": e })),
                },
                Err(e) => (400, json!({ "error": e })),
            }
        }
        ("GET", "/api/pair/poll") => {
            let device_id = req.query.get("device_id").map(String::as_str).unwrap_or("");
            let nonce = req.query.get("nonce").map(String::as_str).unwrap_or("");
            if device_id.is_empty() || nonce.is_empty() {
                return (400, json!({ "error": "missing device_id or nonce" }));
            }
            (200, json!(state.poll_unclaimed_grant(device_id, nonce)))
        }
        ("POST", "/api/pair/local-accept") => match parse_json::<PairLocalDecisionBody>(&req.body) {
            Ok(b) => match state.handle_pair_local_accept(b) {
                Ok(resp) => (200, json!(resp)),
                Err((st, msg)) => (st, json!({ "error": msg })),
            },
            Err(e) => (400, json!({ "error": e })),
        },
        ("POST", "/api/pair/local-reject") => match parse_json::<PairLocalDecisionBody>(&req.body) {
            Ok(b) => match state.handle_pair_local_reject(b) {
                Ok(()) => (200, json!({ "ok": true })),
                Err((st, msg)) => (st, json!({ "error": msg })),
            },
            Err(e) => (400, json!({ "error": e })),
        },
        _ => (405, json!({ "error": "method not allowed" })),
    }
}

/// Which key a sync request carried.
#[derive(Debug)]
enum SyncCaller {
    /// The household's shared key, which every device used before devices had their own.
    SharedKey,
    DeviceKey(DeviceKeyRecord),
}

fn authorize_sync_headers(headers: &HashMap<String, String>, state: &DaemonState) -> Result<SyncCaller, (u16, Value)> {
    if state.effective_sync_role() != SyncRole::Hub {
        return Err((403, json!({ "error": "this vesperd instance is not configured as a sync hub" })));
    }
    let provided = headers.get("authorization").and_then(|v| v.strip_prefix("Bearer ")).map(str::trim).unwrap_or("");
    let invalid = || (403, json!({ "error": "invalid sync bearer token" }));
    if provided.starts_with("vsk_") {
        let hash = vesper_common::crypto::hash_sync_device_key(provided);
        let now = chrono::Utc::now();
        let found = state.lock_store().find_device_key(&hash);
        return match found {
            Ok(Some(key)) if key.revoked_at.is_none() && (key.confirmed_at.is_some() || key.expires_at.is_none_or(|t| t > now)) => {
                Ok(SyncCaller::DeviceKey(key))
            }
            Ok(Some(key)) if was_removed(state, &key) => Err((410, json!({ "error": "a parent removed this device from the Hub" }))),
            Ok(_) => Err(invalid()),
            Err(e) => Err((500, json!({ "error": e.to_string() }))),
        };
    }
    let Some(expected) = state.effective_sync_token() else {
        return Err((403, json!({ "error": "hub sync token is not configured" })));
    };
    if !constant_time_eq(provided, &expected) {
        return Err(invalid());
    }
    Ok(SyncCaller::SharedKey)
}

/// Whether a parent removed the device this key belongs to. A key that was only replaced belongs to a device that is
/// still listed, and a Hub that isn't in charge can't say.
fn was_removed(state: &DaemonState, key: &DeviceKeyRecord) -> bool {
    key.revoked_at.is_some()
        && key.device_id.as_deref().is_some_and(|id| matches!(state.lock_store().is_sync_device(id), Ok(false)))
        && state.stopped().is_none()
}

/// Checks the key against the device that sent the heartbeat. A device key works only for the
/// device it belongs to, and binds on first use when it was printed before the device existed.
/// The shared key works only for devices the Hub already lists, and stops working for one once
/// it has synced with its own key or was removed; new devices always arrive with their own key.
fn authorize_sync_device(state: &DaemonState, caller: &SyncCaller, hb: &SyncHeartbeatRequest) -> Result<(), (u16, Value)> {
    let device_id = hb.device_id.trim();
    let store = state.lock_store();
    let refused = |msg: &str| (403, json!({ "error": msg }));
    match caller {
        SyncCaller::DeviceKey(key) => match store.confirm_device_key(&key.id, device_id, chrono::Utc::now()) {
            Ok(true) => Ok(()),
            Ok(false) => Err(refused("this sync key belongs to another device")),
            Err(e) => Err((500, json!({ "error": e.to_string() }))),
        },
        SyncCaller::SharedKey => match (store.is_sync_device(device_id), store.device_left_shared_key(device_id)) {
            (Ok(true), Ok(false)) => Ok(()),
            (Ok(false), _) => Err(refused("pair this device with a code or setup command; the household key only works for devices already paired")),
            (_, Ok(true)) => {
                // Laptops set up before v0.18.2 with the same hostname share an id, and only one of
                // them moves to its own key. Tell the parent which other computer to pair again.
                let place = hb.lan_ip.as_deref().map(|ip| format!(" at {ip}")).unwrap_or_default();
                let users: Vec<&str> = hb.local_users.iter().map(|u| u.username.as_str()).collect();
                let users = if users.is_empty() { String::new() } else { format!(" (accounts: {})", users.join(", ")) };
                let reason = format!(
                    "another computer{place}{users} also syncs as this one, and rule changes no longer reach it. \
                     On that computer, unpair it from the Hub, restart it, and pair it again with a code."
                );
                let _ = store.record_sync_refusal(device_id, &reason, chrono::Utc::now());
                Err(refused("this device has its own sync key; the household key no longer works for it"))
            }
            (Err(e), _) | (_, Err(e)) => Err((500, json!({ "error": e.to_string() }))),
        },
    }
}

/// Over an encrypted connection, the reply can carry the device's own key, which it uses from
/// its next sync on. A device syncing with a printed key gets one every time until it uses one,
/// bound to the printed key's children, so the printed key is worthless afterwards. Tablet apps up
/// to 0.18.7 ignore the offer, so they get none and keep their printed key, which stays valid once
/// used. A laptop still on the household key gets one bound to the children it reports enforcing.
/// Tablets on the household key move once their app can fall back when a key is refused.
fn handle_sync_http(req: &HttpRequest, state: &DaemonState, caller: &SyncCaller, encrypted: bool) -> (u16, Value) {
    let hb: SyncHeartbeatRequest = match parse_json(&req.body) {
        Ok(h) => h,
        Err(e) => return (400, json!({ "error": e })),
    };
    let device_id = hb.device_id.trim().to_string();
    if let Err(refusal) = authorize_sync_device(state, caller, &hb) {
        return refusal;
    }
    let device_name = hb.device_name.trim().to_string();
    let own_key_children = match caller {
        _ if !encrypted => None,
        SyncCaller::DeviceKey(key) if key.expires_at.is_some() && vesper_common::protocol::keeps_offered_sync_key(hb.platform, &hb.version) => Some(key.children.clone()),
        SyncCaller::SharedKey if hb.platform == DevicePlatform::Linux => {
            Some(hb.usage_today.iter().map(|u| u.username.clone()).collect::<Vec<_>>())
        }
        _ => None,
    };
    let bound = match caller {
        SyncCaller::DeviceKey(key) => Some(key.children.as_slice()),
        SyncCaller::SharedKey => None,
    };
    // Read first, so a change made meanwhile only makes the laptop sync once more.
    let changes = state.changes();
    match handle_hub_heartbeat(state, hb, bound) {
        Ok(mut resp) => {
            resp.changes = matches!(caller, SyncCaller::DeviceKey(_)).then_some(changes);
            if let Some(children) = own_key_children {
                resp.device_sync_key = state.issue_device_key(Some(&device_id), &device_name, &children, None).ok();
            }
            match serde_json::to_value(resp) {
                Ok(v) => (200, v),
                Err(e) => (500, json!({ "error": e.to_string() })),
            }
        }
        Err(e) => (400, json!({ "error": e })),
    }
}

fn url_decode_segment(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = ((bytes[i + 1] as char).to_digit(16), (bytes[i + 2] as char).to_digit(16))
        {
            out.push(((hi << 4) | lo) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn response_to_http(resp: Response) -> (u16, Value) {
    match resp {
        Response::Ok { data } => (200, json!({ "ok": true, "data": data })),
        Response::Error { code, message } => {
            let status = match code {
                ErrorCode::BadRequest | ErrorCode::InvalidPin | ErrorCode::PinNotConfigured => 400,
                ErrorCode::Forbidden => 403,
                ErrorCode::NotFound => 404,
                ErrorCode::Conflict => 409,
                ErrorCode::RateLimited => 429,
                ErrorCode::Internal => 500,
            };
            (status, json!({ "error": message, "code": code }))
        }
    }
}

async fn read_bounded_http_line<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<(usize, String), (u16, String)> {
    let mut buf = Vec::new();
    loop {
        let available = reader
            .fill_buf()
            .await
            .map_err(|e| (400, format!("read error: {e}")))?;
        if available.is_empty() {
            let line = String::from_utf8(buf)
                .map_err(|_| (400, "invalid UTF-8 in HTTP headers".to_string()))?;
            return Ok((line.len(), line));
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if buf.len() + take > max_bytes {
                return Err((431, "request headers too large".to_string()));
            }
            buf.extend_from_slice(&available[..take]);
            reader.consume(take);
            let len = buf.len();
            let line = String::from_utf8(buf)
                .map_err(|_| (400, "invalid UTF-8 in HTTP headers".to_string()))?;
            return Ok((len, line));
        }
        let len = available.len();
        if buf.len() + len > max_bytes {
            return Err((431, "request headers too large".to_string()));
        }
        buf.extend_from_slice(available);
        reader.consume(len);
    }
}

async fn read_http_head<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
) -> Result<Option<HttpHead>, (u16, String)> {
    let (mut header_bytes, request_line) = read_bounded_http_line(reader, MAX_HTTP_HEADER_BYTES).await?;
    if header_bytes == 0 {
        return Ok(None);
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().ok_or_else(|| (400, "missing HTTP method".to_string()))?.to_string();
    let raw_target = parts.next().ok_or_else(|| (400, "missing HTTP target".to_string()))?;
    let (path, query_str) = raw_target.split_once('?').map_or((raw_target.to_string(), ""), |(p, q)| (p.to_string(), q));

    let query: HashMap<String, String> = query_str
        .split('&')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();

    let mut headers = HashMap::new();
    loop {
        let remaining = MAX_HTTP_HEADER_BYTES.saturating_sub(header_bytes);
        if remaining == 0 {
            return Err((431, "request headers too large".to_string()));
        }
        let (read, line) = read_bounded_http_line(reader, remaining).await?;
        if read == 0 {
            break;
        }
        header_bytes += read;
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_len = headers.get("content-length").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
    Ok(Some(HttpHead { method, path, query, headers, content_len }))
}

async fn read_http_body<R: AsyncReadExt + Unpin>(
    reader: &mut R,
    content_len: usize,
    max_body: usize,
) -> Result<Vec<u8>, (u16, String)> {
    if content_len > max_body {
        return Err((413, "request body exceeds limit".to_string()));
    }
    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader.read_exact(&mut body).await.map_err(|e| (400, format!("body read error: {e}")))?;
    }
    Ok(body)
}

fn status_reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        410 => "Gone",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        _ => "Internal Server Error",
    }
}

async fn write_download<W: AsyncWrite + Unpin>(
    w: &mut W,
    content_type: &str,
    filename: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Disposition: attachment; filename=\"{filename}\"\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    );
    w.write_all(head.as_bytes()).await?;
    w.write_all(body).await?;
    w.flush().await
}

async fn write_json<W: AsyncWrite + Unpin>(
    w: &mut W,
    status: u16,
    value: &Value,
    set_cookie: Option<&str>,
) -> std::io::Result<()> {
    let body = serde_json::to_vec(value).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let cookie_hdr = set_cookie.map(|c| format!("Set-Cookie: {c}\r\n")).unwrap_or_default();
    let head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n{cookie_hdr}Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        status_reason(status),
        body.len()
    );
    w.write_all(head.as_bytes()).await?;
    w.write_all(&body).await?;
    w.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every laptop used the household's one sync key, so any of them could sync as another.
    #[test]
    fn a_device_sync_key_works_only_for_its_own_device() {
        let hub = DaemonState::new(vesper_common::db::Store::open_in_memory().unwrap(), 15, 30);
        let admin = PeerIdentity::synthetic(0, "parent", true);
        assert!(matches!(hub.handle_request(&admin, Request::PrepareHubPairing { device_name: None, kids: vec![] }), Response::Ok { .. }));
        let shared = hub.effective_sync_token().expect("the household key");
        let beat_as = |key: &str, device: &str, platform: &str, version: &str, encrypted: bool| -> (u16, Option<String>) {
            let headers = HashMap::from([("authorization".to_string(), format!("Bearer {key}"))]);
            let caller = match authorize_sync_headers(&headers, &hub) {
                Ok(caller) => caller,
                Err((status, _)) => return (status, None),
            };
            let body = json!({ "device_id": device, "device_name": device, "version": version, "platform": platform, "usage_today": [] });
            let req = HttpRequest {
                method: "POST".into(),
                path: "/api/sync/heartbeat".into(),
                query: HashMap::new(),
                headers,
                body: body.to_string().into_bytes(),
            };
            let (status, reply) = handle_sync_http(&req, &hub, &caller, encrypted);
            (status, reply.get("device_sync_key").and_then(Value::as_str).map(str::to_string))
        };
        // Tablets after 0.18.7 keep a key they are offered.
        let beat = |key: &str, device: &str, platform: &str, encrypted: bool| beat_as(key, device, platform, "0.18.8", encrypted);
        let sync = |key: &str, device: &str| beat(key, device, "linux", false).0;

        assert_eq!(sync(&shared, "laptop-z"), 403, "a device the Hub has never seen cannot join with the household key");
        for paired_before in ["laptop-a", "laptop-b", "laptop-e", "tablet-f"] {
            hub.lock_store().upsert_sync_device(paired_before, paired_before, SyncRole::Spoke, "0.18.4", chrono::Utc::now()).unwrap();
        }
        let first = hub.issue_device_key(Some("laptop-a"), "Laptop A", &["alex".into()], None).unwrap();
        assert!(first.starts_with("vsk_") && first.len() == 52, "{first}");
        assert_eq!(sync(&shared, "laptop-a"), 200, "before its own key is used, the shared key still works");
        assert_eq!(sync(&first, "laptop-b"), 403, "another device cannot use this device's key");
        assert_eq!(sync(&first, "laptop-a"), 200);
        assert_eq!(sync(&shared, "laptop-a"), 403, "once a device used its own key, the shared key is refused for it");
        assert_eq!(sync(&shared, "laptop-b"), 200, "devices still on the shared key keep working");
        assert_eq!(sync("vsk_0000", "laptop-a"), 403);

        let printed = hub.issue_device_key(None, "Laptop C", &[], None).unwrap();
        assert_eq!(sync(&printed, "laptop-c"), 200, "a printed key binds to the first device that uses it");
        assert_eq!(sync(&printed, "laptop-d"), 403);

        let second = hub.issue_device_key(Some("laptop-a"), "Laptop A", &["alex".into()], None).unwrap();
        assert_eq!(sync(&first, "laptop-a"), 200, "the old key works until the new one is used");
        assert_eq!(sync(&second, "laptop-a"), 200);
        assert_eq!(sync(&first, "laptop-a"), 403, "using the new key retires the old one");

        hub.lock_store().revoke_device_keys("laptop-a", "Laptop A", chrono::Utc::now()).unwrap();
        assert_eq!(sync(&second, "laptop-a"), 403, "a revoked key stops working");
        hub.lock_store().remove_sync_device("laptop-a").unwrap();
        assert_eq!(sync(&second, "laptop-a"), 410, "a removed device is told so");
        assert_eq!(sync("vsk_0000", "laptop-a"), 403, "but only with a key the Hub gave it");
        let moved = json!({ "computer": "new-hub", "term": { "signed": "", "key": "", "sig": "" }, "lan_url": "", "tailscale_url": "", "request_id": "", "nonce_hash": "" });
        hub.lock_store().set_setting(crate::hub_move::SETTING_MOVED, &moved.to_string()).unwrap();
        assert_eq!(sync(&second, "laptop-a"), 403, "a Hub that moved away can't say who was removed");
        hub.lock_store().delete_setting(crate::hub_move::SETTING_MOVED).unwrap();
        hub.lock_store().revoke_device_keys("laptop-b", "Laptop B", chrono::Utc::now()).unwrap();
        assert_eq!(sync(&shared, "laptop-b"), 403, "a removed device cannot come back on the shared key");

        // A device on the shared key is offered its own only over an encrypted connection, and
        // tablets not yet, since their app cannot fall back when a key is refused.
        assert_eq!(beat(&shared, "laptop-e", "linux", false), (200, None));
        assert_eq!(beat(&shared, "tablet-f", "android", true), (200, None));
        let key = beat(&shared, "laptop-e", "linux", true).1.expect("a key over an encrypted connection");
        assert_eq!(sync(&key, "laptop-e"), 200);

        // A printed key must be used in time, and its first sync replaces it, so a photo of it
        // is worthless once the device has synced.
        let expired = hub.issue_device_key(None, "Tablet", &[], Some(chrono::Duration::seconds(-1))).unwrap();
        assert_eq!(sync(&expired, "tablet-g"), 403, "an unused printed key past its time is refused");
        let code = hub.issue_device_key(None, "Tablet", &["maya".into()], Some(chrono::Duration::minutes(15))).unwrap();
        assert_eq!(beat(&code, "tablet-g", "android", false), (200, None), "no key crosses a plain connection");
        let lost = beat(&code, "tablet-g", "android", true).1.expect("the printed key's first sync replaces it");
        let own = beat(&code, "tablet-g", "android", true).1.expect("a replacement is offered until one is used");
        assert_eq!(beat(&own, "tablet-g", "android", true), (200, None), "a device's own key is not replaced");
        assert_eq!(sync(&code, "tablet-g"), 403, "the printed key stops working once its replacement is used");
        assert_eq!(sync(&lost, "tablet-g"), 403, "so does a replacement the device never used");
        let record = hub.lock_store().find_device_key(&vesper_common::crypto::hash_sync_device_key(&own)).unwrap().unwrap();
        assert_eq!((record.device_id.as_deref(), record.children.as_slice(), record.expires_at), (Some("tablet-g"), &["maya".to_string()][..], None));

        // Once used, a printed key keeps working past its time until the replacement is used.
        let brief = hub.issue_device_key(None, "Laptop H", &[], Some(chrono::Duration::milliseconds(200))).unwrap();
        assert_eq!(sync(&brief, "laptop-h"), 200);
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(sync(&brief, "laptop-h"), 200);

        // The released tablet app ignores offered keys. It is offered none, so the Hub doesn't pile
        // up unused keys, and the printed key it paired with keeps working after its time.
        let tablet = hub.issue_device_key(None, "Tablet J", &["maya".into()], Some(chrono::Duration::milliseconds(200))).unwrap();
        assert_eq!(beat_as(&tablet, "tablet-j", "android", "0.18.7", true), (200, None));
        std::thread::sleep(std::time::Duration::from_millis(300));
        for _ in 0..3 {
            assert_eq!(beat_as(&tablet, "tablet-j", "android", "0.18.7", true), (200, None));
        }
    }

    /// Two laptops set up before v0.18.2 with one hostname share an id. Once one moved to its own
    /// key, the other was refused with no word to the parent.
    #[test]
    fn a_same_name_laptop_left_on_the_household_key_is_named_in_the_console() {
        let hub = DaemonState::new(vesper_common::db::Store::open_in_memory().unwrap(), 15, 30);
        let admin = PeerIdentity::synthetic(0, "parent", true);
        assert!(matches!(hub.handle_request(&admin, Request::PrepareHubPairing { device_name: None, kids: vec![] }), Response::Ok { .. }));
        let shared = hub.effective_sync_token().unwrap();
        hub.lock_store().upsert_sync_device("omarchy", "omarchy", SyncRole::Spoke, "0.18.1", chrono::Utc::now()).unwrap();
        let beat = |key: &str, ip: &str, user: &str| -> (u16, Option<String>) {
            let headers = HashMap::from([("authorization".to_string(), format!("Bearer {key}"))]);
            let caller = match authorize_sync_headers(&headers, &hub) { Ok(c) => c, Err((s, _)) => return (s, None) };
            let body = json!({ "device_id": "omarchy", "device_name": "omarchy", "version": "0.18.6", "usage_today": [], "lan_ip": ip,
                               "local_users": [{ "username": user, "uid": 1001, "display_name": user }] });
            let req = HttpRequest { method: "POST".into(), path: "/api/sync/heartbeat".into(), query: HashMap::new(), headers, body: body.to_string().into_bytes() };
            let (status, reply) = handle_sync_http(&req, &hub, &caller, true);
            (status, reply.get("device_sync_key").and_then(Value::as_str).map(str::to_string))
        };
        let refusal = || hub.lock_store().list_sync_devices(chrono::Utc::now()).unwrap().into_iter().find(|d| d.device_id == "omarchy").and_then(|d| d.refused_reason);

        assert_eq!(beat(&shared, "192.168.1.43", "alex").0, 200, "both laptops sync before either moves");
        assert_eq!(beat(&shared, "192.168.1.44", "sam").0, 200);
        let key = beat(&shared, "192.168.1.43", "alex").1.expect("the first laptop moves to its own key");
        assert_eq!(beat(&key, "192.168.1.43", "alex").0, 200);
        assert_eq!(refusal(), None);
        assert_eq!(beat(&shared, "192.168.1.44", "sam").0, 403);
        let reason = refusal().expect("the console names the refused computer");
        assert!(reason.contains("192.168.1.44") && reason.contains("sam") && reason.contains("pair it again"), "{reason}");
        assert_eq!(beat(&key, "192.168.1.43", "alex").0, 200);
        assert!(refusal().is_some(), "the other laptop's syncs do not hide the warning");

        // A removed laptop cannot come back with the household key under any id.
        assert!(matches!(hub.handle_request(&admin, Request::RemoveSyncDevice { device_id: "omarchy".into() }), Response::Ok { .. }));
        assert_eq!(beat(&key, "192.168.1.43", "alex").0, 410);
        assert_eq!(beat(&shared, "192.168.1.43", "alex").0, 403);
    }

    /// The console restarted its listener whenever Home Wi-Fi changed, which reset or refused the next request.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn turning_home_wifi_on_and_off_never_drops_a_request_on_this_computer() {
        let state = Arc::new(DaemonState::new(vesper_common::db::Store::open_in_memory().unwrap(), 15, 30));
        let admin = PeerIdentity::synthetic(0, "parent", true);
        state.handle_request(&admin, Request::SetParentPin { pin: "482915".into(), current_pin: None });
        let set = |enabled, port| state.handle_request(&admin, Request::SetLanWeb { enabled, port: Some(port) });
        // Another test can take a free port before this one does.
        let mut port = 0;
        for _ in 0..20 {
            port = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
            if matches!(set(false, port), Response::Ok { .. }) {
                break;
            }
        }
        let lan = |enabled| {
            let resp = set(enabled, port);
            assert!(matches!(resp, Response::Ok { .. }), "{resp:?}");
        };
        let config = WebConfig { allowed_parents: vec![], allow_dev_unauth: false };
        let server = tokio::spawn(serve_tcp_web(Arc::clone(&state), Arc::new(config)));
        let get = || async move {
            let mut sock = TcpStream::connect(("127.0.0.1", port)).await?;
            sock.write_all(b"GET /api/auth/status HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").await?;
            let mut out = String::new();
            sock.read_to_string(&mut out).await?;
            Ok::<_, std::io::Error>(out)
        };
        while get().await.is_err() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        let mut dropped = Vec::new();
        for round in 0..100 {
            lan(round % 2 == 0);
            let (a, b, c) = tokio::join!(get(), get(), get());
            for reply in [a, b, c] {
                match reply {
                    Ok(r) => assert!(r.starts_with("HTTP/1.1 200"), "{r}"),
                    Err(e) => dropped.push(e.to_string()),
                }
            }
        }
        assert!(dropped.is_empty(), "{} of 300 requests failed: {:?}", dropped.len(), &dropped[..dropped.len().min(3)]);
        server.abort();
    }
}
