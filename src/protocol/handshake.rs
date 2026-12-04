//! Two-stage transfer handshake engine and stream validation.

use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::protocol::ProtocolError;
use crate::protocol::encoder::encode_packet;
use crate::protocol::manifest::{
    DOMAIN_INIT, FileManifest, IdentityProofPacket, IdentityProofProposal, InitProposal,
    PROTOCOL_VERSION_3, TransferDecline, TransferFinish, TransferProceed, from_canonical_cbor,
    hash_bytes, to_canonical_cbor,
};
use crate::protocol::packet::{Packet, PacketType};
use crate::protocol::parser::parse_packet;
use crate::security::SecurityError;
use crate::security::identity::DeviceIdentity;
use crate::transport::{Transport, TransportError};

pub const DEFAULT_MANIFEST_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_PROMPT_TIMEOUT: Duration = Duration::from_secs(180);
pub const DEFAULT_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
pub const DEFAULT_STREAMING_INACTIVITY_TIMEOUT: Duration = Duration::from_secs(30);
pub const PREFLIGHT_SAFETY_MARGIN_BYTES: u64 = 50 * 1024 * 1024; // 50 MB

#[derive(Debug)]
pub enum HandshakeError {
    Transport(TransportError),
    Protocol(ProtocolError),
    Security(SecurityError),
    Io(std::io::Error),
    RecipientKeyMismatch,
    NotAddressedToMe,
    DirectedOnlyRejected,
    SenderRevoked,
    InvalidIdentityProof(String),
    InvalidDomain(String),
    InvalidChannelBinding,
    ManifestTimeout,
    InsufficientStorage {
        required: u64,
        available: u64,
    },
    Declined(String),
    PromptTimeout,
    SessionCancelled,
    ByteCapExceeded {
        received: u64,
        max: u64,
    },
    ChunkBeyondFileSize {
        offset: u64,
        len: usize,
        file_size: u64,
    },
    ChecksumMismatch {
        expected: [u8; 32],
        actual: [u8; 32],
    },
    InvalidState(String),
}

impl fmt::Display for HandshakeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(e) => write!(f, "transport error: {e}"),
            Self::Protocol(e) => write!(f, "protocol error: {e}"),
            Self::Security(e) => write!(f, "security error: {e}"),
            Self::Io(e) => write!(f, "i/o error: {e}"),
            Self::RecipientKeyMismatch => {
                write!(f, "receiver public key did not match pinned recipient key")
            }
            Self::NotAddressedToMe => {
                write!(f, "transfer was directed to another recipient public key")
            }
            Self::DirectedOnlyRejected => write!(
                f,
                "receiver is in directed-only mode and proposal did not specify recipient"
            ),
            Self::SenderRevoked => write!(f, "sender public key is revoked"),
            Self::InvalidIdentityProof(msg) => write!(f, "invalid identity proof: {msg}"),
            Self::InvalidDomain(dom) => write!(f, "invalid proposal domain: {dom}"),
            Self::InvalidChannelBinding => write!(f, "channel binding mismatch"),
            Self::ManifestTimeout => write!(
                f,
                "timed out waiting for file manifest (10s limit exceeded)"
            ),
            Self::InsufficientStorage {
                required,
                available,
            } => {
                write!(
                    f,
                    "insufficient storage: required {required} bytes, available {available} bytes"
                )
            }
            Self::Declined(reason) => write!(f, "transfer was declined: {reason}"),
            Self::PromptTimeout => write!(
                f,
                "prompt timed out waiting for user confirmation (180s limit)"
            ),
            Self::SessionCancelled => write!(f, "session was cancelled"),
            Self::ByteCapExceeded { received, max } => {
                write!(
                    f,
                    "received bytes ({received}) exceeded declared file size ({max})"
                )
            }
            Self::ChunkBeyondFileSize {
                offset,
                len,
                file_size,
            } => {
                write!(
                    f,
                    "chunk range {offset}..{} exceeds file size {file_size}",
                    offset + *len as u64
                )
            }
            Self::ChecksumMismatch { expected, actual } => {
                write!(f, "stream checksum mismatch: expected ")?;
                for b in expected {
                    write!(f, "{:02x}", b)?;
                }
                write!(f, ", got ")?;
                for b in actual {
                    write!(f, "{:02x}", b)?;
                }
                Ok(())
            }
            Self::InvalidState(msg) => write!(f, "invalid handshake state: {msg}"),
        }
    }
}

