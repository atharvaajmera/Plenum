//! Canonical protocol structures and deterministic CBOR serialization (RFC 8949).

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::protocol::ProtocolError;

pub const PROTOCOL_VERSION_3: u8 = 3;
pub const DOMAIN_INIT: &str = "PLENUM-TRANSFER-INIT-V1";
pub const DOMAIN_IDENTITY_PROOF: &str = "PLENUM-IDENTITY-PROOF-V1";

/// Stage 1: Minimal Init Proposal transmitting only cryptographic identifiers and channel binding.
/// No file metadata is revealed at this stage.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct InitProposal {
    #[serde(rename = "1")]
    pub protocol_version: u8,
    #[serde(rename = "2")]
    pub domain: String,
    #[serde(rename = "3", with = "serde_bytes")]
    pub transfer_id: [u8; 16],
    #[serde(rename = "4", with = "serde_bytes")]
    pub channel_binding: [u8; 32],
    #[serde(rename = "5", with = "serde_bytes")]
    pub sender_public_key: [u8; 32],
    #[serde(rename = "6", default, skip_serializing_if = "Option::is_none")]
    pub recipient_public_key: Option<RecipientKey>,
}

impl InitProposal {
    pub fn new(
        transfer_id: [u8; 16],
        channel_binding: [u8; 32],
        sender_public_key: [u8; 32],
        recipient_public_key: Option<[u8; 32]>,
    ) -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION_3,
            domain: DOMAIN_INIT.to_string(),
            transfer_id,
            channel_binding,
            sender_public_key,
            recipient_public_key: recipient_public_key.map(RecipientKey),
        }
    }
}

/// Strongly-typed 32-byte public key wrapper with byte serialization.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct RecipientKey(#[serde(with = "serde_bytes")] pub [u8; 32]);

/// Stage 2: Proposal reconstructed by both peers to prove receiver identity over the session.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct IdentityProofProposal {
    #[serde(rename = "1")]
    pub domain: String,
    #[serde(rename = "2", with = "serde_bytes")]
    pub proposal_hash: [u8; 32],
    #[serde(rename = "3", with = "serde_bytes")]
    pub sender_public_key: [u8; 32],
    #[serde(rename = "4", with = "serde_bytes")]
    pub channel_binding: [u8; 32],
    #[serde(rename = "5", with = "serde_bytes")]
    pub receiver_public_key: [u8; 32],
}

impl IdentityProofProposal {
    pub fn new(
        proposal_hash: [u8; 32],
        sender_public_key: [u8; 32],
        channel_binding: [u8; 32],
        receiver_public_key: [u8; 32],
    ) -> Self {
        Self {
            domain: DOMAIN_IDENTITY_PROOF.to_string(),
            proposal_hash,
            sender_public_key,
            channel_binding,
            receiver_public_key,
        }
    }
}

/// Transmitted in `PacketType::IdentityProof` by Receiver.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct IdentityProofPacket {
    #[serde(rename = "1", with = "serde_bytes")]
    pub receiver_public_key: [u8; 32],
    #[serde(rename = "2", with = "serde_bytes")]
    pub signature: [u8; 64],
}

/// Transmitted in `PacketType::DataHeader` by Sender after Stage 2 proof verifies.
/// `file_sha256` is intentionally omitted here to prevent multi-GB pre-read delays.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FileManifest {
    #[serde(rename = "1", with = "serde_bytes")]
    pub transfer_id: [u8; 16],
    #[serde(rename = "2")]
    pub file_size: u64,
    #[serde(rename = "3")]
    pub file_name: String,
    #[serde(rename = "4")]
    pub sender_name: String,
}

impl FileManifest {
    pub fn new(
        transfer_id: [u8; 16],
        file_size: u64,
        file_name: impl Into<String>,
        sender_name: impl Into<String>,
    ) -> Self {
        let name_str = file_name.into();
        // Enforce NFC normalization
        let nfc_name = name_str.nfc().collect::<String>();
        Self {
            transfer_id,
            file_size,
            file_name: nfc_name,
            sender_name: sender_name.into(),
        }
    }
}

/// Transmitted in `PacketType::Proceed` by Receiver when auto-accepted or confirmed by user.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TransferProceed {
    #[serde(rename = "1", with = "serde_bytes")]
    pub transfer_id: [u8; 16],
}

/// Transmitted in `PacketType::Decline` by Receiver when declined or rejected.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TransferDecline {
    #[serde(rename = "1", with = "serde_bytes")]
    pub transfer_id: [u8; 16],
    #[serde(rename = "2")]
    pub reason: String,
}

/// Transmitted in `PacketType::Finish` at the end of the streaming session.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TransferFinish {
    #[serde(rename = "1", with = "serde_bytes")]
    pub transfer_id: [u8; 16],
    #[serde(rename = "2", with = "serde_bytes")]
    pub file_sha256: [u8; 32],
}

/// Compute SHA-256 hash over raw bytes.
pub fn hash_bytes(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().into()
}

/// Canonicalize DTLS certificate fingerprint (lowercase, colons removed, trimmed).
pub fn canonicalize_fingerprint(fp: &str) -> String {
    fp.to_lowercase().replace(':', "").trim().to_string()
}

/// Compute symmetric WebRTC channel binding from lexicographically sorted SDP DTLS fingerprints and session ID.
pub fn compute_webrtc_channel_binding(
    local_sdp_fingerprint: &str,
    remote_sdp_fingerprint: &str,
    session_id: &str,
) -> [u8; 32] {
    let fp1 = canonicalize_fingerprint(local_sdp_fingerprint);
    let fp2 = canonicalize_fingerprint(remote_sdp_fingerprint);
    let (first_fp, second_fp) = if fp1 <= fp2 { (fp1, fp2) } else { (fp2, fp1) };

    let mut hasher = Sha256::new();
    hasher.update(b"PLENUM-WEBRTC-CHANNEL-BINDING-V1\0");
    hasher.update(first_fp.as_bytes());
    hasher.update(second_fp.as_bytes());
    hasher.update(session_id.as_bytes());
    hasher.finalize().into()
}

/// Encode struct into deterministic CBOR bytes.
pub fn to_canonical_cbor<T: Serialize>(value: &T) -> Result<Vec<u8>, ProtocolError> {
    let mut buf = Vec::new();
    ciborium::into_writer(value, &mut buf)
        .map_err(|e| ProtocolError::Serialization(e.to_string()))?;
    Ok(buf)
}

/// Decode struct from deterministic CBOR bytes with canonical representation enforcement.
/// Rejects non-canonical representations (e.g. redundant nulls, non-sorted keys).
pub fn from_canonical_cbor<T: DeserializeOwned + Serialize + PartialEq>(
    bytes: &[u8],
) -> Result<T, ProtocolError> {
    let parsed: T = ciborium::from_reader(bytes)
        .map_err(|e| ProtocolError::Serialization(e.to_string()))?;

    let re_encoded = to_canonical_cbor(&parsed)?;
    if re_encoded != bytes {
        return Err(ProtocolError::Serialization(
            "non-canonical CBOR representation rejected".to_string(),
        ));
    }

    Ok(parsed)
}
