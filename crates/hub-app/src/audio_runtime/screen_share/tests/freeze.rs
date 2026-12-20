//! A watched picture never stands still for good: whatever was lost, the
//! watch comes back to a keyframe on its own (owner finding #90: a viewer's
//! stream froze when the shared screen changed a lot, and only watching
//! again brought it back).

use hub_core::video_media::StreamReport;

use super::{super::ShareSession, *};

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

/// A viewer whose application stopped reading locked itself out the same
/// way, and then reported no frame received at all. The sharer took that for
/// an upload that carries nothing, lowered its estimate every second and put
/// another viewer, who was fine, out as "full" within half a minute.
#[tokio::test(start_paused = true)]
async fn a_viewer_that_stops_reading_costs_no_other_viewer_its_place() {
    let sharer = Node::new(0, relay(3_000_000));
    let stuck = Node::new(1, relay(WIDE_UPLOAD));
    let other = Node::new(2, relay(WIDE_UPLOAD));
    connect(&sharer, &stuck);
    connect(&sharer, &other);
    let share = sharer
        .runtime
        .start(camera_settings(false))
        .await
        .expect("the camera starts");
    let _encoder = Encoder::start(&sharer, share.events, 15, 1_000);
    let mut stuck_watch = stuck.watch_track(&sharer, TrackKind::CAMERA).await;
    next_frame(&mut stuck_watch).await;
    let mut other_watch = other.watch_track(&sharer, TrackKind::CAMERA).await;
    let start = Instant::now();
    let mut frames = 0;
    while start.elapsed() < Duration::from_secs(120) {
        // An end, or half a minute without a frame, fails here.
        next_frame(&mut other_watch).await;
        frames += 1;
    }
    assert!(frames > 1_500, "{frames} frames in two minutes at 15 fps");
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

/// A late frame lets every frame that waited for it go at once, up to a
/// second of them. The application's queue has room for them all, so a frame
/// that was only late never costs the viewer a keyframe.
#[tokio::test(start_paused = true)]
async fn a_second_of_frames_at_once_fits_the_applications_queue() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (share, mut watch) = watched_by_hand(&sharer, &viewer).await;
    push_screen(&sharer, 0, true).await;
    for index in 1..60 {
        push_screen(&sharer, index, false).await;
    }
    sleep(Duration::from_millis(100)).await;
    let mut read = 0;
    while let Ok(event) = watch.events.try_recv() {
        if matches!(event, ViewerEvent::Frame(_)) {
            read += 1;
        }
    }
    assert_eq!(read, 60, "none of them was skipped");
    assert_eq!(keyframe_requests(&viewer, &sharer), 0);
    drop(share);
}

/// `sharer` is live with no encoder behind it and `viewer` watches it,
/// reading only when the test does.
async fn watched_by_hand(sharer: &Node, viewer: &Node) -> (ShareSession, WatchSession) {
    let share = sharer
        .runtime
        .start(settings(AudioCodecProfile::H264_ANNEXB))
        .await
        .expect("the share starts");
    let watch = viewer.watch(sharer).await;
    until_state(sharer, |state| placed_in(state, viewer, None, 1)).await;
    // The placement reaches the viewer before the first frame does.
    sleep(Duration::from_millis(50)).await;
    (share, watch)
}

/// One small screen frame, pushed by hand, and a moment for the hub.
async fn push_screen(sharer: &Node, index: u64, keyframe: bool) {
    push_sized(sharer, index, keyframe, 500).await;
}

async fn push_sized(sharer: &Node, index: u64, keyframe: bool, bytes: usize) {
    let pushed = sharer.runtime.push_frame(EncodedVideoFrame {
        track: TRACK,
        encoding: 0,
        temporal: 0,
        keyframe,
        capture_timestamp_us: 1 + index * 10_000,
        capture_unix_us: 0,
        codec: AudioCodecProfile::H264_ANNEXB,
        payload: vec![0x5a; bytes],
    });
    assert!(matches!(pushed, Ok(PushOutcome::Accepted)));
    sleep(Duration::from_millis(10)).await;
}

/// Reads what `share` told its encoder; `aims` keeps the newest targets.
fn read_targets(share: &mut ShareSession, aims: &mut Option<EncoderTargets>) {
    while let Ok(event) = share.events.try_recv() {
        if let SharerEvent::Targets(targets) = event {
            *aims = Some(targets);
        }
    }
}

