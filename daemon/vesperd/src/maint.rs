use chrono::Utc;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};
use vesper_common::protocol::{
    AuditSeverity, DeviceMaintStatus, Event, MaintAction, MaintJob, MaintJobStatus, PackageSource,
};

use crate::state::DaemonState;

pub const DEFAULT_MAINT_DIR: &str = "/var/lib/vesper/maint/jobs";
const MAX_LOG_TAIL_BYTES: usize = 8192;
const MAX_PENDING_SAMPLE: usize = 30;

/// Strict validation for package / Flatpak app identifiers before persistence or execution.
pub fn validate_package_name(source: PackageSource, raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("package name cannot be empty".to_string());
    }
    if trimmed.len() > 128 {
        return Err("package name exceeds 128 characters".to_string());
    }
    if trimmed.starts_with('-') || trimmed.contains("..") || trimmed.contains('/') {
        return Err("invalid package name".to_string());
    }
    match source {
        PackageSource::System => {
            let mut chars = trimmed.chars();
            let Some(first) = chars.next() else {
                return Err("package name cannot be empty".to_string());
            };
            if !first.is_ascii_alphanumeric() {
                return Err("system package name must start with a letter or digit".to_string());
            }
            if !chars.all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '@' | '+' | '-')
            }) {
                return Err(
                    "system package name contains unsupported characters (allowed: A-Z, a-z, 0-9, ._@+-)"
                        .to_string(),
                );
            }
            Ok(trimmed.to_string())
        }
        PackageSource::Flatpak => {
            let parts: Vec<&str> = trimmed.split('.').collect();
            if parts.len() < 3 {
                return Err(
                    "Flatpak app ID must be reverse-DNS format (e.g. org.gimp.GIMP)".to_string(),
                );
            }
            for part in parts {
                if part.is_empty()
                    || !part
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                {
                    return Err(
                        "Flatpak app ID contains invalid segment characters".to_string(),
                    );
                }
            }
            Ok(trimmed.to_string())
        }
    }
}

pub fn is_valid_job_id(id: &str) -> bool {
    id.len() == 36
        && id
            .chars()
            .all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// Probes local distro, Omarchy presence, package manager, Flatpak, and reboot-needed state.
pub fn probe_local_maint_status(
    device_id: &str,
    device_name: &str,
    existing: Option<&DeviceMaintStatus>,
    active_job_id: Option<String>,
) -> DeviceMaintStatus {
    let is_omarchy = Path::new("/usr/share/omarchy/bin/omarchy-update").exists();
    let distro = if is_omarchy {
        "omarchy".to_string()
    } else {
        detect_os_release_id().unwrap_or_else(|| "linux".to_string())
    };
    let pkg_manager = if command_exists("pacman") {
        "pacman"
    } else if command_exists("apt-get") {
        "apt"
    } else if command_exists("dnf") {
        "dnf"
    } else {
        "unknown"
    }
    .to_string();
    let has_flatpak = command_exists("flatpak");
    let reboot_required = detect_reboot_required();

    DeviceMaintStatus {
        device_id: device_id.to_string(),
        device_name: device_name.to_string(),
        is_local: true,
        online: true,
        distro,
        is_omarchy,
        pkg_manager,
        has_flatpak,
        pending_system_updates: existing.map(|e| e.pending_system_updates).unwrap_or(0),
        pending_flatpak_updates: existing.map(|e| e.pending_flatpak_updates).unwrap_or(0),
        pending_packages_sample: existing
            .map(|e| e.pending_packages_sample.clone())
            .unwrap_or_default(),
        reboot_required,
        last_checked_at: existing.and_then(|e| e.last_checked_at),
        last_updated_at: existing.and_then(|e| e.last_updated_at),
        active_job_id,
    }
}

fn detect_os_release_id() -> Option<String> {
    let content = fs::read_to_string("/etc/os-release").ok()?;
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("ID=") {
            let val = rest.trim().trim_matches('"').trim_matches('\'');
            if !val.is_empty() {
                return Some(val.to_ascii_lowercase());
            }
        }
    }
    None
}

fn command_exists(bin: &str) -> bool {
    for dir in ["/usr/bin", "/usr/local/bin", "/bin", "/usr/sbin"] {
        if Path::new(dir).join(bin).exists() {
            return true;
        }
    }
    false
}

