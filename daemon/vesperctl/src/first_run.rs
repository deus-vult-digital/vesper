//! What a new computer is for, in a home that may already have a Hub. The installers run `setup start`.

use crate::{run_login, send_request_local, sign_in};
use std::io::{BufRead, IsTerminal, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::Command;
use vesper_common::auth::uid_for_username;
use vesper_common::protocol::{HubAnswer, Request, Response, ResponseData, SetupStatus};

const SOMETHING_ELSE: &str = "To move your Hub to this computer, run: sudo vesperctl setup hub\nTo restore it from a backup, run: sudo vesperctl hub import <file>\nTo set up a second Hub, which a family doesn't need, run: vesperctl setup claim-owner";
const CHILD: &str = "Open Vesper on your phone or on a parent's computer. This computer is listed there. Click Claim, then type the 6-digit code that this computer shows.";

/// Returns `false` when there is nothing to ask: no Hub was found, or this computer is already set up.
pub async fn start(socket: &Path) -> Result<bool, String> {
    leave_hub_that_removed_us(socket).await;
    if !is_unused(socket).await {
        return Ok(false);
    }
    println!("Looking for a Vesper Hub in your home...");
    let hubs = sign_in::search().await;
    let Some(names) = names(&hubs) else { return Ok(false) };
    println!("\nYour family already has a Vesper Hub: {names}. One is enough.");
    if !std::io::stdin().is_terminal() {
        println!("\nIf this is a parent's computer, run: vesperctl setup parent\nIf this is a child's computer: {CHILD}\n{SOMETHING_ELSE}");
        return Ok(true);
    }
    println!("\nWhat is this computer?\n  1. A parent's computer\n  2. A child's computer\n  3. Something else");
    match choose(3, "decide later")? {
        Some(1) => parent(socket, if let [(url, _)] = hubs.as_slice() { Some(url) } else { None }).await?,
        Some(2) => child(socket).await,
        Some(_) => println!("\n{SOMETHING_ELSE}"),
        None => println!("\nNothing was changed. To choose later, run: vesperctl setup start"),
    }
    Ok(true)
}

/// Shows the code of each claim until the Hub has this computer. Without Omarchy, nothing else on the screen does.
async fn child(socket: &Path) {
    println!("\n{CHILD}\n\nWaiting for you to click Claim. The code appears here. If you close this window, run this to see it: sudo vesperctl setup pair-code");
    let mut shown = None;
    while let Ok(Response::Ok { data: ResponseData::PairCode(info) }) = send_request_local(socket, &Request::GetPairCode { refresh: false }).await {
        if !info.eligible {
            if setup_status(socket).await.is_some_and(|s| s.hub_answer.is_some()) {
                println!("\nThis computer is connected to your Hub. You can choose its limits there.");
            }
            return;
        }
        let code = info.code.filter(|_| info.challenge_hub_name.is_some());
        if code != shown {
            match &code {
                Some(code) => println!("\nType this code in Vesper: {code}"),
                None => println!("\nThat code no longer works. Click Claim again to get a new one."),
            }
            shown = code;
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    println!("\nVesper on this computer stopped answering. To see the code, run: sudo vesperctl setup pair-code");
}

/// Installing Vesper again on a computer that a parent removed frees it, so that it can be claimed again. Unless the
/// Hub itself says that it was removed, the pairing stays: the Hub may be off, moving or restored from a backup.
async fn leave_hub_that_removed_us(socket: &Path) {
    let mut answer = None;
    // Vesper has just started, and a sync takes up to 10 seconds to fail.
    for _ in 0..30 {
        answer = setup_status(socket).await.and_then(|s| s.hub_answer);
        if answer != Some(HubAnswer::Waiting) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    match answer {
        None | Some(HubAnswer::Accepted) => {}
        Some(HubAnswer::Removed) => match send_request_local(socket, &Request::UnpairSpoke { keep_children: false }).await {
            Ok(Response::Ok { .. }) => println!("A parent removed this computer from your Hub, so its old pairing and limits were cleared here."),
            _ => println!("A parent removed this computer from your Hub. To set it up again, run: sudo vesperctl setup unpair"),
        },
        Some(HubAnswer::Waiting | HubAnswer::Failed) => println!("This computer is still paired, but your Hub didn't accept it just now. Its limits stay.\nIf you removed it from the Hub and want to set it up again, run: sudo vesperctl setup unpair"),
    }
}

/// Signs this computer in to the family's Hub, where a parent has to allow it.
pub async fn parent(socket: &Path, hub_url: Option<&str>) -> Result<(), String> {
    if is_root() {
        login_as_sudo_user(hub_url)?;
    } else {
        run_login(hub_url, false, None, None, false).await?;
    }
    if !is_unused(socket).await {
        return Ok(());
    }
    // Left on, Vesper's service would keep offering this computer to the Hub as a child's.
    println!("\nTurning off the part of Vesper that only a child's computer needs. This may ask for your password.");
    let run_as_root = if is_root() || std::io::stdin().is_terminal() { "sudo" } else { "pkexec" };
    let off = Command::new(run_as_root).args(["systemctl", "disable", "--now", "vesperd.service"]).status();
    if !off.is_ok_and(|s| s.success()) {
        return Err("this computer is signed in, but your Hub still lists it as a child's. To stop that, run: sudo systemctl disable --now vesperd".to_string());
    }
    println!("This computer is signed in to your Hub.");
    Ok(())
}

/// With `curl ... | sudo bash`, the sign-in belongs to the person who ran `sudo`, not to root.
fn login_as_sudo_user(hub_url: Option<&str>) -> Result<(), String> {
    let by_hand = "run this from your own account, without sudo: vesperctl setup parent";
    let user = std::env::var("SUDO_USER").ok().filter(|u| uid_for_username(u).is_some_and(|uid| uid != 0)).ok_or(by_hand)?;
    let login = Command::new("sudo").args(["-H", "-u", &user, "--", "vesperctl", "login", "--"]).args(hub_url).status();
    if login.is_ok_and(|s| s.success()) { Ok(()) } else { Err(format!("this computer isn't signed in. To try again, {by_hand}")) }
}

/// Whether to go on making this computer a Hub. Asks only a person, and only when the family has one already.
pub async fn wants_hub(socket: &Path) -> Result<bool, String> {
    if !std::io::stdin().is_terminal() || !is_unused(socket).await {
        return Ok(true);
    }
    println!("Looking for a Vesper Hub in your home...");
    let Some(names) = names(&sign_in::search().await) else { return Ok(true) };
    println!("\nYour family already has a Vesper Hub: {names}. One is enough.\n  1. Set up a second Hub anyway");
    let anyway = choose(1, "stop")?.is_some();
    if !anyway {
        println!("\nNothing was changed. To choose what this computer is, run: vesperctl setup start");
    }
    Ok(anyway)
}

/// The names to show, or `None` without a Hub.
pub fn names(hubs: &[(String, String)]) -> Option<String> {
    let mut names: Vec<&str> = hubs.iter().map(|(_, name)| name.as_str()).collect();
    names.dedup();
    (!names.is_empty()).then(|| names.join(", "))
}

/// Asks for a number up to `last`. `None` when the parent only presses Enter, which does what `enter` says.
pub fn choose(last: usize, enter: &str) -> Result<Option<usize>, String> {
    loop {
        print!("Type a number, or press Enter to {enter}: ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        let read = std::io::stdin().lock().read_line(&mut line).map_err(|e| e.to_string())?;
        match line.trim() {
            "" => {
                if read == 0 {
                    println!();
                }
                return Ok(None);
            }
            typed => match typed.parse() {
                Ok(n) if (1..=last).contains(&n) => return Ok(Some(n)),
                _ => println!("That isn't a number from 1 to {last}."),
            },
        }
    }
}

pub fn is_root() -> bool {
    std::fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0)
}

/// No owner, no children, and not paired with a Hub.
async fn is_unused(socket: &Path) -> bool {
    setup_status(socket).await.is_some_and(|s| s.pair_code.is_some_and(|p| p.eligible))
}

async fn setup_status(socket: &Path) -> Option<Box<SetupStatus>> {
    match send_request_local(socket, &Request::GetSetupStatus).await {
        Ok(Response::Ok { data: ResponseData::SetupStatus(s) }) => Some(s),
        _ => None,
    }
}
