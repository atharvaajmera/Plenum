//! Mutual QR + SAS Pairing Protocol and Privacy-Preserving Discovery.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use subtle::ConstantTimeEq;
use x25519_dalek::{EphemeralSecret, PublicKey as X25519PublicKey};

use crate::protocol::encoder::encode_packet;
use crate::protocol::manifest::{from_canonical_cbor, to_canonical_cbor};
use crate::protocol::packet::{Packet, PacketType};
use crate::protocol::parser::parse_packet;
use crate::security::error::SecurityError;
use crate::security::identity::DeviceIdentity;
use crate::security::keystore::KeystoreProvider;
use crate::security::store::{TrustDeviceRecord, TrustState, TrustStore};
use crate::transport::Transport;

pub const DOMAIN_PAIRING_REQ: &[u8] = b"PLENUM-PAIRING-REQ-V1\0";
pub const DOMAIN_PAIRING_RESP: &[u8] = b"PLENUM-PAIRING-RESP-V1\0";
pub const LABEL_PAIRING_SECRET: &[u8] = b"PLENUM-PAIRING-SECRET-V1\0";
pub const LABEL_CONFIRM_MAC: &[u8] = b"PLENUM-PAIRING-CONFIRM-MAC-V1\0";
pub const LABEL_DISCOVERY_TOKEN: &[u8] = b"PLENUM-DISCOVERY-TOKEN-V1\0";
pub const LABEL_SAS: &[u8] = b"PLENUM-SAS-V1\0";

pub const PAIRING_TRANSCRIPT_LEN: usize = 16 + (32 * 7); // 240 bytes
pub const DISCOVERY_EPOCH_SECONDS: u64 = 900; // 15 minutes

/// device A -> Alice, device B -> Bob.
/// Single-use bearer QR payload displayed by Device A.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PairingQrPayload {
    pub session_id: [u8; 16],
    pub nonce_a: [u8; 32],
    pub identity_pk_a: [u8; 32],
    pub ephemeral_pk_a: [u8; 32],
    pub device_name: String,
    pub rendezvous: String,
}

impl PairingQrPayload {
    pub fn to_uri(&self) -> String {
        format!(
            "plenum-pair://v1?sid={}&na={}&idpk={}&epk={}&name={}&rz={}",
            hex_encode(&self.session_id),
            hex_encode(&self.nonce_a),
            hex_encode(&self.identity_pk_a),
            hex_encode(&self.ephemeral_pk_a),
            urlencoding_encode(&self.device_name),
            urlencoding_encode(&self.rendezvous)
        )
    }

    pub fn from_uri(uri: &str) -> Result<Self, SecurityError> {
        let trimmed = uri.trim();
        let query_str = if let Some(idx) = trimmed.find('?') {
            &trimmed[idx + 1..]
        } else {
            return Err(SecurityError::Serialization(
                "missing query parameters in pairing URI".into(),
            ));
        };

        let mut sid = None;
        let mut na = None;
        let mut idpk = None;
        let mut epk = None;
        let mut name = None;
        let mut rz = None;

        for pair in query_str.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                match k {
                    "sid" => sid = hex_decode_16(v),
                    "na" => na = hex_decode_32(v),
                    "idpk" => idpk = hex_decode_32(v),
                    "epk" => epk = hex_decode_32(v),
                    "name" => name = Some(urlencoding_decode(v)),
                    "rz" => rz = Some(urlencoding_decode(v)),
                    _ => {}
                }
            }
        }

        match (sid, na, idpk, epk, name, rz) {
            (Some(s), Some(n), Some(id), Some(ep), Some(nm), Some(r)) => Ok(Self {
                session_id: s,
                nonce_a: n,
                identity_pk_a: id,
                ephemeral_pk_a: ep,
                device_name: nm,
                rendezvous: r,
            }),
            _ => Err(SecurityError::Serialization(
                "incomplete pairing URI payload".into(),
            )),
        }
    }
}

