use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;

use plenum::protocol::handshake::{
    HandshakeError, PromptDecision, ReceiverHandshakeConfig, ReceiverStreamValidator,
    SenderHandshakeConfig, SenderStreamHasher, execute_receiver_handshake,
    execute_sender_handshake,
};
use plenum::protocol::manifest::{
    DOMAIN_INIT, IdentityProofPacket, IdentityProofProposal, InitProposal, TransferFinish,
    compute_webrtc_channel_binding, from_canonical_cbor, to_canonical_cbor,
};
use plenum::protocol::packet::{Packet, PacketType};
use plenum::security::identity::DeviceIdentity;
use plenum::transport::{Transport, TransportError, TransportResult};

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

/// Bidirectional in-memory transport channel for zero-overhead, deterministic handshake testing.
struct ChannelTransport {
    tx: Sender<Vec<u8>>,
    rx: Receiver<Vec<u8>>,
    channel_binding: Option<[u8; 32]>,
    closed: bool,
}

impl ChannelTransport {
    fn pair(channel_binding: [u8; 32]) -> (Self, Self) {
        let (tx_a, rx_b) = channel();
        let (tx_b, rx_a) = channel();
        (
            Self {
                tx: tx_a,
                rx: rx_a,
                channel_binding: Some(channel_binding),
                closed: false,
            },
            Self {
                tx: tx_b,
                rx: rx_b,
                channel_binding: Some(channel_binding),
                closed: false,
            },
        )
    }
}

impl Transport for ChannelTransport {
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
        self.channel_binding
    }
}

// -------------------------------------------------------------------------------------------------
// 1. Canonical CBOR Encoding and Re-encoding Determinism Tests
// -------------------------------------------------------------------------------------------------

#[test]
fn test_canonical_cbor_determinism_and_unknown_field_rejection() {
    let transfer_id = [0x42u8; 16];
    let channel_binding = [0x55u8; 32];
    let sender_pk = [0xAAu8; 32];

    // Proposal without recipient
    let init1 = InitProposal::new(transfer_id, channel_binding, sender_pk, None);
    let bytes1 = to_canonical_cbor(&init1).expect("canonical serialize");
    let decoded1: InitProposal = from_canonical_cbor(&bytes1).expect("canonical deserialize");
    assert_eq!(init1, decoded1);

    // Proposal with recipient
    let recipient_pk = [0xBBu8; 32];
    let init2 = InitProposal::new(transfer_id, channel_binding, sender_pk, Some(recipient_pk));
    let bytes2 = to_canonical_cbor(&init2).expect("canonical serialize");
    let decoded2: InitProposal = from_canonical_cbor(&bytes2).expect("canonical deserialize");
    assert_eq!(init2, decoded2);

    // Ensure deterministic byte consistency: serializing twice produces byte-identical vectors
    let bytes2_repeat = to_canonical_cbor(&init2).expect("repeat serialize");
    assert_eq!(bytes2, bytes2_repeat);

    // Rejection of non-canonical / unknown fields (deny_unknown_fields enforcement)
    // Create a CBOR map with an unauthorized field "99": "malicious"
    let map_with_unknown = ciborium::value::Value::Map(vec![
        (
            ciborium::value::Value::Text("1".to_string()),
            ciborium::value::Value::Integer(3.into()),
        ),
        (
            ciborium::value::Value::Text("2".to_string()),
            ciborium::value::Value::Text(DOMAIN_INIT.to_string()),
        ),
        (
            ciborium::value::Value::Text("3".to_string()),
            ciborium::value::Value::Bytes(transfer_id.to_vec()),
        ),
        (
            ciborium::value::Value::Text("4".to_string()),
            ciborium::value::Value::Bytes(channel_binding.to_vec()),
        ),
        (
            ciborium::value::Value::Text("5".to_string()),
            ciborium::value::Value::Bytes(sender_pk.to_vec()),
        ),
        (
            ciborium::value::Value::Text("99".to_string()),
            ciborium::value::Value::Text("injected_field".to_string()),
        ),
    ]);
    let mut bad_cbor_bytes = Vec::new();
    ciborium::into_writer(&map_with_unknown, &mut bad_cbor_bytes).unwrap();

    let decode_attempt: Result<InitProposal, _> = from_canonical_cbor(&bad_cbor_bytes);
    assert!(
        decode_attempt.is_err(),
        "CBOR struct with unknown fields must be rejected by deny_unknown_fields"
    );
}

