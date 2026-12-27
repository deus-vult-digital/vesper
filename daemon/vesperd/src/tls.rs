//! The Hub's own key for encrypted Home Wi-Fi connections.
//!
//! A home address like 192.168.1.10 can't get a public certificate, so the Hub makes its own and
//! paired devices remember its key instead. It is stored in the database, so it moves with the Hub.

use base64::Engine;
use rcgen::{CertificateParams, KeyPair, PublicKeyData};
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio_rustls::TlsAcceptor;
use vesper_common::crypto::hex_decode;
use vesper_common::db::Store;

const SETTING_HUB_TLS: &str = "hub_tls_identity";

#[derive(Serialize, Deserialize)]
struct StoredIdentity {
    cert_der: String,
    key_der: String,
}

pub struct HubTls {
    pub acceptor: TlsAcceptor,
    /// Hash of the public key, in curl's `--pinnedpubkey` form: `sha256//<base64>`.
    pub pin: String,
    /// Signs this Hub's terms. See `term.rs`.
    pub key_der: Vec<u8>,
}

/// The hash of a public key (SPKI, DER) in the form of `HubTls::pin`.
pub fn pin_of(public_key: &[u8]) -> String {
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, public_key);
    format!("sha256//{}", base64::engine::general_purpose::STANDARD.encode(digest))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn load_or_create(store: &Store) -> Result<HubTls, String> {
    let saved = store.get_setting(SETTING_HUB_TLS).map_err(|e| e.to_string())?;
    let identity: StoredIdentity = match saved {
        // An unreadable key is an error, not a reason for a new one: devices would refuse the new one.
        Some(raw) => serde_json::from_str(&raw).map_err(|e| format!("saved Hub key is unreadable: {e}"))?,
        None => {
            let key = KeyPair::generate().map_err(|e| e.to_string())?;
            let cert = CertificateParams::new(vec!["vesper-hub".to_string()])
                .and_then(|p| p.self_signed(&key))
                .map_err(|e| e.to_string())?;
            let made = StoredIdentity { cert_der: hex(cert.der()), key_der: hex(&key.serialize_der()) };
            let raw = serde_json::to_string(&made).map_err(|e| e.to_string())?;
            store.set_setting(SETTING_HUB_TLS, &raw).map_err(|e| e.to_string())?;
            made
        }
    };
    let decode = |s: &str| hex_decode(s).ok_or_else(|| "saved Hub key is unreadable".to_string());
    let key_der = decode(&identity.key_der)?;
    let key = KeyPair::try_from(key_der.as_slice()).map_err(|e| e.to_string())?;
    let pin = pin_of(&key.subject_public_key_info());
    let config = ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(decode(&identity.cert_der)?)],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der.clone())),
        )
        .map_err(|e| e.to_string())?;
    Ok(HubTls { acceptor: TlsAcceptor::from(Arc::new(config)), pin, key_der })
}
