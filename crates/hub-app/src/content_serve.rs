use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU16, Ordering},
    },
    time::{Duration, SystemTime},
};

use hub_core::{
    ids::{AccountId, CiphertextBlobHash, ContentId, IrohEndpointId, RoomBrandingId},
    room_metadata::RoomAvatarContentRef,
    wire::WireVersion,
};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{
    CiphertextBlobLease, FilesystemBlobStore, RoomBrandingBlobLease, ScopedAttachmentPin,
    SpaceBlobPermitBook, translate_space_blob_get,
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
    sync::{Mutex, watch},
    task::{JoinHandle, JoinSet},
    time::{Instant, MissedTickBehavior},
};
use tokio_util::sync::CancellationToken;

use crate::{
    ContentResourceDecision, ContentResourceSignals, HubApp,
    content_resource_policy::evaluate_content_resource_runtime, evaluate_content_resource_policy,
};

const EVENT_CAPACITY: usize = 64;
const LEASE_HEARTBEAT_MS: u64 = 60_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ServeClass {
    Direct,
    Policy,
}

type RequestKey = (u64, u64);
type ActiveRequests = Arc<Mutex<BTreeMap<RequestKey, ServeClass>>>;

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
        blobs: FilesystemBlobStore,
        permits: SpaceBlobPermitBook,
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
        let join = tokio::spawn(run(
            app,
            account_id,
            blobs,
            permits,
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

async fn run(
    app: Arc<HubApp>,
    account_id: AccountId,
    blobs: FilesystemBlobStore,
    permits: SpaceBlobPermitBook,
    signals: watch::Receiver<ContentResourceSignals>,
    mut messages: tokio::sync::mpsc::Receiver<ProviderMessage>,
    cancel: CancellationToken,
) {
    let active_policy_serves = Arc::new(AtomicU16::new(0));
    let active_requests = ActiveRequests::default();
    let mut connections = BTreeMap::new();
    let bandwidth_cursor = Arc::new(Mutex::new(Instant::now()));
    let mut holders = JoinSet::new();
    loop {
        tokio::select! {
            () = cancel.cancelled() => break,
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
                        let request_key = (message.inner.connection_id, message.inner.request_id);
                        let hash = CiphertextBlobHash::from_bytes(*message.inner.request.hash.as_bytes());
                        let endpoint_id = connections
                            .get(&message.inner.connection_id)
                            .copied()
                            .flatten();
                        let endpoint_id_prefix = endpoint_id
                            .map(|endpoint_id| prefix(endpoint_id.as_bytes()));
                        let admission = admit_get(
                            &app,
                            &blobs,
                            &permits,
                            &signals,
                            Arc::clone(&active_policy_serves),
                            endpoint_id.map(|endpoint_id| {
                                IrohEndpointId::from_bytes(*endpoint_id.as_bytes())
                            }),
                            &message.inner.request,
                        )
                        .await;
                        match admission {
                            Ok(admission) => {
                                active_requests.lock().await.insert(request_key, admission.class);
                                if message.tx.send(Ok(())).await.is_err() {
                                    active_requests.lock().await.remove(&request_key);
                                    record_provider_activity(
                                        &app,
                                        account_id,
                                        admission.content_id(),
                                        hash,
                                        endpoint_id_prefix,
                                        admission.authorized_peer_account_id(),
                                        LocalDiagnosticOutcome::TransportError,
                                        0,
                                    );
                                    admission.release(&app).await;
                                    continue;
                                }
                                let holder_app = Arc::clone(&app);
                                let holder_signals = signals.clone();
                                let holder_active = Arc::clone(&active_policy_serves);
                                let holder_requests = Arc::clone(&active_requests);
                                let mut updates = message.rx;
                                holders.spawn(async move {
                                    let mut heartbeat = tokio::time::interval(
                                        Duration::from_millis(LEASE_HEARTBEAT_MS),
                                    );
                                    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);
                                    heartbeat.tick().await;
                                    let (outcome, byte_count) = loop {
                                        tokio::select! {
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
                                                if admission.class == ServeClass::Policy {
                                                    let active = holder_active
                                                        .load(Ordering::Acquire)
                                                        .saturating_sub(1);
                                                    let current_signals = *holder_signals.borrow();
                                                    let allowed = evaluate_content_resource_runtime(
                                                        &holder_app,
                                                        current_signals,
                                                        active,
                                                    )
                                                    .is_ok_and(|(_, decision)| {
                                                        decision == ContentResourceDecision::Allowed
                                                    });
                                                    if !allowed {
                                                        break (LocalDiagnosticOutcome::Rejected, 0);
                                                    }
                                                }
                                                if admission.renew(
                                                    &holder_app,
                                                    system_now_ms().unwrap_or(1),
                                                ).is_err() {
                                                    break (LocalDiagnosticOutcome::TransportError, 0);
                                                }
                                            }
                                        }
                                    };
                                    holder_requests.lock().await.remove(&request_key);
                                    record_provider_activity(
                                        &holder_app,
                                        account_id,
                                        admission.content_id(),
                                        admission.hash(),
                                        endpoint_id_prefix,
                                        admission.authorized_peer_account_id(),
                                        outcome,
                                        byte_count,
                                    );
                                    admission.release(&holder_app).await;
                                });
                            }
                            Err(reason) => {
                                record_provider_activity(
                                    &app,
                                    account_id,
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
                            }
                        }
                    }
                    ProviderMessage::Throttle(message) => {
                        let request_key = (message.inner.connection_id, message.inner.request_id);
                        let class = active_requests.lock().await.get(&request_key).copied();
                        let current_signals = *signals.borrow();
                        let allowed = throttle(
                            &app,
                            current_signals,
                            active_policy_serves.load(Ordering::Acquire),
                            class,
                            message.inner.size,
                            Arc::clone(&bandwidth_cursor),
                        )
                        .await;
                        let _ = message.tx.send(allowed).await;
                    }
                    ProviderMessage::ObserveRequestReceived(message) => {
                        let _ = message.tx.send(Err(AbortReason::Permission)).await;
                    }
                    _ => {}
                }
            }
        }
    }
    while holders.join_next().await.is_some() {}
}

