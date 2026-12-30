use std::ffi::{CStr, CString};

use crate::protocol::Request;
pub use vesper_core::crypto::{hash_pin, verify_pin};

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

/// Runs a `get*_r` lookup, with a larger buffer each time it asks for one, and reads what it found.
/// `E` must be the plain C struct that the lookup fills.
fn nss_lookup<E, T>(
    size_hint: libc::c_int,
    lookup: impl Fn(*mut E, *mut libc::c_char, libc::size_t, *mut *mut E) -> libc::c_int,
    read: impl Fn(&E) -> T,
) -> Option<T> {
    // SAFETY: `sysconf` is thread-safe and returns -1 if indeterminate.
    let suggested = unsafe { libc::sysconf(size_hint) };
    let mut buf_len = if suggested > 0 { (suggested as usize).clamp(1024, NSS_MAX_BUF_BYTES) } else { 4096 };
    loop {
        // SAFETY: `passwd` and `group` are plain C structs, safe to zero-initialize before the lookup.
        let mut entry: E = unsafe { std::mem::zeroed() };
        let mut result: *mut E = std::ptr::null_mut();
        let mut buf = vec![0u8; buf_len];
        let rc = lookup(&mut entry, buf.as_mut_ptr().cast(), buf.len(), &mut result);
        if rc == libc::ERANGE && buf_len < NSS_MAX_BUF_BYTES {
            buf_len = buf_len.saturating_mul(2).min(NSS_MAX_BUF_BYTES);
            continue;
        }
        // `entry` points into `buf`, so it is read while both are alive.
        return (rc == 0 && !result.is_null()).then(|| read(&entry));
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
    // SAFETY: `nss_lookup` passes a live struct, and a live buffer with its length.
    nss_lookup(libc::_SC_GETPW_R_SIZE_MAX, |pwd, buf, len, result| unsafe { libc::getpwnam_r(c_name.as_ptr(), pwd, buf, len, result) }, extract_passwd_entry)
}

fn passwd_by_uid(uid: u32) -> Option<PasswdEntry> {
    // SAFETY: as in `passwd_by_name`.
    nss_lookup(libc::_SC_GETPW_R_SIZE_MAX, |pwd, buf, len, result| unsafe { libc::getpwuid_r(uid, pwd, buf, len, result) }, extract_passwd_entry)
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
    // SAFETY: as in `passwd_by_name`.
    nss_lookup(libc::_SC_GETGR_R_SIZE_MAX, |grp, buf, len, result| unsafe { libc::getgrnam_r(c_name.as_ptr(), grp, buf, len, result) }, |grp: &libc::group| grp.gr_gid)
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

/// The groups among `groups` that this account is in, or `None` when there is no such account.
pub fn groups_among<'a>(username: &str, groups: &[&'a str]) -> Option<Vec<&'a str>> {
    let entry = passwd_by_name(username)?;
    Some(groups.iter().copied().filter(|g| user_in_any_group(entry.uid, entry.gid, &[g])).collect())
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
        | Request::RemoteSessionEnd { .. }
        | Request::GetMyLocalAiGrant
        | Request::LockScreenShown
        | Request::LockScreenWaiting { .. }
        | Request::EnterPin { .. }
        | Request::TrayRunning { .. } => Ok(()),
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
        | Request::CheckRootAccess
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
        | Request::SetFunTime { .. }
        | Request::SetBedtimeLogout { .. }
        | Request::SetBedtimeNoLogin { .. }
        | Request::GetWebActivity { .. }
        | Request::SyncStatus
        | Request::GetSetupStatus
        | Request::ConfigureTailscale { .. }
        | Request::ClaimOwner { .. }
        | Request::ReceiveHub { .. }
        | Request::GetHubMove
        | Request::GetRemoteStatus
        | Request::AddRemoteKey { .. }
        | Request::RemoveRemoteKey { .. }
        | Request::SetChildRemote { .. }
        | Request::GetMaintStatus
        | Request::RunMaintJob { .. }
        | Request::SendMaintJobNow { .. }
        | Request::GetMaintJobLog { .. }
        | Request::IssueWebTicket
        | Request::SetLanWeb { .. }
        | Request::PrepareHubPairing { .. }
        | Request::RemoveSyncDevice { .. }
        | Request::ConfirmDeviceChild { .. }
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
        | Request::ResolveSignIn { .. }
        | Request::SetSpokeRedirect { .. }
        | Request::SetSpokeHubUrl { .. }
        | Request::PublishLocalAiHost { .. }
        | Request::ReportLocalAiHost { .. }
        | Request::ClearLocalAiHost
        | Request::SetChildLocalAi { .. }
        | Request::GetLocalAiAdminStatus => {
            if peer.is_admin {
                Ok(())
            } else {
                Err("admin privileges required (root, wheel, sudo, or vesper-admin)".to_string())
            }
        }
    }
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
                current_pin: None,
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
                current_pin: None,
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
        assert!(hash_pin("48291").is_err());
        // A 4-digit PIN from an older version still unlocks.
        let older = "$argon2id$v=19$m=19456,t=2,p=1$ijVuqg3/9+QRQbpi4jVjPw$bU+wMjfq674ykXFL3Y0/2qw8hs8qP/KeuvVCJpjuJoA";
        assert!(verify_pin("4829", older));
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
