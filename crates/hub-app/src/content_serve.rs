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
    PhysicalBlobOwnerKind, PhysicalBlobServeClass,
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
/// owner decision 21). A permit is judged at admission alone, but a transfer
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

    /// [`Self::revalidate`], unless the permit was confirmed less than
    /// [`SCOPED_REVALIDATE_INTERVAL`] ago.
    fn revalidate_if_due(&self, app: &Arc<HubApp>) -> bool {
        let confirmed_at = *self
            .confirmed_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        confirmed_at.elapsed() < SCOPED_REVALIDATE_INTERVAL || self.revalidate(app)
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
async fn run(
    app: Arc<HubApp>,
    account_id: AccountId,
    dm_context: Arc<DmServeContext>,
    blobs: FilesystemBlobStore,
    signals: watch::Receiver<ContentResourceSignals>,
    mut messages: tokio::sync::mpsc::Receiver<ProviderMessage>,
    cancel: CancellationToken,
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
                            let _ = message.tx.send(Err(AbortReason::RateLimited)).await;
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
                        // A direct transfer's throttle only revalidates its authority, but
                        // that reads the store, so it too runs beside this loop -- on tasks
                        // of its own, which slow copy pacing never fills.
                        let tasks = if request.class == ServeClass::Policy {
                            // Progress runs after the provider wrote these bytes. Charge
                            // them even if this work is refused or cancelled before polling.
                            let Some(charge) = bandwidth_cursor.reserve(message.inner.size).await else {
                                let _ = message.tx.send(Err(AbortReason::RateLimited)).await;
                                continue;
                            };
                            request.chunk_charge = Some(charge);
                            &mut pacing
                        } else {
                            &mut checks
                        };
                        if !pacing_has_capacity(tasks) {
                            let _ = message.tx.send(Err(AbortReason::RateLimited)).await;
                            continue;
                        }
                        let pacing_app = Arc::clone(&shared.app);
                        let active = Arc::clone(&shared.active_policy_serves);
                        let pacing_signals = shared.signals.clone();
                        let cursor = Arc::clone(&bandwidth_cursor);
                        let pacing_cancel = cancel.child_token();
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
                                ),
                            )
                            .await;
                            let _ = message.tx.send(allowed).await;
                        });
                    }
                    ProviderMessage::ObserveRequestReceived(message) => {
                        let _ = message.tx.send(Err(AbortReason::Permission)).await;
                    }
                    _ => {}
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
    Err(AbortReason::RateLimited)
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
    active_policy_serves: Arc<AtomicU16>,
}

#[derive(Clone, Copy)]
enum DurableServeLease {
    Content {
        content_id: ContentId,
        token: ContentLeaseToken,
    },
    /// ADR 0055 plan slice S23c1, owner decision 21: a physical blob serve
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
        let now_ms = system_now_ms().unwrap_or(1);
        match self.durable {
            DurableServeLease::Content { content_id, token } => {
                release_content_lease(app, content_id, token, now_ms);
            }
            DurableServeLease::ScopedAttachment(token) => {
                release_physical_lease(app, token, now_ms);
            }
        }
        if self.class == ServeClass::Policy {
            self.active_policy_serves.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

// ADR 0055 plan slice S23c1: `app` widened from `&HubApp` to `&Arc<HubApp>`
// (every existing call site already holds an `Arc<HubApp>` and passed `&app`,
// which deref-coerced down to `&HubApp` before this change -- the exact same
// expression now matches directly) so this function's own
// `admit_scoped_attachment_get` branch can call `HubApp::scoped_rooms`,
// whose `self: &Arc<Self>` receiver a plain `&HubApp` can never satisfy
// (`Arc`'s own `Deref` only ever strips a layer, it cannot add one back).
// Every other callee here (`admit_generic_get`/`is_scoped_attachment_owned`/
// `app.store()`) still only needs `&HubApp` and keeps working unchanged
// through the same deref coercion at its own call site.
// Existing scoped unit fixtures require no DM namespace: this wrapper reaches only the unchanged Space branch.
#[cfg(test)]
async fn admit_get(
    app: &Arc<HubApp>,
    blobs: &FilesystemBlobStore,
    signals: &watch::Receiver<ContentResourceSignals>,
    active_policy_serves: Arc<AtomicU16>,
    endpoint_id: Option<IrohEndpointId>,
    request: &iroh_blobs::protocol::GetRequest,
) -> Result<ServeAdmission, AbortReason> {
    admit_get_with_dm(
        app,
        None,
        blobs,
        signals,
        active_policy_serves,
        endpoint_id,
        request,
    )
    .await
}

async fn admit_get_with_dm(
    app: &Arc<HubApp>,
    dm_context: Option<&Arc<DmServeContext>>,
    blobs: &FilesystemBlobStore,
    signals: &watch::Receiver<ContentResourceSignals>,
    active_policy_serves: Arc<AtomicU16>,
    endpoint_id: Option<IrohEndpointId>,
    request: &iroh_blobs::protocol::GetRequest,
) -> Result<ServeAdmission, AbortReason> {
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
                blobs,
                signals,
                active_policy_serves,
                endpoint_id,
                hash,
                now_ms,
            )
            .await
        }
        Some(PhysicalBlobServeClass::Space) => {
            // ADR 0055 plan slice S23c1, owner decision 21: a scoped
            // `ATTACHMENT` blob has `PhysicalBlobServeClass::Space`
            // (`hub_store::physical_blobs::transaction::owner_serve_class`'s
            // own S23b2 doc explains why), and only a blob the owner ledger
            // shows a scoped attachment owns is ever served under it.
            let class = crate::run_store_work(|| scoped_attachment_serve_class(app, hash))
                .map_err(store_fault(AbortReason::Permission))?
                .ok_or(AbortReason::Permission)?;
            admit_scoped_attachment_get(
                app,
                blobs,
                signals,
                active_policy_serves,
                endpoint_id,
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
    blobs: &FilesystemBlobStore,
    signals: &watch::Receiver<ContentResourceSignals>,
    active_policy_serves: Arc<AtomicU16>,
    endpoint_id: Option<IrohEndpointId>,
    hash: CiphertextBlobHash,
    now_ms: u64,
) -> Result<ServeAdmission, AbortReason> {
    let endpoint = endpoint_id.ok_or(AbortReason::Permission)?;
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
        let authority = checked_context.authorize(endpoint, &record).ok()?;
        Some((record, class, authority))
    })
    .await
    .ok()
    .flatten()
    .ok_or(AbortReason::Permission)?;
    let mut admission = admit_content_get(
        app,
        blobs,
        signals,
        active_policy_serves,
        hash,
        now_ms,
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
    blobs: &FilesystemBlobStore,
    signals: &watch::Receiver<ContentResourceSignals>,
    active_policy_serves: Arc<AtomicU16>,
    hash: CiphertextBlobHash,
    _now_ms: u64,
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
    .map_err(store_fault(AbortReason::RateLimited))?;
    let blob = match blobs.acquire_ciphertext_lease(hash).await {
        Ok(blob) => blob,
        Err(_) => {
            release_content_lease(app, record.content_id, token, locked_now_ms);
            return Err(AbortReason::Permission);
        }
    };
    let final_now_ms = match system_now_ms() {
        Ok(now_ms) => now_ms,
        Err(()) => {
            release_content_lease(app, current.content_id, token, locked_now_ms);
            return Err(AbortReason::Permission);
        }
    };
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
        release_content_lease(app, current.content_id, token, final_now_ms);
        return Err(AbortReason::Permission);
    }
    if class == ServeClass::Policy
        && let Err(reason) = require_policy_admission(
            app,
            *signals.borrow(),
            active_policy_serves.load(Ordering::Acquire),
        )
    {
        release_content_lease(app, current.content_id, token, final_now_ms);
        return Err(reason);
    }
    if class == ServeClass::Policy {
        active_policy_serves.fetch_add(1, Ordering::AcqRel);
    }
    Ok(ServeAdmission {
        content_id: Some(record.content_id),
        hash: record.hash,
        class,
        authorized_peer_account_id: None,
        scoped: None,
        dm: None,
        durable: DurableServeLease::Content {
            content_id: record.content_id,
            token,
        },
        _blob: blob,
        active_policy_serves,
    })
}