// -------------------------------------------------------------------------------------------------
// 2. Symmetric Channel Binding Derivation Tests
// -------------------------------------------------------------------------------------------------

#[test]
fn test_webrtc_channel_binding_symmetry_and_canonicalization() {
    let fp_alice = "4A:26:A1:DD:03:E2:CD:34:1B:07:90:E4:CB:4F:3D:20:8D:49:52:13:58:3B:54:3D:5F:44:D3:20:3E:76:8D:99";
    let fp_bob = "8B:11:F4:AA:99:34:CD:12:77:88:54:12:33:9A:BC:DE:F0:12:34:56:78:9A:BC:DE:F0:12:34:56:78:9A:BC:DE";
    let session_id = "ROOM-XYZ-789";

    // Regardless of which endpoint is caller/callee or local/remote, binding must be identical
    let binding_alice_perspective = compute_webrtc_channel_binding(fp_alice, fp_bob, session_id);
    let binding_bob_perspective = compute_webrtc_channel_binding(fp_bob, fp_alice, session_id);

    assert_eq!(
        binding_alice_perspective, binding_bob_perspective,
        "Channel binding must be perfectly symmetric"
    );

    // Canonicalization ignores case and colon delimiters
    let fp_alice_lowercase_no_colons = fp_alice.to_lowercase().replace(':', "");
    let binding_normalized =
        compute_webrtc_channel_binding(&fp_alice_lowercase_no_colons, fp_bob, session_id);
    assert_eq!(
        binding_alice_perspective, binding_normalized,
        "Fingerprint canonicalization must handle case and colon differences"
    );
}

// -------------------------------------------------------------------------------------------------
// 3. Stage 1 & Stage 2 Handshake: Normal Flow (Auto-Accept)
// -------------------------------------------------------------------------------------------------

#[test]
fn test_two_stage_handshake_normal_flow_auto_accept() {
    let alice_identity = DeviceIdentity::generate();
    let bob_identity = DeviceIdentity::generate();
    let temp_dir = TestTempDir::new("plenum_handshake_auto_accept");

    let channel_binding = [0x77u8; 32];
    let transfer_id = [0x11u8; 16];
    let file_size = 1024 * 1024; // 1 MB

    let (mut alice_transport, mut bob_transport) = ChannelTransport::pair(channel_binding);

    let bob_id_clone = bob_identity.clone();
    let temp_path = temp_dir.path().to_path_buf();

    // Spawn Bob (Receiver)
    let bob_handle = thread::spawn(move || {
        let mut config = ReceiverHandshakeConfig::new(&bob_id_clone, channel_binding, &temp_path);
        config.auto_accept = true;

        execute_receiver_handshake(
            &mut bob_transport,
            config,
            |_manifest, _sender_pk| PromptDecision::Accepted,
            None,
        )
    });

    // Run Alice (Sender)
    let alice_config = SenderHandshakeConfig {
        identity: &alice_identity,
        transfer_id,
        channel_binding,
        recipient_public_key: Some(bob_identity.public_key()),
        file_name: "test_document.pdf".to_string(),
        file_size,
        sender_name: "Alice's Laptop".to_string(),
    };

    let alice_result =
        execute_sender_handshake(&mut alice_transport, alice_config, None, None).unwrap();
    assert_eq!(alice_result.transfer_id, transfer_id);
    assert_eq!(alice_result.receiver_public_key, bob_identity.public_key());

    let bob_result = bob_handle.join().unwrap().unwrap();
    assert_eq!(bob_result.manifest.transfer_id, transfer_id);
    assert_eq!(bob_result.manifest.file_name, "test_document.pdf");
    assert_eq!(bob_result.manifest.file_size, file_size);
    assert_eq!(bob_result.sender_public_key, alice_identity.public_key());
}

