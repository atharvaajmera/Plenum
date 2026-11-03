//! OS-Keystore Envelope Encryption & Rollback Counter Abstraction.

use std::collections::HashMap;
use std::sync::RwLock;
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::Argon2;
use rand::RngCore;

use crate::security::error::SecurityError;

/// Trait abstracting OS-level key protection and rollback counter persistence.
pub trait KeystoreProvider: Send + Sync {
    fn get_or_create_key(&self, key_name: &str) -> Result<[u8; 32], SecurityError>;

    fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, SecurityError>;

    fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, SecurityError>;

    fn get_monotonic_counter(&self) -> Result<Option<u64>, SecurityError>;

    fn set_monotonic_counter(&self, counter: u64) -> Result<(), SecurityError>;

    fn supports_rollback_protection(&self) -> bool;
}

// Windows Keystore (DPAPI User Scope + Credential Manager)
#[cfg(windows)]
pub struct WindowsKeystore {
    prefix: String,
}

#[cfg(windows)]
impl WindowsKeystore {
    pub fn new() -> Self {
        Self {
            prefix: "Plenum/".to_string(),
        }
    }

    pub fn with_prefix(prefix: &str) -> Self {
        Self {
            prefix: prefix.to_string(),
        }
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }
}

#[cfg(windows)]
impl Default for WindowsKeystore {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(windows)]
impl KeystoreProvider for WindowsKeystore {
    fn get_or_create_key(&self, key_name: &str) -> Result<[u8; 32], SecurityError> {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_NOT_FOUND};
        use windows_sys::Win32::Security::Credentials::{
            CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
            CRED_TYPE_GENERIC,
        };

        let target_str = format!("{}{}", self.prefix, key_name);
        let target_wide = Self::to_wide_null(&target_str);

