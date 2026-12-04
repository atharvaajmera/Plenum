//! AEAD-Encrypted Persistence for Trusted Devices (`trusted_devices.enc`).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use rand::RngCore;
use serde::{Deserialize, Serialize};

use crate::protocol::manifest::{from_canonical_cbor, to_canonical_cbor};
use crate::security::error::SecurityError;
use crate::security::identity::{exclude_from_backups, quarantine_file};
use crate::security::keystore::KeystoreProvider;

pub const STORE_MAGIC: &[u8; 4] = b"PLNM";
pub const STORE_FORMAT_VERSION: u32 = 2;
pub const STORE_NONCE_LEN: usize = 12;
pub const STORE_TAG_LEN: usize = 16;
pub const MIN_STORE_HEADER_LEN: usize = 4 + 4 + 8 + 2 + STORE_NONCE_LEN; // 30 bytes + updated_at len

const TRUST_STORE_KEY_NAME: &str = "plenum_trust_store_key";

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrustState {
    #[serde(rename = "1")]
    Trusted,
    #[serde(rename = "2")]
    Revoked,
    #[serde(rename = "3")]
    Tofu,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TrustDeviceRecord {
    #[serde(rename = "1")]
    pub device_id: String,
    #[serde(rename = "2")]
    pub device_name: String,
    #[serde(rename = "3", with = "serde_bytes")]
    pub public_key: [u8; 32],
    #[serde(rename = "4", with = "serde_bytes")]
    pub pairing_secret: [u8; 32],
    #[serde(rename = "5", with = "serde_bytes")]
    pub discovery_key: [u8; 32],
    #[serde(rename = "6")]
    pub trust_state: TrustState,
    #[serde(rename = "7")]
    pub auto_accept: bool,
    #[serde(rename = "8")]
    pub created_at: String,
    #[serde(rename = "9", default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RevokedTombstone {
    #[serde(rename = "1", with = "serde_bytes")]
    pub public_key: [u8; 32],
    #[serde(rename = "2")]
    pub revoked_at: String,
    #[serde(rename = "3")]
    pub reason: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct TrustStorePayload {
    #[serde(rename = "1")]
    pub version: u32,
    #[serde(rename = "2")]
    pub devices: Vec<TrustDeviceRecord>,
    #[serde(rename = "3", default)]
    pub tombstones: Vec<RevokedTombstone>,
}

/// Parsed cleartext metadata header from `trusted_devices.enc`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleartextHeader {
    pub magic: [u8; 4],
    pub version: u32,
    pub monotonic_counter: u64,
    pub updated_at: String,
    pub nonce: [u8; STORE_NONCE_LEN],
}

impl CleartextHeader {
    pub fn encode(&self) -> Vec<u8> {
        let updated_bytes = self.updated_at.as_bytes();
        let mut buf = Vec::with_capacity(MIN_STORE_HEADER_LEN + updated_bytes.len());
        buf.extend_from_slice(&self.magic);
        buf.extend_from_slice(&self.version.to_be_bytes());
        buf.extend_from_slice(&self.monotonic_counter.to_be_bytes());
        buf.extend_from_slice(&(updated_bytes.len() as u16).to_be_bytes());
        buf.extend_from_slice(updated_bytes);
        buf.extend_from_slice(&self.nonce);
        buf
    }

    pub fn compute_aad(&self) -> Vec<u8> {
        let mut aad = Vec::with_capacity(4 + 4 + 8 + self.updated_at.len());
        aad.extend_from_slice(&self.magic);
        aad.extend_from_slice(&self.version.to_be_bytes());
        aad.extend_from_slice(&self.monotonic_counter.to_be_bytes());
        aad.extend_from_slice(self.updated_at.as_bytes());
        aad
    }

    pub fn parse(bytes: &[u8]) -> Result<(Self, usize), SecurityError> {
        if bytes.len() < MIN_STORE_HEADER_LEN {
            return Err(SecurityError::CorruptTrustStore(
                "file is smaller than minimum header size".to_string(),
            ));
        }

        let mut magic = [0u8; 4];
        magic.copy_from_slice(&bytes[0..4]);
        if &magic != STORE_MAGIC {
            return Err(SecurityError::CorruptTrustStore(
                "invalid file magic".to_string(),
            ));
        }

        let mut ver_bytes = [0u8; 4];
        ver_bytes.copy_from_slice(&bytes[4..8]);
        let version = u32::from_be_bytes(ver_bytes);
        if version != STORE_FORMAT_VERSION {
            return Err(SecurityError::CorruptTrustStore(format!(
                "unsupported format version: {version}"
            )));
        }

        let mut counter_bytes = [0u8; 8];
        counter_bytes.copy_from_slice(&bytes[8..16]);
        let monotonic_counter = u64::from_be_bytes(counter_bytes);

        let mut len_bytes = [0u8; 2];
        len_bytes.copy_from_slice(&bytes[16..18]);
        let updated_at_len = u16::from_be_bytes(len_bytes) as usize;

        let str_end = 18 + updated_at_len;
        let nonce_end = str_end + STORE_NONCE_LEN;
        if bytes.len() < nonce_end {
            return Err(SecurityError::CorruptTrustStore(
                "file truncated within header fields".to_string(),
            ));
        }

        let updated_at = String::from_utf8(bytes[18..str_end].to_vec()).map_err(|e| {
            SecurityError::CorruptTrustStore(format!("invalid UTF-8 updated_at string: {e}"))
        })?;

        let mut nonce = [0u8; STORE_NONCE_LEN];
        nonce.copy_from_slice(&bytes[str_end..nonce_end]);

        Ok((
            Self {
                magic,
                version,
                monotonic_counter,
                updated_at,
                nonce,
            },
            nonce_end,
        ))
    }
}

/// In-memory manager for the AEAD-encrypted persistent trust store.
#[derive(Debug)]
pub struct TrustStore {
    path: PathBuf,
    payload: TrustStorePayload,
    monotonic_counter: u64,
}

impl TrustStore {
    /// Loads `trusted_devices.enc` or initializes a new store adhering to the counter advance invariant.
    pub fn load_or_create(
        path: &Path,
        keystore: &dyn KeystoreProvider,
    ) -> Result<Self, SecurityError> {
        let keystore_counter = keystore.get_monotonic_counter()?.unwrap_or(0);

        if !path.exists() {
            // Missing file (fresh install or clean slate):
            // Invariant: Counter is monotonically increasing and never lowered or reset to 1.
            let new_counter = keystore_counter.saturating_add(1);
            let store = Self {
                path: path.to_path_buf(),
                payload: TrustStorePayload {
                    version: STORE_FORMAT_VERSION,
                    devices: Vec::new(),
                    tombstones: Vec::new(),
                },
                monotonic_counter: new_counter,
            };
            store.save_internal(keystore, new_counter)?;
            keystore.set_monotonic_counter(new_counter)?;
            return Ok(store);
        }

        let file_bytes = fs::read(path).map_err(|e| SecurityError::Io(e.to_string()))?;

        // 1. Parse cleartext header
        let (header, header_len) = match CleartextHeader::parse(&file_bytes) {
            Ok(parsed) => parsed,
            Err(e) => {
                let _ = quarantine_file(path);
                return Err(e);
            }
        };

        // 2. Strict Rollback Check
        if header.monotonic_counter < keystore_counter {
            let _ = quarantine_file(path);
            return Err(SecurityError::RollbackTrustStore {
                expected: keystore_counter,
                found: header.monotonic_counter,
            });
        }

        // 3. AEAD Decryption
        let ciphertext_with_tag = &file_bytes[header_len..];
        if ciphertext_with_tag.len() < STORE_TAG_LEN {
            let _ = quarantine_file(path);
            return Err(SecurityError::CorruptTrustStore(
                "missing or truncated auth tag".to_string(),
            ));
        }

        let master_key = keystore.get_or_create_key(TRUST_STORE_KEY_NAME)?;
        let cipher =
            Aes256Gcm::new_from_slice(&master_key).map_err(|_| SecurityError::EncryptionFailed)?;

        let nonce = Nonce::from_slice(&header.nonce);
        let aad = header.compute_aad();

        let plaintext = match cipher.decrypt(
            nonce,
            Payload {
                msg: ciphertext_with_tag,
                aad: &aad,
            },
        ) {
            Ok(pt) => pt,
            Err(e) => {
                let _ = quarantine_file(path);
                return Err(SecurityError::CorruptTrustStore(format!(
                    "AEAD tag verification or decryption failed: {e}"
                )));
            }
        };

        // 4. Deterministic CBOR Deserialization
        let payload: TrustStorePayload = match from_canonical_cbor(&plaintext) {
            Ok(p) => p,
            Err(e) => {
                let _ = quarantine_file(path);
                return Err(SecurityError::CorruptTrustStore(format!(
                    "CBOR payload decoding failed: {e}"
                )));
            }
        };

        // Synchronize keystore counter if file counter is higher
        if header.monotonic_counter > keystore_counter {
            keystore.set_monotonic_counter(header.monotonic_counter)?;
        }

        Ok(Self {
            path: path.to_path_buf(),
            payload,
            monotonic_counter: header.monotonic_counter,
        })
    }

    /// Persist the current trust store with an advanced monotonic counter.
    pub fn save(&mut self, keystore: &dyn KeystoreProvider) -> Result<(), SecurityError> {
        let keystore_counter = keystore.get_monotonic_counter()?.unwrap_or(0);
        let new_counter = self
            .monotonic_counter
            .max(keystore_counter)
            .saturating_add(1);
        self.save_internal(keystore, new_counter)?;
        self.monotonic_counter = new_counter;
        keystore.set_monotonic_counter(new_counter)?;
        Ok(())
    }

    fn save_internal(
        &self,
        keystore: &dyn KeystoreProvider,
        counter: u64,
    ) -> Result<(), SecurityError> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|e| SecurityError::Io(e.to_string()))?;
        }

        let master_key = keystore.get_or_create_key(TRUST_STORE_KEY_NAME)?;
        let cipher =
            Aes256Gcm::new_from_slice(&master_key).map_err(|_| SecurityError::EncryptionFailed)?;

        let mut nonce_bytes = [0u8; STORE_NONCE_LEN];
        rand::rngs::OsRng.fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);

        let now_iso = format_iso8601(SystemTime::now());
        let header = CleartextHeader {
            magic: *STORE_MAGIC,
            version: STORE_FORMAT_VERSION,
            monotonic_counter: counter,
            updated_at: now_iso,
            nonce: nonce_bytes,
        };

        let canonical_cbor = to_canonical_cbor(&self.payload)
            .map_err(|e| SecurityError::Serialization(e.to_string()))?;
        let aad = header.compute_aad();

        let ciphertext = cipher
            .encrypt(
                nonce,
                Payload {
                    msg: &canonical_cbor,
                    aad: &aad,
                },
            )
            .map_err(|_| SecurityError::EncryptionFailed)?;

        let mut file_data = header.encode();
        file_data.extend_from_slice(&ciphertext);

        // Atomic write via random temp file
        let parent = self.path.parent().unwrap_or_else(|| Path::new("."));
        let mut rand_bytes = [0u8; 8];
        rand::rngs::OsRng.fill_bytes(&mut rand_bytes);
        let temp_filename = format!(".plenum_tmp_{}.part", hex_encode(&rand_bytes));
        let temp_path = parent.join(temp_filename);

        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
            .map_err(|e| SecurityError::Io(e.to_string()))?;

        file.write_all(&file_data)
            .map_err(|e| SecurityError::Io(e.to_string()))?;
        file.sync_all()
            .map_err(|e| SecurityError::Io(e.to_string()))?;
        drop(file);

        // Atomic replace
        fs::rename(&temp_path, &self.path).map_err(|e| SecurityError::Io(e.to_string()))?;

        // Exclude from cloud backups
        let _ = exclude_from_backups(&self.path);

        Ok(())
    }

    pub fn devices(&self) -> &[TrustDeviceRecord] {
        &self.payload.devices
    }

    pub fn get_device(&self, public_key: &[u8; 32]) -> Option<&TrustDeviceRecord> {
        self.payload
            .devices
            .iter()
            .find(|d| &d.public_key == public_key)
    }

    pub fn get_device_by_id(&self, device_id: &str) -> Option<&TrustDeviceRecord> {
        self.payload
            .devices
            .iter()
            .find(|d| d.device_id == device_id)
    }

    /// Idempotent upsert of a device record.
    pub fn upsert_device(&mut self, record: TrustDeviceRecord) {
        if let Some(idx) = self
            .payload
            .devices
            .iter()
            .position(|d| d.public_key == record.public_key)
        {
            self.payload.devices[idx] = record;
        } else {
            self.payload.devices.push(record);
        }
    }

    /// Mark a device as revoked and create a tombstone.
    pub fn revoke_device(&mut self, public_key: &[u8; 32], reason: &str) {
        if let Some(dev) = self
            .payload
            .devices
            .iter_mut()
            .find(|d| &d.public_key == public_key)
        {
            dev.trust_state = TrustState::Revoked;
        }

        if !self
            .payload
            .tombstones
            .iter()
            .any(|t| &t.public_key == public_key)
        {
            self.payload.tombstones.push(RevokedTombstone {
                public_key: *public_key,
                revoked_at: format_iso8601(SystemTime::now()),
                reason: reason.to_string(),
            });
        }
    }

    pub fn is_revoked(&self, public_key: &[u8; 32]) -> bool {
        if self
            .payload
            .tombstones
            .iter()
            .any(|t| &t.public_key == public_key)
        {
            return true;
        }
        if let Some(dev) = self.get_device(public_key) {
            return dev.trust_state == TrustState::Revoked;
        }
        false
    }

    pub fn set_auto_accept(&mut self, public_key: &[u8; 32], auto_accept: bool) -> bool {
        if let Some(dev) = self
            .payload
            .devices
            .iter_mut()
            .find(|d| &d.public_key == public_key)
        {
            dev.auto_accept = auto_accept;
            true
        } else {
            false
        }
    }

    pub fn remove_device(&mut self, public_key: &[u8; 32]) -> bool {
        if let Some(idx) = self
            .payload
            .devices
            .iter()
            .position(|d| &d.public_key == public_key)
        {
            self.payload.devices.remove(idx);
            true
        } else {
            false
        }
    }

    pub fn monotonic_counter(&self) -> u64 {
        self.monotonic_counter
    }
}

fn format_iso8601(time: SystemTime) -> String {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}")
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{:02x}", b));
    }
    s
}

/// Scans the given directory for any quarantined trust store or identity files.
pub fn list_quarantined_files(dir: &Path) -> Vec<String> {
    let mut quarantined = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let file_name = entry.file_name().to_string_lossy().to_string();
            if file_name.starts_with("trusted_devices.enc.corrupt.")
                || file_name.starts_with("trusted_devices.corrupt.")
                || file_name.starts_with("identity.enc.corrupt.")
            {
                quarantined.push(file_name);
            }
        }
    }
    quarantined
}