// -------------------------------------------------------------------------------------------------
// 4. Stage 3 Prompt Confirmation with KeepAlive Pings
// -------------------------------------------------------------------------------------------------

#[test]
fn test_two_stage_handshake_manual_prompt_with_keepalive_and_accept() {
    let alice_identity = DeviceIdentity::generate();
    let bob_identity = DeviceIdentity::generate();
    let temp_dir = TestTempDir::new("plenum_handshake_prompt_accept");

    let channel_binding = [0x88u8; 32];
    let transfer_id = [0x22u8; 16];
    let file_size = 500_000;

    let (mut alice_transport, mut bob_transport) = ChannelTransport::pair(channel_binding);

    let bob_id_clone = bob_identity.clone();
    let temp_path = temp_dir.path().to_path_buf();

    // Bob uses manual prompt with short keepalive interval (30ms for testing)
    let bob_handle = thread::spawn(move || {
        let mut config = ReceiverHandshakeConfig::new(&bob_id_clone, channel_binding, &temp_path);
        config.auto_accept = false;
        config.keepalive_interval = Duration::from_millis(30);

        let mut iterations = 0;
        execute_receiver_handshake(
            &mut bob_transport,
            config,
            |_manifest, _sender_pk| {
                iterations += 1;
                if iterations < 4 {
                    PromptDecision::Pending
                } else {
                    PromptDecision::Accepted
                }
            },
            None,
        )
    });

    let keepalives_received = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let keepalive_counter = keepalives_received.clone();

    let alice_config = SenderHandshakeConfig {
        identity: &alice_identity,
        transfer_id,
        channel_binding,
        recipient_public_key: Some(bob_identity.public_key()),
        file_name: "manual_approval.zip".to_string(),
        file_size,
        sender_name: "Alice's Phone".to_string(),
    };

    let mut on_keepalive = move || {
        keepalive_counter.fetch_add(1, Ordering::Relaxed);
    };

    let alice_result = execute_sender_handshake(
        &mut alice_transport,
        alice_config,
        None,
        Some(&mut on_keepalive),
    )
    .unwrap();

    assert_eq!(alice_result.transfer_id, transfer_id);
    let bob_result = bob_handle.join().unwrap().unwrap();
    assert_eq!(bob_result.manifest.transfer_id, transfer_id);
    assert!(
        keepalives_received.load(Ordering::Relaxed) >= 1,
        "KeepAlive pings must be sent during prompt decision delays"
    );
}

// -------------------------------------------------------------------------------------------------
// 5. Stage 3 User Decline: Sender Must Abort and NOT Stream Data
// -------------------------------------------------------------------------------------------------

#[test]
fn test_two_stage_handshake_manual_prompt_decline() {
    let alice_identity = DeviceIdentity::generate();
    let bob_identity = DeviceIdentity::generate();
    let temp_dir = TestTempDir::new("plenum_handshake_prompt_decline");

    let channel_binding = [0x99u8; 32];
    let transfer_id = [0x33u8; 16];
    let file_size = 120_000;

    let (mut alice_transport, mut bob_transport) = ChannelTransport::pair(channel_binding);

    let bob_id_clone = bob_identity.clone();
    let temp_path = temp_dir.path().to_path_buf();

    // Bob explicitly declines
    let bob_handle = thread::spawn(move || {
        let mut config = ReceiverHandshakeConfig::new(&bob_id_clone, channel_binding, &temp_path);
        config.auto_accept = false;

        execute_receiver_handshake(
            &mut bob_transport,
            config,
            |_manifest, _sender_pk| PromptDecision::Declined,
            None,
        )
    });

    let alice_config = SenderHandshakeConfig {
        identity: &alice_identity,
        transfer_id,
        channel_binding,
        recipient_public_key: Some(bob_identity.public_key()),
        file_name: "secret.key".to_string(),
        file_size,
        sender_name: "Alice".to_string(),
    };

    let alice_res = execute_sender_handshake(&mut alice_transport, alice_config, None, None);
    assert!(alice_res.is_err(), "Sender must abort on Decline");
    match alice_res.unwrap_err() {
        HandshakeError::Declined(reason) => assert_eq!(reason, "UserDeclined"),
        other => panic!("Expected HandshakeError::Declined, got: {other:?}"),
    }

    let bob_res = bob_handle.join().unwrap();
    assert!(bob_res.is_err());
}

