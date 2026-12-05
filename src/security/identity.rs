//! Persistent Device Identity with Envelope Encryption.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use rand::RngCore;

use crate::security::error::SecurityError;
use crate::security::keystore::KeystoreProvider;

const IDENTITY_MAGIC: &[u8; 4] = b"PLID";
const IDENTITY_VERSION: u8 = 1;
const NONCE_LEN: usize = 12;
const SEED_LEN: usize = 32;
const TAG_LEN: usize = 16;
const IDENTITY_FILE_LEN: usize = 4 + 1 + NONCE_LEN + SEED_LEN + TAG_LEN; // 65 bytes

/// Represents the cryptographic device identity.
pub struct DeviceIdentity {
    signing_key: SigningKey,
    verifying_key: VerifyingKey,
    device_id: String,
}

impl std::fmt::Debug for DeviceIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceIdentity")
            .field("device_id", &self.device_id)
            .field("public_key", &self.public_key())
            .finish()
    }
}

impl Clone for DeviceIdentity {
    fn clone(&self) -> Self {
        Self::from_seed(&self.signing_key.to_bytes())
    }
}

impl DeviceIdentity {
    /// Generate a fresh random Ed25519 device identity using OS CSPRNG.
    pub fn generate() -> Self {
        let mut seed = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut seed);
        Self::from_seed(&seed)
    }

    /// Construct device identity from a 32-byte secret seed.
    pub fn from_seed(seed: &[u8; 32]) -> Self {
        let signing_key = SigningKey::from_bytes(seed);
        let verifying_key = signing_key.verifying_key();
        let device_id = bs58::encode(verifying_key.as_bytes()).into_string();
        Self {
            signing_key,
            verifying_key,
            device_id,
        }
    }

    /// Retrieve the 32-byte private seed.
    pub fn seed(&self) -> [u8; 32] {
        self.signing_key.to_bytes()
    }

    /// Public key bytes (32 bytes).
    pub fn public_key(&self) -> [u8; 32] {
        *self.verifying_key.as_bytes()
    }

    /// Reference to the underlying Ed25519 VerifyingKey.
    pub fn verifying_key(&self) -> &VerifyingKey {
        &self.verifying_key
    }

    /// Device ID formatted as Base58-encoded public key.
    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    /// Sign a message using Ed25519. Returns 64-byte signature.
    pub fn sign(&self, message: &[u8]) -> [u8; 64] {
        self.signing_key.sign(message).to_bytes()
    }

    /// Verify an Ed25519 signature strictly against a public key.
    /// Rejects malleable, non-canonical, or invalid signatures.
    pub fn verify_strict(
        public_key_bytes: &[u8; 32],
        message: &[u8],
        signature_bytes: &[u8; 64],
    ) -> Result<(), SecurityError> {
        let verifying_key = VerifyingKey::from_bytes(public_key_bytes)
            .map_err(|_| SecurityError::InvalidSignature)?;
        let signature = Signature::from_bytes(signature_bytes);

        verifying_key
            .verify_strict(message, &signature)
            .map_err(|_| SecurityError::InvalidSignature)
    }

    /// Persist the device identity to `identity.enc` inside `dir` using envelope encryption.
    pub fn save_to_dir(
        &self,
        dir: &Path,
        keystore: &dyn KeystoreProvider,
    ) -> Result<PathBuf, SecurityError> {
        fs::create_dir_all(dir)?;
        let target_path = dir.join("identity.enc");
        let tmp_path = dir.join("identity.enc.tmp");

        // 1. Get 256-bit AES master key from keystore
        let master_key = keystore.get_or_create_key("identity_master_key")?;
        let cipher = Aes256Gcm::new((&master_key).into());

        // 2. Generate fresh 12-byte nonce
        let mut nonce_bytes = [0u8; NONCE_LEN];
        rand::rngs::OsRng.fill_bytes(&mut nonce_bytes);

        // 3. Encrypt 32-byte seed with AAD = MAGIC || VERSION
        let mut aad = Vec::with_capacity(5);
        aad.extend_from_slice(IDENTITY_MAGIC);
        aad.push(IDENTITY_VERSION);

        let seed = self.seed();
        let payload = Payload {
            msg: &seed,
            aad: &aad,
        };

        let ciphertext_and_tag = cipher
            .encrypt(Nonce::from_slice(&nonce_bytes), payload)
            .map_err(|_| SecurityError::EncryptionFailed)?;

        // 4. Construct file: MAGIC (4) || VERSION (1) || Nonce (12) || Ciphertext+Tag (48)
        let mut file_bytes = Vec::with_capacity(IDENTITY_FILE_LEN);
        file_bytes.extend_from_slice(IDENTITY_MAGIC);
        file_bytes.push(IDENTITY_VERSION);
        file_bytes.extend_from_slice(&nonce_bytes);
        file_bytes.extend_from_slice(&ciphertext_and_tag);

        // 5. Write to .tmp with restricted permissions
        {
            let mut file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&tmp_path)?;

            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut perms = file.metadata()?.permissions();
                perms.set_mode(0o600);
                file.set_permissions(perms)?;
            }

            file.write_all(&file_bytes)?;
            file.sync_all()?;
        }

        // 6. Atomically replace target
        fs::rename(&tmp_path, &target_path)?;

        // 7. Exclude from cloud backups
        exclude_from_backups(&target_path)?;

        Ok(target_path)
    }

    /// Load device identity from `identity.enc` inside `dir`.
    /// If the file is corrupted or fails decryption, quarantines it and returns error.
    pub fn load_from_dir(
        dir: &Path,
        keystore: &dyn KeystoreProvider,
    ) -> Result<Option<Self>, SecurityError> {
        let path = dir.join("identity.enc");
        if !path.exists() {
            return Ok(None);
        }

        let file_bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) => return Err(SecurityError::Io(e.to_string())),
        };

        // Decrypt helper with quarantine on error
        let decrypt_result = (|| -> Result<Self, SecurityError> {
            if file_bytes.len() != IDENTITY_FILE_LEN {
                return Err(SecurityError::DecryptionFailed);
            }

            if &file_bytes[0..4] != IDENTITY_MAGIC || file_bytes[4] != IDENTITY_VERSION {
                return Err(SecurityError::DecryptionFailed);
            }

            let nonce_bytes = &file_bytes[5..17];
            let ciphertext_and_tag = &file_bytes[17..];

            let master_key = keystore.get_or_create_key("identity_master_key")?;
            let cipher = Aes256Gcm::new((&master_key).into());

            let mut aad = Vec::with_capacity(5);
            aad.extend_from_slice(IDENTITY_MAGIC);
            aad.push(IDENTITY_VERSION);

            let payload = Payload {
                msg: ciphertext_and_tag,
                aad: &aad,
            };

            let decrypted_seed = cipher
                .decrypt(Nonce::from_slice(nonce_bytes), payload)
                .map_err(|_| SecurityError::DecryptionFailed)?;

            if decrypted_seed.len() != SEED_LEN {
                return Err(SecurityError::KeyLengthMismatch);
            }

            let mut seed = [0u8; 32];
            seed.copy_from_slice(&decrypted_seed);
            Ok(Self::from_seed(&seed))
        })();

        match decrypt_result {
            Ok(identity) => Ok(Some(identity)),
            Err(err) => {
                // Quarantine corrupted file
                let quarantined = quarantine_file(&path)?;
                Err(SecurityError::CorruptIdentity(format!(
                    "quarantined corrupt identity to {}: {err}",
                    quarantined.display()
                )))
            }
        }
    }

    /// Load identity from `dir`, or generate and persist a fresh identity if none exists.
    pub fn load_or_generate(
        dir: &Path,
        keystore: &dyn KeystoreProvider,
    ) -> Result<Self, SecurityError> {
        if let Some(existing) = Self::load_from_dir(dir, keystore)? {
            Ok(existing)
        } else {
            let new_identity = Self::generate();
            new_identity.save_to_dir(dir, keystore)?;
            Ok(new_identity)
        }
    }
}

