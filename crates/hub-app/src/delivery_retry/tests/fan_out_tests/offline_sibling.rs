//! Report A (2026-11-12): a friend with one device online and the others offline. Each message
//! of a burst waited out the offline devices' grace before the next one went, so the last of
//! three left about half a minute late; the burst also left in random order.
use super::*;
use crate::delivery_retry::FanOutTails;
use hub_core::ids::DeliveryId;
use hub_store::mailbox::send_intent::SendKey;

/// Every dial the hook saw, by endpoint id, and the deliveries the online device took, with
/// when each reached it.
#[derive(Clone, Default)]
struct Observed {
    dials: Arc<Mutex<Vec<[u8; 32]>>>,
    reached: Arc<Mutex<Vec<(DeliveryId, Duration)>>>,
}

impl Observed {
    fn dials_to(&self, endpoint: &[u8; 32]) -> usize {
        self.dials
            .lock()
            .unwrap()
            .iter()
            .filter(|dialed| *dialed == endpoint)
            .count()
    }

    fn reached(&self) -> Vec<(DeliveryId, Duration)> {
        self.reached.lock().unwrap().clone()
    }
}

/// The peer's first device answers every packet with its own receipt at once; the others are
/// offline: their dials fail with the connect timeout after `offline_after`, or never end.
fn first_device_online(
    fixture: &FanOutFixture,
    started: Instant,
    observed: &Observed,
    offline_after: Option<Duration>,
) -> DirectSendHook {
    let online = fixture.peer_endpoints[0];
    let peer_app = Arc::clone(&fixture.peer_app);
    let device = Arc::clone(&fixture.peer_devices[&online]);
    let observed = observed.clone();
    Arc::new(
        move |destination: IrohEndpointAddr, envelope: &PacketEnvelope| {
            let id = *destination.id.as_bytes();
            observed.dials.lock().unwrap().push(id);
            if id != online {
                return Box::pin(async move {
                    let Some(offline_after) = offline_after else {
                        return std::future::pending().await;
                    };
                    tokio::time::sleep(offline_after).await;
                    Err(DirectSendFailure::FriendPacket(Box::new(
                        hub_net::FriendPacketClientError::Timeout,
                    )))
                });
            }
            observed
                .reached
                .lock()
                .unwrap()
                .push((envelope.delivery_id, started.elapsed()));
            let receipt = receipt_from(&peer_app, &device, envelope);
            Box::pin(async move { Ok(Some(receipt)) })
        },
    )
}

fn counting_mailbox(submits: &Arc<AtomicUsize>) -> MailboxTransportHook {
    let submits = Arc::clone(submits);
    Arc::new(move || {
        submits.fetch_add(1, Ordering::AcqRel);
        Box::pin(async { true })
    })
}

fn send_key(envelope: &PacketEnvelope) -> SendKey {
    SendKey {
        account: envelope.from_account,
        logical_id: envelope.delivery_id,
        revision: envelope.delivery_revision,
        kind: hub_core::mailbox::copy::InnerKind::PACKET,
    }
}

/// The send intent of `envelope`: what its mailbox copy still owes, outliving the process.
fn send_row(
    app: &HubApp,
    envelope: &PacketEnvelope,
) -> hub_core::mailbox::storage_types::client_send::ClientSendRow {
    app.store()
        .mailbox()
        .load_send(send_key(envelope))
        .unwrap()
        .unwrap()
        .row
}

/// The route the retry runtime holds for the peer: its first device as the destination, the
/// mailbox, and the manifest refresh that lists every current device.
struct Route {
    destination: IrohEndpointAddr,
    mailbox: DeliveryMailboxTarget,
}

impl Route {
    fn new(fixture: &FanOutFixture) -> Self {
        Self {
            destination: IrohEndpointAddr::new(fixture.peer.endpoint_secret.public()),
            mailbox: DeliveryMailboxTarget::new(
                &fixture.app,
                fixture.local.root.account_id(),
                fixture.peer.root.account_id(),
                Arc::clone(&fixture.local.device),
            )
            .unwrap(),
        }
    }

