//! This device's live route is refreshed locally while current account authority
//! is published through its configured mailbox sources.
//! Contacts look a device up on demand, through iroh discovery when a
//! delivery dials it, or from the sessions they already hold; nothing pushes
//! the route to every device of every contact, and no timer rebuilds the
//! account view.

use std::{sync::Arc, time::Duration};

use hub_core::{ids::DeviceRouteEnvelopeDigest, manifest::DeviceRouteEnvelope};
use hub_crypto::DeviceKeyBundle;
use hub_net::IrohEndpoint;
use hub_store::LocalIdentity;
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};

use crate::{HubApp, LocalHubCardError, PreparedLocalHubCard};

mod scheduler;
#[cfg(test)]
mod tests;

pub const ROUTE_PUBLICATION_DEBOUNCE: Duration = Duration::from_secs(1);
/// The route is signed again this long before it expires, at that one deadline.
pub const ROUTE_PUBLICATION_REFRESH_HORIZON_MS: u64 = 360_000;
pub const ROUTE_PUBLICATION_SHUTDOWN_DEADLINE: Duration = Duration::from_secs(3);
pub const MAX_ROUTE_PUBLICATION_ATTEMPTS: u8 = 9;

const COMMAND_CAPACITY: usize = 1;

/// Test seam: an account's next publication preparation fails before it reads the local card,
/// so a startup can be exercised without a broken store.
#[cfg(test)]
pub(crate) mod test_hooks {
    use std::{
        collections::BTreeSet,
        sync::{Mutex, MutexGuard, OnceLock},
    };

    use hub_core::ids::AccountId;

    static FAIL_NEXT_PREPARE: OnceLock<Mutex<BTreeSet<AccountId>>> = OnceLock::new();

    fn failures() -> MutexGuard<'static, BTreeSet<AccountId>> {
        FAIL_NEXT_PREPARE
            .get_or_init(|| Mutex::new(BTreeSet::new()))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[cfg(windows)]
    pub(crate) fn fail_next(account_id: AccountId) {
        failures().insert(account_id);
    }

    /// Whether this account's next preparation was asked to fail; taken once.
    pub(crate) fn take_failure(account_id: AccountId) -> bool {
        failures().remove(&account_id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoutePublicationTrigger {
    Startup,
    EndpointAddressChanged,
    Horizon,
    /// A sibling named account authority this device does not hold: re-read the account
    /// authority record and publish even when this device's own source is unchanged.
    AuthorityWake,
    /// The account network reconciled its routes and asks publication to publish only if its
    /// source changed.
    RouteReconcile,
    Retry,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RoutePublicationReport {
    pub route_generation: u64,
    pub authority_published: bool,
    /// A newer account authority from a sibling was merged, so the account state changed even
    /// when this device's own publication source did not.
    pub authority_changed: bool,
    /// This finite turn advanced exact pages or grant replay, with work still pending.
    pub progressed: bool,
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
    pub(crate) fn spawn(
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        identity: LocalIdentity,
        device: Arc<DeviceKeyBundle>,
    ) -> Result<Self, RoutePublicationRuntimeError> {
        let (commands, command_rx) = mpsc::channel(COMMAND_CAPACITY);
        let (snapshot_tx, snapshots) = watch::channel(None);
        let (startup_reply, startup) = oneshot::channel();
        // Subscribed before the task starts, so a wake sent right after `spawn` (a restored
        // device asking for its account authority to be re-read) is never lost.
        let authority_wakes = app.subscribe_authority_refresh_wakes();
        let join = scheduler::spawn_runtime(
            app,
            endpoint,
            identity,
            device,
            command_rx,
            authority_wakes,
            snapshot_tx,
            startup_reply,
        );
        Ok(Self {
            commands,
            snapshots,
            startup: Some(startup),
            join: Some(join),
            shutdown_deadline: ROUTE_PUBLICATION_SHUTDOWN_DEADLINE,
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

    /// A local restore just installed this device: re-read the account authority record now,
    /// even when this device's own source is unchanged. Unlike the spaced sibling watch, this
    /// is a one-shot local event and must not be held by an earlier sibling wake.
    pub(crate) fn reread_authority(&self) -> Result<bool, RoutePublicationRuntimeError> {
        match self.commands.try_send(RuntimeCommand::RereadAuthority) {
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
    RereadAuthority,
    Shutdown { reply: oneshot::Sender<()> },
}

pub(super) type PublicationSource = (DeviceRouteEnvelopeDigest, u64, u64);

#[derive(Clone)]
pub(super) struct PreparedPublication {
    pub prepared: PreparedLocalHubCard,
    pub route: DeviceRouteEnvelope,
    pub source: PublicationSource,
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
    #[error(transparent)]
    LocalHubCard(#[from] LocalHubCardError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    DeviceRoute(#[from] hub_store::DeviceRouteStoreError),
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error(transparent)]
    Manifest(#[from] hub_viewbase::ManifestError),
}

impl RoutePublicationRuntimeError {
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
            Self::LocalHubCard(_) => "route_publication_local_hub_card",
            Self::Canonical(_) => "route_publication_canonical",
            Self::DeviceRoute(_) => "route_publication_device_route",
            Self::ManifestAuthority(_) => "route_publication_manifest_authority",
            Self::Manifest(_) => "route_publication_manifest",
        }
    }
}
