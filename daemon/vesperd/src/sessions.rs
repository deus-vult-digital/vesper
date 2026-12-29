use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use tracing::warn;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: String,
    pub uid: u32,
    pub username: String,
    pub active: bool,
    pub locked: bool,
    pub idle: bool,
    /// A text console on this computer's screen, where no lock screen can show.
    pub text_console: bool,
    /// Shown on this computer's screen: graphical, or on a seat. A terminal session without a seat, such as
    /// SSH, isn't.
    pub on_screen: bool,
    /// The desktop says it shows its lock screen, but Vesper can't confirm it (GNOME and similar).
    pub reports_lock: bool,
}

pub trait SessionProvider: Send + Sync {
    /// The sessions it could read, and why it couldn't read all of them. An unread one is not the same as nobody signed in.
    fn list_sessions(&self) -> (Vec<SessionInfo>, Option<String>);
    fn lock_session(&self, session_id: &str) -> Result<(), String>;
    /// Ends every session of this user, and only theirs.
    fn log_out(&self, uid: u32) -> Result<(), String>;
    /// Stops this user's programs from running on, or starting at boot, while they aren't signed in.
    fn stop_lingering(&self, username: &str) -> Result<(), String>;
}

/// Real systemd-logind provider using `loginctl` with argv-only invocations.
pub struct LogindProvider {
    pub dry_run: bool,
    pub loginctl: PathBuf,
}

impl SessionProvider for LogindProvider {
    fn list_sessions(&self) -> (Vec<SessionInfo>, Option<String>) {
        // systemd before 256 has no `--json` here. In plain output the session's id comes first in every version.
        let ids = || -> Result<Vec<String>, String> {
            let list = self.read(&["list-sessions", "--no-legend", "--no-pager"])?;
            Ok(list.lines().filter_map(|l| l.split_whitespace().next()).map(ToOwned::to_owned).collect())
        };
        let listed = match ids() {
            Ok(listed) => listed,
            Err(e) => return (Vec::new(), Some(e)),
        };
        let proc_root = Path::new("/proc");
        let (mut sessions, mut error) = (Vec::new(), None);
        for id in &listed {
            let shown = match self.read(&["show-session", id, "-p", "User", "-p", "Name", "-p", "Active", "-p", "State", "-p", "LockedHint", "-p", "IdleHint", "-p", "Type", "-p", "Seat", "-p", "Class"]) {
                Ok(shown) => shown,
                Err(e) => {
                    // Not an error if it ended since it was listed.
                    if ids().is_ok_and(|now| now.contains(id)) {
                        error = Some(e);
                    }
                    continue;
                }
            };
            let props: HashMap<String, String> = shown.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect();
            let Some(mut session) = session_from_props(id, &props, |uid| lock_screen_running(proc_root, uid, 0)) else { continue };
            session.reports_lock = !session.locked && shell_reports_lock(&props, session.uid, proc_root, 0);
            sessions.push(session);
        }
        (sessions, error)
    }

    fn lock_session(&self, session_id: &str) -> Result<(), String> {
        self.loginctl("lock-session", session_id)
    }

    fn log_out(&self, uid: u32) -> Result<(), String> {
        self.loginctl("terminate-user", &uid.to_string())
    }

    fn stop_lingering(&self, username: &str) -> Result<(), String> {
        self.loginctl("disable-linger", username)
    }
}