    fn target<'route>(&'route self, fixture: &'route FanOutFixture) -> DeliveryRetryTarget<'route> {
        DeliveryRetryTarget {
            destination: &self.destination,
            mailbox: Some(&self.mailbox),
            local_device: fixture.local.device.as_ref(),
            local_account: fixture.local.root.account_id(),
            peer_account: fixture.peer.root.account_id(),
        }
    }

    fn refresh(&self, fixture: &FanOutFixture) -> DeliveryManifestRefreshContext {
        DeliveryManifestRefreshContext::new(
            Arc::clone(&fixture.app),
            self.target(fixture),
            Arc::clone(&fixture.local.device),
            fixture.peer.device.device_id(),
            fixture.peer.device.generation(),
        )
        .unwrap()
    }
}

/// Sends `queued` the way the retry runtime does, one delivery per flush. With `detach`, a
/// flush hands the route on once its delivery is delivered and its tail runs beside the next
/// flushes; without it, each flush waits for its tail, as every flush did before Report A.
/// The mailbox copies the tails made.
async fn send_burst(
    fixture: &FanOutFixture,
    endpoint: &IrohEndpoint,
    hook: DirectSendHook,
    submits: &Arc<AtomicUsize>,
    detach: bool,
) -> DeliveryRetryReport {
    let route = Route::new(fixture);
    let target = route.target(fixture);
    let refresh = route.refresh(fixture);
    let retry = fixture
        .app
        .delivery_retry()
        .with_direct_send_hook(hook)
        .with_mailbox_submit_hook(counting_mailbox(submits))
        .with_live_link_hook(Some(true));
    let mut tails = FanOutTails::default();
    let mut copies = DeliveryRetryReport::default();
    loop {
        let batch = DeliveryRetryBatch::route(NOW_MS, 1, true);
        let report = if detach {
            let (result, more) = tails
                .drive(retry.flush_route_detaching(endpoint, target, Some(&refresh), batch))
                .await;
            tails.adopt(more);
            result.unwrap()
        } else {
            let report = retry
                .flush_route_configured(endpoint, target, Some(&refresh), batch)
                .await
                .unwrap();
            copies.mailbox_acknowledged += report.mailbox_acknowledged;
            copies.mailbox_failed += report.mailbox_failed;
            report
        };
        if report.attempted == 0 {
            break;
        }
        assert_eq!(report.delivered, 1, "{report:?}");
    }
    let settled = tails.finish().await;
    copies.mailbox_acknowledged += settled.mailbox_acknowledged;
    copies.mailbox_failed += settled.mailbox_failed;
    copies
}

/// Report A, the burst: three DMs to a friend whose first device is online and whose other
/// devices are offline reach the online device at once and in the order they were queued,
/// and every one still leaves its mailbox copy for the offline devices.
#[tokio::test(start_paused = true)]
async fn a_burst_reaches_the_online_device_in_order_without_waiting_for_the_offline_ones() {
    let mut timings = Vec::new();
    for detach in [false, true] {
        let fixture = FanOutFixture::new(101);
        let mut queued = vec![fixture.queued.envelope.delivery_id];
        queued.extend(fixture.enqueue_more(2));
        let envelopes = queued
            .iter()
            .map(|id| {
                fixture
                    .app
                    .store()
                    .outbox()
                    .get(*id)
                    .unwrap()
                    .unwrap()
                    .envelope
            })
            .collect::<Vec<_>>();
        let endpoint = fixture.endpoint().await;
        let started = Instant::now();
        let observed = Observed::default();
        let submits = Arc::new(AtomicUsize::new(0));

        let copies = send_burst(
            &fixture,
            &endpoint,
            first_device_online(&fixture, started, &observed, Some(OFFLINE_DIAL)),
            &submits,
            detach,
        )
        .await;

        let reached = observed.reached();
        assert_eq!(
            reached.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            queued,
            "the online device takes the burst in the order it was queued"
        );
        let last = reached.last().unwrap().1;
        timings.push(last);
        assert_eq!(copies.mailbox_acknowledged, 3, "{copies:?}");
        assert_eq!(copies.mailbox_failed, 0);
        assert!(submits.load(Ordering::Acquire) >= 3);
        for envelope in &envelopes {
            assert_eq!(
                fixture
                    .app
                    .store()
                    .outbox()
                    .status(envelope.delivery_id)
                    .unwrap()
                    .unwrap()
                    .state,
                OutboxState::Delivered
            );
            let row = send_row(&fixture.app, envelope);
            assert_eq!(row.soft_pending, 0, "the offline devices' copy is stored");
        }
        endpoint.close().await;
    }
    let [joined, detached] = timings[..] else {
        unreachable!()
    };
    eprintln!(
        "last of 3 reached the online device: each flush waiting for its tail {joined:?}, \
         tails beside the next flushes {detached:?}"
    );
    assert!(
        joined >= OFFLINE_DIAL.min(DIRECT_RECEIPT_GRACE),
        "waiting for each tail held the burst: {joined:?}"
    );
    assert!(
        detached < Duration::from_secs(1),
        "no message waits for the offline devices: {detached:?}"
    );
}

