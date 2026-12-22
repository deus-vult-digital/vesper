pub mod auth;
pub mod http_client;

pub use vesper_core::crypto;
pub use vesper_core::db;
pub use vesper_core::policy;
pub use vesper_core::protocol;
pub use vesper_core::{MAX_GRANT_MINUTES, MAX_TEXT_LEN, REQUEST_REASK_WINDOW_SECS};

pub const DEFAULT_CTL_SOCKET: &str = "/run/vesper/ctl.sock";
pub const DEFAULT_WEB_SOCKET: &str = "/run/vesper/web.sock";
pub const DEFAULT_DB_PATH: &str = "/var/lib/vesper/state.db";

/// Maximum newline-delimited JSON frame accepted over the control socket (64 KiB).
pub const MAX_WIRE_LINE_BYTES: usize = 64 * 1024;