impl std::error::Error for HandshakeError {}

impl From<TransportError> for HandshakeError {
    fn from(e: TransportError) -> Self {
        Self::Transport(e)
    }
}

impl From<ProtocolError> for HandshakeError {
    fn from(e: ProtocolError) -> Self {
        Self::Protocol(e)
    }
}

impl From<SecurityError> for HandshakeError {
    fn from(e: SecurityError) -> Self {
        Self::Security(e)
    }
}

impl From<std::io::Error> for HandshakeError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptDecision {
    Pending,
    Accepted,
    Declined,
    Cancelled,
}

/// Sender configuration for initiating a two-stage transfer.
pub struct SenderHandshakeConfig<'a> {
    pub identity: &'a DeviceIdentity,
    pub transfer_id: [u8; 16],
    pub channel_binding: [u8; 32],
    pub recipient_public_key: Option<[u8; 32]>,
    pub file_name: String,
    pub file_size: u64,
    pub sender_name: String,
}

/// Outcome of a successful sender handshake.
#[derive(Debug, Clone)]
pub struct SenderHandshakeSuccess {
    pub transfer_id: [u8; 16],
    pub receiver_public_key: [u8; 32],
}

/// Receiver configuration for processing a two-stage transfer.
pub struct ReceiverHandshakeConfig<'a> {
    pub identity: &'a DeviceIdentity,
    pub channel_binding: [u8; 32],
    pub directed_only: bool,
    pub revoked_keys: &'a [[u8; 32]],
    pub auto_accept: bool,
    pub output_dir: &'a Path,
    pub manifest_timeout: Duration,
    pub prompt_timeout: Duration,
    pub keepalive_interval: Duration,
}

impl<'a> ReceiverHandshakeConfig<'a> {
    pub fn new(
        identity: &'a DeviceIdentity,
        channel_binding: [u8; 32],
        output_dir: &'a Path,
    ) -> Self {
        Self {
            identity,
            channel_binding,
            directed_only: false,
            revoked_keys: &[],
            auto_accept: false,
            output_dir,
            manifest_timeout: DEFAULT_MANIFEST_TIMEOUT,
            prompt_timeout: DEFAULT_PROMPT_TIMEOUT,
            keepalive_interval: DEFAULT_KEEPALIVE_INTERVAL,
        }
    }
}

/// Outcome of a successful receiver handshake.
#[derive(Debug, Clone)]
pub struct ReceiverHandshakeSuccess {
    pub manifest: FileManifest,
    pub sender_public_key: [u8; 32],
}