/// Report A, a restart mid-grace: the sender closes while the offline devices' grace runs, so
/// the tail never makes their mailbox copy. The receipt that delivered the packet left its
/// mailbox send intent owing that copy, which the reopened app's mailbox send worker finds
/// and makes.
#[tokio::test(start_paused = true)]
async fn a_restart_during_the_grace_still_leaves_the_offline_devices_their_copy() {
    let fixture = FanOutFixture::new(101);
    let endpoint = fixture.endpoint().await;
    let observed = Observed::default();
    let submits = Arc::new(AtomicUsize::new(0));
    let queued = fixture.queued.envelope.clone();
    {
        let route = Route::new(&fixture);
        let refresh = route.refresh(&fixture);
        let retry = fixture
            .app
            .delivery_retry()
            .with_direct_send_hook(first_device_online(
                &fixture,
                Instant::now(),
                &observed,
                None,
            ))
            .with_mailbox_submit_hook(counting_mailbox(&submits))
            .with_live_link_hook(Some(true));
        let (result, tails) = retry
            .flush_route_detaching(
                &endpoint,
                route.target(&fixture),
                Some(&refresh),
                DeliveryRetryBatch::route(NOW_MS, 1, true),
            )
            .await;
        assert_eq!(result.unwrap().delivered, 1);
        assert!(!tails.is_empty(), "the offline devices' grace is under way");
        // The app closes now: the tail's dials and its copy never run.
        drop(tails);
    }
    assert_eq!(submits.load(Ordering::Acquire), 0);
    assert_eq!(fixture.state(), OutboxState::Delivered);

    let FanOutFixture {
        app,
        _directories: directories,
        local,
        peer_app,
        ..
    } = fixture;
    drop(peer_app);
    assert_eq!(
        Arc::strong_count(&app),
        1,
        "nothing else holds the closing app"
    );
    drop(app);
    let app = Arc::new(HubApp::open(Some(directories[0].path())).unwrap());
    // The mailbox service pins the app configures at each start.
    crate::friend_test_support::configure(&app);

    // What the mailbox send worker (`complete_mailbox_sends`) takes: a delivered packet whose
    // copy for a device without a receipt is still owed.
    let page = app
        .store()
        .mailbox()
        .due_sends(local.root.account_id(), u64::MAX, None, 16)
        .unwrap();
    let row = page
        .rows
        .iter()
        .find(|row| SendKey::of(row) == send_key(&queued))
        .expect("the delivered packet's copy is due after the restart");
    assert!(row.hard_complete);
    assert_ne!(row.soft_pending, 0);
    assert_eq!(
        row.progress,
        hub_core::mailbox::storage_types::client_send::DeliveryProgress::DELIVERED
    );

    app.delivery_retry()
        .with_mailbox_submit_hook(counting_mailbox(&submits))
        .retry_delivered_packet_copy(&endpoint, Arc::clone(&local.device), &queued, NOW_MS)
        .await
        .unwrap();
    assert!(submits.load(Ordering::Acquire) > 0, "the copy is stored");
    assert_eq!(send_row(&app, &queued).soft_pending, 0);
    endpoint.close().await;
}

