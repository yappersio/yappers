use std::{sync::Arc, time::Duration};

use hub_core::ids::{AccountId, DeviceId};
use hub_crypto::DeviceKeyBundle;
use hub_net::{HubConnectionEvents, IrohEndpoint, IrohEndpointAddr};
use hub_store::LocalIdentity;
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};

use crate::HubApp;

mod scheduler;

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
    pub connection_cooldown: Duration,
}

impl AccountSyncRuntimeConfig {
    pub fn new(
        interval: Duration,
        connection_cooldown: Duration,
    ) -> Result<Self, AccountSyncRuntimeError> {
        if interval.is_zero() || connection_cooldown.is_zero() {
            return Err(AccountSyncRuntimeError::InvalidConfig);
        }
        Ok(Self {
            interval,
            connection_cooldown,
        })
    }
}

impl Default for AccountSyncRuntimeConfig {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(30),
            connection_cooldown: Duration::from_secs(30),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccountSyncRuntimeReport {
    pub routes_considered: u32,
    pub succeeded: u32,
    pub failed: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountSyncTrigger {
    Startup,
    Interval,
    ConnectionEstablished,
    RouteUpsert,
    RecoveryCoalesced,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountSyncRuntimeSnapshot {
    pub trigger: AccountSyncTrigger,
    pub report: AccountSyncRuntimeReport,
}

pub struct AccountSyncRuntime {
    commands: mpsc::Sender<RuntimeCommand>,
    snapshots: watch::Receiver<Option<AccountSyncRuntimeSnapshot>>,
    join: Option<JoinHandle<()>>,
}

impl AccountSyncRuntime {
    pub(crate) fn spawn_with_connection_events(
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        identity: LocalIdentity,
        local_device: Arc<DeviceKeyBundle>,
        initial_routes: Vec<AccountSyncRoute>,
        config: AccountSyncRuntimeConfig,
        connection_events: HubConnectionEvents,
    ) -> Result<Self, AccountSyncRuntimeError> {
        AccountSyncRuntimeConfig::new(config.interval, config.connection_cooldown)?;
        let connection_rx = connection_events.subscribe();
        let (commands, command_rx) = mpsc::channel(COMMAND_CAPACITY);
        let (snapshot_tx, snapshots) = watch::channel(None);
        let join = scheduler::spawn_runtime(
            app,
            endpoint,
            identity,
            local_device,
            initial_routes,
            config,
            connection_rx,
            command_rx,
            snapshot_tx,
        )?;
        Ok(Self {
            commands,
            snapshots,
            join: Some(join),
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
        let (reply, response) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::Upsert {
                route: Box::new(route),
                reply,
            })
            .await
            .map_err(|_| AccountSyncRuntimeError::RuntimeClosed)?;
        response
            .await
            .map_err(|_| AccountSyncRuntimeError::RuntimeClosed)?
    }

    pub async fn remove_route(
        &self,
        account_id: AccountId,
        peer_device_id: DeviceId,
        peer_device_generation: u32,
    ) -> Result<bool, AccountSyncRuntimeError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::Remove {
                key: (account_id, peer_device_id, peer_device_generation),
                reply,
            })
            .await
            .map_err(|_| AccountSyncRuntimeError::RuntimeClosed)?;
        response
            .await
            .map_err(|_| AccountSyncRuntimeError::RuntimeClosed)
    }

    pub async fn shutdown(mut self) -> Result<(), AccountSyncRuntimeError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::Shutdown { reply })
            .await
            .map_err(|_| AccountSyncRuntimeError::RuntimeClosed)?;
        response
            .await
            .map_err(|_| AccountSyncRuntimeError::RuntimeClosed)?;
        if let Some(join) = self.join.take() {
            join.await
                .map_err(|_| AccountSyncRuntimeError::RuntimeJoin)?;
        }
        Ok(())
    }
}

impl Drop for AccountSyncRuntime {
    fn drop(&mut self) {
        if let Some(join) = self.join.take() {
            join.abort();
        }
    }
}

pub(super) enum RuntimeCommand {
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