/// Transmitted in `PacketType::PairingRequest` by Device B.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PairingRequest {
    #[serde(rename = "1", with = "serde_bytes")]
    pub nonce_b: [u8; 32],
    #[serde(rename = "2", with = "serde_bytes")]
    pub bob_identity_pk: [u8; 32],
    #[serde(rename = "3", with = "serde_bytes")]
    pub ephemeral_pk_b: [u8; 32],
    #[serde(rename = "4")]
    pub bob_device_name: String,
    #[serde(rename = "5", with = "serde_bytes")]
    pub signature: [u8; 64],
}

/// Transmitted in `PacketType::PairingResponse` by Device A.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PairingResponse {
    #[serde(rename = "1")]
    pub alice_device_name: String,
    #[serde(rename = "2", with = "serde_bytes")]
    pub signature: [u8; 64],
}

/// Transmitted in `PacketType::PairingConfirm` by both peers after SAS verification.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PairingConfirm {
    #[serde(rename = "1")]
    pub role: String, // "A" or "B"
    #[serde(rename = "2", with = "serde_bytes")]
    pub signature: [u8; 64],
    #[serde(rename = "3", with = "serde_bytes")]
    pub confirm_mac: [u8; 32],
}

/// Evaluates the canonical 240-byte pairing transcript.
#[allow(clippy::too_many_arguments)]
pub fn build_pairing_transcript(
    session_id: &[u8; 16],
    channel_binding: &[u8; 32],
    nonce_a: &[u8; 32],
    nonce_b: &[u8; 32],
    ephemeral_pk_a: &[u8; 32],
    ephemeral_pk_b: &[u8; 32],
    identity_pk_a: &[u8; 32],
    identity_pk_b: &[u8; 32],
) -> Vec<u8> {
    let mut transcript = Vec::with_capacity(PAIRING_TRANSCRIPT_LEN);
    transcript.extend_from_slice(session_id);
    transcript.extend_from_slice(channel_binding);
    transcript.extend_from_slice(nonce_a);
    transcript.extend_from_slice(nonce_b);
    transcript.extend_from_slice(ephemeral_pk_a);
    transcript.extend_from_slice(ephemeral_pk_b);
    transcript.extend_from_slice(identity_pk_a);
    transcript.extend_from_slice(identity_pk_b);
    transcript
}

/// Computes the Diffie-Hellman ephemeral shared secret and rejects non-contributory points.
pub fn compute_ephemeral_shared_secret(
    ephemeral_secret: EphemeralSecret,
    peer_ephemeral_bytes: &[u8; 32],
) -> Result<[u8; 32], SecurityError> {
    let peer_pk = X25519PublicKey::from(*peer_ephemeral_bytes);
    let shared = ephemeral_secret.diffie_hellman(&peer_pk);
    if !shared.was_contributory() {
        return Err(SecurityError::NonContributoryKeyExchange);
    }
    Ok(*shared.as_bytes())
}

/// Derives the 6-digit numeric Short Authentication String (SAS).
pub fn derive_sas(transcript: &[u8]) -> Result<String, SecurityError> {
    let hk = Hkdf::<Sha256>::new(None, transcript);
    let mut sas_bytes = [0u8; 4];
    hk.expand(LABEL_SAS, &mut sas_bytes)
        .map_err(|e| SecurityError::Serialization(e.to_string()))?;
    let sas_num = u32::from_be_bytes(sas_bytes) % 1_000_000;
    Ok(format!("{:03}-{:03}", sas_num / 1000, sas_num % 1000))
}

/// Derives the long-term `pairing_secret` using RFC 5869 HKDF:
/// `IKM = shared_secret`, `salt = None`, `info = LABEL_PAIRING_SECRET || transcript`.
pub fn derive_pairing_secret(
    shared_secret: &[u8; 32],
    transcript: &[u8],
) -> Result<[u8; 32], SecurityError> {
    let hk = Hkdf::<Sha256>::new(None, shared_secret);
    let mut info = Vec::with_capacity(LABEL_PAIRING_SECRET.len() + transcript.len());
    info.extend_from_slice(LABEL_PAIRING_SECRET);
    info.extend_from_slice(transcript);

    let mut pairing_secret = [0u8; 32];
    hk.expand(&info, &mut pairing_secret)
        .map_err(|e| SecurityError::Serialization(e.to_string()))?;
    Ok(pairing_secret)
}

