use std::{sync::Arc, time::Duration};

use hub_core::{ids::AccountId, manifest::ManifestProofBytes};
use hub_net::{HubConnectionEvents, IrohEndpoint, IrohEndpointAddr};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};

use crate::{
    DeliveryMailboxTarget, DeliveryRetryError, DeliveryRetryTarget, HubApp, RetryPolicy,
    delivery_retry::{DeliveryManifestRefreshContext, DeliveryRetryBatch},
};

mod scheduler;

pub const MAX_DELIVERY_RETRY_ROUTES: usize = 512;
const COMMAND_CAPACITY: usize = 64;

#[derive(Clone, Debug)]
pub struct DeliveryRetryRoute {
    local_device: Arc<hub_crypto::DeviceKeyBundle>,
    local_account: AccountId,
    peer_account: AccountId,
    destination: IrohEndpointAddr,
    mailbox: Option<DeliveryMailboxTarget>,
    local_manifest_proof: ManifestProofBytes,
    manifest_refresh: Option<DeliveryManifestRefreshContext>,
}

impl DeliveryRetryRoute {
    pub fn new(
        app: &HubApp,
        local_device: Arc<hub_crypto::DeviceKeyBundle>,
        local_account: AccountId,
        peer_account: AccountId,
        destination: IrohEndpointAddr,
        local_manifest_proof: ManifestProofBytes,
    ) -> Result<Self, DeliveryRetryRuntimeError> {
        if local_account == peer_account {
            return Err(DeliveryRetryRuntimeError::InvalidRoute);
        }
        let local = crate::friend_ingress::validate_manifest_proof(&local_manifest_proof)
            .map_err(|error| DeliveryRetryRuntimeError::ManifestProof(Box::new(error)))?;
        if local.manifest.id_body.account_id != local_account {
            return Err(DeliveryRetryRuntimeError::InvalidRoute);
        }
        if app.store().governance().frontier(local_account)?
            != local.governance.reduction().governance_heads
        {
            return Err(DeliveryRetryRuntimeError::InvalidRoute);
        }
        let peer = app
            .store()
            .hub_cards()
            .current(peer_account)?
            .ok_or(DeliveryRetryRuntimeError::PeerRouteUnavailable)?;
        if !peer.transport_bindings().iter().any(|binding| {
            binding.unsigned.iroh_endpoint_id.as_bytes() == destination.id.as_bytes()
        }) {
            return Err(DeliveryRetryRuntimeError::InvalidRoute);
        }
        Ok(Self {
            local_device,
            local_account,
            peer_account,
            destination,
            mailbox: None,
            local_manifest_proof,
            manifest_refresh: None,
        })
    }

    pub fn with_manifest_refresh(
        mut self,
        app: Arc<HubApp>,
        local_device: Arc<hub_crypto::DeviceKeyBundle>,
        responder_device_id: hub_core::ids::DeviceId,
        responder_device_generation: u32,
    ) -> Result<Self, DeliveryRetryRuntimeError> {
        self.manifest_refresh = Some(DeliveryManifestRefreshContext::new(
            app,
            self.retry_target(),
            Arc::clone(&local_device),
            responder_device_id,
            responder_device_generation,
        )?);
        Ok(self)
    }

    pub fn with_mailbox(
        mut self,
        app: &HubApp,
        destination: IrohEndpointAddr,
        sender: Arc<hub_crypto::DeviceKeyBundle>,
    ) -> Result<Self, DeliveryRetryRuntimeError> {
        self.mailbox = Some(DeliveryMailboxTarget::new(
            app,
            self.local_account,
            self.peer_account,
            destination,
            Arc::clone(&sender),
            self.local_manifest_proof.clone(),
        )?);
        if sender.device_id() != self.local_device.device_id()
            || sender.generation() != self.local_device.generation()
        {
            return Err(DeliveryRetryRuntimeError::InvalidRoute);
        }
        Ok(self)
    }

    fn key(&self) -> (AccountId, AccountId) {
        (self.local_account, self.peer_account)
    }

