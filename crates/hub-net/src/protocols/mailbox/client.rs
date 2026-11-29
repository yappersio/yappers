//! Existing bounded connection-pool dialing with one authentication cache per exact link.

use super::{
    ClientError, MailboxSession, ReceiveBudget, SessionBinding, binding::ActiveRequests,
    session::SessionInner,
};
use crate::protocols::connection_pool::DialClass;
use crate::protocols::hub_link::HubLink;
use crate::{HubDialer, HubProtocol, IrohEndpoint, IrohEndpointAddr, protocols::ConnectionPool};
use std::{
    fmt,
    sync::{Arc, Mutex, Weak},
};

/// Mailbox client whose clones share the existing Hub pool and receive allowance.
#[derive(Clone)]
pub struct MailboxClient {
    dialer: HubDialer,
    pool: ConnectionPool,
    budget: ReceiveBudget,
    sessions: Arc<Mutex<Vec<Weak<SessionInner>>>>,
}
impl fmt::Debug for MailboxClient {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("MailboxClient([REDACTED])")
    }
}
impl Default for MailboxClient {
    fn default() -> Self {
        Self::new()
    }
}
impl MailboxClient {
    /// Uses the existing mailbox HubDialer, trusted relay filtering and bounded pool.
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::Mailbox),
            pool: ConnectionPool::default(),
            budget: ReceiveBudget::default(),
            sessions: Arc::new(Mutex::new(Vec::new())),
        }
    }
    /// Connects without 0-RTT and reuses authentication only for this exact TLS connection.
    pub async fn connect(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
    ) -> Result<MailboxSession, ClientError> {
        let local = endpoint.id();
        let remote = destination.id;
        let lease = if let Some(lease) = self.pool.checkout(local, remote, HubProtocol::Mailbox) {
            lease
        } else {
            let _guard = self
                .pool
                .dial_guard(DialClass::Interactive, local, remote, HubProtocol::Mailbox)
                .await
                .map_err(|_| ClientError::Capacity)?;
            if let Some(lease) = self.pool.checkout(local, remote, HubProtocol::Mailbox) {
                lease
            } else {
                let connection = Arc::new(self.dialer.connect(endpoint, destination).await?);
                self.pool.insert(local, HubProtocol::Mailbox, connection)
            }
        };
        // Local registry/budget failures must not evict an otherwise healthy link.
        let mut lease = HealthyCheckout(Some(lease));
        let connection = lease
            .0
            .as_ref()
            .map(|lease| lease.connection())
            .ok_or(ClientError::Capacity)?;
        let mut sessions = self.sessions.lock().map_err(|_| ClientError::Capacity)?;
        sessions.retain(|session| session.strong_count() > 0);
        for existing in sessions.iter().filter_map(Weak::upgrade) {
            if existing
                .connection
                .as_ref()
                .is_some_and(|other| Arc::ptr_eq(other, &connection))
            {
                return Ok(MailboxSession(existing));
            }
        }
        // Never forget a live reader identity binding because another connection
        // was used. Dropping this local guard finishes the checked-out lease true.
        if sessions.len() >= super::policy::MAX_LIVE_SESSIONS {
            return Err(ClientError::Capacity);
        }
        let link = Arc::new(HubLink(Arc::clone(&connection)));
        let binding = SessionBinding::for_client(*local.as_bytes(), link.as_ref())?;
        let budget = self.budget.for_connection(&binding)?;
        let session = Arc::new(SessionInner {
            link,
            binding,
            budget,
            active: ActiveRequests::default(),
            authentication: tokio::sync::Mutex::new(None),
            connection: Some(connection),
            lease: Mutex::new(lease.0.take()),
        });
        sessions.push(Arc::downgrade(&session));
        crate::connection_observer::tag_endpoint_purpose(
            remote,
            crate::connection_observer::ConnectionPurpose::mailbox(),
        );
        Ok(MailboxSession(session))
    }
    /// Closes pooled connections before the account endpoint is stopped.
    pub fn close_from(&self, local: crate::IrohEndpointId) {
        self.pool.close_from(local);
    }
}

// No transport operation occurs after checkout while this guard is held.
// Session ownership takes the lease; any local early return preserves it.
struct HealthyCheckout(Option<crate::protocols::connection_pool::PooledRequest>);
impl Drop for HealthyCheckout {
    fn drop(&mut self) {
        if let Some(lease) = self.0.take() {
            lease.finish(true);
        }
    }
}
