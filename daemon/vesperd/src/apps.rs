use vesper_common::protocol::{AppMatchType, AppRule, InstalledApp};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use tracing::{debug, warn};

use crate::webhistory::{cleanup_snapshot, copy_sqlite_snapshot, open_snapshot_connection};

const MAX_ENVIRON_BYTES: usize = 64 * 1024;
const MAX_CMDLINE_BYTES: usize = 16 * 1024;

/// Plumbing / desktop-host / shell / coreutils / launcher-helper processes that should never be
/// tracked as standalone user apps.
const IGNORED_INFRA_BINARIES: &[&str] = &[
    "systemd", "sd-pam", "dbus-daemon", "dbus-broker", "dbus-broker-launch", "dbus-monitor", "gdbus",
    "pipewire", "pipewire-pulse", "wireplumber", "pulseaudio",
    "hyprland", "Hyprland", "hypridle", "hyprlock", "hyprpaper", "hyprsunset", "hyprpolkitagent",
    "hyprpicker", "hyprshot", "quickshell", "qs", "waybar", "mako", "dunst", "swaybg", "swayidle",
    "swaylock", "swaync", "swaync-client", "swayosd-server", "swayosd-client",
    "swayosd-libinput-backend", "swww", "swww-daemon", "awww", "awww-daemon",
    "walker", "elephant", "rofi", "wofi", "fuzzel", "tofi", "bemenu", "dmenu",
    "eww", "ags", "astal", "caelestia", "dms", "vicinae", "ulauncher",
    "cliphist", "wl-copy", "wl-paste", "wl-clip-persist", "wlsunset", "gammastep", "redshift",
    "kanshi", "shikane", "slurp", "grim", "wayfreeze", "udiskie", "herdr", "ttfx",
    "uwsm", "uwsm-app", "xdg-terminal-exec", "foot-server", "wezterm-mux-server",
    "tmux", "zellij", "screen",
    "xdg-desktop-portal", "xdg-desktop-portal-hyprland", "xdg-desktop-portal-gtk",
    "xdg-desktop-portal-kde", "xdg-desktop-portal-wlr", "xdg-document-portal",
    "xdg-permission-store", "xdg-dbus-proxy",
    "gvfsd", "gvfsd-fuse", "gvfsd-metadata", "gvfsd-trash", "gvfsd-network", "gvfsd-dnssd",
    "at-spi-bus-launcher", "at-spi2-registryd", "polkit-agent",
    "polkit-gnome-authentication-agent-1", "polkit-kde-authentication-agent-1",
    "ssh-agent", "gpg-agent", "pinentry", "dirmngr", "scdaemon", "keyboxd",
    "dconf-service", "gnome-keyring-daemon", "kwalletd5", "kwalletd6", "kded5", "kded6",
    "kglobalacceld", "kactivitymanagerd", "xembedsniproxy", "gmenudbusmenuproxy",
    "obexd", "mpris-proxy", "fcitx5", "fcitx", "bt-agent", "blueman-applet", "blueman-tray",
    "nm-applet", "fusermount", "fusermount3", "revokefs-fuse", "fuse-overlayfs",
    "p11-kit-server", "inotifywait",
    "chrome_crashpad_handler", "chrome-sandbox", "nacl_helper", "nacl_helper_bootstrap",
    "zypak-helper", "zypak-sandbox",
    "bwrap", "slirp4netns", "pasta", "flatpak-session-helper", "flatpak-portal",
    "flatpak-dbus-proxy", "flatpak-spawn",
    "steamwebhelper", "steamerrorreporter", "steam-runtime-launcher-service",
    "steam-runtime-supervisor", "pressure-vessel-adverb", "pressure-vessel-wrap",
    "pv-adverb", "srt-bwrap", "fossilize_replay", "gamemoded", "gamemoderun", "mangohud",
    "wineserver", "umu-run",
    "bash", "sh", "dash", "zsh", "fish", "cat", "sleep", "grep", "rg", "awk", "sed", "find", "fd",
    "xargs", "tee", "tail", "head", "env", "timeout", "socat", "jq", "curl", "wget", "git", "ssh",
    "sshd", "rsync", "tar", "gzip", "zstd", "python", "python3", "node", "perl", "ruby", "java",
    "dbus-launch", "xwayland", "Xwayland",
    "btop", "htop", "nvtop", "wiremix", "impala", "bluetui", "fastfetch", "alsamixer", "pulsemixer",
    "nmtui", "nvim", "vim", "vi", "nano",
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
    "bin:walker", "bin:elephant", "bin:swayosd-server", "bin:swayosd-client", "bin:swaync",
    "bin:swaync-client", "bin:cliphist", "bin:udiskie", "bin:herdr", "bin:ttfx", "bin:uwsm",
    "bin:uwsm-app", "bin:swww", "bin:awww", "bin:swww-daemon", "bin:awww-daemon",
    "bin:rofi", "bin:wofi", "bin:fuzzel", "bin:slurp", "bin:grim", "bin:foot-server",
    "desktop:foot-server", "bin:wezterm-mux-server", "bin:tmux", "bin:zellij",
    "bin:kwalletd5", "bin:kwalletd6", "bin:xembedsniproxy", "bin:gmenudbusmenuproxy",
    "bin:steamwebhelper", "bin:steamerrorreporter", "bin:reaper", "bin:wineserver",
    "bin:fossilize_replay", "bin:gamemoded", "bin:mangohud", "bin:zypak-helper",
    "bin:zypak-sandbox", "bin:pulseaudio", "bin:wireplumber", "bin:vesperctl", "bin:vesperd",
    "bin:vesper-console", "bin:gliff", "bin:gliff-server", "bin:tailscaled", "bin:tailscale",
    "bin:btop", "bin:htop", "bin:wiremix", "bin:impala", "bin:bluetui", "bin:nvim", "bin:vim",
    "bin:electron",
];

/// Setting key guarding the one-time cleanup of historical `foot` and `wine*-preloader` rows
/// recorded before cmdline filtering separated Omarchy's screensaver/server and Wine helpers.
pub const STALE_APP_PRUNE_SETTING_KEY: &str = "pruned_stale_foot_and_wine_v1";

pub const ONE_TIME_STALE_APP_KEYS: &[&str] = &[
    "bin:foot",
    "desktop:foot",
    "bin:footclient",
    "desktop:footclient",
    "bin:wine64-preloader",
    "bin:wine-preloader",
];

const GAME_BINARIES: &[&str] = &[
    "steam",
    "gamescope",
    "lutris",
    "heroic",
    "prismlauncher",
    "minecraft-launcher",
    "minecraft",
    "modrinth-app",
    "atlauncher",
    "polymc",
    "multimc",
    "retroarch",
    "bottles",
    "sober",
    "vinegar",
    "minetest",
    "luanti",
    "itch",
    "supertuxkart",
    "supertux2",
    "pyrogenesis",
    "0ad",
    "wesnoth",
    "openttd",
    "xonotic-glx",
    "xonotic-sdl",
    "veloren-voxygen",
    "dolphin-emu",
    "pcsx2-qt",
    "pcsx2",
    "rpcs3",
    "ryujinx",
    "duckstation-qt",
    "melonds",
    "mgba-qt",
    "ppsspp",
    "ppssppsdl",
    "scummvm",
    "dosbox",
    "dosbox-x",
    "gzdoom",
    "openmw",
    "hedgewars",
    "ddnet",
    "teeworlds",
    "factorio",
    "terraria",
    "celeste",
    "hollow_knight",
    "stardewvalley",
    "mindustry",
    "cataclysm-tiles",
    "warzone2100",
    "freeciv-gtk3",
    "freeciv-qt",
    "widelands",
    "endless-sky",
    "unciv",
    "frozen-bubble",
];

const BROWSER_BINARIES: &[&str] = &[
    "firefox",
    "firefox-esr",
    "firefox-bin",
    "brave",
    "brave-browser",
    "brave-origin",
    "brave-origin-beta",
    "brave-origin-nightly",
    "chromium",
    "chrome",
    "google-chrome",
    "google-chrome-stable",
    "vivaldi-bin",
    "vivaldi-stable",
    "zen-bin",
    "zen",
    "librewolf",
    "librewolf-bin",
    "epiphany",
    "helium",
    "helium-browser",
    "microsoft-edge",
    "msedge",
    "floorp",
    "floorp-bin",
    "waterfox",
    "waterfox-bin",
    "opera",
    "tor-browser",
];

const TERMINAL_BINARIES: &[&str] = &[
    "alacritty",
    "ghostty",
    "kitty",
    "foot",
    "footclient",
    "wezterm-gui",
    "wezterm",
    "konsole",
    "gnome-terminal",
];

const CHAT_BINARIES: &[&str] = &[
    "discord",
    "discord-canary",
    "discord-ptb",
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
    "zapzap",
    "cinny",
    "fractal",
    "nheko",
    "halloy",
    "hexchat",
];

/// Windows / Wine OS and launcher helper executables that must not be tracked as standalone games
/// when running outside a SteamAppId context.
const WINDOWS_WINE_HELPER_EXES: &[&str] = &[
    "services.exe",
    "winedevice.exe",
    "plugplay.exe",
    "svchost.exe",
    "rpcss.exe",
    "explorer.exe",
    "tabtip.exe",
    "conhost.exe",
    "start.exe",
    "wineboot.exe",
    "rundll32.exe",
    "msiexec.exe",
    "winedbg.exe",
    "winecfg.exe",
    "regedit.exe",
    "cmd.exe",
    "taskmgr.exe",
    "winemenubuilder.exe",
    "spoolsv.exe",
    "winlogon.exe",
    "csrss.exe",
    "lsass.exe",
    "smss.exe",
    "dwm.exe",
    "ntoskrnl.exe",
    "wmiprvse.exe",
    "mscorsvw.exe",
    "crashpad_handler.exe",
    "crashreportclient.exe",
    "epicwebhelper.exe",
    "unrealcefsubprocess.exe",
    "qtwebengineprocess.exe",
    "steamwebhelper.exe",
    "vcredist_x64.exe",
    "vcredist_x86.exe",
    "dxsetup.exe",
    "dotnetfx.exe",
];

