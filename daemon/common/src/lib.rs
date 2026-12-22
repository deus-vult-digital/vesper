pub mod auth;
pub mod crypto;
pub mod db;
pub mod http_client;
pub mod policy;
pub mod protocol;

pub const DEFAULT_CTL_SOCKET: &str = "/run/vesper/ctl.sock";
pub const DEFAULT_WEB_SOCKET: &str = "/run/vesper/web.sock";
pub const DEFAULT_DB_PATH: &str = "/var/lib/vesper/state.db";

/// Maximum newline-delimited JSON frame accepted over the control socket (64 KiB).
pub const MAX_WIRE_LINE_BYTES: usize = 64 * 1024;

/// Maximum note or reason string length accepted from clients.
pub const MAX_TEXT_LEN: usize = 240;

/// Maximum minutes granted or requested in a single operation (24 hours).
pub const MAX_GRANT_MINUTES: u32 = 24 * 60;

/// Window before an approved request's grant expires during which a child may submit
/// another time or app-unlock request (10 minutes).
pub const REQUEST_REASK_WINDOW_SECS: u64 = 10 * 60;
