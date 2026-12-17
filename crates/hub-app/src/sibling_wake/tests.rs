use super::*;
use hub_core::{bounded::BoundedVec, wire::WireVersion};

fn message(n: u8) -> Message {
    (
        RoomId::from_bytes([1; 32]),
        RoomChannelId::from_bytes([2; 32]),
        RoomOperationId::from_bytes([n; 32]),
    )
}
fn device(n: u8) -> Device {
    (DeviceId::from_bytes([n; 32]), 1)
}
fn state() -> SiblingWakeState {
    SiblingWakeState {
        version: WireVersion::new(),
        enabled: true,
        channels: BoundedVec::new(vec![]).unwrap(),
        muted_spaces: BoundedVec::new(vec![]).unwrap(),
        ext: Default::default(),
    }
}

#[tokio::test(start_paused = true)]
async fn ten_seconds_and_twenty_messages_form_one_drained_burst() {
    let mut pending = Pending::default();
    let start = Instant::now();
    for n in 3..23 {
        pending.insert(device(9), message(n), n as u64, (start, 0));
    }
    pending.insert(device(9), message(3), 3, (start, 0));
    assert_eq!(pending.0.len(), 20);
    assert_eq!(pending.deadline(), Some(start + SIBLING_WAKE_DELAY));
    tokio::time::advance(Duration::from_secs(9)).await;
    assert!(pending.due(Instant::now()).is_empty());
    tokio::time::advance(Duration::from_secs(1)).await;
    let wakes = pending.due(Instant::now());
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[&device(9)].len(), 20);
    assert!(
        pending
            .due(Instant::now() + Duration::from_secs(20))
            .is_empty()
    );
    assert_eq!(pending.deadline(), None);
}

#[tokio::test(start_paused = true)]
async fn only_due_candidates_decide_and_a_sent_wake_covers_earlier_arrivals() {
    let mut pending = Pending::default();
    let start = Instant::now();
    pending.insert(device(9), message(1), 1, (start, 0));
    tokio::time::advance(Duration::from_millis(9_500)).await;
    pending.insert(device(9), message(2), 2, (Instant::now(), 0));
    tokio::time::advance(Duration::from_millis(500)).await;
    // t=10: only M1 is due. It was read at t=2, so the runtime drops it and nothing wakes;
    // M2 must not be decided, or drained, with it.
    let due = pending.due(Instant::now());
    let decided: Vec<_> = due[&device(9)].iter().map(|c| c.message).collect();
    assert_eq!(decided, vec![message(1)]);
    assert_eq!(
        pending.deadline(),
        Some(start + Duration::from_millis(19_500))
    );
    tokio::time::advance(Duration::from_millis(9_000)).await;
    assert!(pending.due(Instant::now()).is_empty());
    tokio::time::advance(Duration::from_millis(500)).await;
    let due = pending.due(Instant::now());
    let decided: Vec<_> = due[&device(9)].iter().map(|c| c.message).collect();
    assert_eq!(
        decided,
        vec![message(2)],
        "M2 decides at t=19.5 on its own read state"
    );
    assert_eq!(pending.deadline(), None);

    // A postponed candidate keeps its arrival; a sent wake covers only earlier arrivals.
    let candidate = due[&device(9)][0];
    pending.postpone(
        device(9),
        candidate,
        Instant::now() + Duration::from_secs(1),
    );
    pending.insert(device(8), message(3), 3, (start, 0));
    let sent = Instant::now();
    tokio::time::advance(Duration::from_secs(1)).await;
    pending.insert(device(9), message(4), 4, (Instant::now(), 0));
    pending.woke(device(9), sent);
    assert_eq!(
        pending.0.keys().copied().collect::<Vec<_>>(),
        vec![(device(8), message(3)), (device(9), message(4))]
    );
}

#[tokio::test(start_paused = true)]
async fn a_session_timeout_keeps_the_batch_and_a_contact_after_arrival_ends_it() {
    let arrived_ms = 1_000_000;
    let now_ms = arrived_ms + 10_000;
    let mut pending = Pending::default();
    let start = Instant::now();
    pending.insert(device(9), message(1), 1, (start, arrived_ms));
    tokio::time::advance(SIBLING_WAKE_DELAY).await;
    // The bounded session query did not answer: decide again soon, never "all live".
    let verdict = liveness(None, None, arrived_ms, now_ms);
    assert_eq!(verdict, Liveness::Retry(SESSION_RETRY));
    let Liveness::Retry(after) = verdict else {
        unreachable!()
    };
    for candidate in pending.due(Instant::now()).remove(&device(9)).unwrap() {
        pending.postpone(device(9), candidate, Instant::now() + after);
    }
    assert_eq!(pending.0.len(), 1, "the admitted batch stays pending");
    assert_eq!(pending.deadline(), Some(Instant::now() + SESSION_RETRY));
    assert_eq!(
        liveness(Some(false), None, arrived_ms, now_ms),
        Liveness::Asleep
    );
    assert_eq!(
        liveness(Some(true), None, arrived_ms, now_ms),
        Liveness::Live
    );
    // Another sibling's wake already reached it: in touch after the message arrived.
    for session in [None, Some(false)] {
        assert_eq!(
            liveness(session, Some(arrived_ms + 1), arrived_ms, now_ms + 60_000),
            Liveness::Live
        );
    }
}

