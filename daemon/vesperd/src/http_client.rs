use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fs;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

static NEXT_TMP_ID: AtomicU64 = AtomicU64::new(1);

/// Runs an outbound HTTP request via `curl`, keeping secrets out of argv/`ps` via a 0600 `-K` file.
pub async fn curl_request(
    method: &str,
    url: &str,
    timeout_secs: u64,
    headers: &[(&str, String)],
    bearer_token: Option<&str>,
    body: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new("curl");
    cmd.args(["-fsS", "--max-time", &timeout_secs.to_string(), "-X", method]);
    for (k, v) in headers {
        cmd.args(["-H", &format!("{k}: {v}")]);
    }

    let token_tmp = if let Some(tok) = bearer_token {
        let tmp = std::env::temp_dir().join(format!(
            "vesper-http-{}-{}.cfg",
            std::process::id(),
            NEXT_TMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&tmp, format!("header = \"Authorization: Bearer {tok}\"\n"))
            .map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        }
        cmd.arg("-K").arg(&tmp);
        Some(tmp)
    } else {
        None
    };

    if body.is_some() {
        cmd.args(["--data-binary", "@-"]);
    }
    cmd.arg("--").arg(url);
    cmd.stdin(if body.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| format!("failed to launch curl: {e}"))?;
    if let (Some(bytes), Some(mut stdin)) = (body, child.stdin.take()) {
        let _ = stdin.write_all(bytes).await;
    }
    let out = child
        .wait_with_output()
        .await
        .map_err(|e| format!("curl wait failed: {e}"))?;

    if let Some(tmp) = token_tmp {
        let _ = fs::remove_file(tmp);
    }

    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub async fn http_get_json<T: DeserializeOwned>(url: &str, timeout_secs: u64) -> Result<T, String> {
    let bytes = curl_request("GET", url, timeout_secs, &[], None, None).await?;
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

pub async fn http_post_json<B: Serialize, R: DeserializeOwned>(
    url: &str,
    timeout_secs: u64,
    bearer_token: Option<&str>,
    body: &B,
) -> Result<R, String> {
    let payload = serde_json::to_vec(body).map_err(|e| e.to_string())?;
    let hdrs = [("Content-Type", "application/json".to_string())];
    let bytes = curl_request("POST", url, timeout_secs, &hdrs, bearer_token, Some(&payload)).await?;
    serde_json::from_slice(&bytes).map_err(|e| format!("invalid response JSON: {e}"))
}

pub async fn http_post_json_unit<B: Serialize>(
    url: &str,
    timeout_secs: u64,
    body: &B,
) -> Result<(), String> {
    let payload = serde_json::to_vec(body).map_err(|e| e.to_string())?;
    let hdrs = [("Content-Type", "application/json".to_string())];
    let _ = curl_request("POST", url, timeout_secs, &hdrs, None, Some(&payload)).await?;
    Ok(())
}

pub async fn http_post_text(
    url: &str,
    timeout_secs: u64,
    headers: &[(&str, String)],
    body: &str,
) -> Result<(), String> {
    let _ = curl_request("POST", url, timeout_secs, headers, None, Some(body.as_bytes())).await?;
    Ok(())
}
