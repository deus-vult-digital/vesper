mod first_run;
mod hub_setup;
mod local_ai;
mod sign_in;

use clap::{Parser, Subcommand, ValueEnum};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use vesper_common::auth::username_is_admin;
use vesper_common::crypto::{open_hub_migration, seal_hub_migration};
use vesper_common::http_client::{curl_request_raw, spawn_sse_stream};
use vesper_common::policy::format_wait_duration_compact;
use vesper_common::protocol::{
    ALL_DAYS_MASK, AppAction, AppMatchType, ChildLocalAiPolicy, DaySchedule, ErrorCode, GrantKind, HubMovedTo, LanProblem,
    LocalAiAdminStatus, LocalAiHarness, LocalAiHostReport, MaintAction, PackageSource, REMOTE_SSH_PORT, RemoteChildAccess, RemoteKey, Request, RequestBlockReason, RequestEligibility, LockScreenProblem, RootAccess,
    RequestKind, Response, ResponseData, SyncRole, TimeWindow, TrustedHub, VesperReleaseInfo, WEEKDAY_MASK,
    WEEKEND_MASK, WebFilterPolicy, build_outdated_devices, is_docker_pkg_manager, is_newer_semver, DOCKER_UPDATE_COMMAND,
};
use vesper_common::{DEFAULT_CTL_SOCKET, DEFAULT_WEB_SOCKET, LOGIN_GATE_MARKER, LOGIN_GATE_MODE_FILE, has_login_gate, is_old_login_gate, login_gate_files};