// -------------------------------------------------------------------------------------------------
// 6. Pre-flight Free Space Check: Declines InsufficientStorage
// -------------------------------------------------------------------------------------------------

#[test]
fn test_two_stage_handshake_insufficient_storage_preflight_decline() {
    let alice_identity = DeviceIdentity::generate();
    let bob_identity = DeviceIdentity::generate();
    let temp_dir = TestTempDir::new("plenum_handshake_insufficient_space");

    let channel_binding = [0xAAu8; 32];
    let transfer_id = [0x44u8; 16];
    // Declare an astronomical file size (1 Exabyte) that is guaranteed to exceed disk capacity
    let exorbitant_file_size = 1_000_000_000_000_000_000u64;

    let (mut alice_transport, mut bob_transport) = ChannelTransport::pair(channel_binding);

    let bob_id_clone = bob_identity.clone();
    let temp_path = temp_dir.path().to_path_buf();

    let bob_handle = thread::spawn(move || {
        let mut config = ReceiverHandshakeConfig::new(&bob_id_clone, channel_binding, &temp_path);
        config.auto_accept = true;

        execute_receiver_handshake(
            &mut bob_transport,
            config,
            |_manifest, _sender_pk| PromptDecision::Accepted,
            None,
        )
    });

    let alice_config = SenderHandshakeConfig {
        identity: &alice_identity,
        transfer_id,
        channel_binding,
        recipient_public_key: Some(bob_identity.public_key()),
        file_name: "huge_archive.iso".to_string(),
        file_size: exorbitant_file_size,
        sender_name: "Alice".to_string(),
    };

    let alice_res = execute_sender_handshake(&mut alice_transport, alice_config, None, None);
    assert!(
        alice_res.is_err(),
        "Sender must receive Decline when receiver space is insufficient"
    );
    match alice_res.unwrap_err() {
        HandshakeError::Declined(reason) => assert_eq!(reason, "InsufficientStorage"),
        other => panic!("Expected InsufficientStorage decline, got: {other:?}"),
    }

    let bob_res = bob_handle.join().unwrap();
    assert!(bob_res.is_err());
    match bob_res.unwrap_err() {
        HandshakeError::InsufficientStorage { required, .. } => {
            assert!(required >= exorbitant_file_size);
        }
        other => panic!("Expected InsufficientStorage, got: {other:?}"),
    }
}

// -------------------------------------------------------------------------------------------------
// 7. Manifest 10-Second Timeout Enforcement
// -------------------------------------------------------------------------------------------------

#[test]
fn test_two_stage_handshake_manifest_timeout() {
    let bob_identity = DeviceIdentity::generate();
    let temp_dir = TestTempDir::new("plenum_handshake_manifest_timeout");
    let channel_binding = [0xBBu8; 32];
    let transfer_id = [0x55u8; 16];

    let (mut alice_transport, mut bob_transport) = ChannelTransport::pair(channel_binding);

    let bob_id_clone = bob_identity.clone();
    let temp_path = temp_dir.path().to_path_buf();

    // Bob configured with short manifest timeout (50ms)
    let bob_handle = thread::spawn(move || {
        let mut config = ReceiverHandshakeConfig::new(&bob_id_clone, channel_binding, &temp_path);
        config.manifest_timeout = Duration::from_millis(50);
        config.auto_accept = true;

        execute_receiver_handshake(
            &mut bob_transport,
            config,
            |_manifest, _sender_pk| PromptDecision::Accepted,
            None,
        )
    });

    // Alice sends Start (InitProposal), then deliberately does NOT send DataHeader
    let proposal = InitProposal::new(transfer_id, channel_binding, [0x01u8; 32], None);
    let start_pkt = Packet::new(PacketType::Start, 0, to_canonical_cbor(&proposal).unwrap());
    alice_transport
        .send(&plenum::protocol::encode_packet(&start_pkt).unwrap())
        .unwrap();

    let bob_res = bob_handle.join().unwrap();
    assert!(bob_res.is_err());
    match bob_res.unwrap_err() {
        HandshakeError::ManifestTimeout => {}
        other => panic!("Expected ManifestTimeout, got: {other:?}"),
    }
}

