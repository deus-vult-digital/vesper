use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::Command;
use vesper_common::protocol::{LocalAiGrant, LocalAiHarness, LocalAiModelInfo};

const OMP_EXTENSION_FILENAME: &str = "vesper-local-ai.ts";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AppliedMarker {
    host: String,
    revision: u64,
}

#[derive(Debug, Clone)]
pub struct ExportedHostShare {
    pub host: String,
    pub dns: String,
    pub key: String,
    pub models: Vec<LocalAiModelInfo>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApplyOutcome {
    pub action: String,
    pub host: Option<String>,
    pub models: usize,
    pub pi_synced: bool,
    pub omp_synced: bool,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct DetectedHarnesses {
    pub pi: bool,
    pub omp: bool,
}

/// Resolves the current user's `$HOME` directory.
pub fn current_user_home() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| "HOME environment variable is not set".to_string())
}

/// Finds an executable binary on `PATH` or common system/user bin directories.
pub fn find_binary(name: &str) -> Option<PathBuf> {
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    for dir in ["/usr/bin", "/usr/local/bin", "/usr/share/omarchy/bin"] {
        let candidate = Path::new(dir).join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    if let Ok(home) = current_user_home() {
        for rel in [".local/bin", ".bun/bin", ".npm-global/bin"] {
            let candidate = home.join(rel).join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

pub fn detect_harnesses() -> DetectedHarnesses {
    DetectedHarnesses {
        pi: find_binary("pi").is_some(),
        omp: find_binary("omp").is_some(),
    }
}

/// Runs `omarchy-local-ai share --export` and `omarchy-local-ai status --json` as the parent user,
/// enriches shared models with `~/.local/state/omarchy/agent-local/shared.json` (which carries
/// `max_tokens` and multimodal `input` omitted by `status --json`), and assembles the validated
/// host share payload to send to `vesperd`.
pub fn export_local_ai_host() -> Result<ExportedHostShare, String> {
    let engine = find_binary("omarchy-local-ai").ok_or_else(|| {
        "omarchy-local-ai is not installed on this machine (requires Omarchy 4.6+)".to_string()
    })?;

    let export_out = Command::new(&engine)
        .args(["share", "--export"])
        .output()
        .map_err(|e| format!("failed to run omarchy-local-ai share --export: {e}"))?;
    if !export_out.status.success() {
        let stderr = String::from_utf8_lossy(&export_out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&export_out.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(format!("omarchy-local-ai share --export failed: {detail}"));
    }

    let status_json = Command::new(&engine)
        .args(["status", "--json"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok());

    let shared_json = current_user_home()
        .ok()
        .and_then(|home| read_omarchy_shared_listing(&home));

    parse_export_and_status(&export_out.stdout, status_json.as_ref(), shared_json.as_ref())
}

/// What `vesperctl ai host` did, for the parent tray.
#[derive(Debug, Clone, Default, Serialize)]
pub struct HostOutcome {
    /// This computer has the model the family uses.
    pub hosting: bool,
    pub problem: Option<String>,
    /// Tailscale wants an administrator to let this user share, once.
    pub needs_operator: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct HostModel {
    recipe: String,
    shared: bool,
    running: bool,
}

/// Runs the engine and returns its output, or the reason it gave without its "Error: " prefix.
fn run_engine(engine: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new(engine)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("failed to run omarchy-local-ai: {e}"))?;
    if out.status.success() {
        return Ok(out.stdout);
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let why = stderr
        .lines()
        .map(str::trim)
        .find_map(|l| l.strip_prefix("Error: "))
        .unwrap_or_else(|| stderr.trim());
    Err(if why.is_empty() { "no reason given".to_string() } else { why.to_string() })
}

/// The text model this computer should offer the family, or `None` when it has none set up.
pub fn pick_model(engine: &Path) -> Result<Option<HostModel>, String> {
    let raw = run_engine(engine, &["status", "--json"])?;
    let status: Value = serde_json::from_slice(&raw).map_err(|e| format!("invalid omarchy-local-ai status: {e}"))?;
    let shared: Vec<String> = read_shares();
    Ok(choose_model(&status, &shared))
}

/// Prefers a model the parent already shares, then one that is running, then the one used last.
fn choose_model(status: &Value, shared: &[String]) -> Option<HostModel> {
    let last = status.get("last").and_then(Value::as_str).unwrap_or_default();
    status
        .get("models")?
        .as_object()?
        .iter()
        // A model still downloading, or whose setup failed, has an `install` record.
        .filter(|(_, m)| m.get("kind").and_then(Value::as_str).unwrap_or("text") == "text" && m.get("install").is_none_or(Value::is_null))
        .map(|(recipe, m)| HostModel {
            recipe: recipe.clone(),
            shared: shared.contains(recipe),
            running: matches!(m.get("unit").and_then(Value::as_str), Some("active" | "activating")),
        })
        .max_by_key(|m| (m.shared, m.running, m.recipe == last))
}

fn read_shares() -> Vec<String> {
    current_user_home()
        .ok()
        .and_then(|home| fs::read(home.join(".config/omarchy/agent-local/shares.json")).ok())
        .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
        .and_then(|v| serde_json::from_value(v.get("recipes")?.clone()).ok())
        .unwrap_or_default()
}

pub fn share_model(engine: &Path, model: &HostModel) -> Result<(), String> {
    if model.shared {
        return Ok(());
    }
    run_engine(engine, &["share", &model.recipe]).map(drop)
}

/// Starts the model the first time in each sign-in, so one a parent stops stays stopped.
/// A failed start is remembered and reported again, not repeated.
pub fn start_once(engine: &Path, model: &HostModel) -> Result<(), String> {
    let marker = start_marker();
    if model.running {
        return write_marker(&marker, "");
    }
    if let Ok(earlier) = fs::read_to_string(&marker) {
        return if earlier.is_empty() { Ok(()) } else { Err(earlier) };
    }
    let started = run_engine(engine, &["start", &model.recipe]).map(drop);
    write_marker(&marker, started.as_ref().err().map_or("", String::as_str))?;
    started
}

/// Forgets this sign-in's start, so turning a child on again starts the model again.
pub fn forget_start() {
    let _ = fs::remove_file(start_marker());
}

/// Emptied by the system at sign-out and restart.
fn start_marker() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        // SAFETY: `getuid` has no preconditions and cannot fail.
        .map_or_else(|| PathBuf::from(format!("/run/user/{}", unsafe { libc::getuid() })), PathBuf::from)
        .join("vesper-local-ai-started")
}

fn write_marker(path: &Path, text: &str) -> Result<(), String> {
    write_atomic_mode(path, text.as_bytes(), 0o600)
}

/// Lets this user change Tailscale Serve. A cancelled prompt is not an error: sharing then reports what it still needs.
pub fn allow_sharing() -> Result<(), String> {
    let name = Command::new("id").arg("-un").output().map_err(|e| format!("failed to run id: {e}"))?;
    let operator = format!("--operator={}", String::from_utf8_lossy(&name.stdout).trim());
    Command::new("pkexec")
        .args(["tailscale", "set", &operator])
        .status()
        .map(drop)
        .map_err(|e| format!("failed to run pkexec: {e}"))
}

pub fn tailscale_ip() -> Option<std::net::Ipv4Addr> {
    let out = Command::new("tailscale").args(["ip", "-4"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

fn omarchy_state_dir(home: &Path) -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
        PathBuf::from(xdg).join("omarchy").join("agent-local")
    } else {
        home.join(".local")
            .join("state")
            .join("omarchy")
            .join("agent-local")
    }
}

fn read_omarchy_shared_listing(home: &Path) -> Option<Value> {
    let path = omarchy_state_dir(home).join("shared.json");
    let raw = fs::read(&path).ok()?;
    serde_json::from_slice(&raw).ok()
}

fn extract_input_modalities(val: &Value) -> Option<Vec<String>> {
    let arr = val.get("input")?.as_array()?;
    let items: Vec<String> = arr
        .iter()
        .filter_map(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if items.is_empty() { None } else { Some(items) }
}

/// Pure parser for `omarchy-local-ai share --export`, `status --json`, and `shared.json` output.
pub fn parse_export_and_status(
    export_bytes: &[u8],
    status_val: Option<&Value>,
    shared_val: Option<&Value>,
) -> Result<ExportedHostShare, String> {
    let exported: Value = serde_json::from_slice(export_bytes)
        .map_err(|e| format!("invalid JSON from omarchy-local-ai share --export: {e}"))?;
    let host = exported
        .get("host")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "omarchy-local-ai share --export returned no Tailscale host (is Tailscale running?)".to_string())?
        .to_string();
    let dns = exported
        .get("dns")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "omarchy-local-ai share --export returned no Tailscale DNS name (enable MagicDNS + HTTPS certificates)".to_string())?
        .to_string();
    let key = exported
        .get("key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "omarchy-local-ai share --export returned no host API key".to_string())?
        .to_string();

    let shared_recipes: Vec<String> = exported
        .get("shared")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let status_models = status_val
        .and_then(|v| v.get("models"))
        .and_then(Value::as_object);
    let shared_models = shared_val
        .and_then(|v| v.get("models"))
        .and_then(Value::as_array);

    let mut models = Vec::new();
    let mut seen = HashSet::new();
    for recipe in shared_recipes {
        if !seen.insert(recipe.clone()) {
            continue;
        }
        let status_m = status_models.and_then(|map| map.get(&recipe));
        let shared_m = shared_models.and_then(|arr| {
            arr.iter()
                .find(|m| m.get("recipe").and_then(Value::as_str) == Some(recipe.as_str()))
        });
        if status_m.is_some() || shared_m.is_some() {
            let kind = status_m
                .and_then(|m| m.get("kind").and_then(Value::as_str))
                .or_else(|| shared_m.and_then(|m| m.get("kind").and_then(Value::as_str)))
                .unwrap_or("text");
            if kind != "text" {
                continue;
            }
            let name = status_m
                .and_then(|m| m.get("name").and_then(Value::as_str))
                .or_else(|| shared_m.and_then(|m| m.get("name").and_then(Value::as_str)))
                .unwrap_or(&recipe)
                .to_string();
            let vendor = status_m
                .and_then(|m| m.get("vendor").and_then(Value::as_str))
                .or_else(|| shared_m.and_then(|m| m.get("vendor").and_then(Value::as_str)))
                .unwrap_or("")
                .to_string();
            let unit = status_m
                .and_then(|m| m.get("unit").and_then(Value::as_str))
                .or_else(|| shared_m.and_then(|m| m.get("unit").and_then(Value::as_str)))
                .unwrap_or("inactive")
                .to_string();
            let ctx = status_m
                .and_then(|m| m.get("ctx").and_then(Value::as_u64))
                .or_else(|| shared_m.and_then(|m| m.get("ctx").and_then(Value::as_u64)))
                .map(|v| v as u32);
            let max_tokens = status_m
                .and_then(|m| m.get("max_tokens").and_then(Value::as_u64))
                .or_else(|| shared_m.and_then(|m| m.get("max_tokens").and_then(Value::as_u64)))
                .map(|v| v as u32);
            let input = status_m
                .and_then(extract_input_modalities)
                .or_else(|| shared_m.and_then(extract_input_modalities))
                .unwrap_or_else(|| vec!["text".to_string()]);
            models.push(LocalAiModelInfo {
                recipe,
                name,
                vendor,
                unit,
                ctx,
                max_tokens,
                input,
            });
        } else {
            models.push(LocalAiModelInfo {
                recipe: recipe.clone(),
                name: recipe,
                vendor: String::new(),
                unit: "active".to_string(),
                ctx: None,
                max_tokens: None,
                input: vec!["text".to_string()],
            });
        }
    }

    Ok(ExportedHostShare {
        host,
        dns,
        key,
        models,
    })
}

/// Applies or revokes a child's Local AI grant inside the calling user's `$HOME`.
///
/// Writes Omarchy's `remotes/<host>.{json,key}` with `0600` permissions under the same
/// `remotes/.lock` used by `omarchy-local-ai`, runs `omarchy-local-ai network --write`
/// (which updates `~/.pi/agent/extensions/omarchy-local.ts`), and maintains Vesper's
/// dedicated `~/.omp/agent/extensions/vesper-local-ai.ts` for Oh My Pi.
pub fn apply_local_ai_grant(
    home: &Path,
    grant: Option<&LocalAiGrant>,
    omarchy_bin: Option<&Path>,
    has_pi: bool,
    has_omp: bool,
) -> Result<ApplyOutcome, String> {
    let marker_path = applied_marker_path(home);
    let previous = read_applied_marker(&marker_path);

    let Some(grant) = grant else {
        let mut removed_host = None;
        if let Some(prev) = previous {
            cleanup_managed_remote(home, &prev.host, omarchy_bin)?;
            removed_host = Some(prev.host);
        }
        let omp_removed = remove_omp_extension(home)?;
        let _ = fs::remove_file(&marker_path);
        return Ok(ApplyOutcome {
            action: if removed_host.is_some() || omp_removed {
                "revoked".to_string()
            } else {
                "unchanged".to_string()
            },
            host: removed_host,
            models: 0,
            pi_synced: false,
            omp_synced: false,
        });
    };

    if let Some(ref prev) = previous
        && prev.host != grant.host
    {
        cleanup_managed_remote(home, &prev.host, omarchy_bin)?;
    }

    let remotes_dir = omarchy_remotes_dir(home);
    ensure_dir_mode(&remotes_dir, 0o700)?;

    let key_path = remotes_dir.join(format!("{}.key", grant.host));
    let json_path = remotes_dir.join(format!("{}.json", grant.host));

    {
        let _lock = acquire_dir_lock(&remotes_dir.join(".lock"))?;
        write_atomic_mode(&key_path, format!("{}\n", grant.key).as_bytes(), 0o600)?;

        let mut remote_obj = serde_json::Map::new();
        remote_obj.insert("host".to_string(), json!(grant.host));
        remote_obj.insert("dns".to_string(), json!(grant.dns));
        remote_obj.insert("paired_ms".to_string(), json!(Utc::now().timestamp_millis()));
        remote_obj.insert("vesper_managed".to_string(), json!(true));
        if !grant.allowed_recipes.is_empty() {
            remote_obj.insert("models".to_string(), json!(grant.allowed_recipes));
        }
        let body = serde_json::to_string_pretty(&Value::Object(remote_obj))
            .map_err(|e| e.to_string())?
            + "\n";
        write_atomic_mode(&json_path, body.as_bytes(), 0o600)?;
    }

    let pi_agent_dir = home.join(".pi").join("agent");
    if has_pi && !pi_agent_dir.exists() {
        ensure_dir_mode(&pi_agent_dir, 0o700)?;
    }

    let mut pi_synced = false;
    if let Some(engine) = omarchy_bin {
        // Best-effort refresh: writes network.json and ~/.pi/agent/extensions/omarchy-local.ts.
        pi_synced = Command::new(engine)
            .args(["network", "--write"])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
    }

    let omp_root = home.join(".omp").join("agent");
    let omp_synced = if has_omp || omp_root.is_dir() {
        sync_omp_extension(home, grant, &key_path)?
    } else {
        remove_omp_extension(home)?;
        false
    };

    if let Some(parent) = marker_path.parent() {
        ensure_dir_mode(parent, 0o700)?;
    }
    let marker = AppliedMarker {
        host: grant.host.clone(),
        revision: grant.revision,
    };
    let marker_json = serde_json::to_string_pretty(&marker).map_err(|e| e.to_string())? + "\n";
    write_atomic_mode(&marker_path, marker_json.as_bytes(), 0o600)?;

    Ok(ApplyOutcome {
        action: "applied".to_string(),
        host: Some(grant.host.clone()),
        models: grant.models.len(),
        pi_synced,
        omp_synced,
    })
}

/// Renders the standalone Oh My Pi (`omp`) extension registering each authorized model
/// under `vesper-<host>-<recipe>` with a command-based `apiKey` (never embedding the raw key).
pub fn render_omp_extension(grant: &LocalAiGrant, key_path: &Path) -> String {
    let quoted_key = shlex_quote(&key_path.to_string_lossy());
    let api_key_cmd = format!("!cat -- {quoted_key}");
    let mut out = String::from(
        "// Generated by Vesper for household Omarchy Local AI sharing; managed automatically.\nexport default function (pi) {\n",
    );
    for m in &grant.models {
        let provider_id = omp_provider_id(&grant.host, &m.recipe);
        let provider_name = format!("{} ({})", m.name, grant.host);
        let base_url = format!("https://{}/local-ai/{}/v1", grant.dns, m.recipe);
        let input: Vec<&str> = if m.input.is_empty() {
            vec!["text"]
        } else {
            m.input.iter().map(String::as_str).collect()
        };
        let mut model_obj = serde_json::Map::new();
        model_obj.insert("id".to_string(), json!(m.recipe));
        model_obj.insert("name".to_string(), json!(m.name));
        if let Some(ctx) = m.ctx {
            model_obj.insert("contextWindow".to_string(), json!(ctx));
        }
        if let Some(max_tokens) = m.max_tokens {
            model_obj.insert("maxTokens".to_string(), json!(max_tokens));
        }
        model_obj.insert("input".to_string(), json!(input));

        let provider_obj = json!({
            "name": provider_name,
            "baseUrl": base_url,
            "api": "openai-completions",
            "apiKey": api_key_cmd,
            "models": [Value::Object(model_obj)],
        });
        let pid_json = serde_json::to_string(&provider_id).unwrap_or_default();
        let body_json = serde_json::to_string_pretty(&provider_obj).unwrap_or_default();
        out.push_str(&format!("  pi.registerProvider({pid_json}, {body_json});\n"));
    }
    out.push_str("}\n");
    out
}

pub fn omp_provider_id(host: &str, recipe: &str) -> String {
    format!("vesper-{host}-{recipe}")
}

/// Resolves the concrete harness (`Pi` or `Omp`) and builds the launch argv.
pub fn build_launch_command(
    grant: &LocalAiGrant,
    target: &str,
    requested_harness: LocalAiHarness,
    has_pi: bool,
    has_omp: bool,
    has_omarchy_agent: bool,
    has_omarchy_launch_tui: bool,
) -> Result<(String, Vec<String>), String> {
    let (host, recipe) = target
        .trim()
        .split_once('/')
        .ok_or_else(|| "target must be in '<host>/<recipe>' format".to_string())?;
    if host != grant.host {
        return Err(format!(
            "host '{host}' is not authorized (active household host is '{}')",
            grant.host
        ));
    }
    let model = grant
        .models
        .iter()
        .find(|m| m.recipe == recipe)
        .ok_or_else(|| format!("model '{recipe}' is not authorized for your account"))?;

    let effective_pref = match requested_harness {
        LocalAiHarness::Auto => grant.preferred_harness,
        other => other,
    };
    let chosen = match effective_pref {
        LocalAiHarness::Pi => {
            if !has_pi {
                return Err("pi is not installed (install via: omarchy-install-ai-cli pi)".to_string());
            }
            LocalAiHarness::Pi
        }
        LocalAiHarness::Omp => {
            if !has_omp {
                return Err("omp is not installed (install via: omarchy-install-ai-cli omp)".to_string());
            }
            LocalAiHarness::Omp
        }
        LocalAiHarness::Auto => {
            if has_pi {
                LocalAiHarness::Pi
            } else if has_omp {
                LocalAiHarness::Omp
            } else {
                return Err("neither pi nor omp is installed on this machine".to_string());
            }
        }
    };

    let (bin, inner_args) = match chosen {
        LocalAiHarness::Pi | LocalAiHarness::Auto => {
            if has_omarchy_agent {
                (
                    "omarchy-agent".to_string(),
                    vec![
                        "--local-model".to_string(),
                        format!("{}/{}", grant.host, recipe),
                    ],
                )
            } else {
                (
                    "pi".to_string(),
                    vec![
                        "--provider".to_string(),
                        format!("omarchy-local-{}", grant.host),
                        "--model".to_string(),
                        recipe.to_string(),
                    ],
                )
            }
        }
        LocalAiHarness::Omp => {
            let mut args = vec![
                "--model".to_string(),
                format!("{}/{}", omp_provider_id(&grant.host, recipe), recipe),
            ];
            if grant.omp_auto_approve {
                args.push("--auto-approve".to_string());
            }
            ("omp".to_string(), args)
        }
    };

    if has_omarchy_launch_tui && bin != "omarchy-agent" {
        let title = format!("{} · {}", model.name, grant.host);
        let mut argv = vec![
            format!("--title={title}"),
            bin,
        ];
        argv.extend(inner_args);
        Ok(("omarchy-launch-tui".to_string(), argv))
    } else {
        Ok((bin, inner_args))
    }
}

fn sync_omp_extension(home: &Path, grant: &LocalAiGrant, key_path: &Path) -> Result<bool, String> {
    if grant.models.is_empty() {
        remove_omp_extension(home)?;
        return Ok(false);
    }
    let ext_dir = home.join(".omp").join("agent").join("extensions");
    ensure_dir_mode(&ext_dir, 0o700)?;
    let ext_path = ext_dir.join(OMP_EXTENSION_FILENAME);
    let content = render_omp_extension(grant, key_path);
    write_atomic_mode(&ext_path, content.as_bytes(), 0o600)?;
    Ok(true)
}

fn remove_omp_extension(home: &Path) -> Result<bool, String> {
    let ext_path = home
        .join(".omp")
        .join("agent")
        .join("extensions")
        .join(OMP_EXTENSION_FILENAME);
    if ext_path.exists() {
        fs::remove_file(&ext_path)
            .map_err(|e| format!("failed to remove {}: {e}", ext_path.display()))?;
        return Ok(true);
    }
    Ok(false)
}

fn cleanup_managed_remote(
    home: &Path,
    host: &str,
    omarchy_bin: Option<&Path>,
) -> Result<(), String> {
    let remotes_dir = omarchy_remotes_dir(home);
    let json_path = remotes_dir.join(format!("{host}.json"));
    let key_path = remotes_dir.join(format!("{host}.key"));

    let is_managed = fs::read_to_string(&json_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| v.get("vesper_managed").and_then(Value::as_bool))
        .unwrap_or(false);

    if !is_managed {
        return Ok(());
    }

    if let Some(engine) = omarchy_bin {
        let _ = Command::new(engine).args(["forget", host]).status();
    }

    if remotes_dir.is_dir() {
        let _lock = acquire_dir_lock(&remotes_dir.join(".lock")).ok();
        let _ = fs::remove_file(&json_path);
        let _ = fs::remove_file(&key_path);
    }
    Ok(())
}

fn omarchy_remotes_dir(home: &Path) -> PathBuf {
    home.join(".config")
        .join("omarchy")
        .join("agent-local")
        .join("remotes")
}

fn applied_marker_path(home: &Path) -> PathBuf {
    home.join(".local")
        .join("state")
        .join("vesper")
        .join("local-ai-applied.json")
}

fn read_applied_marker(path: &Path) -> Option<AppliedMarker> {
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<AppliedMarker>(&raw).ok())
}

fn ensure_dir_mode(path: &Path, mode: u32) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|e| format!("failed to create {}: {e}", path.display()))?;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
    Ok(())
}

fn write_atomic_mode(path: &Path, data: &[u8], mode: u32) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("invalid path: {}", path.display()))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("vesper");
    let tmp = parent.join(format!(".{file_name}.{}.tmp", std::process::id()));
    fs::write(&tmp, data).map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))
        .map_err(|e| format!("failed to chmod {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("failed to rename {} -> {}: {e}", tmp.display(), path.display())
    })
}

