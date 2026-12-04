//! Integration tests for Phase 1: Cryptographic Identity & Keystore Envelope Encryption.

use std::fs;
use std::path::PathBuf;

use plenum::security::SecurityError;
use plenum::security::identity::DeviceIdentity;
use plenum::security::keystore::{KeystoreProvider, MockKeystore, PassphraseKeystore};

struct TestTempDir(PathBuf);

impl TestTempDir {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("{}_{}", prefix, rand::random::<u64>()));
        fs::create_dir_all(&dir).expect("create_dir_all");
        Self(dir)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TestTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn test_device_identity_generation_and_strict_signing() {
    let identity = DeviceIdentity::generate();
    assert_eq!(identity.public_key().len(), 32);
    assert!(!identity.device_id().is_empty());

    let message = b"PLENUM-TRANSFER-INIT-V1-TEST-PAYLOAD";
    let signature = identity.sign(message);
    assert_eq!(signature.len(), 64);

    // Strict verification succeeds on authentic message
    let verify_res = DeviceIdentity::verify_strict(&identity.public_key(), message, &signature);
    assert!(
        verify_res.is_ok(),
        "Authentic signature must verify strictly"
    );

    // Tampered message must fail verification
    let tampered_message = b"PLENUM-TRANSFER-INIT-V1-TAMPERED";
    let verify_tampered =
        DeviceIdentity::verify_strict(&identity.public_key(), tampered_message, &signature);
    assert!(
        verify_tampered.is_err(),
        "Tampered message must fail strict verification"
    );

    // Tampered signature must fail verification
    let mut tampered_sig = signature;
    tampered_sig[0] ^= 0xFF;
    let verify_bad_sig =
        DeviceIdentity::verify_strict(&identity.public_key(), message, &tampered_sig);
    assert!(
        verify_bad_sig.is_err(),
        "Tampered signature must fail strict verification"
    );

    // Rogue public key must fail verification
    let rogue_identity = DeviceIdentity::generate();
    let verify_rogue =
        DeviceIdentity::verify_strict(&rogue_identity.public_key(), message, &signature);
    assert!(
        verify_rogue.is_err(),
        "Rogue public key must fail verification"
    );
}

#[test]
fn test_device_identity_from_seed_reproducibility() {
    let seed = [42u8; 32];
    let id1 = DeviceIdentity::from_seed(&seed);
    let id2 = DeviceIdentity::from_seed(&seed);

    assert_eq!(id1.public_key(), id2.public_key());
    assert_eq!(id1.device_id(), id2.device_id());
    assert_eq!(id1.seed(), id2.seed());

    let msg = b"deterministic signature test";
    assert_eq!(id1.sign(msg), id2.sign(msg));
}

#[test]
fn test_identity_envelope_encryption_roundtrip() {
    let temp_dir = TestTempDir::new("plenum_roundtrip");
    let keystore = MockKeystore::new();

    let identity = DeviceIdentity::generate();
    let saved_path = identity
        .save_to_dir(temp_dir.path(), &keystore)
        .expect("save_to_dir");

    assert!(saved_path.exists());
    let metadata = fs::metadata(&saved_path).expect("metadata");
    // Layout: MAGIC (4) || VERSION (1) || Nonce (12) || Ciphertext (32) || Tag (16) = 65 bytes
    assert_eq!(metadata.len(), 65);

    // Load from disk
    let loaded = DeviceIdentity::load_from_dir(temp_dir.path(), &keystore)
        .expect("load_from_dir")
        .expect("identity must exist");

    assert_eq!(loaded.seed(), identity.seed());
    assert_eq!(loaded.public_key(), identity.public_key());
    assert_eq!(loaded.device_id(), identity.device_id());

    // load_or_generate returns existing without regenerating
    let loaded_or_gen =
        DeviceIdentity::load_or_generate(temp_dir.path(), &keystore).expect("load_or_generate");
    assert_eq!(loaded_or_gen.public_key(), identity.public_key());
}

#[test]
fn test_corrupt_identity_file_quarantine() {
    let temp_dir = TestTempDir::new("plenum_quarantine");
    let keystore = MockKeystore::new();

    let identity = DeviceIdentity::generate();
    let saved_path = identity
        .save_to_dir(temp_dir.path(), &keystore)
        .expect("save_to_dir");

    // Corrupt ciphertext bytes
    let mut bytes = fs::read(&saved_path).expect("read");
    bytes[25] ^= 0xFF; // Flip a bit in ciphertext
    fs::write(&saved_path, bytes).expect("write corrupt");

    // Loading must fail with CorruptIdentity error and quarantine file
    let load_res = DeviceIdentity::load_from_dir(temp_dir.path(), &keystore);
    match load_res {
        Err(SecurityError::CorruptIdentity(msg)) => {
            assert!(msg.contains("quarantined corrupt identity"));
        }
        other => panic!("Expected CorruptIdentity error, got: {:?}", other),
    }

    // Original file must be gone (moved to quarantine)
    assert!(!saved_path.exists(), "Original identity.enc must be moved");

    // A quarantined file matching pattern identity.enc.corrupt.* must exist
    let mut found_quarantined = false;
    for entry in fs::read_dir(temp_dir.path()).expect("read_dir") {
        let entry = entry.expect("entry");
        let name = entry.file_name().into_string().unwrap();
        if name.starts_with("identity.enc.corrupt.") {
            found_quarantined = true;
            break;
        }
    }
    assert!(
        found_quarantined,
        "Quarantined corrupt file must exist in directory"
    );
}

#[test]
fn test_passphrase_keystore_argon2id() {
    let keystore = PassphraseKeystore::from_passphrase("correct-horse-battery-staple")
        .expect("from_passphrase");

    // Master key derivation is deterministic
    let key1 = keystore.get_or_create_key("test_key").unwrap();
    let key2 = keystore.get_or_create_key("test_key").unwrap();
    assert_eq!(key1, key2);

    let key_other = keystore.get_or_create_key("other_key").unwrap();
    assert_ne!(key1, key_other);

    // Protect & Unprotect roundtrip
    let secret = b"super-secret-payload-to-encrypt";
    let protected = keystore.protect(secret).expect("protect");
    assert_ne!(&protected[..], secret);

    let unprotected = keystore.unprotect(&protected).expect("unprotect");
    assert_eq!(unprotected, secret);

    // Tampered ciphertext fails unprotect
    let mut tampered = protected.clone();
    tampered[15] ^= 0x01;
    assert!(keystore.unprotect(&tampered).is_err());
}

#[test]
fn test_mock_keystore_counter() {
    let keystore = MockKeystore::new();
    assert_eq!(keystore.get_monotonic_counter().unwrap(), None);

    keystore.set_monotonic_counter(1).unwrap();
    assert_eq!(keystore.get_monotonic_counter().unwrap(), Some(1));

    keystore.set_monotonic_counter(42).unwrap();
    assert_eq!(keystore.get_monotonic_counter().unwrap(), Some(42));
    assert!(keystore.supports_rollback_protection());
}

#[cfg(windows)]
#[test]
fn test_windows_dpapi_user_scope_roundtrip() {
    use plenum::security::WindowsKeystore;

    let keystore = WindowsKeystore::with_prefix("PlenumTest/");
    let secret = b"windows-dpapi-protected-master-key-seed";

    let protected = keystore.protect(secret).expect("DPAPI protect");
    assert_ne!(&protected[..], secret);

    let unprotected = keystore.unprotect(&protected).expect("DPAPI unprotect");
    assert_eq!(unprotected, secret);
}
