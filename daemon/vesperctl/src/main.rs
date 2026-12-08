use clap::{Parser, Subcommand, ValueEnum};
use vesper_common::{DEFAULT_CTL_SOCKET, DEFAULT_WEB_SOCKET};
use vesper_common::auth::username_is_admin;
use vesper_common::protocol::{
    AppAction, AppMatchType, DaySchedule, GrantKind, MaintAction, PackageSource, Request,
    RequestKind, Response, ResponseData, TimeWindow, WEEKDAY_MASK, WEEKEND_MASK, WebFilterPolicy,
};
use serde_json::json;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

#[derive(Debug, Parser)]
#[command(name = "vesperctl", about = "Manage Vesper screen-time, app limits, DNS filtering, and household rules")]
struct Cli {
    /// Control socket path.
    #[arg(long, global = true, default_value = DEFAULT_CTL_SOCKET)]
    socket: PathBuf,

    /// Emit machine-readable JSON output.
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Ping vesperd and print version + uptime.
    Ping,

    /// Show current screen-time and lock status.
    Status {
        /// Optional child username (omit for all children or self).
        #[arg(long)]
        user: Option<String>,
    },

    /// Stream real-time events as newline-delimited JSON.
    Watch,

    /// Enroll, list, or remove child Linux accounts.
    Kid {
        #[command(subcommand)]
        action: KidAction,
    },

    /// Configure weekday/weekend limits and allowed time windows.
    Schedule {
        #[command(subcommand)]
        action: ScheduleAction,
    },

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
    Lock {
        username: String,
        /// Optional lock duration in minutes (omit for indefinite lock until unlock).
        #[arg(long)]
        minutes: Option<u32>,
    },

    /// Clear a manual lock on a child's account.
    Unlock { username: String },

    /// Pause all managed children at once (e.g. Dinner or Family Time).
    Pause {
        /// Optional pause duration in minutes (omit to pause until `vesperctl resume`).
        #[arg(long)]
        minutes: Option<u32>,
        /// Optional reason recorded in the audit log (e.g. "Dinner").
        #[arg(long)]
        reason: Option<String>,
    },

    /// Resume (unlock) all manually paused children at once.
    Resume,

    /// Start or end Homework / Focus Mode for a child (blocks games & chat while keeping schoolwork open).
    Focus {
        username: String,
        /// Duration in minutes (omit with --off to end Focus Mode early).
        minutes: Option<u32>,
        /// End Focus Mode immediately.
        #[arg(long)]
        off: bool,
        /// Pause daily play-budget burn while Focus Mode is active.
        #[arg(long)]
        pause_budget: bool,
        /// Optional label (e.g. "Homework").
        #[arg(long)]
        reason: Option<String>,
    },

    /// Toggle "No School Today" (uses weekend schedule for today only) for one child or all children.
    Holiday {
        /// Optional child username (omit to toggle for all children).
        username: Option<String>,
        /// Clear the holiday override and return to the regular weekday schedule.
        #[arg(long)]
        off: bool,
    },

    /// Export or import a portable, secret-free JSON backup of household rules and settings.
    Backup {
        #[command(subcommand)]
        action: BackupCliAction,
    },

    /// List, submit, approve, or deny "Ask for more time" requests.
    Requests {
        #[command(subcommand)]
        action: RequestAction,
    },

    /// Manage or verify the Parent PIN (read from stdin, never argv).
    Pin {
        #[command(subcommand)]
        action: PinAction,
    },

    /// Show multi-day screen time report for a child.
    Report {
        username: String,
        #[arg(long, default_value_t = 7)]
        days: u32,
    },

    /// Show recent audit log entries.
    Audit {
        #[arg(long, default_value_t = 30)]
        limit: u32,
    },

    /// Configure per-app, Flatpak, Steam, or category block/limit rules.
    App {
        #[command(subcommand)]
        action: AppCliAction,
    },

    /// Configure per-UID DNS filtering and managed browser policies.
    Web {
        #[command(subcommand)]
        action: WebCliAction,
    },

    /// Show multi-machine Tailnet sync role and connected spoke devices.
    Sync {
        #[command(subcommand)]
        action: SyncCliAction,
    },

    /// Configure or inspect Tailscale Serve for the Parent PWA.
    Tailscale {
        #[command(subcommand)]
        action: TailscaleAction,
    },

    /// Inspect guided setup readiness or run 1-click Tailscale setup via vesperd.
    Setup {
        #[command(subcommand)]
        action: SetupCliAction,
    },

    /// Configure or launch Omarchy Gliff parent screen assist.
    Remote {
        #[command(subcommand)]
        action: RemoteCliAction,
    },

    /// Run system/Omarchy updates, install/remove apps, or reboot this or synced kids' machines.
    Maint {
        #[command(subcommand)]
        action: MaintCliAction,
    },

    /// Run health, isolation, and Tailscale readiness checks.
    Doctor,
}