struct FileLock {
    file: fs::File,
}

impl Drop for FileLock {
    fn drop(&mut self) {
        // SAFETY: `self.file` holds a valid open file descriptor.
        unsafe {
            libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

fn acquire_dir_lock(path: &Path) -> Result<FileLock, String> {
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path)
        .map_err(|e| format!("failed to open lock {}: {e}", path.display()))?;
    // SAFETY: `file` is a valid open file descriptor; `flock` blocks until LOCK_EX is acquired.
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
    if rc != 0 {
        return Err(format!(
            "failed to lock {}: {}",
            path.display(),
            std::io::Error::last_os_error()
        ));
    }
    Ok(FileLock { file })
}

fn shlex_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".to_string();
    }
    if s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-' | b'+'))
    {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_grant() -> LocalAiGrant {
        LocalAiGrant {
            host: "dad-spark".to_string(),
            dns: "dad-spark.tail1234.ts.net".to_string(),
            key: "super_secret_host_key_123456".to_string(),
            revision: 2,
            allowed_recipes: vec!["qwen3.8-27b-gufo".to_string()],
            models: vec![LocalAiModelInfo {
                recipe: "qwen3.8-27b-gufo".to_string(),
                name: "Qwen3.8 27B".to_string(),
                vendor: "qwen".to_string(),
                unit: "active".to_string(),
                ctx: Some(131072),
                max_tokens: Some(16384),
                input: vec!["text".to_string()],
            }],
            preferred_harness: LocalAiHarness::Auto,
            omp_auto_approve: false,
        }
    }

    #[test]
    fn parses_omarchy_export_enriches_from_shared_listing_and_filters_non_text_models() {
        let export = br#"{
            "schema": 1,
            "host": "dad-spark",
            "dns": "dad-spark.tail1234.ts.net",
            "key": "host_key_value_1234567890",
            "shared": ["muse-glimmer-1.5-30b-llamacpp", "flux-dev-image"]
        }"#;
        // Real `omarchy-local-ai status --json` omits `max_tokens` and `input`.
        let status = json!({
            "models": {
                "muse-glimmer-1.5-30b-llamacpp": {
                    "kind": "text",
                    "name": "Muse Glimmer 1.5 30B",
                    "vendor": "muse",
                    "unit": "active",
                    "ctx": 131072
                },
                "flux-dev-image": {
                    "kind": "image",
                    "name": "Flux Dev",
                    "vendor": "bfl",
                    "unit": "active"
                }
            }
        });
        // Real `~/.local/state/omarchy/agent-local/shared.json` (served as `/local-ai/models.json`)
        // carries `max_tokens` and multimodal `input`.
        let shared = json!({
            "schema": 1,
            "host": "dad-spark",
            "dns": "dad-spark.tail1234.ts.net",
            "models": [
                {
                    "recipe": "muse-glimmer-1.5-30b-llamacpp",
                    "kind": "text",
                    "name": "Muse Glimmer 1.5 30B",
                    "vendor": "muse",
                    "unit": "inactive",
                    "ctx": 131072,
                    "max_tokens": 65536,
                    "input": ["text", "image"]
                },
                {
                    "recipe": "flux-dev-image",
                    "kind": "image",
                    "name": "Flux Dev",
                    "vendor": "bfl",
                    "unit": "active"
                }
            ]
        });
        let parsed = parse_export_and_status(export, Some(&status), Some(&shared)).unwrap();
        assert_eq!(parsed.host, "dad-spark");
        assert_eq!(parsed.models.len(), 1);
        let m = &parsed.models[0];
        assert_eq!(m.recipe, "muse-glimmer-1.5-30b-llamacpp");
        assert_eq!(m.unit, "active", "live status unit should win over shared.json");
        assert_eq!(m.ctx, Some(131072));
        assert_eq!(m.max_tokens, Some(65536));
        assert_eq!(m.input, vec!["text".to_string(), "image".to_string()]);
    }

