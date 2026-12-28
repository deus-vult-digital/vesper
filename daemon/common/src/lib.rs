use std::path::{Path, PathBuf};

pub mod auth;
pub mod discovery;
pub mod http_client;

pub use vesper_core::crypto;
pub use vesper_core::db;
pub use vesper_core::policy;
pub use vesper_core::protocol;
pub use vesper_core::{MAX_GRANT_MINUTES, MAX_TEXT_LEN, REQUEST_REASK_WINDOW_SECS};

pub const DEFAULT_CTL_SOCKET: &str = "/run/vesper/ctl.sock";
pub const DEFAULT_WEB_SOCKET: &str = "/run/vesper/web.sock";
pub const DEFAULT_DB_PATH: &str = "/var/lib/vesper/state.db";

/// The PAM files that together cover every login on this system. Fedora's desktop and SSH logins
/// use `password-auth`, and its text logins use `system-auth`. greetd, Omarchy's login screen, also has its own.
pub fn login_gate_files(pam_dir: &Path) -> Vec<PathBuf> {
    let present = |names: &[&str]| names.iter().map(|n| pam_dir.join(n)).filter(|p| p.is_file()).collect::<Vec<_>>();
    let mut files = [&["system-login"][..], &["system-auth", "password-auth"], &["common-account"], &["login"]]
        .into_iter()
        .map(present)
        .find(|files| !files.is_empty())
        .unwrap_or_default();
    files.extend(present(&["greetd"]));
    // Omarchy's sign-in includes greetd's `auth` lines, and the gate with them. Its file is changed only if that ever
    // ends, because pacman stops updating a config file that was changed.
    files.extend(present(&["omarchy-login"]).into_iter().filter(|f| has_login_gate(f) || !includes_greetd_auth(f)));
    files
}

fn includes_greetd_auth(pam_file: &Path) -> bool {
    std::fs::read_to_string(pam_file).is_ok_and(|raw| {
        raw.lines().any(|l| matches!(l.split_whitespace().collect::<Vec<_>>()[..], ["auth", "include" | "substack", "greetd", ..]))
    })
}

/// Ends each line of the login gate in a PAM file.
pub const LOGIN_GATE_MARKER: &str = "# vesper-login-gate";

/// `all` or `off`, from `vesperctl setup pam`, or `old` for `--enable` from before the switches. Without it,
/// each child's switch decides.
pub const LOGIN_GATE_MODE_FILE: &str = "/etc/vesper/login-gate";

pub fn has_login_gate(pam_file: &Path) -> bool {
    std::fs::read_to_string(pam_file).is_ok_and(|raw| raw.lines().any(|l| l.ends_with(LOGIN_GATE_MARKER)))
}

/// The gate from before the switch. It runs `vesper-pam-check`, and without that program nobody can sign in.
pub fn is_old_login_gate(line: &str) -> bool {
    !line.trim().starts_with('#') && line.contains("pam_exec.so") && line.contains("vesper-pam-check")
}

/// Control characters, and invisible ones that break a line, reorder it or hide in it. The two joiners, U+200C and
/// U+200D, stay: Persian and Indic names and some emoji need them, and they don't move other text.
pub fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}')
}

/// Maximum newline-delimited JSON frame accepted over the control socket (64 KiB).
pub const MAX_WIRE_LINE_BYTES: usize = 64 * 1024;
