use std::{collections::BTreeSet, sync::Arc, time::Duration};

use hub_core::ids::{AccountId, DeviceId, RoomId};
use hub_core::{ids::DeviceRouteEnvelopeDigest, manifest::DeviceRouteEnvelope};
use hub_crypto::DeviceKeyBundle;
use hub_net::IrohEndpoint;
use hub_store::LocalIdentity;
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};

use crate::{
    DefaultMailboxRoute, HubApp, LocalHubCardError, PreparedLocalHubCard,
    room_live_session_runtime::RoomLiveSessionHandle,
};

mod scheduler;
#[cfg(test)]
mod tests;

pub const ROUTE_PUBLICATION_DEBOUNCE: Duration = Duration::from_secs(1);
pub const ROUTE_PUBLICATION_INTERVAL: Duration = Duration::from_secs(60);
pub const ROUTE_PUBLICATION_REFRESH_HORIZON_MS: u64 = 360_000;
pub const ROUTE_PUBLICATION_SHUTDOWN_DEADLINE: Duration = Duration::from_secs(3);
pub const MAX_ROUTE_PUBLICATION_ATTEMPTS: u8 = 9;
pub const MAX_ROUTE_PUBLICATION_TARGETS_PER_SWEEP: usize = 32;
pub const MAX_ROUTE_PUBLICATION_CONCURRENCY: usize = 4;
pub const MAX_ROUTE_PUBLICATION_CONCURRENCY_PER_ACCOUNT: usize = 4;
pub const MAX_ROUTE_PUBLICATION_CONCURRENCY_PER_ROOM: usize = 4;

const COMMAND_CAPACITY: usize = 1;

#[derive(Clone, Debug)]
pub(crate) struct RoutePublicationStartupTargets {
    local_account_id: AccountId,
    accepted_accounts: Vec<AccountId>,
}

impl RoutePublicationStartupTargets {
    pub(crate) fn from_checkpoint(
        checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    ) -> Self {
        let accepted_accounts = checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .filter(|contact| contact.state == hub_core::wire::ContactState::ACCEPTED)
            .map(|contact| contact.peer_account)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        Self {
            local_account_id: checkpoint.account_id,
            accepted_accounts,
        }
    }

    pub(super) const fn local_account_id(&self) -> AccountId {
        self.local_account_id
    }

