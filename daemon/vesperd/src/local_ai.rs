use std::collections::HashSet;
use std::path::Path;
use vesper_common::protocol::{
    ChildLocalAiPolicy, LocalAiGrant, LocalAiHostBundle, LocalAiHostPublic, LocalAiModelInfo,
    LocalAiSummary,
};

const MAX_MODELS: usize = 64;
const MAX_ALLOWED_RECIPES: usize = 64;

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

fn sanitize_label(raw: &str, fallback: &str, max_len: usize) -> String {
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