/// Executes the sender side of the two-stage transfer protocol.
pub fn execute_sender_handshake<T: Transport>(
    transport: &mut T,
    config: SenderHandshakeConfig<'_>,
    cancel_flag: Option<&AtomicBool>,
    mut on_keepalive: Option<&mut dyn FnMut()>,
) -> Result<SenderHandshakeSuccess, HandshakeError> {
    if let Some(flag) = cancel_flag
        && flag.load(Ordering::Relaxed)
    {
        return Err(HandshakeError::SessionCancelled);
    }

    // 1. Send InitProposal
    let proposal = InitProposal::new(
        config.transfer_id,
        config.channel_binding,
        config.identity.public_key(),
        config.recipient_public_key,
    );
    let raw_init_cbor = to_canonical_cbor(&proposal)?;
    let start_pkt = Packet::new(PacketType::Start, 0, raw_init_cbor.clone());
    transport.send(&encode_packet(&start_pkt)?)?;

    // 2. Receive and verify IdentityProofPacket
    let proof_deadline = Instant::now() + Duration::from_secs(20);
    let mut identity_packet: Option<IdentityProofPacket> = None;

    while identity_packet.is_none() {
        if let Some(flag) = cancel_flag
            && flag.load(Ordering::Relaxed)
        {
            return Err(HandshakeError::SessionCancelled);
        }
        if Instant::now() >= proof_deadline {
            return Err(HandshakeError::InvalidState(
                "timed out waiting for receiver identity proof".to_string(),
            ));
        }

        match transport.recv()? {
            Some(frame) => {
                let packet = parse_packet(&frame)?;
                match packet.packet_type {
                    PacketType::IdentityProof => {
                        let parsed: IdentityProofPacket = from_canonical_cbor(&packet.payload)?;
                        identity_packet = Some(parsed);
                    }
                    PacketType::Decline => {
                        let decline: TransferDecline = from_canonical_cbor(&packet.payload)?;
                        return Err(HandshakeError::Declined(decline.reason));
                    }
                    PacketType::Close => {
                        let reason = String::from_utf8_lossy(&packet.payload).to_string();
                        return Err(HandshakeError::Declined(reason));
                    }
                    _ => {}
                }
            }
            None => thread::sleep(Duration::from_millis(10)),
        }
    }

    let proof = identity_packet.unwrap();

    // Check pinned recipient key if directed transfer
    if let Some(pinned_pk) = config.recipient_public_key
        && proof.receiver_public_key != pinned_pk
    {
        return Err(HandshakeError::RecipientKeyMismatch);
    }

    // Locally reconstruct expected IdentityProofProposal to avoid trusting attacker signed bytes
    let expected_proposal = IdentityProofProposal::new(
        hash_bytes(&raw_init_cbor),
        config.identity.public_key(),
        config.channel_binding,
        proof.receiver_public_key,
    );
    let reconstructed_cbor = to_canonical_cbor(&expected_proposal)?;

    DeviceIdentity::verify_strict(
        &proof.receiver_public_key,
        &reconstructed_cbor,
        &proof.signature,
    )?;

    // 3. Send FileManifest in DataHeader packet
    let manifest = FileManifest::new(
        config.transfer_id,
        config.file_size,
        &config.file_name,
        &config.sender_name,
    );
    let manifest_cbor = to_canonical_cbor(&manifest)?;
    let header_pkt = Packet::new(PacketType::DataHeader, 0, manifest_cbor);
    transport.send(&encode_packet(&header_pkt)?)?;

    // 4. Wait for Proceed or Decline (KeepAlive ping resets)
    let mut decision_deadline = Instant::now() + Duration::from_secs(30);

    loop {
        if let Some(flag) = cancel_flag
            && flag.load(Ordering::Relaxed)
        {
            return Err(HandshakeError::SessionCancelled);
        }
        if Instant::now() >= decision_deadline {
            return Err(HandshakeError::InvalidState(
                "timed out waiting for receiver transfer decision (no keepalive received)"
                    .to_string(),
            ));
        }

        match transport.recv()? {
            Some(frame) => {
                let packet = parse_packet(&frame)?;
                match packet.packet_type {
                    PacketType::KeepAlive => {
                        // Reset decision deadline upon receiving keepalive from receiver
                        decision_deadline = Instant::now() + Duration::from_secs(30);
                        if let Some(cb) = on_keepalive.as_deref_mut() {
                            cb();
                        }
                    }
                    PacketType::Proceed => {
                        let proceed: TransferProceed = from_canonical_cbor(&packet.payload)?;
                        if proceed.transfer_id != config.transfer_id {
                            return Err(HandshakeError::InvalidState(
                                "transfer_id mismatch in Proceed packet".to_string(),
                            ));
                        }
                        return Ok(SenderHandshakeSuccess {
                            transfer_id: config.transfer_id,
                            receiver_public_key: proof.receiver_public_key,
                        });
                    }
                    PacketType::Decline => {
                        let decline: TransferDecline = from_canonical_cbor(&packet.payload)?;
                        return Err(HandshakeError::Declined(decline.reason));
                    }
                    PacketType::Close => {
                        let reason = String::from_utf8_lossy(&packet.payload).to_string();
                        return Err(HandshakeError::Declined(reason));
                    }
                    _ => {}
                }
            }
            None => thread::sleep(Duration::from_millis(15)),
        }
    }
}

