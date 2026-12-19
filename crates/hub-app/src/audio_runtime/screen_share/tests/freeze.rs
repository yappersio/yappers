//! A watched picture never stands still for good: whatever was lost, the
//! watch comes back to a keyframe on its own (owner finding #90: a viewer's
//! stream froze when the shared screen changed a lot, and only watching
//! again brought it back).

use super::*;

/// How many keyframes `viewer` asked `sharer` for.
fn keyframe_requests(viewer: &Node, sharer: &Node) -> usize {
    viewer
        .end_to(sharer)
        .sent_controls()
        .iter()
        .filter(|control| matches!(control, StreamControl::KeyframeRequest { .. }))
        .count()
}

/// Whether `sharer` told `viewer` its link skips to a keyframe.
fn lane_skipped(sharer: &Node, viewer: &Node) -> bool {
    sharer
        .end_to(viewer)
        .sent_controls()
        .iter()
        .any(|control| matches!(control, StreamControl::CatchingUp { .. }))
}

/// The newest frame among the events that wait.
fn newest_waiting(watch: &mut WatchSession) -> Option<u64> {
    let mut newest = None;
    while let Ok(event) = watch.events.try_recv() {
        if let ViewerEvent::Frame(frame) = event {
            newest = newest.max(Some(frame.sequence));
        }
    }
    newest
}

/// The owner's freeze. A burst fills a viewer's lane, which then drops every
/// frame up to a keyframe. The viewer gets nothing, so it has nothing to ask
/// by: the sharer has to ask its own encoder, at once.
#[tokio::test(start_paused = true)]
async fn a_lane_that_skips_gets_its_keyframe_without_the_viewer_asking() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_, encoder) = go_live(&sharer, 50_000).await;
    let mut watch = keeping_up(viewer.watch(&sharer).await);
    next_frame(&mut watch).await;
    // Past the join's keyframe and the limit of one a second.
    sleep(Duration::from_secs(2)).await;
    let last = newest_waiting(&mut watch).expect("frames flow");
    let wanted = encoder.keyframes_wanted();
    let asked = keyframe_requests(&viewer, &sharer);

    sharer.end_to(&viewer).set_flow(Flow::Blocked);
    timeout(BOUND, async {
        while !lane_skipped(&sharer, &viewer) {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the lane fills and skips");
    sharer.end_to(&viewer).set_flow(Flow::Open);

    let back = timeout(
        Duration::from_millis(1_200),
        keyframe_after(&mut watch, last),
    )
    .await
    .expect("the picture is back within about a second");
    assert!(back.sequence > last);
    assert!(encoder.keyframes_wanted() > wanted);
    assert_eq!(
        keyframe_requests(&viewer, &sharer),
        asked,
        "the sharer knew first: no viewer had to notice the silence"
    );
    in_order(&mut watch, 10).await;
}

/// The sharer numbers its frames on while a watch gets none. An outage of
/// more than 256 of them left the watch refusing every later frame, the
/// keyframes it asked for among them.
#[tokio::test(start_paused = true)]
async fn a_watch_comes_back_after_a_long_outage() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_, _encoder) = go_live(&sharer, 1_000).await;
    let mut watch = keeping_up(viewer.watch(&sharer).await);
    next_frame(&mut watch).await;

    sharer.end_to(&viewer).set_flow(Flow::Stalled);
    sleep(Duration::from_secs(12)).await;
    let last = newest_waiting(&mut watch).unwrap_or(0);
    sharer.end_to(&viewer).set_flow(Flow::Open);

    let back = timeout(Duration::from_secs(5), keyframe_after(&mut watch, last))
        .await
        .expect("the picture is back soon after the path is");
    assert!(back.sequence > last + 256, "a long outage");
    in_order(&mut watch, 10).await;
}

#[tokio::test(start_paused = true)]
async fn a_stage_hidden_for_long_shows_again_from_a_keyframe() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_, _encoder) = go_live(&sharer, 1_000).await;
    let mut watch = keeping_up(viewer.watch(&sharer).await);
    next_frame(&mut watch).await;
    let ask = |encoding| WatchAsk {
        encoding,
        ..WatchAsk::MAIN
    };
    viewer
        .runtime
        .set_watch_ask(watch.id, ask(None))
        .await
        .expect("the video pauses");
    sleep(Duration::from_secs(12)).await;
    let last = newest_waiting(&mut watch).unwrap_or(0);
    viewer
        .runtime
        .set_watch_ask(watch.id, WatchAsk::MAIN)
        .await
        .expect("the video resumes");
    let back = timeout(Duration::from_secs(2), next_frame(&mut watch))
        .await
        .expect("the stage shows the stream again");
    assert!(back.keyframe && back.sequence > last + 256);
    in_order(&mut watch, 10).await;
}
