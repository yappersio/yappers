use std::{sync::Arc, time::Duration};

use hub_core::ids::{AccountId, DeviceId, ManifestId};
use hub_crypto::DeviceKeyBundle;
use hub_net::{IrohEndpoint, IrohEndpointAddr};
use tokio::sync::{mpsc, oneshot, watch};

use crate::{
    HubApp,
    runtime_actor::{ActorError, ActorHandle, RouteIndexError},
};

mod device_hints;
mod scheduler;

pub(crate) use device_hints::{ContactDeviceHint, ContactDeviceHints};

pub const MAX_MANIFEST_REFRESH_RETRY_ROUTES: usize =
    hub_core::limits::MAX_RELATIONSHIP_PEERS + hub_core::limits::ACTIVE_DEVICES;
const COMMAND_CAPACITY: usize = 32;

type RouteKey = (AccountId, DeviceId, u32);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestRefreshRetryRoute {
    pub(crate) require_ticket: bool,
    local_account: AccountId,
    account_id: AccountId,
    responder_device_id: DeviceId,
    responder_device_generation: u32,
    destination: IrohEndpointAddr,
}

impl ManifestRefreshRetryRoute {
    #[must_use]
    pub const fn new(
        account_id: AccountId,
        responder_device_id: DeviceId,
        responder_device_generation: u32,
        destination: IrohEndpointAddr,
    ) -> Self {
        Self {
            require_ticket: false,
            local_account: account_id,
            account_id,
            responder_device_id,
            responder_device_generation,
            destination,
        }
    }

    /// Refresh a contact's authority independently of its delivery route.
    #[must_use]
    pub const fn new_for_contact(
        local_account: AccountId,
        peer_account: AccountId,
        responder_device_id: DeviceId,
        responder_device_generation: u32,
        destination: IrohEndpointAddr,
    ) -> Self {
        Self {
            require_ticket: false,
            local_account,
            account_id: peer_account,
            responder_device_id,
            responder_device_generation,
            destination,
        }
    }

    pub(crate) fn is_contact(&self) -> bool {
        self.local_account != self.account_id
    }

    pub(crate) fn requiring_ticket(mut self) -> Self {
        self.require_ticket = true;
        self
    }

