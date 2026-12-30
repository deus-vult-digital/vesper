use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};

static NEXT_TMP_ID: AtomicU64 = AtomicU64::new(1);

/// Temp `curl -K` config file with `0600` permissions that removes itself on drop,
/// keeping Bearer tokens and session cookies out of argv / `/proc/<pid>/cmdline`.
pub struct CurlSecretFile {
    path: PathBuf,
}

impl CurlSecretFile {
    fn create(content: &str) -> Result<Self, String> {
        let path = std::env::temp_dir().join(format!("vesper-http-{}-{}.tmp", std::process::id(), NEXT_TMP_ID.fetch_add(1, Ordering::Relaxed)));
        let mut options = fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&path).map_err(|e| e.to_string())?;
        let created = Self { path };
        file.write_all(content.as_bytes()).map_err(|e| e.to_string())?;
        Ok(created)
    }

    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl Drop for CurlSecretFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn escape_curl_cfg_val(s: &str) -> Result<String, String> {
    if s.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
        return Err("HTTP header secret contains invalid control characters".to_string());
    }
    Ok(s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn build_secret_cfg(
    bearer_token: Option<&str>,
    cookie: Option<&str>,
) -> Result<Option<CurlSecretFile>, String> {
    let mut lines = Vec::new();
    if let Some(tok) = bearer_token.map(str::trim).filter(|t| !t.is_empty()) {
        lines.push(format!(
            "header = \"Authorization: Bearer {}\"",
            escape_curl_cfg_val(tok)?
        ));
    }
    if let Some(c) = cookie.map(str::trim).filter(|c| !c.is_empty()) {
        lines.push(format!("header = \"Cookie: {}\"", escape_curl_cfg_val(c)?));
    }
    if lines.is_empty() {
        Ok(None)
    } else {
        CurlSecretFile::create(&(lines.join("\n") + "\n")).map(Some)
    }
}

/// With `pin`, the server must hold exactly that key (`sha256//<base64>`), whatever its certificate says.
fn pin_server_key(cmd: &mut Command, pin: Option<&str>) {
    if let Some(pin) = pin {
        cmd.args(["--proto", "=https", "--insecure", "--pinnedpubkey", pin]);
    }
}

/// Runs `curl` with a request on top of the options `cmd` has, and waits for it.
#[allow(clippy::too_many_arguments)]
async fn run_curl(
    mut cmd: Command,
    method: &str,
    url: &str,
    timeout_secs: u64,
    headers: &[(&str, String)],
    bearer_token: Option<&str>,
    cookie: Option<&str>,
    pin: Option<&str>,
    body: Option<&[u8]>,
) -> Result<Output, String> {
    cmd.args(["--max-time", &timeout_secs.to_string(), "-X", method]);
    pin_server_key(&mut cmd, pin);
    for (k, v) in headers {
        cmd.args(["-H", &format!("{k}: {v}")]);
    }

    let secret_cfg = build_secret_cfg(bearer_token, cookie)?;
    if let Some(ref cfg) = secret_cfg {
        cmd.arg("-K").arg(cfg.path());
    }

    if body.is_some() {
        cmd.args(["--data-binary", "@-"]);
    }
    cmd.arg("--").arg(url);
    cmd.stdin(if body.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    // A caller that stops waiting ends the request too.
    let mut child = cmd
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("failed to launch curl: {e}"))?;
    if let (Some(bytes), Some(mut stdin)) = (body, child.stdin.take()) {
        let _ = stdin.write_all(bytes).await;
    }
    child
        .wait_with_output()
        .await
        .map_err(|e| format!("curl wait failed: {e}"))
}

/// Runs an outbound HTTP request via `curl`, keeping secrets out of argv/`ps` via a 0600 `-K` file.
pub async fn curl_request(
    method: &str,
    url: &str,
    timeout_secs: u64,
    headers: &[(&str, String)],
    bearer_token: Option<&str>,
    body: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    curl_request_ext(method, url, timeout_secs, headers, bearer_token, None, None, body).await
}

#[allow(clippy::too_many_arguments)]
pub async fn curl_request_ext(
    method: &str,
    url: &str,
    timeout_secs: u64,
    headers: &[(&str, String)],
    bearer_token: Option<&str>,
    cookie: Option<&str>,
    pin: Option<&str>,
    body: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new("curl");
    cmd.arg("-fsS");
    let out = run_curl(cmd, method, url, timeout_secs, headers, bearer_token, cookie, pin, body).await?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Runs an HTTP request returning `(http_status, body_bytes, response_headers_raw)` without `-f`,
/// so callers can inspect structured JSON errors (`401`/`403`/`400`) and `Set-Cookie` headers.
/// `pin` works as in `curl_request_ext`.
#[allow(clippy::too_many_arguments)]
pub async fn curl_request_raw(
    method: &str,
    url: &str,
    timeout_secs: u64,
    headers: &[(&str, String)],
    bearer_token: Option<&str>,
    cookie: Option<&str>,
    pin: Option<&str>,
    body: Option<&[u8]>,
) -> Result<(u16, Vec<u8>, String), String> {
    let hdr_file = CurlSecretFile::create("")?;
    let mut cmd = Command::new("curl");
    cmd.args(["-sS", "-D"]).arg(hdr_file.path());
    let out = run_curl(cmd, method, url, timeout_secs, headers, bearer_token, cookie, pin, body).await?;
    let raw_hdrs = fs::read_to_string(hdr_file.path()).unwrap_or_default();

    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }

    let status = raw_hdrs
        .lines()
        .rev()
        .find(|l| l.starts_with("HTTP/"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);

    Ok((status, out.stdout, raw_hdrs))
}

/// POSTs to a secret address and returns the HTTP status. The address and headers stay out of argv.
pub async fn curl_post_private(url: &str, timeout_secs: u64, headers: &[(&str, &str)], body: &[u8]) -> Result<u16, String> {
    let mut lines = vec![format!("url = \"{}\"", escape_curl_cfg_val(url)?)];
    for (k, v) in headers {
        lines.push(format!("header = \"{k}: {}\"", escape_curl_cfg_val(v)?));
    }
    let cfg = CurlSecretFile::create(&(lines.join("\n") + "\n"))?;
    let mut child = Command::new("curl")
        .args(["-sS", "--globoff", "--proto", "=https", "--max-time", &timeout_secs.to_string(), "-o", "/dev/null", "-w", "%{http_code}", "--data-binary", "@-", "-K"])
        .arg(cfg.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to launch curl: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(body).await;
    }
    let out = child.wait_with_output().await.map_err(|e| format!("curl wait failed: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    String::from_utf8_lossy(&out.stdout).trim().parse().map_err(|_| "no HTTP status".to_string())
}

/// Spawns a long-lived `curl -fsSN --no-buffer` child streaming an SSE endpoint (`GET /api/events`).
/// Returns both the `Child` and the secret `-K` guard (which must be kept alive until the child finishes
/// reading its config, or for the lifetime of the stream).
pub fn spawn_sse_stream(
    url: &str,
    bearer_token: Option<&str>,
    pin: Option<&str>,
) -> Result<(Child, Option<CurlSecretFile>), String> {
    let secret_cfg = build_secret_cfg(bearer_token, None)?;
    let mut cmd = Command::new("curl");
    cmd.args([
        "-fsSN",
        "--no-buffer",
        "-H",
        "Accept: text/event-stream",
    ]);
    pin_server_key(&mut cmd, pin);
    if let Some(ref cfg) = secret_cfg {
        cmd.arg("-K").arg(cfg.path());
    }
    cmd.arg("--").arg(url);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = cmd
        .spawn()
        .map_err(|e| format!("failed to launch curl for SSE stream: {e}"))?;
    Ok((child, secret_cfg))
}

pub async fn http_get_json<T: DeserializeOwned>(url: &str, timeout_secs: u64) -> Result<T, String> {
    let bytes = curl_request("GET", url, timeout_secs, &[], None, None).await?;
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

pub async fn http_post_json<B: Serialize, R: DeserializeOwned>(
    url: &str,
    timeout_secs: u64,
    bearer_token: Option<&str>,
    pin: Option<&str>,
    body: &B,
) -> Result<R, String> {
    let payload = serde_json::to_vec(body).map_err(|e| e.to_string())?;
    let hdrs = [("Content-Type", "application/json".to_string())];
    let bytes = curl_request_ext("POST", url, timeout_secs, &hdrs, bearer_token, None, pin, Some(&payload)).await?;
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