    #[test]
    fn offers_the_model_a_parent_already_chose() {
        let status = json!({
            "last": "used-last",
            "models": {
                "a-running": { "kind": "text", "unit": "active" },
                "b-shared": { "kind": "text", "unit": "inactive" },
                "downloading": { "kind": "text", "unit": "inactive", "install": { "phase": "download" } },
                "picture": { "kind": "image", "unit": "active" },
                "used-last": { "kind": "text", "unit": "inactive" }
            }
        });
        let pick = |status: &Value, shared: &[&str]| {
            let shared: Vec<String> = shared.iter().map(ToString::to_string).collect();
            choose_model(status, &shared).map(|m| (m.recipe, m.shared, m.running))
        };
        assert_eq!(pick(&status, &["b-shared", "picture"]), Some(("b-shared".into(), true, false)));
        assert_eq!(pick(&status, &[]), Some(("a-running".into(), false, true)));

        let mut idle = status.clone();
        idle["models"]["a-running"]["unit"] = json!("inactive");
        assert_eq!(pick(&idle, &["downloading"]), Some(("used-last".into(), false, false)));

        let unusable = json!({ "last": null, "models": { "downloading": status["models"]["downloading"], "picture": status["models"]["picture"] } });
        assert_eq!(pick(&unusable, &["downloading", "picture"]), None);
    }

