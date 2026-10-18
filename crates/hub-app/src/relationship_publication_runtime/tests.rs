use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Condvar, Mutex},
    time::Duration,
};

use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    document::RelationshipDocumentIdBody,
    friend::{FRIEND_REQUEST_CONTENT_TYPE, FriendDisplayName, FriendRequestPayload},
    governance::{GovernanceEnvelope, GovernanceRefs},
    hub_card::HubCardUnsigned,
    ids::{AccountId, DeliveryId, FriendRequestId, IrohEndpointId, MailboxInboxId, PacketId},
    manifest::{DeviceManifest, DirectAddresses, RelayUrls},
    receipt::ReceiptUnsigned,
    relationship::{
        RelationshipCausalParents, RelationshipContactRequested, RelationshipEventIdBody,
        RelationshipEventUnsigned, RelationshipLaneEvents, RelationshipLaneProof,
        SignedRelationshipEvent, derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    relationship_publication::{
        RelationshipDocumentRecord, RelationshipDocumentRecords, RelationshipGovernanceEvidence,
        RelationshipStaging, RelationshipStagingHashBody, derive_relationship_staging_hash,
    },
    wire::{
        ContentType, FriendSubmissionSecret, PacketKind, PayloadClass, ReceiptStatus,
        RelationshipEventKind, WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, PacketMetadata, RootSigningKey,
    decrypt_verified_packet, encrypt_packet, verify_receipt_for_manifest,
};
use hub_store::{InboxReceiveContext, Store};
use hub_viewbase::{
    ManifestCatalog, RelationshipLaneInput, RelationshipLaneQuarantine, RelationshipLaneSelector,
    reduce_relationship_lane, validate_complete_governance,
};

use super::*;

const ACCOUNT_A: AccountId = AccountId::from_bytes([1; 32]);
const ACCOUNT_B: AccountId = AccountId::from_bytes([2; 32]);
const PACKET_A: PacketId = PacketId::from_bytes([3; 32]);
const PACKET_B: PacketId = PacketId::from_bytes([4; 32]);
const PACKET_C: PacketId = PacketId::from_bytes([5; 32]);
const PACKET_D: PacketId = PacketId::from_bytes([6; 32]);
const MNEMONIC_A: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const MNEMONIC_B: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

#[derive(Clone, Copy)]
enum NextResult {
    Completed,
    Terminal,
    Retryable,
    Fatal,
}

#[derive(Clone, Copy)]
enum PageFailure {
    Pass,
    Retryable,
    Fatal,
}

type BlockingSignal = Arc<(Mutex<bool>, Condvar)>;

struct ManualClock {
    now: Mutex<Instant>,
    changed: tokio::sync::Notify,
}

impl ManualClock {
    fn new() -> Self {
        Self {
            now: Mutex::new(Instant::now()),
            changed: tokio::sync::Notify::new(),
        }
    }

    fn advance(&self, duration: Duration) {
        *self.now.lock().unwrap() += duration;
        self.changed.notify_waiters();
    }
}

impl MonotonicClock for ManualClock {
    fn now(&self) -> Instant {
        *self.now.lock().unwrap()
    }

    fn sleep_until(&self, deadline: Instant) -> SleepFuture<'_> {
        Box::pin(async move {
            loop {
                let changed = self.changed.notified();
                if self.now() >= deadline {
                    return;
                }
                changed.await;
            }
        })
    }
}

struct PagedRecoveryWorker {
    active: Mutex<BTreeMap<AccountId, BTreeSet<PacketId>>>,
    results: Mutex<BTreeMap<(AccountId, PacketId), VecDeque<NextResult>>>,
    page_failures: Mutex<VecDeque<PageFailure>>,
    page_calls: Mutex<Vec<(AccountId, Option<PacketId>, Instant)>>,
    reconcile_calls: Mutex<Vec<(AccountId, PacketId, Instant)>>,
    clock: Arc<ManualClock>,
    entered: Option<BlockingSignal>,
    release: Option<BlockingSignal>,
}

impl PagedRecoveryWorker {
    fn new(clock: Arc<ManualClock>) -> Self {
        Self {
            active: Mutex::new(BTreeMap::new()),
            results: Mutex::new(BTreeMap::new()),
            page_failures: Mutex::new(VecDeque::new()),
            page_calls: Mutex::new(Vec::new()),
            reconcile_calls: Mutex::new(Vec::new()),
            clock,
            entered: None,
            release: None,
        }
    }

    fn insert(&self, account: AccountId, packet_id: PacketId) {
        self.active
            .lock()
            .unwrap()
            .entry(account)
            .or_default()
            .insert(packet_id);
    }

    fn remove(&self, account: AccountId, packet_id: PacketId) {
        if let Some(active) = self.active.lock().unwrap().get_mut(&account) {
            active.remove(&packet_id);
        }
    }

    fn set_results(
        &self,
        account: AccountId,
        packet_id: PacketId,
        results: impl IntoIterator<Item = NextResult>,
    ) {
        self.results
            .lock()
            .unwrap()
            .insert((account, packet_id), results.into_iter().collect());
    }

    fn fail_pages(&self, failures: impl IntoIterator<Item = PageFailure>) {
        self.page_failures.lock().unwrap().extend(failures);
    }

    fn page_call_count(&self) -> usize {
        self.page_calls.lock().unwrap().len()
    }