/// Computes the mutual confirmation MAC for a specific role ("A" or "B").
pub fn compute_confirm_mac(
    pairing_secret: &[u8; 32],
    role: &str,
    transcript: &[u8],
) -> Result<[u8; 32], SecurityError> {
    let mut confirm_mac_key = [0u8; 32];
    let hk_confirm = Hkdf::<Sha256>::new(None, pairing_secret);
    hk_confirm
        .expand(LABEL_CONFIRM_MAC, &mut confirm_mac_key)
        .map_err(|e| SecurityError::Serialization(e.to_string()))?;

    let mut mac = Hmac::<Sha256>::new_from_slice(&confirm_mac_key)
        .map_err(|e| SecurityError::Serialization(e.to_string()))?;
    mac.update(role.as_bytes());
    mac.update(transcript);
    Ok(mac.finalize().into_bytes().into())
}

/// Derives the separate `discovery_key` from the pairing secret.
pub fn derive_discovery_key(pairing_secret: &[u8; 32]) -> Result<[u8; 32], SecurityError> {
    let mut discovery_key = [0u8; 32];
    let hk_disc = Hkdf::<Sha256>::new(None, pairing_secret);
    hk_disc
        .expand(LABEL_DISCOVERY_TOKEN, &mut discovery_key)
        .map_err(|e| SecurityError::Serialization(e.to_string()))?;
    Ok(discovery_key)
}

/// Generates a 16-byte rotating discovery token for a specific UNIX timestamp.
pub fn generate_discovery_token(discovery_key: &[u8; 32], unix_timestamp: u64) -> [u8; 16] {
    let epoch = unix_timestamp / DISCOVERY_EPOCH_SECONDS;
    let mut mac = Hmac::<Sha256>::new_from_slice(discovery_key).unwrap();
    mac.update(&epoch.to_be_bytes());
    let full_mac = mac.finalize().into_bytes();
    let mut token = [0u8; 16];
    token.copy_from_slice(&full_mac[..16]);
    token
}

/// Verifies an incoming discovery token against a discovery key, accepting clock skew of +/- 1 epoch.
/// Comparisons are performed in constant time.
pub fn verify_discovery_token(
    discovery_key: &[u8; 32],
    incoming_token: &[u8; 16],
    current_timestamp: u64,
) -> bool {
    let current_epoch = current_timestamp / DISCOVERY_EPOCH_SECONDS;
    let epochs = [
        current_epoch.saturating_sub(1),
        current_epoch,
        current_epoch.saturating_add(1),
    ];

    let mut matched: subtle::Choice = 0.into();
    for epoch in epochs {
        let mut mac = Hmac::<Sha256>::new_from_slice(discovery_key).unwrap();
        mac.update(&epoch.to_be_bytes());
        let candidate = mac.finalize().into_bytes();
        let candidate_token: &[u8; 16] = candidate[..16].try_into().unwrap();
        matched |= candidate_token.ct_eq(incoming_token);
    }

    matched.into()
}

/// Result of a completed pairing session.
#[derive(Debug, Clone)]
pub struct PairingSuccess {
    pub peer_device_id: String,
    pub peer_device_name: String,
    pub peer_public_key: [u8; 32],
    pub pairing_secret: [u8; 32],
    pub discovery_key: [u8; 32],
    pub sas_code: String,
}

/// Executes the QR displaying side of mutual pairing (Device A).
#[allow(clippy::too_many_arguments)]
pub fn execute_pairing_display_qr<
    T: Transport,
    F: FnOnce(&str) -> bool,
    Q: FnOnce(&PairingQrPayload),
