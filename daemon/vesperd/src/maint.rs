use chrono::Utc;
use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;
use tracing::{debug, info, warn};
use vesper_common::auth::{home_dir_for_uid, username_is_admin};
use vesper_common::protocol::{
    AuditSeverity, DeviceMaintStatus, DevicePlatform, Event, MaintAction, MaintJob, MaintJobStatus,
    PackageSource, SyncRole,
};

use crate::apps::read_bounded_utf8;
use crate::state::DaemonState;

pub const DEFAULT_MAINT_DIR: &str = "/var/lib/vesper/maint/jobs";
const MAX_LOG_TAIL_BYTES: usize = 8192;
const MAX_PENDING_SAMPLE: usize = 30;
const MAX_REMOTE_ENTRIES: usize = 256;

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

pub use vesper_common::protocol::{is_declarative_pkg_manager, is_newer_semver, needs_system_update_for_vesper, parse_semver_triple, supports_health_check};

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
    let pkg_manager = if distro == "nixos" || Path::new("/etc/NIXOS").exists() {
        "nixos"
    } else if command_exists("pacman") {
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
        platform: DevicePlatform::Linux,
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
        MaintAction::HealthCheck => return Err("health checks run inside vesperd".to_string()),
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
    let Ok(out) = Command::new("systemctl")
        .args(["is-active", &unit])
        .output()
    else {
        return false;
    };
    let state = String::from_utf8_lossy(&out.stdout);
    // `Type=oneshot` units remain in `activating` (exit code 3) for the entire duration of ExecStart.
    matches!(state.trim(), "active" | "activating" | "reloading")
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

/// "Update Now" is sent as installing the `vesper` package, never as a system update. Spokes
/// released before app-only updates already understand that action, so they update only Vesper too.
pub const VESPER_PACKAGE: &str = "vesper";

pub fn describe_job_action(job: &MaintJob) -> String {
    match job.action {
        MaintAction::InstallPackage
            if job.source != Some(PackageSource::Flatpak)
                && job.package_name.as_deref() == Some(VESPER_PACKAGE) =>
        {
            "Update Vesper".to_string()
        }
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
        MaintAction::HealthCheck => "Health check".to_string(),
    }
}

fn source_label(src: Option<PackageSource>) -> &'static str {
    match src {
        Some(PackageSource::Flatpak) => "Flatpak",
        _ => "System",
    }
}

/// Lists shared-model keys Vesper wrote into a child's home folder. The child controls this folder,
/// so only names are reported, and manually paired hosts are left out.
fn synced_ai_key_names(home: &Path) -> std::io::Result<Vec<String>> {
    let entries = match fs::read_dir(home.join(".config/omarchy/agent-local/remotes")) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut names: Vec<String> = entries
        .take(MAX_REMOTE_ENTRIES)
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "key"))
        .filter(|p| {
            read_bounded_utf8(&p.with_extension("json"))
                .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
                .is_none_or(|v| v["vesper_managed"] == true)
        })
        .filter_map(|p| Some(strip_ansi_and_controls(&p.file_stem()?.to_string_lossy()).replace(['\n', '\t'], " ")))
        .collect();
    names.sort();
    names.truncate(10);
    Ok(names)
}

