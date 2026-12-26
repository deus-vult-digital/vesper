use chrono::Utc;
use std::collections::HashSet;
use std::net::Ipv4Addr;
use std::path::Path;
use vesper_common::http_client::curl_request_raw;
use vesper_common::protocol::{
    ChildLocalAiPolicy, LocalAiCheck, LocalAiCheckResult, LocalAiGrant, LocalAiHostBundle, LocalAiHostPublic, LocalAiModelInfo,
    LocalAiSummary,
};

use crate::state::DaemonState;

const MAX_MODELS: usize = 64;
const MAX_ALLOWED_RECIPES: usize = 64;
/// A request counts as use on the host for five minutes, so a working model is asked rarely.
const RECHECK_WORKING_SECS: i64 = 30 * 60;
const RECHECK_FAILING_SECS: i64 = 60;

/// Validates a short tailnet hostname (RFC 1123 single label, lowercase alphanumeric + hyphens).
pub fn validate_host(raw: &str) -> Result<String, String> {
    let s = raw.trim().to_ascii_lowercase();
    if !is_valid_dns_label(&s) {
        return Err(format!("invalid tailnet host name '{raw}'"));
    }
    Ok(s)
}

/// Validates a DNS name (at least two dot-separated RFC 1123 labels, no scheme/port/path/IP).
pub fn validate_dns(raw: &str) -> Result<String, String> {
    let s = raw.trim().trim_end_matches('.').to_ascii_lowercase();
    if s.is_empty() || s.len() > 253 {
        return Err("invalid DNS name length".to_string());
    }
    let labels: Vec<&str> = s.split('.').collect();
    if labels.len() < 2 || !labels.iter().all(|l| is_valid_dns_label(l)) {
        return Err(format!("invalid tailnet DNS name '{raw}'"));
    }
    if labels.iter().all(|l| l.bytes().all(|b| b.is_ascii_digit())) {
        return Err("DNS name cannot be a literal IP address".to_string());
    }
    Ok(s)
}

/// Validates an Omarchy recipe ID: lowercase alphanumeric components joined by single `.` or `-`.
pub fn validate_recipe_id(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 128 {
        return Err(format!("invalid recipe ID '{raw}'"));
    }
    let bytes = s.as_bytes();
    if !is_lower_alnum(bytes[0]) || !is_lower_alnum(bytes[bytes.len() - 1]) {
        return Err(format!("invalid recipe ID '{raw}'"));
    }
    let mut prev_sep = false;
    for &b in bytes {
        if is_lower_alnum(b) {
            prev_sep = false;
        } else if b == b'.' || b == b'-' {
            if prev_sep {
                return Err(format!("invalid recipe ID '{raw}'"));
            }
            prev_sep = true;
        } else {
            return Err(format!("invalid recipe ID '{raw}'"));
        }
    }
    Ok(s.to_string())
}

/// Validates an Omarchy Local AI host API key (`[A-Za-z0-9_-]{16,128}`).
pub fn validate_host_key(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if !(16..=128).contains(&s.len()) {
        return Err("host API key must be 16..=128 characters".to_string());
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err("host API key contains unsupported characters".to_string());
    }
    Ok(s.to_string())
}

/// Validates and sanitizes a list of shared text models reported by `omarchy-local-ai`.
pub fn sanitize_models(raw: &[LocalAiModelInfo]) -> Result<Vec<LocalAiModelInfo>, String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for m in raw.iter().take(MAX_MODELS) {
        let recipe = validate_recipe_id(&m.recipe)?;
        if !seen.insert(recipe.clone()) {
            continue;
        }
        let name = sanitize_label(&m.name, &recipe, 96);
        let vendor = sanitize_label(&m.vendor, "", 48);
        let unit = match m.unit.trim() {
            "active" | "activating" | "inactive" | "deactivating" | "failed" => {
                m.unit.trim().to_string()
            }
            _ => "inactive".to_string(),
        };
        let mut input: Vec<String> = m
            .input
            .iter()
            .filter_map(|i| match i.trim() {
                "text" => Some("text".to_string()),
                "image" => Some("image".to_string()),
                _ => None,
            })
            .collect();
        input.sort();
        input.dedup();
        if input.is_empty() {
            input.push("text".to_string());
        }
        out.push(LocalAiModelInfo {
            recipe,
            name,
            vendor,
            unit,
            ctx: m.ctx.filter(|&c| c > 0 && c <= 16_000_000),
            max_tokens: m.max_tokens.filter(|&t| t > 0 && t <= 1_000_000),
            input,
        });
    }
    Ok(out)
}

