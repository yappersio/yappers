//! MBX-3: a pending direct message past its mailbox copy deadline gets one new carrier.
use super::*;
use hub_core::{
    bounded::BoundedVec,
    codec::CanonicalBytes,
    direct_message::{DIRECT_MESSAGE_CONTENT_TYPE, DirectMessage},
    mailbox::{
        copy::Copy,
        grants::GrantKind,
        ids::{CopyId, StoreId},
        inbox::AckDisposition,
        ops::FrameKind,
        replies::{ControlState, PutState},
        requests::{Auth, AuthRole, ControlMutation, GrantBatch, Put},
        storage_types::client_send::SendPhase,
    },
    wire::Ed25519Signature,
};
use hub_crypto::mailbox::{MailboxSigningKey, SealedOuter, open_outer, slot_id};
use hub_mailbox_store::{ClockSample, RequestContext, Store, StoreConfig};
use hub_store::{
    UNDELIVERED_AFTER_MS,
    mailbox::{
        receipt_intent::ReceiptPreference,
        send_intent::SendKey,
        test_support::{Fixture, owner_service},
    },
};

fn send_key(envelope: &PacketEnvelope) -> SendKey {
    SendKey {
        account: envelope.from_account,
        logical_id: envelope.delivery_id,
        revision: envelope.delivery_revision,
        kind: hub_core::mailbox::copy::InnerKind::PACKET,
    }
}

/// The frozen deadline, copy identity and exact Inner digest of one materialized copy.
fn copy_state(app: &HubApp, key: SendKey) -> (u64, CopyId, [u8; 32]) {
    let intent = app.store().mailbox().load_send(key).unwrap().unwrap();
    let destination = intent
        .row
        .destinations
        .as_slice()
        .first()
        .unwrap()
        .decode()
        .unwrap();
    let header = destination.header.unwrap().decode().unwrap();
    (
        intent.row.not_after.unwrap(),
        header.copy_id,
        intent.row.inner_hash.unwrap(),
    )
}

#[tokio::test(start_paused = true)]
async fn an_expired_pending_copy_is_renewed_with_a_new_identity_and_later_deadline() {
    let fixture = FanOutFixture::new(111);
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(AtomicUsize::new(0));
    fixture
        .flush(&endpoint, offline_dials(), Arc::clone(&submits))
        .await;
    let first = fixture.delivery();
    let first_key = send_key(&first.envelope);
    let (first_deadline, first_copy, first_inner_hash) = copy_state(&fixture.app, first_key);
    let first_submissions = submits.load(Ordering::Acquire);
    assert!(first_submissions > 0, "the first copy reached the mailbox");

    // Past both the copy deadline and its retirement horizon.
    let renewal_at = first_deadline.saturating_add(31 * 24 * 60 * 60 * 1000);
    fixture
        .app
        .store()
        .mailbox()
        .retire_sends(fixture.local.root.account_id(), renewal_at, None)
        .unwrap();
    assert!(
        fixture
            .app
            .store()
            .mailbox()
            .load_send(first_key)
            .unwrap()
            .is_some(),
        "a pending outbox row keeps its compact intent past the copy horizon"
    );
    fixture
        .flush_batch(
            &endpoint,
            offline_dials(),
            Arc::clone(&submits),
            DeliveryRetryBatch::route(renewal_at, 100, true),
        )
        .await;

    let renewed = fixture.delivery();
    assert_eq!(renewed.envelope.delivery_id, first.envelope.delivery_id);
    assert_eq!(
        renewed.envelope.delivery_revision,
        first.envelope.delivery_revision + 1,
        "the new carrier has a fresh transport identity"
    );
    let second_key = send_key(&renewed.envelope);
    let (second_deadline, second_copy, second_inner_hash) = copy_state(&fixture.app, second_key);
    assert!(
        second_deadline > first_deadline,
        "the renewed copy has a later not_after"
    );
    assert_ne!(second_copy, first_copy, "the renewed copy has a new CopyId");
    assert_ne!(
        second_inner_hash, first_inner_hash,
        "the new carrier freezes its own Inner deadline"
    );
    assert!(submits.load(Ordering::Acquire) > first_submissions);
    let second_intent = fixture
        .app
        .store()
        .mailbox()
        .load_send(second_key)
        .unwrap()
        .unwrap();
    assert!(
        second_intent.inner.is_none(),
        "the committed copy released its frozen material"
    );

    let retired = fixture
        .app
        .store()
        .mailbox()
        .load_send(first_key)
        .unwrap()
        .unwrap();
    assert_eq!(retired.row.phase, SendPhase::CANCELED);
    assert!(
        retired.inner.is_none(),
        "the old copy kept no live material"
    );
    endpoint.close().await;
}