#[derive(Debug, Subcommand)]
enum RemoteCliAction {
    /// Inspect Gliff / sshd readiness, authorized guardian keys, and per-child remote assist state.
    Status,
    /// Manage authorized Guardian SSH public keys for Gliff screen assist.
    Key {
        #[command(subcommand)]
        action: RemoteKeyAction,
    },
    /// Enable Gliff screen assist for a child account.
    Enable { username: String },
    /// Disable Gliff screen assist for a child account.
    Disable { username: String },
    /// Launch desktop `gliff` to view/assist a child's Omarchy Hyprland session (`<kid>@<host>`).
    View {
        /// SSH target (`<child>@<host>` or `<child>` with `--host`).
        target: String,
        /// Remote hostname or Tailscale DNS name (when `target` is just a username).
        #[arg(long)]
        host: Option<String>,
        /// Video pipeline passed to `gliff` (`gpu` or `cpu`).
        #[arg(long)]
        video: Option<String>,
    },
    /// Internal: called by `vesper-remote-gliff` when a guardian Gliff session connects.
    #[command(hide = true)]
    SessionStart {
        #[arg(long)]
        guardian: String,
        #[arg(long)]
        peer: Option<String>,
    },
    /// Internal: called by `vesper-remote-gliff` when a guardian Gliff session disconnects.
    #[command(hide = true)]
    SessionEnd {
        #[arg(long)]
        guardian: String,
        #[arg(long)]
        peer: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliPackageSource {
    System,
    Flatpak,
}

impl From<CliPackageSource> for PackageSource {
    fn from(v: CliPackageSource) -> Self {
        match v {
            CliPackageSource::System => PackageSource::System,
            CliPackageSource::Flatpak => PackageSource::Flatpak,
        }
    }
}

#[derive(Debug, Subcommand)]
enum MaintCliAction {
    /// Inspect update status, reboot flags, and recent maintenance jobs across all machines.
    Status,
    /// Check for available system and Flatpak updates (non-destructive).
    Check {
        /// Target machine ID or name (defaults to this host).
        #[arg(long)]
        device: Option<String>,
    },
    /// Run an unattended Omarchy / system + Flatpak update.
    Update {
        /// Target machine ID or name (defaults to this host).
        #[arg(long)]
        device: Option<String>,
    },
    /// Install an approved system package (pacman/apt/dnf) or Flatpak app ID.
    Install {
        package: String,
        #[arg(long, value_enum, default_value_t = CliPackageSource::System)]
        source: CliPackageSource,
        /// Target machine ID or name (defaults to this host).
        #[arg(long)]
        device: Option<String>,
    },
    /// Remove a system package or Flatpak app ID.
    Remove {
        package: String,
        #[arg(long, value_enum, default_value_t = CliPackageSource::System)]
        source: CliPackageSource,
        /// Target machine ID or name (defaults to this host).
        #[arg(long)]
        device: Option<String>,
    },
    /// Schedule a clean reboot on this or a synced kid's machine.
    Reboot {
        /// Target machine ID or name (defaults to this host).
        #[arg(long)]
        device: Option<String>,
    },
    /// Show status and output log for a maintenance job.
    Log { job_id: String },
}

#[derive(Debug, Subcommand)]
enum RemoteKeyAction {
    /// Register a Guardian SSH public key (pass key text, path to `.pub` file, or read from stdin).
    Add {
        /// Guardian display name shown in the child's bar when viewing (e.g. "Dad", "Mom").
        label: String,
        /// SSH public key string or path to a `.pub` file (omit to read one line from stdin).
        key: Option<String>,
    },
    /// Remove a registered Guardian SSH public key by ID.
    Remove { key_id: String },
}

#[derive(Debug, Subcommand)]
enum SetupCliAction {
    /// Inspect owner status, Tailscale Serve readiness, Parent PIN, and candidate child accounts.
    Status,
    /// Configure or disable Tailscale Serve via vesperd (no sudo/pkexec needed for wheel/sudo admins).
    Tailscale {
        #[arg(long, default_value_t = 8443)]
        https_port: u16,
        #[arg(long)]
        disable: bool,
    },
    /// Claim this admin account as the household Owner / Primary Guardian (and optionally enable Tailscale Serve).
    ClaimOwner {
        #[arg(long)]
        display_name: Option<String>,
        #[arg(long)]
        tailscale_login: Option<String>,
        #[arg(long)]
        enable_tailscale: bool,
        #[arg(long, default_value_t = 8443)]
        https_port: u16,
    },
    /// Mint a single-use 30-second ticket URL to open the local Guardian Console without typing a PIN.
    WebTicket,
    /// Enable or disable Home Wi-Fi (LAN) TCP access for the Guardian Console.
    Lan {
        /// Enable LAN access (requires a Parent PIN to be configured first).
        #[arg(long, conflicts_with = "disable")]
        enable: bool,
        /// Disable LAN access (keeps loopback 127.0.0.1 only).
        #[arg(long, conflicts_with = "enable")]
        disable: bool,
        /// TCP port for the local/LAN Guardian Console (default 8480).
        #[arg(long)]
        port: Option<u16>,
    },
    /// Enable Hub mode (auto-generating a sync token if needed) and print a 1-line kid machine (Spoke) install command.
    PairSpoke {
        /// Friendly machine name for the kid's computer (e.g. alex-laptop).
        #[arg(long, default_value = "kids-pc")]
        name: String,
        /// Child Linux username(s) to enroll on the kid's machine (repeatable).
        #[arg(long = "kid")]
        kids: Vec<String>,
        /// Prefer the Home Wi-Fi (LAN) Hub URL over Tailscale when both are enabled.
        #[arg(long)]
        lan: bool,
    },
    /// Add or remove secondary Co-Guardian Tailscale logins (e.g. Mom + Dad).
    Guardian {
        #[command(subcommand)]
        action: GuardianCliAction,
    },
    /// Enable or disable the Vesper PAM bedtime/lockout login gate safely (with automatic backup).
    Pam {
        #[arg(long, conflicts_with = "disable")]
        enable: bool,
        #[arg(long, conflicts_with = "enable")]
        disable: bool,
    },
    /// Show (or refresh) this unclaimed computer's 6-digit pairing code to connect it to a parent Hub.
    PairCode {
        /// Generate a fresh 6-digit pairing code and reset the 15-minute pairing window.
        #[arg(long)]
        refresh: bool,
    },
    /// Manually announce this unclaimed computer to a parent Hub URL (fallback when LAN UDP / Tailscale discovery isn't available).
    Join {
        /// Parent Hub URL (e.g. http://192.168.1.10:8480 or https://hub.your-tailnet.ts.net:8443).
        hub_url: String,
    },
}

#[derive(Debug, Subcommand)]
enum GuardianCliAction {
    /// Allow an additional parent's Tailscale login to access the Guardian Console.
    Add { login: String },
    /// Revoke a secondary Co-Guardian Tailscale login.
    Remove { login: String },
}

#[derive(Debug, Subcommand)]
enum BackupCliAction {
    /// Export household rules, schedules, web filters, and presets to JSON (stdout or --output).
    Export {
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Import a previously exported Vesper JSON backup file.
    Import { file: PathBuf },
}

#[derive(Debug, Subcommand)]
enum WebCliAction {
    /// Show the current web & DNS filter policy for a child.
    Show { username: String },
    /// Configure per-UID DNS redirection, DoT/DoH blocking, and optional browser policies.
    Set {
        username: String,
        /// Filtered DNS server IPv4/IPv6 (e.g. 1.1.1.3 or local AdGuard Home IP).
        #[arg(long)]
        dns: Option<String>,
        /// Disable web filtering for this child.
        #[arg(long)]
        disable: bool,
        /// Allow DoT/DoH (by default DoT/DoH bypass is blocked when enabled).
        #[arg(long)]
        allow_doh_dot: bool,
        /// Opt into system-wide managed Chromium/Brave/Firefox browser policies.
        #[arg(long)]
        browser_policies: bool,
        /// Disable SafeSearch in managed browser policies.
        #[arg(long)]
        no_safe_search: bool,
        /// Allow Incognito/Private browsing in managed browser policies.
        #[arg(long)]
        allow_incognito: bool,
        /// Disable browser DevTools in managed browser policies.
        #[arg(long)]
        disable_devtools: bool,
        /// Blocked domain(s), e.g. --block tiktok.com (repeatable).
        #[arg(long = "block")]
        blocked_domains: Vec<String>,
        /// Allowed domain exception(s) (repeatable).
        #[arg(long = "allow")]
        allowed_domains: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
enum SyncCliAction {
    /// Print sync role, device identity, and connected machines.
    Status,
    /// List unclaimed Vesper computers discovered on Home Wi-Fi or Tailscale.
    Unclaimed,
    /// Confirm and pair a discovered unclaimed computer using the 6-digit code shown on it.
    Approve {
        /// Device ID shown by `vesperctl sync unclaimed`.
        device_id: String,
        /// 6-digit pair code shown on the kid's computer (e.g. 482-917 or 482917).
        code: String,
        /// Optional friendly machine name (defaults to the computer's hostname).
        #[arg(long)]
        name: Option<String>,
        /// Child Linux username(s) on that computer to auto-enroll (repeatable).
        #[arg(long = "kid")]
        kids: Vec<String>,
        /// Prefer Home Wi-Fi (LAN) Hub URL over Tailscale when both are enabled.
        #[arg(long)]
        lan: bool,
    },
    /// Remove/unpair a stale Spoke device record from this Hub.
    Remove { device_id: String },
    /// Rotate the Hub sync token (invalidates old tokens and prints a fresh Spoke pairing command).
    RotateToken,
}

#[derive(Debug, Subcommand)]
enum TailscaleAction {
    /// Expose vesperd's root-only Guardian Console Unix socket exclusively on your Tailnet over HTTPS.
    Setup {
        #[arg(long, default_value_t = 8443)]
        https_port: u16,
        #[arg(long, default_value = DEFAULT_WEB_SOCKET)]
        web_socket: PathBuf,
        #[arg(long)]
        dry_run: bool,
    },
    /// Show current `tailscale serve status`.
    Status,
}

#[derive(Debug, Subcommand)]
enum AppCliAction {
    /// Block an app/game (accepts steam:<id>, flatpak:<id>, desktop:<id>, category:<name>, or binary).
    Block {
        username: String,
        target: String,
        #[arg(long)]
        label: Option<String>,
    },
    /// Set a daily time limit in minutes for an app/game/category.
    Limit {
        username: String,
        target: String,
        minutes: u32,
        #[arg(long)]
        label: Option<String>,
    },
    /// Explicitly allow an app/game (overrides broader category limits).
    Allow {
        username: String,
        target: String,
        #[arg(long)]
        label: Option<String>,
    },
    /// List configured app rules for a child.
    List { username: String },
    /// Remove an app rule by ID.
    Remove { rule_id: String },
    /// Show per-app usage and blocked attempts.
    Usage {
        username: String,
        #[arg(long, default_value_t = 7)]
        days: u32,
    },
    /// Discover installed Steam games, Flatpak apps, and desktop apps on this machine.
    Discover,
}

#[derive(Debug, Subcommand)]
enum KidAction {
    Add {
        username: String,
        #[arg(long)]
        display_name: Option<String>,
        /// Explicit UID override (for offline testing).
        #[arg(long)]
        uid: Option<u32>,
    },
    Remove {
        username: String,
    },
    List,
}

#[derive(Debug, Subcommand)]
enum ScheduleAction {
    Show {
        username: String,
    },
    Set {
        username: String,
        /// Weekday daily limit in minutes (omit for unlimited).
        #[arg(long)]
        weekday: Option<u32>,
        /// Weekend daily limit in minutes (defaults to weekday value if omitted).
        #[arg(long)]
        weekend: Option<u32>,
        /// Allowed time window(s) for weekdays, e.g. 07:00-20:00 (repeatable).
        #[arg(long = "window")]
        weekday_windows: Vec<String>,
        /// Allowed time window(s) for weekends (defaults to weekday windows if omitted).
        #[arg(long = "weekend-window")]
        weekend_windows: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliGrantKind {
    ScreenTime,
    DowntimeBypass,
    AppTime,
    AppUnlock,
}

impl From<CliGrantKind> for GrantKind {
    fn from(v: CliGrantKind) -> Self {
        match v {
            CliGrantKind::ScreenTime => GrantKind::ScreenTime,
            CliGrantKind::DowntimeBypass => GrantKind::DowntimeBypass,
            CliGrantKind::AppTime => GrantKind::AppTime,
            CliGrantKind::AppUnlock => GrantKind::AppUnlock,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliRequestKind {
    MoreTime,
    DowntimeBypass,
    UnlockApp,
}

impl From<CliRequestKind> for RequestKind {
    fn from(v: CliRequestKind) -> Self {
        match v {
            CliRequestKind::MoreTime => RequestKind::MoreTime,
            CliRequestKind::DowntimeBypass => RequestKind::DowntimeBypass,
            CliRequestKind::UnlockApp => RequestKind::UnlockApp,
        }
    }
}

#[derive(Debug, Subcommand)]
enum RequestAction {
    List {
        #[arg(long)]
        all: bool,
    },
    Submit {
        minutes: u32,
        #[arg(long, value_enum, default_value_t = CliRequestKind::MoreTime)]
        kind: CliRequestKind,
        #[arg(long)]
        target: Option<String>,
        #[arg(long)]
        note: Option<String>,
    },
    Approve {
        request_id: String,
        #[arg(long)]
        minutes: Option<u32>,
    },
    Deny {
        request_id: String,
    },
}

#[derive(Debug, Subcommand)]
enum PinAction {
    /// Set or rotate the Parent PIN (reads one line from stdin).
    Set,
    /// Unlock a child session with the Parent PIN (reads one line from stdin).
    Unlock {
        #[arg(long, default_value_t = 30)]
        minutes: u32,
        /// Optional child username (for admins unlocking a specific child locally).
        #[arg(long)]
        user: Option<String>,
    },
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let exit_code = match run(cli).await {
        Ok(()) => 0,
        Err(msg) => {
            eprintln!("vesperctl: {msg}");
            1
        }
    };
    std::process::exit(exit_code);
}

async fn run(cli: Cli) -> Result<(), String> {
    if matches!(cli.command, Commands::Doctor) {
        return run_doctor(&cli.socket, cli.json).await;
    }

    if let Commands::Tailscale { action } = cli.command {
        return run_tailscale(action, cli.json);
    }

    if matches!(cli.command, Commands::Watch) {
        return run_watch(&cli.socket).await;
    }

    if let Commands::Remote {
        action: RemoteCliAction::View { target, host, video },
    } = cli.command
    {
        return run_remote_view(&cli.socket, &target, host.as_deref(), video.as_deref()).await;
    }

    if let Commands::Setup {
        action: SetupCliAction::Pam { enable, disable },
    } = cli.command
    {
        if !enable && !disable {
            return Err("specify either --enable or --disable".to_string());
        }
        return run_setup_pam(enable, cli.json);
    }

    let mut pair_spoke_opts: Option<(String, Vec<String>, bool)> = None;
    let mut backup_export_output: Option<PathBuf> = None;
    let req = match cli.command {
        Commands::Ping => Request::Ping,
        Commands::Status { user } => Request::GetStatus { username: user },
        Commands::Kid { action } => match action {
            KidAction::Add {
                username,
                display_name,
                uid,
            } => Request::AddChild {
                username,
                uid,
                display_name,
            },
            KidAction::Remove { username } => Request::RemoveChild { username },
            KidAction::List => Request::ListChildren,
        },
        Commands::Schedule { action } => match action {
            ScheduleAction::Show { username } => Request::GetSchedule { username },
            ScheduleAction::Set {
                username,
                weekday,
                weekend,
                weekday_windows,
                weekend_windows,
            } => {
                let wd_wins = parse_windows(&weekday_windows)?;
                let we_wins = if weekend_windows.is_empty() {
                    wd_wins.clone()
                } else {
                    parse_windows(&weekend_windows)?
                };
                let schedules = vec![
                    DaySchedule {
                        day_mask: WEEKDAY_MASK,
                        daily_limit_mins: weekday,
                        allowed_windows: wd_wins,
                    },
                    DaySchedule {
                        day_mask: WEEKEND_MASK,
                        daily_limit_mins: weekend.or(weekday),
                        allowed_windows: we_wins,
                    },
                ];
                Request::SetSchedule {
                    username,
                    schedules,
                }
            }
        },
        Commands::Grant {
            username,
            minutes,
            kind,
            target,
            reason,
        } => Request::GrantTime {
            username,
            kind: kind.into(),
            minutes,
            target,
            reason,
        },
        Commands::Lock { username, minutes } => Request::LockChild { username, minutes },
        Commands::Unlock { username } => Request::UnlockChild { username },
        Commands::Pause { minutes, reason } => Request::LockAllChildren { minutes, reason },
        Commands::Resume => Request::UnlockAllChildren,
        Commands::Focus {
            username,
            minutes,
            off,
            pause_budget,
            reason,
        } => {
            if !off && minutes.is_none() {
                return Err(
                    "specify focus duration in minutes (e.g. `vesperctl focus alex 45`) or `--off`"
                        .to_string(),
                );
            }
            Request::SetFocusMode {
                username,
                minutes: if off { None } else { minutes },
                pause_budget,
                reason,
            }
        }
        Commands::Holiday { username, off } => Request::SetHolidayToday {
            username,
            enabled: !off,
        },
        Commands::Backup { action } => match action {
            BackupCliAction::Export { output } => {
                backup_export_output = output;
                Request::ExportConfig
            }
            BackupCliAction::Import { file } => {
                let raw = std::fs::read_to_string(&file)
                    .map_err(|e| format!("failed to read {}: {e}", file.display()))?;
                let backup: vesper_common::protocol::ConfigBackup = serde_json::from_str(&raw)
                    .map_err(|e| format!("invalid Vesper backup JSON: {e}"))?;
                Request::ImportConfig {
                    backup: Box::new(backup),
                }
            }
        },
        Commands::Requests { action } => match action {
            RequestAction::List { all } => Request::ListRequests {
                include_resolved: all,
            },
            RequestAction::Submit {
                minutes,
                kind,
                target,
                note,
            } => Request::SubmitRequest {
                kind: kind.into(),
                target,
                requested_mins: minutes,
                note,
            },
            RequestAction::Approve {
                request_id,
                minutes,
            } => Request::ResolveRequest {
                request_id,
                approve: true,
                override_mins: minutes,
            },
            RequestAction::Deny { request_id } => Request::ResolveRequest {
                request_id,
                approve: false,
                override_mins: None,
            },
        },
        Commands::Pin { action } => match action {
            PinAction::Set => {
                let pin = read_pin_from_stdin("Enter new Parent PIN: ")?;
                Request::SetParentPin { pin }
            }
            PinAction::Unlock { minutes, user } => {
                let pin = read_pin_from_stdin("Enter Parent PIN: ")?;
                Request::VerifyPinUnlock {
                    pin,
                    grant_mins: minutes,
                    username: user,
                }
            }
        },
        Commands::Report { username, days } => Request::GetReport { username, days },
        Commands::Audit { limit } => Request::GetAudit { limit },
        Commands::App { action } => match action {
            AppCliAction::Block {
                username,
                target,
                label,
            } => {
                let (mt, mv, default_label) = parse_app_target(&target);
                Request::AddAppRule {
                    username,
                    label: label.unwrap_or(default_label),
                    match_type: mt,
                    match_value: mv,
                    action: AppAction::Block,
                    daily_limit_mins: None,
                }
            }
            AppCliAction::Limit {
                username,
                target,
                minutes,
                label,
            } => {
                let (mt, mv, default_label) = parse_app_target(&target);
                Request::AddAppRule {
                    username,
                    label: label.unwrap_or(default_label),
                    match_type: mt,
                    match_value: mv,
                    action: AppAction::Limit,
                    daily_limit_mins: Some(minutes),
                }
            }
            AppCliAction::Allow {
                username,
                target,
                label,
            } => {
                let (mt, mv, default_label) = parse_app_target(&target);
                Request::AddAppRule {
                    username,
                    label: label.unwrap_or(default_label),
                    match_type: mt,
                    match_value: mv,
                    action: AppAction::Allow,
                    daily_limit_mins: None,
                }
            }
            AppCliAction::List { username } => Request::ListAppRules { username },
            AppCliAction::Remove { rule_id } => Request::RemoveAppRule { rule_id },
            AppCliAction::Usage { username, days } => Request::GetAppUsage { username, days },
            AppCliAction::Discover => Request::DiscoverApps,
        },
        Commands::Web { action } => match action {
            WebCliAction::Show { username } => Request::GetWebPolicy { username },
            WebCliAction::Set {
                username,
                dns,
                disable,
                allow_doh_dot,
                browser_policies,
                no_safe_search,
                allow_incognito,
                disable_devtools,
                blocked_domains,
                allowed_domains,
            } => Request::SetWebPolicy {
                username,
                policy: WebFilterPolicy {
                    enabled: !disable,
                    dns_server: dns,
                    block_doh_dot: !allow_doh_dot,
                    apply_browser_policies: browser_policies,
                    force_safe_search: !no_safe_search,
                    disable_incognito: !allow_incognito,
                    disable_devtools,
                    blocked_domains,
                    allowed_domains,
                },
            },
        },
        Commands::Sync { action } => match action {
            SyncCliAction::Status => Request::SyncStatus,
            SyncCliAction::Unclaimed => Request::ListUnclaimedDevices,
            SyncCliAction::Approve {
                device_id,
                code,
                name,
                kids,
                lan,
            } => Request::ApproveUnclaimedDevice {
                device_id,
                code,
                device_name: name,
                kids,
                prefer_lan: lan,
            },
            SyncCliAction::Remove { device_id } => Request::RemoveSyncDevice { device_id },
            SyncCliAction::RotateToken => Request::RotateSyncToken,
        },
        Commands::Setup { action } => match action {
            SetupCliAction::Status => Request::GetSetupStatus,
            SetupCliAction::Tailscale {
                https_port,
                disable,
            } => Request::ConfigureTailscale {
                https_port,
                disable,
            },
            SetupCliAction::ClaimOwner {
                display_name,
                tailscale_login,
                enable_tailscale,
                https_port,
            } => Request::ClaimOwner {
                display_name,
                tailscale_login,
                pin: None,
                enable_tailscale,
                https_port,
            },
            SetupCliAction::WebTicket => Request::IssueWebTicket,
            SetupCliAction::Lan {
                enable,
                disable,
                port,
            } => {
                if !enable && !disable {
                    return Err("specify either --enable or --disable".to_string());
                }
                Request::SetLanWeb {
                    enabled: enable,
                    port,
                }
            }
            SetupCliAction::PairSpoke { name, kids, lan } => {
                let clean_name = validate_spoke_name(&name)?;
                let mut clean_kids = Vec::with_capacity(kids.len());
                for kid in &kids {
                    clean_kids.push(validate_spoke_kid(kid)?);
                }
                pair_spoke_opts = Some((clean_name, clean_kids, lan));
                Request::PrepareHubPairing
            }
            SetupCliAction::Guardian { action } => match action {
                GuardianCliAction::Add { login } => Request::AddCoGuardian { login },
                GuardianCliAction::Remove { login } => Request::RemoveCoGuardian { login },
            },
            SetupCliAction::PairCode { refresh } => Request::GetPairCode { refresh },
            SetupCliAction::Join { hub_url } => Request::JoinHubManual { hub_url },
            SetupCliAction::Pam { .. } => unreachable!(),
        },
        Commands::Remote { action } => match action {
            RemoteCliAction::Status => Request::GetRemoteStatus,
            RemoteCliAction::Key { action } => match action {
                RemoteKeyAction::Add { label, key } => {
                    let public_key = resolve_ssh_key_input(key)?;
                    Request::AddRemoteKey { label, public_key }
                }
                RemoteKeyAction::Remove { key_id } => Request::RemoveRemoteKey { key_id },
            },
            RemoteCliAction::Enable { username } => Request::SetChildRemote {
                username,
                enabled: true,
            },
            RemoteCliAction::Disable { username } => Request::SetChildRemote {
                username,
                enabled: false,
            },
            RemoteCliAction::SessionStart { guardian, peer } => Request::RemoteSessionStart {
                guardian_name: guardian,
                peer,
            },
            RemoteCliAction::SessionEnd { guardian, peer } => Request::RemoteSessionEnd {
                guardian_name: guardian,
                peer,
            },
            RemoteCliAction::View { .. } => unreachable!(),
        },
        Commands::Maint { action } => match action {
            MaintCliAction::Status => Request::GetMaintStatus,
            MaintCliAction::Check { device } => Request::RunMaintJob {
                device_id: device,
                action: MaintAction::CheckUpdates,
                source: None,
                package_name: None,
            },
            MaintCliAction::Update { device } => Request::RunMaintJob {
                device_id: device,
                action: MaintAction::SystemUpdate,
                source: None,
                package_name: None,
            },
            MaintCliAction::Install {
                package,
                source,
                device,
            } => Request::RunMaintJob {
                device_id: device,
                action: MaintAction::InstallPackage,
                source: Some(source.into()),
                package_name: Some(package),
            },
            MaintCliAction::Remove {
                package,
                source,
                device,
            } => Request::RunMaintJob {
                device_id: device,
                action: MaintAction::RemovePackage,
                source: Some(source.into()),
                package_name: Some(package),
            },
            MaintCliAction::Reboot { device } => Request::RunMaintJob {
                device_id: device,
                action: MaintAction::Reboot,
                source: None,
                package_name: None,
            },
            MaintCliAction::Log { job_id } => Request::GetMaintJobLog { job_id },
        },
        Commands::Doctor | Commands::Watch | Commands::Tailscale { .. } => unreachable!(),
    };

    let resp = send_request(&cli.socket, &req).await?;
    if cli.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&resp).map_err(|e| e.to_string())?
        );
        return match resp {
            Response::Ok { .. } => Ok(()),
            Response::Error { message, .. } => Err(message),
        };
    }

    match resp {
        Response::Ok { data } => {
            if let (Some(out_path), ResponseData::ConfigExport(backup)) =
                (backup_export_output.as_ref(), &data)
            {
                let json_str =
                    serde_json::to_string_pretty(backup).map_err(|e| e.to_string())?;
                std::fs::write(out_path, format!("{json_str}\n"))
                    .map_err(|e| format!("failed to write {}: {e}", out_path.display()))?;
                println!(
                    "Exported Vesper config backup ({} children) to {}.",
                    backup.children.len(),
                    out_path.display()
                );
            } else if let (
                Some((name, kids, prefer_lan)),
                ResponseData::HubPairing {
                    hub_url,
                    lan_hub_url,
                    sync_token,
                },
            ) = (pair_spoke_opts.as_ref(), &data)
            {
                print_hub_pairing(
                    hub_url.as_deref(),
                    lan_hub_url.as_deref(),
                    sync_token,
                    name,
                    kids,
                    *prefer_lan,
                );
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
        Some(v) => {
            let p = Path::new(v.trim());
            if p.is_file() {
                std::fs::read_to_string(p)
                    .map_err(|e| format!("failed to read {}: {e}", p.display()))?
            } else {
                v
            }
        }
        None => {
            let mut buf = String::new();
            io::stdin()
                .lock()
                .read_line(&mut buf)
                .map_err(|e| format!("failed to read SSH public key from stdin: {e}"))?;
            buf
        }
    };
    let line = val
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .ok_or_else(|| "no SSH public key provided".to_string())?;
    Ok(line.to_string())
}

async fn run_remote_view(
    socket: &Path,
    target: &str,
    host: Option<&str>,
    video: Option<&str>,
) -> Result<(), String> {
    let ssh_target = if target.contains('@') {
        target.trim().to_string()
    } else if let Some(h) = host.filter(|h| !h.trim().is_empty()) {
        format!("{}@{}", target.trim(), h.trim())
    } else {
        // Auto-resolve the child's active machine (Spoke or Hub) from vesperd!
        let child_name = target.trim();
        let mut resolved_host: Option<String> = None;
        if let Ok(Response::Ok {
            data: ResponseData::Status { children, .. },
        }) = send_request(
            socket,
            &Request::GetStatus {
                username: Some(child_name.to_string()),
            },
        )
        .await
            && let Some(st) = children.first()
        {
            resolved_host = st.active_ssh_host.clone();
        }
        if resolved_host.is_none()
            && let Ok(Response::Ok {
                data: ResponseData::RemoteStatus(r),
            }) = send_request(socket, &Request::GetRemoteStatus).await
        {
            resolved_host = r.tailscale_host;
        }
        if let Some(h) = resolved_host {
            format!("{child_name}@{h}")
        } else {
            return Err(
                "could not auto-detect active host for child; provide '<child>@<host>' or pass '--host <hostname>'"
                    .to_string(),
            );
        }
    };

    let mut cmd = Command::new("gliff");
    if let Some(v) = video.filter(|v| !v.trim().is_empty()) {
        cmd.arg("--video").arg(v.trim());
    }
    cmd.arg(&ssh_target);
    let status = cmd.status().map_err(|e| {
        format!(
            "failed to launch `gliff` ({e}). Install gliff (included with Omarchy, or https://github.com/omacom/gliff)."
        )
    })?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("gliff exited with status {status}"))
    }
}

fn parse_app_target(target: &str) -> (AppMatchType, String, String) {
    if let Some(rest) = target.strip_prefix("steam:") {
        (
            AppMatchType::SteamAppId,
            rest.trim().to_string(),
            format!("Steam ({})", rest.trim()),
        )
    } else if let Some(rest) = target.strip_prefix("flatpak:") {
        let short = rest.trim().rsplit('.').next().unwrap_or(rest.trim());
        (
            AppMatchType::Flatpak,
            rest.trim().to_string(),
            short.to_string(),
        )
    } else if let Some(rest) = target.strip_prefix("desktop:") {
        let clean = rest.trim().trim_end_matches(".desktop");
        (
            AppMatchType::DesktopId,
            clean.to_string(),
            clean.to_string(),
        )
    } else if let Some(rest) = target.strip_prefix("category:") {
        (
            AppMatchType::Category,
            rest.trim().to_string(),
            format!("Category: {}", rest.trim()),
        )
    } else {
        let clean = target.strip_prefix("bin:").unwrap_or(target).trim();
        (AppMatchType::Binary, clean.to_string(), clean.to_string())
    }
}

fn parse_windows(specs: &[String]) -> Result<Vec<TimeWindow>, String> {
    specs.iter().map(|s| TimeWindow::parse(s)).collect()
}

fn read_pin_from_stdin(prompt: &str) -> Result<String, String> {
    if std::io::IsTerminal::is_terminal(&io::stdin()) {
        eprint!("{prompt}");
        let _ = io::stderr().flush();
    }
    let mut line = String::new();
    io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| format!("failed reading PIN from stdin: {e}"))?;
    let trimmed = line.trim().to_string();
    if trimmed.is_empty() {
        return Err("empty PIN provided on stdin".to_string());
    }
    Ok(trimmed)
}

async fn send_request(socket: &Path, req: &Request) -> Result<Response, String> {
    let mut stream = UnixStream::connect(socket)
        .await
        .map_err(|e| format!("failed to connect to {}: {e}", socket.display()))?;
    let mut line = serde_json::to_string(req).map_err(|e| e.to_string())?;
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .await
        .map_err(|e| format!("write error: {e}"))?;
    stream.flush().await.map_err(|e| format!("flush error: {e}"))?;

    let mut reader = BufReader::new(stream);
    let mut resp_line = String::new();
    reader
        .read_line(&mut resp_line)
        .await
        .map_err(|e| format!("read error: {e}"))?;
    if resp_line.is_empty() {
        return Err("daemon closed connection without responding".to_string());
    }
    serde_json::from_str(&resp_line).map_err(|e| format!("invalid response JSON: {e}"))
}

async fn run_watch(socket: &Path) -> Result<(), String> {
    let mut stream = UnixStream::connect(socket)
        .await
        .map_err(|e| format!("failed to connect to {}: {e}", socket.display()))?;
    let mut line =
        serde_json::to_string(&Request::SubscribeEvents).map_err(|e| e.to_string())?;
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .await
        .map_err(|e| format!("write error: {e}"))?;
    stream.flush().await.map_err(|e| format!("flush error: {e}"))?;

    let mut reader = BufReader::new(stream);
    let mut buf = String::new();
    loop {
        buf.clear();
        let n = reader
            .read_line(&mut buf)
            .await
            .map_err(|e| format!("stream read error: {e}"))?;
        if n == 0 {
            break;
        }
        print!("{buf}");
        let _ = io::stdout().flush();
    }
    Ok(())
}

fn run_tailscale(action: TailscaleAction, as_json: bool) -> Result<(), String> {
    match action {
        TailscaleAction::Setup {
            https_port,
            web_socket,
            dry_run,
        } => {
            let target = format!("unix:{}", web_socket.display());
            let args = vec![
                "serve".to_string(),
                "--bg".to_string(),
                format!("--https={https_port}"),
                target.clone(),
            ];
            if dry_run {
                let cmd_str = format!("tailscale {}", args.join(" "));
                if as_json {
                    println!("{}", json!({ "dry_run": true, "command": cmd_str }));
                } else {
                    println!("Dry run: {cmd_str}");
                }
                return Ok(());
            }
            let output = Command::new("tailscale")
                .args(&args)
                .output()
                .map_err(|e| format!("failed to run tailscale serve: {e}"))?;
            if !output.status.success() {
                return Err(format!(
                    "tailscale serve failed: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ));
            }
            if as_json {
                println!(
                    "{}",
                    json!({
                        "ok": true,
                        "https_port": https_port,
                        "target": target,
                        "stdout": String::from_utf8_lossy(&output.stdout).trim()
                    })
                );
            } else {
                println!("Tailscale Serve configured on HTTPS port {https_port} -> {target}");
                let out = String::from_utf8_lossy(&output.stdout);
                if !out.trim().is_empty() {
                    println!("{}", out.trim());
                }
            }
            Ok(())
        }
        TailscaleAction::Status => {
            let mut cmd = Command::new("tailscale");
            cmd.args(["serve", "status"]);
            if as_json {
                cmd.arg("--json");
            }
            let output = cmd
                .output()
                .map_err(|e| format!("failed to run tailscale serve status: {e}"))?;
            if !output.status.success() {
                return Err(format!(
                    "tailscale serve status failed: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ));
            }
            print!("{}", String::from_utf8_lossy(&output.stdout));
            Ok(())
        }
    }
}

async fn run_doctor(socket: &Path, as_json: bool) -> Result<(), String> {
    let mut checks = Vec::new();

    // 1. Daemon reachability
    let daemon_ok = matches!(
        send_request(socket, &Request::Ping).await,
        Ok(Response::Ok {
            data: ResponseData::Pong { .. }
        })
    );
    checks.push(json!({
        "name": "vesperd_socket",
        "ok": daemon_ok,
        "detail": if daemon_ok {
            format!("reachable at {}", socket.display())
        } else {
            format!("not reachable at {}", socket.display())
        }
    }));

    // 2. Child non-wheel isolation check (when daemon is reachable)
    if let Ok(Response::Ok {
        data: ResponseData::Children { children },
    }) = send_request(socket, &Request::ListChildren).await
    {
        for child in children {
            let is_admin = username_is_admin(&child.username).unwrap_or(false);
            checks.push(json!({
                "name": format!("child_isolation:{}", child.username),
                "ok": !is_admin,
                "detail": if is_admin {
                    format!("WARNING: {} is in wheel/sudo/vesper-admin!", child.username)
                } else {
                    format!("{} is isolated (non-admin)", child.username)
                }
            }));
        }
    }

    // 3. NTP / clock sync check
    let ntp_ok = Command::new("timedatectl")
        .args(["show", "-p", "NTPSynchronized", "--value"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "yes")
        .unwrap_or(false);
    checks.push(json!({
        "name": "ntp_sync",
        "ok": ntp_ok,
        "detail": if ntp_ok { "system clock synchronized via NTP" } else { "NTP sync not confirmed" }
    }));

    // 4. Tailscale availability
    let ts_ok = Command::new("tailscale")
        .arg("version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    checks.push(json!({
        "name": "tailscale_cli",
        "ok": ts_ok,
        "detail": if ts_ok { "tailscale installed (ready for tailscale serve)" } else { "tailscale binary not found" }
    }));

    // 5. PAM login gate check
    let pam_info = probe_pam_file_in(Path::new("/etc/pam.d"));
    checks.push(json!({
        "name": "pam_login_gate",
        "ok": pam_info.0,
        "detail": if pam_info.0 {
            format!("vesper-pam-check active in {}", pam_info.1.as_deref().unwrap_or("/etc/pam.d"))
        } else {
            format!(
                "not enabled yet (run `sudo vesperctl setup pam --enable` to block bedtime TTY/DM logins; target: {})",
                pam_info.1.as_deref().unwrap_or("none found")
            )
        }
    }));

    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "checks": checks }))
                .map_err(|e| e.to_string())?
        );
    } else {
        for c in &checks {
            let mark = if c["ok"].as_bool().unwrap_or(false) {
                "OK  "
            } else {
                "WARN"
            };
            println!(
                "[{mark}] {:26} {}",
                c["name"].as_str().unwrap_or(""),
                c["detail"].as_str().unwrap_or("")
            );
        }
    }
    Ok(())
}

fn fmt_secs(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    if h > 0 {
        format!("{h}h {m:02}m")
    } else {
        format!("{m}m")
    }
}

fn print_human(data: &ResponseData) {
    match data {
        ResponseData::Pong {
            version,
            uptime_secs,
        } => println!("vesperd {version} (uptime {uptime_secs}s)"),
        ResponseData::Status {
            managed, children, ..
        } => {
            if !managed || children.is_empty() {
                println!("No managed child accounts.");
                return;
            }
            for st in children {
                let state = if !st.access.allowed {
                    format!(
                        "BLOCKED ({:?})",
                        st.access
                            .lock_reason
                            .as_ref()
                            .map(|r| format!("{r:?}"))
                            .unwrap_or_default()
                    )
                } else if !st.online {
                    "offline".to_string()
                } else if st.session_locked {
                    "locked".to_string()
                } else if st.idle {
                    "idle".to_string()
                } else {
                    "active".to_string()
                };
                let rem = st
                    .access
                    .remaining_secs
                    .map(fmt_secs)
                    .unwrap_or_else(|| "unlimited".to_string());
                println!(
                    "{} ({}) | {} | used {} | remaining {} | pending requests: {}",
                    st.child.display_name,
                    st.child.username,
                    state,
                    fmt_secs(st.access.active_secs_today),
                    rem,
                    st.pending_requests
                );
            }
        }
        ResponseData::Child(c) => {
            println!("{} (username={}, uid={})", c.display_name, c.username, c.uid);
        }
        ResponseData::Children { children } => {
            if children.is_empty() {
                println!("No enrolled children.");
            }
            for c in children {
                println!("{} (username={}, uid={})", c.display_name, c.username, c.uid);
            }
        }
        ResponseData::Removed { username } => println!("Removed child '{username}'."),
        ResponseData::Schedules {
            username,
            schedules,
        } => {
            println!("Schedules for {username}:");
            for s in schedules {
                let limit = s
                    .daily_limit_mins
                    .map(|m| format!("{m}m"))
                    .unwrap_or_else(|| "unlimited".to_string());
                let wins = if s.allowed_windows.is_empty() {
                    "all day".to_string()
                } else {
                    s.allowed_windows
                        .iter()
                        .map(|w| w.format_range())
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                println!("  mask=0b{:07b} | limit={} | windows={}", s.day_mask, limit, wins);
            }
        }
        ResponseData::Grant(g) => {
            println!(
                "Granted {:?} +{}m (id={}, expires={})",
                g.kind,
                g.delta_mins,
                g.id,
                g.expires_at.to_rfc3339()
            );
        }
        ResponseData::Request(r) => {
            println!(
                "Request {} | {} | {:?} +{}m | {:?}",
                r.id, r.username, r.kind, r.requested_mins, r.status
            );
        }
        ResponseData::Requests { requests } => {
            if requests.is_empty() {
                println!("No requests.");
            }
            for r in requests {
                println!(
                    "{} | {} | {:?} +{}m | {:?} | {}",
                    r.id,
                    r.username,
                    r.kind,
                    r.requested_mins,
                    r.status,
                    r.note.as_deref().unwrap_or("")
                );
            }
        }
        ResponseData::PinUpdated => println!("Parent PIN updated."),
        ResponseData::PinUnlocked { grant } => {
            println!("Session unlocked (+{}m granted).", grant.delta_mins);
        }
        ResponseData::Report(rep) => {
            println!(
                "Report for {} ({}) — total active: {}",
                rep.child.display_name,
                rep.child.username,
                fmt_secs(rep.total_active_secs)
            );
            for d in &rep.days {
                println!(
                    "  {} | active {:>7} | idle {:>7} | bonus +{}m",
                    d.date,
                    fmt_secs(d.active_secs),
                    fmt_secs(d.idle_secs),
                    d.bonus_mins
                );
            }
        }
        ResponseData::Audit { entries } => {
            for e in entries {
                println!(
                    "[{}] {:?} {} {} — {}",
                    e.timestamp.to_rfc3339(),
                    e.severity,
                    e.actor,
                    e.action,
                    e.details
                );
            }
        }
        ResponseData::Login(d) => {
            println!(
                "managed={} allowed={} message={}",
                d.managed,
                d.allowed,
                d.message.as_deref().unwrap_or("ok")
            );
        }
        ResponseData::Subscribed => println!("Subscribed."),
        ResponseData::AppRule(r) => {
            let lim = r
                .daily_limit_mins
                .map(|m| format!(" ({m}m/day)"))
                .unwrap_or_default();
            println!(
                "Rule {} | {} | {:?} {:?}:{}{}",
                r.id, r.label, r.action, r.match_type, r.match_value, lim
            );
        }
        ResponseData::AppRules { username, rules } => {
            println!("App rules for {username}:");
            if rules.is_empty() {
                println!("  (none)");
            }
            for r in rules {
                let lim = r
                    .daily_limit_mins
                    .map(|m| format!(" | limit {}m/day", m))
                    .unwrap_or_default();
                println!(
                    "  {} | {} | {:?} | {:?}:{}{}",
                    r.id, r.label, r.action, r.match_type, r.match_value, lim
                );
            }
        }
        ResponseData::AppRuleRemoved { rule_id } => println!("Removed app rule '{rule_id}'."),
        ResponseData::AppUsage { username, days } => {
            println!("App usage for {username}:");
            if days.is_empty() {
                println!("  (no recorded app usage)");
            }
            for d in days {
                println!(
                    "  {} | {:24} | active {:>7} | blocked {}",
                    d.date,
                    d.app_label,
                    fmt_secs(d.active_secs),
                    d.blocked_attempts
                );
            }
        }
        ResponseData::InstalledApps { apps } => {
            println!("Discovered {} installed apps/games:", apps.len());
            for a in apps {
                let host_tag = a
                    .device_name
                    .as_deref()
                    .map(|d| format!(" (on {d})"))
                    .unwrap_or_default();
                println!(
                    "  [{:<7}] {:32} | {:?}:{}{}",
                    a.source, a.label, a.match_type, a.match_value, host_tag
                );
            }
        }
        ResponseData::WebPolicy { username, policy } => {
            println!(
                "Web filter for {username}: {}",
                if policy.enabled { "ENABLED" } else { "disabled" }
            );
            println!(
                "  DNS server:       {}",
                policy.dns_server.as_deref().unwrap_or("(default)")
            );
            println!("  Block DoH/DoT:    {}", policy.block_doh_dot);
            println!(
                "  Browser policies: {} (safe_search={}, no_incognito={}, no_devtools={})",
                policy.apply_browser_policies,
                policy.force_safe_search,
                policy.disable_incognito,
                policy.disable_devtools
            );
            if !policy.blocked_domains.is_empty() {
                println!("  Blocked domains:  {}", policy.blocked_domains.join(", "));
            }
            if !policy.allowed_domains.is_empty() {
                println!("  Allowed domains:  {}", policy.allowed_domains.join(", "));
            }
        }
        ResponseData::SyncStatus {
            role,
            device_id,
            device_name,
            hub_url,
            devices,
        } => {
            println!("Sync role:   {:?}", role);
            println!("Device:      {} (id={})", device_name, device_id);
            if let Some(hub) = hub_url {
                println!("Hub URL:     {hub}");
            }
            if devices.is_empty() {
                println!("Peers:       (none)");
            } else {
                println!("Peers:");
                for d in devices {
                    let st = if d.online { "online" } else { "offline" };
                    let ssh = d
                        .ssh_host
                        .as_deref()
                        .or(d.lan_ip.as_deref())
                        .map(|h| format!(" | ssh={h}"))
                        .unwrap_or_default();
                    let active = if d.active_users.is_empty() {
                        String::new()
                    } else {
                        format!(" | active=[{}]", d.active_users.join(","))
                    };
                    let gliff = if d.gliff_ready { " | gliff=ready" } else { "" };
                    println!(
                        "  {} ({}) | {} | v{}{}{}{} | last seen {}",
                        d.device_name,
                        d.device_id,
                        st,
                        d.version,
                        ssh,
                        active,
                        gliff,
                        d.last_seen.to_rfc3339()
                    );
                }
            }
        }
        ResponseData::SetupStatus(s) => {
            if let Some(o) = &s.owner {
                println!(
                    "Owner:          {} (@{}, tailscale={})",
                    o.display_name,
                    o.username,
                    o.tailscale_login.as_deref().unwrap_or("none")
                );
            } else {
                println!("Owner:          UNCLAIMED (run `vesperctl setup claim-owner --enable-tailscale`)");
            }
            println!("Parent PIN:     {}", if s.pin_configured { "configured" } else { "NOT SET" });
            if !s.co_guardians.is_empty() {
                println!("Co-Guardians:   {}", s.co_guardians.join(", "));
            }
            println!(
                "PAM login gate: {}",
                if s.pam.installed {
                    format!(
                        "enabled ({})",
                        s.pam.target_file.as_deref().unwrap_or("/etc/pam.d")
                    )
                } else {
                    "not enabled (run `sudo vesperctl setup pam --enable`)".to_string()
                }
            );
            println!("Enrolled kids:  {}", s.child_count);
            println!(
                "Local console:  {} (LAN: {})",
                s.web_access.local_url,
                if s.web_access.lan_enabled {
                    if s.web_access.lan_urls.is_empty() {
                        "enabled".to_string()
                    } else {
                        s.web_access.lan_urls.join(", ")
                    }
                } else {
                    "disabled (loopback only)".to_string()
                }
            );
            println!(
                "Tailscale:      installed={} running={} serve_active={}",
                s.tailscale.installed, s.tailscale.running, s.tailscale.serve_active
            );
            if let Some(url) = &s.tailscale.serve_url {
                println!("Parent PWA URL: {url}");
            }
            if !s.candidate_accounts.is_empty() {
                println!("Candidate Linux accounts:");
                for c in &s.candidate_accounts {
                    println!("  {} ({}, uid={})", c.username, c.display_name, c.uid);
                }
            }
        }
        ResponseData::RemoteStatus(r) => {
            println!(
                "Gliff server:   {}",
                if r.gliff_server_installed { "installed" } else { "NOT FOUND (recommended: install gliff / Omarchy)" }
            );
            println!(
                "SSH daemon:     {} | sshd drop-in: {}",
                if r.sshd_active { "active" } else { "inactive" },
                if r.sshd_config_installed { "installed" } else { "missing (/etc/ssh/sshd_config.d/90-vesper-remote.conf)" }
            );
            if let Some(host) = &r.tailscale_host {
                println!("Tailscale host: {host}");
            }
            println!("Guardian SSH keys ({}):", r.keys.len());
            if r.keys.is_empty() {
                println!("  (none — add one with `vesperctl remote key add \"Dad\" ~/.ssh/id_ed25519.pub`)");
            }
            for k in &r.keys {
                let preview: String = k.public_key.chars().take(42).collect();
                println!("  {} | {} | {}...", k.id, k.label, preview);
            }
            println!("Children:");
            for c in &r.children {
                let st = if c.enabled { "enabled" } else { "disabled" };
                let viewing = c
                    .active_session
                    .as_ref()
                    .map(|s| format!(" | VIEWING ({})", s.guardian_name))
                    .unwrap_or_default();
                let cmd_hint = if c.enabled {
                    r.tailscale_host
                        .as_deref()
                        .map(|h| format!(" -> gliff {}@{h}", c.username))
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                println!("  {} ({}) | {}{}{}", c.display_name, c.username, st, viewing, cmd_hint);
            }
        }
        ResponseData::RemoteKey(k) => {
            println!("Added guardian SSH key {} ({}).", k.id, k.label);
        }
        ResponseData::RemoteKeyRemoved { key_id } => {
            println!("Removed guardian SSH key '{key_id}'.");
        }
        ResponseData::RemoteChildUpdated { username, enabled } => {
            println!(
                "{} Gliff remote screen assist for {username}.",
                if *enabled { "Enabled" } else { "Disabled" }
            );
        }
        ResponseData::RemoteSessionRecorded {
            active,
            guardian_name,
        } => {
            println!(
                "Remote session {} ({guardian_name}).",
                if *active { "started" } else { "ended" }
            );
        }
        ResponseData::MaintStatus(m) => {
            println!("Devices ({}):", m.devices.len());
            for d in &m.devices {
                let role = if d.is_local {
                    "local"
                } else if d.online {
                    "spoke/online"
                } else {
                    "spoke/offline"
                };
                let om = if d.is_omarchy { "Omarchy" } else { d.distro.as_str() };
                let reboot = if d.reboot_required { " | REBOOT NEEDED" } else { "" };
                let active = d
                    .active_job_id
                    .as_deref()
                    .map(|id| format!(" | running {id}"))
                    .unwrap_or_default();
                println!(
                    "  {} ({}) | {} | {} ({}) | updates: {} sys, {} flatpak{}{}",
                    d.device_name,
                    d.device_id,
                    role,
                    om,
                    d.pkg_manager,
                    d.pending_system_updates,
                    d.pending_flatpak_updates,
                    reboot,
                    active
                );
            }
            if !m.jobs.is_empty() {
                println!("Recent jobs ({}):", m.jobs.len());
                for j in m.jobs.iter().take(10) {
                    let pkg = j
                        .package_name
                        .as_deref()
                        .map(|p| format!(" {p}"))
                        .unwrap_or_default();
                    println!(
                        "  {} | {:?}{} on {} | {:?} | {}",
                        j.id,
                        j.action,
                        pkg,
                        j.device_name,
                        j.status,
                        j.summary.as_deref().unwrap_or("")
                    );
                }
            }
        }
        ResponseData::MaintJob(j) => {
            let pkg = j
                .package_name
                .as_deref()
                .map(|p| format!(" {p}"))
                .unwrap_or_default();
            println!(
                "Job {} | {:?}{} on {} | status={:?}{}",
                j.id,
                j.action,
                pkg,
                j.device_name,
                j.status,
                j.exit_code.map(|c| format!(" exit={c}")).unwrap_or_default()
            );
            if let Some(s) = &j.summary {
                println!("Summary: {s}");
            }
            if !j.log_tail.is_empty() {
                println!("--- Log ---\n{}", j.log_tail);
            }
        }
        ResponseData::WebTicket { url, .. } => {
            println!("{url}");
        }
        ResponseData::HubPairing {
            hub_url,
            lan_hub_url,
            sync_token,
        } => {
            print_hub_pairing(
                hub_url.as_deref(),
                lan_hub_url.as_deref(),
                sync_token,
                "kids-pc",
                &[],
                false,
            );
        }
        ResponseData::SyncDeviceRemoved { device_id } => {
            println!("Removed synced Spoke device '{device_id}'.");
        }
        ResponseData::FamilyLockUpdated { locked, count } => {
            if *locked {
                println!("Paused {count} child account(s).");
            } else {
                println!("Resumed {count} child account(s).");
            }
        }
        ResponseData::FocusModeUpdated { username, focus } => {
            if focus.active {
                let until_s = focus
                    .until
                    .map(|dt| dt.to_rfc3339())
                    .unwrap_or_else(|| "now".to_string());
                let pause_note = if focus.pause_budget {
                    " (play budget paused)"
                } else {
                    ""
                };
                println!("Focus Mode enabled for {username} until {until_s}{pause_note}.");
            } else {
                println!("Focus Mode ended for {username}.");
            }
        }
        ResponseData::CoGuardiansUpdated { co_guardians } => {
            if co_guardians.is_empty() {
                println!("Co-Guardians: (none)");
            } else {
                println!("Co-Guardians: {}", co_guardians.join(", "));
            }
        }
        ResponseData::RewardPresetsUpdated { presets } => {
            let labels: Vec<String> = presets
                .iter()
                .map(|p| format!("{} (+{}m)", p.label, p.minutes))
                .collect();
            println!("Updated reward presets: {}", labels.join(", "));
        }
        ResponseData::HolidayUpdated { enabled, count } => {
            if *enabled {
                println!(
                    "Enabled 'No School Today' (weekend schedule) for {count} child account(s)."
                );
            } else {
                println!(
                    "Cleared 'No School Today' override for {count} child account(s)."
                );
            }
        }
        ResponseData::ConfigExport(backup) => {
            if let Ok(raw) = serde_json::to_string_pretty(backup) {
                println!("{raw}");
            }
        }
        ResponseData::ConfigImported {
            children_updated,
            children_skipped,
        } => {
            println!(
                "Imported Vesper config backup ({children_updated} child account(s) updated, {children_skipped} skipped)."
            );
        }
        ResponseData::PairCode(info) => {
            if !info.eligible {
                println!(
                    "Pairing not active: {}",
                    info.reason.as_deref().unwrap_or("already configured")
                );
            } else if let Some(code) = &info.code {
                let mins = info.expires_in_secs.div_ceil(60);
                println!("Pair Code: {code}  (expires in ~{mins}m)");
                if info.discovered_hubs.is_empty() {
                    println!("Discovered Hubs: searching Home Wi-Fi & Tailscale...");
                    println!("Tip: If your Hub is on another subnet, run `vesperctl setup join <hub-url>`.");
                } else {
                    println!("Announcing to Hub(s): {}", info.discovered_hubs.join(", "));
                }
                println!("Open Vesper on your parent PC or phone -> Setup -> Multi-Machine Sync -> Connect.");
            } else {
                println!(
                    "{}",
                    info.reason
                        .as_deref()
                        .unwrap_or("Pair code expired — run `vesperctl setup pair-code --refresh`.")
                );
            }
        }
        ResponseData::UnclaimedDevices { devices } => {
            if devices.is_empty() {
                println!("No unclaimed Vesper computers discovered right now.");
            } else {
                println!("Discovered unclaimed computers ({}):", devices.len());
                for d in devices {
                    let os = if d.is_omarchy { "Omarchy" } else { d.distro.as_str() };
                    let users: Vec<&str> =
                        d.candidate_users.iter().map(|u| u.username.as_str()).collect();
                    let users_s = if users.is_empty() {
                        "none".to_string()
                    } else {
                        users.join(", ")
                    };
                    println!(
                        "  {} ({}) | {} | {} {} | accounts: {} | approve: vesperctl sync approve {} <6-digit-code>",
                        d.hostname,
                        d.device_id,
                        os,
                        d.transport,
                        d.address.as_deref().unwrap_or(""),
                        users_s,
                        d.device_id
                    );
                }
            }
        }
        ResponseData::PairingChallenged { device_id } => {
            println!(
                "Sent pairing challenge to '{device_id}'. Read the 6-digit code shown on its screen to confirm."
            );
        }
        ResponseData::PairingApproved {
            device_id,
            device_name,
        } => {
            println!(
                "Approved pairing for '{device_name}' ({device_id}). It will finish connecting within a few seconds."
            );
        }
    }
}

const PAM_MARKER: &str = "# vesper-pam-gate";

fn probe_pam_file_in(pam_dir: &Path) -> (bool, Option<String>) {
    let candidates = [
        "system-login",
        "system-auth",
        "password-auth",
        "common-account",
        "login",
    ];
    let mut first_target: Option<String> = None;
    for name in &candidates {
        let p = pam_dir.join(name);
        if p.is_file() {
            if first_target.is_none() {
                first_target = Some(p.display().to_string());
            }
            if let Ok(raw) = std::fs::read_to_string(&p) {
                let active = raw.lines().any(|l| {
                    let t = l.trim();
                    !t.starts_with('#') && t.contains("pam_exec.so") && t.contains("vesper-pam-check")
                });
                if active {
                    return (true, Some(p.display().to_string()));
                }
            }
        }
    }
    (false, first_target)
}

fn configure_pam_in_dir(
    pam_dir: &Path,
    backup_dir: &Path,
    helper_bin: &Path,
    enable: bool,
) -> Result<(PathBuf, Option<PathBuf>, bool), String> {
    if enable && !helper_bin.is_file() {
        return Err(format!(
            "PAM helper binary not found at {}",
            helper_bin.display()
        ));
    }
    let candidates = [
        "system-login",
        "system-auth",
        "password-auth",
        "common-account",
        "login",
    ];
    let target = candidates
        .iter()
        .map(|c| pam_dir.join(c))
        .find(|p| p.is_file())
        .ok_or_else(|| format!("no supported PAM account file found in {}", pam_dir.display()))?;

    let original = std::fs::read_to_string(&target)
        .map_err(|e| format!("failed to read {} (run with sudo): {e}", target.display()))?;

    let gate_line = format!(
        "account    required   pam_exec.so quiet stdout {} {}",
        helper_bin.display(),
        PAM_MARKER
    );
    let already_present = original.lines().any(|l| {
        let t = l.trim();
        !t.starts_with('#') && t.contains("pam_exec.so") && t.contains("vesper-pam-check")
    });

    if enable && already_present {
        return Ok((target, None, false));
    }
    if !enable && !already_present {
        return Ok((target, None, false));
    }

    std::fs::create_dir_all(backup_dir)
        .map_err(|e| format!("failed to create backup dir {}: {e}", backup_dir.display()))?;
    let fname = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("pam");
    let ts = chrono::Utc::now().format("%Y%m%d%H%M%S");
    let backup_path = backup_dir.join(format!("{fname}.{ts}.bak"));
    std::fs::write(&backup_path, &original)
        .map_err(|e| format!("failed to write PAM backup {}: {e}", backup_path.display()))?;

    let updated = if enable {
        let mut out_lines = Vec::new();
        let mut inserted = false;
        for line in original.lines() {
            out_lines.push(line.to_string());
            let trimmed = line.trim();
            if !inserted
                && !trimmed.starts_with('#')
                && trimmed.starts_with("account")
                && trimmed.contains("pam_unix.so")
            {
                out_lines.push(gate_line.clone());
                inserted = true;
            }
        }
        if !inserted {
            out_lines.push(gate_line);
        }
        let mut s = out_lines.join("\n");
        s.push('\n');
        s
    } else {
        let mut out_lines: Vec<&str> = original
            .lines()
            .filter(|l| {
                let t = l.trim();
                !(t.contains("pam_exec.so") && t.contains("vesper-pam-check"))
            })
            .collect();
        if out_lines.last().is_some_and(|l| l.is_empty()) {
            out_lines.pop();
        }
        let mut s = out_lines.join("\n");
        s.push('\n');
        s
    };

    let tmp_path = target.with_extension("vesper-tmp");
    std::fs::write(&tmp_path, &updated)
        .map_err(|e| format!("failed to write {}: {e} (run with sudo)", tmp_path.display()))?;
    std::fs::rename(&tmp_path, &target)
        .map_err(|e| format!("failed to replace {}: {e}", target.display()))?;

    Ok((target, Some(backup_path), true))
}

fn run_setup_pam(enable: bool, as_json: bool) -> Result<(), String> {
    let helper = if Path::new("/usr/bin/vesper-pam-check").is_file() {
        Path::new("/usr/bin/vesper-pam-check")
    } else {
        Path::new("/usr/local/bin/vesper-pam-check")
    };
    let (target, backup, changed) = configure_pam_in_dir(
        Path::new("/etc/pam.d"),
        Path::new("/var/lib/vesper/pam-backups"),
        helper,
        enable,
    )?;
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "ok": true,
                "enabled": enable,
                "changed": changed,
                "target": target,
                "backup": backup,
            }))
            .map_err(|e| e.to_string())?
        );
    } else if !changed {
        println!(
            "PAM login gate already {} in {}.",
            if enable { "enabled" } else { "disabled" },
            target.display()
        );
    } else {
        println!(
            "{} Vesper PAM login gate in {}.",
            if enable { "Enabled" } else { "Disabled" },
            target.display()
        );
        if let Some(bak) = backup {
            println!("Backup saved to: {}", bak.display());
        }
    }
    Ok(())
}

fn validate_spoke_name(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty()
        || s.len() > 64
        || !s
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(format!(
            "invalid --name '{raw}' (use 1-64 characters: letters, digits, ., _, -)"
        ));
    }
    Ok(s.to_string())
}