// -------------------------------------------------------------------------------------------------
// 8. Attacker Mitigation: Local Reconstruction Rejects Tampered Proof
// -------------------------------------------------------------------------------------------------

#[test]
fn test_attacker_tampered_identity_proof_rejected_by_local_reconstruction() {
    let alice_identity = DeviceIdentity::generate();
    let mallory_identity = DeviceIdentity::generate();

    let channel_binding = [0xCCu8; 32];
    let transfer_id = [0x66u8; 16];

    let (mut alice_transport, mut mallory_transport) = ChannelTransport::pair(channel_binding);

    // Mallory acts as receiver and tries to spoof or sign a mismatched proposal
    let mallory_handle = thread::spawn(move || {
        // Wait for Start packet from Alice
        let frame = loop {
            if let Some(f) = mallory_transport.recv().unwrap() {
                break f;
            }
            thread::sleep(Duration::from_millis(5));
        };
        let packet = plenum::protocol::parse_packet(&frame).unwrap();
        assert_eq!(packet.packet_type, PacketType::Start);

        // Mallory signs an altered channel binding or fake proposal hash
        let altered_proposal = IdentityProofProposal::new(
            [0x99u8; 32], // fake proposal hash
            [0x00u8; 32],
            [0xEEu8; 32], // altered channel binding!
            mallory_identity.public_key(),
        );
        let altered_cbor = to_canonical_cbor(&altered_proposal).unwrap();
        let forged_sig = mallory_identity.sign(&altered_cbor);

        let proof_pkt = IdentityProofPacket {
            receiver_public_key: mallory_identity.public_key(),
            signature: forged_sig,
        };
        let proof_cbor = to_canonical_cbor(&proof_pkt).unwrap();
        mallory_transport
            .send(
                &plenum::protocol::encode_packet(&Packet::new(
                    PacketType::IdentityProof,
                    0,
                    proof_cbor,
                ))
                .unwrap(),
            )
            .unwrap();
    });

    let alice_config = SenderHandshakeConfig {
        identity: &alice_identity,
        transfer_id,
        channel_binding,
        recipient_public_key: None,
        file_name: "test.txt".to_string(),
        file_size: 100,
        sender_name: "Alice".to_string(),
    };

    let alice_res = execute_sender_handshake(&mut alice_transport, alice_config, None, None);
    mallory_handle.join().unwrap();

    assert!(
        alice_res.is_err(),
        "Alice must reject IdentityProof because local reconstruction will not match Mallory's signature"
    );
    match alice_res.unwrap_err() {
        HandshakeError::Security(_) => {}
        other => panic!("Expected signature verification security error, got: {other:?}"),
    }
}

// -------------------------------------------------------------------------------------------------
// 9. Directed vs Undirected Receive Mode Gating
// -------------------------------------------------------------------------------------------------

#[test]
fn test_directed_transfer_recipient_key_validation_and_rejection() {
    let alice_identity = DeviceIdentity::generate();
    let bob_identity = DeviceIdentity::generate();
    let charlie_identity = DeviceIdentity::generate();
    let temp_dir = TestTempDir::new("plenum_directed_transfer");

    let channel_binding = [0xDDu8; 32];
    let transfer_id = [0x77u8; 16];

    // Case A: Alice sends to Charlie's key, but Bob receives -> Bob rejects NotAddressedToMe
    let (mut alice_transport, mut bob_transport) = ChannelTransport::pair(channel_binding);
    let bob_id_clone = bob_identity.clone();
    let temp_path = temp_dir.path().to_path_buf();

    let bob_handle = thread::spawn(move || {
        let mut config = ReceiverHandshakeConfig::new(&bob_id_clone, channel_binding, &temp_path);
        config.auto_accept = true;

        execute_receiver_handshake(
            &mut bob_transport,
            config,
            |_manifest, _sender_pk| PromptDecision::Accepted,
            None,
        )
    });

    // Alice addresses transfer to Charlie's public key
    let proposal = InitProposal::new(
        transfer_id,
        channel_binding,
        alice_identity.public_key(),
        Some(charlie_identity.public_key()),
    );
    let start_pkt = Packet::new(PacketType::Start, 0, to_canonical_cbor(&proposal).unwrap());
    alice_transport
        .send(&plenum::protocol::encode_packet(&start_pkt).unwrap())
        .unwrap();

    let bob_res = bob_handle.join().unwrap();
    assert!(bob_res.is_err());
    match bob_res.unwrap_err() {
        HandshakeError::NotAddressedToMe => {}
        other => panic!("Expected NotAddressedToMe, got: {other:?}"),
    }
}