fn detect_reboot_required() -> bool {
    if Path::new("/var/run/reboot-required").exists()
        || Path::new("/run/reboot-required").exists()
    {
        return true;
    }
    // On Arch/Omarchy/Fedora, if the running kernel's /usr/lib/modules/<uname -r>
    // directory was replaced by a newer kernel package, a reboot is needed.
    if let Ok(release) = fs::read_to_string("/proc/sys/kernel/osrelease") {
        let rel = release.trim();
        let modules_root = Path::new("/usr/lib/modules");
        if !rel.is_empty() && modules_root.is_dir() && !modules_root.join(rel).is_dir() {
            return true;
        }
    }
    false
}

/// Writes a root-only validated job spec file for `vesper-maint-runner`.
pub fn write_job_spec(dir: &Path, job: &MaintJob) -> Result<(), String> {
    if !is_valid_job_id(&job.id) {
        return Err("invalid job id".to_string());
    }
    fs::create_dir_all(dir)
        .map_err(|e| format!("failed to create maint dir {}: {e}", dir.display()))?;
    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));

    let action_s = match job.action {
        MaintAction::CheckUpdates => "check_updates",
        MaintAction::SystemUpdate => "system_update",
        MaintAction::InstallPackage => "install_package",
        MaintAction::RemovePackage => "remove_package",
        MaintAction::Reboot => "reboot",
    };
    let source_s = match job.source {
        Some(PackageSource::System) => "system",
        Some(PackageSource::Flatpak) => "flatpak",
        None => "",
    };
    let pkg_s = job.package_name.as_deref().unwrap_or("");
    let content = format!(
        "JOB_ID={}\nACTION={action_s}\nSOURCE={source_s}\nPACKAGE={pkg_s}\n",
        job.id
    );

    let spec_path = dir.join(format!("{}.spec", job.id));
    let tmp_path = dir.join(format!(".{}.spec.tmp", job.id));
    fs::write(&tmp_path, content.as_bytes())
        .map_err(|e| format!("failed to write maint spec {}: {e}", tmp_path.display()))?;
    let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600));
    fs::rename(&tmp_path, &spec_path)
        .map_err(|e| format!("failed to place maint spec {}: {e}", spec_path.display()))?;
    Ok(())
}

