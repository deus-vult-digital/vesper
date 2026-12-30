//! `vesperctl setup hub`: asks a new Hub's only question, the Parent PIN, then prints the address to open.
//! Runs in the terminal that installs the Hub, so no setup link or code exists that someone else could use.

use crate::{first_run, lan_problem_text, read_secret_from_stdin, send_request_local, sign_in};
use std::io::IsTerminal;
use std::path::Path;
use std::process::Command;
use vesper_common::protocol::{HubMove, Request, Response, ResponseData, SetupStatus};

pub async fn run(socket: &Path, owner: Option<String>, tailscale_only: bool, https_port: u16) -> Result<(), String> {
    if !first_run::is_root() {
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
    if !status.pin_configured && std::io::stdin().is_terminal() {
        println!("Looking for a Vesper Hub in your home...");
        if let Some(names) = first_run::names(&sign_in::search().await) {
            println!("\nYour family already has a Vesper Hub: {names}. One is enough.\n  1. Move it to this computer\n  2. Set up a second Hub");
            if first_run::choose(2, "move it")? != Some(2) {
                return move_here(socket, &status, https_port).await;
            }
        }
    }
    let has_pin = status.pin_configured || choose_pin(socket).await?;
    if !has_pin && !unattended {
        if std::io::stdin().is_terminal() {
            return move_here(socket, &status, https_port).await;
        }
        println!("\nNothing is set up yet. In a terminal, run this to choose a PIN or move your Hub here: sudo vesperctl setup hub\nIf the old Hub is gone, use its backup: sudo vesperctl hub import <file>");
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
    if let Some(problem) = status.web_access.lan_problem {
        eprintln!("{}", lan_problem_text(problem));
    }
    let urls = status.web_access.lan_urls.join("\n  ");
    println!("\nYour Vesper Hub is ready. On a phone or computer on your home Wi-Fi, open:\n\n  {urls}\n\nSign in with your Parent PIN.");
    Ok(())
}

/// Takes over from the old Hub. Nothing changes on either computer until a parent allows it there.
async fn move_here(socket: &Path, status: &SetupStatus, https_port: u16) -> Result<(), String> {
    let nothing = |e: String| format!("{e}\n\nNothing is set up yet. To try the move again or start fresh, run: sudo vesperctl setup hub\nIf the old Hub is gone, use its backup: sudo vesperctl hub import <file>");
    let hub_url = sign_in::find_hub().await.map_err(nothing)?;
    let hub_key = if hub_url.starts_with("https://") { None } else { sign_in::offered_key(&hub_url).await };
    let proof = sign_in::ask_to_move(&hub_url, hub_key.as_deref()).await.map_err(nothing)?;

    // The old Hub checks that it can reach this computer. Not opened earlier, because a Hub without an owner
    // lets in everyone on the tailnet.
    let served = status.tailscale.running && !status.tailscale.serve_active && serve(&status.tailscale.web_socket, https_port).is_ok();
    let mut reply = send_request_local(socket, &Request::ReceiveHub { hub_url, hub_key, proof }).await;
    println!("A parent allowed it. Moving...");
    loop {
        match reply {
            Ok(Response::Ok { data: ResponseData::HubMove(HubMove::Done) }) => break,
            Ok(Response::Ok { data: ResponseData::HubMove(HubMove::Failed { message }) } | Response::Error { message, .. }) => {
                if served {
                    let _ = Command::new("tailscale").args(["serve", &format!("--https={https_port}"), "off"]).output();
                }
                return Err(nothing(format!("The Hub did not move: {message}. The old one carries on as before.")));
            }
            Ok(_) => {}
            // vesperd may restart meanwhile. It carries on by itself.
            Err(e) => eprintln!("Waiting for Vesper on this computer: {e}"),
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        reply = send_request_local(socket, &Request::GetHubMove).await;
    }
    if let Ok(Response::Ok { data: ResponseData::Children { children } }) = send_request_local(socket, &Request::ListChildren).await {
        let accounts = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
        let here: Vec<String> = children.into_iter().map(|c| c.username).filter(|name| accounts.lines().any(|l| l.split(':').next() == Some(name))).collect();
        if !here.is_empty() {
            println!("\nLimits now also apply to these accounts on this computer, because a child has the same username: {}", here.join(", "));
        }
    }
    let status = send(socket, Request::GetSetupStatus).await?;
    // The home addresses are listed even while home Wi-Fi access is off.
    let at_home = Some(status.web_access).filter(|w| w.lan_enabled).map_or_else(Vec::new, |w| w.lan_urls);
    let urls: Vec<String> = status.tailscale.serve_url.into_iter().chain(at_home).collect();
    println!("\nThis computer is your Vesper Hub now. Your children's computers follow by themselves. Open it at:\n\n  {}\n\nSign in as before. Leave the old computer on until Overview no longer lists computers that still have to follow.", urls.join("\n  "));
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
        println!("Moving your Hub to this computer? Press Enter, and everything on the old one comes along.");
    }
    loop {
        let pin = read_secret_from_stdin("Parent PIN: ", true)?;
        if pin.is_empty() {
            return Ok(false);
        }
        // Nothing on the screen shows a typo.
        if terminal && read_secret_from_stdin("Type it again: ", true)? != pin {
            eprintln!("The two PINs are different. Try again.");
            continue;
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

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}
