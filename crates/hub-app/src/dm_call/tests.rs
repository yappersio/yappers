//! DM calls over the in-memory network (`memory.rs`): who rings, who wins,
//! how each side's call ends, the ring timeout on a paused clock, and the
//! one-call slot (a Space voice channel included), and the network going
//! away. The live-audio admission and media of a ring are tested over real
//! endpoints in `tests/friend_request_ingress/audio_control_tests.rs`.

use std::{num::NonZeroU16, sync::Arc, time::Duration};

use hub_core::{
    ids::{AccountId, DeviceId},
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
};
use hub_crypto::VaultPassword;
use hub_net::{EndpointConfig, EndpointMode};
use tokio::{sync::watch, time::timeout};

use super::{memory::MemoryNetwork, *};
use crate::{HubApp, InitialVaultProtector, live_audio_media_channel};

/// How long a test waits for a call to get somewhere.
const WAIT: Duration = Duration::from_secs(10);

#[tokio::test]
async fn video_start_ring_accept_and_record_keep_the_hint() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob = device(&network, 2, 21);
    let (_alice_media, alice_io) = live_audio_media_channel();
    let started = alice
        .app
        .dm_calls()
        .start_for_owner(
            alice.app.dm_calls().owner().unwrap(),
            account(2),
            alice_io,
            true,
        )
        .unwrap();
    assert!(started.video);
    let ring = view_until(&bob, ringing).await.unwrap();
    assert!(ring.video);
    let (_bob_media, bob_io) = live_audio_media_channel();
    let accepted = bob.app.dm_calls().accept(ring.call_id, bob_io).unwrap();
    assert!(accepted.video);
    assert!(view_until(&alice, in_call).await.unwrap().video);
    assert!(view_until(&bob, in_call).await.unwrap().video);
    alice.app.dm_calls().hang_up();
    assert!(records_until(&alice, 1).await[0].video);
    assert!(records_until(&bob, 1).await[0].video);
}

/// One device of the in-memory network, with every record its calls left.
struct Device {
    _directory: tempfile::TempDir,
    app: Arc<HubApp>,
    /// The number the in-memory network is attached as.
    attachment: u64,
    records: watch::Receiver<Vec<DmCallRecord>>,
}

fn account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}

fn device_id(marker: u8) -> DeviceId {
    DeviceId::from_bytes([marker; 32])
}

/// Device `device` of account `account`, online on `network`.
fn device(network: &Arc<MemoryNetwork>, account_marker: u8, device_marker: u8) -> Device {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    attach(network, directory, app, account_marker, device_marker)
}

/// A device like [`device`] whose application also holds a real local
/// account, in a voice channel of a Space that account created.
fn device_in_voice_channel(
    network: &Arc<MemoryNetwork>,
    account_marker: u8,
    device_marker: u8,
) -> Device {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let password = VaultPassword::new("dm-call-in-a-voice-channel");
    app.create_account(InitialVaultProtector::Password(&password))
        .unwrap();
    let signing = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .into_shared_signing_device();
    let rooms = app.scoped_rooms();
    let room_id = rooms
        .create_space(&signing, "Space", 1_000)
        .unwrap()
        .room_id;
    let channel_id = rooms
        .create_voice_channel(
            &signing,
            room_id,
            "lounge",
            &[(
                RoomChannelAccessGrantee::Everyone,
                RoomChannelAccessMode::READ_WRITE,
            )],
            1_010,
        )
        .unwrap();
    rooms.join_voice(&signing, room_id, channel_id).unwrap();
    assert!(
        rooms.local_voice_channel().is_some(),
        "the device is in the voice channel"
    );
    attach(network, directory, app, account_marker, device_marker)
}

/// `app` as device `device_marker` of account `account_marker`, online on `network`.
fn attach(
    network: &Arc<MemoryNetwork>,
    directory: tempfile::TempDir,
    app: Arc<HubApp>,
    account_marker: u8,
    device_marker: u8,
) -> Device {
    let attachment = network.join(&app, account(account_marker), device_id(device_marker));
    let (records, receiver) = watch::channel(Vec::new());
    app.dm_calls()
        .set_record_sink(move |record| records.send_modify(|all| all.push(record)));
    Device {
        _directory: directory,
        app,
        attachment,
        records: receiver,
    }
}

/// Waits until `device`'s current call satisfies `done`, and returns it.
async fn view_until(
    device: &Device,
    done: impl Fn(Option<DmCallView>) -> bool,
) -> Option<DmCallView> {
    let mut views = device.app.dm_calls().subscribe();
    timeout(WAIT, async {
        loop {
            let view = *views.borrow_and_update();
            if done(view) {
                return view;
            }
            views.changed().await.unwrap();
        }
    })
    .await
    .expect("the call never got there")
}

fn ringing(view: Option<DmCallView>) -> bool {
    view.is_some_and(|view| view.phase == DmCallPhase::Ringing)
}

fn in_call(view: Option<DmCallView>) -> bool {
    view.is_some_and(|view| view.phase == DmCallPhase::InCall)
}

fn idle(view: Option<DmCallView>) -> bool {
    view.is_none()
}

/// Waits until `device` holds `count` records, and returns them.
async fn records_until(device: &Device, count: usize) -> Vec<DmCallRecord> {
    let mut records = device.records.clone();
    timeout(WAIT, async {
        loop {
            if records.borrow_and_update().len() >= count {
                return records.borrow().clone();
            }
            records.changed().await.unwrap();
        }
    })
    .await
    .expect("the calls never ended")
}

#[tokio::test]
async fn every_callee_device_rings_the_first_accept_wins_and_a_hang_up_ends_both_sides() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let alice_laptop = device(&network, 1, 12);
    let bob_desk = device(&network, 2, 21);
    let bob_phone = device(&network, 2, 22);

    let (alice_media, alice_io) = live_audio_media_channel();
    let started = alice.app.dm_calls().start(account(2), alice_io).unwrap();
    assert_eq!(started.direction, DmCallDirection::Outgoing);
    assert_eq!(started.phase, DmCallPhase::Ringing);
    assert!(!started.video);
    assert_eq!(started.peer_account_id, account(2));
    assert!(!started.peer_ringing);

    for callee in [&bob_desk, &bob_phone] {
        let ring = view_until(callee, ringing).await.unwrap();
        assert_eq!(ring.call_id, started.call_id);
        assert_eq!(ring.direction, DmCallDirection::Incoming);
        assert_eq!(ring.peer_account_id, account(1));
    }
    view_until(&alice, |view| view.is_some_and(|view| view.peer_ringing)).await;
    assert!(
        alice_laptop.app.dm_calls().current().is_none(),
        "the caller's own other devices never ring"
    );

    let (bob_media, bob_io) = live_audio_media_channel();
    let accepted = bob_desk
        .app
        .dm_calls()
        .accept(started.call_id, bob_io)
        .unwrap();
    assert_eq!(accepted.phase, DmCallPhase::Connecting);
    view_until(&alice, in_call).await;
    let bob_in_call = view_until(&bob_desk, in_call).await.unwrap();
    assert!(bob_in_call.connected_at_ms.is_some());

    let elsewhere = records_until(&bob_phone, 1).await;
    assert_eq!(elsewhere[0].outcome, DmCallOutcome::AnsweredElsewhere);
    assert_eq!(elsewhere[0].call_id, started.call_id);
    view_until(&bob_phone, idle).await;
    assert_eq!(
        bob_phone
            .app
            .dm_calls()
            .accept(started.call_id, live_audio_media_channel().1),
        Err(DmCallError::UnknownCall),
        "the other ring stopped"
    );

    alice.app.dm_calls().hang_up();
    let caller = records_until(&alice, 1).await;
    let callee = records_until(&bob_desk, 1).await;
    assert_eq!(caller[0].outcome, DmCallOutcome::Completed);
    assert_eq!(caller[0].direction, DmCallDirection::Outgoing);
    assert!(caller[0].connected_at_ms.is_some());
    assert_eq!(callee[0].outcome, DmCallOutcome::Completed);
    assert_eq!(callee[0].direction, DmCallDirection::Incoming);
    assert_eq!(callee[0].peer_account_id, account(1));
    view_until(&alice, idle).await;
    view_until(&bob_desk, idle).await;
    assert!(alice_media.is_stopped(), "the caller's media stops");
    assert!(bob_media.is_stopped(), "the callee's media stops");
    assert!(alice_laptop.records.borrow().is_empty());
}

