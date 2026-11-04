use super::*;

fn id(n: u32) -> [u8; 32] {
    let mut id = [0; 32];
    id[..4].copy_from_slice(&n.to_be_bytes());
    id
}
fn seed(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    reactor: AccountId,
    revision: u64,
) {
    let mut state = super::super::tests::stored_fixture();
    state.record.unsigned.target_create_operation_id = target;
    state.record.unsigned.reactor_account_id = reactor;
    state.record.unsigned.revision = revision;
    state.pending = false;
    state.set = vec![("test".into(), 1)];
    let old = get(rows, topic, target, reactor)
        .unwrap()
        .map(|state| state.counted_entries())
        .unwrap_or_default();
    state.counted = count(rows, topic, target, reactor, &old, &state.set, &state.set).unwrap();
    put(rows, topic, &state).unwrap();
}
pub(in crate::scoped_room::reaction_states) fn drain(
    app: &crate::HubApp,
    room: RoomId,
    topic: RoomScopeId,
    subject: &[u8; 32],
    kind: u8,
    mut check: impl FnMut(),
) -> (usize, usize) {
    let marker = decrypt_queue_key(
        room,
        kind,
        ChannelKeyEpochId::from_bytes(*topic.as_bytes()),
        RoomOperationId::from_bytes(*subject),
    );
    let mut batches = 0;
    let mut maximum = 0;
    loop {
        let Some(cursor) = app
            .store()
            .room_scoped_index_get(Table::DecryptQueue, &marker)
            .unwrap()
        else {
            break;
        };
        let mut batch = IndexBatch::new(app, room);
        let work = run_cleanup(batch.rows(), &marker, &cursor, 128).unwrap();
        assert!(work.rows <= 128);
        let delta = batch.into_delta().unwrap();
        assert!(
            delta.len() <= 128,
            "{} actual durable mutations",
            delta.len()
        );
        maximum = maximum.max(work.rows);
        app.store().commit_room_scoped_index(&delta).unwrap();
        batches += 1;
        check();
    }
    (batches, maximum)
}

#[test]
fn five_thousand_reactor_delete_hides_at_once_and_resumes_signed_state_cleanup() {
    let directory = tempfile::tempdir().unwrap();
    let app = crate::HubApp::open(Some(directory.path())).unwrap();
    let room = RoomId::from_bytes([1; 32]);
    let topic = RoomScopeId::from_bytes([2; 32]);
    let target = RoomOperationId::from_bytes([3; 32]);
    for page in (1..=5_000u32).collect::<Vec<_>>().chunks(512) {
        let mut batch = IndexBatch::new(&app, room);
        for n in page {
            seed(
                batch.rows(),
                topic,
                target,
                AccountId::from_bytes(id(*n)),
                2,
            );
        }
        app.store()
            .commit_room_scoped_index(&batch.into_delta().unwrap())
            .unwrap();
    }
    let mut batch = IndexBatch::new(&app, room);
    forget_target(batch.rows(), topic, target, false).unwrap();
    let delta = batch.into_delta().unwrap();
    assert!(delta.len() <= 3);
    app.store().commit_room_scoped_index(&delta).unwrap();
    {
        assert!(
            chips(app.store(), topic, target, AccountId::from_bytes(id(1)), 20)
                .unwrap()
                .is_empty()
        );
    }
    let marker = decrypt_queue_key(
        room,
        TARGET_FORGET,
        ChannelKeyEpochId::from_bytes(*topic.as_bytes()),
        target,
    );
    // Commit one page, then construct the next batch from its durable cursor, as after restart.
    let mut first = IndexBatch::new(&app, room);
    let cursor = app
        .store()
        .room_scoped_index_get(Table::DecryptQueue, &marker)
        .unwrap()
        .unwrap();
    assert!(
        run_cleanup(first.rows(), &marker, &cursor, 128)
            .unwrap()
            .rows
            <= 128
    );
    app.store()
        .commit_room_scoped_index(&first.into_delta().unwrap())
        .unwrap();
    assert!(
        chips(app.store(), topic, target, AccountId::from_bytes(id(1)), 20)
            .unwrap()
            .is_empty()
    );
    drop(app);
    let app = crate::HubApp::open(Some(directory.path())).unwrap();
    let check = || {
        assert!(
            chips(app.store(), topic, target, AccountId::from_bytes(id(1)), 20)
                .unwrap()
                .is_empty()
        );
    };
    let (batches, max_rows) = drain(&app, room, topic, target.as_bytes(), TARGET_FORGET, check);
    let (start, end) = prefix_range(&pair(topic, target), REACTION_STATES_KEY_BYTES);
    let states = app
        .store()
        .room_scoped_index_range(Table::ReactionStates, &start, &end, 5_001)
        .unwrap();
    assert_eq!(
        states.len(),
        5_000,
        "a reversible delete must retain every signed state"
    );
    assert!(
        states
            .iter()
            .all(|(_, value)| StoredState::decode(value).unwrap().counted == 0)
    );
    let mut batch = IndexBatch::new(&app, room);
    restore_target(batch.rows(), topic, target).unwrap();
    app.store()
        .commit_room_scoped_index(&batch.into_delta().unwrap())
        .unwrap();
    assert!(
        app.store()
            .room_scoped_index_get(
                Table::DecryptQueue,
                &decrypt_queue_key(
                    room,
                    TARGET_RESTORE,
                    ChannelKeyEpochId::from_bytes(*topic.as_bytes()),
                    target
                )
            )
            .unwrap()
            .is_some()
    );
    // Permanent deletion upgrades an unfinished restore and reclaims the signed rows too.
    let mut batch = IndexBatch::new(&app, room);
    forget_target(batch.rows(), topic, target, true).unwrap();
    app.store()
        .commit_room_scoped_index(&batch.into_delta().unwrap())
        .unwrap();
    drain(&app, room, topic, target.as_bytes(), TARGET_DROP, || {});
    assert!(
        app.store()
            .room_scoped_index_range(Table::ReactionStates, &start, &end, 1)
            .unwrap()
            .is_empty()
    );
    eprintln!(
        "LIMIT-08 target_reactors=5000 old_single_batch_state_puts=10000 new_admission_mutations={} max_reaction_rows={max_rows} cleanup_batches={}",
        delta.len(),
        batches + 1
    );
}

