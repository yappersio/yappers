use std::{
    collections::BTreeMap,
    sync::{
        Arc, PoisonError,
        atomic::{AtomicU16, Ordering},
    },
    time::Duration,
};

use hub_core::ids::{AccountId, CiphertextBlobHash, ContentId, IrohEndpointId};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{
    CiphertextBlobLease, FilesystemBlobStore, ScopedAttachmentPermitAuthority, ScopedAttachmentPin,
    translate_space_blob_get,
};
use hub_store::{
    ContentLeaseKind, ContentLeaseToken, ContentPinReason, ContentPinRecord,
    LocalDiagnosticDirection, LocalDiagnosticObservation, LocalDiagnosticOutcome,
    LocalDiagnosticProtocol, LocalDiagnosticProviderDetail, MAX_CONTENT_LEASE_TTL_MS,
    MAX_PHYSICAL_BLOB_LEASE_TTL_MS, MAX_PHYSICAL_BLOB_OWNERS, PhysicalBlobKey,
    PhysicalBlobLeaseInput, PhysicalBlobLeaseKind, PhysicalBlobLeaseScope, PhysicalBlobLeaseToken,
    PhysicalBlobOwnerKind, PhysicalBlobServeClass, StorageUnshareTarget,
};
use iroh_blobs::provider::events::{
    AbortReason, ConnectMode, EventMask, EventSender, ObserveMode, ProviderMessage, RequestMode,
    RequestUpdate, ThrottleMode,
};
use tokio::{
    sync::{Mutex, OwnedSemaphorePermit, Semaphore, watch},
    task::{JoinHandle, JoinSet},
    time::{Instant, MissedTickBehavior},
};
use tokio_util::sync::CancellationToken;

use crate::{
    ContentResourceDecision, ContentResourceSignals, HubApp,
    content_resource_policy::evaluate_content_resource_runtime,
};

use crate::dm_attachment_audience::{DmServeContext, DmTransferAuthority};

mod pacing;
use pacing::BandwidthPacer;

const EVENT_CAPACITY: usize = 64;
/// Throttle answers in flight. A transfer waits on its one throttle before it
/// sends on, and the blob protocol runs at most 32 transfers at once, so this
/// bound is not reached in practice.
const MAX_PENDING_THROTTLES: usize = EVENT_CAPACITY;
/// GET admissions in flight. The blob protocol keeps at most 16 requests
/// waiting for admission at once; the rest of this bound covers admissions
/// still finishing after their deadline.
const MAX_CONCURRENT_ADMISSIONS: usize = 32;
/// GET admissions in flight from one endpoint, so one peer's slow GETs leave
/// slots for the others.
const MAX_ENDPOINT_ADMISSIONS: u8 = 8;
/// How long one GET's admission may take before its request is refused as
/// rate limited, which the requester retries: under the 3 s the blob protocol
/// keeps a request open before it is admitted.
const ADMISSION_DEADLINE: Duration = Duration::from_millis(2_500);
const LEASE_HEARTBEAT_MS: u64 = 60_000;
/// How long a scoped attachment transfer may keep sending between two checks
/// that the authority it was admitted under still stands. The throttle hook
/// fires once per chunk group, far too often for a check that reads the
/// store, so it re-decides the permit at most this often per transfer.
const SCOPED_REVALIDATE_INTERVAL: Duration = Duration::from_secs(5);
/// Admitted transfers one requesting endpoint holds at once.
const MAX_ENDPOINT_TRANSFERS: u8 = 8;
/// Admitted transfers one requesting account holds at once, all its devices
/// together.
const MAX_ACCOUNT_TRANSFERS: u8 = 12;
/// [`MAX_ACCOUNT_TRANSFERS`] once [`TRANSFER_PRESSURE`] transfers are running.
const MAX_ACCOUNT_TRANSFERS_UNDER_PRESSURE: u8 = 4;
/// Running transfers, every account together, from which an account may add
/// only up to [`MAX_ACCOUNT_TRANSFERS_UNDER_PRESSURE`].
const TRANSFER_PRESSURE: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ServeClass {
    Direct,
    Policy,
}

/// One admitted request as the provider loop tracks it until it ends: what
/// the throttle hook needs to know to keep or abort its send.
#[derive(Clone)]
struct ActiveRequest {
    class: ServeClass,
    scoped: Option<Arc<ScopedTransferAuthority>>,
    dm: Option<Arc<DmTransferAuthority>>,
    lifetime: Arc<CancellationToken>,
    /// A throttle work item's already-written group, charged before dispatch.
    chunk_charge: Option<pacing::Reservation>,
}

type RequestKey = (u64, u64);
type ActiveRequests = Arc<Mutex<BTreeMap<RequestKey, ActiveRequest>>>;

/// The authority one admitted scoped attachment transfer runs under: the
/// permit its GET consumed, kept for as long as the transfer lasts (ADR 0055
/// decision 21). A permit is judged at admission alone, but a transfer
/// can outlive a ban or a channel-access revoke, so the grant conditions are
/// re-decided
/// ([`crate::scoped_room::ScopedRoomUseCases::revalidate_scoped_attachment_permit`])
/// while it sends: on every lease heartbeat, and from the throttle hook, whose
/// error is what aborts an iroh-blobs send.
struct ScopedTransferAuthority {
    permit: ScopedAttachmentPermitAuthority,
    /// When the permit was last found still valid; admission counts.
    confirmed_at: std::sync::Mutex<Instant>,
}

impl ScopedTransferAuthority {
    fn new(permit: ScopedAttachmentPermitAuthority) -> Self {
        Self {
            permit,
            confirmed_at: std::sync::Mutex::new(Instant::now()),
        }
    }

    /// Whether the permit's grant conditions still hold, decided afresh. Fails
    /// closed: a store fault reads as lost authority.
    fn revalidate(&self, app: &Arc<HubApp>) -> bool {
        let own_request = app
            .store()
            .local_identity()
            .ok()
            .flatten()
            .is_some_and(|identity| identity.account_id() == self.permit.requester_account_id);
        if !own_request
            && app
                .store()
                .storage_unshare()
                .blocks(
                    self.permit.content_id,
                    Some(StorageUnshareTarget::Space(self.permit.room_id)),
                )
                .unwrap_or(true)
        {
            return false;
        }
        let valid = app
            .scoped_rooms()
            .revalidate_scoped_attachment_permit(&self.permit)
            .unwrap_or(false);
        if valid {
            *self
                .confirmed_at
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Instant::now();
        }
        valid
    }

    /// Whether the permit was confirmed [`SCOPED_REVALIDATE_INTERVAL`] ago or
    /// longer: a clock read, no store access.
    fn due(&self) -> bool {
        self.confirmed_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .elapsed()
            >= SCOPED_REVALIDATE_INTERVAL
    }

    /// [`Self::revalidate`], unless it is not [`Self::due`].
    fn revalidate_if_due(&self, app: &Arc<HubApp>) -> bool {
        !self.due() || self.revalidate(app)
    }
}

impl ActiveRequest {
    /// Whether a check of the authority this request runs under is due. Not
    /// due, its throttle is answered without touching the store.
    fn check_due(&self) -> bool {
        self.scoped.as_ref().is_some_and(|scoped| scoped.due())
            || self.dm.as_ref().is_some_and(|dm| dm.due())
    }
}

/// The transfers a provider runs, by requesting endpoint and account, so one
/// member's streams leave room for everyone else's. A slot is taken before a
/// Space GET's permit is spent (the endpoint and global caps), bound to the
/// account once it is known, and held by the [`ServeAdmission`] until the
/// transfer ends.
#[derive(Default)]
struct TransferBook {
    counts: std::sync::Mutex<TransferCounts>,
    /// Throttles that went to a check task (store work) instead of being
    /// answered in the provider loop.
    #[cfg(test)]
    throttle_checks: std::sync::atomic::AtomicUsize,
}

