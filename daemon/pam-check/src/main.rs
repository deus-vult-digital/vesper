use clap::Parser;
use vesper_common::DEFAULT_CTL_SOCKET;
use vesper_common::protocol::{Request, Response, ResponseData};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Parser)]
#[command(
    name = "vesper-pam-check",
    about = "PAM account helper enforcing Vesper screen-time and bedtime login gates"
)]
struct Args {
    /// Target username (defaults to PAM_USER environment variable).
    #[arg(long)]
    user: Option<String>,

    /// Path to vesperd control Unix socket.
    #[arg(long, default_value = DEFAULT_CTL_SOCKET)]
    socket: PathBuf,

    /// Fail closed (deny login) if vesperd is unreachable. Never applies to root.
    #[arg(long)]
    fail_closed: bool,
}

fn main() {
    let args = Args::parse();
    let username = args
        .user
        .or_else(|| std::env::var("PAM_USER").ok())
        .unwrap_or_default();

    // Never block root or empty usernames.
    if username.is_empty() || username == "root" {
        std::process::exit(0);
    }

    match query_daemon(&args.socket, &username) {
        Ok(Response::Ok {
            data: ResponseData::Login(decision),
        }) => {
            if !decision.managed || decision.allowed {
                std::process::exit(0);
            }
            let msg = decision
                .message
                .unwrap_or_else(|| "Account access is currently restricted.".to_string());
            eprintln!("{msg}");
            std::process::exit(1);
        }
        Ok(Response::Error { message, .. }) => {
            eprintln!("vesper-pam-check: daemon error: {message}");
            if args.fail_closed {
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Ok(_) => std::process::exit(0),
        Err(e) => {
            eprintln!("vesper-pam-check: daemon unreachable: {e}");
            if args.fail_closed {
                std::process::exit(1);
            }
            std::process::exit(0);
        }
    }
}

fn query_daemon(socket: &PathBuf, username: &str) -> Result<Response, String> {
    let mut stream =
        UnixStream::connect(socket).map_err(|e| format!("connect {}: {e}", socket.display()))?;
    let timeout = Some(Duration::from_secs(2));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);

    let mut req = serde_json::to_string(&Request::CheckLogin {
        username: username.to_string(),
    })
    .map_err(|e| e.to_string())?;
    req.push('\n');
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("write: {e}"))?;
    stream.flush().map_err(|e| format!("flush: {e}"))?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .map_err(|e| format!("read: {e}"))?;
    serde_json::from_str(&line).map_err(|e| format!("parse: {e}"))
}
