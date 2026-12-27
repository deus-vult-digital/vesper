use argon2::{
    Argon2,
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
};
use blake2::digest::consts::U32;
use blake2::{Blake2b, Digest};
use rand_core::{OsRng, RngCore};

use crate::protocol::{PairingGrantPayload, SealedGrant};

type Blake2b256 = Blake2b<U32>;

const MIGRATION_MAGIC: &[u8; 8] = b"VSPM0001";
const MIGRATION_SALT_LEN: usize = 16;
const MIGRATION_NONCE_LEN: usize = 16;
const MIGRATION_MAC_LEN: usize = 32;
const MIGRATION_HEADER_LEN: usize =
    MIGRATION_MAGIC.len() + MIGRATION_SALT_LEN + MIGRATION_NONCE_LEN + MIGRATION_MAC_LEN;
pub const MIN_MIGRATION_PASSPHRASE_LEN: usize = 8;

/// Constant-time string comparison for Bearer tokens and MACs.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    constant_time_eq_bytes(a.as_bytes(), b.as_bytes())
}

/// Constant-time byte-slice comparison.
pub fn constant_time_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Generates `bytes_len` cryptographically secure random bytes as lowercase hex.
pub fn generate_random_hex(bytes_len: usize) -> String {
    let mut buf = vec![0u8; bytes_len];
    OsRng.fill_bytes(&mut buf);
    hex_encode(&buf)
}

/// Domain-separated Blake2b-256 hex digest (used for hashing Guardian API tokens at rest).
pub fn blake2b_hex(domain: &[u8], data: &[u8]) -> String {
    let mut h = Blake2b256::new();
    h.update(domain);
    h.update(b":");
    h.update(data);
    hex_encode(&h.finalize())
}

/// Hashes a raw Guardian API token before storing or looking it up in SQLite.
pub fn hash_guardian_token(raw_token: &str) -> String {
    blake2b_hex(b"vesper-guardian-token-v1", raw_token.trim().as_bytes())
}

/// What a parent's computer sends before it learns the Hub's number, so neither side can pick numbers
/// that make two different connections show the same code.
pub fn sign_in_commitment(nonce: &str) -> String {
    blake2b_hex(b"vesper-parent-sign-in-commit-v1", nonce.as_bytes())
}

/// What stands for the Hub's key over Tailscale, whose certificate is checked instead: the Hub's
/// Tailscale name. A computer that reached another name, such as a device relaying to the Hub, sees
/// a different code.
pub fn tailscale_sign_in_key(host: &str) -> String {
    format!("tailscale:{}", host.trim().trim_end_matches('.').to_ascii_lowercase())
}

/// The six digits a parent compares on both screens. They match only when both sides see the same Hub key
/// (over Tailscale, the Hub's name from `tailscale_sign_in_key`), numbers and computer.
pub fn sign_in_code(hub_key: &str, nonce: &str, hub_nonce: &str, computer: &str) -> String {
    let data = [hub_key, nonce, hub_nonce, computer].map(|part| format!("{}:{part}", part.len())).concat();
    let hash = blake2b_hex(b"vesper-parent-sign-in-code-v1", data.as_bytes());
    let number = u64::from_str_radix(&hash[..16], 16).expect("hash is hex");
    format!("{:06}", number % 1_000_000)
}

/// The Hub keeps only this hash of a device's own sync key (`vsk_…`).
pub fn hash_sync_device_key(raw_key: &str) -> String {
    blake2b_hex(b"vesper-sync-key-v1", raw_key.trim().as_bytes())
}

/// Encrypts and authenticates a Hub migration snapshot using Argon2id + Blake2b-256
/// (CTR keystream + Encrypt-then-MAC). Format:
/// `VSPM0001` (8B) || salt (16B) || nonce (16B) || mac (32B) || ciphertext.
pub fn seal_hub_migration(passphrase: &str, plaintext: &[u8]) -> Result<Vec<u8>, String> {
    let pass = passphrase.trim();
    if pass.len() < MIN_MIGRATION_PASSPHRASE_LEN {
        return Err(format!(
            "migration passphrase must be at least {MIN_MIGRATION_PASSPHRASE_LEN} characters"
        ));
    }
    if plaintext.is_empty() {
        return Err("cannot seal empty migration snapshot".to_string());
    }

    let mut salt = [0u8; MIGRATION_SALT_LEN];
    let mut nonce = [0u8; MIGRATION_NONCE_LEN];
    OsRng.fill_bytes(&mut salt);
    OsRng.fill_bytes(&mut nonce);

    let base_key = derive_passphrase_key(pass, &salt)?;
    let enc_key = derive_subkey(b"vesper-hub-mig-enc-v1", &base_key, &nonce);
    let mac_key = derive_subkey(b"vesper-hub-mig-mac-v1", &base_key, &nonce);

    let ciphertext = xor_keystream(&enc_key, &nonce, plaintext);
    let mac = compute_migration_mac(&mac_key, &salt, &nonce, &ciphertext);

    let mut out = Vec::with_capacity(MIGRATION_HEADER_LEN + ciphertext.len());
    out.extend_from_slice(MIGRATION_MAGIC);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&mac);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