#[derive(Default)]
struct TransferCounts {
    total: usize,
    endpoints: BTreeMap<IrohEndpointId, u8>,
    accounts: BTreeMap<AccountId, u8>,
}

type Transfers = Arc<TransferBook>;

impl TransferBook {
    fn counts(&self) -> std::sync::MutexGuard<'_, TransferCounts> {
        self.counts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A slot for one more transfer to `endpoint`, refused `RateLimited`
    /// when every slot or the endpoint's share is taken.
    fn reserve(self: &Arc<Self>, endpoint: IrohEndpointId) -> Result<TransferSlot, AbortReason> {
        let mut counts = self.counts();
        let held = counts.endpoints.get(&endpoint).copied().unwrap_or(0);
        if counts.total >= hub_net::MAX_CONCURRENT_BLOB_STREAMS {
            return Err(over_limit("running transfers"));
        }
        if held >= MAX_ENDPOINT_TRANSFERS {
            return Err(over_limit("the endpoint's transfers"));
        }
        counts.total += 1;
        counts.endpoints.insert(endpoint, held + 1);
        Ok(TransferSlot {
            book: Arc::clone(self),
            endpoint,
            account: None,
        })
    }
}

/// One admitted transfer's place in the [`TransferBook`], given back on drop.
struct TransferSlot {
    book: Transfers,
    endpoint: IrohEndpointId,
    account: Option<AccountId>,
}

impl TransferSlot {
    /// Counts this transfer against `account`, refused `RateLimited` when the
    /// account holds its share: [`MAX_ACCOUNT_TRANSFERS`], or
    /// [`MAX_ACCOUNT_TRANSFERS_UNDER_PRESSURE`] while [`TRANSFER_PRESSURE`]
    /// other transfers run.
    fn bind_account(&mut self, account: AccountId) -> Result<(), AbortReason> {
        debug_assert!(self.account.is_none(), "a transfer slot binds one account");
        let mut counts = self.book.counts();
        let others = counts.total.saturating_sub(1);
        let cap = if others >= TRANSFER_PRESSURE {
            MAX_ACCOUNT_TRANSFERS_UNDER_PRESSURE
        } else {
            MAX_ACCOUNT_TRANSFERS
        };
        let held = counts.accounts.get(&account).copied().unwrap_or(0);
        if held >= cap {
            return Err(over_limit("the account's transfers"));
        }
        counts.accounts.insert(account, held + 1);
        drop(counts);
        self.account = Some(account);
        Ok(())
    }
}

impl Drop for TransferSlot {
    fn drop(&mut self) {
        fn give_back<K: Ord>(counts: &mut BTreeMap<K, u8>, key: &K) {
            if let Some(count) = counts.get_mut(key) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    counts.remove(key);
                }
            }
        }
        let mut counts = self.book.counts();
        counts.total = counts.total.saturating_sub(1);
        give_back(&mut counts.endpoints, &self.endpoint);
        if let Some(account) = self.account {
            give_back(&mut counts.accounts, &account);
        }
    }
}

pub struct ContentServePolicyRuntime {
    events: EventSender,
    cancel: CancellationToken,
    join: JoinHandle<()>,
}

impl ContentServePolicyRuntime {
    #[must_use]
    pub fn spawn(
        app: Arc<HubApp>,
        account_id: AccountId,
        device: Arc<hub_crypto::DeviceKeyBundle>,
        provider_endpoint: IrohEndpointId,
        blobs: FilesystemBlobStore,
        signals: watch::Receiver<ContentResourceSignals>,
    ) -> Self {
        Self::spawn_with_seeder(
            app,
            account_id,
            device,
            provider_endpoint,
            blobs,
            signals,
            None,
        )
    }

    /// [`Self::spawn`] for a seeder (multi-account Seeder): copies of other people's files are
    /// also paced by the upload every seeder shares, and refused while the seeders pause. Own
    /// uploads and DM files are served as always.
    #[must_use]
    pub(crate) fn spawn_with_seeder(
        app: Arc<HubApp>,
        account_id: AccountId,
        device: Arc<hub_crypto::DeviceKeyBundle>,
        provider_endpoint: IrohEndpointId,
        blobs: FilesystemBlobStore,
        signals: watch::Receiver<ContentResourceSignals>,
        seeder: Option<Arc<crate::SeederBudget>>,
    ) -> Self {
        let mask = EventMask {
            connected: ConnectMode::Intercept,
            get: RequestMode::InterceptLog,
            get_many: RequestMode::Disabled,
            observe: ObserveMode::Intercept,
            throttle: ThrottleMode::Intercept,
            ..EventMask::DEFAULT
        };
        let (events, messages) = EventSender::channel(EVENT_CAPACITY, mask);
        let cancel = CancellationToken::new();
        let dm_context =
            DmServeContext::install(Arc::clone(&app), account_id, device, provider_endpoint);
        let join = tokio::spawn(run(
            app,
            account_id,
            dm_context,
            blobs,
            signals,
            messages,
            cancel.child_token(),
            Transfers::default(),
            seeder,
        ));
        Self {
            events,
            cancel,
            join,
        }
    }

    #[must_use]
    pub fn events(&self) -> EventSender {
        self.events.clone()
    }

    pub async fn shutdown(self) {
        self.cancel.cancel();
        let _ = self.join.await;
    }
}

/// What every request task of one provider runtime shares.
struct ServeShared {
    app: Arc<HubApp>,
    account_id: AccountId,
    dm_context: Arc<DmServeContext>,
    blobs: FilesystemBlobStore,
    signals: watch::Receiver<ContentResourceSignals>,
    active_policy_serves: Arc<AtomicU16>,
    active_requests: ActiveRequests,
    /// [`MAX_CONCURRENT_ADMISSIONS`] slots, one per admission in flight.
    admissions: Arc<Semaphore>,
    /// Admissions in flight per requesting endpoint, at most [`MAX_ENDPOINT_ADMISSIONS`].
    endpoint_admissions: EndpointAdmissions,
    /// The transfers admitted and running.
    transfers: Transfers,
}

type EndpointAdmissions = Arc<std::sync::Mutex<BTreeMap<Option<IrohEndpointId>, u8>>>;

/// One admission's slots: a global one and its endpoint's, both freed on drop.
struct AdmissionSlot {
    _global: OwnedSemaphorePermit,
    endpoint: Option<IrohEndpointId>,
    counts: EndpointAdmissions,
}

impl AdmissionSlot {
    fn acquire(
        admissions: &Arc<Semaphore>,
        endpoints: &EndpointAdmissions,
        endpoint: Option<IrohEndpointId>,
    ) -> Option<Self> {
        let global = Arc::clone(admissions).try_acquire_owned().ok()?;
        let mut counts = endpoints
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let count = counts.entry(endpoint).or_insert(0);
        if *count >= MAX_ENDPOINT_ADMISSIONS {
            return None;
        }
        *count += 1;
        Some(Self {
            _global: global,
            endpoint,
            counts: Arc::clone(endpoints),
        })
    }
}

impl Drop for AdmissionSlot {
    fn drop(&mut self) {
        let mut counts = self
            .counts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(count) = counts.get_mut(&self.endpoint) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                counts.remove(&self.endpoint);
            }
        }
    }
}

