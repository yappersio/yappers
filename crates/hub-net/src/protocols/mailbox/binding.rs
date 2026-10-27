//! Exact TLS exporter context and bounded connection-local request identities.

use super::ClientError;
use crate::ScopedLink;
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
};
use zeroize::Zeroizing;

/// Endpoint-authenticated connection context; possession of it grants no account role.
#[derive(Clone)]
pub struct SessionBinding {
    exporter: Zeroizing<[u8; 32]>,
    remote: [u8; 32],
    store: [u8; 32],
    source_ip: Option<std::net::IpAddr>,
}
impl SessionBinding {
    /// Derives the initiator side from an established authenticated link.
    pub fn for_client(local: [u8; 32], link: &dyn ScopedLink) -> Result<Self, ClientError> {
        let remote = *link.remote().endpoint_id().as_bytes();
        Self::derive(local, remote, remote, link)
    }
    /// Derives the responder side with the remote initiator followed by this store.
    pub fn for_server(local: [u8; 32], link: &dyn ScopedLink) -> Result<Self, ClientError> {
        let remote = *link.remote().endpoint_id().as_bytes();
        Self::derive(remote, local, remote, link)
    }
    fn derive(
        initiator: [u8; 32],
        store: [u8; 32],
        remote: [u8; 32],
        link: &dyn ScopedLink,
    ) -> Result<Self, ClientError> {
        let context = hub_crypto::mailbox_next::session_context(&initiator, &store)?;
        let exporter = link.export_secret(b"hub.mailbox.session.v1", &context)?;
        Ok(Self {
            exporter: exporter.into(),
            remote,
            store,
            source_ip: link.source_ip(),
        })
    }
    /// Exact 32-byte exporter used by mailbox command proofs.
    pub fn exporter(&self) -> &[u8; 32] {
        &self.exporter
    }
    /// Authenticated remote transport endpoint; not a claimed account identity.
    pub const fn remote_endpoint(&self) -> &[u8; 32] {
        &self.remote
    }
    /// Store endpoint in the fixed exporter transcript.
    pub const fn store_endpoint(&self) -> &[u8; 32] {
        &self.store
    }
    /// Authenticated transport's direct IP for load shedding only; never authority.
    pub const fn source_ip(&self) -> Option<std::net::IpAddr> {
        self.source_ip
    }
}

#[derive(Clone, Default)]
pub(super) struct ActiveRequests(Arc<Mutex<BTreeSet<[u8; 16]>>>);
impl ActiveRequests {
    pub(super) fn enter(&self, id: [u8; 16]) -> Result<ActiveRequest, ClientError> {
        let mut active = self.0.lock().map_err(|_| ClientError::Capacity)?;
        if id == [0; 16] || active.contains(&id) {
            return Err(ClientError::RequestIdentity);
        }
        if active.len() >= super::policy::MAX_ACTIVE_REQUESTS {
            return Err(ClientError::Capacity);
        }
        active.insert(id);
        Ok(ActiveRequest {
            active: Arc::clone(&self.0),
            id,
        })
    }
}
pub(super) struct ActiveRequest {
    active: Arc<Mutex<BTreeSet<[u8; 16]>>>,
    id: [u8; 16],
}
impl Drop for ActiveRequest {
    fn drop(&mut self) {
        if let Ok(mut active) = self.active.lock() {
            active.remove(&self.id);
        }
    }
}