/// Authenticates and decrypts a Hub migration snapshot sealed by `seal_hub_migration`.
pub fn open_hub_migration(passphrase: &str, sealed: &[u8]) -> Result<Vec<u8>, String> {
    let pass = passphrase.trim();
    if pass.is_empty() {
        return Err("migration passphrase cannot be empty".to_string());
    }
    if sealed.len() <= MIGRATION_HEADER_LEN || &sealed[..8] != MIGRATION_MAGIC {
        return Err("invalid Vesper Hub migration archive header".to_string());
    }

    let salt = &sealed[8..24];
    let nonce = &sealed[24..40];
    let stored_mac = &sealed[40..72];
    let ciphertext = &sealed[72..];

    let base_key = derive_passphrase_key(pass, salt)?;
    let mac_key = derive_subkey(b"vesper-hub-mig-mac-v1", &base_key, nonce);
    let expected_mac = compute_migration_mac(&mac_key, salt, nonce, ciphertext);
    if !constant_time_eq_bytes(stored_mac, &expected_mac) {
        return Err(
            "migration archive authentication failed (wrong passphrase or corrupted file)"
                .to_string(),
        );
    }

    let enc_key = derive_subkey(b"vesper-hub-mig-enc-v1", &base_key, nonce);
    Ok(xor_keystream(&enc_key, nonce, ciphertext))
}

fn derive_passphrase_key(passphrase: &str, salt: &[u8]) -> Result<[u8; 32], String> {
    let mut out = [0u8; 32];
    Argon2::default()
        .hash_password_into(passphrase.as_bytes(), salt, &mut out)
        .map_err(|e| format!("failed to derive migration key: {e}"))?;
    Ok(out)
}

