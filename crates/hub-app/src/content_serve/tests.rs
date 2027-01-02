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
                None,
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
        Transfers::default(),
        None,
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
        Transfers::default(),
        None,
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
// ADR 0055 plan slice S23c1, decision 21: the scoped-attachment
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
        file_name: hub_core::content::ContentFileName::new("attachment.bin".to_owned()).unwrap(),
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
        async move { throttle(&app, signals, active, Some(request), bytes, pacer, None).await },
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
            Arc::clone(&pacer),
            None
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
    admit_member_at(fixture, 1_140)
}

/// [`admit_member`], invited at `invited_at_ms` and joining 10 ms later.
fn admit_member_at(fixture: &ScopedAttachmentFixture, invited_at_ms: u64) -> AdmittedMember {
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
        .invite(fixture.device(), room_id, member_account_id, invited_at_ms)
        .unwrap();
    let space_operations = space_scope_operations_for_tests(fixture.app.store(), room_id).unwrap();
    member
        .import_operations(room_id, space_operations, Vec::new())
        .unwrap();
    let request = member
        .request_join(member_device, &ticket, invited_at_ms + 10)
        .unwrap();
    let acceptance = member
        .accept_join(member_device, &ticket, request, invited_at_ms + 10)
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
                ext: Default::default(),
                version: WireVersion::new(),
                device_id: replacement.device_id(),
                device_generation: replacement.generation(),
                signing_public_key: replacement.signing_key().public_key(),
                encryption_public_key: replacement.encryption_key().public_key(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([0xf4; 32]),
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
        hub_viewbase::ValidatedGovernanceClosure::validate(member.account_id, operations).unwrap();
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
            Arc::clone(&cursor),
            None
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
            Arc::clone(&cursor),
            None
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
        // This metadata-only owner-lookup test stands in for a completed byte/tag check.
        // Actual verification and crash recovery use real ciphertext in content_reconcile tests.
        let record = app
            .store()
            .content_pins()
            .get(ContentId::from_bytes([content; 32]))
            .unwrap()
            .unwrap();
        assert!(
            app.store()
                .content_pins()
                .confirm_content_pin(record.content_id, record.revision, hash, 64, 1)
                .unwrap()
        );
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
    // The join lies past the clock-skew margin after the attachment (HUNT-sync-3/4), so the
    // reference is below the member's history floor.
    let member = admit_member_at(
        &fixture,
        1_140 + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 1_000,
    );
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
async fn scoped_attachment_transfer_is_rejected_when_channel_access_is_revoked_after_admission() {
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
            None,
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

/// M20: a peer holding no permit learns nothing of a held copy -- a paused or busy copy
/// refuses it as a blob this device does not hold, never as `RateLimited`.
#[tokio::test]
async fn a_peer_without_a_permit_cannot_tell_a_held_copy_from_none() {
    let fixture = setup_scoped_attachment_fixture().await;
    make_copy(&fixture);
    let stranger = IrohEndpointId::from_bytes([0x77; 32]);
    let active = Arc::new(AtomicU16::new(0));
    change_policy(&fixture, |policy| policy.paused = true);
    let refused = admit(&fixture, &allowed_signals(), &active, stranger).await;
    assert_eq!(refused.err(), Some(AbortReason::Permission));
    change_policy(&fixture, |policy| policy.paused = false);
    let busy = Arc::new(AtomicU16::new(u16::MAX));
    let refused = admit(&fixture, &allowed_signals(), &busy, stranger).await;
    assert_eq!(refused.err(), Some(AbortReason::Permission));
    let constrained = signals(
        crate::ContentResourceCondition::Constrained,
        crate::ContentResourceCondition::Allowed,
    );
    let refused = admit(&fixture, &constrained, &active, stranger).await;
    assert_eq!(refused.err(), Some(AbortReason::Permission));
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
            None,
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
            None,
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
        None,
    )
    .await;
    assert_eq!(stopped, Err(AbortReason::RateLimited));
    admission.release(&fixture.app).await;
}

/// Serving a copy asks the contribution settings for every written piece and reads none of them
/// from the store; a pause still stops the very next piece.
#[tokio::test(start_paused = true)]
async fn a_served_copys_pieces_read_the_settings_from_memory() {
    let fixture = setup_scoped_attachment_fixture().await;
    change_policy(&fixture, |policy| {
        policy.max_upload_bytes_per_second = 1_024 * 1_024;
    });
    let settings = fixture.app.store().content_resource_policy();
    let reads = settings.disk_reads();
    let pacer = Arc::new(BandwidthPacer::new());
    let piece = || {
        throttle(
            &fixture.app,
            allowed_signals(),
            Arc::new(AtomicU16::new(1)),
            Some(policy_request()),
            16 * 1_024,
            Arc::clone(&pacer),
            None,
        )
    };
    for _ in 0..64 {
        assert_eq!(piece().await, Ok(()));
    }
    change_policy(&fixture, |policy| policy.paused = true);
    assert_eq!(piece().await, Err(AbortReason::RateLimited));
    change_policy(&fixture, |policy| {
        policy.paused = false;
        policy.max_upload_bytes_per_second = 1_024;
    });
    let started = Instant::now();
    assert_eq!(piece().await, Ok(()));
    assert!(
        started.elapsed() >= Duration::from_secs(16),
        "the new rate paces the next piece"
    );
    assert_eq!(settings.disk_reads(), reads);
}

// The Space branch alone, for the scoped fixtures, which have no DM context.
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
        &Transfers::default(),
        blobs,
        signals,
        active_policy_serves,
        endpoint_id,
        request,
    )
    .await
}

