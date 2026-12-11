use vesper_common::protocol::{AppMatchType, AppRule, InstalledApp};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use tracing::{debug, warn};

const MAX_ENVIRON_BYTES: usize = 64 * 1024;

/// Plumbing / desktop-host / shell / coreutils processes that should never be tracked as user apps.
const IGNORED_INFRA_BINARIES: &[&str] = &[
    "systemd", "sd-pam", "dbus-daemon", "dbus-broker", "dbus-broker-launch", "dbus-monitor", "gdbus",
    "pipewire", "pipewire-pulse", "wireplumber", "hyprland", "Hyprland", "hypridle", "hyprlock",
    "hyprpaper", "hyprsunset", "quickshell", "qs", "waybar", "mako", "dunst", "swaybg", "swayidle",
    "swaylock", "swww-daemon", "awww-daemon", "xdg-desktop-portal", "xdg-desktop-portal-hyprland",
    "xdg-desktop-portal-gtk", "xdg-document-portal", "xdg-permission-store", "gvfsd", "gvfsd-fuse",
    "gvfsd-metadata", "gvfsd-trash", "gvfsd-network", "gvfsd-dnssd", "at-spi-bus-launcher",
    "at-spi2-registryd", "polkit-agent", "polkit-gnome-authentication-agent-1", "ssh-agent",
    "gpg-agent", "dconf-service", "gnome-keyring-daemon", "fcitx5", "fcitx", "bt-agent", "blueman-applet",
    "nm-applet", "fusermount", "fusermount3", "inotifywait", "chrome_crashpad_handler", "chrome-sandbox",
    "nacl_helper", "nacl_helper_bootstrap", "bwrap", "slirp4netns", "bash", "sh", "dash", "zsh", "fish",
    "cat", "sleep", "grep", "rg", "awk", "sed", "find", "fd", "xargs", "tee", "tail", "head", "env",
    "timeout", "socat", "jq", "curl", "wget", "git", "ssh", "sshd", "rsync", "tar", "gzip", "zstd",
    "python", "python3", "node", "perl", "ruby", "dbus-launch", "xwayland", "Xwayland",
    "vesperctl", "vesperd", "vesper-pam-check", "vesper-console", "vesper-remote-gliff",
    "gliff", "gliff-server", "tailscaled", "tailscale",
];

pub const LEGACY_INFRA_APP_KEYS: &[&str] = &[
    "bin:bash", "bin:sh", "bin:zsh", "bin:fish", "bin:cat", "bin:sleep", "bin:grep", "bin:awk",
    "bin:sed", "bin:find", "bin:xargs", "bin:tee", "bin:tail", "bin:head", "bin:env", "bin:timeout",
    "bin:bt-agent", "bin:chrome_crashpad_handler", "bin:chrome-sandbox", "bin:dbus-monitor",
    "bin:gdbus", "bin:fcitx5", "bin:fusermount3", "bin:fusermount", "bin:gnome-keyring-daemon",
    "bin:gvfsd-metadata", "bin:gvfsd", "bin:inotifywait", "bin:bwrap", "bin:jq", "bin:socat",
    "bin:curl", "bin:git", "bin:ssh", "bin:python3", "bin:node", "bin:waybar", "bin:mako",
    "bin:dunst", "bin:quickshell", "bin:qs", "bin:xwayland", "bin:polkit-gnome-authentication-agent-1",
];

const GAME_BINARIES: &[&str] = &[
    "steam",
    "gamescope",
    "lutris",
    "heroic",
    "prismlauncher",
    "minecraft-launcher",
    "retroarch",
    "bottles",
    "sober",
    "vinegar",
    "minetest",
    "luanti",
    "wine64-preloader",
    "wine-preloader",
    "reaper",
];

const BROWSER_BINARIES: &[&str] = &[
    "firefox",
    "firefox-esr",
    "brave",
    "brave-browser",
    "brave-origin",
    "brave-origin-beta",
    "brave-origin-nightly",
    "chromium",
    "chrome",
    "google-chrome",
    "vivaldi-bin",
    "zen-bin",
    "librewolf",
    "epiphany",
];

const TERMINAL_BINARIES: &[&str] = &[
    "alacritty",
    "ghostty",
    "kitty",
    "foot",
    "wezterm-gui",
    "konsole",
    "gnome-terminal",
];

