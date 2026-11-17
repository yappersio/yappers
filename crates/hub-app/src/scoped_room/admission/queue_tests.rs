//! PB-A (Phase B item 1): each room's admission queue -- what its sessions
//! hand it while a group runs goes through one admission and one commit,
//! each submitter learns the outcome, and neither a failed group, a
//! panicking drainer, a full queue nor a dropped submitter loses anything.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    task::{Context, Waker},
};

use hub_core::{
    ids::{AccountId, RoomId, RoomOperationId},
    room_scoped_operation::SignedRoomScopedOperation,
};

use super::{
    AdmissionSubmission, GroupAdmission, QueuedAdmissionError, ScopedArrival, admit_queued,
    pending_tests::{TestAccount, id, lane_scope, pulled, rename, send, space_with_channels},
    queue::{GROUP_COMMIT_WINDOW, MAX_QUEUED_SUBMISSIONS},
};
use crate::{
    HubApp,
    scoped_room::{ScopedRoomError, authoring, registry::ScopedAdmissionPath},
};

/// Queues `submission` for `room_id` on a task of its own, as a session
/// does.
fn submit(
    app: &Arc<HubApp>,
    room_id: RoomId,
    submission: AdmissionSubmission,
) -> tokio::task::JoinHandle<Result<Arc<GroupAdmission>, QueuedAdmissionError>> {
    let app = Arc::clone(app);
    tokio::spawn(async move { admit_queued(&app, room_id, submission).await })
}

/// PB-A: what a room's sessions hand it while its drainer is busy goes
/// through one admission and one commit, and every submitter shares its
/// outcome.
#[tokio::test]
async fn queued_submissions_share_one_group_and_one_commit() {
    let owner = TestAccount::create("pb-a-group-owner");
    let importer = TestAccount::create("pb-a-group-importer");
    let (room_id, channels) = space_with_channels(&owner, &importer, &["general"]);
    let messages: Vec<SignedRoomScopedOperation> = (0..3)
        .map(|index| send(&owner, room_id, channels[0], 2_000 + 10 * index))
        .collect();
    let app = &importer.app;
    let queues = app.scoped_room_runtime.admission_queues();
    let _ = app.scoped_room_runtime.index_knobs().take_admission_rows();

    queues.hold(true);
    let submitters: Vec<_> = messages
        .iter()
        .map(|message| submit(app, room_id, pulled(vec![message.clone()])))
        .collect();
    queues.wait_queued(messages.len()).await;
    queues.hold(false);
    let mut outcomes = Vec::new();
    for submitter in submitters {
        let outcome = submitter.await.expect("the submitter ran");
        outcomes.push(outcome.expect("the group was admitted"));
    }

    assert_eq!(queues.groups(), vec![messages.len()]);
    assert!(
        outcomes
            .iter()
            .all(|outcome| Arc::ptr_eq(outcome, &outcomes[0]))
    );
    for message in &messages {
        let report = &outcomes[0].report;
        assert!(report.admitted.contains(&id(message)), "{report:?}");
    }
    let rows = app
        .scoped_room_runtime
        .index_knobs()
        .take_admission_rows()
        .expect("the group committed");
    assert_eq!(rows.operations, messages.len());
}

/// `operation` as a gossip session hands it: a live push from `from` at
/// `round`.
fn live_push(
    operation: &SignedRoomScopedOperation,
    from: AccountId,
    round: u16,
) -> AdmissionSubmission {
    AdmissionSubmission {
        operations: vec![operation.clone()],
        objects: Vec::new(),
        arrival: ScopedArrival::Pushed {
            from,
            rounds: BTreeMap::from([(id(operation), round)]),
        },
    }
}

