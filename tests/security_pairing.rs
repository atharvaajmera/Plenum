//! Integration and specification compliance tests for Phase 4:
//! Mutual QR + SAS Pairing Protocol, Low-Order Point Rejection, RFC 5869 HKDF Derivations,
//! Confirmation MAC Verification, Idempotent Persistence, and Privacy-Preserving Discovery.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use plenum::security::SecurityError;
use plenum::security::identity::DeviceIdentity;
use plenum::security::keystore::MockKeystore;
use plenum::security::pairing::{
    DISCOVERY_EPOCH_SECONDS, PAIRING_TRANSCRIPT_LEN, PairingQrPayload, build_pairing_transcript,
    commit_paired_device, compute_confirm_mac, compute_ephemeral_shared_secret,
    derive_discovery_key, derive_pairing_secret, derive_sas, execute_pairing_display_qr,
    execute_pairing_scan_qr, generate_discovery_token, verify_discovery_token,
};
use plenum::security::store::{TrustState, TrustStore};
use plenum::transport::{Transport, TransportError, TransportResult};
use x25519_dalek::EphemeralSecret;

struct TestTempDir(PathBuf);

impl TestTempDir {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("{}_{}", prefix, rand::random::<u64>()));
        fs::create_dir_all(&dir).expect("create_dir_all");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Bidirectional in-memory channel transport for pairing protocol tests.
struct PairingChannelTransport {
    tx: Sender<Vec<u8>>,
    rx: Receiver<Vec<u8>>,
    channel_binding: [u8; 32],
    closed: bool,
}

impl PairingChannelTransport {
    fn pair(channel_binding: [u8; 32]) -> (Self, Self) {
        let (tx_a, rx_b) = channel();
        let (tx_b, rx_a) = channel();
        (
            Self {
                tx: tx_a,
                rx: rx_a,
                channel_binding,
                closed: false,
            },
            Self {
                tx: tx_b,
                rx: rx_b,
                channel_binding,
                closed: false,
            },
        )
    }
}

impl Transport for PairingChannelTransport {
    fn send(&mut self, bytes: &[u8]) -> TransportResult<()> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        self.tx
            .send(bytes.to_vec())
            .map_err(|_| TransportError::Closed)
    }

    fn recv(&mut self) -> TransportResult<Option<Vec<u8>>> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        match self.rx.try_recv() {
            Ok(bytes) => Ok(Some(bytes)),
            Err(std::sync::mpsc::TryRecvError::Empty) => Ok(None),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.closed = true;
                Err(TransportError::Closed)
            }
        }
    }

    fn close(&mut self) -> TransportResult<()> {
        self.closed = true;
        Ok(())
    }

    fn is_closed(&self) -> bool {
        self.closed
    }

    fn channel_binding(&self) -> Option<[u8; 32]> {
        Some(self.channel_binding)
    }
}

// -------------------------------------------------------------------------------------------------
// 1. Low-Order Point Rejection & Canonical Transcript Tests
// -------------------------------------------------------------------------------------------------

#[test]
fn test_low_order_point_rejection_was_contributory() {
    let secret = EphemeralSecret::random_from_rng(rand::rngs::OsRng);

    // 1. Low-order point: all zeros (order 1 point on Curve25519)
    let low_order_zeros = [0x00u8; 32];
    let res_zeros = compute_ephemeral_shared_secret(secret, &low_order_zeros);
    assert!(
        res_zeros.is_err(),
        "All-zeros public key must be rejected by was_contributory()"
    );
    match res_zeros.unwrap_err() {
        SecurityError::NonContributoryKeyExchange => {}
        other => panic!("Expected NonContributoryKeyExchange, got: {other:?}"),
    }

    // 2. Low-order point: point of order 8 (u = 0x01, all other bytes 0)
    let secret2 = EphemeralSecret::random_from_rng(rand::rngs::OsRng);
    let mut low_order_eight = [0x00u8; 32];
    low_order_eight[0] = 0x01;
    let res_eight = compute_ephemeral_shared_secret(secret2, &low_order_eight);
    assert!(
        res_eight.is_err(),
        "Order 8 public key must be rejected by was_contributory()"
    );

    // 3. Valid contributory ephemeral key must succeed
    let secret3 = EphemeralSecret::random_from_rng(rand::rngs::OsRng);
    let peer_secret = EphemeralSecret::random_from_rng(rand::rngs::OsRng);
    let peer_pk = x25519_dalek::PublicKey::from(&peer_secret);
    let res_valid = compute_ephemeral_shared_secret(secret3, peer_pk.as_bytes());
    assert!(res_valid.is_ok(), "Valid ephemeral point must succeed");
}

