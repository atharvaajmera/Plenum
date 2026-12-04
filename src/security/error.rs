//! Security-related errors.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecurityError {
    EmptyPeerId,
    EmptySessionId,
    InvalidSessionId,
    TokenExpired,
    InvalidSignature,
    ReplayDetected,
    InvalidCapacity,
    InvalidNonce,
    EncryptionFailed,
    DecryptionFailed,
    KeystoreError(String),
    IdentityNotFound,
    CorruptIdentity(String),
    RollbackDetected { expected: u64, found: u64 },
    CorruptTrustStore(String),
    RollbackTrustStore { expected: u64, found: u64 },
    InvalidFilename(String),
    AtomicMoveFailed(String),
    InsufficientStorage { required: u64, available: u64 },
    QuotaExceeded(String),
    PeerRevoked,
    PolicyRejected(String),
    Serialization(String),
    NonContributoryKeyExchange,
    ConfirmMacMismatch,
    PairingDeclined(String),
    PairingTimeout,
    InvalidPairingState(String),
    Io(String),
    KeyLengthMismatch,
    Json(String),
}

impl fmt::Display for SecurityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyPeerId => write!(f, "peer id must not be empty"),
            Self::EmptySessionId => write!(f, "session id must not be empty"),
            Self::InvalidSessionId => write!(f, "session id is malformed"),
            Self::TokenExpired => write!(f, "pairing token has expired"),
            Self::InvalidSignature => write!(f, "pairing token signature is invalid"),
            Self::ReplayDetected => write!(f, "replayed frame or nonce detected"),
            Self::InvalidCapacity => write!(f, "capacity must be greater than zero"),
            Self::InvalidNonce => write!(f, "nonce is malformed"),
            Self::EncryptionFailed => write!(f, "failed to encrypt payload"),
            Self::DecryptionFailed => write!(f, "failed to decrypt payload"),
            Self::KeystoreError(msg) => write!(f, "keystore error: {msg}"),
            Self::IdentityNotFound => write!(f, "identity file not found"),
            Self::CorruptIdentity(msg) => write!(f, "corrupted identity quarantined: {msg}"),
            Self::RollbackDetected { expected, found } => {
                write!(
                    f,
                    "rollback detected: expected counter >= {expected}, found {found}"
                )
            }
            Self::CorruptTrustStore(msg) => write!(f, "corrupted trust store quarantined: {msg}"),
            Self::RollbackTrustStore { expected, found } => {
                write!(
                    f,
                    "trust store rollback detected: expected counter >= {expected}, found {found}"
                )
            }
            Self::InvalidFilename(msg) => write!(f, "invalid filename: {msg}"),
            Self::AtomicMoveFailed(msg) => write!(f, "atomic non-replacing move failed: {msg}"),
            Self::InsufficientStorage {
                required,
                available,
            } => {
                write!(
                    f,
                    "insufficient storage: required {required} bytes, available {available} bytes"
                )
            }
            Self::QuotaExceeded(msg) => write!(f, "quota exceeded: {msg}"),
            Self::PeerRevoked => write!(f, "peer is revoked"),
            Self::PolicyRejected(msg) => write!(f, "policy rejected: {msg}"),
            Self::Serialization(msg) => write!(f, "serialization error: {msg}"),
            Self::NonContributoryKeyExchange => {
                write!(
                    f,
                    "non-contributory Diffie-Hellman key exchange (low-order point rejected)"
                )
            }
            Self::ConfirmMacMismatch => write!(f, "pairing confirmation MAC mismatch"),
            Self::PairingDeclined(msg) => write!(f, "pairing declined: {msg}"),
            Self::PairingTimeout => write!(f, "pairing timed out"),
            Self::InvalidPairingState(msg) => write!(f, "invalid pairing state: {msg}"),
            Self::Io(msg) => write!(f, "security i/o error: {msg}"),
            Self::KeyLengthMismatch => write!(f, "key length mismatch"),
            Self::Json(message) => write!(f, "security json error: {message}"),
        }
    }
}

impl std::error::Error for SecurityError {}

impl From<serde_json::Error> for SecurityError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error.to_string())
    }
}

impl From<std::io::Error> for SecurityError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}