const CHAT_BINARIES: &[&str] = &[
    "discord",
    "vesktop",
    "armcord",
    "legcord",
    "webcord",
    "equibop",
    "signal-desktop",
    "telegram-desktop",
    "element-desktop",
    "slack",
    "ferdium",
    "beeper",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningApp {
    pub pid: u32,
    pub uid: u32,
    pub comm: String,
    pub exe_name: String,
    pub flatpak_id: Option<String>,
    pub steam_appid: Option<String>,
    pub desktop_id: Option<String>,
    pub category: Option<String>,
    pub app_key: String,
    pub app_label: String,
}

impl RunningApp {
    pub fn from_metadata(
        pid: u32,
        uid: u32,
        comm: String,
        exe_name: String,
        flatpak_id: Option<String>,
        steam_appid: Option<String>,
        desktop_id: Option<String>,
    ) -> Self {
        let primary_bin = if !exe_name.is_empty() {
            exe_name.clone()
        } else {
            comm.clone()
        };
        let category = infer_category(
            &primary_bin,
            steam_appid.as_deref(),
            flatpak_id.as_deref(),
        );
        let (app_key, app_label) = if let Some(ref appid) = steam_appid {
            (format!("steam:{appid}"), format!("Steam Game ({appid})"))
        } else if let Some(ref fp) = flatpak_id {
            let short = fp.rsplit('.').next().unwrap_or(fp);
            (format!("flatpak:{fp}"), short.to_string())
        } else if let Some(ref desk) = desktop_id {
            (format!("desktop:{desk}"), desk.clone())
        } else {
            (
                format!("bin:{}", primary_bin.to_ascii_lowercase()),
                primary_bin,
            )
        };

        Self {
            pid,
            uid,
            comm,
            exe_name,
            flatpak_id,
            steam_appid,
            desktop_id,
            category,
            app_key,
            app_label,
        }
    }
}

pub trait ProcessProvider: Send + Sync {
    fn list_user_apps(&self, uids: &[u32]) -> Vec<RunningApp>;
    fn terminate_pid(&self, pid: u32, force: bool) -> Result<(), String>;
}

/// Linux `/proc` process scanner + `kill(2)` enforcer (zero shell calls).
pub struct ProcfsProvider {
    pub dry_run: bool,
}

impl ProcessProvider for ProcfsProvider {
    fn list_user_apps(&self, uids: &[u32]) -> Vec<RunningApp> {
        if uids.is_empty() {
            return Vec::new();
        }
        let target_uids: HashSet<u32> = uids.iter().copied().collect();
        let Ok(entries) = fs::read_dir("/proc") else {
            return Vec::new();
        };

        let mut out = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            let Ok(pid) = name_str.parse::<u32>() else {
                continue;
            };
            if pid <= 1 {
                continue;
            }
            if let Some(app) = inspect_proc_pid(pid, &target_uids) {
                out.push(app);
            }
        }
        out
    }

    fn terminate_pid(&self, pid: u32, force: bool) -> Result<(), String> {
        if pid <= 1 {
            return Err(format!("refusing to signal pid {pid}"));
        }
        let sig = if force { libc::SIGKILL } else { libc::SIGTERM };
        if self.dry_run {
            warn!(pid, force, "dry-run: would send signal {sig} to pid {pid}");
            return Ok(());
        }
        // SAFETY: `kill(2)` is safe with validated `pid > 1` and standard signal constants.
        let rc = unsafe { libc::kill(pid as libc::pid_t, sig) };
        if rc == 0 {
            Ok(())
        } else {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ESRCH) {
                // Process already exited.
                Ok(())
            } else {
                Err(format!("kill({pid}, {sig}) failed: {err}"))
            }
        }
    }
}

fn inspect_proc_pid(pid: u32, target_uids: &HashSet<u32>) -> Option<RunningApp> {
    let proc_dir = Path::new("/proc").join(pid.to_string());
    let status_text = fs::read_to_string(proc_dir.join("status")).ok()?;
    let uid = parse_real_uid(&status_text)?;
    if !target_uids.contains(&uid) {
        return None;
    }

    let comm = fs::read_to_string(proc_dir.join("comm"))
        .ok()
        .map(|s| s.trim().to_string())
        .unwrap_or_default();

    let exe_name = fs::read_link(proc_dir.join("exe"))
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .map(|s| s.trim_end_matches(" (deleted)").to_string())
        .unwrap_or_default();

    let check_bin = if !exe_name.is_empty() {
        exe_name.as_str()
    } else {
        comm.as_str()
    };
    if check_bin.is_empty() || is_ignored_infra(check_bin) {
        return None;
    }

    let (flatpak_id, steam_appid, desktop_id) = parse_proc_environ(&proc_dir.join("environ"));
    debug!(
        pid,
        uid,
        exe = %exe_name,
        steam = ?steam_appid,
        flatpak = ?flatpak_id,
        "scanned user process"
    );

    Some(RunningApp::from_metadata(
        pid,
        uid,
        comm,
        exe_name,
        flatpak_id,
        steam_appid,
        desktop_id,
    ))
}

