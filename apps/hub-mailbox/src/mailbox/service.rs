//! Current service boundary; sessions carry exporter-bound actors and work leases end before transport.

mod describe;
mod maintenance;
mod metadata;
mod storage;

use super::{
    ServiceConfig, ServiceStartError,
    preparation::{Prepared, WorkPools},
    protocol::{self, Operation},
    scheduler::{Input, Scheduler, Source, SubmitError},
    work::WorkPolicy,
};
use hub_core::mailbox::{
    error::ErrorCode,
    ids::StoreId,
    replies::{PushState, PushWakeReply},
    requests::AuthRole,
    service::{Descriptor, StoreIntroduction},
};
use hub_mailbox_store::{Actor, MaintenanceCursor, RequestContext, Store};
use hub_net::protocols::mailbox::{
    MailboxService, ServiceError, ServiceRequest, ServiceResponse, SessionBinding,
};
use std::{
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

#[cfg(test)]
use hub_core::mailbox::ops::FrameKind;
#[cfg(test)]
use hub_mailbox_store::StoreError;

#[cfg(test)]
type TestHook = Arc<dyn Fn(FrameKind) + Send + Sync>;

pub(super) struct Shared {
    store: Mutex<Option<Arc<Store>>>,
    pub(super) store_id: StoreId,
    failed: tokio::sync::watch::Sender<bool>,
    pub(super) config: ServiceConfig,
    pub(super) work: WorkPolicy,
    description: Mutex<(Descriptor, StoreIntroduction)>,
    pub(super) pools: Arc<WorkPools>,
    pub(super) limits: super::policy::Limits,
    pub(super) signals: super::signals::SenderSignals,
    pub(super) stats: Arc<super::stats::MailboxStats>,
    frozen: AtomicBool,
    maintenance: Mutex<MaintenanceCursor>,
    #[cfg(test)]
    pub(super) execution_hook: Mutex<Option<TestHook>>,
    #[cfg(test)]
    pub(super) preparation_hook: Mutex<Option<TestHook>>,
}

/// Mailbox service; construction starts bounded workers but binds no listener.
pub struct Service {
    pub(super) shared: Arc<Shared>,
    scheduler: Scheduler,
}
impl fmt::Debug for Service {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MailboxService")
            .field("store_id", &self.store_id())
            .finish_non_exhaustive()
    }
}

/// Local current service diagnostics; values carry no message/account information.
pub struct ServiceStatistics {
    /// Actual clock state at this observation.
    pub clock: hub_mailbox_store::ClockHealth,
    /// Committed charges and encrypted body count.
    pub store: hub_mailbox_store::Statistics,
}

/// Connection-owned reader authority; neither a caller account ID nor cached membership grants access.
pub struct Session {
    binding: SessionBinding,
    actor: Mutex<Option<Actor>>,
    authenticating: AtomicBool,
}
struct AuthenticationGuard<'a>(&'a AtomicBool);
impl Drop for AuthenticationGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Service {
    /// Verifies configured identity pins and creates a bounded worker on the current Tokio runtime.
    pub fn new(store: Arc<Store>, config: ServiceConfig) -> Result<Arc<Self>, ServiceStartError> {
        if config.service_key.public_key() != store.config().service_key
            || config.endpoint_key.public_key() != store.config().endpoint_key
        {
            return Err(ServiceStartError::Identity);
        }
        let sample = (config.clock)().ok_or(ServiceStartError::Clock)?;
        let now = store.time_for_reply(sample)?.unwrap_or(sample.wall_ms);
        let description = describe::describe_pair(&store, &config, now)?;
        // Tests hold one job of a class and expect room beside it, whatever machine runs them.
        let mut limits = if cfg!(test) {
            super::policy::Limits::default()
        } else {
            super::policy::Limits::host()
        };
        if !config.is_public() {
            // A private mailbox admits only its allowlisted owners.
            limits.source_per_minute = 0;
        }
        let stats = Arc::new(super::stats::MailboxStats::new(
            config.stats_geoip.clone(),
            config.stats_enabled,
        ));
        stats.start_worker();
        let shared = Arc::new(Shared {
            store_id: store.config().store_id,
            store: Mutex::new(Some(store)),
            failed: tokio::sync::watch::channel(false).0,
            config,
            work: WorkPolicy::default(),
            description: Mutex::new(description),
            pools: Arc::new(WorkPools::new(limits)),
            limits,
            signals: Default::default(),
            stats,
            frozen: AtomicBool::new(false),
            maintenance: Mutex::new(MaintenanceCursor::default()),
            #[cfg(test)]
            execution_hook: Mutex::new(None),
            #[cfg(test)]
            preparation_hook: Mutex::new(None),
        });
        shared.sample()?;
        Ok(Arc::new(Self {
            scheduler: Scheduler::new(Arc::clone(&shared))?,
            shared,
        }))
    }
    /// Stable catalog identity of this service.
    pub fn store_id(&self) -> StoreId {
        self.shared.store_id
    }
    /// Configured public service pin for operator catalog publication; never a private key.
    pub fn service_key(&self) -> hub_core::wire::Ed25519PublicKey {
        self.shared.config.service_key.public_key()
    }
    /// Run-owned-store copy identities for the swarm probes.
    #[cfg(feature = "swarm-hooks")]
    pub fn swarm_copies(&self) -> hub_mailbox_store::Result<Vec<hub_mailbox_store::SwarmCopy>> {
        self.shared.store()?.swarm_copies()
    }

