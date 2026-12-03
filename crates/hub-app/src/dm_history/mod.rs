use std::{sync::Arc, time::Duration};

use hub_crypto::DeviceKeyBundle;
use hub_net::{HubConnection, HubProtocolHandler, ProtocolAcceptError};
use hub_store::LocalIdentity;
use tokio::time::timeout;

use crate::HubApp;

pub(crate) mod admission;
mod carrier;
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
        }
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
        inbound_outcome(self.serve(connection).await).map_err(ProtocolAcceptError::from_err)
    }
}

/// An inbound session's outcome for the router, which logs every error as a warning. The
/// double-dial tie-break refusing or superseding a sibling's dial is expected, not a failure:
/// `serve` closed the connection with its reason, which the dialer reads as its own error.
fn inbound_outcome(
    served: Result<DmHistorySyncReport, DmHistoryError>,
) -> Result<(), DmHistoryError> {
    match served {
        Ok(_) => Ok(()),
        Err(error) if error.tie_break_close().is_some() => {
            tracing::debug!(%error, "dm history: inbound session ended by the double-dial tie-break");
            Ok(())
        }
        Err(error) => Err(error),
    }
}

impl DmHistoryHandler {
    /// Runs the session a sibling dialed in on `connection`.
    async fn serve(
        &self,
        connection: HubConnection,
    ) -> Result<DmHistorySyncReport, DmHistoryError> {
        let served = timeout(self.config.session_timeout, async {
            self.config.validate()?;
            let peer = hub_net::AuthenticatedTransportPeer::from_connection(&connection);
            // LOW-5 (TH-32): any endpoint gets this far, so the account's authority is checked
            // within the protocol's work permits, released before the session's own admission
            // and its double-dial tie-break (`gate`).
            let work = self
                .app
                .responder_work
                .admit(crate::responder_work::ResponderProtocol::DmHistory)
                .await
                .ok_or(DmHistoryError::Busy)?;
            let context = authorization::authorize(&self.app, self.identity, &self.device,
                peer.endpoint_id(), None)?;
            drop(work);
            let mut reservation = self.app.dm_history_sessions.reserve(
                (context.peer_device_id(), context.peer_device_generation()), self.identity.device_id(),
                context.peer_device_id())?;
            reservation.activate().await?;
            tokio::select! {
                _ = reservation.cancel.cancelled() => Err(DmHistoryError::Cancelled),
                result = async {
                    // NET-2: the authorized peer opens its stream at once; a connection that
                    // opens none holds the slot no longer than this.
                    let stream = tokio::time::timeout(
                        std::time::Duration::from_secs(10),
                        connection.accept_bi(),
                    )
                    .await
                    .map_err(|_| DmHistoryError::Timeout)??;
                    session::run(&self.app, self.identity, &self.device, context, stream, self.config).await
                } => result,
            }
        }).await.map_err(|_| DmHistoryError::Timeout).and_then(|result| result);
        if let Some(reason) = served
            .as_ref()
            .err()
            .and_then(DmHistoryError::tie_break_close)
        {
            connection.close(0u8.into(), reason);
        }
        served
    }
}

impl DmHistoryError {
    /// The close reason of a session the double-dial tie-break refused (another session with the
    /// sibling holds its reservation, or no permit) or superseded (the preferred dial took over).
    fn tie_break_close(&self) -> Option<&'static [u8]> {
        match self {
            Self::Busy => Some(b"dm history busy"),
            Self::Cancelled => Some(b"dm history superseded"),
            _ => None,
        }
    }
}

impl DmHistoryError {
    /// An entry the archive refuses as it stands -- a body or conversation that conflicts with
    /// what this device holds, or that no own change could have written: it never admits on a
    /// retry, so it is parked or settled, never retried. A peer's edit not due yet is parked too,
    /// so it never stalls the sibling's log, but below this build's format, so the startup replay
    /// admits it once it is due (`session::parked_level`).
    pub(crate) const fn refuses_entry(&self) -> bool {
        use hub_store::MessageArchiveStoreError as Archive;
        matches!(
            self,
            Self::InvalidPage(_)
                | Self::Canonical(_)
                | Self::Shape(_)
                | Self::Outbox(hub_store::OutboxStoreError::EnvelopeMismatch)
                | Self::Store(
                    Archive::DeliveryConflict
                        | Archive::InvalidEnvelope
                        | Archive::InvalidPlaintext
                        | Archive::EditNotDue { .. }
                        | Archive::InvalidConversation
                        | Archive::ReactionTargetUnavailable
                        | Archive::ReactionAtCapacity
                        | Archive::CopiedEditNeedsOriginal
                        | Archive::ChangeRefused,
                )
        )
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
    LocalStore(#[from] hub_store::StoreError),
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
