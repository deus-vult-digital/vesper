use vesper_common::auth::PeerIdentity;
use vesper_common::protocol::{
    AppAction, AppMatchType, ConfigBackup, DaySchedule, ErrorCode, GrantKind, MaintAction,
    PackageSource, Request, Response, ResponseData, RewardPreset, SyncHeartbeatRequest, SyncRole,
    WebFilterPolicy,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, UnixListener};
use tokio::sync::broadcast::error::RecvError;
use tracing::{debug, info, warn};

use crate::notify::{
    NotificationConfig, dispatch_test_notification, dispatch_weekly_digest,
};
use crate::pair::PairAnnounceBody;
use crate::state::DaemonState;
use crate::sync::{constant_time_eq, handle_hub_heartbeat};

const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
const MAX_HTTP_BODY_BYTES: usize = 256 * 1024;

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
    // Strictly owner-only (0600): when vesperd runs as root alongside tailscaled (root),
    // local non-root users (kids) are blocked by the kernel at connect(2).
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    info!(socket = %path.display(), "listening on Tailscale-only web Unix socket (mode 0600)");
    Ok(listener)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebTransport {
    UnixSocket,
    Tcp,
}

const SESSION_COOKIE_NAME: &str = "vesper_session";

pub async fn serve_web(listener: UnixListener, state: Arc<DaemonState>, config: Arc<WebConfig>) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let state = Arc::clone(&state);
                let config = Arc::clone(&config);
                tokio::spawn(async move {
                    handle_http_connection(stream, WebTransport::UnixSocket, state, config).await;
                });
            }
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
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let state = Arc::clone(&state);
                let config = Arc::clone(&config);
                tokio::spawn(async move {
                    handle_http_connection(stream, WebTransport::Tcp, state, config).await;
                });
            }
            Err(e) => warn!("TCP web accept error: {e}"),
        }
    }
}

/// Runs the local (`127.0.0.1:<port>`) or LAN (`0.0.0.0:<port>`) Guardian Console listener,
/// hot-rebinding automatically whenever the parent toggles LAN access in Setup.
pub async fn serve_tcp_web(state: Arc<DaemonState>, config: Arc<WebConfig>) {
    let mut reload_rx = state.subscribe_tcp_web_reload();
    loop {
        let (lan_enabled, port) = *reload_rx.borrow_and_update();
        let bind_addr = if lan_enabled {
            format!("0.0.0.0:{port}")
        } else {
            format!("127.0.0.1:{port}")
        };
        let listener = match TcpListener::bind(&bind_addr).await {
            Ok(l) => {
                info!(
                    addr = %bind_addr,
                    lan_enabled,
                    "listening on Guardian Console TCP endpoint"
                );
                l
            }
            Err(e) => {
                warn!(addr = %bind_addr, "failed to bind TCP Guardian Console: {e}");
                tokio::select! {
                    res = reload_rx.changed() => {
                        if res.is_err() {
                            return;
                        }
                        continue;
                    }
                    _ = tokio::time::sleep(std::time::Duration::from_secs(10)) => continue,
                }
            }
        };

        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    match accepted {
                        Ok((stream, _)) => {
                            let st = Arc::clone(&state);
                            let cfg = Arc::clone(&config);
                            tokio::spawn(async move {
                                handle_http_connection(stream, WebTransport::Tcp, st, cfg).await;
                            });
                        }
                        Err(e) => warn!("TCP web accept error: {e}"),
                    }
                }
                changed = reload_rx.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    info!("reloading Guardian Console TCP listener for updated Local/LAN settings");
                    break;
                }
            }
        }
    }
}