    #[test]
    fn apply_writes_0600_remotes_creates_pi_dir_generates_omp_and_preserves_manual_hosts() {
        let home = tempfile::tempdir().unwrap();
        let remotes = omarchy_remotes_dir(home.path());
        fs::create_dir_all(&remotes).unwrap();
        // Pre-existing manual pairing must never be deleted by Vesper.
        fs::write(remotes.join("manual-box.json"), r#"{"host":"manual-box","dns":"manual-box.tail.ts.net"}"#).unwrap();
        fs::write(remotes.join("manual-box.key"), "manual_key_1234567890").unwrap();

        let grant = sample_grant();
        let out = apply_local_ai_grant(home.path(), Some(&grant), None, true, true).unwrap();
        assert_eq!(out.action, "applied");
        assert!(out.omp_synced);

        // Verify 0600 permissions and no SSH field.
        let key_path = remotes.join("dad-spark.key");
        let json_path = remotes.join("dad-spark.json");
        assert_eq!(fs::metadata(&key_path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(&json_path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read_to_string(&key_path).unwrap().trim(), grant.key);

        let remote_val: Value = serde_json::from_str(&fs::read_to_string(&json_path).unwrap()).unwrap();
        assert_eq!(remote_val["vesper_managed"], json!(true));
        assert!(remote_val.get("ssh").is_none());
        assert_eq!(remote_val["models"], json!(["qwen3.8-27b-gufo"]));

        // Verify ~/.pi/agent created so omarchy-local-ai writes omarchy-local.ts.
        assert!(home.path().join(".pi/agent").is_dir());

        // Verify omp extension references key file via !cat, never literal key.
        let omp_ext = fs::read_to_string(home.path().join(".omp/agent/extensions/vesper-local-ai.ts")).unwrap();
        assert!(omp_ext.contains("vesper-dad-spark-qwen3.8-27b-gufo"));
        assert!(omp_ext.contains("!cat -- "));
        assert!(!omp_ext.contains(&grant.key));

        // Revoking deletes Vesper-managed files and omp extension while preserving manual-box.
        let rev = apply_local_ai_grant(home.path(), None, None, true, true).unwrap();
        assert_eq!(rev.action, "revoked");
        assert!(!key_path.exists());
        assert!(!json_path.exists());
        assert!(!home.path().join(".omp/agent/extensions/vesper-local-ai.ts").exists());
        assert!(remotes.join("manual-box.json").exists());
        assert!(remotes.join("manual-box.key").exists());
    }

    #[test]
    fn launch_command_respects_harness_selection_and_omp_auto_approve_gate() {
        let mut grant = sample_grant();
        // Auto prefers pi when available via omarchy-agent.
        let (bin, args) = build_launch_command(
            &grant,
            "dad-spark/qwen3.8-27b-gufo",
            LocalAiHarness::Auto,
            true,
            true,
            true,
            true,
        )
        .unwrap();
        assert_eq!(bin, "omarchy-agent");
        assert_eq!(args, vec!["--local-model", "dad-spark/qwen3.8-27b-gufo"]);

        // Explicit omp defaults to NO --auto-approve.
        let (bin, args) = build_launch_command(
            &grant,
            "dad-spark/qwen3.8-27b-gufo",
            LocalAiHarness::Omp,
            true,
            true,
            true,
            true,
        )
        .unwrap();
        assert_eq!(bin, "omarchy-launch-tui");
        assert!(args.iter().any(|a| a == "omp"));
        assert!(!args.iter().any(|a| a == "--auto-approve"));

        // Opt-in omp_auto_approve adds --auto-approve.
        grant.omp_auto_approve = true;
        let (_, args2) = build_launch_command(
            &grant,
            "dad-spark/qwen3.8-27b-gufo",
            LocalAiHarness::Omp,
            false,
            true,
            false,
            false,
        )
        .unwrap();
        assert!(args2.iter().any(|a| a == "--auto-approve"));

        // Unauthorized recipe is rejected.
        assert!(build_launch_command(
            &grant,
            "dad-spark/other-model",
            LocalAiHarness::Pi,
            true,
            true,
            true,
            true
        )
        .is_err());
    }
}
