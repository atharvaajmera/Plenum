//! Preserve a first frame consumed while negotiating an optional secure layer.
use super::{Transport, TransportResult};

pub(crate) struct PrefetchedTransport<T> {
    pub inner: T,
    pub first: Option<Vec<u8>>,
}

impl<T: Transport> Transport for PrefetchedTransport<T> {
    fn send(&mut self, bytes: &[u8]) -> TransportResult<()> {
        self.inner.send(bytes)
    }
    fn recv(&mut self) -> TransportResult<Option<Vec<u8>>> {
        if self.first.is_some() {
            return Ok(self.first.take());
        }
        self.inner.recv()
    }
    fn close(&mut self) -> TransportResult<()> {
        self.inner.close()
    }
    fn is_closed(&self) -> bool {
        self.inner.is_closed()
    }
    fn poll_diagnostics(&mut self) -> Vec<String> {
        self.inner.poll_diagnostics()
    }
    fn is_relayed(&self) -> Option<bool> {
        self.inner.is_relayed()
    }
    fn sas_code(&self) -> Option<String> {
        self.inner.sas_code()
    }
    fn is_pinned(&self) -> bool {
        self.inner.is_pinned()
    }
    fn is_pairing_authenticated(&self) -> bool {
        self.inner.is_pairing_authenticated()
    }
    fn channel_binding(&self) -> Option<[u8; 32]> {
        self.inner.channel_binding()
    }
}
