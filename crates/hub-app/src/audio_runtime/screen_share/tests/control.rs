//! Remote control between hubs: the request and its answer, the controller's
//! input batch, a forged peer, replay, a revoke, and a share ending with a
//! key still held.

use hub_core::{
    bounded::BoundedString,
    video_media::{ControlEvent, ControlInput, ControlInputExtensions, ControlKey},
};

use super::super::{ControlAvailability, ControlBlocked, ControlEnd, ControlStatus};
use super::*;

fn move_event(x: i32, y: i32) -> ControlEvent {
    ControlEvent {
        kind: ControlEvent::MOVE,
        modifiers: 0,
        x,
        y,
        code: 0,
        text: BoundedString::new(String::new()).unwrap(),
    }
}

fn key_down(code: u16) -> ControlEvent {
    ControlEvent {
        kind: ControlEvent::KEY_DOWN,
        modifiers: 0,
        x: 0,
        y: 0,
        code,
        text: BoundedString::new(String::new()).unwrap(),
    }
}

fn batch(generation: u64, sequence: u64, events: Vec<ControlEvent>) -> ControlInput {
    ControlInput {
        generation,
        sequence,
        events: hub_core::bounded::BoundedVec::new(events).unwrap(),
        // The first grant on a fresh board; tests that need another id pass
        // it through the running controller instead.
        ext: ControlInputExtensions {
            grant_id: Some(1),
            ..ControlInputExtensions::default()
        },
    }
}

/// The next control event `watch` gets.
async fn next_control(watch: &mut WatchSession) -> ControlStatus {
    loop {
        match next_event(watch).await {
            ViewerEvent::Control(status) => return status,
            ViewerEvent::Ended(end) => panic!("the watch ended: {end:?}"),
            _ => {}
        }
    }
}

fn last_controls(encoder: &Encoder) -> Option<super::super::Controls> {
    lock(&encoder.log)
        .controls
        .last()
        .map(|(controls, _)| controls.clone())
}

#[tokio::test(start_paused = true)]
async fn a_granted_controller_injects_until_revoked_and_the_share_ends_cleanly() {
    let (sharer, injector, sharer_idle) = Node::new_controlled_with_idle(0, relay(WIDE_UPLOAD));
    let (viewer, _) = Node::new_controlled(1, relay(WIDE_UPLOAD));
    mesh(&[&sharer, &viewer]);
    let (generation, encoder) = go_live(&sharer, 2_000).await;
    let mut watch = keeping_up(viewer.watch(&sharer).await);
    // An admitted viewer hears that this monitor can be controlled.
    assert_eq!(next_control(&mut watch).await, ControlStatus::Available);

    viewer.runtime.request_control(watch.id).await.unwrap();
    until_encoder(&encoder, |encoder| {
        last_controls(encoder).is_some_and(|controls| controls.requests == [viewer.peer])
    })
    .await;
    sharer
        .runtime
        .answer_control(TRACK, viewer.peer, true, false)
        .await
        .unwrap();
    assert_eq!(
        next_control(&mut watch).await,
        ControlStatus::Granted {
            allow_shortcuts: false
        }
    );
    assert!(
        sharer_idle.is_active(),
        "the hardware hooks are live with the grant"
    );
    until_encoder(&encoder, |encoder| {
        last_controls(encoder).is_some_and(|controls| controls.controller == Some(viewer.peer))
    })
    .await;

    // The controller's own link carries the batch to the sharer's injector,
    // its point mapped to the monitor.
    viewer
        .runtime
        .send_control_input(watch.id, vec![move_event(65_535, 0)]);
    until_injected(&injector, 1).await;
    let injected = injector.recorded();
    assert_eq!((injected[0].x, injected[0].y), (1_099, 200));

    // A revoke reaches the controller, and its held input is released.
    viewer
        .runtime
        .send_control_input(watch.id, vec![key_down(ControlKey::CONTROL.0)]);
    until_injected(&injector, 2).await;
    sharer
        .runtime
        .revoke_control(TRACK, viewer.peer)
        .await
        .unwrap();
    assert_eq!(next_control(&mut watch).await, ControlStatus::Revoked);
    assert!(!sharer_idle.is_active(), "the revoke uninstalled the hooks");
    until_encoder(&encoder, |encoder| {
        last_controls(encoder).is_some_and(|controls| controls.controller.is_none())
    })
    .await;
    assert!(injector.recorded().iter().any(|event| {
        event.event.kind == ControlEvent::KEY_UP && event.event.code == ControlKey::CONTROL.0
    }));
    // A revoked controller rests before it may ask again.
    assert_eq!(
        viewer.runtime.request_control(watch.id).await,
        Err(ScreenShareError::ControlTooSoon)
    );

    // The share ending while a controller holds it is a stop path.
    sleep(super::super::control::ASK_AGAIN_AFTER).await;
    viewer.runtime.request_control(watch.id).await.unwrap();
    until_encoder(&encoder, |encoder| {
        last_controls(encoder).is_some_and(|controls| controls.requests == [viewer.peer])
    })
    .await;
    sharer
        .runtime
        .answer_control(TRACK, viewer.peer, true, false)
        .await
        .unwrap();
    assert_eq!(
        next_control(&mut watch).await,
        ControlStatus::Granted {
            allow_shortcuts: false
        }
    );
    assert!(
        sharer_idle.is_active(),
        "the second grant installed them again"
    );
    sharer.runtime.stop(TRACK, ShareEnd::Stopped).await.unwrap();
    assert!(
        !sharer_idle.is_active(),
        "the share end uninstalled the hooks"
    );
    loop {
        match next_event(&mut watch).await {
            ViewerEvent::Ended(end) => {
                assert_eq!(end, WatchEnd::StreamEnded);
                break;
            }
            ViewerEvent::Control(_) => {}
            other => panic!("a control or the end, not {other:?}"),
        }
    }
    assert_eq!(
        lock(&encoder.log).control_ends.last().copied(),
        Some(ControlEnd::ShareEnded)
    );
    let _ = generation;
}

