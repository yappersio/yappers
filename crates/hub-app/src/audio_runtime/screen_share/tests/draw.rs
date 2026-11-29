//! Drawing on a shared screen between hubs: the request and its answer, the
//! relay of an allowed drawer's strokes, a revoke, and a peer without a grant.

use hub_core::video_media::{DrawPoint, DrawStroke};

use super::super::{DrawStatus, StrokeInput};
use super::*;

fn line(stroke: u32, end: bool) -> StrokeInput {
    StrokeInput {
        stroke,
        width: 4,
        end,
        points: vec![DrawPoint { x: 100, y: 200 }, DrawPoint { x: 300, y: 400 }],
    }
}

/// The next draw event `watch` gets: its own drawing's status or a stroke.
async fn next_draw(watch: &mut WatchSession) -> ViewerEvent {
    loop {
        let event = next_event(watch).await;
        if matches!(
            event,
            ViewerEvent::Draw(_) | ViewerEvent::Stroke(_) | ViewerEvent::Ended(_)
        ) {
            return event;
        }
    }
}

fn requests(encoder: &Encoder) -> Vec<StreamPeer> {
    lock(&encoder.log)
        .drawers
        .last()
        .map(|drawers| drawers.requests.clone())
        .unwrap_or_default()
}

fn drawing(encoder: &Encoder) -> Vec<(StreamPeer, u8)> {
    lock(&encoder.log)
        .drawers
        .last()
        .map(|drawers| drawers.drawing.clone())
        .unwrap_or_default()
}

#[tokio::test(start_paused = true)]
async fn an_allowed_viewer_draws_for_the_sharer_and_every_other_viewer_until_revoked() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let drawer = Node::new(1, relay(WIDE_UPLOAD));
    let other = Node::new(2, relay(WIDE_UPLOAD));
    mesh(&[&sharer, &drawer, &other]);
    let (_generation, encoder) = go_live(&sharer, 2_000).await;
    let mut drawer_watch = keeping_up(drawer.watch(&sharer).await);
    let mut other_watch = keeping_up(other.watch(&sharer).await);
    next_frame(&mut drawer_watch).await;
    next_frame(&mut other_watch).await;

    // Nothing is drawn before an answer.
    drawer.runtime.send_stroke(drawer_watch.id, line(1, true));
    drawer.runtime.request_draw(drawer_watch.id).await.unwrap();
    // Asking again while asked sends nothing more.
    drawer.runtime.request_draw(drawer_watch.id).await.unwrap();
    until_encoder(&encoder, |encoder| requests(encoder) == [drawer.peer]).await;
    assert!(lock(&encoder.log).strokes.is_empty());
    assert_eq!(lock(&encoder.log).drawers.len(), 1);

    sharer
        .runtime
        .answer_draw(TRACK, drawer.peer, true)
        .await
        .unwrap();
    assert_eq!(
        next_draw(&mut drawer_watch).await,
        ViewerEvent::Draw(DrawStatus::Granted { color: 0 })
    );
    until_encoder(&encoder, |encoder| drawing(encoder) == [(drawer.peer, 0)]).await;

    drawer.runtime.send_stroke(drawer_watch.id, line(1, false));
    drawer.runtime.send_stroke(drawer_watch.id, line(1, true));
    until_encoder(&encoder, |encoder| lock(&encoder.log).strokes.len() == 2).await;
    let shown = lock(&encoder.log).strokes[0].clone();
    assert_eq!(
        (shown.drawer, shown.color, shown.stroke),
        (drawer.peer, 0, 1)
    );
    for end in [false, true] {
        match next_draw(&mut other_watch).await {
            ViewerEvent::Stroke(stroke) => {
                assert_eq!(
                    (stroke.drawer, stroke.color, stroke.end),
                    (drawer.peer, 0, end)
                );
                assert_eq!(stroke.points.len(), 2);
            }
            other => panic!("a relayed stroke, not {other:?}"),
        }
    }

    sharer
        .runtime
        .revoke_draw(TRACK, drawer.peer)
        .await
        .unwrap();
    assert_eq!(
        next_draw(&mut drawer_watch).await,
        ViewerEvent::Draw(DrawStatus::Revoked)
    );
    // The drawer never got its own strokes back, and draws no more.
    drawer.runtime.send_stroke(drawer_watch.id, line(2, true));
    sleep(Duration::from_secs(2)).await;
    assert_eq!(lock(&encoder.log).strokes.len(), 2);
    // A revoked viewer rests before it may ask again.
    assert_eq!(
        drawer.runtime.request_draw(drawer_watch.id).await,
        Err(ScreenShareError::DrawTooSoon)
    );

    // Stopping the share ends every grant with it.
    sharer.runtime.stop(TRACK, ShareEnd::Stopped).await.unwrap();
    assert!(matches!(
        next_draw(&mut other_watch).await,
        ViewerEvent::Ended(WatchEnd::StreamEnded)
    ));
}