// -----------------------------------------------------------------
// P6-S2: admitted-transfer caps and the throttle fast path.
// -----------------------------------------------------------------

fn transfer_slot(book: &Transfers, endpoint: u8, account: u8) -> TransferSlot {
    let mut slot = book
        .reserve(IrohEndpointId::from_bytes([endpoint; 32]))
        .unwrap_or_else(|reason| panic!("endpoint {endpoint} refused: {reason:?}"));
    slot.bind_account(AccountId::from_bytes([account; 32]))
        .unwrap_or_else(|reason| panic!("account {account} refused: {reason:?}"));
    slot
}

fn transfer_total(book: &Transfers) -> usize {
    book.counts().total
}

/// One endpoint holds 8 transfers, one account 12 over two endpoints; once 24
/// run, another account adds at most 4; a dropped slot is free again.
#[test]
fn endpoints_and_accounts_hold_at_most_their_share_of_running_transfers() {
    let book = Transfers::default();
    let mut account_a = (0..MAX_ENDPOINT_TRANSFERS)
        .map(|_| transfer_slot(&book, 1, 0xa1))
        .collect::<Vec<_>>();
    assert!(matches!(
        book.reserve(IrohEndpointId::from_bytes([1; 32])),
        Err(AbortReason::RateLimited)
    ));
    // The account's second device adds up to the account's share.
    for _ in MAX_ENDPOINT_TRANSFERS..MAX_ACCOUNT_TRANSFERS {
        account_a.push(transfer_slot(&book, 2, 0xa1));
    }
    let mut over = book.reserve(IrohEndpointId::from_bytes([2; 32])).unwrap();
    assert_eq!(
        over.bind_account(AccountId::from_bytes([0xa1; 32])),
        Err(AbortReason::RateLimited)
    );
    drop(over);
    assert_eq!(transfer_total(&book), usize::from(MAX_ACCOUNT_TRANSFERS));

    // A second account fills up to the pressure line.
    let mut account_b = (0..MAX_ENDPOINT_TRANSFERS)
        .map(|_| transfer_slot(&book, 3, 0xb1))
        .collect::<Vec<_>>();
    for _ in MAX_ENDPOINT_TRANSFERS..MAX_ACCOUNT_TRANSFERS {
        account_b.push(transfer_slot(&book, 4, 0xb1));
    }
    assert_eq!(transfer_total(&book), TRANSFER_PRESSURE);
    // Under pressure a further account keeps 4, not 12.
    let mut account_c = (0..MAX_ACCOUNT_TRANSFERS_UNDER_PRESSURE)
        .map(|_| transfer_slot(&book, 5, 0xc1))
        .collect::<Vec<_>>();
    let mut over = book.reserve(IrohEndpointId::from_bytes([5; 32])).unwrap();
    assert_eq!(
        over.bind_account(AccountId::from_bytes([0xc1; 32])),
        Err(AbortReason::RateLimited)
    );
    drop(over);
    // A slot that comes back is that account's again.
    account_c.pop();
    account_c.push(transfer_slot(&book, 5, 0xc1));
    // Every slot taken: even a fresh endpoint waits.
    let mut rest = Vec::new();
    while transfer_total(&book) < hub_net::MAX_CONCURRENT_BLOB_STREAMS {
        let account = 0xd0 + u8::try_from(rest.len()).unwrap();
        rest.push(
            book.reserve(IrohEndpointId::from_bytes([account; 32]))
                .unwrap(),
        );
    }
    assert!(matches!(
        book.reserve(IrohEndpointId::from_bytes([0xee; 32])),
        Err(AbortReason::RateLimited)
    ));
    drop((account_a, account_b, account_c, rest));
    let counts = book.counts();
    assert_eq!(counts.total, 0);
    assert!(counts.endpoints.is_empty() && counts.accounts.is_empty());
}