fn lan_problem_text(problem: LanProblem) -> &'static str {
    match problem {
        LanProblem::Firewall => "Home Wi-Fi:     this computer's firewall keeps phones and laptops out. To let your home network in, run: vesperctl setup lan --enable",
        LanProblem::PortInUse => "Home Wi-Fi:     another program uses this port. Choose another one with: vesperctl setup lan --enable --port <port>",
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ClientConfig {
    hub_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    token: Option<String>,
    /// The Hub's own key on Home Wi-Fi. With it, this computer connects encrypted, and only to that Hub.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hub_key: Option<String>,
}

#[derive(Debug, Clone)]
enum Transport {
    Local(PathBuf),
    Remote { hub_url: String, token: Option<String>, hub_key: Option<String> },
}

/// Where to connect: the saved address, encrypted when the Hub's key is known.
fn hub_address(hub_url: &str, hub_key: Option<&str>) -> String {
    let trusted = hub_key.and_then(|key| TrustedHub::new(hub_url, key));
    trusted.map_or_else(|| hub_url.trim_end_matches('/').to_string(), |hub| hub.https_url())
}

#[derive(Debug, Parser)]
#[command(name = "vesperctl", about = "Manage Vesper screen-time, app limits, DNS filtering, and household rules")]
struct Cli {
    /// Local vesperd Unix control socket path (forces local mode when explicitly passed).
    #[arg(long, global = true)]
    socket: Option<PathBuf>,
    /// Connect to a remote Vesper Hub URL (or set VESPER_HUB_URL / run `vesperctl login`).
    #[arg(long, global = true)]
    hub: Option<String>,
    /// Guardian API token for remote Hub auth (prefer `vesperctl login` or VESPER_GUARDIAN_TOKEN).
    #[arg(long, global = true)]
    token: Option<String>,
    /// Force local daemon Unix socket even when logged into a remote Hub.
    #[arg(long, global = true)]
    local: bool,
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum LockScreenAction {
    Shown,
    Waiting { #[arg(value_enum)] reason: CliLockScreenProblem },
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Ping vesperd and print version + uptime.
    Ping,
    /// Show current screen-time and lock status.
    Status { #[arg(long)] user: Option<String> },
    /// Stream real-time events as newline-delimited JSON.
    Watch,
    /// Used by Vesper's tray: reports that its lock screen is showing, or why it can't confirm that.
    #[command(hide = true)]
    LockScreen { #[command(subcommand)] action: LockScreenAction },
    /// Used by Vesper's tray: reports the version of it that is running.
    #[command(hide = true)]
    TrayRunning { version: String },
    /// Enroll, list, or remove child Linux accounts.
    Kid { #[command(subcommand)] action: KidAction },
    /// Configure weekday/weekend limits and allowed time windows.
    Schedule { #[command(subcommand)] action: ScheduleAction },
    /// Grant extra screen time or temporary downtime bypass.
    Grant {
        username: String,
        minutes: u32,
        #[arg(long, value_enum, default_value_t = CliGrantKind::ScreenTime)]
        kind: CliGrantKind,
        #[arg(long)]
        target: Option<String>,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Manually lock a child's account immediately.
    Lock { username: String, #[arg(long)] minutes: Option<u32> },
    /// Clear a manual lock on a child's account.
    Unlock { username: String },
    /// Pause all managed children at once (e.g. Dinner or Family Time).
    Pause { #[arg(long)] minutes: Option<u32>, #[arg(long)] reason: Option<String> },
    /// Resume (unlock) all manually paused children at once.
    Resume,
    /// Start or end Homework / Focus Mode for a child (blocks games & chat while keeping schoolwork open).
    Focus {
        username: String,
        minutes: Option<u32>,
        #[arg(long)] off: bool,
        #[arg(long)] pause_budget: bool,
        #[arg(long)] reason: Option<String>,
    },
    /// Configure recurring scheduled Focus windows (e.g. automatic weekday Homework Focus).
    FocusWindow { #[command(subcommand)] action: FocusWindowCliAction },
    /// Award or redeem earned Time Bank minutes (chores/allowance credits).
    Bank { #[command(subcommand)] action: BankCliAction },
    /// Toggle "No School Today" (uses weekend schedule for today only) for one child or all children.
    Holiday { username: Option<String>, #[arg(long)] off: bool },
    /// Export or import a portable, secret-free JSON backup of household rules and settings.
    Backup { #[command(subcommand)] action: BackupCliAction },
    /// Export or restore an encrypted full Hub migration archive (DB, secrets, sync token, history).
    Hub { #[command(subcommand)] action: HubCliAction },
    /// Manage revocable per-device Guardian API tokens for remote parent desktops and CLIs.
    Token { #[command(subcommand)] action: TokenCliAction },
    /// Connect this parent desktop/CLI to a remote Vesper Hub (used by vesperctl, vesper-console, and Omarchy bar).
    Login {
        /// Hub address (e.g. https://vesper.your-tailnet.ts.net:8443 or http://192.168.1.50:8480). Found automatically when omitted.
        hub_url: Option<String>,
        /// Use Tailscale Serve SSO without storing a Guardian API token.
        #[arg(long)]
        tailscale: bool,
        /// Read a Guardian API token from a file (mode 0600) instead of asking a parent to allow this computer.
        #[arg(long)]
        token_file: Option<PathBuf>,
    },
    /// Disconnect this parent desktop/CLI from a remote Hub and revert to local vesperd.
    Logout,
    /// Print the resolved Guardian Console URL (honors remote Hub login and mints LAN launch tickets).
    ConsoleUrl {
        #[arg(long)]
        route: Option<String>,
    },
    /// List, submit, approve, or deny "Ask for more time" requests.
    Requests { #[command(subcommand)] action: RequestAction },
    /// Manage or verify the Parent PIN (read from stdin, never argv).
    Pin { #[command(subcommand)] action: PinAction },
    /// Show multi-day screen time report for a child.
    Report { username: String, #[arg(long, default_value_t = 7)] days: u32 },
    /// Show recent audit log entries.
    Audit { #[arg(long, default_value_t = 30)] limit: u32 },
    /// Configure per-app, Flatpak, Steam, or category block/limit rules.
    App { #[command(subcommand)] action: AppCliAction },
    /// Configure per-UID DNS filtering and managed browser policies.
    Web { #[command(subcommand)] action: WebCliAction },
    /// Show multi-machine Tailnet sync role and connected spoke devices.
    Sync { #[command(subcommand)] action: SyncCliAction },
    /// Configure or inspect Tailscale Serve for the Parent PWA.
    Tailscale { #[command(subcommand)] action: TailscaleAction },
    /// Inspect guided setup readiness or run 1-click Tailscale setup via vesperd.
    Setup { #[command(subcommand)] action: SetupCliAction },
    /// Configure or launch Omarchy Gliff parent screen assist.
    Remote { #[command(subcommand)] action: RemoteCliAction },
    /// Share Omarchy local AI models with household accounts (zero-SSH Tailnet provisioning for pi & omp).
    Ai { #[command(subcommand)] action: AiCliAction },
    /// Run system/Omarchy updates, install/remove apps, or reboot this or synced kids' machines.
    Maint { #[command(subcommand)] action: MaintCliAction },
    /// Run health, isolation, and Tailscale readiness checks.
    Doctor,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliLocalAiHarness { Auto, Pi, Omp }
impl From<CliLocalAiHarness> for LocalAiHarness {
    fn from(v: CliLocalAiHarness) -> Self {
        match v {
            CliLocalAiHarness::Auto => Self::Auto,
            CliLocalAiHarness::Pi => Self::Pi,
            CliLocalAiHarness::Omp => Self::Omp,
        }
    }
}

#[derive(Debug, Subcommand)]
enum AiCliAction {
    /// Show household Local AI sharing status and per-child access.
    Status,
    /// Export this parent machine's shared Omarchy local models to Vesper.
    Publish {
        #[arg(long)]
        quiet: bool,
        /// Only republish if this machine matches the Hub's currently published Local AI host.
        #[arg(long)]
        if_published_host: bool,
    },
    /// Share this computer's model when a child has Local AI on (the parent tray runs this).
    Host {
        /// First let this user change Tailscale Serve, which asks for an administrator password.
        #[arg(long)]
        allow_sharing: bool,
    },
    /// Stop sharing with the household and turn Local AI off for every child.
    Clear,
    /// Allow a child to use the household's shared local AI models.
    Enable {
        username: String,
        /// Optional comma-separated recipe IDs (default: all shared text models).
        #[arg(long, value_delimiter = ',')]
        recipes: Vec<String>,
        #[arg(long, value_enum, default_value_t = CliLocalAiHarness::Auto)]
        harness: CliLocalAiHarness,
        /// Allow `omp` to launch with `--auto-approve` (off by default).
        #[arg(long)]
        omp_auto_approve: bool,
    },
    /// Revoke a child's household Local AI sharing access.
    Disable { username: String },
    /// Sync this user's ~/.config/omarchy/agent-local/remotes and pi/omp configs from vesperd.
    Apply {
        #[arg(long)]
        quiet: bool,
    },
    /// Open an authorized shared model in pi or omp.
    Launch {
        /// Target in '<host>/<recipe>' format.
        target: String,
        #[arg(long, value_enum, default_value_t = CliLocalAiHarness::Auto)]
        harness: CliLocalAiHarness,
    },
    /// Detect which lightweight AI harnesses (pi, omp) are installed for the current user.
    Harnesses,
}

#[derive(Debug, Subcommand)]
enum RemoteCliAction {
    Status,
    Key { #[command(subcommand)] action: RemoteKeyAction },
    Enable { username: String },
    Disable { username: String },
    /// See and control a child's screen. Needs Gliff on this computer.
    View {
        target: String,
        #[arg(long)] host: Option<String>,
        #[arg(long)] video: Option<String>,
        /// Share this computer's clipboard with the child's, for this view only.
        #[arg(long)] clipboard: bool,
        /// Ask in a notification first, and whether to share the clipboard. For links, which any web page can open.
        #[arg(long, hide = true, conflicts_with_all = ["host", "video", "clipboard"])] ask: bool,
    },
    #[command(hide = true)]
    SessionStart { #[arg(long)] guardian: String, #[arg(long)] peer: Option<String> },
    #[command(hide = true)]
    SessionEnd { #[arg(long)] guardian: String, #[arg(long)] peer: Option<String> },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliPackageSource { System, Flatpak }
impl From<CliPackageSource> for PackageSource {
    fn from(v: CliPackageSource) -> Self {
        match v { CliPackageSource::System => Self::System, CliPackageSource::Flatpak => Self::Flatpak }
    }
}

#[derive(Debug, Subcommand)]
enum FocusWindowCliAction {
    List { username: String },
    Add {
        username: String,
        label: String,
        window: String,
        #[arg(long, default_value = "weekdays")] days: String,
        #[arg(long)] burn_budget: bool,
    },
    Remove { window_id: String },
}

#[derive(Debug, Subcommand)]
enum BankCliAction {
    Add { username: String, #[arg(allow_hyphen_values = true)] minutes: i32, #[arg(long)] reason: Option<String> },
    Redeem { minutes: u32, #[arg(long)] user: Option<String> },
}

#[derive(Debug, Subcommand)]
enum MaintCliAction {
    Status,
    Check { #[arg(long)] device: Option<String> },
    /// Run a full system update on one machine.
    Update { #[arg(long)] device: Option<String> },
    /// Update only Vesper on every online machine that is behind.
    UpdateAll { #[arg(long)] all: bool },
    CheckRelease,
    AutoUpdate {
        #[arg(long, conflicts_with = "disable")]
        enable: bool,
        #[arg(long, conflicts_with = "enable")]
        disable: bool,
        #[arg(long)]
        allow_active: bool,
        #[arg(long)]
        hub_only: bool,
    },
    Install { package: String, #[arg(long, value_enum, default_value_t = CliPackageSource::System)] source: CliPackageSource, #[arg(long)] device: Option<String> },
    Remove { package: String, #[arg(long, value_enum, default_value_t = CliPackageSource::System)] source: CliPackageSource, #[arg(long)] device: Option<String> },
    Reboot { #[arg(long)] device: Option<String> },
    /// Run Vesper's read-only health check on one machine. Read the result with `maint log <job-id>`.
    HealthCheck { #[arg(long)] device: Option<String> },
    /// Send an update now that waits because a blocked child is signed in. They may be logged out.
    SendNow { job_id: String },
    Log { job_id: String },
}

#[derive(Debug, Subcommand)]
enum RemoteKeyAction {
    Add { label: String, key: Option<String> },
    Remove { key_id: String },
}

#[derive(Debug, Subcommand)]
enum SetupCliAction {
    Status,
    /// Ask what this new computer is for, when your home already has a Hub.
    Start,
    /// Sign this parent's computer in to your Hub.
    Parent { hub_url: Option<String> },
    Tailscale { #[arg(long, default_value_t = 8443)] https_port: u16, #[arg(long)] disable: bool },
    ClaimOwner {
        #[arg(long)] display_name: Option<String>,
        #[arg(long)] tailscale_login: Option<String>,
        #[arg(long)] enable_tailscale: bool,
        #[arg(long, default_value_t = 8443)] https_port: u16,
    },
    /// Set up this computer as the Hub: choose a Parent PIN, then get the address to open on a phone.
    Hub {
        /// Tailscale login of the parent. Only needed when this computer isn't signed in as that parent.
        #[arg(long)] owner: Option<String>,
        /// Never fall back to home Wi-Fi when Tailscale isn't ready.
        #[arg(long)] tailscale: bool,
        #[arg(long, default_value_t = 8443)] https_port: u16,
    },
    WebTicket,
    Lan { #[arg(long, conflicts_with = "disable")] enable: bool, #[arg(long, conflicts_with = "enable")] disable: bool, #[arg(long)] port: Option<u16> },
    PairSpoke { #[arg(long, default_value = "kids-pc")] name: String, #[arg(long = "kid")] kids: Vec<String>, #[arg(long)] lan: bool },
    Guardian { #[command(subcommand)] action: GuardianCliAction },
    Pam {
        #[arg(long, conflicts_with = "disable")] enable: bool,
        #[arg(long, conflicts_with = "enable")] disable: bool,
        /// Used by Vesper itself: does not change what an earlier --enable or --disable decided.
        #[arg(long, hide = true)] for_switch: bool,
    },
    PairCode { #[arg(long)] refresh: bool },
    PairAccept,
    PairReject,
    Join { hub_url: String },
    SetHub { hub_url: String },
    Unpair { #[arg(long)] keep_children: bool },
}

#[derive(Debug, Subcommand)]
enum GuardianCliAction { Add { login: String }, Remove { login: String } }

#[derive(Debug, Subcommand)]
enum BackupCliAction { Export { #[arg(long)] output: Option<PathBuf> }, Import { file: PathBuf } }

#[derive(Debug, Subcommand)]
enum HubCliAction {
    /// Export a passphrase-encrypted full Hub SQLite migration archive (safe while vesperd is live).
    Export {
        output: PathBuf,
        #[arg(long)]
        passphrase_file: Option<PathBuf>,
    },
    /// Decrypt and restore a full Hub migration archive into this Hub (preserves PIN, sync token, kids, history).
    Import {
        file: PathBuf,
        #[arg(long)]
        passphrase_file: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
enum TokenCliAction {
    /// Create a revocable Guardian API token for a parent desktop or CLI.
    Create { label: String },
    /// List active Guardian API tokens.
    List,
    /// Revoke a Guardian API token by ID.
    Revoke { token_id: String },
}

#[derive(Debug, Subcommand)]
enum WebCliAction {
    Show { username: String },
    Set {
        username: String,
        #[arg(long)] dns: Option<String>,
        #[arg(long)] dns_hostname: Option<String>,
        #[arg(long)] disable: bool,
        #[arg(long)] allow_doh_dot: bool,
        #[arg(long)] browser_policies: bool,
        #[arg(long)] no_safe_search: bool,
        #[arg(long)] allow_incognito: bool,
        #[arg(long)] disable_devtools: bool,
        #[arg(long = "block")] blocked_domains: Vec<String>,
        #[arg(long = "allow")] allowed_domains: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
enum SyncCliAction {
    Status,
    Unclaimed,
    Approve {
        device_id: String,
        code: String,
        #[arg(long)] name: Option<String>,
        #[arg(long = "kid")] kids: Vec<String>,
        #[arg(long)] lan: bool,
    },
    Remove { device_id: String },
    RotateToken,
    /// Advertise a new Hub URL so paired Spokes verify connectivity and cut over automatically.
    MigrateSpokes {
        #[arg(required_unless_present = "clear")]
        new_hub_url: Option<String>,
        #[arg(long, conflicts_with = "new_hub_url")]
        clear: bool,
    },
}

#[derive(Debug, Subcommand)]
enum TailscaleAction {
    Setup { #[arg(long, default_value_t = 8443)] https_port: u16, #[arg(long, default_value = DEFAULT_WEB_SOCKET)] web_socket: PathBuf, #[arg(long)] dry_run: bool },
    Status,
}

#[derive(Debug, Subcommand)]
enum AppCliAction {
    Block { username: String, target: String, #[arg(long)] label: Option<String> },
    Limit {
        username: String, target: String, minutes: u32,
        #[arg(long)] label: Option<String>,
        #[arg(long)] window: Option<String>,
        #[arg(long)] days: Option<String>,
    },
    Allow {
        username: String, target: String,
        #[arg(long)] label: Option<String>,
        #[arg(long)] window: Option<String>,
        #[arg(long)] days: Option<String>,
    },
    List { username: String },
    Remove { rule_id: String },
    Usage { username: String, #[arg(long, default_value_t = 7)] days: u32 },
    Discover,
}

#[derive(Debug, Subcommand)]
enum KidAction {
    Add { username: String, #[arg(long)] display_name: Option<String>, #[arg(long)] uid: Option<u32> },
    Remove { username: String },
    List,
}

#[derive(Debug, Subcommand)]
enum ScheduleAction {
    Show { username: String },
    Set {
        username: String,
        /// Weekday daily limit in minutes, or "unlimited" / "none" for no daily cap.
        #[arg(long, value_parser = parse_limit_mins)]
        weekday: Option<LimitMins>,
        /// Weekend daily limit in minutes, or "unlimited" / "none" for no daily cap.
        #[arg(long, value_parser = parse_limit_mins)]
        weekend: Option<LimitMins>,
        #[arg(long = "window")] weekday_windows: Vec<String>,
        #[arg(long = "weekend-window")] weekend_windows: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliGrantKind { ScreenTime, DowntimeBypass, AppTime, AppUnlock }
impl From<CliGrantKind> for GrantKind {
    fn from(v: CliGrantKind) -> Self {
        match v { CliGrantKind::ScreenTime => Self::ScreenTime, CliGrantKind::DowntimeBypass => Self::DowntimeBypass, CliGrantKind::AppTime => Self::AppTime, CliGrantKind::AppUnlock => Self::AppUnlock }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliLockScreenProblem { Away, NotDrawn, NoKeyboard, NoPointer, NoAnswer }
impl From<CliLockScreenProblem> for LockScreenProblem {
    fn from(v: CliLockScreenProblem) -> Self {
        match v { CliLockScreenProblem::Away => Self::Away, CliLockScreenProblem::NotDrawn => Self::NotDrawn, CliLockScreenProblem::NoKeyboard => Self::NoKeyboard, CliLockScreenProblem::NoPointer => Self::NoPointer, CliLockScreenProblem::NoAnswer => Self::NoAnswer }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliRequestKind { MoreTime, DowntimeBypass, UnlockApp }
impl From<CliRequestKind> for RequestKind {
    fn from(v: CliRequestKind) -> Self {
        match v { CliRequestKind::MoreTime => Self::MoreTime, CliRequestKind::DowntimeBypass => Self::DowntimeBypass, CliRequestKind::UnlockApp => Self::UnlockApp }
    }
}

#[derive(Debug, Subcommand)]
enum RequestAction {
    List { #[arg(long)] all: bool },
    Submit {
        minutes: u32,
        #[arg(long, value_enum, default_value_t = CliRequestKind::MoreTime)] kind: CliRequestKind,
        #[arg(long)] target: Option<String>,
        #[arg(long)] note: Option<String>,
    },
    Approve { request_id: String, #[arg(long)] minutes: Option<u32> },
    Deny { request_id: String },
}

#[derive(Debug, Subcommand)]
enum PinAction {
    Set,
    /// Lets vesperd read the PIN while the tray's PIN box is open.
    #[command(hide = true)]
    Enter {
        #[arg(long, default_value_t = 30)]
        minutes: u32,
        #[arg(long)]
        target: Option<String>,
    },
    Unlock {
        #[arg(long, default_value_t = 30)]
        minutes: u32,
        #[arg(long)]
        user: Option<String>,
        #[arg(long)]
        target: Option<String>,
    },
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    if let Err(msg) = run(cli).await {
        eprintln!("vesperctl: {msg}");
        std::process::exit(1);
    }
}

fn is_strictly_local_command(cmd: &Commands) -> bool {
    matches!(
        cmd,
        Commands::Setup {
            action: SetupCliAction::Pam { .. }
                | SetupCliAction::Start
                | SetupCliAction::Parent { .. }
                | SetupCliAction::Hub { .. }
                | SetupCliAction::PairCode { .. }
                | SetupCliAction::PairAccept
                | SetupCliAction::PairReject
                | SetupCliAction::Join { .. }
                | SetupCliAction::SetHub { .. }
                | SetupCliAction::Unpair { .. }
        } | Commands::Pin {
            action: PinAction::Enter { .. }
        } | Commands::Remote {
            action: RemoteCliAction::SessionStart { .. } | RemoteCliAction::SessionEnd { .. }
        } | Commands::Ai {
            action: AiCliAction::Apply { .. } | AiCliAction::Launch { .. }
        }
    )
}

fn client_config_path() -> Result<PathBuf, String> {
    if let Ok(explicit) = std::env::var("VESPER_CLIENT_CONFIG")
        && !explicit.trim().is_empty()
    {
        return Ok(PathBuf::from(explicit.trim()));
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.trim().is_empty()
    {
        return Ok(PathBuf::from(xdg.trim()).join("vesper/client.json"));
    }
    let home = std::env::var("HOME")
        .map_err(|_| "cannot determine HOME directory for client config".to_string())?;
    Ok(PathBuf::from(home).join(".config/vesper/client.json"))
}

fn load_client_config_from(path: &Path) -> Option<ClientConfig> {
    let raw = std::fs::read_to_string(path).ok()?;
    let cfg: ClientConfig = serde_json::from_str(&raw).ok()?;
    let clean = cfg.hub_url.trim().trim_end_matches('/').to_string();
    if !(clean.starts_with("https://") || clean.starts_with("http://")) {
        return None;
    }
    Some(ClientConfig {
        hub_url: clean,
        token: cfg.token.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()),
        hub_key: cfg.hub_key,
    })
}

fn load_client_config() -> Option<ClientConfig> {
    let path = client_config_path().ok()?;
    load_client_config_from(&path)
}

/// Replaces a file in one step. Only this user can read it, also while it is being written.
fn write_private_file_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("vesper");
        let tmp = path.with_file_name(format!(
            ".{file_name}.tmp.{}.{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let mut f = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
        if let Err(e) = f.write_all(bytes) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("failed to write {}: {e}", tmp.display()));
        }
        if let Err(e) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("failed to save {}: {e}", path.display()));
        }
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, bytes).map_err(|e| format!("failed to write {}: {e}", path.display()))?;
    }
    Ok(())
}

fn save_client_config_to(path: &Path, cfg: &ClientConfig) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    let raw = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())? + "\n";
    write_private_file_atomic(path, raw.as_bytes())
}

fn save_client_config(cfg: &ClientConfig) -> Result<PathBuf, String> {
    let path = client_config_path()?;
    save_client_config_to(&path, cfg)?;
    Ok(path)
}

fn resolve_transport_with(
    cli: &Cli,
    saved: Option<ClientConfig>,
    env_hub: Option<String>,
    env_token: Option<String>,
) -> Transport {
    let default_sock = PathBuf::from(DEFAULT_CTL_SOCKET);
    if cli.local {
        return Transport::Local(cli.socket.clone().unwrap_or(default_sock));
    }
    if let Some(ref sock) = cli.socket {
        return Transport::Local(sock.clone());
    }
    // Only this computer's vesperd can use the tray's report, whatever Hub the account points at.
    if matches!(cli.command, Commands::LockScreen { .. } | Commands::TrayRunning { .. }) {
        return Transport::Local(default_sock);
    }

    if let Some(hub_url) = cli.hub.as_deref().map(|s| s.trim().trim_end_matches('/').to_string()).filter(|s| !s.is_empty()).or(env_hub) {
        let saved = saved.filter(|c| c.hub_url == hub_url);
        let hub_key = saved.as_ref().and_then(|c| c.hub_key.clone());
        let token = cli.token.clone().or(env_token).or_else(|| saved.and_then(|c| c.token));
        return Transport::Remote { hub_url, token, hub_key };
    }

    if is_strictly_local_command(&cli.command) {
        return Transport::Local(default_sock);
    }

    if let Some(cfg) = saved {
        let token = cli.token.clone().or(env_token).or(cfg.token);
        return Transport::Remote {
            hub_url: cfg.hub_url,
            token,
            hub_key: cfg.hub_key,
        };
    }

    Transport::Local(default_sock)
}

fn resolve_transport(cli: &Cli) -> Transport {
    let env_hub = std::env::var("VESPER_HUB_URL")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty());
    let env_token = std::env::var("VESPER_GUARDIAN_TOKEN")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    resolve_transport_with(cli, load_client_config(), env_hub, env_token)
}

async fn run(cli: Cli) -> Result<(), String> {
    let transport = resolve_transport(&cli);
    match cli.command {
        Commands::Login { hub_url, tailscale, token_file } => {
            return run_login(hub_url.as_deref(), tailscale, token_file.as_deref(), cli.token.as_deref(), cli.json).await;
        }
        Commands::Logout => return run_logout(cli.json),
        Commands::ConsoleUrl { route } => {
            return run_console_url(&transport, route.as_deref(), cli.json).await;
        }
        Commands::Hub { action } => return run_hub_migration(&transport, action, cli.json).await,
        Commands::Doctor => return run_doctor(&transport, cli.json).await,
        Commands::Tailscale { action } => return run_tailscale(action, cli.json),
        Commands::Watch => return run_watch(&transport).await,
        Commands::Pin { action: PinAction::Enter { minutes, target } } => return run_pin_box(&transport, minutes, target).await,
        Commands::Remote { action: RemoteCliAction::View { target, host, video, clipboard, ask } } => {
            return run_remote_view(&transport, &target, host.as_deref(), video.as_deref(), clipboard, ask).await;
        }
        Commands::Setup { action: SetupCliAction::Pam { enable, disable, for_switch } } => {
            if !enable && !disable { return Err("specify either --enable or --disable".to_string()); }
            return run_setup_pam(enable, for_switch, cli.json);
        }
        Commands::Setup { action: SetupCliAction::ClaimOwner { .. } } if matches!(&transport, Transport::Local(socket) if !first_run::wants_hub(socket).await?) => return Ok(()),
        Commands::Setup { action: action @ (SetupCliAction::Start | SetupCliAction::Parent { .. }) } => {
            let Transport::Local(socket) = &transport else { return Err("run this on the new computer itself, without --hub".to_string()) };
            if let SetupCliAction::Parent { hub_url } = action {
                return first_run::parent(socket, hub_url.as_deref()).await;
            }
            // The installers give their usual advice after exit code 3.
            if !first_run::start(socket).await? {
                std::process::exit(3);
            }
            return Ok(());
        }
        Commands::Setup { action: SetupCliAction::Hub { owner, tailscale, https_port } } => {
            let Transport::Local(socket) = &transport else { return Err("run this on the Hub itself, without --hub".to_string()) };
            return hub_setup::run(socket, owner, tailscale, https_port).await;
        }
        Commands::Ai { action: AiCliAction::Publish { quiet, if_published_host } } => {
            return run_ai_publish(&transport, quiet, if_published_host, cli.json).await;
        }
        Commands::Ai { action: AiCliAction::Host { allow_sharing } } => {
            if allow_sharing {
                local_ai::allow_sharing()?;
            }
            return run_ai_host(&transport, cli.json).await;
        }
        Commands::Ai { action: AiCliAction::Apply { quiet } } => {
            return run_ai_apply(&transport, quiet, cli.json).await;
        }
        Commands::Ai { action: AiCliAction::Launch { target, harness } } => {
            return run_ai_launch(&transport, &target, harness.into(), cli.json).await;
        }
        Commands::Ai { action: AiCliAction::Harnesses } => {
            return run_ai_harnesses(cli.json);
        }
        _ => {}
    }

    let mut pair_spoke_opts: Option<(String, Vec<String>, bool)> = None;
    let mut backup_export_output: Option<PathBuf> = None;

    let add_app = |username: String, target: String, label: Option<String>, action: AppAction, daily_limit_mins: Option<u32>, window: Option<String>, days: Option<String>| -> Result<Request, String> {
        let (match_type, match_value, def_label) = parse_app_target(&target);
        let allowed_window = window.as_deref().map(TimeWindow::parse).transpose()?;
        let allowed_day_mask = days.as_deref().map(parse_day_mask).transpose()?;
        Ok(Request::AddAppRule { username, label: label.unwrap_or(def_label), match_type, match_value, action, daily_limit_mins, allowed_day_mask, allowed_window })
    };

    let mut req = match cli.command {
        Commands::Ping => Request::Ping,
        Commands::Status { user } => Request::GetStatus { username: user },
        Commands::Kid { action } => match action {
            KidAction::Add { username, display_name, uid } => Request::AddChild { username, uid, display_name },
            KidAction::Remove { username } => Request::RemoveChild { username },
            KidAction::List => Request::ListChildren,
        },
        Commands::Schedule { action } => match action {
            ScheduleAction::Show { username } => Request::GetSchedule { username },
            ScheduleAction::Set { username, weekday, weekend, weekday_windows, weekend_windows } => {
                let wd_wins = parse_windows(&weekday_windows)?;
                let we_wins = if weekend_windows.is_empty() { wd_wins.clone() } else { parse_windows(&weekend_windows)? };
                let wd_limit = weekday.flatten();
                let we_limit = match weekend {
                    Some(explicit) => explicit,
                    None => wd_limit,
                };
                Request::SetSchedule {
                    username,
                    schedules: vec![
                        DaySchedule { day_mask: WEEKDAY_MASK, daily_limit_mins: wd_limit, allowed_windows: wd_wins },
                        DaySchedule { day_mask: WEEKEND_MASK, daily_limit_mins: we_limit, allowed_windows: we_wins },
                    ],
                }
            }
        },
        Commands::Grant { username, minutes, kind, target, reason } => Request::GrantTime { username, kind: kind.into(), minutes, target, reason },
        Commands::Lock { username, minutes } => Request::LockChild { username, minutes },
        Commands::Unlock { username } => Request::UnlockChild { username },
        Commands::Pause { minutes, reason } => Request::LockAllChildren { minutes, reason },
        Commands::Resume => Request::UnlockAllChildren,
        Commands::Focus { username, minutes, off, pause_budget, reason } => {
            if !off && minutes.is_none() {
                return Err("specify focus duration in minutes (e.g. `vesperctl focus alex 45`) or `--off`".to_string());
            }
            Request::SetFocusMode { username, minutes: (!off).then_some(minutes).flatten(), pause_budget, reason }
        }
        Commands::FocusWindow { action } => match action {
            FocusWindowCliAction::List { username } => Request::ListFocusWindows { username },
            FocusWindowCliAction::Add { username, label, window, days, burn_budget } => Request::AddFocusWindow {
                username, label, day_mask: parse_day_mask(&days)?, window: TimeWindow::parse(&window)?, pause_budget: !burn_budget,
            },
            FocusWindowCliAction::Remove { window_id } => Request::RemoveFocusWindow { window_id },
        },
        Commands::Bank { action } => match action {
            BankCliAction::Add { username, minutes, reason } => Request::AdjustTimeBank { username, delta_mins: minutes, reason },
            BankCliAction::Redeem { minutes, user } => Request::RedeemTimeBank { minutes, username: user },
        },
        Commands::Holiday { username, off } => Request::SetHolidayToday { username, enabled: !off },
        Commands::Backup { action } => match action {
            BackupCliAction::Export { output } => { backup_export_output = output; Request::ExportConfig }
            BackupCliAction::Import { file } => {
                let raw = std::fs::read_to_string(&file).map_err(|e| format!("failed to read {}: {e}", file.display()))?;
                let backup = serde_json::from_str(&raw).map_err(|e| format!("invalid Vesper backup JSON: {e}"))?;
                Request::ImportConfig { backup: Box::new(backup) }
            }
        },
        Commands::Requests { action } => match action {
            RequestAction::List { all } => Request::ListRequests { include_resolved: all },
            RequestAction::Submit { minutes, kind, target, note } => Request::SubmitRequest { kind: kind.into(), target, requested_mins: minutes, note },
            RequestAction::Approve { request_id, minutes } => Request::ResolveRequest { request_id, approve: true, override_mins: minutes },
            RequestAction::Deny { request_id } => Request::ResolveRequest { request_id, approve: false, override_mins: None },
        },
        Commands::Pin { action } => match action {
            PinAction::Set => Request::SetParentPin { pin: read_pin_from_stdin("Enter new Parent PIN, 6 or more digits: ")?, current_pin: None },
            PinAction::Enter { .. } => unreachable!(),
            PinAction::Unlock { minutes, user, target } => Request::VerifyPinUnlock { pin: read_pin_from_stdin("Enter Parent PIN: ")?, grant_mins: minutes, username: user, target },
        },
        Commands::Report { username, days } => Request::GetReport { username, days },
        Commands::Audit { limit } => Request::GetAudit { limit },
        Commands::App { action } => match action {
            AppCliAction::Block { username, target, label } => add_app(username, target, label, AppAction::Block, None, None, None)?,
            AppCliAction::Limit { username, target, minutes, label, window, days } => add_app(username, target, label, AppAction::Limit, Some(minutes), window, days)?,
            AppCliAction::Allow { username, target, label, window, days } => add_app(username, target, label, AppAction::Allow, None, window, days)?,
            AppCliAction::List { username } => Request::ListAppRules { username },
            AppCliAction::Remove { rule_id } => Request::RemoveAppRule { rule_id },
            AppCliAction::Usage { username, days } => Request::GetAppUsage { username, days },
            AppCliAction::Discover => Request::DiscoverApps,
        },
        Commands::Web { action } => match action {
            WebCliAction::Show { username } => Request::GetWebPolicy { username },
            WebCliAction::Set { username, dns, dns_hostname, disable, allow_doh_dot, browser_policies, no_safe_search, allow_incognito, disable_devtools, blocked_domains, allowed_domains } => {
                Request::SetWebPolicy {
                    username,
                    policy: WebFilterPolicy {
                        enabled: !disable, dns_server: dns, dns_hostname, block_doh_dot: !allow_doh_dot,
                        apply_browser_policies: browser_policies, force_safe_search: !no_safe_search,
                        disable_incognito: !allow_incognito, disable_devtools, blocked_domains, allowed_domains,
                    },
                }
            }
        },
        Commands::Token { action } => match action {
            TokenCliAction::Create { label } => Request::CreateGuardianToken { label },
            TokenCliAction::List => Request::ListGuardianTokens,
            TokenCliAction::Revoke { token_id } => Request::RevokeGuardianToken { token_id },
        },
        Commands::Sync { action } => match action {
            SyncCliAction::Status => Request::SyncStatus,
            SyncCliAction::Unclaimed => Request::ListUnclaimedDevices,
            SyncCliAction::Approve { device_id, code, name, kids, lan } => {
                Request::ApproveUnclaimedDevice { device_id, code, device_name: name, kids, prefer_lan: lan }
            }
            SyncCliAction::Remove { device_id } => Request::RemoveSyncDevice { device_id },
            SyncCliAction::RotateToken => Request::RotateSyncToken,
            SyncCliAction::MigrateSpokes { new_hub_url, clear } => {
                Request::SetSpokeRedirect {
                    new_hub_url: if clear { None } else { new_hub_url },
                }
            }
        },
        Commands::Setup { action } => match action {
            SetupCliAction::Status => Request::GetSetupStatus,
            SetupCliAction::Tailscale { https_port, disable } => Request::ConfigureTailscale { https_port, disable },
            SetupCliAction::ClaimOwner { display_name, tailscale_login, enable_tailscale, https_port } => {
                Request::ClaimOwner { display_name, tailscale_login, pin: None, enable_tailscale, https_port, current_pin: None }
            }
            SetupCliAction::WebTicket => Request::IssueWebTicket,
            SetupCliAction::Lan { enable, disable, port } => {
                if !enable && !disable { return Err("specify either --enable or --disable".to_string()); }
                Request::SetLanWeb { enabled: enable, port }
            }
            SetupCliAction::PairSpoke { name, kids, lan } => {
                let clean_name = validate_spoke_name(&name)?;
                let clean_kids: Result<Vec<_>, _> = kids.iter().map(|k| validate_spoke_kid(k)).collect();
                let clean_kids = clean_kids?;
                pair_spoke_opts = Some((clean_name.clone(), clean_kids.clone(), lan));
                Request::PrepareHubPairing { device_name: Some(clean_name), kids: clean_kids }
            }
            SetupCliAction::Guardian { action } => match action {
                GuardianCliAction::Add { login } => Request::AddCoGuardian { login },
                GuardianCliAction::Remove { login } => Request::RemoveCoGuardian { login },
            },
            SetupCliAction::PairCode { refresh } => Request::GetPairCode { refresh },
            SetupCliAction::PairAccept => Request::AcceptPairingChallenge,
            SetupCliAction::PairReject => Request::RejectPairingChallenge,
            SetupCliAction::Join { hub_url } => Request::JoinHubManual { hub_url },
            SetupCliAction::SetHub { hub_url } => Request::SetSpokeHubUrl { hub_url },
            SetupCliAction::Unpair { keep_children } => Request::UnpairSpoke { keep_children },
            SetupCliAction::Start | SetupCliAction::Parent { .. } | SetupCliAction::Pam { .. } | SetupCliAction::Hub { .. } => unreachable!(),
        },
        Commands::Remote { action } => match action {
            RemoteCliAction::Status => Request::GetRemoteStatus,
            RemoteCliAction::Key { action } => match action {
                RemoteKeyAction::Add { label, key } => Request::AddRemoteKey { label, public_key: resolve_ssh_key_input(key)? },
                RemoteKeyAction::Remove { key_id } => Request::RemoveRemoteKey { key_id },
            },
            RemoteCliAction::Enable { username } => Request::SetChildRemote { username, enabled: true },
            RemoteCliAction::Disable { username } => Request::SetChildRemote { username, enabled: false },
            RemoteCliAction::SessionStart { guardian, peer } => Request::RemoteSessionStart { guardian_name: guardian, peer },
            RemoteCliAction::SessionEnd { guardian, peer } => Request::RemoteSessionEnd { guardian_name: guardian, peer },
            RemoteCliAction::View { .. } => unreachable!(),
        },
        Commands::Ai { action } => match action {
            AiCliAction::Status => Request::GetLocalAiAdminStatus,
            AiCliAction::Clear => Request::ClearLocalAiHost,
            AiCliAction::Enable { username, recipes, harness, omp_auto_approve } => {
                Request::SetChildLocalAi {
                    username,
                    policy: ChildLocalAiPolicy {
                        enabled: true,
                        allowed_recipes: recipes.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
                        preferred_harness: harness.into(),
                        omp_auto_approve,
                    },
                }
            }
            AiCliAction::Disable { username } => Request::SetChildLocalAi {
                username,
                policy: ChildLocalAiPolicy::default(),
            },
            AiCliAction::Publish { .. }
            | AiCliAction::Host { .. }
            | AiCliAction::Apply { .. }
            | AiCliAction::Launch { .. }
            | AiCliAction::Harnesses => unreachable!(),
        },
        Commands::Maint { action } => match action {
            MaintCliAction::Status => Request::GetMaintStatus,
            MaintCliAction::Check { device } => Request::RunMaintJob { device_id: device, action: MaintAction::CheckUpdates, source: None, package_name: None },
            MaintCliAction::Update { device } => Request::RunMaintJob { device_id: device, action: MaintAction::SystemUpdate, source: None, package_name: None },
            MaintCliAction::UpdateAll { all } => Request::UpdateAllDevices { only_outdated: !all },
            MaintCliAction::CheckRelease => Request::CheckVesperRelease,
            MaintCliAction::AutoUpdate { enable, disable, allow_active, hub_only } => {
                if !enable && !disable {
                    return Err("pass --enable or --disable".to_string());
                }
                Request::SetAutoUpdate {
                    enabled: enable,
                    only_when_idle: !allow_active,
                    include_spokes: !hub_only,
                }
            }
            MaintCliAction::Install { package, source, device } => Request::RunMaintJob { device_id: device, action: MaintAction::InstallPackage, source: Some(source.into()), package_name: Some(package) },
            MaintCliAction::Remove { package, source, device } => Request::RunMaintJob { device_id: device, action: MaintAction::RemovePackage, source: Some(source.into()), package_name: Some(package) },
            MaintCliAction::Reboot { device } => Request::RunMaintJob { device_id: device, action: MaintAction::Reboot, source: None, package_name: None },
            MaintCliAction::HealthCheck { device } => Request::RunMaintJob { device_id: device, action: MaintAction::HealthCheck, source: None, package_name: None },
            MaintCliAction::SendNow { job_id } => Request::SendMaintJobNow { job_id },
            MaintCliAction::Log { job_id } => Request::GetMaintJobLog { job_id },
        },
        Commands::LockScreen { action: LockScreenAction::Shown } => Request::LockScreenShown,
        Commands::LockScreen { action: LockScreenAction::Waiting { reason } } => Request::LockScreenWaiting { reason: reason.into() },
        Commands::TrayRunning { version } => Request::TrayRunning { version },
        Commands::Doctor
        | Commands::Watch
        | Commands::Tailscale { .. }
        | Commands::Login { .. }
        | Commands::Logout
        | Commands::ConsoleUrl { .. }
        | Commands::Hub { .. } => unreachable!(),
    };

    let mut resp = send_request(&transport, &req).await?;
    // Without the current PIN, the Hub answers like this when it needs it.
    if let Request::SetParentPin { current_pin, .. } | Request::ClaimOwner { current_pin, .. } = &mut req
        && matches!(resp, Response::Error { code: ErrorCode::InvalidPin, .. })
    {
        *current_pin = Some(read_pin_from_stdin("Current Parent PIN: ")?);
        resp = send_request(&transport, &req).await?;
    }
    if matches!(req, Request::GetStatus { .. }) {
        enrich_status_response(&transport, &mut resp).await;
    }
    if cli.json {
        println!("{}", serde_json::to_string_pretty(&resp).map_err(|e| e.to_string())?);
        return match resp { Response::Ok { .. } => Ok(()), Response::Error { message, .. } => Err(message) };
    }

    match resp {
        Response::Ok { data } => {
            if let (Some(out_path), ResponseData::ConfigExport(backup)) = (backup_export_output.as_ref(), &data) {
                let raw = serde_json::to_string_pretty(backup).map_err(|e| e.to_string())?;
                std::fs::write(out_path, format!("{raw}\n")).map_err(|e| format!("failed to write {}: {e}", out_path.display()))?;
                println!("Exported Vesper config backup ({} children) to {}.", backup.children.len(), out_path.display());
            } else if let (Some((name, kids, prefer_lan)), ResponseData::HubPairing { hub_url, lan_hub_url, sync_token }) = (pair_spoke_opts.as_ref(), &data) {
                print_hub_pairing(hub_url.as_deref(), lan_hub_url.as_deref(), sync_token, name, kids, *prefer_lan);
            } else {
                print_human(&data);
            }
            Ok(())
        }
        Response::Error { code, message } => Err(format!("[{code:?}] {message}")),
    }
}

fn resolve_ssh_key_input(raw: Option<String>) -> Result<String, String> {
    let val = match raw {
        Some(v) if Path::new(v.trim()).is_file() => {
            std::fs::read_to_string(v.trim()).map_err(|e| format!("failed to read {}: {e}", v.trim()))?
        }
        Some(v) => v,
        None => {
            let mut buf = String::new();
            io::stdin().lock().read_line(&mut buf).map_err(|e| format!("failed to read SSH public key from stdin: {e}"))?;
            buf
        }
    };
    val.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#'))
        .map(ToOwned::to_owned)
        .ok_or_else(|| "no SSH public key provided".to_string())
}

async fn remote_access(transport: &Transport, child: &str) -> Result<(RemoteChildAccess, Vec<RemoteKey>), String> {
    let status = match send_request(transport, &Request::GetRemoteStatus).await? {
        Response::Ok { data: ResponseData::RemoteStatus(r) } => r,
        Response::Error { message, .. } => return Err(message),
        _ => return Err("unexpected reply from vesperd".to_string()),
    };
    let access = status.children.into_iter().find(|c| c.username == child).ok_or_else(|| format!("{child} isn't a child in Vesper"))?;
    Ok((access, status.keys))
}

/// This computer's own key for viewing screens, made the first time.
fn screen_key(dir: &Path) -> Result<String, String> {
    let key = dir.join("screen_key");
    if !key.is_file() {
        std::fs::create_dir_all(dir).map_err(|e| format!("failed to create {}: {e}", dir.display()))?;
        let made = Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-C", "vesper", "-f"]).arg(&key).status()
            .map_err(|e| format!("could not run ssh-keygen ({e}). Install OpenSSH."))?;
        if !made.success() { return Err("could not make a key for viewing screens".to_string()); }
    }
    let public = std::fs::read_to_string(dir.join("screen_key.pub")).map_err(|e| format!("could not read this computer's key: {e}"))?;
    Ok(public.split_whitespace().take(2).collect::<Vec<_>>().join(" "))
}

/// Asks the parent outside the browser. Returns whether to share the clipboard too.
fn ask_to_view(child: &str, device: &str) -> Result<bool, String> {
    // The names go in the title, which unlike the text can't hold markup.
    // No time limit: Omarchy keeps the card after its sender gives up, with buttons that do nothing.
    let answer = Command::new("notify-send").args(["-a", "Vesper", "-u", "critical", "-A", "view=View", "-A", "clipboard=View and Share Clipboard", "--"])
        .arg(format!("View {child}'s screen on {device}?"))
        .arg("Programs there can read a clipboard you share.")
        .output().map_err(|e| format!("could not run notify-send to ask you first ({e})"))?;
    match String::from_utf8_lossy(&answer.stdout).trim() {
        "view" => Ok(false),
        "clipboard" => Ok(true),
        _ => Err(format!("{child}'s screen was not opened.")),
    }
}

/// Gives the Hub this computer's key if it lacks it, and waits until `device`, which the child is using, has it too.
async fn prepare_view(transport: &Transport, child: &str, device: &str, dir: &Path, on_wait: impl Fn()) -> Result<(String, String), String> {
    let public = screen_key(dir)?;
    let (_, keys) = remote_access(transport, child).await?;
    if !keys.iter().any(|k| k.public_key == public) {
        let user = std::env::var("USER").unwrap_or_default();
        let mut label: String = user.chars().filter(char::is_ascii_alphanumeric).take(48).collect();
        if let Some(first) = label.get_mut(..1) { first.make_ascii_uppercase(); }
        let label = if label.is_empty() { "Parent".to_string() } else { label };
        if let Response::Error { message, .. } = send_request(transport, &Request::AddRemoteKey { label, public_key: public }).await? {
            return Err(message);
        }
    }
    for tried in 0..45 {
        let (access, _) = remote_access(transport, child).await?;
        let pc = access.viewable()?;
        if pc.device_name != device { return Err(format!("{child} has moved to {}. Try again to see it.", pc.device_name)); }
        match (&pc.host, &pc.host_key) {
            (Some(host), Some(key)) if !pc.getting_ready => return Ok((host.clone(), key.clone())),
            _ if tried == 0 => on_wait(),
            _ => {}
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
    Err(format!("{child}'s computer didn't get ready in time. Check that it is on and connected, then try again."))
}

/// Gliff starts `ssh` by name and has no options for it. This folder comes first in its PATH, with an `ssh` that
/// accepts only the key the Hub vouches for. The parent's own SSH settings stay out of it.
fn write_view_ssh(dir: &Path, child: &str, host: &str, host_key: &str) -> Result<(PathBuf, String), String> {
    let plain = |s: &str| !s.is_empty() && !s.starts_with('-') && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
    let one_key = host_key.split(' ').count() == 2 && !host_key.contains(char::is_control);
    if !plain(child) || !plain(host) || !one_key || dir.display().to_string().contains(['"', '\n']) {
        return Err(format!("can't connect to {child} at {host}"));
    }
    let (view, name) = (dir.join("views").join(child), format!("vesper-{child}"));
    write_private_file_atomic(&view.join("known_hosts"), format!("{name} {host_key}\n").as_bytes())?;
    write_private_file_atomic(&view.join("config"), format!(
        "Host {name}\n  HostName {host}\n  Port {REMOTE_SSH_PORT}\n  User {child}\n  AddressFamily inet\n  ConnectTimeout 15\n\
         \x20 IdentityFile \"{key}\"\n  IdentitiesOnly yes\n  IdentityAgent none\n  BatchMode yes\n  ForwardAgent no\n\
         \x20 HostKeyAlias {name}\n  UserKnownHostsFile \"{hosts}\"\n  GlobalKnownHostsFile /dev/null\n  StrictHostKeyChecking yes\n  UpdateHostKeys no\n",
        key = dir.join("screen_key").display(), hosts = view.join("known_hosts").display()).as_bytes())?;
    let ssh = view.join("ssh");
    write_private_file_atomic(&ssh, b"#!/bin/sh\nhere=$(dirname \"$0\")\nPATH=${PATH#*:}\nexport PATH\nexec ssh -F \"$here/config\" \"$@\"\n")?;
    std::fs::set_permissions(&ssh, std::os::unix::fs::PermissionsExt::from_mode(0o700)).map_err(|e| e.to_string())?;
    Ok((view, name))
}

async fn run_remote_view(transport: &Transport, target: &str, host: Option<&str>, video: Option<&str>, mut clipboard: bool, ask: bool) -> Result<(), String> {
    let mut path = std::env::var("PATH").unwrap_or_default();
    let ssh_target = if target.contains('@') && !ask {
        target.trim().to_string()
    } else if let Some(h) = host.filter(|h| !h.trim().is_empty()) {
        format!("{}@{}", target.trim(), h.trim())
    } else {
        let child = target.trim();
        let (access, keys) = remote_access(transport, child).await?;
        if !access.enabled {
            return Err(format!("Remote Screen Assist is off for {child}. Turn it on with `vesperctl remote enable {child}`."));
        }
        let host = if access.computers.is_some() {
            let pc = access.viewable()?;
            if ask { clipboard = ask_to_view(&access.display_name, &pc.device_name)?; }
            if pc.getting_ready || pc.host_key.is_some() {
                let dir = client_config_path()?.with_file_name("screen");
                let (host, key) = prepare_view(transport, child, &pc.device_name, &dir, || {
                    let (news, more) = (format!("Getting {} ready", pc.device_name), "The first time can take a minute.");
                    eprintln!("{news}. {more}");
                    // After a link there is no terminal to read it in.
                    if ask { let _ = Command::new("notify-send").args(["-a", "Vesper", "--", &news, more]).spawn(); }
                }).await?;
                let (view, name) = write_view_ssh(&dir, child, &host, &key)?;
                path = format!("{}:{path}", view.display());
                Some(name)
            } else if keys.is_empty() {
                return Err(format!("{} runs an older Vesper. Update it, then try again.", pc.device_name));
            } else {
                pc.host.clone()
            }
        } else if ask {
            return Err("Your Hub runs an older Vesper. Update it, then try again.".to_string());
        } else {
            // A Hub from before it listed computers still says where the child is.
            match send_request(transport, &Request::GetStatus { username: Some(child.to_string()) }).await? {
                Response::Ok { data: ResponseData::Status { children, .. } } => children.first().and_then(|s| s.active_ssh_host.clone()),
                _ => None,
            }
        };
        match host {
            Some(h) if h == format!("vesper-{child}") => h,
            Some(h) => format!("{child}@{h}"),
            None => return Err(format!("{child} isn't using a computer now. To name one yourself, pass `--host <hostname>`.")),
        }
    };
    let mut cmd = Command::new("gliff");
    cmd.env("PATH", path);
    // A child's computer could read passwords from it.
    if !clipboard { cmd.arg("--no-clipboard"); }
    if let Some(v) = video.filter(|v| !v.trim().is_empty()) { cmd.args(["--video", v.trim()]); }
    let status = cmd.arg(&ssh_target).status().map_err(|e| format!("failed to launch `gliff` ({e}). Install gliff (included with Omarchy, or https://github.com/omacom/gliff)."))?;
    if status.success() { Ok(()) } else { Err(format!("gliff exited with status {status}")) }
}

fn parse_app_target(target: &str) -> (AppMatchType, String, String) {
    if let Some(r) = target.strip_prefix("steam:") {
        (AppMatchType::SteamAppId, r.trim().to_string(), format!("Steam ({})", r.trim()))
    } else if let Some(r) = target.strip_prefix("flatpak:") {
        let t = r.trim();
        (AppMatchType::Flatpak, t.to_string(), t.rsplit('.').next().unwrap_or(t).to_string())
    } else if let Some(r) = target.strip_prefix("desktop:") {
        let c = r.trim().trim_end_matches(".desktop");
        (AppMatchType::DesktopId, c.to_string(), c.to_string())
    } else if let Some(r) = target.strip_prefix("android:") {
        let t = r.trim();
        (AppMatchType::AndroidPackage, t.to_string(), t.rsplit('.').next().unwrap_or(t).to_string())
    } else if let Some(r) = target.strip_prefix("ios:") {
        let t = r.trim();
        (AppMatchType::AppleBundleId, t.to_string(), t.rsplit('.').next().unwrap_or(t).to_string())
    } else if let Some(r) = target.strip_prefix("category:") {
        (AppMatchType::Category, r.trim().to_string(), format!("Category: {}", r.trim()))
    } else {
        let c = target.strip_prefix("bin:").unwrap_or(target).trim();
        (AppMatchType::Binary, c.to_string(), c.to_string())
    }
}

/// `None` is unlimited. An alias because clap reads a literal `Option<Option<T>>` as an optional value and panics.
type LimitMins = Option<u32>;

fn parse_limit_mins(spec: &str) -> Result<LimitMins, String> {
    let s = spec.trim().to_ascii_lowercase();
    if matches!(s.as_str(), "unlimited" | "none" | "off") {
        return Ok(None);
    }
    let mins: u32 = s
        .parse()
        .map_err(|_| format!("invalid limit '{spec}' (use minutes 0..=1440 or 'unlimited')"))?;
    if mins > 24 * 60 {
        return Err(format!("limit {mins} exceeds 1440 minutes"));
    }
    Ok(Some(mins))
}

fn parse_windows(specs: &[String]) -> Result<Vec<TimeWindow>, String> { specs.iter().map(|s| TimeWindow::parse(s)).collect() }

fn parse_day_mask(spec: &str) -> Result<u8, String> {
    match spec.trim().to_ascii_lowercase().as_str() {
        "weekdays" | "weekday" | "mon-fri" => Ok(WEEKDAY_MASK),
        "weekends" | "weekend" | "sat-sun" => Ok(WEEKEND_MASK),
        "all" | "daily" | "everyday" => Ok(ALL_DAYS_MASK),
        other => {
            let mut mask = 0u8;
            for tok in other.split(',') {
                mask |= match tok.trim() {
                    "mon" => 1 << 0, "tue" => 1 << 1, "wed" => 1 << 2, "thu" => 1 << 3,
                    "fri" => 1 << 4, "sat" => 1 << 5, "sun" => 1 << 6,
                    bad => return Err(format!("unknown day '{bad}' (use weekdays, weekends, all, or mon,tue,...)")),
                };
            }
            if mask == 0 { Err("day specification cannot be empty".to_string()) } else { Ok(mask) }
        }
    }
}

/// The terminal's settings from before a secret prompt, for when a signal ends vesperctl there.
static BEFORE_SECRET: OnceLock<libc::termios> = OnceLock::new();

extern "C" fn show_typing_and_quit(signal: libc::c_int) {
    // SAFETY: all of these may be called from a signal handler. The raised signal ends vesperctl once this returns.
    unsafe {
        if let Some(before) = BEFORE_SECRET.get() {
            libc::tcsetattr(0, libc::TCSANOW, before);
        }
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
}

fn read_secret_from_stdin(prompt: &str, allow_empty: bool) -> Result<String, String> {
    let mut line = String::new();
    let read = if std::io::IsTerminal::is_terminal(&io::stdin()) {
        eprint!("{prompt}");
        let _ = io::stderr().flush();
        // SAFETY: a termios is plain numbers. Both calls get a valid one, for a terminal that stays open.
        let shown = unsafe {
            let mut shown: libc::termios = std::mem::zeroed();
            (libc::tcgetattr(0, &mut shown) == 0).then_some(shown)
        };
        let set = |to: &libc::termios| unsafe { libc::tcsetattr(0, libc::TCSANOW, to) };
        if let Some(shown) = shown {
            let _ = BEFORE_SECRET.set(shown);
            for signal in [libc::SIGINT, libc::SIGQUIT, libc::SIGTERM, libc::SIGHUP] {
                // SAFETY: the handler only makes calls that are allowed there. An ignored signal stays ignored.
                unsafe {
                    if libc::signal(signal, show_typing_and_quit as *const () as libc::sighandler_t) == libc::SIG_IGN {
                        libc::signal(signal, libc::SIG_IGN);
                    }
                }
            }
            set(&libc::termios { c_lflag: shown.c_lflag & !libc::ECHO | libc::ECHONL, ..shown });
        }
        let read = io::stdin().lock().read_line(&mut line);
        if let Some(shown) = shown {
            set(&shown);
        }
        read
    } else {
        io::stdin().lock().read_line(&mut line)
    };
    read.map_err(|e| format!("failed reading input from stdin: {e}"))?;
    let trimmed = line.trim().to_string();
    if !allow_empty && trimmed.is_empty() { Err("empty input provided on stdin".to_string()) } else { Ok(trimmed) }
}

fn read_pin_from_stdin(prompt: &str) -> Result<String, String> {
    read_secret_from_stdin(prompt, false).map_err(|_| "empty PIN provided on stdin".to_string())
}

/// `again` asks a person twice, because nothing else shows a typo in a passphrase that is being chosen.
fn read_passphrase(passphrase_file: Option<&Path>, prompt: &str, again: Option<&str>) -> Result<String, String> {
    if let Some(path) = passphrase_file {
        let raw = std::fs::read_to_string(path)
            .map_err(|e| format!("failed to read passphrase file {}: {e}", path.display()))?;
        let clean = raw.trim().to_string();
        if clean.is_empty() {
            return Err(format!("passphrase file {} is empty", path.display()));
        }
        return Ok(clean);
    }
    if let Ok(env_pass) = std::env::var("VESPER_MIGRATION_PASSPHRASE")
        && !env_pass.trim().is_empty()
    {
        return Ok(env_pass.trim().to_string());
    }
    let passphrase = read_secret_from_stdin(prompt, false)?;
    if let Some(again) = again.filter(|_| std::io::IsTerminal::is_terminal(&io::stdin()))
        && read_secret_from_stdin(again, true)? != passphrase
    {
        return Err("the two passphrases are different, so no backup was made. Run the command again".to_string());
    }
    Ok(passphrase)
}

async fn connect_and_send(socket: &Path, req: &Request) -> Result<BufReader<UnixStream>, String> {
    let mut stream = UnixStream::connect(socket).await.map_err(|e| format!("failed to connect to {}: {e}", socket.display()))?;
    let mut line = serde_json::to_string(req).map_err(|e| e.to_string())?;
    line.push('\n');
    stream.write_all(line.as_bytes()).await.map_err(|e| format!("write error: {e}"))?;
    stream.flush().await.map_err(|e| format!("flush error: {e}"))?;
    Ok(BufReader::new(stream))
}

async fn send_request_local(socket: &Path, req: &Request) -> Result<Response, String> {
    let mut reader = connect_and_send(socket, req).await?;
    let mut resp_line = String::new();
    reader.read_line(&mut resp_line).await.map_err(|e| format!("read error: {e}"))?;
    if resp_line.is_empty() { return Err("daemon closed connection without responding".to_string()); }
    serde_json::from_str(&resp_line).map_err(|e| format!("invalid response JSON: {e}"))
}

async fn send_request_remote(hub_url: &str, token: Option<&str>, hub_key: Option<&str>, req: &Request) -> Result<Response, String> {
    match post_rpc(hub_url, token, hub_key, req).await? {
        Ok(resp) => Ok(resp),
        Err(moved) => {
            let new_url = follow_move(hub_url, hub_key, &moved)?;
            post_rpc(&new_url, token, hub_key, req).await?.map_err(|_| "the Hub moved again. Try once more".to_string())
        }
    }
}

/// Uses the Hub's new address from now on. The old Hub proved who it is, and the new one has to hold the same key.
fn follow_move(hub_url: &str, hub_key: Option<&str>, moved: &HubMovedTo) -> Result<String, String> {
    let new_url = if hub_key.is_some() { &moved.lan_url } else { &moved.tailscale_url };
    if new_url.is_empty() || !(hub_key.is_some() || hub_url.starts_with("https://") && new_url.starts_with("https://")) {
        return Err("your Hub moved to another computer. Sign in there with: vesperctl login".to_string());
    }
    if let Some(cfg) = load_client_config().filter(|c| c.hub_url == hub_url) {
        save_client_config(&ClientConfig { hub_url: new_url.clone(), ..cfg })?;
        eprintln!("Your Hub moved. This computer uses {new_url} from now on.");
    }
    Ok(new_url.clone())
}

/// The inner error is where the Hub moved.
async fn post_rpc(hub_url: &str, token: Option<&str>, hub_key: Option<&str>, req: &Request) -> Result<Result<Response, HubMovedTo>, String> {
    let endpoint = format!("{}/api/rpc", hub_address(hub_url, hub_key));
    let body = serde_json::to_vec(req).map_err(|e| e.to_string())?;
    let hdrs = [("Content-Type", "application/json".to_string())];
    let (status, resp_bytes, _) = curl_request_raw("POST", &endpoint, 15, &hdrs, token, None, hub_key, Some(&body)).await.map_err(explain_changed_key)?;
    if status == 200 {
        return serde_json::from_slice(&resp_bytes).map(Ok).map_err(|e| format!("invalid Hub RPC response: {e}"));
    }
    if status == 410
        && let Ok(mut v) = serde_json::from_slice::<serde_json::Value>(&resp_bytes)
        && let Ok(moved) = serde_json::from_value(v["moved"].take())
    {
        return Ok(Err(moved));
    }
    let detail = serde_json::from_slice::<serde_json::Value>(&resp_bytes)
        .ok()
        .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(ToOwned::to_owned))
        .unwrap_or_else(|| format!("HTTP {status}"));
    if status == 401 || status == 403 {
        return Err(format!("Hub authentication failed ({detail}). Run `vesperctl login <hub-url>` with a Guardian API token or authorized Tailscale account."));
    }
    Err(format!("Hub RPC failed ({status}): {detail}"))
}

fn explain_changed_key(e: String) -> String {
    if e.contains("pinned public key") {
        "this Hub's key is not the one this computer remembers, so nothing was sent. If you set the Hub up again, sign in again with: vesperctl login".to_string()
    } else {
        e
    }
}

async fn send_request(transport: &Transport, req: &Request) -> Result<Response, String> {
    match transport {
        Transport::Local(sock) => send_request_local(sock, req).await,
        Transport::Remote { hub_url, token, hub_key } => send_request_remote(hub_url, token.as_deref(), hub_key.as_deref(), req).await,
    }
}

/// Stamps local client metadata onto `ResponseData::Status` and, when talking to an older Hub
/// that does not populate `release.fleet_checked`, queries maintenance + sync status so the bar
/// and CLI still know which fleet machines are behind and whether `maint update-all` can update them.
async fn enrich_status_response(transport: &Transport, resp: &mut Response) {
    let Response::Ok {
        data: ResponseData::Status {
            is_admin,
            caller_is_child,
            daemon_version,
            client_version,
            remote_hub,
            release,
            ..
        },
    } = resp
    else {
        return;
    };
    *client_version = Some(env!("CARGO_PKG_VERSION").to_string());
    *remote_hub = matches!(transport, Transport::Remote { .. });

    if !*is_admin || *caller_is_child {
        return;
    }
    let Some(rel) = release.as_deref_mut() else {
        return;
    };
    if rel.fleet_checked {
        return;
    }
    if !rel.update_available && !*remote_hub {
        return;
    }
    enrich_legacy_release_info(transport, rel, daemon_version.as_deref()).await;
}

async fn enrich_legacy_release_info(
    transport: &Transport,
    rel: &mut VesperReleaseInfo,
    daemon_version: Option<&str>,
) {
    let (maint_res, sync_res) = tokio::join!(
        send_request(transport, &Request::GetMaintStatus),
        send_request(transport, &Request::SyncStatus),
    );
    let Ok(Response::Ok { data: ResponseData::MaintStatus(maint) }) = maint_res else {
        return;
    };
    let (sync_role, sync_device_name, sync_devices) = match sync_res {
        Ok(Response::Ok { data: ResponseData::SyncStatus { role, device_name, devices, .. } }) => {
            (role, Some(device_name), devices)
        }
        _ => (SyncRole::Hub, None, Vec::new()),
    };
    let hub_ver = daemon_version
        .filter(|v| !v.trim().is_empty())
        .unwrap_or(rel.current_version.as_str());
    let local_is_hub = sync_role != SyncRole::Spoke;
    if local_is_hub && rel.hub_device_name.is_none() {
        rel.hub_device_name = maint
            .devices
            .iter()
            .find(|d| d.is_local)
            .map(|d| d.device_name.clone())
            .or(sync_device_name)
            .filter(|s| !s.trim().is_empty());
    }
    rel.outdated_devices = build_outdated_devices(
        hub_ver,
        rel.latest_version.as_deref(),
        &maint.devices,
        &sync_devices,
        local_is_hub,
    );
    rel.fleet_checked = true;
}

/// Passes lines between the tray's PIN box and vesperd until either closes.
async fn run_pin_box(transport: &Transport, grant_mins: u32, target: Option<String>) -> Result<(), String> {
    let Transport::Local(socket) = transport else { return Err("only on this computer".to_string()) };
    let stream = connect_and_send(socket, &Request::EnterPin { grant_mins, target }).await?.into_inner().into_std();
    let lost = |e| format!("lost vesperd: {e}");
    let mut answers = stream.map_err(lost)?;
    answers.set_nonblocking(false).map_err(lost)?;
    let mut wishes = answers.try_clone().map_err(lost)?;
    std::thread::spawn(move || {
        let _ = io::copy(&mut io::stdin(), &mut wishes);
        std::process::exit(0);
    });
    io::copy(&mut answers, &mut io::stdout()).map_err(lost)?;
    Ok(())
}

async fn run_watch(transport: &Transport) -> Result<(), String> {
    match transport {
        Transport::Local(socket) => {
            let mut reader = connect_and_send(socket, &Request::SubscribeEvents).await?;
            let mut buf = String::new();
            loop {
                buf.clear();
                if reader.read_line(&mut buf).await.map_err(|e| format!("stream read error: {e}"))? == 0 { break; }
                print!("{buf}");
                let _ = io::stdout().flush();
            }
            Ok(())
        }
        Transport::Remote { hub_url, token, hub_key } => {
            // Computers signed in before v0.18.6 learn the Hub's key here, as paired laptops do from their next sync.
            let hub_key = match hub_key.clone() {
                None => remember_hub_key(hub_url, token.as_deref()).await,
                known => known,
            };
            let endpoint = format!("{}/api/events", hub_address(hub_url, hub_key.as_deref()));
            let (mut child, _secret_guard) = spawn_sse_stream(&endpoint, token.as_deref(), hub_key.as_deref())?;
            let stdout = child.stdout.take().ok_or_else(|| "missing SSE stdout".to_string())?;
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).await.map_err(|e| format!("SSE read error: {e}"))? == 0 {
                    break;
                }
                let trimmed = line.trim_end_matches(['\r', '\n']);
                if let Some(data) = trimmed.strip_prefix("data:") {
                    let payload = data.trim();
                    if !payload.is_empty() {
                        println!("{payload}");
                        let _ = io::stdout().flush();
                    }
                }
            }
            let _ = child.wait().await;
            Ok(())
        }
    }
}

/// Saves the Hub's key once an encrypted connection with it works.
async fn remember_hub_key(hub_url: &str, token: Option<&str>) -> Option<String> {
    let mut saved = load_client_config().filter(|c| c.hub_url == hub_url)?;
    let key = TrustedHub::new(hub_url, &sign_in::offered_key(hub_url).await?)?.pin;
    let ping = send_request_remote(hub_url, token, Some(&key), &Request::Ping).await;
    if !matches!(ping, Ok(Response::Ok { .. })) {
        return None;
    }
    saved.hub_key = Some(key.clone());
    save_client_config(&saved).ok()?;
    Some(key)
}

async fn run_login(
    raw_hub_url: Option<&str>,
    tailscale_only: bool,
    token_file: Option<&Path>,
    cli_token: Option<&str>,
    as_json: bool,
) -> Result<(), String> {
    // Without an address there is nothing a token on stdin could belong to.
    let ask_parent = raw_hub_url.is_none() || std::io::IsTerminal::is_terminal(&io::stdin());
    let hub_url = match raw_hub_url {
        Some(url) => url.trim().trim_end_matches('/').to_string(),
        None => sign_in::find_hub().await.map_err(|e| format!("{e}. If you know its address, run: vesperctl login <hub address>"))?,
    };
    if !(hub_url.starts_with("https://") || hub_url.starts_with("http://"))
        || hub_url.len() > 256
        || hub_url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("invalid Hub URL (expected https://<hub>.ts.net:8443 or http://<lan-ip>:8480)".to_string());
    }

    let offered = sign_in::offered_key(&hub_url).await;
    let hub_key = offered.as_deref().and_then(|key| TrustedHub::new(&hub_url, key)).map(|hub| hub.pin);
    // A current Hub on Home Wi-Fi always offers a key it can use. Anything else there isn't the Hub,
    // so no code or token goes to it.
    if offered.is_some() && hub_key.is_none() && hub_url.starts_with("http://") {
        return Err(format!("{hub_url} offered an encryption key that doesn't work, so it may not be your Hub. Nothing was sent to it"));
    }

    let token = if tailscale_only {
        None
    } else if let Some(path) = token_file {
        let raw = std::fs::read_to_string(path)
            .map_err(|e| format!("failed to read token file {}: {e}", path.display()))?;
        let clean = raw.trim().to_string();
        if clean.is_empty() {
            return Err(format!("token file {} is empty", path.display()));
        }
        Some(clean)
    } else if let Some(t) = cli_token.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t.to_string())
    } else if let Ok(env_t) = std::env::var("VESPER_GUARDIAN_TOKEN")
        && !env_t.trim().is_empty()
    {
        Some(env_t.trim().to_string())
    } else if ask_parent && offered.is_some() {
        Some(sign_in::ask(&hub_url, hub_key.as_deref()).await?)
    } else {
        let entered = read_secret_from_stdin(
            "Enter Guardian API token (or press Enter to use Tailscale SSO): ",
            true,
        )?;
        (!entered.is_empty()).then_some(entered)
    };

    // Verify Guardian access against the Hub before saving credentials.
    let ping = send_request_remote(&hub_url, token.as_deref(), hub_key.as_deref(), &Request::Ping).await?;
    let hub_version = match ping {
        Response::Ok { data: ResponseData::Pong { version, .. } } => version,
        Response::Error { message, .. } => return Err(message),
        _ => "unknown".to_string(),
    };
    let status = send_request_remote(&hub_url, token.as_deref(), hub_key.as_deref(), &Request::GetStatus { username: None }).await?;
    let child_count = match status {
        Response::Ok { data: ResponseData::Status { is_admin, children, .. } } => {
            if !is_admin {
                return Err("remote Hub did not grant Guardian privileges".to_string());
            }
            children.len()
        }
        Response::Error { message, .. } => return Err(message),
        _ => 0,
    };

    let cfg = ClientConfig {
        hub_url: hub_url.clone(),
        token: token.clone(),
        hub_key,
    };
    let saved_path = save_client_config(&cfg)?;
    let auth_mode = if token.is_some() { "guardian-token" } else { "tailscale-sso" };

    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "ok": true,
                "hub_url": hub_url,
                "auth_mode": auth_mode,
                "hub_version": hub_version,
                "child_count": child_count,
                "config_path": saved_path,
            }))
            .map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "Connected to Vesper Hub {hub_url} (v{hub_version}, {child_count} child account(s), auth={auth_mode}).\nSaved client config to {} (0600).\n`vesperctl`, `vesper-console`, and the Omarchy bar will now manage this Hub automatically.",
            saved_path.display()
        );
    }
    Ok(())
}

fn run_logout(as_json: bool) -> Result<(), String> {
    let path = client_config_path()?;
    let removed = if path.exists() {
        std::fs::remove_file(&path)
            .map_err(|e| format!("failed to remove {}: {e}", path.display()))?;
        true
    } else {
        false
    };
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "ok": true, "removed": removed, "config_path": path }))
                .map_err(|e| e.to_string())?
        );
    } else if removed {
        println!("Disconnected from remote Hub (removed {}). Reverted to local vesperd.", path.display());
    } else {
        println!("No remote Hub login configured (already using local vesperd).");
    }
    Ok(())
}

fn append_console_route(url: &str, route: Option<&str>) -> String {
    let Some(clean) = route
        .map(|r| r.trim().trim_start_matches('#').trim_start_matches('/'))
        .filter(|r| !r.is_empty() && r.len() <= 96 && r.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-')))
    else {
        return url.to_string();
    };
    if url.contains("#ticket=") {
        format!("{url}&next={clean}")
    } else {
        let base = url.split('#').next().unwrap_or(url);
        format!("{base}#{clean}")
    }
}

async fn run_console_url(transport: &Transport, route: Option<&str>, as_json: bool) -> Result<(), String> {
    let url = match transport {
        Transport::Remote { hub_url, .. } => {
            // The Hub doesn't know this desktop, so tell the page which Vesper it runs. The page can
            // then offer to update it through the vesper://update link that vesper-console handles.
            let page = format!("{}/?pc={}", hub_url.trim_end_matches('/'), env!("CARGO_PKG_VERSION"));
            if hub_url.starts_with("https://") {
                append_console_route(&page, route)
            } else {
                // On LAN HTTP, mint a short-lived launch ticket via Guardian RPC so the browser signs in cleanly.
                let base = match send_request(transport, &Request::IssueWebTicket).await {
                    Ok(Response::Ok { data: ResponseData::WebTicket { ticket, .. } }) => {
                        format!("{page}#ticket={ticket}")
                    }
                    _ => page,
                };
                append_console_route(&base, route)
            }
        }
        Transport::Local(_) => {
            let mut resolved = None;
            if let Ok(Response::Ok { data: ResponseData::SetupStatus(st) }) =
                send_request(transport, &Request::GetSetupStatus).await
                && st.tailscale.serve_active
                && let Some(u) = st.tailscale.serve_url.filter(|u| u.starts_with("https://"))
            {
                resolved = Some(u);
            }
            let base = match resolved {
                Some(u) => u,
                None => match send_request(transport, &Request::IssueWebTicket).await? {
                    Response::Ok { data: ResponseData::WebTicket { url, .. } } => url,
                    Response::Error { message, .. } => return Err(message),
                    _ => return Err("unexpected response while minting console ticket".to_string()),
                },
            };
            append_console_route(&base, route)
        }
    };

    if as_json {
        println!("{}", serde_json::to_string_pretty(&json!({ "ok": true, "url": url })).map_err(|e| e.to_string())?);
    } else {
        println!("{url}");
    }
    Ok(())
}

struct SnapshotHttp {
    base: String,
    bearer: Option<String>,
    cookie: Option<String>,
    hub_key: Option<String>,
}

impl SnapshotHttp {
    /// The PIN travels in the body, because request headers show in the process list.
    async fn export(&self, body: &serde_json::Value) -> Result<(u16, Vec<u8>), String> {
        let send = async |method: &str, path: &str, body: Option<&[u8]>| {
            let hdrs = [("Content-Type", "application/json".to_string())];
            let url = format!("{}{path}", self.base);
            curl_request_raw(method, &url, 30, &hdrs, self.bearer.as_deref(), self.cookie.as_deref(), self.hub_key.as_deref(), body).await.map(|(status, raw, _)| (status, raw))
        };
        let body = serde_json::to_vec(body).map_err(|e| e.to_string())?;
        match send("POST", "/api/hub/snapshot/export", Some(&body)).await? {
            // Hubs before this version.
            (404, _) => send("GET", "/api/hub/snapshot", None).await,
            reply => Ok(reply),
        }
    }

    /// Sends the proof as a line before the database, for the same reason.
    async fn import(&self, proof: Option<&serde_json::Value>, db: &[u8]) -> Result<(u16, Vec<u8>), String> {
        let hdrs = [("Content-Type", "application/vnd.sqlite3".to_string())];
        let body = proof.map(|p| [format!("{p}\n").as_bytes(), db].concat());
        let url = format!("{}/api/hub/snapshot", self.base);
        curl_request_raw("POST", &url, 60, &hdrs, self.bearer.as_deref(), self.cookie.as_deref(), self.hub_key.as_deref(), Some(body.as_deref().unwrap_or(db))).await.map(|(status, raw, _)| (status, raw))
    }
}

fn asks_pin(reply: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(reply).is_ok_and(|v| v["pin_required"] == true)
}

/// An administrator on the Hub computer needs no PIN, and shows that with a ticket from the local daemon.
async fn local_ticket_proof(transport: &Transport) -> Result<Option<serde_json::Value>, String> {
    match transport {
        Transport::Local(sock) => local_web_ticket(sock).await.map(|(ticket, _)| Some(json!({ "ticket": ticket }))),
        Transport::Remote { .. } => Ok(None),
    }
}

async fn local_web_ticket(sock: &Path) -> Result<(String, String), String> {
    match send_request_local(sock, &Request::IssueWebTicket).await? {
        Response::Ok { data: ResponseData::WebTicket { ticket, url } } => Ok((ticket, url)),
        Response::Error { message, .. } => Err(message),
        _ => Err("failed to obtain local admin web ticket".to_string()),
    }
}

/// Resolves an authenticated HTTP connection for binary
/// snapshot upload/download on either a remote Hub or a local daemon.
async fn resolve_snapshot_http(transport: &Transport) -> Result<SnapshotHttp, String> {
    match transport {
        Transport::Remote { hub_url, token, hub_key } => Ok(SnapshotHttp {
            base: hub_address(hub_url, hub_key.as_deref()),
            bearer: token.clone(),
            cookie: None,
            hub_key: hub_key.clone(),
        }),
        Transport::Local(sock) => {
            let (ticket, url) = local_web_ticket(sock).await?;
            let base = url.split("/#").next().unwrap_or("http://127.0.0.1:8480").trim_end_matches('/').to_string();
            let body = serde_json::to_vec(&json!({ "ticket": ticket })).map_err(|e| e.to_string())?;
            let hdrs = [("Content-Type", "application/json".to_string())];
            let (status, resp_bytes, raw_hdrs) =
                curl_request_raw("POST", &format!("{base}/api/auth/ticket"), 10, &hdrs, None, None, None, Some(&body)).await?;
            if status != 200 {
                let detail = String::from_utf8_lossy(&resp_bytes);
                return Err(format!("local web ticket exchange failed ({status}): {detail}"));
            }
            let cookie = raw_hdrs
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    if k.trim().eq_ignore_ascii_case("set-cookie") {
                        let first = v.trim().split(';').next()?.trim();
                        if first.starts_with("vesper_session=") {
                            return Some(first.to_string());
                        }
                    }
                    None
                })
                .ok_or_else(|| "daemon did not return a session cookie".to_string())?;
            Ok(SnapshotHttp { base, bearer: None, cookie: Some(cookie), hub_key: None })
        }
    }
}

async fn run_hub_migration(transport: &Transport, action: HubCliAction, as_json: bool) -> Result<(), String> {
    match action {
        HubCliAction::Export { output, passphrase_file } => {
            let passphrase = read_passphrase(
                passphrase_file.as_deref(),
                "Enter passphrase to encrypt Hub migration archive (min 8 chars): ",
                Some("Type the same passphrase again: "),
            )?;
            let http = resolve_snapshot_http(transport).await?;
            let proof = local_ticket_proof(transport).await?.unwrap_or_else(|| json!({}));
            let (mut status, mut raw_db) = http.export(&proof).await?;
            if status == 403 && asks_pin(&raw_db) {
                let pin = read_pin_from_stdin("Parent PIN: ")?;
                (status, raw_db) = http.export(&json!({ "pin": pin })).await?;
            }
            if status != 200 {
                let detail = String::from_utf8_lossy(&raw_db);
                return Err(format!("failed to export Hub snapshot ({status}): {detail}"));
            }
            let sealed = seal_hub_migration(&passphrase, &raw_db)?;
            write_private_file_atomic(&output, &sealed)?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": true,
                        "output": output,
                        "snapshot_bytes": raw_db.len(),
                        "archive_bytes": sealed.len(),
                    }))
                    .map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "Exported encrypted full Hub migration archive to {} ({} bytes, mode 0600).\nIncludes owner record, Parent PIN hash, Spoke sync token, Guardian tokens, Gliff SSH keys, policies, and history.",
                    output.display(),
                    sealed.len()
                );
            }
            Ok(())
        }
        HubCliAction::Import { file, passphrase_file } => {
            let sealed = std::fs::read(&file)
                .map_err(|e| format!("failed to read {}: {e}", file.display()))?;
            let passphrase = read_passphrase(
                passphrase_file.as_deref(),
                "Enter passphrase to decrypt Hub migration archive: ",
                None,
            )?;
            let raw_db = open_hub_migration(&passphrase, &sealed)?;
            let http = resolve_snapshot_http(transport).await?;
            // Without a proof first on another computer: a Hub without an owner, or before this version, needs none.
            let ticket = local_ticket_proof(transport).await?;
            let (mut status, mut resp_bytes) = http.import(ticket.as_ref(), &raw_db).await?;
            if status == 403 && asks_pin(&resp_bytes) {
                let pin = read_pin_from_stdin("This replaces everything on that Hub. Its Parent PIN: ")?;
                (status, resp_bytes) = http.import(Some(&json!({ "pin": pin })), &raw_db).await?;
            }
            if status != 200 {
                let detail = serde_json::from_slice::<serde_json::Value>(&resp_bytes)
                    .ok()
                    .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(ToOwned::to_owned))
                    .unwrap_or_else(|| String::from_utf8_lossy(&resp_bytes).trim().to_string());
                return Err(format!("failed to import Hub snapshot ({status}): {detail}"));
            }
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": true,
                        "file": file,
                        "restored_bytes": raw_db.len(),
                    }))
                    .map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "Restored full Hub migration archive from {} ({} bytes).\nNext steps:\n  1. Expose this new Hub via Tailscale (`vesperctl tailscale setup`) or LAN (`vesperctl setup lan --enable`).\n  2. On the old Hub, run `vesperctl sync migrate-spokes <new-hub-url>` so all paired Spokes cut over automatically on their next heartbeat (or reuse the old Hub's Tailscale hostname).",
                    file.display(),
                    raw_db.len()
                );
            }
            Ok(())
        }
    }
}

fn run_tailscale(action: TailscaleAction, as_json: bool) -> Result<(), String> {
    match action {
        TailscaleAction::Setup { https_port, web_socket, dry_run } => {
            let target = format!("unix:{}", web_socket.display());
            let args = ["serve".into(), "--bg".into(), format!("--https={https_port}"), target.clone()];
            if dry_run {
                let cmd_str = format!("tailscale {}", args.join(" "));
                if as_json { println!("{}", json!({ "dry_run": true, "command": cmd_str })); } else { println!("Dry run: {cmd_str}"); }
                return Ok(());
            }
            let out = Command::new("tailscale").args(&args).output().map_err(|e| format!("failed to run tailscale serve: {e}"))?;
            if !out.status.success() { return Err(format!("tailscale serve failed: {}", String::from_utf8_lossy(&out.stderr).trim())); }
            let stdout = String::from_utf8_lossy(&out.stdout);
            if as_json {
                println!("{}", json!({ "ok": true, "https_port": https_port, "target": target, "stdout": stdout.trim() }));
            } else {
                println!("Tailscale Serve configured on HTTPS port {https_port} -> {target}");
                if !stdout.trim().is_empty() { println!("{}", stdout.trim()); }
            }
            Ok(())
        }
        TailscaleAction::Status => {
            let mut cmd = Command::new("tailscale");
            cmd.args(["serve", "status"]);
            if as_json { cmd.arg("--json"); }
            let out = cmd.output().map_err(|e| format!("failed to run tailscale serve status: {e}"))?;
            if !out.status.success() { return Err(format!("tailscale serve status failed: {}", String::from_utf8_lossy(&out.stderr).trim())); }
            print!("{}", String::from_utf8_lossy(&out.stdout));
            Ok(())
        }
    }
}

async fn run_doctor(transport: &Transport, as_json: bool) -> Result<(), String> {
    let mut checks = Vec::new();
    let ping_res = send_request(transport, &Request::Ping).await;
    let daemon_ok = matches!(ping_res, Ok(Response::Ok { data: ResponseData::Pong { .. } }));
    match transport {
        Transport::Local(socket) => {
            checks.push(json!({ "name": "vesperd_socket", "ok": daemon_ok, "detail": format!("{} at {}", if daemon_ok { "reachable" } else { "not reachable" }, socket.display()) }));
        }
        Transport::Remote { hub_url, token, .. } => {
            checks.push(json!({ "name": "remote_hub", "ok": daemon_ok, "detail": format!("{} at {hub_url} (auth={})", if daemon_ok { "reachable" } else { "not reachable" }, if token.is_some() { "guardian-token" } else { "tailscale-sso" }) }));
        }
    }

    let (sync_role, devices) = match send_request(transport, &Request::SyncStatus).await {
        Ok(Response::Ok { data: ResponseData::SyncStatus { role, devices, .. } }) => (Some(role), devices),
        _ => (None, Vec::new()),
    };
    let mut local_children = 0usize;
    let mut remote_children = 0usize;
    let root_access = match transport {
        Transport::Local(_) => match send_request(transport, &Request::CheckRootAccess).await {
            Ok(Response::Ok { data: ResponseData::RootAccess { children } }) => Some(children),
            _ => None,
        },
        Transport::Remote { .. } => None,
    };
    if let Ok(Response::Ok { data: ResponseData::Children { children } }) = send_request(transport, &Request::ListChildren).await {
        for c in children {
            // By name, because a child added from a laptop can also have an account here.
            let is_admin = matches!(transport, Transport::Local(_)) && username_is_admin(&c.username).unwrap_or(false);
            let access = match &root_access {
                Some(found) => found.get(&c.username).cloned(),
                None => Some(RootAccess::Unknown { why: "vesperd did not answer".to_string() }),
            };
            if c.uid >= 1_000_000 {
                remote_children += 1;
                if !is_admin && access.is_none() {
                    continue;
                }
            } else {
                local_children += 1;
            }
            if matches!(transport, Transport::Local(_)) {
                let can = if sync_role == Some(SyncRole::Spoke) { "they can turn Vesper off" } else { "Vesper takes them for a parent: they can change every rule and turn Vesper off" };
                let name = &c.username;
                let (ok, detail) = match access {
                    _ if is_admin => (false, format!("WARNING: {name} has an administrator account on this computer, so {can}. Take the account out of the groups wheel, sudo and vesper-admin")),
                    Some(RootAccess::Found { ways }) => (false, format!("WARNING: {name} can still become an administrator on this computer and turn Vesper off, through {}. Take these away from the account", ways.join(" and "))),
                    Some(RootAccess::Unknown { why }) => (false, format!("couldn't check whether {name} can become an administrator: {why}")),
                    Some(RootAccess::None) => (true, format!("{name} is isolated (non-admin)")),
                    None => (true, format!("{name} has no account on this computer")),
                };
                checks.push(json!({ "name": format!("child_isolation:{name}"), "ok": ok, "detail": detail }));
            }
        }
    }

    if local_children > 0
        && let Ok(Response::Ok { data: ResponseData::SetupStatus(setup) }) = send_request(transport, &Request::GetSetupStatus).await
    {
        checks.push(json!({
            "name": "sign_ins", "ok": setup.sessions_error.is_none(),
            "detail": setup.sessions_error.map_or("Vesper can tell who is signed in".to_string(), |why| format!("WARNING: Vesper can't tell who is signed in, so time limits, bedtime and Lock may not work here: {why}"))
        }));
    }
    for d in devices.iter().filter(|d| d.sessions_unreadable) {
        checks.push(json!({
            "name": format!("sign_ins:{}", d.device_name), "ok": false,
            "detail": format!("WARNING: Vesper can't tell who is signed in on {0}, so time limits, bedtime and Lock may not work there. To see why, run `sudo vesperctl doctor` on {0}", d.device_name)
        }));
    }

    let ntp_ok = Command::new("timedatectl").args(["show", "-p", "NTPSynchronized", "--value"]).output().ok().is_some_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "yes");
    checks.push(json!({ "name": "ntp_sync", "ok": ntp_ok, "detail": if ntp_ok { "system clock synchronized via NTP" } else { "NTP sync not confirmed" } }));
    let ts_ok = Command::new("tailscale").arg("version").output().is_ok_and(|o| o.status.success());
    checks.push(json!({ "name": "tailscale_cli", "ok": ts_ok, "detail": if ts_ok { "tailscale installed (ready for tailscale serve)" } else { "tailscale binary not found" } }));

    if matches!(transport, Transport::Local(_)) {
        let is_headless_hub = sync_role == Some(SyncRole::Hub) && local_children == 0;
        let gate_files = login_gate_files(Path::new("/etc/pam.d"));
        let pam_ok = !gate_files.is_empty() && gate_files.iter().all(|f| has_login_gate(f));
        let pam_target = gate_files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join(", ");
        if is_headless_hub && !pam_ok {
            checks.push(json!({
                "name": "pam_login_gate", "ok": true,
                "detail": format!("not needed on headless Hub ({remote_children} remote child account(s) enforced on Spokes)")
            }));
        } else {
            checks.push(json!({
                "name": "pam_login_gate", "ok": pam_ok,
                "detail": if pam_ok { format!("active in {pam_target}") }
                    else { format!("not enabled yet (run `sudo vesperctl setup pam --enable` to block bedtime TTY/DM logins; target: {})", if pam_target.is_empty() { "none found" } else { &pam_target }) }
            }));
        }
    }

    if as_json {
        println!("{}", serde_json::to_string_pretty(&json!({ "checks": checks })).map_err(|e| e.to_string())?);
    } else {
        for c in &checks {
            println!("[{}] {:26} {}", if c["ok"].as_bool().unwrap_or(false) { "OK  " } else { "WARN" }, c["name"].as_str().unwrap_or(""), c["detail"].as_str().unwrap_or(""));
        }
    }
    Ok(())
}

fn fmt_secs(secs: u64) -> String {
    let (h, m) = (secs / 3600, (secs % 3600) / 60);
    if h > 0 { format!("{h}h {m:02}m") } else { format!("{m}m") }
}

fn format_request_eligibility_note(elig: &RequestEligibility) -> String {
    if elig.allowed {
        return String::new();
    }
    match elig.reason {
        Some(RequestBlockReason::PendingRequest) => " | next request: pending approval".to_string(),
        Some(RequestBlockReason::ApprovedCooldown) => {
            if elig.wait_secs > 0 {
                let wait = format_wait_duration_compact(elig.wait_secs);
                if elig.retry_at.is_some() {
                    format!(" | next request: in {wait} (10m before expiry)")
                } else {
                    format!(" | next request: after {wait} screen time (10m before expiry)")
                }
            } else {
                " | next request: 10m before expiry".to_string()
            }
        }
        None => String::new(),
    }
}

fn format_status_update_lines(
    release: Option<&VesperReleaseInfo>,
    daemon_version: Option<&str>,
    client_version: Option<&str>,
    remote_hub: bool,
) -> Vec<String> {
    let mut lines = Vec::new();
    let Some(rel) = release else {
        return lines;
    };
    let mut target = rel.latest_version.as_deref().filter(|s| !s.trim().is_empty());
    if remote_hub
        && let Some(dv) = daemon_version.filter(|s| !s.trim().is_empty())
        && target.is_none_or(|t| is_newer_semver(dv, t))
    {
        target = Some(dv);
    }
    if target.is_none() && !rel.outdated_devices.is_empty() {
        target = daemon_version.filter(|s| !s.trim().is_empty());
    }
    let Some(target_ver) = target else {
        return lines;
    };

    if remote_hub
        && let Some(cv) = client_version.filter(|s| !s.trim().is_empty())
        && is_newer_semver(target_ver, cv)
    {
        lines.push(format!(
            "Vesper v{target_ver} available for this PC (installed v{cv}) — run 'vesper-self-update'"
        ));
    }

    if rel.fleet_checked {
        if !rel.outdated_devices.is_empty() {
            let parts: Vec<String> = rel
                .outdated_devices
                .iter()
                .map(|d| {
                    let note = if d.updating {
                        ", updating"
                    } else if is_docker_pkg_manager(&d.pkg_manager) {
                        ", Docker"
                    } else if d.declarative {
                        ", NixOS"
                    } else if !d.platform.is_linux() {
                        ", updates in app"
                    } else if !d.online {
                        ", offline"
                    } else if !d.can_remote_update {
                        ", needs one full system update"
                    } else {
                        ""
                    };
                    format!("{} (v{}{note})", d.device_name, d.current_version)
                })
                .collect();
            let can_update = rel.outdated_devices.iter().any(|d| d.can_remote_update && !d.updating);
            let in_docker = rel.outdated_devices.iter().any(|d| is_docker_pkg_manager(&d.pkg_manager));
            let on_nixos = rel.outdated_devices.iter().any(|d| d.declarative && !is_docker_pkg_manager(&d.pkg_manager));
            let suffix = if can_update {
                " — run 'vesperctl maint update-all'".to_string()
            } else if !rel.outdated_devices.iter().all(|d| d.declarative) {
                String::new()
            } else {
                let nixos = on_nixos.then(|| "update via NixOS config".to_string());
                let docker = in_docker.then(|| format!("on the Hub's server, in the folder with compose.yaml, run '{DOCKER_UPDATE_COMMAND}'"));
                format!(" — {}", nixos.into_iter().chain(docker).collect::<Vec<_>>().join("; "))
            };
            lines.push(format!("Vesper v{target_ver} behind: {}{suffix}", parts.join(", ")));
        }
    } else if rel.update_available {
        let who = if remote_hub {
            rel.hub_device_name.as_deref().unwrap_or("Hub")
        } else {
            "this PC"
        };
        lines.push(format!(
            "Vesper v{target_ver} available: {who} running v{} — run 'vesperctl maint update-all'",
            rel.current_version
        ));
    }
    lines
}

fn print_human(data: &ResponseData) {
    match data {
        ResponseData::Pong { version, uptime_secs } => println!("vesperd {version} (uptime {uptime_secs}s)"),
        ResponseData::Status { managed, daemon_version, client_version, remote_hub, moved_to, children, release, .. } => {
            if let Some(computer) = moved_to {
                println!("Your Hub moved to {}. What follows is from before the move. To manage Vesper from here, run: vesperctl login", computer.escape_debug());
            }
            if !managed || children.is_empty() {
                println!("No managed child accounts.");
            } else {
                for st in children {
                    let state = if !st.access.allowed {
                        format!("BLOCKED ({:?})", st.access.lock_reason.as_ref().map(|r| format!("{r:?}")).unwrap_or_default())
                    } else if !st.online { "offline".into() }
                    else if st.session_locked { "locked".into() }
                    else if st.idle { "idle".into() }
                    else { "active".into() };
                    let rem = if !st.access.allowed {
                        "0m".into()
                    } else if st.access.daily_limit_secs.is_none() {
                        match (st.access.window_ends_at.as_deref(), st.access.remaining_secs) {
                            (Some(end), Some(r)) => format!("open daytime (bedtime {end}, {} left)", fmt_secs(r)),
                            _ => "unlimited".into(),
                        }
                    } else {
                        match (st.access.remaining_secs, st.access.limited_by_window, st.access.window_ends_at.as_deref()) {
                            (Some(r), true, Some(end)) => format!("{} (bedtime {end})", fmt_secs(r)),
                            (Some(r), _, _) => fmt_secs(r),
                            (None, _, _) => "unlimited".into(),
                        }
                    };
                    let app_note = if st.active_app_limits.is_empty() {
                        String::new()
                    } else {
                        let parts: Vec<String> = st
                            .active_app_limits
                            .iter()
                            .take(3)
                            .map(|a| {
                                if !a.allowed_now {
                                    format!("{}=blocked", a.label)
                                } else if let Some(r) = a.remaining_secs {
                                    format!("{}={} left", a.label, fmt_secs(r))
                                } else {
                                    format!("{}=allowed", a.label)
                                }
                            })
                            .collect();
                        format!(" | rules: {}", parts.join(", "))
                    };
                    let req_note = format_request_eligibility_note(&st.request_eligibility);
                    println!("{} ({}) | {} | used {} | remaining {} | pending requests: {}{}{}", st.child.display_name, st.child.username, state, fmt_secs(st.access.active_secs_today), rem, st.pending_requests, req_note, app_note);
                }
            }
            for line in format_status_update_lines(
                release.as_deref(),
                daemon_version.as_deref(),
                client_version.as_deref(),
                *remote_hub,
            ) {
                println!("{line}");
            }
        }
        ResponseData::Child(c) => println!("{} (username={}, uid={})", c.display_name, c.username, c.uid),
        ResponseData::Children { children } => {
            if children.is_empty() { println!("No enrolled children."); }
            for c in children { println!("{} (username={}, uid={})", c.display_name, c.username, c.uid); }
        }
        ResponseData::Removed { username } => println!("Removed child '{username}'."),
        ResponseData::Schedules { username, schedules } => {
            println!("Schedules for {username}:");
            for s in schedules {
                let lim = s.daily_limit_mins.map_or_else(|| "unlimited".into(), |m| format!("{m}m"));
                let wins = if s.allowed_windows.is_empty() { "all day".into() } else { s.allowed_windows.iter().map(|w| w.format_range()).collect::<Vec<_>>().join(", ") };
                println!("  mask=0b{:07b} | limit={lim} | windows={wins}", s.day_mask);
            }
        }
        ResponseData::Grant(g) => println!("Granted {:?} +{}m (id={}, expires={})", g.kind, g.delta_mins, g.id, g.expires_at.to_rfc3339()),
        ResponseData::Request(r) => println!("Request {} | {} | {:?} +{}m | {:?}", r.id, r.username, r.kind, r.requested_mins, r.status),
        ResponseData::Requests { requests } => {
            if requests.is_empty() { println!("No requests."); }
            for r in requests { println!("{} | {} | {:?} +{}m | {:?} | {}", r.id, r.username, r.kind, r.requested_mins, r.status, r.note.as_deref().unwrap_or("")); }
        }
        ResponseData::PinUpdated => println!("Parent PIN updated."),
        ResponseData::PinUnlocked { grant } => {
            if grant.kind == GrantKind::AppUnlock {
                println!(
                    "Unlocked {} (+{}m granted).",
                    grant.target.as_deref().unwrap_or("app"),
                    grant.delta_mins
                );
            } else {
                println!("Session unlocked (+{}m granted).", grant.delta_mins);
            }
        }
        ResponseData::Report(rep) => {
            println!("Report for {} ({}) — total active: {}", rep.child.display_name, rep.child.username, fmt_secs(rep.total_active_secs));
            for d in &rep.days { println!("  {} | active {:>7} | idle {:>7} | bonus +{}m", d.date, fmt_secs(d.active_secs), fmt_secs(d.idle_secs), d.bonus_mins); }
        }
        ResponseData::Audit { entries } => {
            for e in entries { println!("[{}] {:?} {} {} — {}", e.timestamp.to_rfc3339(), e.severity, e.actor, e.action, e.details); }
        }
        ResponseData::Login(d) => println!("managed={} allowed={} message={}", d.managed, d.allowed, d.message.as_deref().unwrap_or("ok")),
        ResponseData::Subscribed | ResponseData::PinEntry { .. } => println!("Subscribed."),
        ResponseData::LockScreenNoted => println!("Noted."),
        ResponseData::AppRule(r) => println!("Rule {} | {} | {:?} {:?}:{}{}", r.id, r.label, r.action, r.match_type, r.match_value, r.daily_limit_mins.map(|m| format!(" ({m}m/day)")).unwrap_or_else(|| if r.in_fun_time() { " (Fun time)".into() } else { String::new() })),
        ResponseData::AppRules { username, rules } => {
            println!("App rules for {username}:");
            if rules.is_empty() { println!("  (none)"); }
            for r in rules { println!("  {} | {} | {:?} | {:?}:{}{}", r.id, r.label, r.action, r.match_type, r.match_value, r.daily_limit_mins.map(|m| format!(" | limit {m}m/day")).unwrap_or_else(|| if r.in_fun_time() { " | Fun time".into() } else { String::new() })); }
        }
        ResponseData::AppRuleRemoved { rule_id } => println!("Removed app rule '{rule_id}'."),
        ResponseData::AppUsage { username, days } => {
            println!("App usage for {username}:");
            if days.is_empty() { println!("  (no recorded app usage)"); }
            for d in days { println!("  {} | {:24} | active {:>7} | blocked {}", d.date, d.app_label, fmt_secs(d.active_secs), d.blocked_attempts); }
        }
        ResponseData::InstalledApps { apps } => {
            println!("Discovered {} installed apps/games:", apps.len());
            for a in apps {
                let host = a.device_name.as_deref().map(|d| format!(" (on {d})")).unwrap_or_default();
                println!("  [{:<7}] {:32} | {:?}:{}{host}", a.source, a.label, a.match_type, a.match_value);
            }
        }
        ResponseData::WebPolicy { username, policy: p } => {
            println!("Web filter for {username}: {}", if p.enabled { "ENABLED" } else { "disabled" });
            println!("  DNS server:       {}", p.dns_server.as_deref().unwrap_or("(default)"));
            println!("  Block DoH/DoT:    {}", p.block_doh_dot);
            println!("  Browser policies: {} (safe_search={}, no_incognito={}, no_devtools={})", p.apply_browser_policies, p.force_safe_search, p.disable_incognito, p.disable_devtools);
            if !p.blocked_domains.is_empty() { println!("  Blocked domains:  {}", p.blocked_domains.join(", ")); }
            if !p.allowed_domains.is_empty() { println!("  Allowed domains:  {}", p.allowed_domains.join(", ")); }
        }
        ResponseData::WebRule(r) => {
            println!("Saved website rule [{}] {} ({:?})", r.id, r.domain, r.action);
        }
        ResponseData::WebRules { username, rules } => {
            if rules.is_empty() {
                println!("No website rules for {username}.");
            } else {
                for r in rules {
                    let limit = if r.in_fun_time() { "Fun time".to_string() } else { format!("{:?}m", r.daily_limit_mins) };
                    println!("  [{}] {} | {:?} | limit={limit} | paused_until={:?}", r.id, r.domain, r.action, r.paused_until);
                }
            }
        }
        ResponseData::WebRuleRemoved { rule_id } => println!("Removed website rule {rule_id}"),
        ResponseData::WebActivity { username, domains, visits, .. } => {
            println!("Website activity for {username} ({} domains, {} recent URLs):", domains.len(), visits.len());
            for d in domains.iter().take(20) {
                println!("  {} | {}m | {} visits | {}", d.domain, d.active_secs / 60, d.visits, d.last_url);
            }
        }
        ResponseData::SyncStatus { role, device_id, device_name, hub_url, devices, redirect_hub_url } => {
            println!("Sync role:   {role:?}\nDevice:      {device_name} (id={device_id})");
            if let Some(hub) = hub_url { println!("Hub URL:     {hub}"); }
            if let Some(redir) = redirect_hub_url { println!("Migrating:   redirecting Spokes -> {redir}"); }
            if devices.is_empty() { println!("Peers:       (none)"); } else {
                println!("Peers:");
                for d in devices {
                    let ssh = d.ssh_host.as_deref().or(d.lan_ip.as_deref()).map(|h| format!(" | ssh={h}")).unwrap_or_default();
                    let active = if d.active_users.is_empty() { String::new() } else { format!(" | active=[{}]", d.active_users.join(",")) };
                    let gliff = if d.gliff_ready { " | gliff=ready" } else { "" };
                    println!("  {} ({}) | {} | v{}{ssh}{active}{gliff} | last seen {}", d.device_name, d.device_id, if d.online { "online" } else { "offline" }, d.version, d.last_seen.to_rfc3339());
                }
            }
        }
        ResponseData::SetupStatus(s) => {
            match &s.owner {
                Some(o) => println!("Owner:          {} (@{}, tailscale={})", o.display_name, o.username, o.tailscale_login.as_deref().unwrap_or("none")),
                None => println!("Owner:          UNCLAIMED (run `vesperctl setup claim-owner --enable-tailscale`)"),
            }
            println!("Parent PIN:     {}", if s.pin_configured { "configured" } else { "NOT SET" });
            if !s.co_guardians.is_empty() { println!("Co-Guardians:   {}", s.co_guardians.join(", ")); }
            println!("PAM login gate: {}", if s.pam.installed { format!("enabled ({})", s.pam.target_file.as_deref().unwrap_or("/etc/pam.d")) } else { "not enabled (run `sudo vesperctl setup pam --enable`)".into() });
            let lan_str = if s.web_access.lan_enabled { if s.web_access.lan_urls.is_empty() { "enabled".into() } else { s.web_access.lan_urls.join(", ") } } else { "disabled (loopback only)".into() };
            println!("Enrolled kids:  {}\nLocal console:  {} (LAN: {lan_str})\nTailscale:      installed={} running={} serve_active={}", s.child_count, s.web_access.local_url, s.tailscale.installed, s.tailscale.running, s.tailscale.serve_active);
            if let Some(problem) = s.web_access.lan_problem { println!("{}", lan_problem_text(problem)); }
            if let Some(url) = &s.tailscale.serve_url { println!("Parent PWA URL: {url}"); }
            if !s.candidate_accounts.is_empty() {
                println!("Candidate Linux accounts:");
                for c in &s.candidate_accounts { println!("  {} ({}, uid={})", c.username, c.display_name, c.uid); }
            }
        }
        ResponseData::RemoteStatus(r) => {
            println!("Guardian SSH keys ({}):", r.keys.len());
            if r.keys.is_empty() { println!("  (none — add one with `vesperctl remote key add \"Dad\" ~/.ssh/id_ed25519.pub`)"); }
            for k in &r.keys { println!("  {} | {} | {}...", k.id, k.label, k.public_key.chars().take(42).collect::<String>()); }
            println!("Children:");
            for c in &r.children {
                let viewing = c.active_session.as_ref().map(|s| format!(" | VIEWING ({})", s.guardian_name)).unwrap_or_default();
                println!("  {} ({}) | {}{viewing}", c.display_name, c.username, if c.enabled { "enabled" } else { "disabled" });
                for pc in c.computers.iter().flatten() {
                    let now = if pc.in_use { "in use now" } else if pc.online { "online" } else { "offline" };
                    println!("    {} | {now} | {}", pc.device_name, pc.problem.as_deref().unwrap_or("ready"));
                }
            }
        }
        ResponseData::RemoteKey(k) => println!("Added guardian SSH key {} ({}).", k.id, k.label),
        ResponseData::RemoteKeyRemoved { key_id } => println!("Removed guardian SSH key '{key_id}'."),
        ResponseData::RemoteChildUpdated { username, enabled } => println!("{} Gliff remote screen assist for {username}.", if *enabled { "Enabled" } else { "Disabled" }),
        ResponseData::RemoteSessionRecorded { active, guardian_name } => println!("Remote session {} ({guardian_name}).", if *active { "started" } else { "ended" }),
        ResponseData::MaintStatus(m) => {
            println!("Devices ({}):", m.devices.len());
            for d in &m.devices {
                let role = if d.is_local { "local" } else if d.online { "spoke/online" } else { "spoke/offline" };
                let active = d.active_job_id.as_deref().map(|id| {
                    let waits = m.jobs.iter().any(|j| j.id == id && j.waits_for.is_some());
                    format!(" | {} {id}", if waits { "waiting" } else { "running" })
                }).unwrap_or_default();
                println!("  {} ({}) | {role} | {} ({}) | updates: {} sys, {} flatpak{}{active}", d.device_name, d.device_id, if d.is_omarchy { "Omarchy" } else { d.distro.as_str() }, d.pkg_manager, d.pending_system_updates, d.pending_flatpak_updates, if d.reboot_required { " | REBOOT NEEDED" } else { "" });
            }
            if !m.jobs.is_empty() {
                println!("Recent jobs ({}):", m.jobs.len());
                for j in m.jobs.iter().take(10) {
                    let pkg = j.package_name.as_deref().map(|p| format!(" {p}")).unwrap_or_default();
                    println!("  {} | {:?}{pkg} on {} | {:?} | {}", j.id, j.action, j.device_name, j.status, j.summary.as_deref().unwrap_or(""));
                    if let Some(w) = &j.waits_for {
                        let until = w.until.with_timezone(&chrono::Local).format("%a %H:%M");
                        println!("    waits until {} may use the computer or signs out ({until} at the latest); `vesperctl maint send-now {}` sends it anyway", w.child, j.id);
                    }
                }
            }
        }
        ResponseData::MaintJob(j) => {
            let pkg = j.package_name.as_deref().map(|p| format!(" {p}")).unwrap_or_default();
            println!("Job {} | {:?}{pkg} on {} | status={:?}{}", j.id, j.action, j.device_name, j.status, j.exit_code.map(|c| format!(" exit={c}")).unwrap_or_default());
            if let Some(s) = &j.summary { println!("Summary: {s}"); }
            if !j.log_tail.is_empty() { println!("--- Log ---\n{}", j.log_tail); }
        }
        ResponseData::WebTicket { url, .. } => println!("{url}"),
        ResponseData::HubPairing { hub_url, lan_hub_url, sync_token } => print_hub_pairing(hub_url.as_deref(), lan_hub_url.as_deref(), sync_token, "kids-pc", &[], false),
        ResponseData::SyncDeviceRemoved { device_id } => println!("Removed synced Spoke device '{device_id}'."),
        ResponseData::DeviceChildConfirmed { device_id, username } => println!("'{device_id}' now fully manages {username}."),
        ResponseData::FamilyLockUpdated { locked, count } => println!("{} {count} child account(s).", if *locked { "Paused" } else { "Resumed" }),
        ResponseData::FocusModeUpdated { username, focus } => {
            if focus.active {
                println!("Focus Mode enabled for {username} until {}{}.", focus.until.map_or_else(|| "now".into(), |d| d.to_rfc3339()), if focus.pause_budget { " (play budget paused)" } else { "" });
            } else { println!("Focus Mode ended for {username}."); }
        }
        ResponseData::CoGuardiansUpdated { co_guardians } => println!("Co-Guardians: {}", if co_guardians.is_empty() { "(none)".into() } else { co_guardians.join(", ") }),
        ResponseData::RewardPresetsUpdated { presets } => println!("Updated reward presets: {}", presets.iter().map(|p| format!("{} (+{}m)", p.label, p.minutes)).collect::<Vec<_>>().join(", ")),
        ResponseData::HolidayUpdated { enabled, count } => println!("{} 'No School Today'{} for {count} child account(s).", if *enabled { "Enabled" } else { "Cleared" }, if *enabled { " (weekend schedule)" } else { " override" }),
        ResponseData::ConfigExport(backup) => if let Ok(raw) = serde_json::to_string_pretty(backup) { println!("{raw}"); },
        ResponseData::ConfigImported { children_updated, children_skipped } => println!("Imported Vesper config backup ({children_updated} child account(s) updated, {children_skipped} skipped)."),
        ResponseData::PairCode(info) => {
            if !info.eligible {
                println!("Pairing not active: {}", info.reason.as_deref().unwrap_or("already configured"));
            } else if let Some(code) = &info.code {
                println!("Pair Code: {code}  (expires in ~{}m)", info.expires_in_secs.div_ceil(60));
                if info.discovered_hubs.is_empty() {
                    println!("Discovered Hubs: searching Home Wi-Fi & Tailscale...\nTip: If your Hub is on another subnet, run `vesperctl setup join <hub-url>`.");
                } else {
                    println!("Announcing to Hub(s): {}", info.discovered_hubs.join(", "));
                }
                println!("Open Vesper on your parent PC or phone -> Setup -> 01 · Kid's Computers. If you already clicked Claim there, type this code. Otherwise click Claim, then run this again, because the code changes.");
            } else {
                println!("{}", info.reason.as_deref().unwrap_or("Pair code expired — run `vesperctl setup pair-code --refresh`."));
            }
        }
        ResponseData::UnclaimedDevices { devices } => {
            if devices.is_empty() { println!("No unclaimed Vesper computers discovered right now."); return; }
            println!("Discovered unclaimed computers ({}):", devices.len());
            for d in devices {
                let users = if d.candidate_users.is_empty() { "none".into() } else { d.candidate_users.iter().map(|u| if u.admin { format!("{} (administrator)", u.username) } else { u.username.clone() }).collect::<Vec<_>>().join(", ") };
                println!("  {} ({}) | {} | {} {} | accounts: {users}\n    Approve: vesperctl sync approve {} <6-digit-code>", d.hostname, d.device_id, if d.is_omarchy { "Omarchy" } else { d.distro.as_str() }, d.transport, d.address.as_deref().unwrap_or(""), d.device_id);
            }
        }
        ResponseData::PairingChallenged { device_id } => println!("Sent pairing challenge to '{device_id}'. Enter the 6-digit code shown on its screen OR click Accept on that PC."),
        ResponseData::PairingAccepted { hub_name } => println!("Accepted pairing request from '{hub_name}' — connecting now."),
        ResponseData::PairingRejected => println!("Declined incoming pairing request."),
        ResponseData::PairingApproved { device_id, device_name } => println!("Approved pairing for '{device_name}' ({device_id}). It will finish connecting within a few seconds."),
        ResponseData::FocusWindow(fw) => println!("Added Focus window {} ({}) [{}] pause_budget={}", fw.label, fw.window.format_range(), fw.id, fw.pause_budget),
        ResponseData::FocusWindows { username, windows } => {
            println!("Scheduled Focus windows for {username} ({}):", windows.len());
            for fw in windows {
                println!("  {} | {} | mask=0b{:07b} | pause_budget={} | {}", fw.id, fw.label, fw.day_mask, fw.pause_budget, fw.window.format_range());
            }
        }
        ResponseData::FocusWindowRemoved { window_id } => println!("Removed Focus window {window_id}"),
        ResponseData::TimeBank { username, balance_mins, grant } => {
            if let Some(g) = grant {
                println!("Redeemed {}m from {username}'s earned time bank (balance now {balance_mins}m, grant {})", g.delta_mins, g.id);
            } else {
                println!("Updated {username}'s earned time bank balance to {balance_mins}m");
            }
        }
        ResponseData::MaintBatch { jobs } => {
            if jobs.is_empty() { println!("All machines are already up to date (0 jobs queued)."); }
            else {
                println!("Queued Vesper updates on {} machine(s):", jobs.len());
                for j in jobs { println!("  {} ({}) -> {:?}", j.device_name, j.id, j.status); }
            }
        }
        ResponseData::ReleaseInfo(r) => {
            println!(
                "Vesper: v{} | Latest: {} | Update available: {} | Auto-update: {} (idle-only={}, spokes={})",
                r.current_version,
                r.latest_version.as_deref().unwrap_or("unknown"),
                r.update_available,
                if r.auto_update.enabled { "ON" } else { "OFF" },
                r.auto_update.only_when_idle,
                r.auto_update.include_spokes,
            );
        }
        ResponseData::SpokeUnpaired { children_cleared } => {
            println!("Spoke unpaired from Hub (cleared {children_cleared} synced child account(s)). This machine is now discoverable for fresh pairing.");
        }
        ResponseData::HubMove(stage) => println!("{stage:?}"),
        ResponseData::RootAccess { children } => println!("{children:?}"),
        ResponseData::GuardianTokenCreated { token, record } => {
            println!(
                "Created Guardian API token '{}' (id={}).\nSave this token now — it will not be shown again:\n\n  {token}\n\nConnect a parent desktop with:\n  printf '%s\\n' '{token}' | vesperctl login <hub-url>",
                record.label, record.id
            );
        }
        ResponseData::GuardianTokens { tokens } => {
            if tokens.is_empty() {
                println!("No Guardian API tokens created yet (run `vesperctl token create \"Parent Laptop\"`).");
            } else {
                println!("Guardian API tokens ({}):", tokens.len());
                for t in tokens {
                    let used = t.last_used_at.map_or_else(|| "never".to_string(), |d| d.to_rfc3339());
                    println!("  {} | {} | by {} | created {} | last used {}", t.id, t.label, t.created_by, t.created_at.to_rfc3339(), used);
                }
            }
        }
        ResponseData::SignInResolved { computer, approved } => {
            println!("{} {computer}.", if *approved { "Allowed" } else { "Refused" });
        }
        ResponseData::GuardianTokenRevoked { token_id } => {
            println!("Revoked Guardian API token '{token_id}'.");
        }
        ResponseData::SpokeRedirectUpdated { redirect_hub_url } => {
            match redirect_hub_url {
                Some(url) => println!("Spoke migration redirect active -> {url}\nPaired Spokes will verify connectivity to the new Hub and switch over automatically on their next heartbeat."),
                None => println!("Cleared Spoke migration redirect."),
            }
        }
        ResponseData::SpokeHubUrlUpdated { hub_url } => {
            println!("Updated Spoke Hub URL to {hub_url} (sync triggered immediately).");
        }
        ResponseData::LocalAiAdminStatus(st) => {
            let engine_label = if st.omarchy_local_ai_installed {
                "installed"
            } else if st.host.is_some() {
                "remote-host"
            } else {
                "not-on-hub"
            };
            println!(
                "Omarchy Local AI: hub_engine={} | hub_tailscale={}{}",
                engine_label,
                if st.tailscale_running { "running" } else { "offline" },
                st.tailscale_dns.as_deref().map(|d| format!(" ({d})")).unwrap_or_default(),
            );
            if let Some(ref host) = st.host {
                println!(
                    "Published host: {} ({}) [rev {}] | {} shared text model(s)",
                    host.host,
                    host.dns,
                    host.revision,
                    host.models.len()
                );
                for m in &host.models {
                    println!("  - {} ({}) [{}]", m.name, m.recipe, m.unit);
                }
            } else {
                println!("Published host: none (turn a child on while signed in on the parent computer with the model)");
            }
            for c in &st.children {
                let recipes = if c.policy.allowed_recipes.is_empty() {
                    "all".to_string()
                } else {
                    c.policy.allowed_recipes.join(",")
                };
                println!(
                    "  {} (@{}): {} | recipes={} | harness={:?}{}",
                    c.display_name,
                    c.username,
                    if c.policy.enabled { "ENABLED" } else { "disabled" },
                    recipes,
                    c.policy.preferred_harness,
                    if c.policy.omp_auto_approve { " | omp --auto-approve" } else { "" },
                );
            }
        }
        ResponseData::LocalAiChildUpdated { username, policy } => {
            if policy.enabled {
                let recipes = if policy.allowed_recipes.is_empty() {
                    "all shared models".to_string()
                } else {
                    policy.allowed_recipes.join(", ")
                };
                println!(
                    "Enabled Local AI sharing for {username} ({recipes}, harness={:?}).",
                    policy.preferred_harness
                );
            } else {
                println!("Disabled Local AI sharing for {username}.");
            }
        }
        ResponseData::LocalAiGrant(grant) => {
            if let Some(g) = grant.as_ref() {
                println!(
                    "Authorized Local AI host: {} ({}) [rev {}, {} model(s)]",
                    g.host,
                    g.dns,
                    g.revision,
                    g.models.len()
                );
            } else {
                println!("No Local AI sharing grant for current user.");
            }
        }
    }
}

async fn run_ai_publish(
    transport: &Transport,
    quiet: bool,
    if_published_host: bool,
    as_json: bool,
) -> Result<(), String> {
    let published_host = if if_published_host {
        match send_request(transport, &Request::GetLocalAiAdminStatus).await? {
            Response::Ok { data: ResponseData::LocalAiAdminStatus(st) } => {
                match st.host {
                    Some(h) => Some(h.host),
                    None => {
                        if as_json {
                            println!("{}", json!({ "type": "ok", "skipped": "no_published_host" }));
                        }
                        return Ok(());
                    }
                }
            }
            Response::Error { code, message } => return Err(format!("[{code:?}] {message}")),
            _ => return Err("unexpected daemon response for GetLocalAiAdminStatus".to_string()),
        }
    } else {
        None
    };

    let exported = local_ai::export_local_ai_host()?;
    if let Some(expected_host) = published_host.as_deref()
        && expected_host != exported.host
    {
        if as_json {
            println!("{}", json!({ "type": "ok", "skipped": "different_host", "published_host": expected_host, "local_host": exported.host }));
        }
        return Ok(());
    }

    let resp = send_request(
        transport,
        &Request::PublishLocalAiHost {
            host: exported.host,
            dns: exported.dns,
            key: exported.key,
            models: exported.models,
        },
    )
    .await?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&resp).map_err(|e| e.to_string())?);
        return match resp {
            Response::Ok { .. } => Ok(()),
            Response::Error { message, .. } => Err(message),
        };
    }
    match resp {
        Response::Ok { data } => {
            if !quiet {
                print_human(&data);
            }
            Ok(())
        }
        Response::Error { code, message } => Err(format!("[{code:?}] {message}")),
    }
}

async fn local_ai_admin_status(transport: &Transport) -> Result<LocalAiAdminStatus, String> {
    match send_request(transport, &Request::GetLocalAiAdminStatus).await? {
        Response::Ok { data: ResponseData::LocalAiAdminStatus(st) } => Ok(*st),
        Response::Error { code, message } => Err(format!("[{code:?}] {message}")),
        _ => Err("unexpected daemon response for GetLocalAiAdminStatus".to_string()),
    }
}

/// Makes the parent's switch real on the computer that has the model: shares it, publishes it and starts
/// it once per sign-in. Other computers do nothing. What went wrong goes to the Hub for the console.
async fn run_ai_host(transport: &Transport, as_json: bool) -> Result<(), String> {
    let outcome = host_local_ai(transport).await?;
    if as_json {
        println!("{}", json!({ "type": "ok", "outcome": outcome }));
    } else if let Some(problem) = outcome.problem {
        return Err(problem);
    } else {
        println!("{}", if outcome.hosting { "Sharing this computer's model with the family." } else { "Nothing to share from this computer." });
    }
    Ok(())
}

async fn host_local_ai(transport: &Transport) -> Result<local_ai::HostOutcome, String> {
    let nothing = local_ai::HostOutcome::default();
    let Some(engine) = local_ai::find_binary("omarchy-local-ai") else {
        return Ok(nothing);
    };
    let status = local_ai_admin_status(transport).await?;
    if !status.children.iter().any(|c| c.policy.enabled) {
        local_ai::forget_start();
        return Ok(nothing);
    }
    let Some(model) = local_ai::pick_model(&engine)? else {
        return Ok(nothing);
    };
    let exported = local_ai::export_local_ai_host()?;
    if status.host.as_ref().is_some_and(|h| h.host != exported.host) {
        return Ok(nothing);
    }

    // The key must not cross home Wi-Fi unencrypted unless a parent already chose that with `ai publish`.
    let mut outcome = local_ai::HostOutcome { hosting: true, ..nothing };
    if status.host.is_none() && matches!(transport, Transport::Remote { hub_url, hub_key: None, .. } if !hub_url.starts_with("https://")) {
        outcome.problem = Some(format!(
            "{} signs in to Vesper over home Wi-Fi, which is not encrypted. Sign it in with the Hub's Tailscale address.",
            exported.host
        ));
    } else if let Err(e) = local_ai::share_model(&engine, &model) {
        outcome.needs_operator = e.contains("--operator");
        outcome.problem = Some(if outcome.needs_operator {
            format!("{} needs an administrator password once. Open Vesper in its bar and click Allow Sharing.", exported.host)
        } else {
            format!("{} could not share its model: {e}", exported.host)
        });
    } else {
        // Published before the model loads, which can take minutes, so laptops are ready when it is.
        run_ai_publish(transport, true, false, false).await?;
        if let Err(e) = local_ai::start_once(&engine, &model) {
            outcome.problem = Some(format!("{} could not start its model: {e}", exported.host));
        }
        run_ai_publish(transport, true, false, false).await?;
    }

    let report = LocalAiHostReport {
        host: exported.host,
        tailscale_ip: local_ai::tailscale_ip(),
        problem: outcome.problem.clone(),
    };
    match send_request(transport, &Request::ReportLocalAiHost { report }).await? {
        Response::Ok { .. } => Ok(outcome),
        Response::Error { code, message } => Err(format!("[{code:?}] {message}")),
    }
}

async fn run_ai_apply(transport: &Transport, quiet: bool, as_json: bool) -> Result<(), String> {
    let socket = match transport {
        Transport::Local(sock) => sock.as_path(),
        Transport::Remote { .. } => {
            return Err("`vesperctl ai apply` must talk to the local vesperd Unix socket (cannot fetch child grants over HTTP)".to_string());
        }
    };
    let resp = send_request_local(socket, &Request::GetMyLocalAiGrant).await?;
    let grant = match resp {
        Response::Ok { data: ResponseData::LocalAiGrant(g) } => *g,
        Response::Error { code, message } => return Err(format!("[{code:?}] {message}")),
        _ => return Err("unexpected daemon response for GetMyLocalAiGrant".to_string()),
    };
    let home = local_ai::current_user_home()?;
    let engine = local_ai::find_binary("omarchy-local-ai");
    let harnesses = local_ai::detect_harnesses();
    let outcome = local_ai::apply_local_ai_grant(
        &home,
        grant.as_ref(),
        engine.as_deref(),
        harnesses.pi,
        harnesses.omp,
    )?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&json!({ "type": "ok", "outcome": outcome })).map_err(|e| e.to_string())?);
    } else if !quiet {
        match outcome.action.as_str() {
            "applied" => println!(
                "Applied Local AI sharing from {} ({} model(s), pi={}, omp={}).",
                outcome.host.as_deref().unwrap_or("host"),
                outcome.models,
                outcome.pi_synced,
                outcome.omp_synced,
            ),
            "revoked" => println!(
                "Removed Vesper-managed Local AI pairing ({}).",
                outcome.host.as_deref().unwrap_or("cleaned")
            ),
            _ => println!("Local AI sharing unchanged."),
        }
    }
    Ok(())
}

async fn run_ai_launch(
    transport: &Transport,
    target: &str,
    harness: LocalAiHarness,
    as_json: bool,
) -> Result<(), String> {
    let socket = match transport {
        Transport::Local(sock) => sock.as_path(),
        Transport::Remote { .. } => {
            return Err("`vesperctl ai launch` must talk to the local vesperd Unix socket (cannot fetch child grants over HTTP)".to_string());
        }
    };
    if let Response::Ok { data: ResponseData::Status { managed: true, children, .. } } =
        send_request_local(socket, &Request::GetStatus { username: None }).await?
        && let Some(first) = children.first()
        && !first.access.allowed
    {
        return Err("account is currently locked or outside allowed hours".to_string());
    }

    let grant = match send_request_local(socket, &Request::GetMyLocalAiGrant).await? {
        Response::Ok { data: ResponseData::LocalAiGrant(g) } => {
            g.ok_or_else(|| "Local AI sharing is not enabled for your account".to_string())?
        }
        Response::Error { code, message } => return Err(format!("[{code:?}] {message}")),
        _ => return Err("unexpected daemon response for GetMyLocalAiGrant".to_string()),
    };

    let home = local_ai::current_user_home()?;
    let harnesses = local_ai::detect_harnesses();
    // No engine: its network scan waits 4s on any peer that drops port 443, and neither
    // `omarchy-agent --local-model` nor omp needs it. `ai apply` runs the scan.
    let _ = local_ai::apply_local_ai_grant(
        &home,
        Some(&grant),
        None,
        harnesses.pi,
        harnesses.omp,
    );

    let (bin, args) = local_ai::build_launch_command(
        &grant,
        target,
        harness,
        harnesses.pi,
        harnesses.omp,
        local_ai::find_binary("omarchy-agent").is_some(),
        local_ai::find_binary("omarchy-launch-tui").is_some(),
    )?;

    Command::new(&bin)
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to launch {bin}: {e}"))?;

    if as_json {
        println!("{}", json!({ "type": "ok", "launched": bin, "args": args }));
    } else {
        println!("Launched {target} via {bin}.");
    }
    Ok(())
}

fn run_ai_harnesses(as_json: bool) -> Result<(), String> {
    let h = local_ai::detect_harnesses();
    let home = local_ai::current_user_home()
        .ok()
        .map(|p| p.display().to_string());
    if as_json {
        println!("{}", json!({ "pi": h.pi, "omp": h.omp, "home": home }));
    } else {
        println!("pi: {} | omp: {}", h.pi, h.omp);
    }
    Ok(())
}

/// Adds the login gate to one PAM file, or removes it. Returns the backup's path when the file changed.
fn set_login_gate(pam_file: &Path, backup_dir: &Path, enable: bool) -> Result<Option<PathBuf>, String> {
    // Fedora links these files elsewhere, so change the real file and keep the link.
    let target = std::fs::canonicalize(pam_file).map_err(|e| format!("failed to find {}: {e}", pam_file.display()))?;
    let original = std::fs::read_to_string(&target).map_err(|e| format!("failed to read {} (run with sudo): {e}", target.display()))?;

    let mut lines: Vec<String> = original.lines().map(str::to_string).collect();
    lines.retain(|l| !l.ends_with(LOGIN_GATE_MARKER) && !is_old_login_gate(l));
    if enable {
        // Root skips the rest whatever the list says. After that, only a name on the list goes on to the
        // refusal. `onerr=fail` looks backwards but is right: "fail" means "not on the list", so a missing or
        // broken list lets everyone in. `onerr=succeed` would refuse everyone.
        // Automatic sign-in skips it too, and vesperd locks the child's screen instead: when it is refused, GDM and
        // greetd never show their login screen. greetd uses one service name for automatic and typed sign-in, so
        // GREETD_GATE refuses the typed one, in the `auth` step that automatic sign-in doesn't have. That line
        // must not jump: pam_setcred also walks the `auth` lines, and a jump there breaks automatic sign-in.
        // `systemd-user` starts the background services of someone already let in, and desktops need them.
        const GATE: [&str; 5] = [
            "account [success=4 default=ignore] pam_succeed_if.so quiet uid eq 0",
            "account [success=3 default=ignore] pam_succeed_if.so quiet service in sddm-autologin:gdm-autologin:lightdm-autologin:greetd:omarchy-login:systemd-user",
            "account [success=ignore default=2] pam_listfile.so item=user sense=allow file=/run/vesper/no-login onerr=fail quiet",
            "account optional pam_echo.so Screen time is over for now. Ask a parent for more.",
            "account requisite pam_deny.so",
        ];
        const GREETD_GATE: [&str; 1] = ["auth requisite pam_listfile.so item=user sense=deny file=/run/vesper/no-login onerr=succeed quiet"];
        let (kind, gate) = if pam_file.ends_with("greetd") || pam_file.ends_with("omarchy-login") { ("auth", &GREETD_GATE[..]) } else { ("account", &GATE[..]) };
        // It comes before every other line of its kind: Debian's pam_unix line skips the line after it. Above
        // this comment, Debian's own tool keeps the gate and still updates the rest of the file.
        let is_start = |l: &String| l.starts_with("# here are the per-package modules") || l.trim_start().trim_start_matches('-').starts_with(kind);
        let at = lines.iter().position(is_start).unwrap_or(lines.len());
        lines.splice(at..at, gate.iter().map(|l| format!("{l} {LOGIN_GATE_MARKER}")));
    }
    let updated = format!("{}\n", lines.join("\n"));
    if updated.trim_end() == original.trim_end() { return Ok(None); }

    std::fs::create_dir_all(backup_dir).map_err(|e| format!("failed to create backup dir {}: {e}", backup_dir.display()))?;
    let fname = target.file_name().and_then(|n| n.to_str()).unwrap_or("pam");
    let backup_path = backup_dir.join(format!("{fname}.{}.bak", chrono::Utc::now().format("%Y%m%d%H%M%S")));
    std::fs::write(&backup_path, &original).map_err(|e| format!("failed to write PAM backup {}: {e}", backup_path.display()))?;

    let tmp_path = target.with_extension("vesper-tmp");
    std::fs::write(&tmp_path, &updated).map_err(|e| format!("failed to write {}: {e} (run with sudo)", tmp_path.display()))?;
    // Screen lockers read this file as the user, so keep it readable whatever root's umask is.
    if let Ok(meta) = std::fs::metadata(&target) { let _ = std::fs::set_permissions(&tmp_path, meta.permissions()); }
    std::fs::rename(&tmp_path, &target).map_err(|e| format!("failed to replace {}: {e}", target.display()))?;
    Ok(Some(backup_path))
}

fn run_setup_pam(enable: bool, for_switch: bool, as_json: bool) -> Result<(), String> {
    let files = login_gate_files(Path::new("/etc/pam.d"));
    if files.is_empty() { return Err("no supported PAM account file found in /etc/pam.d".to_string()); }
    // The gate from before the switch refused every locked child, so replacing it keeps doing that.
    let had_old = files.iter().any(|f| std::fs::read_to_string(f).is_ok_and(|raw| raw.lines().any(is_old_login_gate)));
    // vesperd asks again with the gate already in place once a switch is on, which ends that. So does removing it.
    if for_switch && !had_old && (!enable || files.iter().all(|f| has_login_gate(f))) && std::fs::read_to_string(LOGIN_GATE_MODE_FILE).is_ok_and(|m| m.trim() == "old") {
        std::fs::remove_file(LOGIN_GATE_MODE_FILE).map_err(|e| format!("failed to remove {LOGIN_GATE_MODE_FILE}: {e} (run with sudo)"))?;
    }
    if !for_switch || enable && had_old {
        let mode = if for_switch { "old\n" } else if enable { "all\n" } else { "off\n" };
        std::fs::create_dir_all("/etc/vesper").and_then(|()| std::fs::write(LOGIN_GATE_MODE_FILE, mode)).map_err(|e| format!("failed to write {LOGIN_GATE_MODE_FILE}: {e} (run with sudo)"))?;
    }
    let mut results = Vec::new();
    for file in files {
        let backup = set_login_gate(&file, Path::new("/var/lib/vesper/pam-backups"), enable)?;
        if !as_json {
            match &backup {
                None => println!("PAM login gate already {} in {}.", if enable { "enabled" } else { "disabled" }, file.display()),
                Some(bak) => println!("{} Vesper PAM login gate in {}.\nBackup saved to: {}", if enable { "Enabled" } else { "Disabled" }, file.display(), bak.display()),
            }
        }
        results.push((file, backup));
    }
    if as_json {
        let changed = results.iter().any(|(_, backup)| backup.is_some());
        let (target, backup) = &results[0];
        let targets: Vec<_> = results.iter().map(|(file, _)| file).collect();
        println!("{}", serde_json::to_string_pretty(&json!({ "ok": true, "enabled": enable, "changed": changed, "target": target, "targets": targets, "backup": backup })).map_err(|e| e.to_string())?);
    }
    Ok(())
}

fn validate_spoke_name(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 64 || !s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) {
        return Err(format!("invalid --name '{raw}' (use 1-64 characters: letters, digits, ., _, -)"));
    }
    Ok(s.to_string())
}

fn validate_spoke_kid(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    let mut chars = s.chars();
    let ok = chars.next().is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'));
    if s.is_empty() || s.len() > 32 || !ok {
        return Err(format!("invalid --kid Linux username '{raw}' (expected lowercase Linux username like 'alex')"));
    }
    Ok(s.to_string())
}

fn format_pair_spoke_command(hub_url: Option<&str>, lan_hub_url: Option<&str>, sync_token: &str, name: &str, kids: &[String], prefer_lan: bool) -> String {
    let best = if prefer_lan {
        lan_hub_url.or(hub_url).unwrap_or("http://<this-host-lan-ip>:8480")
    } else {
        hub_url.or(lan_hub_url).unwrap_or("https://<this-host>.<your-tailnet>.ts.net:8443")
    };
    let kid_args: String = kids.iter().map(|k| format!(" --kid '{k}'")).collect();
    format!("curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash -s -- --spoke --hub '{best}' --token '{sync_token}' --name '{name}'{kid_args}")
}

fn print_hub_pairing(hub_url: Option<&str>, lan_hub_url: Option<&str>, sync_token: &str, name: &str, kids: &[String], prefer_lan: bool) {
    println!("Sync Hub enabled.");
    if let Some(ts) = hub_url { println!("Tailscale Hub URL: {ts}"); }
    if let Some(lan) = lan_hub_url { println!("LAN Hub URL:       {lan}"); }
    if hub_url.is_none() && lan_hub_url.is_none() {
        println!("Note: Enable Home Wi-Fi (LAN) via `vesperctl setup lan --enable` or Tailscale Serve via `vesperctl setup tailscale` so the kid's machine can reach this Hub.");
    } else if prefer_lan && lan_hub_url.is_none() {
        println!("Note: --lan was requested, but Home Wi-Fi (LAN) is disabled; falling back to Tailscale Hub URL. Run `vesperctl setup lan --enable` to use LAN.");
    }
    println!("\nRun this single command on the kid's computer:\n  {}", format_pair_spoke_command(hub_url, lan_hub_url, sync_token, name, kids, prefer_lan));
    if kids.is_empty() { println!("\nTip: pass --kid <username> (repeatable) to auto-enroll child accounts on the kid's PC."); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_spoke_command_substitutes_name_and_multiple_kids() {
        assert_eq!(
            format_pair_spoke_command(Some("https://hub.example.ts.net:8443"), Some("http://192.168.1.10:8480"), "abcdef0123456789", "alex-laptop", &["alex".into(), "sam".into()], false),
            "curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash -s -- --spoke --hub 'https://hub.example.ts.net:8443' --token 'abcdef0123456789' --name 'alex-laptop' --kid 'alex' --kid 'sam'"
        );
    }

    #[test]
    fn pair_spoke_command_prefers_lan_when_requested() {
        assert_eq!(
            format_pair_spoke_command(Some("https://hub.example.ts.net:8443"), Some("http://192.168.1.10:8480"), "abcdef0123456789", "livingroom-pc", &[], true),
            "curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash -s -- --spoke --hub 'http://192.168.1.10:8480' --token 'abcdef0123456789' --name 'livingroom-pc'"
        );
    }

    #[test]
    fn pair_spoke_validation_rejects_shell_metachars() {
        assert!(validate_spoke_name("alex-laptop_1.local").is_ok());
        assert!(validate_spoke_name("bad name").is_err());
        assert!(validate_spoke_name("bad'name").is_err());
        assert!(validate_spoke_kid("alex_1").is_ok());
        assert!(validate_spoke_kid("Alex").is_err());
        assert!(validate_spoke_kid("alex;rm").is_err());
    }

    #[test]
    fn pam_configure_backs_up_inserts_and_removes_cleanly() {
        let base = std::env::temp_dir().join(format!("vesper-pam-test-{}-{}", std::process::id(), chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
        let (pam_dir, backup_dir) = (base.join("pam.d"), base.join("backups"));
        std::fs::create_dir_all(&pam_dir).unwrap();
        std::fs::write(pam_dir.join("system-auth"), "auth required pam_unix.so\naccount required pam_unix.so\nsession optional pam_systemd.so\n").unwrap();

        // Fedora: both files need the gate, and they are links into another folder.
        let real = base.join("authselect");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("password-auth"), "auth required pam_unix.so\naccount required pam_unix.so\n").unwrap();
        std::os::unix::fs::symlink(real.join("password-auth"), pam_dir.join("password-auth")).unwrap();
        let files = login_gate_files(&pam_dir);
        assert_eq!(files, [pam_dir.join("system-auth"), pam_dir.join("password-auth")]);

        let set = |file: &Path, enable| set_login_gate(file, &backup_dir, enable).expect("set the gate");
        let first_account = |s: &str| s.lines().find(|l| l.trim_start_matches('-').starts_with("account")).unwrap().to_string();
        for file in &files {
            assert!(!has_login_gate(file));
            assert!(set(file, true).expect("backup created").is_file() && has_login_gate(file));
            assert!(first_account(&std::fs::read_to_string(file).unwrap()).contains("pam_succeed_if.so quiet uid eq 0"));
            assert!(set(file, true).is_none(), "enabling twice changes nothing");
        }
        assert!(pam_dir.join("password-auth").is_symlink() && has_login_gate(&real.join("password-auth")));
        for file in &files {
            assert!(set(file, false).expect("backup created").is_file() && !has_login_gate(file));
            std::fs::remove_file(file).unwrap();
        }

        // Debian and Ubuntu: `success=1` skips the next account line, so a gate right after pam_unix
        // would be skipped and every login, root included, would land on pam_deny.
        let comment = "# here are the per-package modules (the \"Primary\" block)\n";
        let debian = format!("# local modules\n{comment}account\t[success=1 new_authtok_reqd=done default=ignore]\tpam_unix.so \naccount\trequisite\t\t\tpam_deny.so\naccount\trequired\t\t\tpam_permit.so\n");
        let common = pam_dir.join("common-account");
        std::fs::write(&common, &debian).unwrap();
        assert_eq!(login_gate_files(&pam_dir), std::slice::from_ref(&common));
        set(&common, true);
        let gated = std::fs::read_to_string(&common).unwrap();
        let (before, after) = gated.split_once(comment).unwrap();
        assert_eq!(before.lines().filter(|l| l.ends_with(LOGIN_GATE_MARKER)).count(), 5);
        assert!(!after.contains(LOGIN_GATE_MARKER));

        // The gate from before the switch is replaced, also where an even older Vesper put it.
        for place in ["account\t[success=1", "account\trequisite"] {
            let old = format!("account    required   pam_exec.so quiet stdout /usr/bin/vesper-pam-check # vesper-pam-gate\n{place}");
            std::fs::write(&common, debian.replacen(place, &old, 1)).unwrap();
            assert!(set(&common, true).is_some());
            assert_eq!(std::fs::read_to_string(&common).unwrap(), gated);
        }
        set(&common, false);
        assert_eq!(std::fs::read_to_string(&common).unwrap(), debian);

        // Omarchy: greetd's own file refuses only a typed sign-in, before the password is asked.
        let greetd = pam_dir.join("greetd");
        let plain = "#%PAM-1.0\nauth required pam_securetty.so\naccount include system-login\n";
        std::fs::write(&greetd, plain).unwrap();
        assert_eq!(login_gate_files(&pam_dir), [common, greetd.clone()]);
        set(&greetd, true);
        let gated: Vec<String> = std::fs::read_to_string(&greetd).unwrap().lines().filter(|l| l.ends_with(LOGIN_GATE_MARKER)).map(str::to_string).collect();
        assert!(gated.len() == 1 && gated[0].starts_with("auth requisite pam_listfile.so") && gated[0].contains("onerr=succeed"), "{gated:?}");
        set(&greetd, false);
        assert_eq!(std::fs::read_to_string(&greetd).unwrap(), plain);

        // Omarchy's sign-in file is left alone while it includes greetd's lines, and gets its own line without them.
        let omarchy = pam_dir.join("omarchy-login");
        std::fs::write(&omarchy, "auth      include      greetd\naccount   include      greetd\n").unwrap();
        assert!(!login_gate_files(&pam_dir).contains(&omarchy));
        let changed = "auth      include      system-login\naccount   include      greetd\n";
        std::fs::write(&omarchy, changed).unwrap();
        assert!(login_gate_files(&pam_dir).contains(&omarchy));
        set(&omarchy, true);
        assert!(std::fs::read_to_string(&omarchy).unwrap().starts_with("auth requisite pam_listfile.so"));
        // It is still found, so it can be taken out, once the include is back.
        let both = std::fs::read_to_string(&omarchy).unwrap().replace("system-login", "greetd");
        std::fs::write(&omarchy, both).unwrap();
        assert!(login_gate_files(&pam_dir).contains(&omarchy));
        set(&omarchy, false);
        assert!(!has_login_gate(&omarchy) && !login_gate_files(&pam_dir).contains(&omarchy));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn parse_limit_mins_handles_unlimited_and_bounds() {
        assert_eq!(parse_limit_mins("unlimited").unwrap(), None);
        assert_eq!(parse_limit_mins("NONE").unwrap(), None);
        assert_eq!(parse_limit_mins("off").unwrap(), None);
        assert_eq!(parse_limit_mins("0").unwrap(), Some(0));
        assert_eq!(parse_limit_mins("120").unwrap(), Some(120));
        assert_eq!(parse_limit_mins("1440").unwrap(), Some(1440));
        assert!(parse_limit_mins("1441").is_err());
        assert!(parse_limit_mins("abc").is_err());
    }

    #[test]
    fn schedule_set_reads_its_limits() {
        let limits = |args: &[&str]| {
            let cli = Cli::try_parse_from(["vesperctl", "schedule", "set", "alex"].iter().chain(args)).unwrap();
            match cli.command {
                Commands::Schedule { action: ScheduleAction::Set { weekday, weekend, .. } } => (weekday, weekend),
                other => panic!("parsed as {other:?}"),
            }
        };
        assert_eq!(limits(&[]), (None, None));
        assert_eq!(limits(&["--weekday", "90", "--weekend", "unlimited"]), (Some(Some(90)), Some(None)));
    }

    #[test]
    fn format_request_eligibility_note_describes_pending_and_cooldown() {
        assert_eq!(format_request_eligibility_note(&RequestEligibility::default()), "");

        let pending = RequestEligibility {
            allowed: false,
            reason: Some(RequestBlockReason::PendingRequest),
            ..Default::default()
        };
        assert_eq!(
            format_request_eligibility_note(&pending),
            " | next request: pending approval"
        );

        let wall_cd = RequestEligibility {
            allowed: false,
            reason: Some(RequestBlockReason::ApprovedCooldown),
            wait_secs: 20 * 60,
            retry_at: Some(chrono::Utc::now() + chrono::Duration::minutes(20)),
            ..Default::default()
        };
        assert_eq!(
            format_request_eligibility_note(&wall_cd),
            " | next request: in 20m (10m before expiry)"
        );

        let usage_cd = RequestEligibility {
            allowed: false,
            reason: Some(RequestBlockReason::ApprovedCooldown),
            wait_secs: 15 * 60,
            retry_at: None,
            ..Default::default()
        };
        assert_eq!(
            format_request_eligibility_note(&usage_cd),
            " | next request: after 15m screen time (10m before expiry)"
        );
    }

    #[test]
    fn client_config_saves_0600_and_transport_precedence_is_strict() {
        let base = std::env::temp_dir().join(format!(
            "vesper-client-cfg-test-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let cfg_path = base.join("vesper/client.json");
        let saved_cfg = ClientConfig {
            hub_url: "https://hub.example.ts.net:8443/".into(),
            token: Some("vsp_tok_secret_1234567890".into()),
            hub_key: Some("sha256//key".into()),
        };
        save_client_config_to(&cfg_path, &saved_cfg).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&cfg_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "client.json must be mode 0600");
        }
        let loaded = load_client_config_from(&cfg_path).expect("loaded config");
        assert_eq!(loaded.hub_url, "https://hub.example.ts.net:8443");
        assert_eq!(loaded.token.as_deref(), Some("vsp_tok_secret_1234567890"));

        // Default status uses saved remote Hub.
        let cli_status = Cli::try_parse_from(["vesperctl", "status"]).unwrap();
        match resolve_transport_with(&cli_status, Some(loaded.clone()), None, None) {
            Transport::Remote { hub_url, token, hub_key } => {
                assert_eq!(hub_url, "https://hub.example.ts.net:8443");
                assert_eq!(hub_key.as_deref(), Some("sha256//key"));
                assert_eq!(token.as_deref(), Some("vsp_tok_secret_1234567890"));
            }
            other => panic!("expected Remote transport, got {other:?}"),
        }

        // --local overrides saved remote Hub.
        let cli_local = Cli::try_parse_from(["vesperctl", "--local", "status"]).unwrap();
        assert!(matches!(
            resolve_transport_with(&cli_local, Some(loaded.clone()), None, None),
            Transport::Local(p) if p.as_os_str() == DEFAULT_CTL_SOCKET
        ));

        // Explicit --socket overrides saved remote Hub.
        let cli_sock = Cli::try_parse_from(["vesperctl", "--socket", "/tmp/custom.sock", "status"]).unwrap();
        assert!(matches!(
            resolve_transport_with(&cli_sock, Some(loaded.clone()), None, None),
            Transport::Local(p) if p.as_os_str() == "/tmp/custom.sock"
        ));

        // Remote parent desktop commands (`ai publish`, `ai status`) use the saved remote Hub.
        let cli_ai_pub = Cli::try_parse_from(["vesperctl", "ai", "publish", "--quiet", "--if-published-host"]).unwrap();
        assert!(matches!(
            resolve_transport_with(&cli_ai_pub, Some(loaded.clone()), None, None),
            Transport::Remote { ref hub_url, .. } if hub_url == "https://hub.example.ts.net:8443"
        ));

        // Strictly local commands (e.g. setup set-hub, setup unpair, ai apply, ai launch) stay on local socket even when logged in.
        let cli_set_hub = Cli::try_parse_from(["vesperctl", "setup", "set-hub", "https://new.ts.net:8443"]).unwrap();
        assert!(matches!(
            resolve_transport_with(&cli_set_hub, Some(loaded.clone()), None, None),
            Transport::Local(_)
        ));
        let cli_ai_apply = Cli::try_parse_from(["vesperctl", "ai", "apply", "--quiet"]).unwrap();
        assert!(matches!(
            resolve_transport_with(&cli_ai_apply, Some(loaded.clone()), None, None),
            Transport::Local(_)
        ));
        let cli_ai_launch = Cli::try_parse_from(["vesperctl", "ai", "launch", "study-pc/qwen3.8-27b-gufo"]).unwrap();
        assert!(matches!(
            resolve_transport_with(&cli_ai_launch, Some(loaded.clone()), None, None),
            Transport::Local(_)
        ));

        for report in [&["vesperctl", "lock-screen", "shown"][..], &["vesperctl", "lock-screen", "waiting", "no-pointer"], &["vesperctl", "tray-running", "0.18.15"]] {
            let env_hub = Some("https://other.ts.net:8443".to_string());
            assert!(matches!(resolve_transport_with(&Cli::try_parse_from(report).unwrap(), Some(loaded.clone()), env_hub, None), Transport::Local(_)), "the tray's report never leaves this computer");
        }

        // Explicit --hub to a different host does NOT leak saved token from the other Hub!
        let cli_other_hub = Cli::try_parse_from(["vesperctl", "--hub", "https://other.ts.net:8443", "status"]).unwrap();
        match resolve_transport_with(&cli_other_hub, Some(loaded), None, None) {
            Transport::Remote { hub_url, token, .. } => {
                assert_eq!(hub_url, "https://other.ts.net:8443");
                assert!(token.is_none(), "saved token for Hub A must never be sent to Hub B");
            }
            other => panic!("expected Remote transport, got {other:?}"),
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn append_console_route_handles_tickets_and_plain_urls() {
        assert_eq!(
            append_console_route("https://hub.example.ts.net:8443", Some("requests")),
            "https://hub.example.ts.net:8443#requests"
        );
        assert_eq!(
            append_console_route("http://192.168.1.50:8480/#ticket=abc123", Some("#settings/access")),
            "http://192.168.1.50:8480/#ticket=abc123&next=settings/access"
        );
        assert_eq!(
            append_console_route("https://hub.example.ts.net:8443/?pc=0.17.1", Some("settings/maint")),
            "https://hub.example.ts.net:8443/?pc=0.17.1#settings/maint"
        );
        assert_eq!(
            append_console_route("https://hub.example.ts.net:8443", Some("bad route;drop")),
            "https://hub.example.ts.net:8443"
        );
    }

    #[test]
    fn status_update_lines_distinguish_nixos_hub_local_pc_and_updatable_spokes() {
        use vesper_common::protocol::{AutoUpdatePolicy, DevicePlatform, OutdatedDeviceInfo};

        let base_rel = |outdated: Vec<OutdatedDeviceInfo>, cur: &str, latest: &str, upd: bool| VesperReleaseInfo {
            current_version: cur.into(),
            latest_version: Some(latest.into()),
            update_available: upd,
            release_url: None,
            source: Some("pkg.deusvult.dev".into()),
            checked_at: None,
            auto_update: AutoUpdatePolicy::default(),
            last_auto_attempted_version: None,
            hub_device_name: Some("Home Hub".into()),
            fleet_checked: true,
            outdated_devices: outdated,
        };

        // 1. Remote parent PC up to date (0.16.0), only NixOS Hub behind (0.15.2)
        let nix_hub = OutdatedDeviceInfo {
            device_id: "hub-1".into(),
            device_name: "Home Hub".into(),
            current_version: "0.15.2".into(),
            is_hub: true,
            online: true,
            platform: DevicePlatform::Linux,
            pkg_manager: "nixos".into(),
            declarative: true,
            can_remote_update: false,
            updating: false,
        };
        let rel_nix_only = base_rel(vec![nix_hub.clone()], "0.15.2", "0.16.0", true);
        let lines = format_status_update_lines(Some(&rel_nix_only), Some("0.15.2"), Some("0.16.0"), true);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("Home Hub (v0.15.2, NixOS)"));
        assert!(lines[0].contains("NixOS config"));
        assert!(!lines[0].contains("maint update-all"), "must not suggest maint update-all for NixOS-only hub");
        assert!(!lines[0].contains("this PC"));
        let docker_hub = OutdatedDeviceInfo { pkg_manager: "docker".into(), ..nix_hub.clone() };
        let lines_docker = format_status_update_lines(Some(&base_rel(vec![docker_hub.clone()], "0.15.2", "0.16.0", true)), Some("0.15.2"), Some("0.16.0"), true);
        assert!(lines_docker[0].contains("Home Hub (v0.15.2, Docker)") && lines_docker[0].contains("docker compose pull"));
        assert!(!lines_docker[0].contains("NixOS") && !lines_docker[0].contains("maint update-all"), "{lines_docker:?}");
        let nix_laptop = OutdatedDeviceInfo { device_id: "nix-1".into(), device_name: "Den Laptop".into(), is_hub: false, ..nix_hub.clone() };
        let lines_both = format_status_update_lines(Some(&base_rel(vec![docker_hub, nix_laptop], "0.15.2", "0.16.0", true)), Some("0.15.2"), Some("0.16.0"), true);
        assert!(lines_both[0].contains("Den Laptop (v0.15.2, NixOS)") && lines_both[0].contains("NixOS config") && lines_both[0].contains("docker compose pull"));

        // 2. Remote parent PC itself behind (0.15.2), Hub already on 0.16.0
        let rel_hub_current = base_rel(vec![], "0.16.0", "0.16.0", false);
        let lines_self = format_status_update_lines(Some(&rel_hub_current), Some("0.16.0"), Some("0.15.2"), true);
        assert_eq!(lines_self.len(), 1);
        assert!(lines_self[0].contains("for this PC (installed v0.15.2)"));
        assert!(!lines_self[0].contains("maint update-all"));

        // 3. Remote parent PC up to date, NixOS Hub + updatable Spoke behind -> suggests maint update-all
        let kid_spoke = OutdatedDeviceInfo {
            device_id: "kid-1".into(),
            device_name: "Kid Laptop".into(),
            current_version: "0.15.2".into(),
            is_hub: false,
            online: true,
            platform: DevicePlatform::Linux,
            pkg_manager: "pacman".into(),
            declarative: false,
            can_remote_update: true,
            updating: false,
        };
        let rel_mixed = base_rel(vec![nix_hub, kid_spoke], "0.15.2", "0.16.0", true);
        let lines_mixed = format_status_update_lines(Some(&rel_mixed), Some("0.15.2"), Some("0.16.0"), true);
        assert_eq!(lines_mixed.len(), 1);
        assert!(lines_mixed[0].contains("Home Hub (v0.15.2, NixOS)"));
        assert!(lines_mixed[0].contains("Kid Laptop (v0.15.2)"));
        assert!(lines_mixed[0].contains("vesperctl maint update-all"));
    }

    #[tokio::test]
    async fn enrich_status_response_synthesizes_fleet_info_from_legacy_nixos_hub() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        use vesper_common::protocol::{AutoUpdatePolicy, DeviceMaintStatus, DevicePlatform, DeviceRecord, MaintOverview};

        // Simulate a legacy v0.15.2 NixOS Hub that does not send fleet_checked/outdated_devices in GetStatus,
        // while responding normally to GetMaintStatus and SyncStatus over POST /api/rpc.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap();
                let req_text = String::from_utf8_lossy(&buf[..n]);
                let resp_json = if req_text.contains("\"get_maint_status\"") {
                    let ov = MaintOverview {
                        devices: vec![
                            DeviceMaintStatus {
                                device_id: "hub-nix".into(),
                                device_name: "Home Hub".into(),
                                is_local: true,
                                online: true,
                                platform: DevicePlatform::Linux,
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
                            },
                            DeviceMaintStatus {
                                device_id: "laptop-1".into(),
                                device_name: "Study Laptop".into(),
                                is_local: false,
                                online: true,
                                platform: DevicePlatform::Linux,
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
                            },
                        ],
                        jobs: vec![],
                        release: None,
                    };
                    serde_json::to_string(&Response::ok(ResponseData::MaintStatus(Box::new(ov)))).unwrap()
                } else {
                    let sync_resp = Response::ok(ResponseData::SyncStatus {
                        role: SyncRole::Hub,
                        device_id: "hub-nix".into(),
                        device_name: "Home Hub".into(),
                        hub_url: None,
                        devices: vec![DeviceRecord {
                            device_id: "laptop-1".into(),
                            device_name: "Study Laptop".into(),
                            role: SyncRole::Spoke,
                            platform: DevicePlatform::Linux,
                            version: "0.16.0".into(),
                            last_seen: chrono::Utc::now(),
                            online: true,
                            ssh_host: None,
                            lan_ip: None,
                            active_users: vec![],
                            local_users: vec![],
                            gliff_ready: false, remote_needs: None, remote_host_key: None,
                            own_key: false,
                            unconfirmed_children: vec![],
                            refused_at: None,
                            refused_reason: None,
                            login_gate: None, sessions_unreadable: false, admin_children: vec![], input_children: vec![], locks_on: None,
                        }],
                        redirect_hub_url: None,
                    });
                    serde_json::to_string(&sync_resp).unwrap()
                };
                let http = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_json.len(),
                    resp_json
                );
                let _ = sock.write_all(http.as_bytes()).await;
            }
        });

        let transport = Transport::Remote {
            hub_url: format!("http://{addr}"),
            token: None,
            hub_key: None,
        };
        let mut status_resp = Response::ok(ResponseData::Status {
            managed: false,
            is_admin: true,
            caller_is_child: false,
            daemon_version: Some("0.15.2".into()),
            client_version: None,
            remote_hub: false,
            moved_to: None,
            children: vec![],
            pending_requests: vec![],
            release: Some(Box::new(VesperReleaseInfo {
                current_version: "0.15.2".into(),
                latest_version: Some("0.16.0".into()),
                update_available: true,
                release_url: None,
                source: Some("pkg.deusvult.dev".into()),
                checked_at: None,
                auto_update: AutoUpdatePolicy::default(),
                last_auto_attempted_version: None,
                hub_device_name: None,
                fleet_checked: false,
                outdated_devices: vec![],
            })),
            local_ai_published: false,
            local_ai_wanted: false,
            phone_can_approve: false,
            reads_pin: false,
        });

        enrich_status_response(&transport, &mut status_resp).await;
        server.await.unwrap();

        match status_resp {
            Response::Ok { data: ResponseData::Status { remote_hub, client_version, release, .. } } => {
                assert!(remote_hub);
                assert_eq!(client_version.as_deref(), Some(env!("CARGO_PKG_VERSION")));
                let rel = release.expect("release present");
                assert!(rel.fleet_checked);
                assert_eq!(rel.hub_device_name.as_deref(), Some("Home Hub"));
                assert_eq!(rel.outdated_devices.len(), 1, "Study Laptop on 0.16.0 must not be flagged outdated");
                assert_eq!(rel.outdated_devices[0].device_name, "Home Hub");
                assert!(rel.outdated_devices[0].declarative);
                assert!(!rel.outdated_devices[0].can_remote_update);
            }
            other => panic!("unexpected enriched status: {other:?}"),
        }
    }
}