#[tokio::test]
async fn a_callee_device_dialed_late_hears_the_call_was_answered_elsewhere() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob_desk = device(&network, 2, 21);
    let bob_phone = device(&network, 2, 22);
    let phone_dial = network.hold_dials(device_id(22));

    let (_alice_media, alice_io) = live_audio_media_channel();
    let started = alice.app.dm_calls().start(account(2), alice_io).unwrap();
    view_until(&bob_desk, ringing).await;
    view_until(&bob_phone, ringing).await;
    let (_bob_media, bob_io) = live_audio_media_channel();
    bob_desk
        .app
        .dm_calls()
        .accept(started.call_id, bob_io)
        .unwrap();
    view_until(&alice, in_call).await;
    view_until(&bob_desk, in_call).await;

    // The phone's dial completes on the caller only after the desk answered.
    phone_dial.notify_one();
    let phone = records_until(&bob_phone, 1).await;
    assert_eq!(phone[0].outcome, DmCallOutcome::AnsweredElsewhere);
    assert_eq!(phone[0].call_id, started.call_id);
    view_until(&bob_phone, idle).await;
    assert!(
        in_call(alice.app.dm_calls().current()),
        "the call stays on the desk"
    );
    assert!(in_call(bob_desk.app.dm_calls().current()));
}

/// #8: a phone that wakes after another device accepted is dialed again
/// during the late window and hears the call was answered elsewhere, without
/// ever ringing or notifying; the winner's call and media continue.
#[tokio::test(start_paused = true)]
async fn a_phone_that_wakes_after_another_device_accepted_hears_answered_elsewhere_without_ringing()
{
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob_desk = device(&network, 2, 21);
    let bob_phone = device(&network, 2, 22);
    network.go_offline(device_id(22));

    let (alice_media, alice_io) = live_audio_media_channel();
    let started = alice.app.dm_calls().start(account(2), alice_io).unwrap();
    view_until(&bob_desk, ringing).await;
    let (_bob_media, bob_io) = live_audio_media_channel();
    bob_desk
        .app
        .dm_calls()
        .accept(started.call_id, bob_io)
        .unwrap();
    view_until(&alice, in_call).await;
    view_until(&bob_desk, in_call).await;
    assert!(bob_phone.app.dm_calls().current().is_none());
    let dials_before = network.dials(device_id(22)).started;

    network.go_online(device_id(22));
    tokio::time::advance(REDIAL_UNREACHED).await;
    let phone = records_until(&bob_phone, 1).await;
    assert_eq!(phone[0].outcome, DmCallOutcome::AnsweredElsewhere);
    assert_eq!(phone[0].call_id, started.call_id);
    assert!(
        bob_phone.app.dm_calls().current().is_none(),
        "the late link never rang"
    );
    assert!(network.dials(device_id(22)).started > dials_before);
    assert!(
        !alice_media.is_stopped(),
        "the winner's media keeps running"
    );
    assert!(in_call(alice.app.dm_calls().current()));
    assert!(in_call(bob_desk.app.dm_calls().current()));

    alice.app.dm_calls().hang_up();
    records_until(&alice, 1).await;
    assert!(alice_media.is_stopped());
}

/// #8: after the caller hung up, a phone that wakes in the next 15 s hears
/// `Cancel` from a detached late notifier: it never rings, notifies or
/// leaves a missed call, and the caller's slot and record are already free.
#[tokio::test(start_paused = true)]
async fn a_phone_that_wakes_after_the_caller_hung_up_hears_cancel_without_ringing() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob_desk = device(&network, 2, 21);
    let bob_phone = device(&network, 2, 22);
    network.go_offline(device_id(22));

    let (_alice_media, alice_io) = live_audio_media_channel();
    alice.app.dm_calls().start(account(2), alice_io).unwrap();
    view_until(&bob_desk, ringing).await;
    alice.app.dm_calls().hang_up();
    let caller = records_until(&alice, 1).await;
    assert_eq!(caller[0].outcome, DmCallOutcome::Cancelled);
    view_until(&alice, idle).await;
    assert_eq!(
        alice.app.dm_calls().join_space_voice(|| 7),
        Ok(7),
        "the late notifier holds no slot"
    );
    let dials_before = network.dials(device_id(22)).started;

    network.go_online(device_id(22));
    tokio::time::advance(REDIAL_UNREACHED).await;
    timeout(WAIT, async {
        loop {
            if network.dials(device_id(22)).started > dials_before {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the late phone was dialed again");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        bob_phone.app.dm_calls().current().is_none(),
        "the late link never rang"
    );
    assert!(
        bob_phone.records.borrow().is_empty(),
        "the late link left no missed call"
    );
}

/// #8: the late notifier stops at 15 s and never dials a device whose
/// authority was withdrawn.
#[tokio::test(start_paused = true)]
async fn late_ring_dialling_skips_withdrawn_devices_and_stops_after_15_seconds() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let _bob_phone = device(&network, 2, 21);
    let bob_tablet = device(&network, 2, 22);
    network.go_offline(device_id(21));
    network.go_offline(device_id(22));

    let (_alice_media, alice_io) = live_audio_media_channel();
    alice.app.dm_calls().start(account(2), alice_io).unwrap();
    tokio::time::sleep(Duration::from_millis(1)).await;
    alice.app.dm_calls().hang_up();
    assert_eq!(
        records_until(&alice, 1).await[0].outcome,
        DmCallOutcome::Cancelled
    );
    let phone_dials = network.dials(device_id(21)).started;
    network.withdraw_device(device_id(21));
    network.go_online(device_id(21));
    let tablet_dials = network.dials(device_id(22)).started;

    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(
        network.dials(device_id(21)).started,
        phone_dials,
        "a withdrawn device is not dialed"
    );
    assert!(
        network.dials(device_id(22)).started > tablet_dials,
        "the remaining device is still dialed"
    );

    // The late window starts when the caller hung up (about 1 ms in).
    tokio::time::sleep(Duration::from_secs(11)).await;
    network.go_online(device_id(22));
    let after_window = network.dials(device_id(22)).started;
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(
        network.dials(device_id(22)).started,
        after_window,
        "nothing is dialed after the 15 s window"
    );
    assert!(
        bob_tablet.records.borrow().is_empty(),
        "no missed call was left"
    );
}

/// #8: a push wake waiting for a late phone returns at once with
/// `answered_elsewhere` when the call was answered on another device.
#[tokio::test(start_paused = true)]
async fn a_call_wake_ends_at_once_when_the_late_link_is_answered_elsewhere() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob_desk = device(&network, 2, 21);
    let bob_phone = device(&network, 2, 22);
    network.go_offline(device_id(22));
    let wake = wake_network(&bob_phone, account(2)).await;
    let woken = Instant::now();
    let waker = tokio::spawn(async move {
        wake.handle_push_wake(hub_core::push::PushWakeClass::CALL, Duration::from_secs(25))
            .await
    });
    tokio::task::yield_now().await;

    let (_alice_media, alice_io) = live_audio_media_channel();
    let started = alice.app.dm_calls().start(account(2), alice_io).unwrap();
    view_until(&bob_desk, ringing).await;
    let (_bob_media, bob_io) = live_audio_media_channel();
    bob_desk
        .app
        .dm_calls()
        .accept(started.call_id, bob_io)
        .unwrap();
    view_until(&alice, in_call).await;
    network.go_online(device_id(22));
    tokio::time::advance(REDIAL_UNREACHED).await;
    let outcome = timeout(WAIT, waker)
        .await
        .expect("the wake never ended")
        .unwrap();
    assert!(outcome.incoming_call.is_none());
    assert!(outcome.answered_elsewhere);
    assert!(!outcome.cancelled);
    assert!(!outcome.timed_out);
    assert!(
        woken.elapsed() < crate::push_registration::transport::CALL_RING_WAIT,
        "the wake ended before its no-ring wait: {:?}",
        woken.elapsed()
    );
    assert!(in_call(alice.app.dm_calls().current()));

    alice.app.dm_calls().hang_up();
    records_until(&alice, 1).await;
}