/// The provider's event loop. It never waits on the store, the blob barrier
/// or a peer: every running transfer needs it to answer its next throttle, so
/// a wait here stalls every serve at once -- and a serve's lease is what a
/// blob write waits on, so such a wait can close a cycle that only a dropped
/// fetch breaks. A GET's admission and the holding of its transfer run on a
/// task per request, throttles on bounded tasks of their own.
// The transfer book is handed in so tests can watch the running transfers.
#[allow(clippy::too_many_arguments)]
async fn run(
    app: Arc<HubApp>,
    account_id: AccountId,
    dm_context: Arc<DmServeContext>,
    blobs: FilesystemBlobStore,
    signals: watch::Receiver<ContentResourceSignals>,
    mut messages: tokio::sync::mpsc::Receiver<ProviderMessage>,
    cancel: CancellationToken,
    transfers: Transfers,
    seeder: Option<Arc<crate::SeederBudget>>,
) {
    // Loads the outbox's pending DMs into the audience beside the loop: only a DM file's
    // admission waits for it, within that admission's own deadline.
    let cold = Arc::clone(&dm_context);
    drop(tokio::task::spawn_blocking(move || cold.hydrate()));
    // Indexes the files of DMs archived before the audience index existed. Detached: a fetch
    // never waits on the walk, only on the step it needs, and the walk ends when it is done or
    // this context is replaced.
    let backfill = Arc::clone(&dm_context);
    drop(tokio::task::spawn_blocking(move || backfill.backfill()));
    let shared = Arc::new(ServeShared {
        app,
        account_id,
        dm_context,
        blobs,
        signals,
        active_policy_serves: Arc::new(AtomicU16::new(0)),
        active_requests: ActiveRequests::default(),
        admissions: Arc::new(Semaphore::new(MAX_CONCURRENT_ADMISSIONS)),
        endpoint_admissions: EndpointAdmissions::default(),
        transfers,
    });
    let mut connections = BTreeMap::new();
    let bandwidth_cursor = Arc::new(BandwidthPacer::new());
    let mut holders = JoinSet::new();
    let mut pacing = JoinSet::new();
    let mut checks = JoinSet::new();
    loop {
        reap_completed_tasks(&mut holders);
        reap_completed_tasks(&mut pacing);
        reap_completed_tasks(&mut checks);
        tokio::select! {
            () = cancel.cancelled() => break,
            _ = holders.join_next(), if !holders.is_empty() => {},
            _ = pacing.join_next(), if !pacing.is_empty() => {},
            _ = checks.join_next(), if !checks.is_empty() => {},
            message = messages.recv() => {
                let Some(message) = message else { break };
                match message {
                    ProviderMessage::ClientConnected(message) => {
                        connections.insert(message.connection_id, message.endpoint_id);
                        let _ = message.tx.send(Ok(())).await;
                    }
                    ProviderMessage::ConnectionClosed(message) => {
                        connections.remove(&message.connection_id);
                    }
                    ProviderMessage::GetRequestReceived(message) => {
                        let endpoint_id = connections
                            .get(&message.inner.connection_id)
                            .copied()
                            .flatten();
                        let requester = endpoint_id
                            .map(|endpoint_id| IrohEndpointId::from_bytes(*endpoint_id.as_bytes()));
                        let Some(slot) = AdmissionSlot::acquire(
                            &shared.admissions,
                            &shared.endpoint_admissions,
                            requester,
                        ) else {
                            tracing::warn!("content provider refused a blob GET: every admission slot, or its endpoint's share, is busy");
                            let _ = message.tx.send(Err(over_limit("admission slots"))).await;
                            continue;
                        };
                        let shared = Arc::clone(&shared);
                        let holder_cancel = cancel.child_token();
                        holders.spawn(async move {
                            let request_key = (message.inner.connection_id, message.inner.request_id);
                            let hash = CiphertextBlobHash::from_bytes(*message.inner.request.hash.as_bytes());
                            let endpoint_id_prefix = endpoint_id
                                .map(|endpoint_id| prefix(endpoint_id.as_bytes()));
                            let admission = admit_within_deadline(
                                &shared,
                                requester,
                                message.inner.request.clone(),
                                slot,
                                &holder_cancel,
                            )
                            .await;
                            let admission = match admission {
                                Ok(admission) => admission,
                                Err(reason) => {
                                    tracing::warn!(hash = ?hash, endpoint = ?endpoint_id_prefix, ?reason,
                                        "content provider refused a blob GET");
                                    record_provider_activity(
                                        &shared.app,
                                        shared.account_id,
                                        None,
                                        hash,
                                        endpoint_id_prefix,
                                        None,
                                        match reason {
                                            AbortReason::Permission => LocalDiagnosticOutcome::Rejected,
                                            AbortReason::RateLimited => LocalDiagnosticOutcome::RateLimited,
                                        },
                                        0,
                                    );
                                    let _ = message.tx.send(Err(reason)).await;
                                    return;
                                }
                            };
                            let active_request = admission.active_request();
                            let request_lifetime = Arc::clone(&active_request.lifetime);
                            if let Some(previous) = shared
                                .active_requests
                                .lock()
                                .await
                                .insert(request_key, active_request)
                            {
                                previous.lifetime.cancel();
                            }
                            if message.tx.send(Ok(())).await.is_err() {
                                remove_active_request(&shared.active_requests, request_key, &request_lifetime).await;
                                record_provider_activity(
                                    &shared.app,
                                    shared.account_id,
                                    admission.content_id(),
                                    hash,
                                    endpoint_id_prefix,
                                    admission.authorized_peer_account_id(),
                                    LocalDiagnosticOutcome::TransportError,
                                    0,
                                );
                                admission.release(&shared.app).await;
                                return;
                            }
                            let mut updates = message.rx;
                            let mut heartbeat = tokio::time::interval(
                                Duration::from_millis(LEASE_HEARTBEAT_MS),
                            );
                            heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);
                            heartbeat.tick().await;
                            let (outcome, byte_count) = loop {
                                tokio::select! {
                                    () = holder_cancel.cancelled() => {
                                        break (LocalDiagnosticOutcome::TransportError, 0);
                                    }
                                    () = request_lifetime.cancelled() => {
                                        break (LocalDiagnosticOutcome::Rejected, 0);
                                    }
                                    update = updates.recv() => match update {
                                        Ok(Some(RequestUpdate::Completed(completed))) => {
                                            break (
                                                LocalDiagnosticOutcome::Accepted,
                                                completed.stats.payload_bytes_sent,
                                            );
                                        }
                                        Ok(Some(RequestUpdate::Aborted(aborted))) => {
                                            break (
                                                LocalDiagnosticOutcome::TransportError,
                                                aborted.stats.payload_bytes_sent,
                                            );
                                        }
                                        Ok(None) | Err(_) => break (
                                            LocalDiagnosticOutcome::TransportError,
                                            0,
                                        ),
                                        Ok(Some(RequestUpdate::Started(_) | RequestUpdate::Progress(_))) => {}
                                    },
                                    _ = heartbeat.tick() => {
                                        if let Some(outcome) = crate::run_store_work(|| {
                                            heartbeat_ends(&shared, &admission)
                                        }) {
                                            break (outcome, 0);
                                        }
                                    }
                                }
                            };
                            remove_active_request(&shared.active_requests, request_key, &request_lifetime).await;
                            record_provider_activity(
                                &shared.app,
                                shared.account_id,
                                admission.content_id(),
                                admission.hash(),
                                endpoint_id_prefix,
                                admission.authorized_peer_account_id(),
                                outcome,
                                byte_count,
                            );
                            admission.release(&shared.app).await;
                        });
                    }
                    ProviderMessage::Throttle(message) => {
                        let request_key = (message.inner.connection_id, message.inner.request_id);
                        let request = shared.active_requests.lock().await.get(&request_key).cloned();
                        let Some(mut request) = request else {
                            let _ = message.tx.send(Err(AbortReason::Permission)).await;
                            continue;
                        };
                        // A direct transfer whose authority check is not due is
                        // answered here: no task and no store work, once per
                        // chunk group.
                        if request.class == ServeClass::Direct {
                            if request.lifetime.is_cancelled() {
                                let _ = message.tx.send(Err(AbortReason::Permission)).await;
                                continue;
                            }
                            if !request.check_due() {
                                let _ = message.tx.send(Ok(())).await;
                                continue;
                            }
                        }
                        // A direct transfer's throttle only revalidates its authority, but
                        // that reads the store, so it too runs beside this loop -- on tasks
                        // of its own, which slow copy pacing never fills.
                        let tasks = if request.class == ServeClass::Policy {
                            // Progress runs after the provider wrote these bytes. Charge
                            // them even if this work is refused or cancelled before polling.
                            let Some(charge) = bandwidth_cursor.reserve(message.inner.size).await else {
                                let _ = message.tx.send(Err(over_limit("the upload rate"))).await;
                                continue;
                            };
                            request.chunk_charge = Some(charge);
                            &mut pacing
                        } else {
                            &mut checks
                        };
                        if !pacing_has_capacity(tasks) {
                            let _ = message.tx.send(Err(over_limit("throttles in flight"))).await;
                            continue;
                        }
                        #[cfg(test)]
                        shared.transfers.throttle_checks.fetch_add(1, Ordering::Relaxed);
                        let pacing_app = Arc::clone(&shared.app);
                        let active = Arc::clone(&shared.active_policy_serves);
                        let pacing_signals = shared.signals.clone();
                        let cursor = Arc::clone(&bandwidth_cursor);
                        let pacing_cancel = cancel.child_token();
                        let pacing_seeder = seeder.clone();
                        tasks.spawn(async move {
                            let allowed = cancellable_throttle(
                                &pacing_cancel,
                                throttle(
                                    &pacing_app,
                                    pacing_signals,
                                    active,
                                    Some(request),
                                    message.inner.size,
                                    cursor,
                                    pacing_seeder.as_deref(),
                                ),
                            )
                            .await;
                            let _ = message.tx.send(allowed).await;
                        });
                    }
                    // Only single-blob GETs are served: a push would write
                    // to the store, and a GetMany or an observe never passed
                    // admission. Refused outright, not by a dropped channel.
                    ProviderMessage::ObserveRequestReceived(message) => {
                        let _ = message.tx.send(Err(AbortReason::Permission)).await;
                    }
                    ProviderMessage::PushRequestReceived(message) => {
                        let _ = message.tx.send(Err(AbortReason::Permission)).await;
                    }
                    ProviderMessage::GetManyRequestReceived(message) => {
                        let _ = message.tx.send(Err(AbortReason::Permission)).await;
                    }
                    // Notifications carry no answer; the mask asks for none.
                    ProviderMessage::ClientConnectedNotify(_)
                    | ProviderMessage::GetRequestReceivedNotify(_)
                    | ProviderMessage::GetManyRequestReceivedNotify(_)
                    | ProviderMessage::PushRequestReceivedNotify(_)
                    | ProviderMessage::ObserveRequestReceivedNotify(_) => {}
                }
            }
        }
    }
    cancel.cancel();
    while pacing.join_next().await.is_some() {}
    while checks.join_next().await.is_some() {}
    while holders.join_next().await.is_some() {}
}