#[tokio::test(start_paused = true)]
async fn real_local_input_releases_held_input_without_a_batch() {
    let (sharer, injector, sharer_idle) = Node::new_controlled_with_idle(0, relay(WIDE_UPLOAD));
    let (viewer, _) = Node::new_controlled(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_generation, encoder) = go_live(&sharer, 2_000).await;
    let mut watch = keeping_up(viewer.watch(&sharer).await);
    let _ = next_control(&mut watch).await;
    viewer.runtime.request_control(watch.id).await.unwrap();
    until_encoder(&encoder, |encoder| {
        last_controls(encoder).is_some_and(|controls| controls.requests == [viewer.peer])
    })
    .await;
    sharer
        .runtime
        .answer_control(TRACK, viewer.peer, true, false)
        .await
        .unwrap();
    let _ = next_control(&mut watch).await;
    viewer
        .runtime
        .send_control_input(watch.id, vec![key_down(ControlKey::CONTROL.0)]);
    until_injected(&injector, 1).await;

    // No further batch: the platform's real-input signal alone releases.
    sharer_idle.real_input();
    until_injected(&injector, 2).await;
    assert!(injector.released().iter().any(|event| {
        event.event.kind == ControlEvent::KEY_UP && event.event.code == ControlKey::CONTROL.0
    }));
}

