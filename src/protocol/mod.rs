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
    DEFAULT_KEEPALIVE_INTERVAL, DEFAULT_MANIFEST_TIMEOUT, DEFAULT_PROMPT_TIMEOUT,
    DEFAULT_STREAMING_INACTIVITY_TIMEOUT, HandshakeError, PREFLIGHT_SAFETY_MARGIN_BYTES,
    PromptDecision, ReceiverHandshakeConfig, ReceiverHandshakeSuccess, ReceiverStreamValidator,
    SenderHandshakeConfig, SenderHandshakeSuccess, SenderStreamHasher, execute_receiver_handshake,
    execute_sender_handshake,
};
pub use manifest::{
    FileManifest, IdentityProofPacket, IdentityProofProposal, InitProposal, RecipientKey,
    TransferDecline, TransferFinish, TransferProceed, canonicalize_fingerprint,
    compute_webrtc_channel_binding, from_canonical_cbor, hash_bytes, to_canonical_cbor,
};
pub use packet::{CHECKSUM_LEN, HEADER_LEN, Packet, PacketType};
pub use parser::parse_packet;
