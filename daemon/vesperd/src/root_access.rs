//! Whether a child's account can become root on this computer without being in the groups that make it a parent
//! for Vesper. This only reports: it changes no account and refuses nothing.

use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{Command, Stdio};

use vesper_common::auth::groups_among;
use vesper_common::protocol::RootAccess;

/// Members can start a container or virtual machine that reaches the whole computer, or write to the raw drive.
const ROOT_GROUPS: &[&str] = &["docker", "lxd", "incus", "incus-admin", "libvirt", "disk"];

/// Omarchy gives every account this rule. It only forbids a command.
const FORBIDS_ONLY: &str = "(ALL) !/usr/bin/asdcontrol";

/// The rules that let a child on Omarchy change the theme, as `sudo -l` prints them, and the script each one runs.
/// Both scripts take nothing but colours. A rule that differs in any way is reported.
const THEME_RULES: &[(&str, &str)] = &[
    (
        "(root) NOPASSWD: /usr/bin/omarchy-theme-set-browser-policy [0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]",
        "/usr/bin/omarchy-theme-set-browser-policy",
    ),
    (
        "(root) NOPASSWD: /usr/bin/omarchy-theme-set-splash-colors [0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f] [0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f] [0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f] [0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]",
        "/usr/bin/omarchy-theme-set-splash-colors",
    ),
];

/// Checks one account now. `None` when this computer has no such account.
pub fn check(username: &str) -> Option<RootAccess> {
    let groups = groups_among(username, ROOT_GROUPS)?;
    let rules = list_rules(username).and_then(|listing| own_rules(&listing, username, only_root_can_change));
    Some(verdict(&groups, rules))
}

fn verdict(groups: &[&str], rules: Result<Vec<String>, String>) -> RootAccess {
    let mut ways: Vec<String> = groups.iter().map(|g| format!("the group {g}")).collect();
    match rules {
        Ok(rules) => ways.extend(rules.iter().map(|r| format!("the sudo rule {}", r.chars().take(160).collect::<String>()))),
        Err(why) if ways.is_empty() => return RootAccess::Unknown { why },
        Err(_) => {}
    }
    if ways.is_empty() { RootAccess::None } else { RootAccess::Found { ways } }
}

fn list_rules(username: &str) -> Result<String, String> {
    let out = Command::new("timeout")
        .args(["3", "sudo", "-n", "-l", "-U", username])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("could not run sudo: {e}"))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    Err(format!("sudo did not list the rules: {}", said.lines().next().unwrap_or("no answer").chars().take(160).collect::<String>()))
}

/// The rules in sudo's listing that could make the account root. sudo exits with 0 whether or not it finds any,
/// so only its own words count, and a listing that says neither is an error.
fn own_rules(listing: &str, username: &str, safe_script: impl Fn(&Path) -> bool) -> Result<Vec<String>, String> {
    let mut lines = listing.lines().map(str::trim).filter(|l| !l.is_empty());
    let none = format!("User {username} is not allowed to run sudo on ");
    let some = format!("User {username} may run the following commands on ");
    let verdict = lines.find(|l| l.starts_with(&none) || l.starts_with(&some));
    let rules: Vec<&str> = lines.collect();
    match verdict {
        Some(line) if line.starts_with(&none) == rules.is_empty() => {}
        _ => return Err("sudo's answer could not be read".to_string()),
    }
    let harmless = |rule: &str| rule == FORBIDS_ONLY || THEME_RULES.iter().any(|(text, script)| rule == *text && safe_script(Path::new(script)));
    Ok(rules.into_iter().filter(|r| !harmless(r)).map(ToOwned::to_owned).collect())
}

/// Whether nobody but root can change or replace this file: it and every folder above it belong to root, nobody
/// else may write to them, and none of them is a link.
fn only_root_can_change(path: &Path) -> bool {
    path.is_absolute()
        && path.ancestors().all(|p| std::fs::symlink_metadata(p).is_ok_and(|m| !m.is_symlink() && m.uid() == 0 && m.mode() & 0o022 == 0))
        && path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULTS: &str = "Matching Defaults entries for alex on kids-laptop:\n    passwd_tries=10, lecture=never\n\nRunas and Command-specific defaults for alex:\n    Defaults!/usr/bin/visudo env_keep+=\"SUDO_EDITOR EDITOR VISUAL\"\n\n";

    fn listing(rules: &[&str]) -> String {
        format!("{DEFAULTS}User alex may run the following commands on kids-laptop:\n{}", rules.iter().map(|r| format!("    {r}\n")).collect::<String>())
    }

    #[test]
    fn only_the_exact_theme_rules_on_scripts_that_root_controls_are_harmless() {
        let [(browser, _), (splash, _)] = [THEME_RULES[0], THEME_RULES[1]];
        let omarchy = listing(&[browser, splash, FORBIDS_ONLY]);
        assert_eq!(own_rules(&omarchy, "alex", |_| true), Ok(vec![]));
        // The same rules are a way to root when the child can change a script.
        let child_can_write = |p: &Path| !p.ends_with("omarchy-theme-set-browser-policy");
        assert_eq!(own_rules(&omarchy, "alex", child_can_write), Ok(vec![browser.to_string()]));

        for rule in [
            "(ALL : ALL) ALL",
            "(root) NOPASSWD: /usr/bin/less /var/log/syslog",
            "(root) NOPASSWD: /usr/bin/omarchy-theme-set-browser-policy",
            "(root) NOPASSWD: /usr/bin/omarchy-theme-set-browser-policy *",
            "(root) NOPASSWD: SETENV: /usr/bin/omarchy-theme-set-browser-policy [0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]",
            "(root) NOPASSWD: /home/alex/omarchy-theme-set-browser-policy [0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]",
            &format!("{browser}, /usr/bin/bash"),
            "(ALL) !/usr/bin/asdcontrol, /usr/bin/bash",
            "something new",
        ] {
            assert_eq!(own_rules(&listing(&[browser, rule]), "alex", |_| true), Ok(vec![rule.to_string()]));
        }
    }

    #[test]
    fn an_answer_that_is_not_understood_is_never_safe() {
        assert_eq!(own_rules("User alex is not allowed to run sudo on kids-laptop.\n", "alex", |_| true), Ok(vec![]));
        for odd in [
            "",
            "Sorry, user root is not allowed to execute 'list' as alex on kids-laptop.\n",
            "User alexa is not allowed to run sudo on kids-laptop.\n",
            "User alex is not allowed to run sudo on kids-laptop.\n    (ALL) ALL\n",
            &listing(&[]),
        ] {
            assert!(own_rules(odd, "alex", |_| true).is_err(), "{odd}");
        }
        let failed = || Err("sudo is missing".to_string());
        assert_eq!(verdict(&[], failed()), RootAccess::Unknown { why: "sudo is missing".into() });
        assert_eq!(verdict(&["docker"], failed()), RootAccess::Found { ways: vec!["the group docker".into()] });
        assert_eq!(verdict(&[], Ok(vec![])), RootAccess::None);
    }

    #[test]
    fn a_script_counts_only_when_nobody_but_root_can_change_it() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("omarchy-theme-set-browser-policy");
        std::fs::write(&script, "").unwrap();
        // Even a file of root's can be replaced here, because everyone may write to the folder for temporary files.
        assert!(!only_root_can_change(&script));
        assert!(!only_root_can_change(Path::new("/usr/bin/no-such-script")));
        assert!(!only_root_can_change(Path::new("usr/bin/env")));
        let system = std::fs::canonicalize("/usr/bin/env").unwrap();
        assert!(only_root_can_change(&system), "{}", system.display());
    }
}