#[test]
fn test_canonical_pairing_transcript_layout_and_len() {
    let session_id = [0x11u8; 16];
    let channel_binding = [0x22u8; 32];
    let nonce_a = [0x33u8; 32];
    let nonce_b = [0x44u8; 32];
    let ephemeral_pk_a = [0x55u8; 32];
    let ephemeral_pk_b = [0x66u8; 32];
    let identity_pk_a = [0x77u8; 32];
    let identity_pk_b = [0x88u8; 32];

    let transcript = build_pairing_transcript(
        &session_id,
        &channel_binding,
        &nonce_a,
        &nonce_b,
        &ephemeral_pk_a,
        &ephemeral_pk_b,
        &identity_pk_a,
        &identity_pk_b,
    );

    assert_eq!(transcript.len(), PAIRING_TRANSCRIPT_LEN);
    assert_eq!(transcript.len(), 240);

    // Verify slice positions match Section 4.1 exactly
    assert_eq!(&transcript[0..16], &session_id);
    assert_eq!(&transcript[16..48], &channel_binding);
    assert_eq!(&transcript[48..80], &nonce_a);
    assert_eq!(&transcript[80..112], &nonce_b);
    assert_eq!(&transcript[112..144], &ephemeral_pk_a);
    assert_eq!(&transcript[144..176], &ephemeral_pk_b);
    assert_eq!(&transcript[176..208], &identity_pk_a);
    assert_eq!(&transcript[208..240], &identity_pk_b);
}

// -------------------------------------------------------------------------------------------------
// 2. RFC 5869 HKDF Derivations & Confirmation MAC Tests
// -------------------------------------------------------------------------------------------------

#[test]
fn test_rfc5869_hkdf_derivations_and_confirm_mac() {
    let shared_secret = [0x42u8; 32];
    let transcript = vec![0x99u8; 240];

    // 1. Pairing secret derivation
    let pairing_secret1 = derive_pairing_secret(&shared_secret, &transcript).unwrap();
    let pairing_secret2 = derive_pairing_secret(&shared_secret, &transcript).unwrap();
    assert_eq!(
        pairing_secret1, pairing_secret2,
        "HKDF must be strictly deterministic"
    );

    // Altering transcript must change pairing secret
    let mut altered_transcript = transcript.clone();
    altered_transcript[0] ^= 0xFF;
    let pairing_secret_altered =
        derive_pairing_secret(&shared_secret, &altered_transcript).unwrap();
    assert_ne!(pairing_secret1, pairing_secret_altered);

    // 2. Key separation: discovery key must differ from pairing secret
    let discovery_key = derive_discovery_key(&pairing_secret1).unwrap();
    assert_ne!(discovery_key, pairing_secret1);

    // 3. Confirmation MAC: role separation between "A" and "B"
    let mac_a = compute_confirm_mac(&pairing_secret1, "A", &transcript).unwrap();
    let mac_b = compute_confirm_mac(&pairing_secret1, "B", &transcript).unwrap();
    assert_ne!(
        mac_a, mac_b,
        "Confirmation MAC must strictly separate role tags"
    );

    // Confirmation MAC must verify deterministically
    let mac_a_repeat = compute_confirm_mac(&pairing_secret1, "A", &transcript).unwrap();
    assert_eq!(mac_a, mac_a_repeat);

    // SAS derivation produces 6-digit formatted code
    let sas = derive_sas(&transcript).unwrap();
    assert_eq!(sas.len(), 7); // "123-456"
    assert_eq!(&sas[3..4], "-");
    let parts: Vec<&str> = sas.split('-').collect();
    assert_eq!(parts.len(), 2);
    assert!(parts[0].chars().all(|c| c.is_ascii_digit()));
    assert!(parts[1].chars().all(|c| c.is_ascii_digit()));
}