/// PB-A: a group publishes one live admission per session its operations
/// came over, each operation with how it came, so the room's gossip driver
/// forwards each push as it would have admitted alone. The group is two
/// peers' live pushes: one of live pushes takes no pulled submission (review
/// m7).
#[tokio::test]
async fn a_group_publishes_one_live_admission_per_session() {
    let owner = TestAccount::create("pb-a-live-owner");
    let importer = TestAccount::create("pb-a-live-importer");
    let (room_id, channels) = space_with_channels(&owner, &importer, &["general"]);
    let first = send(&owner, room_id, channels[0], 2_000);
    let second = send(&owner, room_id, channels[0], 2_010);
    let first_pusher = AccountId::from_bytes([7; 32]);
    let second_pusher = AccountId::from_bytes([8; 32]);
    let app = &importer.app;
    let queues = app.scoped_room_runtime.admission_queues();
    let mut live = app.scoped_room_runtime.subscribe_live(room_id);

    queues.hold(true);
    let first_push = submit(app, room_id, live_push(&first, first_pusher, 2));
    let second_push = submit(app, room_id, live_push(&second, second_pusher, 3));
    queues.wait_queued(2).await;
    queues.hold(false);
    first_push.await.expect("ran").expect("admitted");
    second_push.await.expect("ran").expect("admitted");
    assert_eq!(queues.groups(), vec![2]);

    let mut paths: BTreeMap<RoomOperationId, (Option<AccountId>, ScopedAdmissionPath)> =
        BTreeMap::new();
    for _ in 0..2 {
        let admission = live.recv().await.expect("a live admission");
        for operation in admission.operations {
            paths.insert(id(&operation.operation), (admission.origin, operation.path));
        }
    }
    assert_eq!(
        paths.get(&id(&first)),
        Some(&(
            Some(first_pusher),
            ScopedAdmissionPath::Pushed {
                from: first_pusher,
                round: 2,
            },
        ))
    );
    assert_eq!(
        paths.get(&id(&second)),
        Some(&(
            Some(second_pusher),
            ScopedAdmissionPath::Pushed {
                from: second_pusher,
                round: 3,
            },
        ))
    );
}

/// PB-A: a group whose admission fails admits each of its submissions alone
/// once more, so only the submission that fails alone fails -- its session
/// ends -- while the others are admitted.
#[tokio::test]
async fn a_poisoned_submission_fails_alone_and_the_others_are_admitted() {
    let owner = TestAccount::create("pb-a-poison-owner");
    let importer = TestAccount::create("pb-a-poison-importer");
    let (room_id, channels) = space_with_channels(&owner, &importer, &["first", "second", "third"]);
    let good = send(&owner, room_id, channels[0], 2_000);
    let poisoned = send(&owner, room_id, channels[1], 2_010);
    let also_good = send(&owner, room_id, channels[2], 2_020);
    let app = &importer.app;
    let queues = app.scoped_room_runtime.admission_queues();
    queues.poison(id(&poisoned));

    queues.hold(true);
    let submitters = [&good, &poisoned, &also_good]
        .map(|message| submit(app, room_id, pulled(vec![message.clone()])));
    queues.wait_queued(3).await;
    queues.hold(false);
    let mut outcomes = Vec::new();
    for submitter in submitters {
        outcomes.push(submitter.await.expect("the submitter ran"));
    }

    assert_eq!(
        queues.groups(),
        vec![3, 1, 1, 1],
        "the group, then each submission alone"
    );
    assert!(
        matches!(
            outcomes[1],
            Err(QueuedAdmissionError::Admission(
                ScopedRoomError::SpaceNotFound { .. }
            ))
        ),
        "{:?}",
        outcomes[1]
    );
    for (outcome, message) in [(&outcomes[0], &good), (&outcomes[2], &also_good)] {
        let outcome = outcome.as_ref().expect("admitted alone");
        let report = &outcome.report;
        assert!(report.admitted.contains(&id(message)), "{report:?}");
    }
    let lane = lane_scope(&owner, room_id, channels[1]);
    let stored = authoring::find_scope_operation(app.store(), lane, id(&poisoned)).unwrap();
    assert!(stored.is_none());
}

/// PB-A: a group's admission that panics fails the group's submitters --
/// each learns it at once, as from a panicked session task -- and the next
/// submission is admitted all the same.
#[tokio::test]
async fn a_panicking_drainer_fails_its_submitters_and_the_next_submission_recovers() {
    let owner = TestAccount::create("pb-a-panic-owner");
    let importer = TestAccount::create("pb-a-panic-importer");
    let (room_id, channels) = space_with_channels(&owner, &importer, &["general"]);
    let message = send(&owner, room_id, channels[0], 2_000);
    let app = &importer.app;
    let queues = app.scoped_room_runtime.admission_queues();

    queues.panic_next();
    let failed = admit_queued(app, room_id, pulled(vec![message.clone()])).await;
    assert!(
        matches!(failed, Err(QueuedAdmissionError::WorkerGone)),
        "{failed:?}"
    );
    let admitted = admit_queued(app, room_id, pulled(vec![message.clone()]))
        .await
        .expect("the next submission is admitted");
    let report = &admitted.report;
    assert!(report.admitted.contains(&id(&message)), "{report:?}");
}