    fn reconcile_call_count(&self) -> usize {
        self.reconcile_calls.lock().unwrap().len()
    }

    fn blocking(
        clock: Arc<ManualClock>,
        account: AccountId,
        packet_id: PacketId,
    ) -> (Self, BlockingSignal, BlockingSignal) {
        let entered = Arc::new((Mutex::new(false), Condvar::new()));
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let mut active = BTreeMap::new();
        active.insert(account, BTreeSet::from([packet_id]));
        (
            Self {
                active: Mutex::new(active),
                results: Mutex::new(BTreeMap::from([(
                    (account, packet_id),
                    VecDeque::from([NextResult::Completed]),
                )])),
                page_failures: Mutex::new(VecDeque::new()),
                page_calls: Mutex::new(Vec::new()),
                reconcile_calls: Mutex::new(Vec::new()),
                clock,
                entered: Some(Arc::clone(&entered)),
                release: Some(Arc::clone(&release)),
            },
            entered,
            release,
        )
    }
}

impl RecoveryWorker for PagedRecoveryWorker {
    fn page(
        &self,
        local_account: AccountId,
        cursor: Option<PacketId>,
        limit: usize,
    ) -> Result<WorkPage, WorkError> {
        self.page_calls
            .lock()
            .unwrap()
            .push((local_account, cursor, self.clock.now()));
        if let Some(failure) = self.page_failures.lock().unwrap().pop_front() {
            match failure {
                PageFailure::Pass => {}
                PageFailure::Retryable => {
                    return Err(WorkError::retryable("transient page"));
                }
                PageFailure::Fatal => return Err(WorkError::fatal("fatal page")),
            }
        }
        let active = self.active.lock().unwrap();
        let mut packet_ids: Vec<_> = active
            .get(&local_account)
            .into_iter()
            .flat_map(BTreeSet::iter)
            .copied()
            .filter(|packet_id| cursor.is_none_or(|cursor| *packet_id > cursor))
            .take(limit + 1)
            .collect();
        let has_more = packet_ids.len() > limit;
        packet_ids.truncate(limit);
        Ok(WorkPage {
            next_cursor: has_more.then(|| *packet_ids.last().unwrap()),
            packet_ids,
        })
    }

    fn reconcile(&self, local_account: AccountId, packet_id: PacketId) -> WorkResult {
        self.reconcile_calls
            .lock()
            .unwrap()
            .push((local_account, packet_id, self.clock.now()));
        if let Some(entered) = &self.entered {
            let (lock, ready) = &**entered;
            *lock.lock().unwrap() = true;
            ready.notify_all();
        }
        if let Some(release) = &self.release {
            let (lock, released) = &**release;
            let mut value = lock.lock().unwrap();
            while !*value {
                value = released.wait(value).unwrap();
            }
        }
        match self
            .results
            .lock()
            .unwrap()
            .get_mut(&(local_account, packet_id))
            .and_then(VecDeque::pop_front)
            .unwrap_or(NextResult::Completed)
        {
            NextResult::Completed => {
                self.remove(local_account, packet_id);
                WorkResult::Completed
            }
            NextResult::Terminal => {
                self.remove(local_account, packet_id);
                WorkResult::Terminal
            }
            NextResult::Retryable => WorkResult::Retryable("transient".to_owned()),
            NextResult::Fatal => WorkResult::Fatal("fatal".to_owned()),
        }
    }
}

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct RealAccount {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    authorization: GovernanceEnvelope,
    manifest: DeviceManifest,
}

impl RealAccount {
    fn new(mnemonic: &str, marker: u8) -> Self {
        let root = AccountMnemonic::import(mnemonic)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap();
        let authorization = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([marker.wrapping_add(40); 32]),
                MailboxInboxId::from_bytes([marker.wrapping_add(1); 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let governance =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorization))
                .unwrap();
        let manifest = governance.authority_snapshot().unwrap().manifest().clone();
        Self {
            root,
            device,
            authorization,
            manifest,
        }
    }

    fn account_id(&self) -> AccountId {
        self.root.account_id()
    }

    fn governance(&self) -> Vec<GovernanceEnvelope> {
        vec![self.authorization.clone()]
    }

    fn hub_card(&self, marker: u8) -> hub_core::hub_card::HubCard {
        let entry = self
            .manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.device_id == self.device.device_id())
            .unwrap();
        self.device
            .sign_hub_card(HubCardUnsigned {
                version: WireVersion::new(),
                account_id: self.account_id(),
                rotation_epoch: 1,
                signer_device_id: self.device.device_id(),
                signer_device_generation: self.device.generation(),
                signer_public_key: self.device.signing_key().public_key(),
                iroh_endpoint_id: entry.iroh_endpoint_id,
                route: None,
                manifest_id: self.manifest.manifest_id,
                manifest_generation: self.manifest.id_body.generation,
                inline_manifest_proof: None,
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([marker; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: self.manifest.id_body.mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([marker; 16]),
            })
            .unwrap()
    }
}

struct RealPair {
    local: RealAccount,
    sender: RealAccount,
}

impl RealPair {
    fn new(marker: u8) -> Self {
        Self {
            local: RealAccount::new(MNEMONIC_A, marker),
            sender: RealAccount::new(MNEMONIC_B, marker.wrapping_add(20)),
        }
    }