    pub(super) fn accepted_accounts(&self) -> &[AccountId] {
        &self.accepted_accounts
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoutePublicationRuntimeConfig {
    pub debounce: Duration,
    pub interval: Duration,
    pub refresh_horizon_ms: u64,
    pub shutdown_deadline: Duration,
}

impl RoutePublicationRuntimeConfig {
    pub fn validate(self) -> Result<Self, RoutePublicationRuntimeError> {
        if self.debounce != ROUTE_PUBLICATION_DEBOUNCE
            || self.interval != ROUTE_PUBLICATION_INTERVAL
            || self.refresh_horizon_ms != ROUTE_PUBLICATION_REFRESH_HORIZON_MS
            || self.shutdown_deadline != ROUTE_PUBLICATION_SHUTDOWN_DEADLINE
        {
            return Err(RoutePublicationRuntimeError::InvalidConfig);
        }
        Ok(self)
    }
}

impl Default for RoutePublicationRuntimeConfig {
    fn default() -> Self {
        Self {
            debounce: ROUTE_PUBLICATION_DEBOUNCE,
            interval: ROUTE_PUBLICATION_INTERVAL,
            refresh_horizon_ms: ROUTE_PUBLICATION_REFRESH_HORIZON_MS,
            shutdown_deadline: ROUTE_PUBLICATION_SHUTDOWN_DEADLINE,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoutePublicationTrigger {
    Startup,
    EndpointAddressChanged,
    Horizon,
    AuthorityWake,
    Retry,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RoutePublicationReport {
    pub route_generation: u64,
    pub resolver_accepted: bool,
    pub provider_hint_wake_accepted: bool,
    pub already_current: bool,
    pub attempts: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoutePublicationSnapshot {
    pub trigger: RoutePublicationTrigger,
    pub report: RoutePublicationReport,
    pub degraded: bool,
}

pub struct RoutePublicationRuntime {
    commands: mpsc::Sender<RuntimeCommand>,
    snapshots: watch::Receiver<Option<RoutePublicationSnapshot>>,
    startup:
        Option<oneshot::Receiver<Result<RoutePublicationReport, RoutePublicationRuntimeError>>>,
    join: Option<JoinHandle<()>>,
    shutdown_deadline: Duration,
}

impl RoutePublicationRuntime {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn spawn(
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        identity: LocalIdentity,
        device: Arc<DeviceKeyBundle>,
        mailbox: DefaultMailboxRoute,
        sessions: RoomLiveSessionHandle,
        startup_targets: RoutePublicationStartupTargets,
        config: RoutePublicationRuntimeConfig,
    ) -> Result<Self, RoutePublicationRuntimeError> {
        let config = config.validate()?;
        let (commands, command_rx) = mpsc::channel(COMMAND_CAPACITY);
        let (snapshot_tx, snapshots) = watch::channel(None);
        let (startup_reply, startup) = oneshot::channel();
        let join = scheduler::spawn_runtime(
            app,
            endpoint,
            identity,
            device,
            mailbox,
            sessions,
            startup_targets,
            config,
            command_rx,
            snapshot_tx,
            startup_reply,
        );
        Ok(Self {
            commands,
            snapshots,
            startup: Some(startup),
            join: Some(join),
            shutdown_deadline: config.shutdown_deadline,
        })
    }

    pub async fn wait_startup(
        &mut self,
    ) -> Result<RoutePublicationReport, RoutePublicationRuntimeError> {
        self.startup
            .take()
            .ok_or(RoutePublicationRuntimeError::StartupAlreadyObserved)?
            .await
            .map_err(|_| RoutePublicationRuntimeError::RuntimeClosed)?
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<Option<RoutePublicationSnapshot>> {
        self.snapshots.clone()
    }

    pub fn wake(&self) -> Result<bool, RoutePublicationRuntimeError> {
        match self.commands.try_send(RuntimeCommand::Wake) {
            Ok(()) => Ok(true),
            Err(mpsc::error::TrySendError::Full(_)) => Ok(false),
            Err(mpsc::error::TrySendError::Closed(_)) => {
                Err(RoutePublicationRuntimeError::RuntimeClosed)
            }
        }
    }

    pub async fn shutdown(mut self) -> Result<(), RoutePublicationRuntimeError> {
        let (reply, response) = oneshot::channel();
        let command = tokio::time::timeout(
            self.shutdown_deadline,
            self.commands.send(RuntimeCommand::Shutdown { reply }),
        )
        .await
        .map_err(|_| RoutePublicationRuntimeError::ShutdownTimeout)?;
        if command.is_ok() {
            tokio::time::timeout(self.shutdown_deadline, response)
                .await
                .map_err(|_| RoutePublicationRuntimeError::ShutdownTimeout)?
                .map_err(|_| RoutePublicationRuntimeError::RuntimeClosed)?;
        }
        if let Some(join) = self.join.take() {
            tokio::time::timeout(self.shutdown_deadline, join)
                .await
                .map_err(|_| RoutePublicationRuntimeError::ShutdownTimeout)?
                .map_err(|_| RoutePublicationRuntimeError::RuntimeJoin)?;
        }
        Ok(())
    }
}

impl Drop for RoutePublicationRuntime {
    fn drop(&mut self) {
        if let Some(join) = self.join.take() {
            join.abort();
        }
    }
}

pub(super) enum RuntimeCommand {
    Wake,
    Shutdown { reply: oneshot::Sender<()> },
}

#[derive(Clone)]
pub(super) struct PreparedPublication {
    pub prepared: PreparedLocalHubCard,
    pub route: DeviceRouteEnvelope,
    pub digest: DeviceRouteEnvelopeDigest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum CarrierKind {
    MailboxResolver,
    AcceptedContactManifestRefresh,
    AcceptedContactResolver,
    RoomProviderHint,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum TargetScope {
    Local(AccountId),
    Contact(AccountId),
    Room(RoomId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct StableTargetSelector {
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct LogicalWorkKey {
    pub inner_route_digest: DeviceRouteEnvelopeDigest,
    pub carrier_kind: CarrierKind,
    pub target_scope: TargetScope,
    pub stable_target_selector: StableTargetSelector,
}

#[derive(Debug, thiserror::Error)]
pub enum RoutePublicationRuntimeError {
    #[error("route publication runtime configuration is invalid")]
    InvalidConfig,
    #[error("route publication runtime is closed")]
    RuntimeClosed,
    #[error("route publication startup result was already observed")]
    StartupAlreadyObserved,
    #[error("route publication runtime task failed")]
    RuntimeJoin,
    #[error("route publication shutdown deadline elapsed")]
    ShutdownTimeout,
    #[error("route publication clock is unavailable")]
    ClockUnavailable,
    #[error("route publication clock exceeds supported range")]
    ClockOverflow,
    #[error("route publication blocking task failed")]
    BlockingTask,
    #[error("route publication work was superseded by a newer canonical route")]
    Superseded,
    #[error("route publication target derivation failed")]
    TargetDerivation,
    #[error("route publication target checkpoint synced relationship descriptor mismatch")]
    TargetCheckpointRebuildSyncedRelationshipDescriptorMismatch,
    #[error("route publication target checkpoint synced relationship governance mismatch")]
    TargetCheckpointRebuildSyncedRelationshipGovernanceMismatch,
    #[error("route publication target checkpoint synced relationship peer authority missing")]
    TargetCheckpointRebuildSyncedRelationshipPeerAuthorityMissing,
    #[error("route publication target checkpoint preparation failed")]
    TargetCheckpointRebuildPrepare,
    #[error("route publication target checkpoint publication candidate changed")]
    TargetCheckpointRebuildCandidateChanged,
    #[error("route publication target checkpoint publication candidate mismatch")]
    TargetCheckpointRebuildCandidateMismatch,
    #[error("route publication target checkpoint store failed")]
    TargetCheckpointRebuildStore,
    #[error("route publication target checkpoint authority failed")]
    TargetCheckpointRebuildAuthority,
    #[error("route publication target peer-card load failed")]
    TargetPeerCardLoad,
    #[error(transparent)]
    LocalHubCard(#[from] LocalHubCardError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    DeviceRoute(#[from] hub_store::DeviceRouteStoreError),
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error(transparent)]
    CompleteGovernance(#[from] hub_viewbase::CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] hub_viewbase::ManifestError),
    #[error(transparent)]
    ManifestRefresh(#[from] crate::ManifestRefreshNetworkError),
    #[error(transparent)]
    EndpointHints(#[from] hub_net::EndpointHintError),
    #[error("accepted-contact resolver reconciliation failed")]
    AcceptedContactResolver,
    #[error("route publication room-live wake failed")]
    RoomLive,
}

impl RoutePublicationRuntimeError {
    fn target_checkpoint_rebuild(error: &crate::RebuildAccountViewError) -> Self {
        match error {
            crate::RebuildAccountViewError::Prepare(error) => match error.as_ref() {
                crate::AccountViewPublicationError::SyncedRelationshipDescriptorMismatch => {
                    Self::TargetCheckpointRebuildSyncedRelationshipDescriptorMismatch
                }
                crate::AccountViewPublicationError::SyncedRelationshipGovernanceMismatch => {
                    Self::TargetCheckpointRebuildSyncedRelationshipGovernanceMismatch
                }
                crate::AccountViewPublicationError::SyncedRelationshipPeerAuthorityMissing => {
                    Self::TargetCheckpointRebuildSyncedRelationshipPeerAuthorityMissing
                }
                crate::AccountViewPublicationError::Store(_)
                | crate::AccountViewPublicationError::GovernanceStore(_)
                | crate::AccountViewPublicationError::Governance(_)
                | crate::AccountViewPublicationError::Manifest(_)
                | crate::AccountViewPublicationError::DocumentCatalog(_)
                | crate::AccountViewPublicationError::Source(_)
                | crate::AccountViewPublicationError::Account(_)
                | crate::AccountViewPublicationError::Document(_)
                | crate::AccountViewPublicationError::RelationshipDocument(_)
                | crate::AccountViewPublicationError::View(_)
                | crate::AccountViewPublicationError::Canonical(_)
                | crate::AccountViewPublicationError::Limit(_)
                | crate::AccountViewPublicationError::PeerGovernance(_)
                | crate::AccountViewPublicationError::RelationshipStoreShape(_)
                | crate::AccountViewPublicationError::RelationshipStoreBuild(_)
                | crate::AccountViewPublicationError::RelationshipPolicy(_)
                | crate::AccountViewPublicationError::Lane(_)
                | crate::AccountViewPublicationError::Direction(_)
                | crate::AccountViewPublicationError::Pair(_)
                | crate::AccountViewPublicationError::Private(_)
                | crate::AccountViewPublicationError::EvidenceMismatch => {
                    Self::TargetCheckpointRebuildPrepare
                }
            },
            crate::RebuildAccountViewError::Store(
                hub_store::AccountViewCheckpointStoreError::CandidateChanged,
            ) => Self::TargetCheckpointRebuildCandidateChanged,
            crate::RebuildAccountViewError::Store(
                hub_store::AccountViewCheckpointStoreError::CandidateMismatch,
            ) => Self::TargetCheckpointRebuildCandidateMismatch,
            crate::RebuildAccountViewError::Store(
                hub_store::AccountViewCheckpointStoreError::Store(_)
                | hub_store::AccountViewCheckpointStoreError::Governance(_)
                | hub_store::AccountViewCheckpointStoreError::Source(_)
                | hub_store::AccountViewCheckpointStoreError::Manifest(_)
                | hub_store::AccountViewCheckpointStoreError::Document(_)
                | hub_store::AccountViewCheckpointStoreError::Relationship(_)
                | hub_store::AccountViewCheckpointStoreError::PairingCatchUp(_)
                | hub_store::AccountViewCheckpointStoreError::InvalidCheckpoint
                | hub_store::AccountViewCheckpointStoreError::InvalidPublication
                | hub_store::AccountViewCheckpointStoreError::UsageMismatch
                | hub_store::AccountViewCheckpointStoreError::PeerGovernance,
            ) => Self::TargetCheckpointRebuildStore,
            crate::RebuildAccountViewError::Authority(_) => Self::TargetCheckpointRebuildAuthority,
        }
    }

    #[must_use]
    pub const fn as_code(&self) -> &'static str {
        match self {
            Self::InvalidConfig => "route_publication_invalid_config",
            Self::RuntimeClosed => "route_publication_runtime_closed",
            Self::StartupAlreadyObserved => "route_publication_startup_already_observed",
            Self::RuntimeJoin => "route_publication_runtime_join",
            Self::ShutdownTimeout => "route_publication_shutdown_timeout",
            Self::ClockUnavailable => "route_publication_clock_unavailable",
            Self::ClockOverflow => "route_publication_clock_overflow",
            Self::BlockingTask => "route_publication_blocking_task",
            Self::Superseded => "route_publication_superseded",
            Self::TargetDerivation => "route_publication_target_derivation",
            Self::TargetCheckpointRebuildSyncedRelationshipDescriptorMismatch => {
                "route_publication_target_checkpoint_synced_relationship_descriptor_mismatch"
            }
            Self::TargetCheckpointRebuildSyncedRelationshipGovernanceMismatch => {
                "route_publication_target_checkpoint_synced_relationship_governance_mismatch"
            }
            Self::TargetCheckpointRebuildSyncedRelationshipPeerAuthorityMissing => {
                "route_publication_target_checkpoint_synced_relationship_peer_authority_missing"
            }
            Self::TargetCheckpointRebuildPrepare => "route_publication_target_checkpoint_prepare",
            Self::TargetCheckpointRebuildCandidateChanged => {
                "route_publication_target_checkpoint_candidate_changed"
            }
            Self::TargetCheckpointRebuildCandidateMismatch => {
                "route_publication_target_checkpoint_candidate_mismatch"
            }
            Self::TargetCheckpointRebuildStore => "route_publication_target_checkpoint_store",
            Self::TargetCheckpointRebuildAuthority => {
                "route_publication_target_checkpoint_authority"
            }
            Self::TargetPeerCardLoad => "route_publication_target_peer_card_load",
            Self::LocalHubCard(_) => "route_publication_local_hub_card",
            Self::Canonical(_) => "route_publication_canonical",
            Self::DeviceRoute(_) => "route_publication_device_route",
            Self::ManifestAuthority(_) => "route_publication_manifest_authority",
            Self::CompleteGovernance(_) => "route_publication_complete_governance",
            Self::Manifest(_) => "route_publication_manifest",
            Self::ManifestRefresh(_) => "route_publication_manifest_refresh",
            Self::EndpointHints(_) => "route_publication_endpoint_hints",
            Self::AcceptedContactResolver => "route_publication_accepted_contact_resolver",
            Self::RoomLive => "route_publication_room_live",
        }
    }
}
