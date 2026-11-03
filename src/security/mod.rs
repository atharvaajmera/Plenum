//! Security hardening primitives.
//!
//! This module provides reusable security components that remain independent of
//! discovery, signaling, and transport layers:
//! - cryptographic device identity (Ed25519) and strict verification
//! - OS keystore envelope encryption and rollback counter storage
//! - secure session identifiers
//! - authenticated pairing tokens
//! - replay protection
//! - authenticated end-to-end encryption envelopes

pub mod cipher;
pub mod error;
pub mod identity;
pub mod keystore;
pub mod pairing;
pub mod policy;
pub mod replay;
pub mod session;
pub mod store;

pub use cipher::{EncryptedFrame, SessionCipher, SessionKey};
pub use error::SecurityError;
pub use identity::DeviceIdentity;
pub use keystore::{default_keystore, KeystoreProvider, MockKeystore, PassphraseKeystore};
#[cfg(windows)]
pub use keystore::WindowsKeystore;
pub use pairing::{
    build_pairing_transcript, commit_paired_device, compute_confirm_mac,
    compute_ephemeral_shared_secret, derive_discovery_key, derive_pairing_secret, derive_sas,
    execute_pairing_display_qr, execute_pairing_scan_qr, generate_discovery_token,
    verify_discovery_token, PairingConfirm, PairingQrPayload, PairingRequest, PairingResponse,
    PairingSuccess, DISCOVERY_EPOCH_SECONDS, DOMAIN_PAIRING_REQ, DOMAIN_PAIRING_RESP,
    LABEL_CONFIRM_MAC, LABEL_DISCOVERY_TOKEN, LABEL_PAIRING_SECRET, LABEL_SAS,
    PAIRING_TRANSCRIPT_LEN,
};
pub use policy::{
    atomic_non_replacing_move, create_temp_part_file, validate_filename, PeerBadge, PolicyConfig,
    PolicyDecision, PolicyEngine, DEFAULT_MAX_AUTO_ACCEPT_SIZE, DEFAULT_MAX_GLOBAL_BYTES_PER_HOUR,
    DEFAULT_MAX_TRANSFERS_PER_MIN, PREFLIGHT_SAFETY_MARGIN_BYTES,
};
pub use replay::ReplayProtector;
pub use session::SessionId;
pub use store::{
    list_quarantined_files, CleartextHeader, RevokedTombstone, TrustDeviceRecord, TrustState,
    TrustStore, TrustStorePayload, STORE_FORMAT_VERSION, STORE_MAGIC,
};