/// Terminal-hosted OS/Omarchy utilities that should never be attributed as user terminal sessions.
const OMARCHY_TERMINAL_HELPER_CMDS: &[&str] = &[
    "ttfx",
    "wiremix",
    "impala",
    "bluetui",
    "btop",
    "htop",
    "nvtop",
    "fastfetch",
    "alsamixer",
    "pulsemixer",
    "nmtui",
    "vesperctl",
    "vesperd",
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
            (format!("steam:{appid}"), format!("Steam Game #{appid}"))
        } else if let Some(ref fp) = flatpak_id {
            (format!("flatpak:{fp}"), friendly_flatpak_fallback(fp))
        } else if let Some(ref desk) = desktop_id {
            (format!("desktop:{desk}"), friendly_desktop_fallback(desk))
        } else {
            let clean_label = friendly_binary_label(&primary_bin)
                .unwrap_or_else(|| primary_bin.clone());
            (
                format!("bin:{}", primary_bin.to_ascii_lowercase()),
                clean_label,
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
    /// Every process of this user, also those that are not an app.
    fn list_pids(&self, uid: u32) -> Vec<u32>;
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
        proc_pids().filter_map(|pid| inspect_proc_pid(pid, &target_uids)).collect()
    }

    fn list_pids(&self, uid: u32) -> Vec<u32> {
        let owner = |pid: u32| parse_real_uid(&fs::read_to_string(format!("/proc/{pid}/status")).ok()?);
        proc_pids().filter(|pid| owner(*pid) == Some(uid)).collect()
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

fn read_bounded_bytes(path: &Path, max_bytes: usize) -> Vec<u8> {
    let Ok(mut file) = File::open(path) else {
        return Vec::new();
    };
    let mut buf = vec![0u8; max_bytes];
    let n = file.read(&mut buf).unwrap_or(0);
    buf.truncate(n);
    buf
}

/// The app ID in a Flatpak sandbox's `.flatpak-info`. The folder belongs to the child, so anything but
/// a plain file is ignored: opening a pipe would hang the scan.
fn sandbox_flatpak_id(root: &Path) -> Option<String> {
    let mut file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(root.join(".flatpak-info"))
        .ok()
        .filter(|f| f.metadata().is_ok_and(|m| m.is_file()))?
        .take(MAX_ENVIRON_BYTES as u64);
    let mut raw = Vec::new();
    file.read_to_end(&mut raw).ok()?;
    String::from_utf8_lossy(&raw).lines().find_map(|l| l.strip_prefix("name=")).map(str::to_string)
}

fn proc_pids() -> impl Iterator<Item = u32> {
    fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).filter(|pid| *pid > 1)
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

    let cmdline_bytes = read_bounded_bytes(&proc_dir.join("cmdline"), MAX_CMDLINE_BYTES);
    // The sandbox itself says which Flatpak app it holds, so its own file is used, not the variable.
    let environ = read_bounded_bytes(&proc_dir.join("environ"), MAX_ENVIRON_BYTES);
    let mut environ_bytes = environ.split(|&b| b == 0).filter(|e| !e.starts_with(b"FLATPAK_ID=")).collect::<Vec<_>>().join(&0);
    if let Some(id) = sandbox_flatpak_id(&proc_dir.join("root")) {
        environ_bytes.extend_from_slice(format!("\0FLATPAK_ID={id}").as_bytes());
    }

    let app = parse_proc_process(pid, uid, comm, exe_name, &cmdline_bytes, &environ_bytes)?;
    debug!(
        pid,
        uid,
        exe = %app.exe_name,
        key = %app.app_key,
        steam = ?app.steam_appid,
        flatpak = ?app.flatpak_id,
        category = ?app.category,
        "scanned user process"
    );
    Some(app)
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct ProcEnviron {
    flatpak_id: Option<String>,
    steam_appid: Option<String>,
    desktop_id: Option<String>,
    desktop_file_pid: Option<u32>,
    lutris_game_uuid: Option<String>,
    heroic_app_name: Option<String>,
    is_umu_game: bool,
}

fn parse_proc_environ_bytes(raw: &[u8]) -> ProcEnviron {
    let mut env = ProcEnviron::default();
    let mut fallback_game_id: Option<String> = None;
    let mut compat_data_appid: Option<String> = None;

    for entry in raw.split(|&b| b == 0) {
        let Ok(kv) = std::str::from_utf8(entry) else {
            continue;
        };
        if let Some(val) = kv.strip_prefix("FLATPAK_ID=") {
            let v = val.trim();
            if !v.is_empty() {
                env.flatpak_id = Some(v.to_string());
            }
        } else if let Some(val) = kv
            .strip_prefix("SteamAppId=")
            .or_else(|| kv.strip_prefix("STEAM_COMPAT_APP_ID="))
            .or_else(|| kv.strip_prefix("SteamOverlayGameId="))
        {
            if let Some(id) = parse_valid_steam_appid(val) {
                env.steam_appid = Some(id);
            }
        } else if let Some(val) = kv.strip_prefix("SteamGameId=") {
            if let Some(id) = parse_valid_steam_appid(val) {
                fallback_game_id = Some(id);
            }
        } else if let Some(val) = kv.strip_prefix("STEAM_COMPAT_DATA_PATH=") {
            if let Some(id) = extract_compatdata_appid(val) {
                compat_data_appid = Some(id);
            }
        } else if let Some(val) = kv.strip_prefix("GIO_LAUNCHED_DESKTOP_FILE=")
            && let Some(fname) = Path::new(val.trim()).file_name().and_then(|n| n.to_str())
        {
            let stripped = fname.trim_end_matches(".desktop");
            if !stripped.is_empty() {
                env.desktop_id = Some(stripped.to_string());
            }
        } else if let Some(val) = kv.strip_prefix("GIO_LAUNCHED_DESKTOP_FILE_PID=") {
            env.desktop_file_pid = val.trim().parse::<u32>().ok();
        } else if let Some(val) = kv.strip_prefix("LUTRIS_GAME_UUID=") {
            let v = val.trim();
            if !v.is_empty() {
                env.lutris_game_uuid = Some(v.to_string());
            }
        } else if let Some(val) = kv
            .strip_prefix("HEROIC_APP_NAME=")
            .or_else(|| kv.strip_prefix("LEGENDARY_APP_NAME="))
        {
            let v = val.trim();
            if !v.is_empty() {
                env.heroic_app_name = Some(v.to_string());
            }
        } else if let Some(val) = kv.strip_prefix("GAMEID=") {
            let v = val.trim();
            if !v.is_empty() && v != "0" {
                env.is_umu_game = true;
            }
        }
    }

    if env.steam_appid.is_none() {
        env.steam_appid = fallback_game_id.or(compat_data_appid);
    }
    env
}

fn parse_valid_steam_appid(val: &str) -> Option<String> {
    let v = val.trim();
    if v.is_empty() || v == "0" || !v.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    // Real Steam AppIDs fit in u32; non-Steam shortcut IDs use 64-bit masked numbers.
    v.parse::<u32>().ok().filter(|&n| n > 0).map(|n| n.to_string())
}

fn extract_compatdata_appid(path: &str) -> Option<String> {
    let parts: Vec<&str> = path.trim().split('/').filter(|s| !s.is_empty()).collect();
    for pair in parts.windows(2) {
        if pair[0].eq_ignore_ascii_case("compatdata")
            && let Some(id) = parse_valid_steam_appid(pair[1])
        {
            return Some(id);
        }
    }
    None
}

fn split_cmdline_bytes(raw: &[u8]) -> Vec<String> {
    raw.split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect()
}

fn path_basename(s: &str) -> &str {
    let trimmed = s.trim();
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(trimmed)
}

/// Parses a single `/proc/<pid>` snapshot (status/comm/exe/cmdline/environ) into a `RunningApp`,
/// rejecting OS/Wayland/Omarchy plumbing (including `foot --server` and `foot --app-id=org.omarchy.*`),
/// attributing script/runtime wrappers (Steam `reaper`, Proton/Wine games, Minecraft `java`,
/// Lutris/Bottles `python3`, Arch system `electron` apps), and dropping inherited launcher desktop IDs.
pub fn parse_proc_process(
    pid: u32,
    uid: u32,
    comm: String,
    exe_name: String,
    cmdline_bytes: &[u8],
    environ_bytes: &[u8],
) -> Option<RunningApp> {
    let args = split_cmdline_bytes(cmdline_bytes);
    let mut env = parse_proc_environ_bytes(environ_bytes);

    let mut primary_bin = if !exe_name.is_empty() {
        exe_name
    } else {
        comm.clone()
    };
    if primary_bin.is_empty() {
        return None;
    }
    let lower_bin = primary_bin.to_ascii_lowercase();

    // 1. Reject headless terminal servers (e.g. `foot --server`) and Omarchy screensaver /
    //    system-TUI terminal wrappers (`foot --app-id=org.omarchy.screensaver -e omarchy-screensaver`).
    if is_ignored_terminal_invocation(&lower_bin, &args, env.desktop_id.as_deref()) {
        return None;
    }
    if lower_bin == "footclient" {
        primary_bin = "foot".to_string();
    }

    // 2. Steam's `reaper SteamLaunch AppId=<id> -- ...` wrapper: attribute directly to the Steam game,
    //    or ignore if it is a bare Steam wrapper without an AppId.
    if lower_bin == "reaper" {
        if let Some(appid) = extract_reaper_steam_appid(&args) {
            env.steam_appid = Some(appid);
        } else if args.iter().any(|a| {
            a == "SteamLaunch" || a.contains("/Steam/") || a.contains("/steam/") || a.contains("steamapps")
        }) {
            return None;
        }
    }

    // 3. Sanitize `GIO_LAUNCHED_DESKTOP_FILE`: drop infra desktop IDs and inherited terminal/launcher
    //    desktop IDs from child processes whose PID differs from `GIO_LAUNCHED_DESKTOP_FILE_PID`.
    if let Some(ref desk) = env.desktop_id {
        if is_ignored_desktop_id(desk) {
            env.desktop_id = None;
        } else if let Some(dpid) = env.desktop_file_pid
            && dpid != pid
            && is_inheritable_launcher_desktop_id(desk)
            && !desktop_matches_bin(desk, &primary_bin)
        {
            env.desktop_id = None;
        }
    }

    // A browser or chat app opened from a game inherits the game's Steam ID, but is not the game.
    if matches!(infer_category(&primary_bin, None, None).as_deref(), Some("browsers" | "chat")) {
        env.steam_appid = None;
    }

    // 4. Steam games (native + Proton/Wine/reaper) always attribute to `steam:<appid>`.
    if env.steam_appid.is_some() {
        return Some(RunningApp::from_metadata(
            pid,
            uid,
            comm,
            primary_bin,
            env.flatpak_id,
            env.steam_appid,
            env.desktop_id,
        ));
    }

    // 5. Flatpak apps always attribute to `flatpak:<id>` (excluding host-side sandbox plumbing).
    if env.flatpak_id.is_some() {
        if matches!(
            lower_bin.as_str(),
            "bwrap"
                | "xdg-dbus-proxy"
                | "flatpak-dbus-proxy"
                | "flatpak-session-helper"
                | "flatpak-portal"
                | "flatpak-spawn"
        ) {
            return None;
        }
        return Some(RunningApp::from_metadata(
            pid,
            uid,
            comm,
            primary_bin,
            env.flatpak_id,
            None,
            env.desktop_id,
        ));
    }

    // 6. Non-Steam Wine / Proton game processes (Lutris, Heroic, Bottles, standalone Wine).
    if is_wine_loader_bin(&lower_bin) {
        let (norm_bin, friendly) = extract_wine_game_identity(&args, &comm)?;
        let mut app = RunningApp::from_metadata(
            pid,
            uid,
            comm,
            norm_bin.clone(),
            None,
            None,
            None,
        );
        app.category = Some("games".to_string());
        app.app_key = format!("bin:{norm_bin}");
        app.app_label = friendly;
        return Some(app);
    }

    // 7. Native Java Minecraft processes (launched via PrismLauncher, Modrinth, ATLauncher,
    //    official Minecraft Launcher, etc., even after the launcher closes).
    if matches!(lower_bin.as_str(), "java" | "javaw") {
        if is_minecraft_java_cmdline(&args) {
            let mut app = RunningApp::from_metadata(
                pid,
                uid,
                comm,
                "minecraft".to_string(),
                None,
                None,
                None,
            );
            app.category = Some("games".to_string());
            app.app_key = "bin:minecraft".to_string();
            app.app_label = "Minecraft".to_string();
            return Some(app);
        }
        return None;
    }

    // 8. Known user-facing Python apps on Linux/Arch (Lutris, Bottles, Anki, Calibre, Ren'Py, etc.).
    if is_python_interpreter(&lower_bin) {
        if let Some((script_bin, forced_category)) = extract_python_user_app(&args) {
            let mut app = RunningApp::from_metadata(
                pid,
                uid,
                comm,
                script_bin,
                None,
                None,
                env.desktop_id,
            );
            if let Some(cat) = forced_category {
                app.category = Some(cat.to_string());
            }
            return Some(app);
        }
        return None;
    }

    // 9. System Electron runtime apps on Arch/Omarchy (e.g. `/usr/lib/electron32/electron /usr/lib/obsidian/app.asar`).
    if is_electron_runtime(&lower_bin) {
        if let Some(electron_app) = extract_electron_app_name(&args) {
            return Some(RunningApp::from_metadata(
                pid,
                uid,
                comm,
                electron_app,
                None,
                None,
                env.desktop_id,
            ));
        }
        return None;
    }

    // 10. Reject OS/Wayland/Omarchy/Steam/Wine/CLI plumbing.
    if is_ignored_infra(&primary_bin) {
        return None;
    }

    let mut app = RunningApp::from_metadata(
        pid,
        uid,
        comm,
        primary_bin,
        None,
        None,
        env.desktop_id,
    );

    // 11. Native Linux games launched through Lutris / Heroic / UMU inherit game env markers
    //     even when the binary itself has no `.desktop` entry.
    if (env.lutris_game_uuid.is_some() || env.heroic_app_name.is_some() || env.is_umu_game)
        && app.category.is_none()
    {
        app.category = Some("games".to_string());
    }

    Some(app)
}

fn is_ignored_terminal_invocation(lower_bin: &str, args: &[String], desktop_id: Option<&str>) -> bool {
    if !TERMINAL_BINARIES.contains(&lower_bin) {
        return false;
    }
    if let Some(desk) = desktop_id {
        let dl = desk.trim().to_ascii_lowercase();
        if dl == "foot-server" || dl.starts_with("org.omarchy.") || dl.starts_with("omarchy-") {
            return true;
        }
    }
    let mut expect_id_value = false;
    let mut skip_next_value = false;
    let mut after_exec_flag = false;
    for arg in args.iter().skip(1) {
        let low = arg.to_ascii_lowercase();
        if expect_id_value {
            expect_id_value = false;
            if is_omarchy_or_screensaver_app_id(&low) {
                return true;
            }
            continue;
        }
        if skip_next_value {
            skip_next_value = false;
            continue;
        }
        if !after_exec_flag {
            // `foot --server` / `foot -s` / `foot --server=/path/to.sock`
            if matches!(lower_bin, "foot" | "footclient")
                && (low == "--server"
                    || low.starts_with("--server=")
                    || low == "-s"
                    || low.starts_with("-s="))
            {
                return true;
            }
            if matches!(low.as_str(), "--app-id" | "-a" | "--class" | "--name" | "-T" | "--title") {
                expect_id_value = true;
                continue;
            }
            if matches!(
                low.as_str(),
                "-c" | "--config"
                    | "-D"
                    | "--working-directory"
                    | "-f"
                    | "--font"
                    | "-t"
                    | "--term"
                    | "-w"
                    | "--window-size-pixels"
                    | "-W"
                    | "--window-size-chars"
                    | "-o"
                    | "--override"
                    | "-d"
                    | "--log-level"
                    | "-p"
                    | "--print-pid"
                    | "-S"
                    | "--server-socket"
            ) {
                skip_next_value = true;
                continue;
            }
            for prefix in ["--app-id=", "-a=", "--class=", "--name=", "--title="] {
                if let Some(val) = low.strip_prefix(prefix)
                    && is_omarchy_or_screensaver_app_id(val)
                {
                    return true;
                }
            }
            if matches!(low.as_str(), "-e" | "--command" | "--") {
                after_exec_flag = true;
                continue;
            }
            // Positional command on `foot [opts] <cmd>` (not starting with `-`).
            if !low.starts_with('-') && is_ignored_terminal_subcommand(arg) {
                return true;
            }
        } else if is_ignored_terminal_subcommand(arg) {
            return true;
        }
    }
    false
}

fn is_omarchy_or_screensaver_app_id(val_lower: &str) -> bool {
    val_lower.starts_with("org.omarchy.")
        || val_lower.starts_with("com.omarchy.")
        || val_lower.starts_with("omarchy-")
        || val_lower.contains("screensaver")
}

fn is_ignored_terminal_subcommand(arg: &str) -> bool {
    let base = path_basename(arg).to_ascii_lowercase();
    base.starts_with("omarchy-")
        || OMARCHY_TERMINAL_HELPER_CMDS.iter().any(|c| *c == base)
}

fn extract_reaper_steam_appid(args: &[String]) -> Option<String> {
    let mut saw_steam_launch = false;
    let mut appid = None;
    for arg in args {
        if arg == "SteamLaunch" {
            saw_steam_launch = true;
        } else if let Some(val) = arg.strip_prefix("AppId=") {
            appid = parse_valid_steam_appid(val);
        }
    }
    if saw_steam_launch { appid } else { None }
}

fn is_wine_loader_bin(lower_bin: &str) -> bool {
    matches!(
        lower_bin,
        "wine" | "wine64" | "wine-preloader" | "wine64-preloader" | "wine-stable" | "wine-staging"
    )
}

/// Strips a trailing `.exe`. Names come from the child's processes, so they can hold any Unicode text.
fn strip_exe_suffix(name: &str) -> Option<&str> {
    let (stem, ext) = name.split_at_checked(name.len().checked_sub(4)?)?;
    (!stem.is_empty() && ext.eq_ignore_ascii_case(".exe")).then_some(stem)
}

fn extract_wine_game_identity(args: &[String], comm: &str) -> Option<(String, String)> {
    let mut candidate_exe: Option<String> = None;
    for arg in args {
        let base = path_basename(arg);
        if strip_exe_suffix(base).is_some() {
            candidate_exe = Some(base.to_string());
            break;
        }
    }
    if candidate_exe.is_none() {
        let base = path_basename(comm);
        if strip_exe_suffix(base).is_some() {
            candidate_exe = Some(base.to_string());
        }
    }
    let exe = candidate_exe?;
    let exe_low = exe.to_ascii_lowercase();
    if WINDOWS_WINE_HELPER_EXES.iter().any(|h| *h == exe_low)
        || exe_low.ends_with("crashpad_handler.exe")
        || exe_low.starts_with("ndp")
    {
        return None;
    }
    let cleaned = clean_game_exe_stem(&exe);
    if cleaned.is_empty() {
        return None;
    }
    let norm = cleaned
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect::<String>();
    let norm = norm
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if norm.is_empty() {
        return None;
    }
    let friendly = humanize_game_name(&cleaned);
    Some((norm, friendly))
}

fn clean_game_exe_stem(exe: &str) -> String {
    let mut stem = strip_exe_suffix(exe.trim()).unwrap_or(exe.trim());
    let suffixes = [
        "-win64-shipping",
        "-win32-shipping",
        "_win64_shipping",
        "-shipping",
        "_win64",
        "_win32",
        "_x86_64",
        ".x86_64",
        "_x64",
        "-x64",
        "_64",
        "_dx12",
        "_dx11",
        "_vulkan",
    ];
    let mut changed = true;
    while changed {
        changed = false;
        let low = stem.to_ascii_lowercase();
        for suf in suffixes {
            if low.ends_with(suf) && stem.len() > suf.len() {
                stem = &stem[..stem.len() - suf.len()];
                changed = true;
                break;
            }
        }
    }
    stem.trim_matches(['-', '_', ' ', '.']).to_string()
}

fn humanize_game_name(raw: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = raw.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c == '_' || c == '-' {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
            continue;
        }
        if i > 0
            && c.is_ascii_uppercase()
            && (chars[i - 1].is_ascii_lowercase()
                || (chars[i - 1].is_ascii_uppercase()
                    && chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase())))
            && !out.ends_with(' ')
        {
            out.push(' ');
        }
        out.push(c);
    }
    out.split_whitespace()
        .map(|word| {
            let mut ch = word.chars();
            match ch.next() {
                Some(first) if word.chars().all(|c| !c.is_ascii_uppercase()) => {
                    first.to_uppercase().collect::<String>() + ch.as_str()
                }
                _ => word.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_minecraft_java_cmdline(args: &[String]) -> bool {
    args.iter().any(|arg| {
        let low = arg.to_ascii_lowercase();
        low.contains("net.minecraft.client.main.main")
            || low.contains("net.minecraft.launchwrapper.launch")
            || low.contains("net.fabricmc.loader")
            || low.contains("cpw.mods.bootstraplauncher")
            || low.contains("org.quiltmc.loader")
            || low.contains("net.neoforged.")
            || low.contains("net.minecraftforge.")
            || low.starts_with("-dminecraft.launcher")
            || low.contains("/.minecraft/")
            || low.contains("/prismlauncher/instances/")
            || low.contains("/modrinthapp/profiles/")
            || low.contains("/atlauncher/instances/")
            || low.contains("/polymc/instances/")
            || low.contains("/multimc/instances/")
    })
}

fn is_python_interpreter(lower_bin: &str) -> bool {
    lower_bin == "python"
        || lower_bin == "python3"
        || (lower_bin.starts_with("python3.") && lower_bin[8..].chars().all(|c| c.is_ascii_digit()))
}

fn extract_python_user_app(args: &[String]) -> Option<(String, Option<&'static str>)> {
    let mut i = 1;
    while i < args.len() {
        let arg = &args[i];
        if arg == "-m" {
            if let Some(mod_name) = args.get(i + 1) {
                let low = mod_name.to_ascii_lowercase();
                return match low.as_str() {
                    "aqt" | "anki" => Some(("anki".to_string(), None)),
                    "lutris" => Some(("lutris".to_string(), Some("games"))),
                    "bottles" => Some(("bottles".to_string(), Some("games"))),
                    "thonny" => Some(("thonny".to_string(), None)),
                    "mu" => Some(("mu-editor".to_string(), None)),
                    _ => None,
                };
            }
            return None;
        }
        if arg == "-c" {
            return None;
        }
        if arg.starts_with('-') {
            i += 1;
            continue;
        }
        let base = path_basename(arg).to_ascii_lowercase();
        let stem = base.strip_suffix(".py").unwrap_or(&base);
        return match stem {
            "lutris" => Some(("lutris".to_string(), Some("games"))),
            "bottles" => Some(("bottles".to_string(), Some("games"))),
            "anki" => Some(("anki".to_string(), None)),
            "calibre" => Some(("calibre".to_string(), None)),
            "thonny" => Some(("thonny".to_string(), None)),
            "mu-editor" => Some(("mu-editor".to_string(), None)),
            "kodi" => Some(("kodi".to_string(), None)),
            "renpy" => Some(("renpy".to_string(), Some("games"))),
            _ if arg.to_ascii_lowercase().contains("/renpy/") => {
                Some(("renpy".to_string(), Some("games")))
            }
            _ => None,
        };
    }
    None
}

fn is_electron_runtime(lower_bin: &str) -> bool {
    lower_bin == "electron"
        || (lower_bin.starts_with("electron")
            && lower_bin[8..].chars().all(|c| c.is_ascii_digit()))
}

fn extract_electron_app_name(args: &[String]) -> Option<String> {
    let is_chromium_subproc = args.iter().any(|a| a.starts_with("--type="));
    for arg in args.iter().skip(1) {
        let candidate = arg.strip_prefix("--app-path=").unwrap_or(arg);
        if candidate.starts_with('-') {
            continue;
        }
        let low = candidate.to_ascii_lowercase();
        if low.ends_with(".asar") || low.contains("/usr/lib/") || low.contains("/opt/") {
            for seg in candidate.split('/').rev() {
                let s = seg.to_ascii_lowercase();
                if s.is_empty()
                    || matches!(
                        s.as_str(),
                        "app.asar" | "resources" | "app" | "usr" | "lib" | "opt" | "share" | "bin"
                    )
                    || s.ends_with(".asar")
                    || s.ends_with(".js")
                    || s.ends_with(".mjs")
                {
                    continue;
                }
                return Some(normalize_electron_segment(&s));
            }
        }
    }
    if is_chromium_subproc {
        return None;
    }
    None
}

fn normalize_electron_segment(seg: &str) -> String {
    match seg {
        "heroic" | "heroic-games-launcher" => "heroic".to_string(),
        "element" | "element-desktop" => "element-desktop".to_string(),
        "signal" | "signal-desktop" => "signal-desktop".to_string(),
        "code" | "code-oss" | "visual-studio-code" => "code".to_string(),
        "codium" | "vscodium" => "vscodium".to_string(),
        "discord" => "discord".to_string(),
        "vesktop" => "vesktop".to_string(),
        "armcord" => "armcord".to_string(),
        "legcord" => "legcord".to_string(),
        "webcord" => "webcord".to_string(),
        "equibop" => "equibop".to_string(),
        "slack" => "slack".to_string(),
        "obsidian" => "obsidian".to_string(),
        "ferdium" => "ferdium".to_string(),
        "beeper" => "beeper".to_string(),
        "freetube" => "freetube".to_string(),
        "turbowarp" | "turbowarp-desktop" => "turbowarp".to_string(),
        "scratch" | "scratch-desktop" => "scratch".to_string(),
        other => other.to_string(),
    }
}

fn is_inheritable_launcher_desktop_id(desk: &str) -> bool {
    let low = desk.trim().trim_end_matches(".desktop").to_ascii_lowercase();
    let tail = low.rsplit('.').next().unwrap_or(&low);
    TERMINAL_BINARIES.iter().any(|t| *t == tail || *t == low)
        || matches!(
            tail,
            "walker" | "rofi" | "wofi" | "fuzzel" | "quickshell" | "steam" | "lutris" | "heroic" | "hgl"
        )
        || low.starts_with("org.omarchy.")
        || low.starts_with("omarchy-")
}

fn desktop_matches_bin(desk: &str, bin: &str) -> bool {
    let dl = desk.trim().trim_end_matches(".desktop").to_ascii_lowercase();
    let tail = dl.rsplit('.').next().unwrap_or(&dl);
    let bl = bin.trim().to_ascii_lowercase();
    dl == bl || tail == bl || (tail == "footclient" && bl == "foot")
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
        || lower.ends_with("crashpad-handler")
        || lower.ends_with("-crash-handler")
        || lower.starts_with("gvfs")
        || lower.starts_with("dbus-")
        || lower.starts_with("xdg-")
        || lower.starts_with("at-spi")
        || lower.starts_with("fcitx")
        || lower.starts_with("ibus-")
        || lower.starts_with("fusermount")
        || lower.starts_with("gnome-keyring")
        || lower.starts_with("hypr")
        || lower.starts_with("omarchy-")
        || lower.starts_with("wl-")
        || lower.starts_with("systemd-")
        || lower.starts_with("polkit")
        || lower.starts_with("pipewire")
        || lower.starts_with("kworker")
        || lower.starts_with("gsd-")
        || lower.starts_with("goa-")
        || lower.starts_with("evolution-")
        || lower.starts_with("tracker-miner")
        || lower.starts_with("localsearch")
        || lower.starts_with("tinysparql")
        || lower.starts_with("pinentry-")
        || lower.starts_with("flatpak-")
        || lower.starts_with("pressure-vessel")
        || lower.starts_with("steam-runtime")
        || lower.starts_with("swayosd")
        || lower.starts_with("swaync")
        || lower.starts_with("kwallet")
        || lower.starts_with("uwsm")
        || lower.starts_with("elephant-")
        || lower.starts_with("vesper-")
        || is_python_interpreter(&lower)
}

/// Returns true if a `.desktop` file stem belongs to OS/Omarchy/Vesper plumbing or a background
/// server entry that must not be listed or tracked as a user-facing app.
pub fn is_ignored_desktop_id(stem: &str) -> bool {
    let low = stem.trim().trim_end_matches(".desktop").to_ascii_lowercase();
    if low.is_empty() {
        return true;
    }
    if matches!(
        low.as_str(),
        "vesper"
            | "dev.deusvult.vesper"
            | "foot-server"
            | "footclient"
            | "walker"
            | "elephant"
            | "rofi"
            | "rofi-theme-selector"
            | "wofi"
            | "fuzzel"
            | "waybar"
            | "quickshell"
            | "org.freedesktop.xwayland"
            | "avahi-discover"
            | "bssh"
            | "bvnc"
            | "qv4l2"
            | "qvidcap"
            | "lstopo"
            | "uuctl"
            | "xgps"
            | "xgpsspeed"
            | "xdvi"
            | "qt5ct"
            | "qt6ct"
            | "kvantummanager"
            | "nwg-look"
            | "cmake-gui"
            | "dconf-editor"
            | "seahorse"
            | "cups"
            | "system-config-printer"
            | "nm-connection-editor"
            | "nm-applet"
            | "uxterm"
            | "xterm"
            | "btop"
            | "htop"
            | "nvim"
            | "vim"
    ) {
        return true;
    }
    low.starts_with("vesper-")
        || low.starts_with("dev.deusvult.vesper")
        || low.starts_with("omarchy-")
        || low.starts_with("org.omarchy.")
        || low.starts_with("hypr")
        || low.starts_with("xdg-")
        || low.starts_with("polkit")
        || low.starts_with("gvfs")
        || low.starts_with("fcitx")
        || low.starts_with("org.fcitx.")
        || low.starts_with("ibus-")
        || low.starts_with("blueman-")
        || low.starts_with("swayosd")
        || low.starts_with("swaync")
        || low.starts_with("kbd-layout-viewer")
        || low.starts_with("gcr-")
        || low.starts_with("linguist")
        || low.starts_with("designer")
        || low.starts_with("assistant")
        || low.starts_with("qdbusviewer")
}

/// Returns true if a persisted/synced `app_key` (e.g. `bin:walker`, `desktop:foot-server`)
/// represents pure OS/desktop plumbing and should be rejected on Hub sync import or pruned.
pub fn is_ignored_app_key(app_key: &str) -> bool {
    let trimmed = app_key.trim();
    if trimmed.is_empty() {
        return true;
    }
    if LEGACY_INFRA_APP_KEYS.iter().any(|k| k.eq_ignore_ascii_case(trimmed)) {
        return true;
    }
    if let Some(bin) = trimmed.strip_prefix("bin:").or_else(|| trimmed.strip_prefix("BIN:")) {
        return is_ignored_infra(bin) || bin.eq_ignore_ascii_case("electron") || bin.eq_ignore_ascii_case("reaper");
    }
    if let Some(desk) = trimmed.strip_prefix("desktop:").or_else(|| trimmed.strip_prefix("DESKTOP:")) {
        return is_ignored_desktop_id(desk);
    }
    false
}

#[derive(Debug, Clone)]
pub struct DesktopAppMeta {
    pub desktop_id: Option<String>,
    pub label: String,
    pub category: Option<String>,
}

/// Enriched lookup index built from installed Steam, Heroic, Lutris, Flatpak, and `.desktop` apps.
#[derive(Debug, Clone, Default)]
pub struct InstalledAppIndex {
    pub by_steam: HashMap<String, String>,
    pub by_flatpak: HashMap<String, (String, Option<String>)>,
    pub by_desktop: HashMap<String, DesktopAppMeta>,
    pub by_bin: HashMap<String, DesktopAppMeta>,
}

#[derive(Debug, Clone, Default)]
pub struct InstalledCatalog {
    pub apps: Vec<InstalledApp>,
    pub index: InstalledAppIndex,
}

impl InstalledCatalog {
    #[cfg(test)]
    pub fn from_apps(apps: Vec<InstalledApp>) -> Self {
        let index = InstalledAppIndex::from_installed(&apps);
        Self { apps, index }
    }
}

impl InstalledAppIndex {
    #[cfg(test)]
    pub fn from_installed(installed: &[InstalledApp]) -> Self {
        let mut idx = Self::default();
        idx.merge_installed(installed);
        idx
    }

    pub fn merge_installed(&mut self, installed: &[InstalledApp]) {
        for app in installed {
            match app.match_type {
                AppMatchType::SteamAppId => {
                    self.by_steam
                        .entry(app.match_value.clone())
                        .or_insert_with(|| app.label.clone());
                }
                AppMatchType::Flatpak => {
                    let key = app.match_value.to_ascii_lowercase();
                    self.by_flatpak
                        .entry(key)
                        .or_insert_with(|| (app.label.clone(), app.category.clone()));
                }
                AppMatchType::DesktopId => {
                    if is_ignored_desktop_id(&app.match_value) {
                        continue;
                    }
                    let meta = DesktopAppMeta {
                        desktop_id: Some(app.match_value.clone()),
                        label: app.label.clone(),
                        category: app.category.clone(),
                    };
                    let full = app.match_value.to_ascii_lowercase();
                    self.by_desktop.entry(full.clone()).or_insert_with(|| meta.clone());
                    let short = app
                        .match_value
                        .rsplit('.')
                        .next()
                        .unwrap_or(&app.match_value)
                        .to_ascii_lowercase();
                    if !short.is_empty() && !is_ignored_infra(&short) {
                        self.by_bin.entry(short).or_insert_with(|| meta.clone());
                    }
                    if !is_ignored_infra(&full) {
                        self.by_bin.entry(full).or_insert_with(|| meta.clone());
                    }
                }
                AppMatchType::Binary => {
                    let key = app.match_value.to_ascii_lowercase();
                    if !key.is_empty() && !is_ignored_infra(&key) {
                        self.by_bin.entry(key).or_insert_with(|| DesktopAppMeta {
                            desktop_id: None,
                            label: app.label.clone(),
                            category: app.category.clone(),
                        });
                    }
                }
                AppMatchType::Category
                | AppMatchType::AndroidPackage
                | AppMatchType::AppleBundleId => {}
            }
        }
    }

    fn register_desktop_alias(&mut self, bin_or_wm_class: &str, meta: &DesktopAppMeta) {
        let key = bin_or_wm_class.trim().to_ascii_lowercase();
        if key.is_empty() || is_ignored_infra(&key) {
            return;
        }
        self.by_bin.entry(key).or_insert_with(|| meta.clone());
    }

    fn lookup_bin(&self, bin: &str) -> Option<&DesktopAppMeta> {
        let low = bin.trim().to_ascii_lowercase();
        if let Some(meta) = self.by_bin.get(&low) {
            return Some(meta);
        }
        let cleaned = clean_game_exe_stem(bin);
        if cleaned.is_empty() {
            return None;
        }
        let norm = cleaned
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
            .collect::<String>()
            .split('-')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("-");
        if norm != low {
            return self.by_bin.get(&norm);
        }
        None
    }

    pub fn knows_binary(&self, bin: &str) -> bool {
        self.lookup_bin(bin).is_some()
    }

    pub fn desktop_key_for_binary(&self, bin: &str) -> Option<String> {
        self.lookup_bin(bin)
            .and_then(|m| m.desktop_id.as_ref())
            .map(|id| format!("desktop:{id}"))
    }

    /// Enriches a running process with installed Steam, Flatpak, Heroic, Lutris, and `.desktop`
    /// metadata so native and Flatpak games get their real category, canonical desktop key, and
    /// clean display name even when launched without `GIO_LAUNCHED_DESKTOP_FILE`.
    pub fn enrich_running_app(&self, app: &mut RunningApp) {
        if let Some(ref sid) = app.steam_appid {
            app.category = Some("games".to_string());
            if let Some(name) = self.by_steam.get(sid) {
                app.app_label = name.clone();
            }
            return;
        }
        if let Some(ref fp) = app.flatpak_id {
            let fp_low = fp.to_ascii_lowercase();
            if let Some((label, cat)) = self.by_flatpak.get(&fp_low) {
                app.app_label = label.clone();
                if app.category.is_none() && cat.is_some() {
                    app.category = cat.clone();
                }
            }
            return;
        }
        if let Some(ref desk) = app.desktop_id
            && let Some(meta) = self.by_desktop.get(&desk.to_ascii_lowercase())
        {
            app.app_label = meta.label.clone();
            if app.category.is_none() && meta.category.is_some() {
                app.category = meta.category.clone();
            }
            return;
        }
        let bin = if !app.exe_name.is_empty() { &app.exe_name } else { &app.comm };
        if let Some(meta) = self.lookup_bin(bin) {
            app.app_label = meta.label.clone();
            if app.category.is_none() && meta.category.is_some() {
                app.category = meta.category.clone();
            }
            if app.desktop_id.is_none()
                && let Some(ref did) = meta.desktop_id
            {
                app.desktop_id = Some(did.clone());
                app.app_key = format!("desktop:{did}");
            }
        }
    }

    pub fn friendly_label(&self, app: &RunningApp) -> String {
        if let Some(ref sid) = app.steam_appid {
            if let Some(name) = self.by_steam.get(sid) {
                return name.clone();
            }
            return format!("Steam Game #{sid}");
        }
        if let Some(ref fp) = app.flatpak_id {
            if let Some((label, _)) = self.by_flatpak.get(&fp.to_ascii_lowercase()) {
                return label.clone();
            }
            return friendly_flatpak_fallback(fp);
        }
        if let Some(ref desk) = app.desktop_id
            && let Some(meta) = self.by_desktop.get(&desk.to_ascii_lowercase())
        {
            return meta.label.clone();
        }
        let bin = if !app.exe_name.is_empty() { &app.exe_name } else { &app.comm };
        if let Some(meta) = self.lookup_bin(bin) {
            return meta.label.clone();
        }
        if let Some(label) = friendly_binary_label(bin) {
            return label;
        }
        app.app_label.clone()
    }
}

/// Returns true only for genuine user-facing apps (Steam, Flatpak, .desktop apps, known
/// browsers/games/chat/terminals, or anything explicitly targeted by a parent AppRule) —
/// filtering out all OS plumbing & CLI helpers.
#[cfg(test)]
pub fn is_trackable_user_app(
    app: &RunningApp,
    has_rule: bool,
    known_desktop_bins: &HashMap<String, String>,
) -> bool {
    if has_rule {
        return true;
    }
    if is_ignored_app_key(&app.app_key) {
        return false;
    }
    if app.steam_appid.is_some() || app.flatpak_id.is_some() {
        return true;
    }
    let bin = if !app.exe_name.is_empty() { &app.exe_name } else { &app.comm };
    if is_ignored_infra(bin) {
        return false;
    }
    if app.desktop_id.as_deref().is_some_and(is_ignored_desktop_id) {
        return false;
    }
    if app.desktop_id.is_some() || app.category.is_some() {
        return true;
    }
    known_desktop_bins.contains_key(&bin.to_ascii_lowercase())
}

pub fn is_trackable_user_app_with_index(
    app: &RunningApp,
    has_rule: bool,
    index: &InstalledAppIndex,
) -> bool {
    if has_rule {
        return true;
    }
    if is_ignored_app_key(&app.app_key) {
        return false;
    }
    if app.steam_appid.is_some() || app.flatpak_id.is_some() {
        return true;
    }
    let bin = if !app.exe_name.is_empty() { &app.exe_name } else { &app.comm };
    if is_ignored_infra(bin) {
        return false;
    }
    if app.desktop_id.as_deref().is_some_and(is_ignored_desktop_id) {
        return false;
    }
    if app.desktop_id.is_some() || app.category.is_some() {
        return true;
    }
    index.knows_binary(bin)
}

/// Resolves a clean human-friendly display name for a running app.
#[cfg(test)]
pub fn friendly_app_label(
    app: &RunningApp,
    known_desktop_bins: &HashMap<String, String>,
    known_steam_names: &HashMap<String, String>,
) -> String {
    if let Some(ref sid) = app.steam_appid {
        if let Some(name) = known_steam_names.get(sid) {
            return name.clone();
        }
        return format!("Steam Game #{sid}");
    }
    if let Some(ref fp) = app.flatpak_id {
        return friendly_flatpak_fallback(fp);
    }
    let bin = if !app.exe_name.is_empty() { &app.exe_name } else { &app.comm };
    if let Some(name) = known_desktop_bins.get(&bin.to_ascii_lowercase()) {
        return name.clone();
    }
    if let Some(label) = friendly_binary_label(bin) {
        return label;
    }
    app.app_label.clone()
}

pub fn friendly_binary_label(bin: &str) -> Option<String> {
    let label = match bin.trim().to_ascii_lowercase().as_str() {
        "brave" | "brave-browser" => "Brave",
        "brave-origin" | "brave-origin-beta" | "brave-origin-nightly" => "Brave Origin",
        "chromium" => "Chromium",
        "chrome" | "google-chrome" | "google-chrome-stable" => "Google Chrome",
        "firefox" | "firefox-esr" | "firefox-bin" => "Firefox",
        "zen-bin" | "zen" => "Zen Browser",
        "librewolf" | "librewolf-bin" => "LibreWolf",
        "vivaldi-bin" | "vivaldi-stable" => "Vivaldi",
        "epiphany" => "GNOME Web",
        "helium" | "helium-browser" => "Helium",
        "microsoft-edge" | "msedge" => "Microsoft Edge",
        "floorp" | "floorp-bin" => "Floorp",
        "waterfox" | "waterfox-bin" => "Waterfox",
        "opera" => "Opera",
        "tor-browser" => "Tor Browser",
        "steam" => "Steam",
        "lutris" => "Lutris",
        "heroic" => "Heroic Games Launcher",
        "prismlauncher" => "Prism Launcher",
        "minecraft-launcher" => "Minecraft Launcher",
        "minecraft" => "Minecraft",
        "modrinth-app" => "Modrinth App",
        "atlauncher" => "ATLauncher",
        "polymc" => "PolyMC",
        "multimc" => "MultiMC",
        "retroarch" => "RetroArch",
        "bottles" => "Bottles",
        "sober" => "Sober",
        "vinegar" => "Vinegar",
        "minetest" | "luanti" => "Luanti",
        "supertuxkart" => "SuperTuxKart",
        "supertux2" => "SuperTux",
        "0ad" | "pyrogenesis" => "0 A.D.",
        "wesnoth" => "Battle for Wesnoth",
        "openttd" => "OpenTTD",
        "dolphin-emu" => "Dolphin Emulator",
        "pcsx2" | "pcsx2-qt" => "PCSX2",
        "rpcs3" => "RPCS3",
        "ryujinx" => "Ryujinx",
        "duckstation-qt" => "DuckStation",
        "melonds" => "melonDS",
        "mgba-qt" => "mGBA",
        "ppsspp" | "ppssppsdl" => "PPSSPP",
        "scummvm" => "ScummVM",
        "dosbox" | "dosbox-x" => "DOSBox",
        "gzdoom" => "GZDoom",
        "openmw" => "OpenMW",
        "mindustry" => "Mindustry",
        "veloren-voxygen" => "Veloren",
        "xonotic-glx" | "xonotic-sdl" => "Xonotic",
        "ddnet" => "DDNet",
        "hedgewars" => "Hedgewars",
        "discord" | "discord-canary" | "discord-ptb" | "vesktop" => "Discord",
        "armcord" => "ArmCord",
        "legcord" => "Legcord",
        "webcord" => "WebCord",
        "equibop" => "Equibop",
        "signal-desktop" => "Signal",
        "telegram-desktop" => "Telegram",
        "element-desktop" => "Element",
        "slack" => "Slack",
        "ferdium" => "Ferdium",
        "beeper" => "Beeper",
        "zapzap" => "WhatsApp",
        "alacritty" => "Alacritty",
        "ghostty" => "Ghostty",
        "kitty" => "Kitty",
        "foot" | "footclient" => "Foot",
        "wezterm-gui" | "wezterm" => "WezTerm",
        "konsole" => "Konsole",
        "gnome-terminal" => "GNOME Terminal",
        "soffice.bin" | "libreoffice" => "LibreOffice",
        "obsidian" => "Obsidian",
        "spotify" => "Spotify",
        "vlc" => "VLC",
        "mpv" => "mpv",
        "obs" => "OBS Studio",
        "kdenlive" => "Kdenlive",
        "audacity" => "Audacity",
        "blender" => "Blender",
        "krita" => "Krita",
        "gimp" | "gimp-2.10" | "gimp-3.0" => "GIMP",
        "inkscape" => "Inkscape",
        "godot" | "godot4" => "Godot",
        "code" | "code-oss" => "VS Code",
        "codium" | "vscodium" => "VSCodium",
        "zed" | "zed-editor" => "Zed",
        "nautilus" => "Files",
        "dolphin" => "Dolphin",
        "thunar" => "Thunar",
        "omacalc" => "Omacalc",
        "gnome-calculator" => "Calculator",
        "anki" => "Anki",
        "calibre" => "Calibre",
        "thonny" => "Thonny",
        "mu-editor" => "Mu Editor",
        "freetube" => "FreeTube",
        "turbowarp" => "TurboWarp",
        "scratch" => "Scratch",
        "localsend" | "localsend_app" => "LocalSend",
        "thunderbird" => "Thunderbird",
        "zoom" => "Zoom",
        "stellarium" => "Stellarium",
        "gcompris-qt" => "GCompris",
        "tuxpaint" => "Tux Paint",
        "tensaku" => "Tensaku",
        _ => return None,
    };
    Some(label.to_string())
}

pub fn friendly_flatpak_fallback(fp: &str) -> String {
    let low = fp.trim().to_ascii_lowercase();
    let known = match low.as_str() {
        "com.valvesoftware.steam" => Some("Steam"),
        "com.valvesoftware.steamlink" => Some("Steam Link"),
        "net.lutris.lutris" => Some("Lutris"),
        "com.heroicgameslauncher.hgl" => Some("Heroic Games Launcher"),
        "org.prismlauncher.prismlauncher" => Some("Prism Launcher"),
        "com.mojang.minecraft" => Some("Minecraft"),
        "com.modrinth.modrinthapp" => Some("Modrinth App"),
        "com.atlauncher.atlauncher" => Some("ATLauncher"),
        "org.polymc.polymc" => Some("PolyMC"),
        "org.multimc.multimc" => Some("MultiMC"),
        "org.libretro.retroarch" => Some("RetroArch"),
        "com.usebottles.bottles" => Some("Bottles"),
        "org.vinegarhq.sober" => Some("Sober"),
        "org.vinegarhq.vinegar" => Some("Vinegar"),
        "org.luanti.luanti" | "net.minetest.minetest" => Some("Luanti"),
        "net.supertuxkart.supertuxkart" => Some("SuperTuxKart"),
        "org.supertuxproject.supertux" => Some("SuperTux"),
        "com.play0ad.zeroad" => Some("0 A.D."),
        "org.wesnoth.wesnoth" => Some("Battle for Wesnoth"),
        "org.openttd.openttd" => Some("OpenTTD"),
        "org.dolphinemu.dolphin-emu" => Some("Dolphin Emulator"),
        "net.pcsx2.pcsx2" => Some("PCSX2"),
        "net.rpcs3.rpcs3" => Some("RPCS3"),
        "io.mgba.mgba" => Some("mGBA"),
        "com.github.anuken.mindustry" => Some("Mindustry"),
        "com.brave.browser" => Some("Brave"),
        "com.brave.origin" => Some("Brave Origin"),
        "org.mozilla.firefox" => Some("Firefox"),
        "org.chromium.chromium" => Some("Chromium"),
        "com.google.chrome" => Some("Google Chrome"),
        "com.vivaldi.vivaldi" => Some("Vivaldi"),
        "io.github.zen_browser.zen" | "app.zen_browser.zen" => Some("Zen Browser"),
        "io.gitlab.librewolf_community" => Some("LibreWolf"),
        "com.discordapp.discord" => Some("Discord"),
        "dev.vencord.vesktop" => Some("Vesktop"),
        "org.signal.signal" => Some("Signal"),
        "org.telegram.desktop" => Some("Telegram"),
        "im.riot.riot" | "io.element.element" => Some("Element"),
        "com.slack.slack" => Some("Slack"),
        "org.ferdium.ferdium" => Some("Ferdium"),
        "com.beeper.beeper" => Some("Beeper"),
        "com.rtosta.zapzap" => Some("WhatsApp"),
        "com.spotify.client" => Some("Spotify"),
        "com.obsproject.studio" => Some("OBS Studio"),
        "org.videolan.vlc" => Some("VLC"),
        "org.libreoffice.libreoffice" => Some("LibreOffice"),
        "org.gimp.gimp" => Some("GIMP"),
        "org.kde.krita" => Some("Krita"),
        "org.blender.blender" => Some("Blender"),
        "org.inkscape.inkscape" => Some("Inkscape"),
        "org.audacityteam.audacity" => Some("Audacity"),
        "org.kde.kdenlive" => Some("Kdenlive"),
        "md.obsidian.obsidian" => Some("Obsidian"),
        "com.visualstudio.code" => Some("VS Code"),
        "com.vscodium.codium" => Some("VSCodium"),
        "io.freetubeapp.freetube" => Some("FreeTube"),
        "net.ankiweb.anki" => Some("Anki"),
        _ => None,
    };
    if let Some(label) = known {
        return label.to_string();
    }
    let parts: Vec<&str> = fp.trim().split('.').filter(|s| !s.is_empty()).collect();
    let tail = parts.last().copied().unwrap_or(fp.trim());
    let chosen = if parts.len() >= 2
        && matches!(
            tail.to_ascii_lowercase().as_str(),
            "client" | "desktop" | "studio" | "browser" | "app" | "gui"
        ) {
        parts[parts.len() - 2]
    } else {
        tail
    };
    humanize_game_name(chosen)
}

fn friendly_desktop_fallback(desk: &str) -> String {
    let clean = desk.trim().trim_end_matches(".desktop");
    if let Some(label) = friendly_binary_label(clean) {
        return label;
    }
    let tail = clean.rsplit('.').next().unwrap_or(clean);
    if let Some(label) = friendly_binary_label(tail) {
        return label;
    }
    humanize_game_name(tail)
}

fn parse_real_uid(status_text: &str) -> Option<u32> {
    for line in status_text.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            return rest.split_whitespace().next()?.parse::<u32>().ok();
        }
    }
    None
}

#[cfg(test)]
pub fn parse_environ_bytes(raw: &[u8]) -> (Option<String>, Option<String>, Option<String>) {
    let env = parse_proc_environ_bytes(raw);
    (env.flatpak_id, env.steam_appid, env.desktop_id)
}

fn flatpak_segments(fp_lower: &str) -> Vec<&str> {
    fp_lower
        .split(['.', '-', '_'])
        .filter(|s| !s.is_empty())
        .collect()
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
        let fp_low = fp.trim().to_ascii_lowercase();
        let segs = flatpak_segments(&fp_low);
        let has_seg = |targets: &[&str]| segs.iter().any(|s| targets.contains(s));

        if matches!(
            fp_low.as_str(),
            "com.valvesoftware.steam"
                | "com.valvesoftware.steamlink"
                | "net.lutris.lutris"
                | "com.heroicgameslauncher.hgl"
                | "org.prismlauncher.prismlauncher"
                | "com.mojang.minecraft"
                | "com.modrinth.modrinthapp"
                | "com.atlauncher.atlauncher"
                | "org.polymc.polymc"
                | "org.multimc.multimc"
                | "org.libretro.retroarch"
                | "org.vinegarhq.sober"
                | "org.vinegarhq.vinegar"
                | "com.usebottles.bottles"
                | "net.minetest.minetest"
                | "org.luanti.luanti"
                | "net.supertuxkart.supertuxkart"
                | "org.supertuxproject.supertux"
                | "com.play0ad.zeroad"
                | "org.wesnoth.wesnoth"
                | "org.openttd.openttd"
                | "net.veloren.airshipper"
                | "org.dolphinemu.dolphin-emu"
                | "net.pcsx2.pcsx2"
                | "net.rpcs3.rpcs3"
                | "org.duckstation.duckstation"
                | "io.mgba.mgba"
                | "net.kuribo64.melonds"
                | "org.ppsspp.ppsspp"
                | "org.scummvm.scummvm"
                | "io.itch.itch"
                | "com.github.anuken.mindustry"
                | "org.xonotic.xonotic"
                | "org.hedgewars.hedgewars"
                | "org.ddnet.ddnet"
                | "io.github.shatteredpixel.shatteredpixeldungeon"
                | "sh.ppy.osu"
                | "com.dosbox_x.dosbox-x"
                | "org.zdoom.gzdoom"
                | "org.openmw.openmw"
        ) || has_seg(&[
            "minecraft",
            "lutris",
            "heroic",
            "heroicgameslauncher",
            "prismlauncher",
            "modrinth",
            "modrinthapp",
            "atlauncher",
            "polymc",
            "multimc",
            "retroarch",
            "sober",
            "vinegar",
            "bottles",
            "minetest",
            "luanti",
            "supertuxkart",
            "supertux",
            "mindustry",
            "veloren",
            "xonotic",
            "openttd",
            "wesnoth",
            "pcsx2",
            "rpcs3",
        ]) {
            return Some("games".to_string());
        }

        if matches!(
            fp_low.as_str(),
            "com.discordapp.discord"
                | "com.discordapp.discordcanary"
                | "com.discordapp.discordptb"
                | "dev.vencord.vesktop"
                | "xyz.armcord.armcord"
                | "com.github.legcord.legcord"
                | "io.github.spacingbat3.webcord"
                | "io.github.equicord.equibop"
                | "org.signal.signal"
                | "org.telegram.desktop"
                | "io.github.kukuruza.telegram"
                | "im.riot.riot"
                | "io.element.element"
                | "com.slack.slack"
                | "org.ferdium.ferdium"
                | "com.beeper.beeper"
                | "com.rtosta.zapzap"
                | "io.github.mimbrero.whatsappdesktop"
        ) || has_seg(&[
            "discord",
            "discordapp",
            "vesktop",
            "armcord",
            "legcord",
            "webcord",
            "equibop",
            "telegram",
            "slack",
            "whatsapp",
            "whatsappdesktop",
            "ferdium",
            "beeper",
            "zapzap",
        ]) {
            return Some("chat".to_string());
        }

        if matches!(
            fp_low.as_str(),
            "com.brave.browser"
                | "com.brave.origin"
                | "org.mozilla.firefox"
                | "org.chromium.chromium"
                | "com.google.chrome"
                | "com.vivaldi.vivaldi"
                | "io.github.zen_browser.zen"
                | "app.zen_browser.zen"
                | "io.gitlab.librewolf_community"
                | "org.gnome.epiphany"
                | "com.microsoft.edge"
                | "one.ablaze.floorp"
                | "net.waterfox.waterfox"
                | "com.opera.opera"
                | "net.mullvad.mullvadbrowser"
                | "net.imput.helium"
        ) || has_seg(&[
            "brave",
            "firefox",
            "chromium",
            "vivaldi",
            "librewolf",
            "floorp",
            "waterfox",
            "epiphany",
        ]) {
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
        "steam" | "steam-native" | "lutris" | "heroic" | "hgl" | "gamescope" | "bottles" | "itch"
    ) || matches!(
        lbl.as_str(),
        "steam"
            | "steam (runtime)"
            | "steam (native)"
            | "lutris"
            | "heroic games launcher"
            | "bottles"
            | "itch"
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
        AppMatchType::AndroidPackage => format!("android:{}", val.strip_prefix("android:").unwrap_or(val)),
        AppMatchType::AppleBundleId => format!("ios:{}", val.strip_prefix("ios:").unwrap_or(val)),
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
        "steam"
            | "lutris"
            | "heroic"
            | "prismlauncher"
            | "minecraft-launcher"
            | "modrinth-app"
            | "atlauncher"
            | "polymc"
            | "multimc"
            | "retroarch"
            | "bottles"
            | "gamescope"
            | "itch"
    ) {
        return true;
    }
    if let Some(ref fp) = app.flatpak_id {
        let low = fp.to_ascii_lowercase();
        let segs = flatpak_segments(&low);
        if low == "com.valvesoftware.steam"
            || low == "com.heroicgameslauncher.hgl"
            || segs.iter().any(|s| {
                matches!(
                    *s,
                    "lutris"
                        | "heroic"
                        | "heroicgameslauncher"
                        | "prismlauncher"
                        | "modrinthapp"
                        | "atlauncher"
                        | "polymc"
                        | "multimc"
                        | "retroarch"
                        | "bottles"
                )
            })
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
            if app
                .desktop_id
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(clean))
            {
                return true;
            }
            let tail = clean.rsplit('.').next().unwrap_or(clean);
            !tail.is_empty()
                && app.steam_appid.is_none()
                && app.flatpak_id.is_none()
                && (app.exe_name.eq_ignore_ascii_case(clean)
                    || app.exe_name.eq_ignore_ascii_case(tail))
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
        AppMatchType::AndroidPackage | AppMatchType::AppleBundleId => false,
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
            AppMatchType::AndroidPackage | AppMatchType::AppleBundleId => 5,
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

const MAX_DISCOVERY_FILE_BYTES: usize = 64 * 1024;
const MAX_DISCOVERED_APPS: usize = 400;

/// Filesystem roots scanned during installed app & game discovery (parameterized for unit tests).
pub struct DiscoveryRoots {
    pub homes_dir: PathBuf,
    pub system_flatpak_dir: PathBuf,
    pub system_desktop_dirs: Vec<PathBuf>,
}

impl Default for DiscoveryRoots {
    fn default() -> Self {
        Self {
            homes_dir: PathBuf::from("/home"),
            system_flatpak_dir: PathBuf::from("/var/lib/flatpak/exports/share/applications"),
            system_desktop_dirs: vec![
                PathBuf::from("/usr/share/applications"),
                PathBuf::from("/usr/local/share/applications"),
                PathBuf::from("/var/lib/snapd/desktop/applications"),
            ],
        }
    }
}

/// Discovers installed apps and builds an enriched `InstalledAppIndex` including `.desktop`
/// `Exec=`/`TryExec=`/`StartupWMClass=` aliases for live process attribution.
pub fn discover_installed_catalog() -> InstalledCatalog {
    discover_installed_catalog_in(&DiscoveryRoots::default())
}

pub fn discover_installed_catalog_in(roots: &DiscoveryRoots) -> InstalledCatalog {
    let mut found: Vec<InstalledApp> = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut index = InstalledAppIndex::default();

    let mut push_unique = |app: InstalledApp| {
        let key = (format!("{:?}", app.match_type), app.match_value.to_ascii_lowercase());
        if seen.insert(key) {
            found.push(app);
        }
    };

    let home_dirs: Vec<PathBuf> = fs::read_dir(&roots.homes_dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();

    // 1. Steam libraries (native, Flatpak Steam, Snap Steam, and `libraryfolders.vdf` mounts)
    let mut steamapps_dirs: HashSet<PathBuf> = HashSet::new();
    for home in &home_dirs {
        for rel in [
            ".local/share/Steam/steamapps",
            ".local/share/steam/steamapps",
            ".steam/steam/steamapps",
            ".steam/root/steamapps",
            ".steam/debian-installation/steamapps",
            ".var/app/com.valvesoftware.Steam/.local/share/Steam/steamapps",
            ".var/app/com.valvesoftware.Steam/.steam/steam/steamapps",
            ".var/app/com.valvesoftware.Steam/data/Steam/steamapps",
            "snap/steam/common/.local/share/Steam/steamapps",
        ] {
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

    // 2. Heroic Games Launcher libraries (Epic/Legendary, GOG, Sideloaded, Nile)
    for home in &home_dirs {
        for rel in [
            ".config/heroic",
            ".var/app/com.heroicgameslauncher.hgl/config/heroic",
        ] {
            let cfg_dir = home.join(rel);
            if cfg_dir.is_dir() {
                for (app, aliases) in scan_heroic_dir(&cfg_dir) {
                    let meta = DesktopAppMeta {
                        desktop_id: None,
                        label: app.label.clone(),
                        category: app.category.clone(),
                    };
                    for alias in aliases {
                        index.register_desktop_alias(&alias, &meta);
                    }
                    push_unique(app);
                }
            }
        }
    }

    // 3. Lutris libraries (`pga.db` + YAML configs)
    for home in &home_dirs {
        for (db_rel, cfg_rel) in [
            (".local/share/lutris/pga.db", ".config/lutris/games"),
            (
                ".var/app/net.lutris.Lutris/data/lutris/pga.db",
                ".var/app/net.lutris.Lutris/config/lutris/games",
            ),
        ] {
            let db_path = home.join(db_rel);
            if db_path.is_file() {
                let cfg_dir = home.join(cfg_rel);
                for (app, aliases) in scan_lutris_db(&db_path, &cfg_dir, fs::metadata(home).map_or(u32::MAX, |m| m.uid())) {
                    let meta = DesktopAppMeta {
                        desktop_id: None,
                        label: app.label.clone(),
                        category: app.category.clone(),
                    };
                    for alias in aliases {
                        index.register_desktop_alias(&alias, &meta);
                    }
                    push_unique(app);
                }
            }
        }
    }

    // 4. Flatpak apps (system + per-user)
    let mut flatpak_dirs: Vec<PathBuf> = vec![roots.system_flatpak_dir.clone()];
    for home in &home_dirs {
        flatpak_dirs.push(home.join(".local/share/flatpak/exports/share/applications"));
    }
    for dir in flatpak_dirs {
        scan_desktop_dir(
            &dir,
            AppMatchType::Flatpak,
            "flatpak",
            &mut index,
            &mut push_unique,
        );
    }

    // 5. System + per-user `.desktop` apps (including Steam/Lutris/Heroic/AppImage user shortcuts)
    let mut desktop_dirs = roots.system_desktop_dirs.clone();
    for home in &home_dirs {
        desktop_dirs.push(home.join(".local/share/applications"));
    }
    for dir in desktop_dirs {
        scan_desktop_dir(
            &dir,
            AppMatchType::DesktopId,
            "desktop",
            &mut index,
            &mut push_unique,
        );
    }

    index.merge_installed(&found);

    found.sort_by(|a, b| {
        let rank = |src: &str, cat: Option<&str>| match (src, cat) {
            ("steam", _) => 0,
            ("heroic" | "lutris", _) => 1,
            ("flatpak", Some("games")) => 2,
            (_, Some("games")) => 3,
            ("flatpak", _) => 4,
            _ => 5,
        };
        rank(&a.source, a.category.as_deref())
            .cmp(&rank(&b.source, b.category.as_deref()))
            .then_with(|| a.label.to_ascii_lowercase().cmp(&b.label.to_ascii_lowercase()))
    });
    found.truncate(MAX_DISCOVERED_APPS);
    InstalledCatalog { apps: found, index }
}

struct ParsedDesktopEntry {
    app: InstalledApp,
    exec_aliases: Vec<String>,
}

fn scan_desktop_dir<F>(
    dir: &Path,
    match_type: AppMatchType,
    source: &str,
    index: &mut InstalledAppIndex,
    mut push: F,
) where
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
        if is_ignored_desktop_id(stem) {
            continue;
        }
        if let Some(raw) = read_bounded_utf8(&path)
            && let Some(parsed) = parse_desktop_entry_full(&raw, stem, match_type, source)
        {
            if parsed.app.match_type == AppMatchType::DesktopId {
                let meta = DesktopAppMeta {
                    desktop_id: Some(parsed.app.match_value.clone()),
                    label: parsed.app.label.clone(),
                    category: parsed.app.category.clone(),
                };
                for alias in &parsed.exec_aliases {
                    index.register_desktop_alias(alias, &meta);
                }
            }
            push(parsed.app);
        }
    }
}

/// Opens a file a child may own. Opening a named pipe would otherwise wait for ever.
pub(crate) fn open_regular(path: &Path) -> std::io::Result<File> {
    let file = File::options().read(true).custom_flags(libc::O_NONBLOCK).open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    Ok(file)
}

/// Opens a file in a child's folders for reading. The file that was opened has to belong to the child.
pub(crate) fn open_owned(path: &Path, uid: u32) -> std::io::Result<File> {
    let file = open_regular(path)?;
    if file.metadata()?.uid() != uid {
        return Err(std::io::Error::other("belongs to another user"));
    }
    Ok(file)
}

pub(crate) fn read_bounded_utf8(path: &Path) -> Option<String> {
    let file = open_regular(path).ok()?;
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
        // Quoted tokens sit at odd indices (1, 3, 5, ...).
        let mut i = 1;
        while i + 2 < parts.len() {
            let key = parts[i].trim();
            let val = parts[i + 2].trim();
            if key.eq_ignore_ascii_case("path") || (key.chars().all(|c| c.is_ascii_digit()) && !key.is_empty() && val.starts_with('/')) {
                let p = val.replace("\\\\", "/");
                if p.starts_with('/') {
                    out.push(p);
                    i += 4;
                    continue;
                }
            }
            i += 2;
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
            if key.eq_ignore_ascii_case("appid") && let Some(id) = parse_valid_steam_appid(val) {
                appid = Some(id);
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
        || lower.contains("steamworks sdk")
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

fn scan_heroic_dir(cfg_dir: &Path) -> Vec<(InstalledApp, Vec<String>)> {
    let mut out = Vec::new();

    // 1. Epic Games via Legendary (`legendaryConfig/legendary/installed.json`)
    let legendary_path = cfg_dir.join("legendaryConfig/legendary/installed.json");
    if let Some(raw) = read_bounded_utf8(&legendary_path)
        && let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(&raw)
    {
        for (app_name, entry) in map {
            let title = entry
                .get("title")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(app_name.as_str())
                .to_string();
            let exe = entry
                .get("executable")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            push_launcher_game(&mut out, title, &app_name, exe, "heroic");
        }
    }

    // 2. Sideloaded Heroic games (`sideload_apps/library.json`)
    let sideload_path = cfg_dir.join("sideload_apps/library.json");
    if let Some(raw) = read_bounded_utf8(&sideload_path)
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
        && let Some(games) = val.get("games").and_then(|v| v.as_array())
    {
        for entry in games {
            let title = entry
                .get("title")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let app_name = entry
                .get("app_name")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let exe = entry
                .get("install")
                .and_then(|i| i.get("executable"))
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            if let Some(t) = title {
                push_launcher_game(&mut out, t.to_string(), app_name, exe, "heroic");
            }
        }
    }

    // 3. GOG installed games (`gog_store/installed.json` + optional `store_cache/gog_library.json`)
    let gog_installed_path = cfg_dir.join("gog_store/installed.json");
    if let Some(raw) = read_bounded_utf8(&gog_installed_path)
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
        && let Some(installed) = val.get("installed").and_then(|v| v.as_array())
    {
        let mut titles: HashMap<String, String> = HashMap::new();
        let gog_lib_path = cfg_dir.join("store_cache/gog_library.json");
        if let Some(lib_raw) = read_bounded_utf8(&gog_lib_path)
            && let Ok(lib_val) = serde_json::from_str::<serde_json::Value>(&lib_raw)
            && let Some(games) = lib_val.get("games").and_then(|v| v.as_array())
        {
            for g in games {
                if let (Some(id), Some(title)) = (
                    g.get("app_name").and_then(|v| v.as_str()),
                    g.get("title").and_then(|v| v.as_str()),
                ) {
                    titles.insert(id.to_string(), title.trim().to_string());
                }
            }
        }
        for entry in installed {
            let app_name = entry
                .get("appName")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let install_path = entry
                .get("install_path")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let title = titles
                .get(app_name)
                .cloned()
                .or_else(|| {
                    let tail = path_basename(install_path);
                    (!tail.is_empty()).then(|| tail.to_string())
                })
                .unwrap_or_default();
            if !title.is_empty() {
                push_launcher_game(&mut out, title, app_name, install_path, "heroic");
            }
        }
    }

    out
}

fn scan_lutris_db(db_path: &Path, cfg_dir: &Path, uid: u32) -> Vec<(InstalledApp, Vec<String>)> {
    let tag = format!("lutris-{}", vesper_common::crypto::generate_random_hex(4));
    let Ok(tmp) = copy_sqlite_snapshot(db_path, uid, &tag) else {
        return Vec::new();
    };
    let conn = open_snapshot_connection(&tmp, std::time::Instant::now() + std::time::Duration::from_secs(1));
    cleanup_snapshot(&tmp); // The open connection keeps the files.
    let Ok(conn) = conn else { return Vec::new() };
    let Ok(mut stmt) = conn.prepare(
        "SELECT slug, name, COALESCE(configpath, '') FROM games WHERE installed = 1 AND name IS NOT NULL",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0).unwrap_or_default(),
            row.get::<_, String>(1).unwrap_or_default(),
            row.get::<_, String>(2).unwrap_or_default(),
        ))
    }) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for row in rows.flatten() {
        let (slug, name, cfg_stem) = row;
        let title = name.trim().to_string();
        if title.is_empty() {
            continue;
        }
        let exe = if !cfg_stem.trim().is_empty() {
            let yml = cfg_dir.join(format!("{}.yml", cfg_stem.trim()));
            read_bounded_utf8(&yml)
                .and_then(|raw| extract_lutris_yaml_exe(&raw))
                .unwrap_or_default()
        } else {
            String::new()
        };
        push_launcher_game(&mut out, title, &slug, &exe, "lutris");
    }
    out
}

fn extract_lutris_yaml_exe(raw: &str) -> Option<String> {
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("exe:") {
            let val = rest.trim().trim_matches(['"', '\'']);
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

fn push_launcher_game(
    out: &mut Vec<(InstalledApp, Vec<String>)>,
    title: String,
    id_or_slug: &str,
    exe_path: &str,
    source: &str,
) {
    let exe_base = path_basename(exe_path);
    let cleaned_exe = if !exe_base.is_empty() {
        let stem = clean_game_exe_stem(exe_base);
        stem.chars()
            .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
            .collect::<String>()
            .split('-')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("-")
    } else {
        String::new()
    };

    let slug_norm = id_or_slug
        .trim()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");

    let match_val = if !cleaned_exe.is_empty() && !is_ignored_infra(&cleaned_exe) {
        cleaned_exe.clone()
    } else if !slug_norm.is_empty() && !is_ignored_infra(&slug_norm) {
        slug_norm.clone()
    } else {
        return;
    };

    let mut aliases = Vec::new();
    if !cleaned_exe.is_empty() {
        aliases.push(cleaned_exe);
    }
    if !exe_base.is_empty() {
        let raw_low = exe_base.to_ascii_lowercase();
        if !raw_low.ends_with(".exe") {
            aliases.push(raw_low);
        }
    }
    if !slug_norm.is_empty() {
        aliases.push(slug_norm);
    }

    out.push((
        InstalledApp {
            label: title,
            match_type: AppMatchType::Binary,
            match_value: match_val,
            source: source.to_string(),
            category: Some("games".to_string()),
            device_name: None,
        },
        aliases,
    ));
}

#[cfg(test)]
fn parse_desktop_entry(
    raw: &str,
    stem: &str,
    match_type: AppMatchType,
    source: &str,
) -> Option<InstalledApp> {
    parse_desktop_entry_full(raw, stem, match_type, source).map(|p| p.app)
}

fn parse_desktop_entry_full(
    raw: &str,
    stem: &str,
    match_type: AppMatchType,
    source: &str,
) -> Option<ParsedDesktopEntry> {
    if is_ignored_desktop_id(stem) {
        return None;
    }

    let mut in_main = false;
    let mut app_type = String::new();
    let mut name = String::new();
    let mut categories = String::new();
    let mut exec_line = String::new();
    let mut try_exec = String::new();
    let mut wm_class = String::new();
    let mut terminal = false;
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
                "Exec" if exec_line.is_empty() => exec_line = v.trim().to_string(),
                "TryExec" if try_exec.is_empty() => try_exec = v.trim().to_string(),
                "StartupWMClass" if wm_class.is_empty() => wm_class = v.trim().to_string(),
                "Terminal" => terminal = v.trim().eq_ignore_ascii_case("true"),
                "NoDisplay" => no_display = v.trim().eq_ignore_ascii_case("true"),
                "Hidden" => hidden = v.trim().eq_ignore_ascii_case("true"),
                _ => {}
            }
        }
    }

    if app_type != "Application" || name.is_empty() || no_display || hidden {
        return None;
    }

    // Steam game `.desktop` shortcuts (`Exec=steam steam://rungameid/413150`) map directly to
    // `AppMatchType::SteamAppId` so they deduplicate with `appmanifest_*.acf` and still work if
    // the library lives on a custom mount.
    if match_type == AppMatchType::DesktopId
        && let Some(steam_id) = extract_steam_url_appid(&exec_line)
    {
        return Some(ParsedDesktopEntry {
            app: InstalledApp {
                label: name,
                match_type: AppMatchType::SteamAppId,
                match_value: steam_id,
                source: "steam".to_string(),
                category: Some("games".to_string()),
                device_name: None,
            },
            exec_aliases: Vec::new(),
        });
    }

    let exec_bin = extract_desktop_exec_bin(&exec_line);
    let try_exec_bin = (!try_exec.is_empty()).then(|| path_basename(&try_exec).to_string());

    // Categorize strictly by FreeDesktop semicolon-separated tokens (avoiding substring matches).
    let mut category = categorize_desktop_tokens(&categories);
    if category.is_none() {
        let bin_for_infer = exec_bin.as_deref().unwrap_or(stem);
        let fp_for_infer = (match_type == AppMatchType::Flatpak).then_some(stem);
        category = infer_category(bin_for_infer, None, fp_for_infer);
    }

    // Terminal-only CLI/TUI tools (e.g. btop, nvim, wiremix, impala, bluetui) are not standalone
    // user apps unless explicitly categorized as games.
    if terminal && category.as_deref() != Some("games") {
        return None;
    }

    // Reject `.desktop` entries whose command is an ignored infra binary or background server
    // (unless it's a Flatpak entry or a web-app launcher that runs a browser).
    if match_type == AppMatchType::DesktopId
        && let Some(ref eb) = exec_bin
    {
        let eb_low = eb.to_ascii_lowercase();
        let exec_tokens = tokenize_desktop_exec(&exec_line);
        if is_ignored_terminal_invocation(&eb_low, &exec_tokens, Some(stem)) {
            return None;
        }
        if is_ignored_infra(&eb_low)
            && !eb_low.starts_with("omarchy-launch-webapp")
            && eb_low != "flatpak"
        {
            return None;
        }
    }

    let mut exec_aliases = Vec::new();
    if let Some(eb) = exec_bin {
        let eb_low = eb.to_ascii_lowercase();
        if !eb_low.is_empty() && eb_low != "flatpak" && !is_ignored_infra(&eb_low) {
            if eb_low != "libreoffice" || stem.eq_ignore_ascii_case("libreoffice-startcenter") {
                exec_aliases.push(eb_low.clone());
            }
            // Common distro wrapper -> actual `/proc/<pid>/exe` binary aliases.
            match eb_low.as_str() {
                "libreoffice" if stem.eq_ignore_ascii_case("libreoffice-startcenter") => {
                    exec_aliases.push("soffice.bin".to_string());
                }
                "vivaldi-stable" => exec_aliases.push("vivaldi-bin".to_string()),
                "zen-browser" => exec_aliases.push("zen-bin".to_string()),
                "brave-browser" => exec_aliases.push("brave".to_string()),
                "0ad" => exec_aliases.push("pyrogenesis".to_string()),
                _ => {}
            }
        }
    }
    if let Some(te) = try_exec_bin {
        let te_low = te.to_ascii_lowercase();
        if !te_low.is_empty() && te_low != "flatpak" && !is_ignored_infra(&te_low) {
            exec_aliases.push(te_low);
        }
    }
    if !wm_class.is_empty() {
        let wm_low = wm_class.to_ascii_lowercase();
        if !wm_low.contains(' ') && !is_ignored_infra(&wm_low) && !is_ignored_desktop_id(&wm_low) {
            exec_aliases.push(wm_low);
        }
    }

    Some(ParsedDesktopEntry {
        app: InstalledApp {
            label: name,
            match_type,
            match_value: stem.to_string(),
            source: source.to_string(),
            category,
            device_name: None,
        },
        exec_aliases,
    })
}

fn categorize_desktop_tokens(categories: &str) -> Option<String> {
    let tokens: Vec<String> = categories
        .split(';')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    if tokens
        .iter()
        .any(|t| t == "game" || (t.ends_with("game") && !t.contains("dev")) || t == "emulator")
    {
        return Some("games".to_string());
    }
    if tokens.iter().any(|t| t == "webbrowser") {
        return Some("browsers".to_string());
    }
    if tokens
        .iter()
        .any(|t| t == "instantmessaging" || t == "chat" || t == "ircclient")
    {
        return Some("chat".to_string());
    }
    if tokens.iter().any(|t| t == "terminalemulator") {
        return Some("terminals".to_string());
    }
    None
}

fn extract_steam_url_appid(exec_line: &str) -> Option<String> {
    for prefix in ["steam://rungameid/", "steam://run/"] {
        if let Some(idx) = exec_line.to_ascii_lowercase().find(prefix) {
            let rest = &exec_line[idx + prefix.len()..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Some(id) = parse_valid_steam_appid(&digits) {
                return Some(id);
            }
        }
    }
    None
}

fn tokenize_desktop_exec(exec_line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escape = false;

    for ch in exec_line.chars() {
        if escape {
            cur.push(ch);
            escape = false;
            continue;
        }
        if ch == '\\' && !in_single {
            escape = true;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            continue;
        }
        if ch.is_whitespace() && !in_single && !in_double {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

fn extract_desktop_exec_bin(exec_line: &str) -> Option<String> {
    let tokens = tokenize_desktop_exec(exec_line);
    let mut i = 0;
    while i < tokens.len() {
        let tok = tokens[i].trim();
        if tok.is_empty() || tok.starts_with('%') {
            i += 1;
            continue;
        }
        // Skip `KEY=VALUE` env assignments.
        if tok.contains('=') && !tok.starts_with('/') && !tok.starts_with('-') {
            i += 1;
            continue;
        }
        let base = path_basename(tok).to_ascii_lowercase();
        if matches!(
            base.as_str(),
            "env"
                | "uwsm"
                | "uwsm-app"
                | "gamemoderun"
                | "mangohud"
                | "prime-run"
                | "optirun"
                | "primusrun"
                | "firejail"
                | "nice"
                | "ionice"
                | "nohup"
                | "setsid"
                | "dbus-launch"
                | "steam-runtime"
        ) {
            i += 1;
            while i < tokens.len()
                && (tokens[i].starts_with('-')
                    || (base == "uwsm" && tokens[i] == "app")
                    || (base == "env" && tokens[i].contains('=')))
            {
                i += 1;
            }
            continue;
        }
        // Unwrap `python3 /usr/bin/lutris` -> `lutris`
        if is_python_interpreter(&base) {
            if let Some((script, _)) = extract_python_user_app(&tokens[i..]) {
                return Some(script);
            }
            return Some(base);
        }
        // Unwrap `electron /usr/lib/obsidian/app.asar` -> `obsidian`
        if is_electron_runtime(&base) {
            if let Some(app_name) = extract_electron_app_name(&tokens[i..]) {
                return Some(app_name);
            }
            return Some(base);
        }
        return Some(path_basename(tok).to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use vesper_common::protocol::AppAction;

    /// Fails, rather than hangs, when `f` never returns.
    fn within_5s<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(f()));
        rx.recv_timeout(std::time::Duration::from_secs(5)).expect("a child's file must not stall vesperd")
    }

    #[test]
    fn flatpak_id_comes_only_from_a_plain_sandbox_file() {
        let root = std::env::temp_dir().join(format!("vesper-flatpak-info-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let info = root.join(".flatpak-info");
        assert_eq!(sandbox_flatpak_id(&root), None);

        fs::write(&info, "[Application]\nname=org.kde.krita\nruntime=runtime/org.kde.Platform/x86_64/6.9\n").unwrap();
        assert_eq!(sandbox_flatpak_id(&root).as_deref(), Some("org.kde.krita"));

        fs::rename(&info, root.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(root.join("elsewhere"), &info).unwrap();
        assert_eq!(sandbox_flatpak_id(&root), None);

        fs::remove_file(&info).unwrap();
        assert!(std::process::Command::new("mkfifo").arg(&info).status().unwrap().success());
        assert_eq!(sandbox_flatpak_id(&root), None, "a pipe must not hang the scan");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn named_pipes_and_endless_databases_do_not_stall_app_discovery() {
        let dir = tempfile::tempdir().unwrap();
        let pipe = dir.path().join("game.desktop");
        assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
        let path = pipe.clone();
        assert_eq!(within_5s(move || read_bounded_utf8(&path)), None);
        let cfg = dir.path().to_path_buf();
        assert!(within_5s(move || scan_lutris_db(&pipe, &cfg, unsafe { libc::getuid() })).is_empty());

        let (db, cfg) = (dir.path().join("pga.db"), dir.path().to_path_buf());
        rusqlite::Connection::open(&db).unwrap().execute_batch(
            "CREATE VIEW games AS WITH RECURSIVE r(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM r) SELECT '' AS slug, NULL AS name, '' AS configpath, 1 AS installed FROM r;",
        ).unwrap();
        assert!(within_5s(move || scan_lutris_db(&db, &cfg, unsafe { libc::getuid() })).is_empty());
    }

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

    fn nul_join(parts: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        for p in parts {
            out.extend_from_slice(p.as_bytes());
            out.push(0);
        }
        out
    }

    #[test]
    fn rejects_foot_server_screensaver_and_omarchy_terminal_false_positives() {
        // Headless foot server modes must never be tracked.
        for cmd in [
            &["/usr/bin/foot", "--server"][..],
            &["/usr/bin/foot", "-s"][..],
            &["/usr/bin/foot", "--server=/run/user/1001/foot.sock"][..],
        ] {
            assert!(
                parse_proc_process(101, 1001, "foot".into(), "foot".into(), &nul_join(cmd), b"").is_none(),
                "foot server invocation {cmd:?} must be ignored"
            );
        }

        // Omarchy screensaver and system TUI terminal wrappers must never be tracked.
        for (bin, cmd) in [
            (
                "foot",
                &[
                    "foot",
                    "--app-id=org.omarchy.screensaver",
                    "--config=/usr/share/omarchy/default/foot/screensaver.ini",
                    "-e",
                    "omarchy-screensaver",
                ][..],
            ),
            ("foot", &["foot", "-F", "-a", "org.omarchy.screensaver", "omarchy-cmd-screensaver"][..]),
            ("foot", &["foot", "--app-id=org.omarchy.impala", "-e", "impala"][..]),
            ("foot", &["foot", "-e", "btop"][..]),
            ("alacritty", &["alacritty", "--class=org.omarchy.screensaver", "-e", "omarchy-screensaver"][..]),
            ("ghostty", &["ghostty", "--class=org.omarchy.screensaver", "-e", "omarchy-screensaver"][..]),
            ("kitty", &["kitty", "--class", "org.omarchy.screensaver", "-e", "omarchy-screensaver"][..]),
        ] {
            assert!(
                parse_proc_process(102, 1001, bin.into(), bin.into(), &nul_join(cmd), b"").is_none(),
                "Omarchy/screensaver terminal {bin} {cmd:?} must be ignored"
            );
        }

        // foot-server.desktop via GIO env must also be ignored.
        let foot_srv_env = nul_join(&["GIO_LAUNCHED_DESKTOP_FILE=/usr/share/applications/foot-server.desktop"]);
        assert!(parse_proc_process(103, 1001, "foot".into(), "foot".into(), &nul_join(&["foot"]), &foot_srv_env).is_none());

        // Interactive `foot` (even with value-taking flags like `-c /etc/omarchy-foot.ini`) IS tracked cleanly as "Foot".
        let interactive = parse_proc_process(
            104,
            1001,
            "foot".into(),
            "foot".into(),
            &nul_join(&["/usr/bin/foot", "-c", "/etc/omarchy-foot.ini"]),
            b"",
        )
        .expect("interactive foot must be tracked");
        assert_eq!(interactive.app_key, "bin:foot");
        assert_eq!(interactive.app_label, "Foot");
        assert_eq!(interactive.category.as_deref(), Some("terminals"));

        // Interactive `footclient` normalizes to `bin:foot` / "Foot".
        let client = parse_proc_process(
            105,
            1001,
            "footclient".into(),
            "footclient".into(),
            &nul_join(&["/usr/bin/footclient"]),
            b"",
        )
        .expect("interactive footclient must be tracked");
        assert_eq!(client.app_key, "bin:foot");
        assert_eq!(client.app_label, "Foot");

        // A game launched from `foot` inheriting `GIO_LAUNCHED_DESKTOP_FILE=.../foot.desktop`
        // with a different `GIO_LAUNCHED_DESKTOP_FILE_PID` must NOT be attributed to `desktop:foot`!
        let inherited_env = nul_join(&[
            "GIO_LAUNCHED_DESKTOP_FILE=/usr/share/applications/foot.desktop",
            "GIO_LAUNCHED_DESKTOP_FILE_PID=500",
        ]);
        let child_game = parse_proc_process(
            999,
            1001,
            "supertuxkart".into(),
            "supertuxkart".into(),
            &nul_join(&["/usr/bin/supertuxkart"]),
            &inherited_env,
        )
        .expect("child game launched from foot must be tracked");
        assert_eq!(child_game.desktop_id, None);
        assert_eq!(child_game.app_key, "bin:supertuxkart");
        assert_eq!(child_game.app_label, "SuperTuxKart");
        assert_eq!(child_game.category.as_deref(), Some("games"));

        // Omarchy, Wayland, Steam, Wine, and Flatpak host plumbing must be rejected.
        for plumbing in [
            "walker",
            "elephant",
            "swayosd-server",
            "swaync",
            "cliphist",
            "udiskie",
            "herdr",
            "ttfx",
            "uwsm-app",
            "kwalletd6",
            "xembedsniproxy",
            "steamwebhelper",
            "pressure-vessel-adverb",
            "srt-bwrap",
            "wineserver",
            "fossilize_replay",
            "gamemoded",
            "flatpak-portal",
            "zypak-helper",
        ] {
            assert!(
                parse_proc_process(110, 1001, plumbing.into(), plumbing.into(), &nul_join(&[plumbing]), b"").is_none(),
                "plumbing binary '{plumbing}' must be ignored"
            );
        }
    }

    #[test]
    fn detects_games_across_steam_proton_reaper_wine_minecraft_lutris_heroic_and_electron() {
        // 1. Steam `reaper` wrapper extracts AppId from cmdline even without SteamAppId in environ.
        let reaper = parse_proc_process(
            301,
            1001,
            "reaper".into(),
            "reaper".into(),
            &nul_join(&[
                "/home/kid/.local/share/Steam/ubuntu12_32/reaper",
                "SteamLaunch",
                "AppId=1091500",
                "--",
                "/usr/bin/true",
            ]),
            b"",
        )
        .expect("reaper with SteamLaunch AppId");
        assert_eq!(reaper.steam_appid.as_deref(), Some("1091500"));
        assert_eq!(reaper.app_key, "steam:1091500");
        assert_eq!(reaper.category.as_deref(), Some("games"));

        // A browser opened from a game is still a browser.
        let browser = parse_proc_process(302, 1001, "firefox".into(), "firefox".into(), &nul_join(&["firefox"]), b"SteamAppId=1091500").unwrap();
        assert_eq!((browser.app_key.as_str(), browser.category.as_deref()), ("bin:firefox", Some("browsers")));

        // Bare Steam `reaper` without AppId is ignored instead of leaking `bin:reaper`.
        assert!(parse_proc_process(
            302,
            1001,
            "reaper".into(),
            "reaper".into(),
            &nul_join(&["/home/kid/.local/share/Steam/ubuntu12_32/reaper", "SteamLaunch"]),
            b"",
        )
        .is_none());

        // 2. Steam Proton game identified via STEAM_COMPAT_DATA_PATH fallback.
        let compat_env = nul_join(&["STEAM_COMPAT_DATA_PATH=/home/kid/.local/share/Steam/steamapps/compatdata/367520"]);
        let hk = parse_proc_process(
            303,
            1001,
            "HollowKnight.ex".into(),
            "wine64-preloader".into(),
            &nul_join(&["wine64-preloader", "Z:\\home\\kid\\Hollow Knight\\hollow_knight.exe"]),
            &compat_env,
        )
        .expect("Steam Proton compatdata fallback");
        assert_eq!(hk.app_key, "steam:367520");
        assert_eq!(hk.category.as_deref(), Some("games"));

        // 3. Non-Steam shortcut (`SteamAppId=0`, 64-bit masked `SteamGameId`) does NOT emit bogus `steam:<u64>`.
        let non_steam_env = nul_join(&["SteamAppId=0", "SteamGameId=13835058055282163712"]);
        let non_steam = parse_proc_process(
            304,
            1001,
            "Celeste.exe".into(),
            "wine64-preloader".into(),
            &nul_join(&["wine64-preloader", "C:\\Games\\Celeste\\Celeste-Win64-Shipping.exe"]),
            &non_steam_env,
        )
        .expect("non-Steam Wine game tracked cleanly");
        assert_eq!(non_steam.steam_appid, None);
        assert_eq!(non_steam.app_key, "bin:celeste");
        assert_eq!(non_steam.app_label, "Celeste");
        assert_eq!(non_steam.category.as_deref(), Some("games"));

        // 4. Wine OS helper processes outside SteamAppId are rejected.
        for helper in [
            "C:\\windows\\system32\\services.exe",
            "C:\\windows\\system32\\explorer.exe",
            "C:\\windows\\system32\\winedevice.exe",
            "C:\\windows\\system32\\plugplay.exe",
        ] {
            assert!(
                parse_proc_process(
                    305,
                    1001,
                    "services.exe".into(),
                    "wine64-preloader".into(),
                    &nul_join(&["wine64-preloader", helper]),
                    b"",
                )
                .is_none(),
                "Wine helper {helper} must not be tracked as a game"
            );
        }

        // 5. Native Java Minecraft launched via PrismLauncher (after launcher closed) is tracked as Minecraft.
        let mc = parse_proc_process(
            306,
            1001,
            "java".into(),
            "java".into(),
            &nul_join(&[
                "/usr/lib/jvm/java-21-openjdk/bin/java",
                "-Xmx4G",
                "-Dminecraft.launcher.brand=PrismLauncher",
                "-cp",
                "/home/kid/.local/share/PrismLauncher/instances/Survival/.minecraft/libraries/client.jar",
                "net.minecraft.client.main.Main",
            ]),
            b"",
        )
        .expect("Java Minecraft must be tracked");
        assert_eq!(mc.app_key, "bin:minecraft");
        assert_eq!(mc.app_label, "Minecraft");
        assert_eq!(mc.category.as_deref(), Some("games"));

        // Non-Minecraft Java homework program is NOT misclassified as a game.
        assert!(parse_proc_process(
            307,
            1001,
            "java".into(),
            "java".into(),
            &nul_join(&["/usr/bin/java", "-jar", "/home/kid/homework/Calc.jar"]),
            b"",
        )
        .is_none());

        // 6. Native Python Lutris & Bottles are attributed instead of dropped as `python3`.
        let lutris = parse_proc_process(
            308,
            1001,
            "lutris".into(),
            "python3".into(),
            &nul_join(&["/usr/bin/python3", "/usr/bin/lutris"]),
            b"",
        )
        .expect("native python3 lutris must be tracked");
        assert_eq!(lutris.app_key, "bin:lutris");
        assert_eq!(lutris.app_label, "Lutris");
        assert_eq!(lutris.category.as_deref(), Some("games"));

        let bottles = parse_proc_process(
            309,
            1001,
            "bottles".into(),
            "python3.13".into(),
            &nul_join(&["/usr/bin/python3.13", "/usr/bin/bottles"]),
            b"",
        )
        .expect("native python3 bottles must be tracked");
        assert_eq!(bottles.app_key, "bin:bottles");
        assert_eq!(bottles.app_label, "Bottles");
        assert_eq!(bottles.category.as_deref(), Some("games"));

        // 7. Native Arch system-Electron apps (Obsidian, Vesktop, Heroic) resolve cleanly,
        //    while bare Chromium subprocess helpers (`--type=gpu-process`) are ignored.
        let obsidian = parse_proc_process(
            310,
            1001,
            "electron".into(),
            "electron32".into(),
            &nul_join(&["/usr/lib/electron32/electron", "/usr/lib/obsidian/app.asar"]),
            b"",
        )
        .expect("Arch Electron Obsidian");
        assert_eq!(obsidian.app_key, "bin:obsidian");
        assert_eq!(obsidian.app_label, "Obsidian");

        let heroic_elec = parse_proc_process(
            311,
            1001,
            "electron".into(),
            "electron".into(),
            &nul_join(&["/usr/lib/electron/electron", "/opt/Heroic/resources/app.asar"]),
            b"",
        )
        .expect("Arch Electron Heroic");
        assert_eq!(heroic_elec.app_key, "bin:heroic");
        assert_eq!(heroic_elec.app_label, "Heroic Games Launcher");
        assert_eq!(heroic_elec.category.as_deref(), Some("games"));

        assert!(parse_proc_process(
            312,
            1001,
            "electron".into(),
            "electron32".into(),
            &nul_join(&["/usr/lib/electron32/electron", "--type=gpu-process", "--gpu-preferences=..."]),
            b"",
        )
        .is_none());

        // 8. Native game launched from Lutris inherits `LUTRIS_GAME_UUID` -> `games`.
        let lutris_env = nul_join(&["LUTRIS_GAME_UUID=abcd-1234"]);
        let indie = parse_proc_process(
            313,
            1001,
            "my-indie-game".into(),
            "my-indie-game".into(),
            &nul_join(&["/home/kid/Games/my-indie-game"]),
            &lutris_env,
        )
        .expect("Lutris native game");
        assert_eq!(indie.category.as_deref(), Some("games"));
    }

    #[test]
    fn flatpak_and_desktop_categories_reject_substring_false_positives() {
        // `io.elementary.files` must NOT match `"element"` (chat)!
        assert_eq!(infer_category("io.elementary.files", None, Some("io.elementary.files")), None);
        assert_eq!(infer_category("element", None, Some("net.kushview.Element")), None);
        // `com.example.Monochrome` must NOT match `"chrome"` (browsers)!
        assert_eq!(infer_category("monochrome", None, Some("com.example.Monochrome")), None);
        // `io.github.foo.SignalAnalyzer` must NOT match `"signal"` (chat)!
        assert_eq!(infer_category("signal-analyzer", None, Some("io.github.foo.SignalAnalyzer")), None);
        // Real Element, Signal, and Brave Origin Flatpaks DO match.
        assert_eq!(infer_category("element", None, Some("im.riot.Riot")).as_deref(), Some("chat"));
        assert_eq!(infer_category("signal-desktop", None, Some("org.signal.Signal")).as_deref(), Some("chat"));
        assert_eq!(infer_category("zypak-helper", None, Some("com.brave.Origin")).as_deref(), Some("browsers"));

        // Desktop Categories token matching: TerminalEmulator must NOT match `Emulator` -> games,
        // and `GameDev` must NOT match `Game` -> games!
        let foot_dt = parse_desktop_entry(
            "[Desktop Entry]\nType=Application\nName=Foot\nExec=foot\nCategories=System;TerminalEmulator;\n",
            "foot",
            AppMatchType::DesktopId,
            "desktop",
        )
        .expect("foot.desktop");
        assert_eq!(foot_dt.category.as_deref(), Some("terminals"));

        let gamedev_dt = parse_desktop_entry(
            "[Desktop Entry]\nType=Application\nName=Godot\nExec=godot\nCategories=Development;GameDev;\n",
            "godot",
            AppMatchType::DesktopId,
            "desktop",
        )
        .expect("godot.desktop");
        assert_eq!(gamedev_dt.category, None);

        // Clean Flatpak fallback labels avoid generic tails like "Client", "Studio", "hgl", "desktop".
        assert_eq!(friendly_flatpak_fallback("com.spotify.Client"), "Spotify");
        assert_eq!(friendly_flatpak_fallback("com.obsproject.Studio"), "OBS Studio");
        assert_eq!(friendly_flatpak_fallback("com.heroicgameslauncher.hgl"), "Heroic Games Launcher");
        assert_eq!(friendly_flatpak_fallback("org.telegram.desktop"), "Telegram");
        assert_eq!(friendly_flatpak_fallback("org.vinegarhq.Sober"), "Sober");
        assert_eq!(friendly_flatpak_fallback("org.prismlauncher.PrismLauncher"), "Prism Launcher");
    }

    #[test]
    fn discovers_steam_flatpak_heroic_lutris_and_desktop_catalog_and_enriches_running_apps() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let homes = tmp.path().join("home");
        let kid_home = homes.join("kid");
        let sys_fp = tmp.path().join("var/lib/flatpak/exports/share/applications");
        let sys_dt = tmp.path().join("usr/share/applications");
        let user_dt = kid_home.join(".local/share/applications");

        // 1. Native Steam + extra library via libraryfolders.vdf + Flatpak Steam
        let steam_main = kid_home.join(".local/share/Steam/steamapps");
        let extra_lib = tmp.path().join("mnt/games/SteamLibrary");
        let extra_steamapps = extra_lib.join("steamapps");
        let fp_steam = kid_home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam/steamapps");
        fs::create_dir_all(&steam_main).unwrap();
        fs::create_dir_all(&extra_steamapps).unwrap();
        fs::create_dir_all(&fp_steam).unwrap();

        fs::write(
            steam_main.join("libraryfolders.vdf"),
            format!("\"libraryfolders\"\n{{\n  \"1\" {{ \"path\" \"{}\" }}\n}}\n", extra_lib.display()),
        )
        .unwrap();
        fs::write(
            steam_main.join("appmanifest_413150.acf"),
            "\"AppState\" {\n \"appid\" \"413150\"\n \"name\" \"Stardew Valley\"\n}\n",
        )
        .unwrap();
        fs::write(
            steam_main.join("appmanifest_1493710.acf"),
            "\"AppState\" {\n \"appid\" \"1493710\"\n \"name\" \"Proton Experimental\"\n}\n",
        )
        .unwrap();
        fs::write(
            extra_steamapps.join("appmanifest_367520.acf"),
            "\"AppState\" {\n \"appid\" \"367520\"\n \"name\" \"Hollow Knight\"\n}\n",
        )
        .unwrap();
        fs::write(
            fp_steam.join("appmanifest_105600.acf"),
            "\"AppState\" {\n \"appid\" \"105600\"\n \"name\" \"Terraria\"\n}\n",
        )
        .unwrap();

        // 2. Heroic Epic/Legendary + Sideloaded game
        let heroic_leg = kid_home.join(".config/heroic/legendaryConfig/legendary");
        let heroic_side = kid_home.join(".config/heroic/sideload_apps");
        fs::create_dir_all(&heroic_leg).unwrap();
        fs::create_dir_all(&heroic_side).unwrap();
        fs::write(
            heroic_leg.join("installed.json"),
            r#"{"Sugar": {"title": "Rocket League", "executable": "Binaries/Win64/RocketLeague.exe"}}"#,
        )
        .unwrap();
        fs::write(
            heroic_side.join("library.json"),
            r#"{"games": [{"app_name": "shantae", "title": "Shantae", "install": {"executable": "/home/kid/Games/Shantae.exe"}}]}"#,
        )
        .unwrap();

        // 3. Lutris SQLite `pga.db` + YAML config
        let lutris_data = kid_home.join(".local/share/lutris");
        let lutris_cfg = kid_home.join(".config/lutris/games");
        fs::create_dir_all(&lutris_data).unwrap();
        fs::create_dir_all(&lutris_cfg).unwrap();
        {
            let conn = rusqlite::Connection::open(lutris_data.join("pga.db")).unwrap();
            conn.execute_batch(
                "CREATE TABLE games (id INTEGER PRIMARY KEY, slug TEXT, name TEXT, configpath TEXT, installed INTEGER);
                 INSERT INTO games VALUES (1, 'celeste-gog', 'Celeste', 'celeste-123', 1);
                 INSERT INTO games VALUES (2, 'uninstalled-game', 'Uninstalled Game', '', 0);",
            )
            .unwrap();
        }
        fs::write(
            lutris_cfg.join("celeste-123.yml"),
            "game:\n  exe: /home/kid/Games/Celeste/Celeste.exe\n",
        )
        .unwrap();

        // 4. Flatpak `.desktop` files
        fs::create_dir_all(&sys_fp).unwrap();
        fs::write(
            sys_fp.join("net.supertuxkart.SuperTuxKart.desktop"),
            "[Desktop Entry]\nType=Application\nName=SuperTuxKart\nCategories=Game;ArcadeGame;\n",
        )
        .unwrap();
        fs::write(
            sys_fp.join("com.spotify.Client.desktop"),
            "[Desktop Entry]\nType=Application\nName=Spotify\nCategories=AudioVideo;Audio;\n",
        )
        .unwrap();
        fs::write(
            sys_fp.join("io.elementary.files.desktop"),
            "[Desktop Entry]\nType=Application\nName=Files\nCategories=System;FileManager;\n",
        )
        .unwrap();

        // 5. System & user `.desktop` files (real apps + plumbing that MUST be filtered out)
        fs::create_dir_all(&sys_dt).unwrap();
        fs::create_dir_all(&user_dt).unwrap();
        fs::write(
            sys_dt.join("foot-server.desktop"),
            "[Desktop Entry]\nType=Application\nName=Foot Server\nExec=foot --server\nCategories=System;TerminalEmulator;\n",
        )
        .unwrap();
        fs::write(
            sys_dt.join("org.omarchy.screensaver.desktop"),
            "[Desktop Entry]\nType=Application\nName=Screensaver\nExec=foot --app-id=org.omarchy.screensaver -e omarchy-screensaver\n",
        )
        .unwrap();
        fs::write(
            sys_dt.join("btop.desktop"),
            "[Desktop Entry]\nType=Application\nName=btop++\nExec=btop\nTerminal=true\nCategories=System;Monitor;\n",
        )
        .unwrap();
        fs::write(
            sys_dt.join("gimp.desktop"),
            "[Desktop Entry]\nType=Application\nName=GNU Image Manipulation Program\nExec=gimp-3.0 %U\nCategories=Graphics;\n",
        )
        .unwrap();
        fs::write(
            sys_dt.join("0ad.desktop"),
            "[Desktop Entry]\nType=Application\nName=0 A.D.\nExec=0ad\nCategories=Game;StrategyGame;\n",
        )
        .unwrap();
        fs::write(
            sys_dt.join("libreoffice-calc.desktop"),
            "[Desktop Entry]\nType=Application\nName=LibreOffice Calc\nExec=libreoffice --calc %U\nCategories=Office;\n",
        )
        .unwrap();
        // User Steam shortcut duplicates `appmanifest_413150.acf` and must deduplicate cleanly.
        fs::write(
            user_dt.join("steam_app_413150.desktop"),
            "[Desktop Entry]\nType=Application\nName=Stardew Valley\nExec=steam steam://rungameid/413150\nCategories=Game;\n",
        )
        .unwrap();
        fs::write(
            user_dt.join("custom-platformer.desktop"),
            "[Desktop Entry]\nType=Application\nName=Star Jumper\nExec=/home/kid/Games/star-jumper-bin\nCategories=Game;ActionGame;\n",
        )
        .unwrap();

        let catalog = discover_installed_catalog_in(&DiscoveryRoots {
            homes_dir: homes,
            system_flatpak_dir: sys_fp,
            system_desktop_dirs: vec![sys_dt],
        });

        // Verify all real games were discovered (and deduplicated, without runtimes/uninstalled/plumbing).
        let labels: Vec<&str> = catalog.apps.iter().map(|a| a.label.as_str()).collect();
        for expected in [
            "Stardew Valley",
            "Hollow Knight",
            "Terraria",
            "Rocket League",
            "Shantae",
            "Celeste",
            "SuperTuxKart",
            "0 A.D.",
            "Star Jumper",
            "Spotify",
            "GNU Image Manipulation Program",
        ] {
            assert!(
                labels.contains(&expected),
                "expected '{expected}' in discovered catalog, got {labels:?}"
            );
        }
        assert_eq!(
            catalog.apps.iter().filter(|a| a.match_value == "413150").count(),
            1,
            "Steam .desktop shortcut must deduplicate with appmanifest_413150.acf"
        );
        for unwanted in ["Proton Experimental", "Uninstalled Game", "Foot Server", "Screensaver", "btop++"] {
            assert!(
                !labels.contains(&unwanted),
                "unwanted entry '{unwanted}' must NOT be discovered, got {labels:?}"
            );
        }
        let elem_files = catalog.apps.iter().find(|a| a.match_value == "io.elementary.files").unwrap();
        assert_eq!(elem_files.category, None);

        // Verify live process enrichment using the discovered catalog!
        let mut gimp = RunningApp::from_metadata(401, 1001, "gimp-3.0".into(), "gimp-3.0".into(), None, None, None);
        catalog.index.enrich_running_app(&mut gimp);
        assert_eq!(gimp.desktop_id.as_deref(), Some("gimp"));
        assert_eq!(gimp.app_key, "desktop:gimp");
        assert_eq!(catalog.index.friendly_label(&gimp), "GNU Image Manipulation Program");

        let mut custom_game = RunningApp::from_metadata(402, 1001, "star-jumper-bin".into(), "star-jumper-bin".into(), None, None, None);
        assert_eq!(custom_game.category, None);
        catalog.index.enrich_running_app(&mut custom_game);
        assert_eq!(custom_game.category.as_deref(), Some("games"));
        assert_eq!(custom_game.desktop_id.as_deref(), Some("custom-platformer"));
        assert_eq!(custom_game.app_key, "desktop:custom-platformer");
        assert_eq!(catalog.index.friendly_label(&custom_game), "Star Jumper");

        let mut zero_ad = RunningApp::from_metadata(403, 1001, "pyrogenesis".into(), "pyrogenesis".into(), None, None, None);
        catalog.index.enrich_running_app(&mut zero_ad);
        assert_eq!(zero_ad.desktop_id.as_deref(), Some("0ad"));
        assert_eq!(catalog.index.friendly_label(&zero_ad), "0 A.D.");

        // LibreOffice Calc `.desktop` must NOT hijack `soffice.bin` to "LibreOffice Calc".
        let mut lo = RunningApp::from_metadata(404, 1001, "soffice.bin".into(), "soffice.bin".into(), None, None, None);
        catalog.index.enrich_running_app(&mut lo);
        assert_eq!(catalog.index.friendly_label(&lo), "LibreOffice");

        // Flatpak Spotify resolves to "Spotify" instead of "Client".
        let mut spotify = RunningApp::from_metadata(405, 1001, "spotify".into(), "spotify".into(), Some("com.spotify.Client".into()), None, None);
        catalog.index.enrich_running_app(&mut spotify);
        assert_eq!(catalog.index.friendly_label(&spotify), "Spotify");
    }
}

