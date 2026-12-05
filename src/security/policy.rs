//! Defensive Path, Platform File Handling, and Centralized Policy Engine.

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use unicode_normalization::UnicodeNormalization;

use crate::security::error::SecurityError;
use crate::security::store::TrustState;

pub const PREFLIGHT_SAFETY_MARGIN_BYTES: u64 = 50 * 1024 * 1024; // 50 MB
pub const DEFAULT_MAX_AUTO_ACCEPT_SIZE: u64 = 2 * 1024 * 1024 * 1024; // 2 GB
pub const DEFAULT_MAX_TRANSFERS_PER_MIN: usize = 10;
pub const DEFAULT_MAX_GLOBAL_BYTES_PER_HOUR: u64 = 10 * 1024 * 1024 * 1024; // 10 GB

// 1. Strict Filename Validation
const WINDOWS_RESERVED_STEMS: &[&str] = &[
    "con", "prn", "aux", "nul", "conin$", "conout$", "com1", "com2", "com3", "com4", "com5",
    "com6", "com7", "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8",
    "lpt9", "com¹", "com²", "com³", "lpt¹", "lpt²", "lpt³",
];

pub fn validate_filename(name: &str) -> Result<String, SecurityError> {
    if name.is_empty() {
        return Err(SecurityError::InvalidFilename(
            "filename cannot be empty".to_string(),
        ));
    }

    if name.len() > 255 {
        return Err(SecurityError::InvalidFilename(
            "filename exceeds 255-byte limit".to_string(),
        ));
    }

    if name == "." || name == ".." {
        return Err(SecurityError::InvalidFilename(
            "filename cannot be relative path segment (. or ..)".to_string(),
        ));
    }

    // Path traversal & null check
    if name.contains('/') || name.contains('\\') || name.contains('\0') {
        return Err(SecurityError::InvalidFilename(
            "filename contains path separators or null bytes".to_string(),
        ));
    }

    // NTFS Alternate Data Streams
    if name.contains(':') {
        return Err(SecurityError::InvalidFilename(
            "filename contains forbidden NTFS stream separator (:)".to_string(),
        ));
    }

    // Trailing dots and spaces
    if name.ends_with('.') || name.ends_with(' ') {
        return Err(SecurityError::InvalidFilename(
            "filename cannot end with trailing dots or spaces".to_string(),
        ));
    }

    // Unicode Bidi Override characters
    for ch in name.chars() {
        match ch {
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => {
                return Err(SecurityError::InvalidFilename(
                    "filename contains forbidden Unicode bidirectional override character"
                        .to_string(),
                ));
            }
            _ => {}
        }
    }

    // NFC Normalization Check (must already be NFC; do not normalize silently)
    let nfc_string: String = name.nfc().collect();
    if nfc_string != name {
        return Err(SecurityError::InvalidFilename(
            "filename is not strictly Unicode NFC normalized".to_string(),
        ));
    }

    // Windows Reserved Device Names
    // Checked against the stem (before the first dot)
    let stem = name.split('.').next().unwrap_or(name).to_lowercase();
    if WINDOWS_RESERVED_STEMS.contains(&stem.as_str()) {
        return Err(SecurityError::InvalidFilename(format!(
            "filename stem '{stem}' matches a reserved platform device name"
        )));
    }

    Ok(name.to_string())
}

/// Creates a safe temporary part file (`.plenum_tmp_<hex>.part`) with exclusive creation.
pub fn create_temp_part_file(target_dir: &Path) -> Result<(File, PathBuf), SecurityError> {
    fs::create_dir_all(target_dir).map_err(|e| SecurityError::Io(e.to_string()))?;

    let mut rand_bytes = [0u8; 16];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut rand_bytes);
    let hex_suffix = hex_encode(&rand_bytes);
    let tmp_path = target_dir.join(format!(".plenum_tmp_{hex_suffix}.part"));

    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(|e| SecurityError::Io(format!("failed to create temp part file: {e}")))?;

    Ok((file, tmp_path))
}

pub fn atomic_non_replacing_move(
    temp_path: &Path,
    target_dir: &Path,
    clean_filename: &str,
) -> Result<PathBuf, SecurityError> {
    let (stem, ext) = split_stem_and_ext(clean_filename);

    for counter in 0..1000 {
        let candidate_name = if counter == 0 {
            clean_filename.to_string()
        } else {
            match ext {
                Some(e) => format!("{stem} ({counter}).{e}"),
                None => format!("{stem} ({counter})"),
            }
        };

        let dest_path = target_dir.join(&candidate_name);

        match platform_atomic_move_noreplace(temp_path, &dest_path) {
            Ok(()) => return Ok(dest_path),
            Err(e) if is_already_exists_error(&e) => {
                // Destination exists, increment counter and try next candidate
                continue;
            }
            Err(e) => return Err(e),
        }
    }

    Err(SecurityError::AtomicMoveFailed(
        "exceeded maximum collision retry attempts (1000)".to_string(),
    ))
}

