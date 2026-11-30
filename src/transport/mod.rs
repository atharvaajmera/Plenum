//! Transport abstraction and implementations.

pub mod error;
pub mod memory;
pub(crate) mod prefetched;
pub mod secure;
pub mod tcp;

pub use error::TransportError;
pub use memory::{MemoryTransport, MemoryTransportConfig};
pub use secure::{SecureTransport, compute_sas};
pub use tcp::TcpTransport;

pub type TransportResult<T> = Result<T, TransportError>;

/// Minimal byte transport abstraction used by higher-level transfer logic.
pub trait Transport {
    fn send(&mut self, bytes: &[u8]) -> TransportResult<()>;
    fn recv(&mut self) -> TransportResult<Option<Vec<u8>>>;
    fn close(&mut self) -> TransportResult<()>;
    fn is_closed(&self) -> bool;

    /// Drains any out-of-band diagnostic messages the transport has queued
    /// since the last call (e.g. ICE connection state changes, candidate-pair
    /// stats). Most transports have nothing to report; `RtcTransport` is the
    /// only implementor that overrides this.
    fn poll_diagnostics(&mut self) -> Vec<String> {
        Vec::new()
    }

    fn is_relayed(&self) -> Option<bool> {
        None
    }

    fn sas_code(&self) -> Option<String> {
        None
    }

    fn is_pinned(&self) -> bool {
        false
    }

    fn is_pairing_authenticated(&self) -> bool {
        false
    }

    fn channel_binding(&self) -> Option<[u8; 32]> {
        None
    }
}

impl<T: ?Sized + Transport> Transport for Box<T> {
    fn send(&mut self, bytes: &[u8]) -> TransportResult<()> {
        (**self).send(bytes)
    }

    fn recv(&mut self) -> TransportResult<Option<Vec<u8>>> {
        (**self).recv()
    }

    fn close(&mut self) -> TransportResult<()> {
        (**self).close()
    }

    fn is_closed(&self) -> bool {
        (**self).is_closed()
    }

    fn poll_diagnostics(&mut self) -> Vec<String> {
        (**self).poll_diagnostics()
    }

    fn is_relayed(&self) -> Option<bool> {
        (**self).is_relayed()
    }

    fn sas_code(&self) -> Option<String> {
        (**self).sas_code()
    }

    fn is_pinned(&self) -> bool {
        (**self).is_pinned()
    }

    fn is_pairing_authenticated(&self) -> bool {
        (**self).is_pairing_authenticated()
    }

    fn channel_binding(&self) -> Option<[u8; 32]> {
        (**self).channel_binding()
    }
}