/// Validates and deduplicates a `ChildLocalAiPolicy` before persisting.
pub fn validate_child_policy(policy: &ChildLocalAiPolicy) -> Result<ChildLocalAiPolicy, String> {
    if policy.allowed_recipes.len() > MAX_ALLOWED_RECIPES {
        return Err(format!(
            "at most {MAX_ALLOWED_RECIPES} allowed recipes may be configured"
        ));
    }
    let mut seen = HashSet::new();
    let mut clean_recipes = Vec::with_capacity(policy.allowed_recipes.len());
    for r in &policy.allowed_recipes {
        let id = validate_recipe_id(r)?;
        if seen.insert(id.clone()) {
            clean_recipes.push(id);
        }
    }
    Ok(ChildLocalAiPolicy {
        enabled: policy.enabled,
        allowed_recipes: clean_recipes,
        preferred_harness: policy.preferred_harness,
        omp_auto_approve: policy.omp_auto_approve,
    })
}

/// Converts a stored host bundle into its secret-free public view.
pub fn to_public_host(bundle: &LocalAiHostBundle) -> LocalAiHostPublic {
    LocalAiHostPublic {
        host: bundle.host.clone(),
        dns: bundle.dns.clone(),
        revision: bundle.revision,
        models: bundle.models.clone(),
        updated_at: bundle.updated_at,
    }
}

/// Filters the host's shared models according to a child's allowlist (`empty` = all shared models).
pub fn filter_models_for_child(
    host: &LocalAiHostBundle,
    policy: &ChildLocalAiPolicy,
) -> Vec<LocalAiModelInfo> {
    if policy.allowed_recipes.is_empty() {
        return host.models.clone();
    }
    let allow: HashSet<&str> = policy.allowed_recipes.iter().map(String::as_str).collect();
    host.models
        .iter()
        .filter(|m| allow.contains(m.recipe.as_str()))
        .cloned()
        .collect()
}

/// Builds the secret-free `LocalAiSummary` attached to `ChildStatus`.
pub fn build_child_summary(
    host: Option<&LocalAiHostBundle>,
    policy: &ChildLocalAiPolicy,
) -> LocalAiSummary {
    if !policy.enabled {
        return LocalAiSummary {
            enabled: false,
            host: None,
            dns: None,
            revision: 0,
            preferred_harness: policy.preferred_harness,
            omp_auto_approve: policy.omp_auto_approve,
            models: Vec::new(),
        };
    }
    let Some(h) = host else {
        return LocalAiSummary {
            enabled: false,
            host: None,
            dns: None,
            revision: 0,
            preferred_harness: policy.preferred_harness,
            omp_auto_approve: policy.omp_auto_approve,
            models: Vec::new(),
        };
    };
    let models = filter_models_for_child(h, policy);
    LocalAiSummary {
        enabled: true,
        host: Some(h.host.clone()),
        dns: Some(h.dns.clone()),
        revision: h.revision,
        preferred_harness: policy.preferred_harness,
        omp_auto_approve: policy.omp_auto_approve,
        models,
    }
}

/// Builds the secret-bearing `LocalAiGrant` returned strictly to the calling child UID
/// over `/run/vesper/ctl.sock` (`Request::GetMyLocalAiGrant`).
pub fn build_child_grant(
    host: Option<&LocalAiHostBundle>,
    policy: &ChildLocalAiPolicy,
) -> Option<LocalAiGrant> {
    if !policy.enabled {
        return None;
    }
    let h = host?;
    let models = filter_models_for_child(h, policy);
    Some(LocalAiGrant {
        host: h.host.clone(),
        dns: h.dns.clone(),
        key: h.key.clone(),
        revision: h.revision,
        allowed_recipes: policy.allowed_recipes.clone(),
        models,
        preferred_harness: policy.preferred_harness,
        omp_auto_approve: policy.omp_auto_approve,
    })
}