/// The owner's log of 2026-12-19: every skipped lane took the share from
/// 1080p30 to a 720p15 aim within three seconds and held it there, although
/// the path was free again. The frames a lane turns back while it waits for
/// its keyframe never met the path.
#[tokio::test(start_paused = true)]
async fn a_lane_that_waits_for_its_keyframe_takes_no_frame_rate_from_the_share() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (mut share, watch) = watched_by_hand(&sharer, &viewer).await;
    let mut watch = keeping_up(watch);
    let mut aims = None;
    let mut index = 0;
    push_screen(&sharer, index, true).await;
    // Long enough to climb off the bitrate's floor.
    for _ in 0..500 {
        index += 1;
        push_screen(&sharer, index, false).await;
    }
    read_targets(&mut share, &mut aims);

    // One burst the path did not take.
    sharer.end_to(&viewer).set_flow(Flow::Blocked);
    for _ in 0..100 {
        if lane_skipped(&sharer, &viewer) {
            break;
        }
        index += 1;
        push_sized(&sharer, index, false, 50_000).await;
    }
    assert!(lane_skipped(&sharer, &viewer), "the lane fills and skips");
    sharer.end_to(&viewer).set_flow(Flow::Open);
    // An encoder that is slow to make the keyframe.
    for _ in 0..1_000 {
        index += 1;
        push_screen(&sharer, index, false).await;
    }
    read_targets(&mut share, &mut aims);
    let held = aims.expect("the share aims its encoder");
    assert_eq!(
        (held.fps, held.resolution),
        (30, ShareResolution::P1080),
        "one burst costs bitrate, not the frame rate or the size"
    );

    newest_waiting(&mut watch);
    push_screen(&sharer, index + 1, true).await;
    assert!(next_frame(&mut watch).await.keyframe);
}

/// A viewer that joins within a second of another's keyframe waits for the
/// next one. That is no slow connection either.
#[tokio::test(start_paused = true)]
async fn a_viewer_that_waits_for_its_first_keyframe_lowers_nothing() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let first = Node::new(1, relay(WIDE_UPLOAD));
    let second = Node::new(2, relay(WIDE_UPLOAD));
    mesh(&[&sharer, &first, &second]);
    let (_, encoder) = go_live(&sharer, 1_000).await;
    let mut first_watch = keeping_up(first.watch(&sharer).await);
    next_frame(&mut first_watch).await;
    let before = encoder.bitrate().expect("the share aims its encoder");
    let mut second_watch = keeping_up(second.watch(&sharer).await);
    assert!(next_frame(&mut second_watch).await.keyframe);
    sleep(Duration::from_secs(3)).await;
    assert!(
        !encoder.noticed(SharerNotice::PathPressure),
        "nobody's connection is slow"
    );
    assert!(encoder.bitrate().is_some_and(|bitrate| bitrate >= before));
    assert_eq!(encoder.resolution(), Some(ShareResolution::P1080));
}