/// The endpoint and global caps are checked before a Space GET's permit is
/// spent: a GET over them is refused and its permit admits the next one.
#[tokio::test]
async fn a_get_over_its_endpoints_share_is_refused_before_its_permit_is_spent() {
    let fixture = setup_scoped_attachment_fixture().await;
    let endpoint_id = fixture.endpoint_id();
    let book = Transfers::default();
    let mut held = (0..MAX_ENDPOINT_TRANSFERS)
        .map(|_| book.reserve(endpoint_id).unwrap())
        .collect::<Vec<_>>();
    reserve_fixture_permit(&fixture, fixture.account_id, endpoint_id);
    let request = whole_blob_get_request(fixture.reference.ciphertext_blob_hash);
    let signals = allowed_signals();
    let admit = || {
        admit_get_with_dm(
            &fixture.app,
            None,
            &book,
            &fixture.blobs,
            &signals,
            Arc::new(AtomicU16::new(0)),
            Some(endpoint_id),
            &request,
        )
    };
    assert!(matches!(admit().await, Err(AbortReason::RateLimited)));
    assert_eq!(transfer_total(&book), usize::from(MAX_ENDPOINT_TRANSFERS));
    held.pop();
    let admission = admit()
        .await
        .expect("the permit the refused GET carried is still unspent");
    assert_eq!(transfer_total(&book), usize::from(MAX_ENDPOINT_TRANSFERS));
    admission.release(&fixture.app).await;
    assert_eq!(
        transfer_total(&book),
        usize::from(MAX_ENDPOINT_TRANSFERS) - 1
    );
    drop(held);
}

/// A member holding its eight streams does not stop another member's GET.
#[tokio::test]
async fn a_member_holding_its_streams_leaves_room_for_another_members_get() {
    let fixture = setup_scoped_attachment_fixture().await;
    let member = admit_member(&fixture);
    let book = Transfers::default();
    let held = (0..MAX_ENDPOINT_TRANSFERS)
        .map(|_| {
            let mut slot = book.reserve(member.endpoint_id).unwrap();
            slot.bind_account(member.account_id).unwrap();
            slot
        })
        .collect::<Vec<_>>();
    reserve_fixture_permit(&fixture, member.account_id, member.endpoint_id);
    let request = whole_blob_get_request(fixture.reference.ciphertext_blob_hash);
    let refused = admit_get_with_dm(
        &fixture.app,
        None,
        &book,
        &fixture.blobs,
        &allowed_signals(),
        Arc::new(AtomicU16::new(0)),
        Some(member.endpoint_id),
        &request,
    )
    .await;
    assert!(matches!(refused, Err(AbortReason::RateLimited)));
    let endpoint_id = fixture.endpoint_id();
    reserve_fixture_permit(&fixture, fixture.account_id, endpoint_id);
    let admitted = admit_get_with_dm(
        &fixture.app,
        None,
        &book,
        &fixture.blobs,
        &allowed_signals(),
        Arc::new(AtomicU16::new(0)),
        Some(endpoint_id),
        &request,
    )
    .await
    .expect("another member's GET is admitted");
    assert_eq!(
        book.counts().accounts.get(&fixture.account_id).copied(),
        Some(1)
    );
    admitted.release(&fixture.app).await;
    drop(held);
}

async fn wait_for_transfers(book: &Transfers, total: usize) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while transfer_total(book) != total {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("expected {total} running transfers"));
}

