use std::{sync::Arc, time::Duration};

use hub_core::ids::{AccountId, DeviceId};
use hub_crypto::DeviceKeyBundle;
use hub_net::{IrohEndpoint, IrohEndpointAddr};
use hub_store::LocalIdentity;
use tokio::sync::{mpsc, oneshot, watch};

use crate::{
    HubApp,
    runtime_actor::{ActorError, ActorHandle, RouteIndexError},
};

mod scheduler;
pub(crate) use scheduler::forget_process_state as forget_warn_state;
#[cfg(test)]
pub(crate) use scheduler::pass_failure_warning_admitted;

pub const MAX_ACCOUNT_SYNC_ROUTES: usize = 64;
const COMMAND_CAPACITY: usize = 32;

type RouteKey = (AccountId, DeviceId, u32);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountSyncRoute {
    account_id: AccountId,
    peer_device_id: DeviceId,
    peer_device_generation: u32,
    destination: IrohEndpointAddr,
}

impl AccountSyncRoute {
    #[must_use]
    pub const fn new(
        account_id: AccountId,
        peer_device_id: DeviceId,
        peer_device_generation: u32,
        destination: IrohEndpointAddr,
    ) -> Self {
        Self {
            account_id,
            peer_device_id,
            peer_device_generation,
            destination,
        }
    }