pub fn is_ignored_infra(bin: &str) -> bool {
    let lower = bin.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    if IGNORED_INFRA_BINARIES.iter().any(|ignored| ignored.eq_ignore_ascii_case(&lower)) {
        return true;
    }
    lower.ends_with("crashpad_handler")
        || lower.starts_with("gvfs")
        || lower.starts_with("dbus-")
        || lower.starts_with("xdg-")
        || lower.starts_with("at-spi")
        || lower.starts_with("fcitx")
        || lower.starts_with("fusermount")
        || lower.starts_with("gnome-keyring")
        || lower.starts_with("hypr")
        || lower.starts_with("omarchy-")
        || lower.starts_with("wl-")
        || lower.starts_with("systemd-")
        || lower.starts_with("polkit")
        || lower.starts_with("pipewire")
        || lower.starts_with("kworker")
}

/// Builds fast lookup maps from installed `.desktop` & Steam apps so background helpers are never
/// recorded and real apps get human-friendly names (e.g. "Brave", "Stardew Valley").
pub fn build_installed_app_maps(
    installed: &[InstalledApp],
) -> (std::collections::HashMap<String, String>, std::collections::HashMap<String, String>) {
    let mut by_bin = std::collections::HashMap::new();
    let mut by_steam = std::collections::HashMap::new();
    for app in installed {
        match app.match_type {
            AppMatchType::SteamAppId => {
                by_steam.entry(app.match_value.clone()).or_insert_with(|| app.label.clone());
            }
            AppMatchType::Binary => {
                let key = app.match_value.to_ascii_lowercase();
                if !is_ignored_infra(&key) {
                    by_bin.entry(key).or_insert_with(|| app.label.clone());
                }
            }
            AppMatchType::DesktopId => {
                let short = app.match_value.rsplit('.').next().unwrap_or(&app.match_value).to_ascii_lowercase();
                if !short.is_empty() && !is_ignored_infra(&short) {
                    by_bin.entry(short).or_insert_with(|| app.label.clone());
                }
            }
            _ => {}
        }
    }
    (by_bin, by_steam)
}

/// Returns true only for genuine user-facing apps (Steam, Flatpak, .desktop apps, known browsers/games/chat/terminals,
/// or anything explicitly targeted by a parent AppRule) — filtering out all OS plumbing & CLI helpers.
pub fn is_trackable_user_app(
    app: &RunningApp,
    has_rule: bool,
    known_desktop_bins: &std::collections::HashMap<String, String>,
) -> bool {
    if has_rule {
        return true;
    }
    let bin = if !app.exe_name.is_empty() { &app.exe_name } else { &app.comm };
    if is_ignored_infra(bin) {
        return false;
    }
    if app.steam_appid.is_some()
        || app.flatpak_id.is_some()
        || app.desktop_id.is_some()
        || app.category.is_some()
    {
        return true;
    }
    known_desktop_bins.contains_key(&bin.to_ascii_lowercase())
}

/// Resolves a clean human-friendly display name for a running app.
pub fn friendly_app_label(
    app: &RunningApp,
    known_desktop_bins: &std::collections::HashMap<String, String>,
    known_steam_names: &std::collections::HashMap<String, String>,
) -> String {
    if let Some(ref sid) = app.steam_appid
        && let Some(name) = known_steam_names.get(sid)
    {
        return name.clone();
    }
    let bin = if !app.exe_name.is_empty() { &app.exe_name } else { &app.comm };
    if let Some(name) = known_desktop_bins.get(&bin.to_ascii_lowercase()) {
        return name.clone();
    }
    match bin.to_ascii_lowercase().as_str() {
        "brave" | "brave-browser" => "Brave".to_string(),
        "brave-origin" | "brave-origin-beta" | "brave-origin-nightly" => "Brave Origin".to_string(),
        "chromium" => "Chromium".to_string(),
        "chrome" | "google-chrome" => "Google Chrome".to_string(),
        "firefox" | "firefox-esr" => "Firefox".to_string(),
        "zen-bin" => "Zen Browser".to_string(),
        "librewolf" => "LibreWolf".to_string(),
        "vivaldi-bin" => "Vivaldi".to_string(),
        "steam" => "Steam".to_string(),
        "discord" | "vesktop" => "Discord".to_string(),
        "alacritty" => "Alacritty".to_string(),
        "ghostty" => "Ghostty".to_string(),
        "kitty" => "Kitty".to_string(),
        _ => app.app_label.clone(),
    }
}

fn parse_real_uid(status_text: &str) -> Option<u32> {
    for line in status_text.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            return rest.split_whitespace().next()?.parse::<u32>().ok();
        }
    }
    None
}