/// Admits one GET on a task of its own and answers within
/// [`ADMISSION_DEADLINE`], or once the provider stops. An admission still
/// running then is not abandoned half way -- it may hold a lease by then --
/// but finishes in the background, keeping its slot, and releases whatever it
/// took.
async fn admit_within_deadline(
    shared: &Arc<ServeShared>,
    endpoint_id: Option<IrohEndpointId>,
    request: iroh_blobs::protocol::GetRequest,
    slot: AdmissionSlot,
    cancel: &CancellationToken,
) -> Result<ServeAdmission, AbortReason> {
    let task_shared = Arc::clone(shared);
    let mut admission = tokio::spawn(async move {
        admit_get_with_dm(
            &task_shared.app,
            Some(&task_shared.dm_context),
            &task_shared.transfers,
            &task_shared.blobs,
            &task_shared.signals,
            Arc::clone(&task_shared.active_policy_serves),
            endpoint_id,
            &request,
        )
        .await
    });
    let finished = tokio::select! {
        joined = &mut admission => Some(joined),
        () = tokio::time::sleep(ADMISSION_DEADLINE) => None,
        () = cancel.cancelled() => None,
    };
    if let Some(joined) = finished {
        drop(slot);
        return joined.unwrap_or(Err(AbortReason::Permission));
    }
    tracing::warn!("content provider admission ran past its deadline; refusing the blob GET");
    let app = Arc::clone(&shared.app);
    drop(tokio::spawn(async move {
        let _slot = slot;
        if let Ok(Ok(late)) = admission.await {
            late.release(&app).await;
        }
    }));
    Err(over_limit("the admission deadline"))
}

/// One lease heartbeat of an admitted transfer, which reads and writes the
/// store: `Some` ends the transfer with that outcome.
fn heartbeat_ends(
    shared: &ServeShared,
    admission: &ServeAdmission,
) -> Option<LocalDiagnosticOutcome> {
    if admission.class == ServeClass::Policy {
        let active = shared
            .active_policy_serves
            .load(Ordering::Acquire)
            .saturating_sub(1);
        let current_signals = *shared.signals.borrow();
        let allowed = evaluate_content_resource_runtime(&shared.app, current_signals, active)
            .is_ok_and(|(_, decision)| decision == ContentResourceDecision::Allowed);
        if !allowed {
            return Some(LocalDiagnosticOutcome::Rejected);
        }
    }
    if let Some(dm) = &admission.dm
        && !dm.revalidate(&shared.app)
    {
        return Some(LocalDiagnosticOutcome::Rejected);
    }
    if let Some(scoped) = &admission.scoped
        && !scoped.revalidate(&shared.app)
    {
        return Some(LocalDiagnosticOutcome::Rejected);
    }
    if admission
        .renew(&shared.app, system_now_ms().unwrap_or(1))
        .is_err()
    {
        return Some(LocalDiagnosticOutcome::TransportError);
    }
    None
}

async fn remove_active_request(
    requests: &ActiveRequests,
    key: RequestKey,
    lifetime: &Arc<CancellationToken>,
) {
    let mut requests = requests.lock().await;
    if requests
        .get(&key)
        .is_some_and(|request| Arc::ptr_eq(&request.lifetime, lifetime))
    {
        requests.remove(&key);
    }
    drop(requests);
    lifetime.cancel();
}

fn reap_completed_tasks(tasks: &mut JoinSet<()>) {
    while tasks.try_join_next().is_some() {}
}

fn pacing_has_capacity(tasks: &mut JoinSet<()>) -> bool {
    reap_completed_tasks(tasks);
    tasks.len() < MAX_PENDING_THROTTLES
}

async fn cancellable_throttle(
    cancel: &CancellationToken,
    throttle: impl std::future::Future<Output = Result<(), AbortReason>>,
) -> Result<(), AbortReason> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(AbortReason::RateLimited),
        result = throttle => result,
    }
}

struct ServeAdmission {
    content_id: Option<ContentId>,
    hash: CiphertextBlobHash,
    class: ServeClass,
    authorized_peer_account_id: Option<AccountId>,
    /// The consumed permit of a scoped attachment GET, re-decided while it
    /// transfers; `None` for every other admission.
    scoped: Option<Arc<ScopedTransferAuthority>>,
    dm: Option<Arc<DmTransferAuthority>>,
    durable: DurableServeLease,
    _blob: CiphertextBlobLease,
    /// This transfer's place among the running ones, freed with the lease.
    _transfer: TransferSlot,
    active_policy_serves: Arc<AtomicU16>,
}

#[derive(Clone, Copy)]
enum DurableServeLease {
    Content {
        content_id: ContentId,
        token: ContentLeaseToken,
    },
    /// ADR 0055 plan slice S23c1, decision 21: a physical blob serve
    /// lease scoped by `PhysicalBlobLeaseScope::ScopedAttachment`, the scope
    /// of the permit book (`hub_net::ScopedAttachmentPermitBook`) that
    /// admitted it.
    ScopedAttachment(PhysicalBlobLeaseToken),
}