/// On a Spoke with the shared key, asks the model for its model list when a check is due.
/// Returns `true` when the result changed.
pub async fn check_local_ai_if_due(state: &DaemonState) -> bool {
    let host = state.lock_store().get_local_ai_host().ok().flatten();
    let previous = state.local_ai_check.lock().unwrap_or_else(|e| e.into_inner()).clone();
    // Asking for a stopped model still tells a blocked laptop from an idle host.
    let next = match host.and_then(|h| {
        let m = h.models.iter().find(|m| m.unit == "active").or(h.models.first())?;
        Some((format!("https://{}/local-ai/{}/v1/models", h.dns, m.recipe), h.key, h.revision))
    }) {
        None => None,
        Some((url, key, revision)) => {
            if let Some((checked_revision, ref p)) = previous {
                let wait = if p.result == LocalAiCheckResult::Ok { RECHECK_WORKING_SECS } else { RECHECK_FAILING_SECS };
                if checked_revision == revision && (Utc::now() - p.checked_at).num_seconds() < wait {
                    return false;
                }
            }
            let tailscale_ip = local_tailscale_ip().await;
            let result = match ask_model(&url, &key).await {
                Err(()) if tailscale_ip.is_none() => LocalAiCheckResult::NoTailscale,
                Err(()) => LocalAiCheckResult::Unreachable,
                Ok(result) => result,
            };
            Some((revision, LocalAiCheck { result, tailscale_ip, checked_at: Utc::now() }))
        }
    };
    let changed = previous.map(|(_, p)| p.result) != next.as_ref().map(|(_, n)| n.result);
    *state.local_ai_check.lock().unwrap_or_else(|e| e.into_inner()) = next;
    changed
}

/// `Err` when the host can't be reached at all.
async fn ask_model(url: &str, key: &str) -> Result<LocalAiCheckResult, ()> {
    match curl_request_raw("GET", url, 8, &[], Some(key), None, None, None).await {
        Ok((200, ..)) => Ok(LocalAiCheckResult::Ok),
        Ok((401 | 403, ..)) => Ok(LocalAiCheckResult::Refused),
        Ok(_) => Ok(LocalAiCheckResult::ModelOff),
        Err(_) => Err(()),
    }
}