>(
    transport: &mut T,
    local_identity: &DeviceIdentity,
    local_device_name: &str,
    rendezvous_info: &str,
    channel_binding: [u8; 32],
    on_qr_ready: Q,
    user_sas_confirmation: F,
    cancel_flag: Option<&AtomicBool>,
) -> Result<PairingSuccess, SecurityError> {
    if let Some(flag) = cancel_flag
        && flag.load(Ordering::Relaxed)
    {
        return Err(SecurityError::InvalidPairingState("cancelled".into()));
    }

    // 1. Generate session parameters and ephemeral keypair
    let mut session_id = [0u8; 16];
    let mut nonce_a = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut session_id);
    rand::rngs::OsRng.fill_bytes(&mut nonce_a);

    let ephemeral_secret_a = EphemeralSecret::random_from_rng(rand::rngs::OsRng);
    let ephemeral_pk_a = X25519PublicKey::from(&ephemeral_secret_a);

    let qr_payload = PairingQrPayload {
        session_id,
        nonce_a,
        identity_pk_a: local_identity.public_key(),
        ephemeral_pk_a: *ephemeral_pk_a.as_bytes(),
        device_name: local_device_name.to_string(),
        rendezvous: rendezvous_info.to_string(),
    };

    // Immediately notify UI/caller with QR payload so it can be displayed
    on_qr_ready(&qr_payload);

    // 2. Wait for PairingRequest from Bob
    let req_deadline = Instant::now() + Duration::from_secs(60);
    let mut pairing_req: Option<PairingRequest> = None;

    while pairing_req.is_none() {
        if let Some(flag) = cancel_flag
            && flag.load(Ordering::Relaxed)
        {
            return Err(SecurityError::InvalidPairingState("cancelled".into()));
        }
        if Instant::now() >= req_deadline {
            return Err(SecurityError::PairingTimeout);
        }

        match transport
            .recv()
            .map_err(|e| SecurityError::Io(e.to_string()))?
        {
            Some(frame) => {
                let packet = parse_packet(&frame)
                    .map_err(|e| SecurityError::Serialization(e.to_string()))?;
                if packet.packet_type == PacketType::PairingRequest {
                    let req: PairingRequest = from_canonical_cbor(&packet.payload)
                        .map_err(|e| SecurityError::Serialization(e.to_string()))?;
                    pairing_req = Some(req);
                }
            }
            None => thread::sleep(Duration::from_millis(15)),
        }
    }

    let req = pairing_req.unwrap();

    // 3. Compute Ephemeral DH and enforce low-order point rejection
    let shared_secret = compute_ephemeral_shared_secret(ephemeral_secret_a, &req.ephemeral_pk_b)?;

    // 4. Construct canonical transcript and verify Bob's signature
    let transcript = build_pairing_transcript(
        &session_id,
        &channel_binding,
        &nonce_a,
        &req.nonce_b,
        ephemeral_pk_a.as_bytes(),
        &req.ephemeral_pk_b,
        &local_identity.public_key(),
        &req.bob_identity_pk,
    );

    let mut bob_msg = Vec::with_capacity(DOMAIN_PAIRING_REQ.len() + transcript.len());
    bob_msg.extend_from_slice(DOMAIN_PAIRING_REQ);
    bob_msg.extend_from_slice(&transcript);

    DeviceIdentity::verify_strict(&req.bob_identity_pk, &bob_msg, &req.signature)?;

    // 5. Send PairingResponse
    let mut alice_msg = Vec::with_capacity(DOMAIN_PAIRING_RESP.len() + transcript.len());
    alice_msg.extend_from_slice(DOMAIN_PAIRING_RESP);
    alice_msg.extend_from_slice(&transcript);
    let alice_sig = local_identity.sign(&alice_msg);

    let response = PairingResponse {
        alice_device_name: local_device_name.to_string(),
        signature: alice_sig,
    };
    let response_cbor =
        to_canonical_cbor(&response).map_err(|e| SecurityError::Serialization(e.to_string()))?;
    transport
        .send(
            &encode_packet(&Packet::new(PacketType::PairingResponse, 0, response_cbor))
                .map_err(|e| SecurityError::Serialization(e.to_string()))?,
        )
        .map_err(|e| SecurityError::Io(e.to_string()))?;

    // 6. Derive SAS and request user confirmation
    let sas_code = derive_sas(&transcript)?;
    if !user_sas_confirmation(&sas_code) {
        return Err(SecurityError::PairingDeclined(
            "user reported SAS code mismatch".into(),
        ));
    }

    // 7. Derive secrets and confirmation MACs
    let pairing_secret = derive_pairing_secret(&shared_secret, &transcript)?;
    let alice_confirm_mac = compute_confirm_mac(&pairing_secret, "A", &transcript)?;
    let alice_role_sig = local_identity.sign(b"PLENUM-PAIRING-ROLE-A");

    let alice_confirm = PairingConfirm {
        role: "A".to_string(),
        signature: alice_role_sig,
        confirm_mac: alice_confirm_mac,
    };
    let confirm_cbor = to_canonical_cbor(&alice_confirm)
        .map_err(|e| SecurityError::Serialization(e.to_string()))?;
    transport
        .send(
            &encode_packet(&Packet::new(PacketType::PairingConfirm, 0, confirm_cbor))
                .map_err(|e| SecurityError::Serialization(e.to_string()))?,
        )
        .map_err(|e| SecurityError::Io(e.to_string()))?;

    // 8. Receive device B's PairingConfirm
    let confirm_deadline = Instant::now() + Duration::from_secs(30);
    let mut bob_confirm: Option<PairingConfirm> = None;

    while bob_confirm.is_none() {
        if let Some(flag) = cancel_flag
            && flag.load(Ordering::Relaxed)
        {
            return Err(SecurityError::InvalidPairingState("cancelled".into()));
        }
        if Instant::now() >= confirm_deadline {
            return Err(SecurityError::PairingTimeout);
        }

        match transport
            .recv()
            .map_err(|e| SecurityError::Io(e.to_string()))?
        {
            Some(frame) => {
                let packet = parse_packet(&frame)
                    .map_err(|e| SecurityError::Serialization(e.to_string()))?;
                if packet.packet_type == PacketType::PairingConfirm {
                    let confirm: PairingConfirm = from_canonical_cbor(&packet.payload)
                        .map_err(|e| SecurityError::Serialization(e.to_string()))?;
                    bob_confirm = Some(confirm);
                }
            }
            None => thread::sleep(Duration::from_millis(15)),
        }
    }

    let b_confirm = bob_confirm.unwrap();
    if b_confirm.role != "B" {
        return Err(SecurityError::InvalidPairingState(
            "invalid role in peer confirm".into(),
        ));
    }

    // Verify device B's role signature strictly
    DeviceIdentity::verify_strict(
        &req.bob_identity_pk,
        b"PLENUM-PAIRING-ROLE-B",
        &b_confirm.signature,
    )?;

    // Verify device B's confirmation MAC in constant time
    let expected_bob_mac = compute_confirm_mac(&pairing_secret, "B", &transcript)?;
    if b_confirm.confirm_mac.ct_eq(&expected_bob_mac).unwrap_u8() != 1 {
        return Err(SecurityError::ConfirmMacMismatch);
    }

    // 9. Derive discovery key
    let discovery_key = derive_discovery_key(&pairing_secret)?;
    let peer_device_id = bs58::encode(&req.bob_identity_pk).into_string();

    Ok(PairingSuccess {
        peer_device_id,
        peer_device_name: req.bob_device_name,
        peer_public_key: req.bob_identity_pk,
        pairing_secret,
        discovery_key,
        sas_code,
    })
}