/// CLK-A8: a copy frozen while the clock ran ahead carries a deadline no mailbox admits once the
/// clock is set back; the pending message gets a new carrier at the corrected time instead of
/// waiting, unsent, for the wrong time to come round. Nothing of it is lost.
#[tokio::test(start_paused = true)]
async fn a_copy_frozen_on_a_clock_ahead_is_renewed_once_the_clock_is_set_back() {
    let fixture = FanOutFixture::new(113);
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(AtomicUsize::new(0));
    // The clock runs a week ahead as the copy freezes.
    let ahead = NOW_MS + 7 * 24 * 60 * 60 * 1000;
    fixture
        .flush_batch(
            &endpoint,
            offline_dials(),
            Arc::clone(&submits),
            DeliveryRetryBatch::route(ahead, 100, true),
        )
        .await;
    let first = fixture.delivery();
    let (first_deadline, first_copy, _) = copy_state(&fixture.app, send_key(&first.envelope));

    // Set back, the copy's deadline lies past anything this device could freeze now.
    fixture
        .flush(&endpoint, offline_dials(), Arc::clone(&submits))
        .await;
    let renewed = fixture.delivery();
    assert_eq!(renewed.envelope.delivery_id, first.envelope.delivery_id);
    assert_eq!(
        renewed.envelope.delivery_revision,
        first.envelope.delivery_revision + 1
    );
    let (second_deadline, second_copy, _) = copy_state(&fixture.app, send_key(&renewed.envelope));
    assert!(
        second_deadline < first_deadline,
        "frozen at the corrected time"
    );
    assert_ne!(second_copy, first_copy);
    endpoint.close().await;
}

#[tokio::test(start_paused = true)]
async fn a_received_receipt_stops_renewal() {
    let fixture = FanOutFixture::new(112);
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(AtomicUsize::new(0));
    fixture
        .flush(&endpoint, offline_dials(), Arc::clone(&submits))
        .await;
    let first = fixture.delivery();
    let first_key = send_key(&first.envelope);
    let (deadline, _, _) = copy_state(&fixture.app, first_key);

    let receipt = fixture.receipts.values().next().unwrap().clone();
    assert!(matches!(
        fixture
            .app
            .deliveries()
            .apply_receipt_exchange_with_outcome(&receipt, NOW_MS)
            .unwrap(),
        OutboxReceiptApplyOutcome::Applied { .. }
    ));
    assert_eq!(fixture.state(), OutboxState::Delivered);
    let submissions = submits.load(Ordering::Acquire);

    fixture
        .flush_batch(
            &endpoint,
            offline_dials(),
            Arc::clone(&submits),
            DeliveryRetryBatch::route(deadline.saturating_add(1), 100, true),
        )
        .await;

    assert_eq!(fixture.state(), OutboxState::Delivered);
    assert_eq!(submits.load(Ordering::Acquire), submissions);
    assert!(
        fixture
            .app
            .store()
            .mailbox()
            .load_send(SendKey {
                revision: first.envelope.delivery_revision.saturating_add(1),
                ..first_key
            })
            .unwrap()
            .is_none(),
        "no new carrier exists after the receipt"
    );
    endpoint.close().await;
}

#[tokio::test(start_paused = true)]
async fn a_removed_friend_gets_no_renewal() {
    let fixture = FanOutFixture::new(113);
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(AtomicUsize::new(0));
    fixture
        .flush(&endpoint, offline_dials(), Arc::clone(&submits))
        .await;
    let first = fixture.delivery();
    let first_key = send_key(&first.envelope);
    let (deadline, first_copy, _) = copy_state(&fixture.app, first_key);

    fixture
        .app
        .friend_private_decisions()
        .remove_friend(
            &fixture.local.device,
            fixture.peer.root.account_id(),
            NOW_MS + 1,
        )
        .unwrap();
    assert!(
        !crate::delivery_retry::contact_is_accepted(
            &fixture.app,
            fixture.local.root.account_id(),
            fixture.peer.root.account_id(),
        )
        .unwrap()
    );

    fixture
        .flush_batch(
            &endpoint,
            offline_dials(),
            Arc::clone(&submits),
            DeliveryRetryBatch::route(deadline.saturating_add(1), 100, true),
        )
        .await;

    let unchanged = fixture.delivery();
    assert_eq!(
        unchanged.envelope.delivery_revision,
        first.envelope.delivery_revision
    );
    let (_, copy, _) = copy_state(&fixture.app, first_key);
    assert_eq!(copy, first_copy);
    assert!(
        fixture
            .app
            .store()
            .mailbox()
            .load_send(SendKey {
                revision: first.envelope.delivery_revision.saturating_add(1),
                ..first_key
            })
            .unwrap()
            .is_none(),
        "no new carrier exists after the removal"
    );
    endpoint.close().await;
}

#[tokio::test(start_paused = true)]
async fn a_message_own_expiry_stops_renewal() {
    let fixture = FanOutFixture::new(115);
    let expiring = fixture
        .app
        .friend_packet_authoring()
        .enqueue_expiring(
            fixture.local.device.as_ref(),
            fixture
                .app
                .current_manifest_authority(fixture.local.root.account_id())
                .unwrap(),
            fixture.peer.root.account_id(),
            ContentType::new("application/octet-stream".to_owned()).unwrap(),
            b"expiring direct message",
            3_000,
            4_000,
            &mut PatternEntropy(173),
        )
        .unwrap();
    let expiring_id = expiring.envelope.delivery_id;
    let expiring_key = send_key(&expiring.envelope);
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(AtomicUsize::new(0));
    fixture
        .flush(&endpoint, offline_dials(), Arc::clone(&submits))
        .await;
    let (deadline, copy, _) = copy_state(&fixture.app, expiring_key);
    assert_eq!(deadline, 4_000, "the message's own expiry caps the copy");

    fixture
        .app
        .store()
        .mailbox()
        .retire_sends(fixture.local.root.account_id(), 4_001, None)
        .unwrap();
    fixture
        .flush_batch(
            &endpoint,
            offline_dials(),
            Arc::clone(&submits),
            DeliveryRetryBatch::route(4_001, 100, true),
        )
        .await;

    let unchanged = fixture
        .app
        .store()
        .outbox()
        .get(expiring_id)
        .unwrap()
        .unwrap();
    assert_eq!(unchanged.envelope.delivery_revision, 0);
    let (_, kept_copy, _) = copy_state(&fixture.app, expiring_key);
    assert_eq!(kept_copy, copy);
    assert!(
        fixture
            .app
            .store()
            .mailbox()
            .load_send(SendKey {
                revision: 1,
                ..expiring_key
            })
            .unwrap()
            .is_none(),
        "an expired message gets no new carrier"
    );
    endpoint.close().await;
}