async fn send_throttle(
    messages: &tokio::sync::mpsc::Sender<ProviderMessage>,
    request_id: u64,
) -> Result<(), AbortReason> {
    use iroh_blobs::provider::events::Throttle;
    let (reply, received) = tokio::sync::oneshot::channel();
    messages
        .send(ProviderMessage::Throttle(
            (
                Throttle {
                    connection_id: 1,
                    request_id,
                    size: 16 * 1024,
                },
                reply,
            )
                .into(),
        ))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), received)
        .await
        .expect("the throttle is answered")
        .unwrap()
}

fn transfer_stats() -> Box<iroh_blobs::provider::TransferStats> {
    Box::new(iroh_blobs::provider::TransferStats {
        payload_bytes_sent: 0,
        other_bytes_sent: 0,
        other_bytes_read: 0,
        duration: Duration::ZERO,
    })
}

/// Through the provider loop: a transfer's slot comes back when it completes,
/// aborts, or loses its authority; a throttle that is not due is answered
/// without a check task over 1,000 chunk groups, and the first due one
/// refuses a requester revoked meanwhile.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transfer_slots_come_back_and_throttles_check_only_when_due() {
    use iroh_blobs::provider::events::{ClientConnected, TransferAborted, TransferCompleted};

    let fixture = setup_scoped_attachment_fixture().await;
    let member = admit_member(&fixture);
    let peer = iroh::EndpointId::from_bytes(member.endpoint_id.as_bytes()).unwrap();
    let (messages, receiver) = tokio::sync::mpsc::channel(EVENT_CAPACITY);
    let cancel = CancellationToken::new();
    let book = Transfers::default();
    let dm_context = DmServeContext::install(
        Arc::clone(&fixture.app),
        fixture.account_id,
        fixture
            .unlocked
            .duplicate()
            .unwrap()
            .into_shared_signing_device(),
        fixture.endpoint_id(),
    );
    let runtime = tokio::spawn(run(
        Arc::clone(&fixture.app),
        fixture.account_id,
        dm_context,
        fixture.blobs.clone(),
        allowed_signals(),
        receiver,
        cancel.child_token(),
        Arc::clone(&book),
        None,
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
    let prompt = Duration::from_secs(5);

    // Completes.
    reserve_fixture_permit(&fixture, member.account_id, member.endpoint_id);
    let (admitted, updates) = send_get(&messages, &fixture, 1).await;
    tokio::time::timeout(prompt, admitted)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    wait_for_transfers(&book, 1).await;
    updates
        .send(RequestUpdate::Completed(TransferCompleted {
            stats: transfer_stats(),
        }))
        .await
        .unwrap();
    wait_for_transfers(&book, 0).await;

    // Aborts.
    reserve_fixture_permit(&fixture, member.account_id, member.endpoint_id);
    let (admitted, updates) = send_get(&messages, &fixture, 2).await;
    tokio::time::timeout(prompt, admitted)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    wait_for_transfers(&book, 1).await;
    updates
        .send(RequestUpdate::Aborted(TransferAborted {
            stats: transfer_stats(),
        }))
        .await
        .unwrap();
    wait_for_transfers(&book, 0).await;

    // Loses its authority.
    reserve_fixture_permit(&fixture, member.account_id, member.endpoint_id);
    let (admitted, updates) = send_get(&messages, &fixture, 3).await;
    tokio::time::timeout(prompt, admitted)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let admitted_at = std::time::Instant::now();
    wait_for_transfers(&book, 1).await;
    for _ in 0..1_000 {
        assert_eq!(send_throttle(&messages, 3).await, Ok(()));
    }
    assert!(
        admitted_at.elapsed() < SCOPED_REVALIDATE_INTERVAL,
        "the throttles must run before a check falls due"
    );
    assert_eq!(
        book.throttle_checks.load(Ordering::Relaxed),
        0,
        "a throttle that is not due ran a check task"
    );
    revoke_member_endpoint(&fixture, &member);
    tokio::time::sleep(SCOPED_REVALIDATE_INTERVAL.saturating_sub(admitted_at.elapsed())).await;
    assert_eq!(
        send_throttle(&messages, 3).await,
        Err(AbortReason::Permission),
        "the first due throttle refuses the revoked requester"
    );
    assert_eq!(book.throttle_checks.load(Ordering::Relaxed), 1);
    // The refused throttle aborts the upstream transfer.
    updates
        .send(RequestUpdate::Aborted(TransferAborted {
            stats: transfer_stats(),
        }))
        .await
        .unwrap();
    wait_for_transfers(&book, 0).await;

    cancel.cancel();
    tokio::time::timeout(prompt, runtime)
        .await
        .expect("the provider stops promptly")
        .unwrap();
}

/// Push, GetMany and observe requests are refused outright, never by a
/// dropped answer channel.
#[tokio::test]
async fn push_get_many_and_observe_requests_are_refused() {
    use iroh_blobs::protocol::{GetManyRequest, ObserveRequest, PushRequest};
    use iroh_blobs::provider::events::RequestReceived;

    let fixture = setup_scoped_attachment_fixture().await;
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
        fixture.endpoint_id(),
    );
    let runtime = tokio::spawn(run(
        Arc::clone(&fixture.app),
        fixture.account_id,
        dm_context,
        fixture.blobs.clone(),
        allowed_signals(),
        receiver,
        cancel.child_token(),
        Transfers::default(),
        None,
    ));
    let hash = iroh_blobs::Hash::from_bytes([0x42; 32]);
    let ranges = iroh_blobs::protocol::ChunkRangesSeq::root();
    let mut answers = Vec::new();
    let mut updates = Vec::new();
    for request_id in 1..=3_u64 {
        let (reply, received) = tokio::sync::oneshot::channel();
        let (update, update_receiver) = tokio::sync::mpsc::channel(4);
        let message = match request_id {
            1 => ProviderMessage::PushRequestReceived(
                (
                    RequestReceived {
                        connection_id: 1,
                        request_id,
                        request: PushRequest::new(hash, ranges.clone()),
                    },
                    reply,
                    update_receiver,
                )
                    .into(),
            ),
            2 => ProviderMessage::GetManyRequestReceived(
                (
                    RequestReceived {
                        connection_id: 1,
                        request_id,
                        request: GetManyRequest::new(vec![hash], ranges.clone()),
                    },
                    reply,
                    update_receiver,
                )
                    .into(),
            ),
            _ => ProviderMessage::ObserveRequestReceived(
                (
                    RequestReceived {
                        connection_id: 1,
                        request_id,
                        request: ObserveRequest::new(hash),
                    },
                    reply,
                    update_receiver,
                )
                    .into(),
            ),
        };
        messages.send(message).await.unwrap();
        answers.push(received);
        updates.push(update);
    }
    for answer in answers {
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), answer)
                .await
                .unwrap()
                .unwrap(),
            Err(AbortReason::Permission)
        );
    }
    cancel.cancel();
    tokio::time::timeout(Duration::from_secs(5), runtime)
        .await
        .unwrap()
        .unwrap();
    drop(updates);
}