impl LogindProvider {
    fn read(&self, args: &[&str]) -> Result<String, String> {
        let out = Command::new(&self.loginctl).args(args).output().map_err(|e| format!("could not run loginctl: {e}"))?;
        if !out.status.success() {
            return Err(format!("loginctl {} failed: {}", args[0], String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn loginctl(&self, action: &str, target: &str) -> Result<(), String> {
        if self.dry_run {
            warn!("dry-run: would run loginctl {action} {target}");
            return Ok(());
        }
        let status = Command::new(&self.loginctl)
            .args([action, target])
            .status()
            .map_err(|e| format!("failed to run loginctl {action}: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("loginctl {action} {target} exited with {status}"))
        }
    }
}

/// Lock screens that run as their own program only while the screen is locked.
const DEDICATED_LOCKERS: &[&str] = &[
    "hyprlock",
    "swaylock",
    "gtklock",
    "waylock",
    "i3lock",
    "xsecurelock",
    "slock",
    "kscreenlocker_greet",
];

/// Lock screens that are part of a program that keeps running after unlock, so a running one says
/// nothing about whether the screen is locked. Time counts while they report a lock, and the
/// report only spaces out repeat locks.
const SHELL_LOCKERS: &[&str] = &["gnome-shell", "cinnamon", "xfce4-screensaver", "light-locker", "mate-screensaver"];

/// Builds a session from `loginctl show-session` properties, or `None` for sessions Vesper ignores.
///
/// A session counts as locked when logind's lock flag is backed by a lock screen that runs only
/// while the screen is locked, running as that user (`locker_running`). Idle is taken from logind only for text consoles, where logind
/// derives it from terminal input.
fn session_from_props(
    id: &str,
    props: &HashMap<String, String>,
    locker_running: impl Fn(u32) -> bool,
) -> Option<SessionInfo> {
    let prop = |key: &str| props.get(key).map(String::as_str).unwrap_or("");
    let uid = prop("User").parse().ok()?;
    let session_type = prop("Type");
    // Track graphical and tty sessions, plus any user session on a physical seat whatever its
    // type. Background user managers have no seat.
    let on_user_seat = !prop("Seat").is_empty() && prop("Class").starts_with("user");
    if !(matches!(session_type, "wayland" | "x11" | "tty") || on_user_seat) {
        return None;
    }
    // SSH sessions are `tty` too, but have no seat.
    let on_seat = !prop("Seat").is_empty();
    let text_console = session_type == "tty" && on_seat;
    Some(SessionInfo {
        active: prop("Active") == "yes" || prop("State") == "active",
        locked: prop("LockedHint") == "yes" && locker_running(uid),
        idle: prop("IdleHint") == "yes" && session_type == "tty",
        text_console,
        on_screen: on_seat || matches!(session_type, "wayland" | "x11"),
        reports_lock: false,
        id: id.to_string(),
        uid,
        username: prop("Name").to_string(),
    })
}

/// The program that runs Omarchy's desktop shell, and with it Vesper's tray.
const DESKTOP_SHELLS: &[&str] = &["quickshell"];

/// Whether the process `pid` was started by the desktop shell running as `uid`, as the tray's commands are.
/// A command typed in a terminal is not.
pub fn started_by_desktop_shell(pid: Option<i32>, uid: u32) -> bool {
    pid.is_some_and(|pid| started_by_desktop_shell_in(Path::new("/proc"), pid, uid, 0))
}

fn started_by_desktop_shell_in(proc_root: &Path, pid: i32, uid: u32, trusted_owner: u32) -> bool {
    parent_pid(proc_root, pid).is_some_and(|ppid| ppid > 1 && runs_trusted_binary(&proc_root.join(ppid.to_string()), uid, trusted_owner, DESKTOP_SHELLS))
}

/// Whether the process `ancestor` started `pid`, directly or through others that still run. A process that outlives
/// the one that started it no longer counts.
pub fn descends_from(proc_root: &Path, pid: i32, ancestor: u32) -> bool {
    std::iter::successors(parent_pid(proc_root, pid), |p| parent_pid(proc_root, i32::try_from(*p).ok()?)).take(64).any(|p| p == ancestor)
}

fn parent_pid(proc_root: &Path, pid: i32) -> Option<u32> {
    fs::read_to_string(proc_root.join(pid.to_string()).join("status"))
        .ok()
        .and_then(|status| status.lines().find_map(|l| l.strip_prefix("PPid:")).and_then(|p| p.trim().parse::<u32>().ok()))
}

/// The logind session that started the desktop shell behind `pid`, as the shell's environment names it. Only for a
/// command that `started_by_desktop_shell` accepted. Omarchy runs the shell under the user's service manager, so
/// neither its cgroup nor logind can say.
pub fn desktop_shell_session(pid: Option<i32>, _uid: u32) -> Option<String> {
    pid.and_then(|pid| desktop_shell_session_in(Path::new("/proc"), pid))
}

fn desktop_shell_session_in(proc_root: &Path, pid: i32) -> Option<String> {
    let env = fs::read(proc_root.join(parent_pid(proc_root, pid)?.to_string()).join("environ")).ok()?;
    let id = env.split(|b| *b == 0).find_map(|var| var.strip_prefix(b"XDG_SESSION_ID="))?;
    let id = std::str::from_utf8(id).ok()?;
    (!id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_alphanumeric())).then(|| id.to_string())
}

/// Whether the session's desktop reports a lock while its always-running lock screen program runs
/// for `uid`.
fn shell_reports_lock(props: &HashMap<String, String>, uid: u32, proc_root: &Path, trusted_owner: u32) -> bool {
    props.get("LockedHint").is_some_and(|v| v == "yes") && trusted_locker_running(proc_root, uid, trusted_owner, SHELL_LOCKERS)
}

/// Whether a lock screen that runs only while the screen is locked runs for `uid`.
fn lock_screen_running(proc_root: &Path, uid: u32, trusted_owner: u32) -> bool {
    trusted_locker_running(proc_root, uid, trusted_owner, DEDICATED_LOCKERS)
}

/// True when one of `lockers` runs as `uid` from a binary owned by `trusted_owner` (root in
/// production) that nobody else can write.
fn trusted_locker_running(proc_root: &Path, uid: u32, trusted_owner: u32, lockers: &[&str]) -> bool {
    let Ok(entries) = fs::read_dir(proc_root) else {
        return false;
    };
    entries.flatten().any(|e| {
        let is_pid = e.file_name().to_str().is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        is_pid && runs_trusted_binary(&e.path(), uid, trusted_owner, lockers)
    })
}

/// True when the process at `proc_dir` runs as `uid` from one of `names`, in a binary owned by
/// `trusted_owner` that nobody else can write.
pub fn runs_trusted_binary(proc_dir: &Path, uid: u32, trusted_owner: u32, names: &[&str]) -> bool {
    let real_uid = fs::read_to_string(proc_dir.join("status")).ok().and_then(|status| {
        status
            .lines()
            .find_map(|l| l.strip_prefix("Uid:"))
            .and_then(|ids| ids.split_whitespace().next())
            .and_then(|id| id.parse::<u32>().ok())
    });
    if real_uid != Some(uid) {
        return false;
    }
    let Ok(target) = fs::read_link(proc_dir.join("exe")) else {
        return false;
    };
    let Some(name) = target.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    // A binary upgraded while it runs shows " (deleted)"; the owner check below still applies.
    let name = name.strip_suffix(" (deleted)").unwrap_or(name);
    if !names.contains(&name) {
        return false;
    }
    // Following the exe link reaches the running binary itself, not whatever its path holds now.
    fs::metadata(proc_dir.join("exe")).is_ok_and(|m| m.is_file() && m.uid() == trusted_owner && m.mode() & 0o022 == 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn props(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        [("User", "1001"), ("Name", "alex")].iter().chain(pairs).map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect()
    }

    /// Adds `<root>/<pid>` with a status file for `uid` and an exe link to `bin` (mode `mode`).
    fn stand_in_process(root: &Path, pid: u32, uid: u32, bin: &Path, mode: u32) {
        stand_in_child(root, pid, 1, uid, bin, mode);
    }

    fn stand_in_child(root: &Path, pid: u32, ppid: u32, uid: u32, bin: &Path, mode: u32) {
        let dir = root.join(pid.to_string());
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("status"), format!("Name:\tx\nPPid:\t{ppid}\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\n")).unwrap();
        fs::create_dir_all(bin.parent().unwrap()).unwrap();
        fs::write(bin, b"bin").unwrap();
        fs::set_permissions(bin, fs::Permissions::from_mode(mode)).unwrap();
        symlink(bin, dir.join("exe")).unwrap();
    }

    /// A stand-in for `loginctl`. The test starts it again if another thread's new process still holds the file open.
    fn loginctl(dir: &Path, script: &str) -> LogindProvider {
        let path = dir.join("loginctl");
        fs::write(&path, format!("#!/bin/sh\n{script}")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        while Command::new(&path).output().is_err_and(|e| e.kind() == std::io::ErrorKind::ExecutableFileBusy) {
            std::thread::yield_now();
        }
        LogindProvider { dry_run: false, loginctl: path }
    }

    /// Ubuntu 24.04 and Debian 12 have such a `loginctl`. Vesper took its refusal for nobody signed in, so no
    /// limit ever applied there.
    #[test]
    fn a_child_is_seen_where_loginctl_has_no_json_option() {
        let tmp = tempfile::tempdir().unwrap();
        let provider = loginctl(tmp.path(), r#"
for a; do case $a in --json*) echo "loginctl: unrecognized option '$a'" >&2; exit 1;; esac; done
case "$1 $2" in
  list-sessions*) echo "     c1  120 gdm  seat0 tty1"; echo "      2 1001 alex seat0 tty2" ;;
  "show-session c1") printf 'User=120\nName=gdm\nSeat=seat0\nType=wayland\nClass=greeter\nActive=no\nState=online\n' ;;
  "show-session 2") printf 'User=1001\nName=alex\nSeat=seat0\nType=wayland\nClass=user\nActive=yes\nState=active\nLockedHint=no\nIdleHint=no\n' ;;
esac"#);
        let (sessions, error) = provider.list_sessions();
        assert_eq!(error, None);
        let alex = sessions.iter().find(|s| s.uid == 1001).expect("alex is signed in");
        assert_eq!((alex.id.as_str(), alex.username.as_str(), alex.active, alex.on_screen), ("2", "alex", true, true));
    }

    #[test]
    fn a_loginctl_that_fails_is_not_nobody_signed_in() {
        let tmp = tempfile::tempdir().unwrap();
        let err = loginctl(tmp.path(), "echo 'Failed to list sessions: no answer' >&2; exit 1").list_sessions().1.unwrap();
        assert!(err.contains("Failed to list sessions: no answer"), "{err}");
        assert_eq!(loginctl(tmp.path(), "exit 0").list_sessions(), (vec![], None), "nobody is signed in");
        let missing = LogindProvider { dry_run: false, loginctl: tmp.path().join("none") };
        assert!(missing.list_sessions().1.is_some());
    }

    #[test]
    fn a_session_that_cannot_be_read_does_not_hide_the_others() {
        let tmp = tempfile::tempdir().unwrap();
        let alex = r#"
  "show-session 2") printf 'User=1001\nName=alex\nSeat=seat0\nType=wayland\nClass=user\nActive=yes\nState=active\n' ;;
  show-session*) echo 'Failed to get properties: no answer' >&2; exit 1 ;;
esac"#;
        let read = |list: &str| {
            let (sessions, error) = loginctl(tmp.path(), &format!("case \"$1 $2\" in\n  list-sessions*) {list} ;;{alex}")).list_sessions();
            (sessions.into_iter().map(|s| s.username).collect::<Vec<_>>(), error)
        };
        for list in ["echo 1; echo 2", "echo 2; echo 3"] {
            let (names, error) = read(list);
            assert_eq!(names, ["alex"], "{list}");
            assert!(error.is_some_and(|e| e.contains("no answer")), "{list}");
        }
        // Session 1 is gone when Vesper looks again.
        let gone = format!("echo 2; [ -e '{0}' ] || echo 1; touch '{0}'", tmp.path().join("listed").display());
        assert_eq!(read(&gone), (vec!["alex".to_string()], None));
    }