#[tokio::test(start_paused = true)]
async fn a_restart_continues_the_persisted_renewal_without_another_carrier() {
    let mut fixture = FanOutFixture::new(114);
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(AtomicUsize::new(0));
    fixture
        .flush(&endpoint, offline_dials(), Arc::clone(&submits))
        .await;
    let first = fixture.delivery();
    let first_key = send_key(&first.envelope);
    let (deadline, _, _) = copy_state(&fixture.app, first_key);
    let renewal_at = deadline.saturating_add(1);

    // The renewal commit persists even when its copy cannot be stored yet.
    fixture
        .flush_with(
            &endpoint,
            offline_dials(),
            Arc::new(|| Box::pin(async { false })),
            DeliveryRetryBatch::route(renewal_at, 100, true),
            Some(true),
        )
        .await;
    let renewed = fixture.delivery();
    let renewed_key = send_key(&renewed.envelope);
    let (renewed_deadline, renewed_copy, renewed_inner_hash) =
        copy_state(&fixture.app, renewed_key);
    assert_eq!(
        renewed.envelope.delivery_revision,
        first.envelope.delivery_revision + 1
    );
    let renewed_intent = fixture
        .app
        .store()
        .mailbox()
        .load_send(renewed_key)
        .unwrap()
        .unwrap();
    assert!(
        renewed_intent.inner.is_some(),
        "one new carrier waits for its first Put"
    );
    let retired = fixture
        .app
        .store()
        .mailbox()
        .load_send(first_key)
        .unwrap()
        .unwrap();
    assert_eq!(retired.row.phase, SendPhase::CANCELED);
    assert!(retired.inner.is_none());
    let submissions = submits.load(Ordering::Acquire);

    let catalog = fixture.app.mailbox_catalog().unwrap().as_ref().clone();
    let closed = Arc::downgrade(&fixture.app);
    let scratch = tempfile::tempdir().unwrap();
    fixture.app = Arc::new(HubApp::open(Some(scratch.path())).unwrap());
    for _ in 0..8 {
        if closed.upgrade().is_none() {
            break;
        }
        tokio::task::yield_now().await;
    }
    fixture.app = Arc::new(HubApp::open(Some(fixture._directories[0].path())).unwrap());
    fixture.app.configure_mailbox_catalog(catalog).unwrap();
    fixture.app.activate_local_account().unwrap();

    let resumed_at = renewal_at.saturating_add(31_000);
    fixture
        .flush_batch(
            &endpoint,
            offline_dials(),
            Arc::clone(&submits),
            DeliveryRetryBatch::route(resumed_at, 100, true),
        )
        .await;

    let continued = fixture.delivery();
    assert_eq!(
        send_key(&continued.envelope),
        renewed_key,
        "the restart continues the persisted carrier"
    );
    assert_eq!(
        copy_state(&fixture.app, renewed_key),
        (renewed_deadline, renewed_copy, renewed_inner_hash)
    );
    assert!(submits.load(Ordering::Acquire) > submissions);

    let stored = submits.load(Ordering::Acquire);
    fixture
        .flush_batch(
            &endpoint,
            offline_dials(),
            Arc::clone(&submits),
            DeliveryRetryBatch::route(resumed_at, 100, true),
        )
        .await;
    assert_eq!(
        submits.load(Ordering::Acquire),
        stored,
        "a stored renewed copy is not put again"
    );
    endpoint.close().await;
}

const DAY: u64 = 24 * 60 * 60 * 1_000;
type CommittedCopy = (StoreId, CanonicalBytes<Copy, 278762>);
type CommittedCopies = Mutex<Vec<CommittedCopy>>;

fn custody_clock(at: u64) -> ClockSample {
    ClockSample {
        wall_ms: at,
        monotonic_ms: at,
    }
}