#[test]
fn presence_is_not_liveness_and_an_old_contact_holds_a_wake_back_for_at_most_thirty_seconds() {
    let arrived_ms = 2_000_000;
    let due_ms = arrived_ms + SIBLING_WAKE_DELAY.as_millis() as u64;
    // A suspended phone: its Space presence may still read online for up to 25 min, but it
    // has had no session and no contact for 30 s: it is woken once the deadline passes.
    assert_eq!(
        liveness(Some(false), Some(due_ms - 30_000), arrived_ms, due_ms),
        Liveness::Asleep
    );
    assert_eq!(
        liveness(Some(false), None, arrived_ms, due_ms),
        Liveness::Asleep
    );
    // A woken phone reconnected 5 s before the next message, then slept again: its contact
    // holds the next wake back only until that contact is 30 s old.
    let contact = arrived_ms - 5_000;
    assert_eq!(
        liveness(Some(false), Some(contact), arrived_ms, due_ms),
        Liveness::Retry(Duration::from_secs(15))
    );
    assert_eq!(
        liveness(Some(false), Some(contact), arrived_ms, contact + 30_000),
        Liveness::Asleep
    );
}

#[test]
fn matching_and_any_device_read_suppression() {
    let mut interests = state();
    let msg = message(3);
    assert!(matches(&interests, msg, true)); // Mention and reply use the same authenticated fact.
    assert!(!matches(&interests, msg, false));
    assert!(
        could_match(&interests, msg),
        "only a decrypt can tell a mention"
    );
    interests.channels = BoundedVec::new(vec![WakeChannel {
        room: msg.0,
        channel: msg.1,
        all: true,
    }])
    .unwrap();
    assert!(matches(&interests, msg, false));
    interests.channels = BoundedVec::new(vec![WakeChannel {
        room: msg.0,
        channel: msg.1,
        all: false,
    }])
    .unwrap();
    assert!(!matches(&interests, msg, true));
    assert!(
        !could_match(&interests, msg),
        "an off channel is never decrypted"
    );
    interests.channels = BoundedVec::new(vec![]).unwrap();
    interests.muted_spaces = BoundedVec::new(vec![msg.0]).unwrap();
    assert!(!matches(&interests, msg, true));
    assert!(
        !could_match(&interests, msg),
        "a muted Space is never decrypted"
    );
    let candidate = Candidate {
        message: msg,
        created_at_ms: 12,
        arrived: Instant::now(),
        arrived_ms: 0,
        due: Instant::now(),
    };
    let mut other_device = ReadPositions::new();
    assert!(!read(&other_device, &candidate));
    other_device.insert((msg.0, msg.1), (12, msg.2));
    assert!(read(&other_device, &candidate));
    assert!(!read(
        &other_device,
        &Candidate {
            created_at_ms: 13,
            ..candidate
        }
    ));
}

#[tokio::test(start_paused = true)]
async fn a_burst_of_read_moves_within_the_spacing_signs_one_chunk() {
    use std::sync::atomic::Ordering;
    let book = WakeState::default();
    let mut gate = ReadPublication::default();
    let start = Instant::now();
    let mut chunks = 0;
    for _ in 0..20 {
        book.read_changed();
        if book.reads_dirty.load(Ordering::Acquire) && gate.take(Instant::now()).is_ok() {
            book.reads_dirty.store(false, Ordering::Release);
            chunks += 1;
        }
        tokio::time::advance(Duration::from_millis(50)).await;
    }
    assert_eq!(chunks, 1);
    assert!(
        book.reads_dirty.load(Ordering::Acquire),
        "later moves merge into the next chunk"
    );
    assert_eq!(gate.take(Instant::now()), Err(start + READ_SPACING));
    tokio::time::advance(READ_SPACING).await;
    assert!(gate.take(Instant::now()).is_ok());
    assert!(
        !book.sibling_interests(),
        "a lone device never wakes its runtime for reads"
    );
}

