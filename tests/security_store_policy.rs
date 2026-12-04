//! Integration and specification compliance tests for Phase 3:
//! AEAD-Encrypted Trust Store, Monotonic Counter Rollback Protection, Reinstall Invariants,
//! Defensive Path Handling, Atomic Non-Replacing File Moves, and Centralized Policy Engine.

use std::fs;
use std::path::{Path, PathBuf};

use plenum::security::error::SecurityError;
use plenum::security::keystore::{KeystoreProvider, MockKeystore};
use plenum::security::policy::{
    PeerBadge, PolicyConfig, PolicyDecision, PolicyEngine, atomic_non_replacing_move,
    create_temp_part_file, validate_filename,
};
use plenum::security::store::{
    CleartextHeader, STORE_FORMAT_VERSION, STORE_MAGIC, TrustDeviceRecord, TrustState, TrustStore,
};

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

// -------------------------------------------------------------------------------------------------
// 1. AEAD Trust Store: Cleartext Header & Persistence Roundtrip
// -------------------------------------------------------------------------------------------------

#[test]
fn test_cleartext_header_encode_and_parse_roundtrip() {
    let header = CleartextHeader {
        magic: *STORE_MAGIC,
        version: STORE_FORMAT_VERSION,
        monotonic_counter: 42,
        updated_at: "2026-10-25T20:00:00Z".to_string(),
        nonce: [0x77u8; 12],
    };

    let encoded = header.encode();
    let (parsed, len) = CleartextHeader::parse(&encoded).expect("parse header");
    assert_eq!(encoded.len(), len);
    assert_eq!(header, parsed);

    let aad = header.compute_aad();
    assert!(aad.starts_with(STORE_MAGIC));
    assert!(aad.ends_with(b"2026-10-25T20:00:00Z"));
}

#[test]
fn test_trust_store_load_or_create_and_device_roundtrip() {
    let temp_dir = TestTempDir::new("plenum_store_roundtrip");
    let store_path = temp_dir.path().join("trusted_devices.enc");
    let keystore = MockKeystore::new();

    // 1. First launch: file does not exist. Must initialize with counter = keystore_counter + 1 = 1
    let mut store =
        TrustStore::load_or_create(&store_path, &keystore).expect("load_or_create missing");
    assert_eq!(store.monotonic_counter(), 1);
    assert_eq!(keystore.get_monotonic_counter().unwrap(), Some(1));
    assert!(store_path.exists());
    assert_eq!(store.devices().len(), 0);

    // 2. Add device records
    let pk_alice = [0x11u8; 32];
    let record = TrustDeviceRecord {
        device_id: "DeviceAlice123".to_string(),
        device_name: "Alice's Laptop".to_string(),
        public_key: pk_alice,
        pairing_secret: [0x22u8; 32],
        discovery_key: [0x33u8; 32],
        trust_state: TrustState::Trusted,
        auto_accept: true,
        created_at: "1729880000".to_string(),
        last_seen: Some("1729885000".to_string()),
    };
    store.upsert_device(record.clone());
    assert_eq!(store.devices().len(), 1);

    // Save advances counter to 2
    store.save(&keystore).expect("save store");
    assert_eq!(store.monotonic_counter(), 2);
    assert_eq!(keystore.get_monotonic_counter().unwrap(), Some(2));

    // 3. Reload from disk
    let reloaded = TrustStore::load_or_create(&store_path, &keystore).expect("reload store");
    assert_eq!(reloaded.monotonic_counter(), 2);
    assert_eq!(reloaded.devices().len(), 1);

    let dev = reloaded.get_device(&pk_alice).expect("device found");
    assert_eq!(dev.device_name, "Alice's Laptop");
    assert_eq!(dev.trust_state, TrustState::Trusted);
    assert!(dev.auto_accept);

    // 4. Revocation and tombstone
    let mut store_rev = reloaded;
    store_rev.revoke_device(&pk_alice, "lost_device");
    store_rev.save(&keystore).expect("save revoked");
    assert!(store_rev.is_revoked(&pk_alice));

    let reloaded_rev =
        TrustStore::load_or_create(&store_path, &keystore).expect("reload after revocation");
    assert!(reloaded_rev.is_revoked(&pk_alice));
}

// -------------------------------------------------------------------------------------------------
// 2. Reinstall & Counter Advance Invariant
// -------------------------------------------------------------------------------------------------