fn launch_maint_unit(job_id: &str) -> Result<(), String> {
    if !is_valid_job_id(job_id) {
        return Err("invalid job id".to_string());
    }
    let unit = format!("vesper-maint@{job_id}.service");
    let output = Command::new("systemctl")
        .args(["start", "--no-block", &unit])
        .output()
        .map_err(|e| format!("failed to execute systemctl: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("systemctl start {unit} failed: {}", stderr.trim()));
    }
    Ok(())
}

fn maint_unit_is_active(job_id: &str) -> bool {
    let unit = format!("vesper-maint@{job_id}.service");
    Command::new("systemctl")
        .args(["is-active", "--quiet", &unit])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn read_log_tail(dir: &Path, job_id: &str) -> String {
    let path = dir.join(format!("{job_id}.log"));
    let Ok(bytes) = fs::read(&path) else {
        return String::new();
    };
    let slice = if bytes.len() > MAX_LOG_TAIL_BYTES {
        &bytes[bytes.len() - MAX_LOG_TAIL_BYTES..]
    } else {
        &bytes[..]
    };
    let raw = String::from_utf8_lossy(slice);
    strip_ansi_and_controls(&raw)
}

pub fn strip_ansi_and_controls(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for nc in chars.by_ref() {
                    if nc.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        if c == '\r' {
            continue;
        }
        if c == '\n' || c == '\t' || !c.is_control() {
            out.push(c);
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatesReport {
    pub system_count: u32,
    pub flatpak_count: u32,
    pub sample: Vec<String>,
}

pub fn parse_updates_file(dir: &Path, job_id: &str) -> Option<UpdatesReport> {
    let path = dir.join(format!("{job_id}.updates"));
    let raw = fs::read_to_string(&path).ok()?;
    Some(parse_updates_text(&raw))
}

pub fn parse_updates_text(raw: &str) -> UpdatesReport {
    let mut system_count = 0u32;
    let mut flatpak_count = 0u32;
    let mut sample = Vec::new();
    for line in raw.lines() {
        if let Some(v) = line.strip_prefix("SYSTEM_COUNT=") {
            system_count = v.trim().parse().unwrap_or(0);
        } else if let Some(v) = line.strip_prefix("FLATPAK_COUNT=") {
            flatpak_count = v.trim().parse().unwrap_or(0);
        } else if let Some(pkg) = line.strip_prefix("PKG=") {
            let clean = strip_ansi_and_controls(pkg).trim().to_string();
            if !clean.is_empty() && sample.len() < MAX_PENDING_SAMPLE {
                sample.push(clean);
            }
        }
    }
    UpdatesReport {
        system_count,
        flatpak_count,
        sample,
    }
}

fn parse_exit_file(dir: &Path, job_id: &str) -> Option<(i32, Option<String>)> {
    let path = dir.join(format!("{job_id}.exit"));
    let raw = fs::read_to_string(&path).ok()?;
    let mut code = None;
    let mut summary = None;
    for line in raw.lines() {
        if let Some(v) = line.strip_prefix("EXIT_CODE=") {
            code = v.trim().parse::<i32>().ok();
        } else if let Some(v) = line.strip_prefix("SUMMARY=") {
            let clean = strip_ansi_and_controls(v).trim().to_string();
            if !clean.is_empty() {
                summary = Some(clean);
            }
        }
    }
    code.map(|c| (c, summary))
}

pub fn describe_job_action(job: &MaintJob) -> String {
    match job.action {
        MaintAction::CheckUpdates => "Check for updates".to_string(),
        MaintAction::SystemUpdate => "System & Omarchy update".to_string(),
        MaintAction::InstallPackage => format!(
            "Install {} ({})",
            job.package_name.as_deref().unwrap_or("package"),
            source_label(job.source)
        ),
        MaintAction::RemovePackage => format!(
            "Remove {} ({})",
            job.package_name.as_deref().unwrap_or("package"),
            source_label(job.source)
        ),
        MaintAction::Reboot => "Reboot machine".to_string(),
    }
}

fn source_label(src: Option<PackageSource>) -> &'static str {
    match src {
        Some(PackageSource::Flatpak) => "Flatpak",
        _ => "System",
    }
}

/// Polls running local maintenance jobs, finalizes completed ones, and starts queued local jobs.
pub fn poll_local_maint_jobs(state: &DaemonState) {
    let local_id = state.sync.device_id.clone();
    let local_name = state.sync.device_name.clone();
    let maint_dir = state.maint_dir.clone();

    let running_jobs = {
        let store = state.lock_store();
        store
            .list_running_maint_jobs_for_device(&local_id)
            .unwrap_or_default()
    };

    let mut still_running = false;
    for job in running_jobs {
        let log_tail = read_log_tail(&maint_dir, &job.id);
        if let Some((exit_code, summary_opt)) = parse_exit_file(&maint_dir, &job.id) {
            let succeeded = exit_code == 0;
            let status = if succeeded {
                MaintJobStatus::Succeeded
            } else {
                MaintJobStatus::Failed
            };
            let summary = summary_opt.unwrap_or_else(|| {
                if succeeded {
                    format!("{} succeeded", describe_job_action(&job))
                } else {
                    format!("{} failed (exit {exit_code})", describe_job_action(&job))
                }
            });
            let now = Utc::now();
            let updated = {
                let store = state.lock_store();
                let res = store.update_maint_job(
                    &job.id,
                    status,
                    Some(exit_code),
                    Some(&summary),
                    &log_tail,
                    None,
                    Some(now),
                );
                let prev = store.get_device_maint_status(&local_id).ok().flatten();
                let mut dev = probe_local_maint_status(&local_id, &local_name, prev.as_ref(), None);
                if succeeded {
                    match job.action {
                        MaintAction::CheckUpdates => {
                            if let Some(rep) = parse_updates_file(&maint_dir, &job.id) {
                                dev.pending_system_updates = rep.system_count;
                                dev.pending_flatpak_updates = rep.flatpak_count;
                                dev.pending_packages_sample = rep.sample;
                            }
                            dev.last_checked_at = Some(now);
                        }
                        MaintAction::SystemUpdate => {
                            dev.pending_system_updates = 0;
                            dev.pending_flatpak_updates = 0;
                            dev.pending_packages_sample.clear();
                            dev.last_checked_at = Some(now);
                            dev.last_updated_at = Some(now);
                        }
                        _ => {}
                    }
                }
                let _ = store.upsert_device_maint_status(&dev);
                let _ = store.append_audit(
                    if succeeded {
                        AuditSeverity::Info
                    } else {
                        AuditSeverity::Warn
                    },
                    &job.requested_by,
                    if succeeded {
                        "maint_job_succeeded"
                    } else {
                        "maint_job_failed"
                    },
                    &format!("{} on {}: {summary}", describe_job_action(&job), local_name),
                );
                res
            };
            if let Ok(done_job) = updated {
                info!(job_id = %done_job.id, status = ?done_job.status, "maintenance job finished");
                state.emit_event(Event::MaintJobUpdated {
                    job: Box::new(done_job),
                });
            }
        } else {
            // If unit is no longer active AND job has been running > 5s without an exit file,
            // mark it failed (e.g. systemd failed to start the unit or crashed unexpectedly).
            let started_age = job
                .started_at
                .map(|s| (Utc::now() - s).num_seconds())
                .unwrap_or(0);
            if started_age > 5 && !maint_unit_is_active(&job.id) && !state.dry_run {
                let now = Utc::now();
                let summary = "Maintenance unit exited unexpectedly without writing status";
                let updated = {
                    let store = state.lock_store();
                    let res = store.update_maint_job(
                        &job.id,
                        MaintJobStatus::Failed,
                        Some(1),
                        Some(summary),
                        &log_tail,
                        None,
                        Some(now),
                    );
                    let prev = store.get_device_maint_status(&local_id).ok().flatten();
                    let dev = probe_local_maint_status(&local_id, &local_name, prev.as_ref(), None);
                    let _ = store.upsert_device_maint_status(&dev);
                    res
                };
                if let Ok(failed_job) = updated {
                    state.emit_event(Event::MaintJobUpdated {
                        job: Box::new(failed_job),
                    });
                }
            } else {
                still_running = true;
                if log_tail != job.log_tail {
                    let updated = {
                        let store = state.lock_store();
                        store.update_maint_job(
                            &job.id,
                            MaintJobStatus::Running,
                            None,
                            None,
                            &log_tail,
                            None,
                            None,
                        )
                    };
                    if let Ok(live_job) = updated {
                        state.emit_event(Event::MaintJobUpdated {
                            job: Box::new(live_job),
                        });
                    }
                }
            }
        }
    }

    if still_running {
        return;
    }

    // Start the next queued job for this local host, if any.
    let next_job = {
        let store = state.lock_store();
        store
            .list_queued_maint_jobs_for_device(&local_id)
            .unwrap_or_default()
            .into_iter()
            .next()
    };

    let Some(job) = next_job else {
        return;
    };

    let now = Utc::now();
    if state.dry_run {
        let summary = format!("[dry-run] {} completed", describe_job_action(&job));
        let updated = {
            let store = state.lock_store();
            let res = store.update_maint_job(
                &job.id,
                MaintJobStatus::Succeeded,
                Some(0),
                Some(&summary),
                &format!("{summary}\n"),
                Some(now),
                Some(now),
            );
            let prev = store.get_device_maint_status(&local_id).ok().flatten();
            let mut dev = probe_local_maint_status(&local_id, &local_name, prev.as_ref(), None);
            if job.action == MaintAction::CheckUpdates {
                dev.last_checked_at = Some(now);
            } else if job.action == MaintAction::SystemUpdate {
                dev.last_updated_at = Some(now);
            }
            let _ = store.upsert_device_maint_status(&dev);
            res
        };
        if let Ok(done_job) = updated {
            state.emit_event(Event::MaintJobUpdated {
                job: Box::new(done_job),
            });
        }
        return;
    }

    if let Err(err) = write_job_spec(&maint_dir, &job).and_then(|()| launch_maint_unit(&job.id)) {
        warn!(job_id = %job.id, "failed to launch maintenance job: {err}");
        let updated = {
            let store = state.lock_store();
            let res = store.update_maint_job(
                &job.id,
                MaintJobStatus::Failed,
                Some(1),
                Some(&err),
                &format!("Error: {err}\n"),
                Some(now),
                Some(now),
            );
            let _ = store.append_audit(
                AuditSeverity::Warn,
                &job.requested_by,
                "maint_job_failed",
                &format!("{} on {}: {err}", describe_job_action(&job), local_name),
            );
            res
        };
        if let Ok(failed_job) = updated {
            state.emit_event(Event::MaintJobUpdated {
                job: Box::new(failed_job),
            });
        }
        return;
    }

    let started = {
        let store = state.lock_store();
        let res = store.update_maint_job(
            &job.id,
            MaintJobStatus::Running,
            None,
            Some("Running..."),
            "",
            Some(now),
            None,
        );
        let prev = store.get_device_maint_status(&local_id).ok().flatten();
        let dev =
            probe_local_maint_status(&local_id, &local_name, prev.as_ref(), Some(job.id.clone()));
        let _ = store.upsert_device_maint_status(&dev);
        res
    };
    if let Ok(running_job) = started {
        info!(job_id = %running_job.id, action = ?running_job.action, "started local maintenance unit");
        state.emit_event(Event::MaintJobUpdated {
            job: Box::new(running_job),
        });
    }
}

/// Spawns the background maintenance monitor loop (polls local jobs every 2s).
pub fn spawn_maint_monitor(state: Arc<DaemonState>) {
    // Refresh local device maintenance capability snapshot on startup.
    {
        let store = state.lock_store();
        let prev = store
            .get_device_maint_status(&state.sync.device_id)
            .ok()
            .flatten();
        let running_id = store
            .list_running_maint_jobs_for_device(&state.sync.device_id)
            .ok()
            .and_then(|v| v.into_iter().next().map(|j| j.id));
        let dev = probe_local_maint_status(
            &state.sync.device_id,
            &state.sync.device_name,
            prev.as_ref(),
            running_id,
        );
        let _ = store.upsert_device_maint_status(&dev);
    }

    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(2));
        loop {
            interval.tick().await;
            poll_local_maint_jobs(&state);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn validates_system_and_flatpak_package_names() {
        assert_eq!(
            validate_package_name(PackageSource::System, "libreoffice-fresh").unwrap(),
            "libreoffice-fresh"
        );
        assert_eq!(
            validate_package_name(PackageSource::System, "g++").unwrap(),
            "g++"
        );
        assert!(validate_package_name(PackageSource::System, "").is_err());
        assert!(validate_package_name(PackageSource::System, "-rf").is_err());
        assert!(validate_package_name(PackageSource::System, "foo; rm -rf /").is_err());
        assert!(validate_package_name(PackageSource::System, "foo$(id)").is_err());
        assert!(validate_package_name(PackageSource::System, "../etc/passwd").is_err());

        assert_eq!(
            validate_package_name(PackageSource::Flatpak, "org.gimp.GIMP").unwrap(),
            "org.gimp.GIMP"
        );
        assert_eq!(
            validate_package_name(PackageSource::Flatpak, "com.valvesoftware.Steam").unwrap(),
            "com.valvesoftware.Steam"
        );
        assert!(validate_package_name(PackageSource::Flatpak, "notanappid").is_err());
        assert!(validate_package_name(PackageSource::Flatpak, "org.gimp;id").is_err());
    }

    #[test]
    fn parses_updates_report_and_strips_ansi() {
        let raw = "SYSTEM_COUNT=3\nFLATPAK_COUNT=1\nPKG=\x1b[32mlinux 6.12 -> 6.13\x1b[0m\nPKG=vesper 0.4.2 -> 0.4.3\n";
        let rep = parse_updates_text(raw);
        assert_eq!(rep.system_count, 3);
        assert_eq!(rep.flatpak_count, 1);
        assert_eq!(
            rep.sample,
            vec!["linux 6.12 -> 6.13", "vesper 0.4.2 -> 0.4.3"]
        );
    }

    #[test]
    fn writes_validated_spec_file() {
        let tmp = tempdir().unwrap();
        let job = MaintJob {
            id: "11111111-2222-3333-4444-555555555555".to_string(),
            device_id: "kids-pc".to_string(),
            device_name: "Kids PC".to_string(),
            action: MaintAction::InstallPackage,
            source: Some(PackageSource::System),
            package_name: Some("blender".to_string()),
            requested_by: "guardian".to_string(),
            status: MaintJobStatus::Queued,
            exit_code: None,
            summary: None,
            log_tail: String::new(),
            created_at: Utc::now(),
            started_at: None,
            finished_at: None,
        };
        write_job_spec(tmp.path(), &job).unwrap();
        let text = fs::read_to_string(tmp.path().join(format!("{}.spec", job.id))).unwrap();
        assert!(text.contains("ACTION=install_package\n"));
        assert!(text.contains("SOURCE=system\n"));
        assert!(text.contains("PACKAGE=blender\n"));
    }
}