// -------------------------------------------------------------------------------------------------
// 3. Bearer QR Payload Serialization Tests
// -------------------------------------------------------------------------------------------------

#[test]
fn test_pairing_qr_payload_uri_roundtrip() {
    let payload = PairingQrPayload {
        session_id: [0x11u8; 16],
        nonce_a: [0x22u8; 32],
        identity_pk_a: [0x33u8; 32],
        ephemeral_pk_a: [0x44u8; 32],
        device_name: "Alice's Laptop (Work)".to_string(),
        rendezvous: "192.168.1.50:8080".to_string(),
    };

    let uri = payload.to_uri();
    assert!(uri.starts_with("plenum-pair://v1?"));

    let decoded = PairingQrPayload::from_uri(&uri).expect("decode URI");
    assert_eq!(payload, decoded);
}

// -------------------------------------------------------------------------------------------------
// 4. Full Mutual Pairing Roundtrip (Display QR + Scan QR) & Persistence
// -------------------------------------------------------------------------------------------------

#[test]
fn test_mutual_pairing_protocol_thread_handshake_and_tamper_rejection() {
    let alice_identity = DeviceIdentity::generate();
    let bob_identity = DeviceIdentity::generate();

    let temp_alice = TestTempDir::new("plenum_pair_alice_full");
    let temp_bob = TestTempDir::new("plenum_pair_bob_full");

    let keystore_alice = MockKeystore::new();
    let keystore_bob = MockKeystore::new();

    let mut store_alice = TrustStore::load_or_create(
        &temp_alice.path().join("trusted_devices.enc"),
        &keystore_alice,
    )
    .unwrap();
    let mut store_bob =
        TrustStore::load_or_create(&temp_bob.path().join("trusted_devices.enc"), &keystore_bob)
            .unwrap();

    let channel_binding = [0xAAu8; 32];
    let (mut alice_transport, mut bob_transport) = PairingChannelTransport::pair(channel_binding);

    let alice_id = alice_identity.clone();
    let bob_id = bob_identity.clone();

    // Channel for Alice to share her QR payload with Bob
    let (qr_tx, qr_rx) = channel();

    let alice_handle = thread::spawn(move || {
        execute_pairing_display_qr(
            &mut alice_transport,
            &alice_id,
            "Alice Pixel",
            "plenum.local:8080",
            channel_binding,
            |qr| {
                qr_tx.send(qr.clone()).unwrap();
            },
            |sas| {
                assert_eq!(sas.len(), 7);
                true // User clicks "Codes Match"
            },
            None,
        )
    });

    // Bob scans QR payload from the UI / channel
    let scanned_qr = qr_rx.recv().unwrap();

    let bob_success = execute_pairing_scan_qr(
        &mut bob_transport,
        &bob_id,
        "Bob iPhone",
        &scanned_qr,
        channel_binding,
        |sas| {
            assert_eq!(sas.len(), 7);
            true // User clicks "Codes Match"
        },
        None,
    )
    .unwrap();

    let alice_success = alice_handle.join().unwrap().unwrap();

    // 1. Both derived identical secrets and identical SAS codes!
    assert_eq!(alice_success.sas_code, bob_success.sas_code);
    assert_eq!(alice_success.pairing_secret, bob_success.pairing_secret);
    assert_eq!(alice_success.discovery_key, bob_success.discovery_key);

    // 2. Cryptographic peer details match
    assert_eq!(alice_success.peer_public_key, bob_identity.public_key());
    assert_eq!(alice_success.peer_device_name, "Bob iPhone");

    assert_eq!(bob_success.peer_public_key, alice_identity.public_key());
    assert_eq!(bob_success.peer_device_name, "Alice Pixel");

    // 3. Commit to persistent trust stores
    commit_paired_device(&mut store_alice, &keystore_alice, &alice_success).unwrap();
    commit_paired_device(&mut store_bob, &keystore_bob, &bob_success).unwrap();

    // Reload from disk to verify persistence
    let reloaded_alice = TrustStore::load_or_create(
        &temp_alice.path().join("trusted_devices.enc"),
        &keystore_alice,
    )
    .unwrap();
    let dev = reloaded_alice
        .get_device(&bob_identity.public_key())
        .unwrap();
    assert_eq!(dev.device_name, "Bob iPhone");
    assert_eq!(dev.trust_state, TrustState::Trusted);
    assert_eq!(dev.pairing_secret, bob_success.pairing_secret);
    assert_eq!(dev.discovery_key, bob_success.discovery_key);

    // 4. Idempotent Re-pairing: Re-pairing with updated device name updates record without duplicates
    let mut updated_alice_success = alice_success.clone();
    updated_alice_success.peer_device_name = "Bob iPhone Pro Max".to_string();
    commit_paired_device(&mut store_alice, &keystore_alice, &updated_alice_success).unwrap();

    let reloaded_alice_updated = TrustStore::load_or_create(
        &temp_alice.path().join("trusted_devices.enc"),
        &keystore_alice,
    )
    .unwrap();
    assert_eq!(reloaded_alice_updated.devices().len(), 1);
    let dev_updated = reloaded_alice_updated
        .get_device(&bob_identity.public_key())
        .unwrap();
    assert_eq!(dev_updated.device_name, "Bob iPhone Pro Max");
}