    #[test]
    fn lock_and_idle_flags_count_only_when_confirmed() {
        let desktop = props(&[("Active", "yes"), ("Type", "wayland"), ("LockedHint", "yes"), ("IdleHint", "yes")]);
        let s = session_from_props("3", &desktop, |_| false).unwrap();
        assert!(s.active);
        assert!(!s.locked, "logind's lock flag alone is not a lock");
        assert!(!s.idle, "a graphical session's idle flag alone is not idle");

        let with_locker = session_from_props("3", &desktop, |uid| uid == 1001).unwrap();
        assert!(with_locker.locked, "a running lock screen confirms the lock flag");

        let console = props(&[("Active", "yes"), ("Type", "tty"), ("Seat", "seat0"), ("IdleHint", "yes")]);
        let s = session_from_props("3", &console, |_| false).unwrap();
        assert!(s.idle, "logind works out tty idleness itself");
        assert!(s.text_console && s.on_screen);
    }

    #[test]
    fn a_terminal_without_a_seat_is_not_on_the_screen() {
        // SSH, also from this computer, where logind says it isn't remote.
        for remote in ["yes", "no"] {
            let ssh = props(&[("Active", "yes"), ("Type", "tty"), ("Remote", remote)]);
            let s = session_from_props("3", &ssh, |_| false).unwrap();
            assert!(!s.text_console && !s.on_screen, "Remote={remote}");
        }
        let desktop = props(&[("Active", "yes"), ("Type", "wayland")]);
        assert!(session_from_props("3", &desktop, |_| false).unwrap().on_screen);
    }

