use std::path::PathBuf;

use crate::protocol::{AuditSeverity, DevicePlatform, RequestKind};
use crate::spoke::{
    MobileInstalledApp, PairPollOutcome, SpokeEngine,
};

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum FfiError {
    #[error("{reason}")]
    Failed { reason: String },
}

impl From<String> for FfiError {
    fn from(reason: String) -> Self {
        Self::Failed { reason }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiInstalledApp {
    pub package_id: String,
    pub label: String,
    pub category: Option<String>,
    pub is_browser: bool,
}

impl From<FfiInstalledApp> for MobileInstalledApp {
    fn from(a: FfiInstalledApp) -> Self {
        Self {
            package_id: a.package_id,
            label: a.label,
            category: a.category,
            is_browser: a.is_browser,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiHeartbeatRequest {
    pub endpoint_url: String,
    pub bearer_token: String,
    pub body_json: String,
    pub hub_pin: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiPairingQrConfig {
    pub hub_url: String,
    pub sync_token: String,
    pub device_name: Option<String>,
    pub child_username: Option<String>,
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum FfiPairPollOutcome {
    Pending,
    Challenge {
        code_display: String,
        hub_name: String,
    },
    Approved {
        hub_url: String,
        device_name: String,
        kids: Vec<String>,
    },
}

#[derive(uniffi::Object)]
pub struct VesperSpokeCore {
    inner: SpokeEngine,
}

#[uniffi::export]
impl VesperSpokeCore {
    #[uniffi::constructor]
    pub fn open(
        db_path: String,
        device_id: String,
        device_name: String,
        platform: String,
        app_version: String,
    ) -> Result<Self, FfiError> {
        let plat = DevicePlatform::parse_str(&platform);
        let inner = SpokeEngine::open(
            &PathBuf::from(db_path),
            &device_id,
            &device_name,
            plat,
            &app_version,
        )?;
        Ok(Self { inner })
    }

    #[uniffi::constructor]
    pub fn open_in_memory(
        device_id: String,
        device_name: String,
        platform: String,
        app_version: String,
    ) -> Result<Self, FfiError> {
        let plat = DevicePlatform::parse_str(&platform);
        let inner = SpokeEngine::open_in_memory(&device_id, &device_name, plat, &app_version)?;
        Ok(Self { inner })
    }

    pub fn configure_manual_pairing(
        &self,
        hub_url: String,
        sync_token: String,
        device_name: Option<String>,
        child_username: Option<String>,
    ) -> Result<(), FfiError> {
        self.inner
            .configure_manual_pairing(
                &hub_url,
                &sync_token,
                device_name.as_deref(),
                child_username.as_deref(),
            )
            .map_err(Into::into)
    }

    pub fn parse_pairing_qr_json(&self, raw_qr: String) -> Result<FfiPairingQrConfig, FfiError> {
        let cfg = self.inner.parse_pairing_qr_json(&raw_qr)?;
        Ok(FfiPairingQrConfig {
            hub_url: cfg.hub_url,
            sync_token: cfg.sync_token,
            device_name: cfg.device_name,
            child_username: cfg.child_username,
        })
    }

    pub fn set_bound_child(&self, username: String) -> Result<(), FfiError> {
        self.inner.set_bound_child(&username).map_err(Into::into)
    }

    pub fn set_sees_apps(&self, sees_apps: bool) {
        self.inner.set_sees_apps(sees_apps);
    }

    pub fn trust_hub_pin(&self, hub_url: String, pin: String) -> Result<(), FfiError> {
        self.inner.trust_hub_pin(&hub_url, &pin).map_err(Into::into)
    }

    pub fn update_hub_url(&self, new_hub_url: String) -> Result<(), FfiError> {
        self.inner.update_hub_url(&new_hub_url).map_err(Into::into)
    }

    pub fn unpair(&self) -> Result<(), FfiError> {
        self.inner.unpair().map_err(Into::into)
    }

    pub fn pairing_nonce(&self) -> String {
        self.inner.pairing_nonce()
    }

    pub fn reset_pairing_session(&self) -> String {
        self.inner.reset_pairing_session()
    }

    pub fn build_pair_announce_json(
        &self,
        transport: String,
        address: Option<String>,
        candidate_username: Option<String>,
        candidate_display_name: Option<String>,
    ) -> Result<String, FfiError> {
        self.inner
            .build_pair_announce_json(
                &transport,
                address.as_deref(),
                candidate_username.as_deref(),
                candidate_display_name.as_deref(),
            )
            .map_err(Into::into)
    }

    pub fn handle_pair_poll_json(&self, poll_json: String) -> Result<FfiPairPollOutcome, FfiError> {
        let outcome = self.inner.handle_pair_poll_json(&poll_json)?;
        Ok(match outcome {
            PairPollOutcome::Pending => FfiPairPollOutcome::Pending,
            PairPollOutcome::Challenge {
                code_display,
                hub_name,
            } => FfiPairPollOutcome::Challenge {
                code_display,
                hub_name,
            },
            PairPollOutcome::Approved {
                hub_url,
                device_name,
                kids,
            } => FfiPairPollOutcome::Approved {
                hub_url,
                device_name,
                kids,
            },
        })
    }

    pub fn build_local_accept_json(&self) -> Result<String, FfiError> {
        self.inner.build_local_accept_json().map_err(Into::into)
    }

    pub fn build_local_reject_json(&self) -> Result<String, FfiError> {
        self.inner.build_local_reject_json().map_err(Into::into)
    }

    pub fn build_heartbeat_request(
        &self,
        installed_apps: Vec<FfiInstalledApp>,
        screen_active: bool,
        lan_ip: Option<String>,
    ) -> Result<FfiHeartbeatRequest, FfiError> {
        let apps: Vec<MobileInstalledApp> = installed_apps.into_iter().map(Into::into).collect();
        let payload = self
            .inner
            .build_heartbeat_payload(&apps, screen_active, lan_ip.as_deref())?;
        Ok(FfiHeartbeatRequest {
            endpoint_url: payload.endpoint_url,
            bearer_token: payload.bearer_token,
            body_json: payload.body_json,
            hub_pin: payload.hub_pin,
        })
    }

    pub fn apply_heartbeat_response_json(
        &self,
        response_json: String,
        installed_apps: Vec<FfiInstalledApp>,
    ) -> Result<String, FfiError> {
        let apps: Vec<MobileInstalledApp> = installed_apps.into_iter().map(Into::into).collect();
        let result = self
            .inner
            .apply_heartbeat_response_json(&response_json, &apps)?;
        serde_json::to_string(&result).map_err(|e| FfiError::Failed {
            reason: e.to_string(),
        })
    }

    pub fn record_tick_json(
        &self,
        delta_secs: u64,
        screen_active: bool,
        foreground_package: Option<String>,
        foreground_label: Option<String>,
        foreground_category: Option<String>,
        installed_apps: Vec<FfiInstalledApp>,
    ) -> Result<String, FfiError> {
        let apps: Vec<MobileInstalledApp> = installed_apps.into_iter().map(Into::into).collect();
        let state = self.inner.record_tick(
            delta_secs,
            screen_active,
            foreground_package.as_deref(),
            foreground_label.as_deref(),
            foreground_category.as_deref(),
            &apps,
        );
        serde_json::to_string(&state).map_err(|e| FfiError::Failed {
            reason: e.to_string(),
        })
    }

    pub fn evaluate_state_json(
        &self,
        installed_apps: Vec<FfiInstalledApp>,
    ) -> Result<String, FfiError> {
        let apps: Vec<MobileInstalledApp> = installed_apps.into_iter().map(Into::into).collect();
        let state = self.inner.evaluate_state(&apps);
        serde_json::to_string(&state).map_err(|e| FfiError::Failed {
            reason: e.to_string(),
        })
    }

    pub fn submit_request(
        &self,
        kind: String,
        target: Option<String>,
        requested_mins: u32,
        note: Option<String>,
    ) -> Result<String, FfiError> {
        let parsed_kind = match kind.trim().to_ascii_lowercase().as_str() {
            "more_time" => RequestKind::MoreTime,
            "unlock_app" => RequestKind::UnlockApp,
            "downtime_bypass" => RequestKind::DowntimeBypass,
            other => {
                return Err(FfiError::Failed {
                    reason: format!("unknown request kind '{other}'"),
                });
            }
        };
        let req = self.inner.submit_request(
            parsed_kind,
            target.as_deref(),
            requested_mins,
            note.as_deref(),
        )?;
        serde_json::to_string(&req).map_err(|e| FfiError::Failed {
            reason: e.to_string(),
        })
    }

    pub fn redeem_time_bank(&self, minutes: u32) -> Result<u32, FfiError> {
        self.inner.redeem_time_bank(minutes).map_err(Into::into)
    }

    pub fn verify_parent_pin_only(&self, pin: String) -> Result<bool, FfiError> {
        self.inner.verify_parent_pin_only(&pin).map_err(Into::into)
    }

    pub fn verify_parent_pin_unlock(
        &self,
        pin: String,
        grant_mins: u32,
        target_app: Option<String>,
    ) -> Result<String, FfiError> {
        let grant =
            self.inner
                .verify_parent_pin_unlock(&pin, grant_mins, target_app.as_deref())?;
        serde_json::to_string(&grant).map_err(|e| FfiError::Failed {
            reason: e.to_string(),
        })
    }

    pub fn record_audit_event(&self, severity: String, action: String, details: String) {
        let sev = match severity.trim().to_ascii_lowercase().as_str() {
            "warn" => AuditSeverity::Warn,
            "severe" => AuditSeverity::Severe,
            _ => AuditSeverity::Info,
        };
        self.inner.record_audit_event(sev, &action, &details);
    }
}