/// Provision the store with the exact recipient roster and write grant the real
/// friend exchange gave to the sender, using the service's normal transactions.
fn custody_store(fixture: &FanOutFixture, directory: &std::path::Path, id: StoreId) -> Store {
    let mail = fixture.peer_app.store().mailbox();
    let peer = fixture.peer.root.account_id();
    let mut config = StoreConfig::reference(
        id,
        owner_service().public_key(),
        owner_service().public_key(),
    );
    config.cache_bytes = 8 * 1024 * 1024;
    config.capacity_probe = Some(Arc::new(|_| Ok(64 * 1024 * 1024 * 1024)));
    let store = Store::open(
        directory.join("messages.redb"),
        directory.join("admission.redb"),
        config,
        custody_clock(NOW_MS),
        [9; 16],
    )
    .unwrap();
    let control = mail.store_control(peer, id).unwrap().unwrap();
    let roster = control.roster.decode().unwrap();
    let signer = fixture
        .peer
        .device
        .derive_mailbox_slot(id, roster.allocation)
        .unwrap();
    let slot = slot_id(signer.public_key(), id).unwrap();
    let mut context = RequestContext {
        exporter: [10; 32],
        request_id: [11; 16],
        remote_endpoint: *fixture.peer.endpoint_secret.public().as_bytes(),
    };
    let mut allocate = ControlMutation {
        roster: control.roster,
        actor_slot: slot,
        activation: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    allocate.signature = signer
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::ALLOCATE.code(),
            &allocate.unsigned_bytes().unwrap(),
        )
        .unwrap();
    let allocated = store
        .allocate(&context, &allocate, custody_clock(NOW_MS))
        .unwrap()
        .into_outcome();
    assert_eq!(allocated.state, ControlState::APPLIED);

    context.request_id = [12; 16];
    let mut auth = Auth {
        role: AuthRole::SLOT,
        allocation: roster.allocation,
        slot,
        activation: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    auth.signature = signer
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::AUTH.code(),
            &auth.unsigned_bytes().unwrap(),
        )
        .unwrap();
    let (actor, _) = store
        .authenticate(&context, &auth, custody_clock(NOW_MS))
        .unwrap();
    let sender = fixture.local.root.account_id();
    let ticket = fixture
        .app
        .store()
        .mailbox()
        .load_ticket(sender, peer)
        .unwrap()
        .unwrap()
        .stores()
        .unwrap()
        .into_iter()
        .find(|ticket| ticket.store_id == id)
        .unwrap();
    let grant = mail
        .own_grant_decision(peer, id, GrantKind::WRITE, ticket.grant_id)
        .unwrap()
        .unwrap();
    let receive_ticket = mail.owned_contact_ticket(peer, sender, id).unwrap();
    assert_eq!(receive_ticket.grant_id, ticket.grant_id);
    let grant_result = store
        .grant_batch(
            &actor,
            &context,
            &GrantBatch {
                grants: BoundedVec::new(vec![grant]).unwrap(),
                ext: Default::default(),
            },
            custody_clock(NOW_MS),
        )
        .unwrap()
        .into_outcome();
    assert!(
        grant_result
            .results
            .as_slice()
            .iter()
            .any(|result| result.decode().unwrap().state
                == hub_core::mailbox::inbox::GrantResultState::APPLIED)
    );
    store
}