struct HttpRequest {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

async fn handle_http_connection<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    transport: WebTransport,
    state: Arc<DaemonState>,
    config: Arc<WebConfig>,
) {
    let (read_half, mut write_half) = tokio::io::split(stream);
    let mut reader = BufReader::new(read_half);

    let req = match read_http_request(&mut reader).await {
        Ok(Some(r)) => r,
        Ok(None) => return,
        Err((status, msg)) => {
            let _ = write_json_response(&mut write_half, status, &json!({ "error": msg }), None).await;
            return;
        }
    };

    // Machine-to-machine spoke sync heartbeat (uses constant-time Bearer token auth).
    if req.method == "POST" && req.path == "/api/sync/heartbeat" {
        let (status, payload) = handle_sync_http(&req, &state);
        let _ = write_json_response(&mut write_half, status, &payload, None).await;
        return;
    }

    // Machine-to-machine unclaimed Spoke discovery & 6-digit code pairing endpoints.
    if req.path == "/api/pair/hub" || req.path == "/api/pair/announce" || req.path == "/api/pair/poll"
    {
        let (status, payload) = handle_pair_public_http(&req, &state);
        let _ = write_json_response(&mut write_half, status, &payload, None).await;
        return;
    }

    // On TCP transport, serve static PWA assets before auth so the Sign-In gate renders cleanly.
    if transport == WebTransport::Tcp
        && (req.method == "GET" || req.method == "HEAD")
        && try_serve_static(&mut write_half, &req.path, req.method == "HEAD").await
    {
        return;
    }

    // Local/LAN session auth endpoints (only active on TCP; Tailscale Serve uses SSO headers).
    if req.path.starts_with("/api/auth/") {
        handle_auth_endpoint(&mut write_half, &req, transport, &state, &config).await;
        return;
    }

    // Authenticate caller based on transport.
    let (parent_actor, admin_prefix) = match transport {
        WebTransport::UnixSocket => {
            let owner_login = state.get_owner().and_then(|o| o.tailscale_login);
            let co_guardians = state.get_co_guardians();
            match authenticate_tailscale_parent(
                &req.headers,
                &config,
                owner_login.as_deref(),
                &co_guardians,
            ) {
                Ok(actor) => (actor, "tailscale"),
                Err(msg) => {
                    let _ =
                        write_json_response(&mut write_half, 403, &json!({ "error": msg }), None)
                            .await;
                    return;
                }
            }
        }
        WebTransport::Tcp => {
            if let Some(cookie) = extract_cookie(&req.headers, SESSION_COOKIE_NAME)
                && let Some(actor) = state.validate_web_session(&cookie)
            {
                (actor, "local")
            } else if config.allow_dev_unauth {
                ("local-dev".to_string(), "local")
            } else {
                let _ = write_json_response(
                    &mut write_half,
                    401,
                    &json!({ "error": "Sign in required", "auth_required": true }),
                    None,
                )
                .await;
                return;
            }
        }
    };

    debug!(method = %req.method, path = %req.path, actor = %parent_actor, "web request");

    // SSE live event stream
    if req.method == "GET" && req.path == "/api/events" {
        handle_sse(&mut write_half, state).await;
        return;
    }

    // Static embedded PWA assets on Tailscale Unix socket (after Tailscale identity verified)
    if transport == WebTransport::UnixSocket
        && (req.method == "GET" || req.method == "HEAD")
        && try_serve_static(&mut write_half, &req.path, req.method == "HEAD").await
    {
        return;
    }

    // CSV report export (authenticated guardian only)
    if req.method == "GET" && req.path.starts_with("/api/kids/") && req.path.ends_with("/report.csv") {
        let segs: Vec<&str> = req.path.trim_matches('/').split('/').collect();
        if segs.len() == 4 && segs[0] == "api" && segs[1] == "kids" && segs[3] == "report.csv" {
            let username = segs[2];
            let days = req
                .query
                .get("days")
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(7)
                .clamp(1, 90);
            let admin_peer =
                PeerIdentity::synthetic(0, format!("{admin_prefix}:{parent_actor}"), true);
            match state.handle_request(
                &admin_peer,
                Request::GetReport {
                    username: username.to_string(),
                    days,
                },
            ) {
                Response::Ok {
                    data: ResponseData::Report(report),
                } => {
                    let mut csv = String::from("date,active_minutes,idle_minutes,bonus_minutes\n");
                    for d in &report.days {
                        csv.push_str(&format!(
                            "{},{},{},{}\n",
                            d.date,
                            d.active_secs / 60,
                            d.idle_secs / 60,
                            d.bonus_mins
                        ));
                    }
                    let safe_name: String = username
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                        .collect();
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/csv; charset=utf-8\r\nContent-Disposition: attachment; filename=\"vesper-{safe_name}-{days}d.csv\"\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
                        csv.len()
                    );
                    let _ = write_half.write_all(head.as_bytes()).await;
                    let _ = write_half.write_all(csv.as_bytes()).await;
                    let _ = write_half.flush().await;
                    return;
                }
                other => {
                    let (st, payload) = response_to_http(other);
                    let _ = write_json_response(&mut write_half, st, &payload, None).await;
                    return;
                }
            }
        }
    }

    // JSON Config Backup download (authenticated guardian only)
    if req.method == "GET" && req.path == "/api/backup/export" {
        let admin_peer =
            PeerIdentity::synthetic(0, format!("{admin_prefix}:{parent_actor}"), true);
        match state.handle_request(&admin_peer, Request::ExportConfig) {
            Response::Ok {
                data: ResponseData::ConfigExport(backup),
            } => {
                if let Ok(body) = serde_json::to_string_pretty(&backup) {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nContent-Disposition: attachment; filename=\"vesper-backup.json\"\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = write_half.write_all(head.as_bytes()).await;
                    let _ = write_half.write_all(body.as_bytes()).await;
                    let _ = write_half.flush().await;
                    return;
                }
            }
            other => {
                let (st, payload) = response_to_http(other);
                let _ = write_json_response(&mut write_half, st, &payload, None).await;
                return;
            }
        }
    }

    // API endpoints
    let admin_peer = PeerIdentity::synthetic(0, format!("{admin_prefix}:{parent_actor}"), true);
    let auth_mode = if transport == WebTransport::UnixSocket {
        "tailscale"
    } else {
        "cookie"
    };
    let (status, payload) = route_api(&req, &state, &admin_peer, &parent_actor, auth_mode).await;
    let _ = write_json_response(&mut write_half, status, &payload, None).await;
}

async fn try_serve_static<W: AsyncWrite + Unpin>(
    write_half: &mut W,
    path: &str,
    head_only: bool,
) -> bool {
    let asset: Option<(&str, &[u8])> = match path {
        "/" | "/index.html" => Some(("text/html; charset=utf-8", ASSET_INDEX_HTML.as_bytes())),
        "/app.css" => Some(("text/css; charset=utf-8", ASSET_APP_CSS.as_bytes())),
        "/app.js" => Some((
            "application/javascript; charset=utf-8",
            ASSET_APP_JS.as_bytes(),
        )),
        "/manifest.webmanifest" => Some((
            "application/manifest+json; charset=utf-8",
            ASSET_MANIFEST.as_bytes(),
        )),
        "/sw.js" => Some((
            "application/javascript; charset=utf-8",
            ASSET_SW_JS.as_bytes(),
        )),
        "/icon.svg" => Some(("image/svg+xml", ASSET_ICON_SVG.as_bytes())),
        _ => None,
    };
    if let Some((ct, body)) = asset {
        let _ = write_static_response(write_half, ct, body, head_only).await;
        true
    } else {
        false
    }
}