async fn local_tailscale_ip() -> Option<Ipv4Addr> {
    let out = tokio::process::Command::new("tailscale").args(["ip", "-4"]).output().await.ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

/// Checks whether the `omarchy-local-ai` engine is installed on this host.
pub fn omarchy_local_ai_installed() -> bool {
    for path in [
        "/usr/bin/omarchy-local-ai",
        "/usr/local/bin/omarchy-local-ai",
        "/usr/share/omarchy/bin/omarchy-models",
    ] {
        if Path::new(path).is_file() {
            return true;
        }
    }
    false
}

fn is_lower_alnum(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit()
}

fn is_valid_dns_label(s: &str) -> bool {
    if s.is_empty() || s.len() > 63 {
        return false;
    }
    let bytes = s.as_bytes();
    if !is_lower_alnum(bytes[0]) || !is_lower_alnum(bytes[bytes.len() - 1]) {
        return false;
    }
    bytes.iter().all(|&b| is_lower_alnum(b) || b == b'-')
}

pub fn sanitize_label(raw: &str, fallback: &str, max_len: usize) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let chosen = if cleaned.is_empty() {
        fallback.to_string()
    } else {
        cleaned
    };
    chosen.chars().take(max_len).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use vesper_common::protocol::LocalAiHarness;

    #[test]
    fn validates_host_dns_recipe_and_key_strictly() {
        assert_eq!(validate_host("Dad-Spark").unwrap(), "dad-spark");
        assert!(validate_host("-bad").is_err());
        assert!(validate_host("bad/host").is_err());
        assert!(validate_host("").is_err());

        assert_eq!(
            validate_dns("Dad-Spark.Tail1234.ts.net.").unwrap(),
            "dad-spark.tail1234.ts.net"
        );
        assert!(validate_dns("localhost").is_err());
        assert!(validate_dns("192.168.1.10").is_err());
        assert!(validate_dns("dad-spark.ts.net:8443").is_err());
        assert!(validate_dns("https://dad-spark.ts.net").is_err());

        assert_eq!(
            validate_recipe_id("qwen3.8-27b-gufo").unwrap(),
            "qwen3.8-27b-gufo"
        );
        assert!(validate_recipe_id("Qwen3.8").is_err());
        assert!(validate_recipe_id("bad..recipe").is_err());
        assert!(validate_recipe_id("../escape").is_err());
        assert!(validate_recipe_id("a/b").is_err());

        assert_eq!(
            validate_host_key("abcDEF_1234567890-xyz").unwrap(),
            "abcDEF_1234567890-xyz"
        );
        assert!(validate_host_key("short").is_err());
        assert!(validate_host_key("has space 1234567890").is_err());
        assert!(validate_host_key("bad;shell_1234567890").is_err());
    }

    #[tokio::test]
    async fn tells_a_blocked_laptop_from_a_stopped_model_and_a_wrong_key() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for (status, expected) in [
            ("200 OK", LocalAiCheckResult::Ok),
            ("401 Unauthorized", LocalAiCheckResult::Refused),
            ("502 Bad Gateway", LocalAiCheckResult::ModelOff),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/v1/models", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0; 4096];
                let n = sock.read(&mut buf).await.unwrap();
                sock.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}").as_bytes()).await.unwrap();
                String::from_utf8_lossy(&buf[..n]).into_owned()
            });
            assert_eq!(ask_model(&url, "host_key_1234567890").await, Ok(expected), "{status}");
            assert!(server.await.unwrap().contains("Authorization: Bearer host_key_1234567890"));
        }
        let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap();
        assert_eq!(ask_model(&format!("http://{closed}/v1/models"), "host_key_1234567890").await, Err(()));
    }

    #[test]
    fn filters_models_and_omits_key_from_summary() {
        let host = LocalAiHostBundle {
            host: "dad-spark".to_string(),
            dns: "dad-spark.tail1234.ts.net".to_string(),
            key: "secret_key_value_1234567890".to_string(),
            revision: 3,
            models: vec![
                LocalAiModelInfo {
                    recipe: "qwen3.8-27b-gufo".to_string(),
                    name: "Qwen3.8 27B".to_string(),
                    vendor: "qwen".to_string(),
                    unit: "active".to_string(),
                    ctx: Some(131072),
                    max_tokens: Some(16384),
                    input: vec!["text".to_string()],
                },
                LocalAiModelInfo {
                    recipe: "inkling-2-mini".to_string(),
                    name: "Inkling 2 Mini".to_string(),
                    vendor: "thinking-machines".to_string(),
                    unit: "inactive".to_string(),
                    ctx: Some(262144),
                    max_tokens: Some(16384),
                    input: vec!["text".to_string(), "image".to_string()],
                },
            ],
            updated_at: Utc::now(),
        };

        let disabled = ChildLocalAiPolicy::default();
        assert!(!build_child_summary(Some(&host), &disabled).enabled);
        assert!(build_child_grant(Some(&host), &disabled).is_none());

        let restricted = ChildLocalAiPolicy {
            enabled: true,
            allowed_recipes: vec!["qwen3.8-27b-gufo".to_string()],
            preferred_harness: LocalAiHarness::Omp,
            omp_auto_approve: false,
        };
        let summary = build_child_summary(Some(&host), &restricted);
        assert!(summary.enabled);
        assert_eq!(summary.models.len(), 1);
        assert_eq!(summary.models[0].recipe, "qwen3.8-27b-gufo");
        assert!(!serde_json::to_string(&summary).unwrap().contains(&host.key));

        let grant = build_child_grant(Some(&host), &restricted).unwrap();
        assert_eq!(grant.key, host.key);
        assert_eq!(grant.models.len(), 1);
        assert_eq!(grant.allowed_recipes, vec!["qwen3.8-27b-gufo".to_string()]);
    }
}