#[tokio::test(start_paused = true)]
async fn a_forged_peer_and_a_replayed_batch_never_inject() {
    let (sharer, injector) = Node::new_controlled(0, relay(WIDE_UPLOAD));
    let raw = RawPeer::new(9);
    let mut link = connect_raw(&sharer, &raw);
    let (generation, encoder) = go_live(&sharer, 2_000).await;
    link.inbox.deliver(subscribe_control(TRACK));
    until_state(&sharer, |state| {
        state
            .live
            .get(&TRACK)
            .is_some_and(|live| live.viewers.iter().any(|viewer| viewer.peer == raw.peer))
    })
    .await;
    while !matches!(link.next_control().await, StreamControl::Info { .. }) {}

    // Before a grant, control input is dropped.
    link.inbox.deliver(StreamControl::ControlInput {
        track: TRACK,
        input: batch(generation, 1, vec![move_event(0, 0)]),
    });
    sleep(Duration::from_secs(1)).await;
    assert!(injector.recorded().is_empty());

    link.inbox.deliver(StreamControl::ControlRequest {
        track: TRACK,
        generation,
    });
    until_encoder(&encoder, |encoder| {
        last_controls(encoder).is_some_and(|controls| controls.requests == [raw.peer])
    })
    .await;
    sharer
        .runtime
        .answer_control(TRACK, raw.peer, true, true)
        .await
        .unwrap();

    // Sequence 1 twice: the second is a replay and injects nothing.
    link.inbox.deliver(StreamControl::ControlInput {
        track: TRACK,
        input: batch(generation, 1, vec![move_event(1, 1)]),
    });
    until_injected(&injector, 1).await;
    link.inbox.deliver(StreamControl::ControlInput {
        track: TRACK,
        input: batch(generation, 1, vec![move_event(2, 2)]),
    });
    link.inbox.deliver(StreamControl::ControlInput {
        track: TRACK,
        input: batch(generation, 0, vec![move_event(3, 3)]),
    });
    sleep(Duration::from_secs(1)).await;
    assert_eq!(injector.recorded().len(), 1);

    // A batch of an earlier share generation is dropped too.
    link.inbox.deliver(StreamControl::ControlInput {
        track: TRACK,
        input: batch(generation.wrapping_add(1), 2, vec![move_event(4, 4)]),
    });
    sleep(Duration::from_secs(1)).await;
    assert_eq!(injector.recorded().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_second_peer_cannot_inject_after_another_peer_controls() {
    let (sharer, injector) = Node::new_controlled(0, relay(WIDE_UPLOAD));
    let (viewer, _) = Node::new_controlled(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (generation, encoder) = go_live(&sharer, 2_000).await;
    let mut watch = keeping_up(viewer.watch(&sharer).await);
    let _ = next_control(&mut watch).await;
    viewer.runtime.request_control(watch.id).await.unwrap();
    until_encoder(&encoder, |encoder| {
        last_controls(encoder).is_some_and(|controls| controls.requests == [viewer.peer])
    })
    .await;
    sharer
        .runtime
        .answer_control(TRACK, viewer.peer, true, false)
        .await
        .unwrap();
    assert_eq!(
        next_control(&mut watch).await,
        ControlStatus::Granted {
            allow_shortcuts: false
        }
    );
    let grant_id = last_controls(&encoder)
        .and_then(|controls| controls.grant_id)
        .unwrap();

    // Another verified peer, with the right generation, sequence and grant
    // id, still never acts: only the granted peer's own link does.
    let raw = RawPeer::new(9);
    let link = connect_raw(&sharer, &raw);
    let mut input = batch(generation, 1, vec![move_event(10, 10)]);
    input.ext.grant_id = Some(grant_id);
    link.inbox.deliver(StreamControl::ControlInput {
        track: TRACK,
        input,
    });
    sleep(Duration::from_secs(1)).await;
    assert!(injector.recorded().is_empty());

    // The granted controller's own batch does go through.
    viewer
        .runtime
        .send_control_input(watch.id, vec![move_event(20, 20)]);
    until_injected(&injector, 1).await;
}

#[tokio::test(start_paused = true)]
async fn a_gated_platform_announces_no_control() {
    let (sharer, injector) = Node::new_controlled(0, relay(WIDE_UPLOAD));
    *lock(&injector.availability) = ControlAvailability::Unverified;
    let (viewer, _) = Node::new_controlled(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_generation, _encoder) = go_live(&sharer, 2_000).await;
    let mut watch = keeping_up(viewer.watch(&sharer).await);
    assert_eq!(next_control(&mut watch).await, ControlStatus::Unavailable);
}

#[tokio::test(start_paused = true)]
async fn a_window_share_offers_no_control() {
    let (sharer, _) = Node::new_controlled(0, relay(WIDE_UPLOAD));
    // A window share has no monitor.
    sharer.runtime.control().set_monitor(None);
    let (viewer, _) = Node::new_controlled(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_generation, _encoder) = go_live(&sharer, 2_000).await;
    let mut watch = keeping_up(viewer.watch(&sharer).await);
    assert_eq!(next_control(&mut watch).await, ControlStatus::Unavailable);
    viewer.runtime.request_control(watch.id).await.unwrap();
    assert_eq!(next_control(&mut watch).await, ControlStatus::Unavailable);
    sleep(Duration::from_secs(1)).await;
    assert_eq!(
        sharer
            .runtime
            .answer_control(TRACK, viewer.peer, true, false)
            .await,
        Err(ScreenShareError::ControlUnavailable)
    );
}

#[tokio::test(start_paused = true)]
async fn control_ends_when_the_controller_leaves() {
    let (sharer, injector, sharer_idle) = Node::new_controlled_with_idle(0, relay(WIDE_UPLOAD));
    let (viewer, _) = Node::new_controlled(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_generation, encoder) = go_live(&sharer, 2_000).await;
    let mut watch = keeping_up(viewer.watch(&sharer).await);
    let _ = next_control(&mut watch).await;
    viewer.runtime.request_control(watch.id).await.unwrap();
    until_encoder(&encoder, |encoder| {
        last_controls(encoder).is_some_and(|controls| controls.requests == [viewer.peer])
    })
    .await;
    sharer
        .runtime
        .answer_control(TRACK, viewer.peer, true, false)
        .await
        .unwrap();
    assert_eq!(
        next_control(&mut watch).await,
        ControlStatus::Granted {
            allow_shortcuts: false
        }
    );
    assert!(sharer_idle.is_active());
    viewer
        .runtime
        .send_control_input(watch.id, vec![key_down(ControlKey::SHIFT.0)]);
    until_injected(&injector, 1).await;

    disconnect(&viewer, &sharer);
    until_encoder(&encoder, |encoder| {
        lock(&encoder.log)
            .control_ends
            .contains(&ControlEnd::ControllerLeft)
    })
    .await;
    assert!(
        !sharer_idle.is_active(),
        "the controller leaving uninstalled the hooks"
    );
    assert!(injector.recorded().iter().any(|event| {
        event.event.kind == ControlEvent::KEY_UP && event.event.code == ControlKey::SHIFT.0
    }));
}

#[tokio::test(start_paused = true)]
async fn without_a_hardware_clock_control_is_not_granted() {
    let (sharer, _, sharer_idle) = Node::new_controlled_with_idle(0, relay(WIDE_UPLOAD));
    let (viewer, _) = Node::new_controlled(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_generation, encoder) = go_live(&sharer, 2_000).await;
    let mut watch = keeping_up(viewer.watch(&sharer).await);
    let _ = next_control(&mut watch).await;
    viewer.runtime.request_control(watch.id).await.unwrap();
    until_encoder(&encoder, |encoder| {
        last_controls(encoder).is_some_and(|controls| controls.requests == [viewer.peer])
    })
    .await;
    sharer_idle
        .fail_begin
        .store(true, std::sync::atomic::Ordering::Release);
    assert_eq!(
        sharer
            .runtime
            .answer_control(TRACK, viewer.peer, true, false)
            .await,
        Err(ScreenShareError::ControlUnavailable)
    );
    assert!(!sharer_idle.is_active());
    assert_eq!(next_control(&mut watch).await, ControlStatus::Unavailable);
    until_encoder(&encoder, |encoder| {
        last_controls(encoder).is_some_and(|controls| controls.controller.is_none())
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn control_session_watch_follows_pending_and_live_control_and_a_local_stop() {
    let (sharer, _injector) = Node::new_controlled(0, relay(WIDE_UPLOAD));
    let (viewer, _) = Node::new_controlled(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_generation, encoder) = go_live(&sharer, 2_000).await;
    let mut session = sharer.runtime.control().watch_control_session();
    assert!(!sharer.runtime.control().control_session_active());
    let mut watch = keeping_up(viewer.watch(&sharer).await);
    let _ = next_control(&mut watch).await;
    assert!(!sharer.runtime.control().control_session_active());

    viewer.runtime.request_control(watch.id).await.unwrap();
    until_encoder(&encoder, |encoder| {
        last_controls(encoder).is_some_and(|controls| controls.requests == [viewer.peer])
    })
    .await;
    timeout(BOUND, session.wait_for(|active| *active))
        .await
        .unwrap()
        .unwrap();
    assert!(sharer.runtime.control().control_session_active());

    sharer
        .runtime
        .answer_control(TRACK, viewer.peer, true, false)
        .await
        .unwrap();
    assert_eq!(
        next_control(&mut watch).await,
        ControlStatus::Granted {
            allow_shortcuts: false
        }
    );
    assert!(
        *session.borrow_and_update(),
        "a live grant keeps the watch running"
    );
    sharer
        .runtime
        .revoke_control(TRACK, viewer.peer)
        .await
        .unwrap();
    timeout(BOUND, session.wait_for(|active| !*active))
        .await
        .unwrap()
        .unwrap();
    assert!(!sharer.runtime.control().control_session_active());

    sleep(super::super::control::ASK_AGAIN_AFTER).await;
    viewer.runtime.request_control(watch.id).await.unwrap();
    until_encoder(&encoder, |encoder| {
        last_controls(encoder).is_some_and(|controls| controls.requests == [viewer.peer])
    })
    .await;
    timeout(BOUND, session.wait_for(|active| *active))
        .await
        .unwrap()
        .unwrap();
    sharer
        .runtime
        .ask(|reply| super::super::hub::HubCommand::StopControlAll {
            reason: ControlEnd::ScreenLocked,
            reply,
        })
        .await
        .unwrap();
    timeout(BOUND, session.wait_for(|active| !*active))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        sharer
            .runtime
            .answer_control(TRACK, viewer.peer, true, false)
            .await,
        Err(ScreenShareError::NoControlRequest),
        "a locked screen cannot start control from a cancelled request"
    );
}

#[tokio::test(start_paused = true)]
async fn every_participant_sees_who_controls() {
    let (sharer, _) = Node::new_controlled(0, relay(WIDE_UPLOAD));
    let (first, _) = Node::new_controlled(1, relay(WIDE_UPLOAD));
    let (second, _) = Node::new_controlled(2, relay(WIDE_UPLOAD));
    mesh(&[&sharer, &first, &second]);
    let (_generation, encoder) = go_live(&sharer, 2_000).await;
    let mut first_watch = keeping_up(first.watch(&sharer).await);
    let mut second_watch = keeping_up(second.watch(&sharer).await);
    let _ = next_control(&mut first_watch).await;
    let _ = next_control(&mut second_watch).await;

    first.runtime.request_control(first_watch.id).await.unwrap();
    until_encoder(&encoder, |encoder| {
        last_controls(encoder).is_some_and(|controls| controls.requests == [first.peer])
    })
    .await;
    sharer
        .runtime
        .answer_control(TRACK, first.peer, true, false)
        .await
        .unwrap();
    assert_eq!(
        next_control(&mut first_watch).await,
        ControlStatus::Granted {
            allow_shortcuts: false
        }
    );
    // The other viewer never asked, and still hears who controls.
    assert_eq!(
        next_control(&mut second_watch).await,
        ControlStatus::Activity {
            controller: Some(first.peer)
        }
    );
    sharer
        .runtime
        .revoke_control(TRACK, first.peer)
        .await
        .unwrap();
    assert_eq!(next_control(&mut first_watch).await, ControlStatus::Revoked);
    assert_eq!(
        next_control(&mut second_watch).await,
        ControlStatus::Available
    );
}

#[tokio::test(start_paused = true)]
async fn a_source_change_ends_control() {
    let (sharer, injector, sharer_idle) = Node::new_controlled_with_idle(0, relay(WIDE_UPLOAD));
    let (viewer, _) = Node::new_controlled(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_generation, encoder) = go_live(&sharer, 2_000).await;
    let mut watch = keeping_up(viewer.watch(&sharer).await);
    let _ = next_control(&mut watch).await;
    viewer.runtime.request_control(watch.id).await.unwrap();
    until_encoder(&encoder, |encoder| {
        last_controls(encoder).is_some_and(|controls| controls.requests == [viewer.peer])
    })
    .await;
    sharer
        .runtime
        .answer_control(TRACK, viewer.peer, true, false)
        .await
        .unwrap();
    assert_eq!(
        next_control(&mut watch).await,
        ControlStatus::Granted {
            allow_shortcuts: false
        }
    );
    viewer
        .runtime
        .send_control_input(watch.id, vec![key_down(ControlKey::SHIFT.0)]);
    until_injected(&injector, 1).await;

    // A new source (None: a window, or another monitor) is a new mapping: the grant ends.
    assert!(sharer_idle.is_active());
    sharer.runtime.set_control_monitor(None);
    assert_eq!(next_control(&mut watch).await, ControlStatus::Revoked);
    assert!(!sharer_idle.is_active());
    assert!(!sharer_idle.is_active(), "the revoke uninstalled the hooks");
    until_encoder(&encoder, |encoder| {
        last_controls(encoder).is_some_and(|controls| controls.controller.is_none())
    })
    .await;
    assert!(injector.recorded().iter().any(|event| {
        event.event.kind == ControlEvent::KEY_UP && event.event.code == ControlKey::SHIFT.0
    }));
}

#[tokio::test(start_paused = true)]
async fn an_elevated_window_is_surfaced_and_nothing_more_is_injected() {
    let (sharer, injector) = Node::new_controlled(0, relay(WIDE_UPLOAD));
    let (viewer, _) = Node::new_controlled(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_generation, encoder) = go_live(&sharer, 2_000).await;
    let mut watch = keeping_up(viewer.watch(&sharer).await);
    let _ = next_control(&mut watch).await;
    viewer.runtime.request_control(watch.id).await.unwrap();
    until_encoder(&encoder, |encoder| {
        last_controls(encoder).is_some_and(|controls| controls.requests == [viewer.peer])
    })
    .await;
    sharer
        .runtime
        .answer_control(TRACK, viewer.peer, true, false)
        .await
        .unwrap();
    assert_eq!(
        next_control(&mut watch).await,
        ControlStatus::Granted {
            allow_shortcuts: false
        }
    );
    *lock(&injector.fail) = Some(super::super::InjectError::Elevated);
    viewer
        .runtime
        .send_control_input(watch.id, vec![key_down(ControlKey::SHIFT.0)]);
    until_encoder(&encoder, |encoder| {
        lock(&encoder.log)
            .control_blocked
            .contains(&ControlBlocked::Elevated)
    })
    .await;
    assert!(injector.recorded().is_empty());
    // The next batch after the refusal is taken again (the guard stopped,
    // it did not end the grant).
    *lock(&injector.fail) = None;
    viewer
        .runtime
        .send_control_input(watch.id, vec![key_down(ControlKey::SHIFT.0)]);
    until_injected(&injector, 1).await;
}

async fn until_injected(injector: &super::super::FakeInjector, count: usize) {
    let deadline = Instant::now() + BOUND;
    while injector.recorded().len() < count {
        if Instant::now() >= deadline {
            panic!(
                "injected {} events, wanted {count}",
                injector.recorded().len()
            );
        }
        sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_permission_given_while_a_request_waits_reaches_the_sharer() {
    let (sharer, injector, _) = Node::new_controlled_with_idle(0, relay(WIDE_UPLOAD));
    let (viewer, _) = Node::new_controlled(1, relay(WIDE_UPLOAD));
    *lock(&injector.availability) = ControlAvailability::Accessibility;
    connect(&sharer, &viewer);
    let (_generation, encoder) = go_live(&sharer, 2_000).await;
    let mut watch = keeping_up(viewer.watch(&sharer).await);
    let _ = next_control(&mut watch).await;
    viewer.runtime.request_control(watch.id).await.unwrap();
    until_encoder(&encoder, |encoder| {
        lock(&encoder.log)
            .controls
            .last()
            .is_some_and(|(controls, availability)| {
                controls.requests == [viewer.peer]
                    && *availability == ControlAvailability::Accessibility
            })
    })
    .await;
    // The person allows Yappers in System Settings: no new event comes from
    // a peer, and the page still learns that a grant can start.
    *lock(&injector.availability) = ControlAvailability::Ready;
    until_encoder(&encoder, |encoder| {
        lock(&encoder.log)
            .controls
            .last()
            .is_some_and(|(controls, availability)| {
                controls.requests == [viewer.peer] && *availability == ControlAvailability::Ready
            })
    })
    .await;
}
