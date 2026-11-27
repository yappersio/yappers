//! What a share tells its sharer and what a watch tells its viewer, on the
//! way to the webview (T13, SS3). Each share and each watch has one task
//! that turns hub-app's events into messages for a sink -- in the app, a
//! `tauri::ipc::Channel` -- and ends with the share or watch.
//!
//! ## Flow control
//!
//! Tauri queues every large channel message until the webview fetches it, so
//! a webview that lags would grow that queue without a bound. A watch's
//! forwarder therefore lets at most [`MAX_FRAMES_IN_FLIGHT`] frames go ahead
//! of what the webview confirmed (`screen_share_ack_frames`, a running count
//! of the frames it received). Past that it stops taking events from the
//! share, whose own queue then fills; hub-app skips such a viewer to the next
//! keyframe, asks the sharer for one once the forwarder takes events again,
//! and tells the viewer it is catching up. So a stalled webview costs bounded
//! memory here, and the sharer one keyframe once it is back.

use std::sync::Arc;

use hub_app::{SharerEvent, ViewerEvent, WatchEnd};
use tokio::sync::{Notify, mpsc, watch};

use super::{
    dto::{SharerEventDto, ViewerEventDto},
    frame::FrameHeader,
};

/// How many frames may be on their way to the webview at once.
pub(crate) const MAX_FRAMES_IN_FLIGHT: u64 = 24;

/// Where a share's messages go: `false` once the webview takes no more.
pub(crate) type SharerSink = Arc<dyn Fn(SharerEventDto) -> bool + Send + Sync>;

/// A message to one subscription's viewer: an event as JSON, or a frame's
/// header and payload for the next batch (`frame.rs`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ViewerMessage {
    Event(ViewerEventDto),
    Frame(FrameHeader, Vec<u8>),
}

/// Where a subscription's messages go, with its host-made number: `false`
/// once the webview takes no more.
pub(crate) type ViewerSink = Arc<dyn Fn(u32, ViewerMessage) -> bool + Send + Sync>;

/// Why a forwarder stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ForwardEnd {
    /// The share or watch ended, and its last message was sent.
    Ended,
    /// The share or watch went away without saying so.
    Closed,
    /// The webview takes no more messages.
    SinkClosed,
    /// The viewer stopped the watch.
    Cancelled,
    /// The webview stopped confirming a camera's frames.
    Stalled,
}

/// Forwards a share's events to `sink`, up to the one that ends it.
pub(super) async fn forward_sharer_events(
    mut events: mpsc::Receiver<SharerEvent>,
    sink: &SharerSink,
) -> ForwardEnd {
    while let Some(event) = events.recv().await {
        let ends = matches!(event, SharerEvent::Ended(_));
        if !sink(SharerEventDto::of(event)) {
            return ForwardEnd::SinkClosed;
        }
        if ends {
            return ForwardEnd::Ended;
        }
    }
    ForwardEnd::Closed
}

/// The webview's running count of the frames of one watch it received.
#[derive(Clone, Debug)]
pub(crate) struct FrameAcks {
    received: watch::Sender<u64>,
}

impl FrameAcks {
    /// The count, and the forwarder's view of it.
    pub(super) fn new() -> (Self, watch::Receiver<u64>) {
        let (received, view) = watch::channel(0);
        (Self { received }, view)
    }

    /// The webview received `received` frames in all. A count that does not
    /// grow is no news.
    pub(super) fn ack(&self, received: u64) {
        self.received.send_if_modified(|count| {
            if received > *count {
                *count = received;
                true
            } else {
                false
            }
        });
    }
}

/// Resolves once fewer than [`MAX_FRAMES_IN_FLIGHT`] of the `sent` frames are
/// still on their way. A count that can no longer grow -- the watch was
/// replaced -- holds nothing back.
async fn room_for_a_frame(acked: &mut watch::Receiver<u64>, sent: u64) {
    let _ = acked
        .wait_for(|acked| sent.saturating_sub(*acked) < MAX_FRAMES_IN_FLIGHT)
        .await;
}