#[test]
fn test_directed_only_receiver_mode_rejects_undirected_proposal() {
    let alice_identity = DeviceIdentity::generate();
    let bob_identity = DeviceIdentity::generate();
    let temp_dir = TestTempDir::new("plenum_directed_only");

    let channel_binding = [0xEEu8; 32];
    let transfer_id = [0x88u8; 16];

    let (mut alice_transport, mut bob_transport) = ChannelTransport::pair(channel_binding);
    let bob_id_clone = bob_identity.clone();
    let temp_path = temp_dir.path().to_path_buf();

    // Bob has directed_only: true
    let bob_handle = thread::spawn(move || {
        let mut config = ReceiverHandshakeConfig::new(&bob_id_clone, channel_binding, &temp_path);
        config.directed_only = true;
        config.auto_accept = true;

        execute_receiver_handshake(
            &mut bob_transport,
            config,
            |_manifest, _sender_pk| PromptDecision::Accepted,
            None,
        )
    });

    // Alice sends undirected proposal (recipient_public_key: None)
    let proposal = InitProposal::new(
        transfer_id,
        channel_binding,
        alice_identity.public_key(),
        None,
    );
    let start_pkt = Packet::new(PacketType::Start, 0, to_canonical_cbor(&proposal).unwrap());
    alice_transport
        .send(&plenum::protocol::encode_packet(&start_pkt).unwrap())
        .unwrap();

    let bob_res = bob_handle.join().unwrap();
    assert!(bob_res.is_err());
    match bob_res.unwrap_err() {
        HandshakeError::DirectedOnlyRejected => {}
        other => panic!("Expected DirectedOnlyRejected, got: {other:?}"),
    }
}

// -------------------------------------------------------------------------------------------------
// 10. Revocation Check
// -------------------------------------------------------------------------------------------------

#[test]
fn test_revoked_sender_key_rejected() {
    let alice_identity = DeviceIdentity::generate();
    let bob_identity = DeviceIdentity::generate();
    let temp_dir = TestTempDir::new("plenum_revoked_sender");

    let channel_binding = [0xFFu8; 32];
    let transfer_id = [0x99u8; 16];

    let (mut alice_transport, mut bob_transport) = ChannelTransport::pair(channel_binding);
    let bob_id_clone = bob_identity.clone();
    let temp_path = temp_dir.path().to_path_buf();

    let revoked_alice_pk = [alice_identity.public_key()];

    // Bob has Alice on his revocation list
    let bob_handle = thread::spawn(move || {
        let mut config = ReceiverHandshakeConfig::new(&bob_id_clone, channel_binding, &temp_path);
        config.revoked_keys = &revoked_alice_pk;
        config.auto_accept = true;

        execute_receiver_handshake(
            &mut bob_transport,
            config,
            |_manifest, _sender_pk| PromptDecision::Accepted,
            None,
        )
    });

    let proposal = InitProposal::new(
        transfer_id,
        channel_binding,
        alice_identity.public_key(),
        None,
    );
    let start_pkt = Packet::new(PacketType::Start, 0, to_canonical_cbor(&proposal).unwrap());
    alice_transport
        .send(&plenum::protocol::encode_packet(&start_pkt).unwrap())
        .unwrap();

    let bob_res = bob_handle.join().unwrap();
    assert!(bob_res.is_err());
    match bob_res.unwrap_err() {
        HandshakeError::SenderRevoked => {}
        other => panic!("Expected SenderRevoked, got: {other:?}"),
    }
}