    #[test]
    fn a_user_session_on_a_seat_is_tracked_whatever_its_type() {
        let retyped = props(&[("Active", "yes"), ("Type", "unspecified"), ("Seat", "seat0"), ("Class", "user")]);
        assert!(session_from_props("3", &retyped, |_| false).is_some());
        let background = props(&[("Active", "yes"), ("Type", "unspecified"), ("Class", "background")]);
        assert!(session_from_props("3", &background, |_| false).is_none());
        let greeter = props(&[("Active", "yes"), ("Type", "unspecified"), ("Seat", "seat0"), ("Class", "greeter")]);
        assert!(session_from_props("3", &greeter, |_| false).is_none());
    }

    #[test]
    fn only_a_trusted_lock_screen_binary_confirms_a_lock() {
        let tmp = tempfile::tempdir().unwrap();
        // Files the test creates are owned by the test's user, which stands in for root here.
        let me = fs::metadata(tmp.path()).unwrap().uid();
        let other_owner = me.wrapping_add(1);
        let proc_root = tmp.path().join("proc");
        let sys = tmp.path().join("usr/bin");

        stand_in_process(&proc_root, 10, 1001, &sys.join("hyprlock"), 0o755);
        assert!(lock_screen_running(&proc_root, 1001, me));
        assert!(!lock_screen_running(&proc_root, 1002, me), "another user's lock screen");
        assert!(!lock_screen_running(&proc_root, 1001, other_owner), "a binary with the wrong owner");

        let others = tmp.path().join("fakes");
        let proc2 = tmp.path().join("proc2");
        stand_in_process(&proc2, 20, 1001, &others.join("a/swaylock"), 0o777);
        stand_in_process(&proc2, 21, 1001, &others.join("b/sleep"), 0o755);
        assert!(!lock_screen_running(&proc2, 1001, me), "a writable binary or an unknown program");
    }