// -------------------------------------------------------------------------------------------------
// 5. Tampered Confirmation MAC Rejection Test
// -------------------------------------------------------------------------------------------------

#[test]
fn test_tampered_confirmation_mac_rejected_before_disk_commit() {
    let alice_identity = DeviceIdentity::generate();
    let mallory_identity = DeviceIdentity::generate();

    let channel_binding = [0xBBu8; 32];
    let (mut alice_transport, mut mallory_transport) =
        PairingChannelTransport::pair(channel_binding);

    let (qr_tx, qr_rx) = channel();

    // Alice runs display QR
    let alice_handle = thread::spawn(move || {
        execute_pairing_display_qr(
            &mut alice_transport,
            &alice_identity,
            "Alice",
            "lan:8080",
            channel_binding,
            |qr| {
                qr_tx.send(qr.clone()).unwrap();
            },
            |_| true,
            None,
        )
    });

    let scanned_qr = qr_rx.recv().unwrap();

    // Mallory manually executes Bob's role but tampers with confirm_mac in PairingConfirm
    let mallory_handle = thread::spawn(move || {
        let nonce_b = [0x55u8; 32];
        let ephemeral_secret_b = EphemeralSecret::random_from_rng(rand::rngs::OsRng);
        let ephemeral_pk_b = x25519_dalek::PublicKey::from(&ephemeral_secret_b);

        let shared_secret =
            compute_ephemeral_shared_secret(ephemeral_secret_b, &scanned_qr.ephemeral_pk_a)
                .unwrap();

        let transcript = build_pairing_transcript(
            &scanned_qr.session_id,
            &channel_binding,
            &scanned_qr.nonce_a,
            &nonce_b,
            &scanned_qr.ephemeral_pk_a,
            ephemeral_pk_b.as_bytes(),
            &scanned_qr.identity_pk_a,
            &mallory_identity.public_key(),
        );

        let mut bob_msg = Vec::new();
        bob_msg.extend_from_slice(plenum::security::pairing::DOMAIN_PAIRING_REQ);
        bob_msg.extend_from_slice(&transcript);
        let bob_sig = mallory_identity.sign(&bob_msg);

        let req = plenum::security::pairing::PairingRequest {
            nonce_b,
            bob_identity_pk: mallory_identity.public_key(),
            ephemeral_pk_b: *ephemeral_pk_b.as_bytes(),
            bob_device_name: "Mallory".to_string(),
            signature: bob_sig,
        };
        mallory_transport
            .send(
                &plenum::protocol::encode_packet(&plenum::protocol::Packet::new(
                    plenum::protocol::PacketType::PairingRequest,
                    0,
                    plenum::protocol::to_canonical_cbor(&req).unwrap(),
                ))
                .unwrap(),
            )
            .unwrap();

        // Receive Alice's PairingResponse
        let frame = loop {
            if let Some(f) = mallory_transport.recv().unwrap() {
                break f;
            }
            thread::sleep(std::time::Duration::from_millis(5));
        };
        let packet = plenum::protocol::parse_packet(&frame).unwrap();
        assert_eq!(
            packet.packet_type,
            plenum::protocol::PacketType::PairingResponse
        );

        // Receive Alice's PairingConfirm
        let confirm_frame = loop {
            if let Some(f) = mallory_transport.recv().unwrap() {
                break f;
            }
            thread::sleep(std::time::Duration::from_millis(5));
        };
        let confirm_packet = plenum::protocol::parse_packet(&confirm_frame).unwrap();
        assert_eq!(
            confirm_packet.packet_type,
            plenum::protocol::PacketType::PairingConfirm
        );

        // Mallory sends PairingConfirm with TAMPERED confirm_mac!
        let pairing_secret = derive_pairing_secret(&shared_secret, &transcript).unwrap();
        let mut tampered_mac = compute_confirm_mac(&pairing_secret, "B", &transcript).unwrap();
        tampered_mac[0] ^= 0xFF; // Injected bit flip!

        let bob_confirm = plenum::security::pairing::PairingConfirm {
            role: "B".to_string(),
            signature: mallory_identity.sign(b"PLENUM-PAIRING-ROLE-B"),
            confirm_mac: tampered_mac,
        };
        mallory_transport
            .send(
                &plenum::protocol::encode_packet(&plenum::protocol::Packet::new(
                    plenum::protocol::PacketType::PairingConfirm,
                    0,
                    plenum::protocol::to_canonical_cbor(&bob_confirm).unwrap(),
                ))
                .unwrap(),
            )
            .unwrap();
    });

    mallory_handle.join().unwrap();
    let alice_res = alice_handle.join().unwrap();

    assert!(
        alice_res.is_err(),
        "Alice must reject pairing because Mallory's confirm_mac is invalid"
    );
    match alice_res.unwrap_err() {
        SecurityError::ConfirmMacMismatch => {}
        other => panic!("Expected ConfirmMacMismatch, got: {other:?}"),
    }
}