impl ServeAdmission {
    #[must_use]
    const fn content_id(&self) -> Option<ContentId> {
        self.content_id
    }

    #[must_use]
    const fn hash(&self) -> CiphertextBlobHash {
        self.hash
    }

    #[must_use]
    const fn authorized_peer_account_id(&self) -> Option<AccountId> {
        self.authorized_peer_account_id
    }

    fn active_request(&self) -> ActiveRequest {
        ActiveRequest {
            class: self.class,
            scoped: self.scoped.clone(),
            dm: self.dm.clone(),
            lifetime: Arc::new(CancellationToken::new()),
            chunk_charge: None,
        }
    }

    fn renew(&self, app: &HubApp, now_ms: u64) -> Result<(), ()> {
        // `_blob` already holds the exact filesystem read barrier. Waiting for
        // the app barrier here would invert GC's app -> filesystem lock order.
        // redb serializes this lease transaction against a concurrent claim.
        match self.durable {
            DurableServeLease::Content { content_id, token } => app
                .store()
                .content_pins()
                .renew_lease(content_id, token, now_ms, MAX_CONTENT_LEASE_TTL_MS)
                .map(|_| ())
                .map_err(|error| tracing::debug!(%error, "content provider: lease renewal failed")),
            DurableServeLease::ScopedAttachment(token) => app
                .store()
                .physical_blobs()
                .renew_lease(token, now_ms, MAX_PHYSICAL_BLOB_LEASE_TTL_MS)
                .map(|_| ())
                .map_err(|error| tracing::debug!(%error, "content provider: lease renewal failed")),
        }
    }

