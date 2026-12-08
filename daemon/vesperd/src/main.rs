mod apps;
mod maint;
mod notify;
mod pair;
mod remote;
mod server;
mod sessions;
mod setup;
mod state;
mod sync;
mod theme;
mod web;
mod webfilter;

use chrono::Local;
use clap::{Parser, ValueEnum};
use vesper_common::db::Store;
use vesper_common::protocol::SyncRole;
use vesper_common::{DEFAULT_CTL_SOCKET, DEFAULT_DB_PATH, DEFAULT_WEB_SOCKET};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::signal;
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

use crate::apps::ProcfsProvider;
use crate::maint::spawn_maint_monitor;
use crate::notify::spawn_notification_dispatcher;
use crate::server::{bind_ctl_socket, serve_ctl};
use crate::sessions::LogindProvider;
use crate::state::DaemonState;
use crate::sync::{SyncConfig, hostname, load_sync_token, spawn_spoke_sync_loop};
use crate::web::{WebConfig, bind_web_socket, serve_tcp_web, serve_web};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliSyncRole {
    Standalone,
    Hub,
    Spoke,
}

impl From<CliSyncRole> for SyncRole {
    fn from(v: CliSyncRole) -> Self {
        match v {
            CliSyncRole::Standalone => SyncRole::Standalone,
            CliSyncRole::Hub => SyncRole::Hub,
            CliSyncRole::Spoke => SyncRole::Spoke,
        }
    }
}

#[derive(Debug, Parser)]
#[command(name = "vesperd", about = "Vesper privileged Linux parental-control daemon")]
struct Args {
    /// Path to the control Unix domain socket.
    #[arg(long, default_value = DEFAULT_CTL_SOCKET)]
    socket: PathBuf,

    /// Path to the root-only Parent PWA Unix socket (exposed via `tailscale serve`).
    #[arg(long, default_value = DEFAULT_WEB_SOCKET)]
    web_socket: PathBuf,

    /// Disable the embedded Parent PWA socket and local TCP web server.
    #[arg(long)]
    no_web: bool,

    /// Disable the local loopback/LAN TCP Guardian Console listener (keep Unix socket only).
    #[arg(long)]
    no_local_web: bool,

    /// Comma-separated allowlist of `Tailscale-User-Login` emails permitted to access the Parent PWA.
    #[arg(long, value_delimiter = ',')]
    allowed_parents: Vec<String>,

    /// Allow unauthenticated web requests (for offline local development/testing only).
    #[arg(long)]
    allow_dev_unauth_web: bool,

    /// Path to the SQLite state database.
    #[arg(long, default_value = DEFAULT_DB_PATH)]
    db: PathBuf,

    /// Background tracking & enforcement tick interval in seconds.
    #[arg(long, default_value_t = 5)]
    tick_secs: u64,

    /// Grace window in seconds after showing the lock overlay before calling loginctl lock-session.
    #[arg(long, default_value_t = 15)]
    grace_secs: u64,

    /// Dry-run session locking and app kills (logs instead of enforcing).
    #[arg(long)]
    dry_run: bool,

    /// Multi-machine Tailnet sync role (`standalone`, `hub`, or `spoke`).
    #[arg(long, value_enum, default_value_t = CliSyncRole::Standalone)]
    sync_role: CliSyncRole,

    /// Friendly name for this machine in multi-machine sync.
    #[arg(long)]
    device_name: Option<String>,

    /// Hub Tailscale Serve URL (required when `--sync-role spoke`, e.g. `https://hub.tailnet.ts.net:8443`).
    #[arg(long)]
    sync_hub_url: Option<String>,

    /// Path to a 0600 file containing the shared sync Bearer token (min 16 chars).
    #[arg(long)]
    sync_token_file: Option<PathBuf>,

    /// Spoke heartbeat interval in seconds.
    #[arg(long, default_value_t = 30)]
    sync_interval_secs: u64,
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let args = Args::parse();
    let store = match Store::open(&args.db) {
        Ok(s) => s,
        Err(e) => {
            error!(db = %args.db.display(), "failed to open state database: {e}");
            std::process::exit(1);
        }
    };

    let max_tick_secs = args.tick_secs.saturating_mul(3).max(15);
    let mut daemon_state = DaemonState::new(store, args.grace_secs, max_tick_secs);
    daemon_state.dry_run = args.dry_run;
    daemon_state.web_socket_path = args.web_socket.clone();
    let sync_token = match args.sync_token_file {
        Some(ref path) => match load_sync_token(path) {
            Ok(t) => Some(t),
            Err(e) => {
                error!("{e}");
                std::process::exit(1);
            }
        },
        None => None,
    };
    let host = hostname();
    daemon_state.sync = SyncConfig {
        role: args.sync_role.into(),
        device_id: host.clone(),
        device_name: args.device_name.unwrap_or(host),
        hub_url: args.sync_hub_url,
        sync_token,
        interval_secs: args.sync_interval_secs,
    };
    let state = Arc::new(daemon_state);
    state.sync_web_policies();
    spawn_spoke_sync_loop(Arc::clone(&state));
    let listener = match bind_ctl_socket(&args.socket).await {
        Ok(l) => l,
        Err(e) => {
            error!(socket = %args.socket.display(), "failed to bind control socket: {e}");
            std::process::exit(1);
        }
    };

    let tracker_state = Arc::clone(&state);
    let provider = LogindProvider {
        dry_run: args.dry_run,
    };
    let proc_provider = ProcfsProvider {
        dry_run: args.dry_run,
    };
    let tick_interval = Duration::from_secs(args.tick_secs.max(1));
    tokio::spawn(async move {
        let mut last_tick = Instant::now();
        let mut interval = tokio::time::interval(tick_interval);
        loop {
            interval.tick().await;
            let now = Instant::now();
            let elapsed = now.saturating_duration_since(last_tick);
            last_tick = now;
            tracker_state.tick(&provider, &proc_provider, elapsed, Local::now());
        }
    });

    spawn_notification_dispatcher(Arc::clone(&state));
    state.sync_remote_authorized_keys();
    spawn_maint_monitor(Arc::clone(&state));
    if !args.no_web {
        pair::spawn_hub_udp_responder(Arc::clone(&state));
        pair::spawn_unclaimed_pairing_loop(Arc::clone(&state));
    }