    fn install_local(&self, app: &HubApp) {
        app.store()
            .governance()
            .append(&self.local.authorization, &[])
            .unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(&self.local.manifest, &self.local.governance())
            .unwrap();
        app.persist_validated_manifest(&catalog, self.local.manifest.manifest_id)
            .unwrap();
        app.rebuild_account(self.local.account_id(), &[]).unwrap();
        app.rebuild_account_view(self.local.account_id()).unwrap();
    }

    fn stage_friend_request(&self, store: &Store, marker: u8) -> PacketId {
        store
            .peer_governance()
            .merge_verified_closure(
                self.local.account_id(),
                self.sender.account_id(),
                &self.sender.governance(),
            )
            .unwrap();
        let event = self.request_event(marker);
        let proof = RelationshipLaneProofCarrier::active(RelationshipLaneProof {
            version: WireVersion::new(),
            target_event_id: event.unsigned.event_id,
            events: RelationshipLaneEvents::new(vec![event.clone()]).unwrap(),
        });
        let governance =
            validate_complete_governance(self.sender.account_id(), &self.sender.governance())
                .unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog
            .seed_from_complete_governance(
                &self.sender.manifest,
                &self.sender.governance(),
                &governance,
            )
            .unwrap();
        let lane = reduce_relationship_lane(RelationshipLaneInput {
            selector: RelationshipLaneSelector {
                event_account: self.sender.account_id(),
                peer_account: self.local.account_id(),
                device_id: self.sender.device.device_id(),
                device_generation: self.sender.device.generation(),
            },
            governance: &governance,
            events: std::slice::from_ref(&event),
            freeze_openings: &[],
            manifests: &catalog,
            quarantine: RelationshipLaneQuarantine::default(),
        })
        .unwrap();
        let payload = FriendRequestPayload {
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([marker; 16]),
            proof: proof.clone(),
            return_hub_card: self.sender.hub_card(marker),
            display_name: FriendDisplayName::new("Sender".to_owned()).unwrap(),
            small_avatar: None,
            ext: Default::default(),
        };
        let plaintext = encode_canonical_body(&payload).unwrap();
        let envelope = encrypt_packet(
            &self.sender.device,
            &self.sender.manifest,
            &self.local.manifest,
            PacketMetadata {
                delivery_id: DeliveryId::from_bytes([marker; 16]),
                delivery_revision: 0,
                packet_seq: u64::from(marker),
                created_at_ms: 1_000 + u64::from(marker),
                expires_at_ms: None,
                kind: PacketKind::FRIEND_REQUEST,
                content_type: ContentType::new(FRIEND_REQUEST_CONTENT_TYPE.to_owned()).unwrap(),
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            &plaintext,
            &mut PatternEntropy(marker.wrapping_add(80)),
        )
        .unwrap();
        let (verified, opened) = decrypt_verified_packet(
            &self.local.device,
            &self.local.manifest,
            &self.sender.manifest,
            &envelope,
            10_000,
        )
        .unwrap();
        let body = RelationshipStagingHashBody {
            version: WireVersion::new(),
            local_account: self.local.account_id(),
            packet_id: envelope.packet_id,
            delivery_id: envelope.delivery_id,
            delivery_revision: envelope.delivery_revision,
            target_event_id: event.unsigned.event_id,
            relationship_descriptor: RelationshipDocumentIdBody {
                version: WireVersion::new(),
                owner_account: self.local.account_id(),
                peer_account: self.sender.account_id(),
                generation: 1,
            },
            proof,
            governance: RelationshipGovernanceEvidence::new(self.sender.governance()).unwrap(),
            records: RelationshipDocumentRecords::new(vec![
                RelationshipDocumentRecord::relationship_event(&event).unwrap(),
            ])
            .unwrap(),
        };
        let staging_hash = derive_relationship_staging_hash(&body).unwrap();
        let staging = RelationshipStaging {
            version: body.version,
            local_account: body.local_account,
            packet_id: body.packet_id,
            delivery_id: body.delivery_id,
            delivery_revision: body.delivery_revision,
            target_event_id: body.target_event_id,
            relationship_descriptor: body.relationship_descriptor,
            proof: body.proof,
            governance: body.governance,
            records: body.records,
            staging_hash,
        };
        store
            .relationships()
            .receive_staged_relationship(&verified, &opened, &staging, &lane, |context| {
                Ok(self.verified_receipt(context))
            })
            .unwrap();
        envelope.packet_id
    }

    fn request_event(&self, marker: u8) -> SignedRelationshipEvent {
        let requested = RelationshipContactRequested {
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([marker; 16]),
            peer_account: self.local.account_id(),
            display_name: FriendDisplayName::new("Sender".to_owned()).unwrap(),
            avatar_included: false,
        };
        let id_body = RelationshipEventIdBody {
            version: WireVersion::new(),
            account_id: self.sender.account_id(),
            peer_account: self.local.account_id(),
            author_device_id: self.sender.device.device_id(),
            author_device_generation: self.sender.device.generation(),
            author_manifest_id: self.sender.manifest.manifest_id,
            lane_seq: 1,
            previous_event_id: None,
            causal_parents: RelationshipCausalParents::new(Vec::new()).unwrap(),
            created_at_ms: 1_000 + u64::from(marker),
            event_kind: RelationshipEventKind::CONTACT_REQUESTED,
            event_body: BoundedBytes::new(encode_canonical_body(&requested).unwrap()).unwrap(),
        };
        self.sender
            .device
            .sign_relationship_event(RelationshipEventUnsigned {
                version: WireVersion::new(),
                event_id: derive_relationship_event_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap()
    }

    fn verified_receipt(&self, context: InboxReceiveContext<'_>) -> hub_crypto::VerifiedReceipt {
        let receipt = self
            .local
            .device
            .sign_receipt(ReceiptUnsigned {
                version: WireVersion::new(),
                delivery_id: context.envelope.delivery_id,
                delivery_revision: context.envelope.delivery_revision,
                packet_id: context.envelope.packet_id,
                sender_account: context.envelope.from_account,
                receiver_account: context.envelope.to_account,
                receiving_device: self.local.device.device_id(),
                receiving_device_generation: self.local.device.generation(),
                recipient_manifest_id: context.envelope.recipient_manifest_id,
                receipt_seq: context.receipt_seq,
                status: ReceiptStatus::RECEIVED,
                received_at_ms: 2_000 + context.receipt_seq,
                ext: Default::default(),
            })
            .unwrap();
        verify_receipt_for_manifest(&receipt, &self.local.manifest).unwrap()
    }
}

fn config() -> RelationshipPublicationRuntimeConfig {
    config_with_limits(8, 2, 8)
}

fn config_with_limits(
    page_limit: usize,
    max_pages_per_sweep: usize,
    max_markers_per_sweep: usize,
) -> RelationshipPublicationRuntimeConfig {
    RelationshipPublicationRuntimeConfig::new(
        Duration::from_secs(60),
        page_limit,
        max_pages_per_sweep,
        max_markers_per_sweep,
        Duration::from_millis(100),
        Duration::from_millis(400),
    )
    .unwrap()
}

struct TestApp {
    app: Arc<HubApp>,
    _directory: tempfile::TempDir,
}

fn app() -> TestApp {
    let directory = tempfile::tempdir().unwrap();
    TestApp {
        app: Arc::new(HubApp::open(Some(directory.path())).unwrap()),
        _directory: directory,
    }
}

/// Waits until `count` reads `expected`, for up to ten seconds of real time: the passes it
/// counts run on the blocking pool, which a loaded machine may leave waiting far longer than any
/// fixed number of scheduler turns.
async fn wait_for_count(count: impl Fn() -> usize, expected: usize) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if count() == expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    panic!("expected count {expected}, got {}", count());
}

async fn wait_for_stopped(
    snapshots: &mut watch::Receiver<Option<RelationshipPublicationRuntimeSnapshot>>,
) -> RelationshipPublicationRuntimeSnapshot {
    for _ in 0..100 {
        if let Some(snapshot) = snapshots.borrow().clone()
            && !snapshot.running
        {
            return snapshot;
        }
        snapshots.changed().await.unwrap();
    }
    panic!("runtime did not publish stopped snapshot");
}

async fn wait_for_trigger(
    snapshots: &mut watch::Receiver<Option<RelationshipPublicationRuntimeSnapshot>>,
    trigger: RelationshipPublicationRuntimeTrigger,
) {
    for _ in 0..100 {
        if snapshots
            .borrow()
            .as_ref()
            .is_some_and(|snapshot| snapshot.trigger == trigger)
        {
            return;
        }
        snapshots.changed().await.unwrap();
    }
    panic!("runtime did not publish {trigger:?} snapshot");
}

#[tokio::test]
async fn startup_recovers_real_staged_marker_after_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let pair = RealPair::new(41);
    let packet_id = {
        let app = HubApp::open(Some(directory.path())).unwrap();
        pair.install_local(&app);
        let packet_id = pair.stage_friend_request(app.store(), 51);
        assert!(
            app.store()
                .relationships()
                .load_staged_publication(pair.local.account_id(), packet_id)
                .unwrap()
                .is_some()
        );
        packet_id
    };

    let reopened = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let mut runtime = RelationshipPublicationRuntime::spawn(
        Arc::clone(&reopened),
        pair.local.account_id(),
        config(),
    )
    .unwrap();
    let snapshot = runtime.wait_startup().await.unwrap();
    assert_eq!(snapshot.report.completed, 1);
    assert!(
        reopened
            .store()
            .relationships()
            .load_staged_publication(pair.local.account_id(), packet_id)
            .unwrap()
            .is_none()
    );
    assert!(
        reopened
            .store()
            .account_views()
            .load_current_checkpoint(pair.local.account_id())
            .unwrap()
            .is_some()
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn multi_page_continuation_exhausts_cursor_cycle() {
    let app = app();
    let clock = Arc::new(ManualClock::new());
    let worker = Arc::new(PagedRecoveryWorker::new(Arc::clone(&clock)));
    for packet_id in [PACKET_A, PACKET_B, PACKET_C, PACKET_D] {
        worker.insert(ACCOUNT_A, packet_id);
    }
    let mut runtime = RelationshipPublicationRuntime::spawn_with_worker(
        app.app,
        ACCOUNT_A,
        config_with_limits(2, 1, 2),
        worker.clone(),
        clock,
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    wait_for_count(|| worker.reconcile_call_count(), 4).await;
    let calls = worker.page_calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].1, None);
    assert_eq!(calls[1].1, Some(PACKET_B));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn bounded_page_continuation_snapshot_reports_pending_estimate() {
    let app = app();
    let clock = Arc::new(ManualClock::new());
    let worker = Arc::new(PagedRecoveryWorker::new(Arc::clone(&clock)));
    for packet_id in [PACKET_A, PACKET_B, PACKET_C, PACKET_D] {
        worker.insert(ACCOUNT_A, packet_id);
    }
    let mut runtime = RelationshipPublicationRuntime::spawn_with_worker(
        app.app,
        ACCOUNT_A,
        config_with_limits(2, 1, 2),
        worker,
        clock,
    )
    .unwrap();

    let startup = runtime.wait_startup().await.unwrap();
    assert_eq!(
        startup.trigger,
        RelationshipPublicationRuntimeTrigger::Startup
    );
    assert!(startup.pending_estimate >= 1);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn work_cap_continues_pending_page_without_refetch() {
    let app = app();
    let clock = Arc::new(ManualClock::new());
    let worker = Arc::new(PagedRecoveryWorker::new(Arc::clone(&clock)));
    for packet_id in [PACKET_A, PACKET_B, PACKET_C, PACKET_D] {
        worker.insert(ACCOUNT_A, packet_id);
    }
    let mut runtime = RelationshipPublicationRuntime::spawn_with_worker(
        app.app,
        ACCOUNT_A,
        config_with_limits(4, 2, 1),
        worker.clone(),
        clock,
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    wait_for_count(|| worker.reconcile_call_count(), 4).await;
    assert_eq!(worker.page_call_count(), 1);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn retry_and_fatal_entries_prune_only_after_complete_cycle() {
    let clock = Arc::new(ManualClock::new());
    let worker = Arc::new(PagedRecoveryWorker::new(Arc::clone(&clock)));
    for packet_id in [PACKET_A, PACKET_B, PACKET_C] {
        worker.insert(ACCOUNT_A, packet_id);
    }
    worker.set_results(ACCOUNT_A, PACKET_A, [NextResult::Retryable]);
    worker.set_results(ACCOUNT_A, PACKET_B, [NextResult::Fatal]);
    let config = config_with_limits(1, 1, 1);
    let worker_dyn: Arc<dyn RecoveryWorker> = worker.clone();
    let clock_dyn: Arc<dyn MonotonicClock> = clock.clone();
    let mut state = RuntimeState::default();

    sweep(
        ACCOUNT_A,
        &config,
        &worker_dyn,
        &clock_dyn,
        &mut state,
        RelationshipPublicationRuntimeTrigger::Startup,
    )
    .await;
    assert!(state.retries.contains_key(&PACKET_A));
    worker.remove(ACCOUNT_A, PACKET_A);
    sweep(
        ACCOUNT_A,
        &config,
        &worker_dyn,
        &clock_dyn,
        &mut state,
        RelationshipPublicationRuntimeTrigger::Continuation,
    )
    .await;
    assert!(state.retries.contains_key(&PACKET_A));
    assert!(state.fatal_markers.contains(&PACKET_B));
    worker.remove(ACCOUNT_A, PACKET_B);
    sweep(
        ACCOUNT_A,
        &config,
        &worker_dyn,
        &clock_dyn,
        &mut state,
        RelationshipPublicationRuntimeTrigger::Continuation,
    )
    .await;
    assert!(state.retries.contains_key(&PACKET_A));
    assert!(state.fatal_markers.contains(&PACKET_B));
    let snapshot = sweep(
        ACCOUNT_A,
        &config,
        &worker_dyn,
        &clock_dyn,
        &mut state,
        RelationshipPublicationRuntimeTrigger::Wake,
    )
    .await;
    assert!(state.retries.is_empty());
    assert!(state.fatal_markers.is_empty());
    assert!(!snapshot.degraded);
    assert_eq!(snapshot.pending_estimate, 0);
    assert!(snapshot.last_error.is_none());
}

#[tokio::test]
async fn deferred_snapshot_preserves_fatal_disposition_until_marker_pruned() {
    let app = app();
    let clock = Arc::new(ManualClock::new());
    let worker = Arc::new(PagedRecoveryWorker::new(Arc::clone(&clock)));
    worker.insert(ACCOUNT_A, PACKET_A);
    worker.set_results(ACCOUNT_A, PACKET_A, [NextResult::Fatal]);
    let mut runtime = RelationshipPublicationRuntime::spawn_with_worker(
        app.app,
        ACCOUNT_A,
        config(),
        worker.clone(),
        clock,
    )
    .unwrap();

    let startup = runtime.wait_startup().await.unwrap();
    assert!(startup.fatal);
    assert_eq!(startup.fatal_count, 1);
    assert_eq!(
        startup.disposition,
        RelationshipPublicationRuntimeDisposition::Fatal
    );
    let deferred = runtime.reconcile_now().await.unwrap();
    assert_eq!(deferred.report.deferred, 1);
    assert!(deferred.fatal);
    assert_eq!(deferred.fatal_count, 1);
    assert_eq!(
        deferred.disposition,
        RelationshipPublicationRuntimeDisposition::Fatal
    );
    assert_eq!(deferred.last_error, startup.last_error);

    worker.remove(ACCOUNT_A, PACKET_A);
    let pruned = runtime.reconcile_now().await.unwrap();
    assert!(!pruned.fatal);
    assert_eq!(pruned.fatal_count, 0);
    assert_eq!(
        pruned.disposition,
        RelationshipPublicationRuntimeDisposition::Healthy
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn marker_deadline_blocks_wake_and_manual_pressure() {
    let app = app();
    let clock = Arc::new(ManualClock::new());
    let worker = Arc::new(PagedRecoveryWorker::new(Arc::clone(&clock)));
    worker.insert(ACCOUNT_A, PACKET_A);
    worker.set_results(
        ACCOUNT_A,
        PACKET_A,
        [NextResult::Retryable, NextResult::Completed],
    );
    let mut runtime = RelationshipPublicationRuntime::spawn_with_worker(
        app.app,
        ACCOUNT_A,
        config(),
        worker.clone(),
        clock.clone(),
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    for _ in 0..32 {
        runtime.wake().unwrap();
    }
    let manual = runtime.reconcile_now().await.unwrap();
    assert!(manual.report.deferred > 0);
    assert_eq!(worker.reconcile_call_count(), 1);
    let first = RetryState::next(
        None,
        clock.now(),
        &config(),
        jitter_seed(ACCOUNT_A, Some(PACKET_A)),
    );
    runtime.wake().unwrap();
    clock.advance(first.at - clock.now());
    wait_for_count(|| worker.reconcile_call_count(), 2).await;
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn full_manual_command_queue_surfaces_external_failure() {
    let app = app();
    let clock = Arc::new(ManualClock::new());
    let worker = Arc::new(PagedRecoveryWorker::new(Arc::clone(&clock)));
    let mut runtime = RelationshipPublicationRuntime::spawn_with_worker(
        Arc::clone(&app.app),
        ACCOUNT_A,
        config(),
        worker,
        clock,
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    let (reply, response) = oneshot::channel();
    runtime
        .wake
        .commands
        .try_send(RuntimeCommand::Manual { reply })
        .unwrap();

    assert!(app.app.signal_relationship_publication_failure(
        ACCOUNT_A,
        "external publication failure".to_owned()
    ));
    let snapshot = response.await.unwrap();

    assert_eq!(
        snapshot.trigger,
        RelationshipPublicationRuntimeTrigger::Manual
    );
    assert!(snapshot.degraded);
    assert_eq!(
        snapshot.last_error.as_deref(),
        Some("external publication failure")
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn account_deadline_blocks_all_triggers_and_grows_backoff() {
    let app = app();
    let clock = Arc::new(ManualClock::new());
    let started_at = clock.now();
    let worker = Arc::new(PagedRecoveryWorker::new(Arc::clone(&clock)));
    worker.insert(ACCOUNT_A, PACKET_A);
    worker.insert(ACCOUNT_A, PACKET_B);
    worker.fail_pages([
        PageFailure::Pass,
        PageFailure::Retryable,
        PageFailure::Retryable,
    ]);
    let mut test_config = config_with_limits(1, 2, 2);
    test_config.interval = Duration::from_millis(10);
    let mut runtime = RelationshipPublicationRuntime::spawn_with_worker(
        app.app,
        ACCOUNT_A,
        test_config,
        worker.clone(),
        clock.clone(),
    )
    .unwrap();
    let mut snapshots = runtime.subscribe();
    runtime.wait_startup().await.unwrap();
    assert_eq!(worker.page_call_count(), 2);
    clock.advance(test_config.interval);
    wait_for_trigger(
        &mut snapshots,
        RelationshipPublicationRuntimeTrigger::Interval,
    )
    .await;
    for _ in 0..32 {
        runtime.wake().unwrap();
    }
    runtime.reconcile_now().await.unwrap();
    assert_eq!(worker.page_call_count(), 2);

    let first = RetryState::next(None, started_at, &test_config, jitter_seed(ACCOUNT_A, None));
    clock.advance(first.at - clock.now());
    wait_for_count(|| worker.page_call_count(), 3).await;
    let second = RetryState::next(
        Some(first),
        clock.now(),
        &test_config,
        jitter_seed(ACCOUNT_A, None),
    );
    for _ in 0..16 {
        runtime.wake().unwrap();
    }
    runtime.reconcile_now().await.unwrap();
    assert_eq!(worker.page_call_count(), 3);
    runtime.wake().unwrap();
    clock.advance(second.at - clock.now());
    wait_for_count(|| worker.page_call_count(), 4).await;
    runtime.shutdown().await.unwrap();
}

/// A wake queued while the account waits out its retry asks for the pass the retry deadline runs
/// anyway: that pass answers it, and no second pass follows it.
#[tokio::test]
async fn a_wake_queued_before_a_retry_pass_is_answered_by_it() {
    let app = app();
    let clock = Arc::new(ManualClock::new());
    let started_at = clock.now();
    let worker = Arc::new(PagedRecoveryWorker::new(Arc::clone(&clock)));
    worker.insert(ACCOUNT_A, PACKET_A);
    worker.fail_pages([PageFailure::Retryable]);
    let test_config = config_with_limits(1, 2, 2);
    let mut runtime = RelationshipPublicationRuntime::spawn_with_worker(
        app.app,
        ACCOUNT_A,
        test_config,
        worker.clone(),
        clock.clone(),
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    assert_eq!(worker.page_call_count(), 1);

    // The wake is queued and the deadline passes before the runtime runs again.
    let retry = RetryState::next(None, started_at, &test_config, jitter_seed(ACCOUNT_A, None));
    runtime.wake().unwrap();
    clock.advance(retry.at - clock.now());
    // A manual pass queues behind whatever the wake left: its answer comes after both.
    let manual = runtime.reconcile_now().await.unwrap();
    assert_eq!(
        manual.trigger,
        RelationshipPublicationRuntimeTrigger::Manual
    );
    // The startup, the retry pass and the manual pass page once each.
    assert_eq!(worker.page_call_count(), 3);
    runtime.shutdown().await.unwrap();
}

#[test]
fn wake_coalescing_keeps_the_manual_request_and_stops_at_its_boundary() {
    let (commands, mut received) = mpsc::channel(4);
    let (reply, mut response) = oneshot::channel();
    commands.try_send(RuntimeCommand::Wake).unwrap();
    commands.try_send(RuntimeCommand::Manual { reply }).unwrap();
    commands.try_send(RuntimeCommand::Wake).unwrap();
    let mut manual = None;

    coalesce_queued_wakes(&mut received, &mut manual);

    assert!(manual.is_some());
    assert_eq!(received.len(), 1);
    assert!(matches!(
        response.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    coalesce_queued_wakes(&mut received, &mut manual);
    assert_eq!(
        received.len(),
        1,
        "the pending manual command keeps its position"
    );
    drop(manual.take());
    coalesce_queued_wakes(&mut received, &mut manual);
    assert!(received.is_empty());
}

#[test]
fn exponential_backoff_grows_caps_and_keeps_cap_jitter() {
    let config = config();
    let now = Instant::now();
    let seed_a = jitter_seed(ACCOUNT_A, Some(PACKET_A));
    let seed_b = jitter_seed(ACCOUNT_A, Some(PACKET_B));
    let first = RetryState::next(None, now, &config, seed_a);
    let second = RetryState::next(Some(first), now, &config, seed_a);
    let third = RetryState::next(Some(second), now, &config, seed_a);
    let fourth = RetryState::next(Some(third), now, &config, seed_a);
    let other_at_cap = RetryState::next(Some(third), now, &config, seed_b);
    assert!((Duration::from_millis(75)..=Duration::from_millis(100)).contains(&(first.at - now)));
    assert!((Duration::from_millis(150)..=Duration::from_millis(200)).contains(&(second.at - now)));
    assert!((Duration::from_millis(300)..=Duration::from_millis(400)).contains(&(third.at - now)));
    assert!((Duration::from_millis(300)..=Duration::from_millis(400)).contains(&(fourth.at - now)));
    assert!(
        (Duration::from_millis(300)..=Duration::from_millis(400))
            .contains(&(other_at_cap.at - now))
    );
    assert_ne!(fourth.at, other_at_cap.at);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropped_handle_keeps_owner_until_blocked_worker_exits() {
    let app = app();
    let clock = Arc::new(ManualClock::new());
    let (worker, entered, release) =
        PagedRecoveryWorker::blocking(Arc::clone(&clock), ACCOUNT_A, PACKET_A);
    let runtime = RelationshipPublicationRuntime::spawn_with_worker(
        Arc::clone(&app.app),
        ACCOUNT_A,
        config(),
        Arc::new(worker),
        clock.clone(),
    )
    .unwrap();
    let mut snapshots = runtime.subscribe();
    let entered_wait = Arc::clone(&entered);
    tokio::task::spawn_blocking(move || {
        let (lock, ready) = &*entered_wait;
        let mut value = lock.lock().unwrap();
        while !*value {
            value = ready.wait(value).unwrap();
        }
    })
    .await
    .unwrap();
    drop(runtime);
    assert!(matches!(
        RelationshipPublicationRuntime::spawn_with_worker(
            Arc::clone(&app.app),
            ACCOUNT_A,
            config(),
            Arc::new(PagedRecoveryWorker::new(Arc::clone(&clock))),
            clock.clone(),
        ),
        Err(RelationshipPublicationRuntimeError::DuplicateOwner)
    ));
    let (lock, released) = &*release;
    *lock.lock().unwrap() = true;
    released.notify_all();
    let stopped = wait_for_stopped(&mut snapshots).await;
    assert!(!stopped.running);
    for _ in 0..100 {
        match RelationshipPublicationRuntime::spawn_with_worker(
            Arc::clone(&app.app),
            ACCOUNT_A,
            config(),
            Arc::new(PagedRecoveryWorker::new(Arc::clone(&clock))),
            clock.clone(),
        ) {
            Ok(runtime) => {
                runtime.shutdown().await.unwrap();
                return;
            }
            Err(RelationshipPublicationRuntimeError::DuplicateOwner) => {
                tokio::task::yield_now().await;
            }
            Err(error) => panic!("unexpected owner error: {error}"),
        }
    }
    panic!("owner lease was not released after supervisor exit");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_shutdown_joins_inflight_attempt() {
    let app = app();
    let clock = Arc::new(ManualClock::new());
    let (worker, entered, release) =
        PagedRecoveryWorker::blocking(Arc::clone(&clock), ACCOUNT_A, PACKET_A);
    let runtime = RelationshipPublicationRuntime::spawn_with_worker(
        app.app,
        ACCOUNT_A,
        config(),
        Arc::new(worker),
        clock,
    )
    .unwrap();
    let entered_wait = Arc::clone(&entered);
    tokio::task::spawn_blocking(move || {
        let (lock, ready) = &*entered_wait;
        let mut value = lock.lock().unwrap();
        while !*value {
            value = ready.wait(value).unwrap();
        }
    })
    .await
    .unwrap();
    let shutdown = tokio::spawn(runtime.shutdown());
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    assert!(!shutdown.is_finished());
    let (lock, released) = &*release;
    *lock.lock().unwrap() = true;
    released.notify_all();
    shutdown.await.unwrap().unwrap();
}

#[tokio::test]
async fn channel_close_publishes_stopped_then_releases_owner() {
    let app = app();
    let clock = Arc::new(ManualClock::new());
    let runtime = RelationshipPublicationRuntime::spawn_with_worker(
        Arc::clone(&app.app),
        ACCOUNT_A,
        config(),
        Arc::new(PagedRecoveryWorker::new(Arc::clone(&clock))),
        clock.clone(),
    )
    .unwrap();
    let mut snapshots = runtime.subscribe();
    drop(runtime);
    assert!(!wait_for_stopped(&mut snapshots).await.running);
    for _ in 0..100 {
        if let Ok(next) = RelationshipPublicationRuntime::spawn_with_worker(
            Arc::clone(&app.app),
            ACCOUNT_A,
            config(),
            Arc::new(PagedRecoveryWorker::new(Arc::clone(&clock))),
            clock.clone(),
        ) {
            next.shutdown().await.unwrap();
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("owner lease remained after channel-close exit");
}

#[tokio::test]
async fn account_isolation_keeps_other_account_markers_untouched() {
    let app = app();
    let clock = Arc::new(ManualClock::new());
    let worker = Arc::new(PagedRecoveryWorker::new(Arc::clone(&clock)));
    worker.insert(ACCOUNT_A, PACKET_A);
    worker.insert(ACCOUNT_B, PACKET_B);
    worker.set_results(ACCOUNT_A, PACKET_A, [NextResult::Terminal]);
    let mut runtime = RelationshipPublicationRuntime::spawn_with_worker(
        app.app,
        ACCOUNT_A,
        config(),
        worker.clone(),
        clock,
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    assert_eq!(worker.reconcile_call_count(), 1);
    assert!(
        worker
            .active
            .lock()
            .unwrap()
            .get(&ACCOUNT_B)
            .unwrap()
            .contains(&PACKET_B)
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn fatal_account_failure_degrades_without_timer_spin() {
    let app = app();
    let clock = Arc::new(ManualClock::new());
    let worker = Arc::new(PagedRecoveryWorker::new(Arc::clone(&clock)));
    worker.fail_pages([PageFailure::Fatal]);
    let mut runtime = RelationshipPublicationRuntime::spawn_with_worker(
        app.app,
        ACCOUNT_A,
        config(),
        worker.clone(),
        clock.clone(),
    )
    .unwrap();
    let startup = runtime.wait_startup().await.unwrap();
    assert!(startup.degraded);
    assert_eq!(startup.report.fatal, 1);
    clock.advance(Duration::from_secs(3_600));
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }
    assert_eq!(worker.page_call_count(), 1);
    runtime.shutdown().await.unwrap();
}

/// P2 #3: a friend operation waiting for a publication in flight wakes the runtime past the
/// marker's backoff; an ordinary wake does not (`marker_deadline_blocks_wake_and_manual_pressure`).
#[tokio::test]
async fn a_waiting_operation_retries_the_marker_past_its_backoff() {
    let app = app();
    let wakes = Arc::clone(&app.app.relationship_publication_wakes);
    let clock = Arc::new(ManualClock::new());
    let worker = Arc::new(PagedRecoveryWorker::new(Arc::clone(&clock)));
    worker.insert(ACCOUNT_A, PACKET_A);
    worker.set_results(
        ACCOUNT_A,
        PACKET_A,
        [NextResult::Retryable, NextResult::Completed],
    );
    let mut runtime = RelationshipPublicationRuntime::spawn_with_worker(
        Arc::clone(&app.app),
        ACCOUNT_A,
        config(),
        worker.clone(),
        clock.clone(),
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    assert_eq!(worker.reconcile_call_count(), 1);

    assert!(wakes.signal_settle(ACCOUNT_A));
    wait_for_count(|| worker.reconcile_call_count(), 2).await;
    runtime.shutdown().await.unwrap();
}

/// P2 #9: a runtime with nothing pending arms no timer: however far the clock moves, no pass
/// runs until something wakes it.
#[tokio::test]
async fn a_healthy_runtime_sweeps_on_no_interval() {
    let app = app();
    let clock = Arc::new(ManualClock::new());
    let worker = Arc::new(PagedRecoveryWorker::new(Arc::clone(&clock)));
    let mut runtime = RelationshipPublicationRuntime::spawn_with_worker(
        Arc::clone(&app.app),
        ACCOUNT_A,
        config(),
        worker.clone(),
        clock.clone(),
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    assert_eq!(worker.page_call_count(), 1);

    for _ in 0..3 {
        clock.advance(config().interval);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        worker.page_call_count(),
        1,
        "no interval pass while healthy"
    );
    runtime.reconcile_now().await.unwrap();
    assert_eq!(worker.page_call_count(), 2);
    runtime.shutdown().await.unwrap();
}