    const fn key(&self) -> RouteKey {
        (
            self.account_id,
            self.peer_device_id,
            self.peer_device_generation,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountSyncRuntimeConfig {
    pub interval: Duration,
    /// The longest a pass may go without finishing a unit of work.
    pub attempt_timeout: Duration,
}

impl AccountSyncRuntimeConfig {
    pub fn new(
        interval: Duration,
        attempt_timeout: Duration,
    ) -> Result<Self, AccountSyncRuntimeError> {
        if interval.is_zero() || attempt_timeout.is_zero() {
            return Err(AccountSyncRuntimeError::InvalidConfig);
        }
        Ok(Self {
            interval,
            attempt_timeout,
        })
    }
}

impl Default for AccountSyncRuntimeConfig {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(30),
            attempt_timeout: Duration::from_secs(45),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccountSyncRuntimeReport {
    pub routes_considered: u32,
    pub succeeded: u32,
    pub deferred: u32,
    /// The deferred passes that reached the sibling and left the catalog to it.
    pub left_to_peer: u32,
    pub failed: u32,
    pub documents_processed: u32,
    /// Passes with durable evidence changes or changed document sync work.
    pub changed_routes: u32,
    pub account_core_applied_changes: u32,
    pub account_core_sent_bytes: u64,
    pub account_core_received_bytes: u64,
    pub local_state_failures: u32,
    pub route_unavailable_failures: u32,
    pub peer_authority_failures: u32,
    pub catalog_failures: u32,
    pub peer_governance_failures: u32,
    pub device_sync_failures: u32,
    pub manifest_refresh_failures: u32,
    pub runtime_task_failures: u32,
    pub attempt_timeout_failures: u32,
    /// Contacts skipped in converged passes because their sibling catalog artifact could not
    /// be adopted.
    pub skipped_contacts: u32,
    pub last_local_state_failure: Option<&'static str>,
    pub last_catalog_failure: Option<&'static str>,
    /// The exact peer-governance variant of the last failed pass, or the last per-contact
    /// skip of a converged one.
    pub last_peer_governance_failure: Option<&'static str>,
    pub last_device_sync_failure: Option<AccountDeviceSyncFailure>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountDeviceSyncFailure {
    Connect,
    Stream,
    Frame,
    Wire,
    Document,
    Authority,
    CatchUp,
    Session,
    RelationshipSession(crate::sync::DeviceSyncErrorDetail),
    RelationshipRegistry,
    Store,
    AccountViewCheckpoint,
    Rebuild,
    UnexpectedDocument,
    InvalidTarget,
    AuthenticatedEndpointChanged,
    UnexpectedRecordKind,
    RemoteInvalidOpen,
    RemoteUnauthorized,
    RemoteLimitExceeded,
    RemoteProtocol(crate::sync::DeviceSyncErrorDetail),
    RemoteConflict,
    RemoteInternal,
    ConnectionTimeout,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum AccountSyncFailureClass {
    LocalState,
    RouteUnavailable,
    PeerAuthority,
    Catalog,
    PeerGovernance,
    DeviceSync,
    ManifestRefresh,
    RuntimeTask,
    AttemptTimeout,
}

impl AccountSyncFailureClass {
    const fn name(self) -> &'static str {
        match self {
            Self::LocalState => "local_state",
            Self::RouteUnavailable => "route_unavailable",
            Self::PeerAuthority => "peer_authority",
            Self::Catalog => "catalog",
            Self::PeerGovernance => "peer_governance",
            Self::DeviceSync => "device_sync",
            Self::ManifestRefresh => "manifest_refresh",
            Self::RuntimeTask => "runtime_task",
            Self::AttemptTimeout => "attempt_timeout",
        }
    }
}

impl AccountSyncRuntimeReport {
    fn record_failures(&mut self, class: AccountSyncFailureClass, count: u32) {
        self.failed = self.failed.saturating_add(count);
        let classified = match class {
            AccountSyncFailureClass::LocalState => &mut self.local_state_failures,
            AccountSyncFailureClass::RouteUnavailable => &mut self.route_unavailable_failures,
            AccountSyncFailureClass::PeerAuthority => &mut self.peer_authority_failures,
            AccountSyncFailureClass::Catalog => &mut self.catalog_failures,
            AccountSyncFailureClass::PeerGovernance => &mut self.peer_governance_failures,
            AccountSyncFailureClass::DeviceSync => &mut self.device_sync_failures,
            AccountSyncFailureClass::ManifestRefresh => &mut self.manifest_refresh_failures,
            AccountSyncFailureClass::RuntimeTask => &mut self.runtime_task_failures,
            AccountSyncFailureClass::AttemptTimeout => &mut self.attempt_timeout_failures,
        };
        *classified = classified.saturating_add(count);
    }

    fn record_failure(&mut self, class: AccountSyncFailureClass) {
        self.record_failures(class, 1);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountSyncTrigger {
    Startup,
    AccountMutation,
    Interval,
    RouteUpsert,
    RecoveryCoalesced,
    /// A sibling asked this device under authority it does not hold yet, so this device
    /// pulls (`HubApp::wake_account_sync_from_sibling`).
    SiblingAhead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountSyncRuntimeSnapshot {
    pub trigger: AccountSyncTrigger,
    pub report: AccountSyncRuntimeReport,
    /// When this pass finished, in Unix milliseconds.
    pub completed_at_ms: u64,
}

pub struct AccountSyncRuntime {
    actor: ActorHandle<RuntimeCommand>,
    snapshots: watch::Receiver<Option<AccountSyncRuntimeSnapshot>>,
    observation_actor: Arc<crate::device_connection_observations::ObservationActor>,
}

impl AccountSyncRuntime {
    pub(crate) fn spawn(
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        identity: LocalIdentity,
        local_device: Arc<DeviceKeyBundle>,
        initial_routes: Vec<AccountSyncRoute>,
        config: AccountSyncRuntimeConfig,
    ) -> Result<Self, AccountSyncRuntimeError> {
        AccountSyncRuntimeConfig::new(config.interval, config.attempt_timeout)?;
        let state_rx = app.subscribe_state_invalidations();
        let (commands, command_rx) = mpsc::channel(COMMAND_CAPACITY);
        let (snapshot_tx, snapshots) = watch::channel(None);
        let observation_actor = Arc::new(app.device_connection_observations.activate(
            crate::device_connection_observations::ObservationOwner {
                account_id: identity.account_id(),
                local_device_id: identity.device_id(),
                local_device_generation: identity.device_generation(),
            },
        ));
        let join = scheduler::spawn_runtime(
            app,
            endpoint,
            identity,
            local_device,
            initial_routes,
            config,
            state_rx,
            command_rx,
            snapshot_tx,
            Arc::clone(&observation_actor),
        )?;
        Ok(Self {
            actor: ActorHandle::new(commands, None, join),
            snapshots,
            observation_actor,
        })
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<Option<AccountSyncRuntimeSnapshot>> {
        self.snapshots.clone()
    }

    pub async fn upsert_route(
        &self,
        route: AccountSyncRoute,
    ) -> Result<(), AccountSyncRuntimeError> {
        let route = Box::new(route);
        self.actor
            .request(|reply| RuntimeCommand::Upsert { route, reply })
            .await?
    }

    pub async fn remove_route(
        &self,
        account_id: AccountId,
        peer_device_id: DeviceId,
        peer_device_generation: u32,
    ) -> Result<bool, AccountSyncRuntimeError> {
        let key = (account_id, peer_device_id, peer_device_generation);
        Ok(self
            .actor
            .request(|reply| RuntimeCommand::Remove { key, reply })
            .await?)
    }

    /// Queue a trusted local connectivity/resume signal for the trailing recovery gate.
    pub(crate) async fn reprobe_parked(&self) -> Result<(), AccountSyncRuntimeError> {
        self.actor
            .request(|reply| RuntimeCommand::ReprobeParked { reply })
            .await?;
        Ok(())
    }

    pub async fn shutdown(mut self) -> Result<(), AccountSyncRuntimeError> {
        self.observation_actor.retire();
        Ok(self
            .actor
            .shutdown(|reply| RuntimeCommand::Shutdown { reply })
            .await?)
    }
}

impl Drop for AccountSyncRuntime {
    fn drop(&mut self) {
        self.observation_actor.retire();
    }
}

impl From<ActorError> for AccountSyncRuntimeError {
    fn from(error: ActorError) -> Self {
        match error {
            ActorError::Closed | ActorError::StartupAlreadyObserved => Self::RuntimeClosed,
            ActorError::Join => Self::RuntimeJoin,
        }
    }
}

impl From<RouteIndexError> for AccountSyncRuntimeError {
    fn from(error: RouteIndexError) -> Self {
        match error {
            RouteIndexError::CapacityExceeded => Self::RouteCapacityExceeded,
            RouteIndexError::Duplicate => Self::DuplicateInitialRoute,
        }
    }
}

pub(super) enum RuntimeCommand {
    ReprobeParked {
        reply: oneshot::Sender<()>,
    },
    Upsert {
        route: Box<AccountSyncRoute>,
        reply: oneshot::Sender<Result<(), AccountSyncRuntimeError>>,
    },
    Remove {
        key: RouteKey,
        reply: oneshot::Sender<bool>,
    },
    Shutdown {
        reply: oneshot::Sender<()>,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum AccountSyncRuntimeError {
    #[error("account sync runtime configuration is invalid")]
    InvalidConfig,
    #[error("account sync route capacity is exhausted")]
    RouteCapacityExceeded,
    #[error("account sync initial routes contain a duplicate device selector")]
    DuplicateInitialRoute,
    #[error("account sync runtime is closed")]
    RuntimeClosed,
    #[error("account sync runtime task failed")]
    RuntimeJoin,
}