/// Executes the QR scanning side of mutual pairing (Device B).
pub fn execute_pairing_scan_qr<T: Transport, F: FnOnce(&str) -> bool>(
    transport: &mut T,
    local_identity: &DeviceIdentity,
    local_device_name: &str,
    qr_payload: &PairingQrPayload,
    channel_binding: [u8; 32],
    user_sas_confirmation: F,
    cancel_flag: Option<&AtomicBool>,
) -> Result<PairingSuccess, SecurityError> {
    if let Some(flag) = cancel_flag
        && flag.load(Ordering::Relaxed)
    {
        return Err(SecurityError::InvalidPairingState("cancelled".into()));
    }

    // 1. Generate Nonce B and Ephemeral Keypair B
    let mut nonce_b = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut nonce_b);

    let ephemeral_secret_b = EphemeralSecret::random_from_rng(rand::rngs::OsRng);
    let ephemeral_pk_b = X25519PublicKey::from(&ephemeral_secret_b);

    // 2. Compute Ephemeral DH and enforce low-order point rejection
    let shared_secret =
        compute_ephemeral_shared_secret(ephemeral_secret_b, &qr_payload.ephemeral_pk_a)?;

    // 3. Construct canonical transcript and sign PairingRequest
    let transcript = build_pairing_transcript(
        &qr_payload.session_id,
        &channel_binding,
        &qr_payload.nonce_a,
        &nonce_b,
        &qr_payload.ephemeral_pk_a,
        ephemeral_pk_b.as_bytes(),
        &qr_payload.identity_pk_a,
        &local_identity.public_key(),
    );

    let mut bob_msg = Vec::with_capacity(DOMAIN_PAIRING_REQ.len() + transcript.len());
    bob_msg.extend_from_slice(DOMAIN_PAIRING_REQ);
    bob_msg.extend_from_slice(&transcript);
    let bob_sig = local_identity.sign(&bob_msg);

    let request = PairingRequest {
        nonce_b,
        bob_identity_pk: local_identity.public_key(),
        ephemeral_pk_b: *ephemeral_pk_b.as_bytes(),
        bob_device_name: local_device_name.to_string(),
        signature: bob_sig,
    };
    let request_cbor =
        to_canonical_cbor(&request).map_err(|e| SecurityError::Serialization(e.to_string()))?;
    transport
        .send(
            &encode_packet(&Packet::new(PacketType::PairingRequest, 0, request_cbor))
                .map_err(|e| SecurityError::Serialization(e.to_string()))?,
        )
        .map_err(|e| SecurityError::Io(e.to_string()))?;

    // 4. Wait for PairingResponse from device A.
    let resp_deadline = Instant::now() + Duration::from_secs(60);
    let mut pairing_resp: Option<PairingResponse> = None;

    while pairing_resp.is_none() {
        if let Some(flag) = cancel_flag
            && flag.load(Ordering::Relaxed)
        {
            return Err(SecurityError::InvalidPairingState("cancelled".into()));
        }
        if Instant::now() >= resp_deadline {
            return Err(SecurityError::PairingTimeout);
        }

        match transport
            .recv()
            .map_err(|e| SecurityError::Io(e.to_string()))?
        {
            Some(frame) => {
                let packet = parse_packet(&frame)
                    .map_err(|e| SecurityError::Serialization(e.to_string()))?;
                if packet.packet_type == PacketType::PairingResponse {
                    let resp: PairingResponse = from_canonical_cbor(&packet.payload)
                        .map_err(|e| SecurityError::Serialization(e.to_string()))?;
                    pairing_resp = Some(resp);
                }
            }
            None => thread::sleep(Duration::from_millis(15)),
        }
    }

    let resp = pairing_resp.unwrap();

    // 5. Verify Alice's signature strictly
    let mut alice_msg = Vec::with_capacity(DOMAIN_PAIRING_RESP.len() + transcript.len());
    alice_msg.extend_from_slice(DOMAIN_PAIRING_RESP);
    alice_msg.extend_from_slice(&transcript);
    DeviceIdentity::verify_strict(&qr_payload.identity_pk_a, &alice_msg, &resp.signature)?;

    // 6. Derive SAS and request user confirmation
    let sas_code = derive_sas(&transcript)?;
    if !user_sas_confirmation(&sas_code) {
        return Err(SecurityError::PairingDeclined(
            "user reported SAS code mismatch".into(),
        ));
    }

    // 7. Derive secrets and confirmation MACs
    let pairing_secret = derive_pairing_secret(&shared_secret, &transcript)?;
    let bob_confirm_mac = compute_confirm_mac(&pairing_secret, "B", &transcript)?;
    let bob_role_sig = local_identity.sign(b"PLENUM-PAIRING-ROLE-B");

    let bob_confirm = PairingConfirm {
        role: "B".to_string(),
        signature: bob_role_sig,
        confirm_mac: bob_confirm_mac,
    };
    let confirm_cbor =
        to_canonical_cbor(&bob_confirm).map_err(|e| SecurityError::Serialization(e.to_string()))?;
    transport
        .send(
            &encode_packet(&Packet::new(PacketType::PairingConfirm, 0, confirm_cbor))
                .map_err(|e| SecurityError::Serialization(e.to_string()))?,
        )
        .map_err(|e| SecurityError::Io(e.to_string()))?;

    // 8. Receive Alice's PairingConfirm
    let confirm_deadline = Instant::now() + Duration::from_secs(30);
    let mut alice_confirm: Option<PairingConfirm> = None;

    while alice_confirm.is_none() {
        if let Some(flag) = cancel_flag
            && flag.load(Ordering::Relaxed)
        {
            return Err(SecurityError::InvalidPairingState("cancelled".into()));
        }
        if Instant::now() >= confirm_deadline {
            return Err(SecurityError::PairingTimeout);
        }

        match transport
            .recv()
            .map_err(|e| SecurityError::Io(e.to_string()))?
        {
            Some(frame) => {
                let packet = parse_packet(&frame)
                    .map_err(|e| SecurityError::Serialization(e.to_string()))?;
                if packet.packet_type == PacketType::PairingConfirm {
                    let confirm: PairingConfirm = from_canonical_cbor(&packet.payload)
                        .map_err(|e| SecurityError::Serialization(e.to_string()))?;
                    alice_confirm = Some(confirm);
                }
            }
            None => thread::sleep(Duration::from_millis(15)),
        }
    }

    let a_confirm = alice_confirm.unwrap();
    if a_confirm.role != "A" {
        return Err(SecurityError::InvalidPairingState(
            "invalid role in peer confirm".into(),
        ));
    }

    // Verify Alice's role signature strictly
    DeviceIdentity::verify_strict(
        &qr_payload.identity_pk_a,
        b"PLENUM-PAIRING-ROLE-A",
        &a_confirm.signature,
    )?;

    // Verify Alice's confirmation MAC in constant time
    let expected_alice_mac = compute_confirm_mac(&pairing_secret, "A", &transcript)?;
    if a_confirm.confirm_mac.ct_eq(&expected_alice_mac).unwrap_u8() != 1 {
        return Err(SecurityError::ConfirmMacMismatch);
    }

    // 9. Derive discovery key
    let discovery_key = derive_discovery_key(&pairing_secret)?;
    let peer_device_id = bs58::encode(&qr_payload.identity_pk_a).into_string();

    Ok(PairingSuccess {
        peer_device_id,
        peer_device_name: resp.alice_device_name,
        peer_public_key: qr_payload.identity_pk_a,
        pairing_secret,
        discovery_key,
        sas_code,
    })
}