/// PB-A: a submitter that finds its room's queue full waits for room rather
/// than dropping anything, and is admitted once the queue drained.
#[tokio::test]
async fn a_full_queue_makes_the_next_submitter_wait_for_room() {
    let owner = TestAccount::create("pb-a-full-queue-owner");
    let importer = TestAccount::create("pb-a-full-queue-importer");
    let (room_id, _) = space_with_channels(&owner, &importer, &["general"]);
    let app = &importer.app;
    let queues = app.scoped_room_runtime.admission_queues();

    queues.hold(true);
    let submitters: Vec<_> = (0..MAX_QUEUED_SUBMISSIONS)
        .map(|_| submit(app, room_id, pulled(Vec::new())))
        .collect();
    queues.wait_queued(MAX_QUEUED_SUBMISSIONS).await;
    let mut next = std::pin::pin!(admit_queued(app, room_id, pulled(Vec::new())));
    let mut context = Context::from_waker(Waker::noop());
    let waiting = next.as_mut().poll(&mut context).is_pending();
    let queued = queues.queued();
    // Released before any assertion, so a failing one never leaves a
    // drainer held.
    queues.hold(false);
    assert!(waiting);
    assert_eq!(queued, MAX_QUEUED_SUBMISSIONS, "it waits for room");
    for submitter in submitters {
        let outcome = submitter.await.expect("the submitter ran");
        outcome.expect("admitted");
    }
    next.await.expect("admitted once the queue had room");
    assert_eq!(queues.groups(), vec![MAX_QUEUED_SUBMISSIONS, 1]);
}

/// PB-A: a submitter dropped while it waits -- its session ended -- still has
/// its submission admitted: its peer sent it in good faith.
#[tokio::test]
async fn a_dropped_submitter_is_admitted_all_the_same() {
    let owner = TestAccount::create("pb-a-dropped-owner");
    let importer = TestAccount::create("pb-a-dropped-importer");
    let (room_id, channels) = space_with_channels(&owner, &importer, &["general"]);
    let message = send(&owner, room_id, channels[0], 2_000);
    let app = &importer.app;
    let queues = app.scoped_room_runtime.admission_queues();

    queues.hold(true);
    let dropped = submit(app, room_id, pulled(vec![message.clone()]));
    queues.wait_queued(1).await;
    dropped.abort();
    let cancelled = dropped.await.is_err_and(|error| error.is_cancelled());
    queues.hold(false);
    assert!(cancelled);
    // Queued after it, so admitted with it or after it.
    admit_queued(app, room_id, pulled(Vec::new()))
        .await
        .expect("admitted");
    let lane = lane_scope(&owner, room_id, channels[0]);
    let stored = authoring::find_scope_operation(app.store(), lane, id(&message)).unwrap();
    assert!(stored.is_some());
}

/// F7 (swap): neither a drainer waiting with a queued submission nor a
/// pending reaction debounce holds the app, so a closing app's last strong
/// reference is its owner's; the queue still drains for a live app. Before,
/// each held a strong reference -- the drainer until its queue emptied, the
/// debounce for its two seconds -- and the count was two above the baseline.
#[tokio::test]
async fn a_waiting_drainer_and_a_pending_debounce_hold_no_app() {
    let owner = TestAccount::create("f7-weak-owner");
    let importer = TestAccount::create("f7-weak-importer");
    let (room_id, channels) = space_with_channels(&owner, &importer, &["general"]);
    let message = send(&owner, room_id, channels[0], 2_000);
    let app = &importer.app;
    let queues = app.scoped_room_runtime.admission_queues();
    let baseline = Arc::strong_count(app);

    queues.hold(true);
    let submitter = submit(app, room_id, pulled(vec![message.clone()]));
    queues.wait_queued(1).await;
    submitter.abort();
    let _ = submitter.await;
    let topic =
        hub_core::room_scope::derive_room_scope_id(&authoring::channel_scope(room_id, channels[0]))
            .unwrap();
    crate::scoped_room::reaction_sync::authored(app, room_id, topic, id(&message), Vec::new());
    assert_eq!(
        Arc::strong_count(app),
        baseline,
        "a waiting drainer or a pending debounce holds the app"
    );

    queues.hold(false);
    admit_queued(app, room_id, pulled(Vec::new()))
        .await
        .expect("admitted");
    let lane = lane_scope(&owner, room_id, channels[0]);
    let stored = authoring::find_scope_operation(app.store(), lane, id(&message)).unwrap();
    assert!(stored.is_some(), "a live app's queue still drains");
}

