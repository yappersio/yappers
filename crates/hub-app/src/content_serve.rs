use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU16, Ordering},
    },
    time::{Duration, SystemTime},
};

use hub_core::ids::{AccountId, CiphertextBlobHash, ContentId, IrohEndpointId};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{
    CiphertextBlobLease, FilesystemBlobStore, SpaceBlobPermitBook, translate_space_blob_get,
};
use hub_store::{
    ContentLeaseKind, ContentLeaseToken, ContentPinReason, ContentPinRecord,
    LocalDiagnosticDirection, LocalDiagnosticObservation, LocalDiagnosticOutcome,
    LocalDiagnosticProtocol, LocalDiagnosticProviderDetail, MAX_CONTENT_LEASE_TTL_MS,
    MAX_PHYSICAL_BLOB_LEASE_TTL_MS, PhysicalBlobKey, PhysicalBlobLeaseToken,
    PhysicalBlobServeClass,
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
                                        Some(admission.content_id()),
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
                                        Some(admission.content_id()),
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
    content_id: ContentId,
    hash: CiphertextBlobHash,
    class: ServeClass,
    authorized_peer_account_id: Option<AccountId>,
    durable: DurableServeLease,
    _blob: CiphertextBlobLease,
    active_policy_serves: Arc<AtomicU16>,
}

enum DurableServeLease {
    Content(ContentLeaseToken),
    Space(PhysicalBlobLeaseToken),
}

impl ServeAdmission {
    #[must_use]
    const fn content_id(&self) -> ContentId {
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
            DurableServeLease::Content(token) => app
                .store()
                .content_pins()
                .renew_lease(self.content_id, token, now_ms, MAX_CONTENT_LEASE_TTL_MS)
                .map(|_| ())
                .map_err(|_| ()),
            DurableServeLease::Space(token) => app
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
            DurableServeLease::Content(token) => {
                let _ = app
                    .store()
                    .content_pins()
                    .release_lease(self.content_id, token, now_ms);
            }
            DurableServeLease::Space(token) => {
                let _ = app.store().physical_blobs().release_lease(token, now_ms);
            }
        }
        if self.class == ServeClass::Policy {
            self.active_policy_serves.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

async fn admit_get(
    app: &HubApp,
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
        None => Err(AbortReason::Permission),
    }
}

async fn admit_generic_get(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    signals: &watch::Receiver<ContentResourceSignals>,
    active_policy_serves: Arc<AtomicU16>,
    hash: CiphertextBlobHash,
    now_ms: u64,
) -> Result<ServeAdmission, AbortReason> {
    let record = exact_live_pin(app, hash, now_ms).map_err(|_| AbortReason::Permission)?;
    let class = serve_class(&record, now_ms).ok_or(AbortReason::Permission)?;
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
    if current.content_id != record.content_id
        || current.hash != record.hash
        || current.ciphertext_bytes != record.ciphertext_bytes
        || serve_class(&current, locked_now_ms) != Some(class)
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
    let final_matches = final_record.as_ref().is_ok_and(|record| {
        record.content_id == current.content_id
            && record.hash == current.hash
            && record.ciphertext_bytes == current.ciphertext_bytes
            && serve_class(record, final_now_ms) == Some(class)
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
        content_id: record.content_id,
        hash: record.hash,
        class,
        authorized_peer_account_id: None,
        durable: DurableServeLease::Content(token),
        _blob: blob,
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
    let (authority, transport_selection) = crate::sync::revalidate_space_blob_permit_authority(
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
            &transport_selection,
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
        content_id: permit.content_id,
        hash: permit.ciphertext_blob_hash,
        class: ServeClass::Policy,
        authorized_peer_account_id: Some(permit.requester_account_id),
        durable: DurableServeLease::Space(token),
        _blob: blob,
        active_policy_serves,
    })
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
    let mut matches = app
        .store()
        .content_pins()
        .list()?
        .into_iter()
        .filter(|record| record.hash == hash && record.has_live_reference(now_ms));
    let record = matches
        .next()
        .ok_or(hub_store::ContentPinStoreError::InvalidRecord)?;
    if matches.next().is_some() {
        return Err(hub_store::ContentPinStoreError::BindingConflict);
    }
    Ok(record)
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
