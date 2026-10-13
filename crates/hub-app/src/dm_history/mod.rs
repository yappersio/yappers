use std::{sync::Arc, time::Duration};

use hub_crypto::DeviceKeyBundle;
use hub_net::{HubConnection, HubProtocolHandler, ProtocolAcceptError};
use hub_store::LocalIdentity;
use tokio::time::timeout;

use crate::HubApp;

mod admission;
mod carrier;
mod carrier_receive;
pub(crate) use carrier_receive::{SiblingCopyError, SiblingCopyOutcome, receive_sibling_copy};
mod gate;
mod parked;
pub(crate) use carrier::{SiblingConfirmations, carries_to_siblings, has_other_active_device};
pub(crate) use gate::SessionAdmission;
mod authorization;
mod runtime;
mod session;

pub use runtime::{DmHistoryPeerStatus, DmHistoryRuntime, DmHistoryRuntimeSnapshot};

pub use session::sync_dm_history_peer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmHistorySessionConfig {
    pub max_pages: u32,
    pub max_session_bytes: usize,
    pub session_timeout: Duration,
    pub idle_timeout: Duration,
}

impl DmHistorySessionConfig {
    pub const fn production() -> Self {
        Self {
            max_pages: 64,
            max_session_bytes: 16 * 1024 * 1024,
            session_timeout: Duration::from_secs(60),
            idle_timeout: Duration::from_secs(60),
        }
    }

    fn validate(self) -> Result<(), DmHistoryError> {
        if self.max_pages == 0
            || self.max_session_bytes == 0
            || self.session_timeout.is_zero()
            || self.idle_timeout.is_zero()
        {
            return Err(DmHistoryError::InvalidConfig);
        }
        Ok(())
    }
}

impl Default for DmHistorySessionConfig {
    fn default() -> Self {
        Self::production()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DmHistorySyncReport {
    pub cursor: u64,
    pub head: u64,
    pub imported_entries: u32,
    pub pages_received: u32,
    pub pages_sent: u32,
    pub acknowledged_sent_pages: u32,
    pub converged: bool,
}

pub struct DmHistoryHandler {
    app: Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    config: DmHistorySessionConfig,
    endpoint: Option<hub_net::IrohEndpoint>,
}

impl DmHistoryHandler {
    pub fn new(
        app: Arc<HubApp>,
        identity: LocalIdentity,
        device: Arc<DeviceKeyBundle>,
        config: DmHistorySessionConfig,
    ) -> Self {
        Self {
            app,
            identity,
            device,
            config,
            endpoint: None,
        }
    }

    pub fn with_endpoint(mut self, endpoint: hub_net::IrohEndpoint) -> Self {
        self.endpoint = Some(endpoint);
        self
    }
}

impl std::fmt::Debug for DmHistoryHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DmHistoryHandler")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl HubProtocolHandler for DmHistoryHandler {
    async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
        self.serve(connection)
            .await
            .map(|_| ())
            .map_err(ProtocolAcceptError::from_err)
    }
}

impl DmHistoryHandler {
    /// Runs the session a sibling dialed in on `connection`.
    async fn serve(
        &self,
        connection: HubConnection,
    ) -> Result<DmHistorySyncReport, DmHistoryError> {
        timeout(self.config.session_timeout, async {
            self.config.validate()?;
            let peer = hub_net::AuthenticatedTransportPeer::from_connection(&connection);
            let context = authorization::authorize(&self.app, self.identity, &self.device,
                peer.endpoint_id(), None)?;
            let mut reservation = self.app.dm_history_sessions.reserve(
                (context.peer_device_id(), context.peer_device_generation()), self.identity.device_id(),
                context.peer_device_id())?;
            reservation.activate().await?;
            tokio::select! {
                _ = reservation.cancel.cancelled() => {
                    connection.close(0u8.into(), b"dm history superseded");
                    Err(DmHistoryError::Cancelled)
                }
                result = async {
                    let stream = connection.accept_bi().await?;
                    session::run(&self.app, self.identity, &self.device, context, stream, self.config, self.endpoint.as_ref()).await
                } => result,
            }
        }).await.map_err(|_| DmHistoryError::Timeout).and_then(|result| result)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DmHistoryError {
    #[error("DM reaction history awaits the reaction archive upgrade; cursor is unchanged")]
    ReactionArchiveUnavailable,
    #[error("invalid DM history session config")]
    InvalidConfig,
    #[error("DM history actor or peer identity is unavailable")]
    Identity,
    #[error("DM history session timed out")]
    Timeout,
    #[error("DM history peer or session capacity is busy")]
    Busy,
    #[error("DM history session was superseded")]
    Cancelled,
    #[error("DM history session budget exhausted")]
    Budget,
    #[error("DM history session budget exhausted after durable progress")]
    BudgetExhausted(DmHistorySyncReport),
    /// Peer input an honest sibling never sends; the detail names the failed check, no peer data.
    #[error("invalid DM history response or request: {0}")]
    InvalidPage(&'static str),
    #[error("DM history log changed during the session")]
    LogChanged,
    #[error("DM history writer stopped")]
    Writer,
    #[error(transparent)]
    Connect(#[from] hub_net::HubConnectError),
    #[error(transparent)]
    Stream(#[from] hub_net::HubStreamError),
    #[error(transparent)]
    Frame(#[from] hub_net::FrameIoError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    Shape(#[from] hub_core::dm_history::DmHistoryShapeError),
    #[error(transparent)]
    Store(#[from] hub_store::MessageArchiveStoreError),
    #[error(transparent)]
    Outbox(#[from] hub_store::OutboxStoreError),
    #[error(transparent)]
    History(#[from] crate::MessageHistoryError),
    #[error(transparent)]
    Authority(#[from] crate::SyncAuthorityStateError),
}

#[cfg(test)]
mod carrier_tests;
#[cfg(test)]
mod tests;
