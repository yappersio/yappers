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
        pending.insert(device(9), message(n), n as u64, start);
    }
    pending.insert(device(9), message(3), 3, start);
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
    pending.insert(device(9), message(1), 1, start);
    tokio::time::advance(Duration::from_millis(9_500)).await;
    pending.insert(device(9), message(2), 2, Instant::now());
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
    assert_eq!(decided, vec![message(2)], "M2 decides at t=19.5 on its own read state");
    assert_eq!(pending.deadline(), None);

    // A postponed candidate keeps its arrival; a sent wake covers only earlier arrivals.
    let candidate = due[&device(9)][0];
    pending.postpone(device(9), candidate, Instant::now() + Duration::from_secs(1));
    pending.insert(device(8), message(3), 3, start);
    let sent = Instant::now();
    tokio::time::advance(Duration::from_secs(1)).await;
    pending.insert(device(9), message(4), 4, Instant::now());
    pending.woke(device(9), sent);
    assert_eq!(
        pending.0.keys().copied().collect::<Vec<_>>(),
        vec![(device(8), message(3)), (device(9), message(4))]
    );
}

#[test]
fn matching_and_any_device_read_suppression() {
    let mut interests = state();
    let msg = message(3);
    assert!(matches(&interests, msg, true)); // Mention and reply use the same authenticated fact.
    assert!(!matches(&interests, msg, false));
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
    interests.channels = BoundedVec::new(vec![]).unwrap();
    interests.muted_spaces = BoundedVec::new(vec![msg.0]).unwrap();
    assert!(!matches(&interests, msg, true));
    let candidate = Candidate {
        message: msg,
        created_at_ms: 12,
        arrived: Instant::now(),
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
        pending.insert(device(4), msg, 1, Instant::now());
    }
    assert_eq!(state.admitted.lock().unwrap().len(), MAX_PENDING);
    assert_eq!(pending.0.len(), MAX_PENDING);
}