    /// GNOME, Cinnamon, Xfce and MATE keep their lock screen program running after unlock, so their
    /// lock flag doesn't stop the clock. It is passed on only as a report.
    #[test]
    fn a_desktop_whose_lock_screen_always_runs_doesnt_stop_the_clock() {
        let tmp = tempfile::tempdir().unwrap();
        let me = fs::metadata(tmp.path()).unwrap().uid();
        let desktop = props(&[("Active", "yes"), ("Type", "wayland"), ("LockedHint", "yes")]);
        for (pid, shell) in [(30, "gnome-shell"), (31, "cinnamon"), (32, "xfce4-screensaver"), (33, "light-locker"), (34, "mate-screensaver")] {
            let proc_root = tmp.path().join(format!("proc-{shell}"));
            stand_in_process(&proc_root, pid, 1001, &tmp.path().join("usr/bin").join(shell), 0o755);
            let s = session_from_props("3", &desktop, |uid| lock_screen_running(&proc_root, uid, me)).unwrap();
            assert!(s.active && !s.locked, "{shell}: time counts while it reports a lock");
            assert!(shell_reports_lock(&desktop, 1001, &proc_root, me), "{shell}: reports a lock");
            let unlocked = props(&[("LockedHint", "no")]);
            assert!(!shell_reports_lock(&unlocked, 1001, &proc_root, me), "{shell}: no lock reported");
        }

        // KDE's and Hyprland's lock screens run only while locked, so they still stop the clock.
        for (pid, locker) in [(40, "kscreenlocker_greet"), (41, "hyprlock")] {
            let proc_root = tmp.path().join(format!("proc-{locker}"));
            stand_in_process(&proc_root, pid, 1001, &tmp.path().join("usr/bin").join(locker), 0o755);
            let s = session_from_props("3", &desktop, |uid| lock_screen_running(&proc_root, uid, me)).unwrap();
            assert!(s.locked, "{locker}: a real lock still stops the clock");
            assert!(!shell_reports_lock(&desktop, 1001, &proc_root, me), "{locker}: a confirmed lock, not a report");
        }

        // A lock flag with no lock screen program at all, as on Omarchy: counted and locked, as before.
        let none = tmp.path().join("proc-none");
        fs::create_dir_all(&none).unwrap();
        assert!(!session_from_props("3", &desktop, |uid| lock_screen_running(&none, uid, me)).unwrap().locked);
        assert!(!shell_reports_lock(&desktop, 1001, &none, me));
    }