// -------------------------------------------------------------------------------------------------
// 6. Privacy-Preserving Rotating Discovery Tokens
// -------------------------------------------------------------------------------------------------

#[test]
fn test_privacy_preserving_rotating_discovery_tokens_and_clock_skew() {
    let discovery_key = [0x77u8; 32];
    let base_time: u64 = 1729880000; // arbitrary timestamp

    // 1. Token generation is deterministic for the same epoch
    let token1 = generate_discovery_token(&discovery_key, base_time);
    let token2 = generate_discovery_token(&discovery_key, base_time + 10); // same 15-min epoch
    assert_eq!(token1, token2);

    // 2. Token verifies at current time
    assert!(verify_discovery_token(&discovery_key, &token1, base_time));

    // 3. Clock skew tolerance: +/- 1 epoch (900 seconds)
    // One epoch earlier
    assert!(verify_discovery_token(
        &discovery_key,
        &token1,
        base_time.saturating_add(DISCOVERY_EPOCH_SECONDS)
    ));
    // One epoch later
    assert!(verify_discovery_token(
        &discovery_key,
        &token1,
        base_time.saturating_sub(DISCOVERY_EPOCH_SECONDS)
    ));

    // 4. Beyond +/- 1 epoch: token expires and is rejected!
    let expired_future = base_time + (DISCOVERY_EPOCH_SECONDS * 2) + 1;
    assert!(
        !verify_discovery_token(&discovery_key, &token1, expired_future),
        "Token beyond clock skew window must be rejected"
    );

    let expired_past = base_time.saturating_sub((DISCOVERY_EPOCH_SECONDS * 2) + 1);
    assert!(
        !verify_discovery_token(&discovery_key, &token1, expired_past),
        "Stale token older than skew window must be rejected"
    );

    // 5. Wrong discovery key is rejected
    let wrong_discovery_key = [0x88u8; 32];
    assert!(!verify_discovery_token(
        &wrong_discovery_key,
        &token1,
        base_time
    ));
}