#[tokio::test]
async fn exact_owner_mutations_cannot_hang_up_or_accept_a_replacement_call() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob = device(&network, 2, 21);
    let (_first_media, io) = live_audio_media_channel();
    let first = alice.app.dm_calls().start(account(2), io).unwrap();
    view_until(&bob, ringing).await;
    alice
        .app
        .dm_calls()
        .hang_up_for_owner(first.owner, first.call_id)
        .unwrap();
    records_until(&alice, 1).await;
    view_until(&alice, idle).await;
    view_until(&bob, idle).await;
    let (_next_media, io) = live_audio_media_channel();
    let next = alice
        .app
        .dm_calls()
        .start_for_owner(first.owner, account(2), io, false)
        .unwrap();
    let incoming = view_until(&bob, ringing).await.unwrap();
    assert_eq!(
        alice
            .app
            .dm_calls()
            .hang_up_for_owner(first.owner, first.call_id),
        Err(DmCallError::UnknownCall)
    );
    assert_eq!(
        alice.app.dm_calls().current().unwrap().call_id,
        next.call_id
    );
    let (_unused, io) = live_audio_media_channel();
    assert_eq!(
        bob.app.dm_calls().accept_for_owner(
            DmCallOwner {
                attachment: incoming.owner.attachment + 1,
                ..incoming.owner
            },
            incoming.call_id,
            io
        ),
        Err(DmCallError::UnknownCall)
    );
    assert_eq!(
        bob.app.dm_calls().current().unwrap().phase,
        DmCallPhase::Ringing
    );
    let (_accepted, io) = live_audio_media_channel();
    bob.app
        .dm_calls()
        .accept_for_owner(incoming.owner, incoming.call_id, io)
        .unwrap();
    view_until(&alice, in_call).await;
    alice
        .app
        .dm_calls()
        .hang_up_for_owner(next.owner, next.call_id)
        .unwrap();
    records_until(&alice, 2).await;
}

/// Swarm s12 (bz17 calls bz26 across machines): the callee's account
/// network had restarted, so its call network is attached as 2. An accept
/// naming the first attachment -- what the swarm bot sent, its desktop
/// session's number -- is a stale lifetime, refused `UnknownCall`
/// (`dm_call_state_changed` on the bridge) with the ring left ringing; the
/// owner the ring itself shows connects at once.
#[tokio::test]
async fn after_a_network_restart_the_rings_own_owner_accepts_and_the_old_attachment_is_stale() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob = device(&network, 2, 21);
    let restarted = network.restart(&bob.app, account(2), device_id(21));
    assert_eq!(restarted, bob.attachment + 1);
    let (_alice_media, io) = live_audio_media_channel();
    alice.app.dm_calls().start(account(2), io).unwrap();
    let ring = view_until(&bob, ringing).await.unwrap();
    assert_eq!(ring.owner.attachment, restarted);
    assert_eq!(bob.app.dm_calls().owner(), Some(ring.owner));
    let (_stale, io) = live_audio_media_channel();
    assert_eq!(
        bob.app.dm_calls().accept_for_owner(
            DmCallOwner {
                attachment: bob.attachment,
                ..ring.owner
            },
            ring.call_id,
            io
        ),
        Err(DmCallError::UnknownCall)
    );
    assert!(
        ringing(bob.app.dm_calls().current()),
        "a stale accept leaves the ring"
    );
    let (_bob_media, io) = live_audio_media_channel();
    bob.app
        .dm_calls()
        .accept_for_owner(bob.app.dm_calls().owner().unwrap(), ring.call_id, io)
        .unwrap();
    view_until(&alice, in_call).await;
    view_until(&bob, in_call).await;
    alice.app.dm_calls().hang_up();
    records_until(&alice, 1).await;
}

#[tokio::test]
async fn a_decline_ends_the_call_for_the_caller_and_the_callees_other_devices() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob_desk = device(&network, 2, 21);
    let bob_phone = device(&network, 2, 22);

    let (alice_media, alice_io) = live_audio_media_channel();
    let started = alice.app.dm_calls().start(account(2), alice_io).unwrap();
    view_until(&bob_desk, ringing).await;
    view_until(&bob_phone, ringing).await;
    bob_phone.app.dm_calls().decline(started.call_id).unwrap();

    assert_eq!(
        records_until(&alice, 1).await[0].outcome,
        DmCallOutcome::Declined
    );
    assert_eq!(
        records_until(&bob_phone, 1).await[0].outcome,
        DmCallOutcome::Declined
    );
    assert_eq!(
        records_until(&bob_desk, 1).await[0].outcome,
        DmCallOutcome::AnsweredElsewhere
    );
    for device in [&alice, &bob_desk, &bob_phone] {
        view_until(device, idle).await;
    }
    assert!(alice_media.is_stopped());
}