    const fn key(&self) -> RouteKey {
        (
            self.account_id,
            self.responder_device_id,
            self.responder_device_generation,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManifestRefreshRetryRuntimeConfig {
    pub interval: Duration,
}

impl ManifestRefreshRetryRuntimeConfig {
    pub fn new(interval: Duration) -> Result<Self, ManifestRefreshRetryRuntimeError> {
        if interval.is_zero() {
            return Err(ManifestRefreshRetryRuntimeError::InvalidConfig);
        }
        Ok(Self { interval })
    }
}

impl Default for ManifestRefreshRetryRuntimeConfig {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(60),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ManifestRefreshRetryReport {
    pub routes_considered: u32,
    pub succeeded: u32,
    pub failed: u32,
    pub manifest_id: Option<ManifestId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManifestRefreshRetryTrigger {
    Startup,
    Interval,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManifestRefreshRetrySnapshot {
    pub trigger: ManifestRefreshRetryTrigger,
    pub report: ManifestRefreshRetryReport,
}

pub struct ManifestRefreshRetryRuntime {
    actor: ActorHandle<
        RuntimeCommand,
        Result<ManifestRefreshRetryReport, ManifestRefreshRetryRuntimeError>,
    >,
    snapshots: watch::Receiver<Option<ManifestRefreshRetrySnapshot>>,
}

impl ManifestRefreshRetryRuntime {
    pub fn spawn(
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        local_device: Arc<DeviceKeyBundle>,
        initial_routes: Vec<ManifestRefreshRetryRoute>,
        config: ManifestRefreshRetryRuntimeConfig,
    ) -> Result<Self, ManifestRefreshRetryRuntimeError> {
        ManifestRefreshRetryRuntimeConfig::new(config.interval)?;
        let (commands, command_rx) = mpsc::channel(COMMAND_CAPACITY);
        let (snapshot_tx, snapshots) = watch::channel(None);
        let (startup_reply, startup) = oneshot::channel();
        let join = scheduler::spawn_runtime(
            app,
            endpoint,
            local_device,
            initial_routes,
            config,
            command_rx,
            snapshot_tx,
            startup_reply,
        )?;
        Ok(Self {
            actor: ActorHandle::new(commands, Some(startup), join),
            snapshots,
        })
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<Option<ManifestRefreshRetrySnapshot>> {
        self.snapshots.clone()
    }

    pub async fn wait_startup(
        &mut self,
    ) -> Result<ManifestRefreshRetryReport, ManifestRefreshRetryRuntimeError> {
        self.actor.wait_startup().await?
    }

    pub async fn upsert_route(
        &self,
        route: ManifestRefreshRetryRoute,
    ) -> Result<(), ManifestRefreshRetryRuntimeError> {
        let route = Box::new(route);
        self.actor
            .request(|reply| RuntimeCommand::Upsert { route, reply })
            .await?
    }

    pub async fn remove_route(
        &self,
        account_id: AccountId,
        responder_device_id: DeviceId,
        responder_device_generation: u32,
    ) -> Result<bool, ManifestRefreshRetryRuntimeError> {
        let key = (account_id, responder_device_id, responder_device_generation);
        Ok(self
            .actor
            .request(|reply| RuntimeCommand::Remove { key, reply })
            .await?)
    }

    /// Queue a local recovery signal; the trailing gate retains the sibling's failure budget.
    pub(crate) async fn reprobe_exhausted(&self) -> Result<(), ManifestRefreshRetryRuntimeError> {
        self.actor
            .request(|reply| RuntimeCommand::ReprobeExhausted { reply })
            .await?;
        Ok(())
    }

    pub async fn shutdown(mut self) -> Result<(), ManifestRefreshRetryRuntimeError> {
        Ok(self
            .actor
            .shutdown(|reply| RuntimeCommand::Shutdown { reply })
            .await?)
    }
}

impl From<ActorError> for ManifestRefreshRetryRuntimeError {
    fn from(error: ActorError) -> Self {
        match error {
            ActorError::Closed => Self::RuntimeClosed,
            ActorError::StartupAlreadyObserved => Self::StartupAlreadyObserved,
            ActorError::Join => Self::RuntimeJoin,
        }
    }
}

impl From<RouteIndexError> for ManifestRefreshRetryRuntimeError {
    fn from(error: RouteIndexError) -> Self {
        match error {
            RouteIndexError::CapacityExceeded => Self::RouteCapacityExceeded,
            RouteIndexError::Duplicate => Self::DuplicateInitialRoute,
        }
    }
}

pub(super) enum RuntimeCommand {
    ReprobeExhausted {
        reply: oneshot::Sender<()>,
    },
    Upsert {
        route: Box<ManifestRefreshRetryRoute>,
        reply: oneshot::Sender<Result<(), ManifestRefreshRetryRuntimeError>>,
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
pub enum ManifestRefreshRetryRuntimeError {
    #[error("manifest refresh retry runtime configuration is invalid")]
    InvalidConfig,
    #[error("manifest refresh retry route capacity is exhausted")]
    RouteCapacityExceeded,
    #[error("manifest refresh retry initial routes contain a duplicate device selector")]
    DuplicateInitialRoute,
    #[error("manifest refresh retry route revision is exhausted")]
    RouteRevisionExhausted,
    #[error("manifest refresh retry runtime is closed")]
    RuntimeClosed,
    #[error("manifest refresh retry startup result was already observed")]
    StartupAlreadyObserved,
    #[error("manifest refresh retry runtime task failed")]
    RuntimeJoin,
}