fn parse_proc_environ(path: &Path) -> (Option<String>, Option<String>, Option<String>) {
    let Ok(mut file) = File::open(path) else {
        return (None, None, None);
    };
    let mut buf = vec![0u8; MAX_ENVIRON_BYTES];
    let n = match file.read(&mut buf) {
        Ok(n) => n,
        Err(_) => return (None, None, None),
    };
    parse_environ_bytes(&buf[..n])
}

pub fn parse_environ_bytes(raw: &[u8]) -> (Option<String>, Option<String>, Option<String>) {
    let mut flatpak_id = None;
    let mut steam_appid = None;
    let mut desktop_id = None;

    for entry in raw.split(|&b| b == 0) {
        let Ok(kv) = std::str::from_utf8(entry) else {
            continue;
        };
        if let Some(val) = kv.strip_prefix("FLATPAK_ID=") {
            let v = val.trim();
            if !v.is_empty() {
                flatpak_id = Some(v.to_string());
            }
        } else if let Some(val) = kv
            .strip_prefix("SteamAppId=")
            .or_else(|| kv.strip_prefix("STEAM_COMPAT_APP_ID="))
        {
            let v = val.trim();
            if !v.is_empty() && v != "0" && v.chars().all(|c| c.is_ascii_digit()) {
                steam_appid = Some(v.to_string());
            }
        } else if let Some(val) = kv.strip_prefix("GIO_LAUNCHED_DESKTOP_FILE=")
            && let Some(fname) = Path::new(val.trim()).file_name().and_then(|n| n.to_str())
        {
            let stripped = fname.trim_end_matches(".desktop");
            if !stripped.is_empty() {
                desktop_id = Some(stripped.to_string());
            }
        }
    }

    (flatpak_id, steam_appid, desktop_id)
}

pub fn infer_category(
    bin_name: &str,
    steam_appid: Option<&str>,
    flatpak_id: Option<&str>,
) -> Option<String> {
    if steam_appid.is_some() {
        return Some("games".to_string());
    }
    let lower = bin_name.to_ascii_lowercase();
    if GAME_BINARIES.iter().any(|b| *b == lower) {
        return Some("games".to_string());
    }
    if BROWSER_BINARIES.iter().any(|b| *b == lower) {
        return Some("browsers".to_string());
    }
    if TERMINAL_BINARIES.iter().any(|b| *b == lower) {
        return Some("terminals".to_string());
    }
    if CHAT_BINARIES.iter().any(|b| *b == lower) {
        return Some("chat".to_string());
    }
    if let Some(fp) = flatpak_id {
        let fp_low = fp.to_ascii_lowercase();
        if fp_low.contains("minecraft")
            || fp_low.contains("lutris")
            || fp_low.contains("heroic")
            || fp_low.contains("steam")
            || fp_low.contains("prismlauncher")
            || fp_low.contains("retroarch")
            || fp_low.contains("sober")
            || fp_low.contains("vinegar")
            || fp_low.contains("bottles")
            || fp_low.contains("minetest")
            || fp_low.contains("luanti")
        {
            return Some("games".to_string());
        }
        if fp_low.contains("discord")
            || fp_low.contains("vesktop")
            || fp_low.contains("armcord")
            || fp_low.contains("legcord")
            || fp_low.contains("webcord")
            || fp_low.contains("equibop")
            || fp_low.contains("signal")
            || fp_low.contains("telegram")
            || fp_low.contains("im.riot.riot")
            || fp_low.contains("element")
            || fp_low.contains("slack")
            || fp_low.contains("whatsapp")
            || fp_low.contains("ferdium")
            || fp_low.contains("beeper")
        {
            return Some("chat".to_string());
        }
        if fp_low.contains("brave")
            || fp_low.contains("firefox")
            || fp_low.contains("chromium")
            || fp_low.contains("chrome")
            || fp_low.contains("vivaldi")
        {
            return Some("browsers".to_string());
        }
    }
    None
}

/// Returns true if `app` is the Steam client process itself (not an individual Steam game).
pub fn is_steam_client(app: &RunningApp) -> bool {
    if app.steam_appid.is_some() {
        return false;
    }
    let bin = if !app.exe_name.is_empty() { &app.exe_name } else { &app.comm };
    if bin.eq_ignore_ascii_case("steam") {
        return true;
    }
    app.flatpak_id
        .as_deref()
        .is_some_and(|fp| fp.eq_ignore_ascii_case("com.valvesoftware.Steam"))
}