/// The application stops reading while the screen moves, then catches up on
/// a screen that stands still. No frame comes to notice it by, and the last
/// picture is the one it missed.
#[tokio::test(start_paused = true)]
async fn an_application_that_catches_up_on_a_still_screen_gets_the_last_picture() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (share, mut watch) = watched_by_hand(&sharer, &viewer).await;
    push_screen(&sharer, 0, true).await;
    for index in 1..200 {
        push_screen(&sharer, index, false).await;
    }
    sleep(Duration::from_millis(500)).await;
    assert_eq!(
        keyframe_requests(&viewer, &sharer),
        0,
        "an application that is stuck costs the publisher no keyframes"
    );

    newest_waiting(&mut watch);
    timeout(Duration::from_secs(3), async {
        while keyframe_requests(&viewer, &sharer) == 0 {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the application reads again: the watch asks for the picture");
    push_screen(&sharer, 200, true).await;
    assert!(next_frame(&mut watch).await.keyframe);
    drop(share);
}

/// A watch whose publisher, and the relay that may feed it, the test plays.
struct HandFed {
    viewer: Node,
    sharer: RawPeer,
    to_sharer: RawLink,
    /// The relay and its link; without one the publisher feeds the watch.
    relay: Option<(RawPeer, RawLink)>,
    sealer: VideoSealer,
    watch: WatchSession,
}

impl HandFed {
    const GENERATION: u64 = 79;

    async fn new(relayed: bool) -> Self {
        let viewer = Node::new(1, relay(WIDE_UPLOAD));
        let sharer = RawPeer::new(0);
        let mut to_sharer = connect_raw(&viewer, &sharer);
        let relay = relayed.then(|| {
            let peer = RawPeer::new(2);
            let link = connect_raw(&viewer, &peer);
            (peer, link)
        });
        let watch = viewer
            .runtime
            .watch(sharer.peer, TRACK, both(), WatchAsk::MAIN)
            .await
            .unwrap();
        assert!(matches!(
            to_sharer.next_control().await,
            StreamControl::Subscribe { .. }
        ));
        to_sharer
            .inbox
            .deliver(info_control(TRACK, stream_info(Self::GENERATION, false)));
        to_sharer.inbox.deliver(parent_control(
            TRACK,
            StreamParent {
                generation: Self::GENERATION,
                parent: relay.as_ref().map(|(peer, _)| peer.peer),
                depth: if relayed { 2 } else { 1 },
            },
        ));
        let (feeder, link) = match &relay {
            Some((peer, link)) => (peer, link),
            None => (&sharer, &to_sharer),
        };
        let keys = LinkKeys {
            local_device: Arc::clone(&feeder.device),
            local_account_id: feeder.peer.account_id,
            peer: viewer.carrier_peer(),
            session_id: link.end.session,
            room_id: ROOM,
            channel_id: CHANNEL,
        };
        let (sealer, grant) = VideoSealer::new(keys, 1, runtime_time_ms().unwrap()).unwrap();
        link.inbox.deliver_video_key(grant);
        Self {
            viewer,
            sharer,
            to_sharer,
            relay,
            sealer,
            watch: keeping_up(watch),
        }
    }

    /// Sends one frame the publisher signed over the link that feeds the
    /// watch.
    async fn send(&mut self, sequence: u64, keyframe: bool) {
        let frame = ShareFrame::sign(
            &self.sharer.device,
            (ROOM, CHANNEL),
            TRACK,
            Self::GENERATION,
            0,
            0,
            sequence,
            if keyframe { sequence } else { sequence - 1 },
            EncodedVideoFrame {
                track: TRACK,
                encoding: 0,
                temporal: 0,
                keyframe,
                capture_timestamp_us: 1 + sequence * 33_333,
                capture_unix_us: 0,
                codec: AudioCodecProfile::H264_ANNEXB,
                payload: vec![0x33; 100],
            },
        )
        .unwrap();
        let sealed = self.sealer.seal(&frame, Instant::now()).unwrap();
        let link = self.relay.as_ref().map_or(&self.to_sharer, |(_, link)| link);
        link.send_frame(&sealed).await;
    }

    /// The publisher says `sequence` is its newest frame.
    fn progress(&self, sequence: u64) {
        self.to_sharer.inbox.deliver(progress_control(
            TRACK,
            StreamProgress {
                generation: Self::GENERATION,
                encoding: 0,
                sequence,
            },
        ));
    }
}

/// A relay that passes frames on is not stalled, so the watch keeps it. The
/// keyframe the watch asked for was lost: it asks again.
#[tokio::test(start_paused = true)]
async fn a_relay_fed_watch_asks_again_while_no_keyframe_comes() {
    let mut fed = HandFed::new(true).await;
    fed.send(0, true).await;
    assert_eq!(next_frame(&mut fed.watch).await.sequence, 0);

    // Frame 1 never comes, and neither does the keyframe asked for it.
    for sequence in 2..62 {
        fed.send(sequence, false).await;
        if sequence % 10 == 0 {
            // One the viewer has: the relay is not behind.
            fed.progress(sequence - 1);
        }
        sleep(Duration::from_millis(100)).await;
    }
    let status = fed
        .viewer
        .runtime
        .watch_status(fed.watch.id)
        .await
        .unwrap();
    let relay = fed.relay.as_ref().unwrap().0.peer;
    assert_eq!(status.parent, Some(WatchParent::Relay(relay)));
    let mut requests = 0;
    while let Ok(control) = fed.to_sharer.controls.try_recv() {
        match control {
            StreamControl::KeyframeRequest { .. } => requests += 1,
            StreamControl::Reparent { .. } => panic!("a relay that passes frames on stays"),
            _ => {}
        }
    }
    assert!(
        (2..=4).contains(&requests),
        "{requests} requests in six seconds"
    );

    fed.send(62, true).await;
    assert_eq!(next_frame(&mut fed.watch).await.sequence, 62);
}

/// A keyframe its own followers overtook does not advance the stream, but it
/// ends the repair. Left running, the old repair's deadline ended the watch
/// at the next lost frame, however much later.
#[tokio::test(start_paused = true)]
async fn a_recovered_watch_has_its_whole_repair_time_again() {
    for relayed in [true, false] {
        let mut fed = HandFed::new(relayed).await;
        fed.send(0, true).await;
        assert_eq!(next_frame(&mut fed.watch).await.sequence, 0);
        // Frame 1 is lost, and the watch asks until a keyframe comes.
        for sequence in 2..10 {
            fed.send(sequence, false).await;
            fed.progress(sequence - 1);
            sleep(Duration::from_millis(500)).await;
        }
        fed.send(11, false).await;
        sleep(Duration::from_millis(50)).await;
        fed.send(10, true).await;
        assert_eq!(next_frame(&mut fed.watch).await.sequence, 10);
        assert_eq!(next_frame(&mut fed.watch).await.sequence, 11);

        // The screen stands still for longer than one repair may take, then
        // one frame is lost.
        sleep(Duration::from_secs(31)).await;
        fed.progress(12);
        sleep(Duration::from_secs(3)).await;
        assert!(
            fed.viewer
                .runtime
                .watch_status(fed.watch.id)
                .await
                .is_ok(),
            "the watch repairs the new loss (relayed: {relayed})"
        );
    }
}

/// Two frames overtake the keyframe they need and decode after it. The
/// publisher reads a skip as a viewer in trouble and lowers the quality.
#[tokio::test(start_paused = true)]
async fn frames_that_decode_after_all_are_no_skip() {
    let mut fed = HandFed::new(false).await;
    fed.send(1, false).await;
    fed.send(2, false).await;
    sleep(Duration::from_millis(20)).await;
    fed.send(0, true).await;
    for sequence in 0..3 {
        assert_eq!(next_frame(&mut fed.watch).await.sequence, sequence);
    }
    sleep(Duration::from_secs(2)).await;
    let mut received = 0;
    while let Ok(control) = fed.to_sharer.controls.try_recv() {
        if let StreamControl::Report { report, .. } = control {
            assert_eq!(report.skipped_frames, 0);
            received += report.received_frames;
        }
    }
    assert_eq!(received, 3);
    let status = fed
        .viewer
        .runtime
        .watch_status(fed.watch.id)
        .await
        .unwrap();
    assert_eq!(status.totals.skipped_frames, 0);
}

/// A 0.0.2 viewer that fell more than 256 frames behind refuses every later
/// frame and says "nothing received" each second, for good. That is its own
/// trouble: whoever else watches keeps a place, and who comes later gets one.
#[tokio::test(start_paused = true)]
async fn an_old_viewer_that_reports_nothing_received_costs_no_other_its_place() {
    for head_start in [Duration::ZERO, Duration::from_secs(60)] {
        let sharer = Node::new(0, relay(3_000_000));
        let old = RawPeer::new(1);
        let healthy = Node::new(2, relay(WIDE_UPLOAD));
        let to_old = connect_raw(&sharer, &old);
        connect(&sharer, &healthy);
        let share = sharer
            .runtime
            .start(camera_settings(false))
            .await
            .expect("the camera starts");
        let generation = share.generation;
        let _encoder = Encoder::start(&sharer, share.events, 15, 1_000);
        to_old.inbox.deliver(subscribe_control(TrackKind::CAMERA));
        until_state(&sharer, |state| {
            state
                .live
                .get(&TrackKind::CAMERA)
                .is_some_and(|live| live.viewers.iter().any(|viewer| viewer.peer == old.peer))
        })
        .await;
        tokio::spawn(async move {
            loop {
                sleep(Duration::from_secs(1)).await;
                to_old.inbox.deliver(StreamControl::Report {
                    track: TrackKind::CAMERA,
                    report: StreamReport {
                        generation,
                        encoding: 0,
                        interval_ms: 1_000,
                        received_frames: 0,
                        skipped_frames: 0,
                        late_frames: 0,
                        decoder_queue: 0,
                        decoded_frames: 0,
                        received_bytes: 0,
                        delay_ms: 0,
                        frozen_ms: 0,
                        ext: Default::default(),
                    },
                });
            }
        });
        sleep(head_start).await;
        let mut watch = healthy.watch_track(&sharer, TrackKind::CAMERA).await;
        let start = Instant::now();
        let mut frames = 0;
        while start.elapsed() < Duration::from_secs(120) {
            // An end, or half a minute without a frame, fails here.
            next_frame(&mut watch).await;
            frames += 1;
        }
        assert!(
            frames > 1_500,
            "{frames} frames in two minutes at 15 fps, {head_start:?} after the old viewer"
        );
    }
}

/// What the page's watchdog asks the host: a picture that stands still with
/// the screen is no freeze, one the sharer went past is.
#[tokio::test(start_paused = true)]
async fn a_watch_is_behind_only_while_the_sharer_went_past_it() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (share, mut watch) = watched_by_hand(&sharer, &viewer).await;
    let id = watch.id;
    let behind = || async { viewer.runtime.watch_status(id).await.unwrap().behind };
    assert!(!behind().await, "nothing was sent yet");
    push_screen(&sharer, 0, true).await;
    push_screen(&sharer, 1, false).await;
    newest_waiting(&mut watch);
    sleep(Duration::from_secs(3)).await;
    assert!(!behind().await, "a still screen");

    sharer.end_to(&viewer).set_flow(Flow::Stalled);
    push_screen(&sharer, 2, false).await;
    sleep(Duration::from_millis(1_500)).await;
    assert!(behind().await, "the sharer sent a frame that never came");
    viewer
        .runtime
        .set_watch_ask(
            id,
            WatchAsk {
                encoding: None,
                ..WatchAsk::MAIN
            },
        )
        .await
        .expect("the video pauses");
    assert!(!behind().await, "a hidden stage waits for nothing");
    drop(share);
}
