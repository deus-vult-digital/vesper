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
use vesper_common::protocol::{SignInPoll, SignInProof, SignInStart, SignInStarted};

const HUB_PORT: u16 = 8480;

/// The Hub to sign in to, asking only when there are several.
pub async fn find_hub() -> Result<String, String> {
    eprintln!("Looking for your Vesper Hub...");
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
    match hubs.as_slice() {
        [] => Err("no Vesper Hub found on this network or on Tailscale. Turn on Home Wi-Fi in the Hub's console, or run: vesperctl login <hub address>".to_string()),
        [(url, name)] => {
            eprintln!("Found {name} at {url}");
            Ok(url.clone())
        }
        _ => {
            for (i, (url, name)) in hubs.iter().enumerate() {
                eprintln!("  {}. {name}  {url}", i + 1);
            }
            if !std::io::stdin().is_terminal() {
                return Err("found several Hubs. Run: vesperctl login <hub address>".to_string());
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

/// Returns this computer's own Guardian token. `hub_key` is `None` over Tailscale.
pub async fn ask(hub_url: &str, hub_key: Option<&str>) -> Result<String, String> {
    let hub = Hub { base: hub_address(hub_url, hub_key), key: hub_key };
    let username = std::env::var("USER").unwrap_or_default();
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    let computer: String = format!("{} ({username})", host.trim()).chars().filter(|c| !c.is_control()).take(64).collect();
    let nonce = generate_random_hex(16);

    let start = SignInStart { commitment: sign_in_commitment(&nonce), computer: computer.clone(), username };
    let SignInStarted { request_id, hub_nonce } = hub.post("start", &start).await?;
    let proof = SignInProof { request_id, nonce };
    hub.post::<Value>("confirm", &proof).await?;

    let code = sign_in_code(hub_key.unwrap_or_default(), &proof.nonce, &hub_nonce, &computer);
    eprintln!("\nOpen Vesper where you are already signed in, such as on your phone.\nIt asks about {computer}. Allow it only if it shows this code:\n\n    {} {}\n", &code[..3], &code[3..]);
    eprintln!("Waiting...");
    let mut failures = 0;
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        match hub.post::<SignInPoll>("poll", &proof).await {
            Ok(SignInPoll::Approved { token }) => return Ok(token),
            Ok(SignInPoll::Refused) => return Err("a parent refused this sign-in".to_string()),
            Ok(_) => failures = 0,
            // A short Wi-Fi drop must not lose the sign-in.
            Err(e) if failures == 4 || !e.starts_with("curl:") => return Err(e),
            Err(_) => failures += 1,
        }
    }
}

struct Hub<'a> {
    base: String,
    key: Option<&'a str>,
}

impl Hub<'_> {
    async fn post<R: DeserializeOwned>(&self, step: &str, body: &impl Serialize) -> Result<R, String> {
        let body = serde_json::to_vec(body).map_err(|e| e.to_string())?;
        let headers = [("Content-Type", "application/json".to_string())];
        let url = format!("{}/api/sign-in/{step}", self.base);
        let (status, reply, _) = curl_request_raw("POST", &url, 10, &headers, None, None, self.key, Some(&body)).await?;
        if status == 200 {
            return serde_json::from_slice(&reply).map_err(|e| format!("unexpected reply from the Hub: {e}"));
        }
        let reply: Value = serde_json::from_slice(&reply).unwrap_or_default();
        Err(reply["error"].as_str().map_or_else(|| format!("the Hub answered with HTTP {status}"), ToOwned::to_owned))
    }
}