/// Helper to persist the newly paired peer idempotently into the encrypted trust store.
pub fn commit_paired_device(
    trust_store: &mut TrustStore,
    keystore: &dyn KeystoreProvider,
    success: &PairingSuccess,
) -> Result<(), SecurityError> {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        .to_string();

    let record = TrustDeviceRecord {
        device_id: success.peer_device_id.clone(),
        device_name: success.peer_device_name.clone(),
        public_key: success.peer_public_key,
        pairing_secret: success.pairing_secret,
        discovery_key: success.discovery_key,
        trust_state: TrustState::Trusted,
        auto_accept: false, // false by default
        created_at: now_secs.clone(),
        last_seen: Some(now_secs),
    };

    trust_store.upsert_device(record);
    trust_store.save(keystore)?;
    Ok(())
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{:02x}", b));
    }
    s
}

fn hex_decode_16(s: &str) -> Option<[u8; 16]> {
    let bytes = hex_decode(s)?;
    bytes.try_into().ok()
}

fn hex_decode_32(s: &str) -> Option<[u8; 32]> {
    let bytes = hex_decode(s)?;
    bytes.try_into().ok()
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

fn urlencoding_encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

fn urlencoding_decode(s: &str) -> String {
    url::form_urlencoded::parse(s.as_bytes())
        .map(|(k, _)| k.into_owned())
        .next()
        .unwrap_or_default()
}