#[tokio::test]
async fn hanging_up_while_ringing_cancels_every_ring_as_a_missed_call() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob_desk = device(&network, 2, 21);
    let bob_phone = device(&network, 2, 22);

    let (_alice_media, alice_io) = live_audio_media_channel();
    alice.app.dm_calls().start(account(2), alice_io).unwrap();
    view_until(&bob_desk, ringing).await;
    view_until(&bob_phone, ringing).await;
    alice.app.dm_calls().hang_up();

    assert_eq!(
        records_until(&alice, 1).await[0].outcome,
        DmCallOutcome::Cancelled
    );
    for callee in [&bob_desk, &bob_phone] {
        let missed = records_until(callee, 1).await;
        assert_eq!(missed[0].outcome, DmCallOutcome::Missed);
        assert_eq!(missed[0].duration_ms, 0);
        view_until(callee, idle).await;
    }
}

#[tokio::test(start_paused = true)]
async fn an_unanswered_ring_times_out_after_30_seconds_as_a_missed_call() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob = device(&network, 2, 21);

    let (_alice_media, alice_io) = live_audio_media_channel();
    alice.app.dm_calls().start(account(2), alice_io).unwrap();
    view_until(&bob, ringing).await;
    view_until(&alice, |view| view.is_some_and(|view| view.peer_ringing)).await;

    tokio::time::advance(DM_CALL_RING_TIMEOUT - Duration::from_secs(1)).await;
    assert!(ringing(alice.app.dm_calls().current()), "29 s in, it rings");
    assert!(ringing(bob.app.dm_calls().current()));

    tokio::time::advance(Duration::from_secs(1)).await;
    let caller = records_until(&alice, 1).await;
    let callee = records_until(&bob, 1).await;
    assert_eq!(caller[0].outcome, DmCallOutcome::NoAnswer);
    assert_eq!(callee[0].outcome, DmCallOutcome::Missed);
    assert_eq!(callee[0].connected_at_ms, None);
    assert_eq!(callee[0].duration_ms, 0);
    view_until(&alice, idle).await;
    view_until(&bob, idle).await;
}

/// #8: a call to an offline callee says "calling" for the whole ring, its
/// device dialed again on the way, and ends unavailable once the ring ends;
/// an account with no device at all is unavailable at once.
#[tokio::test(start_paused = true)]
async fn an_offline_callee_keeps_the_call_calling_until_the_ring_ends() {
    assert_eq!(DM_CALL_RING_TIMEOUT, Duration::from_secs(30));
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob = device(&network, 2, 21);
    network.go_offline(device_id(21));

    let (alice_media, alice_io) = live_audio_media_channel();
    alice.app.dm_calls().start(account(2), alice_io).unwrap();
    // The call's task starts its ring.
    tokio::time::sleep(Duration::from_millis(1)).await;
    tokio::time::advance(DM_CALL_RING_TIMEOUT - Duration::from_secs(1)).await;
    assert!(ringing(alice.app.dm_calls().current()), "29 s in, it calls");
    assert!(alice.records.borrow().is_empty());

    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(
        records_until(&alice, 1).await[0].outcome,
        DmCallOutcome::Unavailable
    );
    view_until(&alice, idle).await;
    assert!(alice_media.is_stopped());
    assert!(bob.app.dm_calls().current().is_none());
    assert!(bob.records.borrow().is_empty());

    let (_media, io) = live_audio_media_channel();
    alice.app.dm_calls().start(account(3), io).unwrap();
    assert_eq!(
        records_until(&alice, 2).await[1].outcome,
        DmCallOutcome::Unavailable
    );
}

/// #8: a callee device that comes online during the ring is dialed again
/// and rings.
#[tokio::test(start_paused = true)]
async fn a_callee_back_online_during_the_ring_rings() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob = device(&network, 2, 21);
    network.go_offline(device_id(21));

    let (_alice_media, alice_io) = live_audio_media_channel();
    alice.app.dm_calls().start(account(2), alice_io).unwrap();
    tokio::time::sleep(Duration::from_millis(1)).await;
    tokio::time::advance(Duration::from_secs(5)).await;
    assert!(bob.app.dm_calls().current().is_none());
    network.go_online(device_id(21));
    view_until(&bob, ringing).await;
    view_until(&alice, |view| view.is_some_and(|view| view.peer_ringing)).await;
    alice.app.dm_calls().hang_up();
    assert_eq!(
        records_until(&alice, 1).await[0].outcome,
        DmCallOutcome::Cancelled
    );
}

/// A phone that wakes for the call comes onto the network some seconds into
/// the ring, while a dial that nobody answered may still wait: it rings within
/// a few seconds of that, and is never dialed twice at once.
#[tokio::test(start_paused = true)]
async fn a_phone_that_wakes_during_the_ring_rings_within_seconds_by_one_dial_at_a_time() {
    for wakes_after in [4, 9, 17].map(Duration::from_secs) {
        let network = Arc::new(MemoryNetwork::default());
        let alice = device(&network, 1, 11);
        let bob = device(&network, 2, 21);
        network.go_offline(device_id(21));
        network.answer_nothing_for(device_id(21), REACH_TIMEOUT);

        let (_alice_media, alice_io) = live_audio_media_channel();
        let started = alice.app.dm_calls().start(account(2), alice_io).unwrap();
        tokio::time::sleep(wakes_after).await;
        assert!(bob.app.dm_calls().current().is_none());
        network.go_online(device_id(21));
        let awake = Instant::now();
        let ring = view_until(&bob, ringing).await.unwrap();
        assert!(
            awake.elapsed() <= Duration::from_secs(4),
            "awake {wakes_after:?} into the ring, it rang {:?} later",
            awake.elapsed()
        );
        assert_eq!(ring.call_id, started.call_id);
        view_until(&alice, |view| view.is_some_and(|view| view.peer_ringing)).await;

        // The ring stays the one ring: nothing dials the device again.
        let dials = network.dials(device_id(21));
        assert_eq!(dials.most_at_once, 1, "{dials:?}");
        tokio::time::sleep(Duration::from_secs(8)).await;
        assert_eq!(network.dials(device_id(21)).started, dials.started);
        assert!(bob.records.borrow().is_empty(), "no second ring was busy");
        assert!(ringing(bob.app.dm_calls().current()));
        alice.app.dm_calls().hang_up();
        records_until(&alice, 1).await;
    }
}

/// A handshake through a slow relay takes longer than the wait for a dial's
/// answer and than several redials: the device is not dialed again beside it.
#[tokio::test(start_paused = true)]
async fn a_slow_handshake_is_left_to_finish() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob = device(&network, 2, 21);
    let handshake = network.hold_dials(device_id(21));

    let (_alice_media, alice_io) = live_audio_media_channel();
    alice.app.dm_calls().start(account(2), alice_io).unwrap();
    view_until(&bob, ringing).await;
    tokio::time::sleep(Duration::from_secs(9)).await;
    handshake.notify_one();
    view_until(&alice, |view| view.is_some_and(|view| view.peer_ringing)).await;
    assert_eq!(network.dials(device_id(21)).started, 1);
    assert!(bob.records.borrow().is_empty(), "no second ring was busy");
    alice.app.dm_calls().hang_up();
    records_until(&alice, 1).await;
}