/// PB-A: an admission stamps when its commit admitted each operation, which
/// the scale harness counts as the operation's delivery.
#[tokio::test]
async fn a_group_stamps_when_it_admitted_each_operation() {
    let owner = TestAccount::create("pb-a-stamp-owner");
    let importer = TestAccount::create("pb-a-stamp-importer");
    let (room_id, channels) = space_with_channels(&owner, &importer, &["general"]);
    let message = send(&owner, room_id, channels[0], 2_000);
    let unsent = send(&owner, room_id, channels[0], 2_010);
    let app = &importer.app;

    let before = tokio::time::Instant::now();
    admit_queued(app, room_id, pulled(vec![message.clone()]))
        .await
        .expect("admitted");
    let stamp = app
        .scoped_room_runtime
        .admitted_at(id(&message))
        .expect("stamped");
    assert!(before <= stamp && stamp <= tokio::time::Instant::now());
    assert_eq!(app.scoped_room_runtime.admitted_at(id(&unsent)), None);
}

/// PB-A (Phase B item 2, review m3): a group that moved the room's
/// governance is followed at once, with no further traffic, by the room's
/// trailing sweep -- an empty submission in the room's queue, the second
/// group -- which judges, here admits, what only an admission of the whole
/// buffer judges: a rename waiting on the one the group admitted, whose wait
/// no operation id names.
#[tokio::test(start_paused = true)]
async fn a_group_that_moves_the_governance_is_followed_by_a_sweep() {
    let owner = TestAccount::create("pb-a-follow-owner");
    let importer = TestAccount::create("pb-a-follow-importer");
    let (room_id, _) = space_with_channels(&owner, &importer, &["general"]);
    let first = rename(&owner, room_id, "First", 2_000);
    let second = rename(&owner, room_id, "Second", 2_010);
    let app = &importer.app;
    let runtime = &app.scoped_room_runtime;
    let report = app
        .scoped_rooms()
        .admit_batch(room_id, vec![second.clone()], Vec::new())
        .unwrap();
    assert_eq!(report.pending.len(), 1, "{report:?}");
    runtime.forget_pending_waits(room_id);
    let mut live = runtime.subscribe_live(room_id);

    let group = admit_queued(app, room_id, pulled(vec![first.clone()]))
        .await
        .expect("admitted");
    assert!(
        group.report.admitted.contains(&id(&first)),
        "{:?}",
        group.report
    );
    assert!(
        !group.report.admitted.contains(&id(&second)),
        "{:?}",
        group.report
    );
    let mut published = Vec::new();
    while !published.contains(&id(&second)) {
        let admission = live.recv().await.expect("a live admission");
        published.extend(
            admission
                .operations
                .iter()
                .map(|operation| id(&operation.operation)),
        );
    }
    assert_eq!(runtime.admission_queues().groups(), vec![1, 1]);
    let space = authoring::space_scope(room_id);
    let stored = authoring::find_scope_operation(app.store(), space, id(&second)).unwrap();
    assert!(stored.is_some());
}