        unsafe {
            let mut cred_ptr: *mut CREDENTIALW = std::ptr::null_mut();
            if CredReadW(target_wide.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred_ptr) != 0
                && !cred_ptr.is_null()
            {
                let blob_size = (*cred_ptr).CredentialBlobSize as usize;
                let blob_slice =
                    std::slice::from_raw_parts((*cred_ptr).CredentialBlob, blob_size);

                // The stored credential is DPAPI-protected bytes
                let unprotected = self.unprotect(blob_slice);
                CredFree(cred_ptr as *const std::ffi::c_void);

                let unprotected = unprotected?;
                if unprotected.len() == 32 {
                    let mut key = [0u8; 32];
                    key.copy_from_slice(&unprotected);
                    return Ok(key);
                }
            } else {
                let err = GetLastError();
                if err != ERROR_NOT_FOUND {
                    return Err(SecurityError::KeystoreError(format!(
                        "CredReadW failed with Windows error code: {err}"
                    )));
                }
            }

            // Key does not exist; generate fresh 32-byte key
            let mut new_key = [0u8; 32];
            rand::rngs::OsRng.fill_bytes(&mut new_key);

            // DPAPI-protect key before saving to Credential Manager
            let protected_blob = self.protect(&new_key)?;

            let cred = CREDENTIALW {
                Flags: 0,
                Type: CRED_TYPE_GENERIC,
                TargetName: target_wide.as_ptr() as *mut u16,
                Comment: std::ptr::null_mut(),
                LastWritten: std::mem::zeroed(),
                CredentialBlobSize: protected_blob.len() as u32,
                CredentialBlob: protected_blob.as_ptr() as *mut u8,
                Persist: CRED_PERSIST_LOCAL_MACHINE,
                AttributeCount: 0,
                Attributes: std::ptr::null_mut(),
                TargetAlias: std::ptr::null_mut(),
                UserName: std::ptr::null_mut(),
            };

            if CredWriteW(&cred, 0) == 0 {
                let err = GetLastError();
                return Err(SecurityError::KeystoreError(format!(
                    "CredWriteW failed with Windows error code: {err}"
                )));
            }

            Ok(new_key)
        }
    }

    fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, SecurityError> {
        use windows_sys::Win32::Foundation::{GetLastError, LocalFree};
        use windows_sys::Win32::Security::Cryptography::{
            CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        };

        if plaintext.is_empty() {
            return Ok(Vec::new());
        }

        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: plaintext.len() as u32,
            pbData: plaintext.as_ptr() as *mut u8,
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };

        unsafe {
            // Strictly CRYPTPROTECT_UI_FORBIDDEN with CURRENT USER scope.
            // Machine scope fallback is strictly prohibited.
            let res = CryptProtectData(
                &in_blob,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            );

            if res == 0 || out_blob.pbData.is_null() {
                let err = GetLastError();
                return Err(SecurityError::KeystoreError(format!(
                    "CryptProtectData failed with Windows error code: {err}"
                )));
            }

            let slice =
                std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
            let protected_bytes = slice.to_vec();
            LocalFree(out_blob.pbData as _);
            Ok(protected_bytes)
        }
    }

    fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, SecurityError> {
        use windows_sys::Win32::Foundation::{GetLastError, LocalFree};
        use windows_sys::Win32::Security::Cryptography::{
            CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        };

        if ciphertext.is_empty() {
            return Ok(Vec::new());
        }

        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: ciphertext.len() as u32,
            pbData: ciphertext.as_ptr() as *mut u8,
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };

        unsafe {
            let res = CryptUnprotectData(
                &in_blob,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            );

            if res == 0 || out_blob.pbData.is_null() {
                let err = GetLastError();
                return Err(SecurityError::KeystoreError(format!(
                    "CryptUnprotectData failed with Windows error code: {err}"
                )));
            }

            let slice =
                std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
            let unprotected_bytes = slice.to_vec();
            LocalFree(out_blob.pbData as _);
            Ok(unprotected_bytes)
        }
    }

    fn get_monotonic_counter(&self) -> Result<Option<u64>, SecurityError> {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_NOT_FOUND};
        use windows_sys::Win32::Security::Credentials::{
            CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC,
        };

        let target_str = format!("{}MonotonicCounter", self.prefix);
        let target_wide = Self::to_wide_null(&target_str);

        unsafe {
            let mut cred_ptr: *mut CREDENTIALW = std::ptr::null_mut();
            if CredReadW(target_wide.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred_ptr) != 0
                && !cred_ptr.is_null()
            {
                let blob_size = (*cred_ptr).CredentialBlobSize as usize;
                let blob_slice =
                    std::slice::from_raw_parts((*cred_ptr).CredentialBlob, blob_size);

                let result = if blob_slice.len() == 8 {
                    let mut bytes = [0u8; 8];
                    bytes.copy_from_slice(blob_slice);
                    Some(u64::from_le_bytes(bytes))
                } else {
                    None
                };

                CredFree(cred_ptr as *const std::ffi::c_void);
                Ok(result)
            } else {
                let err = GetLastError();
                if err == ERROR_NOT_FOUND {
                    Ok(None)
                } else {
                    Err(SecurityError::KeystoreError(format!(
                        "CredReadW for MonotonicCounter failed with code: {err}"
                    )))
                }
            }
        }
    }

    fn set_monotonic_counter(&self, counter: u64) -> Result<(), SecurityError> {
        use windows_sys::Win32::Foundation::GetLastError;
        use windows_sys::Win32::Security::Credentials::{
            CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
        };

        let target_str = format!("{}MonotonicCounter", self.prefix);
        let target_wide = Self::to_wide_null(&target_str);
        let bytes = counter.to_le_bytes();

        let cred = CREDENTIALW {
            Flags: 0,
            Type: CRED_TYPE_GENERIC,
            TargetName: target_wide.as_ptr() as *mut u16,
            Comment: std::ptr::null_mut(),
            LastWritten: unsafe { std::mem::zeroed() },
            CredentialBlobSize: bytes.len() as u32,
            CredentialBlob: bytes.as_ptr() as *mut u8,
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            AttributeCount: 0,
            Attributes: std::ptr::null_mut(),
            TargetAlias: std::ptr::null_mut(),
            UserName: std::ptr::null_mut(),
        };

        unsafe {
            if CredWriteW(&cred, 0) == 0 {
                let err = GetLastError();
                return Err(SecurityError::KeystoreError(format!(
                    "CredWriteW for MonotonicCounter failed with code: {err}"
                )));
            }
        }

        Ok(())
    }

    fn supports_rollback_protection(&self) -> bool {
        true
    }
}

// Passphrase Keystore (Argon2id for Headless / Linux CLI)
pub struct PassphraseKeystore {
    master_key: [u8; 32],
}

impl PassphraseKeystore {
    pub fn from_passphrase(passphrase: &str) -> Result<Self, SecurityError> {
        if passphrase.is_empty() {
            return Err(SecurityError::KeystoreError(
                "passphrase must not be empty".to_string(),
            ));
        }

        let salt = b"PLENUM-KEYSTORE-ARGON2ID-SALT-V1";
        let mut master_key = [0u8; 32];
        let argon2 = Argon2::default();

        argon2
            .hash_password_into(passphrase.as_bytes(), salt, &mut master_key)
            .map_err(|e| SecurityError::KeystoreError(format!("Argon2 derivation failed: {e}")))?;

        Ok(Self { master_key })
    }