/// Each callback follows the single uncertainty recorded by the real send
/// attempt. Its success is backed by a signed Put for that exact destination.
fn durable_puts(
    fixture: &FanOutFixture,
    stores: &Arc<[(StoreId, Store); 2]>,
    delivery: hub_core::ids::DeliveryId,
    now: u64,
    copies: &Arc<CommittedCopies>,
) -> MailboxTransportHook {
    let app = Arc::clone(&fixture.app);
    let stores = Arc::clone(stores);
    let copies = Arc::clone(copies);
    Arc::new(move || {
        let outbox = app.store().outbox().get(delivery).unwrap().unwrap();
        let repo = app.store().mailbox();
        let key = send_key(&outbox.envelope);
        let intent = repo.load_send(key).unwrap().unwrap();
        let unsettled = intent
            .row
            .destinations
            .as_slice()
            .iter()
            .map(|destination| destination.decode().unwrap())
            .filter(|destination| destination.has_uncertainty().unwrap())
            .collect::<Vec<_>>();
        let [destination] = unsettled.as_slice() else {
            panic!("a transport callback must name one outstanding attempt")
        };
        let ticket = destination.ticket.decode().unwrap();
        let (_, store) = stores
            .iter()
            .find(|(id, _)| *id == ticket.store_id)
            .unwrap();
        let mut put = Put {
            copy: CanonicalBytes::from_value(&repo.sealed_send_copy(key, ticket.store_id).unwrap())
                .unwrap(),
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        let mut context = RequestContext {
            exporter: [13; 32],
            request_id: [14; 16],
            remote_endpoint: [15; 32],
        };
        let signer = MailboxSigningKey::from_seed(ticket.write_seed.into());
        let before = store.statistics().unwrap().resident_items;
        for request in [14, 16] {
            context.request_id = [request; 16];
            put.signature = signer
                .sign_command(
                    &context.exporter,
                    &context.request_id,
                    FrameKind::PUT.code(),
                    &put.unsigned_bytes().unwrap(),
                )
                .unwrap();
            let reply = store
                .put(custody_clock(now), None, &context, &put)
                .unwrap()
                .into_outcome();
            assert_eq!(reply.state, PutState::COMMITTED);
            assert_eq!(store.statistics().unwrap().resident_items, before + 1);
        }
        copies.lock().unwrap().push((ticket.store_id, put.copy));
        Box::pin(async { true })
    })
}

fn assert_durable_custody(app: &HubApp, key: SendKey, stores: &[(StoreId, Store); 2]) {
    let intent = app.store().mailbox().load_send(key).unwrap().unwrap();
    let destinations = intent.row.destinations.as_slice();
    assert_eq!(destinations.len(), 2);
    for (id, store) in stores {
        let destination = destinations
            .iter()
            .map(|destination| destination.decode().unwrap())
            .find(|destination| destination.ticket.decode().unwrap().store_id == *id)
            .unwrap();
        assert!(destination.has_custody().unwrap());
        assert_eq!(store.statistics().unwrap().resident_items, 1);
    }
    assert!(
        intent.inner.is_none(),
        "both committed destinations released frozen material"
    );
}
fn queue_custody_dm(
    fixture: &FanOutFixture,
    text: &str,
    salt: u8,
    expiry: Option<u64>,
) -> hub_store::OutboxDelivery {
    let author = fixture.app.friend_packet_authoring();
    let device = Arc::clone(&fixture.local.device);
    let authority = fixture
        .app
        .current_manifest_authority(fixture.local.root.account_id())
        .unwrap();
    let peer = fixture.peer.root.account_id();
    let content_type = ContentType::new(DIRECT_MESSAGE_CONTENT_TYPE.to_owned()).unwrap();
    let payload = DirectMessage::encode_text(text, None, [salt; 16]).unwrap();
    let entropy = &mut PatternEntropy(salt);
    if let Some(expiry) = expiry {
        author.enqueue_expiring(
            &device,
            authority,
            peer,
            content_type,
            &payload,
            3_000,
            expiry,
            entropy,
        )
    } else {
        author.enqueue(
            device,
            authority,
            peer,
            content_type,
            &payload,
            3_000,
            entropy,
        )
    }
    .unwrap()
}

fn reopen_sender(fixture: &mut FanOutFixture) {
    let catalog = fixture.app.mailbox_catalog().unwrap().as_ref().clone();
    let scratch = tempfile::tempdir().unwrap();
    let previous = std::mem::replace(
        &mut fixture.app,
        Arc::new(HubApp::open(Some(scratch.path())).unwrap()),
    );
    assert_eq!(Arc::strong_count(&previous), 1);
    drop(previous);
    fixture.app = Arc::new(HubApp::open(Some(fixture._directories[0].path())).unwrap());
    fixture.app.configure_mailbox_catalog(catalog).unwrap();
    fixture.app.activate_local_account().unwrap();
}

fn mutually_accepted_custody_pair(text: &str, expiry: u64) -> FanOutFixture {
    let local = RelationshipAccountFixture::new(LOCAL_MNEMONIC, 116);
    let peer = RelationshipAccountFixture::new(PEER_MNEMONIC, 81);
    let directories = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let app = Arc::new(HubApp::open(Some(directories[0].path())).unwrap());
    let peer_app = Arc::new(HubApp::open(Some(directories[1].path())).unwrap());
    install_local_account(&app, &local);
    install_local_account(&peer_app, &peer);
    crate::friend_test_support::know_peer(&app, &peer_app);
    crate::friend_test_support::know_peer(&peer_app, &app);
    let local_id = local.root.account_id();
    let peer_id = peer.root.account_id();
    let authority = || app.current_manifest_authority(local_id).unwrap();
    let peer_authority = || peer_app.current_manifest_authority(peer_id).unwrap();
    crate::friend_test_support::publish_own_discovery(
        peer_app.store(),
        &peer.device,
        &peer.card(),
        900,
    );
    let request = peer_app
        .friend_authoring()
        .request(
            Arc::clone(&peer.device),
            peer_authority(),
            &peer.card(),
            &local.card(),
            FriendDisplayName::new("TEST custody peer".to_owned()).unwrap(),
            1_000,
            &mut PatternEntropy(151),
        )
        .unwrap();
    crate::friend_test_support::admit_request(
        &app,
        &local.device,
        &request.request,
        peer_authority().operations(),
        1_001,
    )
    .unwrap();
    let decision = app
        .friend_authoring()
        .accept(
            Arc::clone(&local.device),
            authority(),
            &local.card(),
            peer_id,
            request.request_id,
            2_500,
            &mut PatternEntropy(131),
        )
        .unwrap();
    let body = hub_net::FriendControlBody::decision(decision.decision);
    let evidence = finalized_authority(body.authority().unwrap(), &decision.authority_plan);
    crate::FriendRequestIngress::new_with_authority(
        Arc::clone(&peer_app),
        Arc::clone(&peer.device),
        peer_authority(),
    )
    .unwrap()
    .receive_from_mailbox_with_finalized_authority(body, &evidence)
    .unwrap();
    app.store()
        .outbox()
        .cancel(decision.delivery.envelope.delivery_id, 2_501)
        .unwrap();
    app.install_local_hub_card(&local.card(), 2_502).unwrap();
    crate::friend_test_support::publish_own_authority(
        app.store(),
        &local.device,
        &local.card(),
        2_503,
    );
    for (owner, account) in [(&app, local_id), (&peer_app, peer_id)] {
        owner
            .store()
            .mailbox()
            .set_receipt_preference(account, ReceiptPreference::Disabled)
            .unwrap();
    }
    let queued = app
        .friend_packet_authoring()
        .enqueue_expiring(
            &local.device,
            authority(),
            peer_id,
            ContentType::new(DIRECT_MESSAGE_CONTENT_TYPE.to_owned()).unwrap(),
            &DirectMessage::encode_text(text, None, [202; 16]).unwrap(),
            3_000,
            expiry,
            &mut PatternEntropy(202),
        )
        .unwrap();
    let peer_endpoint = *peer.endpoint_secret.public().as_bytes();
    let peer_devices = BTreeMap::from([(peer_endpoint, Arc::clone(&peer.device))]);
    FanOutFixture {
        app,
        peer_app,
        local,
        peer,
        queued,
        peer_devices,
        _directories: directories,
        peer_endpoints: vec![peer_endpoint],
        receipts: BTreeMap::new(),
    }
}

async fn admit_committed_copies(
    fixture: &FanOutFixture,
    committed: &[CommittedCopy],
    packet: &PacketEnvelope,
    now: u64,
) -> Result<(), &'static str> {
    use crate::mailbox::{
        fetch::{FetchCoordinator, FetchReceiver},
        receive::RepositoryFetchReceiver,
    };
    let account = fixture.peer.root.account_id();
    let repo = fixture.peer_app.store().mailbox();
    assert_eq!(committed.len(), 2);
    assert_ne!(committed[0].0, committed[1].0);
    let expected = hub_core::codec::encode_canonical_body(packet).unwrap();
    // Admission can derive both stores' ACKs from one copy. Authenticate every
    // ciphertext against its own store and compare the exact packet before admitting any.
    for (store, copy) in committed {
        let copy = copy.decode().unwrap();
        let header = copy.header.decode().unwrap();
        assert!(now < header.not_after);
        let keys = repo
            .receive_key_candidates(account, *store, header.grant_id, header.epoch)
            .unwrap();
        let sealed = SealedOuter {
            enc: copy.enc,
            ciphertext: copy.ciphertext.as_slice().to_vec(),
        };
        let opened = keys
            .iter()
            .find_map(|key| {
                open_outer(key.outer_key(), *store, copy.header.as_bytes(), &sealed).ok()
            })
            .ok_or("committed copy could not be opened")?;
        if opened.kind() != hub_core::mailbox::copy::InnerKind::PACKET
            || opened.artifact() != expected.as_slice()
        {
            return Err("committed copy contains a different packet");
        }
    }
    let mut recipient = RepositoryFetchReceiver::new(
        Arc::clone(&fixture.peer_app),
        account,
        Arc::clone(&fixture.peer.device),
        Vec::new(),
        Arc::new(move || Some(now)),
    )
    .unwrap();
    let coordinator = FetchCoordinator::new(account);
    let opportunity = coordinator.begin().unwrap();
    for (store, copy) in committed.iter().cloned() {
        let header = copy.decode().unwrap().header.decode().unwrap();
        recipient
            .receive(store, copy, opportunity.lease())
            .await
            .unwrap();
        assert_eq!(
            repo.held_disposition(account, store, header.copy_id)
                .unwrap(),
            Some(AckDisposition::STORED),
            "recipient must have admitted the exact committed mailbox copy"
        );
    }
    assert!(
        repo.receipt_intent_page(account, None, 64)
            .unwrap()
            .entries
            .is_empty()
    );
    Ok(())
}