    async fn release(self, app: &HubApp) {
        // Release durable custody before `_blob` drops its filesystem barrier.
        // A collector can then claim in redb and wait for the exact read lease.
        self.durable.release(app, system_now_ms().unwrap_or(1));
        if self.class == ServeClass::Policy {
            self.active_policy_serves.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

// The transfer book is explicit beside the existing serve inputs.
#[allow(clippy::too_many_arguments)]
async fn admit_get_with_dm(
    app: &Arc<HubApp>,
    dm_context: Option<&Arc<DmServeContext>>,
    transfers: &Transfers,
    blobs: &FilesystemBlobStore,
    signals: &watch::Receiver<ContentResourceSignals>,
    active_policy_serves: Arc<AtomicU16>,
    endpoint_id: Option<IrohEndpointId>,
    request: &iroh_blobs::protocol::GetRequest,
) -> Result<ServeAdmission, AbortReason> {
    // Every GET this provider serves names its authenticated endpoint.
    let endpoint = endpoint_id.ok_or_else(|| {
        tracing::warn!("blob GET has no authenticated endpoint");
        AbortReason::Permission
    })?;
    // Before a Space GET's permit is spent: a GET over these caps keeps it.
    let transfer = transfers.reserve(endpoint)?;
    let now_ms = system_now_ms().map_err(|_| AbortReason::Permission)?;
    let hash = CiphertextBlobHash::from_bytes(*request.hash.as_bytes());
    // Managed serving accepts only one raw root. Hash sequences can otherwise
    // make upstream serve child hashes that never passed Hub admission.
    let intent = translate_space_blob_get(request).map_err(|_| AbortReason::Permission)?;
    let physical = crate::run_store_work(|| {
        app.store()
            .physical_blobs()
            .get(PhysicalBlobKey::from_bytes(*hash.as_bytes()))
    })
    .map_err(store_fault(AbortReason::Permission))?
    .ok_or(AbortReason::Permission)?;
    match physical.serve_class {
        Some(PhysicalBlobServeClass::Generic) => {
            let dm_context = dm_context.ok_or(AbortReason::Permission)?;
            admit_generic_get(
                app,
                dm_context,
                transfer,
                blobs,
                signals,
                active_policy_serves,
                endpoint,
                hash,
                now_ms,
            )
            .await
        }
        Some(PhysicalBlobServeClass::Space) => {
            // ADR 0055 plan slice S23c1, decision 21: a scoped
            // `ATTACHMENT` blob has `PhysicalBlobServeClass::Space`
            // (`hub_store::physical_blobs::transaction::owner_serve_class`'s
            // own S23b2 doc explains why), and only a blob the owner ledger
            // shows a scoped attachment owns is ever served under it.
            let class = crate::run_store_work(|| scoped_attachment_serve_class(app, hash))
                .map_err(store_fault(AbortReason::Permission))?
                .ok_or(AbortReason::Permission)?;
            admit_scoped_attachment_get(
                app,
                transfer,
                blobs,
                signals,
                active_policy_serves,
                endpoint,
                intent,
                class,
            )
            .await
        }
        None => Err(AbortReason::Permission),
    }
}

/// How `hash`'s physical blob is served as a scoped attachment, from the
/// custody that keeps it -- the one query [`admit_get`]'s `Space`-class
/// branch needs before it serves the blob. The local account's own upload
/// (`hub_store::PhysicalBlobOwnerKind::ScopedAttachment`) is served
/// directly; a copy of another account's
/// (`hub_store::PhysicalBlobOwnerKind::ScopedAttachmentCopy`) only as the
/// contribution settings allow (test round 1, T38). `None`: no scoped custody
/// keeps it.
fn scoped_attachment_serve_class(
    app: &HubApp,
    hash: CiphertextBlobHash,
) -> Result<Option<ServeClass>, hub_store::PhysicalBlobStoreError> {
    let owners = app.store().physical_blobs().owners(
        PhysicalBlobKey::from_bytes(*hash.as_bytes()),
        MAX_PHYSICAL_BLOB_OWNERS,
    )?;
    let mut class = None;
    for owner in owners {
        match owner.kind {
            PhysicalBlobOwnerKind::ScopedAttachment(_) => return Ok(Some(ServeClass::Direct)),
            // Mirror opt-in overrides only contribution sharing preference.
            // Scoped requester/history authorization is still mandatory.
            PhysicalBlobOwnerKind::ScopedAttachmentMirror(_) => {
                return Ok(Some(ServeClass::Direct));
            }
            PhysicalBlobOwnerKind::ScopedAttachmentCopy(_) => class = Some(ServeClass::Policy),
            PhysicalBlobOwnerKind::Content(_) => {}
        }
    }
    Ok(class)
}

// Endpoint and exact audience are explicit alongside existing pin/lease inputs.
#[allow(clippy::too_many_arguments)]
async fn admit_generic_get(
    app: &Arc<HubApp>,
    dm_context: &Arc<DmServeContext>,
    mut transfer: TransferSlot,
    blobs: &FilesystemBlobStore,
    signals: &watch::Receiver<ContentResourceSignals>,
    active_policy_serves: Arc<AtomicU16>,
    endpoint: IrohEndpointId,
    hash: CiphertextBlobHash,
    now_ms: u64,
) -> Result<ServeAdmission, AbortReason> {
    // A file of a DM still pending in the outbox is known once the audience has loaded the
    // outbox; this admission's deadline bounds the wait.
    dm_context.hydrated().await;
    // R-DESK-1: the pin scan and the audience check block -- the check may run
    // DM archive backfill steps, and waits on the background backfill's step
    // lock -- so they run on the blocking pool, never on a serving worker.
    let checked_app = Arc::clone(app);
    let checked_context = Arc::clone(dm_context);
    let (record, class, authority) = tokio::task::spawn_blocking(move || {
        let record = find_exact_live_pin(&checked_app, hash, now_ms).ok()??;
        let class = serve_class(&record, now_ms)?;
        Some((
            record.clone(),
            class,
            checked_context.authorize(endpoint, &record),
        ))
    })
    .await
    .ok()
    .flatten()
    .ok_or(AbortReason::Permission)?;
    // A refusal that may pass in a moment is answered "try again", any other "no": the two
    // answers the blob protocol has. Neither serves a byte, and the check runs afresh next time.
    let authority = authority.map_err(|refusal| {
        tracing::info!(
            ?refusal,
            "content provider: a direct message file was not served"
        );
        if refusal.is_momentary() {
            over_limit("a momentary direct message refusal")
        } else {
            AbortReason::Permission
        }
    })?;
    transfer.bind_account(authority.requester())?;
    let mut admission = admit_content_get(
        app,
        transfer,
        blobs,
        signals,
        active_policy_serves,
        hash,
        record,
        class,
    )
    .await?;
    // Waits/lease admission may have overlapped block, clear, root loss or replacement runtime.
    if !crate::run_store_work(|| authority.revalidate(app)) {
        admission.release(app).await;
        return Err(AbortReason::Permission);
    }
    admission.authorized_peer_account_id = Some(authority.requester());
    admission.dm = Some(authority);
    Ok(admission)
}

#[allow(clippy::too_many_arguments)]
async fn admit_content_get(
    app: &HubApp,
    transfer: TransferSlot,
    blobs: &FilesystemBlobStore,
    signals: &watch::Receiver<ContentResourceSignals>,
    active_policy_serves: Arc<AtomicU16>,
    hash: CiphertextBlobHash,
    record: ContentPinRecord,
    class: ServeClass,
) -> Result<ServeAdmission, AbortReason> {
    if class == ServeClass::Policy {
        require_policy_admission(
            app,
            *signals.borrow(),
            active_policy_serves.load(Ordering::Acquire),
        )?;
    }
    let mut bytes = [0_u8; 16];
    OsEntropy
        .fill(&mut bytes)
        .map_err(|_| AbortReason::Permission)?;
    let token = ContentLeaseToken::from_bytes(bytes);
    let _operation = app.acquire_physical_blob_operation().await;
    let locked_now_ms = system_now_ms().map_err(|_| AbortReason::Permission)?;
    let current = crate::run_store_work(|| exact_live_pin(app, hash, locked_now_ms))
        .map_err(store_fault(AbortReason::Permission))?;
    let current_class = serve_class(&current, locked_now_ms);
    if current.content_id != record.content_id
        || current.hash != record.hash
        || current.ciphertext_bytes != record.ciphertext_bytes
        || current_class != Some(class)
    {
        return Err(AbortReason::Permission);
    }
    if class == ServeClass::Policy {
        require_policy_admission(
            app,
            *signals.borrow(),
            active_policy_serves.load(Ordering::Acquire),
        )?;
    }
    crate::run_store_work(|| {
        app.store().content_pins().acquire_lease(
            record.content_id,
            record.hash,
            record.ciphertext_bytes,
            token,
            ContentLeaseKind::Serve,
            locked_now_ms,
            MAX_CONTENT_LEASE_TTL_MS,
        )
    })
    .map_err(|error| {
        tracing::debug!(%error, "content provider: a content lease was refused");
        over_limit("the content lease")
    })?;
    let mut lease = HeldLease::new(
        app,
        DurableServeLease::Content {
            content_id: record.content_id,
            token,
        },
        locked_now_ms,
    );
    lease.blob = Some(
        blobs
            .acquire_ciphertext_lease(hash)
            .await
            .map_err(|_| AbortReason::Permission)?,
    );
    let final_now_ms = system_now_ms().map_err(|()| AbortReason::Permission)?;
    lease.now_ms = final_now_ms;
    let final_record = crate::run_store_work(|| exact_live_pin(app, hash, final_now_ms));
    let final_class = final_record
        .as_ref()
        .ok()
        .and_then(|record| serve_class(record, final_now_ms));
    let final_matches = final_record.as_ref().is_ok_and(|record| {
        record.content_id == current.content_id
            && record.hash == current.hash
            && record.ciphertext_bytes == current.ciphertext_bytes
            && final_class == Some(class)
    });
    if !final_matches {
        return Err(AbortReason::Permission);
    }
    if class == ServeClass::Policy {
        require_policy_admission(
            app,
            *signals.borrow(),
            active_policy_serves.load(Ordering::Acquire),
        )?;
    }
    if class == ServeClass::Policy {
        active_policy_serves.fetch_add(1, Ordering::AcqRel);
    }
    let Some((durable, blob)) = lease.keep() else {
        return Err(AbortReason::Permission);
    };
    Ok(ServeAdmission {
        content_id: Some(record.content_id),
        hash: record.hash,
        class,
        authorized_peer_account_id: None,
        scoped: None,
        dm: None,
        durable,
        _blob: blob,
        _transfer: transfer,
        active_policy_serves,
    })
}

/// Admits one GET of a Space attachment's ciphertext (ADR 0055 S23c1) under a fresh lease,
/// inside the physical blob barrier, revalidating its permit before and after the blob lease.
/// `class` is [`scoped_attachment_serve_class`]'s: an own upload is served directly, a copy of
/// another account's under the contribution settings (T38), refused before its permit is spent.
/// The consumed permit stays on the admission as its [`ScopedTransferAuthority`], which the
/// heartbeat and throttle re-decide, so a ban or lost channel access ends the send.
// The transfer slot is explicit beside the existing serve inputs.
#[allow(clippy::too_many_arguments)]
async fn admit_scoped_attachment_get(
    app: &Arc<HubApp>,
    mut transfer: TransferSlot,
    blobs: &FilesystemBlobStore,
    signals: &watch::Receiver<ContentResourceSignals>,
    active_policy_serves: Arc<AtomicU16>,
    endpoint_id: IrohEndpointId,
    intent: hub_core::space_blob_get::SpaceBlobGetIntentV1,
    class: ServeClass,
) -> Result<ServeAdmission, AbortReason> {
    let digest = intent.digest().map_err(|_| AbortReason::Permission)?;
    if class == ServeClass::Policy {
        // M20: only a requester holding this GET's permit hears that a held copy is busy; any
        // other peer is refused as for a blob this device does not hold.
        let now_ms = system_now_ms().map_err(|_| AbortReason::Permission)?;
        if !app
            .scoped_room_runtime
            .attachment_permits()
            .holds(endpoint_id, digest, &intent, now_ms)
        {
            return Err(AbortReason::Permission);
        }
        require_policy_admission(
            app,
            *signals.borrow(),
            active_policy_serves.load(Ordering::Acquire),
        )?;
    }
    let mut bytes = [0_u8; 16];
    OsEntropy
        .fill(&mut bytes)
        .map_err(|_| AbortReason::Permission)?;
    let token = PhysicalBlobLeaseToken::from_bytes(bytes);
    let _operation = app.acquire_physical_blob_operation().await;
    let locked_now_ms = system_now_ms().map_err(|_| AbortReason::Permission)?;
    let permit = app
        .scoped_room_runtime
        .attachment_permits()
        .consume(endpoint_id, digest, &intent, locked_now_ms)
        .map_err(|error| {
            tracing::warn!(
                ?endpoint_id,
                ?digest,
                ?error,
                "scoped attachment GET permit was not consumed"
            );
            AbortReason::Permission
        })?;
    // The requester's account is known now; the fetcher asks for a new
    // permit when this refuses.
    transfer.bind_account(permit.requester_account_id)?;
    let own_request = crate::run_store_work(|| {
        app.store()
            .local_identity()
            .map(|identity| {
                identity
                    .is_some_and(|identity| identity.account_id() == permit.requester_account_id)
            })
            .map_err(|_| ())
    })
    .map_err(|_| AbortReason::Permission)?;
    if !own_request
        && crate::run_store_work(|| {
            app.store()
                .storage_unshare()
                .blocks(
                    permit.content_id,
                    Some(StorageUnshareTarget::Space(permit.room_id)),
                )
                .map_err(|_| ())
        })
        .map_err(|_| AbortReason::Permission)?
    {
        tracing::debug!(room = ?permit.room_id, "a scoped attachment is not reshared from this device");
        return Err(AbortReason::Permission);
    }
    if !crate::run_store_work(|| {
        app.scoped_rooms()
            .revalidate_scoped_attachment_permit(&permit)
    })
    .map_err(|error| {
        tracing::warn!(room = ?permit.room_id, origin = ?permit.origin_operation_id, ?error,
                "scoped attachment GET permit revalidation failed");
        AbortReason::Permission
    })? {
        tracing::warn!(room = ?permit.room_id, origin = ?permit.origin_operation_id,
            "scoped attachment GET permit no longer holds");
        return Err(AbortReason::Permission);
    }
    crate::run_store_work(|| {
        app.store()
            .physical_blobs()
            .acquire_lease(PhysicalBlobLeaseInput {
                key: PhysicalBlobKey::from_bytes(*permit.ciphertext_blob_hash.as_bytes()),
                exact_bytes: permit.ciphertext_bytes,
                token,
                scope: PhysicalBlobLeaseScope::ScopedAttachment(permit.content_id),
                kind: PhysicalBlobLeaseKind::Serve,
                now_ms: locked_now_ms,
                ttl_ms: MAX_PHYSICAL_BLOB_LEASE_TTL_MS,
            })
    })
    .map_err(|error| {
        tracing::warn!(room = ?permit.room_id, origin = ?permit.origin_operation_id, ?error,
                "scoped attachment GET physical lease was refused");
        over_limit("the physical blob lease")
    })?;
    let mut lease = HeldLease::new(
        app,
        DurableServeLease::ScopedAttachment(token),
        locked_now_ms,
    );
    let pin = ScopedAttachmentPin {
        content_id: permit.content_id,
        hash: permit.ciphertext_blob_hash,
    };
    // A committed upload owner survives cancellation/restart before its async
    // named-pin completion. The current permit + physical lease above fence
    // this exact local-only repair; no discovery metadata grants custody.
    let local_pin = async {
        match blobs
            .acquire_verified_scoped_attachment_lease(pin, permit.ciphertext_bytes)
            .await
        {
            Ok(blob) => return Ok(blob),
            Err(hub_net::BlobStoreError::IncompleteScopedAttachment) => {}
            Err(error) => return Err(error),
        }
        let verified = match blobs
            .prepare_space_blob_fetch(permit.ciphertext_blob_hash, permit.ciphertext_bytes)
            .await?
        {
            hub_net::SpaceBlobFetchPreparation::Local(verified) => verified,
            hub_net::SpaceBlobFetchPreparation::Remote(_) => {
                return Err(hub_net::BlobStoreError::IncompleteScopedAttachment);
            }
        };
        blobs
            .install_verified_scoped_attachment_pin(&verified, pin)
            .await?;
        blobs
            .acquire_verified_scoped_attachment_lease(pin, permit.ciphertext_bytes)
            .await
    };
    lease.blob = match local_pin.await {
        Ok(blob) => Some(blob),
        Err(error) => {
            tracing::warn!(room = ?permit.room_id, origin = ?permit.origin_operation_id, ?error,
                "scoped attachment GET ciphertext lease was refused");
            return Err(AbortReason::Permission);
        }
    };
    let final_now_ms = system_now_ms().map_err(|()| AbortReason::Permission)?;
    lease.now_ms = final_now_ms;
    if !crate::run_store_work(|| {
        app.scoped_rooms()
            .revalidate_scoped_attachment_permit(&permit)
    })
    .unwrap_or(false)
    {
        return Err(AbortReason::Permission);
    }
    if class == ServeClass::Policy {
        require_policy_admission(
            app,
            *signals.borrow(),
            active_policy_serves.load(Ordering::Acquire),
        )?;
        active_policy_serves.fetch_add(1, Ordering::AcqRel);
    }
    let Some((durable, blob)) = lease.keep() else {
        return Err(AbortReason::Permission);
    };
    Ok(ServeAdmission {
        content_id: Some(permit.content_id),
        hash: permit.ciphertext_blob_hash,
        class,
        authorized_peer_account_id: Some(permit.requester_account_id),
        scoped: Some(Arc::new(ScopedTransferAuthority::new(permit))),
        dm: None,
        durable,
        _blob: blob,
        _transfer: transfer,
        active_policy_serves,
    })
}

impl DurableServeLease {
    /// Gives the lease back (store work).
    fn release(self, app: &HubApp, now_ms: u64) {
        match self {
            Self::Content { content_id, token } => {
                release_content_lease(app, content_id, token, now_ms);
            }
            Self::ScopedAttachment(token) => release_physical_lease(app, token, now_ms),
        }
    }
}

/// A durable serve lease an admission took, and then the blob's read lease, given back at
/// `now_ms` unless the admission succeeds and keeps them. The durable lease goes first, before
/// the blob's filesystem barrier, as [`ServeAdmission::release`] orders them.
struct HeldLease<'app> {
    app: &'app HubApp,
    lease: DurableServeLease,
    blob: Option<CiphertextBlobLease>,
    now_ms: u64,
    armed: bool,
}

impl HeldLease<'_> {
    fn new(app: &HubApp, lease: DurableServeLease, now_ms: u64) -> HeldLease<'_> {
        HeldLease {
            app,
            lease,
            blob: None,
            now_ms,
            armed: true,
        }
    }