/// Read-only checks a guardian can run on any machine. Returns the number of warnings and a report.
/// The report goes to the Hub, so it must never contain a key, token or PIN.
fn run_health_check(state: &DaemonState, home_of: impl Fn(u32) -> Option<String>) -> (usize, String) {
    let is_spoke = state.effective_sync_role() == SyncRole::Spoke;
    let hub_url = state.effective_sync_hub_url();
    let (children, has_saved_key) = {
        let store = state.lock_store();
        let children: Vec<_> = store
            .list_children()
            .unwrap_or_default()
            .into_iter()
            .map(|c| {
                let ai_enabled = store.get_child_local_ai(c.uid).unwrap_or_default().enabled;
                (c, ai_enabled)
            })
            .collect();
        (children, store.get_local_ai_host().map(|h| h.is_some()))
    };
    let any_ai_enabled = children.iter().any(|(_, ai)| *ai);

    let mut checks = vec![(true, format!("Vesper {}", env!("CARGO_PKG_VERSION")))];
    if is_spoke {
        checks.push((hub_url.is_some(), format!("Hub address: {}", hub_url.as_deref().unwrap_or("not set"))));
        checks.push(match (has_saved_key, any_ai_enabled) {
            (Ok(true), true) => (true, "Shared AI key: saved in Vesper, and a child here may use it".to_string()),
            (Ok(true), false) => (false, "Shared AI key: still saved in Vesper, but no child here may use it".to_string()),
            (Ok(false), true) => (false, "Shared AI key: missing from Vesper, but a child here may use it".to_string()),
            (Ok(false), false) => (true, "Shared AI key: not saved in Vesper".to_string()),
            (Err(e), _) => (false, format!("Shared AI key: could not read Vesper's database ({e})")),
        });
    }
    for (child, ai_enabled) in &children {
        let Some(home) = home_of(child.uid) else { continue };
        let name = &child.username;
        if username_is_admin(name).unwrap_or(false) {
            checks.push((false, format!("{name}: has admin rights, so limits can be bypassed")));
        } else {
            checks.push((true, format!("{name}: no admin rights")));
        }
        let keys = match synced_ai_key_names(Path::new(&home)) {
            Ok(keys) => keys,
            Err(e) => {
                checks.push((false, format!("{name}: could not check the home folder for a shared AI key ({e})")));
                continue;
            }
        };
        checks.push(match (keys.is_empty(), ai_enabled) {
            (true, true) => (true, format!("{name}: no shared AI key in the home folder yet; it arrives when the child signs in")),
            (true, false) => (true, format!("{name}: no shared AI key in the home folder")),
            (false, true) => (true, format!("{name}: shared AI key in the home folder for {}", keys.join(", "))),
            (false, false) => (false, format!("{name}: shared AI key still in the home folder for {}", keys.join(", "))),
        });
    }

    let warnings = checks.iter().filter(|(ok, _)| !ok).count();
    let report = checks
        .iter()
        .map(|(ok, line)| format!("[{}] {line}\n", if *ok { "OK  " } else { "WARN" }))
        .collect();
    (warnings, report)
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
                // Re-check exit file once in case the runner finished right between the two checks.
                if parse_exit_file(&maint_dir, &job.id).is_some() {
                    still_running = true;
                    continue;
                }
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
    if job.action == MaintAction::HealthCheck {
        let (warnings, report) = run_health_check(state, home_dir_for_uid);
        let summary = match warnings {
            0 => "Health check found no problems".to_string(),
            1 => "Health check found 1 problem".to_string(),
            n => format!("Health check found {n} problems"),
        };
        let updated = {
            let store = state.lock_store();
            let res = store.update_maint_job(&job.id, MaintJobStatus::Succeeded, Some(0), Some(&summary), &report, Some(now), Some(now));
            let _ = store.append_audit(AuditSeverity::Info, &job.requested_by, "maint_job_succeeded", &format!("Health check on {local_name}: {summary}"));
            res
        };
        if let Ok(done_job) = updated {
            state.emit_event(Event::MaintJobUpdated { job: Box::new(done_job) });
        }
        return;
    }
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

/// Extracts the highest `vesper-<ver>-<pkgrel>/...` version from a pacman repo `.db.tar.gz` listing.
pub fn parse_deusvult_db_vesper_version(tar_listing: &str) -> Option<String> {
    let mut best: Option<((u64, u64, u64), String)> = None;
    for line in tar_listing.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("vesper-") else {
            continue;
        };
        let entry_dir = rest.split('/').next().unwrap_or("");
        // Strip trailing `-<pkgrel>` (e.g. `0.10.0-1` -> `0.10.0`).
        let ver = entry_dir.rsplit_once('-').map_or(entry_dir, |(v, _)| v);
        if let Some(triple) = parse_semver_triple(ver)
            && best.as_ref().is_none_or(|(b, _)| triple > *b)
        {
            best = Some((triple, ver.to_string()));
        }
    }
    best.map(|(_, v)| v)
}

/// Read-only upstream check for the latest published Vesper release.
/// On Arch/Omarchy (`pacman`), queries `pkg.deusvult.dev/<arch>/deusvult.db.tar.gz` first
/// (without touching `/var/lib/pacman/sync`) so updates are only advertised once the signed
/// pacman package is actually live. Falls back to GitHub Releases on other distros.
pub fn fetch_latest_vesper_release() -> Option<(String, String, String)> {
    if command_exists("pacman")
        && let Some(ver) = fetch_pacman_repo_vesper_version()
    {
        let url = format!("https://github.com/deus-vult-digital/vesper/releases/tag/v{ver}");
        return Some((ver, url, "pkg.deusvult.dev".to_string()));
    }
    fetch_github_latest_release()
}

fn fetch_pacman_repo_vesper_version() -> Option<String> {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x86_64",
        "aarch64" => "aarch64",
        _ => return None,
    };
    let db_url = format!("https://pkg.deusvult.dev/{arch}/deusvult.db.tar.gz");
    let mut curl = Command::new("curl")
        .args(["-fsSL", "--max-time", "8", &db_url])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut bytes = Vec::new();
    if let Some(out) = curl.stdout.take() {
        let _ = out.take(1024 * 1024).read_to_end(&mut bytes);
    }
    let status = curl.wait().ok()?;
    if !status.success() || bytes.is_empty() {
        return None;
    }

    let mut tar = Command::new("tar")
        .args(["-tzf", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = tar.stdin.take() {
        use std::io::Write;
        let _ = stdin.write_all(&bytes);
    }
    let out = tar.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    let listing = String::from_utf8_lossy(&out.stdout);
    parse_deusvult_db_vesper_version(&listing)
}

fn fetch_github_latest_release() -> Option<(String, String, String)> {
    let out = Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "8",
            "-H",
            "User-Agent: vesperd",
            "-H",
            "Accept: application/vnd.github+json",
            "https://api.github.com/repos/deus-vult-digital/vesper/releases/latest",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let tag = val.get("tag_name")?.as_str()?.trim();
    let ver = tag.trim_start_matches('v').trim_start_matches('V');
    parse_semver_triple(ver)?;
    let url = val
        .get("html_url")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("https://github.com/deus-vult-digital/vesper/releases/tag/v{ver}"));
    Some((ver.to_string(), url, "github".to_string()))
}

