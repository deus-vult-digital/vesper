//! `vesperctl setup hub`: asks a new Hub's only question, the Parent PIN, then prints the address to open.
//! Runs in the terminal that installs the Hub, so no setup link or code exists that someone else could use.

use crate::{read_secret_from_stdin, send_request_local};
use std::io::IsTerminal;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::Command;
use vesper_common::protocol::{Request, Response, ResponseData, SetupStatus};

/// Private home networks. A firewall rule never opens the Hub to any other address.
const HOME_NETWORKS: [&str; 3] = ["192.168.0.0/16", "10.0.0.0/8", "172.16.0.0/12"];

pub async fn run(socket: &Path, owner: Option<String>, tailscale_only: bool, https_port: u16) -> Result<(), String> {
    if !std::fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0) {
        return Err("run this as an administrator: sudo vesperctl setup hub".to_string());
    }
    let mut status = send(socket, Request::GetSetupStatus).await?;
    if let Some(o) = &status.owner {
        return Err(format!("this Hub already belongs to {}, so nothing was changed. To change how it opens, use Setup → Access & Security in the console, or run: vesperctl setup lan --enable", o.display_name));
    }

    // Check everything a parent may have to fix before the Hub gets an owner, so they can run this again.
    let login = owner.or_else(|| status.tailscale.login_name.clone()).filter(|l| l.contains('@'));
    let by_tailscale = status.tailscale.running && login.is_some();
    if status.tailscale.running && login.is_none() {
        eprintln!("Nobody is signed in to Tailscale on this computer by name, so Vesper can't tell who the parent is. To use Tailscale, add: --owner <your Tailscale login>");
    }
    if tailscale_only && !by_tailscale {
        return Err("Tailscale is not ready on this computer. Connect it, then run: sudo vesperctl setup hub --tailscale".to_string());
    }
    if !by_tailscale && status.web_access.lan_urls.is_empty() {
        return Err("this computer has no home network address. Connect it, then run: sudo vesperctl setup hub".to_string());
    }
    // An unattended install asks for Tailscale by name and has nobody to type a PIN, which Tailscale doesn't need.
    let unattended = tailscale_only && !std::io::stdin().is_terminal();
    let has_pin = status.pin_configured || choose_pin(socket).await?;
    if !has_pin && !unattended {
        println!("\nNothing is set up yet. Import the old Hub with: vesperctl hub import <file>\nOr start fresh with: sudo vesperctl setup hub");
        return Ok(());
    }

    // Tailscale Serve lets everyone on the tailnet in until Vesper knows the parent's login, so save that first.
    let admin = std::env::var("SUDO_USER").ok().filter(|u| u != "root");
    let display_name = Some(admin.map_or_else(|| "Parent".to_string(), |u| capitalize(&u)));
    send(socket, Request::ClaimOwner { display_name, tailscale_login: login.clone(), pin: None, enable_tailscale: false, https_port, current_pin: None }).await?;

    if let Some(login) = login.filter(|_| by_tailscale) {
        let served = serve(&status.tailscale.web_socket, https_port);
        status = send(socket, Request::GetSetupStatus).await?;
        if let (Ok(()), Some(url)) = (&served, &status.tailscale.serve_url) {
            println!("\nYour Vesper Hub is ready. On a phone or computer signed in to Tailscale as {login}, open:\n\n  {url}\n\nThat Tailscale account opens the parent console, so don't sign a child's device in with it.");
            if !has_pin {
                println!("No Parent PIN is set, so you can't give extra time on a child's screen yet. To set one, run: vesperctl pin set");
            }
            return Ok(());
        }
        let problem = format!("Tailscale can't open the console yet{}. To try again later, run: vesperctl setup tailscale", served.err().map_or_else(String::new, |e| format!(": {e}")));
        if tailscale_only {
            return Err(problem);
        }
        eprintln!("{problem}");
    }

    status = send(socket, Request::SetLanWeb { enabled: true, port: None }).await?;
    if status.web_access.ufw_active
        && let Err(e) = open_firewall(status.web_access.local_port)
    {
        eprintln!("{e}");
    }
    let urls = status.web_access.lan_urls.join("\n  ");
    println!("\nYour Vesper Hub is ready. On a phone or computer on your home Wi-Fi, open:\n\n  {urls}\n\nSign in with your Parent PIN.");
    Ok(())
}

async fn send(socket: &Path, req: Request) -> Result<SetupStatus, String> {
    match send_request_local(socket, &req).await? {
        Response::Ok { data: ResponseData::SetupStatus(s) } => Ok(*s),
        Response::Error { message, .. } => Err(message),
        other => Err(format!("unexpected response: {other:?}")),
    }
}

/// Returns `false` when the parent skips it.
async fn choose_pin(socket: &Path) -> Result<bool, String> {
    let terminal = std::io::stdin().is_terminal();
    if terminal {
        println!("\nChoose a Parent PIN of 6 or more characters. You type it to sign in, and on a child's screen to give extra time.");
        println!("Moving a Hub to this computer? Press Enter to skip.");
    }
    loop {
        let pin = read_secret_from_stdin("Parent PIN: ", true)?;
        if pin.is_empty() {
            return Ok(false);
        }
        match send_request_local(socket, &Request::SetParentPin { pin, current_pin: None }).await? {
            Response::Ok { .. } => return Ok(true),
            Response::Error { message, .. } if terminal => eprintln!("{message}"),
            Response::Error { message, .. } => return Err(message),
        }
    }
}

/// Shows Tailscale's own output, because the first time it may print a link to click and wait for it.
fn serve(web_socket: &str, https_port: u16) -> Result<(), String> {
    let status = Command::new("tailscale")
        .args(["serve", "--bg", &format!("--https={https_port}"), &format!("unix:{web_socket}")])
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() { Ok(()) } else { Err("its message is above".to_string()) }
}

fn open_firewall(port: u16) -> Result<(), String> {
    for network in HOME_NETWORKS {
        for (port, proto) in [(port, "tcp"), (8481, "udp")] {
            let rule = format!("allow proto {proto} from {network} to any port {port}");
            let out = Command::new("ufw").args(rule.split(' ')).output().map_err(|e| format!("failed to run ufw: {e}"))?;
            if !out.status.success() {
                return Err(format!("the firewall still blocks home Wi-Fi: {}", String::from_utf8_lossy(&out.stderr).trim()));
            }
        }
    }
    Ok(())
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}