fn assert_recipient_message(
    fixture: &FanOutFixture,
    delivery: hub_core::ids::DeliveryId,
    text: &str,
) {
    let page = fixture
        .peer_app
        .message_history()
        .page(
            &fixture.peer.device,
            fixture.peer.root.account_id(),
            fixture.local.root.account_id(),
            None,
            100,
        )
        .unwrap();
    let [message] = page.messages.as_slice() else {
        panic!("both revisions must leave one recipient DM")
    };
    assert_eq!(message.delivery_id, delivery);
    assert_eq!(message.text, text);
}

#[tokio::test(start_paused = true)]
async fn custody_003_renews_once_after_both_stores_and_sender_reopen() {
    let expiry = NOW_MS + 45 * DAY;
    let text = "TEST custody before sender give-up";
    let mut fixture = mutually_accepted_custody_pair(text, expiry);
    let local = fixture.local.root.account_id();
    let peer = fixture.peer.root.account_id();
    let first = fixture.delivery();
    let first_key = send_key(&first.envelope);
    let delivery = first_key.logical_id;
    let directories = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let stores = Arc::new(std::array::from_fn(|index| {
        let id = Fixture::stores()[index];
        (id, custody_store(&fixture, directories[index].path(), id))
    }));
    let copies = Arc::new(CommittedCopies::default());
    let endpoint = fixture.endpoint().await;
    fixture
        .flush_with(
            &endpoint,
            offline_dials(),
            durable_puts(&fixture, &stores, delivery, NOW_MS, &copies),
            DeliveryRetryBatch::route(NOW_MS, 100, true),
            Some(true),
        )
        .await;
    let (deadline, copy, _) = copy_state(&fixture.app, first_key);
    let first_intent = fixture
        .app
        .store()
        .mailbox()
        .load_send(first_key)
        .unwrap()
        .unwrap();
    assert!(!first_intent.row.receipts_allowed);
    assert_eq!(first_intent.row.intrinsic_expiry_ms, Some(expiry));
    assert_durable_custody(&fixture.app, first_key, &stores);
    let first_copies = std::mem::take(&mut *copies.lock().unwrap());
    let mut corrupted = first_copies.clone();
    let mut body = corrupted[1].1.decode().unwrap();
    let mut ciphertext = body.ciphertext.as_slice().to_vec();
    ciphertext[0] ^= 1;
    body.ciphertext = hub_core::bounded::BoundedBytes::new(ciphertext).unwrap();
    corrupted[1].1 = CanonicalBytes::from_value(&body).unwrap();
    assert_eq!(
        admit_committed_copies(&fixture, &corrupted, &first.envelope, NOW_MS + 1).await,
        Err("committed copy could not be opened"),
    );
    let (first_store, exact) = &first_copies[0];
    let first_id = exact.decode().unwrap().header.decode().unwrap().copy_id;
    assert_eq!(
        fixture
            .peer_app
            .store()
            .mailbox()
            .held_disposition(peer, *first_store, first_id)
            .unwrap(),
        None,
    );
    admit_committed_copies(&fixture, &first_copies, &first.envelope, NOW_MS + 1)
        .await
        .unwrap();
    assert_recipient_message(&fixture, delivery, text);
    assert_eq!(
        fixture
            .app
            .store()
            .outbox()
            .status(delivery)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Pending
    );
    assert!(
        fixture
            .app
            .store()
            .outbox()
            .archived_received_receipt_identity(delivery)
            .unwrap()
            .is_none()
    );

    endpoint.close().await;
    reopen_sender(&mut fixture);
    let renewal_at = deadline + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 1;
    let stores = Arc::new(Arc::into_inner(stores).unwrap().map(|(id, store)| {
        let reopened = store.reopen(custody_clock(NOW_MS)).unwrap();
        assert_eq!(reopened.statistics().unwrap().resident_items, 1);
        assert_eq!(
            reopened
                .sweep_expired(custody_clock(renewal_at))
                .unwrap()
                .into_outcome(),
            1
        );
        (id, reopened)
    }));
    assert!(renewal_at < expiry);
    assert!(fixture.app.store().queue_clock().total_ms() < UNDELIVERED_AFTER_MS);
    assert_eq!(
        crate::mailbox::maintenance::Maintenance::default()
            .turn(fixture.app.store(), local, renewal_at)
            .unwrap()
            .0,
        0
    );
    let retired = fixture
        .app
        .store()
        .mailbox()
        .load_send(first_key)
        .unwrap()
        .unwrap();
    assert_eq!(retired.row.phase, SendPhase::PROTECTION_INCOMPLETE);
    assert!(retired.inner.is_none());

    let endpoint = fixture.endpoint().await;
    fixture
        .flush_with(
            &endpoint,
            offline_dials(),
            durable_puts(&fixture, &stores, delivery, renewal_at, &copies),
            DeliveryRetryBatch::route(renewal_at, 100, true),
            Some(true),
        )
        .await;
    let second = fixture.app.store().outbox().get(delivery).unwrap().unwrap();
    let second_key = send_key(&second.envelope);
    assert_durable_custody(&fixture.app, second_key, &stores);
    let renewed_copies = std::mem::take(&mut *copies.lock().unwrap());
    admit_committed_copies(&fixture, &renewed_copies, &second.envelope, renewal_at + 1)
        .await
        .unwrap();
    assert_eq!(
        second_key,
        SendKey {
            revision: first_key.revision + 1,
            ..first_key
        }
    );
    assert_eq!(second.envelope.expires_at_ms, Some(expiry));
    assert_ne!(second.envelope.packet_id, first.envelope.packet_id);
    assert_eq!(second.state, OutboxState::Pending);
    let page = fixture
        .app
        .message_history()
        .page(&fixture.local.device, local, peer, None, 100)
        .unwrap();
    let [message] = page.messages.as_slice() else {
        panic!("expected one visible DM")
    };
    assert_eq!(message.delivery_id, delivery);
    assert_eq!(message.text, text);
    let (renewed_deadline, renewed_copy, _) = copy_state(&fixture.app, second_key);
    assert_eq!(
        renewed_deadline, expiry,
        "renewed transport retains the message expiry"
    );
    assert_ne!(renewed_copy, copy);
    let repo = fixture.app.store().mailbox();
    assert_eq!(
        repo.load_send(first_key).unwrap().unwrap().row.phase,
        SendPhase::CANCELED
    );
    assert!(
        !repo
            .load_send(second_key)
            .unwrap()
            .unwrap()
            .row
            .receipts_allowed
    );

    let repeats = Arc::new(AtomicUsize::new(0));
    fixture
        .flush_batch(
            &endpoint,
            offline_dials(),
            Arc::clone(&repeats),
            DeliveryRetryBatch::route(renewal_at + 31_000, 100, true),
        )
        .await;
    assert_eq!(repeats.load(Ordering::Acquire), 0);
    assert_recipient_message(&fixture, delivery, text);
    assert_eq!(fixture.state(), OutboxState::Pending);
    assert!(
        fixture
            .app
            .store()
            .outbox()
            .archived_received_receipt_identity(delivery)
            .unwrap()
            .is_none()
    );
    endpoint.close().await;
}