fn split_stem_and_ext(filename: &str) -> (&str, Option<&str>) {
    match filename.rfind('.') {
        Some(idx) if idx > 0 && idx < filename.len() - 1 => {
            (&filename[..idx], Some(&filename[idx + 1..]))
        }
        _ => (filename, None),
    }
}

#[cfg(windows)]
fn platform_atomic_move_noreplace(src: &Path, dst: &Path) -> Result<(), SecurityError> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    let src_wide: Vec<u16> = OsStr::new(src)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst_wide: Vec<u16> = OsStr::new(dst)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    // MoveFileExW with dwFlags = 0 (without MOVEFILE_REPLACE_EXISTING)
    let res = unsafe {
        windows_sys::Win32::Storage::FileSystem::MoveFileExW(
            src_wide.as_ptr(),
            dst_wide.as_ptr(),
            0,
        )
    };

    if res != 0 {
        Ok(())
    } else {
        let err = unsafe { windows_sys::Win32::Foundation::GetLastError() };
        // ERROR_FILE_EXISTS = 80, ERROR_ALREADY_EXISTS = 183
        if err == 80 || err == 183 {
            Err(SecurityError::Io("AlreadyExists".to_string()))
        } else {
            Err(SecurityError::AtomicMoveFailed(format!(
                "MoveFileExW failed with Windows error code: {err}"
            )))
        }
    }
}

#[cfg(not(windows))]
fn platform_atomic_move_noreplace(src: &Path, dst: &Path) -> Result<(), SecurityError> {
    // Unix: link(src, dst) fails with EEXIST if dst already exists
    match fs::hard_link(src, dst) {
        Ok(()) => {
            let _ = fs::remove_file(src);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(SecurityError::Io("AlreadyExists".to_string()))
        }
        Err(_e) => {
            // Fallback for cross-device moves or systems without hard link support
            if dst.exists() {
                return Err(SecurityError::Io("AlreadyExists".to_string()));
            }
            fs::rename(src, dst).map_err(|err| SecurityError::AtomicMoveFailed(err.to_string()))
        }
    }
}