    /// Samples current clock health and bounded persistent counters for local admin tooling.
    pub fn statistics(&self) -> hub_mailbox_store::Result<ServiceStatistics> {
        let sample = (self.shared.config.clock)().ok_or(hub_mailbox_store::StoreError::Clock)?;
        let store = self.shared.store()?;
        Ok(ServiceStatistics {
            clock: store.clock_health(sample)?,
            store: store.statistics()?,
        })
    }
    /// Builds the loopback stats body; identifiers never enter the result.
    pub fn stats_snapshot(&self) -> hub_ops_stats::StatsSnapshot {
        let store = self.statistics().ok().map(|statistics| statistics.store);
        super::stats::snapshot(self, store)
    }
    /// Stops queue admission and waits for admitted blocking work to finish.
    pub async fn shutdown(&self) -> Result<(), ServiceError> {
        self.scheduler
            .shutdown()
            .await
            .map_err(|_| ServiceError::Shutdown)
    }
}

impl MailboxService for Service {
    type Session = Session;
    fn session(&self, binding: SessionBinding) -> Session {
        Session {
            binding,
            actor: Mutex::new(None),
            authenticating: AtomicBool::new(false),
        }
    }
    fn response_account(&self, session: &Session) -> Option<[u8; 32]> {
        session
            .actor
            .lock()
            .ok()
            .and_then(|actor| actor.as_ref().map(|actor| *actor.allocation().as_bytes()))
    }
    fn is_established(&self, account: [u8; 32]) -> bool {
        self.shared
            .established(hub_core::mailbox::ids::AllocationId::from_bytes(account))
            .unwrap_or(false)
    }
    async fn handle(
        &self,
        session: &Session,
        request: ServiceRequest,
    ) -> Result<ServiceResponse, ServiceError> {
        let (frame, bytes, resources) = request.into_parts();
        let (receive, response_context) = resources.into_parts();
        if frame.kind.code() & 0x80 != 0 {
            drop(frame);
            drop(receive);
            return Err(ServiceError::InvalidResponse);
        }
        let kind = frame.kind;
        let id = frame.request_id;
        let failure_context = response_context.clone();
        let fail = move |code| {
            let frame =
                protocol::error_reply(kind, id, code).map_err(|_| ServiceError::InvalidResponse)?;
            failure_context.clone().prepare(vec![frame])
        };
        if session.binding.store_endpoint()
            != self.shared.config.endpoint_key.public_key().as_bytes()
        {
            self.shared.stats.request_error("binding");
            drop(frame);
            drop(receive);
            return fail(ErrorCode::AUTH_FAILED);
        }
        let decoded = protocol::decode(&frame);
        drop(frame);
        let operation = match decoded {
            Ok(value) => value,
            Err(error) => {
                self.shared.stats.request_error("decode");
                return fail(error.code());
            }
        };
        if !self.shared.config.push_enabled
            && matches!(
                operation,
                Operation::Push(_) | Operation::Wake(_) | Operation::SpaceWake(_)
            )
        {
            drop(operation);
            drop(receive);
            return protocol::reply(
                kind,
                id,
                &PushWakeReply {
                    state: PushState::UNSUPPORTED,
                    ext: Default::default(),
                },
            )
            .map_err(|_| ServiceError::InvalidResponse)
            .and_then(|frame| response_context.prepare(vec![frame]));
        }
        let actor = session
            .actor
            .lock()
            .map_err(|_| ServiceError::Shutdown)?
            .clone();
        let _auth = if let Operation::Auth(request) = &operation {
            if actor.as_ref().is_some_and(|actor| {
                actor.allocation() != request.allocation
                    || actor.slot()
                        != if request.role == AuthRole::SLOT {
                            Some(request.slot)
                        } else {
                            None
                        }
            }) {
                return fail(ErrorCode::AUTH_FAILED);
            }
            if session
                .authenticating
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return fail(ErrorCode::RETRY_LATER);
            }
            Some(AuthenticationGuard(&session.authenticating))
        } else {
            None
        };
        let context = RequestContext {
            exporter: *session.binding.exporter(),
            request_id: id,
            remote_endpoint: *session.binding.remote_endpoint(),
        };
        let source = Source::host(session.binding.source_ip());
        let observation = self.shared.stats.observe_request(&operation);
        match self
            .scheduler
            .submit(
                Input {
                    operation,
                    observation,
                    context,
                    actor,
                    kind,
                    bytes,
                    prepared: Prepared::None,
                    response_context,
                    receive,
                },
                source,
            )
            .await
        {
            Ok(outcome) => {
                if let Some(actor) = outcome.actor {
                    *session.actor.lock().map_err(|_| ServiceError::Shutdown)? = Some(actor);
                }
                Ok(outcome.response)
            }
            Err(SubmitError::Store(error)) => fail(error.code()),
            Err(SubmitError::Response(error)) => Err(error),
        }
    }
}

impl Shared {
    #[cfg(test)]
    pub(super) fn test_preparation(&self, kind: FrameKind) -> Result<(), StoreError> {
        let hook = self
            .preparation_hook
            .lock()
            .map_err(|_| StoreError::Poisoned)?
            .clone();
        if let Some(hook) = hook {
            hook(kind);
        }
        Ok(())
    }
    #[cfg(test)]
    pub(super) fn test_execution(&self, kind: FrameKind) -> Result<(), StoreError> {
        let hook = self
            .execution_hook
            .lock()
            .map_err(|_| StoreError::Poisoned)?
            .clone();
        if let Some(hook) = hook {
            hook(kind);
        }
        Ok(())
    }
}

#[cfg(feature = "swarm-hooks")]
impl Service {
    /// Arms one physical write failure on this service's owned message database.
    pub fn swarm_fail_next_write(&self) -> std::io::Result<Arc<std::sync::atomic::AtomicU64>> {
        self.shared
            .store()
            .map_err(std::io::Error::other)?
            .swarm_fail_next_write()
    }
}