async fn handle_auth_endpoint<W: AsyncWrite + Unpin>(
    write_half: &mut W,
    req: &HttpRequest,
    transport: WebTransport,
    state: &DaemonState,
    config: &WebConfig,
) {
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/auth/status") => {
            let setup = state.build_setup_status();
            let (authenticated, actor, mode) = match transport {
                WebTransport::UnixSocket => {
                    let owner_login = setup.owner.as_ref().and_then(|o| o.tailscale_login.as_deref());
                    match authenticate_tailscale_parent(
                        &req.headers,
                        config,
                        owner_login,
                        &setup.co_guardians,
                    ) {
                        Ok(a) => (true, Some(a), "tailscale"),
                        Err(_) => (false, None, "tailscale"),
                    }
                }
                WebTransport::Tcp => {
                    if let Some(c) = extract_cookie(&req.headers, SESSION_COOKIE_NAME)
                        && let Some(a) = state.validate_web_session(&c)
                    {
                        (true, Some(a), "cookie")
                    } else if config.allow_dev_unauth {
                        (true, Some("local-dev".to_string()), "cookie")
                    } else {
                        (false, None, "cookie")
                    }
                }
            };
            let _ = write_json_response(
                write_half,
                200,
                &json!({
                    "authenticated": authenticated,
                    "auth_mode": mode,
                    "actor": actor,
                    "pin_configured": setup.pin_configured,
                }),
                None,
            )
            .await;
        }
        ("POST", "/api/auth/ticket") => {
            let body: TicketExchangeBody = match parse_json_body(&req.body) {
                Ok(b) => b,
                Err(e) => {
                    let _ = write_json_response(write_half, 400, &json!({ "error": e }), None).await;
                    return;
                }
            };
            match state.consume_web_ticket(&body.ticket) {
                Some((session, actor)) => {
                    let cookie = format!(
                        "{SESSION_COOKIE_NAME}={session}; HttpOnly; SameSite=Strict; Path=/; Max-Age=86400"
                    );
                    let _ = write_json_response(
                        write_half,
                        200,
                        &json!({ "ok": true, "actor": actor }),
                        Some(&cookie),
                    )
                    .await;
                }
                None => {
                    let _ = write_json_response(
                        write_half,
                        401,
                        &json!({ "error": "Invalid or expired launch ticket" }),
                        None,
                    )
                    .await;
                }
            }
        }
        ("POST", "/api/auth/login") => {
            let body: PinBody = match parse_json_body(&req.body) {
                Ok(b) => b,
                Err(e) => {
                    let _ = write_json_response(write_half, 400, &json!({ "error": e }), None).await;
                    return;
                }
            };
            match state.verify_web_pin_login(&body.pin) {
                Ok((session, actor)) => {
                    let cookie = format!(
                        "{SESSION_COOKIE_NAME}={session}; HttpOnly; SameSite=Strict; Path=/; Max-Age=86400"
                    );
                    let _ = write_json_response(
                        write_half,
                        200,
                        &json!({ "ok": true, "actor": actor }),
                        Some(&cookie),
                    )
                    .await;
                }
                Err((code, msg)) => {
                    let _ = write_json_response(write_half, code, &json!({ "error": msg }), None)
                        .await;
                }
            }
        }
        ("POST", "/api/auth/logout") => {
            if let Some(c) = extract_cookie(&req.headers, SESSION_COOKIE_NAME) {
                state.revoke_web_session(&c);
            }
            let clear_cookie =
                format!("{SESSION_COOKIE_NAME}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0");
            let _ = write_json_response(
                write_half,
                200,
                &json!({ "ok": true }),
                Some(&clear_cookie),
            )
            .await;
        }
        _ => {
            let _ = write_json_response(write_half, 404, &json!({ "error": "not found" }), None)
                .await;
        }
    }
}

fn extract_cookie(headers: &HashMap<String, String>, name: &str) -> Option<String> {
    let raw = headers.get("cookie")?;
    for part in raw.split(';') {
        let trimmed = part.trim();
        if let Some((k, v)) = trimmed.split_once('=')
            && k.trim() == name
        {
            let val = v.trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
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
            let has_explicit = !config.allowed_parents.is_empty();
            let in_explicit = config
                .allowed_parents
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(&user));
            let matches_owner = owner_login.is_some_and(|o| o.eq_ignore_ascii_case(&user));
            let matches_co = co_guardians
                .iter()
                .any(|cg| cg.eq_ignore_ascii_case(&user));
            if (has_explicit || owner_login.is_some() || !co_guardians.is_empty())
                && !in_explicit
                && !matches_owner
                && !matches_co
            {
                return Err(format!(
                    "Tailscale user '{user}' is not an authorized household guardian"
                ));
            }
            Ok(user)
        }
        None if config.allow_dev_unauth => Ok("local-dev".to_string()),
        None => Err(
            "Tailscale identity header missing; access must come through tailscale serve"
                .to_string(),
        ),
    }
}