fn is_already_exists_error(err: &SecurityError) -> bool {
    match err {
        SecurityError::Io(msg) => msg.contains("AlreadyExists"),
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerBadge {
    SavedDevice,
    TofuDevice,
    UnknownDevice,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyDecision {
    AutoAccept,
    PromptUser { reason: String, badge: PeerBadge },
    Decline { reason: String },
    Drop { reason: String },
}

#[derive(Debug, Clone)]
pub struct PolicyConfig {
    pub global_auto_accept: bool,
    pub max_auto_accept_size: u64,
    pub max_transfers_per_min: usize,
    pub max_global_bytes_per_hour: u64,
    pub preflight_safety_margin: u64,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            global_auto_accept: false,
            max_auto_accept_size: DEFAULT_MAX_AUTO_ACCEPT_SIZE,
            max_transfers_per_min: DEFAULT_MAX_TRANSFERS_PER_MIN,
            max_global_bytes_per_hour: DEFAULT_MAX_GLOBAL_BYTES_PER_HOUR,
            preflight_safety_margin: PREFLIGHT_SAFETY_MARGIN_BYTES,
        }
    }
}

#[derive(Debug)]
struct PeerRateWindow {
    public_key: [u8; 32],
    timestamps: VecDeque<Instant>,
}

#[derive(Debug)]
struct GlobalQuotaWindow {
    transfers: VecDeque<(Instant, u64)>,
}

/// Centralized policy enforcement engine managing trust authorization, rate limits, and quotas.
pub struct PolicyEngine {
    config: PolicyConfig,
    peer_rates: Mutex<Vec<PeerRateWindow>>,
    global_quota: Mutex<GlobalQuotaWindow>,
}

impl PolicyEngine {
    pub fn new(config: PolicyConfig) -> Self {
        Self {
            config,
            peer_rates: Mutex::new(Vec::new()),
            global_quota: Mutex::new(GlobalQuotaWindow {
                transfers: VecDeque::new(),
            }),
        }
    }

    /// Evaluate an incoming transfer against the authorization policy matrix.
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate(
        &self,
        sender_pk: &[u8; 32],
        file_size: u64,
        _file_name: &str,
        channel_binding_match: bool,
        signature_valid: bool,
        trust_state: Option<TrustState>,
        device_auto_accept: bool,
        output_dir: &Path,
    ) -> Result<PolicyDecision, SecurityError> {
        // 1. Signature validity check
        if !signature_valid {
            return Ok(PolicyDecision::Drop {
                reason: "InvalidSignature".to_string(),
            });
        }

        // 2. Symmetric Channel Binding check
        if !channel_binding_match {
            return Ok(PolicyDecision::Drop {
                reason: "ChannelMismatch".to_string(),
            });
        }

        // 3. Revoked Tombstone check
        if trust_state == Some(TrustState::Revoked) {
            return Ok(PolicyDecision::Drop {
                reason: "PeerRevoked".to_string(),
            });
        }

        // 4. Pre-flight free space check: disk_free >= size + 50MB
        let free_space = fs4::available_space(output_dir)
            .map_err(|e| SecurityError::Io(format!("failed to query free disk space: {e}")))?;
        let required_space = file_size.saturating_add(self.config.preflight_safety_margin);

        if free_space < required_space {
            return Ok(PolicyDecision::Decline {
                reason: "InsufficientStorage".to_string(),
            });
        }

        // 5. Evaluate Trust Level and Quotas
        let within_limits = self.check_limits(sender_pk, file_size);

        match trust_state {
            Some(TrustState::Trusted) => {
                if device_auto_accept {
                    if within_limits {
                        self.record_transfer(sender_pk, file_size);
                        Ok(PolicyDecision::AutoAccept)
                    } else {
                        Ok(PolicyDecision::PromptUser {
                            reason: "QuotaExceeded".to_string(),
                            badge: PeerBadge::SavedDevice,
                        })
                    }
                } else {
                    Ok(PolicyDecision::PromptUser {
                        reason: "DeviceAutoAcceptOff".to_string(),
                        badge: PeerBadge::SavedDevice,
                    })
                }
            }
            Some(TrustState::Tofu) => {
                if device_auto_accept && within_limits {
                    self.record_transfer(sender_pk, file_size);
                    Ok(PolicyDecision::AutoAccept)
                } else {
                    Ok(PolicyDecision::PromptUser {
                        reason: "TofuDevicePrompt".to_string(),
                        badge: PeerBadge::TofuDevice,
                    })
                }
            }
            None | Some(TrustState::Revoked) => {
                if self.config.global_auto_accept && within_limits {
                    self.record_transfer(sender_pk, file_size);
                    Ok(PolicyDecision::AutoAccept)
                } else {
                    Ok(PolicyDecision::PromptUser {
                        reason: "UnknownPeerPrompt".to_string(),
                        badge: PeerBadge::UnknownDevice,
                    })
                }
            }
        }
    }

    fn check_limits(&self, sender_pk: &[u8; 32], file_size: u64) -> bool {
        // Check single file size limit
        if file_size > self.config.max_auto_accept_size {
            return false;
        }

        let now = Instant::now();

        // Check per-peer rate limit (10 transfers / minute)
        {
            let mut rates = self.peer_rates.lock().unwrap();
            if let Some(peer_window) = rates.iter_mut().find(|w| &w.public_key == sender_pk) {
                // Prune timestamps older than 60 seconds
                while let Some(front) = peer_window.timestamps.front() {
                    if now.duration_since(*front) > Duration::from_secs(60) {
                        peer_window.timestamps.pop_front();
                    } else {
                        break;
                    }
                }
                if peer_window.timestamps.len() >= self.config.max_transfers_per_min {
                    return false;
                }
            }
        }

        // Check global aggregate quota (10 GB / hour across all peers)
        {
            let mut global = self.global_quota.lock().unwrap();
            while let Some((ts, _)) = global.transfers.front() {
                if now.duration_since(*ts) > Duration::from_secs(3600) {
                    global.transfers.pop_front();
                } else {
                    break;
                }
            }

            let total_bytes_in_window: u64 = global.transfers.iter().map(|(_, sz)| *sz).sum();
            if total_bytes_in_window.saturating_add(file_size)
                > self.config.max_global_bytes_per_hour
            {
                return false;
            }
        }

        true
    }

    fn record_transfer(&self, sender_pk: &[u8; 32], file_size: u64) {
        let now = Instant::now();

        // Record peer rate
        {
            let mut rates = self.peer_rates.lock().unwrap();
            if let Some(peer_window) = rates.iter_mut().find(|w| &w.public_key == sender_pk) {
                peer_window.timestamps.push_back(now);
            } else {
                let mut timestamps = VecDeque::new();
                timestamps.push_back(now);
                rates.push(PeerRateWindow {
                    public_key: *sender_pk,
                    timestamps,
                });
            }
        }

        // Record global quota
        {
            let mut global = self.global_quota.lock().unwrap();
            global.transfers.push_back((now, file_size));
        }
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{:02x}", b));
    }
    s
}