/// Spawns the periodic read-only release check & safe opt-in auto-update loop (every 30m).
pub fn spawn_release_check_loop(state: Arc<DaemonState>) {
    tokio::spawn(async move {
        let mut wakeup = state.subscribe_release_wakeup();
        // Wait briefly after startup before the first check (or wake immediately on manual request).
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(25)) => {}
            res = wakeup.changed() => {
                if res.is_err() { return; }
            }
        }
        loop {
            if !state.dry_run && state.effective_sync_role() != SyncRole::Spoke {
                match tokio::task::spawn_blocking(fetch_latest_vesper_release).await {
                    Ok(Some((ver, url, src))) => {
                        let info = state.record_release_check(Some(ver), Some(url), Some(src));
                        if info.update_available {
                            debug!(
                                current = %info.current_version,
                                latest = ?info.latest_version,
                                "newer Vesper release detected"
                            );
                            let _ = state.maybe_trigger_auto_update();
                        }
                    }
                    Ok(None) => {
                        debug!("upstream Vesper release check returned no result (offline or unreachable)");
                    }
                    Err(e) => warn!("release check task failed: {e}"),
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(30 * 60)) => {}
                res = wakeup.changed() => {
                    if res.is_err() { return; }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use vesper_common::db::Store;
    use vesper_common::protocol::ChildLocalAiPolicy;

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

    #[test]
    fn health_check_finds_leftover_ai_keys_without_revealing_them() {
        let secret = "host_key_1234567890";
        let home = tempdir().unwrap();
        let remotes = home.path().join(".config/omarchy/agent-local/remotes");
        fs::create_dir_all(&remotes).unwrap();
        fs::write(remotes.join("manual-box.json"), r#"{"host":"manual-box"}"#).unwrap();
        fs::write(remotes.join("manual-box.key"), secret).unwrap();

        let mut state = DaemonState::new(Store::open_in_memory().unwrap(), 15, 15);
        state.sync.role = SyncRole::Spoke;
        state.sync.hub_url = Some("https://hub.example.ts.net:8443".into());
        state.lock_store().add_child(4_000_001, "alex", "Alex").unwrap();
        let check = || run_health_check(&state, |_| Some(home.path().display().to_string()));

        let (warnings, report) = check();
        assert_eq!(warnings, 0, "{report}");
        assert!(report.contains("https://hub.example.ts.net:8443"));
        assert!(!report.contains("manual-box"));

        // Access is off, but both copies are still on the laptop.
        fs::write(remotes.join("dad-spark.json"), r#"{"vesper_managed":true}"#).unwrap();
        fs::write(remotes.join("dad-spark.key"), secret).unwrap();
        state.lock_store().upsert_local_ai_host("dad-spark", "dad-spark.example.ts.net", secret, &[]).unwrap();
        let (warnings, report) = check();
        assert_eq!(warnings, 2, "{report}");
        assert!(report.contains("dad-spark") && !report.contains("manual-box") && !report.contains(secret));

        // With access on, the same copies are expected.
        let allowed = ChildLocalAiPolicy { enabled: true, ..Default::default() };
        state.lock_store().set_child_local_ai(4_000_001, &allowed).unwrap();
        assert_eq!(check().0, 0);
        state.lock_store().clear_local_ai_host().unwrap();
        assert_eq!(check().0, 1);

        // A folder that can't be listed must not pass as "no key".
        state.lock_store().set_child_local_ai(4_000_001, &ChildLocalAiPolicy::default()).unwrap();
        fs::remove_dir_all(&remotes).unwrap();
        fs::write(&remotes, "").unwrap();
        let (warnings, report) = check();
        assert!(warnings == 1 && report.contains("could not check"), "{report}");
    }

    #[test]
    fn compares_semvers_and_parses_deusvult_db_listing() {
        assert!(is_newer_semver("0.10.0", "0.9.2"));
        assert!(is_newer_semver("v1.0.0", "0.10.9"));
        assert!(!is_newer_semver("0.9.2", "0.9.2"));
        assert!(!is_newer_semver("0.9.1", "0.10.0"));

        let listing = "other-pkg-1.0.0-1/\nother-pkg-1.0.0-1/desc\nvesper-0.9.2-1/\nvesper-0.10.0-1/\nvesper-0.10.0-1/desc\n";
        assert_eq!(parse_deusvult_db_vesper_version(listing).as_deref(), Some("0.10.0"));
        assert_eq!(parse_deusvult_db_vesper_version("other-1.0-1/desc\n"), None);
    }
}