#[tokio::test(start_paused = true)]
async fn custody_003_cancellation_blocks_renewal_while_the_message_is_live() {
    let fixture = FanOutFixture::new(118);
    let local = fixture.local.root.account_id();
    let outbox = fixture.app.store().outbox();
    outbox
        .cancel(fixture.queued.envelope.delivery_id, NOW_MS)
        .unwrap();
    let expiry = NOW_MS + 45 * DAY;
    let message = queue_custody_dm(&fixture, "TEST cancel live DM", 205, Some(expiry));
    let key = send_key(&message.envelope);
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(AtomicUsize::new(0));
    fixture
        .flush(&endpoint, offline_dials(), Arc::clone(&submits))
        .await;
    let (deadline, _, _) = copy_state(&fixture.app, key);
    let before = submits.load(Ordering::Acquire);
    assert!(before > 0);
    assert!(NOW_MS + 1 < deadline && deadline + 1 < expiry);
    outbox.cancel(key.logical_id, NOW_MS + 1).unwrap();
    assert_eq!(
        outbox.status(key.logical_id).unwrap().unwrap().state,
        OutboxState::Cancelled
    );
    crate::mailbox::maintenance::Maintenance::default()
        .turn(fixture.app.store(), local, deadline + 1)
        .unwrap();
    fixture
        .flush_batch(
            &endpoint,
            offline_dials(),
            Arc::clone(&submits),
            DeliveryRetryBatch::route(deadline + 1, 100, true),
        )
        .await;
    assert_eq!(submits.load(Ordering::Acquire), before);
    assert!(
        fixture
            .app
            .store()
            .mailbox()
            .load_send(SendKey {
                revision: key.revision + 1,
                ..key
            })
            .unwrap()
            .is_none()
    );
    assert_eq!(
        outbox.status(key.logical_id).unwrap().unwrap().state,
        OutboxState::Cancelled
    );
    endpoint.close().await;
}