/// ADR 0055 plan slice S23c1, owner decision 21: admits one GET of a scoped
/// attachment's ciphertext under a fresh lease token, inside the physical
/// blob operation barrier, revalidating its permit both before and after the
/// blob lease is taken.
///
/// **Serve class (test round 1, T38).** `class` is what
/// [`scoped_attachment_serve_class`] found: the local account's own upload
/// is served as `ServeClass::Direct` -- handing a channel the file its
/// author posted is part of the chat itself, whatever the contribution
/// settings say -- and a copy of another account's as `ServeClass::Policy`,
/// admitted, throttled and counted by the contribution settings like a
/// reseed. A copy the settings refuse is refused before its permit is spent.
/// The permit bounds who is served and how often either way (member-only,
/// one use, a 15s window).
///
/// Permit book and revalidation: `HubApp::scoped_room_runtime`'s own
/// [`hub_net::ScopedAttachmentPermitBook`], reserved by a scoped room
/// session's own grant (`hub_app::scoped_room::attachment_permit`), and
/// [`crate::scoped_room::ScopedRoomUseCases::revalidate_scoped_attachment_permit`]
/// (via `HubApp::scoped_rooms`) -- re-running the exact same four grant
/// conditions fresh (see that method's own doc), so a delete or a lost
/// channel access grant inside the permit's 15s window is caught here.
///
/// The consumed permit then stays on the returned [`ServeAdmission`] as its
/// [`ScopedTransferAuthority`]: the lease heartbeat and the throttle hook
/// re-decide it while the transfer runs, so a ban or a channel-access revoke
/// after admission ends the send instead of only refusing the next GET.
async fn admit_scoped_attachment_get(
    app: &Arc<HubApp>,
    blobs: &FilesystemBlobStore,
    signals: &watch::Receiver<ContentResourceSignals>,
    active_policy_serves: Arc<AtomicU16>,
    endpoint_id: Option<IrohEndpointId>,
    intent: hub_core::space_blob_get::SpaceBlobGetIntentV1,
    class: ServeClass,
) -> Result<ServeAdmission, AbortReason> {
    let endpoint_id = endpoint_id.ok_or_else(|| {
        tracing::warn!("scoped attachment GET has no authenticated endpoint");
        AbortReason::Permission
    })?;
    if class == ServeClass::Policy {
        require_policy_admission(
            app,
            *signals.borrow(),
            active_policy_serves.load(Ordering::Acquire),
        )?;
    }
    let digest = intent.digest().map_err(|_| AbortReason::Permission)?;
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
        AbortReason::RateLimited
    })?;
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
    let blob = match local_pin.await {
        Ok(blob) => blob,
        Err(error) => {
            tracing::warn!(room = ?permit.room_id, origin = ?permit.origin_operation_id, ?error,
                "scoped attachment GET ciphertext lease was refused");
            release_physical_lease(app, token, locked_now_ms);
            return Err(AbortReason::Permission);
        }
    };
    let final_now_ms = match system_now_ms() {
        Ok(now_ms) => now_ms,
        Err(()) => {
            release_physical_lease(app, token, locked_now_ms);
            return Err(AbortReason::Permission);
        }
    };
    if !crate::run_store_work(|| {
        app.scoped_rooms()
            .revalidate_scoped_attachment_permit(&permit)
    })
    .unwrap_or(false)
    {
        release_physical_lease(app, token, final_now_ms);
        return Err(AbortReason::Permission);
    }
    if class == ServeClass::Policy {
        if let Err(reason) = require_policy_admission(
            app,
            *signals.borrow(),
            active_policy_serves.load(Ordering::Acquire),
        ) {
            release_physical_lease(app, token, final_now_ms);
            return Err(reason);
        }
        active_policy_serves.fetch_add(1, Ordering::AcqRel);
    }
    Ok(ServeAdmission {
        content_id: Some(permit.content_id),
        hash: permit.ciphertext_blob_hash,
        class,
        authorized_peer_account_id: Some(permit.requester_account_id),
        scoped: Some(Arc::new(ScopedTransferAuthority::new(permit))),
        dm: None,
        durable: DurableServeLease::ScopedAttachment(token),
        _blob: blob,
        active_policy_serves,
    })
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
    let (_, decision) = crate::run_store_work(|| {
        evaluate_content_resource_runtime(app, signals, active_policy_serves)
    })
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
    // Reads the store: run as store work, never inline on a serving worker.
    let validate_request = || {
        crate::run_store_work(|| {
            if request.lifetime.is_cancelled()
                || request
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
    let mut signals_closed = false;
    loop {
        let current_signals = *signals.borrow_and_update();
        let (policy, decision) = crate::run_store_work(|| {
            evaluate_content_resource_runtime(
                app,
                current_signals,
                active_policy_serves
                    .load(Ordering::Acquire)
                    .saturating_sub(1),
            )
        })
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
            let (current, decision) = crate::run_store_work(|| {
                evaluate_content_resource_runtime(
                    app,
                    current_signals,
                    active_policy_serves
                        .load(Ordering::Acquire)
                        .saturating_sub(1),
                )
            })
            .map_err(|_| AbortReason::Permission)?;
            if decision != ContentResourceDecision::Allowed {
                return Err(policy_abort(decision));
            }
            if current.revision != policy.revision {
                continue;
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
        room_sync_failure: None,
        byte_count,
        provider_detail: Some(LocalDiagnosticProviderDetail {
            content_id_prefix: content_id.map(|content_id| prefix(content_id.as_bytes())),
            ciphertext_hash_prefix: prefix(hash.as_bytes()),
            endpoint_id_prefix,
            authorized_peer_account_id,
        }),
        stream_detail: None,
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
        ContentResourceDecision::Allowed
        | ContentResourceDecision::Paused
        | ContentResourceDecision::BandwidthLimit
        | ContentResourceDecision::NetworkConstrained
        | ContentResourceDecision::BatteryConstrained
        | ContentResourceDecision::ServeConcurrencyLimit => AbortReason::RateLimited,
    }
}

fn system_now_ms() -> Result<u64, ()> {
    hub_core::time::unix_now_ms().map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        ids::{CiphertextBlobHash, ContentId},
        room_scoped_control::RoomChannelAccessGrantee,
    };
    use hub_store::{ContentPinOwnerId, ContentPinReason, ContentPinReference};

    use crate::scoped_room::test_support::space_scope_operations_for_tests;

    #[tokio::test]
    async fn completed_serve_holders_are_reaped_without_shutdown() {
        let mut holders = JoinSet::new();
        let (done, finished) = tokio::sync::oneshot::channel();
        holders.spawn(async move {
            let _ = done.send(());
        });
        finished.await.unwrap();
        reap_completed_tasks(&mut holders);
        assert!(holders.is_empty());
    }

    #[tokio::test]
    async fn pacing_workers_are_bounded_and_completed_workers_free_capacity() {
        let mut pacing = JoinSet::new();
        let (release, wait) = tokio::sync::oneshot::channel();
        let (done, finished) = tokio::sync::oneshot::channel();
        pacing.spawn(async move {
            let _ = wait.await;
            let _ = done.send(());
        });
        for _ in 1..MAX_PENDING_THROTTLES {
            pacing.spawn(std::future::pending());
        }
        assert!(!pacing_has_capacity(&mut pacing));
        release.send(()).unwrap();
        finished.await.unwrap();
        assert!(pacing_has_capacity(&mut pacing));
        assert_eq!(pacing.len(), MAX_PENDING_THROTTLES - 1);
        pacing.abort_all();
        while pacing.join_next().await.is_some() {}
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_copy_throttle_is_cancelled_without_waiting_for_its_budget() {
        let fixture = setup_scoped_attachment_fixture().await;
        change_policy(&fixture, |policy| policy.max_upload_bytes_per_second = 1);
        let cancel = CancellationToken::new();
        let worker_cancel = cancel.child_token();
        let app = Arc::clone(&fixture.app);
        let signals = allowed_signals();
        let started = Instant::now();
        let worker = tokio::spawn(async move {
            cancellable_throttle(
                &worker_cancel,
                throttle(
                    &app,
                    signals,
                    Arc::new(AtomicU16::new(1)),
                    Some(ActiveRequest {
                        class: ServeClass::Policy,
                        scoped: None,
                        dm: None,
                        lifetime: Arc::new(CancellationToken::new()),
                        chunk_charge: None,
                    }),
                    100,
                    Arc::new(BandwidthPacer::new()),
                ),
            )
            .await
        });
        tokio::task::yield_now().await;
        assert!(!worker.is_finished());
        cancel.cancel();
        assert_eq!(worker.await.unwrap(), Err(AbortReason::RateLimited));
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test]
    async fn slow_policy_throttles_do_not_block_direct_serves_or_provider_shutdown() {
        use iroh_blobs::provider::events::{ClientConnected, RequestReceived, Throttle};

        let fixture = setup_scoped_attachment_fixture().await;
        make_copy(&fixture);
        change_policy(&fixture, |policy| policy.max_upload_bytes_per_second = 1);
        let endpoint_id = fixture.endpoint_id();
        let peer = iroh::EndpointId::from_bytes(endpoint_id.as_bytes()).unwrap();
        reserve_fixture_permit(&fixture, fixture.account_id, endpoint_id);
        let (messages, receiver) = tokio::sync::mpsc::channel(EVENT_CAPACITY);
        let cancel = CancellationToken::new();
        let dm_context = DmServeContext::install(
            Arc::clone(&fixture.app),
            fixture.account_id,
            fixture
                .unlocked
                .duplicate()
                .unwrap()
                .into_shared_signing_device(),
            endpoint_id,
        );
        let runtime = tokio::spawn(run(
            Arc::clone(&fixture.app),
            fixture.account_id,
            dm_context,
            fixture.blobs.clone(),
            allowed_signals(),
            receiver,
            cancel.child_token(),
        ));
        let (reply, received) = tokio::sync::oneshot::channel();
        messages
            .send(ProviderMessage::ClientConnected(
                (
                    ClientConnected {
                        connection_id: 1,
                        endpoint_id: Some(peer),
                    },
                    reply,
                )
                    .into(),
            ))
            .await
            .unwrap();
        received.await.unwrap().unwrap();
        let (updates, update_receiver) = tokio::sync::mpsc::channel(4);
        let (reply, received) = tokio::sync::oneshot::channel();
        messages
            .send(ProviderMessage::GetRequestReceived(
                (
                    RequestReceived {
                        connection_id: 1,
                        request_id: 1,
                        request: whole_blob_get_request(fixture.reference.ciphertext_blob_hash),
                    },
                    reply,
                    update_receiver,
                )
                    .into(),
            ))
            .await
            .unwrap();
        received.await.unwrap().unwrap();
        let mut pending_replies = Vec::new();
        for _ in 0..MAX_PENDING_THROTTLES {
            let (reply, received) = tokio::sync::oneshot::channel();
            messages
                .send(ProviderMessage::Throttle(
                    (
                        Throttle {
                            connection_id: 1,
                            request_id: 1,
                            size: 100,
                        },
                        reply,
                    )
                        .into(),
                ))
                .await
                .unwrap();
            pending_replies.push(received);
        }
        let (reply, received) = tokio::sync::oneshot::channel();
        messages
            .send(ProviderMessage::Throttle(
                (
                    Throttle {
                        connection_id: 1,
                        request_id: 1,
                        size: 100,
                    },
                    reply,
                )
                    .into(),
            ))
            .await
            .unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), received)
                .await
                .unwrap()
                .unwrap(),
            Err(AbortReason::RateLimited)
        );
        // The same blob is now an own upload for the next independent GET.
        fixture
            .app
            .store()
            .physical_blobs()
            .add_owner(
                PhysicalBlobKey::from_bytes(*fixture.reference.ciphertext_blob_hash.as_bytes()),
                fixture.reference.ciphertext_bytes,
                hub_store::PhysicalBlobOwner {
                    kind: PhysicalBlobOwnerKind::ScopedAttachment(fixture.reference.content_id),
                },
                system_now_ms().unwrap(),
            )
            .unwrap();
        reserve_fixture_permit(&fixture, fixture.account_id, endpoint_id);
        let (direct_updates, update_receiver) = tokio::sync::mpsc::channel(4);
        let (reply, received) = tokio::sync::oneshot::channel();
        let direct_started = std::time::Instant::now();
        messages
            .send(ProviderMessage::GetRequestReceived(
                (
                    RequestReceived {
                        connection_id: 1,
                        request_id: 2,
                        request: whole_blob_get_request(fixture.reference.ciphertext_blob_hash),
                    },
                    reply,
                    update_receiver,
                )
                    .into(),
            ))
            .await
            .unwrap();
        // The blob store runs disk I/O on its own actor. Use a real clock:
        // paused Tokio time can jump to this timeout before that actor runs.
        tokio::time::timeout(Duration::from_secs(1), received)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        println!(
            "Direct GET admission while Policy pacing is full: {:?}",
            direct_started.elapsed()
        );
        let (reply, received) = tokio::sync::oneshot::channel();
        messages
            .send(ProviderMessage::Throttle(
                (
                    Throttle {
                        connection_id: 1,
                        request_id: 2,
                        size: 100,
                    },
                    reply,
                )
                    .into(),
            ))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), received)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(pending_replies.iter_mut().all(|reply| matches!(
            reply.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        )));
        cancel.cancel();
        tokio::time::timeout(Duration::from_secs(1), runtime)
            .await
            .unwrap()
            .unwrap();
        for reply in pending_replies {
            assert_eq!(reply.await.unwrap(), Err(AbortReason::RateLimited));
        }
        drop((updates, direct_updates));
    }

    /// Sends one GET of the fixture's attachment to a provider loop; the
    /// update sender is kept so the request stays open.
    async fn send_get(
        messages: &tokio::sync::mpsc::Sender<ProviderMessage>,
        fixture: &ScopedAttachmentFixture,
        request_id: u64,
    ) -> (
        tokio::sync::oneshot::Receiver<Result<(), AbortReason>>,
        tokio::sync::mpsc::Sender<RequestUpdate>,
    ) {
        use iroh_blobs::provider::events::RequestReceived;
        let (updates, update_receiver) = tokio::sync::mpsc::channel(4);
        let (reply, received) = tokio::sync::oneshot::channel();
        messages
            .send(ProviderMessage::GetRequestReceived(
                (
                    RequestReceived {
                        connection_id: 1,
                        request_id,
                        request: whole_blob_get_request(fixture.reference.ciphertext_blob_hash),
                    },
                    reply,
                    update_receiver,
                )
                    .into(),
            ))
            .await
            .unwrap();
        (received, updates)
    }

    /// Bot swarm bug 6: a device whose own fetch waited on the store under
    /// the blob barrier stopped serving. Its provider loop awaited the next
    /// GET's admission inline, so it stopped answering the throttle of the
    /// transfer already running; that transfer kept its store lease, the
    /// fetch's store write waited for the lease, and nothing moved until the
    /// fetch was dropped. Now a running transfer is answered while another
    /// GET's admission waits on the store, and that admission is refused at
    /// its deadline instead of holding anything.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_running_transfer_is_answered_while_another_admission_waits_on_the_store() {
        use iroh_blobs::provider::events::{ClientConnected, Throttle};

        let fixture = setup_scoped_attachment_fixture().await;
        let endpoint_id = fixture.endpoint_id();
        let peer = iroh::EndpointId::from_bytes(endpoint_id.as_bytes()).unwrap();
        let (messages, receiver) = tokio::sync::mpsc::channel(EVENT_CAPACITY);
        let cancel = CancellationToken::new();
        let dm_context = DmServeContext::install(
            Arc::clone(&fixture.app),
            fixture.account_id,
            fixture
                .unlocked
                .duplicate()
                .unwrap()
                .into_shared_signing_device(),
            endpoint_id,
        );
        let runtime = tokio::spawn(run(
            Arc::clone(&fixture.app),
            fixture.account_id,
            dm_context,
            fixture.blobs.clone(),
            allowed_signals(),
            receiver,
            cancel.child_token(),
        ));
        let (reply, received) = tokio::sync::oneshot::channel();
        messages
            .send(ProviderMessage::ClientConnected(
                (
                    ClientConnected {
                        connection_id: 1,
                        endpoint_id: Some(peer),
                    },
                    reply,
                )
                    .into(),
            ))
            .await
            .unwrap();
        received.await.unwrap().unwrap();
        let prompt = Duration::from_secs(2);

        reserve_fixture_permit(&fixture, fixture.account_id, endpoint_id);
        let (admitted, running_updates) = send_get(&messages, &fixture, 1).await;
        tokio::time::timeout(prompt, admitted)
            .await
            .expect("the first GET is admitted")
            .unwrap()
            .unwrap();

        // A fetch on this device now holds the blob barrier, as a fetch's
        // persist does while its store write waits.
        let barrier = fixture.app.acquire_physical_blob_operation().await;
        reserve_fixture_permit(&fixture, fixture.account_id, endpoint_id);
        let waiting_started = std::time::Instant::now();
        let (waiting, waiting_updates) = send_get(&messages, &fixture, 2).await;

        // The running transfer's next chunk is answered at once.
        let (reply, received) = tokio::sync::oneshot::channel();
        messages
            .send(ProviderMessage::Throttle(
                (
                    Throttle {
                        connection_id: 1,
                        request_id: 1,
                        size: 100,
                    },
                    reply,
                )
                    .into(),
            ))
            .await
            .unwrap();
        tokio::time::timeout(prompt, received)
            .await
            .expect("a running transfer must be answered while an admission waits")
            .unwrap()
            .unwrap();

        // The waiting admission is refused at its deadline, not held.
        let refused = tokio::time::timeout(ADMISSION_DEADLINE + prompt, waiting)
            .await
            .expect("an admission waiting on the store must end at its deadline")
            .unwrap();
        assert_eq!(refused, Err(AbortReason::RateLimited));
        assert!(waiting_started.elapsed() >= ADMISSION_DEADLINE);

        // Once the store is free the late admission finishes in the
        // background, spending its permit and releasing what it took, and
        // serving goes on.
        drop(barrier);
        // A permit for the same GET can be reserved again once the late
        // admission spent the one it was sent with.
        tokio::time::timeout(prompt, async {
            while !try_reserve_fixture_permit(&fixture, fixture.account_id, endpoint_id) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the late admission finishes once the store is free");
        let (admitted, next_updates) = send_get(&messages, &fixture, 3).await;
        tokio::time::timeout(prompt, admitted)
            .await
            .expect("serving goes on")
            .unwrap()
            .unwrap();

        cancel.cancel();
        tokio::time::timeout(prompt, runtime)
            .await
            .expect("the provider stops promptly")
            .unwrap();
        drop((running_updates, waiting_updates, next_updates));
    }

    /// App-content #6: one endpoint holds at most its share of the admission slots, the
    /// others keep theirs, and a freed slot is that endpoint's again.
    #[test]
    fn one_endpoint_holds_at_most_its_share_of_admission_slots() {
        let admissions = Arc::new(Semaphore::new(MAX_CONCURRENT_ADMISSIONS));
        let endpoints = EndpointAdmissions::default();
        let flooding = Some(IrohEndpointId::from_bytes([1; 32]));
        let other = Some(IrohEndpointId::from_bytes([2; 32]));
        let mut held = (0..MAX_ENDPOINT_ADMISSIONS)
            .map(|_| AdmissionSlot::acquire(&admissions, &endpoints, flooding).unwrap())
            .collect::<Vec<_>>();
        assert!(AdmissionSlot::acquire(&admissions, &endpoints, flooding).is_none());
        let others = AdmissionSlot::acquire(&admissions, &endpoints, other).unwrap();
        assert_eq!(
            admissions.available_permits(),
            MAX_CONCURRENT_ADMISSIONS - usize::from(MAX_ENDPOINT_ADMISSIONS) - 1
        );
        held.pop();
        held.push(AdmissionSlot::acquire(&admissions, &endpoints, flooding).unwrap());
        drop((held, others));
        assert!(endpoints.lock().unwrap().is_empty());
        assert_eq!(admissions.available_permits(), MAX_CONCURRENT_ADMISSIONS);
    }

    #[test]
    fn content_direct_and_policy_classification_remain_distinct() {
        let record = |reason| ContentPinRecord {
            revision: 1,
            content_id: ContentId::from_bytes([23; 32]),
            hash: CiphertextBlobHash::from_bytes([24; 32]),
            ciphertext_bytes: 100,
            references: vec![ContentPinReference {
                owner_id: ContentPinOwnerId::from_bytes([25; 16]),
                reason,
                created_at_ms: 1,
                expires_at_ms: None,
                retain_until_ms: 1,
            }],
            retained_until_ms: 1,
            eligible_after_ms: None,
            last_used_at_ms: 1,
        };
        assert_eq!(
            serve_class(&record(ContentPinReason::OutgoingTransfer), 2),
            Some(ServeClass::Direct)
        );
        // A received DM file is served to the DM's own accounts too.
        assert_eq!(
            serve_class(&record(ContentPinReason::ReceivedCopy), 2),
            Some(ServeClass::Direct)
        );
        assert_eq!(
            serve_class(&record(ContentPinReason::Reseed), 2),
            Some(ServeClass::Policy)
        );
        assert_eq!(serve_class(&record(ContentPinReason::User), 2), None);
    }

    // -----------------------------------------------------------------
    // ADR 0055 plan slice S23c1, owner decision 21: the scoped-attachment
    // serve branch. `admit_get`/`admit_scoped_attachment_get` are private
    // functions in this same module, and `iroh_blobs::protocol::GetRequest::blob`
    // builds a well-formed whole-blob GET from a bare hash -- so every test
    // below calls the real admission decision directly, exactly as a real
    // `ProviderMessage::GetRequestReceived` would drive it, without opening
    // any real Iroh connection or running a full Blob transfer (the seam
    // the S23c1 task's own instructions point at).
    // -----------------------------------------------------------------

    /// One `HubApp` with a Space, a channel and one scoped attachment
    /// message already authored by its own local account -- the same
    /// device therefore always custodies the blob and is always a fully
    /// authorized member of its own channel, which is exactly what lets
    /// every test below use this one account as both the permit's
    /// `requester_account_id` and the device the serve branch itself runs
    /// as: these tests exercise `content_serve.rs`'s own serve-time
    /// mechanics (permit consumption, endpoint binding, revalidation), not
    /// the grant decision itself, which `scoped_room::sync_tests` already
    /// covers end-to-end over a real session.
    struct ScopedAttachmentFixture {
        _app_dir: tempfile::TempDir,
        _blobs_dir: tempfile::TempDir,
        _staging_dir: tempfile::TempDir,
        app: Arc<HubApp>,
        unlocked: crate::UnlockedLocalDevice,
        blobs: FilesystemBlobStore,
        account_id: AccountId,
        room_id: hub_core::ids::RoomId,
        channel_id: hub_core::ids::RoomChannelId,
        sent: crate::scoped_room::ScopedMessageSent,
        reference: crate::scoped_room::ScopedMessageAttachmentReference,
    }

    impl ScopedAttachmentFixture {
        fn device(&self) -> &hub_crypto::DeviceKeyBundle {
            self.unlocked.signing_device()
        }

        fn endpoint_id(&self) -> IrohEndpointId {
            self.app
                .activate_local_account()
                .unwrap()
                .unwrap()
                .iroh_endpoint_id()
        }
    }

    async fn setup_scoped_attachment_fixture() -> ScopedAttachmentFixture {
        let app_dir = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(app_dir.path())).unwrap());
        let vault_password = hub_crypto::VaultPassword::new("s23c1-content-serve");
        let outcome = app
            .create_account(crate::InitialVaultProtector::Password(&vault_password))
            .unwrap();
        let account_id = outcome.account().identity().account_id();
        let unlocked = app
            .unlock_local_device_password(&vault_password, 1)
            .unwrap();
        let device = unlocked.signing_device();

        let blobs_dir = tempfile::tempdir().unwrap();
        let blobs = FilesystemBlobStore::load(blobs_dir.path()).await.unwrap();
        let staging_dir = tempfile::tempdir().unwrap();

        let space = app
            .scoped_rooms()
            .create_space(device, "Space", 1_000)
            .unwrap();
        let room_id = space.room_id;
        let channel_id = app
            .scoped_rooms()
            .create_channel(device, room_id, "general", 1_010)
            .unwrap();
        app.scoped_rooms()
            .ensure_writer_lane(device, room_id, channel_id, 1_020)
            .unwrap();

        let source_dir = tempfile::tempdir().unwrap();
        let source_path = source_dir.path().join("attachment.bin");
        std::fs::write(
            &source_path,
            b"scoped attachment bytes for content_serve tests",
        )
        .unwrap();
        let attachment = crate::scoped_room::ScopedOutgoingAttachment {
            source_path,
            file_name: hub_core::content::ContentFileName::new("attachment.bin".to_owned())
                .unwrap(),
            media_type: hub_core::wire::ContentType::new("application/octet-stream".to_owned())
                .unwrap(),
        };
        let sent = app
            .scoped_rooms()
            .send_with_attachments(
                device,
                &blobs,
                room_id,
                channel_id,
                "a file",
                vec![attachment],
                staging_dir.path(),
                1_100,
            )
            .await
            .unwrap();

        let page = app
            .scoped_rooms()
            .messages(
                device,
                room_id,
                channel_id,
                crate::scoped_room::ScopedMessagePageRequest {
                    before: None,
                    limit: 10,
                },
            )
            .unwrap();
        let view = page
            .messages
            .iter()
            .find(|view| view.create_operation_id == sent.operation_id)
            .unwrap();
        let crate::scoped_room::ScopedMessageContent::Available { attachments, .. } = &view.content
        else {
            panic!("expected available content, got {:?}", view.content);
        };
        let reference = attachments.first().unwrap().clone();

        // The attachment is the local account's own upload, served as
        // `ServeClass::Direct` whatever the contribution settings say (test
        // round 1, T38), so every admission below succeeds or fails on its
        // permit alone unless a test turns it into a copy (`make_copy`).
        ScopedAttachmentFixture {
            _app_dir: app_dir,
            _blobs_dir: blobs_dir,
            _staging_dir: staging_dir,
            app,
            unlocked,
            blobs,
            account_id,
            room_id,
            channel_id,
            sent,
            reference,
        }
    }

    fn allowed_signals() -> watch::Receiver<ContentResourceSignals> {
        let (_tx, rx) = watch::channel(ContentResourceSignals {
            network: crate::ContentResourceCondition::Allowed,
            battery: crate::ContentResourceCondition::Allowed,
        });
        rx
    }

    fn policy_request() -> ActiveRequest {
        ActiveRequest {
            class: ServeClass::Policy,
            scoped: None,
            dm: None,
            lifetime: Arc::new(CancellationToken::new()),
            chunk_charge: None,
        }
    }

    fn live_signals() -> (
        watch::Sender<ContentResourceSignals>,
        watch::Receiver<ContentResourceSignals>,
    ) {
        watch::channel(*allowed_signals().borrow())
    }

    fn notify_policy_change(signals: &watch::Sender<ContentResourceSignals>) {
        let current = *signals.borrow();
        signals.send_replace(current);
    }

    fn spawn_test_throttle(
        app: Arc<HubApp>,
        signals: watch::Receiver<ContentResourceSignals>,
        active: Arc<AtomicU16>,
        request: ActiveRequest,
        pacer: Arc<BandwidthPacer>,
        bytes: u64,
    ) -> JoinHandle<Result<(), AbortReason>> {
        tokio::spawn(
            async move { throttle(&app, signals, active, Some(request), bytes, pacer).await },
        )
    }

    async fn wait_for_pacer(pacer: &BandwidthPacer, bytes: u128, rate: u64) {
        for _ in 0..100 {
            if pacer.charged_bytes().await == bytes && pacer.observed_rate().await == rate {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("pacing worker did not charge {bytes} bytes at rate {rate}");
    }

    #[tokio::test(start_paused = true)]
    async fn sleeping_copy_throttle_rejects_a_pause_before_budget_wake() {
        let fixture = setup_scoped_attachment_fixture().await;
        for mode in 0..3 {
            change_policy(&fixture, |policy| {
                policy.enabled = true;
                policy.paused = false;
                policy.max_upload_bytes_per_second = 1;
            });
            let (tx, rx) = live_signals();
            let pacer = Arc::new(BandwidthPacer::new());
            let worker = spawn_test_throttle(
                Arc::clone(&fixture.app),
                rx,
                Arc::new(AtomicU16::new(1)),
                policy_request(),
                Arc::clone(&pacer),
                100,
            );
            wait_for_pacer(&pacer, 100, 1).await;
            assert!(!worker.is_finished());
            let changed_at = Instant::now();
            change_policy(&fixture, |policy| match mode {
                0 => policy.paused = true,
                1 => policy.enabled = false,
                _ => policy.max_upload_bytes_per_second = 0,
            });
            notify_policy_change(&tx);
            let expected = if mode == 1 {
                AbortReason::Permission
            } else {
                AbortReason::RateLimited
            };
            assert_eq!(worker.await.unwrap(), Err(expected));
            assert_eq!(
                Instant::now(),
                changed_at,
                "policy denial must not wait for the budget"
            );
            assert_eq!(pacer.charged_bytes().await, 100);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn sleeping_copy_throttle_rejects_changed_metered_and_battery_signals() {
        let fixture = setup_scoped_attachment_fixture().await;
        change_policy(&fixture, |policy| policy.max_upload_bytes_per_second = 1);
        for network in [true, false] {
            let (tx, rx) = live_signals();
            let pacer = Arc::new(BandwidthPacer::new());
            let worker = spawn_test_throttle(
                Arc::clone(&fixture.app),
                rx,
                Arc::new(AtomicU16::new(1)),
                policy_request(),
                Arc::clone(&pacer),
                100,
            );
            wait_for_pacer(&pacer, 100, 1).await;
            let changed_at = Instant::now();
            let mut constrained = *tx.borrow();
            if network {
                constrained.network = crate::ContentResourceCondition::Constrained;
            } else {
                constrained.battery = crate::ContentResourceCondition::Constrained;
            }
            tx.send_replace(constrained);
            assert_eq!(worker.await.unwrap(), Err(AbortReason::RateLimited));
            assert_eq!(Instant::now(), changed_at);
            assert_eq!(pacer.charged_bytes().await, 100);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn sleeping_copy_throttle_repaces_a_nonzero_rate_downgrade() {
        let fixture = setup_scoped_attachment_fixture().await;
        change_policy(&fixture, |policy| policy.max_upload_bytes_per_second = 100);
        let (tx, rx) = live_signals();
        let pacer = Arc::new(BandwidthPacer::new());
        let worker = spawn_test_throttle(
            Arc::clone(&fixture.app),
            rx,
            Arc::new(AtomicU16::new(1)),
            policy_request(),
            Arc::clone(&pacer),
            100,
        );
        wait_for_pacer(&pacer, 100, 100).await;
        tokio::time::advance(Duration::from_millis(200)).await;
        change_policy(&fixture, |policy| policy.max_upload_bytes_per_second = 10);
        notify_policy_change(&tx);
        wait_for_pacer(&pacer, 100, 10).await;
        tokio::time::advance(Duration::from_millis(7_999)).await;
        assert!(
            !worker.is_finished(),
            "the remaining 80 bytes need eight seconds"
        );
        tokio::time::advance(Duration::from_millis(1)).await;
        assert_eq!(worker.await.unwrap(), Ok(()));
        assert_eq!(
            pacer.charged_bytes().await,
            100,
            "rate changes do not charge again"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn sleeping_copy_throttle_repaces_a_rate_increase_without_double_charging() {
        let fixture = setup_scoped_attachment_fixture().await;
        change_policy(&fixture, |policy| policy.max_upload_bytes_per_second = 10);
        let (tx, rx) = live_signals();
        let pacer = Arc::new(BandwidthPacer::new());
        let worker = spawn_test_throttle(
            Arc::clone(&fixture.app),
            rx,
            Arc::new(AtomicU16::new(1)),
            policy_request(),
            Arc::clone(&pacer),
            100,
        );
        wait_for_pacer(&pacer, 100, 10).await;
        tokio::time::advance(Duration::from_millis(200)).await;
        change_policy(&fixture, |policy| policy.max_upload_bytes_per_second = 100);
        notify_policy_change(&tx);
        wait_for_pacer(&pacer, 100, 100).await;
        tokio::time::advance(Duration::from_millis(979)).await;
        assert!(!worker.is_finished(), "the remaining 98 bytes need 980 ms");
        tokio::time::advance(Duration::from_millis(1)).await;
        assert_eq!(worker.await.unwrap(), Ok(()));
        assert_eq!(pacer.charged_bytes().await, 100);
    }

    #[tokio::test(start_paused = true)]
    async fn sleeping_copy_throttle_cancels_when_its_holder_ends_without_refunding_debt() {
        let fixture = setup_scoped_attachment_fixture().await;
        change_policy(&fixture, |policy| policy.max_upload_bytes_per_second = 10);
        let (_tx, rx) = live_signals();
        let pacer = Arc::new(BandwidthPacer::new());
        let request = policy_request();
        let lifetime = Arc::clone(&request.lifetime);
        let requests = ActiveRequests::default();
        requests.lock().await.insert((1, 1), request.clone());
        let first = spawn_test_throttle(
            Arc::clone(&fixture.app),
            rx.clone(),
            Arc::new(AtomicU16::new(2)),
            request,
            Arc::clone(&pacer),
            100,
        );
        wait_for_pacer(&pacer, 100, 10).await;
        let second = spawn_test_throttle(
            Arc::clone(&fixture.app),
            rx,
            Arc::new(AtomicU16::new(1)),
            policy_request(),
            Arc::clone(&pacer),
            100,
        );
        wait_for_pacer(&pacer, 200, 10).await;
        let removed_at = Instant::now();
        remove_active_request(&requests, (1, 1), &lifetime).await;
        assert_eq!(first.await.unwrap(), Err(AbortReason::Permission));
        assert_eq!(Instant::now(), removed_at);
        tokio::time::advance(Duration::from_millis(19_999)).await;
        assert!(
            !second.is_finished(),
            "the cancelled group still consumes aggregate bandwidth"
        );
        tokio::time::advance(Duration::from_millis(1)).await;
        assert_eq!(second.await.unwrap(), Ok(()));
        assert_eq!(pacer.charged_bytes().await, 200);
    }

    #[tokio::test(start_paused = true)]
    async fn cancelled_policy_work_charges_bytes_before_its_first_poll_denies_it() {
        let fixture = setup_scoped_attachment_fixture().await;
        change_policy(&fixture, |policy| policy.max_upload_bytes_per_second = 10);
        let (_tx, rx) = live_signals();
        let pacer = Arc::new(BandwidthPacer::new());
        let request = policy_request();
        request.lifetime.cancel();
        assert_eq!(
            throttle(
                &fixture.app,
                rx.clone(),
                Arc::new(AtomicU16::new(1)),
                Some(request),
                100,
                Arc::clone(&pacer)
            )
            .await,
            Err(AbortReason::Permission)
        );
        let worker = spawn_test_throttle(
            Arc::clone(&fixture.app),
            rx,
            Arc::new(AtomicU16::new(1)),
            policy_request(),
            Arc::clone(&pacer),
            100,
        );
        wait_for_pacer(&pacer, 200, 10).await;
        tokio::time::advance(Duration::from_millis(19_999)).await;
        assert!(!worker.is_finished());
        tokio::time::advance(Duration::from_millis(1)).await;
        assert_eq!(worker.await.unwrap(), Ok(()));
    }

    #[tokio::test(start_paused = true)]
    async fn old_holder_cleanup_does_not_remove_or_cancel_a_reused_request_key() {
        let requests = ActiveRequests::default();
        let old = policy_request();
        let current = policy_request();
        requests.lock().await.insert((1, 1), current.clone());
        remove_active_request(&requests, (1, 1), &old.lifetime).await;
        assert!(old.lifetime.is_cancelled());
        assert!(!current.lifetime.is_cancelled());
        assert!(requests.lock().await.contains_key(&(1, 1)));
        remove_active_request(&requests, (1, 1), &current.lifetime).await;
        assert!(current.lifetime.is_cancelled());
        assert!(requests.lock().await.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn sleeping_copy_throttle_uses_current_active_count() {
        let fixture = setup_scoped_attachment_fixture().await;
        change_policy(&fixture, |policy| policy.max_upload_bytes_per_second = 10);
        let (_tx, rx) = live_signals();
        let pacer = Arc::new(BandwidthPacer::new());
        let active = Arc::new(AtomicU16::new(1));
        let worker = spawn_test_throttle(
            Arc::clone(&fixture.app),
            rx,
            Arc::clone(&active),
            policy_request(),
            Arc::clone(&pacer),
            100,
        );
        wait_for_pacer(&pacer, 100, 10).await;
        active.store(3, Ordering::Release);
        tokio::time::advance(Duration::from_secs(10)).await;
        assert_eq!(worker.await.unwrap(), Err(AbortReason::RateLimited));
    }

    #[tokio::test(start_paused = true)]
    async fn sleeping_copy_throttle_rejects_a_revoke_before_budget_wake() {
        let fixture = setup_scoped_attachment_fixture().await;
        make_copy(&fixture);
        change_policy(&fixture, |policy| policy.max_upload_bytes_per_second = 1);
        let member = admit_member(&fixture);
        reserve_fixture_permit(&fixture, member.account_id, member.endpoint_id);
        let (_tx, rx) = live_signals();
        let active = Arc::new(AtomicU16::new(0));
        let admission = admit_get(
            &fixture.app,
            &fixture.blobs,
            &rx,
            Arc::clone(&active),
            Some(member.endpoint_id),
            &whole_blob_get_request(fixture.reference.ciphertext_blob_hash),
        )
        .await
        .unwrap();
        let pacer = Arc::new(BandwidthPacer::new());
        let worker = spawn_test_throttle(
            Arc::clone(&fixture.app),
            rx,
            active,
            admission.active_request(),
            Arc::clone(&pacer),
            100,
        );
        wait_for_pacer(&pacer, 100, 1).await;
        tokio::time::advance(SCOPED_REVALIDATE_INTERVAL + Duration::from_secs(1)).await;
        revoke_member_endpoint(&fixture, &member);
        assert!(!worker.is_finished());
        tokio::time::advance(Duration::from_secs(94)).await;
        assert_eq!(worker.await.unwrap(), Err(AbortReason::Permission));
        admission.release(&fixture.app).await;
    }

    fn whole_blob_get_request(hash: CiphertextBlobHash) -> iroh_blobs::protocol::GetRequest {
        iroh_blobs::protocol::GetRequest::blob(iroh_blobs::Hash::from_bytes(hash.into_bytes()))
    }

    /// Reserves a permit exactly as a scoped session's own grant path would
    /// (`scoped_room::attachment_permit::ScopedRoomUseCases::grant_scoped_attachment_permit`),
    /// using *real* wall-clock time -- `admit_get`/`admit_scoped_attachment_get`
    /// always read `SystemTime::now()` through this module's own
    /// `system_now_ms`, never a caller-supplied clock, so a permit reserved
    /// against any other time base (for example a small fixed test
    /// constant) would already read as expired the moment `consume` runs.
    fn reserve_fixture_permit(
        fixture: &ScopedAttachmentFixture,
        requester_account_id: AccountId,
        endpoint_id: IrohEndpointId,
    ) {
        assert!(
            try_reserve_fixture_permit(fixture, requester_account_id, endpoint_id),
            "reserve scoped attachment permit"
        );
    }

    /// [`reserve_fixture_permit`], answering whether the permit was reserved:
    /// `false` while one for the same GET is still unspent.
    fn try_reserve_fixture_permit(
        fixture: &ScopedAttachmentFixture,
        requester_account_id: AccountId,
        endpoint_id: IrohEndpointId,
    ) -> bool {
        let intent = hub_core::space_blob_get::SpaceBlobGetIntentV1::new(
            fixture.reference.ciphertext_blob_hash,
            vec![hub_core::space_blob_get::SpaceBlobChunkRange::new(0, None).unwrap()],
        )
        .unwrap();
        let authority = hub_net::ScopedAttachmentPermitAuthority {
            requester_account_id,
            requester_endpoint_id: endpoint_id,
            room_id: fixture.room_id,
            channel_id: Some(fixture.channel_id),
            origin_operation_id: fixture.reference.origin_operation_id,
            content_id: fixture.reference.content_id,
            ciphertext_blob_hash: fixture.reference.ciphertext_blob_hash,
            ciphertext_bytes: fixture.reference.ciphertext_bytes,
        };
        let now_ms = system_now_ms().expect("real wall clock is available");
        fixture
            .app
            .scoped_room_runtime
            .attachment_permits()
            .reserve(endpoint_id, intent, authority, now_ms, 15_000)
            .is_ok()
    }

    /// A second account admitted to the fixture's Space, entirely locally
    /// (`scoped_attachment_fetch_tests::bootstrap_mutual_membership`'s own
    /// steps). The fixture's channel is open -- a grant to everyone -- so the
    /// new member reads it with no grant of its own. The fixture's Space needs
    /// accepted current authority. Keep the real device/authority for revocation tests.
    struct AdmittedMember {
        _dir: tempfile::TempDir,
        app: Arc<HubApp>,
        unlocked: crate::UnlockedLocalDevice,
        account_id: AccountId,
        endpoint_id: IrohEndpointId,
    }

    fn admit_member(fixture: &ScopedAttachmentFixture) -> AdmittedMember {
        let member_dir = tempfile::tempdir().unwrap();
        let member_app = Arc::new(HubApp::open(Some(member_dir.path())).unwrap());
        let member_password = hub_crypto::VaultPassword::new("s23c1-content-serve-member");
        let outcome = member_app
            .create_account(crate::InitialVaultProtector::Password(&member_password))
            .unwrap();
        let member_identity = outcome.account().identity();
        let member_account_id = member_identity.account_id();
        let member_unlocked = member_app
            .unlock_local_device_password(&member_password, 1)
            .unwrap();
        let member_device = member_unlocked.signing_device();

        let room_id = fixture.room_id;
        let owner = fixture.app.scoped_rooms();
        let member = member_app.scoped_rooms();
        owner.register_account_authority(member.local_account_authority(room_id).unwrap());
        member.register_account_authority(owner.local_account_authority(room_id).unwrap());
        let ticket = owner
            .invite(fixture.device(), room_id, member_account_id, 1_140)
            .unwrap();
        let space_operations =
            space_scope_operations_for_tests(fixture.app.store(), room_id).unwrap();
        member
            .import_operations(room_id, space_operations, Vec::new())
            .unwrap();
        let request = member.request_join(member_device, &ticket, 1_150).unwrap();
        let acceptance = member
            .accept_join(member_device, &ticket, request, 1_150)
            .unwrap();
        let report = owner
            .import_operations(room_id, vec![acceptance.clone()], Vec::new())
            .unwrap();
        assert!(report.admitted.contains(&acceptance.unsigned.operation_id));
        AdmittedMember {
            _dir: member_dir,
            app: member_app,
            unlocked: member_unlocked,
            account_id: member_account_id,
            endpoint_id: member_identity.iroh_endpoint_id(),
        }
    }

    fn revoke_member_endpoint(fixture: &ScopedAttachmentFixture, member: &AdmittedMember) {
        use hub_core::{
            governance::{DeviceAuthorizedPayload, GovernanceRefs},
            wire::WireVersion,
        };
        use hub_crypto::{VaultPassword, VaultRecordKind};
        let authority = member
            .app
            .scoped_rooms()
            .local_account_authority(fixture.room_id)
            .unwrap();
        let highest = authority
            .governance()
            .reduction()
            .accepted
            .iter()
            .map(|operation| operation.logical_height)
            .max()
            .unwrap();
        let root = member
            .app
            .store()
            .vault()
            .unlock_root_password(
                hub_store::VaultKey::new(member.account_id, VaultRecordKind::Root),
                &VaultPassword::new("s23c1-content-serve-member"),
                system_now_ms().unwrap(),
            )
            .unwrap();
        let replacement = hub_crypto::DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let addition = root
            .root()
            .authorize_device_payload(
                DeviceAuthorizedPayload {
                    version: WireVersion::new(),
                    device_id: replacement.device_id(),
                    device_generation: replacement.generation(),
                    signing_public_key: replacement.signing_key().public_key(),
                    encryption_public_key: replacement.encryption_key().public_key(),
                    iroh_endpoint_id: IrohEndpointId::from_bytes([0xf4; 32]),
                    mailbox_inbox_id: authority.governance().reduction().mailbox_inbox_id.unwrap(),
                },
                authority
                    .current_manifest()
                    .id_body
                    .governance_heads
                    .clone(),
                highest + 1,
            )
            .unwrap();
        let device = member.unlocked.signing_device();
        let revoke = root
            .root()
            .revoke_device(
                device.device_id(),
                device.generation(),
                0,
                None,
                GovernanceRefs::new(vec![addition.unsigned.governance_op_id]).unwrap(),
                highest + 2,
            )
            .unwrap();
        root.lock();
        let mut operations = authority.governance_envelopes().to_vec();
        operations.extend([addition, revoke]);
        let closure =
            hub_viewbase::ValidatedGovernanceClosure::validate(member.account_id, operations)
                .unwrap();
        let revoked = hub_room::AcceptedRoomAccountAuthority::new(
            fixture.room_id,
            member.account_id,
            closure.manifest_authority_commitment().clone(),
            closure.operations().to_vec(),
            Vec::new(),
        )
        .unwrap();
        fixture
            .app
            .scoped_rooms()
            .register_account_authority(Arc::new(revoked));
    }

    #[tokio::test(start_paused = true)]
    async fn scoped_attachment_transfer_rejects_a_requester_endpoint_revoked_after_admission() {
        let fixture = setup_scoped_attachment_fixture().await;
        let member = admit_member(&fixture);
        reserve_fixture_permit(&fixture, member.account_id, member.endpoint_id);
        let signals = allowed_signals();
        let request = whole_blob_get_request(fixture.reference.ciphertext_blob_hash);
        let admission = admit_get(
            &fixture.app,
            &fixture.blobs,
            &signals,
            Arc::new(AtomicU16::new(0)),
            Some(member.endpoint_id),
            &request,
        )
        .await
        .expect("current member endpoint admitted");
        let cursor = Arc::new(BandwidthPacer::new());
        tokio::time::advance(SCOPED_REVALIDATE_INTERVAL).await;
        assert_eq!(
            throttle(
                &fixture.app,
                signals.clone(),
                Arc::new(AtomicU16::new(0)),
                Some(admission.active_request()),
                16 * 1024,
                Arc::clone(&cursor)
            )
            .await,
            Ok(())
        );
        revoke_member_endpoint(&fixture, &member);
        // No other scope/custody/current-reference changed: the endpoint alone loses authority.
        assert!(
            fixture
                .app
                .scoped_rooms()
                .channel_access_grants(fixture.room_id, fixture.channel_id)
                .unwrap()
                .iter()
                .any(|(_, (grantee, _))| *grantee == RoomChannelAccessGrantee::Everyone)
        );
        tokio::time::advance(SCOPED_REVALIDATE_INTERVAL).await;
        assert_eq!(
            throttle(
                &fixture.app,
                signals.clone(),
                Arc::new(AtomicU16::new(0)),
                Some(admission.active_request()),
                16 * 1024,
                Arc::clone(&cursor)
            )
            .await,
            Err(AbortReason::Permission)
        );
        assert!(!admission.scoped.as_ref().unwrap().revalidate(&fixture.app));
        admission.release(&fixture.app).await;
    }

    #[tokio::test]
    async fn scoped_attachment_permit_for_an_unknown_requester_endpoint_is_refused() {
        let fixture = setup_scoped_attachment_fixture().await;
        let unknown = IrohEndpointId::from_bytes([0xf5; 32]);
        assert_ne!(unknown, fixture.endpoint_id());
        reserve_fixture_permit(&fixture, fixture.account_id, unknown);
        let result = admit_get(
            &fixture.app,
            &fixture.blobs,
            &allowed_signals(),
            Arc::new(AtomicU16::new(0)),
            Some(unknown),
            &whole_blob_get_request(fixture.reference.ciphertext_blob_hash),
        )
        .await;
        assert!(
            result.is_err(),
            "membership cannot authorize an unregistered endpoint"
        );
    }

    #[tokio::test]
    async fn scoped_attachment_permit_is_spent_exactly_once() {
        let fixture = setup_scoped_attachment_fixture().await;
        let endpoint_id = fixture.endpoint_id();
        reserve_fixture_permit(&fixture, fixture.account_id, endpoint_id);

        let signals = allowed_signals();
        let request = whole_blob_get_request(fixture.reference.ciphertext_blob_hash);

        let first = admit_get(
            &fixture.app,
            &fixture.blobs,
            &signals,
            Arc::new(AtomicU16::new(0)),
            Some(endpoint_id),
            &request,
        )
        .await
        .expect("first GET against a freshly reserved permit is admitted");
        assert_eq!(first.content_id(), Some(fixture.reference.content_id));
        first.release(&fixture.app).await;

        let second = admit_get(
            &fixture.app,
            &fixture.blobs,
            &signals,
            Arc::new(AtomicU16::new(0)),
            Some(endpoint_id),
            &request,
        )
        .await;
        assert!(
            second.is_err(),
            "the same permit must not admit a second GET"
        );
    }

    /// App-content #3: a GET finds its live pin through the blob's owner rows, not a scan of
    /// every pin: an expired reference is not live, and two live pins on one blob conflict.
    #[test]
    fn exact_live_pin_reads_the_blob_owners() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let hash = CiphertextBlobHash::from_bytes([3; 32]);
        let pin = |content: u8, expires_at_ms| {
            app.store()
                .content_pins()
                .add_reference(
                    ContentId::from_bytes([content; 32]),
                    hash,
                    64,
                    hub_store::ContentPinReference {
                        owner_id: hub_store::ContentPinOwnerId::from_bytes([content; 16]),
                        reason: hub_store::ContentPinReason::User,
                        created_at_ms: 1,
                        expires_at_ms,
                        retain_until_ms: 1,
                    },
                    1,
                )
                .unwrap();
        };
        assert_eq!(find_exact_live_pin(&app, hash, 10).unwrap(), None);
        pin(1, Some(5));
        assert_eq!(find_exact_live_pin(&app, hash, 10).unwrap(), None);
        pin(2, None);
        let live = find_exact_live_pin(&app, hash, 10).unwrap().unwrap();
        assert_eq!(live.content_id, ContentId::from_bytes([2; 32]));
        pin(4, None);
        assert!(matches!(
            find_exact_live_pin(&app, hash, 10),
            Err(hub_store::ContentPinStoreError::BindingConflict)
        ));
    }

    #[tokio::test]
    async fn committed_upload_missing_completion_pin_repairs_only_after_current_get_authority() {
        for deleted in [false, true] {
            let fixture = setup_scoped_attachment_fixture().await;
            let pin = ScopedAttachmentPin {
                content_id: fixture.reference.content_id,
                hash: fixture.reference.ciphertext_blob_hash,
            };
            let physical = hub_net::PhysicalBlobHash::from_bytes(*pin.hash.as_bytes());
            let key = PhysicalBlobKey::from_bytes(*pin.hash.as_bytes());
            let original_owners = fixture
                .app
                .store()
                .physical_blobs()
                .owners(key, hub_store::MAX_PHYSICAL_BLOB_OWNERS)
                .unwrap();
            assert!(!original_owners.is_empty());
            // Reproduce the durable state left by cancelled pin completion:
            // exact committed origin/custody, no named pin or staging TempTag.
            assert!(
                fixture
                    .blobs
                    .remove_scoped_attachment_pin_if_hash(pin)
                    .await
                    .unwrap()
            );
            assert!(
                fixture
                    .blobs
                    .physical_pins_for_hash(physical)
                    .await
                    .unwrap()
                    .is_empty()
            );
            let endpoint = fixture.endpoint_id();
            reserve_fixture_permit(&fixture, fixture.account_id, endpoint);
            if deleted {
                fixture
                    .app
                    .scoped_rooms()
                    .delete_message(
                        fixture.device(),
                        fixture.room_id,
                        fixture.channel_id,
                        fixture.sent.operation_id,
                        1200,
                    )
                    .unwrap();
            }
            let result = admit_get(
                &fixture.app,
                &fixture.blobs,
                &allowed_signals(),
                Arc::new(AtomicU16::new(0)),
                Some(endpoint),
                &whole_blob_get_request(pin.hash),
            )
            .await;
            if deleted {
                assert!(
                    result.is_err(),
                    "stale authorization cannot repair or expose upload bytes"
                );
                assert!(
                    fixture
                        .blobs
                        .physical_pins_for_hash(physical)
                        .await
                        .unwrap()
                        .is_empty()
                );
            } else {
                let admission = result.expect("current exact permit repairs the local pin");
                assert_eq!(admission.content_id(), Some(pin.content_id));
                admission.release(&fixture.app).await;
                assert_eq!(
                    fixture
                        .blobs
                        .physical_pins_for_hash(physical)
                        .await
                        .unwrap(),
                    vec![hub_net::PhysicalBlobPin::ScopedAttachment(pin.content_id)]
                );
            }
            assert_eq!(
                fixture
                    .app
                    .store()
                    .physical_blobs()
                    .owners(key, hub_store::MAX_PHYSICAL_BLOB_OWNERS)
                    .unwrap(),
                original_owners,
                "completion recovery or refusal never disowns committed originals"
            );
        }
    }

    #[tokio::test]
    async fn scoped_attachment_get_without_a_permit_is_refused() {
        let fixture = setup_scoped_attachment_fixture().await;
        let endpoint_id = IrohEndpointId::from_bytes([0xa3; 32]);
        // Deliberately never reserved.

        let signals = allowed_signals();
        let request = whole_blob_get_request(fixture.reference.ciphertext_blob_hash);

        let admission = admit_get(
            &fixture.app,
            &fixture.blobs,
            &signals,
            Arc::new(AtomicU16::new(0)),
            Some(endpoint_id),
            &request,
        )
        .await;
        assert!(
            admission.is_err(),
            "a GET with no reserved permit must be refused"
        );
    }

    #[tokio::test]
    async fn scoped_attachment_get_rejects_an_old_reference_hidden_by_from_grant() {
        let fixture = setup_scoped_attachment_fixture().await;
        fixture
            .app
            .scoped_rooms()
            .set_history_policy(
                fixture.device(),
                fixture.room_id,
                hub_core::room_permissions::RoomHistoryEntitlement::FROM_GRANT,
                1130,
            )
            .unwrap();
        let member = admit_member(&fixture);
        // Simulate a permit issued by an older provider implementation. GET
        // revalidation must reject it even though the old reference is live,
        // its ciphertext is custodied, and both readers still share its epoch.
        reserve_fixture_permit(&fixture, member.account_id, member.endpoint_id);
        let admission = admit_get(
            &fixture.app,
            &fixture.blobs,
            &allowed_signals(),
            Arc::new(AtomicU16::new(0)),
            Some(member.endpoint_id),
            &whole_blob_get_request(fixture.reference.ciphertext_blob_hash),
        )
        .await;
        assert!(
            admission.is_err(),
            "current channel access cannot bypass requester history at Blob GET"
        );
    }

    #[tokio::test]
    async fn scoped_attachment_get_from_a_different_endpoint_is_refused() {
        let fixture = setup_scoped_attachment_fixture().await;
        let granted_endpoint_id = fixture.endpoint_id();
        let other_endpoint_id = IrohEndpointId::from_bytes([0xa5; 32]);
        reserve_fixture_permit(&fixture, fixture.account_id, granted_endpoint_id);

        let signals = allowed_signals();
        let request = whole_blob_get_request(fixture.reference.ciphertext_blob_hash);

        let admission = admit_get(
            &fixture.app,
            &fixture.blobs,
            &signals,
            Arc::new(AtomicU16::new(0)),
            Some(other_endpoint_id),
            &request,
        )
        .await;
        assert!(
            admission.is_err(),
            "a GET from an endpoint other than the one the permit was bound to must be refused"
        );

        // The permit is still outstanding under its own endpoint: the
        // rejected attempt above must not have consumed it.
        let admission = admit_get(
            &fixture.app,
            &fixture.blobs,
            &signals,
            Arc::new(AtomicU16::new(0)),
            Some(granted_endpoint_id),
            &request,
        )
        .await
        .expect("the permit's own bound endpoint can still spend it");
        admission.release(&fixture.app).await;
    }

    #[tokio::test]
    async fn scoped_attachment_permit_for_a_deleted_attachment_is_refused_at_serve_time() {
        let fixture = setup_scoped_attachment_fixture().await;
        let endpoint_id = fixture.endpoint_id();
        reserve_fixture_permit(&fixture, fixture.account_id, endpoint_id);

        // The message the permit's own origin depends on is deleted *after*
        // the permit was reserved, inside its 15s TTL window -- exactly the
        // race `admit_scoped_attachment_get`'s own revalidation exists to
        // catch.
        fixture
            .app
            .scoped_rooms()
            .delete_message(
                fixture.device(),
                fixture.room_id,
                fixture.channel_id,
                fixture.sent.operation_id,
                1_200,
            )
            .expect("delete the attachment's own referencing message");

        let signals = allowed_signals();
        let request = whole_blob_get_request(fixture.reference.ciphertext_blob_hash);

        let admission = admit_get(
            &fixture.app,
            &fixture.blobs,
            &signals,
            Arc::new(AtomicU16::new(0)),
            Some(endpoint_id),
            &request,
        )
        .await;
        assert!(
            admission.is_err(),
            "a permit whose attachment was deleted inside its own TTL must be refused at serve time"
        );
    }

    /// A transfer admitted under a permit does not outlive the authority the
    /// permit stood for: once its member's channel access is revoked (here the
    /// open channel's grant to everyone, the only grant that reaches the
    /// member), the throttle hook (the error that aborts an iroh-blobs send)
    /// and the lease heartbeat's own check both reject it.
    #[tokio::test(start_paused = true)]
    async fn scoped_attachment_transfer_is_rejected_when_channel_access_is_revoked_after_admission()
    {
        let fixture = setup_scoped_attachment_fixture().await;
        let member = admit_member(&fixture);
        let member_account_id = member.account_id;
        let endpoint_id = member.endpoint_id;
        reserve_fixture_permit(&fixture, member_account_id, endpoint_id);

        let signals = allowed_signals();
        let request = whole_blob_get_request(fixture.reference.ciphertext_blob_hash);
        let admission = admit_get(
            &fixture.app,
            &fixture.blobs,
            &signals,
            Arc::new(AtomicU16::new(0)),
            Some(endpoint_id),
            &request,
        )
        .await
        .expect("a member with channel access is admitted");
        assert_eq!(
            admission.authorized_peer_account_id(),
            Some(member_account_id)
        );

        // One chunk group goes out; `Direct` transfers are otherwise never
        // throttled.
        let bandwidth_cursor = Arc::new(BandwidthPacer::new());
        let throttle_once = || {
            throttle(
                &fixture.app,
                signals.clone(),
                Arc::new(AtomicU16::new(0)),
                Some(admission.active_request()),
                16 * 1_024,
                Arc::clone(&bandwidth_cursor),
            )
        };

        // While the member keeps its access the transfer goes on, checked
        // afresh once an interval has passed.
        tokio::time::advance(SCOPED_REVALIDATE_INTERVAL).await;
        assert_eq!(throttle_once().await, Ok(()));

        let grant_to_everyone = fixture
            .app
            .scoped_rooms()
            .channel_access_grants(fixture.room_id, fixture.channel_id)
            .expect("the owner reads its channel's access list")
            .into_iter()
            .find(|(_, (grantee, _))| *grantee == RoomChannelAccessGrantee::Everyone)
            .map(|(grant_operation_id, _)| grant_operation_id)
            .expect("an open channel carries a grant to everyone");
        fixture
            .app
            .scoped_rooms()
            .revoke_channel_access(
                fixture.device(),
                fixture.room_id,
                fixture.channel_id,
                grant_to_everyone,
                1_300,
            )
            .expect("the owner revokes the member's channel access");

        // Within an interval of the last check the hook does not read the
        // store again, however many chunk groups follow.
        assert_eq!(throttle_once().await, Ok(()));
        tokio::time::advance(SCOPED_REVALIDATE_INTERVAL).await;
        assert_eq!(
            throttle_once().await,
            Err(AbortReason::Permission),
            "a revoked member's send must be aborted through the throttle hook"
        );
        assert!(
            !admission
                .scoped
                .as_ref()
                .expect("a scoped attachment admission keeps its permit")
                .revalidate(&fixture.app),
            "the lease heartbeat must find the permit no longer holds"
        );

        admission.release(&fixture.app).await;
    }

    // -----------------------------------------------------------------
    // Test round 1, T38: the contribution settings govern serving a copy
    // of another account's attachment, never the local account's own.
    // -----------------------------------------------------------------

    /// Turns the fixture's own upload into a copy of another account's: the
    /// custody a download of it installs.
    fn make_copy(fixture: &ScopedAttachmentFixture) {
        let key = PhysicalBlobKey::from_bytes(*fixture.reference.ciphertext_blob_hash.as_bytes());
        let bytes = fixture.reference.ciphertext_bytes;
        let content_id = fixture.reference.content_id;
        let now_ms = system_now_ms().expect("real wall clock is available");
        let blobs = fixture.app.store().physical_blobs();
        let owner = |kind| hub_store::PhysicalBlobOwner { kind };
        blobs
            .add_owner(
                key,
                bytes,
                owner(PhysicalBlobOwnerKind::ScopedAttachmentCopy(content_id)),
                now_ms,
            )
            .unwrap();
        blobs
            .remove_owner(
                key,
                bytes,
                &owner(PhysicalBlobOwnerKind::ScopedAttachment(content_id)),
                now_ms,
            )
            .unwrap();
    }

    fn change_policy(
        fixture: &ScopedAttachmentFixture,
        change: impl FnOnce(&mut hub_store::ContentResourcePolicy),
    ) {
        let current = fixture.app.store().content_resource_policy().get().unwrap();
        let mut policy = current.policy;
        change(&mut policy);
        crate::replace_content_resource_policy(&fixture.app, current.revision, policy).unwrap();
    }

    fn signals(
        network: crate::ContentResourceCondition,
        battery: crate::ContentResourceCondition,
    ) -> watch::Receiver<ContentResourceSignals> {
        let (_tx, rx) = watch::channel(ContentResourceSignals { network, battery });
        rx
    }

    async fn admit(
        fixture: &ScopedAttachmentFixture,
        signals: &watch::Receiver<ContentResourceSignals>,
        active: &Arc<AtomicU16>,
        endpoint_id: IrohEndpointId,
    ) -> Result<ServeAdmission, AbortReason> {
        admit_get(
            &fixture.app,
            &fixture.blobs,
            signals,
            Arc::clone(active),
            Some(endpoint_id),
            &whole_blob_get_request(fixture.reference.ciphertext_blob_hash),
        )
        .await
    }

    #[tokio::test]
    async fn a_copy_is_served_only_while_resharing_is_on_and_not_paused() {
        let fixture = setup_scoped_attachment_fixture().await;
        make_copy(&fixture);
        let endpoint_id = fixture.endpoint_id();
        reserve_fixture_permit(&fixture, fixture.account_id, endpoint_id);
        let signals = allowed_signals();
        let active = Arc::new(AtomicU16::new(0));

        change_policy(&fixture, |policy| policy.enabled = false);
        let refused = admit(&fixture, &signals, &active, endpoint_id).await;
        assert_eq!(refused.err(), Some(AbortReason::Permission));

        change_policy(&fixture, |policy| {
            policy.enabled = true;
            policy.paused = true;
        });
        let refused = admit(&fixture, &signals, &active, endpoint_id).await;
        assert_eq!(refused.err(), Some(AbortReason::RateLimited));

        // A refusal leaves the permit unspent: the same GET goes through once
        // resharing resumes, counted as one running copy serve.
        change_policy(&fixture, |policy| policy.paused = false);
        let admission = admit(&fixture, &signals, &active, endpoint_id)
            .await
            .expect("a copy is served while resharing is on");
        assert_eq!(admission.class, ServeClass::Policy);
        assert_eq!(active.load(Ordering::Acquire), 1);
        admission.release(&fixture.app).await;
        assert_eq!(active.load(Ordering::Acquire), 0);
    }

    #[tokio::test]
    async fn own_uploads_are_served_whatever_the_settings_say() {
        let fixture = setup_scoped_attachment_fixture().await;
        let endpoint_id = fixture.endpoint_id();
        reserve_fixture_permit(&fixture, fixture.account_id, endpoint_id);
        change_policy(&fixture, |policy| {
            policy.enabled = false;
            policy.paused = true;
            policy.max_serve_concurrency = 0;
            policy.max_upload_bytes_per_second = 0;
        });
        let signals = signals(
            crate::ContentResourceCondition::Constrained,
            crate::ContentResourceCondition::Constrained,
        );
        let active = Arc::new(AtomicU16::new(0));

        let admission = admit(&fixture, &signals, &active, endpoint_id)
            .await
            .expect("the local account's own upload is always served");
        assert_eq!(admission.class, ServeClass::Direct);
        assert_eq!(active.load(Ordering::Acquire), 0);
        let bandwidth_cursor = Arc::new(BandwidthPacer::new());
        assert_eq!(
            throttle(
                &fixture.app,
                signals.clone(),
                Arc::new(AtomicU16::new(0)),
                Some(admission.active_request()),
                16 * 1_024,
                bandwidth_cursor,
            )
            .await,
            Ok(())
        );
        admission.release(&fixture.app).await;
    }

    #[tokio::test]
    async fn a_metered_network_or_battery_pauses_serving_a_copy() {
        use crate::ContentResourceCondition::{Allowed, Constrained, Unknown};

        let fixture = setup_scoped_attachment_fixture().await;
        make_copy(&fixture);
        let endpoint_id = fixture.endpoint_id();
        reserve_fixture_permit(&fixture, fixture.account_id, endpoint_id);
        let active = Arc::new(AtomicU16::new(0));

        for (network, battery) in [(Constrained, Allowed), (Allowed, Constrained)] {
            let refused = admit(&fixture, &signals(network, battery), &active, endpoint_id).await;
            assert_eq!(refused.err(), Some(AbortReason::RateLimited));
        }
        // The defaults pause only on a known constraint: a platform that
        // reports nothing (Linux, for now) still reshares.
        let admission = admit(&fixture, &signals(Unknown, Unknown), &active, endpoint_id)
            .await
            .expect("unknown conditions do not pause the defaults");
        admission.release(&fixture.app).await;
    }

    #[tokio::test]
    async fn the_transfer_limit_refuses_a_copy_beyond_it_and_zero_means_never() {
        let fixture = setup_scoped_attachment_fixture().await;
        make_copy(&fixture);
        let endpoint_id = fixture.endpoint_id();
        reserve_fixture_permit(&fixture, fixture.account_id, endpoint_id);
        let signals = allowed_signals();

        let busy = Arc::new(AtomicU16::new(2));
        let refused = admit(&fixture, &signals, &busy, endpoint_id).await;
        assert_eq!(refused.err(), Some(AbortReason::RateLimited));

        change_policy(&fixture, |policy| policy.max_serve_concurrency = 0);
        let idle = Arc::new(AtomicU16::new(0));
        let refused = admit(&fixture, &signals, &idle, endpoint_id).await;
        assert_eq!(refused.err(), Some(AbortReason::RateLimited));

        change_policy(&fixture, |policy| policy.max_serve_concurrency = 2);
        let one = Arc::new(AtomicU16::new(1));
        let admission = admit(&fixture, &signals, &one, endpoint_id)
            .await
            .expect("a second concurrent copy serve is within the default limit");
        assert_eq!(one.load(Ordering::Acquire), 2);
        admission.release(&fixture.app).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_copy_is_throttled_to_the_upload_rate_and_zero_stops_it() {
        let fixture = setup_scoped_attachment_fixture().await;
        make_copy(&fixture);
        let endpoint_id = fixture.endpoint_id();
        reserve_fixture_permit(&fixture, fixture.account_id, endpoint_id);
        let signals = allowed_signals();
        let active = Arc::new(AtomicU16::new(0));
        let admission = admit(&fixture, &signals, &active, endpoint_id)
            .await
            .expect("a copy is served under the defaults");

        // 1 MiB at the default 1 MiB/s takes a second, however it is split.
        let bandwidth_cursor = Arc::new(BandwidthPacer::new());
        let started = Instant::now();
        for _ in 0..2 {
            let sent = throttle(
                &fixture.app,
                signals.clone(),
                Arc::new(AtomicU16::new(1)),
                Some(admission.active_request()),
                512 * 1_024,
                Arc::clone(&bandwidth_cursor),
            )
            .await;
            assert_eq!(sent, Ok(()));
        }
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_secs(1) && elapsed < Duration::from_millis(1_100),
            "1 MiB took {elapsed:?}"
        );

        change_policy(&fixture, |policy| policy.max_upload_bytes_per_second = 0);
        let stopped = throttle(
            &fixture.app,
            signals.clone(),
            Arc::new(AtomicU16::new(1)),
            Some(admission.active_request()),
            512 * 1_024,
            bandwidth_cursor,
        )
        .await;
        assert_eq!(stopped, Err(AbortReason::RateLimited));
        admission.release(&fixture.app).await;
    }
}