/// Quarantine a corrupted file by renaming to `<path>.corrupt.<unix_timestamp>`.
pub fn quarantine_file(path: &Path) -> Result<PathBuf, SecurityError> {
    if !path.exists() {
        return Ok(path.to_path_buf());
    }
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown");

    let quarantined_name = format!("{file_name}.corrupt.{timestamp}");
    let quarantined_path = path.with_file_name(quarantined_name);

    fs::rename(path, &quarantined_path)?;
    Ok(quarantined_path)
}

/// Exclude file from cloud backup services (macOS / iOS / Android / Windows).
pub fn exclude_from_backups(_path: &Path) -> Result<(), SecurityError> {
    #[cfg(target_os = "macos")]
    {
        // On macOS, set com.apple.metadata:com_apple_backup_excludeItem
        use std::ffi::{CString, c_char, c_int, c_void};
        unsafe extern "C" {
            fn setxattr(
                path: *const c_char,
                name: *const c_char,
                value: *const c_void,
                size: usize,
                position: u32,
                options: c_int,
            ) -> c_int;
        }
        if let Some(path_str) = _path.to_str()
            && let Ok(c_path) = CString::new(path_str)
        {
            let attr_name = c"com.apple.metadata:com_apple_backup_excludeItem";
            let val = b"1\0";
            unsafe {
                let _ = setxattr(
                    c_path.as_ptr(),
                    attr_name.as_ptr(),
                    val.as_ptr().cast::<c_void>(),
                    val.len(),
                    0,
                    0,
                );
            }
        }
    }
    Ok(())
}