    fn retry_target(&self) -> DeliveryRetryTarget<'_> {
        DeliveryRetryTarget {
            destination: &self.destination,
            mailbox: self.mailbox.as_ref(),
            local_device: &self.local_device,
            local_account: self.local_account,
            peer_account: self.peer_account,
            local_manifest_proof: &self.local_manifest_proof,
        }
    }

    async fn flush(
        &self,
        retry: &crate::DeliveryRetry<'_>,
        endpoint: &IrohEndpoint,
        now_ms: u64,
        limit: usize,
        reset_backoff: bool,
    ) -> Result<crate::DeliveryRetryReport, DeliveryRetryError> {
        retry
            .flush_route_configured(
                endpoint,
                self.retry_target(),
                self.manifest_refresh.as_ref(),
                DeliveryRetryBatch::route(now_ms, limit, reset_backoff),
            )
            .await
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeliveryRetryRuntimeConfig {
    pub interval: Duration,
    pub batch_limit: usize,
    pub policy: RetryPolicy,
}

impl DeliveryRetryRuntimeConfig {
    pub fn new(
        interval: Duration,
        batch_limit: usize,
        policy: RetryPolicy,
    ) -> Result<Self, DeliveryRetryRuntimeError> {
        if interval.is_zero() || batch_limit == 0 || batch_limit > 100 {
            return Err(DeliveryRetryRuntimeError::InvalidConfig);
        }
        Ok(Self {
            interval,
            batch_limit,
            policy,
        })
    }
}

impl Default for DeliveryRetryRuntimeConfig {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(30),
            batch_limit: 100,
            policy: RetryPolicy::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeliveryRetryRuntimeReport {
    pub routes_considered: u32,
    pub attempted: u32,
    pub delivered: u32,
    pub deferred: u32,
    pub unsupported: u32,
    pub mailbox_acknowledged: u32,
    pub mailbox_failed: u32,
    pub failed_routes: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryRetryTrigger {
    Startup,
    Interval,
    EndpointAddressChanged,
    ConnectionEstablished,
    ConnectionEventsLagged,
    RecoveryCoalesced,
    Manual,
}

impl DeliveryRetryTrigger {
    const fn resets_backoff(self) -> bool {
        !matches!(self, Self::Interval)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeliveryRetryRuntimeSnapshot {
    pub trigger: DeliveryRetryTrigger,
    pub report: DeliveryRetryRuntimeReport,
}

pub struct DeliveryRetryRuntime {
    commands: mpsc::Sender<RuntimeCommand>,
    connection_events: HubConnectionEvents,
    snapshots: watch::Receiver<Option<DeliveryRetryRuntimeSnapshot>>,
    startup:
        Option<oneshot::Receiver<Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError>>>,
    join: Option<JoinHandle<()>>,
}

impl DeliveryRetryRuntime {
    pub fn spawn(
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        initial_routes: Vec<DeliveryRetryRoute>,
        config: DeliveryRetryRuntimeConfig,
    ) -> Result<Self, DeliveryRetryRuntimeError> {
        Self::spawn_with_connection_events(
            app,
            endpoint,
            initial_routes,
            config,
            HubConnectionEvents::new(),
        )
    }

    pub(crate) fn spawn_with_connection_events(
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        initial_routes: Vec<DeliveryRetryRoute>,
        config: DeliveryRetryRuntimeConfig,
        connection_events: HubConnectionEvents,
    ) -> Result<Self, DeliveryRetryRuntimeError> {
        DeliveryRetryRuntimeConfig::new(config.interval, config.batch_limit, config.policy)?;
        let connection_rx = connection_events.subscribe();
        let (commands, command_rx) = mpsc::channel(COMMAND_CAPACITY);
        let (snapshot_tx, snapshots) = watch::channel(None);
        let (startup_reply, startup) = oneshot::channel();
        let join = scheduler::spawn_runtime(
            app,
            endpoint,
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
    pub fn subscribe(&self) -> watch::Receiver<Option<DeliveryRetryRuntimeSnapshot>> {
        self.snapshots.clone()
    }

    pub async fn wait_startup(
        &mut self,
    ) -> Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError> {
        self.startup
            .take()
            .ok_or(DeliveryRetryRuntimeError::StartupAlreadyObserved)?
            .await
            .map_err(|_| DeliveryRetryRuntimeError::RuntimeClosed)?
    }

    pub async fn upsert_route(
        &self,
        route: DeliveryRetryRoute,
    ) -> Result<(), DeliveryRetryRuntimeError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::Upsert {
                route: Box::new(route),
                reply,
            })
            .await
            .map_err(|_| DeliveryRetryRuntimeError::RuntimeClosed)?;
        response
            .await
            .map_err(|_| DeliveryRetryRuntimeError::RuntimeClosed)?
    }

    pub async fn remove_route(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
    ) -> Result<bool, DeliveryRetryRuntimeError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::Remove {
                key: (local_account, peer_account),
                reply,
            })
            .await
            .map_err(|_| DeliveryRetryRuntimeError::RuntimeClosed)?;
        response
            .await
            .map_err(|_| DeliveryRetryRuntimeError::RuntimeClosed)
    }

    pub async fn flush_now(
        &self,
        now_ms: u64,
    ) -> Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::FlushAll { now_ms, reply })
            .await
            .map_err(|_| DeliveryRetryRuntimeError::RuntimeClosed)?;
        response
            .await
            .map_err(|_| DeliveryRetryRuntimeError::RuntimeClosed)?
    }

    pub async fn shutdown(mut self) -> Result<(), DeliveryRetryRuntimeError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::Shutdown { reply })
            .await
            .map_err(|_| DeliveryRetryRuntimeError::RuntimeClosed)?;
        response
            .await
            .map_err(|_| DeliveryRetryRuntimeError::RuntimeClosed)?;
        if let Some(join) = self.join.take() {
            join.await
                .map_err(|_| DeliveryRetryRuntimeError::RuntimeJoin)?;
        }
        Ok(())
    }
}