#[tokio::test(start_paused = true)]
async fn a_declined_or_unanswered_request_is_a_no_and_the_viewer_hears_it() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_generation, encoder) = go_live(&sharer, 2_000).await;
    let mut watch = keeping_up(viewer.watch(&sharer).await);
    next_frame(&mut watch).await;

    viewer.runtime.request_draw(watch.id).await.unwrap();
    until_encoder(&encoder, |encoder| requests(encoder) == [viewer.peer]).await;
    sharer
        .runtime
        .answer_draw(TRACK, viewer.peer, false)
        .await
        .unwrap();
    assert_eq!(
        next_draw(&mut watch).await,
        ViewerEvent::Draw(DrawStatus::Declined)
    );
    assert_eq!(
        sharer.runtime.answer_draw(TRACK, viewer.peer, true).await,
        Err(ScreenShareError::NoDrawRequest)
    );

    sleep(super::super::draw::ASK_AGAIN_AFTER).await;
    viewer.runtime.request_draw(watch.id).await.unwrap();
    until_encoder(&encoder, |encoder| requests(encoder) == [viewer.peer]).await;
    // Nobody answers: the request expires on both sides.
    assert_eq!(
        next_draw(&mut watch).await,
        ViewerEvent::Draw(DrawStatus::Expired)
    );
    until_encoder(&encoder, |encoder| requests(encoder).is_empty()).await;
}