fn validate_spoke_kid(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    let mut chars = s.chars();
    let first_ok = chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_');
    let rest_ok = chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'));
    if s.is_empty() || s.len() > 32 || !first_ok || !rest_ok {
        return Err(format!(
            "invalid --kid Linux username '{raw}' (expected lowercase Linux username like 'alex')"
        ));
    }
    Ok(s.to_string())
}

fn format_pair_spoke_command(
    hub_url: Option<&str>,
    lan_hub_url: Option<&str>,
    sync_token: &str,
    name: &str,
    kids: &[String],
    prefer_lan: bool,
) -> String {
    let best_url = if prefer_lan {
        lan_hub_url
            .or(hub_url)
            .unwrap_or("http://<this-host-lan-ip>:8480")
    } else {
        hub_url
            .or(lan_hub_url)
            .unwrap_or("https://<this-host>.<your-tailnet>.ts.net:8443")
    };
    let mut cmd = format!(
        "curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash -s -- --spoke --hub '{best_url}' --token '{sync_token}' --name '{name}'"
    );
    for kid in kids {
        cmd.push_str(&format!(" --kid '{kid}'"));
    }
    cmd
}

fn print_hub_pairing(
    hub_url: Option<&str>,
    lan_hub_url: Option<&str>,
    sync_token: &str,
    name: &str,
    kids: &[String],
    prefer_lan: bool,
) {
    println!("Sync Hub enabled.");
    if let Some(ts) = hub_url {
        println!("Tailscale Hub URL: {ts}");
    }
    if let Some(lan) = lan_hub_url {
        println!("LAN Hub URL:       {lan}");
    }
    if hub_url.is_none() && lan_hub_url.is_none() {
        println!(
            "Note: Enable Home Wi-Fi (LAN) via `vesperctl setup lan --enable` or Tailscale Serve via `vesperctl setup tailscale` so the kid's machine can reach this Hub."
        );
    } else if prefer_lan && lan_hub_url.is_none() {
        println!(
            "Note: --lan was requested, but Home Wi-Fi (LAN) is disabled; falling back to Tailscale Hub URL. Run `vesperctl setup lan --enable` to use LAN."
        );
    }
    let cmd = format_pair_spoke_command(hub_url, lan_hub_url, sync_token, name, kids, prefer_lan);
    println!("\nRun this single command on the kid's Omarchy/Arch machine:");
    println!("  {cmd}");
    if kids.is_empty() {
        println!("\nTip: pass --kid <username> (repeatable) to auto-enroll child accounts on the kid's PC.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_spoke_command_substitutes_name_and_multiple_kids() {
        let cmd = format_pair_spoke_command(
            Some("https://hub.example.ts.net:8443"),
            Some("http://192.168.1.10:8480"),
            "abcdef0123456789",
            "alex-laptop",
            &["alex".to_string(), "sam".to_string()],
            false,
        );
        assert_eq!(
            cmd,
            "curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash -s -- --spoke --hub 'https://hub.example.ts.net:8443' --token 'abcdef0123456789' --name 'alex-laptop' --kid 'alex' --kid 'sam'"
        );
    }

    #[test]
    fn pair_spoke_command_prefers_lan_when_requested() {
        let cmd = format_pair_spoke_command(
            Some("https://hub.example.ts.net:8443"),
            Some("http://192.168.1.10:8480"),
            "abcdef0123456789",
            "livingroom-pc",
            &[],
            true,
        );
        assert_eq!(
            cmd,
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
        let base = std::env::temp_dir().join(format!(
            "vesper-pam-test-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let pam_dir = base.join("pam.d");
        let backup_dir = base.join("backups");
        let helper = base.join("vesper-pam-check");
        std::fs::create_dir_all(&pam_dir).unwrap();
        std::fs::write(&helper, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::write(
            pam_dir.join("system-auth"),
            "auth required pam_unix.so\naccount required pam_unix.so\nsession optional pam_systemd.so\n",
        )
        .unwrap();

        assert!(!probe_pam_file_in(&pam_dir).0);

        let (target, bak, changed) =
            configure_pam_in_dir(&pam_dir, &backup_dir, &helper, true).expect("enable pam");
        assert!(changed);
        assert!(bak.expect("backup created").is_file());
        assert!(probe_pam_file_in(&pam_dir).0);
        let content = std::fs::read_to_string(&target).unwrap();
        let lines: Vec<&str> = content.lines().collect();
        let unix_idx = lines
            .iter()
            .position(|l| l.contains("account required pam_unix.so"))
            .unwrap();
        assert!(lines[unix_idx + 1].contains("vesper-pam-check"));

        // Second enable is idempotent.
        let (_, bak2, changed2) =
            configure_pam_in_dir(&pam_dir, &backup_dir, &helper, true).expect("idempotent");
        assert!(!changed2);
        assert!(bak2.is_none());

        // Disable removes the line cleanly.
        let (_, bak3, changed3) =
            configure_pam_in_dir(&pam_dir, &backup_dir, &helper, false).expect("disable pam");
        assert!(changed3);
        assert!(bak3.expect("disable backup").is_file());
        assert!(!probe_pam_file_in(&pam_dir).0);
        let after = std::fs::read_to_string(&target).unwrap();
        assert!(!after.contains("vesper-pam-check"));

        let _ = std::fs::remove_dir_all(&base);
    }
}