/// Returns true if an `InstalledApp` entry is a generic game store/launcher rather than an
/// individual game kids would pick by name (those are covered by the broad `All Games` rule).
pub fn is_generic_game_store(app: &InstalledApp) -> bool {
    if app.match_type == AppMatchType::SteamAppId {
        return false;
    }
    let mv = app.match_value.trim().to_ascii_lowercase();
    let mv_tail = mv.trim_end_matches(".desktop").rsplit('.').next().unwrap_or(&mv);
    let lbl = app.label.trim().to_ascii_lowercase();
    matches!(
        mv_tail,
        "steam" | "lutris" | "heroic" | "hgl" | "gamescope" | "bottles"
    ) || matches!(
        lbl.as_str(),
        "steam" | "steam (runtime)" | "steam (native)" | "lutris" | "heroic games launcher" | "bottles"
    )
}

/// Canonical `app_key` for an `InstalledApp` (`steam:<id>`, `flatpak:<id>`, `desktop:<id>`, `bin:<name>`).
pub fn canonical_installed_app_key(app: &InstalledApp) -> String {
    let val = app.match_value.trim();
    match app.match_type {
        AppMatchType::SteamAppId => format!("steam:{}", val.strip_prefix("steam:").unwrap_or(val)),
        AppMatchType::Flatpak => format!("flatpak:{}", val.strip_prefix("flatpak:").unwrap_or(val)),
        AppMatchType::DesktopId => format!(
            "desktop:{}",
            val.strip_prefix("desktop:").unwrap_or(val).trim_end_matches(".desktop")
        ),
        AppMatchType::Binary => format!("bin:{}", val.strip_prefix("bin:").unwrap_or(val).to_ascii_lowercase()),
        AppMatchType::Category => format!("category:{}", val.strip_prefix("category:").unwrap_or(val).to_ascii_lowercase()),
    }
}

/// Returns true if `app` is a game store / launcher process (e.g. Steam, Lutris, Heroic,
/// PrismLauncher) rather than a specific individual game. Blocking a launcher under a broad
/// `category:games` rule should target `category:games` for unlock requests so approving game
/// time unlocks both the launcher and the games launched from it.
pub fn is_game_launcher(app: &RunningApp) -> bool {
    if app.steam_appid.is_some() {
        return false;
    }
    let bin = if !app.exe_name.is_empty() { &app.exe_name } else { &app.comm };
    if matches!(
        bin.to_ascii_lowercase().as_str(),
        "steam" | "lutris" | "heroic" | "prismlauncher" | "minecraft-launcher" | "retroarch" | "bottles" | "gamescope"
    ) {
        return true;
    }
    if let Some(ref fp) = app.flatpak_id {
        let low = fp.to_ascii_lowercase();
        if low == "com.valvesoftware.steam"
            || low.contains("lutris")
            || low.contains("heroic")
            || low.contains("prismlauncher")
            || low.contains("retroarch")
            || low.contains("bottles")
        {
            return true;
        }
    }
    false
}

/// Returns true if `rule` matches `app`.
pub fn rule_matches_app(rule: &AppRule, app: &RunningApp) -> bool {
    let val = rule.match_value.trim();
    match rule.match_type {
        AppMatchType::SteamAppId => {
            let clean = val.strip_prefix("steam:").unwrap_or(val);
            app.steam_appid.as_deref() == Some(clean)
        }
        AppMatchType::Flatpak => {
            let clean = val.strip_prefix("flatpak:").unwrap_or(val);
            app.flatpak_id
                .as_deref()
                .map(|id| id.eq_ignore_ascii_case(clean))
                .unwrap_or(false)
        }
        AppMatchType::DesktopId => {
            let clean = val
                .strip_prefix("desktop:")
                .unwrap_or(val)
                .trim_end_matches(".desktop");
            app.desktop_id
                .as_deref()
                .map(|id| id.eq_ignore_ascii_case(clean))
                .unwrap_or(false)
        }
        AppMatchType::Binary => {
            let clean = val.strip_prefix("bin:").unwrap_or(val);
            app.exe_name.eq_ignore_ascii_case(clean) || app.comm.eq_ignore_ascii_case(clean)
        }
        AppMatchType::Category => {
            let clean = val.strip_prefix("category:").unwrap_or(val);
            app.category
                .as_deref()
                .map(|c| c.eq_ignore_ascii_case(clean))
                .unwrap_or(false)
        }
    }
}

/// Finds the highest-precedence matching rule for `app`.
/// Specific rules (`SteamAppId`, `Flatpak`, `DesktopId`, `Binary`) take precedence
/// over broad `Category` rules so parents can limit `category:games` while explicitly
/// allowing an educational game or blocking a specific Steam AppID.
pub fn find_matching_rule<'a>(rules: &'a [AppRule], app: &RunningApp) -> Option<&'a AppRule> {
    let specificity = |mt: AppMatchType| -> u8 {
        match mt {
            AppMatchType::SteamAppId => 5,
            AppMatchType::Flatpak => 4,
            AppMatchType::DesktopId => 3,
            AppMatchType::Binary => 2,
            AppMatchType::Category => 1,
        }
    };
    rules
        .iter()
        .filter(|r| rule_matches_app(r, app))
        .max_by_key(|r| specificity(r.match_type))
}