struct ServeAdmission {
    content_id: Option<ContentId>,
    hash: CiphertextBlobHash,
    class: ServeClass,
    authorized_peer_account_id: Option<AccountId>,
    durable: DurableServeLease,
    _blob: ServeBlobLease,
    active_policy_serves: Arc<AtomicU16>,
}

enum ServeBlobLease {
    Ciphertext { _lease: CiphertextBlobLease },
    Branding { _lease: RoomBrandingBlobLease },
}

#[derive(Clone, Copy)]
enum DurableServeLease {
    Content {
        content_id: ContentId,
        token: ContentLeaseToken,
    },
    Space(PhysicalBlobLeaseToken),
    Branding(PhysicalBlobLeaseToken),
    /// ADR 0055 plan slice S23c1, owner decision 21: mirrors `Space` above
    /// exactly (same lease kind, same renewal/release shape) but scoped by
    /// `PhysicalBlobLeaseScope::ScopedAttachment` rather than
    /// `PhysicalBlobLeaseScope::SpaceAttachment` -- kept as its own variant
    /// rather than folded into `Space` so a durable lease's own scope tag
    /// always matches the permit book (`hub_net::ScopedAttachmentPermitBook`
    /// vs `hub_net::SpaceBlobPermitBook`) that actually admitted it.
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
                .map_err(|_| ()),
            DurableServeLease::Space(token) => app
                .store()
                .physical_blobs()
                .renew_lease(token, now_ms, MAX_PHYSICAL_BLOB_LEASE_TTL_MS)
                .map(|_| ())
                .map_err(|_| ()),
            DurableServeLease::Branding(token) => app
                .store()
                .physical_blobs()
                .renew_lease(token, now_ms, MAX_PHYSICAL_BLOB_LEASE_TTL_MS)
                .map(|_| ())
                .map_err(|_| ()),
            DurableServeLease::ScopedAttachment(token) => app
                .store()
                .physical_blobs()
                .renew_lease(token, now_ms, MAX_PHYSICAL_BLOB_LEASE_TTL_MS)
                .map(|_| ())
                .map_err(|_| ()),
        }
    }

    async fn release(self, app: &HubApp) {
        // Release durable custody before `_blob` drops its filesystem barrier.
        // A collector can then claim in redb and wait for the exact read lease.
        let now_ms = system_now_ms().unwrap_or(1);
        match self.durable {
            DurableServeLease::Content { content_id, token } => {
                let _ = app
                    .store()
                    .content_pins()
                    .release_lease(content_id, token, now_ms);
            }
            DurableServeLease::Space(token)
            | DurableServeLease::Branding(token)
            | DurableServeLease::ScopedAttachment(token) => {
                let _ = app.store().physical_blobs().release_lease(token, now_ms);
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
// expression now matches directly) so this function's own new
// `admit_scoped_attachment_get` branch can call `HubApp::scoped_rooms`,
// whose `self: &Arc<Self>` receiver a plain `&HubApp` can never satisfy
// (`Arc`'s own `Deref` only ever strips a layer, it cannot add one back).
// Every other callee here (`admit_generic_get`/`admit_space_get`/
// `is_scoped_attachment_owned`/`app.store()`) still only needs `&HubApp` and
// keeps working unchanged through the same deref coercion at its own call
// site.
async fn admit_get(
    app: &Arc<HubApp>,
    blobs: &FilesystemBlobStore,
    permits: &SpaceBlobPermitBook,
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
    let physical = app
        .store()
        .physical_blobs()
        .get(PhysicalBlobKey::from_bytes(*hash.as_bytes()))
        .map_err(|_| AbortReason::Permission)?
        .ok_or(AbortReason::Permission)?;
    match physical.serve_class {
        Some(PhysicalBlobServeClass::Generic) => {
            admit_generic_get(app, blobs, signals, active_policy_serves, hash, now_ms).await
        }
        Some(PhysicalBlobServeClass::Space) => {
            // ADR 0055 plan slice S23c1, owner decision 21: a scoped
            // `ATTACHMENT` blob shares `PhysicalBlobServeClass::Space` with a
            // legacy Space attachment
            // (`hub_store::physical_blobs::transaction::owner_serve_class`'s
            // own S23b2 doc explains why), so this class alone cannot tell
            // them apart; the owner ledger can. This branch alone decides
            // between the two -- `admit_space_get` below is never reached
            // for, and never itself checks for, a `ScopedAttachment` owner,
            // so the legacy path stays exactly as it was.
            if is_scoped_attachment_owned(app, hash).map_err(|_| AbortReason::Permission)? {
                admit_scoped_attachment_get(
                    app,
                    blobs,
                    signals,
                    active_policy_serves,
                    endpoint_id,
                    intent,
                )
                .await
            } else {
                admit_space_get(
                    app,
                    blobs,
                    permits,
                    signals,
                    active_policy_serves,
                    endpoint_id,
                    intent,
                )
                .await
            }
        }
        None => Err(AbortReason::Permission),
    }
}

/// Whether `hash`'s physical blob has a `hub_store::PhysicalBlobOwnerKind::ScopedAttachment`
/// owner -- the one query [`admit_get`]'s `Space`-class branch needs to
/// route between the scoped and legacy attachment paths, which otherwise
/// share one serve class. A blob can only ever hold one kind of `Space`-class
/// owner in practice (a scoped attachment's `ContentId` and a legacy
/// attachment's `RoomAttachmentId` are drawn from unrelated identity
/// domains), but this only ever needs "is at least one owner this kind",
/// never uniqueness.
fn is_scoped_attachment_owned(
    app: &HubApp,
    hash: CiphertextBlobHash,
) -> Result<bool, hub_store::PhysicalBlobStoreError> {
    let owners = app.store().physical_blobs().owners(
        PhysicalBlobKey::from_bytes(*hash.as_bytes()),
        MAX_PHYSICAL_BLOB_OWNERS,
    )?;
    Ok(owners
        .into_iter()
        .any(|owner| matches!(owner.kind, PhysicalBlobOwnerKind::ScopedAttachment(_))))
}

async fn admit_generic_get(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    signals: &watch::Receiver<ContentResourceSignals>,
    active_policy_serves: Arc<AtomicU16>,
    hash: CiphertextBlobHash,
    now_ms: u64,
) -> Result<ServeAdmission, AbortReason> {
    if let Some(record) =
        find_exact_live_pin(app, hash, now_ms).map_err(|_| AbortReason::Permission)?
        && let Some(class) = effective_content_serve_class(app, hash, &record, now_ms)
            .map_err(|_| AbortReason::Permission)?
    {
        return admit_content_get(
            app,
            blobs,
            signals,
            active_policy_serves,
            hash,
            now_ms,
            record,
            class,
        )
        .await;
    }
    admit_branding_get(app, blobs, signals, active_policy_serves, hash, now_ms).await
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
        let evaluation = evaluate_content_resource_policy(
            app,
            *signals.borrow(),
            active_policy_serves.load(Ordering::Acquire),
            0,
            0,
        )
        .map_err(|_| AbortReason::Permission)?;
        if evaluation.decision != ContentResourceDecision::Allowed {
            return Err(policy_abort(evaluation.decision));
        }
    }
    let mut bytes = [0_u8; 16];
    OsEntropy
        .fill(&mut bytes)
        .map_err(|_| AbortReason::Permission)?;
    let token = ContentLeaseToken::from_bytes(bytes);
    let _operation = app.acquire_physical_blob_operation().await;
    let locked_now_ms = system_now_ms().map_err(|_| AbortReason::Permission)?;
    let current = exact_live_pin(app, hash, locked_now_ms).map_err(|_| AbortReason::Permission)?;
    let current_class = effective_content_serve_class(app, hash, &current, locked_now_ms)
        .map_err(|_| AbortReason::Permission)?;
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
    app.store()
        .content_pins()
        .acquire_lease(
            record.content_id,
            record.hash,
            record.ciphertext_bytes,
            token,
            ContentLeaseKind::Serve,
            locked_now_ms,
            MAX_CONTENT_LEASE_TTL_MS,
        )
        .map_err(|_| AbortReason::RateLimited)?;
    let blob = match blobs.acquire_ciphertext_lease(hash).await {
        Ok(blob) => blob,
        Err(_) => {
            let _ =
                app.store()
                    .content_pins()
                    .release_lease(record.content_id, token, locked_now_ms);
            return Err(AbortReason::Permission);
        }
    };
    let final_now_ms = match system_now_ms() {
        Ok(now_ms) => now_ms,
        Err(()) => {
            let _ =
                app.store()
                    .content_pins()
                    .release_lease(current.content_id, token, locked_now_ms);
            return Err(AbortReason::Permission);
        }
    };
    let final_record = exact_live_pin(app, hash, final_now_ms);
    let final_class = final_record.as_ref().ok().and_then(|record| {
        effective_content_serve_class(app, hash, record, final_now_ms)
            .ok()
            .flatten()
    });
    let final_matches = final_record.as_ref().is_ok_and(|record| {
        record.content_id == current.content_id
            && record.hash == current.hash
            && record.ciphertext_bytes == current.ciphertext_bytes
            && final_class == Some(class)
    });
    if !final_matches {
        let _ = app
            .store()
            .content_pins()
            .release_lease(current.content_id, token, final_now_ms);
        return Err(AbortReason::Permission);
    }
    if class == ServeClass::Policy {
        if let Err(reason) = require_policy_admission(
            app,
            *signals.borrow(),
            active_policy_serves.load(Ordering::Acquire),
        ) {
            let _ =
                app.store()
                    .content_pins()
                    .release_lease(current.content_id, token, final_now_ms);
            return Err(reason);
        }
    }
    if class == ServeClass::Policy {
        active_policy_serves.fetch_add(1, Ordering::AcqRel);
    }
    Ok(ServeAdmission {
        content_id: Some(record.content_id),
        hash: record.hash,
        class,
        authorized_peer_account_id: None,
        durable: DurableServeLease::Content {
            content_id: record.content_id,
            token,
        },
        _blob: ServeBlobLease::Ciphertext { _lease: blob },
        active_policy_serves,
    })
}

async fn admit_branding_get(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    signals: &watch::Receiver<ContentResourceSignals>,
    active_policy_serves: Arc<AtomicU16>,
    hash: CiphertextBlobHash,
    _now_ms: u64,
) -> Result<ServeAdmission, AbortReason> {
    let reference = exact_live_branding(app, hash).map_err(|_| AbortReason::Permission)?;
    require_policy_admission(
        app,
        *signals.borrow(),
        active_policy_serves.load(Ordering::Acquire),
    )?;
    let mut bytes = [0_u8; 16];
    OsEntropy
        .fill(&mut bytes)
        .map_err(|_| AbortReason::Permission)?;
    let token = PhysicalBlobLeaseToken::from_bytes(bytes);
    let _operation = app.acquire_physical_blob_operation().await;
    let locked_now_ms = system_now_ms().map_err(|_| AbortReason::Permission)?;
    let current = exact_live_branding(app, hash).map_err(|_| AbortReason::Permission)?;
    if current != reference {
        return Err(AbortReason::Permission);
    }
    require_policy_admission(
        app,
        *signals.borrow(),
        active_policy_serves.load(Ordering::Acquire),
    )?;
    let key = PhysicalBlobKey::from_bytes(*hash.as_bytes());
    app.store()
        .physical_blobs()
        .acquire_lease(PhysicalBlobLeaseInput {
            key,
            exact_bytes: u64::from(reference.encoded_bytes),
            token,
            scope: PhysicalBlobLeaseScope::Branding(reference.branding_id),
            kind: PhysicalBlobLeaseKind::Serve,
            now_ms: locked_now_ms,
            ttl_ms: MAX_PHYSICAL_BLOB_LEASE_TTL_MS,
        })
        .map_err(|_| AbortReason::RateLimited)?;
    let blob = match blobs.acquire_room_branding_lease(&reference).await {
        Ok(blob) => blob,
        Err(_) => {
            let _ = app
                .store()
                .physical_blobs()
                .release_lease(token, locked_now_ms);
            return Err(AbortReason::Permission);
        }
    };
    let final_now_ms = match system_now_ms() {
        Ok(now_ms) => now_ms,
        Err(()) => {
            let _ = app
                .store()
                .physical_blobs()
                .release_lease(token, locked_now_ms);
            return Err(AbortReason::Permission);
        }
    };
    if exact_live_branding(app, hash).as_ref() != Ok(&reference) {
        let _ = app
            .store()
            .physical_blobs()
            .release_lease(token, final_now_ms);
        return Err(AbortReason::Permission);
    }
    if let Err(reason) = require_policy_admission(
        app,
        *signals.borrow(),
        active_policy_serves.load(Ordering::Acquire),
    ) {
        let _ = app
            .store()
            .physical_blobs()
            .release_lease(token, final_now_ms);
        return Err(reason);
    }
    active_policy_serves.fetch_add(1, Ordering::AcqRel);
    Ok(ServeAdmission {
        content_id: None,
        hash,
        class: branding_serve_class(),
        authorized_peer_account_id: None,
        durable: DurableServeLease::Branding(token),
        _blob: ServeBlobLease::Branding { _lease: blob },
        active_policy_serves,
    })
}

async fn admit_space_get(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    permits: &SpaceBlobPermitBook,
    signals: &watch::Receiver<ContentResourceSignals>,
    active_policy_serves: Arc<AtomicU16>,
    endpoint_id: Option<IrohEndpointId>,
    intent: hub_core::space_blob_get::SpaceBlobGetIntentV1,
) -> Result<ServeAdmission, AbortReason> {
    let endpoint_id = endpoint_id.ok_or(AbortReason::Permission)?;
    let digest = intent.digest().map_err(|_| AbortReason::Permission)?;
    let mut bytes = [0_u8; 16];
    OsEntropy
        .fill(&mut bytes)
        .map_err(|_| AbortReason::Permission)?;
    let token = PhysicalBlobLeaseToken::from_bytes(bytes);
    let _operation = app.acquire_physical_blob_operation().await;
    let locked_now_ms = system_now_ms().map_err(|_| AbortReason::Permission)?;
    let permit = permits
        .consume(endpoint_id, digest, &intent, locked_now_ms)
        .map_err(|_| AbortReason::Permission)?;
    require_policy_admission(
        app,
        *signals.borrow(),
        active_policy_serves.load(Ordering::Acquire),
    )?;
    let (authority, requester_authority_guard, local_account_id) =
        crate::sync::revalidate_space_blob_permit_authority(
            app,
            endpoint_id,
            &permit,
            locked_now_ms,
        )
        .map_err(|_| AbortReason::Permission)?;
    app.store()
        .space_attachments()
        .acquire_serve_lease(
            &authority,
            local_account_id,
            &requester_authority_guard,
            token,
            locked_now_ms,
            MAX_PHYSICAL_BLOB_LEASE_TTL_MS,
        )
        .map_err(|_| AbortReason::RateLimited)?;
    let pin = hub_net::SpaceAttachmentPin {
        attachment_id: permit.attachment_id,
        hash: permit.ciphertext_blob_hash,
    };
    let blob = match blobs
        .acquire_verified_space_attachment_lease(pin, permit.ciphertext_bytes)
        .await
    {
        Ok(blob) => blob,
        Err(_) => {
            let _ = app
                .store()
                .physical_blobs()
                .release_lease(token, locked_now_ms);
            return Err(AbortReason::Permission);
        }
    };
    let final_now_ms = match system_now_ms() {
        Ok(now_ms) => now_ms,
        Err(()) => {
            let _ = app
                .store()
                .physical_blobs()
                .release_lease(token, locked_now_ms);
            return Err(AbortReason::Permission);
        }
    };
    if crate::sync::revalidate_space_blob_permit_authority(app, endpoint_id, &permit, final_now_ms)
        .is_err()
    {
        let _ = app
            .store()
            .physical_blobs()
            .release_lease(token, final_now_ms);
        return Err(AbortReason::Permission);
    }
    if let Err(reason) = require_policy_admission(
        app,
        *signals.borrow(),
        active_policy_serves.load(Ordering::Acquire),
    ) {
        let _ = app
            .store()
            .physical_blobs()
            .release_lease(token, final_now_ms);
        return Err(reason);
    }
    active_policy_serves.fetch_add(1, Ordering::AcqRel);
    Ok(ServeAdmission {
        content_id: Some(permit.content_id),
        hash: permit.ciphertext_blob_hash,
        class: ServeClass::Policy,
        authorized_peer_account_id: Some(permit.requester_account_id),
        durable: DurableServeLease::Space(token),
        _blob: ServeBlobLease::Ciphertext { _lease: blob },
        active_policy_serves,
    })
}

/// ADR 0055 plan slice S23c1, owner decision 21: the scoped-attachment
/// counterpart of [`admit_space_get`] above, which this closely mirrors --
/// same lease token/operation-barrier/double-revalidation shape, same
/// `ServeClass::Policy` classification
/// (`hub_store::physical_blobs::transaction::owner_serve_class`'s own S23b2
/// doc explains why a scoped attachment is policy-classed exactly like a
/// legacy one) -- differing only in which permit book and which
/// revalidation this device consults: `HubApp::scoped_room_runtime`'s own
/// [`hub_net::ScopedAttachmentPermitBook`], reserved by a scoped room
/// session's own grant (`hub_app::scoped_room::attachment_permit`) rather
/// than the legacy preflight protocol, and
/// [`crate::scoped_room::ScopedRoomUseCases::revalidate_scoped_attachment_permit`]
/// (via `HubApp::scoped_rooms`) rather than
/// `hub_app::sync::revalidate_space_blob_permit_authority` -- re-running the
/// exact same four grant conditions fresh (see that method's own doc), so a
/// delete or a lost channel access grant landing inside the permit's 15s
/// window is caught here exactly as a legacy permit's own revalidation
/// catches a stale room revision or a departed member.
async fn admit_scoped_attachment_get(
    app: &Arc<HubApp>,
    blobs: &FilesystemBlobStore,
    signals: &watch::Receiver<ContentResourceSignals>,
    active_policy_serves: Arc<AtomicU16>,
    endpoint_id: Option<IrohEndpointId>,
    intent: hub_core::space_blob_get::SpaceBlobGetIntentV1,
) -> Result<ServeAdmission, AbortReason> {
    let endpoint_id = endpoint_id.ok_or(AbortReason::Permission)?;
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
        .map_err(|_| AbortReason::Permission)?;
    require_policy_admission(
        app,
        *signals.borrow(),
        active_policy_serves.load(Ordering::Acquire),
    )?;
    if !app
        .scoped_rooms()
        .revalidate_scoped_attachment_permit(&permit)
        .map_err(|_| AbortReason::Permission)?
    {
        return Err(AbortReason::Permission);
    }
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
        .map_err(|_| AbortReason::RateLimited)?;
    let pin = ScopedAttachmentPin {
        content_id: permit.content_id,
        hash: permit.ciphertext_blob_hash,
    };
    let blob = match blobs
        .acquire_verified_scoped_attachment_lease(pin, permit.ciphertext_bytes)
        .await
    {
        Ok(blob) => blob,
        Err(_) => {
            let _ = app
                .store()
                .physical_blobs()
                .release_lease(token, locked_now_ms);
            return Err(AbortReason::Permission);
        }
    };
    let final_now_ms = match system_now_ms() {
        Ok(now_ms) => now_ms,
        Err(()) => {
            let _ = app
                .store()
                .physical_blobs()
                .release_lease(token, locked_now_ms);
            return Err(AbortReason::Permission);
        }
    };
    if !app
        .scoped_rooms()
        .revalidate_scoped_attachment_permit(&permit)
        .unwrap_or(false)
    {
        let _ = app
            .store()
            .physical_blobs()
            .release_lease(token, final_now_ms);
        return Err(AbortReason::Permission);
    }
    if let Err(reason) = require_policy_admission(
        app,
        *signals.borrow(),
        active_policy_serves.load(Ordering::Acquire),
    ) {
        let _ = app
            .store()
            .physical_blobs()
            .release_lease(token, final_now_ms);
        return Err(reason);
    }
    active_policy_serves.fetch_add(1, Ordering::AcqRel);
    Ok(ServeAdmission {
        content_id: Some(permit.content_id),
        hash: permit.ciphertext_blob_hash,
        class: ServeClass::Policy,
        authorized_peer_account_id: Some(permit.requester_account_id),
        durable: DurableServeLease::ScopedAttachment(token),
        _blob: ServeBlobLease::Ciphertext { _lease: blob },
        active_policy_serves,
    })
}

const fn branding_serve_class() -> ServeClass {
    ServeClass::Policy
}

fn require_policy_admission(
    app: &HubApp,
    signals: ContentResourceSignals,
    active_policy_serves: u16,
) -> Result<(), AbortReason> {
    let evaluation = evaluate_content_resource_policy(app, signals, active_policy_serves, 0, 0)
        .map_err(|_| AbortReason::Permission)?;
    if evaluation.decision == ContentResourceDecision::Allowed {
        Ok(())
    } else {
        Err(policy_abort(evaluation.decision))
    }
}

async fn throttle(
    app: &HubApp,
    signals: ContentResourceSignals,
    active_policy_serves: u16,
    class: Option<ServeClass>,
    bytes: u64,
    bandwidth_cursor: Arc<Mutex<Instant>>,
) -> Result<(), AbortReason> {
    match class {
        Some(ServeClass::Direct) => return Ok(()),
        Some(ServeClass::Policy) => {}
        None => return Err(AbortReason::Permission),
    }
    let (policy, decision) =
        evaluate_content_resource_runtime(app, signals, active_policy_serves.saturating_sub(1))
            .map_err(|_| AbortReason::Permission)?;
    if decision != ContentResourceDecision::Allowed {
        return Err(policy_abort(decision));
    }
    let rate = policy.policy.max_upload_bytes_per_second;
    let nanos = bytes.saturating_mul(1_000_000_000).div_ceil(rate.max(1));
    let duration = Duration::from_nanos(nanos);
    let mut cursor = bandwidth_cursor.lock().await;
    let now = Instant::now();
    let start = (*cursor).max(now);
    *cursor = start + duration;
    drop(cursor);
    tokio::time::sleep_until(start + duration).await;
    Ok(())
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
    let mut matches = app
        .store()
        .content_pins()
        .list()?
        .into_iter()
        .filter(|record| record.hash == hash && record.has_live_reference(now_ms));
    let record = matches.next();
    if matches.next().is_some() {
        return Err(hub_store::ContentPinStoreError::BindingConflict);
    }
    Ok(record)
}

fn exact_live_branding(app: &HubApp, hash: CiphertextBlobHash) -> Result<RoomAvatarContentRef, ()> {
    let key = PhysicalBlobKey::from_bytes(*hash.as_bytes());
    let exact_bytes = app
        .store()
        .physical_blobs()
        .get(key)
        .map_err(|_| ())?
        .ok_or(())?
        .exact_bytes;
    let owners = app
        .store()
        .physical_blobs()
        .owners(key, MAX_PHYSICAL_BLOB_OWNERS)
        .map_err(|_| ())?;
    let mut matches = BTreeMap::<RoomBrandingId, RoomAvatarContentRef>::new();
    for owner in owners {
        let PhysicalBlobOwnerKind::BrandingPin {
            branding_id,
            room_id,
            accepted_room_revision,
            promoted_at_ms,
        } = owner.kind
        else {
            continue;
        };
        let record = app
            .store()
            .room_branding()
            .get(branding_id)
            .map_err(|_| ())?
            .ok_or(())?;
        if record.binding.branding_id != branding_id
            || record.binding.blob_hash.as_bytes() != hash.as_bytes()
            || u64::from(record.binding.encoded_bytes) != exact_bytes
            || !record.pin_owners.iter().any(|pin_owner| {
                pin_owner.room_id == room_id
                    && pin_owner.accepted_room_revision == accepted_room_revision
                    && pin_owner.promoted_at_ms == promoted_at_ms
            })
        {
            return Err(());
        }
        let reference = RoomAvatarContentRef {
            version: WireVersion::new(),
            branding_id: record.binding.branding_id,
            blob_hash: record.binding.blob_hash,
            encoded_bytes: record.binding.encoded_bytes,
            media_type: record.binding.media_type,
            pixel_width: record.binding.pixel_width,
            pixel_height: record.binding.pixel_height,
        };
        matches.insert(branding_id, reference);
    }
    if matches.len() != 1 {
        return Err(());
    }
    Ok(matches
        .into_values()
        .next()
        .expect("one checked branding match"))
}

fn has_branding_pin_owner(app: &HubApp, hash: CiphertextBlobHash) -> Result<bool, ()> {
    app.store()
        .physical_blobs()
        .owners(
            PhysicalBlobKey::from_bytes(*hash.as_bytes()),
            MAX_PHYSICAL_BLOB_OWNERS,
        )
        .map(|owners| {
            owners
                .into_iter()
                .any(|owner| matches!(owner.kind, PhysicalBlobOwnerKind::BrandingPin { .. }))
        })
        .map_err(|_| ())
}

fn effective_content_serve_class(
    app: &HubApp,
    hash: CiphertextBlobHash,
    record: &ContentPinRecord,
    now_ms: u64,
) -> Result<Option<ServeClass>, ()> {
    let Some(content_class) = serve_class(record, now_ms) else {
        return Ok(None);
    };
    Ok(Some(effective_generic_serve_class(
        content_class,
        has_branding_pin_owner(app, hash)?,
    )))
}

const fn effective_generic_serve_class(
    content_class: ServeClass,
    has_branding_owner: bool,
) -> ServeClass {
    if has_branding_owner {
        ServeClass::Policy
    } else {
        content_class
    }
}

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
            ContentPinReason::OutgoingTransfer => return Some(ServeClass::Direct),
            ContentPinReason::Reseed | ContentPinReason::RoomHistory => policy = true,
            ContentPinReason::ReceivedCopy | ContentPinReason::User => {}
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
    let _ = app.activity().record_local_diagnostic(
        account_id,
        system_now_ms().unwrap_or(0),
        LocalDiagnosticObservation {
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
        },
    );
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
        | ContentResourceDecision::DiskLimit
        | ContentResourceDecision::ContentCountLimit
        | ContentResourceDecision::ServeConcurrencyLimit => AbortReason::RateLimited,
    }
}