impl Drop for DeliveryRetryRuntime {
    fn drop(&mut self) {
        if let Some(join) = self.join.take() {
            join.abort();
        }
    }
}

enum RuntimeCommand {
    Upsert {
        route: Box<DeliveryRetryRoute>,
        reply: oneshot::Sender<Result<(), DeliveryRetryRuntimeError>>,
    },
    Remove {
        key: (AccountId, AccountId),
        reply: oneshot::Sender<bool>,
    },
    FlushAll {
        now_ms: u64,
        reply: oneshot::Sender<Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError>>,
    },
    Shutdown {
        reply: oneshot::Sender<()>,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum DeliveryRetryRuntimeError {
    #[error("delivery retry runtime configuration is invalid")]
    InvalidConfig,
    #[error("delivery retry route is invalid")]
    InvalidRoute,
    #[error("delivery retry mailbox route does not match the peer HubCard")]
    InvalidMailboxRoute,
    #[error("delivery retry peer route is unavailable")]
    PeerRouteUnavailable,
    #[error("delivery retry route capacity is exhausted")]
    RouteCapacityExceeded,
    #[error("delivery retry initial routes contain a duplicate account pair")]
    DuplicateInitialRoute,
    #[error("delivery retry runtime is closed")]
    RuntimeClosed,
    #[error("delivery retry startup result was already observed")]
    StartupAlreadyObserved,
    #[error("delivery retry runtime is already flushing routes")]
    RuntimeBusy,
    #[error("delivery retry runtime task failed")]
    RuntimeJoin,
    #[error("local manifest proof is invalid: {0}")]
    ManifestProof(Box<crate::FriendIngressError>),
    #[error(transparent)]
    Delivery(#[from] DeliveryRetryError),
    #[error(transparent)]
    HubCard(#[from] hub_store::HubCardStoreError),
    #[error(transparent)]
    Governance(#[from] hub_store::GovernanceStoreError),
}