/// `bob`'s account network as a push wake finds it, without a mailbox.
async fn wake_network(
    bob: &Device,
    account_id: AccountId,
) -> crate::push_registration::PushNetwork {
    crate::push_registration::PushNetwork {
        app: Arc::clone(&bob.app),
        endpoint: EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[92; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap(),
        device: Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap()),
        account_id,
        poll: None,
    }
}

/// The push comes before the ring: the caller dials the phone only once its
/// push woke it.
#[tokio::test(start_paused = true)]
async fn a_call_wake_returns_the_ring_that_comes_seconds_later() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob = device(&network, 2, 21);
    let wake = wake_network(&bob, account(2)).await;
    let woken = Instant::now();
    let ring = async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        alice
            .app
            .dm_calls()
            .start(account(2), live_audio_media_channel().1)
            .unwrap()
    };
    let (outcome, started) = tokio::join!(
        wake.handle_push_wake(hub_core::push::PushWakeClass::CALL, Duration::from_secs(25)),
        ring
    );
    let call = outcome.incoming_call.expect("the wake waits for the ring");
    assert_eq!(call.call_id, started.call_id);
    assert!(!outcome.timed_out);
    let waited = woken.elapsed();
    assert!(
        (Duration::from_secs(5)..Duration::from_secs(6)).contains(&waited),
        "it returns with the ring, not at its bound: {waited:?}"
    );

    // A second push finds the ring here and returns at once.
    let again = Instant::now();
    let outcome = wake
        .handle_push_wake(hub_core::push::PushWakeClass::CALL, Duration::from_secs(25))
        .await;
    assert_eq!(outcome.incoming_call.unwrap().call_id, started.call_id);
    assert!(again.elapsed() < Duration::from_millis(100));

    // The ring is another account's to a wake of this one.
    let other = wake_network(&bob, account(9)).await;
    let outcome = other
        .handle_push_wake(hub_core::push::PushWakeClass::CALL, Duration::from_secs(1))
        .await;
    assert!(outcome.incoming_call.is_none());
}

/// A caller this phone holds off never rings it, and its push rings it no
/// longer than it takes to turn the ring away.
#[tokio::test(start_paused = true)]
async fn a_call_wake_ends_with_the_ring_it_turns_away() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let alice_laptop = device(&network, 1, 12);
    let bob = device(&network, 2, 21);
    let wake = wake_network(&bob, account(2)).await;
    let first = alice
        .app
        .dm_calls()
        .start(account(2), live_audio_media_channel().1)
        .unwrap();
    view_until(&bob, ringing).await;
    bob.app.dm_calls().decline(first.call_id).unwrap();
    view_until(&bob, idle).await;

    let woken = Instant::now();
    let (outcome, ()) = tokio::join!(
        wake.handle_push_wake(hub_core::push::PushWakeClass::CALL, Duration::from_secs(25)),
        async {
            tokio::time::sleep(Duration::from_secs(2)).await;
            alice_laptop
                .app
                .dm_calls()
                .start(account(2), live_audio_media_channel().1)
                .unwrap();
        }
    );
    assert!(outcome.incoming_call.is_none());
    assert!(!outcome.timed_out);
    assert!(
        woken.elapsed() < Duration::from_secs(3),
        "{:?}",
        woken.elapsed()
    );
    assert_eq!(bob.records.borrow().len(), 1, "it left no call behind");
}

/// A caller that hung up before the phone was awake leaves it waiting only
/// this long, and a shorter native budget less.
#[tokio::test(start_paused = true)]
async fn a_call_wake_without_a_ring_ends_within_its_bound() {
    let network = Arc::new(MemoryNetwork::default());
    let bob = device(&network, 2, 21);
    let wake = wake_network(&bob, account(2)).await;
    for (budget, bound) in [(25, 10), (3, 3)] {
        let woken = Instant::now();
        let outcome = wake
            .handle_push_wake(
                hub_core::push::PushWakeClass::CALL,
                Duration::from_secs(budget),
            )
            .await;
        let waited = woken.elapsed();
        assert!(outcome.incoming_call.is_none());
        assert!(!outcome.timed_out, "the fetch itself ended in time");
        assert!(
            waited >= Duration::from_secs(bound)
                && waited < Duration::from_secs(bound) + Duration::from_millis(100),
            "{waited:?}"
        );
    }
}

/// D7: a callee device whose build lacks the call protocol refuses the dial
/// in the handshake. With no device rung, the call is unavailable and says
/// the callee needs to update, an offline device beside it or not.
#[tokio::test(start_paused = true)]
async fn a_callee_without_the_call_protocol_is_unavailable_and_needs_to_update() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob = device(&network, 2, 21);
    let _bob_phone = device(&network, 2, 22);
    network.lack_call_protocol(device_id(21));
    network.go_offline(device_id(22));

    let (alice_media, alice_io) = live_audio_media_channel();
    alice.app.dm_calls().start(account(2), alice_io).unwrap();
    let record = records_until(&alice, 1).await[0];
    assert_eq!(record.outcome, DmCallOutcome::Unavailable);
    assert_eq!(record.end_reason, Some(DmCallEndReason::PeerNeedsUpdate));
    view_until(&alice, idle).await;
    assert!(alice_media.is_stopped());
    assert!(bob.app.dm_calls().current().is_none());

    // An offline callee alone stays plainly unavailable, once the ring ends.
    let carol = device(&network, 3, 31);
    network.go_offline(device_id(31));
    let (_media, io) = live_audio_media_channel();
    alice.app.dm_calls().start(account(3), io).unwrap();
    tokio::time::sleep(Duration::from_millis(1)).await;
    tokio::time::advance(DM_CALL_RING_TIMEOUT).await;
    let record = records_until(&alice, 2).await[1];
    assert_eq!(record.outcome, DmCallOutcome::Unavailable);
    assert_eq!(record.end_reason, None);
    drop(carol);
}

#[tokio::test]
async fn a_callee_in_a_call_answers_a_new_ring_busy_and_stays_in_its_call() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob = device(&network, 2, 21);
    let carol = device(&network, 3, 31);

    let (_carol_media, carol_io) = live_audio_media_channel();
    let carols = carol.app.dm_calls().start(account(2), carol_io).unwrap();
    view_until(&bob, ringing).await;
    let (_bob_media, bob_io) = live_audio_media_channel();
    bob.app.dm_calls().accept(carols.call_id, bob_io).unwrap();
    view_until(&bob, in_call).await;
    view_until(&carol, in_call).await;

    let (_alice_media, alice_io) = live_audio_media_channel();
    alice.app.dm_calls().start(account(2), alice_io).unwrap();
    assert_eq!(
        records_until(&alice, 1).await[0].outcome,
        DmCallOutcome::Busy
    );
    let busy = records_until(&bob, 1).await;
    assert_eq!(busy[0].outcome, DmCallOutcome::Busy);
    assert_eq!(busy[0].direction, DmCallDirection::Incoming);
    assert_eq!(busy[0].peer_account_id, account(1));
    let still = bob.app.dm_calls().current().unwrap();
    assert_eq!(still.call_id, carols.call_id);
    assert_eq!(still.phase, DmCallPhase::InCall);

    carol.app.dm_calls().hang_up();
    view_until(&bob, idle).await;
}