const MAX_DISCOVERY_FILE_BYTES: usize = 32 * 1024;
const MAX_DISCOVERED_APPS: usize = 400;

/// Discovers installed Steam games, Flatpak apps, and system `.desktop` applications.
pub fn discover_installed_apps() -> Vec<InstalledApp> {
    let mut found: Vec<InstalledApp> = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();

    let mut push_unique = |app: InstalledApp| {
        let key = (format!("{:?}", app.match_type), app.match_value.to_ascii_lowercase());
        if seen.insert(key) {
            found.push(app);
        }
    };

    // 1. Steam libraries across /home/*
    let mut steamapps_dirs: HashSet<PathBuf> = HashSet::new();
    if let Ok(homes) = fs::read_dir("/home") {
        for entry in homes.flatten() {
            let home = entry.path();
            for rel in [".local/share/Steam/steamapps", ".steam/steam/steamapps"] {
                let dir = home.join(rel);
                if dir.is_dir() {
                    let vdf = dir.join("libraryfolders.vdf");
                    if let Some(raw) = read_bounded_utf8(&vdf) {
                        for extra in parse_steam_library_paths(&raw) {
                            let extra_apps = PathBuf::from(extra).join("steamapps");
                            if extra_apps.is_dir() {
                                steamapps_dirs.insert(extra_apps);
                            }
                        }
                    }
                    steamapps_dirs.insert(dir);
                }
            }
        }
    }
    for dir in steamapps_dirs {
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if fname.starts_with("appmanifest_")
                    && fname.ends_with(".acf")
                    && let Some(raw) = read_bounded_utf8(&path)
                    && let Some(app) = parse_steam_acf(&raw)
                {
                    push_unique(app);
                }
            }
        }
    }

    // 2. Flatpak apps (system + per-user)
    let mut flatpak_dirs: Vec<PathBuf> =
        vec![PathBuf::from("/var/lib/flatpak/exports/share/applications")];
    if let Ok(homes) = fs::read_dir("/home") {
        for entry in homes.flatten() {
            flatpak_dirs.push(entry.path().join(".local/share/flatpak/exports/share/applications"));
        }
    }
    for dir in flatpak_dirs {
        scan_desktop_dir(&dir, AppMatchType::Flatpak, "flatpak", &mut push_unique);
    }

    // 3. System desktop apps
    for dir in ["/usr/share/applications", "/usr/local/share/applications"] {
        scan_desktop_dir(Path::new(dir), AppMatchType::DesktopId, "desktop", &mut push_unique);
    }

    found.sort_by(|a, b| {
        let rank = |src: &str| match src {
            "steam" => 0,
            "flatpak" => 1,
            _ => 2,
        };
        rank(&a.source)
            .cmp(&rank(&b.source))
            .then_with(|| a.label.to_ascii_lowercase().cmp(&b.label.to_ascii_lowercase()))
    });
    found.truncate(MAX_DISCOVERED_APPS);
    found
}

fn scan_desktop_dir<F>(dir: &Path, match_type: AppMatchType, source: &str, mut push: F)
where
    F: FnMut(InstalledApp),
{
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(stem) = fname.strip_suffix(".desktop") else {
            continue;
        };
        if stem.eq_ignore_ascii_case("vesper") {
            continue;
        }
        if let Some(raw) = read_bounded_utf8(&path)
            && let Some(app) = parse_desktop_entry(&raw, stem, match_type, source)
        {
            push(app);
        }
    }
}

fn read_bounded_utf8(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(MAX_DISCOVERY_FILE_BYTES as u64)
        .read_to_end(&mut buf)
        .ok()?;
    String::from_utf8(buf).ok()
}

fn parse_steam_library_paths(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let parts: Vec<&str> = line.split('"').collect();
        if parts.len() >= 4 && parts[1].eq_ignore_ascii_case("path") {
            let p = parts[3].replace("\\\\", "/");
            if p.starts_with('/') {
                out.push(p);
            }
        }
    }
    out
}

