use std::{sync::Arc, time::Duration};

use hub_core::ids::{AccountId, DeviceId, ManifestId};
use hub_crypto::DeviceKeyBundle;
use hub_net::{HubConnectionEvents, IrohEndpoint, IrohEndpointAddr};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};

use crate::HubApp;

mod scheduler;

pub const MAX_MANIFEST_REFRESH_RETRY_ROUTES: usize = 64;
const COMMAND_CAPACITY: usize = 32;

type RouteKey = (AccountId, DeviceId, u32);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestRefreshRetryRoute {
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
            account_id,
            responder_device_id,
            responder_device_generation,
            destination,
        }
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
    ConnectionEstablished,
    ConnectionEventsLagged,
    RecoveryCoalesced,
    Manual,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManifestRefreshRetrySnapshot {
    pub trigger: ManifestRefreshRetryTrigger,
    pub report: ManifestRefreshRetryReport,
}

pub struct ManifestRefreshRetryRuntime {
    commands: mpsc::Sender<RuntimeCommand>,
    connection_events: HubConnectionEvents,
    snapshots: watch::Receiver<Option<ManifestRefreshRetrySnapshot>>,
    startup: Option<
        oneshot::Receiver<Result<ManifestRefreshRetryReport, ManifestRefreshRetryRuntimeError>>,
    >,
    join: Option<JoinHandle<()>>,
}

impl ManifestRefreshRetryRuntime {
    pub fn spawn(
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        local_device: Arc<DeviceKeyBundle>,
        initial_routes: Vec<ManifestRefreshRetryRoute>,
        config: ManifestRefreshRetryRuntimeConfig,
    ) -> Result<Self, ManifestRefreshRetryRuntimeError> {
        Self::spawn_with_connection_events(
            app,
            endpoint,
            local_device,
            initial_routes,
            config,
            HubConnectionEvents::new(),
        )
    }

    pub(crate) fn spawn_with_connection_events(
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        local_device: Arc<DeviceKeyBundle>,
        initial_routes: Vec<ManifestRefreshRetryRoute>,
        config: ManifestRefreshRetryRuntimeConfig,
        connection_events: HubConnectionEvents,
    ) -> Result<Self, ManifestRefreshRetryRuntimeError> {
        ManifestRefreshRetryRuntimeConfig::new(config.interval)?;
        let connection_rx = connection_events.subscribe();
        let (commands, command_rx) = mpsc::channel(COMMAND_CAPACITY);
        let (snapshot_tx, snapshots) = watch::channel(None);
        let (startup_reply, startup) = oneshot::channel();
        let join = scheduler::spawn_runtime(
            app,
            endpoint,
            local_device,
            initial_routes,
            config,
            connection_rx,
            command_rx,
            snapshot_tx,
            startup_reply,
        )?;
        Ok(Self {
            commands,
            connection_events,
            snapshots,
            startup: Some(startup),
            join: Some(join),
        })
    }

    #[must_use]
    pub fn connection_events(&self) -> HubConnectionEvents {
        self.connection_events.clone()
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<Option<ManifestRefreshRetrySnapshot>> {
        self.snapshots.clone()
    }

    pub async fn wait_startup(
        &mut self,
    ) -> Result<ManifestRefreshRetryReport, ManifestRefreshRetryRuntimeError> {
        self.startup
            .take()
            .ok_or(ManifestRefreshRetryRuntimeError::StartupAlreadyObserved)?
            .await
            .map_err(|_| ManifestRefreshRetryRuntimeError::RuntimeClosed)?
    }

    pub async fn upsert_route(
        &self,
        route: ManifestRefreshRetryRoute,
    ) -> Result<(), ManifestRefreshRetryRuntimeError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::Upsert {
                route: Box::new(route),
                reply,
            })
            .await
            .map_err(|_| ManifestRefreshRetryRuntimeError::RuntimeClosed)?;
        response
            .await
            .map_err(|_| ManifestRefreshRetryRuntimeError::RuntimeClosed)?
    }

    pub async fn remove_route(
        &self,
        account_id: AccountId,
        responder_device_id: DeviceId,
        responder_device_generation: u32,
    ) -> Result<bool, ManifestRefreshRetryRuntimeError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::Remove {
                key: (account_id, responder_device_id, responder_device_generation),
                reply,
            })
            .await
            .map_err(|_| ManifestRefreshRetryRuntimeError::RuntimeClosed)?;
        response
            .await
            .map_err(|_| ManifestRefreshRetryRuntimeError::RuntimeClosed)
    }

    pub async fn refresh_now(
        &self,
    ) -> Result<ManifestRefreshRetryReport, ManifestRefreshRetryRuntimeError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::RefreshNow { reply })
            .await
            .map_err(|_| ManifestRefreshRetryRuntimeError::RuntimeClosed)?;
        response
            .await
            .map_err(|_| ManifestRefreshRetryRuntimeError::RuntimeClosed)?
    }

    pub async fn shutdown(mut self) -> Result<(), ManifestRefreshRetryRuntimeError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::Shutdown { reply })
            .await
            .map_err(|_| ManifestRefreshRetryRuntimeError::RuntimeClosed)?;
        response
            .await
            .map_err(|_| ManifestRefreshRetryRuntimeError::RuntimeClosed)?;
        if let Some(join) = self.join.take() {
            join.await
                .map_err(|_| ManifestRefreshRetryRuntimeError::RuntimeJoin)?;
        }
        Ok(())
    }
}

impl Drop for ManifestRefreshRetryRuntime {
    fn drop(&mut self) {
        if let Some(join) = self.join.take() {
            join.abort();
        }
    }
}

pub(super) enum RuntimeCommand {
    Upsert {
        route: Box<ManifestRefreshRetryRoute>,
        reply: oneshot::Sender<Result<(), ManifestRefreshRetryRuntimeError>>,
    },
    Remove {
        key: RouteKey,
        reply: oneshot::Sender<bool>,
    },
    RefreshNow {
        reply:
            oneshot::Sender<Result<ManifestRefreshRetryReport, ManifestRefreshRetryRuntimeError>>,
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
    #[error("manifest refresh retry runtime is already refreshing")]
    RuntimeBusy,
    #[error("manifest refresh retry runtime task failed")]
    RuntimeJoin,
}