/// Executes the receiver side of the two-stage transfer protocol.
pub fn execute_receiver_handshake<
    T: Transport,
    P: FnMut(&FileManifest, &[u8; 32]) -> PromptDecision,
>(
    transport: &mut T,
    config: ReceiverHandshakeConfig<'_>,
    mut prompt_provider: P,
    cancel_flag: Option<&AtomicBool>,
) -> Result<ReceiverHandshakeSuccess, HandshakeError> {
    if let Some(flag) = cancel_flag
        && flag.load(Ordering::Relaxed)
    {
        return Err(HandshakeError::SessionCancelled);
    }

    // 1. Receive and verify InitProposal
    let start_deadline = Instant::now() + Duration::from_secs(30);
    let mut raw_init_cbor: Option<Vec<u8>> = None;
    let mut init_proposal: Option<InitProposal> = None;

    while init_proposal.is_none() {
        if let Some(flag) = cancel_flag
            && flag.load(Ordering::Relaxed)
        {
            return Err(HandshakeError::SessionCancelled);
        }
        if Instant::now() >= start_deadline {
            return Err(HandshakeError::InvalidState(
                "timed out waiting for start proposal".to_string(),
            ));
        }

        match transport.recv()? {
            Some(frame) => {
                let packet = parse_packet(&frame)?;
                if packet.packet_type == PacketType::Start {
                    let parsed: InitProposal = from_canonical_cbor(&packet.payload)?;
                    raw_init_cbor = Some(packet.payload);
                    init_proposal = Some(parsed);
                }
            }
            None => thread::sleep(Duration::from_millis(10)),
        }
    }

    let init = init_proposal.unwrap();
    let raw_init_bytes = raw_init_cbor.unwrap();

    // Verify protocol version and domain
    if init.protocol_version != PROTOCOL_VERSION_3 {
        return Err(HandshakeError::Protocol(ProtocolError::Serialization(
            format!("unsupported protocol version: {}", init.protocol_version),
        )));
    }
    if init.domain != DOMAIN_INIT {
        return Err(HandshakeError::InvalidDomain(init.domain));
    }

    // Verify channel binding
    if init.channel_binding != config.channel_binding {
        return Err(HandshakeError::InvalidChannelBinding);
    }

    // Directed vs undirected gating
    if let Some(ref recipient) = init.recipient_public_key {
        if recipient.0 != config.identity.public_key() {
            return Err(HandshakeError::NotAddressedToMe);
        }
    } else if config.directed_only {
        return Err(HandshakeError::DirectedOnlyRejected);
    }

    // Revocation check
    if config.revoked_keys.contains(&init.sender_public_key) {
        return Err(HandshakeError::SenderRevoked);
    }

    // 2. Build and send IdentityProofPacket
    let proof_proposal = IdentityProofProposal::new(
        hash_bytes(&raw_init_bytes),
        init.sender_public_key,
        config.channel_binding,
        config.identity.public_key(),
    );
    let proof_cbor = to_canonical_cbor(&proof_proposal)?;
    let signature = config.identity.sign(&proof_cbor);

    let proof_pkt = IdentityProofPacket {
        receiver_public_key: config.identity.public_key(),
        signature,
    };
    let proof_bytes = to_canonical_cbor(&proof_pkt)?;
    transport.send(&encode_packet(&Packet::new(
        PacketType::IdentityProof,
        0,
        proof_bytes,
    ))?)?;

    // 3. Wait for FileManifest (10-second timeout strictly enforced)
    let manifest_deadline = Instant::now() + config.manifest_timeout;
    let mut manifest_opt: Option<FileManifest> = None;

    while manifest_opt.is_none() {
        if let Some(flag) = cancel_flag
            && flag.load(Ordering::Relaxed)
        {
            return Err(HandshakeError::SessionCancelled);
        }
        if Instant::now() >= manifest_deadline {
            return Err(HandshakeError::ManifestTimeout);
        }

        match transport.recv()? {
            Some(frame) => {
                let packet = parse_packet(&frame)?;
                match packet.packet_type {
                    PacketType::DataHeader => {
                        let parsed: FileManifest = from_canonical_cbor(&packet.payload)?;
                        manifest_opt = Some(parsed);
                    }
                    PacketType::Close => {
                        let reason = String::from_utf8_lossy(&packet.payload).to_string();
                        return Err(HandshakeError::Declined(reason));
                    }
                    _ => {}
                }
            }
            None => thread::sleep(Duration::from_millis(10)),
        }
    }

    let manifest = manifest_opt.unwrap();

    // Verify transfer ID matches proposal
    if manifest.transfer_id != init.transfer_id {
        return Err(HandshakeError::InvalidState(
            "transfer_id in manifest did not match initial proposal".to_string(),
        ));
    }

    // 4. Pre-flight free space check: file_size + 50MB as safety margin
    let available_space = fs4::available_space(config.output_dir)?;
    let required_space = manifest
        .file_size
        .saturating_add(PREFLIGHT_SAFETY_MARGIN_BYTES);

    if available_space < required_space {
        let decline = TransferDecline {
            transfer_id: manifest.transfer_id,
            reason: "InsufficientStorage".to_string(),
        };
        let decline_bytes = to_canonical_cbor(&decline)?;
        let _ = transport.send(&encode_packet(&Packet::new(
            PacketType::Decline,
            0,
            decline_bytes,
        ))?);
        return Err(HandshakeError::InsufficientStorage {
            required: required_space,
            available: available_space,
        });
    }

    // 5. Policy evaluation: auto-accept vs prompt
    if config.auto_accept {
        let proceed = TransferProceed {
            transfer_id: manifest.transfer_id,
        };
        let proceed_bytes = to_canonical_cbor(&proceed)?;
        transport.send(&encode_packet(&Packet::new(
            PacketType::Proceed,
            0,
            proceed_bytes,
        ))?)?;

        return Ok(ReceiverHandshakeSuccess {
            manifest,
            sender_public_key: init.sender_public_key,
        });
    }

    // Prompt user with keepalive pings every 10s up to 180s
    let prompt_deadline = Instant::now() + config.prompt_timeout;
    let mut next_keepalive = Instant::now() + config.keepalive_interval;

    loop {
        if let Some(flag) = cancel_flag
            && flag.load(Ordering::Relaxed)
        {
            let decline = TransferDecline {
                transfer_id: manifest.transfer_id,
                reason: "Cancelled".to_string(),
            };
            let _ = transport.send(&encode_packet(&Packet::new(
                PacketType::Decline,
                0,
                to_canonical_cbor(&decline)?,
            ))?);
            return Err(HandshakeError::SessionCancelled);
        }

        match prompt_provider(&manifest, &init.sender_public_key) {
            PromptDecision::Accepted => {
                let proceed = TransferProceed {
                    transfer_id: manifest.transfer_id,
                };
                let proceed_bytes = to_canonical_cbor(&proceed)?;
                transport.send(&encode_packet(&Packet::new(
                    PacketType::Proceed,
                    0,
                    proceed_bytes,
                ))?)?;

                return Ok(ReceiverHandshakeSuccess {
                    manifest,
                    sender_public_key: init.sender_public_key,
                });
            }
            PromptDecision::Declined => {
                let decline = TransferDecline {
                    transfer_id: manifest.transfer_id,
                    reason: "UserDeclined".to_string(),
                };
                let decline_bytes = to_canonical_cbor(&decline)?;
                let _ = transport.send(&encode_packet(&Packet::new(
                    PacketType::Decline,
                    0,
                    decline_bytes,
                ))?);
                return Err(HandshakeError::Declined("UserDeclined".to_string()));
            }
            PromptDecision::Cancelled => {
                let decline = TransferDecline {
                    transfer_id: manifest.transfer_id,
                    reason: "Cancelled".to_string(),
                };
                let decline_bytes = to_canonical_cbor(&decline)?;
                let _ = transport.send(&encode_packet(&Packet::new(
                    PacketType::Decline,
                    0,
                    decline_bytes,
                ))?);
                return Err(HandshakeError::SessionCancelled);
            }
            PromptDecision::Pending => {
                let now = Instant::now();
                if now >= prompt_deadline {
                    let decline = TransferDecline {
                        transfer_id: manifest.transfer_id,
                        reason: "Timeout".to_string(),
                    };
                    let decline_bytes = to_canonical_cbor(&decline)?;
                    let _ = transport.send(&encode_packet(&Packet::new(
                        PacketType::Decline,
                        0,
                        decline_bytes,
                    ))?);
                    return Err(HandshakeError::PromptTimeout);
                }

                if now >= next_keepalive {
                    let keepalive_pkt = Packet::new(PacketType::KeepAlive, 0, Vec::new());
                    let _ = transport.send(&encode_packet(&keepalive_pkt)?);
                    next_keepalive = now + config.keepalive_interval;
                }

                thread::sleep(Duration::from_millis(30));
            }
        }
    }
}