async fn handle_sse<W: AsyncWrite + Unpin>(write_half: &mut W, state: Arc<DaemonState>) {
    let headers = concat!(
        "HTTP/1.1 200 OK\r\n",
        "Content-Type: text/event-stream\r\n",
        "Cache-Control: no-cache\r\n",
        "Connection: keep-alive\r\n",
        "X-Accel-Buffering: no\r\n\r\n",
        ": connected\n\n"
    );
    if write_half.write_all(headers.as_bytes()).await.is_err() {
        return;
    }
    let _ = write_half.flush().await;

    let mut rx = state.subscribe();
    let mut keepalive = tokio::time::interval(std::time::Duration::from_secs(25));
    loop {
        tokio::select! {
            recv = rx.recv() => {
                match recv {
                    Ok(evt) => {
                        if let Ok(json_str) = serde_json::to_string(&evt) {
                            let frame = format!("event: vesper\ndata: {json_str}\n\n");
                            if write_half.write_all(frame.as_bytes()).await.is_err() {
                                break;
                            }
                            let _ = write_half.flush().await;
                        }
                    }
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => break,
                }
            }
            _ = keepalive.tick() => {
                if write_half.write_all(b": ping\n\n").await.is_err() {
                    break;
                }
                let _ = write_half.flush().await;
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct AddChildBody {
    username: String,
    display_name: Option<String>,
    uid: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct GrantBody {
    minutes: u32,
    kind: Option<GrantKind>,
    target: Option<String>,
    reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LockBody {
    minutes: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct ScheduleBody {
    schedules: Vec<DaySchedule>,
}

#[derive(Debug, Deserialize)]
struct AddAppRuleBody {
    label: String,
    match_type: AppMatchType,
    match_value: String,
    action: AppAction,
    daily_limit_mins: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct ResolveRequestBody {
    approve: bool,
    override_mins: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct PinBody {
    pin: String,
}

#[derive(Debug, Deserialize)]
struct TailscaleSetupBody {
    #[serde(default = "default_https_port")]
    https_port: u16,
    #[serde(default)]
    disable: bool,
}

#[derive(Debug, Deserialize)]
struct ClaimOwnerBody {
    display_name: Option<String>,
    tailscale_login: Option<String>,
    pin: Option<String>,
    #[serde(default)]
    enable_tailscale: bool,
    #[serde(default = "default_https_port")]
    https_port: u16,
}

#[derive(Debug, Deserialize)]
struct AddRemoteKeyBody {
    label: String,
    public_key: String,
}

#[derive(Debug, Deserialize)]
struct SetChildRemoteBody {
    enabled: bool,
}

#[derive(Debug, Deserialize)]
struct RunMaintJobBody {
    device_id: Option<String>,
    action: MaintAction,
    source: Option<PackageSource>,
    package_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TicketExchangeBody {
    ticket: String,
}

#[derive(Debug, Deserialize)]
struct LanWebBody {
    enabled: bool,
    port: Option<u16>,
}

#[derive(Debug, Deserialize)]
struct FamilyPauseBody {
    minutes: Option<u32>,
    reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FocusModeBody {
    minutes: Option<u32>,
    #[serde(default)]
    pause_budget: bool,
    reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CoGuardianBody {
    login: String,
}

#[derive(Debug, Deserialize)]
struct RewardPresetsBody {
    presets: Vec<RewardPreset>,
}

#[derive(Debug, Deserialize)]
struct HolidayBody {
    enabled: bool,
}

#[derive(Debug, Deserialize)]
struct ApproveUnclaimedBody {
    device_id: String,
    code: String,
    device_name: Option<String>,
    #[serde(default)]
    kids: Vec<String>,
    #[serde(default)]
    prefer_lan: bool,
}

#[derive(Debug, Deserialize)]
struct ChallengeUnclaimedBody {
    device_id: String,
}

fn default_https_port() -> u16 {
    8443
}

#[derive(Debug, Serialize)]
struct OverviewChild {
    status: vesper_common::protocol::ChildStatus,
    schedules: Vec<DaySchedule>,
    app_rules: Vec<vesper_common::protocol::AppRule>,
    web_policy: WebFilterPolicy,
}

async fn route_api(
    req: &HttpRequest,
    state: &DaemonState,
    admin: &PeerIdentity,
    actor: &str,
    auth_mode: &str,
) -> (u16, Value) {
    let segs: Vec<&str> = req
        .path
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();

    match (req.method.as_str(), segs.as_slice()) {
        ("GET", ["api", "overview"]) => {
            let children_status = match state.handle_request(admin, Request::GetStatus { username: None }) {
                Response::Ok {
                    data: ResponseData::Status { children, .. },
                } => children,
                other => return response_to_http(other),
            };
            let mut enriched = Vec::with_capacity(children_status.len());
            for st in children_status {
                let schedules = match state.handle_request(
                    admin,
                    Request::GetSchedule {
                        username: st.child.username.clone(),
                    },
                ) {
                    Response::Ok {
                        data: ResponseData::Schedules { schedules, .. },
                    } => schedules,
                    _ => Vec::new(),
                };
                let app_rules = match state.handle_request(
                    admin,
                    Request::ListAppRules {
                        username: st.child.username.clone(),
                    },
                ) {
                    Response::Ok {
                        data: ResponseData::AppRules { rules, .. },
                    } => rules,
                    _ => Vec::new(),
                };
                let web_policy = match state.handle_request(
                    admin,
                    Request::GetWebPolicy {
                        username: st.child.username.clone(),
                    },
                ) {
                    Response::Ok {
                        data: ResponseData::WebPolicy { policy, .. },
                    } => policy,
                    _ => WebFilterPolicy::default(),
                };
                enriched.push(OverviewChild {
                    status: st,
                    schedules,
                    app_rules,
                    web_policy,
                });
            }
            let requests = match state.handle_request(
                admin,
                Request::ListRequests {
                    include_resolved: false,
                },
            ) {
                Response::Ok {
                    data: ResponseData::Requests { requests },
                } => requests,
                _ => Vec::new(),
            };
            let audit = match state.handle_request(admin, Request::GetAudit { limit: 25 }) {
                Response::Ok {
                    data: ResponseData::Audit { entries },
                } => entries,
                _ => Vec::new(),
            };
            let notifications = state.get_notification_config();
            let mut sync_info = match state.handle_request(admin, Request::SyncStatus) {
                Response::Ok {
                    data:
                        ResponseData::SyncStatus {
                            role,
                            device_id,
                            device_name,
                            hub_url,
                            devices,
                        },
                } => json!({
                    "role": role,
                    "device_id": device_id,
                    "device_name": device_name,
                    "hub_url": hub_url,
                    "devices": devices,
                }),
                _ => json!({ "role": "standalone", "devices": [] }),
            };
            if let Some(obj) = sync_info.as_object_mut() {
                obj.insert(
                    "unclaimed".to_string(),
                    json!(state.list_unclaimed_devices()),
                );
            }
            let setup_info = state.build_setup_status();
            let remote_info = state.build_remote_status();
            let maint_info = state.build_maint_overview();
            let theme_info = state.get_theme();
            (
                200,
                json!({
                    "actor": actor,
                    "auth_mode": auth_mode,
                    "version": env!("CARGO_PKG_VERSION"),
                    "children": enriched,
                    "pending_requests": requests,
                    "audit": audit,
                    "notifications": notifications,
                    "sync": sync_info,
                    "setup": setup_info,
                    "remote": remote_info,
                    "maint": maint_info,
                    "theme": theme_info,
                }),
            )
        }

        ("POST", ["api", "kids"]) => {
            let body: AddChildBody = match parse_json_body(&req.body) {
                Ok(b) => b,
                Err(e) => return (400, json!({ "error": e })),
            };
            response_to_http(state.handle_request(
                admin,
                Request::AddChild {
                    username: body.username,
                    uid: body.uid,
                    display_name: body.display_name,
                },
            ))
        }

        ("DELETE", ["api", "kids", username]) => response_to_http(state.handle_request(
            admin,
            Request::RemoveChild {
                username: (*username).to_string(),
            },
        )),

        ("POST", ["api", "kids", username, "grant"]) => {
            let body: GrantBody = match parse_json_body(&req.body) {
                Ok(b) => b,
                Err(e) => return (400, json!({ "error": e })),
            };
            response_to_http(state.handle_request(
                admin,
                Request::GrantTime {
                    username: (*username).to_string(),
                    kind: body.kind.unwrap_or(GrantKind::ScreenTime),
                    minutes: body.minutes,
                    target: body.target,
                    reason: body.reason,
                },
            ))
        }

        ("POST", ["api", "kids", username, "lock"]) => {
            let body: LockBody = if req.body.is_empty() {
                LockBody { minutes: None }
            } else {
                match parse_json_body(&req.body) {
                    Ok(b) => b,
                    Err(e) => return (400, json!({ "error": e })),
                }
            };
            response_to_http(state.handle_request(
                admin,
                Request::LockChild {
                    username: (*username).to_string(),
                    minutes: body.minutes,
                },
            ))
        }

        ("POST", ["api", "kids", username, "unlock"]) => response_to_http(state.handle_request(
            admin,
            Request::UnlockChild {
                username: (*username).to_string(),
            },
        )),

        ("PUT", ["api", "kids", username, "schedule"]) => {
            let body: ScheduleBody = match parse_json_body(&req.body) {
                Ok(b) => b,
                Err(e) => return (400, json!({ "error": e })),
            };
            response_to_http(state.handle_request(
                admin,
                Request::SetSchedule {
                    username: (*username).to_string(),
                    schedules: body.schedules,
                },
            ))
        }

        ("POST", ["api", "kids", username, "apps"]) => {
            let body: AddAppRuleBody = match parse_json_body(&req.body) {
                Ok(b) => b,
                Err(e) => return (400, json!({ "error": e })),
            };
            response_to_http(state.handle_request(
                admin,
                Request::AddAppRule {
                    username: (*username).to_string(),
                    label: body.label,
                    match_type: body.match_type,
                    match_value: body.match_value,
                    action: body.action,
                    daily_limit_mins: body.daily_limit_mins,
                },
            ))
        }

        ("DELETE", ["api", "apps", rule_id]) => response_to_http(state.handle_request(
            admin,
            Request::RemoveAppRule {
                rule_id: (*rule_id).to_string(),
            },
        )),

        ("GET", ["api", "kids", username, "web-filter"]) => response_to_http(state.handle_request(
            admin,
            Request::GetWebPolicy {
                username: (*username).to_string(),
            },
        )),

        ("PUT", ["api", "kids", username, "web-filter"]) => {
            let policy: WebFilterPolicy = match parse_json_body(&req.body) {
                Ok(p) => p,
                Err(e) => return (400, json!({ "error": e })),
            };
            response_to_http(state.handle_request(
                admin,
                Request::SetWebPolicy {
                    username: (*username).to_string(),
                    policy,
                },
            ))
        }

        ("GET", ["api", "kids", username, "report"]) => {
            let days = req
                .query
                .get("days")
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(7);
            let screen = match state.handle_request(
                admin,
                Request::GetReport {
                    username: (*username).to_string(),
                    days,
                },
            ) {
                Response::Ok {
                    data: ResponseData::Report(r),
                } => r,
                other => return response_to_http(other),
            };
            let apps = match state.handle_request(
                admin,
                Request::GetAppUsage {
                    username: (*username).to_string(),
                    days,
                },
            ) {
                Response::Ok {
                    data: ResponseData::AppUsage { days, .. },
                } => days,
                _ => Vec::new(),
            };
            (200, json!({ "report": screen, "app_usage": apps }))
        }

        ("POST", ["api", "requests", req_id, "resolve"]) => {
            let body: ResolveRequestBody = match parse_json_body(&req.body) {
                Ok(b) => b,
                Err(e) => return (400, json!({ "error": e })),
            };
            response_to_http(state.handle_request(
                admin,
                Request::ResolveRequest {
                    request_id: (*req_id).to_string(),
                    approve: body.approve,
                    override_mins: body.override_mins,
                },
            ))
        }

        ("POST", ["api", "settings", "pin"]) => {
            let body: PinBody = match parse_json_body(&req.body) {
                Ok(b) => b,
                Err(e) => return (400, json!({ "error": e })),
            };
            response_to_http(state.handle_request(admin, Request::SetParentPin { pin: body.pin }))
        }

        ("GET", ["api", "settings", "notifications"]) => {
            (200, json!(state.get_notification_config()))
        }

        ("PUT", ["api", "settings", "notifications"]) => {
            let cfg: NotificationConfig = match parse_json_body(&req.body) {
                Ok(c) => c,
                Err(e) => return (400, json!({ "error": e })),
            };
            match state.set_notification_config(&cfg, &admin.username) {
                Ok(()) => (200, json!({ "ok": true, "notifications": cfg })),
                Err(e) => (400, json!({ "error": e })),
            }
        }

        ("POST", ["api", "settings", "notifications", "test"]) => {
            let cfg = state.get_notification_config();
            match dispatch_test_notification(&cfg).await {
                Ok(()) => (200, json!({ "ok": true })),
                Err(e) => (400, json!({ "error": e })),
            }
        }

        ("POST", ["api", "settings", "notifications", "digest"]) => {
            match dispatch_weekly_digest(state).await {
                Ok(()) => (200, json!({ "ok": true })),
                Err(e) => (400, json!({ "error": e })),
            }
        }

        ("GET", ["api", "setup", "status"]) => (200, json!(state.build_setup_status())),

        ("GET", ["api", "theme"]) => (200, json!(state.get_theme())),

        ("GET", ["api", "apps", "installed"]) => {
            match state.handle_request(admin, Request::DiscoverApps) {
                Response::Ok {
                    data: ResponseData::InstalledApps { apps },
                } => (200, json!({ "apps": apps })),
                other => response_to_http(other),
            }
        }

        ("POST", ["api", "setup", "tailscale"]) => {
            let body: TailscaleSetupBody = if req.body.is_empty() {
                TailscaleSetupBody {
                    https_port: 8443,
                    disable: false,
                }
            } else {
                match parse_json_body(&req.body) {
                    Ok(b) => b,
                    Err(e) => return (400, json!({ "error": e })),
                }
            };
            response_to_http(state.handle_request(
                admin,
                Request::ConfigureTailscale {
                    https_port: body.https_port,
                    disable: body.disable,
                },
            ))
        }

        ("POST", ["api", "setup", "claim-owner"]) => {
            let body: ClaimOwnerBody = if req.body.is_empty() {
                ClaimOwnerBody {
                    display_name: None,
                    tailscale_login: Some(actor.to_string()),
                    pin: None,
                    enable_tailscale: false,
                    https_port: 8443,
                }
            } else {
                match parse_json_body(&req.body) {
                    Ok(b) => b,
                    Err(e) => return (400, json!({ "error": e })),
                }
            };
            response_to_http(state.handle_request(
                admin,
                Request::ClaimOwner {
                    display_name: body.display_name,
                    tailscale_login: body.tailscale_login.or_else(|| Some(actor.to_string())),
                    pin: body.pin,
                    enable_tailscale: body.enable_tailscale,
                    https_port: body.https_port,
                },
            ))
        }

        ("GET", ["api", "remote"]) => (200, json!(state.build_remote_status())),

        ("POST", ["api", "remote", "keys"]) => {
            let body: AddRemoteKeyBody = match parse_json_body(&req.body) {
                Ok(b) => b,
                Err(e) => return (400, json!({ "error": e })),
            };
            response_to_http(state.handle_request(
                admin,
                Request::AddRemoteKey {
                    label: body.label,
                    public_key: body.public_key,
                },
            ))
        }

        ("DELETE", ["api", "remote", "keys", key_id]) => response_to_http(state.handle_request(
            admin,
            Request::RemoveRemoteKey {
                key_id: (*key_id).to_string(),
            },
        )),

        ("POST", ["api", "kids", username, "remote"]) => {
            let body: SetChildRemoteBody = match parse_json_body(&req.body) {
                Ok(b) => b,
                Err(e) => return (400, json!({ "error": e })),
            };
            response_to_http(state.handle_request(
                admin,
                Request::SetChildRemote {
                    username: (*username).to_string(),
                    enabled: body.enabled,
                },
            ))
        }

        ("GET", ["api", "maint"]) => (200, json!(state.build_maint_overview())),

        ("POST", ["api", "maint", "jobs"]) => {
            let body: RunMaintJobBody = match parse_json_body(&req.body) {
                Ok(b) => b,
                Err(e) => return (400, json!({ "error": e })),
            };
            response_to_http(state.handle_request(
                admin,
                Request::RunMaintJob {
                    device_id: body.device_id,
                    action: body.action,
                    source: body.source,
                    package_name: body.package_name,
                },
            ))
        }

        ("GET", ["api", "maint", "jobs", job_id]) => response_to_http(state.handle_request(
            admin,
            Request::GetMaintJobLog {
                job_id: (*job_id).to_string(),
            },
        )),

        ("POST", ["api", "setup", "lan"]) => {
            let body: LanWebBody = match parse_json_body(&req.body) {
                Ok(b) => b,
                Err(e) => return (400, json!({ "error": e })),
            };
            response_to_http(state.handle_request(
                admin,
                Request::SetLanWeb {
                    enabled: body.enabled,
                    port: body.port,
                },
            ))
        }

        ("POST", ["api", "sync", "pairing"]) => {
            response_to_http(state.handle_request(admin, Request::PrepareHubPairing))
        }

        ("POST", ["api", "sync", "rotate-token"]) => {
            response_to_http(state.handle_request(admin, Request::RotateSyncToken))
        }

        ("DELETE", ["api", "sync", "devices", device_id]) => response_to_http(
            state.handle_request(
                admin,
                Request::RemoveSyncDevice {
                    device_id: (*device_id).to_string(),
                },
            ),
        ),

        ("POST", ["api", "family", "pause"]) => {
            let body: FamilyPauseBody = if req.body.is_empty() {
                FamilyPauseBody {
                    minutes: Some(60),
                    reason: None,
                }
            } else {
                match parse_json_body(&req.body) {
                    Ok(b) => b,
                    Err(e) => return (400, json!({ "error": e })),
                }
            };
            response_to_http(state.handle_request(
                admin,
                Request::LockAllChildren {
                    minutes: body.minutes,
                    reason: body.reason,
                },
            ))
        }

        ("POST", ["api", "family", "resume"]) => {
            response_to_http(state.handle_request(admin, Request::UnlockAllChildren))
        }

        ("POST", ["api", "kids", username, "focus"]) => {
            let body: FocusModeBody = match parse_json_body(&req.body) {
                Ok(b) => b,
                Err(e) => return (400, json!({ "error": e })),
            };
            response_to_http(state.handle_request(
                admin,
                Request::SetFocusMode {
                    username: (*username).to_string(),
                    minutes: body.minutes,
                    pause_budget: body.pause_budget,
                    reason: body.reason,
                },
            ))
        }

        ("POST", ["api", "setup", "guardians"]) => {
            let body: CoGuardianBody = match parse_json_body(&req.body) {
                Ok(b) => b,
                Err(e) => return (400, json!({ "error": e })),
            };
            response_to_http(
                state.handle_request(admin, Request::AddCoGuardian { login: body.login }),
            )
        }

        ("DELETE", ["api", "setup", "guardians", login]) => response_to_http(
            state.handle_request(
                admin,
                Request::RemoveCoGuardian {
                    login: url_decode_segment(login),
                },
            ),
        ),

        ("PUT", ["api", "settings", "rewards"]) => {
            let body: RewardPresetsBody = match parse_json_body(&req.body) {
                Ok(b) => b,
                Err(e) => return (400, json!({ "error": e })),
            };
            response_to_http(
                state.handle_request(admin, Request::SetRewardPresets { presets: body.presets }),
            )
        }

        ("POST", ["api", "family", "holiday"]) => {
            let body: HolidayBody = match parse_json_body(&req.body) {
                Ok(b) => b,
                Err(e) => return (400, json!({ "error": e })),
            };
            response_to_http(state.handle_request(
                admin,
                Request::SetHolidayToday {
                    username: None,
                    enabled: body.enabled,
                },
            ))
        }

        ("POST", ["api", "kids", username, "holiday"]) => {
            let body: HolidayBody = match parse_json_body(&req.body) {
                Ok(b) => b,
                Err(e) => return (400, json!({ "error": e })),
            };
            response_to_http(state.handle_request(
                admin,
                Request::SetHolidayToday {
                    username: Some((*username).to_string()),
                    enabled: body.enabled,
                },
            ))
        }

        ("POST", ["api", "backup", "import"]) => {
            let backup: ConfigBackup = match parse_json_body(&req.body) {
                Ok(b) => b,
                Err(e) => return (400, json!({ "error": e })),
            };
            response_to_http(
                state.handle_request(admin, Request::ImportConfig {
                    backup: Box::new(backup),
                }),
            )
        }

        ("GET", ["api", "pair", "unclaimed"]) => response_to_http(
            state.handle_request(admin, Request::ListUnclaimedDevices),
        ),

        ("POST", ["api", "pair", "challenge"]) => {
            let body: ChallengeUnclaimedBody = match parse_json_body(&req.body) {
                Ok(b) => b,
                Err(e) => return (400, json!({ "error": e })),
            };
            response_to_http(state.handle_request(
                admin,
                Request::ChallengeUnclaimedDevice {
                    device_id: body.device_id,
                },
            ))
        }

        ("POST", ["api", "pair", "approve"]) => {
            let body: ApproveUnclaimedBody = match parse_json_body(&req.body) {
                Ok(b) => b,
                Err(e) => return (400, json!({ "error": e })),
            };
            response_to_http(state.handle_request(
                admin,
                Request::ApproveUnclaimedDevice {
                    device_id: body.device_id,
                    code: body.code,
                    device_name: body.device_name,
                    kids: body.kids,
                    prefer_lan: body.prefer_lan,
                },
            ))
        }

        _ => (404, json!({ "error": "not found" })),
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
            let hub_url = ts.serve_url.or_else(|| {
                if web.lan_enabled {
                    web.lan_urls.first().cloned()
                } else {
                    None
                }
            });
            (
                200,
                json!({
                    "vesper_hub": true,
                    "device_name": state.effective_device_name(),
                    "hub_url": hub_url,
                }),
            )
        }
        ("POST", "/api/pair/announce") => {
            if !state.can_accept_spoke_pairing() {
                return (403, json!({ "error": "hub pairing not available on this host" }));
            }
            let body: PairAnnounceBody = match parse_json_body(&req.body) {
                Ok(b) => b,
                Err(e) => return (400, json!({ "error": e })),
            };
            match state.record_unclaimed_announcement(body) {
                Ok(()) => (200, json!({ "ok": true })),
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
        _ => (405, json!({ "error": "method not allowed" })),
    }
}

fn handle_sync_http(req: &HttpRequest, state: &DaemonState) -> (u16, Value) {
    if state.effective_sync_role() != SyncRole::Hub {
        return (
            403,
            json!({ "error": "this vesperd instance is not configured as a sync hub" }),
        );
    }
    let Some(expected) = state.effective_sync_token() else {
        return (
            403,
            json!({ "error": "hub sync token is not configured" }),
        );
    };
    let provided = req
        .headers
        .get("authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .unwrap_or("");
    if !constant_time_eq(provided, &expected) {
        return (403, json!({ "error": "invalid sync bearer token" }));
    }
    let hb: SyncHeartbeatRequest = match parse_json_body(&req.body) {
        Ok(h) => h,
        Err(e) => return (400, json!({ "error": e })),
    };
    match handle_hub_heartbeat(state, hb) {
        Ok(resp) => match serde_json::to_value(resp) {
            Ok(v) => (200, v),
            Err(e) => (500, json!({ "error": e.to_string() })),
        },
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
            && let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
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

fn parse_json_body<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, String> {
    serde_json::from_slice(body).map_err(|e| format!("invalid JSON body: {e}"))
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

async fn read_http_request<R: AsyncBufReadExt + AsyncReadExt + Unpin>(
    reader: &mut R,
) -> Result<Option<HttpRequest>, (u16, String)> {
    let mut header_bytes = 0usize;
    let mut request_line = String::new();
    let n = reader
        .read_line(&mut request_line)
        .await
        .map_err(|e| (400, format!("read error: {e}")))?;
    if n == 0 {
        return Ok(None);
    }
    header_bytes += n;
    if header_bytes > MAX_HTTP_HEADER_BYTES {
        return Err((431, "request headers too large".to_string()));
    }

    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| (400, "missing HTTP method".to_string()))?
        .to_string();
    let raw_target = parts
        .next()
        .ok_or_else(|| (400, "missing HTTP target".to_string()))?;

    let (path, query_str) = match raw_target.split_once('?') {
        Some((p, q)) => (p.to_string(), q),
        None => (raw_target.to_string(), ""),
    };

    let mut query = HashMap::new();
    for pair in query_str.split('&').filter(|s| !s.is_empty()) {
        if let Some((k, v)) = pair.split_once('=') {
            query.insert(k.to_string(), v.to_string());
        }
    }

    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        let read = reader
            .read_line(&mut line)
            .await
            .map_err(|e| (400, format!("header read error: {e}")))?;
        if read == 0 {
            break;
        }
        header_bytes += read;
        if header_bytes > MAX_HTTP_HEADER_BYTES {
            return Err((431, "request headers too large".to_string()));
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_len = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    if content_len > MAX_HTTP_BODY_BYTES {
        return Err((413, "request body exceeds 64 KiB limit".to_string()));
    }

    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader
            .read_exact(&mut body)
            .await
            .map_err(|e| (400, format!("body read error: {e}")))?;
    }

    Ok(Some(HttpRequest {
        method,
        path,
        query,
        headers,
        body,
    }))
}

fn status_reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        _ => "Internal Server Error",
    }
}

async fn write_static_response<W: AsyncWrite + Unpin>(
    writer: &mut W,
    content_type: &str,
    body: &[u8],
    head_only: bool,
) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    );
    writer.write_all(head.as_bytes()).await?;
    if !head_only {
        writer.write_all(body).await?;
    }
    writer.flush().await
}

async fn write_json_response<W: AsyncWrite + Unpin>(
    writer: &mut W,
    status: u16,
    value: &Value,
    set_cookie: Option<&str>,
) -> std::io::Result<()> {
    let body = serde_json::to_vec(value)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let cookie_hdr = set_cookie
        .map(|c| format!("Set-Cookie: {c}\r\n"))
        .unwrap_or_default();
    let head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n{cookie_hdr}Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        status_reason(status),
        body.len()
    );
    writer.write_all(head.as_bytes()).await?;
    writer.write_all(&body).await?;
    writer.flush().await
}
