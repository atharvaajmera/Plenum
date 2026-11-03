//! Packet type and layout definitions.

use crate::protocol::ProtocolError;

/// Number of bytes in the fixed packet header.
///
/// Layout:
/// - packet type: 1 byte
/// - sequence number: 4 bytes
/// - payload length: 4 bytes
pub const HEADER_LEN: usize = 9;

/// Number of bytes in the packet checksum.
pub const CHECKSUM_LEN: usize = 32;

/// Packet categories supported by the Plenum protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketType {
    Data,
    Ack,
    Nack,
    Start,
    Finish,
    Close,
    Resume,
    /// Sender-to-receiver pairing-code proof, sent before `Start` when the
    /// receiver requires a PIN. Payload: UTF-8 pairing code.
    Auth,
    /// Receiver-to-sender go-ahead after the `Start` metadata has been
    /// approved (auto-accept or user confirmation). The sender must not
    /// stream `Data` packets until it sees this.
    Accept,
    /// Stage 2: Receiver cryptographic identity proof packet containing [receiver_pk, signature].
    IdentityProof,
    /// Stage 3: File manifest packet containing transfer metadata (name, size, sender).
    DataHeader,
    /// Stage 3: Explicit receiver decision permitting sender to stream data chunks.
    Proceed,
    /// Stage 3: Explicit receiver decline/rejection of transfer.
    Decline,
    /// Keepalive ping packet to maintain active channel during long prompt pauses.
    KeepAlive,
    /// Mutual pairing request sent by QR scanning peer.
    PairingRequest,
    /// Mutual pairing response sent by QR displaying peer.
    PairingResponse,
    /// Mutual pairing confirmation carrying role signature and confirmation MAC.
    PairingConfirm,
}

impl PacketType {
    pub(crate) fn as_u8(self) -> u8 {
        match self {
            Self::Data => 0x01,
            Self::Ack => 0x02,
            Self::Nack => 0x03,
            Self::Start => 0x04,
            Self::Finish => 0x05,
            Self::Close => 0x06,
            Self::Resume => 0x07,
            Self::Auth => 0x08,
            Self::Accept => 0x09,
            Self::IdentityProof => 0x0A,
            Self::DataHeader => 0x0B,
            Self::Proceed => 0x0C,
            Self::Decline => 0x0D,
            Self::KeepAlive => 0x0E,
            Self::PairingRequest => 0x0F,
            Self::PairingResponse => 0x10,
            Self::PairingConfirm => 0x11,
        }
    }

    pub(crate) fn from_u8(value: u8) -> Result<Self, ProtocolError> {
        match value {
            0x01 => Ok(Self::Data),
            0x02 => Ok(Self::Ack),
            0x03 => Ok(Self::Nack),
            0x04 => Ok(Self::Start),
            0x05 => Ok(Self::Finish),
            0x06 => Ok(Self::Close),
            0x07 => Ok(Self::Resume),
            0x08 => Ok(Self::Auth),
            0x09 => Ok(Self::Accept),
            0x0A => Ok(Self::IdentityProof),
            0x0B => Ok(Self::DataHeader),
            0x0C => Ok(Self::Proceed),
            0x0D => Ok(Self::Decline),
            0x0E => Ok(Self::KeepAlive),
            0x0F => Ok(Self::PairingRequest),
            0x10 => Ok(Self::PairingResponse),
            0x11 => Ok(Self::PairingConfirm),
            other => Err(ProtocolError::UnknownPacketType(other)),
        }
    }
}

/// A decoded Plenum protocol packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub packet_type: PacketType,
    pub sequence_no: u32,
    pub payload: Vec<u8>,
}

impl Packet {
    pub fn new(packet_type: PacketType, sequence_no: u32, payload: impl Into<Vec<u8>>) -> Self {
        Self {
            packet_type,
            sequence_no,
            payload: payload.into(),
        }
    }
}