/// Helper that tracks and validates chunks during the streaming phase on the receiver side.
pub struct ReceiverStreamValidator {
    pub transfer_id: [u8; 16],
    pub file_size: u64,
    pub bytes_received: u64,
    hasher: Sha256,
}

impl ReceiverStreamValidator {
    pub fn new(transfer_id: [u8; 16], file_size: u64) -> Self {
        Self {
            transfer_id,
            file_size,
            bytes_received: 0,
            hasher: Sha256::new(),
        }
    }

    /// Validates an incoming chunk's offset and length, caps received bytes,
    /// and feeds the payload to the continuous SHA-256 hasher.
    pub fn validate_and_record_chunk(
        &mut self,
        offset: u64,
        chunk_data: &[u8],
    ) -> Result<(), HandshakeError> {
        let chunk_len = chunk_data.len() as u64;

        if offset.saturating_add(chunk_len) > self.file_size {
            return Err(HandshakeError::ChunkBeyondFileSize {
                offset,
                len: chunk_data.len(),
                file_size: self.file_size,
            });
        }

        let new_total = self.bytes_received.saturating_add(chunk_len);
        if new_total > self.file_size {
            return Err(HandshakeError::ByteCapExceeded {
                received: new_total,
                max: self.file_size,
            });
        }

        self.bytes_received = new_total;
        self.hasher.update(chunk_data);
        Ok(())
    }