#[tokio::test]
async fn the_one_call_slot_holds_a_space_voice_channel_or_a_dm_call() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob = device(&network, 2, 21);
    assert_eq!(alice.app.dm_calls().join_space_voice(|| 7), Ok(7));

    let (_alice_media, alice_io) = live_audio_media_channel();
    let started = alice.app.dm_calls().start(account(2), alice_io).unwrap();
    view_until(&bob, ringing).await;
    assert_eq!(
        alice.app.dm_calls().join_space_voice(|| 7),
        Err(DmCallError::AlreadyInCall),
        "an outgoing call holds the slot from its start"
    );
    assert_eq!(
        alice
            .app
            .dm_calls()
            .start(account(2), live_audio_media_channel().1),
        Err(DmCallError::AlreadyInCall)
    );
    assert_eq!(
        bob.app.dm_calls().join_space_voice(|| 8),
        Ok(8),
        "a ring does not hold the slot"
    );
    assert_eq!(
        bob.app
            .dm_calls()
            .start(account(1), live_audio_media_channel().1),
        Err(DmCallError::AlreadyInCall),
        "a device takes one DM call at a time"
    );

    let (_bob_media, bob_io) = live_audio_media_channel();
    bob.app.dm_calls().accept(started.call_id, bob_io).unwrap();
    assert_eq!(
        bob.app.dm_calls().join_space_voice(|| 9),
        Err(DmCallError::AlreadyInCall),
        "an incoming call holds the slot from its accept"
    );

    alice.app.dm_calls().hang_up();
    view_until(&alice, idle).await;
    view_until(&bob, idle).await;
    assert_eq!(alice.app.dm_calls().join_space_voice(|| 10), Ok(10));
    assert_eq!(bob.app.dm_calls().join_space_voice(|| 11), Ok(11));
}

#[tokio::test(flavor = "current_thread")]
async fn crossed_calls_keep_lower_account_and_loser_finishing_cannot_clear_winning_call() {
    let network = Arc::new(MemoryNetwork::default());
    let lower = device(&network, 1, 91);
    let higher = device(&network, 2, 11);
    let (_lower_media, lower_io) = live_audio_media_channel();
    let (_higher_media, higher_io) = live_audio_media_channel();
    // Both outgoing slots are occupied before either dial task can run.
    let winner = lower.app.dm_calls().start(account(2), lower_io).unwrap();
    let loser = higher.app.dm_calls().start(account(1), higher_io).unwrap();
    assert_ne!(winner.call_id, loser.call_id);
    let incoming = view_until(&higher, |view| {
        view.is_some_and(|view| {
            view.call_id == winner.call_id && view.direction == DmCallDirection::Incoming
        })
    })
    .await
    .unwrap();
    assert_eq!(incoming.peer_account_id, account(1));
    let loser_records = records_until(&higher, 1).await;
    assert_eq!(loser_records[0].call_id, loser.call_id);
    assert!(matches!(
        loser_records[0].outcome,
        DmCallOutcome::Cancelled | DmCallOutcome::Busy
    ));
    assert_eq!(
        higher.app.dm_calls().current().unwrap().call_id,
        winner.call_id
    );
    let (_accepted_media, accepted_io) = live_audio_media_channel();
    higher
        .app
        .dm_calls()
        .accept(winner.call_id, accepted_io)
        .unwrap();
    assert_eq!(
        view_until(&lower, in_call).await.unwrap().call_id,
        winner.call_id
    );
    assert_eq!(
        view_until(&higher, in_call).await.unwrap().call_id,
        winner.call_id
    );
    lower.app.dm_calls().hang_up();
    view_until(&lower, idle).await;
    view_until(&higher, idle).await;
    let final_records = records_until(&higher, 2).await;
    assert_eq!(
        final_records
            .iter()
            .filter(|record| record.call_id == loser.call_id)
            .count(),
        1
    );
    assert_eq!(
        final_records
            .iter()
            .filter(|record| record.call_id == winner.call_id)
            .count(),
        1
    );
}

/// Test round 1, wave 3: a Space voice channel no longer makes a device busy.
/// The ring reaches it and rings, accepting is refused while the channel is
/// held (the UI leaves the channel first), and once it is left the accept goes
/// through. A device in a DM call still answers busy
/// (`a_callee_in_a_call_answers_a_new_ring_busy_and_stays_in_its_call`).
#[tokio::test]
async fn a_ring_reaches_a_device_in_a_space_voice_channel_and_is_accepted_after_leaving_it() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob = device_in_voice_channel(&network, 2, 21);

    let (_alice_media, alice_io) = live_audio_media_channel();
    let started = alice.app.dm_calls().start(account(2), alice_io).unwrap();

    let ring = view_until(&bob, ringing).await.unwrap();
    assert_eq!(ring.call_id, started.call_id);
    assert_eq!(ring.direction, DmCallDirection::Incoming);
    view_until(&alice, |view| view.is_some_and(|view| view.peer_ringing)).await;
    assert!(
        bob.records.borrow().is_empty(),
        "a voice channel does not answer the ring busy"
    );

    assert_eq!(
        bob.app
            .dm_calls()
            .accept(started.call_id, live_audio_media_channel().1),
        Err(DmCallError::AlreadyInCall),
        "the channel holds the slot until it is left"
    );
    assert!(
        ringing(bob.app.dm_calls().current()),
        "the refused accept leaves the ring ringing"
    );
    assert!(ringing(alice.app.dm_calls().current()));

    bob.app.scoped_rooms().leave_voice().unwrap();
    let (_bob_media, bob_io) = live_audio_media_channel();
    let accepted = bob.app.dm_calls().accept(started.call_id, bob_io).unwrap();
    assert_eq!(accepted.phase, DmCallPhase::Connecting);
    view_until(&alice, in_call).await;
    view_until(&bob, in_call).await;

    alice.app.dm_calls().hang_up();
    view_until(&alice, idle).await;
    view_until(&bob, idle).await;
}

#[tokio::test]
async fn detaching_the_network_ends_a_ringing_call_and_refuses_new_ones() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob = device(&network, 2, 21);

    let (alice_media, alice_io) = live_audio_media_channel();
    alice.app.dm_calls().start(account(2), alice_io).unwrap();
    view_until(&bob, ringing).await;
    alice.app.dm_calls.detach(alice.attachment);

    assert_eq!(
        records_until(&alice, 1).await[0].outcome,
        DmCallOutcome::Cancelled
    );
    assert_eq!(
        records_until(&bob, 1).await[0].outcome,
        DmCallOutcome::Missed
    );
    view_until(&alice, idle).await;
    view_until(&bob, idle).await;
    assert!(alice_media.is_stopped());
    assert_eq!(
        alice
            .app
            .dm_calls()
            .start(account(2), live_audio_media_channel().1),
        Err(DmCallError::NetworkUnavailable),
        "no network, no call"
    );
}