/// PB-A (review m7): live pushes go before what was pulled -- a group of
/// them takes none of the pulled submissions waiting, even older ones --
/// and those follow, oldest first, in the next group.
#[tokio::test]
async fn live_pushes_are_admitted_before_pulled_submissions() {
    let owner = TestAccount::create("pb-a-push-first-owner");
    let importer = TestAccount::create("pb-a-push-first-importer");
    let (room_id, channels) = space_with_channels(&owner, &importer, &["first", "second", "third"]);
    let early = send(&owner, room_id, channels[0], 2_000);
    let pushed = send(&owner, room_id, channels[1], 2_010);
    let late = send(&owner, room_id, channels[2], 2_020);
    let pusher = AccountId::from_bytes([7; 32]);
    let app = &importer.app;
    let queues = app.scoped_room_runtime.admission_queues();

    queues.hold(true);
    let first_pull = submit(app, room_id, pulled(vec![early.clone()]));
    queues.wait_queued(1).await;
    let push = submit(
        app,
        room_id,
        AdmissionSubmission {
            operations: vec![pushed.clone()],
            objects: Vec::new(),
            arrival: ScopedArrival::Pushed {
                from: pusher,
                rounds: BTreeMap::from([(id(&pushed), 1)]),
            },
        },
    );
    queues.wait_queued(2).await;
    let second_pull = submit(app, room_id, pulled(vec![late.clone()]));
    queues.wait_queued(3).await;
    queues.hold(false);
    let first_pull = first_pull.await.expect("ran").expect("admitted");
    let push = push.await.expect("ran").expect("admitted");
    let second_pull = second_pull.await.expect("ran").expect("admitted");

    assert_eq!(
        queues.groups(),
        vec![1, 2],
        "the push alone, then the pulls"
    );
    assert!(push.report.admitted.contains(&id(&pushed)));
    assert!(
        !push.report.admitted.contains(&id(&early)),
        "{:?}",
        push.report
    );
    assert!(Arc::ptr_eq(&first_pull, &second_pull));
    assert!(first_pull.report.admitted.contains(&id(&early)));
    assert!(first_pull.report.admitted.contains(&id(&late)));
}

/// Lets every task the test spawned run until it waits, under a paused clock
/// without advancing it.
async fn settle() {
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
}

/// Group commit: once another source pushed to the room within
/// [`GROUP_COMMIT_WINDOW`], a source's push waits for more, and the pushes
/// of both sources that come within the window of it are admitted as one
/// group, one commit.
#[tokio::test(start_paused = true)]
async fn two_sources_pushing_within_the_window_share_one_group() {
    let owner = TestAccount::create("gc-window-owner");
    let importer = TestAccount::create("gc-window-importer");
    let (room_id, channels) = space_with_channels(&owner, &importer, &["general"]);
    let messages: Vec<SignedRoomScopedOperation> = (0..3)
        .map(|index| send(&owner, room_id, channels[0], 2_000 + 10 * index))
        .collect();
    let first_pusher = AccountId::from_bytes([7; 32]);
    let second_pusher = AccountId::from_bytes([8; 32]);
    let app = &importer.app;
    let queues = app.scoped_room_runtime.admission_queues();

    let before = tokio::time::Instant::now();
    let alone = submit(app, room_id, live_push(&messages[0], first_pusher, 1));
    let alone = alone.await.expect("ran").expect("admitted");
    assert_eq!(tokio::time::Instant::now(), before, "a lone push waits not");
    assert!(alone.report.admitted.contains(&id(&messages[0])));

    let first = submit(app, room_id, live_push(&messages[1], second_pusher, 1));
    queues.wait_queued(1).await;
    settle().await;
    assert_eq!(queues.queued(), 1, "the push waits for the other source");
    tokio::time::sleep(GROUP_COMMIT_WINDOW / 5).await;
    let second = submit(app, room_id, live_push(&messages[2], first_pusher, 2));
    let group = first.await.expect("ran").expect("admitted");
    let outcome = second.await.expect("ran").expect("admitted");
    assert!(Arc::ptr_eq(&outcome, &group));

    assert_eq!(queues.groups(), vec![1, 2]);
    for message in &messages[1..] {
        assert!(
            group.report.admitted.contains(&id(message)),
            "{:?}",
            group.report
        );
    }
}