#[test]
fn test_reinstall_counter_advance_invariant_never_resets() {
    let temp_dir = TestTempDir::new("plenum_store_reinstall");
    let store_path = temp_dir.path().join("trusted_devices.enc");

    // Keystore already has counter = 40 from prior app lifecycle
    let keystore = MockKeystore::new();
    keystore.set_monotonic_counter(40).unwrap();

    // Store file does not exist (simulating iOS app reinstall where Keychain survives)
    let store =
        TrustStore::load_or_create(&store_path, &keystore).expect("reinstall load_or_create");

    // Invariant: Counter is monotonically advanced to keystore_counter + 1 = 41 (NEVER reset to 1!)
    assert_eq!(
        store.monotonic_counter(),
        41,
        "Fresh store must initialize counter at keystore_counter + 1"
    );
    assert_eq!(
        keystore.get_monotonic_counter().unwrap(),
        Some(41),
        "Keystore counter must be updated to new advance counter"
    );
}

// -------------------------------------------------------------------------------------------------
// 3. Rollback Protection and Corrupt File Quarantine
// -------------------------------------------------------------------------------------------------

#[test]
fn test_rollback_detection_quarantines_stale_backup() {
    let temp_dir = TestTempDir::new("plenum_store_rollback");
    let store_path = temp_dir.path().join("trusted_devices.enc");
    let keystore = MockKeystore::new();

    // 1. Create store with counter 1 and save
    let mut store = TrustStore::load_or_create(&store_path, &keystore).unwrap();
    assert_eq!(store.monotonic_counter(), 1);

    // Save advances to counter 2
    store.save(&keystore).unwrap();
    assert_eq!(store.monotonic_counter(), 2);

    // Stash the valid store file at counter 2
    let counter_2_bytes = fs::read(&store_path).unwrap();

    // Now advance store to counter 3, 4, 5
    store.save(&keystore).unwrap(); // counter 3
    store.save(&keystore).unwrap(); // counter 4
    store.save(&keystore).unwrap(); // counter 5
    assert_eq!(keystore.get_monotonic_counter().unwrap(), Some(5));

    // 2. Attacker restores the old counter 2 file
    fs::write(&store_path, &counter_2_bytes).unwrap();

    // 3. Attempting to load the rolled-back store must fail and quarantine
    let load_res = TrustStore::load_or_create(&store_path, &keystore);
    assert!(load_res.is_err(), "Rollback store must be rejected");
    match load_res.unwrap_err() {
        SecurityError::RollbackTrustStore { expected, found } => {
            assert_eq!(expected, 5);
            assert_eq!(found, 2);
        }
        other => panic!("Expected RollbackTrustStore, got: {other:?}"),
    }

    // Original file must be quarantined (renamed to .corrupt.<timestamp>)
    assert!(
        !store_path.exists(),
        "Rolled back file must be moved to quarantine"
    );
    let mut corrupt_files = 0;
    for entry in fs::read_dir(temp_dir.path()).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("trusted_devices.enc.corrupt.") {
            corrupt_files += 1;
        }
    }
    assert_eq!(corrupt_files, 1, "Exactly one quarantined file expected");
}

#[test]
fn test_header_tampering_fails_aead_and_quarantines() {
    let temp_dir = TestTempDir::new("plenum_store_tamper_header");
    let store_path = temp_dir.path().join("trusted_devices.enc");
    let keystore = MockKeystore::new();

    let mut store = TrustStore::load_or_create(&store_path, &keystore).unwrap();
    store.save(&keystore).unwrap(); // counter 2

    let mut file_bytes = fs::read(&store_path).unwrap();

    // Attacker modifies cleartext counter from 2 to 999 to defeat rollback check
    file_bytes[8..16].copy_from_slice(&999u64.to_be_bytes());
    fs::write(&store_path, &file_bytes).unwrap();

    // Decryption must fail because AAD binds the cleartext monotonic counter!
    let load_res = TrustStore::load_or_create(&store_path, &keystore);
    assert!(
        load_res.is_err(),
        "Header tampering must fail AEAD tag check"
    );
    match load_res.unwrap_err() {
        SecurityError::CorruptTrustStore(msg) => {
            assert!(msg.contains("AEAD tag verification or decryption failed"));
        }
        other => panic!("Expected CorruptTrustStore, got: {other:?}"),
    }

    // Must be quarantined
    assert!(!store_path.exists());
}

#[test]
fn test_ciphertext_tampering_fails_aead_and_quarantines() {
    let temp_dir = TestTempDir::new("plenum_store_tamper_ciphertext");
    let store_path = temp_dir.path().join("trusted_devices.enc");
    let keystore = MockKeystore::new();

    let mut store = TrustStore::load_or_create(&store_path, &keystore).unwrap();
    store.save(&keystore).unwrap();

    let mut file_bytes = fs::read(&store_path).unwrap();
    // Corrupt last byte (auth tag)
    let len = file_bytes.len();
    file_bytes[len - 1] ^= 0xFF;
    fs::write(&store_path, &file_bytes).unwrap();

    let load_res = TrustStore::load_or_create(&store_path, &keystore);
    assert!(load_res.is_err());
    assert!(!store_path.exists());
}