/// 0.0.6: a friend's Mac reconciled its whole network every 4.7 s for 14 hours. A send that stays
/// due is taken again round after round, and the end of each round counted as "none due": every
/// change of that was told to the routes, whose reconcile woke the next pass.
#[tokio::test]
async fn a_send_that_stays_due_is_told_to_the_routes_once() {
    use hub_store::mailbox::send_intent::CompactSend;
    let fixture = FanOutFixture::new(101);
    let account = fixture.local.root.account_id();
    let endpoint = fixture.endpoint().await;
    // A receipt without its body fails before any attempt could set a later time for it.
    let id = hub_core::ids::DeliveryId::from_bytes([9; 16]);
    let stuck = CompactSend::new(
        SendKey {
            account,
            logical_id: id,
            revision: 0,
            kind: hub_core::mailbox::copy::InnerKind::RECEIPT,
        },
        fixture.peer.root.account_id(),
        id,
        hub_core::time::unix_now_ms_saturating(),
        [3; 32],
    )
    .unwrap();
    fixture
        .app
        .store()
        .mailbox()
        .insert_compact_send(&stuck)
        .unwrap();

    let resources = fixture.app.mailbox_resources.get(account).unwrap();
    let mut events = fixture.app.subscribe_state_invalidations();
    for _ in 0..5 {
        let taken = fixture
            .app
            .complete_mailbox_sends(&endpoint, account, Arc::clone(&fixture.local.device))
            .await;
        assert!(taken.is_err(), "the round takes the stuck send");
        assert!(resources.control_send_after.lock().unwrap().is_some());
        let ended = fixture
            .app
            .complete_mailbox_sends(&endpoint, account, Arc::clone(&fixture.local.device))
            .await;
        assert_eq!(
            ended.unwrap(),
            Some(Duration::from_secs(5)),
            "the round ended; the send is still due"
        );
        assert!(resources.control_send_after.lock().unwrap().is_none());
    }
    let mut told = 0;
    while let Ok(event) = events.try_recv() {
        told += usize::from(
            event
                .scopes
                .as_slice()
                .contains(&crate::StateInvalidationScope::NetworkRoutes),
        );
    }
    assert_eq!(told, 1, "sends became due once");
    endpoint.close().await;
}

/// Report A, the per-device memo: a device whose dial just failed is not dialed for the next
/// packet, which leaves its mailbox copy at once; the device reaching this one ends that.
#[tokio::test(start_paused = true)]
async fn a_device_that_just_failed_its_dial_gets_the_mailbox_copy_until_it_reaches_us() {
    let fixture = FanOutFixture::new(101);
    let offline = *fixture.peer_endpoints.last().unwrap();
    let endpoint = fixture.endpoint().await;
    let observed = Observed::default();
    let submits = Arc::new(AtomicUsize::new(0));
    let hook = first_device_online(&fixture, Instant::now(), &observed, Some(Duration::ZERO));
    let (fixture_ref, endpoint_ref, submits_ref) = (&fixture, &endpoint, &submits);
    let send = move |hook: DirectSendHook| {
        fixture_ref.flush_with(
            endpoint_ref,
            hook,
            counting_mailbox(submits_ref),
            DeliveryRetryBatch::route(NOW_MS, 100, true),
            Some(true),
        )
    };

    let report = send(Arc::clone(&hook)).await;
    assert_eq!(report.delivered, 1);
    assert_eq!(report.mailbox_acknowledged, 1);
    assert_eq!(observed.dials_to(&offline), 1);
    assert!(fixture.app.unreachable_devices.is_waiting(&offline));

    fixture.enqueue_more(1);
    let started = Instant::now();
    let report = send(Arc::clone(&hook)).await;
    assert_eq!(report.delivered, 1);
    assert_eq!(
        report.mailbox_acknowledged, 1,
        "the copy serves the skipped device"
    );
    assert_eq!(
        observed.dials_to(&offline),
        1,
        "the failed device is not dialed again"
    );
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "nothing waits for the skipped device"
    );

    fixture
        .app
        .note_device_reached(hub_core::ids::IrohEndpointId::from_bytes(offline));
    assert!(!fixture.app.unreachable_devices.is_waiting(&offline));
    fixture.enqueue_more(1);
    let report = send(hook).await;
    assert_eq!(report.delivered, 1);
    assert_eq!(
        observed.dials_to(&offline),
        2,
        "a device that reached us is dialed again"
    );
    endpoint.close().await;
}