// -------------------------------------------------------------------------------------------------
// 11. Streaming: Byte Capping, Chunk Offset Validation, and Deferred Checksum
// -------------------------------------------------------------------------------------------------

#[test]
fn test_streaming_byte_cap_enforcement_and_chunk_range_validation() {
    let transfer_id = [0x55u8; 16];
    let file_size: u64 = 100;

    let mut validator = ReceiverStreamValidator::new(transfer_id, file_size);

    // Valid chunks
    assert!(validator.validate_and_record_chunk(0, &[1u8; 40]).is_ok());
    assert_eq!(validator.bytes_received, 40);

    assert!(validator.validate_and_record_chunk(40, &[2u8; 40]).is_ok());
    assert_eq!(validator.bytes_received, 80);

    // Chunk range exceeds declared file size (offset 80 + len 25 = 105 > 100)
    let chunk_beyond_err = validator.validate_and_record_chunk(80, &[3u8; 25]);
    assert!(chunk_beyond_err.is_err());
    match chunk_beyond_err.unwrap_err() {
        HandshakeError::ChunkBeyondFileSize {
            offset,
            len,
            file_size: sz,
        } => {
            assert_eq!(offset, 80);
            assert_eq!(len, 25);
            assert_eq!(sz, 100);
        }
        other => panic!("Expected ChunkBeyondFileSize, got: {other:?}"),
    }

    // Remaining valid 20 bytes
    assert!(validator.validate_and_record_chunk(80, &[3u8; 20]).is_ok());
    assert_eq!(validator.bytes_received, 100);

    // Any further bytes must violate the byte cap
    let cap_err = validator.validate_and_record_chunk(100, &[4u8; 1]);
    assert!(cap_err.is_err());
    match cap_err.unwrap_err() {
        HandshakeError::ChunkBeyondFileSize { .. } => {}
        HandshakeError::ByteCapExceeded { .. } => {}
        other => panic!("Expected cap or range error, got: {other:?}"),
    }
}

#[test]
fn test_deferred_finish_checksum_verification_and_tamper_detection() {
    let transfer_id = [0x66u8; 16];
    let file_data = b"THE QUICK BROWN FOX JUMPS OVER THE LAZY DOG";
    let file_size = file_data.len() as u64;

    // Sender computes hash on-the-fly
    let mut sender_hasher = SenderStreamHasher::new(transfer_id);
    sender_hasher.update(&file_data[..20]);
    sender_hasher.update(&file_data[20..]);
    let finish_pkt = sender_hasher.build_finish_packet().unwrap();

    // Receiver validates chunks and finish packet
    let mut receiver_validator = ReceiverStreamValidator::new(transfer_id, file_size);
    receiver_validator
        .validate_and_record_chunk(0, &file_data[..20])
        .unwrap();
    receiver_validator
        .validate_and_record_chunk(20, &file_data[20..])
        .unwrap();

    // Matching finish verifies successfully
    assert!(
        receiver_validator
            .verify_finish(&finish_pkt.payload)
            .is_ok()
    );

    // Tampered finish payload (corrupted checksum) must be rejected
    let mut bad_finish: TransferFinish = from_canonical_cbor(&finish_pkt.payload).unwrap();
    bad_finish.file_sha256[0] ^= 0xFF;
    let bad_finish_cbor = to_canonical_cbor(&bad_finish).unwrap();

    let tampered_res = receiver_validator.verify_finish(&bad_finish_cbor);
    assert!(tampered_res.is_err());
    match tampered_res.unwrap_err() {
        HandshakeError::ChecksumMismatch { expected, actual } => {
            assert_ne!(expected, actual);
        }
        other => panic!("Expected ChecksumMismatch, got: {other:?}"),
    }

    // Tampered transfer ID in finish must be rejected
    let mut wrong_id_finish = bad_finish;
    wrong_id_finish.transfer_id = [0x99u8; 16];
    let wrong_id_cbor = to_canonical_cbor(&wrong_id_finish).unwrap();
    assert!(receiver_validator.verify_finish(&wrong_id_cbor).is_err());
}