    /// The durable lease and the blob's read lease, for the admission that keeps them.
    fn keep(mut self) -> Option<(DurableServeLease, CiphertextBlobLease)> {
        let blob = self.blob.take()?;
        self.armed = false;
        Some((self.lease, blob))
    }
}

impl Drop for HeldLease<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.lease.release(self.app, self.now_ms);
        }
        // `blob`, a field, drops after this body: after the durable lease is given back.
    }
}

/// Gives back a content serve lease an admission took (store work).
fn release_content_lease(
    app: &HubApp,
    content_id: ContentId,
    token: ContentLeaseToken,
    now_ms: u64,
) {
    let _ = crate::run_store_work(|| {
        app.store()
            .content_pins()
            .release_lease(content_id, token, now_ms)
    });
}

/// Gives back a scoped attachment serve lease an admission took (store work).
fn release_physical_lease(app: &HubApp, token: PhysicalBlobLeaseToken, now_ms: u64) {
    let _ = crate::run_store_work(|| app.store().physical_blobs().release_lease(token, now_ms));
}

/// Whether the contribution settings admit one more `Policy`-class serve,
/// with `active_policy_serves` already running.
fn require_policy_admission(
    app: &HubApp,
    signals: ContentResourceSignals,
    active_policy_serves: u16,
) -> Result<(), AbortReason> {
    let (_, decision) = evaluate_content_resource_runtime(app, signals, active_policy_serves)
        .map_err(|_| AbortReason::Permission)?;
    if decision == ContentResourceDecision::Allowed {
        Ok(())
    } else {
        Err(policy_abort(decision))
    }
}

