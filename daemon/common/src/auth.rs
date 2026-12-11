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

/// Resolves a Linux username to its UID via `getpwnam`.
pub fn uid_for_username(username: &str) -> Option<u32> {
    let c_name = CString::new(username).ok()?;
    // SAFETY: `getpwnam` returns a pointer to static storage; we copy the scalar uid immediately.
    let pw = unsafe { libc::getpwnam(c_name.as_ptr()) };
    if pw.is_null() {
        None
    } else {
        Some(unsafe { (*pw).pw_uid })
    }
}

/// Resolves a Linux UID to its username via `getpwuid`.
pub fn username_for_uid(uid: u32) -> Option<String> {
    // SAFETY: `getpwuid` returns static storage; we copy the string immediately.
    let pw = unsafe { libc::getpwuid(uid) };
    if pw.is_null() {
        return None;
    }
    let name_ptr = unsafe { (*pw).pw_name };
    if name_ptr.is_null() {
        return None;
    }
    Some(
        unsafe { CStr::from_ptr(name_ptr) }
            .to_string_lossy()
            .into_owned(),
    )
}

/// Resolves a Linux UID to its home directory path via `getpwuid`.
pub fn home_dir_for_uid(uid: u32) -> Option<String> {
    let pw = unsafe { libc::getpwuid(uid) };
    if pw.is_null() {
        return None;
    }
    let dir_ptr = unsafe { (*pw).pw_dir };
    if dir_ptr.is_null() {
        return None;
    }
    let dir = unsafe { CStr::from_ptr(dir_ptr) }.to_string_lossy().into_owned();
    (!dir.trim().is_empty()).then_some(dir)
}

/// Resolves a Linux group name to its GID via `getgrnam`.
pub fn gid_for_group(group: &str) -> Option<u32> {
    let c_name = CString::new(group).ok()?;
    let gr = unsafe { libc::getgrnam(c_name.as_ptr()) };
    if gr.is_null() {
        None
    } else {
        Some(unsafe { (*gr).gr_gid })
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
    let c_name = CString::new(username).ok()?;
    let pw = unsafe { libc::getpwnam(c_name.as_ptr()) };
    if pw.is_null() {
        return None;
    }
    let (uid, gid) = unsafe { ((*pw).pw_uid, (*pw).pw_gid) };
    Some(uid == 0 || user_in_any_group(uid, gid, ADMIN_GROUPS))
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
        | Request::UnpairSpoke { .. } => {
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
}