// -------------------------------------------------------------------------------------------------
// 4. Strict Filename Validation (Defensive Path Handling)
// -------------------------------------------------------------------------------------------------

#[test]
fn test_strict_filename_validation_rules() {
    // Valid filenames
    assert!(validate_filename("photo.jpg").is_ok());
    assert!(validate_filename("document.pdf").is_ok());
    assert!(validate_filename("my_archive (1).tar.gz").is_ok());
    assert!(validate_filename("Report-2026_Final.docx").is_ok());

    // Empty and relative path segments
    assert!(validate_filename("").is_err());
    assert!(validate_filename(".").is_err());
    assert!(validate_filename("..").is_err());

    // Trailing dots and spaces
    assert!(validate_filename("file.txt.").is_err());
    assert!(validate_filename("file.txt ").is_err());
    assert!(validate_filename("photo.jpg...").is_err());

    // NTFS Alternate Data Streams
    assert!(validate_filename("innocent.txt:hidden.exe").is_err());

    // Path separators and traversal
    assert!(validate_filename("dir/file.txt").is_err());
    assert!(validate_filename("dir\\file.txt").is_err());
    assert!(validate_filename("file\0null.txt").is_err());

    // Windows reserved device stems (including with extensions and superscript digits)
    assert!(validate_filename("con").is_err());
    assert!(validate_filename("con.txt").is_err());
    assert!(validate_filename("PRN.pdf").is_err());
    assert!(validate_filename("aux.tar.gz").is_err());
    assert!(validate_filename("NUL.dat").is_err());
    assert!(validate_filename("com1.png").is_err());
    assert!(validate_filename("lpt9.bin").is_err());
    assert!(validate_filename("CONIN$.txt").is_err());
    assert!(validate_filename("COM¹.txt").is_err());
    assert!(validate_filename("lpt³.doc").is_err());

    // Unicode Bidi Override characters
    assert!(validate_filename("report\u{202E}cod.exe").is_err()); // RLO
    assert!(validate_filename("test\u{202A}name.txt").is_err()); // LRE
    assert!(validate_filename("sample\u{2066}test.pdf").is_err()); // LRI

    // Non-NFC Unicode (e + combining acute accent vs precomposed e with acute)
    let non_nfc_filename = "cafe\u{0301}.txt"; // NFD (decomposed)
    assert!(
        validate_filename(non_nfc_filename).is_err(),
        "Decomposed NFD filename must be rejected"
    );
    let nfc_filename = "café.txt"; // NFC (precomposed)
    assert!(validate_filename(nfc_filename).is_ok());
}

// -------------------------------------------------------------------------------------------------
// 5. Safe Temp Part File & Atomic Non-Replacing Move
// -------------------------------------------------------------------------------------------------

#[test]
fn test_safe_temp_part_file_creation() {
    let temp_dir = TestTempDir::new("plenum_temp_part");
    let (file, path) = create_temp_part_file(temp_dir.path()).expect("create temp part file");
    assert!(path.exists());
    let filename = path.file_name().unwrap().to_string_lossy();
    assert!(filename.starts_with(".plenum_tmp_"));
    assert!(filename.ends_with(".part"));
    drop(file);
}

#[test]
fn test_atomic_non_replacing_move_and_collision_counter() {
    let temp_dir = TestTempDir::new("plenum_atomic_move");
    let target_dir = temp_dir.path().join("downloads");
    fs::create_dir_all(&target_dir).unwrap();

    // 1. Move to non-existing destination
    let (_tmp1, path1) = create_temp_part_file(&target_dir).unwrap();
    fs::write(&path1, b"Payload 1").unwrap();
    let final_dest1 =
        atomic_non_replacing_move(&path1, &target_dir, "document.pdf").expect("first move");
    assert_eq!(final_dest1, target_dir.join("document.pdf"));
    assert_eq!(fs::read(&final_dest1).unwrap(), b"Payload 1");
    assert!(!path1.exists(), "Temp file must be unlinked/moved");

    // 2. Move identical name again: collision must append (1)
    let (_tmp2, path2) = create_temp_part_file(&target_dir).unwrap();
    fs::write(&path2, b"Payload 2").unwrap();
    let final_dest2 =
        atomic_non_replacing_move(&path2, &target_dir, "document.pdf").expect("collision move 1");
    assert_eq!(final_dest2, target_dir.join("document (1).pdf"));
    assert_eq!(fs::read(&final_dest2).unwrap(), b"Payload 2");

    // Original file must NOT have been overwritten!
    assert_eq!(fs::read(&final_dest1).unwrap(), b"Payload 1");

    // 3. Move identical name a third time: collision must append (2)
    let (_tmp3, path3) = create_temp_part_file(&target_dir).unwrap();
    fs::write(&path3, b"Payload 3").unwrap();
    let final_dest3 =
        atomic_non_replacing_move(&path3, &target_dir, "document.pdf").expect("collision move 2");
    assert_eq!(final_dest3, target_dir.join("document (2).pdf"));
    assert_eq!(fs::read(&final_dest3).unwrap(), b"Payload 3");
}