async fn throttle(
    app: &Arc<HubApp>,
    mut signals: watch::Receiver<ContentResourceSignals>,
    active_policy_serves: Arc<AtomicU16>,
    request: Option<ActiveRequest>,
    bytes: u64,
    bandwidth_cursor: Arc<BandwidthPacer>,
    seeder: Option<&crate::SeederBudget>,
) -> Result<(), AbortReason> {
    let Some(request) = request else {
        return Err(AbortReason::Permission);
    };
    let reservation = if request.class == ServeClass::Policy {
        Some(match request.chunk_charge {
            Some(reserved) => reserved,
            None => bandwidth_cursor
                .reserve(bytes)
                .await
                .ok_or(AbortReason::RateLimited)?,
        })
    } else {
        None
    };
    // Reads the store when a check is due: run as store work, never inline
    // on a serving worker.
    let validate_request = || {
        if request.lifetime.is_cancelled() {
            return Err(AbortReason::Permission);
        }
        if !request.check_due() {
            return Ok(());
        }
        crate::run_store_work(|| {
            if request
                .dm
                .as_ref()
                .is_some_and(|authority| !authority.revalidate_if_due(app))
                || request
                    .scoped
                    .as_ref()
                    .is_some_and(|scoped| !scoped.revalidate_if_due(app))
            {
                Err(AbortReason::Permission)
            } else {
                Ok(())
            }
        })
    };
    if request.class == ServeClass::Direct {
        validate_request()?;
        return Ok(());
    }
    let reserved = reservation.expect("a policy chunk was charged before any denial");
    // Multi-account Seeder: while the seeders pause, no copy of another person's file is served.
    if seeder.is_some_and(|seeder| seeder.paused().any()) {
        return Err(over_limit("the seeders' pause"));
    }
    let mut signals_closed = false;
    loop {
        let current_signals = *signals.borrow_and_update();
        let (policy, decision) = evaluate_content_resource_runtime(
            app,
            current_signals,
            active_policy_serves
                .load(Ordering::Acquire)
                .saturating_sub(1),
        )
        .map_err(|_| AbortReason::Permission)?;
        let rate = policy.policy.max_upload_bytes_per_second;
        let changed = bandwidth_cursor.changed.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        bandwidth_cursor.configure(policy.revision, rate).await;
        validate_request()?;
        if decision != ContentResourceDecision::Allowed {
            return Err(policy_abort(decision));
        }
        let deadline = bandwidth_cursor
            .deadline(reserved)
            .await
            .ok_or(AbortReason::RateLimited)?;
        if deadline <= Instant::now() {
            validate_request()?;
            let current_signals = *signals.borrow();
            let (current, decision) = evaluate_content_resource_runtime(
                app,
                current_signals,
                active_policy_serves
                    .load(Ordering::Acquire)
                    .saturating_sub(1),
            )
            .map_err(|_| AbortReason::Permission)?;
            if decision != ContentResourceDecision::Allowed {
                return Err(policy_abort(decision));
            }
            if current.revision != policy.revision {
                continue;
            }
            // Multi-account Seeder: within the upload every seeder shares too.
            if let Some(seeder) = seeder {
                tokio::select! {
                    biased;
                    () = request.lifetime.cancelled() => return Err(AbortReason::Permission),
                    () = seeder.upload().take(bytes) => {}
                }
            }
            return Ok(());
        }
        tokio::select! {
            biased;
            () = request.lifetime.cancelled() => return Err(AbortReason::Permission),
            result = signals.changed(), if !signals_closed => {
                signals_closed = result.is_err();
            }
            () = &mut changed => {}
            () = tokio::time::sleep_until(deadline) => {}
        }
    }
}

fn exact_live_pin(
    app: &HubApp,
    hash: CiphertextBlobHash,
    now_ms: u64,
) -> Result<ContentPinRecord, hub_store::ContentPinStoreError> {
    find_exact_live_pin(app, hash, now_ms)?.ok_or(hub_store::ContentPinStoreError::InvalidRecord)
}

fn find_exact_live_pin(
    app: &HubApp,
    hash: CiphertextBlobHash,
    now_ms: u64,
) -> Result<Option<ContentPinRecord>, hub_store::ContentPinStoreError> {
    // A pin record with a live reference has a `Content` owner row on its blob, written in the
    // same transaction, so the blob's owners name every candidate.
    let owners = app.store().physical_blobs().owners(
        PhysicalBlobKey::from_bytes(*hash.as_bytes()),
        MAX_PHYSICAL_BLOB_OWNERS,
    )?;
    let mut matches = Vec::new();
    for owner in owners {
        let PhysicalBlobOwnerKind::Content(content_id) = owner.kind else {
            continue;
        };
        if let Some(record) = app.store().content_pins().get(content_id)?
            && record.hash == hash
            && record.has_live_reference(now_ms)
            && app.store().content_pins().content_pin_verified(&record)?
        {
            matches.push(record);
        }
    }
    let mut matches = matches.into_iter();
    let record = matches.next();
    if matches.next().is_some() {
        return Err(hub_store::ContentPinStoreError::BindingConflict);
    }
    Ok(record)
}

/// How a live content pin is served. A DM file's copy -- sent
/// (`OutgoingTransfer`) or received (`ReceivedCopy`) -- is served directly,
/// whatever the contribution settings say: the DM audience
/// ([`DmServeContext::authorize`]) admits only the DM's own two accounts, so
/// serving it is the conversation itself (every device of both accounts gets
/// its files, `crate::dm_attachments`), never resharing.
fn serve_class(record: &ContentPinRecord, now_ms: u64) -> Option<ServeClass> {
    let mut policy = false;
    for reference in &record.references {
        if reference
            .expires_at_ms
            .is_some_and(|expires_at_ms| expires_at_ms <= now_ms)
        {
            continue;
        }
        match reference.reason {
            ContentPinReason::OutgoingTransfer | ContentPinReason::ReceivedCopy => {
                return Some(ServeClass::Direct);
            }
            ContentPinReason::Reseed => policy = true,
            ContentPinReason::User => {}
        }
    }
    policy.then_some(ServeClass::Policy)
}

#[allow(clippy::too_many_arguments)]
fn record_provider_activity(
    app: &HubApp,
    account_id: AccountId,
    content_id: Option<ContentId>,
    hash: CiphertextBlobHash,
    endpoint_id_prefix: Option<[u8; 8]>,
    authorized_peer_account_id: Option<AccountId>,
    outcome: LocalDiagnosticOutcome,
    byte_count: u64,
) {
    let observation = LocalDiagnosticObservation {
        direction: LocalDiagnosticDirection::Outbound,
        protocol: LocalDiagnosticProtocol::ContentProvider,
        outcome,
        byte_count,
        provider_detail: Some(LocalDiagnosticProviderDetail {
            content_id_prefix: content_id.map(|content_id| prefix(content_id.as_bytes())),
            ciphertext_hash_prefix: prefix(hash.as_bytes()),
            endpoint_id_prefix,
            authorized_peer_account_id,
        }),
    };
    let _ = crate::run_store_work(|| {
        app.activity().record_local_diagnostic(
            account_id,
            system_now_ms().unwrap_or(0),
            observation,
        )
    });
}

/// Maps a store error that refuses a GET to `reason`, keeping its cause in the log: a store
/// fault is otherwise indistinguishable from a refused requester.
fn store_fault<E: std::fmt::Display>(reason: AbortReason) -> impl FnOnce(E) -> AbortReason {
    move |error| {
        tracing::debug!(%error, ?reason, "content provider: a store read or write refused a GET");
        reason
    }
}

fn prefix(bytes: &[u8]) -> [u8; 8] {
    bytes[..8].try_into().expect("32-byte identifier prefix")
}

fn policy_abort(decision: ContentResourceDecision) -> AbortReason {
    match decision {
        ContentResourceDecision::Disabled => AbortReason::Permission,
        ContentResourceDecision::Allowed => over_limit("contribution settings: changed"),
        ContentResourceDecision::Paused => over_limit("contribution settings: paused"),
        ContentResourceDecision::BandwidthLimit => over_limit("contribution settings: upload rate"),
        ContentResourceDecision::NetworkConstrained => {
            over_limit("contribution settings: metered network")
        }
        ContentResourceDecision::BatteryConstrained => over_limit("contribution settings: battery"),
        ContentResourceDecision::ServeConcurrencyLimit => {
            over_limit("contribution settings: uploads at once")
        }
    }
}

/// The "try again later" answer to a GET over `limit`, which the log names: the requester only
/// hears that some limit refused it.
fn over_limit(limit: &'static str) -> AbortReason {
    tracing::debug!(limit, "content provider: a blob GET is over a limit");
    AbortReason::RateLimited
}

fn system_now_ms() -> Result<u64, ()> {
    hub_core::time::unix_now_ms().map_err(|_| ())
}

#[cfg(test)]
mod tests;