#[tokio::test]
async fn detaching_the_network_ends_a_call_in_progress_on_both_sides() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob = device(&network, 2, 21);

    let (alice_media, alice_io) = live_audio_media_channel();
    let started = alice.app.dm_calls().start(account(2), alice_io).unwrap();
    view_until(&bob, ringing).await;
    let (bob_media, bob_io) = live_audio_media_channel();
    bob.app.dm_calls().accept(started.call_id, bob_io).unwrap();
    view_until(&alice, in_call).await;
    view_until(&bob, in_call).await;

    bob.app.dm_calls.detach(bob.attachment);
    assert_eq!(
        records_until(&bob, 1).await[0].outcome,
        DmCallOutcome::Completed
    );
    assert_eq!(
        records_until(&alice, 1).await[0].outcome,
        DmCallOutcome::Completed
    );
    view_until(&alice, idle).await;
    view_until(&bob, idle).await;
    assert!(alice_media.is_stopped());
    assert!(bob_media.is_stopped());
}

/// The account network restarts on the loopback port it held: once its
/// `DmCallNetwork` is dropped, this device's DM calls keep no clone of the
/// endpoint, whose socket closes with its last clone.
#[tokio::test]
async fn a_detached_dm_call_network_frees_its_endpoint_port_for_the_next_bind() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let secret = iroh::SecretKey::from_bytes(&[91; 32]);
    let endpoint = EndpointConfig::new(secret.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let port = NonZeroU16::new(endpoint.bound_sockets()[0].port()).unwrap();
    let device = Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap());
    let network = app.dm_calls().attach_network(
        endpoint.clone(),
        account(1),
        device,
        Arc::new(|_: IrohEndpointId| -> Option<IrohEndpointAddr> { None }),
    );

    drop(network);
    endpoint.close().await;
    drop(endpoint);
    // As the account network's own rebind does, a few short tries cover the
    // socket's release racing the close.
    let mut rebound = None;
    for _ in 0..5 {
        let bind = EndpointConfig::new(secret.clone(), EndpointMode::LocalOnly)
            .local_port(port)
            .bind()
            .await;
        match bind {
            Ok(endpoint) => {
                rebound = Some(endpoint);
                break;
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    }
    let rebound = rebound.expect("the port is free again");
    assert_eq!(rebound.bound_sockets()[0].port(), port.get());
    assert_eq!(
        app.dm_calls()
            .start(account(2), live_audio_media_channel().1),
        Err(DmCallError::NetworkUnavailable),
        "the detached network is gone"
    );
    rebound.close().await;
}

/// US-04: a declined caller is refused before anything rings for 60 s, then
/// 120 s after a second decline; the declined device itself does not even
/// dial, and its other device (which keeps no book of its own) hears
/// "declined, try later".
#[tokio::test(start_paused = true)]
async fn a_declined_call_re_ringing_is_refused_and_the_cooldown_doubles() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let alice_laptop = device(&network, 1, 12);
    let bob = device(&network, 2, 21);

    let first = alice
        .app
        .dm_calls()
        .start(account(2), live_audio_media_channel().1)
        .unwrap();
    view_until(&bob, ringing).await;
    bob.app.dm_calls().decline(first.call_id).unwrap();
    assert_eq!(
        records_until(&alice, 1).await[0].outcome,
        DmCallOutcome::Declined
    );
    view_until(&bob, idle).await;
    assert_eq!(
        alice
            .app
            .dm_calls()
            .start(account(2), live_audio_media_channel().1),
        Err(DmCallError::DeclinedTryLater),
        "the declined caller does not dial"
    );

    assert_eq!(
        call_refused(&alice_laptop, &bob, 1).await,
        DmCallOutcome::DeclinedTryLater
    );
    assert_eq!(
        bob.records.borrow().len(),
        1,
        "a refused ring leaves no record"
    );

    tokio::time::advance(Duration::from_secs(61)).await;
    let second = alice_laptop
        .app
        .dm_calls()
        .start(account(2), live_audio_media_channel().1)
        .unwrap();
    view_until(&bob, ringing).await;
    bob.app.dm_calls().decline(second.call_id).unwrap();
    assert_eq!(
        records_until(&alice_laptop, 2).await[1].outcome,
        DmCallOutcome::Declined
    );
    view_until(&bob, idle).await;

    tokio::time::advance(Duration::from_secs(61)).await;
    assert_eq!(
        call_refused(&alice_laptop, &bob, 3).await,
        DmCallOutcome::DeclinedTryLater,
        "the second decline holds off for 120 s"
    );
    tokio::time::advance(Duration::from_secs(61)).await;
    alice_laptop
        .app
        .dm_calls()
        .start(account(2), live_audio_media_channel().1)
        .unwrap();
    view_until(&bob, ringing).await;
    alice_laptop.app.dm_calls().hang_up();
    view_until(&bob, idle).await;
}

/// Account 1 calls account 2 from `caller` and cancels once account 2 rings.
async fn ring_and_cancel(caller: &Device, callee: &Device) {
    caller
        .app
        .dm_calls()
        .start(account(2), live_audio_media_channel().1)
        .unwrap();
    view_until(callee, ringing).await;
    caller.app.dm_calls().hang_up();
    view_until(caller, idle).await;
    view_until(callee, idle).await;
}

/// US-04: calling by mistake and hanging up holds no one off: neither the
/// caller's own book nor the callee's, so the call goes out again at once.
#[tokio::test]
async fn a_cancelled_call_re_rings_at_once() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob = device(&network, 2, 21);
    ring_and_cancel(&alice, &bob).await;
    alice
        .app
        .dm_calls()
        .start(account(2), live_audio_media_channel().1)
        .expect("the caller's own cancel never cools it down");
    view_until(&bob, ringing).await;
    alice.app.dm_calls().hang_up();
    view_until(&bob, idle).await;
}

/// US-04: ring-and-cancel spam: the third caller-cancelled ring in a row
/// within 5 min starts the missed-ring cooldown on the callee; the caller's
/// own book stays clear, so it dials and hears "declined, try later".
#[tokio::test(start_paused = true)]
async fn the_third_cancel_within_5_minutes_starts_the_cooldown() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob = device(&network, 2, 21);
    ring_and_cancel(&alice, &bob).await;
    tokio::time::advance(Duration::from_secs(60)).await;
    ring_and_cancel(&alice, &bob).await;
    tokio::time::advance(Duration::from_secs(60)).await;
    ring_and_cancel(&alice, &bob).await;
    assert_eq!(
        call_refused(&alice, &bob, 4).await,
        DmCallOutcome::DeclinedTryLater
    );
    // Bob holds Alice off for 30 s; Alice, told to try later, waits 60 s.
    tokio::time::advance(Duration::from_secs(61)).await;
    alice
        .app
        .dm_calls()
        .start(account(2), live_audio_media_channel().1)
        .unwrap();
    view_until(&bob, ringing).await;
    alice.app.dm_calls().hang_up();
    view_until(&bob, idle).await;
}