#[tokio::test(start_paused = true)]
async fn a_message_wake_ends_once_its_catch_up_settles_and_never_after_its_deadline() {
    let book = std::sync::Arc::new(WakeState::default());
    let cap = Duration::from_secs(8);
    // Nothing landed and nothing was fetched: only the deadline ends the window.
    let start = Instant::now();
    book.settle_catchup(book.space_progress(), false, start + cap)
        .await;
    assert_eq!(Instant::now(), start + cap);
    // A fetch that brought items starts the quiet window at once.
    let start = Instant::now();
    book.settle_catchup(book.space_progress(), true, start + cap)
        .await;
    assert_eq!(Instant::now(), start + CATCHUP_SETTLE);
    // A catch-up message lands at 1 s; quiet follows it.
    let start = Instant::now();
    let since = book.space_progress();
    let writer = std::sync::Arc::clone(&book);
    let landed = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
        writer.space_progressed();
    });
    book.settle_catchup(since, false, start + cap).await;
    assert_eq!(
        Instant::now(),
        start + Duration::from_secs(1) + CATCHUP_SETTLE
    );
    landed.await.unwrap();
    // A catch-up that never goes quiet still ends at the deadline.
    let start = Instant::now();
    let since = book.space_progress();
    let writer = std::sync::Arc::clone(&book);
    let busy = tokio::spawn(async move {
        loop {
            tokio::time::sleep(CATCHUP_SETTLE / 2).await;
            writer.space_progressed();
        }
    });
    book.settle_catchup(since, false, start + cap).await;
    assert_eq!(Instant::now(), start + cap);
    busy.abort();
}

#[test]
fn channel_cap_and_account_mismatch_reject_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(dir.path())).unwrap();
    let account = app
        .create_account(crate::InitialVaultProtector::Password(
            &hub_crypto::VaultPassword::new("wake bounds"),
        ))
        .unwrap()
        .account()
        .identity()
        .account_id();
    let channels: Vec<_> = (0..512u32)
        .map(|n| {
            let mut id = [0; 32];
            id[..4].copy_from_slice(&n.to_be_bytes());
            WakeChannel {
                room: message(3).0,
                channel: RoomChannelId::from_bytes(id),
                all: true,
            }
        })
        .collect();
    app.set_sibling_wake_interests(account, true, channels.clone(), vec![])
        .unwrap();
    let before = app.sibling_wake.local(account).unwrap();
    assert_eq!(
        app.set_sibling_wake_interests(AccountId::from_bytes([99; 32]), false, vec![], vec![]),
        Err("wake_account_mismatch")
    );
    assert_eq!(app.sibling_wake.local(account).unwrap(), before);
    let mut excess = channels;
    excess.push(WakeChannel {
        room: message(4).0,
        channel: RoomChannelId::from_bytes([255; 32]),
        all: false,
    });
    assert_eq!(
        app.set_sibling_wake_interests(account, false, excess, vec![]),
        Err("wake_interest_capacity")
    );
    assert_eq!(app.sibling_wake.local(account).unwrap(), before);
}

#[test]
fn interest_overflow_keeps_mutes_and_suspends_only_when_a_mute_cannot_fit() {
    let dir = tempfile::tempdir().unwrap();
    let app = std::sync::Arc::new(HubApp::open(Some(dir.path())).unwrap());
    let account = app
        .create_account(crate::InitialVaultProtector::Password(
            &hub_crypto::VaultPassword::new("wake overflow"),
        ))
        .unwrap()
        .account()
        .identity()
        .account_id();
    let id = |n: u32, tail: u8| {
        let mut id = [tail; 32];
        id[..4].copy_from_slice(&n.to_be_bytes());
        id
    };
    let channels: Vec<_> = (0..600u32)
        .map(|n| WakeChannel {
            room: message(3).0,
            channel: RoomChannelId::from_bytes(id(n, 2)),
            all: n.is_multiple_of(2),
        })
        .collect();
    let muted: Vec<_> = (0..hub_core::sibling_wake::MAX_WAKE_MUTED_SPACES as u32 + 2)
        .map(|n| RoomId::from_bytes(id(n, 9)))
        .collect();
    app.set_sibling_wake_space_interests(account, true, vec![], channels.clone(), vec![])
        .unwrap();
    assert!(app.sibling_wake.local(account).unwrap().enabled);

    app.set_sibling_wake_space_interests(account, true, vec![], channels.clone(), muted.clone())
        .unwrap();
    let state = app.sibling_wake.local(account).unwrap();
    assert!(
        !state.enabled,
        "an omitted Space mute must not authorize mentions"
    );
    assert_eq!(
        state.channels.len(),
        hub_core::sibling_wake::MAX_WAKE_CHANNELS
    );
    assert_eq!(
        state.channels.as_slice().iter().filter(|c| !c.all).count(),
        300,
        "every channel mute is kept before any All channel"
    );
    assert_eq!(
        state.muted_spaces.len(),
        hub_core::sibling_wake::MAX_WAKE_MUTED_SPACES
    );
    let fitting = muted
        .into_iter()
        .take(hub_core::sibling_wake::MAX_WAKE_MUTED_SPACES)
        .collect();
    app.set_sibling_wake_space_interests(account, true, vec![], channels, fitting)
        .unwrap();
    assert!(app.sibling_wake.local(account).unwrap().enabled);
}

