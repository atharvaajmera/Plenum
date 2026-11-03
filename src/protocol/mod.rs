pub mod checksum;
pub mod encoder;
pub mod error;
pub mod handshake;
pub mod manifest;
pub mod packet;
pub mod parser;

pub use encoder::encode_packet;
pub use error::ProtocolError;
pub use handshake::{
    execute_receiver_handshake, execute_sender_handshake, HandshakeError, PromptDecision,
    ReceiverHandshakeConfig, ReceiverHandshakeSuccess, ReceiverStreamValidator,
    SenderHandshakeConfig, SenderHandshakeSuccess, SenderStreamHasher,
    DEFAULT_KEEPALIVE_INTERVAL, DEFAULT_MANIFEST_TIMEOUT, DEFAULT_PROMPT_TIMEOUT,
    DEFAULT_STREAMING_INACTIVITY_TIMEOUT, PREFLIGHT_SAFETY_MARGIN_BYTES,
};
pub use manifest::{
    canonicalize_fingerprint, compute_webrtc_channel_binding, from_canonical_cbor, hash_bytes,
    to_canonical_cbor, FileManifest, IdentityProofPacket, IdentityProofProposal, InitProposal,
    RecipientKey, TransferDecline, TransferFinish, TransferProceed,
};
pub use packet::{CHECKSUM_LEN, HEADER_LEN, Packet, PacketType};
pub use parser::parse_packet;