    /// Verifies the `TransferFinish` packet payload against the accumulated stream hash and transfer ID.
    pub fn verify_finish(&self, finish_bytes: &[u8]) -> Result<(), HandshakeError> {
        let finish: TransferFinish = from_canonical_cbor(finish_bytes)?;

        if finish.transfer_id != self.transfer_id {
            return Err(HandshakeError::InvalidState(
                "transfer_id in Finish packet did not match manifest".to_string(),
            ));
        }

        let actual_hash: [u8; 32] = self.hasher.clone().finalize().into();
        if actual_hash != finish.file_sha256 {
            return Err(HandshakeError::ChecksumMismatch {
                expected: finish.file_sha256,
                actual: actual_hash,
            });
        }

        Ok(())
    }
}

/// Helper that computes the continuous SHA-256 hash on the sender side
/// and prepares the deferred `TransferFinish` packet payload.
pub struct SenderStreamHasher {
    pub transfer_id: [u8; 16],
    hasher: Sha256,
}

impl SenderStreamHasher {
    pub fn new(transfer_id: [u8; 16]) -> Self {
        Self {
            transfer_id,
            hasher: Sha256::new(),
        }
    }

    pub fn update(&mut self, chunk_data: &[u8]) {
        self.hasher.update(chunk_data);
    }

    pub fn build_finish_packet(&self) -> Result<Packet, HandshakeError> {
        let hash: [u8; 32] = self.hasher.clone().finalize().into();
        let finish = TransferFinish {
            transfer_id: self.transfer_id,
            file_sha256: hash,
        };
        let cbor = to_canonical_cbor(&finish)?;
        Ok(Packet::new(PacketType::Finish, 0, cbor))
    }
}