#[tokio::test(start_paused = true)]
async fn strokes_from_a_peer_without_a_grant_are_dropped_and_never_relayed() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let other = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &other);
    let raw = RawPeer::new(2);
    let mut link = connect_raw(&sharer, &raw);
    let (generation, encoder) = go_live(&sharer, 2_000).await;
    let mut other_watch = keeping_up(other.watch(&sharer).await);
    next_frame(&mut other_watch).await;
    link.inbox.deliver(subscribe_control(TRACK));
    until_state(&sharer, |state| {
        state
            .live
            .get(&TRACK)
            .is_some_and(|live| live.viewers.iter().any(|viewer| viewer.peer == raw.peer))
    })
    .await;
    while !matches!(link.next_control().await, StreamControl::Info { .. }) {}

    let stroke = DrawStroke {
        generation,
        stroke: 1,
        width: 4,
        end: true,
        points: hub_core::bounded::BoundedVec::new(vec![DrawPoint { x: 1, y: 1 }]).unwrap(),
    };
    link.inbox.deliver(StreamControl::DrawStroke {
        track: TRACK,
        stroke: stroke.clone(),
    });
    // No grant: the sharer neither shows nor relays it.
    sleep(Duration::from_secs(2)).await;
    assert!(lock(&encoder.log).strokes.is_empty());
    assert!(lock(&encoder.log).drawers.is_empty());

    // Its request is shown, and only an allowed stroke goes through.
    link.inbox.deliver(StreamControl::DrawRequest {
        track: TRACK,
        generation,
    });
    until_encoder(&encoder, |encoder| requests(encoder) == [raw.peer]).await;
    link.inbox.deliver(StreamControl::DrawStroke {
        track: TRACK,
        stroke: stroke.clone(),
    });
    sleep(Duration::from_secs(1)).await;
    assert!(lock(&encoder.log).strokes.is_empty());
    sharer
        .runtime
        .answer_draw(TRACK, raw.peer, true)
        .await
        .unwrap();
    link.inbox.deliver(StreamControl::DrawStroke {
        track: TRACK,
        stroke,
    });
    until_encoder(&encoder, |encoder| lock(&encoder.log).strokes.len() == 1).await;
    match next_draw(&mut other_watch).await {
        ViewerEvent::Stroke(shown) => assert_eq!(shown.drawer, raw.peer),
        other => panic!("a relayed stroke, not {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn a_relayed_viewer_sees_the_drawers_strokes_through_its_parent() {
    let sharer = Node::new(0, relay(NARROW_UPLOAD));
    let drawer = Node::new(1, relay(WIDE_UPLOAD));
    let relayed = Node::new(2, relay(WIDE_UPLOAD));
    mesh(&[&sharer, &drawer, &relayed]);
    let (_generation, encoder) = go_live(&sharer, 1_000).await;
    let mut drawer_watch = keeping_up(drawer.watch(&sharer).await);
    next_frame(&mut drawer_watch).await;
    sleep(Duration::from_secs(3)).await;
    let mut relayed_watch = keeping_up(relayed.watch(&sharer).await);
    next_frame(&mut relayed_watch).await;
    until_state(&sharer, |state| {
        placed_in(state, &relayed, Some(&drawer), 2)
    })
    .await;

    drawer.runtime.request_draw(drawer_watch.id).await.unwrap();
    until_encoder(&encoder, |encoder| requests(encoder) == [drawer.peer]).await;
    sharer
        .runtime
        .answer_draw(TRACK, drawer.peer, true)
        .await
        .unwrap();
    assert!(matches!(
        next_draw(&mut drawer_watch).await,
        ViewerEvent::Draw(DrawStatus::Granted { .. })
    ));
    drawer.runtime.send_stroke(drawer_watch.id, line(1, true));
    // The sharer relays to its own child, the drawer, which forwards it down
    // the tree verbatim and does not show its own stroke again.
    match next_draw(&mut relayed_watch).await {
        ViewerEvent::Stroke(stroke) => {
            assert_eq!(
                (stroke.drawer, stroke.stroke, stroke.end),
                (drawer.peer, 1, true)
            );
        }
        other => panic!("a relayed stroke, not {other:?}"),
    }
    sleep(Duration::from_secs(1)).await;
    while let Ok(event) = drawer_watch.events.try_recv() {
        assert!(!matches!(event, ViewerEvent::Stroke(_)), "{event:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_forged_or_altered_relay_is_dropped_and_never_forwarded() {
    use hub_core::{
        bounded::BoundedVec,
        video_media::{ChildAction, DrawRelay, DrawRelayOrigin},
    };
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    let sharer = RawPeer::new(0);
    let parent = RawPeer::new(2);
    let child = RawPeer::new(3);
    let stranger = RawPeer::new(4);
    let mut to_sharer = connect_raw(&viewer, &sharer);
    let to_parent = connect_raw(&viewer, &parent);
    let mut to_child = connect_raw(&viewer, &child);
    let to_stranger = connect_raw(&viewer, &stranger);
    let mut watch = keeping_up(
        viewer
            .runtime
            .watch(sharer.peer, TrackKind::SCREEN, both(), WatchAsk::MAIN)
            .await
            .unwrap(),
    );
    assert!(matches!(
        to_sharer.next_control().await,
        StreamControl::Subscribe { .. }
    ));
    let generation = 79;
    to_sharer
        .inbox
        .deliver(info_control(TRACK, stream_info(generation, false)));
    to_sharer.inbox.deliver(parent_control(
        TRACK,
        StreamParent {
            generation,
            parent: Some(parent.peer),
            depth: 2,
        },
    ));
    to_sharer.inbox.deliver(child_control(
        TRACK,
        StreamChild {
            generation,
            child: child.peer,
            action: ChildAction::ADD,
        },
    ));
    sleep(Duration::from_secs(1)).await;
    while to_child.controls.try_recv().is_ok() {}

    let drawer = RawPeer::new(5).peer;
    let stroke = DrawStroke {
        generation,
        stroke: 1,
        width: 4,
        end: true,
        points: BoundedVec::new(vec![DrawPoint { x: 7, y: 8 }]).unwrap(),
    };
    let origin = DrawRelayOrigin::new(
        ROOM,
        CHANNEL,
        sharer.peer.device_id,
        TRACK,
        drawer,
        2,
        stroke.clone(),
    );
    let signed = DrawRelay {
        drawer,
        color: 2,
        stroke,
        signature: sharer.device.sign_draw_relay(&origin).unwrap(),
    };
    let relay = |relay: DrawRelay| StreamControl::DrawRelay {
        track: TRACK,
        relay,
    };
    // Altered by the parent: another colour, other points, another drawer.
    let mut other_points = signed.clone();
    other_points.stroke.points = BoundedVec::new(vec![DrawPoint { x: 1, y: 1 }]).unwrap();
    for altered in [
        DrawRelay {
            color: 3,
            ..signed.clone()
        },
        DrawRelay {
            drawer: parent.peer,
            ..signed.clone()
        },
        other_points,
    ] {
        to_parent.inbox.deliver(relay(altered));
    }
    // Forged: the parent signs with its own key.
    let forged = DrawRelay {
        signature: parent
            .device
            .sign_draw_relay(&DrawRelayOrigin {
                sharer_device_id: parent.peer.device_id,
                ..origin.clone()
            })
            .unwrap(),
        ..signed.clone()
    };
    to_parent.inbox.deliver(relay(forged));
    // A genuine relay from a link that does not feed this watch.
    to_stranger.inbox.deliver(relay(signed.clone()));
    sleep(Duration::from_secs(1)).await;
    while let Ok(event) = watch.events.try_recv() {
        assert!(!matches!(event, ViewerEvent::Stroke(_)), "{event:?}");
    }
    assert!(
        to_child.controls.try_recv().is_err(),
        "nothing was forwarded"
    );

    // The genuine relay from the parent is shown and forwarded verbatim.
    to_parent.inbox.deliver(relay(signed.clone()));
    match next_draw(&mut watch).await {
        ViewerEvent::Stroke(shown) => assert_eq!((shown.drawer, shown.color), (drawer, 2)),
        other => panic!("a relayed stroke, not {other:?}"),
    }
    loop {
        if let StreamControl::DrawRelay { relay, .. } = to_child.next_control().await {
            assert_eq!(relay, signed);
            break;
        }
    }
}

/// One relay parent feeding two watched screen shares: each share's relayed
/// strokes reach its own watch, whichever share the parent's link feeds first.
#[tokio::test(start_paused = true)]
async fn a_parent_feeding_two_watched_shares_relays_strokes_to_each() {
    use hub_core::{
        bounded::BoundedVec,
        video_media::{DrawRelay, DrawRelayOrigin},
    };
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    let first = RawPeer::new(0);
    let second = RawPeer::new(6);
    let parent = RawPeer::new(2);
    let mut to_first = connect_raw(&viewer, &first);
    let mut to_second = connect_raw(&viewer, &second);
    let to_parent = connect_raw(&viewer, &parent);
    let mut watches = Vec::new();
    let generation = 81;
    for (sharer, link) in [(&first, &mut to_first), (&second, &mut to_second)] {
        let watch = keeping_up(
            viewer
                .runtime
                .watch(sharer.peer, TrackKind::SCREEN, both(), WatchAsk::MAIN)
                .await
                .unwrap(),
        );
        assert!(matches!(
            link.next_control().await,
            StreamControl::Subscribe { .. }
        ));
        link.inbox
            .deliver(info_control(TRACK, stream_info(generation, false)));
        link.inbox.deliver(parent_control(
            TRACK,
            StreamParent {
                generation,
                parent: Some(parent.peer),
                depth: 2,
            },
        ));
        watches.push(watch);
    }
    sleep(Duration::from_secs(1)).await;
    for watch in &mut watches {
        while watch.events.try_recv().is_ok() {}
    }

    let drawer = RawPeer::new(5).peer;
    for (index, sharer) in [&first, &second].into_iter().enumerate() {
        let color = u8::try_from(index).unwrap() + 1;
        let stroke = DrawStroke {
            generation,
            stroke: 1,
            width: 4,
            end: true,
            points: BoundedVec::new(vec![DrawPoint { x: 7, y: 8 }]).unwrap(),
        };
        let origin = DrawRelayOrigin::new(
            ROOM,
            CHANNEL,
            sharer.peer.device_id,
            TRACK,
            drawer,
            color,
            stroke.clone(),
        );
        to_parent.inbox.deliver(StreamControl::DrawRelay {
            track: TRACK,
            relay: DrawRelay {
                drawer,
                color,
                stroke,
                signature: sharer.device.sign_draw_relay(&origin).unwrap(),
            },
        });
    }
    for (index, watch) in watches.iter_mut().enumerate() {
        let color = u8::try_from(index).unwrap() + 1;
        match tokio::time::timeout(Duration::from_secs(5), next_draw(watch)).await {
            Ok(ViewerEvent::Stroke(shown)) => {
                assert_eq!((shown.drawer, shown.color), (drawer, color));
            }
            other => panic!("watch {index}: a relayed stroke, not {other:?}"),
        }
    }
}