#[tokio::test(start_paused = true)]
async fn custody_003_give_up_boundary_keeps_the_message_for_visible_resend() {
    const GIVE_UP_AGE: u64 = 30 * DAY;
    assert_eq!(UNDELIVERED_AFTER_MS, GIVE_UP_AGE);
    let fixture = FanOutFixture::new(117);
    let local = fixture.local.root.account_id();
    let peer = fixture.peer.root.account_id();
    let store = fixture.app.store();
    let outbox = store.outbox();
    outbox
        .cancel(fixture.queued.envelope.delivery_id, NOW_MS)
        .unwrap();
    store.queue_clock().raise_total_to(DAY);
    let queued_at = store.queue_clock().total_ms();
    let text = "TEST visible resend after give-up";
    let delivery = queue_custody_dm(&fixture, text, 203, None)
        .envelope
        .delivery_id;
    let mut sweep = crate::undelivered::UndeliveredSweep::default();
    let now = Instant::now();
    store
        .queue_clock()
        .raise_total_to(queued_at + GIVE_UP_AGE - 60_000);
    assert_eq!(
        sweep.step(&fixture.app, local, NOW_MS + GIVE_UP_AGE - 60_000, now),
        0
    );
    assert_eq!(
        outbox.status(delivery).unwrap().unwrap().state,
        OutboxState::Pending
    );
    store.queue_clock().raise_total_to(queued_at + GIVE_UP_AGE);
    assert_eq!(
        sweep.step(
            &fixture.app,
            local,
            NOW_MS + GIVE_UP_AGE,
            now + Duration::from_secs(3_600)
        ),
        1
    );
    assert_eq!(
        outbox.status(delivery).unwrap().unwrap().state,
        OutboxState::DeadLetter
    );
    let activity = fixture
        .app
        .activity()
        .message_deliveries(local, peer, &[delivery])
        .unwrap();
    assert_eq!(activity.len(), 1);
    assert_eq!(activity[0].state, crate::NetworkActivityState::Failed);
    let page = fixture
        .app
        .message_history()
        .page(&fixture.local.device, local, peer, None, 100)
        .unwrap();
    let [message] = page.messages.as_slice() else {
        panic!("expected the undelivered DM to remain visible")
    };
    assert_eq!(message.delivery_id, delivery);
    assert_eq!(message.text, text);
    let resent = queue_custody_dm(&fixture, &message.text, 204, None);
    assert_ne!(resent.envelope.delivery_id, delivery);
    assert_eq!(resent.state, OutboxState::Pending);
    let page = fixture
        .app
        .message_history()
        .page(&fixture.local.device, local, peer, None, 100)
        .unwrap();
    assert_eq!(page.messages.len(), 2);
    for id in [delivery, resent.envelope.delivery_id] {
        assert!(
            page.messages
                .iter()
                .any(|message| message.delivery_id == id && message.text == text)
        );
    }
}

/// 0.0.5: 64 pending messages past their copies' horizon kept the retention sweep running for
/// good and hid every later row from it.
#[tokio::test]
async fn many_pending_messages_do_not_keep_the_retention_sweep_running() {
    let fixture = FanOutFixture::new(116);
    let account = fixture.local.root.account_id();
    for marker in 1..=70 {
        fixture
            .app
            .friend_packet_authoring()
            .enqueue(
                Arc::clone(&fixture.local.device),
                fixture.app.current_manifest_authority(account).unwrap(),
                fixture.peer.root.account_id(),
                ContentType::new("application/octet-stream".to_owned()).unwrap(),
                b"waiting direct message",
                3_000,
                &mut PatternEntropy(marker),
            )
            .unwrap();
    }
    let later = 200 * 24 * 60 * 60 * 1000;
    let mut maintenance = crate::mailbox::maintenance::Maintenance::default();
    let turns = (1..=20).find(|_| {
        !maintenance
            .turn(fixture.app.store(), account, later)
            .unwrap()
            .1
    });
    assert_eq!(
        turns,
        Some(3),
        "71 waiting messages, met again at their horizon once their copies expired"
    );
    let first = fixture
        .app
        .store()
        .mailbox()
        .retire_sends(account, later, None)
        .unwrap();
    assert_eq!((first.scanned, first.removed), (64, 0));
    let rest = fixture
        .app
        .store()
        .mailbox()
        .retire_sends(account, later, first.next.as_ref())
        .unwrap();
    assert_eq!((rest.scanned, rest.removed), (7, 0));
    assert!(rest.next.is_none());
}
