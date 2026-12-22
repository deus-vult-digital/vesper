pub mod crypto;
pub mod db;
pub mod policy;
pub mod protocol;
pub mod spoke;

#[cfg(feature = "uniffi")]
pub mod ffi;

#[cfg(feature = "uniffi")]
uniffi::setup_scaffolding!();

/// Maximum note or reason string length accepted from clients.
pub const MAX_TEXT_LEN: usize = 240;

/// Maximum minutes granted or requested in a single operation (24 hours).
pub const MAX_GRANT_MINUTES: u32 = 24 * 60;

/// Window before an approved request's grant expires during which a child may submit
/// another time or app-unlock request (10 minutes).
pub const REQUEST_REASK_WINDOW_SECS: u64 = 10 * 60;