    pub fn from_credentials_dir() -> Result<Self, SecurityError> {
        if let Ok(dir) = std::env::var("CREDENTIALS_DIRECTORY") {
            let path = std::path::Path::new(&dir).join("plenum_keystore_passphrase");
            if path.exists() {
                let content = std::fs::read_to_string(&path)
                    .map_err(|e| SecurityError::Io(e.to_string()))?;
                return Self::from_passphrase(content.trim());
            }
        }
        Err(SecurityError::KeystoreError(
            "CREDENTIALS_DIRECTORY not available".to_string(),
        ))
    }
}

impl KeystoreProvider for PassphraseKeystore {
    fn get_or_create_key(&self, key_name: &str) -> Result<[u8; 32], SecurityError> {
        // Deterministically derive named key using HKDF-Expand from master key
        let mut sub_key = [0u8; 32];
        let hk = hkdf::Hkdf::<sha2::Sha256>::new(None, &self.master_key);
        hk.expand(key_name.as_bytes(), &mut sub_key)
            .map_err(|e| SecurityError::KeystoreError(format!("HKDF expand failed: {e}")))?;
        Ok(sub_key)
    }

    fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, SecurityError> {
        let cipher = Aes256Gcm::new((&self.master_key).into());
        let mut nonce = [0u8; 12];
        rand::rngs::OsRng.fill_bytes(&mut nonce);

        let ciphertext = cipher
            .encrypt(Nonce::from_slice(&nonce), plaintext)
            .map_err(|_| SecurityError::EncryptionFailed)?;

        let mut out = Vec::with_capacity(12 + ciphertext.len());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, SecurityError> {
        if ciphertext.len() < 12 + 16 {
            return Err(SecurityError::DecryptionFailed);
        }
        let (nonce_bytes, ct) = ciphertext.split_at(12);
        let cipher = Aes256Gcm::new((&self.master_key).into());

        cipher
            .decrypt(Nonce::from_slice(nonce_bytes), ct)
            .map_err(|_| SecurityError::DecryptionFailed)
    }

    fn get_monotonic_counter(&self) -> Result<Option<u64>, SecurityError> {
        // Pure user passphrase mode lacks an OS/hardware keystore to persist a tamper-resistant counter.
        Ok(None)
    }

    fn set_monotonic_counter(&self, _counter: u64) -> Result<(), SecurityError> {
        // Pure user passphrase mode lacks counter storage.
        Ok(())
    }

    fn supports_rollback_protection(&self) -> bool {
        false
    }
}

// Mock Keystore (In-Memory for Tests & Cross-Platform CI)
pub struct MockKeystore {
    keys: RwLock<HashMap<String, [u8; 32]>>,
    counter: RwLock<Option<u64>>,
}

impl MockKeystore {
    pub fn new() -> Self {
        Self {
            keys: RwLock::new(HashMap::new()),
            counter: RwLock::new(None),
        }
    }
}

impl Default for MockKeystore {
    fn default() -> Self {
        Self::new()
    }
}

impl KeystoreProvider for MockKeystore {
    fn get_or_create_key(&self, key_name: &str) -> Result<[u8; 32], SecurityError> {
        let mut map = self.keys.write().unwrap();
        if let Some(key) = map.get(key_name) {
            return Ok(*key);
        }
        let mut new_key = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut new_key);
        map.insert(key_name.to_string(), new_key);
        Ok(new_key)
    }

    fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, SecurityError> {
        // Simple reversible mask with fixed test key for mock
        let mut out = Vec::with_capacity(plaintext.len() + 1);
        out.push(0xAA);
        for b in plaintext {
            out.push(b ^ 0x5A);
        }
        Ok(out)
    }

    fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, SecurityError> {
        if ciphertext.is_empty() || ciphertext[0] != 0xAA {
            return Err(SecurityError::DecryptionFailed);
        }
        let mut out = Vec::with_capacity(ciphertext.len() - 1);
        for b in &ciphertext[1..] {
            out.push(b ^ 0x5A);
        }
        Ok(out)
    }

    fn get_monotonic_counter(&self) -> Result<Option<u64>, SecurityError> {
        Ok(*self.counter.read().unwrap())
    }

    fn set_monotonic_counter(&self, counter: u64) -> Result<(), SecurityError> {
        *self.counter.write().unwrap() = Some(counter);
        Ok(())
    }

    fn supports_rollback_protection(&self) -> bool {
        true
    }
}

/// Returns the default platform keystore.
pub fn default_keystore() -> Box<dyn KeystoreProvider> {
    #[cfg(windows)]
    {
        Box::new(WindowsKeystore::new())
    }
    #[cfg(not(windows))]
    {
        if let Ok(keystore) = PassphraseKeystore::from_credentials_dir() {
            Box::new(keystore)
        } else {
            Box::new(MockKeystore::new())
        }
    }
}
