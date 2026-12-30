mod apps;
mod firewall;
mod hub_move;
mod hub_receive;
mod idle_lock;
mod local_ai;
mod login_gate;
mod maint;
mod notify;
mod openpages;
mod pair;
mod phone_alerts;
mod pin_entry;
mod remote;
mod root_access;
mod server;
mod sessions;
mod setup;
mod sign_in;
mod state;
mod sync;
mod term;
mod tls;
mod theme;
mod web;
mod webfilter;
mod webhistory;

use chrono::Local;
use clap::{Parser, ValueEnum};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::signal;
use tracing::{error, info};
use tracing_subscriber::EnvFilter;
use vesper_common::db::Store;
use vesper_common::protocol::SyncRole;
use vesper_common::{DEFAULT_CTL_SOCKET, DEFAULT_DB_PATH, DEFAULT_WEB_SOCKET};

use crate::apps::ProcfsProvider;
use crate::maint::spawn_maint_monitor;
use crate::notify::spawn_notification_dispatcher;
use crate::server::{bind_ctl_socket, serve_ctl};
use crate::sessions::LogindProvider;
use crate::state::DaemonState;
use crate::sync::{SyncConfig, hostname, load_sync_token, spawn_spoke_sync_loop};
use crate::web::{WebConfig, bind_web_socket, serve_tcp_web, serve_web};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliSyncRole { Standalone, Hub, Spoke }
impl From<CliSyncRole> for SyncRole {
    fn from(v: CliSyncRole) -> Self {
        match v { CliSyncRole::Standalone => Self::Standalone, CliSyncRole::Hub => Self::Hub, CliSyncRole::Spoke => Self::Spoke }
    }
}

#[derive(Debug, Parser)]
#[command(name = "vesperd", version, about = "Vesper privileged Linux parental-control daemon")]
struct Args {
    #[arg(long, default_value = DEFAULT_CTL_SOCKET)] socket: PathBuf,
    #[arg(long, default_value = DEFAULT_WEB_SOCKET)] web_socket: PathBuf,
    #[arg(long)] no_web: bool,
    #[arg(long)] no_local_web: bool,
    #[arg(long, value_delimiter = ',')] allowed_parents: Vec<String>,
    #[arg(long)] allow_dev_unauth_web: bool,
    #[arg(long, default_value = DEFAULT_DB_PATH)] db: PathBuf,
    #[arg(long, default_value_t = 5)] tick_secs: u64,
    #[arg(long, default_value_t = 15)] grace_secs: u64,
    #[arg(long)] dry_run: bool,
    #[arg(long)] headless: bool,
    #[arg(long, value_enum, default_value_t = CliSyncRole::Standalone)] sync_role: CliSyncRole,
    #[arg(long)] device_name: Option<String>,
    #[arg(long)] sync_hub_url: Option<String>,
    #[arg(long)] sync_token_file: Option<PathBuf>,
    #[arg(long, default_value_t = 30)] sync_interval_secs: u64,
    /// Take out the limits, firewall rules and keys that Vesper put elsewhere on this computer, and exit. For removing Vesper.
    #[arg(long)] clean_up: bool,
}

/// Neither removal script needs to know what Vesper changed. Vesper's own data stays.
fn clean_up() -> Result<(), String> {
    webfilter::apply_web_policies(&[], false);
    webfilter::sync_firefox_live(false, false);
    let keys = remote::sync_authorized_keys_dir(Path::new(remote::DEFAULT_REMOTE_KEYS_DIR), &[], &[], "").map(drop);
    let screen = firewall::set_screen(false, &[]).map(drop);
    firewall::close_others(None).map(drop).and(screen).and(keys)
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .init();

    let args = Args::parse();
    if args.clean_up {
        if let Err(e) = clean_up() {
            eprintln!("Vesper could not take out all of its settings: {e}");
            std::process::exit(1);
        }
        return;
    }
    let store = Store::open(&args.db).unwrap_or_else(|e| {
        error!(db = %args.db.display(), "failed to open state database: {e}");
        std::process::exit(1);
    });

    let host = hostname();
    let paired = !matches!(args.sync_role, CliSyncRole::Standalone)
        || ["sync_hub_enabled", "sync_spoke_enabled"].iter().any(|k| store.get_setting(k).ok().flatten().as_deref() == Some("true"));
    let device_id = store.device_id(&host, paired).unwrap_or_else(|e| {
        error!("failed to read this machine's id: {e}");
        std::process::exit(1);
    });

    let max_tick_secs = args.tick_secs.saturating_mul(3).max(15);
    let mut daemon_state = DaemonState::new(store, args.grace_secs, max_tick_secs);
    daemon_state.dry_run = args.dry_run;
    daemon_state.web_socket_path = args.web_socket.clone();
    let sync_token = args.sync_token_file.as_ref().map(|p| {
        load_sync_token(p).unwrap_or_else(|e| { error!("{e}"); std::process::exit(1); })
    });
    daemon_state.allowed_parents = args.allowed_parents.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    daemon_state.sync = SyncConfig {
        role: args.sync_role.into(),
        device_id,
        device_name: args.device_name.unwrap_or(host),
        hub_url: args.sync_hub_url,
        sync_token,
        interval_secs: args.sync_interval_secs,
    };
    let state = Arc::new(daemon_state);
    state.sync_web_policies();
    spawn_spoke_sync_loop(Arc::clone(&state));
    hub_receive::resume(&state);
    let firewall_state = Arc::clone(&state);
    tokio::task::spawn_blocking(move || firewall_state.finish_firewall());
    term::spawn_other_copy_checks(Arc::clone(&state));
    let listener = bind_ctl_socket(&args.socket).await.unwrap_or_else(|e| {
        error!(socket = %args.socket.display(), "failed to bind control socket: {e}");
        std::process::exit(1);
    });

    let tracker_state = Arc::clone(&state);
    let provider = LogindProvider { dry_run: args.dry_run, loginctl: "loginctl".into() };
    let proc_provider = ProcfsProvider { dry_run: args.dry_run };
    let tick_interval = Duration::from_secs(args.tick_secs.max(1));
    tokio::spawn(async move {
        let mut last_tick = Instant::now();
        let mut interval = tokio::time::interval(tick_interval);
        loop {
            tokio::select! {
                _ = interval.tick() => {}
                () = tracker_state.tick_wakeup.notified() => {}
            }
            let (elapsed, next_from) = tick_elapsed(last_tick, Instant::now(), max_tick_secs);
            last_tick = next_from;
            tracker_state.tick(&provider, &proc_provider, elapsed, Local::now());
            tell_systemd_still_working();
        }
    });

    let host_state = Arc::clone(&state);
    std::thread::spawn(move || loop {
        host_state.local_ssh_host_and_lan_ip();
        std::thread::sleep(Duration::from_secs(60));
    });

    spawn_notification_dispatcher(Arc::clone(&state));
    state.sync_remote_authorized_keys();
    // Views from before a restart are no longer on record, so the child's bar wouldn't show them.
    let children = state.lock_store().list_children().unwrap_or_default();
    for child in children {
        state.end_remote_views(child.uid);
    }
    spawn_maint_monitor(Arc::clone(&state));
    maint::spawn_release_check_loop(Arc::clone(&state));
    if !args.no_web {
        pair::spawn_hub_udp_responder(Arc::clone(&state));
        pair::spawn_unclaimed_pairing_loop(Arc::clone(&state));
    }

    if !args.headless {
        let theme_state = Arc::clone(&state);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(2));
            loop {
                interval.tick().await;
                theme_state.refresh_theme_if_changed();
            }
        });
    }

    let (web_handle, tcp_web_handle) = if !args.no_web {
        let web_listener = bind_web_socket(&args.web_socket).await.unwrap_or_else(|e| {
            error!(socket = %args.web_socket.display(), "failed to bind web socket: {e}");
            std::process::exit(1);
        });
        let web_cfg = Arc::new(WebConfig {
            allowed_parents: state.allowed_parents.clone(),
            allow_dev_unauth: args.allow_dev_unauth_web,
        });
        let unix_h = tokio::spawn(serve_web(web_listener, Arc::clone(&state), Arc::clone(&web_cfg)));
        let tcp_h = (!args.no_local_web).then(|| {
            let tcp_cfg = Arc::new(WebConfig { allowed_parents: Vec::new(), allow_dev_unauth: args.allow_dev_unauth_web });
            tokio::spawn(serve_tcp_web(Arc::clone(&state), tcp_cfg))
        });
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

    tokio::select! {
        _ = serve_ctl(listener, Arc::clone(&state)) => {}
        _ = shutdown_signal() => { info!("shutdown signal received; cleaning up sockets"); }
    }

    if let Some(h) = web_handle { h.abort(); }
    if let Some(h) = tcp_web_handle { h.abort(); }
    let _ = std::fs::remove_file(&args.socket);
    if !args.no_web { let _ = std::fs::remove_file(&args.web_socket); }
    // Without vesperd, nobody is refused.
    let _ = std::fs::remove_file(args.web_socket.with_file_name("no-login"));
}

/// systemd restarts vesperd when this stops for a minute, so a hang neither ends the limits nor keeps
/// refusing sign-ins. The minute first counts from the first finished check, so a slow start is never cut off.
fn tell_systemd_still_working() {
    if let (Some(path), Ok(socket)) = (std::env::var_os("NOTIFY_SOCKET"), std::os::unix::net::UnixDatagram::unbound()) {
        let _ = socket.send_to(b"WATCHDOG_USEC=60000000\nWATCHDOG=1", path);
    }
}

async fn shutdown_signal() {
    let ctrl_c = async { let _ = signal::ctrl_c().await; };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) = signal::unix::signal(signal::unix::SignalKind::terminate()) {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = terminate => {} }
}

/// Returns the time a check counts and the instant the next check measures from.
///
/// Checks count whole seconds, so the leftover fraction carries to the next check instead of
/// being dropped. A gap longer than `max_tick_secs`, such as sleep, is passed on whole for `tick`
/// to discard, and nothing of it carries over.
fn tick_elapsed(last: Instant, now: Instant, max_tick_secs: u64) -> (Duration, Instant) {
    let elapsed = now.saturating_duration_since(last);
    let whole = Duration::from_secs(elapsed.as_secs());
    if whole.as_secs() > max_tick_secs {
        return (elapsed, now);
    }
    (whole, last + whole)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::{ProcessProvider, RunningApp};
    use crate::pair::{PairAnnounceBody, PairPollResponse, compute_commitment, open_pairing_grant};
    use crate::sessions::{SessionInfo, SessionProvider};
    use crate::sync::{apply_spoke_bundle, build_spoke_heartbeat, handle_hub_heartbeat};
    use crate::web::serve_tcp_listener;
    use chrono::{DateTime, FixedOffset, TimeZone, Utc};
    use std::net::SocketAddr;
    use std::path::Path;
    use std::sync::Mutex;
    use tempfile::tempdir;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{TcpListener, TcpStream, UnixStream};
    use vesper_common::auth::PeerIdentity;
    use vesper_common::db::NewGrant;
    use vesper_common::protocol::{ FunTime, WebRuleAction,
        ALL_DAYS_MASK, AppAction, AppMatchType, CandidateAccount, DaySchedule, ErrorCode, Event,
        GrantKind, InstalledApp, MaintAction, MaintJobStatus, PackageSource, Request, RequestKind,
        Response, ResponseData, RewardPreset, SyncHeartbeatRequest, WEEKDAY_MASK, WEEKEND_MASK,
        TimeWindow, WebFilterPolicy,
    };

    const DUMMY_SSH_KEY: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockTestKeyForVesperUnitTests0000000000001 dad@example";

    struct FakeProcessProvider {
        apps: Mutex<Vec<RunningApp>>,
        signals: Mutex<Vec<(u32, bool)>>,
    }
    impl FakeProcessProvider {
        fn new(apps: Vec<RunningApp>) -> Self { Self { apps: Mutex::new(apps), signals: Mutex::new(Vec::new()) } }
    }
    impl ProcessProvider for FakeProcessProvider {
        fn list_user_apps(&self, uids: &[u32]) -> Vec<RunningApp> {
            self.apps.lock().unwrap().iter().filter(|a| uids.contains(&a.uid)).cloned().collect()
        }
        fn list_pids(&self, uid: u32) -> Vec<u32> { self.list_user_apps(&[uid]).iter().map(|a| a.pid).collect() }
        fn terminate_pid(&self, pid: u32, force: bool) -> Result<(), String> {
            self.signals.lock().unwrap().push((pid, force));
            Ok(())
        }
    }

    #[derive(Default)]
    struct FakeProvider {
        sessions: Mutex<Vec<SessionInfo>>,
        locked_ids: Mutex<Vec<String>>,
        /// Accounts whose lingering was turned off, and where logind's marks are.
        unlingered: Mutex<Vec<String>>,
        linger_dir: Option<PathBuf>,
        linger_fails: std::sync::atomic::AtomicBool,
        list_fails: std::sync::atomic::AtomicBool,
    }
    impl FakeProvider {
        fn new(sessions: Vec<SessionInfo>) -> Self { Self { sessions: Mutex::new(sessions), ..Default::default() } }
    }
    impl SessionProvider for FakeProvider {
        fn list_sessions(&self) -> (Vec<SessionInfo>, Option<String>) {
            let fails = self.list_fails.load(std::sync::atomic::Ordering::SeqCst);
            (self.sessions.lock().unwrap().clone(), fails.then(|| "loginctl show-session failed: no answer".into()))
        }
        fn lock_session(&self, session_id: &str) -> Result<(), String> {
            self.locked_ids.lock().unwrap().push(session_id.to_string());
            if let Some(s) = self.sessions.lock().unwrap().iter_mut().find(|s| s.id == session_id) { s.locked = true; }
            Ok(())
        }
        fn log_out(&self, uid: u32) -> Result<(), String> {
            self.sessions.lock().unwrap().retain(|s| s.uid != uid);
            Ok(())
        }
        fn stop_lingering(&self, username: &str) -> Result<(), String> {
            self.unlingered.lock().unwrap().push(username.to_string());
            if self.linger_fails.load(std::sync::atomic::Ordering::SeqCst) {
                return Err("logind didn't answer".into());
            }
            if let Some(dir) = &self.linger_dir {
                let _ = std::fs::remove_file(dir.join(crate::state::linger_file_name(username)));
            }
            Ok(())
        }
    }

    fn test_grant(hub_url: &str, device_name: &str) -> vesper_common::protocol::PairingGrantPayload {
        vesper_common::protocol::PairingGrantPayload { hub_url: hub_url.into(), sync_token: "0123456789abcdef0123456789abcdef".into(), device_name: device_name.into(), kids: vec![], hub_pin: None }
    }

    fn make_state(grace_secs: u64) -> DaemonState {
        let mut s = DaemonState::new(Store::open_in_memory().unwrap(), grace_secs, 30);
        s.dry_run = true;
        s.tray_session = |_, _| None;
        s
    }

    fn enroll(state: &DaemonState, admin: &PeerIdentity, username: &str, uid: u32, display: &str) {
        assert!(matches!(
            state.handle_request(admin, Request::AddChild { username: username.into(), uid: Some(uid), display_name: Some(display.into()) }),
            Response::Ok { data: ResponseData::Child(_) }
        ));
    }

    fn set_daily_limit(state: &DaemonState, admin: &PeerIdentity, username: &str, mins: u32) {
        assert!(matches!(
            state.handle_request(admin, Request::SetSchedule {
                username: username.into(),
                schedules: vec![DaySchedule { day_mask: ALL_DAYS_MASK, daily_limit_mins: Some(mins), allowed_windows: vec![] }],
            }),
            Response::Ok { .. }
        ));
    }

    fn active_session(id: &str, uid: u32, username: &str) -> SessionInfo {
        SessionInfo { id: id.into(), uid, username: username.into(), active: true, locked: false, idle: false, text_console: false, on_screen: true, reports_lock: false }
    }

    async fn raw_unix_http(sock: &Path, req: &str) -> String {
        let mut s = UnixStream::connect(sock).await.unwrap();
        s.write_all(req.as_bytes()).await.unwrap();
        let mut out = Vec::new();
        s.read_to_end(&mut out).await.unwrap();
        String::from_utf8_lossy(&out).into_owned()
    }

    async fn raw_tcp_http(addr: SocketAddr, req: &str) -> String {
        let mut s = TcpStream::connect(addr).await.unwrap();
        s.write_all(req.as_bytes()).await.unwrap();
        let mut out = Vec::new();
        s.read_to_end(&mut out).await.unwrap();
        String::from_utf8_lossy(&out).into_owned()
    }

    fn post_json_req(path: &str, extra_hdr: &str, body: &str) -> String {
        format!("POST {path} HTTP/1.1\r\nHost: localhost\r\n{extra_hdr}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len())
    }

    #[test]
    fn negative_auth_pin_escalation_and_enforcement_flow() {
        let state = make_state(0);
        let (admin, kid) = (PeerIdentity::synthetic(1000, "parent", true), PeerIdentity::synthetic(1001, "leo", false));

        assert!(matches!(state.handle_request(&kid, Request::SetParentPin { pin: "1234".into(), current_pin: None }), Response::Error { code: ErrorCode::Forbidden, .. }));
        enroll(&state, &admin, "leo", 1001, "Leo");
        assert!(matches!(state.handle_request(&admin, Request::SetParentPin { pin: "864297".into(), current_pin: None }), Response::Ok { data: ResponseData::PinUpdated }));
        set_daily_limit(&state, &admin, "leo", 1);

        let req_id = match state.handle_request(&kid, Request::SubmitRequest { kind: RequestKind::MoreTime, target: None, requested_mins: 15, note: Some("One more round".into()) }) {
            Response::Ok { data: ResponseData::Request(r) } => r.id,
            other => panic!("unexpected: {other:?}"),
        };
        assert!(matches!(state.handle_request(&kid, Request::ResolveRequest { request_id: req_id, approve: true, override_mins: None }), Response::Error { code: ErrorCode::Forbidden, .. }));

        let mut rx = state.subscribe();
        for _ in 0..3 {
            assert!(matches!(state.handle_request(&kid, Request::VerifyPinUnlock { pin: "0000".into(), grant_mins: 30, username: None, target: None }), Response::Error { code: ErrorCode::InvalidPin, .. }));
        }
        assert!(matches!(rx.try_recv().expect("SecurityAlert"), Event::SecurityAlert { .. }));
        assert!(matches!(state.handle_request(&kid, Request::VerifyPinUnlock { pin: "864297".into(), grant_mins: 30, username: None, target: None }), Response::Error { code: ErrorCode::RateLimited, .. }));

        let provider = FakeProvider::new(vec![active_session("sess-1", 1001, "leo")]);
        let proc_provider = FakeProcessProvider::new(vec![]);
        let now = FixedOffset::west_opt(7 * 3600).unwrap().with_ymd_and_hms(2026, 12, 3, 15, 0, 0).unwrap();

        state.tick(&provider, &proc_provider, Duration::from_secs(30), now);
        assert!(provider.locked_ids.lock().unwrap().is_empty());
        state.tick(&provider, &proc_provider, Duration::from_secs(30), now);
        assert_eq!(provider.locked_ids.lock().unwrap().as_slice(), &["sess-1"]);

        assert!(matches!(state.handle_request(&admin, Request::GrantTime { username: "leo".into(), kind: GrantKind::ScreenTime, minutes: 30, target: None, reason: Some("Chores done".into()) }), Response::Ok { .. }));
        match state.handle_request(&admin, Request::CheckLogin { username: "leo".into() }) {
            Response::Ok { data: ResponseData::Login(d) } => { assert!(d.managed && d.allowed); }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[tokio::test]
    async fn unix_socket_roundtrip_ping() {
        let dir = tempdir().unwrap();
        let sock = dir.path().join("ctl.sock");
        let state = Arc::new(make_state(15));
        let srv = tokio::spawn(serve_ctl(bind_ctl_socket(&sock).await.unwrap(), state));

        let mut stream = UnixStream::connect(&sock).await.unwrap();
        stream.write_all((serde_json::to_string(&Request::Ping).unwrap() + "\n").as_bytes()).await.unwrap();
        stream.flush().await.unwrap();
        let mut resp_line = String::new();
        BufReader::new(stream).read_line(&mut resp_line).await.unwrap();
        assert!(matches!(serde_json::from_str::<Response>(&resp_line).unwrap(), Response::Ok { data: ResponseData::Pong { .. } }));
        srv.abort();
    }

    #[test]
    fn steam_game_dedup_limit_termination_and_unlock_grant() {
        let mut state = make_state(15);
        state.app_kill_grace_secs = 0;
        let (admin, kid) = (PeerIdentity::synthetic(1000, "parent", true), PeerIdentity::synthetic(1001, "alex", false));
        enroll(&state, &admin, "alex", 1001, "Alex");
        set_daily_limit(&state, &admin, "alex", 240);

        assert!(matches!(state.handle_request(&kid, Request::AddAppRule { username: "alex".into(), label: "Game".into(), match_type: AppMatchType::SteamAppId, match_value: "1091500".into(), action: AppAction::Allow, daily_limit_mins: None, allowed_day_mask: None, allowed_window: None }), Response::Error { code: ErrorCode::Forbidden, .. }));
        assert!(matches!(state.handle_request(&admin, Request::AddAppRule { username: "alex".into(), label: "Space Adventure".into(), match_type: AppMatchType::SteamAppId, match_value: "1091500".into(), action: AppAction::Limit, daily_limit_mins: Some(1), allowed_day_mask: None, allowed_window: None }), Response::Ok { data: ResponseData::AppRule(_) }));

        let sess = FakeProvider::new(vec![active_session("s1", 1001, "alex")]);
        let procs = FakeProcessProvider::new(vec![
            RunningApp::from_metadata(5001, 1001, "wine64-preloader".into(), "wine64-preloader".into(), None, Some("1091500".into()), None),
            RunningApp::from_metadata(5002, 1001, "game-worker".into(), "game-worker".into(), None, Some("1091500".into()), None),
        ]);
        let now = FixedOffset::west_opt(7 * 3600).unwrap().with_ymd_and_hms(2026, 12, 3, 15, 0, 0).unwrap();

        state.tick(&sess, &procs, Duration::from_secs(30), now);
        assert!(procs.signals.lock().unwrap().is_empty());

        let mut rx = state.subscribe();
        state.tick(&sess, &procs, Duration::from_secs(30), now);
        let sigs = procs.signals.lock().unwrap().clone();
        assert_eq!(sigs.len(), 2);
        assert!(sigs.iter().all(|(_, force)| !force));
        let mut saw_blocked = false;
        while let Ok(evt) = rx.try_recv() {
            if matches!(evt, Event::AppBlocked { ref app_key, .. } if app_key == "steam:1091500") { saw_blocked = true; }
        }
        assert!(saw_blocked, "expected AppBlocked event");

        state.tick(&sess, &procs, Duration::from_secs(5), now);
        assert_eq!(procs.signals.lock().unwrap().iter().filter(|(_, f)| *f).count(), 2);

        procs.signals.lock().unwrap().clear();
        state.handle_request(&admin, Request::GrantTime { username: "alex".into(), kind: GrantKind::AppUnlock, minutes: 30, target: Some("steam:1091500".into()), reason: Some("Extra game time".into()) });
        state.tick(&sess, &procs, Duration::from_secs(5), now);
        assert!(procs.signals.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn web_unix_socket_enforces_tailscale_identity_and_serves_pwa() {
        let dir = tempdir().unwrap();
        let sock = dir.path().join("web.sock");
        let state = Arc::new(make_state(15));
        let cfg = Arc::new(WebConfig { allowed_parents: vec!["parent@example.com".into()], allow_dev_unauth: false });
        let task = tokio::spawn(serve_web(bind_web_socket(&sock).await.unwrap(), Arc::clone(&state), cfg));

        assert!(raw_unix_http(&sock, "GET /api/overview HTTP/1.1\r\nHost: local\r\n\r\n").await.starts_with("HTTP/1.1 403"));
        assert!(raw_unix_http(&sock, "GET /api/overview HTTP/1.1\r\nHost: local\r\nTailscale-User-Login: kid@example.com\r\n\r\n").await.starts_with("HTTP/1.1 403"));
        let r3 = raw_unix_http(&sock, "GET / HTTP/1.1\r\nHost: local\r\nTailscale-User-Login: parent@example.com\r\n\r\n").await;
        assert!(r3.starts_with("HTTP/1.1 200 OK") && r3.contains("<title>Vesper</title>"));
        let r4 = raw_unix_http(&sock, &post_json_req("/api/kids", "Tailscale-User-Login: parent@example.com\r\n", r#"{"username":"sam","uid":2005,"display_name":"Sam"}"#)).await;
        assert!(r4.starts_with("HTTP/1.1 200 OK") && r4.contains("\"username\":\"sam\""));
        task.abort();
    }

    /// The copy of a Hub holds every secret of the family.
    #[tokio::test]
    async fn a_hub_moves_only_over_encryption_and_never_for_a_web_page() {
        let dir = tempdir().unwrap();
        let sock = dir.path().join("web.sock");
        let state = Arc::new(make_state(15));
        let cfg = Arc::new(WebConfig { allowed_parents: vec![], allow_dev_unauth: false });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let tasks = [
            tokio::spawn(serve_web(bind_web_socket(&sock).await.unwrap(), Arc::clone(&state), Arc::clone(&cfg))),
            tokio::spawn(serve_tcp_listener(listener, Arc::clone(&state), cfg)),
        ];
        let proof = r#"{"request_id":"r","nonce":"n"}"#;
        let ask = |step: &str, hdr: &str| match step {
            "check" | "moved" => format!("GET /api/move/{step} HTTP/1.1\r\nHost: localhost\r\n{hdr}\r\n"),
            _ => post_json_req(&format!("/api/move/{step}"), hdr, proof),
        };
        for step in ["check", "moved", "version", "start", "confirm", "poll", "copy", "step-down", "cancel"] {
            let refused = |reply: String| reply.starts_with("HTTP/1.1 403") && reply.contains("only over an encrypted connection");
            assert!(refused(raw_tcp_http(addr, &ask(step, "")).await), "{step} over plain home Wi-Fi");
            // Tailscale encrypts what arrives on this socket.
            for page in ["Origin: https://hub.example.ts.net\r\n", "Origin: null\r\n", "Sec-Fetch-Site: same-origin\r\n"] {
                assert!(refused(raw_unix_http(&sock, &ask(step, page)).await), "{step} for a page with {page}");
            }
            assert!(!refused(raw_unix_http(&sock, &ask(step, "")).await), "{step} for another computer");
        }
        tasks.iter().for_each(|t| t.abort());
    }

    #[test]
    fn parents_hear_when_the_pin_is_replaced_without_the_old_one() {
        const CHANGED: &str = "The Parent PIN was changed. If that wasn't you, open Vesper now.";
        const REPLACED: &str = "The Parent PIN was replaced without the old one. If that wasn't you, open Vesper now.";
        let state = make_state(15);
        let admin = PeerIdentity::synthetic(1000, "guardian", true);
        let console = |name: &str| PeerIdentity::synthetic(0, name, true);
        let (owner, wifi) = (console("tailscale:guardian@example.com"), console("local:guardian"));
        let set = |pin: &str, current: Option<&str>| Request::SetParentPin { pin: pin.into(), current_pin: current.map(Into::into) };
        let claim = |pin: &str| Request::ClaimOwner { display_name: None, tailscale_login: Some("guardian@example.com".into()), pin: Some(pin.into()), enable_tailscale: false, https_port: 8443, current_pin: None };
        let mut alerts = state.subscribe_alerts();
        // The alerts that parents get, and what Activity says.
        let mut after = |peer: &PeerIdentity, req: Request| {
            let ok = matches!(state.handle_request(peer, req), Response::Ok { .. });
            let told: Vec<String> = std::iter::from_fn(|| alerts.try_recv().ok()).filter_map(|e| match e { Event::SecurityAlert { action, message, .. } if action == "parent_pin_updated" => Some(message), _ => None }).collect();
            let noted = state.lock_store().recent_audit(1).unwrap().remove(0);
            (ok, told, noted.action == "parent_pin_updated" && noted.severity == vesper_common::protocol::AuditSeverity::Severe, noted.details)
        };

        let (ok, told, severe, _) = after(&admin, claim("482910"));
        assert_eq!((ok, told, severe), (true, vec![], false), "a new Hub's first PIN");
        for (peer, req) in [(&wifi, set("739201", Some("482910"))), (&owner, set("264813", Some("739201"))), (&admin, set("482910", Some("264813")))] {
            let (ok, told, severe, _) = after(peer, req);
            assert_eq!((ok, told, severe), (true, vec![CHANGED.to_string()], false), "with the old PIN, {}", peer.username);
        }
        let by_owner = "the owner (guardian@example.com) replaced the Parent PIN over Tailscale without the old one";
        let by_admin = "an administrator (guardian) replaced the Parent PIN at the Hub computer without the old one";
        for (peer, req, details) in [(&owner, set("739201", None), by_owner), (&owner, set("264813", Some("000000")), by_owner), (&owner, claim("482910"), by_owner), (&admin, set("739201", None), by_admin), (&admin, claim("264813"), by_admin)] {
            assert_eq!(after(peer, req), (true, vec![REPLACED.to_string()], true, details.to_string()));
        }
        assert_eq!(after(&wifi, set("111111", None)).1, Vec::<String>::new(), "a refused change");
    }

    #[test]
    fn a_hub_promises_a_phone_only_where_phones_can_open_it() {
        let (admin, alex) = (PeerIdentity::synthetic(1000, "guardian", true), PeerIdentity::synthetic(1001, "alex", false));
        // A Hub that has never had a device paired still counts as Standalone.
        for role in [SyncRole::Hub, SyncRole::Standalone] {
            let mut state = make_state(15);
            state.sync.role = role;
            enroll(&state, &admin, "alex", 1001, "Alex");
            let phone = || match state.handle_request(&alex, Request::GetStatus { username: None }) {
                Response::Ok { data: ResponseData::Status { phone_can_approve, .. } } => phone_can_approve,
                other => panic!("unexpected: {other:?}"),
            };
            assert!(!phone(), "{role:?}: only this computer can open the console");
            state.on_tailscale.store(true, std::sync::atomic::Ordering::Relaxed);
            assert!(phone(), "{role:?}: over Tailscale");
            state.on_tailscale.store(false, std::sync::atomic::Ordering::Relaxed);
            state.handle_request(&admin, Request::SetParentPin { pin: "482910".into(), current_pin: None });
            assert!(matches!(state.handle_request(&admin, Request::SetLanWeb { enabled: true, port: Some(8480) }), Response::Ok { .. }));
            assert_eq!(state.effective_sync_role(), role);
            assert!(phone(), "{role:?}: over home Wi-Fi");
        }
    }

    #[test]
    fn an_erased_computer_that_stays_a_hub_keeps_its_owner() {
        let admin = PeerIdentity::synthetic(1000, "guardian", true);
        for (role, kept) in [(SyncRole::Hub, true), (SyncRole::Standalone, false)] {
            let mut state = make_state(15);
            state.sync.role = role;
            enroll(&state, &admin, "alex", 1001, "Alex");
            state.handle_request(&admin, Request::ClaimOwner { display_name: None, tailscale_login: Some("guardian@example.com".into()), pin: Some("482910".into()), enable_tailscale: false, https_port: 8443, current_pin: None });
            state.start_over("guardian").unwrap();
            assert_eq!((state.get_owner().is_some(), state.has_parent_pin()), (kept, kept), "{role:?}");
            assert!(state.children_here().is_empty());
        }
    }

    #[test]
    fn owner_onboarding_guards_ownership_and_prevents_self_enrollment() {
        let state = make_state(15);
        let (admin1, admin2, kid) = (PeerIdentity::synthetic(1000, "guardian", true), PeerIdentity::synthetic(1005, "otheradmin", true), PeerIdentity::synthetic(1001, "alex", false));

        assert!(matches!(state.handle_request(&kid, Request::ClaimOwner { display_name: None, tailscale_login: None, pin: None, enable_tailscale: false, https_port: 8443, current_pin: None }), Response::Error { code: ErrorCode::Forbidden, .. }));
        match state.handle_request(&admin1, Request::ClaimOwner { display_name: Some("Primary Guardian".into()), tailscale_login: Some("guardian@example.com".into()), pin: Some("482955".into()), enable_tailscale: false, https_port: 8443, current_pin: None }) {
            Response::Ok { data: ResponseData::SetupStatus(st) } => {
                assert!(st.pin_configured);
                let o = st.owner.expect("owner set");
                assert_eq!((o.username.as_str(), o.display_name.as_str(), o.tailscale_login.as_deref()), ("guardian", "Primary Guardian", Some("guardian@example.com")));
            }
            other => panic!("unexpected: {other:?}"),
        }
        assert!(matches!(state.handle_request(&admin1, Request::AddChild { username: "guardian".into(), uid: Some(1000), display_name: None }), Response::Error { code: ErrorCode::BadRequest, .. }));
        assert!(matches!(state.handle_request(&admin2, Request::ClaimOwner { display_name: Some("Hijacker".into()), tailscale_login: None, pin: None, enable_tailscale: false, https_port: 8443, current_pin: None }), Response::Error { code: ErrorCode::Forbidden, .. }));
    }

    #[tokio::test]
    async fn being_signed_in_is_not_enough_to_change_the_pin_or_owner() {
        let state = Arc::new(make_state(15));
        let admin = PeerIdentity::synthetic(1000, "guardian", true);
        let peer = |name: &str| PeerIdentity::synthetic(0, name, true);
        let (owner, other) = (peer("tailscale:guardian@example.com"), peer("tailscale:robin@example.com"));
        let set_pin = |pin: &str, current: Option<&str>| Request::SetParentPin { pin: pin.into(), current_pin: current.map(Into::into) };
        let claim = |login: Option<&str>, pin: Option<&str>, current: Option<&str>| Request::ClaimOwner { display_name: Some("Jordan".into()), tailscale_login: login.map(Into::into), pin: pin.map(Into::into), enable_tailscale: false, https_port: 8443, current_pin: current.map(Into::into) };
        let code = |resp: Response| match resp { Response::Ok { .. } => None, Response::Error { code, .. } => Some(code) };
        let as_peer = |p: &PeerIdentity, req: Request| code(state.handle_request(p, req));

        let token = match state.handle_request(&admin, Request::CreateGuardianToken { label: "Desk PC".into() }) {
            Response::Ok { data: ResponseData::GuardianTokenCreated { token, .. } } => token,
            other => panic!("expected GuardianTokenCreated, got {other:?}"),
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(serve_tcp_listener(listener, Arc::clone(&state), Arc::new(WebConfig { allowed_parents: vec![], allow_dev_unauth: false })));
        let auth = format!("Authorization: Bearer {token}\r\n");
        // What a parent's computer sends.
        let rpc = async |req: Request| {
            let resp = raw_tcp_http(addr, &post_json_req("/api/rpc", &auth, &serde_json::to_string(&req).unwrap())).await;
            code(serde_json::from_str(resp.split_once("\r\n\r\n").unwrap().1).unwrap())
        };

        // An owner without a PIN: only the owner's own Tailscale login, or somebody at the Hub, counts.
        assert_eq!(as_peer(&admin, claim(Some("guardian@example.com"), None, None)), None);
        for req in [set_pin("482910", None), claim(None, Some("482910"), None), claim(Some("robin@example.com"), None, None), set_pin("482910", Some("482910"))] {
            assert_eq!(rpc(req.clone()).await, Some(ErrorCode::Forbidden), "{req:?}");
        }
        for p in [&other, &peer("local:token:Desk PC"), &peer("local:tailscale:robin@example.com")] {
            assert_eq!(as_peer(p, set_pin("482910", None)), Some(ErrorCode::Forbidden), "{p:?}");
            assert_eq!(state.export_hub(p, &Default::default()).unwrap_err().0, 403);
        }
        assert!(!state.has_parent_pin());
        assert!(state.export_hub(&owner, &Default::default()).is_ok());
        assert_eq!(rpc(claim(None, None, None)).await, None, "a new display name needs no proof");
        let saved = state.get_owner().unwrap();
        assert_eq!((saved.display_name.as_str(), saved.username.as_str(), saved.tailscale_login.as_deref()), ("Jordan", "guardian", Some("guardian@example.com")));
        assert_eq!(as_peer(&peer("local:guardian"), set_pin("482910", None)), None, "the console at the Hub chooses the first PIN");

        let mut alerts = state.subscribe_alerts();
        // With a PIN, everyone away from the Hub needs it. Leaving it out isn't a wrong guess, so it never locks.
        for _ in 0..2 {
            for req in [set_pin("111111", None), claim(None, Some("111111"), None), claim(Some("robin@example.com"), None, None)] {
                assert_eq!(rpc(req.clone()).await, Some(ErrorCode::InvalidPin), "{req:?}");
            }
            for p in [&other, &peer("local:guardian"), &peer("token:guardian@example.com"), &peer("local:tailscale:guardian@example.com")] {
                assert_eq!(as_peer(p, set_pin("111111", None)), Some(ErrorCode::InvalidPin), "{p:?}");
            }
            assert_eq!(as_peer(&owner, claim(Some("robin@example.com"), None, None)), Some(ErrorCode::InvalidPin));
            assert_eq!(state.export_hub(&owner, &Default::default()).unwrap_err().0, 428);
        }
        assert_eq!(rpc(set_pin("111111", Some("000000"))).await, Some(ErrorCode::InvalidPin));
        assert_eq!(as_peer(&owner, set_pin("482910", None)), None, "the owner's phone replaces a forgotten PIN over Tailscale");
        assert_eq!(rpc(claim(Some("robin@example.com"), None, Some("482910"))).await, None);
        assert_eq!(state.get_owner().unwrap().tailscale_login.as_deref(), Some("robin@example.com"));
        assert_eq!(rpc(set_pin("739201", Some("482910"))).await, None);
        assert!(state.check_parent_pin("739201", None).is_ok());
        assert_eq!(as_peer(&admin, set_pin("264813", None)), None, "an administrator at the Hub needs no PIN");
        let mut told = vec![];
        while let Ok(Event::SecurityAlert { action, .. }) = alerts.try_recv() {
            if action != "web_pin_failed" { told.push(action); }
        }
        assert_eq!(told, ["parent_pin_updated", "owner_claimed", "parent_pin_updated", "parent_pin_updated"], "every parent hears of a change, and not of a refused one");
        srv.abort();

        // A new Hub has nobody to ask. Once it has a PIN, claiming it takes that PIN.
        let new_hub = make_state(15);
        assert_eq!(code(new_hub.handle_request(&owner, set_pin("482910", None))), None);
        assert_eq!(code(new_hub.handle_request(&other, claim(None, None, None))), Some(ErrorCode::InvalidPin));
        assert_eq!(code(new_hub.handle_request(&owner, claim(None, None, Some("482910")))), None);
        assert_eq!(new_hub.get_owner().unwrap().tailscale_login.as_deref(), Some("guardian@example.com"));
    }

    #[test]
    fn remote_gliff_key_sync_and_session_lifecycle() {
        let tmp = tempdir().unwrap();
        let mut state = make_state(15);
        state.remote_keys_dir = tmp.path().to_path_buf();
        let (admin, kid) = (PeerIdentity::synthetic(1000, "guardian", true), PeerIdentity::synthetic(1001, "alex", false));
        enroll(&state, &admin, "alex", 1001, "Alex");

        assert!(matches!(state.handle_request(&kid, Request::AddRemoteKey { label: "Dad".into(), public_key: DUMMY_SSH_KEY.into() }), Response::Error { code: ErrorCode::Forbidden, .. }));
        assert!(matches!(state.handle_request(&kid, Request::SetChildRemote { username: "alex".into(), enabled: true }), Response::Error { code: ErrorCode::Forbidden, .. }));
        let key_id = match state.handle_request(&admin, Request::AddRemoteKey { label: "Dad".into(), public_key: DUMMY_SSH_KEY.into() }) {
            Response::Ok { data: ResponseData::RemoteKey(k) } => { assert_eq!(k.label, "Dad"); k.id }
            other => panic!("unexpected: {other:?}"),
        };

        let key_file = tmp.path().join("alex");
        assert!(!key_file.exists());
        assert!(matches!(state.handle_request(&kid, Request::RemoteSessionStart { guardian_name: "Dad".into(), peer: Some("100.64.0.10".into()) }), Response::Error { code: ErrorCode::Forbidden, .. }));
        assert!(matches!(state.handle_request(&admin, Request::SetChildRemote { username: "alex".into(), enabled: true }), Response::Ok { data: ResponseData::RemoteChildUpdated { enabled: true, .. } }));
        let rendered = std::fs::read_to_string(&key_file).expect("authorized_keys written");
        assert!(rendered.contains("restrict,command=\"/usr/bin/vesper-remote-gliff --label 'Dad'\"") && rendered.contains("AAAAC3NzaC1lZDI1NTE5AAAAIMockTestKeyForVesperUnitTests0000000000001"));

        let mut events = state.subscribe();
        assert!(matches!(state.handle_request(&kid, Request::RemoteSessionStart { guardian_name: "Dad".into(), peer: Some("100.64.0.10".into()) }), Response::Ok { data: ResponseData::RemoteSessionRecorded { active: true, .. } }));
        match events.try_recv().expect("start event") {
            Event::RemoteSessionChanged { child_uid: 1001, username, active: true, guardian_name, peer } => {
                assert_eq!((username.as_str(), guardian_name.as_str(), peer.as_deref()), ("alex", "Dad", Some("100.64.0.10")));
            }
            other => panic!("unexpected: {other:?}"),
        }
        match state.handle_request(&kid, Request::GetStatus { username: None }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => {
                assert!(children[0].remote_enabled && children[0].active_remote_session.as_ref().unwrap().guardian_name == "Dad");
            }
            other => panic!("unexpected: {other:?}"),
        }
        assert!(matches!(state.handle_request(&kid, Request::RemoteSessionEnd { guardian_name: "Dad".into(), peer: Some("100.64.0.10".into()) }), Response::Ok { data: ResponseData::RemoteSessionRecorded { active: false, .. } }));
        assert!(matches!(events.try_recv().expect("end event"), Event::RemoteSessionChanged { active: false, .. }));

        assert!(matches!(state.handle_request(&admin, Request::SetChildRemote { username: "alex".into(), enabled: false }), Response::Ok { data: ResponseData::RemoteChildUpdated { enabled: false, .. } }));
        assert!(!key_file.exists());
        assert!(matches!(state.handle_request(&kid, Request::RemoteSessionStart { guardian_name: "Dad".into(), peer: None }), Response::Error { code: ErrorCode::Forbidden, .. }));

        // Two parents view at once. When one leaves, the child still sees the other.
        let viewer = || match state.handle_request(&kid, Request::GetStatus { username: None }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => children[0].active_remote_session.as_ref().map(|s| s.guardian_name.clone()),
            other => panic!("unexpected: {other:?}"),
        };
        let view = |start: bool, who: &str| {
            let (guardian_name, peer) = (who.to_string(), None);
            assert!(matches!(state.handle_request(&kid, if start { Request::RemoteSessionStart { guardian_name, peer } } else { Request::RemoteSessionEnd { guardian_name, peer } }), Response::Ok { .. }));
        };
        let turn = |on| state.lock_store().set_child_remote_enabled(1001, on).unwrap();
        turn(true);
        view(true, "Dad");
        view(true, "Mom");
        view(false, "Mom");
        assert_eq!(viewer().as_deref(), Some("Dad"));

        // Vesper keeps the latest eight, so the one that ends below is the last.
        (0..9).for_each(|_| view(true, "Dad"));
        (0..7).for_each(|_| view(false, "Dad"));
        assert_eq!(viewer().as_deref(), Some("Dad"));

        // A child can't fill Activity by reporting views without end.
        (0..60).for_each(|_| { view(true, "Dad"); view(false, "Dad"); });
        let listed = state.lock_store().recent_audit(500).unwrap().iter().filter(|e| e.action.starts_with("remote_session_")).count();
        assert_eq!(listed, 40);

        // A view that was open when a parent turned access off still takes its notice down.
        turn(false);
        view(false, "Dad");
        assert_eq!(viewer(), None);
        assert!(matches!(state.handle_request(&admin, Request::RemoveRemoteKey { key_id }), Response::Ok { data: ResponseData::RemoteKeyRemoved { .. } }));
    }

    #[test]
    fn maint_job_auth_local_dry_run_and_hub_spoke_dispatch() {
        let (hub_tmp, spoke_tmp) = (tempdir().unwrap(), tempdir().unwrap());
        let (mut hub, mut spoke) = (make_state(15), make_state(15));
        hub.maint_dir = hub_tmp.path().to_path_buf();
        hub.sync.role = SyncRole::Hub; hub.sync.device_id = "hub-host".into(); hub.sync.device_name = "Parent Desktop".into();
        spoke.maint_dir = spoke_tmp.path().to_path_buf();
        spoke.sync.role = SyncRole::Spoke; spoke.sync.device_id = "kids-laptop".into(); spoke.sync.device_name = "Kids Laptop".into();
        let (admin, kid) = (PeerIdentity::synthetic(1000, "guardian", true), PeerIdentity::synthetic(1001, "alex", false));

        assert!(matches!(hub.handle_request(&kid, Request::GetMaintStatus), Response::Error { code: ErrorCode::Forbidden, .. }));
        assert!(matches!(hub.handle_request(&kid, Request::RunMaintJob { device_id: None, action: MaintAction::SystemUpdate, source: None, package_name: None }), Response::Error { code: ErrorCode::Forbidden, .. }));
        assert!(matches!(hub.handle_request(&admin, Request::RunMaintJob { device_id: None, action: MaintAction::InstallPackage, source: Some(PackageSource::System), package_name: Some("vlc; rm -rf /".into()) }), Response::Error { code: ErrorCode::BadRequest, .. }));
        assert!(matches!(hub.handle_request(&admin, Request::RunMaintJob { device_id: None, action: MaintAction::InstallPackage, source: Some(PackageSource::Flatpak), package_name: Some("not-reverse-dns".into()) }), Response::Error { code: ErrorCode::BadRequest, .. }));

        let local_job_id = match hub.handle_request(&admin, Request::RunMaintJob { device_id: None, action: MaintAction::InstallPackage, source: Some(PackageSource::System), package_name: Some("blender".into()) }) {
            Response::Ok { data: ResponseData::MaintJob(j) } => { assert_eq!(j.status, MaintJobStatus::Succeeded); assert_eq!(j.package_name.as_deref(), Some("blender")); j.id }
            other => panic!("unexpected: {other:?}"),
        };
        assert!(matches!(hub.handle_request(&admin, Request::GetMaintJobLog { job_id: local_job_id }), Response::Ok { data: ResponseData::MaintJob(j) } if j.status == MaintJobStatus::Succeeded));

        apply_spoke_bundle(&spoke, handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap()).unwrap();
        let spoke_job_id = match hub.handle_request(&admin, Request::RunMaintJob { device_id: Some("kids-laptop".into()), action: MaintAction::InstallPackage, source: Some(PackageSource::Flatpak), package_name: Some("org.gimp.GIMP".into()) }) {
            Response::Ok { data: ResponseData::MaintJob(j) } => { assert_eq!((j.status, j.device_id.as_str()), (MaintJobStatus::Queued, "kids-laptop")); j.id }
            other => panic!("unexpected: {other:?}"),
        };

        let resp2 = handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap();
        assert_eq!(resp2.pending_maint_jobs.len(), 1);
        assert_eq!(resp2.pending_maint_jobs[0].id, spoke_job_id);
        apply_spoke_bundle(&spoke, resp2).unwrap();

        crate::maint::poll_local_maint_jobs(&spoke);
        let resp3 = handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap();
        assert!(resp3.pending_maint_jobs.is_empty());
        assert!(matches!(hub.handle_request(&admin, Request::GetMaintJobLog { job_id: spoke_job_id }), Response::Ok { data: ResponseData::MaintJob(j) } if j.status == MaintJobStatus::Succeeded && j.exit_code == Some(0)));

        // Laptops up to 0.18.3 can't parse a health check, so the Hub must never queue one for them.
        let health_check = || hub.handle_request(&admin, Request::RunMaintJob { device_id: Some("kids-laptop".into()), action: MaintAction::HealthCheck, source: None, package_name: None });
        let sync_as = |version: &str| {
            let mut hb = build_spoke_heartbeat(&spoke);
            hb.version = version.into();
            handle_hub_heartbeat(&hub, hb, None).unwrap()
        };
        sync_as("0.18.3");
        assert!(matches!(health_check(), Response::Error { code: ErrorCode::BadRequest, .. }));
        assert!(sync_as("0.18.3").pending_maint_jobs.is_empty());
        sync_as("0.19.0");
        let check_id = match health_check() {
            Response::Ok { data: ResponseData::MaintJob(j) } => j.id,
            other => panic!("unexpected: {other:?}"),
        };
        apply_spoke_bundle(&spoke, sync_as("0.19.0")).unwrap();
        crate::maint::poll_local_maint_jobs(&spoke);
        sync_as("0.19.0");
        assert!(matches!(hub.handle_request(&admin, Request::GetMaintJobLog { job_id: check_id }), Response::Ok { data: ResponseData::MaintJob(j) } if j.status == MaintJobStatus::Succeeded && j.log_tail.contains("Shared AI key: not saved in Vesper")));

        // A second laptop with the same name makes the name ambiguous, so only the ID may pick a target.
        let reboot = |target: &str| hub.handle_request(&admin, Request::RunMaintJob { device_id: Some(target.into()), action: MaintAction::Reboot, source: None, package_name: None });
        assert!(matches!(reboot("Kids Laptop"), Response::Ok { data: ResponseData::MaintJob(j) } if j.device_id == "kids-laptop"));
        assert!(matches!(reboot("Parent Desktop"), Response::Ok { data: ResponseData::MaintJob(j) } if j.device_id == "hub-host"));
        let mut twin = make_state(15);
        twin.sync.role = SyncRole::Spoke; twin.sync.device_id = "kids-laptop-2".into(); twin.sync.device_name = "Kids Laptop".into();
        handle_hub_heartbeat(&hub, build_spoke_heartbeat(&twin), None).unwrap();
        assert!(matches!(reboot("Kids Laptop"), Response::Error { code: ErrorCode::BadRequest, .. }));
        assert!(matches!(reboot("kids-laptop-2"), Response::Ok { data: ResponseData::MaintJob(j) } if j.device_id == "kids-laptop-2"));
    }

    #[test]
    fn a_vesper_update_waits_while_a_blocked_child_is_signed_in() {
        let (hub_tmp, spoke_tmp) = (tempdir().unwrap(), tempdir().unwrap());
        let (mut hub, mut spoke) = (make_state(15), make_state(15));
        hub.maint_dir = hub_tmp.path().to_path_buf();
        hub.sync.role = SyncRole::Hub;
        spoke.maint_dir = spoke_tmp.path().to_path_buf();
        spoke.sync.role = SyncRole::Spoke; spoke.sync.device_id = "kids-laptop".into(); spoke.sync.device_name = "Kids Laptop".into();
        let admin = PeerIdentity::synthetic(1000, "guardian", true);
        enroll(&hub, &admin, "alex", 1001, "Alex");
        set_daily_limit(&hub, &admin, "alex", 1440);
        let omarchy = std::cell::Cell::new(true);
        let sent = |signed_in: &[&str]| {
            let mut hb = build_spoke_heartbeat(&spoke);
            hb.active_users = signed_in.iter().map(|u| u.to_string()).collect();
            hb.maint_status.as_mut().unwrap().is_omarchy = omarchy.get();
            let jobs = handle_hub_heartbeat(&hub, hb, None).unwrap().pending_maint_jobs;
            jobs.into_iter().map(|j| j.package_name.unwrap_or_else(|| format!("{:?}", j.action))).collect::<Vec<_>>()
        };
        sent(&[]);
        for (action, source, package) in [
            (MaintAction::InstallPackage, Some(PackageSource::System), Some("vesper")),
            (MaintAction::SystemUpdate, None, None),
            (MaintAction::InstallPackage, Some(PackageSource::System), Some("vlc")),
        ] {
            let run = Request::RunMaintJob { device_id: Some("kids-laptop".into()), action, source, package_name: package.map(Into::into) };
            assert!(matches!(hub.handle_request(&admin, run), Response::Ok { .. }));
        }
        let all = ["vesper", "SystemUpdate", "vlc"];
        assert_eq!(sent(&["alex"]), all, "a child who may use the computer holds nothing up");

        let lock = |until| hub.lock_store().set_manual_lock(1001, until).unwrap();
        lock(Some(Utc::now() + chrono::Duration::hours(1)));
        assert_eq!(sent(&["alex"]), ["vlc"], "the lock screen has to stay confirmed");
        assert_eq!(sent(&["guardian"]), all, "only a blocked child counts");
        assert_eq!(sent(&[]), all, "nobody is signed in");
        assert_eq!(sent(&["alex"]), ["vlc"], "a later sign-in holds them back again");
        lock(None);
        assert_eq!(sent(&["alex"]), all, "the updates are still waiting");

        // A parent sees whom each update waits for, and can send one anyway.
        lock(Some(Utc::now() + chrono::Duration::hours(1)));
        sent(&["alex"]);
        let waiting = || {
            let jobs = hub.build_maint_overview().jobs;
            jobs.into_iter().filter_map(|j| j.waits_for.map(|w| (j.action, w.child, j.id))).collect::<Vec<_>>()
        };
        let now = waiting();
        assert_eq!(now.iter().map(|(a, child, _)| (*a, child.as_str())).collect::<Vec<_>>(), [(MaintAction::SystemUpdate, "Alex"), (MaintAction::InstallPackage, "Alex")]);
        let vesper = Request::SendMaintJobNow { job_id: now[1].2.clone() };
        assert!(matches!(hub.handle_request(&PeerIdentity::synthetic(1001, "alex", false), vesper.clone()), Response::Error { code: ErrorCode::Forbidden, .. }));
        assert_eq!(waiting().len(), 2, "a child can't send it");
        assert!(matches!(hub.handle_request(&admin, vesper), Response::Ok { .. }));
        assert_eq!(waiting().len(), 1);
        assert_eq!(sent(&["alex"]), ["vesper", "vlc"], "only the one the parent sent");

        // Only Omarchy logs a child out when the lock screen is missing.
        omarchy.set(false);
        assert_eq!(sent(&["alex"]), all);
        omarchy.set(true);
        assert_eq!(sent(&["alex"]), ["vesper", "vlc"]);

        // Being blocked for days doesn't keep an update away.
        let queued_for = |mins: i64| {
            let mut job = hub.lock_store().get_maint_job(&now[0].2).unwrap().unwrap();
            job.id = format!("queued-{mins}");
            job.created_at = Utc::now() - chrono::Duration::minutes(mins);
            hub.lock_store().create_maint_job(&job).unwrap();
        };
        queued_for(12 * 60 - 5);
        assert_eq!(sent(&["alex"]), ["vesper", "vlc"], "not yet 12 hours");
        queued_for(12 * 60 + 5);
        assert_eq!(sent(&["alex"]), ["SystemUpdate", "vesper", "vlc"], "after 12 hours it goes out");
    }

    #[tokio::test]
    async fn local_tcp_auth_lan_toggle_and_hub_gliff_sync() {
        let (hub_tmp, spoke_tmp) = (tempdir().unwrap(), tempdir().unwrap());
        let mut hub_state = make_state(15);
        hub_state.remote_keys_dir = hub_tmp.path().to_path_buf();
        let hub = Arc::new(hub_state);
        let (admin, kid) = (PeerIdentity::synthetic(1000, "guardian", true), PeerIdentity::synthetic(1001, "alex", false));

        for req in [Request::IssueWebTicket, Request::SetLanWeb { enabled: true, port: None }, Request::PrepareHubPairing { device_name: None, kids: vec![] }] {
            assert!(matches!(hub.handle_request(&kid, req), Response::Error { code: ErrorCode::Forbidden, .. }));
        }
        assert!(matches!(hub.handle_request(&admin, Request::SetLanWeb { enabled: true, port: Some(8480) }), Response::Error { code: ErrorCode::PinNotConfigured, .. }));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(serve_tcp_listener(listener, Arc::clone(&hub), Arc::new(WebConfig { allowed_parents: vec![], allow_dev_unauth: false })));

        assert!(raw_tcp_http(addr, "GET /api/overview HTTP/1.1\r\nHost: localhost\r\n\r\n").await.starts_with("HTTP/1.1 401 Unauthorized"));
        let ticket = match hub.handle_request(&admin, Request::IssueWebTicket) {
            Response::Ok { data: ResponseData::WebTicket { ticket, .. } } => ticket,
            other => panic!("unexpected: {other:?}"),
        };
        let t_req = post_json_req("/api/auth/ticket", "", &format!("{{\"ticket\":\"{ticket}\"}}"));
        let r_ex = raw_tcp_http(addr, &t_req).await;
        assert!(r_ex.starts_with("HTTP/1.1 200 OK"));
        let cookie = r_ex.lines().find_map(|l| l.strip_prefix("Set-Cookie: ")).and_then(|v| v.split(';').next()).expect("Set-Cookie").to_string();
        assert!(raw_tcp_http(addr, &t_req).await.starts_with("HTTP/1.1 401 Unauthorized"));

        let ov_req = format!("GET /api/overview HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\n\r\n");
        let r_ok = raw_tcp_http(addr, &ov_req).await;
        assert!(r_ok.starts_with("HTTP/1.1 200 OK") && r_ok.contains("\"auth_mode\":\"cookie\""));

        assert!(matches!(hub.handle_request(&admin, Request::SetParentPin { pin: "482910".into(), current_pin: None }), Response::Ok { data: ResponseData::PinUpdated }));
        assert!(raw_tcp_http(addr, &ov_req).await.starts_with("HTTP/1.1 401 Unauthorized"));
        assert!(matches!(hub.handle_request(&admin, Request::SetLanWeb { enabled: true, port: Some(8480) }), Response::Ok { data: ResponseData::SetupStatus(st) } if st.web_access.lan_enabled));
        assert!(raw_tcp_http(addr, &post_json_req("/api/auth/login", "", "{\"pin\":\"000000\"}")).await.starts_with("HTTP/1.1 401 Unauthorized"));
        assert!(raw_tcp_http(addr, &post_json_req("/api/auth/login", "", "{\"pin\":\"482910\"}")).await.starts_with("HTTP/1.1 200 OK"));

        let sync_token = match hub.handle_request(&admin, Request::PrepareHubPairing { device_name: None, kids: vec![] }) {
            Response::Ok { data: ResponseData::HubPairing { sync_token, .. } } => { assert!(sync_token.len() >= 32); sync_token }
            other => panic!("unexpected: {other:?}"),
        };
        assert!(sync_token.starts_with("vsk_"), "a setup command carries a key for one new computer");
        assert!(hub.effective_sync_role() == SyncRole::Hub && hub.effective_sync_token().is_some());

        enroll(&hub, &admin, "alex", 1001, "Alex");
        assert!(matches!(hub.handle_request(&admin, Request::AddRemoteKey { label: "Dad".into(), public_key: DUMMY_SSH_KEY.into() }), Response::Ok { .. }));
        assert!(matches!(hub.handle_request(&admin, Request::SetChildRemote { username: "alex".into(), enabled: true }), Response::Ok { .. }));

        let mut spoke = make_state(15);
        spoke.remote_keys_dir = spoke_tmp.path().to_path_buf();
        spoke.sync.role = SyncRole::Spoke; spoke.sync.device_id = "alex-laptop".into(); spoke.sync.device_name = "Alex Laptop".into();
        enroll(&spoke, &admin, "alex", 1001, "Alex");
        apply_spoke_bundle(&spoke, handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap()).unwrap();
        assert!(std::fs::read_to_string(spoke_tmp.path().join("alex")).unwrap().contains("vesper-remote-gliff --label 'Dad'"));
        srv.abort();
    }

    #[tokio::test]
    async fn spoke_discovery_gliff_routing_and_device_management() {
        let hub = Arc::new(make_state(15));
        let admin = PeerIdentity::synthetic(1000, "guardian", true);
        enroll(&hub, &admin, "alex", 1001, "Alex");
        let token1 = match hub.handle_request(&admin, Request::PrepareHubPairing { device_name: None, kids: vec![] }) {
            Response::Ok { data: ResponseData::HubPairing { sync_token, .. } } => sync_token,
            other => panic!("unexpected: {other:?}"),
        };

        let resp = handle_hub_heartbeat(&hub, SyncHeartbeatRequest {
            device_id: "alex-laptop".into(), device_name: "Alex Laptop".into(), version: "0.5.0".into(),
            platform: Default::default(),
            usage_today: vec![], pending_requests: vec![], maint_status: None, maint_job_updates: vec![],
            ssh_host: Some("alex-laptop.example.ts.net".into()), lan_ip: Some("192.168.1.55".into()),
            active_users: vec!["alex".into()], local_users: vec![], gliff_ready: true, remote_needs: None, remote_host_key: None,
            installed_apps: vec![InstalledApp { label: "Hades II".into(), match_type: AppMatchType::SteamAppId, match_value: "1145350".into(), source: "steam".into(), category: Some("games".into()), device_name: None }],
            bank_redemptions: vec![],
            app_usage_today: vec![],
            recent_events: vec![],
            web_usage_today: vec![],
            recent_web_visits: vec![],
            pin_unlocks: vec![],
            local_ai_check: None, remote_views: vec![],
            hub_term: None, login_gate: None, sessions_unreadable: false, admin_children: vec![], input_children: vec![], locks_on: None,
        }, None).unwrap();

        match hub.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => {
                assert!(children[0].online);
                assert_eq!(children[0].active_device_name.as_deref(), Some("Alex Laptop"));
                assert_eq!(children[0].active_ssh_host.as_deref(), Some("alex-laptop.example.ts.net"));
            }
            other => panic!("unexpected: {other:?}"),
        }
        for host in ["alex laptop", "alex;laptop", "-alex", "alex$laptop", "alex\nlaptop"] {
            let body = serde_json::json!({ "device_id": "alex-laptop", "device_name": "Alex Laptop", "version": "0.18.15", "usage_today": [], "active_users": ["alex"], "ssh_host": host, "lan_ip": host });
            handle_hub_heartbeat(&hub, serde_json::from_value(body).unwrap(), None).unwrap();
            match hub.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) {
                Response::Ok { data: ResponseData::Status { children, .. } } => assert_eq!((children[0].online, children[0].active_ssh_host.as_deref()), (true, None), "{host:?}"),
                other => panic!("unexpected: {other:?}"),
            }
        }
        // Devices paired earlier keep syncing under any ID they already have.
        for id in ["alex-laptop-db23a8", "android-9774d56d682e", "alex's laptop"] {
            let body = serde_json::json!({ "device_id": id, "device_name": "Alex Laptop", "version": "0.18.15", "usage_today": [] });
            handle_hub_heartbeat(&hub, serde_json::from_value(body).unwrap(), None).unwrap();
            assert!(hub.lock_store().is_sync_device(id).unwrap(), "{id}");
            assert!(hub.lock_store().remove_sync_device(id).unwrap());
        }
        match hub.handle_request(&admin, Request::DiscoverApps) {
            Response::Ok { data: ResponseData::InstalledApps { apps } } => {
                let hades = apps.iter().find(|a| a.match_value == "1145350").expect("spoke Steam game");
                assert_eq!((hades.label.as_str(), hades.device_name.as_deref()), ("Hades II", Some("Alex Laptop")));
            }
            other => panic!("unexpected: {other:?}"),
        }

        let token2 = match hub.handle_request(&admin, Request::RotateSyncToken) {
            Response::Ok { data: ResponseData::HubPairing { sync_token, .. } } => sync_token,
            other => panic!("unexpected: {other:?}"),
        };
        assert_ne!(token1, token2);
        assert!(matches!(hub.handle_request(&admin, Request::RemoveSyncDevice { device_id: "alex-laptop".into() }), Response::Ok { data: ResponseData::SyncDeviceRemoved { .. } }));
        assert!(hub.lock_store().device_left_shared_key("alex-laptop").unwrap(), "a removed device cannot sync back in without pairing again");
        assert!(matches!(hub.handle_request(&admin, Request::SyncStatus), Response::Ok { data: ResponseData::SyncStatus { devices, .. } } if devices.is_empty()));
        apply_spoke_bundle(&make_state(15), resp).unwrap();
    }

    #[tokio::test]
    async fn family_pause_focus_mode_coguardians_and_csv_export() {
        let tmp = tempdir().unwrap();
        let web_sock = tmp.path().join("web.sock");
        let state = Arc::new(make_state(15));
        let admin = PeerIdentity::synthetic(1000, "parent", true);

        for (u, uid) in [("alex", 1001), ("sam", 1002)] {
            enroll(&state, &admin, u, uid, u);
            set_daily_limit(&state, &admin, u, 60);
        }

        assert!(matches!(state.handle_request(&admin, Request::LockAllChildren { minutes: Some(60), reason: Some("Dinner".into()) }), Response::Ok { data: ResponseData::FamilyLockUpdated { locked: true, count: 2 } }));
        match state.handle_request(&admin, Request::GetStatus { username: None }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => assert!(children.len() == 2 && children.iter().all(|c| !c.access.allowed)),
            other => panic!("unexpected: {other:?}"),
        }
        assert!(matches!(state.handle_request(&admin, Request::UnlockAllChildren), Response::Ok { data: ResponseData::FamilyLockUpdated { locked: false, count: 2 } }));
        assert!(matches!(state.handle_request(&admin, Request::SetFocusMode { username: "alex".into(), minutes: Some(45), pause_budget: true, reason: Some("Homework".into()) }), Response::Ok { data: ResponseData::FocusModeUpdated { focus, .. } } if focus.active && focus.pause_budget));

        let sessions = FakeProvider::new(vec![active_session("s-alex", 1001, "alex")]);
        let procs = FakeProcessProvider::new(vec![
            RunningApp::from_metadata(4201, 1001, "hl2_linux".into(), "hl2_linux".into(), None, Some("440".into()), None),
            RunningApp::from_metadata(4202, 1001, "firefox".into(), "firefox".into(), None, None, Some("firefox".into())),
        ]);
        state.tick(&sessions, &procs, Duration::from_secs(30), Local::now());

        match state.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => assert!(children[0].access.active_secs_today == 0 && children[0].focus_mode.as_ref().is_some_and(|f| f.active)),
            other => panic!("unexpected: {other:?}"),
        }
        assert_eq!(*procs.signals.lock().unwrap(), vec![(4201, false)]);

        assert!(matches!(state.handle_request(&admin, Request::SetRewardPresets { presets: vec![RewardPreset { label: "Piano".into(), minutes: 20 }] }), Response::Ok { data: ResponseData::RewardPresetsUpdated { .. } }));
        assert_eq!(state.get_reward_presets()[0].label, "Piano");

        assert!(matches!(state.handle_request(&admin, Request::ClaimOwner { display_name: Some("Dad".into()), tailscale_login: Some("dad@example.com".into()), pin: None, enable_tailscale: false, https_port: 8443, current_pin: None }), Response::Ok { .. }));
        assert!(matches!(state.handle_request(&admin, Request::AddCoGuardian { login: "mom@example.com".into() }), Response::Ok { data: ResponseData::CoGuardiansUpdated { co_guardians } } if co_guardians == vec!["mom@example.com"]));

        let srv = tokio::spawn(serve_web(bind_web_socket(&web_sock).await.unwrap(), Arc::clone(&state), Arc::new(WebConfig { allowed_parents: vec![], allow_dev_unauth: false })));
        assert!(raw_unix_http(&web_sock, "GET /api/overview HTTP/1.1\r\nHost: localhost\r\nTailscale-User-Login: stranger@example.com\r\n\r\n").await.starts_with("HTTP/1.1 403 Forbidden"));
        let r_csv = raw_unix_http(&web_sock, "GET /api/kids/alex/report.csv?days=7 HTTP/1.1\r\nHost: localhost\r\nTailscale-User-Login: mom@example.com\r\n\r\n").await;
        assert!(r_csv.starts_with("HTTP/1.1 200 OK") && r_csv.contains("Content-Type: text/csv") && r_csv.contains("date,active_minutes,idle_minutes,bonus_minutes"));
        assert!(raw_unix_http(&web_sock, "GET /api/activity/report?days=7 HTTP/1.1\r\nHost: localhost\r\nTailscale-User-Login: stranger@example.com\r\n\r\n").await.starts_with("HTTP/1.1 403 Forbidden"));
        let r_all_json = raw_unix_http(&web_sock, "GET /api/activity/report?days=7 HTTP/1.1\r\nHost: localhost\r\nTailscale-User-Login: mom@example.com\r\n\r\n").await;
        assert!(r_all_json.starts_with("HTTP/1.1 200 OK"));
        let body = r_all_json.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
        let parsed: serde_json::Value = serde_json::from_str(body).expect("valid all-kids activity report JSON");
        assert_eq!(parsed["days"], 7);
        assert!(parsed["children"]["alex"]["report"]["days"].as_array().is_some_and(|d| d.len() == 7));
        assert!(parsed["children"]["sam"]["report"]["days"].as_array().is_some_and(|d| d.len() == 7));
        let r_all_csv = raw_unix_http(&web_sock, "GET /api/activity/report.csv?days=7 HTTP/1.1\r\nHost: localhost\r\nTailscale-User-Login: mom@example.com\r\n\r\n").await;
        assert!(
            r_all_csv.starts_with("HTTP/1.1 200 OK")
                && r_all_csv.contains("Content-Type: text/csv")
                && r_all_csv.contains("child,username,date,active_minutes,idle_minutes,bonus_minutes")
                && r_all_csv.contains("alex,alex,")
                && r_all_csv.contains("sam,sam,")
        );
        srv.abort();
    }

    #[test]
    fn holiday_override_and_config_backup_roundtrip() {
        let mut hub = make_state(15);
        hub.sync.role = SyncRole::Hub;
        let admin = PeerIdentity::synthetic(1000, "parent", true);

        enroll(&hub, &admin, "alex", 2001, "Alex");
        assert!(matches!(hub.handle_request(&admin, Request::SetSchedule {
            username: "alex".into(),
            schedules: vec![
                DaySchedule { day_mask: WEEKDAY_MASK, daily_limit_mins: Some(60), allowed_windows: vec![] },
                DaySchedule { day_mask: WEEKEND_MASK, daily_limit_mins: Some(180), allowed_windows: vec![] },
            ],
        }), Response::Ok { .. }));
        assert!(matches!(hub.handle_request(&admin, Request::AddAppRule { username: "alex".into(), label: "All Games".into(), match_type: AppMatchType::Category, match_value: "games".into(), action: AppAction::Limit, daily_limit_mins: Some(45), allowed_day_mask: None, allowed_window: None }), Response::Ok { .. }));
        assert!(matches!(hub.handle_request(&admin, Request::SetWebPolicy { username: "alex".into(), policy: WebFilterPolicy { enabled: true, dns_server: Some("1.1.1.3".into()), blocked_domains: vec!["tiktok.com".into()], ..WebFilterPolicy::default() } }), Response::Ok { .. }));
        assert!(matches!(hub.handle_request(&admin, Request::AddCoGuardian { login: "parent2@example.com".into() }), Response::Ok { .. }));
        assert!(matches!(hub.handle_request(&admin, Request::SetRewardPresets { presets: vec![RewardPreset { label: "Dishes".into(), minutes: 25 }] }), Response::Ok { .. }));

        assert!(matches!(hub.handle_request(&admin, Request::SetHolidayToday { username: Some("alex".into()), enabled: true }), Response::Ok { data: ResponseData::HolidayUpdated { enabled: true, count: 1 } }));
        match hub.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => assert!(children[0].holiday_today && children[0].access.daily_limit_secs == Some(180 * 60)),
            other => panic!("unexpected: {other:?}"),
        }

        let mut spoke = make_state(15);
        spoke.sync.role = SyncRole::Spoke; spoke.sync.device_id = "kid-pc".into();
        enroll(&spoke, &admin, "alex", 2001, "Alex");
        apply_spoke_bundle(&spoke, handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap()).unwrap();
        assert!(matches!(spoke.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }), Response::Ok { data: ResponseData::Status { children, .. } } if children[0].holiday_today));

        let backup = match hub.handle_request(&admin, Request::ExportConfig) {
            Response::Ok { data: ResponseData::ConfigExport(b) } => *b,
            other => panic!("unexpected: {other:?}"),
        };
        assert!(backup.children.len() == 1 && backup.co_guardians == vec!["parent2@example.com"] && backup.reward_presets[0].label == "Dishes");

        let fresh = make_state(15);
        enroll(&fresh, &admin, "alex", 2001, "Alex");
        assert!(matches!(fresh.handle_request(&admin, Request::ImportConfig { backup: Box::new(backup) }), Response::Ok { data: ResponseData::ConfigImported { children_updated: 1, children_skipped: 0 } }));
        assert_eq!(fresh.get_co_guardians(), vec!["parent2@example.com"]);
        assert_eq!(fresh.get_reward_presets()[0].label, "Dishes");
        assert!(matches!(fresh.handle_request(&admin, Request::ListAppRules { username: "alex".into() }), Response::Ok { data: ResponseData::AppRules { rules, .. } } if rules.len() == 1 && rules[0].label == "All Games"));
    }

    #[tokio::test]
    async fn unclaimed_spoke_discovers_hub_and_pairs_with_six_digit_code() {
        let hub = Arc::new(make_state(15));
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        assert!(matches!(hub.handle_request(&admin, Request::ClaimOwner { display_name: Some("Jordan".into()), tailscale_login: Some("jordan@example.com".into()), pin: Some("482910".into()), enable_tailscale: false, https_port: 8443, current_pin: None }), Response::Ok { .. }));
        assert!(matches!(hub.handle_request(&admin, Request::SetLanWeb { enabled: true, port: Some(8480) }), Response::Ok { .. }));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(serve_tcp_listener(listener, Arc::clone(&hub), Arc::new(WebConfig { allowed_parents: vec![], allow_dev_unauth: false })));

        let mut spoke = make_state(15);
        spoke.sync.device_id = "alex-laptop-id".into(); spoke.sync.device_name = "alex-laptop".into();
        assert!(spoke.is_unclaimed_for_pairing());
        // Initially unclaimed PC has NO upfront code until challenged by Hub!
        let idle_info = spoke.get_pair_code_info(false);
        assert!(idle_info.eligible && idle_info.code.is_none());
        let (code_before, nonce, _) = spoke.local_pair_params();
        assert!(code_before.is_none());

        let r_hub = raw_tcp_http(addr, "GET /api/pair/hub HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
        assert!(r_hub.starts_with("HTTP/1.1 200 OK") && r_hub.contains("\"vesper_hub\":true"));

        // 1. Spoke announces itself without a code yet (always discoverable while unclaimed).
        let announce_idle = serde_json::to_string(&PairAnnounceBody {
            device_id: "alex-laptop-id".into(), hostname: "alex-laptop".into(), version: "0.9.0".into(),
            distro: "Arch Linux".into(), is_omarchy: true, platform: Default::default(), transport: "lan".into(), address: Some("192.168.1.42".into()),
            candidate_users: vec![CandidateAccount { username: "alex".into(), uid: 1001, display_name: "Alex".into(), admin: false, password_locked: false, account_expired: false, input_group: false }],
            admin_users: vec![],
            nonce: nonce.clone(), commitment: String::new(),
        }).unwrap();
        assert!(raw_tcp_http(addr, &post_json_req("/api/pair/announce", "", &announce_idle)).await.starts_with("HTTP/1.1 200 OK"));
        assert!(matches!(hub.handle_request(&admin, Request::ListUnclaimedDevices), Response::Ok { data: ResponseData::UnclaimedDevices { devices } } if devices.len() == 1 && !devices[0].code_ready && !devices[0].challenged));

        // 2. Hub clicks Claim -> sends challenge; Spoke polls, generates on-demand 6-digit code, and commits.
        assert!(matches!(hub.handle_request(&admin, Request::ChallengeUnclaimedDevice { device_id: "alex-laptop-id".into(), device_name: Some("Alex Laptop".into()), kids: vec!["alex".into()], prefer_lan: true, keep_code: false, kids_chosen: false }), Response::Ok { data: ResponseData::PairingChallenged { .. } }));
        let poll_req = format!("GET /api/pair/poll?device_id=alex-laptop-id&nonce={nonce} HTTP/1.1\r\nHost: localhost\r\n\r\n");
        let r_chal = raw_tcp_http(addr, &poll_req).await;
        assert!(r_chal.starts_with("HTTP/1.1 200 OK"));
        let chal_resp: PairPollResponse = serde_json::from_str(r_chal.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert!(chal_resp.status == "challenge" && chal_resp.hub_name.is_some());

        let (code_digits, display_code, _) = spoke.activate_incoming_pair_challenge("family-hub", &format!("http://{addr}"));
        assert!(spoke.get_pair_code_info(false).challenge_hub_name.as_deref() == Some("family-hub"));
        let announce_commit = serde_json::to_string(&PairAnnounceBody {
            device_id: "alex-laptop-id".into(), hostname: "alex-laptop".into(), version: "0.9.0".into(),
            distro: "Arch Linux".into(), is_omarchy: true, platform: Default::default(), transport: "lan".into(), address: Some("192.168.1.42".into()),
            candidate_users: vec![CandidateAccount { username: "alex".into(), uid: 1001, display_name: "Alex".into(), admin: false, password_locked: false, account_expired: false, input_group: false }],
            admin_users: vec![],
            nonce: nonce.clone(), commitment: compute_commitment(&nonce, &code_digits),
        }).unwrap();
        assert!(raw_tcp_http(addr, &post_json_req("/api/pair/announce", "", &announce_commit)).await.starts_with("HTTP/1.1 200 OK"));
        assert!(matches!(hub.handle_request(&admin, Request::ListUnclaimedDevices), Response::Ok { data: ResponseData::UnclaimedDevices { devices } } if devices[0].challenged && devices[0].code_ready));

        // 3a. Approval on Hub via 6-digit code (wrong code rejected, right code succeeds).
        let wrong_code = if code_digits == "000000" { "111111" } else { "000000" };
        assert!(matches!(hub.handle_request(&admin, Request::ApproveUnclaimedDevice { device_id: "alex-laptop-id".into(), code: wrong_code.into(), device_name: Some("Alex's Laptop".into()), kids: vec!["alex".into()], prefer_lan: true }), Response::Error { code: ErrorCode::BadRequest, .. }));
        assert!(matches!(hub.handle_request(&admin, Request::ApproveUnclaimedDevice { device_id: "alex-laptop-id".into(), code: display_code, device_name: Some("Alex Laptop".into()), kids: vec!["alex".into()], prefer_lan: true }), Response::Ok { data: ResponseData::PairingApproved { .. } }));
        assert_eq!(hub.effective_sync_role(), SyncRole::Hub);

        let r_poll = raw_tcp_http(addr, &poll_req).await;
        let poll_resp: PairPollResponse = serde_json::from_str(r_poll.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(poll_resp.status, "approved");
        let grant = open_pairing_grant(&nonce, &code_digits, &poll_resp.grant.unwrap()).expect("decrypt grant");
        assert_eq!(grant.device_name, "Alex Laptop");
        assert!(grant.sync_token.starts_with("vsk_"), "the grant carries this laptop's own key, not the household's");
        let key = hub.lock_store().find_device_key(&vesper_common::crypto::hash_sync_device_key(&grant.sync_token)).unwrap().unwrap();
        assert_eq!((key.device_id.as_deref(), key.children.as_slice()), (Some("alex-laptop-id"), &["alex".to_string()][..]));
        let beat = |device: &str| format!("{{\"device_id\":\"{device}\",\"device_name\":\"x\",\"version\":\"0.18.6\",\"usage_today\":[]}}");
        let key_hdr = format!("Authorization: Bearer {}\r\n", grant.sync_token);
        assert!(raw_tcp_http(addr, &post_json_req("/api/sync/heartbeat", &key_hdr, &beat("alex-laptop-id"))).await.starts_with("HTTP/1.1 200"));
        assert!(raw_tcp_http(addr, &post_json_req("/api/sync/heartbeat", &key_hdr, &beat("sam-pc-id"))).await.starts_with("HTTP/1.1 403"));
        let rpc_body = serde_json::to_string(&Request::GetStatus { username: None }).unwrap();
        assert!(raw_tcp_http(addr, &post_json_req("/api/rpc", &key_hdr, &rpc_body)).await.starts_with("HTTP/1.1 401"), "a device key is not a parent sign-in");

        spoke.activate_paired_spoke(&grant).expect("activate spoke");
        assert_eq!((spoke.effective_sync_role(), spoke.effective_device_name().as_str()), (SyncRole::Spoke, "Alex Laptop"));
        assert!(!spoke.is_unclaimed_for_pairing() && !spoke.get_pair_code_info(true).eligible);

        // 3b. Dual approval test: second unclaimed spoke accepts directly on the kid's PC via /api/pair/local-accept!
        let mut spoke2 = make_state(15);
        spoke2.sync.device_id = "sam-pc-id".into(); spoke2.sync.device_name = "sam-pc".into();
        let (_, nonce2, _) = spoke2.local_pair_params();
        let ann2 = serde_json::to_string(&PairAnnounceBody {
            device_id: "sam-pc-id".into(), hostname: "sam-pc".into(), version: "0.9.0".into(),
            distro: "Arch Linux".into(), is_omarchy: true, platform: Default::default(), transport: "lan".into(), address: Some("192.168.1.43".into()),
            candidate_users: vec![CandidateAccount { username: "sam".into(), uid: 1002, display_name: "Sam".into(), admin: false, password_locked: false, account_expired: false, input_group: false }],
            admin_users: vec![],
            nonce: nonce2.clone(), commitment: String::new(),
        }).unwrap();
        assert!(raw_tcp_http(addr, &post_json_req("/api/pair/announce", "", &ann2)).await.starts_with("HTTP/1.1 200 OK"));
        // Unchallenged local-accept MUST be rejected (prevents rogue PC from pairing uninvited!)
        let unchal_body = format!("{{\"device_id\":\"sam-pc-id\",\"nonce\":\"{nonce2}\",\"code\":\"123456\"}}");
        assert!(raw_tcp_http(addr, &post_json_req("/api/pair/local-accept", "", &unchal_body)).await.starts_with("HTTP/1.1 403"));
        // Once Hub clicks Claim (challenge), local-accept requires a committed code first (409),
        // then succeeds once the Spoke announces its commitment and returns the encrypted grant!
        assert!(matches!(hub.handle_request(&admin, Request::ChallengeUnclaimedDevice { device_id: "sam-pc-id".into(), device_name: Some("Sam Desktop".into()), kids: vec!["sam".into()], prefer_lan: true, keep_code: false, kids_chosen: false }), Response::Ok { .. }));
        assert_eq!(hub.poll_unclaimed_grant("sam-pc-id", &nonce2).status, "challenge");
        let (code2, _, _) = spoke2.activate_incoming_pair_challenge("family-hub", &format!("http://{addr}"));
        let acc_body = format!("{{\"device_id\":\"sam-pc-id\",\"nonce\":\"{nonce2}\",\"code\":\"{code2}\"}}");
        assert!(raw_tcp_http(addr, &post_json_req("/api/pair/local-accept", "", &acc_body)).await.starts_with("HTTP/1.1 409"));
        let ann2_commit = serde_json::to_string(&PairAnnounceBody {
            device_id: "sam-pc-id".into(), hostname: "sam-pc".into(), version: "0.9.0".into(),
            distro: "Arch Linux".into(), is_omarchy: true, platform: Default::default(), transport: "lan".into(), address: Some("192.168.1.43".into()),
            candidate_users: vec![CandidateAccount { username: "sam".into(), uid: 1002, display_name: "Sam".into(), admin: false, password_locked: false, account_expired: false, input_group: false }],
            admin_users: vec![],
            nonce: nonce2.clone(), commitment: compute_commitment(&nonce2, &code2),
        }).unwrap();
        assert!(raw_tcp_http(addr, &post_json_req("/api/pair/announce", "", &ann2_commit)).await.starts_with("HTTP/1.1 200 OK"));
        let r_acc = raw_tcp_http(addr, &post_json_req("/api/pair/local-accept", "", &acc_body)).await;
        assert!(r_acc.starts_with("HTTP/1.1 200 OK"));
        let acc_resp: PairPollResponse = serde_json::from_str(r_acc.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        let grant2 = open_pairing_grant(&nonce2, &code2, &acc_resp.grant.unwrap()).expect("open local-accept grant");
        assert_eq!((grant2.device_name.as_str(), grant2.kids.as_slice()), ("Sam Desktop", &["sam".to_string()][..]));
        let key2 = hub.lock_store().find_device_key(&vesper_common::crypto::hash_sync_device_key(&grant2.sync_token)).unwrap().unwrap();
        assert_eq!((key2.device_id.as_deref(), key2.children.as_slice()), (Some("sam-pc-id"), &["sam".to_string()][..]));
        srv.abort();
    }

    #[test]
    fn v0_8_scheduled_focus_app_windows_time_bank_and_fleet_update() {
        let (hub_tmp, spoke_tmp) = (tempdir().unwrap(), tempdir().unwrap());
        let (mut hub, mut spoke) = (make_state(15), make_state(15));
        hub.maint_dir = hub_tmp.path().to_path_buf();
        hub.sync.role = SyncRole::Hub; hub.sync.device_id = "hub-pc".into(); hub.sync.device_name = "Parent PC".into();
        spoke.maint_dir = spoke_tmp.path().to_path_buf();
        spoke.sync.device_id = "kid-laptop".into(); spoke.sync.device_name = "Kid Laptop".into();
        // Activate dynamically (like 6-digit pairing under ProtectSystem=strict) so effective_sync_role() reads SQLite.
        spoke.activate_paired_spoke(&test_grant("http://127.0.0.1:8480", "Kid Laptop")).unwrap();
        let (admin, kid, other_kid) = (
            PeerIdentity::synthetic(1000, "parent", true),
            PeerIdentity::synthetic(1001, "alex", false),
            PeerIdentity::synthetic(1002, "sam", false),
        );
        enroll(&hub, &admin, "alex", 1001, "Alex");
        enroll(&spoke, &admin, "alex", 1001, "Alex");
        set_daily_limit(&hub, &admin, "alex", 60);

        // 1. Scheduled Focus Window (Mon-Fri 15:30-17:00) auto-blocks games and pauses budget
        let fw_id = match hub.handle_request(&admin, Request::AddFocusWindow {
            username: "alex".into(),
            label: "Homework".into(),
            day_mask: WEEKDAY_MASK,
            window: vesper_common::protocol::TimeWindow::parse("15:30-17:00").unwrap(),
            pause_budget: true,
        }) {
            Response::Ok { data: ResponseData::FocusWindow(fw) } => fw.id,
            other => panic!("unexpected: {other:?}"),
        };
        let sess = FakeProvider::new(vec![active_session("s1", 1001, "alex")]);
        let game_procs = FakeProcessProvider::new(vec![
            RunningApp::from_metadata(6001, 1001, "hl2_linux".into(), "hl2_linux".into(), None, Some("440".into()), None),
        ]);
        // Thu 2026-12-03 16:00 (inside weekday Focus window)
        let thu_16 = FixedOffset::west_opt(7 * 3600).unwrap().with_ymd_and_hms(2026, 12, 3, 16, 0, 0).unwrap();
        hub.tick(&sess, &game_procs, Duration::from_secs(30), thu_16);
        assert_eq!(*game_procs.signals.lock().unwrap(), vec![(6001, false)]);
        assert_eq!(hub.lock_store().active_secs_on_date(1001, thu_16.date_naive()).unwrap(), 0, "scheduled focus paused daily budget");

        // 2. Per-App Allowed Time Window (Discord only allowed 17:00-20:00)
        assert!(matches!(hub.handle_request(&admin, Request::AddAppRule {
            username: "alex".into(),
            label: "Discord".into(),
            match_type: AppMatchType::Flatpak,
            match_value: "com.discordapp.Discord".into(),
            action: AppAction::Allow,
            daily_limit_mins: None,
            allowed_day_mask: None,
            allowed_window: Some(vesper_common::protocol::TimeWindow::parse("17:00-20:00").unwrap()),
        }), Response::Ok { .. }));
        let disc_procs = FakeProcessProvider::new(vec![
            RunningApp::from_metadata(7001, 1001, "Discord".into(), "Discord".into(), Some("com.discordapp.Discord".into()), None, None),
        ]);
        // Thu 14:00 (outside both Focus and Discord 17:00-20:00 window) -> blocked!
        let thu_14 = FixedOffset::west_opt(7 * 3600).unwrap().with_ymd_and_hms(2026, 12, 3, 14, 0, 0).unwrap();
        hub.tick(&sess, &disc_procs, Duration::from_secs(10), thu_14);
        assert_eq!(*disc_procs.signals.lock().unwrap(), vec![(7001, false)]);
        // Thu 18:00 (inside Discord 17:00-20:00 window) -> allowed!
        disc_procs.signals.lock().unwrap().clear();
        let thu_18 = FixedOffset::west_opt(7 * 3600).unwrap().with_ymd_and_hms(2026, 12, 3, 18, 0, 0).unwrap();
        hub.tick(&sess, &disc_procs, Duration::from_secs(10), thu_18);
        assert!(disc_procs.signals.lock().unwrap().is_empty());

        // 3. Earned Time Bank: admin awards +45m, child cannot award, other child cannot redeem alex's bank
        assert!(matches!(hub.handle_request(&kid, Request::AdjustTimeBank { username: "alex".into(), delta_mins: 30, reason: None }), Response::Error { code: ErrorCode::Forbidden, .. }));
        assert!(matches!(hub.handle_request(&admin, Request::AdjustTimeBank { username: "alex".into(), delta_mins: 45, reason: Some("Mowed lawn".into()) }), Response::Ok { data: ResponseData::TimeBank { balance_mins: 45, grant: None, .. } }));

        // Sync Hub -> Spoke: focus_windows & 45m time_bank_mins arrive on Spoke
        apply_spoke_bundle(&spoke, handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap()).unwrap();
        assert!(matches!(spoke.handle_request(&kid, Request::ListFocusWindows { username: "alex".into() }), Response::Ok { data: ResponseData::FocusWindows { windows, .. } } if windows.len() == 1 && windows[0].id == fw_id));
        assert!(matches!(spoke.handle_request(&other_kid, Request::RedeemTimeBank { minutes: 15, username: Some("alex".into()) }), Response::Error { code: ErrorCode::Forbidden, .. }));

        // Kid self-redeems 15m from bank on Spoke -> balance drops 45 -> 30 and grant created locally
        assert!(matches!(spoke.handle_request(&kid, Request::RedeemTimeBank { minutes: 15, username: None }), Response::Ok { data: ResponseData::TimeBank { balance_mins: 30, grant: Some(g), .. } } if g.delta_mins == 15));
        assert!(matches!(spoke.handle_request(&kid, Request::RedeemTimeBank { minutes: 90, username: None }), Response::Error { code: ErrorCode::BadRequest, .. }));

        // Spoke heartbeat syncs redemption back to Hub idempotently -> Hub balance drops 45 -> 30
        let hb = build_spoke_heartbeat(&spoke);
        assert_eq!(hb.bank_redemptions.len(), 1);
        let resp_after = handle_hub_heartbeat(&hub, hb, None).unwrap();
        assert_eq!(resp_after.children[0].time_bank_mins, 30);

        // 4. Fleet Update All Outdated Devices: mark spoke as running an older version "0.6.0" -> UpdateAllDevices queues update for it
        let mut old_hb = build_spoke_heartbeat(&spoke);
        old_hb.version = "0.6.0".into();
        old_hb.maint_status.as_mut().expect("spoke reports maintenance status").pkg_manager = "pacman".into();
        let _ = handle_hub_heartbeat(&hub, old_hb, None).unwrap();
        match hub.handle_request(&admin, Request::UpdateAllDevices { only_outdated: true }) {
            Response::Ok { data: ResponseData::MaintBatch { jobs } } => {
                assert!(jobs.iter().any(|j| j.device_id == "kid-laptop" && j.action == MaintAction::InstallPackage && j.package_name.as_deref() == Some("vesper")));
                assert!(jobs.iter().all(|j| j.action != MaintAction::SystemUpdate), "Update Now must never run a system update");
            }
            other => panic!("unexpected: {other:?}"),
        }

        // Remove focus window cleanly
        assert!(matches!(hub.handle_request(&admin, Request::RemoveFocusWindow { window_id: fw_id }), Response::Ok { data: ResponseData::FocusWindowRemoved { .. } }));
    }

    const CLAIM_NONCE: &str = "0123456789abcdef0123456789abcdef";

    /// A Hub that takes `dana` for an administrator there, and a new computer with these accounts that a parent claims.
    fn claimed_computer(accounts: &[&str], admins: &[&str], enrolled: &[&str]) -> (Arc<DaemonState>, PeerIdentity, crate::pair::PairAnnounceBody) {
        use crate::pair::PairAnnounceBody;
        let mut hub = make_state(15);
        hub.is_admin_here = |name| name == "dana";
        let hub = Arc::new(hub);
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        for request in [
            Request::ClaimOwner { display_name: None, tailscale_login: None, pin: Some("123498".into()), enable_tailscale: false, https_port: 8443, current_pin: None },
            Request::SetLanWeb { enabled: true, port: Some(8480) },
            Request::AddCoGuardian { login: "robin@example.com".into() },
        ] {
            assert!(matches!(hub.handle_request(&admin, request), Response::Ok { .. }));
        }
        for name in enrolled {
            assert!(matches!(hub.handle_request(&admin, Request::AddChild { username: name.to_string(), uid: Some(2001), display_name: None }), Response::Ok { .. }));
        }
        let account = |name: &&str| CandidateAccount { username: name.to_string(), uid: 1000, display_name: String::new(), admin: false, password_locked: false, account_expired: false, input_group: false };
        let computer = PairAnnounceBody {
            device_id: "attic-pc".into(), hostname: "attic-pc".into(), version: "0.18.31".into(), distro: "Arch".into(), is_omarchy: false,
            platform: Default::default(), transport: "lan".into(), address: Some("192.168.1.70".into()),
            candidate_users: accounts.iter().map(account).collect(), admin_users: admins.iter().map(account).collect(),
            nonce: CLAIM_NONCE.into(), commitment: String::new(),
        };
        hub.record_unclaimed_announcement(computer.clone()).unwrap();
        send_code(&hub, &admin, claim(&[], false), computer.clone());
        (hub, admin, computer)
    }

    /// Claims the computer with a new code, which it then shows.
    fn send_code(hub: &DaemonState, admin: &PeerIdentity, claim: Request, computer: crate::pair::PairAnnounceBody) {
        assert!(matches!(hub.handle_request(admin, claim), Response::Ok { .. }));
        assert_eq!(hub.poll_unclaimed_grant("attic-pc", CLAIM_NONCE).status, "challenge");
        hub.record_unclaimed_announcement(crate::pair::PairAnnounceBody { commitment: crate::pair::compute_commitment(CLAIM_NONCE, "482917"), ..computer }).unwrap();
    }

    /// Clicks Accept on that computer. Returns the children it connects.
    fn accept(hub: &DaemonState) -> Result<Vec<String>, (u16, String)> {
        use crate::pair::{PairLocalDecisionBody, open_pairing_grant};
        let reply = hub.handle_pair_local_accept(PairLocalDecisionBody { device_id: "attic-pc".into(), nonce: CLAIM_NONCE.into(), code: Some("482917".into()) })?;
        Ok(open_pairing_grant(CLAIM_NONCE, "482917", &reply.grant.unwrap()).unwrap().kids)
    }

    fn claim(kids: &[&str], keep_code: bool) -> Request {
        Request::ChallengeUnclaimedDevice { device_id: "attic-pc".into(), device_name: None, kids: kids.iter().map(|k| k.to_string()).collect(), prefer_lan: true, keep_code, kids_chosen: false }
    }

    fn enrolled(hub: &DaemonState) -> Vec<String> {
        hub.lock_store().list_children().unwrap().into_iter().map(|c| c.username).collect()
    }

    #[tokio::test]
    async fn a_claim_without_a_choice_connects_only_accounts_that_are_no_administrators() {
        let approve = |kids: &[&str]| Request::ApproveUnclaimedDevice { device_id: "attic-pc".into(), code: "482917".into(), device_name: None, kids: kids.iter().map(|k| k.to_string()).collect(), prefer_lan: true };

        let (hub, _, _) = claimed_computer(&["alex"], &["sam"], &[]);
        assert_eq!(accept(&hub).unwrap(), ["alex"]);
        assert_eq!(enrolled(&hub), ["alex"]);

        // With administrators only, nobody is connected until a parent chooses.
        let (hub, admin, _) = claimed_computer(&[], &["alex", "sam"], &[]);
        assert_eq!(accept(&hub).unwrap_err().0, 409);
        assert!(matches!(hub.handle_request(&admin, approve(&[])), Response::Error { .. }));
        assert_eq!(enrolled(&hub), Vec::<String>::new());
        assert!(matches!(hub.handle_request(&admin, approve(&["alex"])), Response::Ok { .. }));
        assert_eq!(enrolled(&hub), ["alex"]);
    }

    #[tokio::test]
    async fn a_claim_never_connects_a_parent() {
        // The owner, a co-guardian and an administrator of the Hub, also with a plain account on the child's computer.
        let (hub, admin, _) = claimed_computer(&["parent", "robin", "dana", "alex"], &[], &[]);
        let Response::Ok { data: ResponseData::UnclaimedDevices { devices } } = hub.handle_request(&admin, Request::ListUnclaimedDevices) else { panic!() };
        assert_eq!(devices[0].candidate_users.iter().map(|c| c.username.as_str()).collect::<Vec<_>>(), ["alex"]);
        assert!(matches!(hub.handle_request(&admin, claim(&["parent", "robin", "dana"], true)), Response::Ok { .. }));
        assert_eq!(accept(&hub).unwrap_err().0, 409);
        assert!(matches!(hub.handle_request(&admin, claim(&["parent", "robin", "dana", "alex"], true)), Response::Ok { .. }));
        assert_eq!(accept(&hub).unwrap(), ["alex"]);
        assert_eq!(enrolled(&hub), ["alex"]);

        // Nor does typing the name of the owner or a co-guardian.
        for name in ["parent", "robin"] {
            assert!(matches!(hub.handle_request(&admin, Request::AddChild { username: name.into(), uid: Some(2002), display_name: None }), Response::Error { .. }));
        }

        // A child who already has limits keeps them, also as an administrator of the Hub.
        let (hub, _, _) = claimed_computer(&["dana"], &[], &["dana"]);
        assert_eq!(accept(&hub).unwrap(), ["dana"]);
    }

    #[tokio::test]
    async fn a_new_code_keeps_the_choice_of_nobody() {
        let approve = || Request::ApproveUnclaimedDevice { device_id: "attic-pc".into(), code: "482917".into(), device_name: None, kids: vec![], prefer_lan: true };
        let new_code = |kids: &[&str], kids_chosen| Request::ChallengeUnclaimedDevice { device_id: "attic-pc".into(), device_name: None, kids: kids.iter().map(|k| k.to_string()).collect(), prefer_lan: true, keep_code: false, kids_chosen };
        let refuses = |hub: &DaemonState, admin: &PeerIdentity| {
            let (status, why) = accept(hub).unwrap_err();
            assert!(status == 409 && why.starts_with("Choose your child's account"), "{status} {why}");
            let Response::Error { message, .. } = hub.handle_request(admin, approve()) else { panic!("approved") };
            assert!(message.starts_with("Choose your child's account"), "{message}");
            assert_eq!(enrolled(hub), Vec::<String>::new());
        };

        // Everyone unticked, then a new code. The first claim made no choice.
        let (hub, admin, computer) = claimed_computer(&["max", "eva"], &[], &[]);
        send_code(&hub, &admin, new_code(&[], true), computer);
        refuses(&hub, &admin);

        // An older parent page sends the ticked accounts with Claim, then none and no sign of a choice.
        let (hub, admin, computer) = claimed_computer(&["max", "eva"], &[], &[]);
        send_code(&hub, &admin, new_code(&["max", "eva"], false), computer.clone());
        send_code(&hub, &admin, new_code(&[], false), computer.clone());
        refuses(&hub, &admin);

        // After a new claim, the code and the choice from before no longer count.
        send_code(&hub, &admin, new_code(&["max", "eva"], true), computer.clone());
        assert!(matches!(hub.handle_request(&admin, new_code(&["max"], true)), Response::Ok { .. }));
        assert_eq!(accept(&hub).unwrap_err().0, 409);
        assert_eq!(enrolled(&hub), Vec::<String>::new());
        send_code(&hub, &admin, new_code(&["max"], true), computer);
        assert_eq!(accept(&hub).unwrap(), ["max"]);

        // Without any choice, the default stays the accounts that are no administrator's.
        let (hub, admin, computer) = claimed_computer(&["max", "eva"], &["jo"], &[]);
        send_code(&hub, &admin, new_code(&[], false), computer);
        assert!(matches!(hub.handle_request(&admin, approve()), Response::Ok { .. }));
        assert_eq!(enrolled(&hub), ["eva", "max"]);
    }

    #[tokio::test]
    async fn a_childs_computer_reports_its_administrators_and_the_input_group_apart() {
        let mut laptop = make_state(15);
        laptop.is_admin_here = |name| name == "max";
        laptop.in_input_group = |name| name == "alex";
        for (uid, name) in [(2001, "alex"), (2002, "max"), (2003, "eva")] {
            laptop.lock_store().add_child(uid, name, name).unwrap();
        }
        let beat = crate::sync::build_spoke_heartbeat(&laptop);
        let hub = make_state(15);
        handle_hub_heartbeat(&hub, beat.clone(), None).unwrap();
        let device = |hub: &DaemonState| hub.lock_store().list_sync_devices(Utc::now()).unwrap().remove(0);
        assert_eq!(device(&hub).admin_children, ["max"]);
        assert_eq!(device(&hub).input_children, ["alex"]);

        // An older laptop sends neither, and the warnings go.
        let mut old = serde_json::to_value(&beat).unwrap();
        for field in ["admin_children", "input_children"] { old.as_object_mut().unwrap().remove(field).unwrap(); }
        handle_hub_heartbeat(&hub, serde_json::from_value(old).unwrap(), None).unwrap();
        assert_eq!((device(&hub).admin_children.len(), device(&hub).input_children.len()), (0, 0));
    }

    #[tokio::test]
    async fn accepting_on_the_childs_computer_connects_the_last_choice() {
        let (hub, admin, _) = claimed_computer(&["max", "eva"], &["alex"], &[]);
        assert!(matches!(hub.handle_request(&admin, claim(&[], true)), Response::Ok { .. }));
        assert_eq!(accept(&hub).unwrap_err().0, 409, "nobody is ticked");
        assert!(matches!(hub.handle_request(&admin, claim(&["max", "alex"], true)), Response::Ok { .. }));
        assert_eq!(accept(&hub).unwrap(), ["max", "alex"]);
        assert!(matches!(hub.handle_request(&admin, claim(&["max"], true)), Response::Error { .. }), "the claim is over");
    }

    #[tokio::test]
    async fn pairing_auto_enrolls_remote_kid_on_hub_and_surfaces_spoke_users() {
        use crate::pair::{PairAnnounceBody, PairLocalDecisionBody, compute_commitment, open_pairing_grant};
        use crate::state::REMOTE_UID_BASE;
        use vesper_common::protocol::CandidateAccount;

        let hub = Arc::new(make_state(15));
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        // Claim owner and enable LAN web access so Hub can accept spoke pairing.
        assert!(matches!(
            hub.handle_request(&admin, Request::ClaimOwner {
                display_name: Some("Parent".into()),
                tailscale_login: None,
                pin: Some("123498".into()),
                enable_tailscale: false,
                https_port: 8443,
                current_pin: None,
            }),
            Response::Ok { .. }
        ));
        assert!(matches!(
            hub.handle_request(&admin, Request::SetLanWeb { enabled: true, port: Some(8480) }),
            Response::Ok { .. }
        ));

        // 1. Unclaimed kid laptop announces itself with candidate user 'kid_remote_test' (not in Hub /etc/passwd).
        let nonce = "0123456789abcdef0123456789abcdef".to_string();
        hub.record_unclaimed_announcement(PairAnnounceBody {
            device_id: "kid-laptop-auto".into(),
            hostname: "kid-laptop".into(),
            version: "0.9.1".into(),
            distro: "Arch Linux".into(),
            is_omarchy: true,
            platform: Default::default(),
            transport: "lan".into(),
            address: Some("192.168.1.77".into()),
            candidate_users: vec![CandidateAccount {
                username: "kid_remote_test".into(),
                uid: 1000,
                display_name: "Kid Remote".into(),
                admin: false,
                password_locked: false,
                account_expired: false,
                input_group: false,
            }],
            admin_users: vec![],
            nonce: nonce.clone(),
            commitment: String::new(),
        })
        .expect("announce");

        // Hub clicks Claim (challenge), kid PC generates code and accepts locally.
        assert!(matches!(
            hub.handle_request(&admin, Request::ChallengeUnclaimedDevice {
                device_id: "kid-laptop-auto".into(),
                device_name: Some("Kid Laptop".into()),
                kids: vec![],
                prefer_lan: true,
                keep_code: false,
                kids_chosen: false,
            }),
            Response::Ok { .. }
        ));
        assert_eq!(hub.poll_unclaimed_grant("kid-laptop-auto", &nonce).status, "challenge");
        let code = "482917";
        hub.record_unclaimed_announcement(PairAnnounceBody {
            device_id: "kid-laptop-auto".into(),
            hostname: "kid-laptop".into(),
            version: "0.9.1".into(),
            distro: "Arch Linux".into(),
            is_omarchy: true,
            platform: Default::default(),
            transport: "lan".into(),
            address: Some("192.168.1.77".into()),
            candidate_users: vec![CandidateAccount {
                username: "kid_remote_test".into(),
                uid: 1000,
                display_name: "Kid Remote".into(),
                admin: false,
                password_locked: false,
                account_expired: false,
                input_group: false,
            }],
            admin_users: vec![],
            nonce: nonce.clone(),
            commitment: compute_commitment(&nonce, code),
        })
        .expect("announce commit");

        let poll_resp = hub
            .handle_pair_local_accept(PairLocalDecisionBody {
                device_id: "kid-laptop-auto".into(),
                nonce: nonce.clone(),
                code: Some(code.into()),
            })
            .expect("local accept");
        assert_eq!(poll_resp.status, "approved");
        let grant = open_pairing_grant(&nonce, code, &poll_resp.grant.unwrap()).expect("open grant");
        assert_eq!(grant.kids, vec!["kid_remote_test".to_string()]);

        // Verify the Hub automatically created 'kid_remote_test' as a managed remote child!
        match hub.handle_request(&admin, Request::ListChildren) {
            Response::Ok { data: ResponseData::Children { children: kids } } => {
                let c = kids.iter().find(|k| k.username == "kid_remote_test").expect("auto-enrolled child on Hub");
                assert_eq!(c.display_name, "Kid Remote");
                assert!(c.uid >= REMOTE_UID_BASE, "expected synthetic remote UID >= {REMOTE_UID_BASE}, got {}", c.uid);
            }
            other => panic!("unexpected: {other:?}"),
        }

        // 2. Paired Spoke heartbeats an additional unenrolled local user 'sibling_remote_test' -> surfaces in SetupStatus & can be 1-click enrolled on Hub.
        let hb_resp = handle_hub_heartbeat(&hub, SyncHeartbeatRequest {
            device_id: "kid-laptop-auto".into(),
            device_name: "Kid Laptop".into(),
            version: "0.9.1".into(),
            platform: Default::default(),
            usage_today: vec![],
            pending_requests: vec![],
            maint_status: None,
            maint_job_updates: vec![],
            ssh_host: None,
            lan_ip: Some("192.168.1.77".into()),
            active_users: vec!["kid_remote_test".into()],
            local_users: vec![
                CandidateAccount { username: "kid_remote_test".into(), uid: 1000, display_name: "Kid Remote".into(), admin: false, password_locked: false, account_expired: false, input_group: false },
                CandidateAccount { username: "sibling_remote_test".into(), uid: 1001, display_name: "Sibling".into(), admin: false, password_locked: false, account_expired: false, input_group: false },
                CandidateAccount { username: "robin".into(), uid: 1002, display_name: "Robin".into(), admin: false, password_locked: false, account_expired: false, input_group: false },
            ],
            gliff_ready: false, remote_needs: None, remote_host_key: None,
            installed_apps: vec![],
            bank_redemptions: vec![],
            app_usage_today: vec![],
            recent_events: vec![],
            web_usage_today: vec![],
            recent_web_visits: vec![],
            pin_unlocks: vec![],
            local_ai_check: None, remote_views: vec![],
            hub_term: None, login_gate: None, sessions_unreadable: false, admin_children: vec![], input_children: vec![], locks_on: None,
        }, None)
        .expect("heartbeat");
        assert!(hb_resp.children.iter().any(|c| c.username == "kid_remote_test"));

        // A co-guardian's account there is not offered as a child.
        assert!(matches!(hub.handle_request(&admin, Request::AddCoGuardian { login: "robin@example.com".into() }), Response::Ok { .. }));
        let Response::Ok { data: ResponseData::SyncStatus { devices, .. } } = hub.handle_request(&admin, Request::SyncStatus) else { panic!() };
        assert_eq!(devices[0].local_users.iter().map(|u| u.username.as_str()).collect::<Vec<_>>(), ["kid_remote_test", "sibling_remote_test"]);
        let setup = hub.build_setup_status();
        assert!(!setup.candidate_accounts.iter().any(|c| c.username == "robin"));
        assert!(setup.candidate_accounts.iter().any(|c| c.username == "sibling_remote_test"));
        assert!(!setup.candidate_accounts.iter().any(|c| c.username == "kid_remote_test"));

        // 1-click AddChild for remote-only user succeeds on Hub with synthetic remote UID.
        match hub.handle_request(&admin, Request::AddChild {
            username: "sibling_remote_test".into(),
            uid: None,
            display_name: Some("Sibling".into()),
        }) {
            Response::Ok { data: ResponseData::Child(c) } => {
                assert_eq!(c.username, "sibling_remote_test");
                assert!(c.uid >= REMOTE_UID_BASE);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[tokio::test]
    async fn release_check_idle_guardrail_and_safe_auto_update() {
        let hub = Arc::new(make_state(15));
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        let kid = PeerIdentity::synthetic(1001, "alex", false);
        enroll(&hub, &admin, "alex", 1001, "Alex");

        // Non-admin cannot configure auto-update.
        assert!(matches!(
            hub.handle_request(&kid, Request::SetAutoUpdate { enabled: true, only_when_idle: true, include_spokes: true }),
            Response::Error { code: ErrorCode::Forbidden, .. }
        ));

        // Simulate a paired online Spoke with an active child session.
        let _ = handle_hub_heartbeat(&hub, SyncHeartbeatRequest {
            device_id: "kid-pc".into(), device_name: "Kid PC".into(), version: "0.9.0".into(),
            platform: Default::default(),
            usage_today: vec![], pending_requests: vec![], maint_status: None, maint_job_updates: vec![],
            ssh_host: None, lan_ip: Some("192.168.1.50".into()),
            active_users: vec!["alex".into()], local_users: vec![], gliff_ready: false, remote_needs: None, remote_host_key: None,
            installed_apps: vec![], bank_redemptions: vec![], app_usage_today: vec![], recent_events: vec![], web_usage_today: vec![], recent_web_visits: vec![], pin_unlocks: vec![], local_ai_check: None, remote_views: vec![], hub_term: None, login_gate: None, sessions_unreadable: false, admin_children: vec![], input_children: vec![], locks_on: None,
        }, None).unwrap();

        // Upstream publishes v99.0.0.
        let rel = hub.record_release_check(Some("99.0.0".into()), Some("https://example.invalid/v99".into()), Some("pkg.deusvult.dev".into()));
        assert!(rel.update_available);
        assert_eq!(hub.build_maint_overview().release.unwrap().latest_version.as_deref(), Some("99.0.0"));

        // Admin GetStatus surfaces upstream release info; child (even with wheel/admin) does not.
        match hub.handle_request(&admin, Request::GetStatus { username: None }) {
            Response::Ok { data: ResponseData::Status { release, .. } } => {
                let r = release.expect("admin status must include release info");
                assert!(r.update_available);
                assert_eq!(r.latest_version.as_deref(), Some("99.0.0"));
                assert_eq!(r.source.as_deref(), Some("pkg.deusvult.dev"));
            }
            other => panic!("unexpected admin status: {other:?}"),
        }
        let wheel_kid = PeerIdentity::synthetic(1001, "alex", true);
        for peer in [&kid, &wheel_kid] {
            match hub.handle_request(peer, Request::GetStatus { username: None }) {
                Response::Ok { data: ResponseData::Status { release, .. } } => {
                    assert!(release.is_none(), "child status must omit upstream release info");
                }
                other => panic!("unexpected child status: {other:?}"),
            }
        }

        // Enable idle-safe auto-update -> must defer while child is active on kid-pc!
        assert!(matches!(
            hub.handle_request(&admin, Request::SetAutoUpdate { enabled: true, only_when_idle: true, include_spokes: true }),
            Response::Ok { data: ResponseData::ReleaseInfo(r) } if r.auto_update.enabled && r.last_auto_attempted_version.is_none()
        ));
        assert!(hub.maybe_trigger_auto_update().is_empty(), "must defer while child is active");

        // Child logs out / becomes idle on Spoke -> auto-update triggers ONCE (Spoke first, Hub last)!
        let _ = handle_hub_heartbeat(&hub, SyncHeartbeatRequest {
            device_id: "kid-pc".into(), device_name: "Kid PC".into(), version: "0.9.0".into(),
            platform: Default::default(),
            usage_today: vec![], pending_requests: vec![], maint_status: None, maint_job_updates: vec![],
            ssh_host: None, lan_ip: Some("192.168.1.50".into()),
            active_users: vec![], local_users: vec![], gliff_ready: false, remote_needs: None, remote_host_key: None,
            installed_apps: vec![], bank_redemptions: vec![], app_usage_today: vec![], recent_events: vec![], web_usage_today: vec![], recent_web_visits: vec![], pin_unlocks: vec![], local_ai_check: None, remote_views: vec![], hub_term: None, login_gate: None, sessions_unreadable: false, admin_children: vec![], input_children: vec![], locks_on: None,
        }, None).unwrap();
        let jobs = hub.maybe_trigger_auto_update();
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[0].device_id, "kid-pc", "Spoke should be queued before Hub");
        assert!(jobs.iter().all(|j| j.action == MaintAction::InstallPackage && j.package_name.as_deref() == Some("vesper")), "auto-update must update only Vesper");
        assert_eq!(hub.get_release_info().last_auto_attempted_version.as_deref(), Some("99.0.0"));

        // Second call for the same version must NOT retry-loop!
        assert!(hub.maybe_trigger_auto_update().is_empty());

        // A laptop that was off is updated when it comes back, once, even with the Hub up to date.
        let check_in = |id: &str| handle_hub_heartbeat(&hub, SyncHeartbeatRequest {
            device_id: id.into(), device_name: id.into(), version: "0.9.0".into(), maint_status: None, ..build_spoke_heartbeat(&make_state(15))
        }, None).unwrap();
        check_in("late-pc");
        let jobs = hub.maybe_trigger_auto_update();
        assert_eq!(jobs.iter().map(|j| j.device_id.as_str()).collect::<Vec<_>>(), ["late-pc"]);
        assert!(hub.maybe_trigger_auto_update().is_empty());
        hub.record_release_check(Some(env!("CARGO_PKG_VERSION").into()), None, None);
        assert!(!hub.get_release_info().update_available);
        check_in("later-pc");
        let jobs = hub.maybe_trigger_auto_update();
        assert_eq!(jobs.iter().map(|j| j.device_id.as_str()).collect::<Vec<_>>(), ["later-pc"]);

        // One that could not download it tries again. One that refused or failed to install it doesn't.
        let mut job = jobs[0].clone();
        for (exit_code, tries_again) in [(75, true), (1, false)] {
            (job.status, job.exit_code) = (vesper_common::protocol::MaintJobStatus::Failed, Some(exit_code));
            handle_hub_heartbeat(&hub, SyncHeartbeatRequest {
                device_id: "later-pc".into(), device_name: "later-pc".into(), version: "0.9.0".into(), maint_status: None,
                maint_job_updates: vec![job.clone()], ..build_spoke_heartbeat(&make_state(15))
            }, None).unwrap();
            let jobs = hub.maybe_trigger_auto_update();
            assert_eq!(!jobs.is_empty(), tries_again, "after exit code {exit_code}");
            job = jobs.into_iter().next().unwrap_or(job);
        }
    }

    #[test]
    fn a_docker_hub_updates_laptops_but_never_itself() {
        let mut hub = make_state(15);
        hub.local_pkg_manager_override = Some("docker".into());
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        for id in ["kid-pc", "study-pc"] {
            hub.lock_store().upsert_sync_device(id, id, SyncRole::Spoke, "0.18.4", chrono::Utc::now()).unwrap();
        }
        hub.record_release_check(Some("99.0.0".into()), None, None);
        let ids = |jobs: &[vesper_common::protocol::MaintJob]| { let mut ids: Vec<String> = jobs.iter().map(|j| j.device_id.clone()).collect(); ids.sort(); ids };

        hub.handle_request(&admin, Request::SetAutoUpdate { enabled: true, only_when_idle: false, include_spokes: true });
        let queued = hub.lock_store().list_maint_jobs(10).unwrap();
        assert_eq!(ids(&queued), ["kid-pc", "study-pc"]);
        hub.lock_store().upsert_sync_device("late-pc", "late-pc", SyncRole::Spoke, "0.18.4", chrono::Utc::now()).unwrap();
        match hub.handle_request(&admin, Request::UpdateAllDevices { only_outdated: true }) {
            Response::Ok { data: ResponseData::MaintBatch { jobs } } => assert_eq!(ids(&jobs), ["late-pc"]),
            other => panic!("unexpected: {other:?}"),
        }

        let run = |action, package_name: Option<&str>| hub.handle_request(&admin, Request::RunMaintJob { device_id: None, action, source: None, package_name: package_name.map(str::to_string) });
        for (action, package) in [(MaintAction::InstallPackage, Some("vesper")), (MaintAction::SystemUpdate, None), (MaintAction::Reboot, None)] {
            assert!(matches!(run(action, package), Response::Error { code: ErrorCode::BadRequest, message, .. } if message.contains("docker compose pull")), "{action:?}");
        }
    }

    #[tokio::test]
    async fn spoke_unpair_restores_unclaimed_pairing_mode() {
        let spoke = Arc::new(make_state(15));
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        let kid = PeerIdentity::synthetic(1001, "alex", false);

        assert!(spoke.is_unclaimed_for_pairing());
        spoke
            .activate_paired_spoke(&test_grant("http://192.168.1.10:8480", "alex-laptop"))
            .expect("pair spoke");
        enroll(&spoke, &admin, "alex", 1001, "Alex");
        assert_eq!(spoke.effective_sync_role(), vesper_common::protocol::SyncRole::Spoke);
        assert!(!spoke.is_unclaimed_for_pairing());

        // Non-admin cannot unpair.
        assert!(matches!(
            spoke.handle_request(&kid, Request::UnpairSpoke { keep_children: false }),
            Response::Error { code: ErrorCode::Forbidden, .. }
        ));

        // Admin unpairs -> clears spoke config + synced children -> unclaimed again!
        assert!(matches!(
            spoke.handle_request(&admin, Request::UnpairSpoke { keep_children: false }),
            Response::Ok { data: ResponseData::SpokeUnpaired { children_cleared: 1 } }
        ));
        assert_eq!(spoke.effective_sync_role(), vesper_common::protocol::SyncRole::Standalone);
        assert!(spoke.is_unclaimed_for_pairing());
    }

    #[tokio::test]
    async fn tick_stops_accruing_at_limit_and_grant_clears_existing_deficit() {
        let state = Arc::new(make_state(0));
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        enroll(&state, &admin, "alex", 1001, "Alex");
        set_daily_limit(&state, &admin, "alex", 60);

        let today = Local::now().date_naive();
        // Simulate 59m50s already used; a 30s tick must cap active usage at 60m00s (3600s),
        // and a subsequent tick while over/at limit must accrue 0 active seconds.
        state.lock_store().record_usage(1001, today, 3590, 0).unwrap();
        let sess = FakeProvider::new(vec![SessionInfo {
            id: "s1".into(), uid: 1001, username: "alex".into(), active: true, locked: false, idle: false, text_console: false, on_screen: true, reports_lock: false,
        }]);
        let procs = FakeProcessProvider::new(vec![]);
        let now_local = Local::now();
        state.tick(&sess, &procs, Duration::from_secs(30), now_local);
        state.tick(&sess, &procs, Duration::from_secs(30), now_local);
        assert_eq!(state.lock_store().active_secs_on_date(1001, today).unwrap(), 3600);

        // Now simulate a pre-existing 20m overshoot (e.g. schedule lowered mid-day: 80m used vs 60m limit).
        state.lock_store().record_usage(1001, today, 1200, 0).unwrap();
        // Granting +30m must cover the 20m deficit AND give Alex a full 30m usable right away!
        assert!(matches!(
            state.handle_request(&admin, Request::GrantTime {
                username: "alex".into(),
                kind: GrantKind::ScreenTime,
                minutes: 30,
                target: None,
                reason: Some("Extra time".into()),
            }),
            Response::Ok { data: ResponseData::Grant(_) }
        ));
        match state.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) {
            Response::Ok { data: ResponseData::Status { daemon_version, children, .. } } => {
                assert_eq!(daemon_version.as_deref(), Some(env!("CARGO_PKG_VERSION")));
                assert!(children[0].access.allowed, "child must be allowed after +30m grant");
                assert_eq!(children[0].access.remaining_secs, Some(30 * 60));
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[tokio::test]
    async fn spoke_enrolled_wheel_child_is_scoped_to_child_privileges() {
        let spoke = Arc::new(make_state(15));
        let root = PeerIdentity::synthetic(0, "root", true);
        let wheel_kid = PeerIdentity::synthetic(1000, "alex", true);

        spoke
            .activate_paired_spoke(&test_grant("http://192.168.1.10:8480", "alex-laptop"))
            .expect("pair spoke");
        enroll(&spoke, &root, "alex", 1000, "Alex");

        // Wheel-enrolled child on a Spoke gets non-admin kid view in GetStatus.
        match spoke.handle_request(&wheel_kid, Request::GetStatus { username: None }) {
            Response::Ok { data: ResponseData::Status { is_admin, caller_is_child, managed, .. } } => {
                assert!(managed && caller_is_child && !is_admin);
            }
            other => panic!("unexpected: {other:?}"),
        }

        // Admin actions are blocked for the child's non-root session, while root still succeeds.
        assert!(matches!(
            spoke.handle_request(&wheel_kid, Request::GrantTime {
                username: "alex".into(), kind: GrantKind::ScreenTime, minutes: 60, target: None, reason: None,
            }),
            Response::Error { code: ErrorCode::Forbidden, .. }
        ));
        assert!(matches!(
            spoke.handle_request(&wheel_kid, Request::IssueWebTicket),
            Response::Error { code: ErrorCode::Forbidden, .. }
        ));
        assert!(matches!(
            spoke.handle_request(&wheel_kid, Request::UnpairSpoke { keep_children: false }),
            Response::Error { code: ErrorCode::Forbidden, .. }
        ));
        // Kid can still submit a time request for themselves.
        assert!(matches!(
            spoke.handle_request(&wheel_kid, Request::SubmitRequest {
                kind: vesper_common::protocol::RequestKind::MoreTime, target: None, requested_mins: 15, note: None,
            }),
            Response::Ok { .. }
        ));
        // Root (`sudo`) still retains full admin control.
        assert!(matches!(
            spoke.handle_request(&root, Request::ListChildren),
            Response::Ok { .. }
        ));
        // Admin GetStatus includes pending_requests, while child GetStatus hides them.
        match spoke.handle_request(&root, Request::GetStatus { username: None }) {
            Response::Ok { data: ResponseData::Status { pending_requests, .. } } => {
                assert_eq!(pending_requests.len(), 1);
                assert_eq!(pending_requests[0].username, "alex");
                assert_eq!(pending_requests[0].requested_mins, 15);
            }
            other => panic!("unexpected admin status: {other:?}"),
        }
        match spoke.handle_request(&wheel_kid, Request::GetStatus { username: None }) {
            Response::Ok { data: ResponseData::Status { pending_requests, .. } } => {
                assert!(pending_requests.is_empty());
            }
            other => panic!("unexpected kid status: {other:?}"),
        }
    }

    #[tokio::test]
    async fn child_with_admin_rights_gets_their_own_status_first() {
        let state = Arc::new(make_state(15));
        let root = PeerIdentity::synthetic(0, "root", true);
        enroll(&state, &root, "aaron", 1002, "Aaron");
        enroll(&state, &root, "alex", 1001, "Alex");
        let names = |peer: &PeerIdentity, username: Option<&str>| match state.handle_request(peer, Request::GetStatus { username: username.map(Into::into) }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => children.into_iter().map(|c| c.child.username).collect::<Vec<_>>(),
            other => panic!("unexpected: {other:?}"),
        };

        // The tray takes the first child in the answer for the one signed in.
        let alex = PeerIdentity::synthetic(1001, "alex", true);
        assert_eq!(names(&alex, None), ["alex"]);
        assert_eq!(names(&alex, Some("aaron")), ["aaron"]);
        assert_eq!(names(&PeerIdentity::synthetic(1000, "parent", true), None), ["aaron", "alex"]);
        assert_eq!(names(&root, None), ["aaron", "alex"]);
    }

    #[tokio::test]
    async fn grant_time_near_bedtime_extends_window_immediately() {
        use chrono::Timelike;
        let state = Arc::new(make_state(15));
        let admin = PeerIdentity::synthetic(0, "root", true);
        enroll(&state, &admin, "alex", 1001, "Alex");

        // Configure a tight allowed window ending 5 minutes from now (so bedtime is the bottleneck).
        let now_local = chrono::Local::now();
        let start = (now_local - chrono::Duration::minutes(30)).time();
        let end = (now_local + chrono::Duration::minutes(5)).time();
        let window = vesper_common::protocol::TimeWindow {
            start: chrono::NaiveTime::from_hms_opt(start.hour(), start.minute(), 0).unwrap(),
            end: chrono::NaiveTime::from_hms_opt(end.hour(), end.minute(), 0).unwrap(),
        };
        let sched = vesper_common::protocol::DaySchedule {
            day_mask: vesper_common::protocol::ALL_DAYS_MASK,
            daily_limit_mins: Some(240),
            allowed_windows: vec![window],
        };
        assert!(matches!(
            state.handle_request(&admin, Request::SetSchedule { username: "alex".into(), schedules: vec![sched] }),
            Response::Ok { .. }
        ));

        // Before granting: child is limited by the upcoming window (~4-5m left).
        let pre_rem = match state.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => {
                assert!(children[0].access.allowed);
                assert!(children[0].access.limited_by_window);
                assert!(children[0].access.window_ends_at.is_some());
                children[0].access.remaining_secs.unwrap()
            }
            other => panic!("unexpected: {other:?}"),
        };
        assert!(pre_rem <= 6 * 60);

        // Granting +60m ScreenTime right before bedtime auto-adds a stacking DowntimeBypass!
        assert!(matches!(
            state.handle_request(&admin, Request::GrantTime {
                username: "alex".into(), kind: GrantKind::ScreenTime, minutes: 60, target: None, reason: Some("Extra hour".into()),
            }),
            Response::Ok { .. }
        ));
        match state.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => {
                let rem = children[0].access.remaining_secs.unwrap();
                assert!(rem >= 60 * 60, "expected >= 60m remaining after bedtime-adjacent grant, got {rem}s");
                assert!(children[0].active_grants.iter().any(|g| g.kind == GrantKind::DowntimeBypass));
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[tokio::test]
    async fn tcp_claim_owner_preserves_clean_username_and_does_not_overwrite_tailscale_login() {
        let state = Arc::new(make_state(15));
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(serve_tcp_listener(
            listener,
            Arc::clone(&state),
            Arc::new(WebConfig { allowed_parents: vec![], allow_dev_unauth: false }),
        ));

        let ticket = match state.handle_request(&admin, Request::IssueWebTicket) {
            Response::Ok { data: ResponseData::WebTicket { ticket, .. } } => ticket,
            other => panic!("unexpected: {other:?}"),
        };
        let r_ex = raw_tcp_http(addr, &post_json_req("/api/auth/ticket", "", &format!("{{\"ticket\":\"{ticket}\"}}"))).await;
        let cookie = r_ex.lines().find_map(|l| l.strip_prefix("Set-Cookie: ")).and_then(|v| v.split(';').next()).unwrap().to_string();

        let claim = post_json_req("/api/setup/claim-owner", &format!("Cookie: {cookie}\r\n"), r#"{"display_name":"Parent","pin":"482910"}"#);
        let r_claim = raw_tcp_http(addr, &claim).await;
        assert!(r_claim.starts_with("HTTP/1.1 200 OK"), "claim failed: {r_claim}");

        let owner = state.get_owner().expect("owner saved");
        assert_eq!(owner.username, "parent", "must strip local: prefix");
        assert_ne!(owner.tailscale_login.as_deref(), Some("parent"), "must not copy Linux username into tailscale_login");
        srv.abort();
    }

    #[tokio::test]
    async fn category_app_limit_sums_usage_across_different_games() {
        let state = Arc::new(make_state(15));
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        enroll(&state, &admin, "alex", 1001, "Alex");
        set_daily_limit(&state, &admin, "alex", 180);
        assert!(matches!(
            state.handle_request(&admin, Request::AddAppRule {
                username: "alex".into(),
                label: "All Games".into(),
                match_type: AppMatchType::Category,
                match_value: "games".into(),
                action: AppAction::Limit,
                daily_limit_mins: Some(1),
                allowed_day_mask: None,
                allowed_window: None,
            }),
            Response::Ok { .. }
        ));

        let sess = FakeProvider::new(vec![active_session("s1", 1001, "alex")]);
        let t0 = FixedOffset::west_opt(7 * 3600).unwrap().with_ymd_and_hms(2026, 12, 3, 15, 0, 0).unwrap();

        // Play Game A (steam:100) for 4 × 10s = 40s -> allowed (40s < 60s).
        let game_a = FakeProcessProvider::new(vec![
            RunningApp::from_metadata(4001, 1001, "game_a".into(), "game_a".into(), None, Some("100".into()), None),
        ]);
        for step in 0..4 {
            state.tick(&sess, &game_a, Duration::from_secs(10), t0 + chrono::Duration::seconds(step * 10));
        }
        assert!(game_a.signals.lock().unwrap().is_empty(), "Game A should be allowed at 40s");

        // Switch to Game B (steam:200) for 2 × 10s = +20s -> pooled category total hits 60s -> terminated!
        let game_b = FakeProcessProvider::new(vec![
            RunningApp::from_metadata(4002, 1001, "game_b".into(), "game_b".into(), None, Some("200".into()), None),
        ]);
        state.tick(&sess, &game_b, Duration::from_secs(10), t0 + chrono::Duration::seconds(40));
        assert!(game_b.signals.lock().unwrap().is_empty(), "Game B should still be allowed at 50s total");
        state.tick(&sess, &game_b, Duration::from_secs(10), t0 + chrono::Duration::seconds(50));
        assert_eq!(*game_b.signals.lock().unwrap(), vec![(4002, false)], "Game B must be terminated once pooled category total crosses 60s");
    }

    #[tokio::test]
    async fn config_backup_roundtrips_web_rules_and_spoke_prunes_hub_removed_children() {
        let mut hub = make_state(15);
        hub.sync.role = SyncRole::Hub;
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        enroll(&hub, &admin, "alex", 2001, "Alex");
        enroll(&hub, &admin, "maya", 2002, "Maya");

        assert!(matches!(
            hub.handle_request(&admin, Request::UpsertWebRule {
                username: "alex".into(),
                domain: "tiktok.com".into(),
                action: vesper_common::protocol::WebRuleAction::Block,
                daily_limit_mins: None,
                pause_mins: None,
            }),
            Response::Ok { .. }
        ));
        assert!(matches!(
            hub.handle_request(&admin, Request::UpsertWebRule {
                username: "alex".into(),
                domain: "youtube.com".into(),
                action: vesper_common::protocol::WebRuleAction::Limit,
                daily_limit_mins: Some(30),
                pause_mins: None,
            }),
            Response::Ok { .. }
        ));

        // Export & import into fresh daemon preserves web_rules.
        let backup = match hub.handle_request(&admin, Request::ExportConfig) {
            Response::Ok { data: ResponseData::ConfigExport(b) } => *b,
            other => panic!("unexpected: {other:?}"),
        };
        let alex_backup = backup.children.iter().find(|c| c.username == "alex").expect("alex in backup");
        assert_eq!(alex_backup.web_rules.len(), 2);

        let fresh = make_state(15);
        enroll(&fresh, &admin, "alex", 2001, "Alex");
        assert!(matches!(fresh.handle_request(&admin, Request::ImportConfig { backup: Box::new(backup) }), Response::Ok { .. }));
        match fresh.handle_request(&admin, Request::ListWebRules { username: "alex".into() }) {
            Response::Ok { data: ResponseData::WebRules { rules, .. } } => {
                assert_eq!(rules.len(), 2);
                assert!(rules.iter().any(|r| r.domain == "tiktok.com" && r.action == vesper_common::protocol::WebRuleAction::Block));
                assert!(rules.iter().any(|r| r.domain == "youtube.com" && r.daily_limit_mins == Some(30)));
            }
            other => panic!("unexpected: {other:?}"),
        }

        // Hub removes maya -> Spoke sync prunes maya locally.
        let mut spoke = make_state(15);
        spoke.sync.role = SyncRole::Spoke;
        spoke.sync.device_id = "kid-laptop".into();
        enroll(&spoke, &admin, "alex", 2001, "Alex");
        enroll(&spoke, &admin, "maya", 2002, "Maya");
        apply_spoke_bundle(&spoke, handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap()).unwrap();
        assert!(matches!(hub.handle_request(&admin, Request::RemoveChild { username: "maya".into() }), Response::Ok { .. }));
        apply_spoke_bundle(&spoke, handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap()).unwrap();
        match spoke.handle_request(&admin, Request::ListChildren) {
            Response::Ok { data: ResponseData::Children { children } } => {
                assert_eq!(children.len(), 1);
                assert_eq!(children[0].username, "alex");
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[tokio::test]
    async fn spoke_app_limits_pool_usage_across_devices_via_hub() {
        let mut hub = make_state(15);
        hub.sync.role = SyncRole::Hub;
        hub.sync.device_id = "hub".into();
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        enroll(&hub, &admin, "alex", 1001, "Alex");
        set_daily_limit(&hub, &admin, "alex", 180);
        assert!(matches!(
            hub.handle_request(&admin, Request::AddAppRule {
                username: "alex".into(),
                label: "All Games".into(),
                match_type: AppMatchType::Category,
                match_value: "games".into(),
                action: AppAction::Limit,
                daily_limit_mins: Some(1),
                allowed_day_mask: None,
                allowed_window: None,
            }),
            Response::Ok { .. }
        ));

        let mut spoke_a = make_state(15);
        spoke_a.sync.role = SyncRole::Spoke;
        spoke_a.sync.device_id = "spoke-a".into();
        enroll(&spoke_a, &admin, "alex", 1001, "Alex");

        let mut spoke_b = make_state(15);
        spoke_b.sync.role = SyncRole::Spoke;
        spoke_b.sync.device_id = "spoke-b".into();
        enroll(&spoke_b, &admin, "alex", 1001, "Alex");

        // Sync rules to both Spokes.
        apply_spoke_bundle(&spoke_a, handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke_a), None).unwrap()).unwrap();
        apply_spoke_bundle(&spoke_b, handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke_b), None).unwrap()).unwrap();

        // Play 40s of Game A on Spoke A using today's local date.
        let sess = FakeProvider::new(vec![active_session("s1", 1001, "alex")]);
        let now_local = chrono::Local::now();
        let game_a = FakeProcessProvider::new(vec![
            RunningApp::from_metadata(5001, 1001, "game_a".into(), "game_a".into(), None, Some("100".into()), None),
        ]);
        for step in 0..4 {
            spoke_a.tick(&sess, &game_a, Duration::from_secs(10), now_local + chrono::Duration::seconds(step * 10));
        }
        assert!(game_a.signals.lock().unwrap().is_empty());

        // Spoke A heartbeats usage to Hub -> Hub pools and delivers to Spoke B.
        let _ = handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke_a), None).unwrap();
        let resp_b = handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke_b), None).unwrap();
        assert!(resp_b.children[0].other_devices_app_usage.iter().any(|u| u.app_key == "steam:100" && u.active_secs == 40));
        apply_spoke_bundle(&spoke_b, resp_b).unwrap();

        // Play 20s of Game B on Spoke B -> pooled total hits 60s -> terminated on Spoke B!
        let game_b = FakeProcessProvider::new(vec![
            RunningApp::from_metadata(5002, 1001, "game_b".into(), "game_b".into(), None, Some("200".into()), None),
        ]);
        spoke_b.tick(&sess, &game_b, Duration::from_secs(10), now_local + chrono::Duration::seconds(40));
        assert!(game_b.signals.lock().unwrap().is_empty(), "50s pooled should still be allowed");
        spoke_b.tick(&sess, &game_b, Duration::from_secs(10), now_local + chrono::Duration::seconds(50));
        assert_eq!(*game_b.signals.lock().unwrap(), vec![(5002, false)], "60s pooled across Spokes must enforce category limit");
    }

    #[tokio::test]
    async fn hub_and_laptop_learn_that_the_pin_has_only_digits() {
        let mut hub = make_state(15);
        hub.sync.role = SyncRole::Hub;
        let mut spoke = make_state(0);
        spoke.sync.role = SyncRole::Spoke;
        spoke.sync.device_id = "kid-laptop".into();
        let admin = PeerIdentity::synthetic(0, "parent", true);
        enroll(&hub, &admin, "alex", 900_001, "Alex");
        enroll(&spoke, &admin, "alex", 1001, "Alex");
        let set = |pin: &str| assert!(matches!(hub.handle_request(&admin, Request::SetParentPin { pin: pin.into(), current_pin: None }), Response::Ok { .. }));
        let known = || {
            apply_spoke_bundle(&spoke, handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap()).unwrap();
            (hub.pin_has_only_digits(), spoke.pin_has_only_digits())
        };

        assert_eq!(known(), (false, false), "no PIN yet");
        set("482910");
        assert_eq!(known(), (true, true));
        let kid = PeerIdentity::synthetic(1001, "alex", false);
        let shown = serde_json::to_string(&spoke.handle_request(&kid, Request::GetStatus { username: None })).unwrap();
        assert!(shown.contains("reads_pin") && !shown.contains("digits"), "a child isn't told: {shown}");
        set("48291a");
        assert_eq!(known(), (false, false), "another PIN, with a letter");
        hub.check_parent_pin("48291a", None).unwrap();
        assert_eq!(known(), (false, false));

        // PINs that were set by an older version, whose Hub didn't say.
        let older = |state: &DaemonState, pin: &str| state.lock_store().set_setting("parent_pin_hash", &vesper_common::auth::hash_pin(pin).unwrap()).unwrap();
        older(&hub, "739201");
        assert_eq!(known(), (false, false));
        let unlock = |pin: &str| spoke.handle_request(&kid, Request::VerifyPinUnlock { pin: pin.into(), grant_mins: 30, username: None, target: None });
        assert!(matches!(unlock("111111"), Response::Error { code: ErrorCode::InvalidPin, .. }));
        assert_eq!(known(), (false, false), "a wrong PIN says nothing");
        assert!(matches!(unlock("739201"), Response::Ok { .. }));
        assert_eq!(known(), (false, true), "the laptop saw it, and keeps it when the Hub doesn't know");
        hub.check_parent_pin("739201", None).unwrap();
        assert_eq!(known(), (true, true));
    }

    #[tokio::test]
    async fn spoke_pin_unlock_persists_across_hub_sync_manual_lock_and_stale_responses() {
        let mut hub = make_state(15);
        hub.sync.role = SyncRole::Hub;
        hub.sync.device_id = "hub-pc".into();
        let mut spoke = make_state(0);
        spoke.sync.role = SyncRole::Spoke;
        spoke.sync.device_id = "kid-laptop".into();

        let admin = PeerIdentity::synthetic(0, "parent", true);
        let kid = PeerIdentity::synthetic(1001, "alex", false);

        // Deliberately use distinct UIDs on Hub (synthetic remote UID) vs Spoke (local UID).
        enroll(&hub, &admin, "alex", 900_001, "Alex");
        enroll(&spoke, &admin, "alex", 1001, "Alex");
        assert!(matches!(
            hub.handle_request(&admin, Request::SetParentPin { pin: "482910".into(), current_pin: None }),
            Response::Ok { data: ResponseData::PinUpdated }
        ));
        set_daily_limit(&hub, &admin, "alex", 60);

        // Initial Hub -> Spoke sync delivers parent_pin_hash and 60m daily limit.
        apply_spoke_bundle(&spoke, handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap()).unwrap();

        // 1. Exhaust 60m daily limit on Spoke -> tick locks session and emits LockOverlay.
        let today = Local::now().date_naive();
        spoke.lock_store().record_usage(1001, today, 60 * 60, 0).unwrap();
        let sess = FakeProvider::new(vec![active_session("s1", 1001, "alex")]);
        let procs = FakeProcessProvider::new(vec![]);
        let now_local = Local::now();
        let mut spoke_rx = spoke.subscribe();
        spoke.tick(&sess, &procs, Duration::from_secs(5), now_local);
        assert_eq!(sess.locked_ids.lock().unwrap().as_slice(), &["s1"]);
        assert!(matches!(spoke_rx.try_recv().ok(), Some(Event::LockOverlay { .. })));

        // Re-open session and unlock locally via Parent PIN (+30m) on Spoke.
        sess.sessions.lock().unwrap()[0].locked = false;
        sess.locked_ids.lock().unwrap().clear();
        assert!(matches!(
            spoke.handle_request(&kid, Request::VerifyPinUnlock {
                pin: "482910".into(),
                grant_mins: 30,
                username: None,
                target: None,
            }),
            Response::Ok { data: ResponseData::PinUnlocked { grant } } if grant.delta_mins == 30
        ));

        // Heartbeat carries the unsynced PIN unlock to Hub, Hub persists & acks it, and returns it in active_grants.
        let hb1 = build_spoke_heartbeat(&spoke);
        assert_eq!(hb1.pin_unlocks.len(), 1);
        let unlock_id = hb1.pin_unlocks[0].id.clone();
        let resp1 = handle_hub_heartbeat(&hub, hb1.clone(), None).unwrap();
        assert_eq!(resp1.acked_pin_unlock_ids, vec![unlock_id.clone()]);
        apply_spoke_bundle(&spoke, resp1).unwrap();

        // Replaying the exact same heartbeat to Hub must be idempotent (no duplicate grants).
        let resp_replay = handle_hub_heartbeat(&hub, hb1, None).unwrap();
        assert_eq!(resp_replay.acked_pin_unlock_ids, vec![unlock_id]);
        apply_spoke_bundle(&spoke, resp_replay).unwrap();

        // Next heartbeat must have cleared the synced PIN unlock queue.
        let hb2 = build_spoke_heartbeat(&spoke);
        assert!(hb2.pin_unlocks.is_empty());
        apply_spoke_bundle(&spoke, handle_hub_heartbeat(&hub, hb2, None).unwrap()).unwrap();

        // Both Hub and Spoke must show Alex allowed with 30m remaining (no duplicate bonus!).
        for (label, node) in [("hub", &hub), ("spoke", &spoke)] {
            match node.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) {
                Response::Ok { data: ResponseData::Status { children, .. } } => {
                    assert!(children[0].access.allowed, "{label} must stay unlocked after sync");
                    assert_eq!(children[0].access.remaining_secs, Some(30 * 60), "{label} remaining time");
                    let st_grants: Vec<_> = children[0].active_grants.iter().filter(|g| g.kind == GrantKind::ScreenTime).collect();
                    assert_eq!(st_grants.len(), 1, "{label} must not duplicate ScreenTime grant");
                }
                other => panic!("unexpected {label} status: {other:?}"),
            }
        }

        // Subsequent ticks on Spoke (e.g. 60s later) must NOT re-trigger LockOverlay or re-lock session.
        while spoke_rx.try_recv().is_ok() {}
        for step in 1..=6 {
            spoke.tick(&sess, &procs, Duration::from_secs(10), now_local + chrono::Duration::seconds(step * 10));
        }
        assert!(sess.locked_ids.lock().unwrap().is_empty(), "session must not re-lock after PIN unlock");
        while let Ok(ev) = spoke_rx.try_recv() {
            assert!(!matches!(ev, Event::LockOverlay { .. }), "unexpected LockOverlay after PIN unlock: {ev:?}");
        }

        // 2. Manual lock set on Hub -> synced to Spoke -> unlocked via PIN on Spoke -> survives sync & clears on Hub.
        assert!(matches!(
            hub.handle_request(&admin, Request::LockChild { username: "alex".into(), minutes: Some(60) }),
            Response::Ok { .. }
        ));
        apply_spoke_bundle(&spoke, handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap()).unwrap();
        match spoke.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => {
                assert!(!children[0].access.allowed);
                assert_eq!(children[0].access.lock_reason, Some(vesper_common::protocol::LockReason::ManualLock));
            }
            other => panic!("unexpected: {other:?}"),
        }

        // Capture a stale Hub response (as if an in-flight heartbeat or older Hub lacked pin_unlocks support).
        let stale_hub_resp = handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap();

        while spoke_rx.try_recv().is_ok() {}
        assert!(matches!(
            spoke.handle_request(&kid, Request::VerifyPinUnlock {
                pin: "482910".into(),
                grant_mins: 15,
                username: None,
                target: None,
            }),
            Response::Ok { data: ResponseData::PinUnlocked { .. } }
        ));
        // Immediate StatusChanged event on Spoke must already report allowed=true (not stale ManualLock).
        let status_ev = spoke_rx.try_recv().expect("StatusChanged after PIN unlock");
        assert!(matches!(status_ev, Event::StatusChanged { ref access, .. } if access.allowed));

        // Applying a stale/older-Hub response MUST preserve the unsynced PIN unlock & cleared manual lock!
        let grant_ids = || {
            let mut ids: Vec<_> = spoke.lock_store().active_grants(1001, chrono::Utc::now()).unwrap().into_iter().map(|g| g.id).collect();
            ids.sort();
            ids
        };
        let unlocked = grant_ids();
        apply_spoke_bundle(&spoke, stale_hub_resp).unwrap();
        assert_eq!(grant_ids(), unlocked, "a stale sync must keep the minutes just unlocked");
        match spoke.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => {
                assert!(children[0].access.allowed, "stale/older-hub sync must not wipe unsynced PIN unlock");
            }
            other => panic!("unexpected: {other:?}"),
        }

        // Now complete real sync to Hub -> Hub clears manual_lock_until and persists grants.
        apply_spoke_bundle(&spoke, handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap()).unwrap();
        for (label, node) in [("hub", &hub), ("spoke", &spoke)] {
            match node.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) {
                Response::Ok { data: ResponseData::Status { children, .. } } => {
                    assert!(children[0].access.allowed, "{label} manual lock must stay cleared after sync");
                    assert_eq!(children[0].child.manual_lock_until, None);
                }
                other => panic!("unexpected {label} status: {other:?}"),
            }
        }

        // A NEW manual lock issued on the Hub AFTER the PIN unlock must still lock the Spoke.
        assert!(matches!(
            hub.handle_request(&admin, Request::LockChild { username: "alex".into(), minutes: Some(45) }),
            Response::Ok { .. }
        ));
        apply_spoke_bundle(&spoke, handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap()).unwrap();
        match spoke.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => {
                assert!(!children[0].access.allowed, "newer Hub manual lock must take effect on Spoke");
                assert_eq!(children[0].access.lock_reason, Some(vesper_common::protocol::LockReason::ManualLock));
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[tokio::test]
    async fn spoke_pin_unlock_during_bedtime_and_app_block_survives_hub_sync() {
        use chrono::Timelike;

        let mut hub = make_state(15);
        hub.sync.role = SyncRole::Hub;
        hub.sync.device_id = "hub-pc".into();
        let mut spoke = make_state(0);
        spoke.sync.role = SyncRole::Spoke;
        spoke.sync.device_id = "kid-laptop".into();

        let admin = PeerIdentity::synthetic(0, "parent", true);
        let kid = PeerIdentity::synthetic(1001, "alex", false);

        enroll(&hub, &admin, "alex", 1001, "Alex");
        enroll(&spoke, &admin, "alex", 1001, "Alex");
        assert!(matches!(
            hub.handle_request(&admin, Request::SetParentPin { pin: "482910".into(), current_pin: None }),
            Response::Ok { data: ResponseData::PinUpdated }
        ));

        // Configure an allowed window strictly in the past (2h..1h ago) so right now is downtime/bedtime.
        let now_local = Local::now();
        let win_start = (now_local - chrono::Duration::minutes(120)).time();
        let win_end = (now_local - chrono::Duration::minutes(60)).time();
        let sched = DaySchedule {
            day_mask: ALL_DAYS_MASK,
            daily_limit_mins: Some(240),
            allowed_windows: vec![vesper_common::protocol::TimeWindow {
                start: chrono::NaiveTime::from_hms_opt(win_start.hour(), win_start.minute(), 0).unwrap(),
                end: chrono::NaiveTime::from_hms_opt(win_end.hour(), win_end.minute(), 0).unwrap(),
            }],
        };
        assert!(matches!(
            hub.handle_request(&admin, Request::SetSchedule { username: "alex".into(), schedules: vec![sched] }),
            Response::Ok { .. }
        ));
        assert!(matches!(
            hub.handle_request(&admin, Request::AddAppRule {
                username: "alex".into(),
                label: "TF2".into(),
                match_type: AppMatchType::SteamAppId,
                match_value: "440".into(),
                action: AppAction::Block,
                daily_limit_mins: None,
                allowed_day_mask: None,
                allowed_window: None,
            }),
            Response::Ok { .. }
        ));
        assert!(matches!(
            hub.handle_request(&admin, Request::SetFocusMode {
                username: "alex".into(),
                minutes: Some(60),
                pause_budget: true,
                reason: Some("Homework".into()),
            }),
            Response::Ok { .. }
        ));

        // Sync to Spoke -> Alex is locked out for bedtime.
        apply_spoke_bundle(&spoke, handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap()).unwrap();
        match spoke.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => {
                assert!(!children[0].access.allowed);
                assert_eq!(children[0].access.lock_reason, Some(vesper_common::protocol::LockReason::OutsideAllowedHours));
            }
            other => panic!("unexpected: {other:?}"),
        }

        // Parent PIN unlock (+30m) during bedtime on Spoke -> survives repeated Hub syncs!
        assert!(matches!(
            spoke.handle_request(&kid, Request::VerifyPinUnlock {
                pin: "482910".into(),
                grant_mins: 30,
                username: None,
                target: None,
            }),
            Response::Ok { data: ResponseData::PinUnlocked { .. } }
        ));
        for _ in 0..2 {
            apply_spoke_bundle(&spoke, handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap()).unwrap();
        }
        for (label, node) in [("hub", &hub), ("spoke", &spoke)] {
            match node.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) {
                Response::Ok { data: ResponseData::Status { children, .. } } => {
                    assert!(children[0].access.allowed, "{label} must stay unlocked past bedtime after sync");
                    assert!(children[0].active_grants.iter().any(|g| g.kind == GrantKind::DowntimeBypass));
                }
                other => panic!("unexpected {label} status: {other:?}"),
            }
        }

        // Targeted Parent PIN unlock for a blocked game (steam:440) during Focus Mode -> allows steam:440
        // across Hub sync while keeping other games (steam:730) blocked by Focus Mode.
        assert!(matches!(
            spoke.handle_request(&kid, Request::VerifyPinUnlock {
                pin: "482910".into(),
                grant_mins: 30,
                username: None,
                target: Some("steam:440".into()),
            }),
            Response::Ok { data: ResponseData::PinUnlocked { grant } }
                if grant.kind == GrantKind::AppUnlock && grant.target.as_deref() == Some("steam:440")
        ));
        apply_spoke_bundle(&spoke, handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap()).unwrap();

        let sess = FakeProvider::new(vec![active_session("s1", 1001, "alex")]);
        let games = FakeProcessProvider::new(vec![
            RunningApp::from_metadata(8001, 1001, "hl2_linux".into(), "hl2_linux".into(), None, Some("440".into()), None),
            RunningApp::from_metadata(8002, 1001, "cs2".into(), "cs2".into(), None, Some("730".into()), None),
        ]);
        spoke.tick(&sess, &games, Duration::from_secs(5), Local::now());
        assert_eq!(
            *games.signals.lock().unwrap(),
            vec![(8002, false)],
            "PIN-unlocked steam:440 must stay running while other games stay blocked by Focus Mode"
        );
    }

    #[test]
    fn bedtime_logs_out_only_a_child_with_the_switch_and_only_at_bedtime() {
        let state = make_state(0);
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        enroll(&state, &admin, "alex", 1001, "Alex");
        enroll(&state, &admin, "maya", 1002, "Maya");
        let window = |start, end| vec![TimeWindow::parse(&format!("{start}-{end}")).unwrap()];
        let set_schedule = |mins| for username in ["alex", "maya"] {
            let schedules = vec![
                DaySchedule { day_mask: WEEKDAY_MASK, daily_limit_mins: mins, allowed_windows: window("07:00", "20:30") },
                DaySchedule { day_mask: WEEKEND_MASK, daily_limit_mins: mins, allowed_windows: window("07:00", "21:30") },
            ];
            assert!(matches!(state.handle_request(&admin, Request::SetSchedule { username: username.into(), schedules }), Response::Ok { .. }));
        };
        let switch = |enabled| assert!(matches!(state.handle_request(&admin, Request::SetBedtimeLogout { username: "alex".into(), enabled }), Response::Ok { .. }));
        let sessions = || FakeProvider::new(vec![active_session("a", 1001, "alex"), active_session("m", 1002, "maya"), active_session("p", 1000, "parent")]);
        let at = |sess: &FakeProvider, h, m| {
            // A Wednesday.
            state.tick(sess, &FakeProcessProvider::new(vec![]), Duration::from_secs(1), Local.with_ymd_and_hms(2026, 1, 7, h, m, 0).unwrap());
            let left: Vec<String> = sess.sessions.lock().unwrap().iter().map(|s| s.id.clone()).collect();
            (left.concat(), sess.locked_ids.lock().unwrap().concat())
        };
        set_schedule(None);
        assert_eq!(at(&sessions(), 20, 31), ("amp".into(), "am".into()), "off by default");
        at(&sessions(), 12, 0);

        switch(true);
        let mut rx = state.subscribe();
        let sess = sessions();
        assert_eq!(at(&sess, 20, 26), ("amp".into(), String::new()));
        let warnings: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|e| match e { Event::Warning { username, message, .. } => Some((username, message)), _ => None }).collect();
        assert_eq!(warnings, [
            ("alex".to_string(), "4 minute(s) until bedtime. You will be logged out at 20:30, so save your work.".to_string()),
            ("maya".to_string(), "4 minute(s) until bedtime (20:30).".to_string()),
        ]);
        assert_eq!(at(&sess, 20, 31), ("mp".into(), "m".into()));
        // Signing in again that night only locks the screen.
        sess.sessions.lock().unwrap().push(active_session("b", 1001, "alex"));
        assert_eq!(at(&sess, 20, 32), ("mpb".into(), "mb".into()));
        // The next bedtime counts again, also for a session that is locked.
        at(&sessions(), 12, 0);
        let sess = sessions();
        sess.sessions.lock().unwrap()[0].locked = true;
        assert_eq!(at(&sess, 20, 31), ("mp".into(), "m".into()));
        at(&sessions(), 12, 0);

        // No School Today moves bedtime to the weekend's.
        state.lock_store().set_child_holiday_date(1001, Some("2026-01-07")).unwrap();
        assert_eq!(at(&sessions(), 20, 31), ("amp".into(), "m".into()));
        assert_eq!(at(&sessions(), 21, 31).0, "mp");
        state.lock_store().set_child_holiday_date(1001, None).unwrap();
        at(&sessions(), 12, 0);

        // Running out of daily time, or a parent's lock, only locks the screen.
        set_schedule(Some(0));
        assert_eq!(at(&sessions(), 15, 0), ("amp".into(), "am".into()));
        set_schedule(None);
        at(&sessions(), 12, 0);
        state.lock_store().set_manual_lock(1001, Some(Utc::now() + chrono::Duration::days(3650))).unwrap();
        assert_eq!(at(&sessions(), 15, 0), ("amp".into(), "a".into()));
    }

    #[test]
    fn a_parent_can_grant_time_while_a_child_is_logged_out() {
        struct SlowLogout { sessions: FakeProvider, state: Arc<DaemonState>, works: bool }
        impl SessionProvider for SlowLogout {
            fn list_sessions(&self) -> (Vec<SessionInfo>, Option<String>) { self.sessions.list_sessions() }
            fn lock_session(&self, id: &str) -> Result<(), String> { self.sessions.lock_session(id) }
            fn stop_lingering(&self, name: &str) -> Result<(), String> { self.sessions.stop_lingering(name) }
            fn log_out(&self, _uid: u32) -> Result<(), String> {
                let state = self.state.clone();
                std::thread::spawn(move || state.handle_request(&PeerIdentity::synthetic(1000, "parent", true), Request::GrantTime {
                    username: "alex".into(), kind: GrantKind::ScreenTime, minutes: 10, target: None, reason: None,
                }));
                std::thread::sleep(Duration::from_millis(300));
                if self.works { Ok(()) } else { Err("refused".into()) }
            }
        }
        for works in [true, false] {
            let state = Arc::new(make_state(0));
            let admin = PeerIdentity::synthetic(1000, "parent", true);
            enroll(&state, &admin, "alex", 1001, "Alex");
            let schedules = vec![DaySchedule { day_mask: ALL_DAYS_MASK, daily_limit_mins: None, allowed_windows: vec![TimeWindow::parse("07:00-20:30").unwrap()] }];
            assert!(matches!(state.handle_request(&admin, Request::SetSchedule { username: "alex".into(), schedules }), Response::Ok { .. }));
            state.lock_store().set_bedtime_logout(1001, true).unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let provider = SlowLogout { sessions: FakeProvider::new(vec![active_session("a", 1001, "alex")]), state: state.clone(), works };
                state.tick(&provider, &FakeProcessProvider::new(vec![]), Duration::from_secs(1), Local.with_ymd_and_hms(2026, 1, 7, 20, 31, 0).unwrap());
                let _ = tx.send(provider.sessions.locked_ids.lock().unwrap().clone());
            });
            let locked = rx.recv_timeout(Duration::from_secs(10)).expect("the check for limits must not freeze");
            assert_eq!(locked.is_empty(), works, "the screen locks when the log-out fails");
        }
    }

    #[test]
    fn bedtime_never_logs_out_another_account_that_got_the_childs_number() {
        let state = make_state(0);
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        enroll(&state, &admin, "alex", 1001, "Alex");
        let day = DaySchedule { day_mask: ALL_DAYS_MASK, daily_limit_mins: None, allowed_windows: vec![TimeWindow::parse("07:00-20:30").unwrap()] };
        assert!(matches!(state.handle_request(&admin, Request::SetSchedule { username: "alex".into(), schedules: vec![day] }), Response::Ok { .. }));
        assert!(matches!(state.handle_request(&admin, Request::SetBedtimeLogout { username: "alex".into(), enabled: true }), Response::Ok { .. }));
        // Alex's account was deleted, and Linux gave its number to a new account.
        let sess = FakeProvider::new(vec![active_session("g", 1001, "guest")]);
        state.tick(&sess, &FakeProcessProvider::new(vec![]), Duration::from_secs(1), Local.with_ymd_and_hms(2026, 1, 7, 20, 31, 0).unwrap());
        assert_eq!(sess.sessions.lock().unwrap().len(), 1, "the other account keeps its session");
        assert_eq!(*sess.locked_ids.lock().unwrap(), ["g"], "it only locks, as a session of that number always did");
    }

    #[test]
    fn only_a_child_with_the_switch_is_on_the_no_login_list_and_only_at_bedtime() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = make_state(0);
        state.web_socket_path = dir.path().join("web.sock");
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        enroll(&state, &admin, "alex", 1001, "Alex");
        enroll(&state, &admin, "maya", 1002, "Maya");
        let schedule = |mins| for username in ["alex", "maya"] {
            let day = DaySchedule { day_mask: ALL_DAYS_MASK, daily_limit_mins: mins, allowed_windows: vec![TimeWindow::parse("07:00-20:30").unwrap()] };
            assert!(matches!(state.handle_request(&admin, Request::SetSchedule { username: username.into(), schedules: vec![day] }), Response::Ok { .. }));
        };
        let list = |h, m| {
            state.tick(&FakeProvider::new(vec![]), &FakeProcessProvider::new(vec![]), Duration::from_secs(1), Local.with_ymd_and_hms(2026, 1, 7, h, m, 0).unwrap());
            std::fs::read_to_string(dir.path().join("no-login")).unwrap_or_default()
        };
        schedule(None);
        assert_eq!(list(20, 31), "", "off by default");
        assert!(matches!(state.handle_request(&admin, Request::SetBedtimeNoLogin { username: "alex".into(), enabled: true }), Response::Ok { .. }));
        assert_eq!([list(20, 29), list(20, 31), list(6, 59), list(7, 1)], ["", "alex\n", "alex\n", ""]);
        // Running out of daily time or a parent's lock only locks the screen.
        schedule(Some(0));
        assert_eq!(list(15, 0), "");
        schedule(None);
        state.lock_store().set_manual_lock(1001, Some(Utc::now() + chrono::Duration::days(3650))).unwrap();
        assert_eq!(list(15, 0), "");
        state.lock_store().set_manual_lock(1001, None).unwrap();
        // Extra time opens it again.
        assert_eq!(list(20, 31), "alex\n");
        state.lock_store().add_grant(NewGrant {
            child_uid: 1001, kind: GrantKind::DowntimeBypass, target: None, delta_mins: 30,
            expires_at: Utc::now() + chrono::Duration::days(3650), granted_by: "parent", reason: None,
        }).unwrap();
        assert_eq!(list(20, 32), "");
    }

    #[test]
    fn bedtime_switches_sync_and_survive_a_move_but_not_a_restore() {
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        let (hub, spoke) = (make_state(15), make_state(15));
        for s in [&hub, &spoke] {
            enroll(s, &admin, "alex", 1001, "Alex");
        }
        let on = |s: &DaemonState| { let store = s.lock_store(); (store.get_bedtime_logout(1001), store.get_bedtime_no_login(1001)) };
        let resp = || handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap();
        assert_eq!(on(&hub), (false, false));
        assert!(matches!(hub.handle_request(&admin, Request::SetBedtimeLogout { username: "alex".into(), enabled: true }), Response::Ok { .. }));
        apply_spoke_bundle(&spoke, resp()).unwrap();
        assert_eq!(on(&spoke), (true, false));
        assert!(matches!(hub.handle_request(&admin, Request::SetBedtimeNoLogin { username: "alex".into(), enabled: true }), Response::Ok { .. }));
        apply_spoke_bundle(&spoke, resp()).unwrap();
        assert_eq!(on(&spoke), (true, true));

        // A Hub that does not know the switches does not send them.
        let mut old = serde_json::to_value(resp()).unwrap();
        for switch in ["bedtime_logout", "bedtime_no_login"] {
            assert!(old["children"][0].as_object_mut().unwrap().remove(switch).is_some());
        }
        apply_spoke_bundle(&spoke, serde_json::from_value(old).unwrap()).unwrap();
        assert_eq!(on(&spoke), (false, false));

        hub.lock_store().note_tray_confirms_lock(1001).unwrap();
        let snapshot = hub.export_hub_snapshot_bytes().unwrap();
        let next = make_state(15);
        next.replace_database(&snapshot, "move", Some((&hub.next_term("http://192.168.1.21:8480", "").unwrap(), ""))).unwrap();
        let child = next.lock_store().get_child_by_username("alex").unwrap().unwrap().uid;
        let store = next.lock_store();
        assert_eq!((store.get_bedtime_logout(child), store.get_bedtime_no_login(child)), (true, true));
        assert!(!store.tray_confirms_lock(child), "the old computer's tray says nothing about this one");
        drop(store);

        hub.restore_hub_snapshot_bytes(&snapshot, "parent").unwrap();
        assert_eq!(on(&hub), (false, false));
    }

    #[test]
    fn unlimited_daytime_enforces_bedtime_apps_web_timebank_and_sync() {
        use chrono::Timelike;
        let mut hub = make_state(0);
        hub.sync.role = SyncRole::Hub;
        hub.sync.device_id = "hub-1".into();
        let mut spoke = make_state(0);
        spoke.sync.role = SyncRole::Spoke;
        spoke.sync.device_id = "spoke-1".into();
        let admin = PeerIdentity::synthetic(0, "parent", true);
        let kid = PeerIdentity::synthetic(1001, "alex", false);

        enroll(&hub, &admin, "alex", 1001, "Alex");
        enroll(&spoke, &admin, "alex", 1001, "Alex");

        // Configure unlimited general daytime (no daily cap) with a bedtime window ending in ~10m,
        // plus Block All Games, Block Chat Apps, Limit Browsers (30m/d), and Social Media website bans.
        let now_local = Local::now();
        let start_today = (now_local - chrono::Duration::hours(2)).time();
        let end_soon = (now_local + chrono::Duration::minutes(10)).time();
        let start_hm = chrono::NaiveTime::from_hms_opt(start_today.hour(), start_today.minute(), 0).unwrap();
        let end_hm = chrono::NaiveTime::from_hms_opt(end_soon.hour(), end_soon.minute(), 0).unwrap();
        assert!(matches!(
            hub.handle_request(&admin, Request::SetSchedule {
                username: "alex".into(),
                schedules: vec![
                    DaySchedule {
                        day_mask: ALL_DAYS_MASK,
                        daily_limit_mins: None,
                        allowed_windows: vec![vesper_common::protocol::TimeWindow { start: start_hm, end: end_hm }],
                    },
                ],
            }),
            Response::Ok { .. }
        ));
        assert!(matches!(
            hub.handle_request(&admin, Request::AddAppRule {
                username: "alex".into(), label: "All Games".into(),
                match_type: AppMatchType::Category, match_value: "games".into(),
                action: AppAction::Block, daily_limit_mins: None,
                allowed_day_mask: None, allowed_window: None,
            }),
            Response::Ok { .. }
        ));
        assert!(matches!(
            hub.handle_request(&admin, Request::AddAppRule {
                username: "alex".into(), label: "Chat & Social Apps".into(),
                match_type: AppMatchType::Category, match_value: "chat".into(),
                action: AppAction::Block, daily_limit_mins: None,
                allowed_day_mask: None, allowed_window: None,
            }),
            Response::Ok { .. }
        ));
        assert!(matches!(
            hub.handle_request(&admin, Request::AddAppRule {
                username: "alex".into(), label: "Web Browsers".into(),
                match_type: AppMatchType::Category, match_value: "browsers".into(),
                action: AppAction::Limit, daily_limit_mins: Some(30),
                allowed_day_mask: None, allowed_window: None,
            }),
            Response::Ok { .. }
        ));
        for domain in ["instagram.com", "tiktok.com"] {
            assert!(matches!(
                hub.handle_request(&admin, Request::UpsertWebRule {
                    username: "alex".into(), domain: domain.into(),
                    action: vesper_common::protocol::WebRuleAction::Block, daily_limit_mins: None, pause_mins: None,
                }),
                Response::Ok { .. }
            ));
        }

        // Sync Hub -> Spoke and verify unlimited daytime + bedtime + app & web rules survive sync.
        apply_spoke_bundle(&spoke, handle_hub_heartbeat(&hub, build_spoke_heartbeat(&spoke), None).unwrap()).unwrap();

        match spoke.handle_request(&kid, Request::GetStatus { username: None }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => {
                let st = &children[0];
                assert!(st.access.allowed);
                assert_eq!(st.access.daily_limit_secs, None);
                assert!(st.access.limited_by_window);
                assert!(st.access.window_ends_at.is_some());
                assert_eq!(st.active_web_rules_count, 2);
                assert_eq!(st.active_app_limits.len(), 3);
                assert!(st.active_app_limits.iter().any(|r| r.label == "All Games" && !r.allowed_now));
                assert!(st.active_app_limits.iter().any(|r| r.label == "Chat & Social Apps" && !r.allowed_now));
                assert!(st.active_app_limits.iter().any(|r| r.label == "Web Browsers" && r.allowed_now && r.remaining_secs == Some(1800)));
            }
            other => panic!("unexpected spoke status: {other:?}"),
        }

        // During unlimited daytime near bedtime (10m left):
        // - Warning message must say "until bedtime" (not "of screen time remaining").
        // - Blocked game (Sober/Roblox Flatpak) and chat app (Vesktop Flatpak) are terminated!
        // - Browser (Brave) stays running and accrues against its 30m limit.
        let mut rx = spoke.subscribe();
        let sess = FakeProvider::new(vec![active_session("s1", 1001, "alex")]);
        let procs = FakeProcessProvider::new(vec![
            RunningApp::from_metadata(9001, 1001, "sober".into(), "sober".into(), Some("org.vinegarhq.Sober".into()), None, None),
            RunningApp::from_metadata(9002, 1001, "electron".into(), "electron".into(), Some("dev.vencord.Vesktop".into()), None, None),
            RunningApp::from_metadata(9003, 1001, "brave".into(), "brave".into(), None, None, None),
        ]);
        spoke.tick(&sess, &procs, Duration::from_secs(30), now_local);
        assert!(sess.locked_ids.lock().unwrap().is_empty(), "general daytime must not lock before bedtime");
        let signaled: Vec<u32> = procs.signals.lock().unwrap().iter().map(|(pid, _)| *pid).collect();
        assert!(signaled.contains(&9001) && signaled.contains(&9002), "game & chat apps must be terminated during unlimited daytime");
        assert!(!signaled.contains(&9003), "browser under its 30m limit must remain allowed");

        let mut saw_bedtime_warning = false;
        let mut blocked_count = 0usize;
        while let Ok(evt) = rx.try_recv() {
            match evt {
                Event::Warning { message, .. } if message.contains("until bedtime") => saw_bedtime_warning = true,
                Event::AppBlocked { .. } => blocked_count += 1,
                _ => {}
            }
        }
        assert!(saw_bedtime_warning, "warning during unlimited daytime must mention bedtime");
        assert_eq!(blocked_count, 2, "must emit AppBlocked for both game and chat app");

        // Time Bank redemption on an unlimited-daytime child extends bedtime via DowntimeBypass!
        assert!(matches!(
            hub.handle_request(&admin, Request::AdjustTimeBank { username: "alex".into(), delta_mins: 30, reason: Some("Chores".into()) }),
            Response::Ok { .. }
        ));
        assert!(matches!(
            hub.handle_request(&admin, Request::RedeemTimeBank { minutes: 30, username: Some("alex".into()) }),
            Response::Ok { data: ResponseData::TimeBank { balance_mins: 0, .. } }
        ));
        match hub.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => {
                assert!(children[0].active_grants.iter().any(|g| g.kind == GrantKind::DowntimeBypass));
                assert!(children[0].access.remaining_secs.unwrap() >= 38 * 60);
            }
            other => panic!("unexpected hub status after bank redeem: {other:?}"),
        }

        // ConfigBackup roundtrip preserves unlimited daytime (daily_limit_mins: None) + bedtime + rules.
        let backup = match hub.handle_request(&admin, Request::ExportConfig) {
            Response::Ok { data: ResponseData::ConfigExport(b) } => b,
            other => panic!("unexpected export: {other:?}"),
        };
        assert_eq!(backup.children[0].schedules[0].daily_limit_mins, None);
        assert_eq!(backup.children[0].schedules[0].allowed_windows.len(), 1);
        let restored = make_state(0);
        enroll(&restored, &admin, "alex", 1001, "Alex");
        assert!(matches!(restored.handle_request(&admin, Request::ImportConfig { backup }), Response::Ok { .. }));
        match restored.handle_request(&admin, Request::GetSchedule { username: "alex".into() }) {
            Response::Ok { data: ResponseData::Schedules { schedules, .. } } => {
                assert_eq!(schedules[0].daily_limit_mins, None);
                assert_eq!(schedules[0].allowed_windows.len(), 1);
            }
            other => panic!("unexpected restored schedule: {other:?}"),
        }
    }

    #[test]
    fn per_app_and_category_unlock_requests_work_during_unlimited_daytime() {
        let state = make_state(0);
        let admin = PeerIdentity::synthetic(0, "parent", true);
        let child = PeerIdentity::synthetic(1001, "alex", false);
        enroll(&state, &admin, "alex", 1001, "Alex");

        // Open daytime (no daily limit) with All Games + Chat & Social Apps blocked.
        let now_local = Local::now();
        let start = (now_local - chrono::Duration::hours(2)).time();
        let end = (now_local + chrono::Duration::hours(3)).time();
        assert!(matches!(
            state.handle_request(&admin, Request::SetSchedule {
                username: "alex".into(),
                schedules: vec![DaySchedule {
                    day_mask: ALL_DAYS_MASK,
                    daily_limit_mins: None,
                    allowed_windows: vec![vesper_common::protocol::TimeWindow { start, end }],
                }],
            }),
            Response::Ok { .. }
        ));
        for (label, cat) in [("All Games", "games"), ("Chat & Social Apps", "chat")] {
            assert!(matches!(
                state.handle_request(&admin, Request::AddAppRule {
                    username: "alex".into(),
                    label: label.into(),
                    match_type: AppMatchType::Category,
                    match_value: cat.into(),
                    action: AppAction::Block,
                    daily_limit_mins: None,
                    allowed_day_mask: None,
                    allowed_window: None,
                }),
                Response::Ok { .. }
            ));
        }

        let sess = FakeProvider::new(vec![active_session("s1", 1001, "alex")]);
        let mut rx = state.subscribe();

        // 1. Launching Steam (a game launcher) and Sober (a specific game) under All Games block:
        //    - Steam emits AppBlocked with target "category:games" / label "All Games"
        //    - Sober emits AppBlocked with target "flatpak:org.vinegarhq.Sober" / label "Sober"
        let procs = FakeProcessProvider::new(vec![
            RunningApp::from_metadata(9101, 1001, "steam".into(), "steam".into(), None, None, None),
            RunningApp::from_metadata(9102, 1001, "sober".into(), "sober".into(), Some("org.vinegarhq.Sober".into()), None, None),
        ]);
        state.tick(&sess, &procs, Duration::from_secs(10), now_local);

        let mut blocked_events: Vec<(String, String)> = Vec::new();
        while let Ok(evt) = rx.try_recv() {
            if let Event::AppBlocked { app_key, app_label, .. } = evt {
                blocked_events.push((app_key, app_label));
            }
        }
        assert!(
            blocked_events.iter().any(|(k, l)| k == "category:games" && l == "All Games"),
            "blocking Steam launcher under category:games must emit category:games / All Games, got {blocked_events:?}"
        );
        assert!(
            blocked_events.iter().any(|(k, l)| k == "flatpak:org.vinegarhq.Sober" && l == "Sober"),
            "blocking Sober under category:games must keep specific app key + friendly label, got {blocked_events:?}"
        );

        // 2. Child requests per-app unlock for Sober (+20m) and parent approves.
        let req_id = match state.handle_request(&child, Request::SubmitRequest {
            kind: RequestKind::UnlockApp,
            target: Some("flatpak:org.vinegarhq.Sober".into()),
            requested_mins: 20,
            note: Some("Playing with Maya".into()),
        }) {
            Response::Ok { data: ResponseData::Request(r) } => r.id,
            other => panic!("unexpected submit response: {other:?}"),
        };
        assert!(matches!(
            state.handle_request(&admin, Request::ResolveRequest {
                request_id: req_id,
                approve: true,
                override_mins: None,
            }),
            Response::Ok { .. }
        ));

        // Sober now runs freely, while Steam (other games) is STILL blocked!
        let procs2 = FakeProcessProvider::new(vec![
            RunningApp::from_metadata(9201, 1001, "steam".into(), "steam".into(), None, None, None),
            RunningApp::from_metadata(9202, 1001, "sober".into(), "sober".into(), Some("org.vinegarhq.Sober".into()), None, None),
        ]);
        state.tick(&sess, &procs2, Duration::from_secs(10), now_local);
        let sig2: Vec<u32> = procs2.signals.lock().unwrap().iter().map(|(pid, _)| *pid).collect();
        assert!(!sig2.contains(&9202), "approved per-app Sober unlock must allow Sober");
        assert!(sig2.contains(&9201), "per-app Sober unlock must not unlock Steam/other games");

        // Immediate follow-up request is rate-limited while the 20m Sober unlock has >10m remaining.
        assert!(matches!(
            state.handle_request(&child, Request::SubmitRequest {
                kind: RequestKind::UnlockApp,
                target: Some("category:games".into()),
                requested_mins: 30,
                note: Some("Too early".into()),
            }),
            Response::Error { code: ErrorCode::RateLimited, .. }
        ));

        // Advance the Sober cooldown so it is within the 10-minute re-request window (9m left).
        {
            let store = state.lock_store();
            let mut cd = store.get_child_request_cooldown(1001).unwrap().expect("cooldown recorded");
            cd.expires_at = chrono::Utc::now() + chrono::Duration::minutes(9);
            store.set_child_request_cooldown(1001, Some(&cd)).unwrap();
        }

        // 3. Child requests All Games ("category:games") for +30m, parent approves, then parent adds +15m (stacks to ~45m!).
        let games_req_id = match state.handle_request(&child, Request::SubmitRequest {
            kind: RequestKind::UnlockApp,
            target: Some("category:games".into()),
            requested_mins: 30,
            note: Some("Chores finished".into()),
        }) {
            Response::Ok { data: ResponseData::Request(r) } => r.id,
            other => panic!("unexpected games submit response: {other:?}"),
        };
        assert!(matches!(
            state.handle_request(&admin, Request::ResolveRequest {
                request_id: games_req_id,
                approve: true,
                override_mins: None,
            }),
            Response::Ok { .. }
        ));
        assert!(matches!(
            state.handle_request(&admin, Request::GrantTime {
                username: "alex".into(),
                kind: GrantKind::AppUnlock,
                minutes: 15,
                target: Some("category:games".into()),
                reason: Some("Bonus game time".into()),
            }),
            Response::Ok { .. }
        ));

        // Status reflects All Games unlocked with stacked ~45m remaining, while Chat stays blocked!
        match state.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => {
                let games_lim = children[0].active_app_limits.iter().find(|l| l.match_value == "games").expect("games limit");
                assert!(games_lim.allowed_now, "All Games must be allowed after category:games unlock");
                assert!(games_lim.remaining_secs.unwrap_or(0) >= 44 * 60, "stacked 30m+15m unlock should have >= 44m left, got {:?}", games_lim.remaining_secs);
                let chat_lim = children[0].active_app_limits.iter().find(|l| l.match_value == "chat").expect("chat limit");
                assert!(!chat_lim.allowed_now, "Chat & Social Apps must remain blocked");
            }
            other => panic!("unexpected status: {other:?}"),
        }

        // Even during Focus Mode, an explicit category:games AppUnlock allows Steam + Steam game while chat stays blocked!
        assert!(matches!(
            state.handle_request(&admin, Request::SetFocusMode {
                username: "alex".into(),
                minutes: Some(45),
                pause_budget: false,
                reason: Some("Study".into()),
            }),
            Response::Ok { .. }
        ));
        let procs3 = FakeProcessProvider::new(vec![
            RunningApp::from_metadata(9301, 1001, "steam".into(), "steam".into(), None, None, None),
            RunningApp::from_metadata(9302, 1001, "StardewValley".into(), "StardewValley".into(), None, Some("413150".into()), None),
            RunningApp::from_metadata(9303, 1001, "discord".into(), "discord".into(), Some("com.discordapp.Discord".into()), None, None),
        ]);
        state.tick(&sess, &procs3, Duration::from_secs(10), now_local);
        let sig3: Vec<u32> = procs3.signals.lock().unwrap().iter().map(|(pid, _)| *pid).collect();
        assert!(!sig3.contains(&9301) && !sig3.contains(&9302), "category:games unlock must allow both Steam and Steam games");
        assert!(sig3.contains(&9303), "Discord must remain blocked");
    }

    #[test]
    fn specific_installed_game_picker_and_steam_per_game_unlock_flow() {
        let state = make_state(0);
        let admin = PeerIdentity::synthetic(0, "parent", true);
        let child = PeerIdentity::synthetic(1001, "alex", false);
        enroll(&state, &admin, "alex", 1001, "Alex");

        let now_local = Local::now();
        let start = (now_local - chrono::Duration::hours(2)).time();
        let end = (now_local + chrono::Duration::hours(3)).time();
        assert!(matches!(
            state.handle_request(&admin, Request::SetSchedule {
                username: "alex".into(),
                schedules: vec![DaySchedule {
                    day_mask: ALL_DAYS_MASK,
                    daily_limit_mins: None,
                    allowed_windows: vec![vesper_common::protocol::TimeWindow { start, end }],
                }],
            }),
            Response::Ok { .. }
        ));
        assert!(matches!(
            state.handle_request(&admin, Request::AddAppRule {
                username: "alex".into(),
                label: "All Games".into(),
                match_type: AppMatchType::Category,
                match_value: "games".into(),
                action: AppAction::Block,
                daily_limit_mins: None,
                allowed_day_mask: None,
                allowed_window: None,
            }),
            Response::Ok { .. }
        ));

        state.set_installed_apps_cache_for_test(vec![
            vesper_common::protocol::InstalledApp {
                label: "Steam".into(),
                match_type: AppMatchType::DesktopId,
                match_value: "steam".into(),
                source: "desktop".into(),
                category: Some("games".into()),
                device_name: None,
            },
            vesper_common::protocol::InstalledApp {
                label: "Stardew Valley".into(),
                match_type: AppMatchType::SteamAppId,
                match_value: "413150".into(),
                source: "steam".into(),
                category: Some("games".into()),
                device_name: None,
            },
            vesper_common::protocol::InstalledApp {
                label: "Cyberpunk 2077".into(),
                match_type: AppMatchType::SteamAppId,
                match_value: "1091500".into(),
                source: "steam".into(),
                category: Some("games".into()),
                device_name: None,
            },
            vesper_common::protocol::InstalledApp {
                label: "Sober".into(),
                match_type: AppMatchType::Flatpak,
                match_value: "org.vinegarhq.Sober".into(),
                source: "flatpak".into(),
                category: Some("games".into()),
                device_name: None,
            },
            vesper_common::protocol::InstalledApp {
                label: "Firefox".into(),
                match_type: AppMatchType::DesktopId,
                match_value: "firefox".into(),
                source: "desktop".into(),
                category: Some("browsers".into()),
                device_name: None,
            },
        ]);

        // Status exposes installed games (excluding Steam store and non-game browsers) for bar popout picker.
        match state.handle_request(&child, Request::GetStatus { username: None }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => {
                let games = &children[0].requestable_games;
                let keys: Vec<&str> = games.iter().map(|g| g.app_key.as_str()).collect();
                assert_eq!(keys, vec!["steam:1091500", "flatpak:org.vinegarhq.Sober", "steam:413150"]);
                assert!(games.iter().all(|g| !g.allowed_now));
            }
            other => panic!("unexpected status: {other:?}"),
        }

        // Target label resolution maps steam:413150 to "Stardew Valley" for notifications.
        assert_eq!(state.resolve_target_label(Some(1001), "steam:413150"), "Stardew Valley");

        // Child picks Stardew Valley from bar popout and parent approves +30m.
        let req_id = match state.handle_request(&child, Request::SubmitRequest {
            kind: RequestKind::UnlockApp,
            target: Some("steam:413150".into()),
            requested_mins: 30,
            note: Some("Co-op farm with Maya".into()),
        }) {
            Response::Ok { data: ResponseData::Request(r) } => r.id,
            other => panic!("unexpected submit: {other:?}"),
        };
        assert!(matches!(
            state.handle_request(&admin, Request::ResolveRequest {
                request_id: req_id,
                approve: true,
                override_mins: None,
            }),
            Response::Ok { .. }
        ));

        // Status immediately shows Stardew Valley allowed (~30m left) while Cyberpunk & Sober stay blocked.
        match state.handle_request(&child, Request::GetStatus { username: None }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => {
                let games = &children[0].requestable_games;
                assert_eq!(games[0].app_key, "steam:413150");
                assert!(games[0].allowed_now);
                assert!(games[0].remaining_secs.unwrap_or(0) >= 29 * 60);
                assert!(games.iter().filter(|g| g.app_key != "steam:413150").all(|g| !g.allowed_now));
            }
            other => panic!("unexpected status after approve: {other:?}"),
        }

        // Running tick: Steam client (required to host Stardew Valley) and Stardew Valley are ALLOWED,
        // while launching another Steam game (Cyberpunk) or Sober is STILL BLOCKED!
        let sess = FakeProvider::new(vec![active_session("s1", 1001, "alex")]);
        let procs = FakeProcessProvider::new(vec![
            RunningApp::from_metadata(9401, 1001, "steam".into(), "steam".into(), None, None, None),
            RunningApp::from_metadata(9402, 1001, "StardewValley".into(), "StardewValley".into(), None, Some("413150".into()), None),
            RunningApp::from_metadata(9403, 1001, "Cyberpunk".into(), "Cyberpunk".into(), None, Some("1091500".into()), None),
            RunningApp::from_metadata(9404, 1001, "sober".into(), "sober".into(), Some("org.vinegarhq.Sober".into()), None, None),
        ]);
        state.tick(&sess, &procs, Duration::from_secs(10), now_local);
        let sig: Vec<u32> = procs.signals.lock().unwrap().iter().map(|(pid, _)| *pid).collect();
        assert!(!sig.contains(&9401), "Steam client must be allowed while a specific Steam game is unlocked");
        assert!(!sig.contains(&9402), "Unlocked Stardew Valley must run");
        assert!(sig.contains(&9403), "Non-unlocked Steam game must stay blocked");
        assert!(sig.contains(&9404), "Non-unlocked Flatpak game must stay blocked");
    }

    #[test]
    fn tick_apps_handles_multibyte_utf8_app_unlock_target_when_steam_runs() {
        let state = make_state(15);
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        enroll(&state, &admin, "alex", 1001, "Alex");
        let now_local = Local.with_ymd_and_hms(2026, 4, 8, 16, 0, 0).unwrap();

        // Block all games by category so Steam triggers `steam_game_unlock_until`.
        assert!(matches!(
            state.handle_request(&admin, Request::AddAppRule {
                username: "alex".into(),
                label: "All Games".into(),
                match_type: AppMatchType::Category,
                match_value: "games".into(),
                action: AppAction::Block,
                daily_limit_mins: None,
                allowed_day_mask: None,
                allowed_window: None,
            }),
            Response::Ok { .. }
        ));

        // Active AppUnlock grants whose byte index 6 splits a multi-byte UTF-8 char ("abcdeé", "🎮🎮")
        // plus an empty "steam:" prefix must not panic and must not unlock Steam.
        for target in ["abcdeé", "🎮🎮", "steam:"] {
            assert!(matches!(
                state.handle_request(&admin, Request::GrantTime {
                    username: "alex".into(),
                    kind: GrantKind::AppUnlock,
                    minutes: 30,
                    target: Some(target.into()),
                    reason: None,
                }),
                Response::Ok { .. }
            ));
        }

        let sess = FakeProvider::new(vec![active_session("s1", 1001, "alex")]);
        let procs = FakeProcessProvider::new(vec![
            RunningApp::from_metadata(9501, 1001, "steam".into(), "steam".into(), None, None, None),
        ]);
        state.tick(&sess, &procs, Duration::from_secs(10), now_local);
        let sig: Vec<u32> = procs.signals.lock().unwrap().iter().map(|(pid, _)| *pid).collect();
        assert!(sig.contains(&9501), "non-Steam UTF-8 targets must not panic or unlock Steam");

        // Adding a real Steam game unlock alongside the UTF-8 targets still allows Steam cleanly.
        assert!(matches!(
            state.handle_request(&admin, Request::GrantTime {
                username: "alex".into(),
                kind: GrantKind::AppUnlock,
                minutes: 30,
                target: Some("STEAM:413150".into()),
                reason: None,
            }),
            Response::Ok { .. }
        ));
        let procs2 = FakeProcessProvider::new(vec![
            RunningApp::from_metadata(9502, 1001, "steam".into(), "steam".into(), None, None, None),
        ]);
        state.tick(&sess, &procs2, Duration::from_secs(10), now_local);
        let sig2: Vec<u32> = procs2.signals.lock().unwrap().iter().map(|(pid, _)| *pid).collect();
        assert!(!sig2.contains(&9502), "valid steam:<id> unlock must allow Steam alongside UTF-8 grants");
    }

    #[tokio::test]
    async fn idle_connections_from_one_account_are_capped() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("ctl.sock");
        let listener = bind_ctl_socket(&path).await.unwrap();
        tokio::spawn(serve_ctl(listener, Arc::new(make_state(0))));
        let mut idle = Vec::new();
        for _ in 0..200 { idle.push(UnixStream::connect(&path).await.unwrap()); }
        // The newest one is turned away at once instead of holding a file descriptor.
        let mut byte = [0u8; 1];
        let closed = tokio::time::timeout(Duration::from_secs(2), idle.last_mut().unwrap().read(&mut byte)).await;
        assert!(matches!(closed, Ok(Ok(0) | Err(_))), "200 idle connections were all kept open");
        drop(idle);
        tokio::time::sleep(Duration::from_millis(200)).await;
        let mut stream = UnixStream::connect(&path).await.unwrap();
        stream.write_all(b"{\"cmd\":\"ping\"}\n").await.unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).await.unwrap();
        assert!(line.contains("ok"), "{line}");
    }

    #[test]
    fn a_laptop_paired_by_code_stays_a_spoke() {
        let state = make_state(0);
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        state.lock_store().set_setting("sync_spoke_enabled", "true").unwrap();
        assert_eq!(state.effective_sync_role(), SyncRole::Spoke);
        for request in [Request::RotateSyncToken, Request::PrepareHubPairing { device_name: None, kids: vec![] }] {
            assert!(matches!(state.handle_request(&admin, request), Response::Error { code: ErrorCode::BadRequest, .. }));
            assert_eq!(state.effective_sync_role(), SyncRole::Spoke);
        }
    }

    #[test]
    fn program_names_with_accents_do_not_stop_enforcement() {
        // Byte 4 from the end of each name falls inside a multi-byte character.
        for name in ["Pokémon", "日本語", "a🎮bc"] {
            let state = make_state(15);
            let admin = PeerIdentity::synthetic(1000, "parent", true);
            enroll(&state, &admin, "alex", 1001, "Alex");
            assert!(matches!(
                state.handle_request(&admin, Request::AddAppRule {
                    username: "alex".into(), label: "Steam".into(), match_type: AppMatchType::Binary, match_value: "steam".into(),
                    action: AppAction::Block, daily_limit_mins: None, allowed_day_mask: None, allowed_window: None,
                }),
                Response::Ok { .. }
            ));
            let native = crate::apps::parse_proc_process(9601, 1001, name.into(), name.into(), format!("/games/{name}\0").as_bytes(), b"").unwrap();
            let wine = crate::apps::parse_proc_process(9603, 1001, name.into(), "wine".into(), format!("wine\0{name}\0C:\\Games\\{name}.exe\0").as_bytes(), b"");
            if name == "Pokémon" {
                assert_eq!(wine.as_ref().and_then(|w| w.category.as_deref()), Some("games"));
            }
            let steam = RunningApp::from_metadata(9602, 1001, "steam".into(), "steam".into(), None, None, None);
            let procs = FakeProcessProvider::new([Some(native), wine, Some(steam)].into_iter().flatten().collect());
            state.tick(&FakeProvider::new(vec![active_session("s1", 1001, "alex")]), &procs, Duration::from_secs(10), Local::now());
            assert!(procs.signals.lock().unwrap().iter().any(|(pid, _)| *pid == 9602), "{name}: rules must still be enforced");
        }
    }

    #[tokio::test]
    async fn guardian_console_blocks_cross_site_csrf_over_tailscale_serve_and_tcp() {
        let state = Arc::new(make_state(0));
        let dir = tempdir().unwrap();
        let sock = dir.path().join("web-csrf.sock");
        let unix_cfg = Arc::new(WebConfig { allowed_parents: vec!["parent@example.com".into()], allow_dev_unauth: false });
        let unix_srv = tokio::spawn(serve_web(
            bind_web_socket(&sock).await.unwrap(),
            Arc::clone(&state),
            unix_cfg,
        ));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let tcp_srv = tokio::spawn(serve_tcp_listener(
            listener,
            Arc::clone(&state),
            Arc::new(WebConfig { allowed_parents: vec![], allow_dev_unauth: true }),
        ));

        let pin_body = r#"{"pin":"482910"}"#;
        // 1. Cross-site CORS simple POST (text/plain + Sec-Fetch-Site: cross-site + evil Origin) -> 403!
        let cross_site_req = format!(
            "POST /api/settings/pin HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-Host: hub.family.ts.net:8443\r\nX-Forwarded-Proto: https\r\nTailscale-User-Login: parent@example.com\r\nOrigin: https://evil.example\r\nSec-Fetch-Site: cross-site\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{pin_body}",
            pin_body.len()
        );
        assert!(raw_unix_http(&sock, &cross_site_req).await.starts_with("HTTP/1.1 403 Forbidden"));

        // 2. Same-site (non-same-origin) Sec-Fetch-Site -> 403!
        let same_site_req = format!(
            "POST /api/settings/pin HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-Host: hub.family.ts.net:8443\r\nX-Forwarded-Proto: https\r\nTailscale-User-Login: parent@example.com\r\nOrigin: https://hub.family.ts.net:8443\r\nSec-Fetch-Site: same-site\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{pin_body}",
            pin_body.len()
        );
        assert!(raw_unix_http(&sock, &same_site_req).await.starts_with("HTTP/1.1 403 Forbidden"));

        // 3. Missing Sec-Fetch-Site with mismatched Origin (or Origin: null) -> 403!
        let bad_origin_req = format!(
            "POST /api/settings/pin HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-Host: hub.family.ts.net:8443\r\nX-Forwarded-Proto: https\r\nTailscale-User-Login: parent@example.com\r\nOrigin: https://evil.example\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{pin_body}",
            pin_body.len()
        );
        assert!(raw_unix_http(&sock, &bad_origin_req).await.starts_with("HTTP/1.1 403 Forbidden"));
        let null_origin_req = format!(
            "POST /api/settings/pin HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-Host: hub.family.ts.net:8443\r\nX-Forwarded-Proto: https\r\nTailscale-User-Login: parent@example.com\r\nOrigin: null\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{pin_body}",
            pin_body.len()
        );
        assert!(raw_unix_http(&sock, &null_origin_req).await.starts_with("HTTP/1.1 403 Forbidden"));

        // 4. Scheme mismatch against X-Forwarded-Proto -> 403!
        let bad_scheme_req = format!(
            "POST /api/settings/pin HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-Host: hub.family.ts.net:8443\r\nX-Forwarded-Proto: https\r\nTailscale-User-Login: parent@example.com\r\nOrigin: http://hub.family.ts.net:8443\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{pin_body}",
            pin_body.len()
        );
        assert!(raw_unix_http(&sock, &bad_scheme_req).await.starts_with("HTTP/1.1 403 Forbidden"));

        // 5. CORS simple POST with text/plain or missing Content-Type (even without Origin/Sec-Fetch-Site) -> 415!
        let text_plain_req = format!(
            "POST /api/settings/pin HTTP/1.1\r\nHost: localhost\r\nTailscale-User-Login: parent@example.com\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{pin_body}",
            pin_body.len()
        );
        assert!(raw_unix_http(&sock, &text_plain_req).await.starts_with("HTTP/1.1 415 Unsupported Media Type"));
        let no_ct_req = "POST /api/family/resume HTTP/1.1\r\nHost: localhost\r\nTailscale-User-Login: parent@example.com\r\nContent-Length: 0\r\n\r\n";
        assert!(raw_unix_http(&sock, no_ct_req).await.starts_with("HTTP/1.1 415 Unsupported Media Type"));

        // 6. CORS preflight OPTIONS -> 405 without Access-Control-Allow-Origin.
        let opts_resp = raw_unix_http(&sock, "OPTIONS /api/settings/pin HTTP/1.1\r\nHost: localhost\r\nOrigin: https://evil.example\r\n\r\n").await;
        assert!(opts_resp.starts_with("HTTP/1.1 405 Method Not Allowed"));
        assert!(!opts_resp.to_ascii_lowercase().contains("access-control-allow-origin"));

        // Confirm none of the blocked attacks configured the Parent PIN.
        assert!(!state.build_setup_status().pin_configured);

        // 7. Legitimate Tailscale Serve UnixSocket POST (Host=localhost, X-Forwarded-Host=hub.family.ts.net:8443) -> 200 OK!
        let legit_ts_req = format!(
            "POST /api/settings/pin HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-Host: hub.family.ts.net:8443\r\nX-Forwarded-Proto: https\r\nTailscale-User-Login: parent@example.com\r\nOrigin: https://hub.family.ts.net:8443\r\nSec-Fetch-Site: same-origin\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n\r\n{pin_body}",
            pin_body.len()
        );
        assert!(raw_unix_http(&sock, &legit_ts_req).await.starts_with("HTTP/1.1 200 OK"));
        assert!(state.build_setup_status().pin_configured);

        // 8. Default port normalization (:443 omitted in Origin, present in X-Forwarded-Host) -> 200 OK!
        let legit_443_req = "POST /api/family/resume HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-Host: hub.family.ts.net:443\r\nX-Forwarded-Proto: https\r\nTailscale-User-Login: parent@example.com\r\nOrigin: https://hub.family.ts.net\r\nSec-Fetch-Site: same-origin\r\nContent-Type: application/json\r\nContent-Length: 0\r\n\r\n";
        assert!(raw_unix_http(&sock, legit_443_req).await.starts_with("HTTP/1.1 200 OK"));

        // 9. On unproxied TCP, spoofed X-Forwarded-Host must NOT bypass Origin vs Host verification.
        let tcp_spoof_req = format!(
            "POST /api/family/resume HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Forwarded-Host: evil.example\r\nOrigin: http://evil.example\r\nContent-Type: application/json\r\nContent-Length: 0\r\n\r\n",
            addr.port()
        );
        assert!(raw_tcp_http(addr, &tcp_spoof_req).await.starts_with("HTTP/1.1 403 Forbidden"));

        unix_srv.abort();
        tcp_srv.abort();
    }

    #[tokio::test]
    async fn sync_heartbeat_accepts_large_multi_kid_body_while_api_keeps_256kb_cap() {
        let mut hub = DaemonState::new(Store::open_in_memory().unwrap(), 0, 60);
        hub.sync = sync::SyncConfig {
            role: SyncRole::Hub,
            device_id: "hub-big".into(),
            device_name: "Hub".into(),
            hub_url: None,
            sync_token: Some("sync-secret-token-123456".into()),
            interval_secs: 15,
        };
        hub.lock_store().upsert_sync_device("spoke-big", "Kids PC", SyncRole::Spoke, "0.13.0", chrono::Utc::now()).unwrap();
        let state = Arc::new(hub);
        let dir = tempdir().unwrap();
        let sock = dir.path().join("web-sync-size.sock");
        let cfg = Arc::new(WebConfig { allowed_parents: vec!["parent@example.com".into()], allow_dev_unauth: false });
        let handle = tokio::spawn(serve_web(bind_web_socket(&sock).await.unwrap(), Arc::clone(&state), cfg));

        // Build a >300 KB valid SyncHeartbeatRequest (exceeds the 256 KB general HTTP cap).
        let big_apps: Vec<vesper_common::protocol::InstalledApp> = (0..1800)
            .map(|i| vesper_common::protocol::InstalledApp {
                label: format!("Example Application {i:04}"),
                match_type: AppMatchType::DesktopId,
                match_value: format!("org.example.app{i:04}.desktop"),
                source: "desktop".into(),
                category: Some("games".into()),
                device_name: None,
            })
            .collect();
        let hb = vesper_common::protocol::SyncHeartbeatRequest {
            device_id: "spoke-big".into(),
            device_name: "Kids PC".into(),
            version: "0.13.0".into(),
            platform: Default::default(),
            usage_today: vec![],
            pending_requests: vec![],
            maint_status: None,
            maint_job_updates: vec![],
            ssh_host: None,
            lan_ip: None,
            active_users: vec![],
            local_users: vec![],
            gliff_ready: false, remote_needs: None, remote_host_key: None,
            installed_apps: big_apps,
            bank_redemptions: vec![],
            app_usage_today: vec![],
            recent_events: vec![],
            web_usage_today: vec![],
            recent_web_visits: vec![],
            pin_unlocks: vec![],
            local_ai_check: None, remote_views: vec![],
            hub_term: None, login_gate: None, sessions_unreadable: false, admin_children: vec![], input_children: vec![], locks_on: None,
        };
        let hb_json = serde_json::to_string(&hb).unwrap();
        assert!(hb_json.len() > 260 * 1024, "test payload should exceed 256 KB (got {})", hb_json.len());

        let sync_resp = raw_unix_http(
            &sock,
            &post_json_req(
                "/api/sync/heartbeat",
                "Authorization: Bearer sync-secret-token-123456\r\n",
                &hb_json,
            ),
        )
        .await;
        assert!(sync_resp.starts_with("HTTP/1.1 200 OK"), "expected 200 for large sync heartbeat, got: {}", &sync_resp[..sync_resp.len().min(120)]);

        // Regular non-sync endpoints still enforce the 256 KB cap.
        let other_resp = raw_unix_http(
            &sock,
            "POST /api/kids HTTP/1.1\r\nHost: local\r\nTailscale-User-Login: parent@example.com\r\nContent-Type: application/json\r\nContent-Length: 276480\r\n\r\n",
        )
        .await;
        assert!(other_resp.starts_with("HTTP/1.1 413"), "expected 413 for oversized non-sync POST, got: {}", &other_resp[..other_resp.len().min(120)]);

        handle.abort();
        let _ = std::fs::remove_file(&sock);
    }

    #[test]
    fn tick_apps_preserves_individual_game_labels_enforces_desktop_games_and_prunes_stale_foot() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("vesper.db");
        let today = Local::now().date_naive();

        // 1. Seed a pre-upgrade DB with historical false positives (`bin:foot`, `desktop:foot-server`,
        //    `bin:walker`, `bin:reaper`, `bin:wine64-preloader`, `desktop:org.omarchy.screensaver`)
        //    alongside a real game (`steam:413150`).
        {
            let store = Store::open(&db_path).unwrap();
            store.add_child(1001, "alex", "Alex").unwrap();
            store.record_app_usage(1001, today, "bin:foot", "foot", Some("terminals"), 3600).unwrap();
            store.record_app_usage(1001, today, "desktop:foot-server", "Foot Server", Some("terminals"), 1800).unwrap();
            store.record_app_usage(1001, today, "desktop:org.omarchy.screensaver", "Screensaver", None, 900).unwrap();
            store.record_app_usage(1001, today, "bin:walker", "walker", None, 600).unwrap();
            store.record_app_usage(1001, today, "bin:reaper", "reaper", Some("games"), 300).unwrap();
            store.record_app_usage(1001, today, "bin:wine64-preloader", "wine64-preloader", Some("games"), 300).unwrap();
            store.record_app_usage(1001, today, "steam:413150", "Stardew Valley", Some("games"), 20).unwrap();
        }

        // 2. Starting DaemonState prunes all stale false-positive rows once while keeping Stardew Valley.
        let state = DaemonState::new(Store::open(&db_path).unwrap(), 15, 60);
        let after_prune = state.lock_store().app_usage_on_date(1001, today).unwrap();
        let keys_after: Vec<&str> = after_prune.iter().map(|u| u.app_key.as_str()).collect();
        assert_eq!(keys_after, vec!["steam:413150"], "stale false positives must be pruned on startup");

        // 3. Configure an "All Games" category limit (1 min/day) and populate installed catalog
        //    with a Steam game, Flatpak game, and a native `.desktop` game (`star-jumper`).
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        set_daily_limit(&state, &admin, "alex", 240);
        assert!(matches!(
            state.handle_request(
                &admin,
                Request::AddAppRule {
                    username: "alex".into(),
                    label: "All Games".into(),
                    match_type: AppMatchType::Category,
                    match_value: "games".into(),
                    action: AppAction::Limit,
                    daily_limit_mins: Some(1),
                    allowed_day_mask: None,
                    allowed_window: None,
                }
            ),
            Response::Ok { .. }
        ));
        state.set_installed_apps_cache_for_test(vec![
            InstalledApp {
                label: "Stardew Valley".into(),
                match_type: AppMatchType::SteamAppId,
                match_value: "413150".into(),
                source: "steam".into(),
                category: Some("games".into()),
                device_name: None,
            },
            InstalledApp {
                label: "Sober".into(),
                match_type: AppMatchType::Flatpak,
                match_value: "org.vinegarhq.Sober".into(),
                source: "flatpak".into(),
                category: Some("games".into()),
                device_name: None,
            },
            InstalledApp {
                label: "Star Jumper".into(),
                match_type: AppMatchType::DesktopId,
                match_value: "star-jumper".into(),
                source: "desktop".into(),
                category: Some("games".into()),
                device_name: None,
            },
            InstalledApp {
                label: "Spotify".into(),
                match_type: AppMatchType::Flatpak,
                match_value: "com.spotify.Client".into(),
                source: "flatpak".into(),
                category: None,
                device_name: None,
            },
        ]);

        let now = Local::now();
        let sess = FakeProvider::new(vec![active_session("s1", 1001, "alex")]);

        // Tick 1 (+10s): Stardew Valley (Steam), Star Jumper (native .desktop game launched WITHOUT
        // GIO_LAUNCHED_DESKTOP_FILE), Spotify (Flatpak), and interactive Foot.
        let procs = FakeProcessProvider::new(vec![
            RunningApp::from_metadata(6001, 1001, "StardewValley".into(), "StardewValley".into(), None, Some("413150".into()), None),
            RunningApp::from_metadata(6002, 1001, "star-jumper".into(), "star-jumper".into(), None, None, None),
            RunningApp::from_metadata(6003, 1001, "spotify".into(), "spotify".into(), Some("com.spotify.Client".into()), None, None),
            RunningApp::from_metadata(6004, 1001, "foot".into(), "foot".into(), None, None, None),
        ]);
        state.tick(&sess, &procs, Duration::from_secs(10), now);
        assert!(procs.signals.lock().unwrap().is_empty(), "under 60s pooled games limit");

        // Verify recorded usage has individual clean labels (NOT "All Games" or "Client" or lowercase "foot")
        // and that Star Jumper inherited `category: "games"` from its installed `.desktop` entry!
        let rows = state.lock_store().app_usage_on_date(1001, today).unwrap();
        let find_row = |key: &str| rows.iter().find(|r| r.app_key == key).cloned();
        let stardew = find_row("steam:413150").expect("Stardew Valley recorded");
        assert_eq!(stardew.app_label, "Stardew Valley", "category rule must NOT overwrite game label with 'All Games'");
        assert_eq!(stardew.category.as_deref(), Some("games"));

        let jumper = find_row("desktop:star-jumper").expect("native .desktop game enriched to desktop:star-jumper");
        assert_eq!(jumper.app_label, "Star Jumper");
        assert_eq!(jumper.category.as_deref(), Some("games"));

        let spotify = find_row("flatpak:com.spotify.Client").expect("Spotify Flatpak recorded");
        assert_eq!(spotify.app_label, "Spotify", "Flatpak Spotify must not be labeled 'Client'");

        let foot = find_row("bin:foot").expect("interactive Foot recorded");
        assert_eq!(foot.app_label, "Foot");
        assert_eq!(foot.category.as_deref(), Some("terminals"));

        // Tick 2 (+30s): pooled games usage hits 60s (20s + 10s + 10s + 30s >= 60s) -> native `.desktop` game
        // Star Jumper IS terminated under the broad `category:games` rule, while Spotify & Foot stay running!
        let procs2 = FakeProcessProvider::new(vec![
            RunningApp::from_metadata(6002, 1001, "star-jumper".into(), "star-jumper".into(), None, None, None),
            RunningApp::from_metadata(6003, 1001, "spotify".into(), "spotify".into(), Some("com.spotify.Client".into()), None, None),
            RunningApp::from_metadata(6004, 1001, "foot".into(), "foot".into(), None, None, None),
        ]);
        state.tick(&sess, &procs2, Duration::from_secs(30), now);
        let sigs: Vec<u32> = procs2.signals.lock().unwrap().iter().map(|(pid, _)| *pid).collect();
        assert!(sigs.contains(&6002), "native .desktop game must be enforced under category:games");
        assert!(!sigs.contains(&6003) && !sigs.contains(&6004), "Spotify and Foot must not be killed by games rule");

        // 4. Restarting DaemonState does NOT wipe legitimate interactive `Foot` usage recorded after
        //    the one-time stale cleanup already ran.
        drop(state);
        let restarted = DaemonState::new(Store::open(&db_path).unwrap(), 15, 60);
        let after_restart = restarted.lock_store().app_usage_on_date(1001, today).unwrap();
        assert!(
            after_restart.iter().any(|u| u.app_key == "bin:foot" && u.app_label == "Foot"),
            "subsequent legitimate interactive Foot usage must persist across daemon restarts"
        );
    }

    /// A child's computer with these programs, as their packages install them: the entry, its lines and the program that runs.
    const PACKAGED: &[(&str, &str, &str)] = &[
        ("firefox", "Exec=/usr/lib/firefox/firefox %u\nStartupWMClass=firefox\nCategories=Network;WebBrowser;", "firefox-bin"),
        ("google-chrome", "Exec=/usr/bin/google-chrome-stable %U\nStartupWMClass=Google-chrome\nCategories=Network;WebBrowser;", "chrome"),
        ("microsoft-edge", "Exec=/usr/bin/microsoft-edge-stable %U\nStartupWMClass=microsoft-edge\nCategories=Network;WebBrowser;", "msedge"),
        ("brave-browser", "Exec=brave %U\nStartupWMClass=brave-browser\nCategories=Network;WebBrowser;", "brave"),
        ("brave-origin", "Exec=brave-origin %U\nStartupWMClass=brave-origin\nCategories=Network;WebBrowser;", "brave-origin"),
        ("zen", "Exec=/opt/zen-browser-bin/zen-bin %u\nStartupWMClass=zen\nCategories=Network;WebBrowser;", "zen-bin"),
        ("vivaldi-stable", "Exec=/usr/bin/vivaldi-stable %U\nStartupWMClass=vivaldi\nCategories=Network;WebBrowser;", "vivaldi-bin"),
        ("localsend", "Exec=localsend\nCategories=Utility;Network;", "localsend_app"),
        ("dev.zed.Zed", "TryExec=zeditor\nExec=zeditor %U\nCategories=Utility;TextEditor;", "zed-editor"),
        ("libreoffice-startcenter", "Exec=libreoffice %U\nStartupWMClass=libreoffice-startcenter\nCategories=Office;", "soffice.bin"),
        ("libreoffice-writer", "Exec=libreoffice --writer %U\nStartupWMClass=libreoffice-writer\nCategories=Office;", "soffice.bin"),
        ("libreoffice-calc", "Exec=libreoffice --calc %U\nStartupWMClass=libreoffice-calc\nCategories=Office;", "soffice.bin"),
        ("gimp", "Exec=gimp-3.2 %U\nStartupWMClass=gimp\nCategories=Graphics;", "gimp-3.2"),
        ("YouTube", "Exec=omarchy-launch-webapp https://youtube.com/", ""),
    ];

    fn packaged_family() -> (tempfile::TempDir, DaemonState, PeerIdentity) {
        let tmp = tempfile::tempdir().unwrap();
        let entries = tmp.path().join("usr/share/applications");
        let own = tmp.path().join("home/alex/.local/share/applications");
        std::fs::create_dir_all(&entries).unwrap();
        std::fs::create_dir_all(&own).unwrap();
        for (id, lines, _) in PACKAGED {
            std::fs::write(entries.join(format!("{id}.desktop")), format!("[Desktop Entry]\nType=Application\nName={id}\n{lines}\n")).unwrap();
        }
        // An entry that the child wrote.
        std::fs::write(own.join("firefox-bin.desktop"), "[Desktop Entry]\nType=Application\nName=Mine\nExec=firefox-bin\n").unwrap();
        let state = DaemonState::new(Store::open_in_memory().unwrap(), 0, 60);
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        enroll(&state, &admin, "alex", 1001, "Alex");
        set_daily_limit(&state, &admin, "alex", 600);
        state.set_installed_catalog_for_test(crate::apps::discover_installed_catalog_in(&crate::apps::DiscoveryRoots {
            homes_dir: tmp.path().join("home"), system_flatpak_dir: tmp.path().join("none"), system_desktop_dirs: vec![entries],
        }));
        (tmp, state, admin)
    }

    fn entry_rule(state: &DaemonState, admin: &PeerIdentity, id: &str, action: AppAction, daily_limit_mins: Option<u32>) {
        assert!(matches!(state.handle_request(admin, Request::AddAppRule {
            username: "alex".into(), label: id.into(), match_type: AppMatchType::DesktopId, match_value: id.into(), action,
            daily_limit_mins, allowed_day_mask: None, allowed_window: None,
        }), Response::Ok { .. }));
    }

    /// The program `exe` as vesperd finds it: with its command line, and the launcher's mark if it has one.
    fn started(pid: u32, exe: &str, command: &[&str], mark: Option<&str>) -> RunningApp {
        let env = mark.map(|id| format!("GIO_LAUNCHED_DESKTOP_FILE=/usr/share/applications/{id}.desktop\0GIO_LAUNCHED_DESKTOP_FILE_PID={pid}")).unwrap_or_default();
        crate::apps::parse_proc_process(pid, 1001, command[0].into(), exe.into(), command.join("\0").as_bytes(), env.as_bytes()).expect("an app")
    }

    fn closed(state: &DaemonState, apps: Vec<RunningApp>, secs: u64) -> Vec<u32> {
        let procs = FakeProcessProvider::new(apps);
        state.tick(&FakeProvider::new(vec![active_session("s1", 1001, "alex")]), &procs, Duration::from_secs(secs), Local::now());
        let mut pids: Vec<u32> = procs.signals.lock().unwrap().iter().map(|(pid, _)| *pid).collect();
        pids.sort_unstable();
        pids
    }

    #[test]
    fn a_block_on_an_installed_app_holds_however_it_is_started() {
        for (id, _, exe) in PACKAGED.iter().filter(|(id, _, exe)| !exe.is_empty() && *id != "gimp" && !id.starts_with("libreoffice-w") && !id.starts_with("libreoffice-c")) {
            let (_tmp, state, admin) = packaged_family();
            entry_rule(&state, &admin, id, AppAction::Block, None);
            entry_rule(&state, &admin, "gimp", AppAction::Allow, None);
            // Its own command line and process name are the child's to choose, and so is the mark.
            let ways = vec![
                started(1, exe, &[exe], None),
                started(2, exe, &[exe], Some(id)),
                started(3, exe, &["gimp"], None),
                started(4, exe, &[exe], Some("gimp")),
                started(5, exe, &[exe], Some("firefox-bin")),
                started(6, "gimp-3.2", &["gimp-3.2"], Some("gimp")),
                started(7, "gimp-3.2", &[exe], None),
            ];
            assert_eq!(closed(&state, ways, 5), [1, 2, 3, 4, 5], "{id}: every way to start it, and nothing else");
        }
    }

    #[test]
    fn a_limit_on_libreoffice_covers_its_apps_and_one_on_writer_only_writer() {
        let writer = || vec![started(1, "soffice.bin", &["soffice.bin", "--writer"], Some("libreoffice-writer")), started(2, "soffice.bin", &["soffice.bin", "--writer"], None)];
        let others = || vec![started(3, "soffice.bin", &["soffice.bin", "--calc"], Some("libreoffice-calc")), started(4, "soffice.bin", &["soffice.bin"], None)];
        let all = || writer().into_iter().chain(others()).collect();
        for (id, expected) in [("libreoffice-writer", vec![1, 2]), ("libreoffice-startcenter", vec![1, 2, 3, 4])] {
            let (_tmp, state, admin) = packaged_family();
            entry_rule(&state, &admin, id, AppAction::Block, None);
            assert_eq!(closed(&state, all(), 5), expected, "{id}");
        }
        let offered = packaged_family().1.cached_local_installed_apps();
        assert!(!offered.iter().any(|a| a.match_value == "libreoffice-writer"), "only the whole of LibreOffice is offered");
    }

    #[test]
    fn time_in_an_app_counts_once_and_under_all_its_names() {
        let (_tmp, state, admin) = packaged_family();
        entry_rule(&state, &admin, "firefox", AppAction::Limit, Some(1));
        let today = Local::now().date_naive();
        // Counted earlier today, by a version that knew the program by two names.
        for (key, secs) in [("bin:firefox-bin", 30), ("desktop:firefox", 15), ("desktop:gimp", 500), ("bin:chrome", 500)] {
            state.lock_store().record_app_usage(1001, today, key, "x", None, secs).unwrap();
        }
        let used = || {
            let Response::Ok { data } = state.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) else { panic!("status") };
            let vesper_common::protocol::ResponseData::Status { children, .. } = data else { panic!("status") };
            children[0].active_app_limits[0].used_secs_today
        };
        assert_eq!(used(), 45);
        let both = || vec![started(1, "firefox-bin", &["firefox-bin"], None), started(2, "firefox-bin", &["firefox-bin"], Some("firefox"))];
        assert_eq!(closed(&state, both(), 10), [0u32; 0]);
        assert_eq!(used(), 55, "10 seconds with both open are 10 seconds");
        assert_eq!(closed(&state, both(), 5), [1, 2]);
        assert!(matches!(state.handle_request(&admin, Request::GrantTime { username: "alex".into(), minutes: 5, kind: GrantKind::AppUnlock, target: Some("desktop:firefox".into()), reason: None }), Response::Ok { .. }));
        assert_eq!(closed(&state, vec![started(3, "firefox-bin", &["firefox-bin"], None)], 5), [0u32; 0], "approved time opens it");

        entry_rule(&state, &admin, "libreoffice-startcenter", AppAction::Limit, Some(1));
        let office = || vec![started(4, "soffice.bin", &["soffice.bin"], Some("libreoffice-writer")), started(5, "soffice.bin", &["soffice.bin"], Some("libreoffice-calc"))];
        for _ in 0..5 { assert_eq!(closed(&state, office(), 10), [0u32; 0], "50 seconds with both open are under a minute"); }
        assert_eq!(closed(&state, office(), 10), [4, 5]);
    }

    #[test]
    fn a_limit_on_minecraft_covers_the_java_game_and_no_other_java_program() {
        let (_tmp, state, admin) = packaged_family();
        assert!(matches!(state.handle_request(&admin, Request::AddAppRule {
            username: "alex".into(), label: "Minecraft".into(), match_type: AppMatchType::Flatpak, match_value: "com.mojang.Minecraft".into(),
            action: AppAction::Limit, daily_limit_mins: Some(1), allowed_day_mask: None, allowed_window: None,
        }), Response::Ok { .. }));
        state.lock_store().record_app_usage(1001, Local::now().date_naive(), "bin:minecraft", "Minecraft", Some("games"), 55).unwrap();
        assert!(crate::apps::parse_proc_process(2, 1001, "java".into(), "java".into(), b"java\0-jar\0/home/alex/homework/Calc.jar", b"").is_none());
        let game = started(1, "java", &["java", "-cp", "client.jar", "net.minecraft.client.main.Main"], None);
        assert_eq!(closed(&state, vec![game], 5), [1], "with the time counted under its earlier name");
    }

    #[test]
    fn approved_time_for_chrome_does_not_open_chrome_beta() {
        let (_tmp, state, admin) = packaged_family();
        entry_rule(&state, &admin, "google-chrome", AppAction::Block, None);
        entry_rule(&state, &admin, "google-chrome-beta", AppAction::Block, None);
        assert!(matches!(state.handle_request(&admin, Request::GrantTime { username: "alex".into(), minutes: 5, kind: GrantKind::AppUnlock, target: Some("desktop:google-chrome".into()), reason: None }), Response::Ok { .. }));
        assert_eq!(closed(&state, vec![started(1, "chrome", &["chrome"], None), started(2, "google-chrome-beta", &["chrome"], None)], 5), [2]);
    }

    #[test]
    fn a_saved_limit_on_a_web_app_still_applies_when_its_entry_started_the_browser() {
        let (_tmp, state, admin) = packaged_family();
        entry_rule(&state, &admin, "YouTube", AppAction::Block, None);
        assert_eq!(closed(&state, vec![started(1, "chrome", &["chrome"], Some("YouTube")), started(2, "chrome", &["chrome"], None)], 5), [1]);
        let app = state.cached_local_installed_apps().into_iter().find(|a| a.match_value == "YouTube").unwrap();
        assert_eq!(app.source, "webapp", "the parent page offers its website instead");
    }

    #[test]
    fn fun_time_is_shared_counted_once_and_longer_on_weekends() {
        let state = DaemonState::new(Store::open_in_memory().unwrap(), 0, 60);
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        enroll(&state, &admin, "alex", 1001, "Alex");
        set_daily_limit(&state, &admin, "alex", 600);
        let limit = |label: &str, match_type, match_value: &str, daily_limit_mins| {
            assert!(matches!(state.handle_request(&admin, Request::AddAppRule {
                username: "alex".into(), label: label.into(), match_type, match_value: match_value.into(), action: AppAction::Limit,
                daily_limit_mins, allowed_day_mask: None, allowed_window: None,
            }), Response::Ok { .. }));
        };
        limit("All Games", AppMatchType::Category, "games", None);
        limit("Krita", AppMatchType::Flatpak, "org.kde.krita", None);
        limit("Terraria", AppMatchType::SteamAppId, "105600", Some(5));
        let site = Request::UpsertWebRule { username: "alex".into(), domain: "youtube.com".into(), action: WebRuleAction::Limit, daily_limit_mins: None, pause_mins: None };
        assert!(matches!(state.handle_request(&admin, site), Response::Ok { .. }));
        let fun_time = FunTime { weekday_mins: 2, weekend_mins: 4 };
        assert!(matches!(state.handle_request(&admin, Request::SetFunTime { username: "alex".into(), fun_time }), Response::Ok { .. }));

        let (stardew, krita, terraria) = (1, 2, 3);
        let runs = std::cell::Cell::new(6000);
        let app = |pid, name: &str, flatpak: Option<&str>, steam: Option<&str>| {
            RunningApp::from_metadata(runs.get() + pid, 1001, name.into(), name.into(), flatpak.map(Into::into), steam.map(Into::into), None)
        };
        let sess = FakeProvider::new(vec![active_session("s1", 1001, "alex")]);
        // Starts all three, runs them for `secs` and returns the ones Vesper closed.
        let play = |now: DateTime<Local>, secs| {
            runs.set(runs.get() + 10);
            let procs = FakeProcessProvider::new(vec![
                app(stardew, "StardewValley", None, Some("413150")), app(krita, "krita", Some("org.kde.krita"), None), app(terraria, "Terraria", None, Some("105600")),
            ]);
            state.tick(&sess, &procs, Duration::from_secs(secs), now);
            let mut closed: Vec<u32> = procs.signals.lock().unwrap().iter().map(|(pid, _)| pid - runs.get()).collect();
            closed.sort();
            closed
        };
        let used = |now: DateTime<Local>| {
            let store = state.lock_store();
            store.fun_time_used_secs(&store.get_child_by_uid(1001).unwrap().unwrap(), now.date_naive(), "")
        };

        // Wednesday: a game and Krita open together use Fun time once, and Terraria keeps its own limit.
        let wed = Local.with_ymd_and_hms(2026, 12, 23, 15, 0, 0).unwrap();
        assert!(play(wed, 50).is_empty());
        assert_eq!(used(wed), 50);
        state.lock_store().upsert_web_domain_usage(1001, &serde_json::from_value(serde_json::json!({ "date": "2026-12-23", "domain": "youtube.com", "visits": 1, "active_secs": 40 })).unwrap()).unwrap();
        assert_eq!(used(wed), 90);
        assert!(play(wed, 20).is_empty());
        assert_eq!(play(wed, 20), [stardew, krita]);

        // The weekend amount applies on Saturday, and on a weekday with no school.
        let sat = Local.with_ymd_and_hms(2026, 12, 26, 15, 0, 0).unwrap();
        for secs in [60, 60, 60] {
            assert!(play(sat, secs).is_empty());
        }
        assert_eq!(play(sat, 60), [stardew, krita]);
        state.lock_store().set_child_holiday_date(1001, Some("2026-12-23")).unwrap();
        assert!(play(wed, 0).is_empty());
        state.lock_store().set_child_holiday_date(1001, None).unwrap();
        assert_eq!(play(wed, 0), [stardew, krita]);

        // Approved Fun time opens everything in it again. An approved game opens only that game.
        let grant = |target: &str| state.lock_store().add_grant(NewGrant {
            child_uid: 1001, kind: GrantKind::AppUnlock, target: Some(target.into()), delta_mins: 30,
            expires_at: wed.to_utc() + chrono::Duration::minutes(30), granted_by: "parent", reason: None,
        }).unwrap();
        grant("steam:413150");
        assert_eq!(play(wed, 0), [krita]);
        grant("category:fun-time");
        assert!(play(wed, 0).is_empty());

        // The child sees one entry for all of it, and activity shows only real apps.
        let Response::Ok { data: ResponseData::Status { children, .. } } = state.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) else { panic!() };
        let fun: Vec<_> = children[0].active_app_limits.iter().filter(|l| !l.members.is_empty()).collect();
        assert_eq!(fun.len(), 1);
        assert_eq!((fun[0].label.as_str(), &fun[0].members[..]), ("Fun time", &["All Games".to_string(), "Krita".into(), "youtube.com".into()][..]));
        assert_eq!(children[0].active_app_limits.len(), 2);
        assert!(children[0].app_usage_today.iter().all(|u| u.app_label != "Fun time"));
    }

    #[test]
    fn approved_time_opens_only_that_website_and_only_while_it_lasts() {
        let state = make_state(15);
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        let alex = PeerIdentity::synthetic(1001, "alex", false);
        enroll(&state, &admin, "alex", 1001, "Alex");
        let all_day = |daily_limit_mins| {
            assert!(matches!(state.handle_request(&admin, Request::SetSchedule {
                username: "alex".into(), schedules: vec![DaySchedule { day_mask: ALL_DAYS_MASK, daily_limit_mins, allowed_windows: vec![] }],
            }), Response::Ok { .. }));
        };
        all_day(None);
        let today = Local::now().date_naive();
        for domain in ["youtube.com", "twitch.tv"] {
            let site = Request::UpsertWebRule { username: "alex".into(), domain: domain.into(), action: WebRuleAction::Limit, daily_limit_mins: Some(20), pause_mins: None };
            assert!(matches!(state.handle_request(&admin, site), Response::Ok { .. }));
            state.lock_store().add_web_domain_secs(1001, today, domain, 5 * 60).unwrap();
        }
        let blocked = || state.current_web_policies().0.into_iter().flat_map(|(_, p)| p.blocked_domains).collect::<Vec<_>>();
        // What the child's tray lists, and whether the child may use the computer.
        let status = || {
            let Response::Ok { data: ResponseData::Status { mut children, .. } } = state.handle_request(&alex, Request::GetStatus { username: None }) else { panic!() };
            let st = children.remove(0);
            let mut sites: Vec<_> = st.active_app_limits.into_iter().map(|l| (l.label, l.allowed_now, l.remaining_secs.unwrap().div_ceil(60))).collect();
            sites.sort();
            (sites, st.access.allowed)
        };
        let site = |domain: &str, open, mins| (domain.to_string(), open, mins);
        assert!(blocked().is_empty());
        assert_eq!(status(), (vec![site("twitch.tv", true, 15), site("youtube.com", true, 15)], true));
        for domain in ["youtube.com", "twitch.tv"] {
            state.lock_store().add_web_domain_secs(1001, today, domain, 15 * 60).unwrap();
        }
        assert_eq!(blocked(), ["twitch.tv", "youtube.com"]);

        let ask = Request::SubmitRequest { kind: RequestKind::UnlockApp, target: Some("youtube.com".into()), requested_mins: 30, note: None };
        let Response::Ok { data: ResponseData::Request(asked) } = state.handle_request(&alex, ask) else { panic!() };
        assert_eq!(blocked(), ["twitch.tv", "youtube.com"], "asking opens nothing");
        assert!(matches!(state.handle_request(&admin, Request::ResolveRequest { request_id: asked.id, approve: true, override_mins: None }), Response::Ok { .. }));
        assert_eq!(blocked(), ["twitch.tv"]);
        assert_eq!(status().0, [site("twitch.tv", false, 0), site("youtube.com", true, 30)]);

        // It gives no time on the computer: Lock, the daily limit and bedtime still hold.
        assert!(matches!(state.handle_request(&admin, Request::LockChild { username: "alex".into(), minutes: None }), Response::Ok { .. }));
        assert!(!status().1);
        assert!(matches!(state.handle_request(&admin, Request::UnlockChild { username: "alex".into() }), Response::Ok { .. }));
        assert!(status().1);
        all_day(Some(10));
        state.lock_store().record_usage(1001, today, 600, 0).unwrap();
        assert!(!status().1);
        let now = Local::now().time();
        let bedtime = vesper_common::protocol::TimeWindow { start: now + chrono::Duration::hours(2), end: now + chrono::Duration::hours(3) };
        assert!(matches!(state.handle_request(&admin, Request::SetSchedule {
            username: "alex".into(), schedules: vec![DaySchedule { day_mask: ALL_DAYS_MASK, daily_limit_mins: None, allowed_windows: vec![bedtime] }],
        }), Response::Ok { .. }));
        assert!(!status().1);

        // Time a parent gives without a request ends by itself.
        state.lock_store().add_grant(NewGrant {
            child_uid: 1001, kind: GrantKind::AppUnlock, target: Some("twitch.tv".into()), delta_mins: 1,
            expires_at: Utc::now() + chrono::Duration::milliseconds(1500), granted_by: "parent", reason: None,
        }).unwrap();
        assert!(blocked().is_empty());
        std::thread::sleep(Duration::from_secs(2));
        assert_eq!(blocked(), ["twitch.tv"]);
    }

    #[test]
    fn website_time_counts_while_the_page_is_open_and_stops_at_the_limit() {
        let state = DaemonState::new(Store::open_in_memory().unwrap(), 0, 60);
        let admin = PeerIdentity::synthetic(5000, "parent", true);
        // The files have to belong to the child, so the child is whoever runs this test.
        let kid = unsafe { libc::getuid() };
        enroll(&state, &admin, "alex", kid, "Alex");
        set_daily_limit(&state, &admin, "alex", 600);
        for (domain, daily_limit_mins) in [("youtube.com", Some(2)), ("twitch.tv", None)] {
            let site = Request::UpsertWebRule { username: "alex".into(), domain: domain.into(), action: WebRuleAction::Limit, daily_limit_mins, pause_mins: None };
            assert!(matches!(state.handle_request(&admin, site), Response::Ok { .. }));
        }
        assert!(matches!(state.handle_request(&admin, Request::AddAppRule {
            username: "alex".into(), label: "Krita".into(), match_type: AppMatchType::Flatpak, match_value: "org.kde.krita".into(), action: AppAction::Limit,
            daily_limit_mins: None, allowed_day_mask: None, allowed_window: None,
        }), Response::Ok { .. }));

        // This process stands in for the browser: it keeps its history open, as Chromium does. The first visit
        // is left over from a crash, and the second only redirected.
        let dir = tempfile::tempdir().unwrap();
        let history = rusqlite::Connection::open(dir.path().join("History")).unwrap();
        history.execute_batch(
            "CREATE TABLE urls (id INTEGER PRIMARY KEY, url TEXT, title TEXT);
             CREATE TABLE visits (url INTEGER, visit_time INTEGER, visit_duration INTEGER, transition INTEGER);
             INSERT INTO urls VALUES (1, 'https://m.youtube.com/watch?v=1', ''), (2, 'https://school.example.com/', ''), (3, 'https://www.twitch.tv/trains', '');",
        ).unwrap();
        let clock = std::cell::Cell::new((Local::now().timestamp() + 60 + 11_644_473_600) * 1_000_000);
        let visit = |url: i32, ago_secs: i64, transition: i64| {
            clock.set(clock.get() + 1000);
            history.execute("INSERT INTO visits VALUES (?1, ?2, 0, ?3)", (url, clock.get() - ago_secs * 1_000_000, transition)).unwrap();
        };
        visit(3, 3600, 0x2000_0000);
        visit(3, 0, 0);

        let app = |pid, name: &str, flatpak: Option<&str>| RunningApp::from_metadata(pid, kid, name.into(), name.into(), flatpak.map(Into::into), None, None);
        let procs = FakeProcessProvider::new(vec![app(std::process::id(), "brave", None), app(4_000_001, "krita", Some("org.kde.krita"))]);
        let now = Local::now();
        // A check counts what the one before it started to look at.
        let tick = |session: SessionInfo| {
            for secs in [0, 50] {
                state.tick(&FakeProvider::new(vec![session.clone()]), &procs, Duration::from_secs(secs), now);
                state.finish_web_readings();
            }
        };
        let used = |domain: &str| {
            let store = state.lock_store();
            store.pooled_web_usage_today_for_domain(&store.get_child_by_uid(kid).unwrap().unwrap(), now.date_naive(), domain, "")
        };
        let fun = || {
            let store = state.lock_store();
            store.fun_time_used_secs(&store.get_child_by_uid(kid).unwrap().unwrap(), now.date_naive(), "")
        };

        let active = || active_session("s1", kid, "alex");
        // Closing or leaving a page fills in how long it was open.
        let leave = |url: i32| { history.execute("UPDATE visits SET visit_duration = 9 WHERE url = ?1 AND visit_time > ?2", (url, clock.get() - 1_000_000_000)).unwrap(); };

        // The mobile site counts toward the youtube.com rule, but not while the child is away.
        visit(1, 0, 0x2000_0000);
        tick(active());
        tick(SessionInfo { idle: true, ..active() });
        assert_eq!((used("youtube.com"), used("m.youtube.com"), used("twitch.tv"), fun()), (50, 0, 0, 50));
        // Krita had Fun time to itself. Twitch and Krita together use it once.
        visit(3, 0, 0x2000_0000);
        tick(active());
        assert_eq!((used("youtube.com"), used("twitch.tv"), fun()), (50, 50, 100));
        // The child opens a school page, then closes it and is back on Twitch, then on YouTube.
        visit(2, 0, 0x2000_0000);
        tick(active());
        leave(2);
        tick(active());
        assert_eq!((used("school.example.com"), used("twitch.tv")), (50, 100));
        leave(3);

        // Two more checks reach the 2 minutes. After that the site is blocked and its time stands still.
        for _ in 0..4 {
            tick(active());
        }
        assert_eq!(used("youtube.com"), 150);
    }

    #[test]
    fn a_browser_listing_thousands_of_websites_still_counts_a_limited_one() {
        let dir = tempfile::tempdir().unwrap();
        let state = DaemonState::new(Store::open(&dir.path().join("vesper.db")).unwrap(), 0, 60);
        let admin = PeerIdentity::synthetic(5000, "parent", true);
        let kid = unsafe { libc::getuid() };
        enroll(&state, &admin, "alex", kid, "Alex");
        set_daily_limit(&state, &admin, "alex", 600);
        let site = Request::UpsertWebRule { username: "alex".into(), domain: "youtube.com".into(), action: WebRuleAction::Limit, daily_limit_mins: Some(30), pause_mins: None };
        assert!(matches!(state.handle_request(&admin, site), Response::Ok { .. }));

        // The child's own Firefox files list a window on each of thousands of made-up websites, and one on
        // YouTube after them all.
        let profile = dir.path().join("profile");
        std::fs::create_dir_all(profile.join("sessionstore-backups")).unwrap();
        let window = |url: String| serde_json::json!({ "selected": 1, "tabs": [{ "index": 1, "entries": [{ "url": url, "title": "" }] }] });
        let mut windows: Vec<_> = (0..3000).map(|i| window(format!("https://a{i:04}.example.com/"))).collect();
        windows.push(window("https://www.youtube.com/watch?v=1".into()));
        let session = serde_json::json!({ "windows": windows }).to_string();
        std::fs::write(profile.join("sessionstore-backups/recovery.jsonlz4"), [&b"mozLz40\0"[..], &lz4_flex::block::compress_prepend_size(session.as_bytes())].concat()).unwrap();
        let places = profile.join("places.sqlite");
        std::fs::write(&places, b"").unwrap();
        let program = dir.path().join("firefox");
        std::fs::copy("/bin/sh", &program).unwrap();
        // Keeps its places file open, as Firefox does.
        let mut browser = std::process::Command::new(&program).args(["-c", "read wait"]).stdin(std::process::Stdio::piped()).stderr(std::fs::File::open(&places).unwrap()).spawn().unwrap();

        let now = Local::now();
        let procs = ProcfsProvider { dry_run: true };
        let youtube = || {
            let store = state.lock_store();
            store.pooled_web_usage_today_for_domain(&store.get_child_by_uid(kid).unwrap().unwrap(), now.date_naive(), "youtube.com", "")
        };
        let mut checks = 0;
        while youtube() < 5 * 20 && checks < 200 {
            std::thread::sleep(Duration::from_millis(10));
            state.tick(&FakeProvider::new(vec![active_session("s1", kid, "alex")]), &procs, Duration::from_secs(5), now);
            state.finish_web_readings();
            checks += 1;
        }
        browser.kill().unwrap();
        browser.wait().unwrap();
        assert!(youtube() >= 5 * 20, "YouTube counts like any limited website");
        let sites: i64 = rusqlite::Connection::open(dir.path().join("vesper.db")).unwrap()
            .query_row("SELECT COUNT(*) FROM usage_web_daily WHERE child_uid = ?1", [kid], |r| r.get(0)).unwrap();
        assert!(sites <= 500, "{sites} websites kept for one day");
    }

    #[test]
    fn website_time_covers_all_of_a_childs_programs() {
        let state = DaemonState::new(Store::open_in_memory().unwrap(), 0, 60);
        let admin = PeerIdentity::synthetic(5000, "parent", true);
        let kid = unsafe { libc::getuid() };
        enroll(&state, &admin, "alex", kid, "Alex");
        set_daily_limit(&state, &admin, "alex", 600);

        let dir = tempfile::tempdir().unwrap();
        let history = dir.path().join("History");
        let at = (Local::now().timestamp() + 60 + 11_644_473_600) * 1_000_000;
        rusqlite::Connection::open(&history).unwrap().execute_batch(&format!(
            "CREATE TABLE urls (id, url, title); INSERT INTO urls VALUES (1, 'https://open.example.com/', '');
             CREATE TABLE visits (url, visit_time, visit_duration, transition); INSERT INTO visits VALUES (1, {at}, 0, 536870912);"
        )).unwrap();
        let program = dir.path().join("python3");
        std::fs::copy("/bin/sh", &program).unwrap();
        // Keeps the file open until it is killed, as a browser does.
        let mut browser = std::process::Command::new(&program).args(["-c", "read wait"]).stdin(std::process::Stdio::piped()).stderr(std::fs::File::open(&history).unwrap()).spawn().unwrap();

        let now = Local::now();
        let procs = ProcfsProvider { dry_run: true };
        let used = || {
            for _ in 0..2 {
                state.tick(&FakeProvider::new(vec![active_session("s1", kid, "alex")]), &procs, Duration::from_secs(5), now);
                state.finish_web_readings();
            }
            let store = state.lock_store();
            store.pooled_web_usage_today_for_domain(&store.get_child_by_uid(kid).unwrap().unwrap(), now.date_naive(), "open.example.com", "")
        };
        // It takes a moment to start.
        let counted = (0..50).any(|_| { std::thread::sleep(Duration::from_millis(20)); used() > 0 });
        browser.kill().unwrap();
        browser.wait().unwrap();
        assert!(counted);
    }

    #[test]
    fn hub_sync_rejects_infra_app_usage_from_older_spoke() {
        let hub = make_state(0);
        let admin = PeerIdentity::synthetic(0, "parent", true);
        enroll(&hub, &admin, "alex", 1001, "Alex");
        let today_s = Local::now().date_naive().format("%Y-%m-%d").to_string();

        let hb = vesper_common::protocol::SyncHeartbeatRequest {
            device_id: "spoke-legacy".into(),
            device_name: "Kid PC".into(),
            version: "0.13.1".into(),
            platform: Default::default(),
            usage_today: vec![],
            pending_requests: vec![],
            maint_status: None,
            maint_job_updates: vec![],
            ssh_host: None,
            lan_ip: None,
            active_users: vec!["alex".into()],
            local_users: vec![],
            gliff_ready: false, remote_needs: None, remote_host_key: None,
            installed_apps: vec![],
            bank_redemptions: vec![],
            app_usage_today: vec![
                vesper_common::protocol::ChildAppSyncUsage {
                    username: "alex".into(),
                    usage: vesper_common::protocol::AppUsageDay {
                        date: today_s.clone(),
                        app_key: "bin:walker".into(),
                        app_label: "walker".into(),
                        category: None,
                        active_secs: 600,
                        blocked_attempts: 0,
                    },
                },
                vesper_common::protocol::ChildAppSyncUsage {
                    username: "alex".into(),
                    usage: vesper_common::protocol::AppUsageDay {
                        date: today_s.clone(),
                        app_key: "desktop:org.omarchy.screensaver".into(),
                        app_label: "Screensaver".into(),
                        category: None,
                        active_secs: 900,
                        blocked_attempts: 0,
                    },
                },
                vesper_common::protocol::ChildAppSyncUsage {
                    username: "alex".into(),
                    usage: vesper_common::protocol::AppUsageDay {
                        date: today_s,
                        app_key: "steam:413150".into(),
                        app_label: "Stardew Valley".into(),
                        category: Some("games".into()),
                        active_secs: 1200,
                        blocked_attempts: 0,
                    },
                },
            ],
            recent_events: vec![],
            web_usage_today: vec![],
            recent_web_visits: vec![],
            pin_unlocks: vec![],
            local_ai_check: None, remote_views: vec![],
            hub_term: None, login_gate: None, sessions_unreadable: false, admin_children: vec![], input_children: vec![], locks_on: None,
        };
        let _ = crate::sync::handle_hub_heartbeat(&hub, hb, None).unwrap();
        let store = hub.lock_store();
        let child = store.get_child_by_username("alex").unwrap().unwrap();
        let pooled = store.pooled_app_usage_on_date(&child, Local::now().date_naive(), &hub.sync.device_id).unwrap();
        let keys: Vec<&str> = pooled.iter().map(|u| u.app_key.as_str()).collect();
        assert_eq!(keys, vec!["steam:413150"], "Hub must reject infra app keys synced from older Spokes");
    }

    #[test]
    fn request_rate_limits_enforce_single_pending_and_ten_min_reask_across_all_kinds() {
        let state = make_state(15);
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        let alex = PeerIdentity::synthetic(1001, "alex", false);
        let maya = PeerIdentity::synthetic(1002, "maya", false);
        enroll(&state, &admin, "alex", 1001, "Alex");
        enroll(&state, &admin, "maya", 1002, "Maya");
        // 60m daily limit, no bedtime window so tests are time-of-day independent.
        set_daily_limit(&state, &admin, "alex", 60);
        set_daily_limit(&state, &admin, "maya", 60);

        let today = Local::now().date_naive();
        state.lock_store().record_usage(1001, today, 60 * 60, 0).unwrap();

        // 1. Alex submits one MoreTime request -> allowed; second concurrent request -> RateLimited.
        let req1 = match state.handle_request(&alex, Request::SubmitRequest {
            kind: RequestKind::MoreTime,
            target: None,
            requested_mins: 30,
            note: Some("Finishing homework".into()),
        }) {
            Response::Ok { data: ResponseData::Request(r) } => r.id,
            other => panic!("expected first request ok, got {other:?}"),
        };
        assert!(matches!(
            state.handle_request(&alex, Request::SubmitRequest {
                kind: RequestKind::UnlockApp,
                target: Some("category:games".into()),
                requested_mins: 15,
                note: None,
            }),
            Response::Error { code: ErrorCode::RateLimited, .. }
        ));

        // ChildStatus surfaces PendingRequest eligibility for Alex while Maya remains unaffected.
        match state.handle_request(&alex, Request::GetStatus { username: None }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => {
                assert!(!children[0].request_eligibility.allowed);
                assert_eq!(
                    children[0].request_eligibility.reason,
                    Some(vesper_common::protocol::RequestBlockReason::PendingRequest)
                );
            }
            other => panic!("unexpected alex status: {other:?}"),
        }
        assert!(matches!(
            state.handle_request(&maya, Request::SubmitRequest {
                kind: RequestKind::MoreTime,
                target: None,
                requested_mins: 15,
                note: None,
            }),
            Response::Ok { data: ResponseData::Request(_) }
        ));

        // 2. Denying Alex's pending request clears the block immediately.
        assert!(matches!(
            state.handle_request(&admin, Request::ResolveRequest { request_id: req1, approve: false, override_mins: None }),
            Response::Ok { .. }
        ));
        let req2 = match state.handle_request(&alex, Request::SubmitRequest {
            kind: RequestKind::MoreTime,
            target: None,
            requested_mins: 30,
            note: None,
        }) {
            Response::Ok { data: ResponseData::Request(r) } => r.id,
            other => panic!("expected request after denial, got {other:?}"),
        };

        // 3. Approving +30m MoreTime blocks Alex until 10m before screen time expires (after 20m active use).
        assert!(matches!(
            state.handle_request(&admin, Request::ResolveRequest { request_id: req2, approve: true, override_mins: None }),
            Response::Ok { .. }
        ));
        match state.handle_request(&alex, Request::GetStatus { username: None }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => {
                let elig = &children[0].request_eligibility;
                assert!(!elig.allowed);
                assert_eq!(elig.reason, Some(vesper_common::protocol::RequestBlockReason::ApprovedCooldown));
                assert_eq!(elig.wait_secs, 20 * 60);
            }
            other => panic!("unexpected status after approve: {other:?}"),
        }
        assert!(matches!(
            state.handle_request(&alex, Request::SubmitRequest {
                kind: RequestKind::MoreTime,
                target: None,
                requested_mins: 15,
                note: None,
            }),
            Response::Error { code: ErrorCode::RateLimited, .. }
        ));

        // After 19m active use (11m left), still blocked.
        state.lock_store().record_usage(1001, today, 19 * 60, 0).unwrap();
        assert!(matches!(
            state.handle_request(&alex, Request::SubmitRequest {
                kind: RequestKind::MoreTime,
                target: None,
                requested_mins: 15,
                note: None,
            }),
            Response::Error { code: ErrorCode::RateLimited, .. }
        ));

        // After 1 more minute (10m left), eligible again!
        state.lock_store().record_usage(1001, today, 60, 0).unwrap();
        let req3 = match state.handle_request(&alex, Request::SubmitRequest {
            kind: RequestKind::DowntimeBypass,
            target: None,
            requested_mins: 30,
            note: None,
        }) {
            Response::Ok { data: ResponseData::Request(r) } => r.id,
            other => panic!("expected request at 10m left, got {other:?}"),
        };

        // 4. Approving DowntimeBypass with override_mins=10 leaves <=10m -> immediately eligible again.
        assert!(matches!(
            state.handle_request(&admin, Request::ResolveRequest { request_id: req3, approve: true, override_mins: Some(10) }),
            Response::Ok { .. }
        ));
        let req4 = match state.handle_request(&alex, Request::SubmitRequest {
            kind: RequestKind::UnlockApp,
            target: Some("steam:413150".into()),
            requested_mins: 30,
            note: None,
        }) {
            Response::Ok { data: ResponseData::Request(r) } => r.id,
            other => panic!("expected request after 10m override, got {other:?}"),
        };

        // 5. Approving +30m UnlockApp blocks until 10m before grant expiry.
        assert!(matches!(
            state.handle_request(&admin, Request::ResolveRequest { request_id: req4, approve: true, override_mins: None }),
            Response::Ok { .. }
        ));
        match state.handle_request(&alex, Request::GetStatus { username: None }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => {
                let elig = &children[0].request_eligibility;
                assert!(!elig.allowed);
                assert_eq!(elig.reason, Some(vesper_common::protocol::RequestBlockReason::ApprovedCooldown));
                assert!(elig.wait_secs >= 19 * 60 && elig.wait_secs <= 20 * 60);
                assert!(elig.retry_at.is_some());
                assert!(elig.grant_expires_at.is_some());
            }
            other => panic!("unexpected status after app unlock approve: {other:?}"),
        }
        assert!(matches!(
            state.handle_request(&alex, Request::SubmitRequest {
                kind: RequestKind::MoreTime,
                target: None,
                requested_mins: 15,
                note: None,
            }),
            Response::Error { code: ErrorCode::RateLimited, .. }
        ));
    }

    #[test]
    fn a_limit_warns_once_and_again_only_after_more_time() {
        let state = make_state(15);
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        enroll(&state, &admin, "alex", 1001, "Alex");
        set_daily_limit(&state, &admin, "alex", 24 * 60);
        assert!(matches!(
            state.handle_request(&admin, Request::AddAppRule {
                username: "alex".into(), label: "All Games".into(), match_type: AppMatchType::Category, match_value: "games".into(),
                action: AppAction::Limit, daily_limit_mins: Some(20), allowed_day_mask: None, allowed_window: None,
            }),
            Response::Ok { .. }
        ));
        let app = |pid, name: &str, steam: Option<&str>| RunningApp::from_metadata(pid, 1001, name.into(), name.into(), None, steam.map(Into::into), None);
        let sess = FakeProvider::new(vec![active_session("s1", 1001, "alex")]);
        // Plays for some checks of 30 seconds, beside Steam itself. Returns the apps named in five-minute warnings.
        let play = |games: &[&str], checks, now: DateTime<Local>| {
            let mut rx = state.subscribe();
            let mut open = vec![app(6000, "steam", None)];
            open.extend((6001..).zip(games).map(|(pid, id)| app(pid, "game", Some(id))));
            let procs = FakeProcessProvider::new(open);
            for _ in 0..checks {
                state.tick(&sess, &procs, Duration::from_secs(30), now);
            }
            let mut warned = Vec::new();
            while let Ok(evt) = rx.try_recv() {
                if let Event::AppWarning { app_key, level: vesper_common::protocol::WarningLevel::FiveMin, .. } = evt { warned.push(app_key); }
            }
            warned
        };

        // Steam and the game each use the limit, so 16 checks leave 4 of its 20 minutes.
        let monday = Local.with_ymd_and_hms(2026, 12, 21, 15, 0, 0).unwrap();
        assert_eq!(play(&["413150"], 16, monday), ["steam:413150"]);
        assert!(play(&["413150"], 1, monday).is_empty());
        let tuesday = monday + chrono::Duration::days(1);
        assert_eq!(play(&["413150"], 16, tuesday), ["steam:413150"], "a new day warns again");

        // More time for one game brings no warning for the other, and one of its own when that time runs down.
        state.lock_store().add_grant(NewGrant {
            child_uid: 1001, kind: GrantKind::AppUnlock, target: Some("steam:413150".into()), delta_mins: 30,
            expires_at: tuesday.to_utc() + chrono::Duration::minutes(30), granted_by: "parent", reason: None,
        }).unwrap();
        assert!(play(&["413150", "105600"], 1, tuesday).is_empty());
        assert!(play(&["413150"], 1, tuesday).is_empty());
        assert_eq!(play(&["413150"], 3, tuesday + chrono::Duration::minutes(26)), ["steam:413150"]);
    }

    #[test]
    fn app_blocked_cooldown_and_locked_session_suppression() {
        let mut state = make_state(15);
        state.app_kill_grace_secs = 0;
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        enroll(&state, &admin, "alex", 1001, "Alex");
        set_daily_limit(&state, &admin, "alex", 240);
        assert!(matches!(
            state.handle_request(&admin, Request::AddAppRule {
                username: "alex".into(),
                label: "Discord".into(),
                match_type: AppMatchType::Binary,
                match_value: "discord".into(),
                action: AppAction::Block,
                daily_limit_mins: None,
                allowed_day_mask: None,
                allowed_window: None,
            }),
            Response::Ok { .. }
        ));

        let now = FixedOffset::west_opt(7 * 3600).unwrap().with_ymd_and_hms(2026, 12, 3, 15, 0, 0).unwrap();
        let mut rx = state.subscribe();

        // 1. While session is locked, background blocked app is still killed silently with zero UI events.
        let mut locked_sess = active_session("s1", 1001, "alex");
        locked_sess.locked = true;
        let sess = FakeProvider::new(vec![locked_sess]);
        let procs = FakeProcessProvider::new(vec![
            RunningApp::from_metadata(6001, 1001, "discord".into(), "discord".into(), None, None, None),
        ]);
        state.tick(&sess, &procs, Duration::from_secs(5), now);
        assert_eq!(procs.signals.lock().unwrap().len(), 1, "blocked app must still be terminated while locked");
        while let Ok(evt) = rx.try_recv() {
            assert!(!matches!(evt, Event::AppBlocked { .. } | Event::Warning { .. }), "locked session must not emit UI alert: {evt:?}");
        }

        // 2. Unlocking the session and launching the blocked app emits AppBlocked once immediately.
        sess.sessions.lock().unwrap()[0].locked = false;
        procs.apps.lock().unwrap().push(
            RunningApp::from_metadata(6002, 1001, "discord".into(), "discord".into(), None, None, None),
        );
        state.tick(&sess, &procs, Duration::from_secs(5), now);
        let mut blocked_events = 0usize;
        while let Ok(evt) = rx.try_recv() {
            if matches!(evt, Event::AppBlocked { .. }) { blocked_events += 1; }
        }
        assert_eq!(blocked_events, 1, "first interactive block must emit AppBlocked once");

        // 3. Surviving SIGKILL and spawning fresh helper PIDs within the 60s cooldown must still
        //    terminate every PID without re-emitting AppBlocked.
        procs.signals.lock().unwrap().clear();
        procs.apps.lock().unwrap().push(
            RunningApp::from_metadata(6003, 1001, "discord".into(), "discord".into(), None, None, None),
        );
        state.tick(&sess, &procs, Duration::from_secs(5), now);
        state.tick(&sess, &procs, Duration::from_secs(5), now);
        assert!(
            procs.signals.lock().unwrap().iter().any(|(pid, force)| *pid == 6003 && !force),
            "fresh helper PID must still receive SIGTERM"
        );
        while let Ok(evt) = rx.try_recv() {
            assert!(!matches!(evt, Event::AppBlocked { .. }), "cooldown must suppress repeat AppBlocked: {evt:?}");
        }
    }

    #[test]
    fn lock_overlay_does_not_loop_when_session_remains_unlocked() {
        struct NoopLockProvider {
            sessions: Mutex<Vec<SessionInfo>>,
            lock_calls: Mutex<usize>,
        }
        impl SessionProvider for NoopLockProvider {
            fn list_sessions(&self) -> (Vec<SessionInfo>, Option<String>) { (self.sessions.lock().unwrap().clone(), None) }
            fn lock_session(&self, _session_id: &str) -> Result<(), String> {
                *self.lock_calls.lock().unwrap() += 1;
                // Mimic Wayland/Hyprland where `loginctl lock-session` exits 0 without flipping LockedHint.
                Ok(())
            }
            fn log_out(&self, _uid: u32) -> Result<(), String> { Ok(()) }
            fn stop_lingering(&self, _username: &str) -> Result<(), String> { Ok(()) }
        }

        let state = make_state(0);
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        enroll(&state, &admin, "alex", 1001, "Alex");
        set_daily_limit(&state, &admin, "alex", 60);
        let today = Local::now().date_naive();
        state.lock_store().record_usage(1001, today, 60 * 60, 0).unwrap();

        let sess = NoopLockProvider {
            sessions: Mutex::new(vec![active_session("s1", 1001, "alex")]),
            lock_calls: Mutex::new(0),
        };
        let procs = FakeProcessProvider::new(vec![]);
        let now_local = Local::now();
        let mut rx = state.subscribe();

        for _ in 0..5 {
            state.tick(&sess, &procs, Duration::from_secs(5), now_local);
        }
        let mut lock_overlays = 0usize;
        while let Ok(evt) = rx.try_recv() {
            if matches!(evt, Event::LockOverlay { .. }) { lock_overlays += 1; }
        }
        assert_eq!(lock_overlays, 1, "LockOverlay must not re-emit on every tick while session stays unlocked");
        assert_eq!(*sess.lock_calls.lock().unwrap(), 1, "lock_session must not hammer loginctl every 5s tick");

        // Once the session actually transitions locked -> unlocked while still blocked, emit one fresh LockOverlay.
        sess.sessions.lock().unwrap()[0].locked = true;
        state.tick(&sess, &procs, Duration::from_secs(5), now_local);
        sess.sessions.lock().unwrap()[0].locked = false;
        state.tick(&sess, &procs, Duration::from_secs(5), now_local);
        let mut re_emitted = 0usize;
        while let Ok(evt) = rx.try_recv() {
            if matches!(evt, Event::LockOverlay { .. }) { re_emitted += 1; }
        }
        assert_eq!(re_emitted, 1, "unlocking while still blocked should emit one fresh LockOverlay");
    }

    /// Not knowing who is signed in looks like nobody being signed in, so the parent has to be told.
    #[test]
    fn a_computer_that_cannot_read_sign_ins_says_so_here_and_on_the_hub() {
        let admin = PeerIdentity::synthetic(1000, "sam", true);
        let (hub, laptop) = (make_state(0), make_state(0));
        let sess = FakeProvider::new(vec![active_session("d", 1001, "alex")]);
        let fails = |on| sess.list_fails.store(on, std::sync::atomic::Ordering::SeqCst);
        let check = |state: &DaemonState| state.tick(&sess, &FakeProcessProvider::new(vec![]), Duration::from_secs(5), Local::now());
        let on_the_hub = || {
            handle_hub_heartbeat(&hub, crate::sync::build_spoke_heartbeat(&laptop), None).unwrap();
            hub.lock_store().list_sync_devices(Utc::now()).unwrap()[0].sessions_unreadable
        };

        fails(true);
        check(&laptop);
        assert_eq!(laptop.build_setup_status().sessions_error, None, "without children there are no sign-ins to miss");
        enroll(&laptop, &admin, "alex", 1001, "Alex");
        check(&laptop);
        assert_eq!(laptop.build_setup_status().sessions_error.as_deref(), Some("loginctl show-session failed: no answer"));
        assert!(on_the_hub());
        match laptop.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => assert!(children[0].online, "a session that could be read still counts"),
            other => panic!("{other:?}"),
        }

        fails(false);
        check(&laptop);
        assert_eq!(laptop.build_setup_status().sessions_error, None);
        assert!(!on_the_hub(), "it goes away once sign-ins can be read again");
    }

    #[test]
    fn switching_away_while_blocked_never_restarts_the_grace_period() {
        let state = make_state(15);
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        enroll(&state, &admin, "alex", 1001, "Alex");
        set_daily_limit(&state, &admin, "alex", 60);
        state.lock_store().record_usage(1001, Local::now().date_naive(), 60 * 60, 0).unwrap();
        let sess = FakeProvider::new(vec![active_session("d", 1001, "alex")]);
        let procs = FakeProcessProvider::new(vec![]);
        let mut rx = state.subscribe();
        let tick = |secs: u64| {
            state.backdate_lock_attempt(1001, Duration::from_secs(secs));
            state.tick(&sess, &procs, Duration::from_secs(secs), Local::now());
        };
        let mut overlays = || std::iter::from_fn(|| rx.try_recv().ok()).filter(|e| matches!(e, Event::LockOverlay { .. })).count();
        let on_screen = |active: bool| sess.sessions.lock().unwrap()[0].active = active;

        tick(0);
        assert_eq!(overlays(), 1);
        // A text console's sign-in prompt and back, every five seconds, as long as the grace period and more.
        for _ in 0..3 {
            on_screen(false);
            tick(5);
            on_screen(true);
            tick(5);
        }
        assert_eq!(overlays(), 0, "switching back brings no new warning");
        assert_eq!(*sess.locked_ids.lock().unwrap(), ["d"], "the screen locks when the first grace period ends");

        // Really locked, then unlocked while still blocked: one fresh warning.
        tick(5);
        sess.sessions.lock().unwrap()[0].locked = false;
        tick(0);
        assert_eq!(overlays(), 1, "a real lock gives a fresh warning at the next unlock");
        // Signed out, then in again: one fresh warning.
        sess.sessions.lock().unwrap().clear();
        tick(5);
        sess.sessions.lock().unwrap().push(active_session("d2", 1001, "alex"));
        tick(0);
        assert_eq!(overlays(), 1, "signing in again gives a fresh warning");
    }

    /// A parent reads "Locked" from this, so it must not come before the child's screen is really covered.
    #[test]
    fn a_parents_lock_counts_as_on_only_once_the_child_cant_use_the_screen() {
        const TRAY: i32 = 4242;
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        let tray = PeerIdentity { pid: Some(TRAY), ..PeerIdentity::synthetic(1001, "alex", false) };
        let procs = FakeProcessProvider::new(vec![]);
        let locked_by_parent = |sessions: Vec<SessionInfo>| {
            let mut state = make_state(15);
            state.started_by_shell = |pid, _| pid == Some(TRAY);
            enroll(&state, &admin, "alex", 1001, "Alex");
            assert!(matches!(state.handle_request(&admin, Request::LockChild { username: "alex".into(), minutes: None }), Response::Ok { .. }));
            (state, FakeProvider::new(sessions))
        };
        let after = |state: &DaemonState, sess: &FakeProvider, secs: u64| {
            state.backdate_lock_attempt(1001, Duration::from_secs(secs));
            state.tick(sess, &procs, Duration::from_secs(secs), Local::now());
            state.locks_on().contains_key("alex")
        };

        let (state, sess) = locked_by_parent(vec![]);
        assert!(after(&state, &sess, 0), "nobody signed in");
        state.handle_request(&admin, Request::UnlockChild { username: "alex".into() });
        assert!(!after(&state, &sess, 0), "after an unlock");

        // The fake session shows as locked as soon as Vesper locks it.
        let (state, sess) = locked_by_parent(vec![active_session("d", 1001, "alex")]);
        assert!(!after(&state, &sess, 0) && !after(&state, &sess, 14), "during the warning");
        after(&state, &sess, 1);
        assert!(after(&state, &sess, 5), "locked");
        sess.sessions.lock().unwrap()[0].locked = false;
        assert!(!after(&state, &sess, 5), "the child unlocked it");

        // GNOME reports its lock, which Vesper can't check. It counts only after Vesper locked it.
        let gnome = |on: bool| SessionInfo { reports_lock: on, ..active_session("d", 1001, "alex") };
        let (state, sess) = locked_by_parent(vec![gnome(true)]);
        assert!(!after(&state, &sess, 0) && !after(&state, &sess, 5), "locked before the lock arrived");
        after(&state, &sess, 10);
        *sess.sessions.lock().unwrap() = vec![gnome(true)];
        assert!(after(&state, &sess, 5));

        // Omarchy: only the tray's own report counts, for as long as it keeps coming.
        let desktop = || vec![active_session("d", 1001, "alex")];
        let (state, sess) = locked_by_parent(desktop());
        let shown = || assert!(matches!(state.handle_request(&tray, Request::LockScreenShown), Response::Ok { .. }));
        shown();
        assert!(!after(&state, &sess, 0), "a report from an earlier lock");
        after(&state, &sess, 15);
        *sess.sessions.lock().unwrap() = desktop();
        assert!(!after(&state, &sess, 5), "no lock screen yet");
        shown();
        assert!(after(&state, &sess, 5));
        assert!(!after(&state, &sess, 60), "the tray went quiet");
    }

    /// On Omarchy, only time in use without Vesper's lock screen counts toward a log-out: two minutes on the tray's
    /// desktop since its last report, or two minutes in total anywhere else.
    #[test]
    fn on_omarchy_only_time_in_use_without_the_lock_screen_counts() {
        const TRAY: i32 = 4242;
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        let tray = PeerIdentity { pid: Some(TRAY), ..PeerIdentity::synthetic(1001, "alex", false) };
        let desktop = |active: bool| SessionInfo { active, ..active_session("d", 1001, "alex") };
        let console = |active: bool| SessionInfo { active, text_console: true, ..active_session("t", 1001, "alex") };
        let blocked = || {
            let mut state = make_state(15);
            state.is_omarchy = true;
            state.started_by_shell = |pid, _| pid == Some(TRAY);
            state.tray_session = |_, _| Some("d".into());
            enroll(&state, &admin, "alex", 1001, "Alex");
            set_daily_limit(&state, &admin, "alex", 60);
            state.lock_store().record_usage(1001, Local::now().date_naive(), 60 * 60, 0).unwrap();
            // A tray that has confirmed before, on an earlier day.
            assert!(matches!(state.handle_request(&tray, Request::LockScreenShown), Response::Ok { .. }));
            (state, FakeProvider::new(vec![desktop(true), console(false)]))
        };
        let procs = FakeProcessProvider::new(vec![]);
        // `secs` pass, and the tick says so too, as vesperd's clock does when the computer doesn't sleep.
        let signed_in = |state: &DaemonState, sess: &FakeProvider, secs: u64| {
            sess.sessions.lock().unwrap().iter_mut().for_each(|s| s.locked = false);
            state.backdate_lock_attempt(1001, Duration::from_secs(secs));
            state.tick(sess, &procs, Duration::from_secs(secs), Local::now());
            !sess.sessions.lock().unwrap().is_empty()
        };
        let confirm = |state: &DaemonState| assert!(matches!(state.handle_request(&tray, Request::LockScreenShown), Response::Ok { .. }));
        let on = |sess: &FakeProvider, on_desktop: bool| *sess.sessions.lock().unwrap() = vec![desktop(on_desktop), console(!on_desktop)];
        // Two minutes of use without a report, less a second, then the last second.
        let two_minutes = |state: &DaemonState, sess: &FakeProvider| {
            [30, 30, 30, 29].into_iter().all(|secs| signed_in(state, sess, secs)) && !signed_in(state, sess, 1)
        };

        // The child leaves during the warning, and a parent uses the computer for ten minutes.
        let (state, sess) = blocked();
        assert!(signed_in(&state, &sess, 0));
        *sess.sessions.lock().unwrap() = vec![desktop(false)];
        assert!((0..20).all(|_| signed_in(&state, &sess, 30)), "away");
        *sess.sessions.lock().unwrap() = vec![desktop(true)];
        assert!(two_minutes(&state, &sess), "back, two minutes in use without the lock screen, not at once");

        // Signing in on a text console after ten minutes behind the lock screen.
        let (state, sess) = blocked();
        assert!(signed_in(&state, &sess, 0) && signed_in(&state, &sess, 16));
        assert!((0..20).all(|_| { confirm(&state); signed_in(&state, &sess, 30) }), "the lock screen keeps it");
        on(&sess, false);
        confirm(&state);
        assert!(two_minutes(&state, &sess), "two minutes on the console, not at once");

        // Switching every ten seconds between the console and the desktop, where the lock screen shows: two
        // minutes on the console in total end it.
        let (state, sess) = blocked();
        assert!(signed_in(&state, &sess, 0) && signed_in(&state, &sess, 15));
        let rounds = (1..=20).find(|_| {
            on(&sess, true);
            confirm(&state);
            assert!(signed_in(&state, &sess, 10), "on the desktop");
            on(&sess, false);
            confirm(&state);
            !signed_in(&state, &sess, 10)
        });
        assert_eq!(rounds, Some(12), "twelve ten-second turns on the console");

        // Four desktop restarts of a minute in one block, the lock screen reporting again after each.
        let (state, sess) = blocked();
        assert!(signed_in(&state, &sess, 0) && signed_in(&state, &sess, 15));
        for _ in 0..4 {
            assert!((0..5).all(|_| { confirm(&state); signed_in(&state, &sess, 30) }), "the lock screen keeps it");
            assert!(signed_in(&state, &sess, 30) && signed_in(&state, &sess, 30), "a minute without the tray");
        }
        assert!((0..5).all(|_| { confirm(&state); signed_in(&state, &sess, 30) }));

        // Away for a minute, on a console or while a parent uses the computer, with the tray still reporting. Back on
        // the desktop, the 90 seconds from before still count, until a report sent there.
        for away in [vec![desktop(false), console(true)], vec![desktop(false)]] {
            for reports_when_back in [false, true] {
                let (state, sess) = blocked();
                assert!(signed_in(&state, &sess, 0) && signed_in(&state, &sess, 15));
                assert!((0..3).all(|_| signed_in(&state, &sess, 30)));
                *sess.sessions.lock().unwrap() = away.clone();
                assert!((0..2).all(|_| { confirm(&state); signed_in(&state, &sess, 30) }), "away");
                on(&sess, true);
                assert!(signed_in(&state, &sess, 29), "back, 119 seconds");
                if reports_when_back {
                    confirm(&state);
                }
                assert_eq!(signed_in(&state, &sess, 1), reports_when_back);
            }
        }

        // A Hub that moved away still counts the lock screen of a child on its own computer.
        let (state, sess) = blocked();
        let moved = serde_json::json!({ "computer": "new-hub", "lan_url": "", "tailscale_url": "", "request_id": "", "nonce_hash": "", "term": { "signed": "", "key": "", "sig": "" } });
        state.lock_store().set_setting(crate::hub_move::SETTING_MOVED, &moved.to_string()).unwrap();
        assert!(state.stopped().is_some());
        assert!(matches!(state.handle_request(&tray, Request::TrayRunning { version: "0.18.14".into() }), Response::Ok { .. }), "and which tray runs");
        let moved_to = |peer| match state.handle_request(peer, Request::GetStatus { username: None }) {
            Response::Ok { data: ResponseData::Status { moved_to, .. } } => moved_to,
            other => panic!("{other:?}"),
        };
        assert_eq!((moved_to(&admin).as_deref(), moved_to(&tray)), (Some("new-hub"), None), "only parents hear where it went");
        assert!((0..20).all(|_| { state.handle_request(&tray, Request::LockScreenShown); signed_in(&state, &sess, 30) }), "the lock screen keeps it");

        // Sleep doesn't count: a tick longer than vesperd's longest adds nothing.
        let (state, sess) = blocked();
        assert!(signed_in(&state, &sess, 0) && signed_in(&state, &sess, 15));
        assert!([30, 30, 30, 29].into_iter().all(|secs| signed_in(&state, &sess, secs)));
        assert!(signed_in(&state, &sess, 3600), "an hour asleep");
        assert!(!signed_in(&state, &sess, 1));
    }

    #[test]
    fn a_terminal_without_a_seat_never_stands_in_for_the_screen() {
        const TRAY: i32 = 4242;
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        let tray = PeerIdentity { pid: Some(TRAY), ..PeerIdentity::synthetic(1001, "alex", false) };
        // Such as SSH. Idle, so time would stop if it stood in for the desktop.
        let terminal = SessionInfo { on_screen: false, idle: true, ..active_session("p", 1001, "alex") };
        for terminal_first in [true, false] {
            let listed = |other: SessionInfo| if terminal_first { vec![terminal.clone(), other] } else { vec![other, terminal.clone()] };
            let mut state = make_state(15);
            state.is_omarchy = true;
            state.started_by_shell = |pid, _| pid == Some(TRAY);
            enroll(&state, &admin, "alex", 1001, "Alex");
            set_daily_limit(&state, &admin, "alex", 60);
            let sess = FakeProvider::new(listed(active_session("d", 1001, "alex")));
            let procs = FakeProcessProvider::new(vec![]);
            let today = Local::now().date_naive();
            let signed_in = |secs: u64| {
                sess.sessions.lock().unwrap().iter_mut().for_each(|s| s.locked = false);
                state.backdate_lock_attempt(1001, Duration::from_secs(secs));
                state.tick(&sess, &procs, Duration::from_secs(secs), Local::now());
                !sess.sessions.lock().unwrap().is_empty()
            };
            let confirm = || assert!(matches!(state.handle_request(&tray, Request::LockScreenShown), Response::Ok { .. }));
            let order = if terminal_first { "terminal first" } else { "desktop first" };

            // Desktop and terminal: time counts from the desktop, and the lock request goes there.
            state.tick(&sess, &procs, Duration::from_secs(5), Local::now());
            assert_eq!(state.lock_store().active_secs_on_date(1001, today).unwrap(), 5, "{order}");
            state.lock_store().record_usage(1001, today, 60 * 60, 0).unwrap();
            confirm();
            assert!(signed_in(0) && signed_in(16), "{order}");
            assert_eq!(*sess.locked_ids.lock().unwrap(), ["d"], "{order}");
            // The lock screen reporting keeps the session, and 120 seconds after the last report it ends.
            for _ in 0..10 {
                confirm();
                assert!(signed_in(30), "{order}");
            }
            assert!(signed_in(30) && signed_in(30) && signed_in(29), "{order}");
            assert!(!signed_in(1), "{order}");

            // A real text console still ends the session, though the desktop's lock screen keeps reporting.
            *sess.sessions.lock().unwrap() = listed(SessionInfo { text_console: true, ..active_session("t", 1001, "alex") });
            assert!(signed_in(0) && signed_in(16), "{order}");
            for _ in 0..3 {
                confirm();
                assert!(signed_in(30), "{order}");
            }
            assert!(signed_in(28), "{order}");
            confirm();
            assert!(!signed_in(1), "{order}");

            // A terminal on its own is still logged out when blocked.
            // The grace period ended a second before the step of 16, so two minutes run out a step later.
            *sess.sessions.lock().unwrap() = vec![terminal.clone()];
            assert!(signed_in(0) && signed_in(16) && signed_in(30) && signed_in(30) && signed_in(30) && signed_in(28), "{order}");
            assert!(!signed_in(1), "{order}");
        }
    }

    #[test]
    fn a_childs_programs_stop_when_they_sign_out() {
        let tmp = tempfile::tempdir().unwrap();
        let mut state = make_state(15);
        state.dry_run = false;
        state.linger_dir = tmp.path().to_path_buf();
        // Maya's account was deleted and another account got her number. Sam has no account here.
        state.account_name = |uid| match uid { 1000 => Some("parent".into()), 1001 => Some("alex".into()), 1002 => Some("guest".into()), 1004 => Some("zoé".into()), _ => None };
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        enroll(&state, &admin, "alex", 1001, "Alex");
        enroll(&state, &admin, "maya", 1002, "Maya");
        enroll(&state, &admin, "sam", 1003, "Sam");
        enroll(&state, &admin, "zoé", 1004, "Zoé");
        let sess = FakeProvider { linger_dir: Some(tmp.path().to_path_buf()), ..FakeProvider::new(vec![active_session("a", 1001, "alex")]) };
        let procs = FakeProcessProvider::new(vec![]);
        // logind's own file names: an accented name is escaped.
        let file = |name: &str| tmp.path().join(if name == "zoé" { r"zo\303\251" } else { name });
        let lingers = |name: &str| file(name).exists();
        let turn_on = |name: &str| std::fs::write(file(name), b"").unwrap();
        let tick_at = |when: chrono::DateTime<Local>| state.tick(&sess, &procs, Duration::from_secs(5), when);
        let tick = || tick_at(Local::now());
        let calls = || sess.unlingered.lock().unwrap().clone();
        let audits = |name: &str| state.lock_store().recent_audit(500).unwrap().iter().filter(|e| e.action == "lingering_stopped" && e.details.starts_with(&format!("{name}'s"))).count();

        for name in ["parent", "alex", "maya", "guest", "sam", "zoé"] {
            turn_on(name);
        }
        tick();
        assert_eq!(calls(), ["alex", "zoé"], "only a child whose account here still has the enrolled name");
        assert!(!lingers("alex") && !lingers("zoé"));
        assert!(lingers("parent") && lingers("maya") && lingers("guest") && lingers("sam"));
        assert_eq!(sess.sessions.lock().unwrap().len(), 1, "a signed-in child keeps their session");
        assert_eq!((audits("alex"), audits("zoé")), (1, 1));
        tick();
        assert_eq!(calls().len(), 2, "nothing to do while it stays off");

        // Turned on again and again on one day, it goes off each time, with one entry for the day.
        for n in 1..=20 {
            turn_on("alex");
            tick();
            assert!(!lingers("alex"));
            assert_eq!(calls().len(), 2 + n);
        }
        assert_eq!(audits("alex"), 1);
        // The next day takes one more entry.
        turn_on("alex");
        tick_at(Local::now() + chrono::Duration::days(1));
        assert_eq!((calls().len(), audits("alex"), lingers("alex")), (23, 2, false));

        // A failure is tried again later, not on every check.
        sess.linger_fails.store(true, std::sync::atomic::Ordering::SeqCst);
        turn_on("alex");
        tick();
        tick();
        assert_eq!(calls().len(), 24);
        state.backdate_linger_retry(1001, Duration::from_secs(300));
        sess.linger_fails.store(false, std::sync::atomic::Ordering::SeqCst);
        tick();
        assert_eq!((calls().len(), lingers("alex")), (25, false));

        // A dry run changes nothing.
        let mut dry = make_state(15);
        dry.linger_dir = tmp.path().to_path_buf();
        dry.account_name = state.account_name;
        enroll(&dry, &admin, "alex", 1001, "Alex");
        turn_on("alex");
        dry.tick(&sess, &procs, Duration::from_secs(5), Local::now());
        assert_eq!((calls().len(), lingers("alex")), (25, true));
    }

    #[test]
    fn a_lock_screen_report_counts_only_for_the_session_the_tray_runs_in() {
        const TRAY: i32 = 4242;
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        let tray = PeerIdentity { pid: Some(TRAY), ..PeerIdentity::synthetic(1001, "alex", false) };
        let desktop = |active: bool| SessionInfo { active, ..active_session("d", 1001, "alex") };
        // A text console, and one relabelled to look like a desktop.
        let console = |active: bool| SessionInfo { active, text_console: true, ..active_session("t", 1001, "alex") };
        let disguised = |active: bool| SessionInfo { active, ..active_session("t", 1001, "alex") };
        let terminal = SessionInfo { on_screen: false, ..active_session("p", 1001, "alex") };
        // A blocked child on Omarchy, with these sessions and a tray whose desktop shell runs in `tray_in`.
        let blocked = |sessions: Vec<SessionInfo>, tray_in: fn(Option<i32>, u32) -> Option<String>| {
            let mut state = make_state(15);
            state.is_omarchy = true;
            state.started_by_shell = |pid, _| pid == Some(TRAY);
            state.tray_session = tray_in;
            enroll(&state, &admin, "alex", 1001, "Alex");
            set_daily_limit(&state, &admin, "alex", 60);
            state.lock_store().record_usage(1001, Local::now().date_naive(), 60 * 60, 0).unwrap();
            (state, FakeProvider::new(sessions))
        };
        let in_desktop: fn(Option<i32>, u32) -> Option<String> = |_, _| Some("d".into());
        let procs = FakeProcessProvider::new(vec![]);
        let signed_in = |state: &DaemonState, sess: &FakeProvider, secs: u64| {
            sess.sessions.lock().unwrap().iter_mut().for_each(|s| s.locked = false);
            state.backdate_lock_attempt(1001, Duration::from_secs(secs));
            state.tick(sess, &procs, Duration::from_secs(secs), Local::now());
            !sess.sessions.lock().unwrap().is_empty()
        };
        let confirm = |state: &DaemonState| assert!(matches!(state.handle_request(&tray, Request::LockScreenShown), Response::Ok { .. }));
        // Reports every 30 seconds for two and a half minutes keep the session.
        let kept = |state: &DaemonState, sess: &FakeProvider| (0..5).all(|_| { confirm(state); signed_in(state, sess, 30) });
        // Reports that keep coming, and the session still ends two minutes after the grace period.
        let ends = |state: &DaemonState, sess: &FakeProvider| {
            assert!(signed_in(state, sess, 0));
            // The lock screen shows during the warning.
            confirm(state);
            assert!(signed_in(state, sess, 16));
            for _ in 0..3 {
                confirm(state);
                assert!(signed_in(state, sess, 30));
            }
            assert!(signed_in(state, sess, 28));
            confirm(state);
            !signed_in(state, sess, 1)
        };

        for swap in [false, true] {
            let order = |mut v: Vec<SessionInfo>| { if swap { v.reverse() } v };
            // A text console in use, relabelled as a desktop, isn't kept by the desktop's lock screen.
            let (state, sess) = blocked(order(vec![desktop(false), disguised(true)]), in_desktop);
            assert!(ends(&state, &sess), "relabelled console, swapped: {swap}");
            // A terminal without a seat next to the desktop leaves the desktop in charge.
            let (state, sess) = blocked(order(vec![desktop(true), terminal.clone()]), in_desktop);
            assert!(signed_in(&state, &sess, 0) && signed_in(&state, &sess, 16) && kept(&state, &sess), "terminal, swapped: {swap}");
            assert!(signed_in(&state, &sess, 30) && signed_in(&state, &sess, 30) && signed_in(&state, &sess, 29), "two minutes after the last report, less a second");
            assert!(!signed_in(&state, &sess, 1), "and without reports it ends, swapped: {swap}");
        }

        // Back and forth: a minute on a console, then back on the desktop.
        let (state, sess) = blocked(vec![desktop(true), console(false)], in_desktop);
        assert!(signed_in(&state, &sess, 0) && signed_in(&state, &sess, 15));
        *sess.sessions.lock().unwrap() = vec![desktop(false), console(true)];
        confirm(&state);
        assert!(signed_in(&state, &sess, 30) && signed_in(&state, &sess, 30), "a minute on the console");
        *sess.sessions.lock().unwrap() = vec![desktop(true), console(false)];
        assert!(kept(&state, &sess) && kept(&state, &sess), "back on the desktop, the lock screen keeps it");
        // On the console again, its first minute still counts, so a second minute ends it.
        *sess.sessions.lock().unwrap() = vec![desktop(false), console(true)];
        confirm(&state);
        assert!(signed_in(&state, &sess, 30) && signed_in(&state, &sess, 29) && !signed_in(&state, &sess, 1));

        // A tray that names the text console as its session doesn't keep the console.
        let (state, sess) = blocked(vec![desktop(false), console(true)], |_, _| Some("t".into()));
        assert!(ends(&state, &sess), "a real text console is ruled out whatever the tray says");

        // A desktop started from a text sign-in takes a desktop's type, and its own tray keeps it.
        let (state, sess) = blocked(vec![disguised(true)], |_, _| Some("t".into()));
        assert!(signed_in(&state, &sess, 0) && signed_in(&state, &sess, 16) && kept(&state, &sess) && kept(&state, &sess));

        // When the tray's session can't be told, or isn't one of the child's, the type decides, as before.
        for unknown in [(|_, _| None) as fn(Option<i32>, u32) -> Option<String>, |_, _| Some("1084".into())] {
            let (state, sess) = blocked(vec![desktop(true)], unknown);
            assert!(signed_in(&state, &sess, 0) && signed_in(&state, &sess, 16) && kept(&state, &sess) && kept(&state, &sess));
            let (state, sess) = blocked(vec![desktop(false), console(true)], unknown);
            assert!(ends(&state, &sess));
        }
    }

    /// A tray's reason for not confirming the lock screen tells parents why a child was logged out, and changes
    /// nothing else.
    #[test]
    fn a_log_out_says_why_the_lock_screen_was_not_confirmed() {
        use vesper_common::protocol::LockScreenProblem::{self, NoKeyboard, NoPointer};
        const TRAY: i32 = 4242;
        let mut state = make_state(15);
        state.is_omarchy = true;
        state.started_by_shell = |pid, _| pid == Some(TRAY);
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        enroll(&state, &admin, "alex", 1001, "Alex");
        set_daily_limit(&state, &admin, "alex", 60);
        state.lock_store().record_usage(1001, Local::now().date_naive(), 60 * 60, 0).unwrap();
        let sess = FakeProvider::new(vec![]);
        let procs = FakeProcessProvider::new(vec![]);
        let signed_in = |secs: u64| {
            state.backdate_lock_attempt(1001, Duration::from_secs(secs));
            sess.sessions.lock().unwrap().iter_mut().for_each(|s| s.locked = false);
            state.tick(&sess, &procs, Duration::from_secs(secs), Local::now());
            !sess.sessions.lock().unwrap().is_empty()
        };
        let sign_in = || sess.sessions.lock().unwrap().push(active_session("d", 1001, "alex"));
        let tray = PeerIdentity { pid: Some(TRAY), ..PeerIdentity::synthetic(1001, "alex", false) };
        let says = |peer: &PeerIdentity, reason: LockScreenProblem| matches!(state.handle_request(peer, Request::LockScreenWaiting { reason }), Response::Ok { .. });
        let shown = || assert!(matches!(state.handle_request(&tray, Request::LockScreenShown), Response::Ok { .. }));
        let entries = || state.lock_store().recent_audit(500).unwrap().into_iter().filter(|e| e.action == "logged_out_no_lock_screen").map(|e| e.details).collect::<Vec<_>>();
        let plain = "logged out alex: Vesper's lock screen wasn't showing";

        // A reason alone never marks a tray as one that confirms, so its child isn't logged out.
        sign_in();
        assert!(signed_in(0) && says(&tray, NoPointer));
        assert!(signed_in(16 + 600) && !state.lock_store().tray_confirms_lock(1001));

        // Reasons that keep coming don't keep the session, and the last one is named.
        shown();
        assert!(says(&tray, NoKeyboard) && signed_in(30) && says(&tray, NoKeyboard) && signed_in(30) && says(&tray, NoPointer) && signed_in(30) && signed_in(29));
        assert!(!says(&PeerIdentity { pid: Some(7), ..tray.clone() }, NoKeyboard) && !says(&PeerIdentity { pid: Some(TRAY), ..admin.clone() }, NoKeyboard), "only the child's own tray");
        assert!(says(&tray, NoPointer) && !signed_in(1));
        assert_eq!(entries(), [format!("{plain} (the tray reported that it didn't have the pointer)")]);

        // A reason ends with its log-out, with the lock screen showing again, and with the block.
        let logged_out_without_a_reason = || {
            assert!(signed_in(0) && signed_in(16) && signed_in(30) && signed_in(30) && signed_in(30) && signed_in(28) && !signed_in(1));
            assert_eq!(entries()[0], plain);
        };
        sign_in();
        logged_out_without_a_reason();
        sign_in();
        assert!(signed_in(0) && says(&tray, NoPointer));
        shown();
        logged_out_without_a_reason();
        sign_in();
        assert!(signed_in(0) && says(&tray, NoPointer));
        set_daily_limit(&state, &admin, "alex", 600);
        assert!(signed_in(0));
        set_daily_limit(&state, &admin, "alex", 60);
        logged_out_without_a_reason();
        assert_eq!(entries().len(), 4);
    }

    #[test]
    fn the_hub_shows_which_tray_a_laptop_really_runs() {
        const TRAY: i32 = 4242;
        let mut laptop = make_state(15);
        laptop.started_by_shell = |pid, _| pid == Some(TRAY);
        let mut hub = make_state(15);
        hub.sync = sync::SyncConfig { role: vesper_common::protocol::SyncRole::Hub, device_id: "hub".into(), ..hub.sync.clone() };
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        enroll(&laptop, &admin, "alex", 1001, "Alex");
        enroll(&laptop, &admin, "maya", 1002, "Maya");
        let says = |peer: PeerIdentity, version: &str| match laptop.handle_request(&peer, Request::TrayRunning { version: version.into() }) {
            Response::Error { code, .. } => Some(code),
            Response::Ok { .. } => None,
        };
        let tray = |uid, name: &str| PeerIdentity { pid: Some(TRAY), ..PeerIdentity::synthetic(uid, name, false) };
        let shown = || {
            let _ = handle_hub_heartbeat(&hub, build_spoke_heartbeat(&laptop), None).unwrap();
            hub.build_maint_overview().devices.into_iter().find(|d| d.device_id == laptop.sync.device_id).unwrap().tray_version
        };

        assert_eq!(shown(), None, "no tray has said anything");
        assert_eq!(says(PeerIdentity { pid: Some(7), ..tray(1001, "alex") }, "0.18.13"), Some(ErrorCode::Forbidden));
        assert_eq!(says(tray(1000, "parent"), "0.18.13"), Some(ErrorCode::Forbidden));
        assert_eq!(says(tray(1001, "alex"), "<b>new</b>"), Some(ErrorCode::BadRequest));
        assert_eq!(shown(), None);

        assert_eq!(says(tray(1002, "maya"), "0.18.10"), None);
        assert_eq!(says(tray(1001, "alex"), "0.18.9"), None);
        assert_eq!(shown().as_deref(), Some("0.18.9"), "the oldest one still needs a restart");
        assert_eq!(says(tray(1001, "alex"), "0.18.15"), None);
        assert_eq!(shown().as_deref(), Some("0.18.10"));

        // A laptop can't put words of its own in front of a parent.
        for (sent, kept) in [("0.18.9-some words", Some("0.18.9")), ("not a version", None)] {
            let mut heartbeat = build_spoke_heartbeat(&laptop);
            heartbeat.maint_status.as_mut().unwrap().tray_version = Some(sent.into());
            let _ = handle_hub_heartbeat(&hub, heartbeat, None).unwrap();
            assert_eq!(hub.build_maint_overview().devices.into_iter().find(|d| d.device_id == laptop.sync.device_id).unwrap().tray_version.as_deref(), kept);
        }
    }

    /// On Omarchy Vesper's lock screen is the only lock, so a blocked child whose lock screen stays away for two
    /// minutes is logged out. Only the child's own tray can say it is showing, and older trays never cause it.
    #[test]
    fn on_omarchy_a_child_without_the_lock_screen_is_logged_out() {
        const TRAY: i32 = 4242;
        let mut state = make_state(15);
        state.is_omarchy = true;
        // Stands in for the process check: only the tray's commands come from the desktop shell.
        state.started_by_shell = |pid, _| pid == Some(TRAY);
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        enroll(&state, &admin, "alex", 1001, "Alex");
        enroll(&state, &admin, "maya", 1002, "Maya");
        set_daily_limit(&state, &admin, "alex", 60);
        state.lock_store().record_usage(1001, Local::now().date_naive(), 60 * 60, 0).unwrap();
        let sess = FakeProvider::new(vec![active_session("a", 1001, "alex")]);
        let procs = FakeProcessProvider::new(vec![]);
        let signed_in = |secs: u64| {
            // Omarchy ignores requests to lock.
            sess.sessions.lock().unwrap().iter_mut().for_each(|s| s.locked = false);
            state.backdate_lock_attempt(1001, Duration::from_secs(secs));
            state.tick(&sess, &procs, Duration::from_secs(secs), Local::now());
            !sess.sessions.lock().unwrap().is_empty()
        };
        let confirm = |peer: PeerIdentity| state.handle_request(&peer, Request::LockScreenShown);
        let tray = PeerIdentity { pid: Some(TRAY), ..PeerIdentity::synthetic(1001, "alex", false) };

        // An older tray never confirms, so its child is never logged out.
        assert!(signed_in(0));
        assert!(signed_in(16 + 600), "no confirming tray seen yet");

        // Nobody but the child's own tray marks or keeps the child.
        for peer in [PeerIdentity { pid: Some(999), ..PeerIdentity::synthetic(1001, "alex", false) }, PeerIdentity { pid: Some(TRAY), ..admin.clone() }] {
            assert!(matches!(confirm(peer), Response::Error { code: ErrorCode::Forbidden, .. }));
        }
        assert!(matches!(confirm(PeerIdentity { pid: Some(TRAY), ..PeerIdentity::synthetic(1002, "maya", false) }), Response::Ok { .. }));
        assert!(!state.lock_store().tray_confirms_lock(1001), "Maya's tray speaks only for Maya");
        assert!(signed_in(600));

        // A lock screen that keeps confirming keeps the session, also with a few missed confirmations.
        for _ in 0..10 {
            assert!(matches!(confirm(tray.clone()), Response::Ok { .. }));
            assert!(signed_in(30));
        }
        assert!(signed_in(30) && signed_in(30) && signed_in(29), "three missed confirmations don't end it");
        // A command typed in a terminal doesn't count.
        assert!(matches!(confirm(PeerIdentity { pid: Some(999), ..tray.clone() }), Response::Error { .. }));
        assert!(!signed_in(1), "two minutes without the lock screen ends the session");
        assert!(state.lock_store().tray_confirms_lock(1001), "the mark stays");
        let restored = make_state(15);
        restored.restore_hub_snapshot_bytes(&state.export_hub_snapshot_bytes().unwrap(), "parent").unwrap();
        assert!(!restored.lock_store().tray_confirms_lock(1001), "a backup doesn't carry the mark to another computer");

        // Signing in again starts a fresh grace period.
        sess.sessions.lock().unwrap().push(active_session("b", 1001, "alex"));
        assert!(signed_in(0) && signed_in(16) && signed_in(30) && signed_in(30) && signed_in(30) && signed_in(28), "a fresh grace period, then two minutes");
        assert!(!signed_in(1));

        // A text console can't show the lock screen, so one left showing on the desktop doesn't keep it.
        sess.sessions.lock().unwrap().push(SessionInfo { text_console: true, ..active_session("t", 1001, "alex") });
        assert!(signed_in(0) && signed_in(16));
        for _ in 0..3 {
            assert!(matches!(confirm(tray.clone()), Response::Ok { .. }));
            assert!(signed_in(30));
        }
        assert!(signed_in(28), "two minutes after the grace period, less a second");
        assert!(matches!(confirm(tray.clone()), Response::Ok { .. }));
        assert!(!signed_in(1));

        // Another account that got the child's number is never logged out this way.
        sess.sessions.lock().unwrap().push(active_session("g", 1001, "guest"));
        assert!(signed_in(0) && signed_in(16 + 600));
        sess.sessions.lock().unwrap().clear();

        // Other desktops keep today's behaviour.
        state.lock_store().set_manual_lock(1001, None).unwrap();
        let mut elsewhere = make_state(15);
        elsewhere.is_omarchy = false;
        elsewhere.started_by_shell = |_, _| true;
        enroll(&elsewhere, &admin, "alex", 1001, "Alex");
        set_daily_limit(&elsewhere, &admin, "alex", 60);
        elsewhere.lock_store().record_usage(1001, Local::now().date_naive(), 60 * 60, 0).unwrap();
        assert!(matches!(elsewhere.handle_request(&tray, Request::LockScreenShown), Response::Ok { .. }));
        let sess2 = FakeProvider::new(vec![active_session("a", 1001, "alex")]);
        for secs in [0, 16, 600] {
            sess2.sessions.lock().unwrap().iter_mut().for_each(|s| s.locked = false);
            elsewhere.backdate_lock_attempt(1001, Duration::from_secs(secs));
            elsewhere.tick(&sess2, &procs, Duration::from_secs(5), Local::now());
        }
        assert_eq!(sess2.sessions.lock().unwrap().len(), 1);
    }

    /// Vesper's lock screen can't confirm itself under Omarchy's own lock, so with nobody at the computer the child
    /// stays signed in. The two minutes only stand still: they go on, never back, once someone is there.
    #[test]
    fn omarchys_own_lock_with_nobody_there_never_logs_a_child_out() {
        const TRAY: i32 = 4242;
        let admin = PeerIdentity::synthetic(4_000_000, "parent", true);
        let procs = FakeProcessProvider::new(vec![]);
        let blocked = |on_omarchys_lock: bool| {
            let desktop = idle_lock::fake::Desktop::new();
            if !on_omarchys_lock {
                desktop.say(r#"{"locked": false}"#);
            }
            let mut state = make_state(15);
            state.is_omarchy = true;
            state.started_by_shell = |pid, _| pid == Some(TRAY);
            state.tray_session = |_, _| Some("d".into());
            state.idle_lock_places = desktop.places.clone();
            enroll(&state, &admin, "alex", desktop.uid, "Alex");
            set_daily_limit(&state, &admin, "alex", 60);
            state.lock_store().record_usage(desktop.uid, Local::now().date_naive(), 60 * 60, 0).unwrap();
            let tray = PeerIdentity { pid: Some(TRAY), ..PeerIdentity::synthetic(desktop.uid, "alex", false) };
            // A tray that has confirmed before, on an earlier day.
            assert!(matches!(state.handle_request(&tray, Request::LockScreenShown), Response::Ok { .. }));
            let sess = FakeProvider::new(vec![active_session("d", desktop.uid, "alex")]);
            (state, sess, desktop, tray)
        };
        let signed_in = |state: &DaemonState, sess: &FakeProvider, desktop: &idle_lock::fake::Desktop, secs: u64| {
            sess.sessions.lock().unwrap().iter_mut().for_each(|s| s.locked = false);
            state.backdate_lock_attempt(desktop.uid, Duration::from_secs(secs));
            state.tick(sess, &procs, Duration::from_secs(secs), Local::now());
            state.finish_idle_looks();
            !sess.sessions.lock().unwrap().is_empty()
        };

        // Bedtime starts under Omarchy's lock, and an hour passes.
        let (state, sess, desktop, _) = blocked(true);
        let after = |secs: u64| signed_in(&state, &sess, &desktop, secs);
        assert!(after(0) && after(15));
        assert!((0..120).all(|_| after(30)), "an hour with nobody there");
        // A key wakes the display. From then on it counts until nobody was there for a while.
        desktop.press("event0");
        assert!(after(0));
        desktop.release("event0");
        assert!(after(10), "10 seconds");
        assert!((0..20).all(|_| after(30)), "nobody there again");
        // The child unlocks it, and Vesper's lock screen stays away: 110 seconds are left.
        desktop.say(r#"{"locked": false}"#);
        assert!(after(0));
        assert!(after(30) && after(30) && after(30) && after(19) && !after(1), "the wait gave nothing back");

        // Someone who keeps using the computer behind that lock is logged out as before.
        let (state, sess, desktop, _) = blocked(true);
        let after = |secs: u64| signed_in(&state, &sess, &desktop, secs);
        assert!(after(0) && after(15));
        desktop.press("event0");
        assert!(after(0));
        assert!((0..11).all(|_| after(10)) && after(9) && !after(1));

        // A report from the tray still starts the count again.
        let (state, sess, desktop, tray) = blocked(false);
        let after = |secs: u64| signed_in(&state, &sess, &desktop, secs);
        assert!(after(0) && after(15) && after(30) && after(30) && after(30) && after(29));
        assert!(matches!(state.handle_request(&tray, Request::LockScreenShown), Response::Ok { .. }));
        assert!(after(30) && after(30) && after(30) && after(29) && !after(1), "nobody touches it, but it isn't locked");

        // A text console in front of the locked desktop counts.
        let (state, sess, desktop, _) = blocked(true);
        let after = |secs: u64| signed_in(&state, &sess, &desktop, secs);
        assert!(after(0) && after(15));
        sess.sessions.lock().unwrap()[0].text_console = true;
        assert!(after(30) && after(30) && after(30) && after(29) && !after(1));
    }

    /// GNOME and similar desktops can report a lock screen that isn't there. Vesper locks at the limit
    /// whatever they report, leaves a lock it made alone for a while so a password can be typed, and
    /// locks again once the session showed as unlocked or that while is over.
    #[test]
    fn a_reported_lock_never_keeps_a_child_going_past_the_limit() {
        struct Desktop { sessions: Mutex<Vec<SessionInfo>>, locks: Mutex<usize> }
        impl SessionProvider for Desktop {
            fn list_sessions(&self) -> (Vec<SessionInfo>, Option<String>) { (self.sessions.lock().unwrap().clone(), None) }
            fn lock_session(&self, _id: &str) -> Result<(), String> {
                *self.locks.lock().unwrap() += 1;
                self.sessions.lock().unwrap()[0].reports_lock = true;
                Ok(())
            }
            fn log_out(&self, _uid: u32) -> Result<(), String> { Ok(()) }
            fn stop_lingering(&self, _username: &str) -> Result<(), String> { Ok(()) }
        }

        let state = make_state(15);
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        enroll(&state, &admin, "alex", 1001, "Alex");
        set_daily_limit(&state, &admin, "alex", 60);
        state.lock_store().record_usage(1001, Local::now().date_naive(), 60 * 60, 0).unwrap();
        // The child reports a lock before reaching the limit.
        let sess = Desktop { sessions: Mutex::new(vec![SessionInfo { reports_lock: true, ..active_session("s1", 1001, "alex") }]), locks: Mutex::new(0) };
        let procs = FakeProcessProvider::new(vec![]);
        let tick_after = |secs: u64| {
            state.backdate_lock_attempt(1001, Duration::from_secs(secs));
            state.tick(&sess, &procs, Duration::from_secs(5), Local::now());
            *sess.locks.lock().unwrap()
        };
        let report = |locked: bool| sess.sessions.lock().unwrap()[0].reports_lock = locked;

        assert_eq!(tick_after(0), 0, "the child gets the grace period first");
        assert_eq!(tick_after(16), 1, "the first lock happens whatever the desktop reports");
        assert_eq!(tick_after(31), 1, "a lock Vesper made is left alone while someone may type there");
        assert_eq!(tick_after(60), 1);
        assert_eq!(tick_after(30), 2, "a report Vesper can't check holds off a new lock for two minutes at most");

        // The child unlocks with their own password soon after, then reports a lock again.
        report(false);
        assert_eq!(tick_after(10), 2);
        report(true);
        assert_eq!(tick_after(21), 3, "seen unlocked since the last lock, so the report is ignored");
        assert_eq!(tick_after(31), 3, "the new lock is left alone again");

        // A session that reports no lock, as on desktops that report nothing, is locked every 30 seconds as before.
        report(false);
        assert_eq!(tick_after(31), 4);
        report(false);
        assert_eq!(tick_after(31), 5);
    }

    #[test]
    fn spoke_wheel_child_event_visibility_is_scoped_to_self() {
        let mut spoke = make_state(15);
        spoke.sync = SyncConfig {
            role: SyncRole::Spoke,
            device_id: "kids-pc".into(),
            device_name: "Kids PC".into(),
            hub_url: Some("https://hub.example.ts.net:8443".into()),
            sync_token: Some("spoke-test-token-123456".into()),
            interval_secs: 30,
        };
        let root = PeerIdentity::synthetic(0, "root", true);
        enroll(&spoke, &root, "alex", 1001, "Alex");
        enroll(&spoke, &root, "maya", 1002, "Maya");

        let alex_wheel = PeerIdentity::synthetic(1001, "alex", true);
        let eff = spoke.effective_peer(&alex_wheel);
        assert!(!eff.is_admin, "enrolled Spoke child in wheel must be demoted for event subscriptions");

        let own_warn = Event::Warning {
            child_uid: 1001,
            username: "alex".into(),
            level: vesper_common::protocol::WarningLevel::FiveMin,
            remaining_secs: 300,
            message: "5 minute(s) of screen time remaining.".into(),
        };
        let sibling_warn = Event::Warning {
            child_uid: 1002,
            username: "maya".into(),
            level: vesper_common::protocol::WarningLevel::FiveMin,
            remaining_secs: 300,
            message: "5 minute(s) of screen time remaining.".into(),
        };
        let sec_alert = Event::SecurityAlert {
            child_uid: Some(1001),
            severity: vesper_common::protocol::AuditSeverity::Severe,
            action: "pin_unlock_failed".into(),
            message: "3 failed PIN attempts".into(),
        };
        let release_evt = Event::ReleaseChecked {
            latest_version: Some("0.15.0".into()),
            update_available: true,
        };

        assert!(crate::server::event_visible_to(&own_warn, &eff));
        assert!(!crate::server::event_visible_to(&sibling_warn, &eff));
        assert!(!crate::server::event_visible_to(&sec_alert, &eff));
        assert!(!crate::server::event_visible_to(&release_evt, &eff));
    }

    async fn raw_tcp_http_bytes(addr: SocketAddr, req: &[u8]) -> Vec<u8> {
        let mut s = TcpStream::connect(addr).await.unwrap();
        s.write_all(req).await.unwrap();
        let mut out = Vec::new();
        s.read_to_end(&mut out).await.unwrap();
        out
    }

    fn split_http_response(raw: &[u8]) -> (String, &[u8]) {
        let pos = raw.windows(4).position(|w| w == b"\r\n\r\n").expect("HTTP header separator");
        (String::from_utf8_lossy(&raw[..pos]).into_owned(), &raw[pos + 4..])
    }

    #[tokio::test]
    async fn guardian_api_token_auth_rpc_events_and_sync_token_isolation() {
        let hub = Arc::new(make_state(15));
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        let kid = PeerIdentity::synthetic(1001, "alex", false);
        enroll(&hub, &admin, "alex", 1001, "Alex");

        // Kid cannot create, list, or revoke Guardian API tokens.
        assert!(matches!(
            hub.handle_request(&kid, Request::CreateGuardianToken { label: "Sneaky".into() }),
            Response::Error { code: ErrorCode::Forbidden, .. }
        ));
        assert!(matches!(
            hub.handle_request(&kid, Request::ListGuardianTokens),
            Response::Error { code: ErrorCode::Forbidden, .. }
        ));
        assert!(matches!(
            hub.handle_request(&kid, Request::RevokeGuardianToken { token_id: "tok1".into() }),
            Response::Error { code: ErrorCode::Forbidden, .. }
        ));

        // Provision Hub sync token (as used by kid Spokes) and a separate Guardian API token.
        let sync_token = match hub.handle_request(&admin, Request::PrepareHubPairing { device_name: None, kids: vec![] }) {
            Response::Ok { data: ResponseData::HubPairing { sync_token, .. } } => sync_token,
            other => panic!("expected HubPairing, got {other:?}"),
        };
        let (guardian_token, record) = match hub.handle_request(&admin, Request::CreateGuardianToken { label: "Parent Laptop".into() }) {
            Response::Ok { data: ResponseData::GuardianTokenCreated { token, record } } => (token, record),
            other => panic!("expected GuardianTokenCreated, got {other:?}"),
        };
        assert_ne!(guardian_token, sync_token);
        assert!(record.last_used_at.is_none());

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(serve_tcp_listener(
            listener,
            Arc::clone(&hub),
            Arc::new(WebConfig { allowed_parents: vec![], allow_dev_unauth: false }),
        ));

        // Security invariant: a kid Spoke's sync_token MUST NEVER authenticate guardian endpoints.
        let sync_hdr = format!("Authorization: Bearer {sync_token}\r\n");
        let rpc_status_body = serde_json::to_string(&Request::GetStatus { username: None }).unwrap();
        assert!(
            raw_tcp_http(addr, &post_json_req("/api/rpc", &sync_hdr, &rpc_status_body)).await.starts_with("HTTP/1.1 401 Unauthorized"),
            "Spoke sync_token must be rejected on POST /api/rpc"
        );
        assert!(
            raw_tcp_http(addr, &format!("GET /api/overview HTTP/1.1\r\nHost: localhost\r\n{sync_hdr}\r\n")).await.starts_with("HTTP/1.1 401 Unauthorized"),
            "Spoke sync_token must be rejected on GET /api/overview"
        );
        assert!(
            raw_tcp_http(addr, &format!("GET /api/hub/snapshot HTTP/1.1\r\nHost: localhost\r\n{sync_hdr}\r\n")).await.starts_with("HTTP/1.1 401 Unauthorized"),
            "Spoke sync_token must be rejected on GET /api/hub/snapshot"
        );

        // Guardian Bearer token authenticates POST /api/rpc and grants full admin privileges.
        let guard_hdr = format!("Authorization: Bearer {guardian_token}\r\n");
        let rpc_resp = raw_tcp_http(addr, &post_json_req("/api/rpc", &guard_hdr, &rpc_status_body)).await;
        assert!(rpc_resp.starts_with("HTTP/1.1 200 OK"), "unexpected /api/rpc response: {rpc_resp}");
        let (_, rpc_body) = split_http_response(rpc_resp.as_bytes());
        let parsed: Response = serde_json::from_slice(rpc_body).unwrap();
        match parsed {
            Response::Ok { data: ResponseData::Status { is_admin, children, .. } } => {
                assert!(is_admin, "Guardian token RPC must report is_admin=true");
                assert_eq!(children.len(), 1);
            }
            other => panic!("unexpected RPC status: {other:?}"),
        }

        // Guardian Bearer token can publish a remote parent host's Local AI bundle over POST /api/rpc,
        // without ever echoing the host key back, while GetMyLocalAiGrant stays strictly Unix-socket-only.
        let ai_secret = "remote_parent_gpu_key_9876543210";
        let pub_ai_body = serde_json::to_string(&Request::PublishLocalAiHost {
            host: "study-pc".into(),
            dns: "study-pc.tail1234.ts.net".into(),
            key: ai_secret.into(),
            models: vec![vesper_common::protocol::LocalAiModelInfo {
                recipe: "qwen3.8-27b-gufo".into(),
                name: "Qwen3.8 27B".into(),
                vendor: "qwen".into(),
                unit: "active".into(),
                ctx: Some(131072),
                max_tokens: Some(16384),
                input: vec!["text".into()],
            }],
        })
        .unwrap();
        let pub_ai_resp = raw_tcp_http(addr, &post_json_req("/api/rpc", &guard_hdr, &pub_ai_body)).await;
        assert!(pub_ai_resp.starts_with("HTTP/1.1 200 OK"), "remote publish failed: {pub_ai_resp}");
        assert!(!pub_ai_resp.contains(ai_secret), "POST /api/rpc must never echo the Local AI host key");
        let (_, pub_ai_bytes) = split_http_response(pub_ai_resp.as_bytes());
        match serde_json::from_slice::<Response>(pub_ai_bytes).unwrap() {
            Response::Ok { data: ResponseData::LocalAiAdminStatus(st) } => {
                let h = st.host.expect("published host");
                assert_eq!(h.host, "study-pc");
                assert_eq!(h.models.len(), 1);
            }
            other => panic!("unexpected remote Local AI publish response: {other:?}"),
        }
        let status_after_pub = raw_tcp_http(addr, &post_json_req("/api/rpc", &guard_hdr, &rpc_status_body)).await;
        let (_, status_after_bytes) = split_http_response(status_after_pub.as_bytes());
        match serde_json::from_slice::<Response>(status_after_bytes).unwrap() {
            Response::Ok { data: ResponseData::Status { local_ai_published, .. } } => {
                assert!(local_ai_published, "remote admin status must report local_ai_published=true");
            }
            other => panic!("unexpected status after remote publish: {other:?}"),
        }
        let grant_body = serde_json::to_string(&Request::GetMyLocalAiGrant).unwrap();
        let grant_resp = raw_tcp_http(addr, &post_json_req("/api/rpc", &guard_hdr, &grant_body)).await;
        assert!(
            grant_resp.starts_with("HTTP/1.1 403 Forbidden"),
            "GetMyLocalAiGrant must be rejected over HTTP POST /api/rpc: {grant_resp}"
        );
        assert!(!grant_resp.contains(ai_secret));

        // last_used_at is recorded after successful Bearer auth.
        let tokens = match hub.handle_request(&admin, Request::ListGuardianTokens) {
            Response::Ok { data: ResponseData::GuardianTokens { tokens } } => tokens,
            other => panic!("unexpected: {other:?}"),
        };
        assert_eq!(tokens.len(), 1);
        assert!(tokens[0].last_used_at.is_some(), "last_used_at should be updated on use");

        // Guardian Bearer token can stream live SSE events over GET /api/events.
        let mut live = {
            let mut s = TcpStream::connect(addr).await.unwrap();
            let req = format!("GET /api/events HTTP/1.1\r\nHost: localhost\r\n{guard_hdr}\r\n");
            s.write_all(req.as_bytes()).await.unwrap();
            let mut reader = BufReader::new(s);
            let mut header_block = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                header_block.push_str(&line);
                if line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            assert!(header_block.starts_with("HTTP/1.1 200 OK"), "SSE headers: {header_block}");
            assert!(header_block.to_ascii_lowercase().contains("text/event-stream"));
            reader
        };
        hub.handle_request(&admin, Request::LockChild { username: "alex".into(), minutes: Some(5) });
        loop {
            let mut line = String::new();
            tokio::time::timeout(Duration::from_secs(5), live.read_line(&mut line)).await.expect("a signed-in stream gets events").unwrap();
            assert!(!line.is_empty(), "the stream must stay open while signed in");
            if line.starts_with("data: ") { break; }
        }

        // Revoking the token via DELETE /api/tokens/:id immediately invalidates further Bearer calls.
        let del_req = format!("DELETE /api/tokens/{} HTTP/1.1\r\nHost: localhost\r\n{guard_hdr}\r\n", record.id);
        let del_resp = raw_tcp_http(addr, &del_req).await;
        assert!(del_resp.starts_with("HTTP/1.1 200 OK"), "revoke failed: {del_resp}");
        assert!(
            raw_tcp_http(addr, &post_json_req("/api/rpc", &guard_hdr, &rpc_status_body)).await.starts_with("HTTP/1.1 401 Unauthorized"),
            "revoked Guardian token must be rejected immediately"
        );

        // A stream opened before the token was revoked ends at the next event without sending it.
        enroll(&hub, &admin, "sam", 1002, "Sam");
        assert!(matches!(hub.handle_request(&admin, Request::LockChild { username: "sam".into(), minutes: Some(5) }), Response::Ok { .. }));
        let mut rest = String::new();
        tokio::time::timeout(Duration::from_secs(5), live.read_to_string(&mut rest)).await.expect("the stream must end").unwrap();
        assert!(!rest.contains("sam"), "event sent after revoking: {rest}");

        srv.abort();
    }

    #[tokio::test]
    async fn hub_migration_snapshot_preserves_secrets_and_redirects_spokes_safely() {
        let old_hub = Arc::new(make_state(15));
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        let _ = old_hub.handle_request(&admin, Request::ClaimOwner {
            display_name: Some("Guardian".into()),
            tailscale_login: Some("parent@example.com".into()),
            pin: Some("739201".into()),
            enable_tailscale: false,
            https_port: 8443,
            current_pin: None,
        });
        enroll(&old_hub, &admin, "alex", 1001, "Alex");
        set_daily_limit(&old_hub, &admin, "alex", 90);
        let sync_token = match old_hub.handle_request(&admin, Request::PrepareHubPairing { device_name: None, kids: vec![] }) {
            Response::Ok { data: ResponseData::HubPairing { sync_token, .. } } => sync_token,
            other => panic!("expected HubPairing, got {other:?}"),
        };
        let (guardian_token, _) = match old_hub.handle_request(&admin, Request::CreateGuardianToken { label: "Parent PC".into() }) {
            Response::Ok { data: ResponseData::GuardianTokenCreated { token, record } } => (token, record),
            other => panic!("expected GuardianTokenCreated, got {other:?}"),
        };
        // A Hub with laptops already has the key they encrypt their connection with.
        let old_pin = old_hub.hub_pin().expect("the old Hub's key");

        let old_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let old_addr = old_listener.local_addr().unwrap();
        let old_url = format!("http://{old_addr}");
        let old_srv = tokio::spawn(serve_tcp_listener(
            old_listener,
            Arc::clone(&old_hub),
            Arc::new(WebConfig { allowed_parents: vec![], allow_dev_unauth: false }),
        ));

        // 1. Export live SQLite snapshot over HTTP using Guardian Bearer token & encrypt/decrypt archive.
        // It takes the right PIN, or a ticket that an administrator on the Hub computer asked for.
        let auth = format!("Authorization: Bearer {guardian_token}\r\n");
        let export = |body: String| post_json_req("/api/hub/snapshot/export", &auth, &body);
        let console = PeerIdentity::synthetic(0, "token:Phone", true);
        let ticket_for = |peer: &PeerIdentity| match old_hub.handle_request(peer, Request::IssueWebTicket) {
            Response::Ok { data: ResponseData::WebTicket { ticket, .. } } => format!("{{\"ticket\":\"{ticket}\"}}"),
            other => panic!("expected WebTicket, got {other:?}"),
        };
        let get = format!("GET /api/hub/snapshot HTTP/1.1\r\nHost: localhost\r\n{auth}\r\n");
        assert!(raw_tcp_http(old_addr, &get).await.starts_with("HTTP/1.1 403"));
        for body in ["{}".to_string(), ticket_for(&console)] {
            let resp = raw_tcp_http(old_addr, &export(body)).await;
            assert!(resp.starts_with("HTTP/1.1 403") && resp.contains("pin_required"), "{resp}");
        }
        assert!(raw_tcp_http(old_addr, &export(r#"{"pin":"000000"}"#.into())).await.starts_with("HTTP/1.1 401"));
        let by_admin = raw_tcp_http_bytes(old_addr, export(ticket_for(&admin)).as_bytes()).await;
        assert!(split_http_response(&by_admin).1.starts_with(b"SQLite format 3\0"), "an administrator on the Hub computer needs no PIN");
        let raw_snap_resp = raw_tcp_http_bytes(old_addr, export(r#"{"pin":"739201"}"#.into()).as_bytes()).await;
        let (snap_hdr, snap_bytes) = split_http_response(&raw_snap_resp);
        assert!(snap_hdr.starts_with("HTTP/1.1 200 OK"), "snapshot export failed: {snap_hdr}");
        assert!(snap_bytes.starts_with(b"SQLite format 3\0"), "snapshot must be a valid SQLite database");

        let sealed = vesper_common::crypto::seal_hub_migration("correct-horse-battery-staple", snap_bytes).unwrap();
        assert!(vesper_common::crypto::open_hub_migration("wrong-passphrase", &sealed).is_err());
        let mut tampered = sealed.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xff;
        assert!(vesper_common::crypto::open_hub_migration("correct-horse-battery-staple", &tampered).is_err());
        let opened = vesper_common::crypto::open_hub_migration("correct-horse-battery-staple", &sealed).unwrap();
        assert_eq!(opened, snap_bytes);

        // So does restoring over this Hub.
        let restore = |proof: &str| {
            let head = format!("POST /api/hub/snapshot HTTP/1.1\r\nHost: localhost\r\n{auth}Content-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n{proof}", proof.len() + opened.len());
            [head.as_bytes(), &opened[..]].concat()
        };
        let owner = old_hub.get_owner().unwrap().claimed_at;
        for (proof, status) in [(String::new(), "403"), ("{}\n".into(), "403"), (ticket_for(&console) + "\n", "403"), ("{\"pin\":\"000000\"}\n".into(), "401")] {
            let resp = raw_tcp_http_bytes(old_addr, &restore(&proof)).await;
            assert!(resp.starts_with(format!("HTTP/1.1 {status}").as_bytes()), "{proof}: {}", String::from_utf8_lossy(&resp));
        }
        assert!(old_hub.lock_store().recent_audit(50).unwrap().iter().all(|a| a.action != "hub_snapshot_restored"));
        assert_eq!(old_hub.get_owner().unwrap().claimed_at, owner);
        // A Hub can have a PIN before anyone claims it.
        old_hub.lock_store().delete_setting("owner_record").unwrap();
        assert!(raw_tcp_http_bytes(old_addr, &restore("")).await.starts_with(b"HTTP/1.1 403"));
        let resp = raw_tcp_http_bytes(old_addr, &restore("{\"pin\":\"739201\"}\n")).await;
        assert!(resp.starts_with(b"HTTP/1.1 200"), "the PIN restores a backup: {}", String::from_utf8_lossy(&resp));
        assert_eq!(old_hub.get_owner().unwrap().claimed_at, owner);

        // 2. Import snapshot into a brand-new fresh Hub via POST /api/hub/snapshot. Exported after that restore:
        // the same backup on two Hubs would make this one ask a parent which is theirs.
        let opened = old_hub.export_hub_snapshot_bytes().unwrap();
        let new_hub = Arc::new(make_state(15));
        assert_ne!(new_hub.hub_pin().as_deref(), Some(old_pin.as_str()), "a fresh Hub has its own key");
        let new_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let new_addr = new_listener.local_addr().unwrap();
        let new_url = format!("http://{new_addr}");
        let new_srv = tokio::spawn(serve_tcp_listener(
            new_listener,
            Arc::clone(&new_hub),
            Arc::new(WebConfig { allowed_parents: vec![], allow_dev_unauth: false }),
        ));
        let new_ticket = match new_hub.handle_request(&admin, Request::IssueWebTicket) {
            Response::Ok { data: ResponseData::WebTicket { ticket, .. } } => ticket,
            other => panic!("expected WebTicket, got {other:?}"),
        };
        let ex_resp = raw_tcp_http(new_addr, &post_json_req("/api/auth/ticket", "", &format!("{{\"ticket\":\"{new_ticket}\"}}"))).await;
        let new_cookie = ex_resp.lines().find_map(|l| l.strip_prefix("Set-Cookie: ")).and_then(|v| v.split(';').next()).unwrap().to_string();

        // Corrupt payload is rejected without harming the target Hub.
        let bad_post = format!(
            "POST /api/hub/snapshot HTTP/1.1\r\nHost: localhost\r\nCookie: {new_cookie}\r\nContent-Type: application/octet-stream\r\nContent-Length: 10\r\n\r\nnot-sqlite"
        );
        assert!(raw_tcp_http(new_addr, &bad_post).await.starts_with("HTTP/1.1 400 Bad Request"));

        let mut post_snap = format!(
            "POST /api/hub/snapshot HTTP/1.1\r\nHost: localhost\r\nCookie: {new_cookie}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n",
            opened.len()
        ).into_bytes();
        post_snap.extend_from_slice(&opened);
        let imp_resp = raw_tcp_http_bytes(new_addr, &post_snap).await;
        let (imp_hdr, _) = split_http_response(&imp_resp);
        assert!(imp_hdr.starts_with("HTTP/1.1 200 OK"), "snapshot import failed: {imp_hdr}");

        // Migrated Hub immediately preserves Parent PIN, Spoke sync token, Guardian token, and children.
        assert!(
            raw_tcp_http(new_addr, &post_json_req("/api/auth/login", "", "{\"pin\":\"739201\"}")).await.starts_with("HTTP/1.1 200 OK"),
            "migrated Hub must accept original Parent PIN"
        );
        let ping_body = serde_json::to_string(&Request::Ping).unwrap();
        let guard_hdr = format!("Authorization: Bearer {guardian_token}\r\n");
        assert!(
            raw_tcp_http(new_addr, &post_json_req("/api/rpc", &guard_hdr, &ping_body)).await.starts_with("HTTP/1.1 200 OK"),
            "migrated Hub must accept original Guardian API token"
        );
        assert_eq!(new_hub.effective_sync_token(), old_hub.effective_sync_token(), "the household key moves with the Hub");
        assert_eq!(new_hub.hub_pin(), Some(old_pin), "the connection key moves with the Hub, without a restart");

        // 3. Dynamically paired Spoke connected to Old Hub verifies redirect before switching.
        let spoke = Arc::new(make_state(15));
        {
            let store = spoke.lock_store();
            store.set_setting("sync_spoke_enabled", "true").unwrap();
            store.set_setting("sync_spoke_hub_url", &old_url).unwrap();
            store.set_setting("sync_spoke_token", &sync_token).unwrap();
        }
        assert_eq!(spoke.effective_sync_role(), SyncRole::Spoke);
        assert_eq!(spoke.effective_sync_hub_url().as_deref(), Some(old_url.as_str()));

        // Spawn the real spoke sync loop; first advertise a dead/wrong URL and confirm Spoke is NOT stranded.
        let dead_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_url = format!("http://{}", dead_listener.local_addr().unwrap());
        drop(dead_listener);
        assert!(matches!(
            old_hub.handle_request(&admin, Request::SetSpokeRedirect { new_hub_url: Some(dead_url.clone()) }),
            Response::Ok { data: ResponseData::SpokeRedirectUpdated { redirect_hub_url: Some(ref u) } } if u == &dead_url
        ));
        crate::sync::spawn_spoke_sync_loop(Arc::clone(&spoke));
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(
            spoke.effective_sync_hub_url().as_deref(),
            Some(old_url.as_str()),
            "unreachable redirect target must not strand Spoke"
        );

        // Now advertise the migrated New Hub URL; Spoke probes New Hub, verifies sync_token, and cuts over automatically.
        assert!(matches!(
            old_hub.handle_request(&admin, Request::SetSpokeRedirect { new_hub_url: Some(new_url.clone()) }),
            Response::Ok { data: ResponseData::SpokeRedirectUpdated { redirect_hub_url: Some(ref u) } } if u == &new_url
        ));
        spoke.wake_spoke_sync();

        let mut migrated = false;
        for _ in 0..30 {
            if spoke.effective_sync_hub_url().as_deref() == Some(new_url.as_str()) {
                migrated = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(migrated, "Spoke should automatically verify and cut over to new Hub URL");

        // Confirm New Hub now sees the Spoke device with zero re-pairing.
        match new_hub.handle_request(&admin, Request::SyncStatus) {
            Response::Ok { data: ResponseData::SyncStatus { devices, .. } } => {
                assert!(!devices.is_empty(), "New Hub should record heartbeat from migrated Spoke");
            }
            other => panic!("unexpected sync status on new Hub: {other:?}"),
        }

        // Manual SetSpokeHubUrl updates dynamically paired Spoke and rejects non-Spoke.
        assert!(matches!(
            spoke.handle_request(&admin, Request::SetSpokeHubUrl { hub_url: old_url.clone() }),
            Response::Ok { data: ResponseData::SpokeHubUrlUpdated { hub_url } } if hub_url == old_url
        ));
        assert!(matches!(
            new_hub.handle_request(&admin, Request::SetSpokeHubUrl { hub_url: old_url }),
            Response::Error { code: ErrorCode::BadRequest, .. }
        ));

        old_srv.abort();
        new_srv.abort();
    }

    #[test]
    fn import_config_into_fresh_hub_creates_remote_children_instead_of_skipping() {
        let src = make_state(15);
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        enroll(&src, &admin, "remote_kid_z", crate::state::REMOTE_UID_BASE + 7, "Remote Kid Z");
        set_daily_limit(&src, &admin, "remote_kid_z", 75);

        let backup = match src.handle_request(&admin, Request::ExportConfig) {
            Response::Ok { data: ResponseData::ConfigExport(b) } => b,
            other => panic!("expected ConfigExport, got {other:?}"),
        };

        let dst = make_state(15);
        match dst.handle_request(&admin, Request::ImportConfig { backup }) {
            Response::Ok { data: ResponseData::ConfigImported { children_updated, children_skipped } } => {
                assert_eq!(children_updated, 1, "fresh Hub must import remote child instead of skipping");
                assert_eq!(children_skipped, 0);
            }
            other => panic!("unexpected ImportConfig result: {other:?}"),
        }
        let child = dst.lock_store().get_child_by_username("remote_kid_z").unwrap().expect("remote child created");
        assert!(child.uid >= crate::state::REMOTE_UID_BASE);
    }

    #[test]
    fn migrated_hub_prunes_old_hub_maint_row_and_skips_declarative_nixos_hosts() {
        let mut old_hub = make_state(15);
        old_hub.sync.device_id = "old-hub".into();
        old_hub.sync.device_name = "old-hub".into();
        let admin = PeerIdentity::synthetic(1000, "parent", true);

        // Populate old-hub's local device_maint_status row and one real paired Spoke.
        let _ = old_hub.build_maint_overview();
        {
            let store = old_hub.lock_store();
            store.upsert_sync_device("kid-laptop", "kid-laptop", SyncRole::Spoke, "0.14.0", chrono::Utc::now()).unwrap();
            store.upsert_device_maint_status(&vesper_common::protocol::DeviceMaintStatus {
                device_id: "kid-laptop".into(),
                device_name: "kid-laptop".into(),
                is_local: false,
                online: true,
                platform: Default::default(),
                distro: "omarchy".into(),
                is_omarchy: true,
                pkg_manager: "pacman".into(),
                has_flatpak: false,
                pending_system_updates: 2,
                pending_flatpak_updates: 0,
                pending_packages_sample: vec![],
                reboot_required: false,
                last_checked_at: None,
                last_updated_at: None,
                active_job_id: None,
                tray_version: None,
            }).unwrap();
        }
        let snap = old_hub.export_hub_snapshot_bytes().unwrap();

        // Restore onto a new Hub with a different device_id: old-hub's ghost row must be pruned.
        let mut new_hub = make_state(15);
        new_hub.sync.device_id = "ks-hub".into();
        new_hub.sync.device_name = "ks-hub".into();
        new_hub.restore_hub_snapshot_bytes(&snap, "parent").unwrap();

        let ov = new_hub.build_maint_overview();
        let ids: Vec<&str> = ov.devices.iter().map(|d| d.device_id.as_str()).collect();
        assert!(ids.contains(&"ks-hub"), "new Hub local row must be present");
        assert!(ids.contains(&"kid-laptop"), "paired Spoke row must be preserved");
        assert!(!ids.contains(&"old-hub"), "migrated old Hub ghost row must be pruned: {ids:?}");

        // Orphans cannot be targeted by RunMaintJob.
        assert!(matches!(
            new_hub.handle_request(&admin, Request::RunMaintJob {
                device_id: Some("old-hub".into()),
                action: MaintAction::CheckUpdates,
                source: None,
                package_name: None,
            }),
            Response::Error { code: ErrorCode::NotFound, .. }
        ));

        // Declarative NixOS host rejects imperative update/install jobs while allowing Reboot.
        new_hub.lock_store().upsert_device_maint_status(&vesper_common::protocol::DeviceMaintStatus {
            device_id: "nix-spoke".into(),
            device_name: "nix-spoke".into(),
            is_local: false,
            online: true,
            platform: Default::default(),
            distro: "nixos".into(),
            is_omarchy: false,
            pkg_manager: "nixos".into(),
            has_flatpak: false,
            pending_system_updates: 0,
            pending_flatpak_updates: 0,
            pending_packages_sample: vec![],
            reboot_required: false,
            last_checked_at: None,
            last_updated_at: None,
            active_job_id: None,
            tray_version: None,
        }).unwrap();
        new_hub.lock_store().upsert_sync_device("nix-spoke", "nix-spoke", SyncRole::Spoke, "0.14.0", chrono::Utc::now()).unwrap();

        assert!(matches!(
            new_hub.handle_request(&admin, Request::RunMaintJob {
                device_id: Some("nix-spoke".into()),
                action: MaintAction::SystemUpdate,
                source: None,
                package_name: None,
            }),
            Response::Error { code: ErrorCode::BadRequest, .. }
        ));
        assert!(matches!(
            new_hub.handle_request(&admin, Request::RunMaintJob {
                device_id: Some("nix-spoke".into()),
                action: MaintAction::Reboot,
                source: None,
                package_name: None,
            }),
            Response::Ok { data: ResponseData::MaintJob(_) }
        ));

        // UpdateAllDevices skips nix-spoke while still queueing kid-laptop.
        match new_hub.handle_request(&admin, Request::UpdateAllDevices { only_outdated: false }) {
            Response::Ok { data: ResponseData::MaintBatch { jobs } } => {
                assert!(jobs.iter().any(|j| j.device_id == "kid-laptop"), "pacman Spoke should be queued");
                assert!(!jobs.iter().any(|j| j.device_id == "nix-spoke"), "declarative NixOS host must be skipped");
            }
            other => panic!("unexpected UpdateAllDevices response: {other:?}"),
        }
    }

    #[test]
    fn android_spoke_syncs_apps_and_is_excluded_from_linux_maintenance() {
        let store = Store::open_in_memory().unwrap();
        let mut hub = DaemonState::new(store, 0, 60);
        hub.sync = SyncConfig {
            role: SyncRole::Hub,
            device_id: "hub-main".into(),
            device_name: "Home Hub".into(),
            hub_url: None,
            sync_token: Some("tok-android-test-123456".into()),
            interval_secs: 30,
        };
        let admin = PeerIdentity::synthetic(0, "parent", true);
        hub.lock_store().add_child(2001, "alex", "Alex").unwrap();

        let _ = handle_hub_heartbeat(&hub, SyncHeartbeatRequest {
            device_id: "kids-tablet".into(),
            device_name: "Kids Tablet".into(),
            version: "0.15.2".into(),
            platform: vesper_common::protocol::DevicePlatform::Android,
            usage_today: vec![],
            pending_requests: vec![],
            maint_status: None,
            maint_job_updates: vec![],
            ssh_host: None,
            lan_ip: Some("192.168.1.88".into()),
            active_users: vec!["alex".into()],
            local_users: vec![],
            gliff_ready: false, remote_needs: None, remote_host_key: None,
            installed_apps: vec![
                InstalledApp {
                    label: "Mattermost".into(),
                    match_type: AppMatchType::AndroidPackage,
                    match_value: "com.mattermost.rn".into(),
                    source: "android".into(),
                    category: Some("chat".into()),
                    device_name: Some("Kids Tablet".into()),
                },
                InstalledApp {
                    label: "Chrome".into(),
                    match_type: AppMatchType::AndroidPackage,
                    match_value: "com.android.chrome".into(),
                    source: "android".into(),
                    category: Some("browsers".into()),
                    device_name: Some("Kids Tablet".into()),
                },
            ],
            bank_redemptions: vec![],
            app_usage_today: vec![],
            recent_events: vec![],
            web_usage_today: vec![],
            recent_web_visits: vec![],
            pin_unlocks: vec![],
            local_ai_check: None, remote_views: vec![],
            hub_term: None, login_gate: None, sessions_unreadable: false, admin_children: vec![], input_children: vec![], locks_on: None,
        }, None).unwrap();

        // Synced Android apps surface in DiscoverApps and SyncStatus preserves platform=android.
        match hub.handle_request(&admin, Request::SyncStatus) {
            Response::Ok { data: ResponseData::SyncStatus { devices, .. } } => {
                let tab = devices.iter().find(|d| d.device_id == "kids-tablet").expect("tablet device");
                assert_eq!(tab.platform, vesper_common::protocol::DevicePlatform::Android);
            }
            other => panic!("unexpected SyncStatus: {other:?}"),
        }
        match hub.handle_request(&admin, Request::DiscoverApps) {
            Response::Ok { data: ResponseData::InstalledApps { apps } } => {
                assert!(apps.iter().any(|a| a.match_type == AppMatchType::AndroidPackage && a.match_value == "com.mattermost.rn"));
            }
            other => panic!("unexpected DiscoverApps: {other:?}"),
        }

        // UpdateAllDevices skips Android tablets and RunMaintJob rejects Linux jobs for them.
        match hub.handle_request(&admin, Request::UpdateAllDevices { only_outdated: false }) {
            Response::Ok { data: ResponseData::MaintBatch { jobs } } => {
                assert!(!jobs.iter().any(|j| j.device_id == "kids-tablet"), "Android tablet must be skipped by Linux UpdateAllDevices");
            }
            other => panic!("unexpected UpdateAllDevices: {other:?}"),
        }
        let overview = hub.build_maint_overview();
        let tab_maint = overview.devices.iter().find(|d| d.device_id == "kids-tablet").expect("tablet maint entry");
        assert_eq!(tab_maint.platform, vesper_common::protocol::DevicePlatform::Android);
        assert_eq!(tab_maint.pkg_manager, "apk");
        assert!(matches!(
            hub.handle_request(&admin, Request::RunMaintJob {
                device_id: Some("kids-tablet".into()),
                action: MaintAction::SystemUpdate,
                source: None,
                package_name: None,
            }),
            Response::Error { code: ErrorCode::BadRequest, .. }
        ));
    }

    #[test]
    fn nixos_hub_skips_up_to_date_spoke_and_reports_truthful_fleet_release_info() {
        use vesper_common::protocol::DeviceMaintStatus;

        let store = Store::open_in_memory().unwrap();
        let mut hub = DaemonState::new(store, 0, 60);
        hub.sync = SyncConfig {
            role: SyncRole::Hub,
            device_id: "hub-nixos".into(),
            device_name: "Home Hub".into(),
            hub_url: None,
            sync_token: Some("tok-fleet-ver-123456".into()),
            interval_secs: 30,
        };
        hub.local_pkg_manager_override = Some("nixos".into());
        let admin = PeerIdentity::synthetic(0, "parent", true);

        let make_maint = |id: &str, name: &str, online: bool| DeviceMaintStatus {
            device_id: id.into(),
            device_name: name.into(),
            is_local: false,
            online,
            platform: vesper_common::protocol::DevicePlatform::Linux,
            distro: "omarchy".into(),
            is_omarchy: true,
            pkg_manager: "pacman".into(),
            has_flatpak: false,
            pending_system_updates: 0,
            pending_flatpak_updates: 0,
            pending_packages_sample: vec![],
            reboot_required: false,
            last_checked_at: None,
            last_updated_at: None,
            active_job_id: None,
            tray_version: None,
        };

        // Spoke A is ALREADY on the latest release (99.0.0), ahead of the older NixOS Hub.
        let _ = handle_hub_heartbeat(&hub, SyncHeartbeatRequest {
            device_id: "spoke-current".into(),
            device_name: "Study Laptop".into(),
            version: "99.0.0".into(),
            platform: vesper_common::protocol::DevicePlatform::Linux,
            usage_today: vec![],
            pending_requests: vec![],
            maint_status: Some(make_maint("spoke-current", "Study Laptop", true)),
            maint_job_updates: vec![],
            ssh_host: None,
            lan_ip: Some("192.168.1.60".into()),
            active_users: vec![],
            local_users: vec![],
            gliff_ready: false, remote_needs: None, remote_host_key: None,
            installed_apps: vec![],
            bank_redemptions: vec![],
            app_usage_today: vec![],
            recent_events: vec![],
            web_usage_today: vec![],
            recent_web_visits: vec![],
            pin_unlocks: vec![],
            local_ai_check: None, remote_views: vec![],
            hub_term: None, login_gate: None, sessions_unreadable: false, admin_children: vec![], input_children: vec![], locks_on: None,
        }, None).unwrap();

        // Spoke B is behind on 0.15.0 and online (updatable).
        let _ = handle_hub_heartbeat(&hub, SyncHeartbeatRequest {
            device_id: "spoke-behind".into(),
            device_name: "Kid Laptop".into(),
            version: "0.15.0".into(),
            platform: vesper_common::protocol::DevicePlatform::Linux,
            usage_today: vec![],
            pending_requests: vec![],
            maint_status: Some(make_maint("spoke-behind", "Kid Laptop", true)),
            maint_job_updates: vec![],
            ssh_host: None,
            lan_ip: Some("192.168.1.61".into()),
            active_users: vec![],
            local_users: vec![],
            gliff_ready: false, remote_needs: None, remote_host_key: None,
            installed_apps: vec![],
            bank_redemptions: vec![],
            app_usage_today: vec![],
            recent_events: vec![],
            web_usage_today: vec![],
            recent_web_visits: vec![],
            pin_unlocks: vec![],
            local_ai_check: None, remote_views: vec![],
            hub_term: None, login_gate: None, sessions_unreadable: false, admin_children: vec![], input_children: vec![], locks_on: None,
        }, None).unwrap();

        // Upstream publishes v99.0.0 (newer than Hub's version, equal to Study Laptop).
        let _ = hub.record_release_check(
            Some("99.0.0".into()),
            Some("https://example.invalid/v99".into()),
            Some("pkg.deusvult.dev".into()),
        );

        // 1. Admin GetStatus reports exact fleet breakdown: NixOS Hub (non-updatable) + Kid Laptop (updatable),
        //    and does NOT mark Study Laptop (already on 99.0.0) as outdated.
        match hub.handle_request(&admin, Request::GetStatus { username: None }) {
            Response::Ok { data: ResponseData::Status { release, .. } } => {
                let rel = release.expect("admin status must include release");
                assert!(rel.fleet_checked);
                assert_eq!(rel.hub_device_name.as_deref(), Some("Home Hub"));
                assert!(!rel.outdated_devices.iter().any(|d| d.device_id == "spoke-current"), "Spoke already on latest release must not be listed as outdated");
                let hub_entry = rel.outdated_devices.iter().find(|d| d.device_id == "hub-nixos").expect("Hub should be listed as behind");
                assert!(hub_entry.is_hub);
                assert!(hub_entry.declarative);
                assert!(!hub_entry.can_remote_update);
                let kid_entry = rel.outdated_devices.iter().find(|d| d.device_id == "spoke-behind").expect("behind Spoke should be listed");
                assert!(!kid_entry.is_hub);
                assert!(kid_entry.can_remote_update);
                assert!(!kid_entry.updating);
            }
            other => panic!("unexpected status response: {other:?}"),
        }

        // 2. UpdateAllDevices(only_outdated=true) queues ONLY Kid Laptop — skips NixOS Hub AND skips Study Laptop (99.0.0)!
        match hub.handle_request(&admin, Request::UpdateAllDevices { only_outdated: true }) {
            Response::Ok { data: ResponseData::MaintBatch { jobs } } => {
                assert_eq!(jobs.len(), 1, "only the behind updatable Spoke should be queued: {jobs:?}");
                assert_eq!(jobs[0].device_id, "spoke-behind");
            }
            other => panic!("unexpected UpdateAllDevices response: {other:?}"),
        }

        // A Debian Spoke on 0.17.1 or older would look for "vesper" in apt, so an app-only update is refused
        // and never offered; later versions can.
        for (version, allowed) in [("0.17.1", false), ("0.17.2", true)] {
            {
                let store = hub.lock_store();
                store.upsert_sync_device("spoke-debian", "Den PC", SyncRole::Spoke, version, chrono::Utc::now()).unwrap();
                let mut st = make_maint("spoke-debian", "Den PC", true);
                st.pkg_manager = "apt".into();
                st.distro = "debian".into();
                store.upsert_device_maint_status(&st).unwrap();
            }
            let info = hub.get_release_info();
            let den = info.outdated_devices.iter().find(|d| d.device_id == "spoke-debian").expect("Den PC is behind");
            assert_eq!(den.can_remote_update, allowed, "v{version}");
            let run = |action, package_name: Option<&str>| hub.handle_request(&admin, Request::RunMaintJob {
                device_id: Some("spoke-debian".into()),
                action,
                source: None,
                package_name: package_name.map(str::to_string),
            });
            if !allowed {
                assert!(matches!(run(MaintAction::InstallPackage, Some("vesper")), Response::Error { .. }));
                continue;
            }
            assert!(matches!(run(MaintAction::InstallPackage, Some("vesper")), Response::Ok { .. }));
        }
        {
            let store = hub.lock_store();
            store.upsert_sync_device("spoke-debian", "Den PC", SyncRole::Spoke, "99.0.0", chrono::Utc::now()).unwrap();
        }

        // 3. Clicking UpdateAllDevices again while Kid Laptop is already updating (and Study Laptop is on 99.0.0)
        //    must queue 0 jobs and must NEVER re-queue Study Laptop.
        match hub.handle_request(&admin, Request::UpdateAllDevices { only_outdated: true }) {
            Response::Ok { data: ResponseData::MaintBatch { jobs } } => {
                assert!(jobs.is_empty(), "must not re-queue already-updated Spoke or NixOS Hub: {jobs:?}");
            }
            other => panic!("unexpected second UpdateAllDevices response: {other:?}"),
        }

        // 4. Once Kid Laptop reports v99.0.0 and finishes its job, only NixOS Hub remains behind (can_remote_update=false).
        {
            let store = hub.lock_store();
            store.upsert_sync_device("spoke-behind", "Kid Laptop", SyncRole::Spoke, "99.0.0", chrono::Utc::now()).unwrap();
            let mut in_flight = store.list_running_maint_jobs_for_device("spoke-behind").unwrap();
            in_flight.extend(store.list_queued_maint_jobs_for_device("spoke-behind").unwrap());
            for job in in_flight {
                store
                    .update_maint_job(
                        &job.id,
                        MaintJobStatus::Succeeded,
                        Some(0),
                        Some("updated"),
                        "",
                        None,
                        Some(chrono::Utc::now()),
                    )
                    .unwrap();
            }
        }
        match hub.handle_request(&admin, Request::GetStatus { username: None }) {
            Response::Ok { data: ResponseData::Status { release, .. } } => {
                let rel = release.expect("admin status must include release");
                assert_eq!(rel.outdated_devices.len(), 1);
                assert_eq!(rel.outdated_devices[0].device_id, "hub-nixos");
                assert!(!rel.outdated_devices[0].can_remote_update);
            }
            other => panic!("unexpected final status response: {other:?}"),
        }
        match hub.handle_request(&admin, Request::UpdateAllDevices { only_outdated: true }) {
            Response::Ok { data: ResponseData::MaintBatch { jobs } } => {
                assert!(jobs.is_empty(), "no jobs should be queued when only NixOS Hub is behind: {jobs:?}");
            }
            other => panic!("unexpected final UpdateAllDevices response: {other:?}"),
        }
    }

    #[test]
    fn concurrent_web_pin_attempts_cannot_bypass_three_strike_lockout() {
        let state = Arc::new(make_state(15));
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        assert!(matches!(
            state.handle_request(&admin, Request::SetParentPin { pin: "847291".into(), current_pin: None }),
            Response::Ok { .. }
        ));

        let barrier = Arc::new(std::sync::Barrier::new(8));
        let mut handles = Vec::new();
        for i in 0..8 {
            let st = Arc::clone(&state);
            let b = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                b.wait();
                st.verify_web_pin_login(&format!("00000{i}"), None)
            }));
        }
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let non_rate_limited = results
            .iter()
            .filter(|r| matches!(r, Err((401, _))))
            .count();
        let rate_limited = results
            .iter()
            .filter(|r| matches!(r, Err((429, _))))
            .count();
        let recorded_failures = state
            .lock_store()
            .recent_audit(50)
            .unwrap()
            .into_iter()
            .filter(|e| e.action == "web_pin_failed")
            .count();
        assert!(
            non_rate_limited == 2 && rate_limited == 6 && recorded_failures == 3,
            "only 3 guesses should be verified before cooldown blocks the rest; got 401={non_rate_limited}, 429={rate_limited}, recorded_failures={recorded_failures}"
        );
    }

    #[test]
    fn wrong_pins_elsewhere_do_not_lock_out_a_device_the_parent_uses() {
        let state = make_state(15);
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        assert!(matches!(state.handle_request(&admin, Request::SetParentPin { pin: "847291".into(), current_pin: None }), Response::Ok { .. }));
        let sign_in = |pin: &str, last: u8| state.verify_web_pin_login(pin, Some([192, 168, 1, last].into())).map_err(|(code, _)| code);

        assert!(sign_in("847291", 10).is_ok());
        for _ in 0..3 {
            assert!(sign_in("000000", 66).is_err());
        }
        assert_eq!(sign_in("847291", 66).unwrap_err(), 429);
        assert_eq!(sign_in("847291", 67).unwrap_err(), 429, "changing address must not give more guesses");
        assert!(sign_in("847291", 10).is_ok(), "the parent's own device still signs in");
        assert_eq!(sign_in("847291", 66).unwrap_err(), 429, "and that does not lift the lockout elsewhere");

        for _ in 0..3 {
            assert!(sign_in("000000", 10).is_err());
        }
        assert_eq!(sign_in("847291", 10).unwrap_err(), 429, "a known device is limited too");
    }

    #[test]
    fn claim_owner_with_pin_revokes_existing_web_sessions() {
        let state = make_state(15);
        let admin = PeerIdentity::synthetic(1000, "parent", true);
        assert!(matches!(
            state.handle_request(&admin, Request::SetParentPin { pin: "111122".into(), current_pin: None }),
            Response::Ok { .. }
        ));
        let (session, _) = state.verify_web_pin_login("111122", None).expect("initial pin login");
        assert!(state.validate_web_session(&session).is_some());

        assert!(matches!(
            state.handle_request(
                &admin,
                Request::ClaimOwner {
                    display_name: Some("Parent".into()),
                    tailscale_login: None,
                    pin: Some("222211".into()),
                    enable_tailscale: false,
                    https_port: 8443,
                    current_pin: None,
                }
            ),
            Response::Ok { .. }
        ));
        assert!(
            state.validate_web_session(&session).is_none(),
            "existing web sessions must be revoked when ClaimOwner sets a new PIN"
        );
    }

    #[test]
    fn screen_assist_names_the_childs_computer_and_what_it_lacks() {
        let hub = make_state(15);
        let admin = PeerIdentity::synthetic(1000, "guardian", true);
        enroll(&hub, &admin, "alex", crate::state::REMOTE_UID_BASE + 1, "Alex");
        let access = || hub.build_remote_status().children.remove(0);
        let sync = |id: &str, more: serde_json::Value| {
            let mut body = serde_json::json!({ "device_id": id, "device_name": id, "version": "0.18.15", "usage_today": [],
                "local_users": [{ "uid": 1001, "username": "alex", "display_name": "Alex" }] });
            body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            handle_hub_heartbeat(&hub, serde_json::from_value(body).unwrap(), None).unwrap();
        };
        assert_eq!(access().computers, Some(vec![]), "a Hub without the child's account is never offered");

        sync("tablet", serde_json::json!({ "platform": "android", "active_users": ["alex"], "lan_ip": "192.168.1.9" }));
        assert!(access().viewable().unwrap_err().contains("Tablets can't"));

        sync("old-laptop", serde_json::json!({}));
        assert!(access().viewable().unwrap_err().contains("isn't using a computer"));
        assert!(access().computers.unwrap()[0].problem.as_ref().unwrap().contains("Update Vesper there"));

        sync("laptop", serde_json::json!({ "active_users": ["alex"], "lan_ip": "192.168.1.8", "remote_needs": ["sshd", "firewall", "from_the_future"] }));
        let why = access().viewable().unwrap_err();
        assert!(why.starts_with("laptop ") && why.contains("OpenSSH isn't installed or didn't start, its firewall keeps parents out"), "{why}");

        sync("laptop", serde_json::json!({ "active_users": ["alex"], "lan_ip": "192.168.1.8", "gliff_ready": true }));
        assert_eq!(access().viewable().unwrap().host.as_deref(), Some("192.168.1.8"));

        // A laptop with its own screen service is ready once it has the newest key, and says how it proves itself.
        let ready = |id: &str| { let a = access(); let pc = a.computers.unwrap().into_iter().find(|p| p.device_name == id).unwrap(); (pc.getting_ready, pc.host_key) };
        assert_eq!(ready("laptop"), (false, None), "an older laptop uses its own SSH");
        hub.lock_store().set_child_remote_enabled(crate::state::REMOTE_UID_BASE + 1, true).unwrap();
        let service = |key: &str| serde_json::json!({ "active_users": ["alex"], "lan_ip": "192.168.1.8", "remote_needs": [], "remote_host_key": key });
        sync("laptop", serde_json::json!({ "active_users": ["alex"], "lan_ip": "192.168.1.8", "remote_needs": [] }));
        assert_eq!(ready("laptop"), (true, None));
        sync("laptop", service("ssh-ed25519 AAAA\nHost *"));
        assert_eq!(ready("laptop"), (true, None), "not a key");
        sync("laptop", service(DUMMY_SSH_KEY));
        assert_eq!(ready("laptop"), (false, crate::remote::validate_ssh_public_key(DUMMY_SSH_KEY).ok()));
        assert!(matches!(hub.handle_request(&admin, Request::AddRemoteKey { label: "Dad".into(), public_key: DUMMY_SSH_KEY.into() }), Response::Ok { .. }));
        assert!(ready("laptop").0, "it hasn't fetched the new key");
        sync("laptop", service(DUMMY_SSH_KEY));
        assert!(!ready("laptop").0);

        // OpenSSH refuses an account with a locked password, so the parent hears why instead.
        let account = |name: &str, locked: bool| serde_json::json!({ "uid": 1001, "username": name, "display_name": name, "password_locked": locked });
        let users = |alex: bool, sam: bool| { let mut b = service(DUMMY_SSH_KEY); b["local_users"] = serde_json::json!([account("alex", alex), account("sam", sam)]); b };
        sync("laptop", users(true, false));
        let why = access().viewable().unwrap_err();
        assert!(why.starts_with("Alex's password on laptop is locked") && why.ends_with("run: sudo passwd alex"), "{why}");
        sync("laptop", users(false, true));
        assert!(access().viewable().is_ok(), "only the child's own account counts");
        let mut expired = users(false, false);
        expired["local_users"][0]["account_expired"] = true.into();
        sync("laptop", expired);
        let why = access().viewable().unwrap_err();
        assert!(why.starts_with("Alex's account on laptop has expired") && why.ends_with("run: sudo chage -E -1 alex"), "{why}");
        sync("laptop", users(false, false));

        // The laptop says who is viewing. The child's own status here leaves it out: this isn't the screen being viewed.
        let view = |who: &str| serde_json::json!({ "active_users": ["alex"], "remote_views": [
            { "child_uid": 1001, "username": "alex", "guardian_name": who, "peer": null, "started_at": Utc::now() },
            { "child_uid": 1002, "username": "nobody-here", "guardian_name": "Dad", "peer": null, "started_at": Utc::now() }] });
        let mut events = hub.subscribe();
        let mut changes = || std::iter::from_fn(|| events.try_recv().ok()).filter_map(|e| match e {
            Event::RemoteSessionChanged { child_uid, active, guardian_name, .. } => { assert_eq!(child_uid, crate::state::REMOTE_UID_BASE + 1); Some((guardian_name, active)) }
            _ => None,
        }).collect::<Vec<_>>();
        sync("laptop", view("Dad"));
        sync("laptop", view("Dad"));
        assert_eq!(access().active_session.unwrap().guardian_name, "Dad");
        assert_eq!(changes(), [("Dad".to_string(), true)], "said once, not at every sync");
        match hub.handle_request(&admin, Request::GetStatus { username: Some("alex".into()) }) {
            Response::Ok { data: ResponseData::Status { children, .. } } => assert!(children[0].active_remote_session.is_none()),
            other => panic!("unexpected: {other:?}"),
        }
        sync("laptop", view("Mom\nDad"));
        assert_eq!(access().active_session.unwrap().guardian_name, "Guardian", "an odd name is not shown");
        sync("laptop", serde_json::json!({ "active_users": ["alex"] }));
        assert_eq!(access().active_session, None);
        assert_eq!(changes(), [("Dad".to_string(), false), ("Guardian".to_string(), true), ("Guardian".to_string(), false)]);

        sync("laptop", view("Dad"));
        assert!(matches!(hub.handle_request(&admin, Request::RemoveSyncDevice { device_id: "laptop".into() }), Response::Ok { .. }));
        assert_eq!(changes(), [("Dad".to_string(), true), ("Dad".to_string(), false)], "removing the laptop ends what it reported");

        for host in ["laptop; touch /tmp/x", "$(id)", "-oProxyCommand=id", "a b", "a\nb", ""] {
            sync("laptop", serde_json::json!({ "active_users": ["alex"], "ssh_host": host, "gliff_ready": true }));
            assert!(access().viewable().unwrap_err().contains("no network address"), "{host:?} is not an address");
        }
    }

    #[test]
    fn unenrolled_or_idle_caller_cannot_forge_remote_session_end_audit() {
        let state = make_state(15);
        let stranger = PeerIdentity::synthetic(2002, "stranger", false);
        let resp = state.handle_request(
            &stranger,
            Request::RemoteSessionEnd {
                guardian_name: "FakeGuardian".into(),
                peer: Some("10.0.0.9".into()),
            },
        );
        assert!(
            matches!(resp, Response::Error { code: ErrorCode::Forbidden, .. }),
            "unenrolled user must not record remote_session_ended: {resp:?}"
        );
        let audit = state.lock_store().recent_audit(20).unwrap();
        assert!(
            !audit.iter().any(|e| e.action == "remote_session_ended"),
            "no fake remote_session_ended audit row should be recorded"
        );
    }

    #[tokio::test]
    async fn unauthenticated_snapshot_upload_is_rejected_before_reading_large_body() {
        let hub = Arc::new(make_state(15));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(serve_tcp_listener(
            listener,
            Arc::clone(&hub),
            Arc::new(WebConfig { allowed_parents: vec![], allow_dev_unauth: false }),
        ));

        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        // Claims 50 MB body with no auth and never sends body bytes.
        let req = "POST /api/hub/snapshot HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/vnd.sqlite3\r\nContent-Length: 50000000\r\n\r\n";
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut resp = Vec::new();
        let read_res = tokio::time::timeout(std::time::Duration::from_secs(2), stream.read_to_end(&mut resp)).await;
        let text = match read_res {
            Ok(Ok(_)) => String::from_utf8_lossy(&resp).into_owned(),
            other => panic!("server blocked waiting for unauthenticated 50 MB body instead of rejecting immediately: {other:?}"),
        };
        assert!(
            text.starts_with("HTTP/1.1 401 Unauthorized"),
            "expected immediate 401 Unauthorized, got: {text}"
        );
        srv.abort();
    }

    #[tokio::test]
    async fn oversized_single_header_line_without_newline_is_rejected_immediately() {
        let hub = Arc::new(make_state(15));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(serve_tcp_listener(
            listener,
            Arc::clone(&hub),
            Arc::new(WebConfig { allowed_parents: vec![], allow_dev_unauth: false }),
        ));

        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let huge = format!("GET / HTTP/1.1\r\nX-Pad: {}", "A".repeat(17 * 1024));
        let _ = stream.write_all(huge.as_bytes()).await;
        let mut resp = vec![0u8; 512];
        let read_res = tokio::time::timeout(std::time::Duration::from_secs(2), stream.read(&mut resp)).await;
        let text = match read_res {
            Ok(Ok(n)) if n > 0 => String::from_utf8_lossy(&resp[..n]).into_owned(),
            other => panic!("server kept buffering oversized header without newline: {other:?}"),
        };
        assert!(
            text.starts_with("HTTP/1.1 431"),
            "expected immediate 431 Too Large, got: {text}"
        );
        srv.abort();
    }

    #[tokio::test]
    async fn one_device_holding_connections_does_not_shut_out_others() {
        let hub = Arc::new(make_state(15));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(serve_tcp_listener(
            listener,
            Arc::clone(&hub),
            Arc::new(WebConfig { allowed_parents: vec![], allow_dev_unauth: false }),
        ));

        let mut held = Vec::new();
        for _ in 0..80 {
            let socket = tokio::net::TcpSocket::new_v4().unwrap();
            socket.bind("127.0.0.9:0".parse().unwrap()).unwrap();
            held.push(socket.connect(addr).await.unwrap());
        }
        let resp = raw_tcp_http(addr, "GET /api/auth/status HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
        assert!(resp.starts_with("HTTP/1.1 200"), "another device must still be served, got: {resp}");

        let mut closed = 0usize;
        for c in &mut held {
            let mut byte = [0u8; 1];
            if tokio::time::timeout(std::time::Duration::from_millis(20), c.read(&mut byte)).await.is_ok() {
                closed += 1;
            }
        }
        assert_eq!(closed, 16, "one address may hold 64 connections");
        srv.abort();
    }

    #[test]
    fn checks_that_wake_slightly_early_or_late_still_count_every_second() {
        use vesper_common::policy::clamp_tick_delta;
        let max = 15;
        let start = Instant::now();
        let (mut last, mut counted) = (start, 0u64);
        // An hour of 5-second checks that wake 1 ms early and 1 ms late in turn, as timers do.
        for i in 1..=720u64 {
            let jitter = if i % 2 == 0 { Duration::from_millis(1) } else { Duration::ZERO };
            let now = start + Duration::from_secs(5 * i) + jitter - Duration::from_micros(500);
            let (elapsed, next_from) = tick_elapsed(last, now, max);
            counted += clamp_tick_delta(elapsed, max);
            last = next_from;
        }
        assert!((3599..=3600).contains(&counted), "an hour of checks counted {counted} s");

        // A long sleep counts nothing, and the next normal check counts only its own 5 seconds.
        let woke = start + Duration::from_secs(3600 + 8 * 3600) + Duration::from_millis(700);
        let (elapsed, next_from) = tick_elapsed(last, woke, max);
        assert_eq!(clamp_tick_delta(elapsed, max), 0);
        let (elapsed, _) = tick_elapsed(next_from, woke + Duration::from_secs(5), max);
        assert_eq!(clamp_tick_delta(elapsed, max), 5);
    }
}