/// Multi-account Seeder: while the seeders pause, a copy of another person's file is refused;
/// once they do not, it is paced by the upload every seeder shares as well.
#[tokio::test(start_paused = true)]
async fn a_seeder_refuses_copies_while_paused_and_shares_its_upload() {
    let fixture = setup_scoped_attachment_fixture().await;
    change_policy(&fixture, |policy| {
        policy.max_upload_bytes_per_second = hub_store::MAX_CONTENT_RESOURCE_UPLOAD_BYTES_PER_SECOND
    });
    let budget =
        crate::SeederBudget::with_limits(allowed_signals(), 100, 100, 1, Box::new(|| false));
    budget.note_start();
    let paused = throttle(
        &fixture.app,
        allowed_signals(),
        Arc::new(AtomicU16::new(1)),
        Some(policy_request()),
        100,
        Arc::new(BandwidthPacer::new()),
        Some(&budget),
    )
    .await;
    assert_eq!(paused, Err(AbortReason::RateLimited));
    tokio::time::advance(crate::SEEDER_START_QUIET).await;
    let started = Instant::now();
    for _ in 0..3 {
        assert_eq!(
            throttle(
                &fixture.app,
                allowed_signals(),
                Arc::new(AtomicU16::new(1)),
                Some(policy_request()),
                100,
                Arc::new(BandwidthPacer::new()),
                Some(&budget),
            )
            .await,
            Ok(())
        );
    }
    // 300 bytes at the shared 100 bytes per second: the third chunk waits two seconds.
    assert!(started.elapsed() >= Duration::from_secs(2));
}
