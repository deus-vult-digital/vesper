//! `vesperctl login` without a token: finds the Hub, shows a code, and waits for a parent to allow it there.

use crate::hub_address;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::io::{BufRead, IsTerminal, Write};
use std::time::Duration;
use vesper_common::crypto::{generate_random_hex, sign_in_code, sign_in_commitment};
use vesper_common::discovery::{discover_lan_hubs_tcp, discover_lan_hubs_udp, discover_tailscale_hubs};
use vesper_common::http_client::{curl_request_raw, http_get_json};
use vesper_common::protocol::{SignInProof, SignInStart, SignInStarted};

const HUB_PORT: u16 = 8480;

/// Every Hub that answers, as `(url, name)`. Finding none doesn't prove there is none.
pub async fn search() -> Vec<(String, String)> {
    let lan = async {
        let quick = discover_lan_hubs_udp().await;
        if quick.is_empty() { discover_lan_hubs_tcp(HUB_PORT).await } else { quick }
    };
    let (mut hubs, lan) = tokio::join!(discover_tailscale_hubs(), lan);
    // The same Hub over Tailscale comes first, because its console is encrypted in a browser too.
    for hub in lan {
        if !hubs.iter().any(|(_, name)| *name == hub.1) {
            hubs.push(hub);
        }
    }
    hubs
}

/// The Hub to sign in to, asking only when there are several.
pub async fn find_hub() -> Result<String, String> {
    eprintln!("Looking for your Vesper Hub...");
    let hubs = search().await;
    match hubs.as_slice() {
        [] => Err("no Vesper Hub found on this network or on Tailscale. Turn on Home Wi-Fi in the Hub's console".to_string()),
        [(url, name)] => {
            eprintln!("Found {name} at {url}");
            Ok(url.clone())
        }
        _ => {
            for (i, (url, name)) in hubs.iter().enumerate() {
                eprintln!("  {}. {name}  {url}", i + 1);
            }
            if !std::io::stdin().is_terminal() {
                return Err("found several Hubs".to_string());
            }
            eprint!("Which Hub? ");
            let _ = std::io::stderr().flush();
            let mut line = String::new();
            std::io::stdin().lock().read_line(&mut line).map_err(|e| e.to_string())?;
            let choice = line.trim().parse::<usize>().ok().and_then(|n| hubs.get(n.checked_sub(1)?));
            choice.map(|(url, _)| url.clone()).ok_or_else(|| "no such Hub in the list".to_string())
        }
    }
}

/// The Hub's own key. `None` from Hubs before v0.18.6, which can't be asked to sign in either.
pub async fn offered_key(hub_url: &str) -> Option<String> {
    let info: Value = http_get_json(&format!("{hub_url}/api/pair/hub"), 5).await.ok()?;
    info["hub_pin"].as_str().map(ToOwned::to_owned)
}

/// What the code covers for this address: the Hub's key, or over Tailscale HTTPS the name in its
/// certificate. `None` for a plain address without a key, where nothing shows who answers.
pub fn code_key(hub_url: &str, hub_key: Option<&str>) -> Option<String> {
    if let Some(key) = hub_key {
        return Some(key.to_string());
    }
    let host = hub_url.strip_prefix("https://")?.split(['/', ':']).next().filter(|h| !h.is_empty())?;
    Some(vesper_common::crypto::tailscale_sign_in_key(host))
}

/// Returns this computer's own Guardian token. `hub_key` is `None` over Tailscale.
pub async fn ask(hub_url: &str, hub_key: Option<&str>) -> Result<String, String> {
    let username = std::env::var("USER").unwrap_or_default();
    let computer = format!("{} ({username})", host_name());
    let key = checked_code_key(hub_url, hub_key)?;
    let hub = Hub { base: hub_address(hub_url, hub_key), key: hub_key, api: "sign-in" };
    let proof = hub.show_code(&key, &computer, "Allow it").await?;
    let reply = hub.wait_for_parent(&proof, "a parent refused this sign-in").await?;
    reply["token"].as_str().map(ToOwned::to_owned).ok_or_else(|| "unexpected reply from the Hub".to_string())
}