const CAMERA_ACK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Forwards a watch's events and frames to `sink`, up to the event that ends
/// it. `acked` is the webview's count of received frames; `cancel` stops the
/// forwarder at once, sending nothing more. `track` picks the deliberate
/// wait: a camera's frames stop waiting after [`CAMERA_ACK_TIMEOUT`], a
/// screen's wait has no limit (rule 13).
pub(super) async fn forward_viewer_events(
    subscription: u32,
    mut events: mpsc::Receiver<ViewerEvent>,
    sink: &ViewerSink,
    mut acked: watch::Receiver<u64>,
    cancel: &Notify,
    track: hub_core::video_media::TrackKind,
) -> ForwardEnd {
    let mut sent: u64 = 0;
    // The share the stream info named last: frames carry its number.
    let mut generation: Option<u64> = None;
    loop {
        let event = tokio::select! {
            biased;
            () = cancel.notified() => return ForwardEnd::Cancelled,
            event = events.recv() => match event {
                Some(event) => event,
                None => return ForwardEnd::Closed,
            },
        };
        let message = match event {
            ViewerEvent::Info(info) => {
                generation = Some(info.generation);
                ViewerMessage::Event(ViewerEventDto::info(info))
            }
            ViewerEvent::Notice(notice) => ViewerMessage::Event(ViewerEventDto::notice(notice)),
            ViewerEvent::Serving(serving) => ViewerMessage::Event(ViewerEventDto::serving(serving)),
            ViewerEvent::Draw(status) => ViewerMessage::Event(ViewerEventDto::draw(status)),
            ViewerEvent::Stroke(stroke) => ViewerMessage::Event(ViewerEventDto::stroke(stroke)),
            ViewerEvent::Control(status) => ViewerMessage::Event(ViewerEventDto::control(status)),
            ViewerEvent::Ended(end) => {
                let delivered = sink(
                    subscription,
                    ViewerMessage::Event(ViewerEventDto::ended(end)),
                );
                return if delivered {
                    ForwardEnd::Ended
                } else {
                    ForwardEnd::SinkClosed
                };
            }
            ViewerEvent::Frame(frame) => {
                // No stream info yet: the frame cannot be described.
                let Some(generation) = generation else {
                    continue;
                };
                let room = room_for_a_frame(&mut acked, sent);
                let stalled = async move {
                    if track.is_camera() {
                        tokio::time::timeout(CAMERA_ACK_TIMEOUT, room)
                            .await
                            .is_err()
                    } else {
                        room.await;
                        false
                    }
                };
                tokio::select! {
                    biased;
                    () = cancel.notified() => return ForwardEnd::Cancelled,
                    stalled = stalled => if stalled {
                        let ended = ViewerEventDto::ended(WatchEnd::Unavailable);
                        sink(subscription, ViewerMessage::Event(ended));
                        return ForwardEnd::Stalled;
                    },
                }
                sent += 1;
                ViewerMessage::Frame(
                    FrameHeader {
                        keyframe: frame.keyframe,
                        codec: frame.codec,
                        track: frame.track,
                        encoding: frame.encoding,
                        temporal: frame.temporal,
                        generation,
                        sequence: frame.sequence,
                        timestamp_us: frame.capture_timestamp_us,
                        capture_unix_us: frame.capture_unix_us,
                    },
                    frame.payload,
                )
            }
        };
        if !sink(subscription, message) {
            return ForwardEnd::SinkClosed;
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::{sync::Mutex, time::Duration};

    use hub_app::{
        EncoderTargets, ShareEnd, ShareResolution, StreamInfo, ViewerFrame, ViewerNotice, WatchEnd,
    };
    use hub_core::wire::AudioCodecProfile;
    use tokio::time::timeout;

    use super::*;

    pub(in crate::state::screen_share) fn info(generation: u64) -> StreamInfo {
        StreamInfo {
            generation,
            sound: false,
            encodings: hub_core::bounded::BoundedVec::new(vec![
                hub_core::video_media::EncodingInfo {
                    id: 0,
                    codec: AudioCodecProfile::H264_ANNEXB,
                    width: 1_280,
                    height: 720,
                    fps: 30,
                    bitrate_kbps: 2_500,
                    temporal_layers: 0,
                    ext: Default::default(),
                },
            ])
            .unwrap(),
            ext: Default::default(),
        }
    }

    pub(in crate::state::screen_share) fn frame(sequence: u64, keyframe: bool) -> ViewerEvent {
        ViewerEvent::Frame(ViewerFrame {
            sequence,
            keyframe,
            track: hub_core::video_media::TrackKind::SCREEN,
            encoding: 0,
            temporal: 0,
            capture_timestamp_us: sequence * 33_000,
            capture_unix_us: 1_700_000_000_000_000 + sequence * 33_000,
            codec: AudioCodecProfile::H264_ANNEXB,
            payload: vec![sequence as u8; 4],
        })
    }

    /// What a recording sink kept: each message and its subscription.
    pub(in crate::state::screen_share) type Seen = Arc<Mutex<Vec<(u32, ViewerMessage)>>>;

    /// A sink that keeps what it is given, and takes `room` messages before it
    /// says the webview is gone.
    pub(in crate::state::screen_share) fn recording_sink(room: usize) -> (ViewerSink, Seen) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&seen);
        let sink: ViewerSink = Arc::new(move |subscription, message| {
            let mut seen = kept.lock().unwrap();
            if seen.len() >= room {
                return false;
            }
            seen.push((subscription, message));
            true
        });
        (sink, seen)
    }

    pub(in crate::state::screen_share) fn frames_seen(
        seen: &Mutex<Vec<(u32, ViewerMessage)>>,
    ) -> usize {
        seen.lock()
            .unwrap()
            .iter()
            .filter(|(_, message)| matches!(message, ViewerMessage::Frame(..)))
            .count()
    }

    #[tokio::test]
    async fn a_share_forwards_its_events_up_to_the_one_that_ends_it() {
        let (events, receiver) = mpsc::channel(8);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&seen);
        let sink: SharerSink = Arc::new(move |event| {
            kept.lock().unwrap().push(event);
            true
        });
        events
            .send(SharerEvent::Targets(EncoderTargets {
                encoding: 0,
                bitrate_bps: 2_500_000,
                fps: 30,
                resolution: ShareResolution::P1080,
            }))
            .await
            .unwrap();
        events
            .send(SharerEvent::KeyframeWanted { encoding: 0 })
            .await
            .unwrap();
        events
            .send(SharerEvent::Ended(ShareEnd::AppLocked))
            .await
            .unwrap();
        events
            .send(SharerEvent::KeyframeWanted { encoding: 0 })
            .await
            .unwrap();

        assert_eq!(
            forward_sharer_events(receiver, &sink).await,
            ForwardEnd::Ended
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3, "nothing after the end");
        assert!(matches!(seen[0], SharerEventDto::Targets { .. }));
        assert_eq!(seen[1], SharerEventDto::KeyframeWanted { encoding: 0 });
        assert!(matches!(seen[2], SharerEventDto::Ended { .. }));
    }

    #[tokio::test]
    async fn a_share_that_vanishes_or_meets_a_closed_webview_ends_its_forwarder() {
        let (events, receiver) = mpsc::channel(8);
        let sink: SharerSink = Arc::new(|_| true);
        drop(events);
        assert_eq!(
            forward_sharer_events(receiver, &sink).await,
            ForwardEnd::Closed
        );

        let (events, receiver) = mpsc::channel(8);
        let gone: SharerSink = Arc::new(|_| false);
        events
            .send(SharerEvent::KeyframeWanted { encoding: 0 })
            .await
            .unwrap();
        assert_eq!(
            forward_sharer_events(receiver, &gone).await,
            ForwardEnd::SinkClosed
        );
    }

    #[tokio::test]
    async fn a_watch_forwards_the_encoding_the_publisher_serves() {
        let (events, receiver) = mpsc::channel(8);
        let (sink, seen) = recording_sink(usize::MAX);
        let (_acks, acked) = FrameAcks::new();
        let cancel = Notify::new();
        events.send(ViewerEvent::Info(info(7))).await.unwrap();
        events
            .send(ViewerEvent::Serving(hub_core::video_media::StreamServing {
                generation: 7,
                encoding: Some(1),
                reason: hub_core::video_media::StreamServing::UPLOAD,
                ext: hub_core::codec::OpaqueExtensions::empty(),
            }))
            .await
            .unwrap();
        events
            .send(ViewerEvent::Ended(WatchEnd::StreamEnded))
            .await
            .unwrap();
        let end = forward_viewer_events(
            0,
            receiver,
            &sink,
            acked,
            &cancel,
            hub_core::video_media::TrackKind::CAMERA,
        )
        .await;
        assert_eq!(end, ForwardEnd::Ended);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        assert!(matches!(
            seen[1],
            (
                0,
                ViewerMessage::Event(ViewerEventDto::Serving {
                    encoding: Some(1),
                    reason: hub_core::video_media::StreamServing::UPLOAD,
                    ..
                })
            )
        ));
    }

    #[tokio::test]
    async fn a_watch_forwards_info_frames_notices_and_its_end_in_order() {
        let (events, receiver) = mpsc::channel(8);
        let (sink, seen) = recording_sink(usize::MAX);
        let (_acks, acked) = FrameAcks::new();
        let cancel = Notify::new();
        events
            .send(ViewerEvent::Info(info(u64::MAX)))
            .await
            .unwrap();
        events.send(frame(7, true)).await.unwrap();
        events
            .send(ViewerEvent::Notice(ViewerNotice::CatchingUp))
            .await
            .unwrap();
        events.send(frame(8, false)).await.unwrap();
        events
            .send(ViewerEvent::Ended(WatchEnd::StreamEnded))
            .await
            .unwrap();
        events.send(frame(9, false)).await.unwrap();

        let end = forward_viewer_events(
            0,
            receiver,
            &sink,
            acked,
            &cancel,
            hub_core::video_media::TrackKind::SCREEN,
        )
        .await;
        assert_eq!(end, ForwardEnd::Ended);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 5, "nothing after the end");
        assert!(matches!(
            seen[0],
            (0, ViewerMessage::Event(ViewerEventDto::Info { .. }))
        ));
        let (_, ViewerMessage::Frame(header, payload)) = &seen[1] else {
            panic!("a frame comes second");
        };
        assert!(header.keyframe);
        assert_eq!(
            header.generation,
            u64::MAX,
            "the frame carries the info's share"
        );
        assert_eq!(header.sequence, 7);
        assert_eq!(header.timestamp_us, 7 * 33_000);
        assert_eq!(payload, &[7, 7, 7, 7]);
        assert_eq!(
            seen[2],
            (
                0,
                ViewerMessage::Event(ViewerEventDto::notice(ViewerNotice::CatchingUp))
            )
        );
        let (_, ViewerMessage::Frame(second, _)) = &seen[3] else {
            panic!("the next frame follows");
        };
        assert!(!second.keyframe);
        assert_eq!(
            seen[4],
            (
                0,
                ViewerMessage::Event(ViewerEventDto::ended(WatchEnd::StreamEnded))
            )
        );
    }

    #[tokio::test]
    async fn a_frame_before_the_stream_info_is_dropped() {
        let (events, receiver) = mpsc::channel(8);
        let (sink, seen) = recording_sink(usize::MAX);
        let (_acks, acked) = FrameAcks::new();
        let cancel = Notify::new();
        events.send(frame(1, true)).await.unwrap();
        events.send(ViewerEvent::Info(info(5))).await.unwrap();
        events.send(frame(2, true)).await.unwrap();
        drop(events);

        let end = forward_viewer_events(
            0,
            receiver,
            &sink,
            acked,
            &cancel,
            hub_core::video_media::TrackKind::SCREEN,
        )
        .await;
        assert_eq!(end, ForwardEnd::Closed);
        assert_eq!(frames_seen(&seen), 1);
    }

    #[tokio::test]
    async fn a_closed_webview_ends_a_watch_whether_a_frame_or_the_end_meets_it() {
        // The webview takes `room` messages, then is gone.
        for (room, events) in [
            (1, vec![ViewerEvent::Info(info(5)), frame(1, true)]),
            (0, vec![ViewerEvent::Ended(WatchEnd::Full)]),
        ] {
            let (sender, receiver) = mpsc::channel(8);
            let (sink, _) = recording_sink(room);
            let (_acks, acked) = FrameAcks::new();
            let cancel = Notify::new();
            for event in events {
                sender.send(event).await.unwrap();
            }
            let end = forward_viewer_events(
                0,
                receiver,
                &sink,
                acked,
                &cancel,
                hub_core::video_media::TrackKind::SCREEN,
            )
            .await;
            assert_eq!(end, ForwardEnd::SinkClosed);
        }
    }

    #[tokio::test]
    async fn frames_stop_at_the_limit_until_the_webview_confirms_some() {
        let (events, receiver) = mpsc::channel(64);
        let (sink, seen) = recording_sink(usize::MAX);
        let (acks, acked) = FrameAcks::new();
        let cancel = Arc::new(Notify::new());
        events.send(ViewerEvent::Info(info(5))).await.unwrap();
        let total = MAX_FRAMES_IN_FLIGHT + 6;
        for sequence in 0..total {
            events.send(frame(sequence, sequence == 0)).await.unwrap();
        }
        let task = tokio::spawn({
            let cancel = Arc::clone(&cancel);
            async move {
                forward_viewer_events(
                    0,
                    receiver,
                    &sink,
                    acked,
                    &cancel,
                    hub_core::video_media::TrackKind::SCREEN,
                )
                .await
            }
        });

        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            frames_seen(&seen),
            usize::try_from(MAX_FRAMES_IN_FLIGHT).unwrap(),
            "the frames past the limit wait for the webview"
        );

        // A confirmation of fewer frames than were sent frees that many places.
        acks.ack(4);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            frames_seen(&seen),
            usize::try_from(MAX_FRAMES_IN_FLIGHT + 4).unwrap()
        );

        // A count that does not grow changes nothing; one that does frees the rest.
        acks.ack(2);
        acks.ack(total);
        events
            .send(ViewerEvent::Ended(WatchEnd::LinkLost))
            .await
            .unwrap();
        assert_eq!(
            timeout(Duration::from_secs(2), task)
                .await
                .unwrap()
                .unwrap(),
            ForwardEnd::Ended
        );
        assert_eq!(frames_seen(&seen), usize::try_from(total).unwrap());
    }

    #[tokio::test]
    async fn cancelling_a_waiting_watch_ends_it_without_another_message() {
        let (events, receiver) = mpsc::channel(64);
        let (sink, seen) = recording_sink(usize::MAX);
        let (_acks, acked) = FrameAcks::new();
        let cancel = Arc::new(Notify::new());
        events.send(ViewerEvent::Info(info(5))).await.unwrap();
        for sequence in 0..=MAX_FRAMES_IN_FLIGHT {
            events.send(frame(sequence, sequence == 0)).await.unwrap();
        }
        let task = tokio::spawn({
            let cancel = Arc::clone(&cancel);
            async move {
                forward_viewer_events(
                    0,
                    receiver,
                    &sink,
                    acked,
                    &cancel,
                    hub_core::video_media::TrackKind::SCREEN,
                )
                .await
            }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let before = seen.lock().unwrap().len();

        cancel.notify_one();
        assert_eq!(
            timeout(Duration::from_secs(2), task)
                .await
                .unwrap()
                .unwrap(),
            ForwardEnd::Cancelled
        );
        assert_eq!(seen.lock().unwrap().len(), before);
    }

    #[tokio::test]
    async fn a_replaced_watch_drains_what_it_has_instead_of_waiting_for_confirmations() {
        let (events, receiver) = mpsc::channel(64);
        let (sink, seen) = recording_sink(usize::MAX);
        let (acks, acked) = FrameAcks::new();
        let cancel = Notify::new();
        events.send(ViewerEvent::Info(info(5))).await.unwrap();
        for sequence in 0..MAX_FRAMES_IN_FLIGHT + 3 {
            events.send(frame(sequence, sequence == 0)).await.unwrap();
        }
        events
            .send(ViewerEvent::Ended(WatchEnd::Stopped))
            .await
            .unwrap();
        // The slot that held the count is gone: no confirmation can come.
        drop(acks);

        let end = timeout(
            Duration::from_secs(2),
            forward_viewer_events(
                0,
                receiver,
                &sink,
                acked,
                &cancel,
                hub_core::video_media::TrackKind::SCREEN,
            ),
        )
        .await
        .unwrap();
        assert_eq!(end, ForwardEnd::Ended);
        assert_eq!(
            seen.lock().unwrap().last(),
            Some(&(
                0,
                ViewerMessage::Event(ViewerEventDto::ended(WatchEnd::Stopped))
            ))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn screen_ack_wait_survives_the_camera_timeout_and_can_be_cancelled() {
        let (events, receiver) = mpsc::channel(64);
        let (_acks, acked) = FrameAcks::new();
        let cancel = Arc::new(Notify::new());
        let (sink, _) = recording_sink(100);
        events.send(ViewerEvent::Info(info(7))).await.unwrap();
        for sequence in 0..=MAX_FRAMES_IN_FLIGHT {
            events.send(frame(sequence, sequence == 0)).await.unwrap();
        }
        let task = tokio::spawn({
            let cancel = Arc::clone(&cancel);
            async move {
                forward_viewer_events(
                    0,
                    receiver,
                    &sink,
                    acked,
                    &cancel,
                    hub_core::video_media::TrackKind::SCREEN,
                )
                .await
            }
        });
        tokio::time::sleep(CAMERA_ACK_TIMEOUT * 2).await;
        assert!(!task.is_finished());
        cancel.notify_one();
        assert_eq!(task.await.unwrap(), ForwardEnd::Cancelled);
    }

    #[test]
    fn the_count_of_received_frames_only_grows() {
        let (acks, view) = FrameAcks::new();
        assert_eq!(*view.borrow(), 0);
        acks.ack(10);
        acks.ack(4);
        assert_eq!(*view.borrow(), 10);
        acks.ack(11);
        assert_eq!(*view.borrow(), 11);
    }
    #[tokio::test(start_paused = true)]
    async fn a_camera_with_no_acks_exits_instead_of_retaining_its_receiver() {
        let (events, receiver) = mpsc::channel(64);
        let (_acks, acked) = FrameAcks::new();
        let cancel = Arc::new(Notify::new());
        let (sink, seen) = recording_sink(100);
        let camera = info(7);
        events.send(ViewerEvent::Info(camera)).await.unwrap();
        for sequence in 0..=MAX_FRAMES_IN_FLIGHT {
            events.send(frame(sequence, sequence == 0)).await.unwrap();
        }
        let task = tokio::spawn(async move {
            forward_viewer_events(
                0,
                receiver,
                &sink,
                acked,
                &cancel,
                hub_core::video_media::TrackKind::CAMERA,
            )
            .await
        });
        assert_eq!(task.await.unwrap(), ForwardEnd::Stalled);
        assert_eq!(frames_seen(&seen), MAX_FRAMES_IN_FLIGHT as usize);
        assert_eq!(
            seen.lock().unwrap().last(),
            Some(&(
                0,
                ViewerMessage::Event(ViewerEventDto::ended(WatchEnd::Unavailable))
            ))
        );
        assert!(events.is_closed());
    }
}