/// Group commit never slows a lone source: a session streaming pushes, each
/// awaited before the next as a session does, has every push admitted at
/// once, alone, without the clock moving.
#[tokio::test(start_paused = true)]
async fn a_lone_source_streaming_pushes_never_waits() {
    let owner = TestAccount::create("gc-lone-owner");
    let importer = TestAccount::create("gc-lone-importer");
    let (room_id, channels) = space_with_channels(&owner, &importer, &["general"]);
    for index in 0..30 {
        send(&owner, room_id, channels[0], 2_000 + 10 * index);
    }
    // The lane whole: A1's anchors between the messages are pushed too, as
    // a session streaming the lane normally pushes them.
    let lane = lane_scope(&owner, room_id, channels[0]);
    let mut messages = authoring::fetch_scope_operations(owner.app.store(), lane).unwrap();
    messages.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
    // `space_with_channels` imported the lane's opening anchor; the stream
    // starts at its first message and carries the anchors written with it.
    let held: BTreeSet<_> = authoring::fetch_scope_operations(importer.app.store(), lane)
        .unwrap()
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    messages.retain(|operation| !held.contains(&operation.unsigned.operation_id));
    let pusher = AccountId::from_bytes([7; 32]);
    let app = &importer.app;
    let queues = app.scoped_room_runtime.admission_queues();

    let before = tokio::time::Instant::now();
    for (message, round) in messages.iter().zip(1_u16..) {
        let push = submit(app, room_id, live_push(message, pusher, round));
        let group = push.await.expect("ran").expect("admitted");
        assert!(
            group.report.admitted.contains(&id(message)),
            "{:?}",
            group.report
        );
        assert_eq!(tokio::time::Instant::now(), before, "push {round} waited");
    }
    assert_eq!(queues.groups(), vec![1; messages.len()]);
}

/// Group commit never holds what commits at once: while a live push waits
/// out its window, as another source pushed just before, a join's
/// acceptance and an authored operation commit without the clock moving,
/// neither joins the push's group, and the push is admitted alone once its
/// window ends.
#[tokio::test(start_paused = true)]
async fn a_waiting_group_never_holds_a_join_acceptance_or_an_authored_operation() {
    let owner = TestAccount::create("gc-alone-owner");
    let importer = TestAccount::create("gc-alone-importer");
    let (room_id, channels) = space_with_channels(&owner, &importer, &["general", "other"]);
    let earlier = send(&owner, room_id, channels[0], 1_990);
    let pushed = send(&owner, room_id, channels[0], 2_000);
    let accepted = send(&owner, room_id, channels[1], 2_010);
    let other_pusher = AccountId::from_bytes([8; 32]);
    let pusher = AccountId::from_bytes([7; 32]);
    let app = &importer.app;
    let queues = app.scoped_room_runtime.admission_queues();

    submit(app, room_id, live_push(&earlier, other_pusher, 1))
        .await
        .expect("ran")
        .expect("admitted");
    let push = submit(app, room_id, live_push(&pushed, pusher, 1));
    queues.wait_queued(1).await;
    settle().await;
    assert_eq!(queues.queued(), 1, "the push waits out its window");
    let before = tokio::time::Instant::now();

    let report = app
        .scoped_rooms()
        .admit_batch_with_arrival(
            room_id,
            vec![accepted.clone()],
            Vec::new(),
            ScopedArrival::JoinAcceptance {
                origin: owner.account_id(),
            },
        )
        .expect("the acceptance is admitted");
    assert!(report.admitted.contains(&id(&accepted)), "{report:?}");
    let own = app
        .scoped_rooms()
        .create_space(importer.device(), "Own", 3_000)
        .expect("the authored Space is committed");
    let own_scope = authoring::space_scope(own.room_id);
    assert!(
        !authoring::fetch_scope_operations(app.store(), own_scope)
            .unwrap()
            .is_empty()
    );
    assert_eq!(tokio::time::Instant::now(), before, "nothing waited");
    assert_eq!(queues.queued(), 1, "the push still waits");
    let lane = lane_scope(&owner, room_id, channels[0]);
    assert!(
        authoring::find_scope_operation(app.store(), lane, id(&pushed))
            .unwrap()
            .is_none()
    );

    let group = push.await.expect("ran").expect("admitted");
    assert_eq!(queues.groups(), vec![1, 1], "the push alone");
    assert!(group.report.admitted.contains(&id(&pushed)));
    assert!(!group.report.admitted.contains(&id(&accepted)));
}