fn derive_subkey(domain: &[u8], base_key: &[u8; 32], nonce: &[u8]) -> [u8; 32] {
    let mut h = Blake2b256::new();
    h.update(domain);
    h.update(b":");
    h.update(base_key);
    h.update(b":");
    h.update(nonce);
    let digest = h.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn xor_keystream(enc_key: &[u8; 32], nonce: &[u8], input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    for (idx, chunk) in input.chunks(32).enumerate() {
        let mut h = Blake2b256::new();
        h.update(b"vesper-hub-mig-ks-v1:");
        h.update(enc_key);
        h.update(nonce);
        h.update((idx as u64).to_le_bytes());
        let block = h.finalize();
        for (b, k) in chunk.iter().zip(block.iter()) {
            out.push(b ^ k);
        }
    }
    out
}

fn compute_migration_mac(
    mac_key: &[u8; 32],
    salt: &[u8],
    nonce: &[u8],
    ciphertext: &[u8],
) -> [u8; 32] {
    let mut h = Blake2b256::new();
    h.update(b"vesper-hub-mig-tag-v1:");
    h.update(mac_key);
    h.update(MIGRATION_MAGIC);
    h.update(salt);
    h.update(nonce);
    h.update((ciphertext.len() as u64).to_le_bytes());
    h.update(ciphertext);
    let digest = h.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Validates and hashes a new Parent PIN with Argon2id. Shorter PINs set by older versions keep working.
pub fn hash_pin(pin: &str) -> Result<String, String> {
    let trimmed = pin.trim();
    if trimmed.len() < 6 || trimmed.len() > 32 {
        return Err("A new PIN needs 6 to 32 characters".to_string());
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("PIN cannot contain whitespace or control characters".to_string());
    }
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(trimmed.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| format!("failed to hash PIN: {e}"))
}

/// Verifies a candidate PIN against a stored Argon2id PHC string.
pub fn verify_pin(pin: &str, stored_hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(stored_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(pin.trim().as_bytes(), &parsed)
        .is_ok()
}

pub fn generate_pair_code_digits() -> String {
    let mut bytes = [0u8; 4];
    OsRng.fill_bytes(&mut bytes);
    let n = u32::from_le_bytes(bytes) % 1_000_000;
    format!("{n:06}")
}

pub fn format_pair_code(digits: &str) -> String {
    if digits.len() == 6 {
        format!("{}-{}", &digits[..3], &digits[3..])
    } else {
        digits.to_string()
    }
}

pub fn normalize_pair_code(raw: &str) -> Option<String> {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() == 6 {
        Some(digits)
    } else {
        None
    }
}

/// Derives a slow, memory-hard 32-byte pairing secret via Argon2id(code, spoke_nonce)
/// so even an active Wi-Fi sniffer capturing the commitment cannot offline-crack 6-digit codes.
fn derive_pair_base_secret(spoke_nonce: &str, code_digits: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    let salt = if spoke_nonce.len() >= 8 {
        spoke_nonce.as_bytes()
    } else {
        b"vesper-pair-salt"
    };
    if Argon2::default()
        .hash_password_into(code_digits.as_bytes(), salt, &mut out)
        .is_err()
    {
        let mut fallback = Blake2b256::new();
        fallback.update(b"vesper-pair-fallback:");
        fallback.update(salt);
        fallback.update(code_digits.as_bytes());
        out.copy_from_slice(&fallback.finalize());
    }
    out
}

pub fn compute_commitment(nonce_hex: &str, code_digits: &str) -> String {
    let base = derive_pair_base_secret(nonce_hex, code_digits);
    let mut hasher = Blake2b256::new();
    hasher.update(b"vesper-pair-commit-v2:");
    hasher.update(base);
    hex_encode(&hasher.finalize())
}

fn derive_pair_key(domain: &[u8], base_secret: &[u8; 32], hub_nonce: &str) -> [u8; 32] {
    let mut hasher = Blake2b256::new();
    hasher.update(domain);
    hasher.update(b":");
    hasher.update(base_secret);
    hasher.update(b":");
    hasher.update(hub_nonce.as_bytes());
    let out = hasher.finalize();
    let mut key = [0u8; 32];
    key.copy_from_slice(&out);
    key
}

fn pair_xor_keystream(enc_key: &[u8; 32], input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    for (idx, chunk) in input.chunks(32).enumerate() {
        let mut h = Blake2b256::new();
        h.update(b"vesper-pair-ks-v1:");
        h.update(enc_key);
        h.update((idx as u32).to_le_bytes());
        let block = h.finalize();
        for (b, k) in chunk.iter().zip(block.iter()) {
            out.push(b ^ k);
        }
    }
    out
}

fn compute_pair_mac(
    mac_key: &[u8; 32],
    spoke_nonce: &str,
    hub_nonce: &str,
    ciphertext: &[u8],
) -> String {
    let mut h = Blake2b256::new();
    h.update(b"vesper-pair-mac-v1:");
    h.update(mac_key);
    h.update(spoke_nonce.as_bytes());
    h.update(b":");
    h.update(hub_nonce.as_bytes());
    h.update(b":");
    h.update(ciphertext);
    hex_encode(&h.finalize())
}

pub fn seal_pairing_grant(
    spoke_nonce: &str,
    hub_nonce: &str,
    code_digits: &str,
    payload: &PairingGrantPayload,
) -> Result<SealedGrant, String> {
    let plain = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
    let base = derive_pair_base_secret(spoke_nonce, code_digits);
    let enc_key = derive_pair_key(b"vesper-pair-enc-v2", &base, hub_nonce);
    let mac_key = derive_pair_key(b"vesper-pair-auth-v2", &base, hub_nonce);
    let ciphertext = pair_xor_keystream(&enc_key, &plain);
    let mac_hex = compute_pair_mac(&mac_key, spoke_nonce, hub_nonce, &ciphertext);
    Ok(SealedGrant {
        hub_nonce: hub_nonce.to_string(),
        ciphertext_hex: hex_encode(&ciphertext),
        mac_hex,
    })
}

pub fn open_pairing_grant(
    spoke_nonce: &str,
    code_digits: &str,
    sealed: &SealedGrant,
) -> Result<PairingGrantPayload, String> {
    let ciphertext = hex_decode(&sealed.ciphertext_hex)
        .ok_or_else(|| "invalid ciphertext hex in pairing grant".to_string())?;
    let base = derive_pair_base_secret(spoke_nonce, code_digits);
    let mac_key = derive_pair_key(b"vesper-pair-auth-v2", &base, &sealed.hub_nonce);
    let expected_mac = compute_pair_mac(&mac_key, spoke_nonce, &sealed.hub_nonce, &ciphertext);
    if !constant_time_eq(&expected_mac, &sealed.mac_hex) {
        return Err(
            "pairing grant authentication failed (wrong code or tampered payload)".to_string(),
        );
    }
    let enc_key = derive_pair_key(b"vesper-pair-enc-v2", &base, &sealed.hub_nonce);
    let plain = pair_xor_keystream(&enc_key, &ciphertext);
    serde_json::from_slice(&plain).map_err(|e| format!("invalid pairing grant payload: {e}"))
}

pub fn hex_decode(raw: &str) -> Option<Vec<u8>> {
    let s = raw.trim();
    if !s.is_ascii() || !s.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for i in (0..s.len()).step_by(2) {
        let byte = u8::from_str_radix(&s[i..i + 2], 16).ok()?;
        out.push(byte);
    }
    Some(out)
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hub_migration_seal_open_roundtrip_and_tamper_detection() {
        let payload = b"SQLite format 3\0test payload data across multiple 32-byte blocks 0123456789abcdef0123456789abcdef";
        let sealed = seal_hub_migration("correct-horse-battery", payload).expect("seal");
        assert_ne!(&sealed[72..], payload);

        let opened = open_hub_migration("correct-horse-battery", &sealed).expect("open");
        assert_eq!(opened.as_slice(), payload);

        // Wrong passphrase must fail before decryption.
        assert!(open_hub_migration("wrong-passphrase", &sealed).is_err());

        // Single-bit ciphertext tamper must fail MAC check.
        let mut tampered = sealed.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        assert!(open_hub_migration("correct-horse-battery", &tampered).is_err());

        // Short passphrase rejected.
        assert!(seal_hub_migration("short", payload).is_err());
    }

    #[test]
    fn guardian_token_hash_is_deterministic_and_distinct() {
        let a = hash_guardian_token("vgt_abc123");
        let b = hash_guardian_token("vgt_abc123 ");
        let c = hash_guardian_token("vgt_xyz789");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a.len(), 64);
    }

    #[test]
    fn hex_decode_rejects_non_ascii_without_panicking() {
        assert_eq!(hex_decode("éé"), None);
        assert_eq!(hex_decode("0a😀"), None);
        assert_eq!(hex_decode("deadbeef"), Some(vec![0xde, 0xad, 0xbe, 0xef]));
    }

    // Made with another program from the format each function describes, so they stand for what
    // earlier versions saved and sent.
    #[test]
    fn saved_archives_and_pairing_answers_keep_their_format() {
        let archive = hex_decode("5653504d30303031000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f7e6a44571adb0f31b39674c001496ffa24ae408ba8f60be63ad92b4e84ea3a3a4592205fd6831cc2d08c10acf861afcf0437109aeba6163e883c82470bbbaab588eb2f2e5cdba6ce20766d99d7be670a2ee7c638a4d8324c86d97bbd3fb7c6453779c8d0cb0eac87a1604a6e").unwrap();
        let plain = [&b"SQLite format 3\0"[..], &(0..60).collect::<Vec<u8>>()].concat();
        assert_eq!(open_hub_migration("correct-horse-battery", &archive).unwrap(), plain);

        let (nonce, hub_nonce, code) = ("00112233445566778899aabbccddeeff", "ffeeddccbbaa99887766554433221100", "123456");
        assert_eq!(compute_commitment(nonce, code), "49279ab3156bde6f95ede963dc829c095e369eedafe33d5ef84d30b7299cd472");
        let payload = PairingGrantPayload {
            hub_url: "http://hub.example:8480".to_string(),
            sync_token: "tok".to_string(),
            device_name: "laptop".to_string(),
            kids: vec!["leo".to_string()],
            hub_pin: None,
        };
        let sent = SealedGrant {
            hub_nonce: hub_nonce.to_string(),
            ciphertext_hex: "42a870f02cac78d905656846244971195e45b89a5e80323a7d0497993d26413c64250a5870216b716a17220b9e0c1679612c55855c6886b8fe3b51981fd4ead4f953f940d20b69138578c3a360a7ececea5da98c95e9c1ff95f3a3eab3d3".to_string(),
            mac_hex: "172843301b7dacc0961ac0f60d652b70ab5b37c4ea210e9eb74d5691cc9c261f".to_string(),
        };
        assert_eq!(open_pairing_grant(nonce, code, &sent).unwrap(), payload);
        assert_eq!(seal_pairing_grant(nonce, hub_nonce, code, &payload).unwrap(), sent);
        assert!(open_pairing_grant(nonce, "123457", &sent).is_err());
    }
}