fn parse_steam_acf(raw: &str) -> Option<InstalledApp> {
    let mut appid: Option<String> = None;
    let mut name: Option<String> = None;
    for line in raw.lines() {
        let parts: Vec<&str> = line.split('"').collect();
        if parts.len() >= 4 {
            let key = parts[1].trim();
            let val = parts[3].trim();
            if key.eq_ignore_ascii_case("appid") && val.chars().all(|c| c.is_ascii_digit()) {
                appid = Some(val.to_string());
            } else if key.eq_ignore_ascii_case("name") && !val.is_empty() {
                name = Some(val.to_string());
            }
        }
    }
    let id = appid?;
    let label = name?;
    let lower = label.to_ascii_lowercase();
    if lower.starts_with("proton")
        || lower.contains("steam linux runtime")
        || lower.contains("steamworks common redistributables")
    {
        return None;
    }
    Some(InstalledApp {
        label,
        match_type: AppMatchType::SteamAppId,
        match_value: id,
        source: "steam".to_string(),
        category: Some("games".to_string()),
        device_name: None,
    })
}

fn parse_desktop_entry(
    raw: &str,
    stem: &str,
    match_type: AppMatchType,
    source: &str,
) -> Option<InstalledApp> {
    let mut in_main = false;
    let mut app_type = String::new();
    let mut name = String::new();
    let mut categories = String::new();
    let mut no_display = false;
    let mut hidden = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_main = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_main {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            match k.trim() {
                "Type" => app_type = v.trim().to_string(),
                "Name" if name.is_empty() => name = v.trim().to_string(),
                "Categories" => categories = v.trim().to_string(),
                "NoDisplay" => no_display = v.trim().eq_ignore_ascii_case("true"),
                "Hidden" => hidden = v.trim().eq_ignore_ascii_case("true"),
                _ => {}
            }
        }
    }

    if app_type != "Application" || name.is_empty() || no_display || hidden {
        return None;
    }

    let cat_lower = categories.to_ascii_lowercase();
    let category = if cat_lower.contains("game") {
        Some("games".to_string())
    } else if cat_lower.contains("webbrowser") {
        Some("browsers".to_string())
    } else if cat_lower.contains("instantmessaging") || cat_lower.contains("chat") {
        Some("chat".to_string())
    } else if cat_lower.contains("terminalemulator") {
        Some("terminals".to_string())
    } else {
        None
    };

    Some(InstalledApp {
        label: name,
        match_type,
        match_value: stem.to_string(),
        source: source.to_string(),
        category,
        device_name: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use vesper_common::protocol::AppAction;

    #[test]
    fn parses_steam_flatpak_and_desktop_from_environ() {
        let raw = b"PATH=/usr/bin\0SteamAppId=1091500\0FLATPAK_ID=com.valvesoftware.Steam\0GIO_LAUNCHED_DESKTOP_FILE=/usr/share/applications/steam.desktop\0";
        let (fp, steam, desk) = parse_environ_bytes(raw);
        assert_eq!(fp.as_deref(), Some("com.valvesoftware.Steam"));
        assert_eq!(steam.as_deref(), Some("1091500"));
        assert_eq!(desk.as_deref(), Some("steam"));
    }

    #[test]
    fn specific_steam_rule_overrides_broad_games_category() {
        let game = RunningApp::from_metadata(
            4200,
            1001,
            "wine64-preloader".to_string(),
            "wine64-preloader".to_string(),
            None,
            Some("413150".to_string()),
            None,
        );
        assert_eq!(game.category.as_deref(), Some("games"));
        assert_eq!(game.app_key, "steam:413150");

        let rules = vec![
            AppRule {
                id: "r-cat".to_string(),
                child_uid: 1001,
                label: "All Games".to_string(),
                match_type: AppMatchType::Category,
                match_value: "games".to_string(),
                action: AppAction::Limit,
                daily_limit_mins: Some(60),
                allowed_day_mask: None,
                allowed_window: None,
            },
            AppRule {
                id: "r-stardew".to_string(),
                child_uid: 1001,
                label: "Stardew Valley".to_string(),
                match_type: AppMatchType::SteamAppId,
                match_value: "413150".to_string(),
                action: AppAction::Allow,
                daily_limit_mins: None,
                allowed_day_mask: None,
                allowed_window: None,
            },
        ];

        let matched = find_matching_rule(&rules, &game).expect("matched rule");
        assert_eq!(matched.id, "r-stardew");
        assert_eq!(matched.action, AppAction::Allow);
    }

    #[test]
    fn parses_steam_acf_and_filters_runtimes() {
        let stardew = r#"
"AppState"
{
    "appid"     "413150"
    "name"      "Stardew Valley"
}
"#;
        let app = parse_steam_acf(stardew).expect("stardew parsed");
        assert_eq!(app.match_type, AppMatchType::SteamAppId);
        assert_eq!(app.match_value, "413150");
        assert_eq!(app.label, "Stardew Valley");
        assert_eq!(app.category.as_deref(), Some("games"));

        let proton = r#"
"AppState"
{
    "appid"     "1493710"
    "name"      "Proton Experimental"
}
"#;
        assert!(parse_steam_acf(proton).is_none());
    }

    #[test]
    fn parses_desktop_entries_and_skips_nodisplay() {
        let visible = "[Desktop Entry]\nType=Application\nName=Prism Launcher\nCategories=Game;ActionGame;\n";
        let app = parse_desktop_entry(visible, "org.prismlauncher.PrismLauncher", AppMatchType::Flatpak, "flatpak")
            .expect("visible parsed");
        assert_eq!(app.label, "Prism Launcher");
        assert_eq!(app.match_value, "org.prismlauncher.PrismLauncher");
        assert_eq!(app.category.as_deref(), Some("games"));

        let hidden = "[Desktop Entry]\nType=Application\nName=Helper\nNoDisplay=true\n";
        assert!(parse_desktop_entry(hidden, "helper", AppMatchType::DesktopId, "desktop").is_none());
    }

    #[test]
    fn filters_out_system_plumbing_and_tracks_real_user_apps() {
        let known = std::collections::HashMap::from([
            ("blender".to_string(), "Blender".to_string()),
        ]);
        let steam_names = std::collections::HashMap::from([
            ("413150".to_string(), "Stardew Valley".to_string()),
        ]);

        // System daemons & CLI plumbing from real Linux desktops must NEVER be tracked
        for junk in [
            "bash",
            "cat",
            "bt-agent",
            "chrome_crashpad_handler",
            "dbus-monitor",
            "fcitx5",
            "fusermount3",
            "gdbus",
            "gnome-keyring-daemon",
            "gvfsd-metadata",
            "inotifywait",
            "random-cli-helper",
        ] {
            let app = RunningApp::from_metadata(100, 1001, junk.into(), junk.into(), None, None, None);
            assert!(
                !is_trackable_user_app(&app, false, &known),
                "system/CLI process '{junk}' should NOT be tracked as a user app"
            );
        }

        // Known browser is tracked and gets a friendly label
        let brave = RunningApp::from_metadata(200, 1001, "brave".into(), "brave".into(), None, None, None);
        assert!(is_trackable_user_app(&brave, false, &known));
        assert_eq!(friendly_app_label(&brave, &known, &steam_names), "Brave");

        let brave_origin = RunningApp::from_metadata(204, 1001, "brave-origin".into(), "brave-origin".into(), None, None, None);
        assert!(is_trackable_user_app(&brave_origin, false, &known));
        assert_eq!(brave_origin.category.as_deref(), Some("browsers"));
        assert_eq!(friendly_app_label(&brave_origin, &known, &steam_names), "Brave Origin");

        let brave_origin_fp = RunningApp::from_metadata(
            205, 1001, "zypak-helper".into(), "zypak-helper".into(), Some("com.brave.Origin".into()), None, None,
        );
        assert_eq!(brave_origin_fp.category.as_deref(), Some("browsers"));

        // Steam game is tracked and resolved via Steam manifest map
        let game = RunningApp::from_metadata(
            201, 1001, "wine64-preloader".into(), "wine64-preloader".into(), None, Some("413150".into()), None,
        );
        assert!(is_trackable_user_app(&game, false, &known));
        assert_eq!(friendly_app_label(&game, &known, &steam_names), "Stardew Valley");

        // Installed desktop app is tracked and resolved via known desktop map
        let blender = RunningApp::from_metadata(202, 1001, "blender".into(), "blender".into(), None, None, None);
        assert!(is_trackable_user_app(&blender, false, &known));
        assert_eq!(friendly_app_label(&blender, &known, &steam_names), "Blender");

        // Any explicitly rule-matched binary is still tracked
        let custom = RunningApp::from_metadata(203, 1001, "custom-tool".into(), "custom-tool".into(), None, None, None);
        assert!(is_trackable_user_app(&custom, true, &known));

        // Additional Linux game & chat Flatpaks classify into games/chat categories
        let sober = RunningApp::from_metadata(204, 1001, "sober".into(), "sober".into(), Some("org.vinegarhq.Sober".into()), None, None);
        assert_eq!(sober.category.as_deref(), Some("games"));
        let vesktop = RunningApp::from_metadata(205, 1001, "electron".into(), "electron".into(), Some("dev.vencord.Vesktop".into()), None, None);
        assert_eq!(vesktop.category.as_deref(), Some("chat"));
        let prism = RunningApp::from_metadata(206, 1001, "prismlauncher".into(), "prismlauncher".into(), Some("org.prismlauncher.PrismLauncher".into()), None, None);
        assert_eq!(prism.category.as_deref(), Some("games"));
    }
}