/// Asks the old Hub to move to this computer. Returns the number that proves a parent allowed it.
pub async fn ask_to_move(hub_url: &str, hub_key: Option<&str>) -> Result<SignInProof, String> {
    // The prefix keeps this code from passing for a sign-in's. See `hub_move::code_key` in vesperd.
    let key = format!("move {}", checked_code_key(hub_url, hub_key)?);
    let hub = Hub { base: hub_address(hub_url, hub_key), key: hub_key, api: "move" };
    let proof = hub.show_code(&key, &host_name(), "Click Move").await?;
    hub.wait_for_parent(&proof, "a parent refused the move").await?;
    Ok(proof)
}

fn host_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_string()
}

fn checked_code_key(hub_url: &str, hub_key: Option<&str>) -> Result<String, String> {
    code_key(hub_url, hub_key).ok_or_else(|| "this address can't be checked, so it may not be your Hub. Use its Tailscale address, or update the Hub".to_string())
}

struct Hub<'a> {
    base: String,
    key: Option<&'a str>,
    api: &'static str,
}

impl Hub<'_> {
    async fn show_code(&self, key: &str, computer: &str, action: &str) -> Result<SignInProof, String> {
        let computer: String = computer.chars().filter(|c| !c.is_control()).take(64).collect();
        let nonce = generate_random_hex(16);
        let start = SignInStart { commitment: sign_in_commitment(&nonce), computer: computer.clone(), username: std::env::var("USER").unwrap_or_default() };
        let SignInStarted { request_id, hub_nonce } = self.post("start", &start).await?;
        let proof = SignInProof { request_id, nonce };
        self.post::<Value>("confirm", &proof).await?;
        let code = sign_in_code(key, &proof.nonce, &hub_nonce, &computer);
        eprintln!("\nOpen Vesper where you are already signed in, such as on your phone.\nIt asks about {computer}. {action} only if it shows this code:\n\n    {} {}\n", &code[..3], &code[3..]);
        eprintln!("Waiting...");
        Ok(proof)
    }

    async fn wait_for_parent(&self, proof: &SignInProof, refused: &str) -> Result<Value, String> {
        let mut failures = 0;
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            match self.post::<Value>("poll", proof).await {
                Ok(reply) => match reply["status"].as_str() {
                    Some("approved" | "allowed") => return Ok(reply),
                    Some("refused") => return Err(refused.to_string()),
                    _ => failures = 0,
                },
                // A short Wi-Fi drop must not lose the request.
                Err(e) if failures == 4 || !e.starts_with("curl:") => return Err(e),
                Err(_) => failures += 1,
            }
        }
    }

    async fn post<R: DeserializeOwned>(&self, step: &str, body: &impl Serialize) -> Result<R, String> {
        let body = serde_json::to_vec(body).map_err(|e| e.to_string())?;
        let headers = [("Content-Type", "application/json".to_string())];
        let url = format!("{}/api/{}/{step}", self.base, self.api);
        let (status, reply, _) = curl_request_raw("POST", &url, 10, &headers, None, None, self.key, Some(&body)).await?;
        if status == 200 {
            return serde_json::from_slice(&reply).map_err(|e| format!("unexpected reply from the Hub: {e}"));
        }
        let reply: Value = serde_json::from_slice(&reply).unwrap_or_default();
        Err(reply["error"].as_str().map_or_else(|| format!("the Hub answered with HTTP {status}"), ToOwned::to_owned))
    }
}

#[cfg(test)]
mod tests {
    use super::code_key;
    use vesper_common::crypto::{sign_in_code, tailscale_sign_in_key};

    #[test]
    fn a_relay_under_another_tailscale_name_shows_a_different_code() {
        // The Hub names itself as `tailscale status` reports it, with the trailing dot.
        let hub = tailscale_sign_in_key("hub.tail1234.ts.net.");
        let code = |key: &str| sign_in_code(key, "nonce", "hub-nonce", "robin-desktop (robin)");
        let at = |url: &str| code_key(url, None).map(|key| code(&key));
        assert_eq!(at("https://Hub.tail1234.ts.net:8443"), Some(code(&hub)), "the Hub's own address matches");
        assert_ne!(at("https://kids-laptop.tail1234.ts.net:8443"), Some(code(&hub)), "a relay at another name doesn't");
        assert_eq!(at("http://192.168.1.20:8480"), None, "a plain address without a key gets no code at all");
        assert_eq!(code_key("http://192.168.1.20:8480", Some("sha256//key")).as_deref(), Some("sha256//key"));
    }
}