    #[test]
    fn the_desktop_shells_session_comes_from_its_environment() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let proc = |pid: u32, ppid: u32, env: &[u8]| {
            let dir = root.join(pid.to_string());
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("status"), format!("Name:\tx\nPPid:\t{ppid}\n")).unwrap();
            fs::write(dir.join("environ"), env).unwrap();
        };
        proc(10, 1, b"HOME=/home/alex\0XDG_SESSION_ID=1082\0XDG_SESSION_TYPE=wayland\0");
        proc(11, 10, b"XDG_SESSION_ID=9999\0");
        assert_eq!(desktop_shell_session_in(root, 11).as_deref(), Some("1082"), "the shell's, not the command's");
        proc(20, 1, b"HOME=/home/alex\0");
        proc(21, 20, b"");
        assert_eq!(desktop_shell_session_in(root, 21), None);
        proc(30, 1, b"XDG_SESSION_ID=../x\0");
        proc(31, 30, b"");
        assert_eq!(desktop_shell_session_in(root, 31), None);
        assert_eq!(desktop_shell_session_in(root, 99), None);
    }

    #[test]
    fn a_process_descends_only_from_those_that_started_it() {
        let tmp = tempfile::tempdir().unwrap();
        // The service's sshd (50) runs a view (51 to 53). The child's own terminal is 60, and 70 was left behind by a view.
        for (pid, ppid) in [(1, 0), (50, 1), (51, 50), (52, 51), (53, 52), (60, 1), (61, 60), (70, 1), (80, 81), (81, 80)] {
            let dir = tmp.path().join(pid.to_string());
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("status"), format!("Name:\tx\nPPid:\t{ppid}\n")).unwrap();
        }
        let from_service: Vec<_> = [51, 53, 50, 61, 70, 80, 99].into_iter().filter(|pid| descends_from(tmp.path(), *pid, 50)).collect();
        assert_eq!(from_service, [51, 53]);
    }

    #[test]
    fn only_a_command_the_desktop_shell_started_counts_as_the_tray() {
        let tmp = tempfile::tempdir().unwrap();
        let me = fs::metadata(tmp.path()).unwrap().uid();
        let (proc_root, sys, home) = (tmp.path().join("proc"), tmp.path().join("usr/bin"), tmp.path().join("home"));
        stand_in_process(&proc_root, 100, 1001, &sys.join("quickshell"), 0o755);
        stand_in_child(&proc_root, 101, 100, 1001, &sys.join("vesperctl"), 0o755);
        assert!(started_by_desktop_shell_in(&proc_root, 101, 1001, me), "the tray's command");

        stand_in_process(&proc_root, 200, 1001, &sys.join("bash"), 0o755);
        stand_in_child(&proc_root, 201, 200, 1001, &sys.join("vesperctl"), 0o755);
        assert!(!started_by_desktop_shell_in(&proc_root, 201, 1001, me), "typed in a terminal");
        stand_in_process(&proc_root, 300, 1001, &home.join("quickshell"), 0o777);
        stand_in_child(&proc_root, 301, 300, 1001, &sys.join("vesperctl"), 0o755);
        assert!(!started_by_desktop_shell_in(&proc_root, 301, 1001, me), "a copy the child can change");
        stand_in_process(&proc_root, 400, 1002, &sys.join("quickshell"), 0o755);
        stand_in_child(&proc_root, 401, 400, 1001, &sys.join("vesperctl"), 0o755);
        assert!(!started_by_desktop_shell_in(&proc_root, 401, 1001, me), "another person's desktop shell");
        stand_in_child(&proc_root, 501, 1, 1001, &sys.join("vesperctl"), 0o755);
        assert!(!started_by_desktop_shell_in(&proc_root, 501, 1001, me), "left behind by a shell that ended");
        assert!(!started_by_desktop_shell_in(&proc_root, 999, 1001, me), "a process that is gone");
        assert!(!started_by_desktop_shell(None, 1001), "no process at all");
    }
}
