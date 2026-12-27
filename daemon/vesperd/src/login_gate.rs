//! Refuses a child's sign-in at bedtime.
//!
//! The login programs read a list of the children who may not sign in right now, and that is all they do:
//! nothing of Vesper runs when someone signs in. If the list is missing, empty or unreadable, everyone gets
//! in. `vesperd.service` deletes the list whenever `vesperd` ends, so a crash or an uninstall ends every refusal.
//! If `vesperd` hangs, systemd restarts it after a minute.

use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tracing::{info, warn};
use vesper_common::auth::username_is_admin;
use vesper_common::protocol::LoginGate;
use vesper_common::{LOGIN_GATE_MODE_FILE, has_login_gate, login_gate_files};

const PAM_DIR: &str = "/etc/pam.d";
/// The systems where real sign-ins were tested, as `ID` and `VERSION_ID` in os-release. Arch has no versions, and
/// Omarchy, which is built on it, updates continuously.
const TESTED: &[(&str, &str)] = &[("arch", ""), ("omarchy", ""), ("debian", "13"), ("ubuntu", "24.04"), ("fedora", "45")];

/// What `vesperctl setup pam` was last told on this computer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Nothing, so each child's switch decides.
    Switches,
    /// `--enable`: refuses every locked child, whatever the reason.
    AllLocks,
    /// `--enable` from before the switches: the same, until a parent turns a child's switch on.
    OldAllLocks,
    /// `--disable`: stays off, also when a switch is on.
    Off,
}

pub fn mode() -> Mode {
    match fs::read_to_string(LOGIN_GATE_MODE_FILE).unwrap_or_default().trim() {
        "all" => Mode::AllLocks,
        "old" => Mode::OldAllLocks,
        "off" => Mode::Off,
        _ => Mode::Switches,
    }
}

pub fn status() -> LoginGate {
    if !is_tested(&fs::read_to_string("/etc/os-release").unwrap_or_default()) {
        LoginGate::Untested
    } else if is_installed() {
        LoginGate::On
    } else {
        LoginGate::Off
    }
}

fn is_tested(os_release: &str) -> bool {
    let value = |key: &str| os_release.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).unwrap_or("").trim_matches('"');
    TESTED.iter().any(|(id, version)| value("ID") == *id && (version.is_empty() || value("VERSION_ID") == *version))
}

fn is_installed() -> bool {
    let files = login_gate_files(Path::new(PAM_DIR));
    !files.is_empty() && files.iter().all(|f| has_login_gate(f))
}

/// Lists the children who may not sign in now. Never lists an administrator, so a parent is never refused.
pub fn write_list(path: &Path, children: &[&str]) {
    let names: String = children.iter().filter(|c| **c != "root" && username_is_admin(c) != Some(true)).map(|c| format!("{c}\n")).collect();
    if names.is_empty() {
        let _ = fs::remove_file(path);
        return;
    }
    if fs::read_to_string(path).is_ok_and(|old| old == names) {
        return;
    }
    let tmp = path.with_extension("tmp");
    let written = fs::File::create(&tmp).and_then(|mut f| f.write_all(names.as_bytes())).and_then(|()| {
        use_etc_label(&tmp);
        fs::rename(&tmp, path)
    });
    if let Err(e) = written {
        warn!("could not write {}: {e}", path.display());
    }
}

/// Fedora's login programs may read files labelled like those in /etc, but not others in /run.
fn use_etc_label(path: &Path) {
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return };
    let label = c"system_u:object_r:etc_t:s0".to_bytes_with_nul();
    // SAFETY: both names are NUL-terminated and the value's length is its own. It fails without SELinux.
    unsafe { libc::setxattr(path.as_ptr(), c"security.selinux".as_ptr(), label.as_ptr().cast(), label.len(), 0) };
}

/// Puts the login check in place once a child needs it, and takes it out when none does. A system update that
/// rewrites the login files is noticed here too.
pub fn apply(mode: Mode, switch_on: bool) {
    static LAST_TRY: Mutex<Option<Instant>> = Mutex::new(None);
    let wanted = match mode {
        Mode::AllLocks | Mode::OldAllLocks => true,
        Mode::Switches => switch_on && status() != LoginGate::Untested,
        Mode::Off => false,
    };
    let files = login_gate_files(Path::new(PAM_DIR));
    let done = if wanted { files.is_empty() || files.iter().all(|f| has_login_gate(f)) } else { !files.iter().any(|f| has_login_gate(f)) };
    // The switches take over from the old command, which vesperctl then forgets.
    let done = done && !(mode == Mode::OldAllLocks && switch_on);
    let mut last = LAST_TRY.lock().unwrap_or_else(|e| e.into_inner());
    if done || last.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
        return;
    }
    *last = Some(Instant::now());
    let Ok(vesperctl) = std::env::current_exe().map(|exe| exe.with_file_name("vesperctl")) else { return };
    let action = if wanted { "--enable" } else { "--disable" };
    info!("login check: {action}");
    // vesperd itself may not write to /etc.
    let started = Command::new("systemd-run").args(["--quiet", "--collect", "--no-block", "--unit=vesper-login-gate"]).arg(vesperctl).args(["--local", "setup", "pam", action, "--for-switch"]).status();
    if !started.as_ref().is_ok_and(|s| s.success()) {
        warn!("could not change the login check: {started:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_tested_systems_offer_it() {
        assert!(is_tested("NAME=\"Arch Linux\"\nID=arch\n"));
        assert!(is_tested("ID=omarchy\nID_LIKE=arch\nVERSION_ID=\"4.6.3\"\n"));
        assert!(is_tested("VERSION_ID=\"24.04\"\nID=ubuntu\nID_LIKE=debian\n"));
        assert!(is_tested("ID=fedora\nVERSION_ID=45\n"));
        for untested in ["ID=ubuntu\nVERSION_ID=\"25.10\"\n", "ID=cachyos\nID_LIKE=arch\n", "ID=fedora\n", ""] {
            assert!(!is_tested(untested), "{untested}");
        }
    }

    #[test]
    fn the_list_never_names_an_administrator_and_is_gone_when_empty() {
        let dir = tempfile::tempdir().unwrap();
        let list = dir.path().join("no-login");
        write_list(&list, &["root", "vesper-test-kid"]);
        assert_eq!(fs::read_to_string(&list).unwrap(), "vesper-test-kid\n");
        write_list(&list, &["root"]);
        assert!(!list.exists());
    }
}