// -------------------------------------------------------------------------------------------------
// 6. Centralized Policy Engine & Quota Matrix
// -------------------------------------------------------------------------------------------------

#[test]
fn test_policy_engine_matrix_and_quotas() {
    let temp_dir = TestTempDir::new("plenum_policy_engine");
    let target_dir = temp_dir.path();

    let config = PolicyConfig {
        max_auto_accept_size: 100_000_000,      // 100 MB
        max_transfers_per_min: 2,               // small for testing
        max_global_bytes_per_hour: 200_000_000, // 200 MB
        ..Default::default()
    };

    let engine = PolicyEngine::new(config);
    let peer_a = [0xAAu8; 32];

    // Case 1: Bad signature -> Drop
    let res = engine.evaluate(
        &peer_a,
        1000,
        "test.txt",
        true,
        false, // bad signature
        Some(TrustState::Trusted),
        true,
        target_dir,
    );
    assert_eq!(
        res.unwrap(),
        PolicyDecision::Drop {
            reason: "InvalidSignature".to_string()
        }
    );

    // Case 2: Channel mismatch -> Drop
    let res = engine.evaluate(
        &peer_a,
        1000,
        "test.txt",
        false, // channel mismatch
        true,
        Some(TrustState::Trusted),
        true,
        target_dir,
    );
    assert_eq!(
        res.unwrap(),
        PolicyDecision::Drop {
            reason: "ChannelMismatch".to_string()
        }
    );

    // Case 3: Revoked peer -> Drop
    let res = engine.evaluate(
        &peer_a,
        1000,
        "test.txt",
        true,
        true,
        Some(TrustState::Revoked),
        true,
        target_dir,
    );
    assert_eq!(
        res.unwrap(),
        PolicyDecision::Drop {
            reason: "PeerRevoked".to_string()
        }
    );

    // Case 4: Free space check failure -> Decline InsufficientStorage
    let exorbitant_size = 1_000_000_000_000_000_000u64; // 1 Exabyte
    let res = engine.evaluate(
        &peer_a,
        exorbitant_size,
        "huge.iso",
        true,
        true,
        Some(TrustState::Trusted),
        true,
        target_dir,
    );
    assert_eq!(
        res.unwrap(),
        PolicyDecision::Decline {
            reason: "InsufficientStorage".to_string()
        }
    );

    // Case 5: Paired peer with auto-accept ON within limits -> AutoAccept
    let res1 = engine.evaluate(
        &peer_a,
        50_000_000,
        "doc1.pdf",
        true,
        true,
        Some(TrustState::Trusted),
        true,
        target_dir,
    );
    assert_eq!(res1.unwrap(), PolicyDecision::AutoAccept);

    // Second transfer within limits -> AutoAccept
    let res2 = engine.evaluate(
        &peer_a,
        50_000_000,
        "doc2.pdf",
        true,
        true,
        Some(TrustState::Trusted),
        true,
        target_dir,
    );
    assert_eq!(res2.unwrap(), PolicyDecision::AutoAccept);

    // Third transfer exceeds per-peer rate limit (2/min) -> PromptUser (QuotaExceeded)
    let res3 = engine.evaluate(
        &peer_a,
        1000,
        "doc3.pdf",
        true,
        true,
        Some(TrustState::Trusted),
        true,
        target_dir,
    );
    assert_eq!(
        res3.unwrap(),
        PolicyDecision::PromptUser {
            reason: "QuotaExceeded".to_string(),
            badge: PeerBadge::SavedDevice,
        }
    );

    // Case 6: Paired peer with auto-accept OFF -> PromptUser
    let peer_b = [0xBBu8; 32];
    let res = engine.evaluate(
        &peer_b,
        1000,
        "doc.pdf",
        true,
        true,
        Some(TrustState::Trusted),
        false, // device auto-accept off
        target_dir,
    );
    assert_eq!(
        res.unwrap(),
        PolicyDecision::PromptUser {
            reason: "DeviceAutoAcceptOff".to_string(),
            badge: PeerBadge::SavedDevice,
        }
    );

    // Case 7: Unknown peer -> PromptUser with UnknownDevice badge
    let peer_unknown = [0xCCu8; 32];
    let res = engine.evaluate(
        &peer_unknown,
        1000,
        "file.txt",
        true,
        true,
        None, // Unknown peer
        false,
        target_dir,
    );
    assert_eq!(
        res.unwrap(),
        PolicyDecision::PromptUser {
            reason: "UnknownPeerPrompt".to_string(),
            badge: PeerBadge::UnknownDevice,
        }
    );
}