    // Poll Omarchy active theme every 2s so theme switches propagate live over SSE.
    let theme_state = Arc::clone(&state);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(2));
        loop {
            interval.tick().await;
            theme_state.refresh_theme_if_changed();
        }
    });

    let (web_handle, tcp_web_handle) = if !args.no_web {
        let web_listener = match bind_web_socket(&args.web_socket).await {
            Ok(l) => l,
            Err(e) => {
                error!(socket = %args.web_socket.display(), "failed to bind web socket: {e}");
                std::process::exit(1);
            }
        };
        let web_cfg = Arc::new(WebConfig {
            allowed_parents: args
                .allowed_parents
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            allow_dev_unauth: args.allow_dev_unauth_web,
        });
        let web_state = Arc::clone(&state);
        let unix_h = tokio::spawn(async move {
            serve_web(web_listener, web_state, Arc::clone(&web_cfg)).await;
        });
        let tcp_h = if !args.no_local_web {
            let tcp_state = Arc::clone(&state);
            let tcp_cfg = Arc::new(WebConfig {
                allowed_parents: Vec::new(),
                allow_dev_unauth: args.allow_dev_unauth_web,
            });
            Some(tokio::spawn(async move {
                serve_tcp_web(tcp_state, tcp_cfg).await;
            }))
        } else {
            None
        };
        (Some(unix_h), tcp_h)
    } else {
        (None, None)
    };

    info!(
        version = env!("CARGO_PKG_VERSION"),
        db = %args.db.display(),
        socket = %args.socket.display(),
        web_socket = if args.no_web { "disabled".to_string() } else { args.web_socket.display().to_string() },
        "vesperd started"
    );

    let server_state = Arc::clone(&state);
    tokio::select! {
        _ = serve_ctl(listener, server_state) => {}
        _ = shutdown_signal() => {
            info!("shutdown signal received; cleaning up sockets");
        }
    }

    if let Some(h) = web_handle {
        h.abort();
    }
    if let Some(h) = tcp_web_handle {
        h.abort();
    }
    let _ = std::fs::remove_file(&args.socket);
    if !args.no_web {
        let _ = std::fs::remove_file(&args.web_socket);
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) = signal::unix::signal(signal::unix::SignalKind::terminate()) {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::{ProcessProvider, RunningApp};
    use crate::sessions::{SessionInfo, SessionProvider};
    use chrono::{FixedOffset, TimeZone};
    use vesper_common::auth::PeerIdentity;
    use vesper_common::protocol::{
        ALL_DAYS_MASK, AppAction, AppMatchType, DaySchedule, ErrorCode, Event, GrantKind, Request,
        RequestKind, Response, ResponseData,
    };
    use std::sync::Mutex;
    use tempfile::tempdir;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixStream;

    struct FakeProcessProvider {
        apps: Mutex<Vec<RunningApp>>,
        signals: Mutex<Vec<(u32, bool)>>,
    }

    impl FakeProcessProvider {
        fn new(apps: Vec<RunningApp>) -> Self {
            Self {
                apps: Mutex::new(apps),
                signals: Mutex::new(Vec::new()),
            }
        }
    }

    impl ProcessProvider for FakeProcessProvider {
        fn list_user_apps(&self, uids: &[u32]) -> Vec<RunningApp> {
            self.apps
                .lock()
                .unwrap()
                .iter()
                .filter(|a| uids.contains(&a.uid))
                .cloned()
                .collect()
        }

        fn terminate_pid(&self, pid: u32, force: bool) -> Result<(), String> {
            self.signals.lock().unwrap().push((pid, force));
            Ok(())
        }
    }

    struct FakeProvider {
        sessions: Mutex<Vec<SessionInfo>>,
        locked_ids: Mutex<Vec<String>>,
    }

    impl FakeProvider {
        fn new(sessions: Vec<SessionInfo>) -> Self {
            Self {
                sessions: Mutex::new(sessions),
                locked_ids: Mutex::new(Vec::new()),
            }
        }
    }

    impl SessionProvider for FakeProvider {
        fn list_sessions(&self) -> Vec<SessionInfo> {
            self.sessions.lock().unwrap().clone()
        }

        fn lock_session(&self, session_id: &str) -> Result<(), String> {
            self.locked_ids.lock().unwrap().push(session_id.to_string());
            if let Some(s) = self
                .sessions
                .lock()
                .unwrap()
                .iter_mut()
                .find(|s| s.id == session_id)
            {
                s.locked = true;
            }
            Ok(())
        }
    }

    #[test]
    fn negative_auth_pin_escalation_and_enforcement_flow() {
        let store = Store::open_in_memory().unwrap();
        let state = DaemonState::new(store, 0, 30);
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        let kid = PeerIdentity::synthetic(1001, "leo", false);

        // 1. Kid cannot enroll users or set PIN.
        assert!(matches!(
            state.handle_request(
                &kid,
                Request::SetParentPin {
                    pin: "1234".to_string()
                }
            ),
            Response::Error {
                code: ErrorCode::Forbidden,
                ..
            }
        ));

        // 2. Admin enrolls kid, sets PIN, sets tight 1-minute daily schedule.
        assert!(matches!(
            state.handle_request(
                &admin,
                Request::AddChild {
                    username: "leo".to_string(),
                    uid: Some(1001),
                    display_name: Some("Leo".to_string()),
                }
            ),
            Response::Ok {
                data: ResponseData::Child(_)
            }
        ));
        assert!(matches!(
            state.handle_request(
                &admin,
                Request::SetParentPin {
                    pin: "8642".to_string()
                }
            ),
            Response::Ok {
                data: ResponseData::PinUpdated
            }
        ));
        assert!(matches!(
            state.handle_request(
                &admin,
                Request::SetSchedule {
                    username: "leo".to_string(),
                    schedules: vec![DaySchedule {
                        day_mask: ALL_DAYS_MASK,
                        daily_limit_mins: Some(1),
                        allowed_windows: vec![],
                    }],
                }
            ),
            Response::Ok { .. }
        ));

        // 3. Kid submits a time request, cannot approve it themselves!
        let req_id = match state.handle_request(
            &kid,
            Request::SubmitRequest {
                kind: RequestKind::MoreTime,
                target: None,
                requested_mins: 15,
                note: Some("One more round".to_string()),
            },
        ) {
            Response::Ok {
                data: ResponseData::Request(r),
            } => r.id,
            other => panic!("unexpected: {other:?}"),
        };
        assert!(matches!(
            state.handle_request(
                &kid,
                Request::ResolveRequest {
                    request_id: req_id.clone(),
                    approve: true,
                    override_mins: None,
                }
            ),
            Response::Error {
                code: ErrorCode::Forbidden,
                ..
            }
        ));

        // 4. Three failed PIN attempts trigger rate limit + SecurityAlert.
        let mut rx = state.subscribe();
        for _ in 0..3 {
            assert!(matches!(
                state.handle_request(
                    &kid,
                    Request::VerifyPinUnlock {
                        pin: "0000".to_string(),
                        grant_mins: 30,
                        username: None,
                    }
                ),
                Response::Error {
                    code: ErrorCode::InvalidPin,
                    ..
                }
            ));
        }
        let alert = rx.try_recv().expect("expected SecurityAlert event");
        assert!(matches!(alert, Event::SecurityAlert { .. }));

        // 4th attempt is immediately rate-limited before verification.
        assert!(matches!(
            state.handle_request(
                &kid,
                Request::VerifyPinUnlock {
                    pin: "8642".to_string(),
                    grant_mins: 30,
                    username: None,
                }
            ),
            Response::Error {
                code: ErrorCode::RateLimited,
                ..
            }
        ));

        // 5. Simulate active ticks exhausting the 1-minute budget -> locks session!
        let provider = FakeProvider::new(vec![SessionInfo {
            id: "sess-1".to_string(),
            uid: 1001,
            username: "leo".to_string(),
            active: true,
            locked: false,
            idle: false,
        }]);
        let proc_provider = FakeProcessProvider::new(vec![]);
        let tz = FixedOffset::west_opt(7 * 3600).unwrap();
        let now = tz.with_ymd_and_hms(2026, 12, 3, 15, 0, 0).unwrap();

        // 30s active -> still allowed, 30s left (OneMin warning)
        state.tick(&provider, &proc_provider, Duration::from_secs(30), now);
        assert!(provider.locked_ids.lock().unwrap().is_empty());

        // 30s more active -> 60s total -> budget reached -> locked!
        state.tick(&provider, &proc_provider, Duration::from_secs(30), now);
        assert_eq!(provider.locked_ids.lock().unwrap().as_slice(), &["sess-1"]);

        // 6. Admin grants +30m -> check_login now allows login!
        assert!(matches!(
            state.handle_request(
                &admin,
                Request::GrantTime {
                    username: "leo".to_string(),
                    kind: GrantKind::ScreenTime,
                    minutes: 30,
                    target: None,
                    reason: Some("Chores done".to_string()),
                }
            ),
            Response::Ok { .. }
        ));
        match state.handle_request(
            &admin,
            Request::CheckLogin {
                username: "leo".to_string(),
            },
        ) {
            Response::Ok {
                data: ResponseData::Login(d),
            } => {
                assert!(d.managed);
                assert!(d.allowed);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[tokio::test]
    async fn unix_socket_roundtrip_ping() {
        let dir = tempdir().unwrap();
        let sock = dir.path().join("ctl.sock");
        let store = Store::open_in_memory().unwrap();
        let state = Arc::new(DaemonState::new(store, 15, 30));
        let listener = bind_ctl_socket(&sock).await.unwrap();
        let server_task = tokio::spawn(serve_ctl(listener, state));

        let mut stream = UnixStream::connect(&sock).await.unwrap();
        let line = serde_json::to_string(&Request::Ping).unwrap() + "\n";
        stream.write_all(line.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();

        let mut reader = BufReader::new(stream);
        let mut resp_line = String::new();
        reader.read_line(&mut resp_line).await.unwrap();
        let resp: Response = serde_json::from_str(&resp_line).unwrap();
        assert!(matches!(
            resp,
            Response::Ok {
                data: ResponseData::Pong { .. }
            }
        ));

        server_task.abort();
    }

    #[test]
    fn steam_game_dedup_limit_termination_and_unlock_grant() {
        let store = Store::open_in_memory().unwrap();
        let mut state = DaemonState::new(store, 15, 30);
        state.app_kill_grace_secs = 0; // Immediate SIGKILL on second tick for fast deterministic test.

        let admin = PeerIdentity::synthetic(1000, "parent", true);
        let kid = PeerIdentity::synthetic(1001, "alex", false);

        state.handle_request(
            &admin,
            Request::AddChild {
                username: "alex".to_string(),
                uid: Some(1001),
                display_name: Some("Alex".to_string()),
            },
        );
        state.handle_request(
            &admin,
            Request::SetSchedule {
                username: "alex".to_string(),
                schedules: vec![DaySchedule {
                    day_mask: ALL_DAYS_MASK,
                    daily_limit_mins: Some(240),
                    allowed_windows: vec![],
                }],
            },
        );

        // Kid cannot add app rules (fails closed).
        assert!(matches!(
            state.handle_request(
                &kid,
                Request::AddAppRule {
                    username: "alex".to_string(),
                    label: "Game".to_string(),
                    match_type: AppMatchType::SteamAppId,
                    match_value: "1091500".to_string(),
                    action: AppAction::Allow,
                    daily_limit_mins: None,
                }
            ),
            Response::Error {
                code: ErrorCode::Forbidden,
                ..
            }
        ));

        // Admin limits Steam game 1091500 to 1 minute/day.
        assert!(matches!(
            state.handle_request(
                &admin,
                Request::AddAppRule {
                    username: "alex".to_string(),
                    label: "Space Adventure".to_string(),
                    match_type: AppMatchType::SteamAppId,
                    match_value: "1091500".to_string(),
                    action: AppAction::Limit,
                    daily_limit_mins: Some(1),
                }
            ),
            Response::Ok {
                data: ResponseData::AppRule(_)
            }
        ));

        let sess = FakeProvider::new(vec![SessionInfo {
            id: "s1".to_string(),
            uid: 1001,
            username: "alex".to_string(),
            active: true,
            locked: false,
            idle: false,
        }]);
        // Two PIDs for the same Steam game should only count 1x elapsed time!
        let procs = FakeProcessProvider::new(vec![
            RunningApp::from_metadata(
                5001,
                1001,
                "wine64-preloader".to_string(),
                "wine64-preloader".to_string(),
                None,
                Some("1091500".to_string()),
                None,
            ),
            RunningApp::from_metadata(
                5002,
                1001,
                "game-worker".to_string(),
                "game-worker".to_string(),
                None,
                Some("1091500".to_string()),
                None,
            ),
        ]);

        let tz = FixedOffset::west_opt(7 * 3600).unwrap();
        let now = tz.with_ymd_and_hms(2026, 12, 3, 15, 0, 0).unwrap();

        // Tick 1 (30s): both PIDs deduplicate -> 30s used (< 60s), no termination yet.
        state.tick(&sess, &procs, Duration::from_secs(30), now);
        assert!(procs.signals.lock().unwrap().is_empty());

        // Tick 2 (30s): 60s total -> limit reached -> SIGTERM sent to both PIDs!
        let mut rx = state.subscribe();
        state.tick(&sess, &procs, Duration::from_secs(30), now);
        let sigs = procs.signals.lock().unwrap().clone();
        assert_eq!(sigs.len(), 2);
        assert!(sigs.iter().all(|(_, force)| !force));
        let mut saw_blocked = false;
        while let Ok(evt) = rx.try_recv() {
            if matches!(evt, Event::AppBlocked { ref app_key, .. } if app_key == "steam:1091500") {
                saw_blocked = true;
            }
        }
        assert!(saw_blocked, "expected AppBlocked event");

        // Tick 3: PIDs still alive after grace -> SIGKILL sent!
        state.tick(&sess, &procs, Duration::from_secs(5), now);
        let sigs2 = procs.signals.lock().unwrap().clone();
        assert_eq!(sigs2.iter().filter(|(_, force)| *force).count(), 2);

        // Parent grants +30m app_unlock -> no further kills on tick 4!
        procs.signals.lock().unwrap().clear();
        state.handle_request(
            &admin,
            Request::GrantTime {
                username: "alex".to_string(),
                kind: GrantKind::AppUnlock,
                minutes: 30,
                target: Some("steam:1091500".to_string()),
                reason: Some("Extra game time".to_string()),
            },
        );
        state.tick(&sess, &procs, Duration::from_secs(5), now);
        assert!(procs.signals.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn web_unix_socket_enforces_tailscale_identity_and_serves_pwa() {
        let dir = tempdir().unwrap();
        let web_sock = dir.path().join("web.sock");
        let store = Store::open_in_memory().unwrap();
        let state = Arc::new(DaemonState::new(store, 15, 30));
        let cfg = Arc::new(WebConfig {
            allowed_parents: vec!["parent@example.com".to_string()],
            allow_dev_unauth: false,
        });

        let listener = bind_web_socket(&web_sock).await.unwrap();
        let task = tokio::spawn(serve_web(listener, Arc::clone(&state), cfg));

        async fn raw_http(sock: &std::path::Path, req: &str) -> String {
            let mut stream = UnixStream::connect(sock).await.unwrap();
            stream.write_all(req.as_bytes()).await.unwrap();
            stream.flush().await.unwrap();
            let mut out = String::new();
            tokio::io::AsyncReadExt::read_to_string(&mut stream, &mut out)
                .await
                .unwrap();
            out
        }

        // 1. Missing Tailscale header -> 403 Forbidden
        let r1 = raw_http(&web_sock, "GET /api/overview HTTP/1.1\r\nHost: local\r\n\r\n").await;
        assert!(r1.starts_with("HTTP/1.1 403"), "got: {r1}");

        // 2. Wrong Tailscale user -> 403 Forbidden
        let r2 = raw_http(
            &web_sock,
            "GET /api/overview HTTP/1.1\r\nHost: local\r\nTailscale-User-Login: kid@example.com\r\n\r\n",
        )
        .await;
        assert!(r2.starts_with("HTTP/1.1 403"), "got: {r2}");

        // 3. Allowed Tailscale parent -> 200 OK on PWA HTML and API overview
        let r3 = raw_http(
            &web_sock,
            "GET / HTTP/1.1\r\nHost: local\r\nTailscale-User-Login: parent@example.com\r\n\r\n",
        )
        .await;
        assert!(r3.starts_with("HTTP/1.1 200 OK"), "got: {r3}");
        assert!(r3.contains("<title>Vesper</title>"));

        let body = r#"{"username":"sam","uid":2005,"display_name":"Sam"}"#;
        let post_req = format!(
            "POST /api/kids HTTP/1.1\r\nHost: local\r\nTailscale-User-Login: parent@example.com\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let r4 = raw_http(&web_sock, &post_req).await;
        assert!(r4.starts_with("HTTP/1.1 200 OK"), "got: {r4}");
        assert!(r4.contains("\"username\":\"sam\""));

        task.abort();
    }

    #[test]
    fn owner_onboarding_guards_ownership_and_prevents_self_enrollment() {
        let store = Store::open_in_memory().unwrap();
        let state = DaemonState::new(store, 15, 30);
        let admin1 = PeerIdentity::synthetic(1000, "guardian", true);
        let admin2 = PeerIdentity::synthetic(1005, "otheradmin", true);
        let kid = PeerIdentity::synthetic(1001, "alex", false);

        // Kid cannot claim ownership.
        assert!(matches!(
            state.handle_request(
                &kid,
                Request::ClaimOwner {
                    display_name: None,
                    tailscale_login: None,
                    pin: None,
                    enable_tailscale: false,
                    https_port: 8443,
                }
            ),
            Response::Error {
                code: ErrorCode::Forbidden,
                ..
            }
        ));

        // First admin claims ownership + sets PIN in one step.
        match state.handle_request(
            &admin1,
            Request::ClaimOwner {
                display_name: Some("Primary Guardian".to_string()),
                tailscale_login: Some("guardian@example.com".to_string()),
                pin: Some("4829".to_string()),
                enable_tailscale: false,
                https_port: 8443,
            },
        ) {
            Response::Ok {
                data: ResponseData::SetupStatus(st),
            } => {
                assert!(st.pin_configured);
                let o = st.owner.expect("owner set");
                assert_eq!(o.username, "guardian");
                assert_eq!(o.display_name, "Primary Guardian");
                assert_eq!(o.tailscale_login.as_deref(), Some("guardian@example.com"));
            }
            other => panic!("unexpected: {other:?}"),
        }

        // Cannot enroll the household owner as a child account.
        assert!(matches!(
            state.handle_request(
                &admin1,
                Request::AddChild {
                    username: "guardian".to_string(),
                    uid: Some(1000),
                    display_name: None,
                }
            ),
            Response::Error {
                code: ErrorCode::BadRequest,
                ..
            }
        ));

        // Another admin cannot hijack ownership.
        assert!(matches!(
            state.handle_request(
                &admin2,
                Request::ClaimOwner {
                    display_name: Some("Hijacker".to_string()),
                    tailscale_login: None,
                    pin: None,
                    enable_tailscale: false,
                    https_port: 8443,
                }
            ),
            Response::Error {
                code: ErrorCode::Forbidden,
                ..
            }
        ));
    }

    #[test]
    fn remote_gliff_key_sync_and_session_lifecycle() {
        let tmp = tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let mut state = DaemonState::new(store, 15, 30);
        state.remote_keys_dir = tmp.path().to_path_buf();

        let admin = PeerIdentity::synthetic(1000, "guardian", true);
        let kid = PeerIdentity::synthetic(1001, "alex", false);
        let dummy_key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockTestKeyForVesperUnitTests0000000000001 dad@example";

        assert!(matches!(
            state.handle_request(
                &admin,
                Request::AddChild {
                    username: "alex".to_string(),
                    uid: Some(1001),
                    display_name: Some("Alex".to_string()),
                }
            ),
            Response::Ok { .. }
        ));

        // Child cannot register guardian SSH keys or enable remote access.
        assert!(matches!(
            state.handle_request(
                &kid,
                Request::AddRemoteKey {
                    label: "Dad".to_string(),
                    public_key: dummy_key.to_string(),
                }
            ),
            Response::Error {
                code: ErrorCode::Forbidden,
                ..
            }
        ));
        assert!(matches!(
            state.handle_request(
                &kid,
                Request::SetChildRemote {
                    username: "alex".to_string(),
                    enabled: true,
                }
            ),
            Response::Error {
                code: ErrorCode::Forbidden,
                ..
            }
        ));

        // Admin registers a guardian SSH key.
        let key_id = match state.handle_request(
            &admin,
            Request::AddRemoteKey {
                label: "Dad".to_string(),
                public_key: dummy_key.to_string(),
            },
        ) {
            Response::Ok {
                data: ResponseData::RemoteKey(k),
            } => {
                assert_eq!(k.label, "Dad");
                k.id
            }
            other => panic!("unexpected add key response: {other:?}"),
        };

        // Before enabling remote for alex, no authorized_keys file is written and session start is denied.
        let alex_key_file = tmp.path().join("alex");
        assert!(!alex_key_file.exists());
        assert!(matches!(
            state.handle_request(
                &kid,
                Request::RemoteSessionStart {
                    guardian_name: "Dad".to_string(),
                    peer: Some("100.64.0.10".to_string()),
                }
            ),
            Response::Error {
                code: ErrorCode::Forbidden,
                ..
            }
        ));

        // Enabling remote writes the forced-command authorized_keys file for alex.
        assert!(matches!(
            state.handle_request(
                &admin,
                Request::SetChildRemote {
                    username: "alex".to_string(),
                    enabled: true,
                }
            ),
            Response::Ok {
                data: ResponseData::RemoteChildUpdated { enabled: true, .. }
            }
        ));
        let rendered = std::fs::read_to_string(&alex_key_file).expect("authorized_keys written");
        assert!(rendered.contains("restrict,command=\"/usr/bin/vesper-remote-gliff --label 'Dad'\""));
        assert!(rendered.contains("AAAAC3NzaC1lZDI1NTE5AAAAIMockTestKeyForVesperUnitTests0000000000001"));

        let mut events = state.subscribe();

        // Forced-command helper running as alex starts a session.
        assert!(matches!(
            state.handle_request(
                &kid,
                Request::RemoteSessionStart {
                    guardian_name: "Dad".to_string(),
                    peer: Some("100.64.0.10".to_string()),
                }
            ),
            Response::Ok {
                data: ResponseData::RemoteSessionRecorded { active: true, .. }
            }
        ));
        match events.try_recv().expect("start event") {
            Event::RemoteSessionChanged {
                child_uid,
                username,
                active,
                guardian_name,
                peer,
            } => {
                assert_eq!(child_uid, 1001);
                assert_eq!(username, "alex");
                assert!(active);
                assert_eq!(guardian_name, "Dad");
                assert_eq!(peer.as_deref(), Some("100.64.0.10"));
            }
            other => panic!("unexpected event: {other:?}"),
        }

        // GetStatus exposes remote_enabled + active_remote_session to the child's bar widget.
        match state.handle_request(&kid, Request::GetStatus { username: None }) {
            Response::Ok {
                data: ResponseData::Status { children, .. },
            } => {
                assert_eq!(children.len(), 1);
                let cs = &children[0];
                assert!(cs.remote_enabled);
                let active = cs.active_remote_session.as_ref().expect("active session");
                assert_eq!(active.guardian_name, "Dad");
            }
            other => panic!("unexpected status: {other:?}"),
        }

        // Ending the session clears active state and emits active=false.
        assert!(matches!(
            state.handle_request(
                &kid,
                Request::RemoteSessionEnd {
                    guardian_name: "Dad".to_string(),
                    peer: Some("100.64.0.10".to_string()),
                }
            ),
            Response::Ok {
                data: ResponseData::RemoteSessionRecorded { active: false, .. }
            }
        ));
        match events.try_recv().expect("end event") {
            Event::RemoteSessionChanged { active, .. } => assert!(!active),
            other => panic!("unexpected end event: {other:?}"),
        }

        // Disabling remote removes alex's authorized_keys file and rejects new sessions.
        assert!(matches!(
            state.handle_request(
                &admin,
                Request::SetChildRemote {
                    username: "alex".to_string(),
                    enabled: false,
                }
            ),
            Response::Ok {
                data: ResponseData::RemoteChildUpdated { enabled: false, .. }
            }
        ));
        assert!(!alex_key_file.exists());
        assert!(matches!(
            state.handle_request(
                &kid,
                Request::RemoteSessionStart {
                    guardian_name: "Dad".to_string(),
                    peer: None,
                }
            ),
            Response::Error {
                code: ErrorCode::Forbidden,
                ..
            }
        ));

        // Removing the guardian key succeeds.
        assert!(matches!(
            state.handle_request(&admin, Request::RemoveRemoteKey { key_id }),
            Response::Ok {
                data: ResponseData::RemoteKeyRemoved { .. }
            }
        ));
    }

    #[test]
    fn maint_job_auth_local_dry_run_and_hub_spoke_dispatch() {
        use crate::sync::{apply_spoke_bundle, build_spoke_heartbeat, handle_hub_heartbeat};
        use vesper_common::protocol::{MaintAction, MaintJobStatus, PackageSource};

        let hub_tmp = tempdir().unwrap();
        let spoke_tmp = tempdir().unwrap();

        let mut hub = DaemonState::new(Store::open_in_memory().unwrap(), 15, 30);
        hub.dry_run = true;
        hub.maint_dir = hub_tmp.path().to_path_buf();
        hub.sync.role = SyncRole::Hub;
        hub.sync.device_id = "hub-host".to_string();
        hub.sync.device_name = "Parent Desktop".to_string();

        let mut spoke = DaemonState::new(Store::open_in_memory().unwrap(), 15, 30);
        spoke.dry_run = true;
        spoke.maint_dir = spoke_tmp.path().to_path_buf();
        spoke.sync.role = SyncRole::Spoke;
        spoke.sync.device_id = "kids-laptop".to_string();
        spoke.sync.device_name = "Kids Laptop".to_string();

        let admin = PeerIdentity::synthetic(1000, "guardian", true);
        let kid = PeerIdentity::synthetic(1001, "alex", false);

        // Child cannot query or queue maintenance jobs.
        assert!(matches!(
            hub.handle_request(&kid, Request::GetMaintStatus),
            Response::Error {
                code: ErrorCode::Forbidden,
                ..
            }
        ));
        assert!(matches!(
            hub.handle_request(
                &kid,
                Request::RunMaintJob {
                    device_id: None,
                    action: MaintAction::SystemUpdate,
                    source: None,
                    package_name: None,
                }
            ),
            Response::Error {
                code: ErrorCode::Forbidden,
                ..
            }
        ));

        // Shell injection and malformed Flatpak IDs are rejected before queuing.
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::RunMaintJob {
                    device_id: None,
                    action: MaintAction::InstallPackage,
                    source: Some(PackageSource::System),
                    package_name: Some("vlc; rm -rf /".to_string()),
                }
            ),
            Response::Error {
                code: ErrorCode::BadRequest,
                ..
            }
        ));
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::RunMaintJob {
                    device_id: None,
                    action: MaintAction::InstallPackage,
                    source: Some(PackageSource::Flatpak),
                    package_name: Some("not-reverse-dns".to_string()),
                }
            ),
            Response::Error {
                code: ErrorCode::BadRequest,
                ..
            }
        ));

        // Local dry-run job completes immediately and records log + status.
        let local_job_id = match hub.handle_request(
            &admin,
            Request::RunMaintJob {
                device_id: None,
                action: MaintAction::InstallPackage,
                source: Some(PackageSource::System),
                package_name: Some("blender".to_string()),
            },
        ) {
            Response::Ok {
                data: ResponseData::MaintJob(j),
            } => {
                assert_eq!(j.status, MaintJobStatus::Succeeded);
                assert_eq!(j.package_name.as_deref(), Some("blender"));
                j.id
            }
            other => panic!("unexpected local maint job: {other:?}"),
        };
        assert!(matches!(
            hub.handle_request(&admin, Request::GetMaintJobLog { job_id: local_job_id }),
            Response::Ok {
                data: ResponseData::MaintJob(j)
            } if j.status == MaintJobStatus::Succeeded
        ));

        // Spoke registers via heartbeat.
        let hb1 = build_spoke_heartbeat(&spoke);
        let resp1 = handle_hub_heartbeat(&hub, hb1).expect("hb1");
        apply_spoke_bundle(&spoke, resp1).expect("apply1");

        // Hub queues a package install targeted at the Spoke.
        let spoke_job_id = match hub.handle_request(
            &admin,
            Request::RunMaintJob {
                device_id: Some("kids-laptop".to_string()),
                action: MaintAction::InstallPackage,
                source: Some(PackageSource::Flatpak),
                package_name: Some("org.gimp.GIMP".to_string()),
            },
        ) {
            Response::Ok {
                data: ResponseData::MaintJob(j),
            } => {
                assert_eq!(j.status, MaintJobStatus::Queued);
                assert_eq!(j.device_id, "kids-laptop");
                j.id
            }
            other => panic!("unexpected spoke maint job: {other:?}"),
        };

        // Second heartbeat pulls the queued job down to the Spoke.
        let hb2 = build_spoke_heartbeat(&spoke);
        let resp2 = handle_hub_heartbeat(&hub, hb2).expect("hb2");
        assert_eq!(resp2.pending_maint_jobs.len(), 1);
        assert_eq!(resp2.pending_maint_jobs[0].id, spoke_job_id);
        apply_spoke_bundle(&spoke, resp2).expect("apply2");

        // Spoke executes its local queue (dry-run) and reports Succeeded back on heartbeat 3.
        crate::maint::poll_local_maint_jobs(&spoke);
        let hb3 = build_spoke_heartbeat(&spoke);
        let resp3 = handle_hub_heartbeat(&hub, hb3).expect("hb3");
        assert!(resp3.pending_maint_jobs.is_empty());

        match hub.handle_request(
            &admin,
            Request::GetMaintJobLog {
                job_id: spoke_job_id,
            },
        ) {
            Response::Ok {
                data: ResponseData::MaintJob(j),
            } => {
                assert_eq!(j.status, MaintJobStatus::Succeeded);
                assert_eq!(j.exit_code, Some(0));
            }
            other => panic!("unexpected synced job status on hub: {other:?}"),
        }
    }

    #[tokio::test]
    async fn local_tcp_auth_lan_toggle_and_hub_gliff_sync() {
        use crate::sync::{apply_spoke_bundle, build_spoke_heartbeat, handle_hub_heartbeat};
        use crate::web::serve_tcp_listener;
        use tokio::io::AsyncReadExt;
        use tokio::net::{TcpListener, TcpStream};

        let hub_tmp = tempdir().unwrap();
        let spoke_tmp = tempdir().unwrap();

        let mut hub_state = DaemonState::new(Store::open_in_memory().unwrap(), 15, 30);
        hub_state.dry_run = true;
        hub_state.remote_keys_dir = hub_tmp.path().to_path_buf();
        let hub = Arc::new(hub_state);

        let admin = PeerIdentity::synthetic(1000, "guardian", true);
        let kid = PeerIdentity::synthetic(1001, "alex", false);

        // Kid cannot mint web ticket, toggle LAN, or prepare hub pairing.
        for req in [
            Request::IssueWebTicket,
            Request::SetLanWeb {
                enabled: true,
                port: None,
            },
            Request::PrepareHubPairing,
        ] {
            assert!(matches!(
                hub.handle_request(&kid, req),
                Response::Error {
                    code: ErrorCode::Forbidden,
                    ..
                }
            ));
        }

        // Enabling LAN requires a Parent PIN first.
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::SetLanWeb {
                    enabled: true,
                    port: Some(8480),
                }
            ),
            Response::Error {
                code: ErrorCode::PinNotConfigured,
                ..
            }
        ));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let cfg = Arc::new(WebConfig {
            allowed_parents: Vec::new(),
            allow_dev_unauth: false,
        });
        let srv = tokio::spawn(serve_tcp_listener(listener, Arc::clone(&hub), cfg));

        async fn raw_tcp_http(addr: std::net::SocketAddr, req: &str) -> String {
            let mut s = TcpStream::connect(addr).await.unwrap();
            s.write_all(req.as_bytes()).await.unwrap();
            let mut out = Vec::new();
            s.read_to_end(&mut out).await.unwrap();
            String::from_utf8_lossy(&out).to_string()
        }

        // Unauthenticated TCP GET /api/overview must be rejected with 401.
        let r_unauth = raw_tcp_http(addr, "GET /api/overview HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
        assert!(r_unauth.starts_with("HTTP/1.1 401 Unauthorized"), "got: {r_unauth}");

        // Mint single-use admin ticket and exchange it for a session cookie.
        let ticket = match hub.handle_request(&admin, Request::IssueWebTicket) {
            Response::Ok {
                data: ResponseData::WebTicket { ticket, .. },
            } => ticket,
            other => panic!("unexpected ticket resp: {other:?}"),
        };
        let body = format!("{{\"ticket\":\"{ticket}\"}}");
        let r_ex = raw_tcp_http(
            addr,
            &format!(
                "POST /api/auth/ticket HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert!(r_ex.starts_with("HTTP/1.1 200 OK"), "got: {r_ex}");
        let cookie_val = r_ex
            .lines()
            .find_map(|l| l.strip_prefix("Set-Cookie: "))
            .and_then(|v| v.split(';').next())
            .expect("Set-Cookie header")
            .to_string();

        // Replaying the exact same ticket must fail with 401.
        let r_replay = raw_tcp_http(
            addr,
            &format!(
                "POST /api/auth/ticket HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert!(r_replay.starts_with("HTTP/1.1 401 Unauthorized"), "got: {r_replay}");

        // Session cookie grants access to /api/overview.
        let r_ok = raw_tcp_http(
            addr,
            &format!("GET /api/overview HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie_val}\r\n\r\n"),
        )
        .await;
        assert!(r_ok.starts_with("HTTP/1.1 200 OK"), "got: {r_ok}");
        assert!(r_ok.contains("\"auth_mode\":\"cookie\""));

        // Set Parent PIN -> invalidates old cookies, enables LAN, and allows PIN login.
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::SetParentPin {
                    pin: "482910".to_string(),
                }
            ),
            Response::Ok {
                data: ResponseData::PinUpdated
            }
        ));
        let r_after_pin = raw_tcp_http(
            addr,
            &format!("GET /api/overview HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie_val}\r\n\r\n"),
        )
        .await;
        assert!(r_after_pin.starts_with("HTTP/1.1 401 Unauthorized"));

        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::SetLanWeb {
                    enabled: true,
                    port: Some(8480),
                }
            ),
            Response::Ok {
                data: ResponseData::SetupStatus(st)
            } if st.web_access.lan_enabled
        ));

        let bad_login = "{\"pin\":\"000000\"}";
        let r_bad = raw_tcp_http(
            addr,
            &format!(
                "POST /api/auth/login HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{bad_login}",
                bad_login.len()
            ),
        )
        .await;
        assert!(r_bad.starts_with("HTTP/1.1 401 Unauthorized"), "got: {r_bad}");

        let good_login = "{\"pin\":\"482910\"}";
        let r_good = raw_tcp_http(
            addr,
            &format!(
                "POST /api/auth/login HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{good_login}",
                good_login.len()
            ),
        )
        .await;
        assert!(r_good.starts_with("HTTP/1.1 200 OK"), "got: {r_good}");

        // PrepareHubPairing enables Hub mode + generates sync token; Hub syncs Gliff keys to Spoke.
        let sync_token = match hub.handle_request(&admin, Request::PrepareHubPairing) {
            Response::Ok {
                data: ResponseData::HubPairing { sync_token, .. },
            } => {
                assert!(sync_token.len() >= 32);
                sync_token
            }
            other => panic!("unexpected pairing resp: {other:?}"),
        };
        assert_eq!(hub.effective_sync_role(), SyncRole::Hub);
        assert_eq!(hub.effective_sync_token().as_deref(), Some(sync_token.as_str()));

        let dummy_key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockTestKeyForVesperUnitTests0000000000001 dad@example";
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::AddChild {
                    username: "alex".to_string(),
                    uid: Some(1001),
                    display_name: Some("Alex".to_string()),
                }
            ),
            Response::Ok { .. }
        ));
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::AddRemoteKey {
                    label: "Dad".to_string(),
                    public_key: dummy_key.to_string(),
                }
            ),
            Response::Ok { .. }
        ));
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::SetChildRemote {
                    username: "alex".to_string(),
                    enabled: true,
                }
            ),
            Response::Ok { .. }
        ));

        let mut spoke = DaemonState::new(Store::open_in_memory().unwrap(), 15, 30);
        spoke.dry_run = true;
        spoke.remote_keys_dir = spoke_tmp.path().to_path_buf();
        spoke.sync.role = SyncRole::Spoke;
        spoke.sync.device_id = "alex-laptop".to_string();
        spoke.sync.device_name = "Alex Laptop".to_string();
        assert!(matches!(
            spoke.handle_request(
                &admin,
                Request::AddChild {
                    username: "alex".to_string(),
                    uid: Some(1001),
                    display_name: Some("Alex".to_string()),
                }
            ),
            Response::Ok { .. }
        ));

        let hb = build_spoke_heartbeat(&spoke);
        let resp = handle_hub_heartbeat(&hub, hb).expect("hub hb");
        apply_spoke_bundle(&spoke, resp).expect("spoke apply");

        let synced_auth = std::fs::read_to_string(spoke_tmp.path().join("alex"))
            .expect("spoke synced authorized_keys/alex");
        assert!(synced_auth.contains("vesper-remote-gliff --label 'Dad'"));

        srv.abort();
    }

    #[tokio::test]
    async fn spoke_discovery_gliff_routing_and_device_management() {
        use crate::sync::{apply_spoke_bundle, handle_hub_heartbeat};
        use vesper_common::protocol::{AppMatchType, InstalledApp, SyncHeartbeatRequest};

        let mut hub_state = DaemonState::new(Store::open_in_memory().unwrap(), 15, 30);
        hub_state.dry_run = true;
        let hub = Arc::new(hub_state);
        let admin = PeerIdentity::synthetic(1000, "guardian", true);

        // Enroll alex on Hub and enable Hub pairing.
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::AddChild {
                    username: "alex".to_string(),
                    uid: Some(1001),
                    display_name: Some("Alex".to_string()),
                }
            ),
            Response::Ok { .. }
        ));
        let token1 = match hub.handle_request(&admin, Request::PrepareHubPairing) {
            Response::Ok {
                data: ResponseData::HubPairing { sync_token, .. },
            } => sync_token,
            other => panic!("unexpected pairing resp: {other:?}"),
        };

        // Simulate a Spoke heartbeat reporting active child, SSH host, Gliff ready, and a Steam game.
        let hb = SyncHeartbeatRequest {
            device_id: "alex-laptop".to_string(),
            device_name: "Alex Laptop".to_string(),
            version: "0.5.0".to_string(),
            usage_today: vec![],
            pending_requests: vec![],
            maint_status: None,
            maint_job_updates: vec![],
            ssh_host: Some("alex-laptop.example.ts.net".to_string()),
            lan_ip: Some("192.168.1.55".to_string()),
            active_users: vec!["alex".to_string()],
            gliff_ready: true,
            installed_apps: vec![InstalledApp {
                label: "Hades II".to_string(),
                match_type: AppMatchType::SteamAppId,
                match_value: "1145350".to_string(),
                source: "steam".to_string(),
                category: Some("games".to_string()),
                device_name: None,
            }],
        };
        let resp = handle_hub_heartbeat(&hub, hb).expect("hub heartbeat");

        // Hub status for alex should reflect active Spoke machine and SSH host for Gliff Assist.
        match hub.handle_request(
            &admin,
            Request::GetStatus {
                username: Some("alex".to_string()),
            },
        ) {
            Response::Ok {
                data: ResponseData::Status { children, .. },
            } => {
                assert!(children[0].online);
                assert_eq!(
                    children[0].active_device_name.as_deref(),
                    Some("Alex Laptop")
                );
                assert_eq!(
                    children[0].active_ssh_host.as_deref(),
                    Some("alex-laptop.example.ts.net")
                );
            }
            other => panic!("unexpected status: {other:?}"),
        }

        // Hub DiscoverApps should include Spoke's installed Steam game tagged with device_name.
        match hub.handle_request(&admin, Request::DiscoverApps) {
            Response::Ok {
                data: ResponseData::InstalledApps { apps },
            } => {
                let hades = apps
                    .iter()
                    .find(|a| a.match_value == "1145350")
                    .expect("spoke Steam game missing from Hub DiscoverApps");
                assert_eq!(hades.label, "Hades II");
                assert_eq!(hades.device_name.as_deref(), Some("Alex Laptop"));
            }
            other => panic!("unexpected discover apps: {other:?}"),
        }

        // Rotate sync token produces a new token.
        let token2 = match hub.handle_request(&admin, Request::RotateSyncToken) {
            Response::Ok {
                data: ResponseData::HubPairing { sync_token, .. },
            } => sync_token,
            other => panic!("unexpected rotate resp: {other:?}"),
        };
        assert_ne!(token1, token2);

        // Remove synced Spoke cleans up the device record.
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::RemoveSyncDevice {
                    device_id: "alex-laptop".to_string(),
                }
            ),
            Response::Ok {
                data: ResponseData::SyncDeviceRemoved { .. }
            }
        ));
        match hub.handle_request(&admin, Request::SyncStatus) {
            Response::Ok {
                data: ResponseData::SyncStatus { devices, .. },
            } => assert!(devices.is_empty()),
            other => panic!("unexpected sync status: {other:?}"),
        }

        // Verify bundle still applies cleanly on a Spoke.
        let spoke = DaemonState::new(Store::open_in_memory().unwrap(), 15, 30);
        apply_spoke_bundle(&spoke, resp).expect("apply bundle");
    }

    #[tokio::test]
    async fn family_pause_focus_mode_coguardians_and_csv_export() {
        use crate::apps::RunningApp;
        use crate::web::serve_web;
        use tokio::io::AsyncReadExt;
        use tokio::net::UnixStream;
        use vesper_common::protocol::{ALL_DAYS_MASK, DaySchedule, RewardPreset};

        let tmp = tempdir().unwrap();
        let web_sock = tmp.path().join("web.sock");

        let mut state = DaemonState::new(Store::open_in_memory().unwrap(), 15, 30);
        state.dry_run = true;
        let state = Arc::new(state);
        let admin = PeerIdentity::synthetic(1000, "parent", true);

        for (user, uid) in [("alex", 1001u32), ("sam", 1002u32)] {
            assert!(matches!(
                state.handle_request(
                    &admin,
                    Request::AddChild {
                        username: user.to_string(),
                        uid: Some(uid),
                        display_name: Some(user.to_string()),
                    }
                ),
                Response::Ok { .. }
            ));
            assert!(matches!(
                state.handle_request(
                    &admin,
                    Request::SetSchedule {
                        username: user.to_string(),
                        schedules: vec![DaySchedule {
                            day_mask: ALL_DAYS_MASK,
                            daily_limit_mins: Some(60),
                            allowed_windows: vec![],
                        }],
                    }
                ),
                Response::Ok { .. }
            ));
        }

        // 1. Pause All locks both kids; Resume All unlocks both.
        assert!(matches!(
            state.handle_request(
                &admin,
                Request::LockAllChildren {
                    minutes: Some(60),
                    reason: Some("Dinner".to_string()),
                }
            ),
            Response::Ok {
                data: ResponseData::FamilyLockUpdated {
                    locked: true,
                    count: 2
                }
            }
        ));
        match state.handle_request(&admin, Request::GetStatus { username: None }) {
            Response::Ok {
                data: ResponseData::Status { children, .. },
            } => {
                assert_eq!(children.len(), 2);
                assert!(children.iter().all(|c| !c.access.allowed));
            }
            other => panic!("unexpected: {other:?}"),
        }
        assert!(matches!(
            state.handle_request(&admin, Request::UnlockAllChildren),
            Response::Ok {
                data: ResponseData::FamilyLockUpdated {
                    locked: false,
                    count: 2
                }
            }
        ));

        // 2. Focus Mode blocks Steam games while pausing daily play budget and allowing browsers.
        assert!(matches!(
            state.handle_request(
                &admin,
                Request::SetFocusMode {
                    username: "alex".to_string(),
                    minutes: Some(45),
                    pause_budget: true,
                    reason: Some("Homework".to_string()),
                }
            ),
            Response::Ok {
                data: ResponseData::FocusModeUpdated { focus, .. }
            } if focus.active && focus.pause_budget
        ));

        let sessions = FakeProvider::new(vec![SessionInfo {
            id: "s-alex".to_string(),
            uid: 1001,
            username: "alex".to_string(),
            active: true,
            locked: false,
            idle: false,
        }]);
        let procs = FakeProcessProvider::new(vec![
            RunningApp::from_metadata(
                4201,
                1001,
                "hl2_linux".to_string(),
                "hl2_linux".to_string(),
                None,
                Some("440".to_string()),
                None,
            ),
            RunningApp::from_metadata(
                4202,
                1001,
                "firefox".to_string(),
                "firefox".to_string(),
                None,
                None,
                Some("firefox".to_string()),
            ),
        ]);

        state.tick(&sessions, &procs, Duration::from_secs(30), Local::now());

        // Daily active budget was NOT burned during Focus Mode (pause_budget=true)!
        match state.handle_request(
            &admin,
            Request::GetStatus {
                username: Some("alex".to_string()),
            },
        ) {
            Response::Ok {
                data: ResponseData::Status { children, .. },
            } => {
                assert_eq!(children[0].access.active_secs_today, 0);
                assert!(children[0].focus_mode.as_ref().is_some_and(|f| f.active));
            }
            other => panic!("unexpected: {other:?}"),
        }
        // Game PID 4201 was signaled with SIGTERM; browser PID 4202 was NOT touched!
        let termed = procs.signals.lock().unwrap().clone();
        assert_eq!(termed, vec![(4201, false)]);

        // 3. Custom Reward Presets persist cleanly.
        assert!(matches!(
            state.handle_request(
                &admin,
                Request::SetRewardPresets {
                    presets: vec![RewardPreset {
                        label: "Piano".to_string(),
                        minutes: 20,
                    }]
                }
            ),
            Response::Ok {
                data: ResponseData::RewardPresetsUpdated { .. }
            }
        ));
        assert_eq!(state.get_reward_presets()[0].label, "Piano");

        // 4. Co-Guardian Tailscale login allowlist + CSV report export over web Unix socket.
        assert!(matches!(
            state.handle_request(
                &admin,
                Request::ClaimOwner {
                    display_name: Some("Dad".to_string()),
                    tailscale_login: Some("dad@example.com".to_string()),
                    pin: None,
                    enable_tailscale: false,
                    https_port: 8443,
                }
            ),
            Response::Ok { .. }
        ));
        assert!(matches!(
            state.handle_request(
                &admin,
                Request::AddCoGuardian {
                    login: "mom@example.com".to_string(),
                }
            ),
            Response::Ok {
                data: ResponseData::CoGuardiansUpdated { co_guardians }
            } if co_guardians == vec!["mom@example.com".to_string()]
        ));

        let listener = bind_web_socket(&web_sock).await.unwrap();
        let cfg = Arc::new(WebConfig {
            allowed_parents: vec![],
            allow_dev_unauth: false,
        });
        let srv = tokio::spawn(serve_web(listener, Arc::clone(&state), cfg));

        async fn raw_unix_http(path: &std::path::Path, req: &str) -> String {
            let mut s = UnixStream::connect(path).await.unwrap();
            s.write_all(req.as_bytes()).await.unwrap();
            let mut out = Vec::new();
            s.read_to_end(&mut out).await.unwrap();
            String::from_utf8_lossy(&out).to_string()
        }

        // Stranger rejected (403); Co-Guardian (mom@example.com) accepted (200) and gets CSV!
        let r_stranger = raw_unix_http(
            &web_sock,
            "GET /api/overview HTTP/1.1\r\nHost: localhost\r\nTailscale-User-Login: stranger@example.com\r\n\r\n",
        )
        .await;
        assert!(r_stranger.starts_with("HTTP/1.1 403 Forbidden"), "got: {r_stranger}");

        let r_csv = raw_unix_http(
            &web_sock,
            "GET /api/kids/alex/report.csv?days=7 HTTP/1.1\r\nHost: localhost\r\nTailscale-User-Login: mom@example.com\r\n\r\n",
        )
        .await;
        assert!(r_csv.starts_with("HTTP/1.1 200 OK"), "got: {r_csv}");
        assert!(r_csv.contains("Content-Type: text/csv"), "got: {r_csv}");
        assert!(
            r_csv.contains("date,active_minutes,idle_minutes,bonus_minutes"),
            "got: {r_csv}"
        );

        srv.abort();
    }

    #[test]
    fn holiday_override_and_config_backup_roundtrip() {
        use crate::sync::{apply_spoke_bundle, build_spoke_heartbeat, handle_hub_heartbeat};
        use vesper_common::protocol::{
            AppAction, AppMatchType, DaySchedule, RewardPreset, WebFilterPolicy, WEEKDAY_MASK,
            WEEKEND_MASK,
        };

        let mut hub = DaemonState::new(Store::open_in_memory().unwrap(), 15, 30);
        hub.dry_run = true;
        hub.sync.role = SyncRole::Hub;
        let admin = PeerIdentity::synthetic(1000, "parent", true);

        // Enroll alex with distinct weekday (60m) vs weekend (180m) schedules, an app rule, web filter, Co-Guardian, and reward preset.
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::AddChild {
                    username: "alex".to_string(),
                    uid: Some(2001),
                    display_name: Some("Alex".to_string()),
                }
            ),
            Response::Ok { .. }
        ));
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::SetSchedule {
                    username: "alex".to_string(),
                    schedules: vec![
                        DaySchedule {
                            day_mask: WEEKDAY_MASK,
                            daily_limit_mins: Some(60),
                            allowed_windows: vec![],
                        },
                        DaySchedule {
                            day_mask: WEEKEND_MASK,
                            daily_limit_mins: Some(180),
                            allowed_windows: vec![],
                        },
                    ],
                }
            ),
            Response::Ok { .. }
        ));
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::AddAppRule {
                    username: "alex".to_string(),
                    label: "All Games".to_string(),
                    match_type: AppMatchType::Category,
                    match_value: "games".to_string(),
                    action: AppAction::Limit,
                    daily_limit_mins: Some(45),
                }
            ),
            Response::Ok { .. }
        ));
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::SetWebPolicy {
                    username: "alex".to_string(),
                    policy: WebFilterPolicy {
                        enabled: true,
                        dns_server: Some("1.1.1.3".to_string()),
                        blocked_domains: vec!["tiktok.com".to_string()],
                        ..WebFilterPolicy::default()
                    },
                }
            ),
            Response::Ok { .. }
        ));
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::AddCoGuardian {
                    login: "parent2@example.com".to_string(),
                }
            ),
            Response::Ok { .. }
        ));
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::SetRewardPresets {
                    presets: vec![RewardPreset {
                        label: "Dishes".to_string(),
                        minutes: 25,
                    }],
                }
            ),
            Response::Ok { .. }
        ));

        // 1. Toggle "No School Today" on Hub and verify it activates & syncs to Spoke.
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::SetHolidayToday {
                    username: Some("alex".to_string()),
                    enabled: true,
                }
            ),
            Response::Ok {
                data: ResponseData::HolidayUpdated {
                    enabled: true,
                    count: 1
                }
            }
        ));
        match hub.handle_request(
            &admin,
            Request::GetStatus {
                username: Some("alex".to_string()),
            },
        ) {
            Response::Ok {
                data: ResponseData::Status { children, .. },
            } => {
                assert!(children[0].holiday_today);
                assert_eq!(children[0].access.daily_limit_secs, Some(180 * 60));
            }
            other => panic!("unexpected: {other:?}"),
        }

        let mut spoke = DaemonState::new(Store::open_in_memory().unwrap(), 15, 30);
        spoke.dry_run = true;
        spoke.sync.role = SyncRole::Spoke;
        spoke.sync.device_id = "kid-pc".to_string();
        assert!(matches!(
            spoke.handle_request(
                &admin,
                Request::AddChild {
                    username: "alex".to_string(),
                    uid: Some(2001),
                    display_name: Some("Alex".to_string()),
                }
            ),
            Response::Ok { .. }
        ));
        let hb = build_spoke_heartbeat(&spoke);
        let resp = handle_hub_heartbeat(&hub, hb).expect("hub hb");
        apply_spoke_bundle(&spoke, resp).expect("spoke apply");
        match spoke.handle_request(
            &admin,
            Request::GetStatus {
                username: Some("alex".to_string()),
            },
        ) {
            Response::Ok {
                data: ResponseData::Status { children, .. },
            } => assert!(children[0].holiday_today),
            other => panic!("unexpected spoke status: {other:?}"),
        }

        // 2. Export config backup (secret-free) and restore onto a fresh daemon!
        let backup = match hub.handle_request(&admin, Request::ExportConfig) {
            Response::Ok {
                data: ResponseData::ConfigExport(b),
            } => *b,
            other => panic!("unexpected export: {other:?}"),
        };
        assert_eq!(backup.children.len(), 1);
        assert_eq!(backup.co_guardians, vec!["parent2@example.com".to_string()]);
        assert_eq!(backup.reward_presets[0].label, "Dishes");

        let mut fresh = DaemonState::new(Store::open_in_memory().unwrap(), 15, 30);
        fresh.dry_run = true;
        assert!(matches!(
            fresh.handle_request(
                &admin,
                Request::AddChild {
                    username: "alex".to_string(),
                    uid: Some(2001),
                    display_name: Some("Alex".to_string()),
                }
            ),
            Response::Ok { .. }
        ));
        assert!(matches!(
            fresh.handle_request(
                &admin,
                Request::ImportConfig {
                    backup: Box::new(backup),
                }
            ),
            Response::Ok {
                data: ResponseData::ConfigImported {
                    children_updated: 1,
                    children_skipped: 0
                }
            }
        ));
        assert_eq!(fresh.get_co_guardians(), vec!["parent2@example.com".to_string()]);
        assert_eq!(fresh.get_reward_presets()[0].label, "Dishes");
        match fresh.handle_request(
            &admin,
            Request::ListAppRules {
                username: "alex".to_string(),
            },
        ) {
            Response::Ok {
                data: ResponseData::AppRules { rules, .. },
            } => {
                assert_eq!(rules.len(), 1);
                assert_eq!(rules[0].label, "All Games");
            }
            other => panic!("unexpected rules after import: {other:?}"),
        }
    }

    #[tokio::test]
    async fn unclaimed_spoke_discovers_hub_and_pairs_with_six_digit_code() {
        use crate::pair::{
            PairAnnounceBody, PairPollResponse, compute_commitment, open_pairing_grant,
        };
        use crate::web::serve_tcp_listener;
        use tokio::io::AsyncReadExt;
        use tokio::net::{TcpListener, TcpStream};
        use vesper_common::protocol::CandidateAccount;

        // 1. Setup Hub with an Owner, PIN, and LAN enabled on an ephemeral TCP port.
        let mut hub_state = DaemonState::new(Store::open_in_memory().unwrap(), 15, 30);
        hub_state.dry_run = true;
        let hub = Arc::new(hub_state);
        let admin = PeerIdentity::synthetic(1000, "parent", true);

        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::ClaimOwner {
                    display_name: Some("Jordan".to_string()),
                    tailscale_login: Some("jordan@example.com".to_string()),
                    pin: Some("482910".to_string()),
                    enable_tailscale: false,
                    https_port: 8443,
                }
            ),
            Response::Ok { .. }
        ));
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::SetLanWeb {
                    enabled: true,
                    port: Some(8480),
                }
            ),
            Response::Ok { .. }
        ));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let cfg = Arc::new(WebConfig {
            allowed_parents: vec![],
            allow_dev_unauth: false,
        });
        let srv = tokio::spawn(serve_tcp_listener(listener, Arc::clone(&hub), cfg));

        async fn raw_http(addr: std::net::SocketAddr, req: &str) -> String {
            let mut s = TcpStream::connect(addr).await.unwrap();
            s.write_all(req.as_bytes()).await.unwrap();
            let mut out = Vec::new();
            s.read_to_end(&mut out).await.unwrap();
            String::from_utf8_lossy(&out).to_string()
        }

        // 2. Fresh unclaimed Spoke generates its 6-digit code & nonce.
        let mut spoke_state = DaemonState::new(Store::open_in_memory().unwrap(), 15, 30);
        spoke_state.dry_run = true;
        spoke_state.sync.device_id = "alex-laptop-id".to_string();
        spoke_state.sync.device_name = "alex-laptop".to_string();
        assert!(spoke_state.is_unclaimed_for_pairing());
        let pair_info = spoke_state.get_pair_code_info(false);
        assert!(pair_info.eligible);
        let display_code = pair_info.code.expect("6-digit code");
        let (code_digits, nonce, _) = spoke_state.active_local_pair_params().expect("active params");

        // 3. Unclaimed Spoke probes GET /api/pair/hub and announces commitment over HTTP (no plaintext code!).
        let r_hub = raw_http(addr, "GET /api/pair/hub HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
        assert!(r_hub.starts_with("HTTP/1.1 200 OK"), "got: {r_hub}");
        assert!(r_hub.contains("\"vesper_hub\":true"));

        let announce_body = serde_json::to_string(&PairAnnounceBody {
            device_id: "alex-laptop-id".to_string(),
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
            commitment: compute_commitment(&nonce, &code_digits),
        })
        .unwrap();
        let r_ann = raw_http(
            addr,
            &format!(
                "POST /api/pair/announce HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{announce_body}",
                announce_body.len()
            ),
        )
        .await;
        assert!(r_ann.starts_with("HTTP/1.1 200 OK"), "got: {r_ann}");

        // 4. Hub lists the newly discovered unclaimed computer.
        match hub.handle_request(&admin, Request::ListUnclaimedDevices) {
            Response::Ok {
                data: ResponseData::UnclaimedDevices { devices },
            } => {
                assert_eq!(devices.len(), 1);
                assert_eq!(devices[0].device_id, "alex-laptop-id");
                assert_eq!(devices[0].candidate_users[0].username, "alex");
            }
            other => panic!("unexpected unclaimed list: {other:?}"),
        }

        // 4b. Clicking Connect on Hub sends a pairing challenge so the target computer pops up its 6-digit code on screen.
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::ChallengeUnclaimedDevice {
                    device_id: "alex-laptop-id".to_string(),
                }
            ),
            Response::Ok {
                data: ResponseData::PairingChallenged { .. }
            }
        ));
        let r_chal = raw_http(
            addr,
            &format!(
                "GET /api/pair/poll?device_id=alex-laptop-id&nonce={nonce} HTTP/1.1\r\nHost: localhost\r\n\r\n"
            ),
        )
        .await;
        assert!(r_chal.starts_with("HTTP/1.1 200 OK"), "got: {r_chal}");
        let chal_resp: PairPollResponse =
            serde_json::from_str(r_chal.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(chal_resp.status, "challenge");
        assert!(chal_resp.hub_name.is_some());

        // 5. Wrong 6-digit code is rejected on Hub.
        let wrong_code = if code_digits == "000000" {
            "111111"
        } else {
            "000000"
        };
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::ApproveUnclaimedDevice {
                    device_id: "alex-laptop-id".to_string(),
                    code: wrong_code.to_string(),
                    device_name: Some("Alex's Laptop".to_string()),
                    kids: vec!["alex".to_string()],
                    prefer_lan: true,
                }
            ),
            Response::Error {
                code: ErrorCode::BadRequest,
                ..
            }
        ));

        // 6. Correct 6-digit code succeeds, enables Hub mode, and seals grant for Spoke poll.
        assert!(matches!(
            hub.handle_request(
                &admin,
                Request::ApproveUnclaimedDevice {
                    device_id: "alex-laptop-id".to_string(),
                    code: display_code,
                    device_name: Some("Alex Laptop".to_string()),
                    kids: vec!["alex".to_string()],
                    prefer_lan: true,
                }
            ),
            Response::Ok {
                data: ResponseData::PairingApproved { .. }
            }
        ));
        assert_eq!(hub.effective_sync_role(), SyncRole::Hub);

        // 7. Spoke polls /api/pair/poll, receives sealed grant, decrypts with local 6-digit code, and activates Spoke mode!
        let r_poll = raw_http(
            addr,
            &format!(
                "GET /api/pair/poll?device_id=alex-laptop-id&nonce={nonce} HTTP/1.1\r\nHost: localhost\r\n\r\n"
            ),
        )
        .await;
        assert!(r_poll.starts_with("HTTP/1.1 200 OK"), "got: {r_poll}");
        let body_json = r_poll.split("\r\n\r\n").nth(1).unwrap();
        let poll_resp: PairPollResponse = serde_json::from_str(body_json).unwrap();
        assert_eq!(poll_resp.status, "approved");

        let grant = open_pairing_grant(&nonce, &code_digits, &poll_resp.grant.unwrap())
            .expect("decrypt pairing grant");
        assert_eq!(grant.device_name, "Alex Laptop");
        assert_eq!(grant.sync_token, hub.effective_sync_token().unwrap());

        spoke_state
            .activate_paired_spoke(&grant.hub_url, &grant.sync_token, &grant.device_name, &grant.kids)
            .expect("activate spoke");

        // 8. Spoke is now dynamically in Spoke mode and refuses re-claiming forever!
        assert_eq!(spoke_state.effective_sync_role(), SyncRole::Spoke);
        assert_eq!(spoke_state.effective_device_name(), "Alex Laptop");
        assert!(!spoke_state.is_unclaimed_for_pairing());
        assert!(!spoke_state.get_pair_code_info(true).eligible);

        srv.abort();
    }
}
