use argon2::{
    Argon2,
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
};
use rand_core::OsRng;
use std::ffi::{CStr, CString};

use crate::protocol::Request;

pub const ADMIN_GROUPS: &[&str] = &["wheel", "sudo", "vesper-admin"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerIdentity {
    pub uid: u32,
    pub gid: u32,
    pub pid: Option<i32>,
    pub username: String,
    pub is_admin: bool,
}

impl PeerIdentity {
    /// Builds a `PeerIdentity` from kernel-verified `SO_PEERCRED` values.
    pub fn from_peer_cred(uid: u32, gid: u32, pid: Option<i32>) -> Self {
        let username = username_for_uid(uid).unwrap_or_else(|| format!("uid:{uid}"));
        let is_admin = uid == 0 || user_in_any_group(uid, gid, ADMIN_GROUPS);
        Self {
            uid,
            gid,
            pid,
            username,
            is_admin,
        }
    }

    /// Test helper for constructing synthetic peers without touching `/etc/passwd`.
    pub fn synthetic(uid: u32, username: impl Into<String>, is_admin: bool) -> Self {
        Self {
            uid,
            gid: uid,
            pid: Some(1),
            username: username.into(),
            is_admin,
        }
    }
}

struct PasswdEntry {
    uid: u32,
    gid: u32,
    name: String,
    dir: String,
}

const NSS_MAX_BUF_BYTES: usize = 1024 * 1024;

fn initial_nss_buf_len(sysconf_name: libc::c_int) -> usize {
    // SAFETY: `sysconf` is thread-safe and returns -1 if indeterminate.
    let suggested = unsafe { libc::sysconf(sysconf_name) };
    if suggested > 0 {
        (suggested as usize).clamp(1024, NSS_MAX_BUF_BYTES)
    } else {
        4096
    }
}

fn extract_passwd_entry(pwd: &libc::passwd) -> PasswdEntry {
    let name = if pwd.pw_name.is_null() {
        String::new()
    } else {
        // SAFETY: `pwd.pw_name` points into the live caller-owned buffer populated by `getpw*_r`.
        unsafe { CStr::from_ptr(pwd.pw_name) }
            .to_string_lossy()
            .into_owned()
    };
    let dir = if pwd.pw_dir.is_null() {
        String::new()
    } else {
        // SAFETY: `pwd.pw_dir` points into the live caller-owned buffer populated by `getpw*_r`.
        unsafe { CStr::from_ptr(pwd.pw_dir) }
            .to_string_lossy()
            .into_owned()
    };
    PasswdEntry {
        uid: pwd.pw_uid,
        gid: pwd.pw_gid,
        name,
        dir,
    }
}

fn passwd_by_name(username: &str) -> Option<PasswdEntry> {
    let c_name = CString::new(username).ok()?;
    let mut buf_len = initial_nss_buf_len(libc::_SC_GETPW_R_SIZE_MAX);
    loop {
        // SAFETY: `libc::passwd` is a plain C struct safe to zero-initialize before `getpwnam_r`.
        let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        let mut buf = vec![0u8; buf_len];
        // SAFETY: `getpwnam_r` writes into our stack `pwd` and heap `buf` with explicit length.
        let rc = unsafe {
            libc::getpwnam_r(
                c_name.as_ptr(),
                &mut pwd,
                buf.as_mut_ptr().cast::<libc::c_char>(),
                buf.len(),
                &mut result,
            )
        };
        if rc == libc::ERANGE {
            if buf_len >= NSS_MAX_BUF_BYTES {
                return None;
            }
            buf_len = buf_len.saturating_mul(2).min(NSS_MAX_BUF_BYTES);
            continue;
        }
        if rc != 0 || result.is_null() {
            return None;
        }
        return Some(extract_passwd_entry(&pwd));
    }
}

fn passwd_by_uid(uid: u32) -> Option<PasswdEntry> {
    let mut buf_len = initial_nss_buf_len(libc::_SC_GETPW_R_SIZE_MAX);
    loop {
        // SAFETY: `libc::passwd` is a plain C struct safe to zero-initialize before `getpwuid_r`.
        let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        let mut buf = vec![0u8; buf_len];
        // SAFETY: `getpwuid_r` writes into our stack `pwd` and heap `buf` with explicit length.
        let rc = unsafe {
            libc::getpwuid_r(
                uid as libc::uid_t,
                &mut pwd,
                buf.as_mut_ptr().cast::<libc::c_char>(),
                buf.len(),
                &mut result,
            )
        };
        if rc == libc::ERANGE {
            if buf_len >= NSS_MAX_BUF_BYTES {
                return None;
            }
            buf_len = buf_len.saturating_mul(2).min(NSS_MAX_BUF_BYTES);
            continue;
        }
        if rc != 0 || result.is_null() {
            return None;
        }
        return Some(extract_passwd_entry(&pwd));
    }
}

/// Resolves a Linux username to its UID via thread-safe `getpwnam_r`.
pub fn uid_for_username(username: &str) -> Option<u32> {
    passwd_by_name(username).map(|p| p.uid)
}

/// Resolves a Linux UID to its username via thread-safe `getpwuid_r`.
pub fn username_for_uid(uid: u32) -> Option<String> {
    passwd_by_uid(uid).and_then(|p| (!p.name.is_empty()).then_some(p.name))
}

/// Resolves a Linux UID to its home directory path via thread-safe `getpwuid_r`.
pub fn home_dir_for_uid(uid: u32) -> Option<String> {
    passwd_by_uid(uid).and_then(|p| (!p.dir.trim().is_empty()).then_some(p.dir))
}

/// Resolves a Linux group name to its GID via thread-safe `getgrnam_r`.
pub fn gid_for_group(group: &str) -> Option<u32> {
    let c_name = CString::new(group).ok()?;
    let mut buf_len = initial_nss_buf_len(libc::_SC_GETGR_R_SIZE_MAX);
    loop {
        // SAFETY: `libc::group` is a plain C struct safe to zero-initialize before `getgrnam_r`.
        let mut grp: libc::group = unsafe { std::mem::zeroed() };
        let mut result: *mut libc::group = std::ptr::null_mut();
        let mut buf = vec![0u8; buf_len];
        // SAFETY: `getgrnam_r` writes into our stack `grp` and heap `buf` with explicit length.
        let rc = unsafe {
            libc::getgrnam_r(
                c_name.as_ptr(),
                &mut grp,
                buf.as_mut_ptr().cast::<libc::c_char>(),
                buf.len(),
                &mut result,
            )
        };
        if rc == libc::ERANGE {
            if buf_len >= NSS_MAX_BUF_BYTES {
                return None;
            }
            buf_len = buf_len.saturating_mul(2).min(NSS_MAX_BUF_BYTES);
            continue;
        }
        if rc != 0 || result.is_null() {
            return None;
        }
        return Some(grp.gr_gid);
    }
}

/// Checks whether the user with `(uid, primary_gid)` belongs to any group in `groups`.
pub fn user_in_any_group(uid: u32, primary_gid: u32, groups: &[&str]) -> bool {
    let target_gids: Vec<u32> = groups.iter().filter_map(|g| gid_for_group(g)).collect();
    if target_gids.is_empty() {
        return false;
    }
    if target_gids.contains(&primary_gid) {
        return true;
    }

    let Some(username) = username_for_uid(uid) else {
        return false;
    };
    let Ok(c_user) = CString::new(username) else {
        return false;
    };

    let mut ngroups: libc::c_int = 32;
    let mut buf = vec![0 as libc::gid_t; ngroups as usize];
    // SAFETY: `getgrouplist` writes at most `ngroups` elements into `buf`.
    let rc = unsafe {
        libc::getgrouplist(
            c_user.as_ptr(),
            primary_gid as libc::gid_t,
            buf.as_mut_ptr(),
            &mut ngroups,
        )
    };
    if rc == -1 && ngroups > 0 {
        buf.resize(ngroups as usize, 0);
        let rc2 = unsafe {
            libc::getgrouplist(
                c_user.as_ptr(),
                primary_gid as libc::gid_t,
                buf.as_mut_ptr(),
                &mut ngroups,
            )
        };
        if rc2 == -1 {
            return false;
        }
    }
    let count = (ngroups.max(0) as usize).min(buf.len());
    buf[..count].iter().any(|g| target_gids.contains(g))
}

/// Checks whether a given username is in any admin group (used by `vesperctl doctor`).
pub fn username_is_admin(username: &str) -> Option<bool> {
    let entry = passwd_by_name(username)?;
    Some(entry.uid == 0 || user_in_any_group(entry.uid, entry.gid, ADMIN_GROUPS))
}

/// Operation-scoped authorization check.
///
/// Fails closed: non-admin callers can only inspect their own status, subscribe to
/// their own events, submit a request for themselves, or attempt a PIN unlock for
/// their own session. Every administrative mutation requires `peer.is_admin`.
pub fn authorize(peer: &PeerIdentity, req: &Request) -> Result<(), String> {
    match req {
        Request::Ping | Request::SubscribeEvents => Ok(()),
        Request::GetStatus { username: None } => Ok(()),
        Request::GetStatus { username: Some(u) }
        | Request::ListAppRules { username: u }
        | Request::ListFocusWindows { username: u }
        | Request::GetAppUsage { username: u, .. }
        | Request::GetWebPolicy { username: u }
        | Request::ListWebRules { username: u } => {
            if peer.is_admin || u == &peer.username {
                Ok(())
            } else {
                Err("cannot query another user's data".to_string())
            }
        }
        Request::SubmitRequest { .. }
        | Request::RemoteSessionStart { .. }
        | Request::RemoteSessionEnd { .. } => Ok(()),
        Request::VerifyPinUnlock { username: None, .. }
        | Request::RedeemTimeBank { username: None, .. } => Ok(()),
        Request::VerifyPinUnlock { username: Some(u), .. }
        | Request::RedeemTimeBank { username: Some(u), .. } => {
            if peer.is_admin || u == &peer.username {
                Ok(())
            } else {
                Err("cannot unlock another user's account".to_string())
            }
        }
        Request::CheckLogin { .. } => {
            if peer.uid == 0 || peer.is_admin {
                Ok(())
            } else {
                Err("login checks require root or admin privileges".to_string())
            }
        }
        Request::AddChild { .. }
        | Request::RemoveChild { .. }
        | Request::ListChildren
        | Request::SetSchedule { .. }
        | Request::GetSchedule { .. }
        | Request::GrantTime { .. }
        | Request::LockChild { .. }
        | Request::UnlockChild { .. }
        | Request::ListRequests { .. }
        | Request::ResolveRequest { .. }
        | Request::SetParentPin { .. }
        | Request::GetReport { .. }
        | Request::GetAudit { .. }
        | Request::AddAppRule { .. }
        | Request::RemoveAppRule { .. }
        | Request::DiscoverApps
        | Request::SetWebPolicy { .. }
        | Request::UpsertWebRule { .. }
        | Request::RemoveWebRule { .. }
        | Request::GetWebActivity { .. }
        | Request::SyncStatus
        | Request::GetSetupStatus
        | Request::ConfigureTailscale { .. }
        | Request::ClaimOwner { .. }
        | Request::GetRemoteStatus
        | Request::AddRemoteKey { .. }
        | Request::RemoveRemoteKey { .. }
        | Request::SetChildRemote { .. }
        | Request::GetMaintStatus
        | Request::RunMaintJob { .. }
        | Request::GetMaintJobLog { .. }
        | Request::IssueWebTicket
        | Request::SetLanWeb { .. }
        | Request::PrepareHubPairing
        | Request::RemoveSyncDevice { .. }
        | Request::RotateSyncToken
        | Request::LockAllChildren { .. }
        | Request::UnlockAllChildren
        | Request::SetFocusMode { .. }
        | Request::AddCoGuardian { .. }
        | Request::RemoveCoGuardian { .. }
        | Request::SetRewardPresets { .. }
        | Request::SetHolidayToday { .. }
        | Request::ExportConfig
        | Request::ImportConfig { .. }
        | Request::GetPairCode { .. }
        | Request::JoinHubManual { .. }
        | Request::ListUnclaimedDevices
        | Request::ChallengeUnclaimedDevice { .. }
        | Request::AcceptPairingChallenge
        | Request::RejectPairingChallenge
        | Request::ApproveUnclaimedDevice { .. }
        | Request::AddFocusWindow { .. }
        | Request::RemoveFocusWindow { .. }
        | Request::AdjustTimeBank { .. }
        | Request::UpdateAllDevices { .. }
        | Request::SetAutoUpdate { .. }
        | Request::CheckVesperRelease
        | Request::UnpairSpoke { .. }
        | Request::CreateGuardianToken { .. }
        | Request::ListGuardianTokens
        | Request::RevokeGuardianToken { .. }
        | Request::SetSpokeRedirect { .. }
        | Request::SetSpokeHubUrl { .. } => {
            if peer.is_admin {
                Ok(())
            } else {
                Err("admin privileges required (root, wheel, sudo, or vesper-admin)".to_string())
            }
        }
    }
}

/// Validates and hashes a Parent PIN with Argon2id.
pub fn hash_pin(pin: &str) -> Result<String, String> {
    let trimmed = pin.trim();
    if trimmed.len() < 4 || trimmed.len() > 32 {
        return Err("PIN must be between 4 and 32 characters".to_string());
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("PIN cannot contain whitespace or control characters".to_string());
    }
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(trimmed.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| format!("failed to hash PIN: {e}"))
}

/// Verifies a candidate PIN against a stored Argon2id PHC string.
pub fn verify_pin(pin: &str, stored_hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(stored_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(pin.trim().as_bytes(), &parsed)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{GrantKind, RequestKind};

    #[test]
    fn child_cannot_call_admin_operations() {
        let kid = PeerIdentity::synthetic(1001, "leo", false);
        let admin = PeerIdentity::synthetic(1000, "parent", true);

        let admin_reqs = vec![
            Request::AddChild {
                username: "maya".to_string(),
                uid: Some(1002),
                display_name: None,
            },
            Request::RemoveChild {
                username: "leo".to_string(),
            },
            Request::ListChildren,
            Request::GrantTime {
                username: "leo".to_string(),
                kind: GrantKind::ScreenTime,
                minutes: 60,
                target: None,
                reason: None,
            },
            Request::UnlockChild {
                username: "leo".to_string(),
            },
            Request::ResolveRequest {
                request_id: "r1".to_string(),
                approve: true,
                override_mins: None,
            },
            Request::SetParentPin {
                pin: "1234".to_string(),
            },
            Request::GetReport {
                username: "leo".to_string(),
                days: 7,
            },
            Request::GetAudit { limit: 20 },
            Request::DiscoverApps,
            Request::GetSetupStatus,
            Request::ConfigureTailscale {
                https_port: 8443,
                disable: false,
            },
            Request::ClaimOwner {
                display_name: Some("Parent".to_string()),
                tailscale_login: None,
                pin: None,
                enable_tailscale: false,
                https_port: 8443,
            },
            Request::CheckLogin {
                username: "leo".to_string(),
            },
        ];

        for req in &admin_reqs {
            assert!(
                authorize(&kid, req).is_err(),
                "kid should be denied for {req:?}"
            );
            assert!(
                authorize(&admin, req).is_ok(),
                "admin should be allowed for {req:?}"
            );
        }

        // Kid can query own status, cannot query sibling status.
        assert!(
            authorize(
                &kid,
                &Request::GetStatus {
                    username: Some("leo".to_string())
                }
            )
            .is_ok()
        );
        assert!(
            authorize(
                &kid,
                &Request::GetStatus {
                    username: Some("maya".to_string())
                }
            )
            .is_err()
        );

        // Kid can submit own time request and PIN verification.
        assert!(
            authorize(
                &kid,
                &Request::SubmitRequest {
                    kind: RequestKind::MoreTime,
                    target: None,
                    requested_mins: 15,
                    note: None,
                }
            )
            .is_ok()
        );
        assert!(
            authorize(
                &kid,
                &Request::VerifyPinUnlock {
                    pin: "9999".to_string(),
                    grant_mins: 15,
                    username: None,
                    target: None,
                }
            )
            .is_ok()
        );
        assert!(
            authorize(
                &kid,
                &Request::VerifyPinUnlock {
                    pin: "9999".to_string(),
                    grant_mins: 15,
                    username: Some("maya".to_string()),
                    target: None,
                }
            )
            .is_err()
        );
    }

    #[test]
    fn pin_hash_and_verify_roundtrip() {
        let hash = hash_pin("482910").expect("hash pin");
        assert!(verify_pin("482910", &hash));
        assert!(!verify_pin("000000", &hash));
        assert!(hash_pin("12").is_err());
        assert!(hash_pin("12 34").is_err());
    }

    #[test]
    fn reentrant_nss_lookups_handle_concurrent_threads() {
        let handles: Vec<_> = (0..8)
            .map(|_| {
                std::thread::spawn(|| {
                    for _ in 0..25 {
                        assert_eq!(uid_for_username("root"), Some(0));
                        assert_eq!(username_for_uid(0).as_deref(), Some("root"));
                        assert!(home_dir_for_uid(0).is_some());
                        assert_eq!(gid_for_group("root"), Some(0));
                        assert_eq!(username_is_admin("root"), Some(true));
                        assert_eq!(uid_for_username("vesper_nonexistent_user_xyz"), None);
                        assert_eq!(gid_for_group("vesper_nonexistent_group_xyz"), None);
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().expect("thread panicked");
        }
    }
}