#[test]
fn account_switch_cannot_publish_another_accounts_private_interests_or_admissions() {
    let a = AccountId::from_bytes([1; 32]);
    let b = AccountId::from_bytes([2; 32]);
    let book = WakeState::default();
    *book.local.lock().unwrap() = Some((a, state()));
    let msg = message(5);
    assert_eq!(book.local(a).unwrap(), state());
    assert!(book.local(b).is_none());
    book.admitted(a, msg, 5);
    book.admitted(b, msg, 5);
    assert_eq!(
        book.admitted.lock().unwrap().len(),
        2,
        "admission ownership is explicit even for the same identifiers"
    );
}

#[test]
fn pending_and_input_queues_never_exceed_the_bound() {
    let state = WakeState::default();
    let mut pending = Pending::default();
    for n in 0..5000u32 {
        let mut id = [0; 32];
        id[..4].copy_from_slice(&n.to_be_bytes());
        let msg = (message(3).0, message(3).1, RoomOperationId::from_bytes(id));
        state.admitted(AccountId::from_bytes([1; 32]), msg, 1);
        pending.insert(device(4), msg, 1, (Instant::now(), 0));
    }
    assert_eq!(state.admitted.lock().unwrap().len(), MAX_PENDING);
    assert_eq!(pending.0.len(), MAX_PENDING);
}

#[test]
fn registration_changes_are_taken_once_and_a_burst_falls_back_to_a_rebuild() {
    let state = WakeState::default();
    let room = |n: u8| RoomId::from_bytes([n; 32]);
    let clear = |n: u8| SpaceWakeRegistrationChange::Clear {
        room: room(n),
        account: AccountId::from_bytes([n; 32]),
        device: DeviceId::from_bytes([n; 32]),
    };

    state.space_wake_registration_changed(clear(1));
    assert!(state.take_space_wake_registration_rooms().is_empty());
    let changes = state.take_space_wake_registration_changes();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].room(), room(1));
    assert!(state.take_space_wake_registration_changes().is_empty());

    // A burst past the bound drops the queued rows and names their rooms for
    // a rebuild; the change that overflowed stays queued.
    for index in 0..=MAX_SPACE_WAKE_REGISTRATION_CHANGES {
        state.space_wake_registration_changed(clear((index % 250) as u8));
    }
    assert_eq!(state.take_space_wake_registration_rooms().len(), 250);
    let changes = state.take_space_wake_registration_changes();
    assert_eq!(changes.len(), 1);
    assert_eq!(
        changes[0].room(),
        room((MAX_SPACE_WAKE_REGISTRATION_CHANGES % 250) as u8)
    );
}

#[test]
fn registration_003_review_all_lookup_failure_keeps_verified_channels_and_respects_new_mutes() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let account = app
        .create_account(crate::InitialVaultProtector::Password(
            &hub_crypto::VaultPassword::new("TEST pending sibling policy"),
        ))
        .unwrap()
        .account()
        .identity()
        .account_id();
    let room = message(3).0;
    let first = RoomChannelId::from_bytes([11; 32]);
    let second = RoomChannelId::from_bytes([12; 32]);
    let third = RoomChannelId::from_bytes([13; 32]);
    app.set_sibling_wake_space_interests_with(account, true, vec![room], vec![], vec![], |_| {
        Ok(vec![first, second])
    })
    .unwrap();
    let muted = vec![WakeChannel {
        room,
        channel: first,
        all: false,
    }];
    let expansion_pending = || {
        app.sibling_wake
            .local_space_policy
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .1
            .unresolved
            .contains(&room)
    };
    app.set_sibling_wake_space_interests_with(
        account,
        true,
        vec![room],
        muted.clone(),
        vec![],
        |_| Err(()),
    )
    .unwrap();
    assert!(expansion_pending());
    let signed = app.sibling_wake.local(account).unwrap();
    assert_eq!(
        signed.channels.as_slice(),
        &[
            WakeChannel {
                room,
                channel: first,
                all: false
            },
            WakeChannel {
                room,
                channel: second,
                all: true
            }
        ]
    );
    app.set_sibling_wake_space_interests_with(account, true, vec![room], muted, vec![], |_| {
        Ok(vec![first, second, third])
    })
    .unwrap();
    assert!(!expansion_pending());
    assert!(
        app.sibling_wake
            .local(account)
            .unwrap()
            .channels
            .as_slice()
            .iter()
            .any(|channel| channel.channel == third && channel.all)
    );
}