fn system_now_ms() -> Result<u64, ()> {
    let millis = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(|_| ())?
        .as_millis();
    u64::try_from(millis).map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        ids::{CiphertextBlobHash, ContentId, RoomBrandingBlobHash, RoomBrandingId, RoomId},
        room_metadata::RoomAvatarMediaType,
    };
    use hub_store::{
        ContentPinOwnerId, ContentPinReason, ContentPinReference, PhysicalBlobKey,
        PhysicalBlobOwner, PhysicalBlobOwnerKind, RoomBrandingPinOwner, RoomBrandingPreparationId,
        RoomBrandingReleaseIntentId,
    };

    fn avatar(branding: u8, hash: u8) -> RoomAvatarContentRef {
        RoomAvatarContentRef {
            version: WireVersion::new(),
            branding_id: RoomBrandingId::from_bytes([branding; 32]),
            blob_hash: RoomBrandingBlobHash::from_bytes([hash; 32]),
            encoded_bytes: 100,
            media_type: RoomAvatarMediaType::PNG,
            pixel_width: 2,
            pixel_height: 3,
        }
    }

    fn promote_branding(app: &HubApp, avatar: &RoomAvatarContentRef, room: u8, preparation: u8) {
        let binding = avatar.clone().into();
        let preparation_id = RoomBrandingPreparationId::from_bytes([preparation; 16]);
        let (record, _) = app
            .store()
            .room_branding()
            .prepare(None, preparation_id, binding, 10)
            .unwrap();
        app.store()
            .room_branding()
            .promote(
                avatar.branding_id,
                record.revision,
                preparation_id,
                RoomBrandingPinOwner {
                    room_id: RoomId::from_bytes([room; 32]),
                    accepted_room_revision: 7,
                    promoted_at_ms: 11,
                },
                11,
            )
            .unwrap();
    }

    #[test]
    fn exact_live_branding_requires_one_full_durable_pin_binding() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let avatar = avatar(1, 2);
        promote_branding(&app, &avatar, 3, 4);

        assert_eq!(
            exact_live_branding(
                &app,
                CiphertextBlobHash::from_bytes(*avatar.blob_hash.as_bytes())
            ),
            Ok(avatar)
        );
        assert_eq!(branding_serve_class(), ServeClass::Policy);
    }

    #[test]
    fn released_or_missing_branding_owner_is_not_servable() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let avatar = avatar(5, 6);
        let hash = CiphertextBlobHash::from_bytes(*avatar.blob_hash.as_bytes());
        assert!(exact_live_branding(&app, hash).is_err());

        promote_branding(&app, &avatar, 7, 8);
        let record = app
            .store()
            .room_branding()
            .get(avatar.branding_id)
            .unwrap()
            .unwrap();
        let owner = record.pin_owners[0];
        app.store()
            .room_branding()
            .schedule_pin_owner_release(
                avatar.branding_id,
                record.revision,
                &owner,
                RoomBrandingReleaseIntentId::from_bytes([9; 16]),
                12,
            )
            .unwrap();
        assert!(exact_live_branding(&app, hash).is_err());
    }

    #[test]
    fn ambiguous_or_mismatched_branding_binding_is_not_servable() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let first = avatar(10, 11);
        let second = avatar(12, 11);
        let hash = CiphertextBlobHash::from_bytes(*first.blob_hash.as_bytes());
        promote_branding(&app, &first, 13, 14);
        promote_branding(&app, &second, 15, 16);
        assert!(exact_live_branding(&app, hash).is_err());

        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let expected = avatar(17, 18);
        let mismatched = avatar(19, 20);
        let preparation = RoomBrandingPreparationId::from_bytes([21; 16]);
        app.store()
            .room_branding()
            .prepare(None, preparation, mismatched.clone().into(), 10)
            .unwrap();
        app.store()
            .physical_blobs()
            .add_owner(
                PhysicalBlobKey::from_bytes(*expected.blob_hash.as_bytes()),
                u64::from(expected.encoded_bytes),
                PhysicalBlobOwner {
                    kind: PhysicalBlobOwnerKind::BrandingPin {
                        branding_id: mismatched.branding_id,
                        room_id: RoomId::from_bytes([22; 32]),
                        accepted_room_revision: 7,
                        promoted_at_ms: 11,
                    },
                },
                11,
            )
            .unwrap();
        assert!(
            exact_live_branding(
                &app,
                CiphertextBlobHash::from_bytes(*expected.blob_hash.as_bytes())
            )
            .is_err()
        );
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
        assert_eq!(
            serve_class(&record(ContentPinReason::RoomHistory), 2),
            Some(ServeClass::Policy)
        );
        assert_eq!(
            effective_generic_serve_class(ServeClass::Direct, true),
            ServeClass::Policy
        );
        assert_eq!(
            effective_generic_serve_class(ServeClass::Direct, false),
            ServeClass::Direct
        );
        assert_ne!(branding_serve_class(), ServeClass::Direct);
    }

    #[test]
    fn shared_direct_content_and_branding_is_policy_classified() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let avatar = avatar(30, 31);
        promote_branding(&app, &avatar, 32, 33);
        let hash = CiphertextBlobHash::from_bytes(*avatar.blob_hash.as_bytes());
        let record = ContentPinRecord {
            revision: 1,
            content_id: ContentId::from_bytes([34; 32]),
            hash,
            ciphertext_bytes: u64::from(avatar.encoded_bytes),
            references: vec![ContentPinReference {
                owner_id: ContentPinOwnerId::from_bytes([35; 16]),
                reason: ContentPinReason::OutgoingTransfer,
                created_at_ms: 1,
                expires_at_ms: None,
                retain_until_ms: 1,
            }],
            retained_until_ms: 1,
            eligible_after_ms: None,
            last_used_at_ms: 1,
        };

        assert_eq!(
            effective_content_serve_class(&app, hash, &record, 2),
            Ok(Some(ServeClass::Policy))
        );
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

        // A `ServeClass::Policy` blob (which a scoped attachment always is,
        // mirroring a legacy Space attachment -- see `admit_scoped_attachment_get`'s
        // own doc) admits nothing until content resource policy is
        // explicitly enabled, exactly as `crates/hub-app/tests/content_serve.rs`'s
        // own `blob_provider_enforces_reseed_policy_and_releases_serve_leases`
        // test already establishes for the legacy Policy class.
        crate::replace_content_resource_policy(
            &app,
            0,
            hub_store::ContentResourcePolicy {
                enabled: true,
                ..hub_store::ContentResourcePolicy::default()
            },
        )
        .unwrap();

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
    fn reserve_fixture_permit(fixture: &ScopedAttachmentFixture, endpoint_id: IrohEndpointId) {
        let intent = hub_core::space_blob_get::SpaceBlobGetIntentV1::new(
            fixture.reference.ciphertext_blob_hash,
            vec![hub_core::space_blob_get::SpaceBlobChunkRange::new(0, None).unwrap()],
        )
        .unwrap();
        let authority = hub_net::ScopedAttachmentPermitAuthority {
            requester_account_id: fixture.account_id,
            requester_endpoint_id: endpoint_id,
            room_id: fixture.room_id,
            channel_id: fixture.channel_id,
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
            .expect("reserve scoped attachment permit");
    }

    #[tokio::test]
    async fn scoped_attachment_permit_is_spent_exactly_once() {
        let fixture = setup_scoped_attachment_fixture().await;
        let endpoint_id = IrohEndpointId::from_bytes([0xa1; 32]);
        reserve_fixture_permit(&fixture, endpoint_id);

        let signals = allowed_signals();
        let request = whole_blob_get_request(fixture.reference.ciphertext_blob_hash);
        let permits = SpaceBlobPermitBook::default();

        let first = admit_get(
            &fixture.app,
            &fixture.blobs,
            &permits,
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
            &permits,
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

    #[tokio::test]
    async fn scoped_attachment_get_without_a_permit_is_refused() {
        let fixture = setup_scoped_attachment_fixture().await;
        let endpoint_id = IrohEndpointId::from_bytes([0xa3; 32]);
        // Deliberately never reserved.

        let signals = allowed_signals();
        let request = whole_blob_get_request(fixture.reference.ciphertext_blob_hash);
        let permits = SpaceBlobPermitBook::default();

        let admission = admit_get(
            &fixture.app,
            &fixture.blobs,
            &permits,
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
    async fn scoped_attachment_get_from_a_different_endpoint_is_refused() {
        let fixture = setup_scoped_attachment_fixture().await;
        let granted_endpoint_id = IrohEndpointId::from_bytes([0xa4; 32]);
        let other_endpoint_id = IrohEndpointId::from_bytes([0xa5; 32]);
        reserve_fixture_permit(&fixture, granted_endpoint_id);

        let signals = allowed_signals();
        let request = whole_blob_get_request(fixture.reference.ciphertext_blob_hash);
        let permits = SpaceBlobPermitBook::default();

        let admission = admit_get(
            &fixture.app,
            &fixture.blobs,
            &permits,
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
            &permits,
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
        let endpoint_id = IrohEndpointId::from_bytes([0xa6; 32]);
        reserve_fixture_permit(&fixture, endpoint_id);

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
        let permits = SpaceBlobPermitBook::default();

        let admission = admit_get(
            &fixture.app,
            &fixture.blobs,
            &permits,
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
}