/// US-04: a ring left unanswered until the ring timeout starts the missed
/// cooldown on both sides: the caller does not dial again, and its other
/// device is refused before anything rings.
#[tokio::test(start_paused = true)]
async fn an_unanswered_ring_at_the_timeout_starts_the_cooldown() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let alice_laptop = device(&network, 1, 12);
    let bob = device(&network, 2, 21);
    alice
        .app
        .dm_calls()
        .start(account(2), live_audio_media_channel().1)
        .unwrap();
    view_until(&bob, ringing).await;
    tokio::time::advance(DM_CALL_RING_TIMEOUT).await;
    assert_eq!(
        records_until(&alice, 1).await[0].outcome,
        DmCallOutcome::NoAnswer
    );
    assert_eq!(
        records_until(&bob, 1).await[0].outcome,
        DmCallOutcome::Missed
    );
    view_until(&bob, idle).await;
    assert_eq!(
        alice
            .app
            .dm_calls()
            .start(account(2), live_audio_media_channel().1),
        Err(DmCallError::DeclinedTryLater)
    );
    assert_eq!(
        call_refused(&alice_laptop, &bob, 1).await,
        DmCallOutcome::DeclinedTryLater
    );
}

/// Calls account 2 from `caller` and returns how its `records`th call ended,
/// asserting that nothing rang on `callee`.
async fn call_refused(caller: &Device, callee: &Device, records: usize) -> DmCallOutcome {
    caller
        .app
        .dm_calls()
        .start(account(2), live_audio_media_channel().1)
        .unwrap();
    let outcome = records_until(caller, records).await[records - 1].outcome;
    assert!(callee.app.dm_calls().current().is_none(), "nothing rang");
    outcome
}

/// F4: a decline on one device of the callee holds the caller off on its
/// other devices too, by the declining device's signed ring holds: the
/// caller's own word (it only says "answered elsewhere") is never taken.
#[tokio::test]
async fn a_decline_on_one_device_holds_a_ring_off_on_its_sibling() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let alice_laptop = device(&network, 1, 12);
    let bob_desk = device(&network, 2, 21);
    let bob_phone = device(&network, 2, 22);

    let started = alice
        .app
        .dm_calls()
        .start(account(2), live_audio_media_channel().1)
        .unwrap();
    view_until(&bob_desk, ringing).await;
    view_until(&bob_phone, ringing).await;
    bob_desk.app.dm_calls().decline(started.call_id).unwrap();
    assert_eq!(
        records_until(&bob_phone, 1).await[0].outcome,
        DmCallOutcome::AnsweredElsewhere
    );
    view_until(&bob_desk, idle).await;
    view_until(&bob_phone, idle).await;

    // Alice's laptop keeps no book of its own: only Bob's devices refuse it.
    assert_eq!(
        call_refused(&alice_laptop, &bob_phone, 1).await,
        DmCallOutcome::DeclinedTryLater
    );
    assert!(bob_desk.app.dm_calls().current().is_none());
    assert_eq!(records_until(&bob_phone, 1).await.len(), 1, "no record");
}

/// F4: a sibling's hold that has ended holds nothing.
#[tokio::test]
async fn an_expired_sibling_hold_does_not_hold() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob = device(&network, 2, 21);
    let now_ms = wall_ms();
    let ended = hub_core::ring_holds::RingHolds::active(
        [RingHold {
            caller: account(1),
            until_ms: now_ms.saturating_sub(1),
        }],
        0,
    );
    network.publish_ring_holds(account(2), device_id(22), ended);
    alice
        .app
        .dm_calls()
        .start(account(2), live_audio_media_channel().1)
        .unwrap();
    view_until(&bob, ringing).await;
    alice.app.dm_calls().hang_up();
    view_until(&bob, idle).await;

    // The same record with an end still ahead holds.
    let held = hub_core::ring_holds::RingHolds::active(
        [RingHold {
            caller: account(1),
            until_ms: wall_ms() + 60_000,
        }],
        0,
    );
    network.publish_ring_holds(account(2), device_id(22), held);
    assert_eq!(
        call_refused(&alice, &bob, 2).await,
        DmCallOutcome::DeclinedTryLater
    );
}

/// Bob in a call with Carol: Alice's first ring is answered busy. The call
/// runs while the returned media is held.
async fn bob_busy_with_carol(
    alice: &Device,
    bob: &Device,
    carol: &Device,
) -> (DmCallId, impl Sized) {
    let (carol_media, carol_io) = live_audio_media_channel();
    let carols = carol.app.dm_calls().start(account(2), carol_io).unwrap();
    view_until(bob, ringing).await;
    let (bob_media, bob_io) = live_audio_media_channel();
    bob.app.dm_calls().accept(carols.call_id, bob_io).unwrap();
    view_until(bob, in_call).await;
    view_until(carol, in_call).await;
    alice
        .app
        .dm_calls()
        .start(account(2), live_audio_media_channel().1)
        .unwrap();
    assert_eq!(
        records_until(alice, 1).await[0].outcome,
        DmCallOutcome::Busy
    );
    assert_eq!(records_until(bob, 1).await[0].outcome, DmCallOutcome::Busy);
    (carols.call_id, (carol_media, bob_media))
}

/// L4: ringing again and again through the callee's call: after the first
/// busy answer, the next ring is refused before it rings, with no record.
#[tokio::test]
async fn a_second_busy_ring_within_the_window_is_refused_before_ringing() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob = device(&network, 2, 21);
    let carol = device(&network, 3, 31);
    let (carols, _media) = bob_busy_with_carol(&alice, &bob, &carol).await;

    assert_eq!(
        call_refused_while_in_call(&alice, &bob, 2, carols).await,
        DmCallOutcome::DeclinedTryLater
    );
    assert_eq!(
        bob.records.borrow().len(),
        1,
        "a refused ring leaves no record"
    );
    carol.app.dm_calls().hang_up();
    view_until(&bob, idle).await;
}

/// L4: what the busy answers held ends with the call: a ring after it rings.
#[tokio::test]
async fn a_busy_ring_after_the_call_ends_rings_normally() {
    let network = Arc::new(MemoryNetwork::default());
    let alice = device(&network, 1, 11);
    let bob = device(&network, 2, 21);
    let carol = device(&network, 3, 31);
    let (_carols, _media) = bob_busy_with_carol(&alice, &bob, &carol).await;
    carol.app.dm_calls().hang_up();
    view_until(&bob, idle).await;

    alice
        .app
        .dm_calls()
        .start(account(2), live_audio_media_channel().1)
        .expect("a busy answer never holds the caller's own book");
    view_until(&bob, ringing).await;
    alice.app.dm_calls().hang_up();
    view_until(&bob, idle).await;
}

/// Calls account 2 from `caller` while `callee` is in call `ongoing`: how
/// the `records`th call ended, with `callee` still in `ongoing`.
async fn call_refused_while_in_call(
    caller: &Device,
    callee: &Device,
    records: usize,
    ongoing: DmCallId,
) -> DmCallOutcome {
    caller
        .app
        .dm_calls()
        .start(account(2), live_audio_media_channel().1)
        .unwrap();
    let outcome = records_until(caller, records).await[records - 1].outcome;
    let still = callee.app.dm_calls().current().unwrap();
    assert_eq!(still.call_id, ongoing);
    assert_eq!(still.phase, DmCallPhase::InCall);
    outcome
}