#[test]
fn hundred_thousand_target_reactor_purge_is_budgeted_and_visible_chips_stay_exact() {
    let directory = tempfile::tempdir().unwrap();
    let app = crate::HubApp::open(Some(directory.path())).unwrap();
    let room = RoomId::from_bytes([1; 32]);
    let topic = RoomScopeId::from_bytes([2; 32]);
    let reactor = AccountId::from_bytes([4; 32]);
    let other = AccountId::from_bytes([5; 32]);
    for page in (1..=100_000u32).collect::<Vec<_>>().chunks(512) {
        let mut batch = IndexBatch::new(&app, room);
        for n in page {
            seed(
                batch.rows(),
                topic,
                RoomOperationId::from_bytes(id(*n)),
                reactor,
                2,
            );
        }
        app.store()
            .commit_room_scoped_index(&batch.into_delta().unwrap())
            .unwrap();
    }
    let watched = [
        RoomOperationId::from_bytes(id(1)),
        RoomOperationId::from_bytes(id(100_000)),
    ];
    let mut batch = IndexBatch::new(&app, room);
    for target in watched {
        seed(batch.rows(), topic, target, other, 2);
    }
    forget_reactor(batch.rows(), topic, reactor).unwrap();
    app.store()
        .commit_room_scoped_index(&batch.into_delta().unwrap())
        .unwrap();
    let mut batch = IndexBatch::new(&app, room);
    assert!(settle_targets(batch.rows(), topic, &watched, 128).unwrap());
    app.store()
        .commit_room_scoped_index(&batch.into_delta().unwrap())
        .unwrap();
    for target in watched {
        assert_eq!(
            chips(app.store(), topic, target, other, 20).unwrap()[0].count,
            1
        );
    }
    // A reaction authored after the logical purge must survive the delayed physical sweep.
    let mut batch = IndexBatch::new(&app, room);
    seed(batch.rows(), topic, watched[1], reactor, 3);
    app.store()
        .commit_room_scoped_index(&batch.into_delta().unwrap())
        .unwrap();
    let check = || {
        assert_eq!(
            chips(app.store(), topic, watched[0], other, 20).unwrap()[0].count,
            1
        );
        assert_eq!(
            chips(app.store(), topic, watched[1], other, 20).unwrap()[0].count,
            2
        );
    };
    let (batches, max_rows) = drain(&app, room, topic, reactor.as_bytes(), REACTOR_DROP, check);
    let prefix = [topic.as_bytes().as_slice(), reactor.as_bytes()].concat();
    let (start, end) = prefix_range(&prefix, REACTION_STATES_KEY_BYTES);
    let retained = app
        .store()
        .room_scoped_index_range(Table::ReactionReactors, &start, &end, 2)
        .unwrap();
    assert_eq!(retained.len(), 1);
    assert_eq!(&retained[0].0[64..], watched[1].as_bytes());
    eprintln!(
        "LIMIT-08 reactor_targets=100000 old_first_page_targets=100000 new_max_reaction_rows={max_rows} cleanup_batches={batches}"
    );
}

#[test]
fn cleanup_charges_all_twenty_emoji_chip_rank_and_summary_mutations() {
    let directory = tempfile::tempdir().unwrap();
    let app = crate::HubApp::open(Some(directory.path())).unwrap();
    let room = RoomId::from_bytes([71; 32]);
    let topic = RoomScopeId::from_bytes([72; 32]);
    let target = RoomOperationId::from_bytes([73; 32]);
    let mut batch = IndexBatch::new(&app, room);
    for n in 1..=64 {
        let mut state = super::super::tests::stored_fixture();
        state.record.unsigned.target_create_operation_id = target;
        state.record.unsigned.reactor_account_id = AccountId::from_bytes(id(n));
        state.pending = false;
        state.set = (0..20).map(|n| (format!("emoji-{n:02}"), 1)).collect();
        state.counted = count(
            batch.rows(),
            topic,
            target,
            state.record.unsigned.reactor_account_id,
            &[],
            &state.set,
            &state.set,
        )
        .unwrap();
        put(batch.rows(), topic, &state).unwrap();
    }
    app.store()
        .commit_room_scoped_index(&batch.into_delta().unwrap())
        .unwrap();
    let mut batch = IndexBatch::new(&app, room);
    forget_target(batch.rows(), topic, target, true).unwrap();
    app.store()
        .commit_room_scoped_index(&batch.into_delta().unwrap())
        .unwrap();
    let (batches, maximum) = drain(&app, room, topic, target.as_bytes(), TARGET_DROP, || {
        assert!(
            chips(app.store(), topic, target, AccountId::from_bytes(id(1)), 20)
                .unwrap()
                .is_empty()
        );
    });
    assert!(batches >= 64);
    assert!(maximum <= 128);
}
