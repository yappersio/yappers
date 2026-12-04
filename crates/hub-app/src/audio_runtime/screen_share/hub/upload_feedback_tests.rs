//! Component integration through actual ShareHub authoring/assignment/control paths.
//! No transport delivery/capacity proof is inferred from these control-only carriers.
use super::super::carrier::{CarrierError, CarrierFuture, FrameLane};
use super::super::frame::ShareFrame;
use super::super::sender::LaneKey;
use super::super::viewer::WatchRequest;
use super::super::{ShareBestFor, SharerEvent};
use super::*;
use hub_core::{
    ids::{AudioSessionId, RoomChannelId, RoomId},
    video_media::{
        ChildAction, ReparentReason, StreamChild, StreamParent, StreamRefusal, StreamReport,
        StreamServing, StreamSubscribe, TrackKind,
    },
};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_net::{
    HubTransportPath, ScopedRecvStream,
    voice_link::{VideoSendStream, VoiceLinkStats},
};
use std::sync::atomic::AtomicU64;

struct ControlsOnly {
    device: Arc<DeviceKeyBundle>,
    peer: CarrierPeer,
    session: AudioSessionId,
    received: Mutex<Vec<StreamControl>>,
}
impl ControlsOnly {
    fn new(index: u8) -> Arc<Self> {
        let device = DeviceKeyBundle::generate(1, &mut OsEntropy).expect("device");
        Arc::new(Self {
            peer: CarrierPeer {
                peer: StreamPeer {
                    account_id: AccountId::from_bytes([index; 32]),
                    device_id: device.device_id(),
                },
                device_generation: device.generation(),
                signing_public_key: device.signing_key().public_key(),
                encryption_public_key: device.encryption_key().public_key(),
            },
            device: Arc::new(device),
            session: AudioSessionId::from_bytes([index; 16]),
            received: Mutex::new(Vec::new()),
        })
    }
    fn reports(&self) -> Vec<StreamReport> {
        self.received
            .lock()
            .unwrap()
            .iter()
            .filter_map(|control| match control {
                StreamControl::Report { report, .. } => Some(report.clone()),
                _ => None,
            })
            .collect()
    }
}
impl StreamCarrier for ControlsOnly {
    fn peer(&self) -> CarrierPeer {
        self.peer
    }
    fn video_session_id(&self) -> AudioSessionId {
        self.session
    }
    fn send_control(&self, control: StreamControl) -> CarrierFuture<'_, Result<(), CarrierError>> {
        self.received.lock().unwrap().push(control);
        Box::pin(async { Ok(()) })
    }
    fn send_video_key(
        &self,
        _grant: hub_core::audio_media::SignedMediaKeyGrant,
    ) -> CarrierFuture<'_, Result<(), CarrierError>> {
        Box::pin(async { Ok(()) })
    }
    fn open_frame_stream(
        &self,
        _lane: FrameLane,
    ) -> CarrierFuture<'_, Result<VideoSendStream, CarrierError>> {
        Box::pin(std::future::pending())
    }
    fn accept_frame_stream(&self) -> CarrierFuture<'_, Result<ScopedRecvStream, CarrierError>> {
        Box::pin(std::future::pending())
    }
    fn stats(&self) -> VoiceLinkStats {
        VoiceLinkStats {
            path: HubTransportPath::Direct,
            rtt: None,
            congestion_window_bytes: None,
            lost_packets: 0,
            sent_bytes: 0,
        }
    }
}

fn hub() -> ShareHub {
    let device = Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).expect("local device"));
    let local = StreamPeer {
        account_id: AccountId::from_bytes([1; 32]),
        device_id: device.device_id(),
    };
    let room_id = RoomId::from_bytes([7; 32]);
    let channel_id = RoomChannelId::from_bytes([8; 32]);
    let scope = ShareScope::call(
        AudioSessionId::from_bytes([9; 16]),
        local,
        device,
        room_id,
        channel_id,
    );
    // This component fixture enables the same relay topology as a Space scope.
    let scope = ShareScope {
        relay_tree: true,
        ..scope
    };
    let memory = Arc::new(Mutex::new(RelayMemory::default()));
    let token = Arc::clone(&memory.lock().unwrap().token);
    let (state, _) = watch::channel(ScreenShareState::default());
    let (inbound, _) = mpsc::unbounded_channel();
    let (link_wants, _) = watch::channel(LinkWants::default());
    let publisher = Publisher {
        state,
        link_wants,
        voice: Arc::default(),
        id: 1,
        current: Arc::new(AtomicU64::new(1)),
        upload_memory: memory,
        token,
    };
    ShareHub::new(
        scope,
        RelaySettings::default(),
        inbound,
        publisher,
        Arc::new(StreamAudioOutput::default()),
    )
}
fn report(generation: u64) -> StreamReport {
    StreamReport {
        generation,
        encoding: 0,
        interval_ms: 1000,
        received_frames: 25,
        received_bytes: 250_000,
        skipped_frames: 0,
        late_frames: 0,
        decoder_queue: 0,
        decoded_frames: 0,
        delay_ms: 0,
        frozen_ms: 0,
        ext: Default::default(),
    }
}

/// Starts a watch whose link already stands, as the hub's command does.
fn start_watch(
    hub: &mut ShareHub,
    id: u64,
    sharer: StreamPeer,
    track: TrackKind,
    decoders: VideoDecoders,
    ask: WatchAsk,
    events: mpsc::Sender<ViewerEvent>,
) -> Result<(), ScreenShareError> {
    hub.start_watch(
        WatchRequest {
            id,
            sharer,
            track,
            decoders,
            ask,
            events,
        },
        &mut None,
    )
}

const TRACK: hub_core::video_media::TrackKind = hub_core::video_media::TrackKind::SCREEN;

fn info_control(track: TrackKind, info: StreamInfo) -> StreamControl {
    StreamControl::Info { track, info }
}

fn parent_control(track: TrackKind, parent: StreamParent) -> StreamControl {
    StreamControl::Parent { track, parent }
}

fn child_control(track: TrackKind, child: StreamChild) -> StreamControl {
    StreamControl::Child { track, child }
}

fn report_control(report: StreamReport) -> StreamControl {
    StreamControl::Report {
        track: TRACK,
        report,
    }
}

fn refused_control(track: TrackKind, reason: StreamRefusal) -> StreamControl {
    StreamControl::Refused { track, reason }
}
async fn settle() {
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
}
fn stream_info() -> StreamInfo {
    StreamInfo {
        generation: 7,
        sound: false,
        encodings: hub_core::bounded::BoundedVec::new(vec![hub_core::video_media::EncodingInfo {
            id: 0,
            codec: hub_core::wire::AudioCodecProfile::H264_ANNEXB,
            width: 1920,
            height: 1080,
            fps: 30,
            bitrate_kbps: 2_500,
            temporal_layers: 0,
            ext: Default::default(),
        }])
        .unwrap(),
        ext: Default::default(),
    }
}
fn watch(hub: &mut ShareHub, root: &Arc<ControlsOnly>) -> mpsc::Receiver<ViewerEvent> {
    let (events, receiver) = mpsc::channel(32);
    start_watch(
        hub,
        1,
        root.peer.peer,
        TRACK,
        VideoDecoders::H264_ANNEXB,
        WatchAsk::MAIN,
        events,
    )
    .expect("watch");
    hub.focus_on((root.peer.peer, TRACK), |hub| {
        hub.viewer_info(TRACK, stream_info());
        Ok(())
    });
    receiver
}

#[tokio::test(start_paused = true)]
async fn viewer_copies_report_only_to_current_nonroot_parent_while_root_gets_one_report() {
    let mut hub = hub();
    let root = ControlsOnly::new(2);
    let old_parent = ControlsOnly::new(3);
    let parent = ControlsOnly::new(4);
    hub.link_up(2, root.clone(), false);
    hub.link_up(3, old_parent.clone(), false);
    hub.link_up(4, parent.clone(), false);
    let _events = watch(&mut hub, &root);
    hub.focus_on((root.peer.peer, TRACK), |hub| {
        hub.viewer_parent(StreamParent {
            generation: 7,
            parent: Some(old_parent.peer.peer),
            depth: 2,
        });
        Ok(())
    });
    hub.focus_on((root.peer.peer, TRACK), |hub| {
        hub.viewer_parent(StreamParent {
            generation: 7,
            parent: Some(parent.peer.peer),
            depth: 2,
        });
        Ok(())
    });
    hub.viewer_tick_all();
    settle().await;
    assert_eq!(root.reports().len(), 1);
    assert_eq!(parent.reports(), root.reports());
    assert!(old_parent.reports().is_empty());
    hub.focus_on((root.peer.peer, TRACK), |hub| {
        hub.viewer_parent(StreamParent {
            generation: 7,
            parent: None,
            depth: 1,
        });
        Ok(())
    });
    hub.viewer_tick_all();
    settle().await;
    assert_eq!(root.reports().len(), 2);
    assert_eq!(parent.reports().len(), 1);
    assert!(
        root.received
            .lock()
            .unwrap()
            .iter()
            .any(|control| matches!(control,
        StreamControl::Capacity {
            capacity,
            ..
        } if capacity.children == 0 && capacity.relayed_children == 0)),
        "empty inbound seconds must not invent relay capacity"
    );
    assert!(old_parent.reports().is_empty());
}

#[tokio::test(start_paused = true)]
async fn budget_feedback_requires_current_authenticated_assigned_child_and_exact_stream_generation()
{
    let mut hub = hub();
    let root = ControlsOnly::new(2);
    let child = ControlsOnly::new(3);
    let outsider = ControlsOnly::new(4);
    hub.link_up(2, root.clone(), false);
    hub.link_up(3, child.clone(), false);
    hub.link_up(4, outsider.clone(), false);
    let _events = watch(&mut hub, &root);
    hub.focus_on((root.peer.peer, TRACK), |hub| {
        hub.viewer_child(StreamChild {
            generation: 7,
            child: child.peer.peer,
            action: ChildAction::ADD,
        });
        Ok(())
    });
    let (binding, _, _) = hub.upload_link(3).expect("authorized child sender");
    hub.handle_stream_control(99, report_control(report(7)));
    hub.handle_stream_control(4, report_control(report(7)));
    hub.handle_stream_control(3, report_control(report(6)));
    assert_eq!(hub.upload_sampler.accepted_feedback(&binding), None);
    hub.handle_stream_control(3, report_control(report(7)));
    assert_eq!(
        hub.upload_sampler.accepted_feedback(&binding),
        Some(report(7))
    );
    let changed_duplicate = StreamReport {
        received_frames: 0,
        received_bytes: 0,
        ..report(7)
    };
    hub.handle_stream_control(3, report_control(changed_duplicate.clone()));
    assert_eq!(
        hub.upload_sampler.accepted_feedback(&binding),
        Some(report(7)),
        "same local interval cannot replace healthy receipt with another sample"
    );
    hub.focus_on((root.peer.peer, TRACK), |hub| {
        hub.viewer_child(StreamChild {
            generation: 7,
            child: child.peer.peer,
            action: ChildAction::PAUSE,
        });
        Ok(())
    });
    let (paused, _, snapshot) = hub.upload_link(3).expect("paused owner remains");
    assert!(snapshot.paused);
    hub.handle_stream_control(3, report_control(changed_duplicate.clone()));
    assert_eq!(hub.upload_sampler.accepted_feedback(&paused), None);
    hub.focus_on((root.peer.peer, TRACK), |hub| {
        hub.viewer_child(StreamChild {
            generation: 7,
            child: child.peer.peer,
            action: ChildAction::RESUME,
        });
        Ok(())
    });
    let (resumed, _, _) = hub.upload_link(3).expect("resumed sender");
    assert!(!binding.matches(&resumed));
    assert_eq!(hub.upload_sampler.accepted_feedback(&resumed), None);
    hub.handle_stream_control(3, report_control(report(7)));
    assert_eq!(
        hub.upload_sampler.accepted_feedback(&resumed),
        Some(report(7))
    );
    hub.focus_on((root.peer.peer, TRACK), |hub| {
        hub.viewer_child(StreamChild {
            generation: 7,
            child: child.peer.peer,
            action: ChildAction::REMOVE,
        });
        Ok(())
    });
    assert!(hub.upload_link(3).is_none());
    hub.handle_stream_control(3, report_control(changed_duplicate));
    assert_eq!(
        hub.upload_sampler.accepted_feedback(&resumed),
        Some(report(7)),
        "removed child cannot mutate prior feedback"
    );
}

#[tokio::test(start_paused = true)]
async fn replacing_same_device_link_rejects_old_serial_and_binds_new_session_and_sender() {
    let mut hub = hub();
    let root = ControlsOnly::new(2);
    let child = ControlsOnly::new(3);
    hub.link_up(2, root.clone(), false);
    hub.link_up(3, child.clone(), false);
    let _events = watch(&mut hub, &root);
    hub.focus_on((root.peer.peer, TRACK), |hub| {
        hub.viewer_child(StreamChild {
            generation: 7,
            child: child.peer.peer,
            action: ChildAction::ADD,
        });
        Ok(())
    });
    let (old, _, _) = hub.upload_link(3).expect("first sender");
    let replacement = Arc::new(ControlsOnly {
        device: Arc::clone(&child.device),
        peer: child.peer,
        session: AudioSessionId::from_bytes([99; 16]),
        received: Mutex::new(Vec::new()),
    });
    hub.link_up(33, replacement.clone(), false);
    hub.focus_on((root.peer.peer, TRACK), |hub| {
        hub.viewer_child(StreamChild {
            generation: 7,
            child: replacement.peer.peer,
            action: ChildAction::ADD,
        });
        Ok(())
    });
    let (current, _, _) = hub.upload_link(33).expect("replacement sender");
    assert!(!old.matches(&current));
    assert_ne!(old.session, current.session);
    hub.handle_stream_control(3, report_control(report(7)));
    assert_eq!(hub.upload_sampler.accepted_feedback(&current), None);
    hub.handle_stream_control(33, report_control(report(7)));
    assert_eq!(
        hub.upload_sampler.accepted_feedback(&current),
        Some(report(7))
    );
}

#[tokio::test(start_paused = true)]
async fn upload_capacity_shrink_detaches_old_root_ownership_and_reparents_the_intact_subtree_without_extra_rate_drop()
 {
    use super::super::{ShareFrameRate, ShareQuality, ShareResolution, StreamSettings};
    use hub_core::video_media::StreamCapacity;
    let mut hub = hub();
    let parent = ControlsOnly::new(2);
    let moved = ControlsOnly::new(3);
    let descendant = ControlsOnly::new(4);
    hub.link_up(2, parent.clone(), false);
    hub.link_up(3, moved.clone(), false);
    hub.link_up(4, descendant.clone(), false);
    let (events, _events) = mpsc::channel(64);
    let generation = hub
        .start_share(
            ShareSettings {
                quality: ShareQuality {
                    resolution: ShareResolution::P1080,
                    frame_rate: ShareFrameRate::Fps30,
                    best_for: ShareBestFor::Motion,
                },
                stream: StreamSettings {
                    codec: hub_core::wire::AudioCodecProfile::H264_ANNEXB,
                    width: 1920,
                    height: 1080,
                    fps: 30,
                    audio: false,
                    source: hub_core::video_media::TrackKind::SCREEN,
                    low: false,
                },
            },
            events,
        )
        .unwrap();
    let watching = StreamSubscribe {
        encoding: Some(0),
        max_temporal: 0,
        decoders: VideoDecoders::H264_ANNEXB,
        max_height: 0,
        ext: Default::default(),
    };
    hub.sharer_watch(parent.peer.peer, TRACK, watching.clone());
    hub.sharer_watch(moved.peer.peer, TRACK, watching.clone());
    assert_eq!(
        hub.published
            .get(&TRACK)
            .unwrap()
            .tree
            .root_children()
            .len(),
        2
    );
    hub.publication_capacity(
        moved.peer.peer,
        TRACK,
        StreamCapacity {
            generation,
            children: 8,
            relayed_children: 8,
        },
    );
    hub.sharer_watch(descendant.peer.peer, TRACK, watching);
    assert_eq!(
        hub.published
            .get(&TRACK)
            .unwrap()
            .tree
            .placement(descendant.peer.peer)
            .unwrap()
            .parent,
        Some(moved.peer.peer)
    );
    hub.publication_capacity(
        parent.peer.peer,
        TRACK,
        StreamCapacity {
            generation,
            children: 8,
            relayed_children: 8,
        },
    );
    let bitrate = hub.published.get(&TRACK).unwrap().rate.bitrate_bps();
    assert!(hub.upload.record(
        super::super::upload_estimate::UploadWindow {
            failures: 1,
            ..Default::default()
        },
        Instant::now() + Duration::from_secs(1)
    ));
    hub.reconsider_upload_room();
    let sharer = hub.published.get(&TRACK).unwrap();
    assert_eq!(
        sharer.rate.bitrate_bps(),
        bitrate,
        "available parent must not trigger the attached-node rate-floor loop"
    );
    assert_eq!(sharer.tree.root_children(), vec![parent.peer.peer]);
    assert_eq!(
        sharer.tree.placement(moved.peer.peer).unwrap().parent,
        Some(parent.peer.peer)
    );
    assert_eq!(
        sharer.tree.placement(descendant.peer.peer).unwrap().parent,
        Some(moved.peer.peer)
    );
    assert!(
        hub.links
            .get(&3)
            .unwrap()
            .mux
            .as_ref()
            .is_none_or(|mux| !mux.has_lane(LaneKey::own(TRACK, 0))),
        "new relayed ownership drops only old direct sender"
    );
    assert!(
        hub.links
            .get(&2)
            .unwrap()
            .mux
            .as_ref()
            .is_some_and(|mux| mux.has_lane(LaneKey::own(TRACK, 0)))
    );
    let before = sharer.tree.placed();
    hub.reconsider_upload_room();
    assert_eq!(
        hub.published.get(&TRACK).unwrap().tree.placed(),
        before,
        "an unchanged next tick does not churn placement"
    );

    // The same ownership rule applies to a relay's capacity report. Remove
    // its old child producer before assigning that child to the other parent.
    hub.publication_capacity(
        moved.peer.peer,
        TRACK,
        StreamCapacity {
            generation,
            children: 0,
            relayed_children: 0,
        },
    );
    assert_eq!(
        hub.published.get(&TRACK).unwrap().rate.bitrate_bps(),
        bitrate
    );
    assert_eq!(
        hub.published
            .get(&TRACK)
            .unwrap()
            .tree
            .placement(descendant.peer.peer)
            .unwrap()
            .parent,
        Some(parent.peer.peer)
    );
    assert_eq!(
        hub.published
            .get(&TRACK)
            .unwrap()
            .tree
            .placement(moved.peer.peer)
            .unwrap()
            .parent,
        Some(parent.peer.peer)
    );
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
    assert!(moved.received.lock().unwrap().iter().any(|control| matches!(control,
        StreamControl::Child { child, .. } if child.generation == generation && child.child == descendant.peer.peer
            && child.action == ChildAction::REMOVE)), "previous parent must retire exactly its old child sender");
}

/// Actual hub control dispatch, placement and revocation paths. This test
/// does not claim signed-media delivery evidence from control-only carriers.
#[tokio::test(start_paused = true)]
async fn stream_permission_refuses_modified_sharer_and_revocation_ends_viewer_and_relay() {
    let mut hub = hub();
    hub.scope.key = ShareScopeKey::Space {
        room_id: hub.scope.room_id,
        channel_id: hub.scope.channel_id,
        join_id: hub_core::voice_state::VoiceJoinId::from_bytes([11; 16]),
    };
    let root = ControlsOnly::new(2);
    let child = ControlsOnly::new(3);
    hub.link_up(2, root.clone(), false);
    hub.link_up(3, child.clone(), false);
    let info = stream_info();
    // A modified sender announces without current STREAM: no stream or watch.
    hub.handle_stream_control(2, info_control(TRACK, info.clone()));
    assert!(hub.announced.is_empty());
    let (events, _) = mpsc::channel(8);
    assert!(matches!(
        start_watch(
            &mut hub,
            1,
            root.peer.peer,
            TRACK,
            VideoDecoders::H264_ANNEXB,
            WatchAsk::MAIN,
            events
        ),
        Err(ScreenShareError::SharerUnreachable)
    ));
    hub.handle_input(HubInput::StreamPermissions(BTreeSet::from([root
        .peer
        .peer])));
    hub.handle_stream_control(2, info_control(TRACK, info.clone()));
    assert!(hub.announced.contains_key(&(root.peer.peer, TRACK)));
    let mut events = watch(&mut hub, &root);
    hub.focus_on((root.peer.peer, TRACK), |hub| {
        hub.viewer_child(StreamChild {
            generation: 7,
            child: child.peer.peer,
            action: ChildAction::ADD,
        });
        Ok(())
    });
    assert!(
        hub.subscriptions
            .get(&(root.peer.peer, TRACK))
            .unwrap()
            .children
            .contains(&child.peer.peer)
    );
    assert!(
        hub.link_of(child.peer.peer)
            .unwrap()
            .mux
            .as_ref()
            .is_some_and(|mux| mux.has_lane(LaneKey::relayed(root.peer.peer, TRACK, 0)))
    );
    hub.handle_input(HubInput::StreamPermissions(BTreeSet::new()));
    assert!(hub.subscriptions.is_empty());
    assert!(hub.announced.is_empty());
    assert!(
        hub.link_of(child.peer.peer)
            .unwrap()
            .mux
            .as_ref()
            .is_none_or(|mux| !mux.has_lane(LaneKey::relayed(root.peer.peer, TRACK, 0)))
    );
    let mut ended = false;
    while let Ok(event) = events.try_recv() {
        ended |= matches!(event, ViewerEvent::Ended(WatchEnd::Unavailable));
    }
    assert!(ended);
    // Subsequent controls cannot recreate child placement or announcement.
    hub.handle_stream_control(2, info_control(TRACK, info));
    hub.focus_on((root.peer.peer, TRACK), |hub| {
        hub.viewer_child(StreamChild {
            generation: 7,
            child: child.peer.peer,
            action: ChildAction::ADD,
        });
        Ok(())
    });
    assert!(hub.subscriptions.is_empty());
    assert!(hub.announced.is_empty());
    // DM call policy is independent from channel permissions.
    hub.scope.key = ShareScopeKey::Call {
        call_id: AudioSessionId::from_bytes([9; 16]),
    };
    let (events, _) = mpsc::channel(8);
    assert!(
        start_watch(
            &mut hub,
            1,
            root.peer.peer,
            TRACK,
            VideoDecoders::H264_ANNEXB,
            WatchAsk::MAIN,
            events
        )
        .is_ok()
    );
}

/// Code review P5 #6: a sharer's ADDs for peers this viewer has no link to yet wait for at most
/// the tree's fan-out of children; the rest are refused and never become link wants.
#[tokio::test(start_paused = true)]
async fn a_sharer_adding_children_past_the_fan_out_is_refused() {
    let mut hub = hub();
    let root = ControlsOnly::new(2);
    hub.link_up(2, root.clone(), false);
    let _events = watch(&mut hub, &root);
    for index in 10..60 {
        hub.focus_on((root.peer.peer, TRACK), |hub| {
            hub.viewer_child(StreamChild {
                generation: 7,
                child: ControlsOnly::new(index).peer.peer,
                action: ChildAction::ADD,
            });
            Ok(())
        });
    }
    let wants = hub.subscriptions_link_wants();
    // The publisher is wanted too, for the viewer's own watch; every child
    // past the tree's fan-out is not.
    assert!(
        wants.peers.contains(&root.peer.peer),
        "the publisher stays wanted"
    );
    assert!(
        wants.upstream.contains(&root.peer.peer),
        "the viewer dials its publisher"
    );
    assert_eq!(
        wants.downstream.len(),
        usize::from(hub_core::limits::STREAM_MAX_CHILDREN),
        "the viewer feeds the children the tree placed, no more"
    );
    assert_eq!(
        wants.peers.len() - 1,
        usize::from(hub_core::limits::STREAM_MAX_CHILDREN),
        "{wants:?}"
    );
}

#[tokio::test]
async fn steady_frames_do_not_rebuild_the_call_metadata() {
    let mut hub = hub();
    let root = ControlsOnly::new(2);
    hub.link_up(2, root.clone(), false);
    let mut info = stream_info();
    hub.handle_stream_control(
        2,
        info_control(hub_core::video_media::TrackKind::CAMERA, info.clone()),
    );
    let (sender, mut events) = mpsc::channel(32);
    start_watch(
        &mut hub,
        0,
        root.peer.peer,
        hub_core::video_media::TrackKind::CAMERA,
        VideoDecoders::H264_ANNEXB,
        WatchAsk::MAIN,
        sender,
    )
    .unwrap();
    hub.handle_stream_control(
        2,
        info_control(hub_core::video_media::TrackKind::CAMERA, info.clone()),
    );
    hub.handle_stream_control(
        2,
        parent_control(
            hub_core::video_media::TrackKind::CAMERA,
            StreamParent {
                generation: 7,
                parent: None,
                depth: 1,
            },
        ),
    );
    assert!(hub.publish());
    assert_eq!(hub.publisher.state.borrow().streams.len(), 1);
    let frame: Arc<_> = ShareFrame::sign(
        &root.device,
        (hub.scope.room_id, hub.scope.channel_id),
        hub_core::video_media::TrackKind::CAMERA,
        7,
        0,
        0,
        0,
        0,
        EncodedVideoFrame {
            track: hub_core::video_media::TrackKind::CAMERA,
            encoding: 0,
            temporal: 0,
            keyframe: true,
            capture_timestamp_us: 0,
            capture_unix_us: 0,
            codec: info.codec().unwrap(),
            payload: vec![42],
        },
    )
    .unwrap()
    .into();
    for serial in [999, 2] {
        hub.receive_frame(inbound_frame(serial, Arc::clone(&frame)));
        let totals = hub.with_watch(0, |hub| hub.watch_status()).unwrap().totals;
        assert_eq!(totals.received_frames, u64::from(serial == 2));
        assert!(
            !hub.publish(),
            "neither rejected nor delivered frames rebuild metadata"
        );
    }
    assert!(
        std::iter::from_fn(|| events.try_recv().ok())
            .any(|event| matches!(event, ViewerEvent::Frame(frame) if frame.sequence == 0))
    );
    hub.handle_input(HubInput::DecoderQueue {
        id: 0,
        queued: 3,
        decoded: 0,
    });
    let (reply, _status) = oneshot::channel();
    hub.handle_input(HubInput::Command(HubCommand::WatchStatus { id: 0, reply }));
    assert!(
        !hub.publish(),
        "queue reports and status reads change no metadata"
    );
    info.generation = 8;
    hub.handle_stream_control(
        2,
        info_control(hub_core::video_media::TrackKind::CAMERA, info),
    );
    assert!(
        hub.publish(),
        "a metadata change still publishes immediately"
    );
}

#[tokio::test(start_paused = true)]
async fn camera_intent_ignores_a_parent_before_info_and_refuses_a_relay_parent_while_main() {
    let mut hub = hub();
    let root = ControlsOnly::new(2);
    let relay = ControlsOnly::new(3);
    hub.link_up(2, root.clone(), false);
    hub.link_up(3, relay.clone(), false);
    let camera = hub_core::video_media::TrackKind::CAMERA;
    let (events, mut received) = mpsc::channel(8);
    start_watch(
        &mut hub,
        1,
        root.peer.peer,
        camera,
        VideoDecoders::H264_ANNEXB,
        WatchAsk::MAIN,
        events,
    )
    .unwrap();

    // Before the stream info names a generation, a parent is ignored: it
    // belongs to no placement this watch knows.
    hub.handle_stream_control(
        2,
        parent_control(
            camera,
            StreamParent {
                generation: 7,
                parent: Some(relay.peer.peer),
                depth: 2,
            },
        ),
    );
    settle().await;
    assert!(received.try_recv().is_err(), "the watch does not end");
    assert_eq!(hub.subscriptions.len(), 1);

    // The camera's intent is main before any Serving: its ADD is refused.
    hub.handle_stream_control(
        2,
        child_control(
            camera,
            StreamChild {
                generation: 7,
                child: relay.peer.peer,
                action: ChildAction::ADD,
            },
        ),
    );
    settle().await;
    let removes: Vec<_> = root
        .received
        .lock()
        .unwrap()
        .iter()
        .filter_map(|control| match control {
            StreamControl::Child { child, .. } if child.action == ChildAction::REMOVE => {
                Some(*child)
            }
            _ => None,
        })
        .collect();
    assert_eq!(removes.len(), 1);
    assert_eq!(removes[0].child, relay.peer.peer);
    assert!(
        hub.link_of(relay.peer.peer)
            .unwrap()
            .mux
            .as_ref()
            .is_none_or(|mux| !mux.has_lane(LaneKey::relayed(root.peer.peer, camera, 0)))
    );

    hub.handle_stream_control(2, info_control(camera, stream_info()));
    hub.handle_stream_control(
        2,
        parent_control(
            camera,
            StreamParent {
                generation: 7,
                parent: Some(relay.peer.peer),
                depth: 2,
            },
        ),
    );
    settle().await;
    // Still served main: the viewer asks for another parent and stays.
    let reparent = root
        .received
        .lock()
        .unwrap()
        .iter()
        .find_map(|control| match control {
            StreamControl::Reparent { reparent, .. } => Some(*reparent),
            _ => None,
        })
        .expect("the viewer asks to leave the relay");
    assert_eq!(reparent.parent, relay.peer.peer);
    assert_eq!(reparent.reason, ReparentReason::REFUSED);
    assert_eq!(hub.subscriptions.len(), 1);
    while let Ok(event) = received.try_recv() {
        assert!(
            !matches!(event, ViewerEvent::Ended(_)),
            "the watch does not end"
        );
    }

    // Served low, the same relay parent is accepted, and its child too.
    hub.handle_stream_control(
        2,
        StreamControl::Serving {
            track: camera,
            serving: StreamServing {
                generation: 7,
                encoding: Some(1),
                reason: StreamServing::RELAY_BUDGET,
                ext: Default::default(),
            },
        },
    );
    hub.handle_stream_control(
        2,
        parent_control(
            camera,
            StreamParent {
                generation: 7,
                parent: Some(relay.peer.peer),
                depth: 2,
            },
        ),
    );
    settle().await;
    let status = hub.with_watch(1, |hub| hub.watch_status()).unwrap();
    assert_eq!(
        status.parent,
        Some(crate::audio_runtime::screen_share::WatchParent::Relay(
            relay.peer.peer
        ))
    );
    assert_eq!(status.depth, Some(2));
    while let Ok(event) = received.try_recv() {
        assert!(
            !matches!(event, ViewerEvent::Ended(_)),
            "the watch still does not end"
        );
    }

    hub.handle_stream_control(
        2,
        child_control(
            camera,
            StreamChild {
                generation: 7,
                child: relay.peer.peer,
                action: ChildAction::ADD,
            },
        ),
    );
    settle().await;
    assert!(
        hub.subscriptions
            .get(&(root.peer.peer, camera))
            .is_some_and(|viewer| viewer.children.contains(&relay.peer.peer)),
        "a low camera viewer relays its child"
    );
}

#[tokio::test(start_paused = true)]
async fn an_undecodable_watched_encoding_moves_the_watch_to_one_it_decodes() {
    let mut hub = hub();
    let root = ControlsOnly::new(2);
    hub.link_up(2, root.clone(), false);
    let camera = hub_core::video_media::TrackKind::CAMERA;
    let (events, mut received) = mpsc::channel(8);
    start_watch(
        &mut hub,
        1,
        root.peer.peer,
        camera,
        VideoDecoders::H264_ANNEXB,
        WatchAsk::MAIN,
        events,
    )
    .unwrap();
    let future = hub_core::wire::AudioCodecProfile::from_code(77).unwrap();
    let encoding = |id, codec| hub_core::video_media::EncodingInfo {
        id,
        codec,
        width: 1_280,
        height: 720,
        fps: 30,
        bitrate_kbps: 2_500,
        temporal_layers: 0,
        ext: Default::default(),
    };
    let info = StreamInfo {
        generation: 7,
        sound: false,
        encodings: hub_core::bounded::BoundedVec::new(vec![
            encoding(0, future),
            encoding(1, hub_core::wire::AudioCodecProfile::H264_ANNEXB),
        ])
        .unwrap(),
        ext: Default::default(),
    };
    hub.handle_stream_control(2, info_control(camera, info));
    settle().await;

    let subscribe = root
        .received
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find_map(|control| match control {
            StreamControl::Subscribe { request, .. } => Some(request.clone()),
            _ => None,
        })
        .expect("the viewer asks again");
    assert_eq!(subscribe.encoding, Some(1));
    let viewer = hub
        .subscriptions
        .get(&(root.peer.peer, camera))
        .expect("the watch lives");
    assert_eq!(viewer.encoding, 1);
    assert!(
        !matches!(received.try_recv(), Ok(ViewerEvent::Ended(_))),
        "a decodable encoding keeps the watch alive"
    );
}

#[tokio::test(start_paused = true)]
async fn a_watched_encoding_the_new_info_does_not_name_moves_the_watch_to_one_it_decodes() {
    let mut hub = hub();
    let root = ControlsOnly::new(2);
    hub.link_up(2, root.clone(), false);
    let camera = hub_core::video_media::TrackKind::CAMERA;
    let (events, mut received) = mpsc::channel(8);
    start_watch(
        &mut hub,
        1,
        root.peer.peer,
        camera,
        VideoDecoders::H264_ANNEXB,
        WatchAsk {
            encoding: Some(1),
            ..WatchAsk::MAIN
        },
        events,
    )
    .unwrap();
    let info = stream_info();
    hub.handle_stream_control(2, info_control(camera, info));
    settle().await;

    let subscribe = root
        .received
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find_map(|control| match control {
            StreamControl::Subscribe { request, .. } => Some(request.clone()),
            _ => None,
        })
        .expect("the viewer asks again");
    assert_eq!(subscribe.encoding, Some(0));
    let viewer = hub
        .subscriptions
        .get(&(root.peer.peer, camera))
        .expect("the watch lives");
    assert_eq!((viewer.encoding, viewer.wish), (0, 0));
    assert!(
        !matches!(received.try_recv(), Ok(ViewerEvent::Ended(_))),
        "a named encoding keeps the watch alive"
    );
}

#[tokio::test(start_paused = true)]
async fn refused_camera_watch_tells_the_sharer_it_stopped() {
    let mut hub = hub();
    let root = ControlsOnly::new(2);
    hub.link_up(2, root.clone(), false);
    let info = stream_info();
    hub.handle_stream_control(
        2,
        info_control(hub_core::video_media::TrackKind::CAMERA, info),
    );
    let (events, mut received) = mpsc::channel(8);
    start_watch(
        &mut hub,
        1,
        root.peer.peer,
        hub_core::video_media::TrackKind::CAMERA,
        VideoDecoders::H264_ANNEXB,
        WatchAsk::MAIN,
        events,
    )
    .unwrap();
    hub.handle_stream_control(
        2,
        refused_control(
            hub_core::video_media::TrackKind::CAMERA,
            hub_core::video_media::StreamRefusal::FULL,
        ),
    );
    assert!(hub.subscriptions.is_empty());
    assert!(matches!(
        received.try_recv(),
        Ok(ViewerEvent::Ended(WatchEnd::Full))
    ));
    settle().await;
    // The Stop takes this device out of a sharer that still queued it.
    assert!(root.received.lock().unwrap().iter().any(|control| matches!(
        control,
        StreamControl::Unsubscribe {
            track: hub_core::video_media::TrackKind::CAMERA
        }
    )));
}

#[tokio::test(start_paused = true)]
async fn camera_budget_order_is_main_then_low_then_tree_then_full() {
    use super::super::{
        ShareFrameRate, ShareQuality, ShareResolution, ShareSettings, StreamSettings,
    };
    use hub_core::video_media::StreamCapacity;
    let mut hub = hub();
    let peers: Vec<_> = (2..=18).map(ControlsOnly::new).collect();
    for (index, peer) in peers.iter().enumerate() {
        hub.link_up(index as u64 + 2, peer.clone(), false);
    }
    let (events, _events) = mpsc::channel(64);
    hub.start_share(
        ShareSettings {
            quality: ShareQuality {
                resolution: ShareResolution::P1080,
                frame_rate: ShareFrameRate::Fps30,
                best_for: ShareBestFor::Motion,
            },
            stream: StreamSettings {
                codec: hub_core::wire::AudioCodecProfile::H264_ANNEXB,
                width: 1280,
                height: 720,
                fps: 30,
                audio: false,
                source: TrackKind::CAMERA,
                low: true,
            },
        },
        events,
    )
    .unwrap();
    let watching = StreamSubscribe {
        encoding: Some(0),
        max_temporal: 0,
        decoders: VideoDecoders::H264_ANNEXB,
        max_height: 720,
        ext: Default::default(),
    };
    // Two main lanes fit the upload; the next six land at the root lowered
    // to low.
    for peer in &peers[..8] {
        hub.sharer_watch(peer.peer.peer, TrackKind::CAMERA, watching.clone());
    }
    // A low viewer offers eight relay places; the next eight go into the
    // camera's tree.
    let generation = hub.published.get(&TrackKind::CAMERA).unwrap().generation;
    hub.publication_capacity(
        peers[2].peer.peer,
        TrackKind::CAMERA,
        StreamCapacity {
            generation,
            children: 8,
            relayed_children: 8,
        },
    );
    for peer in &peers[8..16] {
        hub.sharer_watch(peer.peer.peer, TrackKind::CAMERA, watching.clone());
    }
    assert_eq!(
        hub.published
            .get(&TrackKind::CAMERA)
            .unwrap()
            .tree
            .viewers()
            .len(),
        16
    );
    // The seventeenth has no place at the root or in the tree: it waits and
    // is refused FULL.
    hub.sharer_watch(peers[16].peer.peer, TrackKind::CAMERA, watching);
    tokio::time::advance(Duration::from_secs(11)).await;
    hub.publications_tick();
    settle().await;

    let serving = |peer: &Arc<ControlsOnly>| {
        peer.received
            .lock()
            .unwrap()
            .iter()
            .filter_map(|control| match control {
                StreamControl::Serving { serving, .. } => Some(serving.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    for peer in &peers[..2] {
        assert!(
            serving(peer)
                .iter()
                .any(|serving| serving.encoding == Some(0)
                    && serving.reason == StreamServing::UPLOAD),
            "a main lane comes first"
        );
    }
    for peer in &peers[2..8] {
        assert!(
            serving(peer)
                .iter()
                .any(|serving| serving.encoding == Some(1)
                    && serving.reason == StreamServing::UPLOAD),
            "the low encoding comes next"
        );
    }
    for peer in &peers[8..16] {
        assert!(
            serving(peer).iter().any(|serving| {
                serving.encoding == Some(1) && serving.reason == StreamServing::RELAY_BUDGET
            }),
            "a viewer past the root is placed in the camera's tree"
        );
    }
    assert!(
        peers[16]
            .received
            .lock()
            .unwrap()
            .iter()
            .any(|control| matches!(
                control,
                StreamControl::Refused {
                    reason: StreamRefusal::FULL,
                    ..
                }
            )),
        "the last viewer is refused FULL"
    );
}

#[tokio::test(start_paused = true)]
async fn a_camera_main_viewer_never_offers_relay_places() {
    use super::super::{
        ShareFrameRate, ShareQuality, ShareResolution, ShareSettings, StreamSettings,
    };
    use hub_core::video_media::StreamCapacity;
    let mut hub = hub();
    let peers: Vec<_> = (2..=4).map(ControlsOnly::new).collect();
    for (index, peer) in peers.iter().enumerate() {
        hub.link_up(index as u64 + 2, peer.clone(), false);
    }
    let (events, _events) = mpsc::channel(64);
    hub.start_share(
        ShareSettings {
            quality: ShareQuality {
                resolution: ShareResolution::P1080,
                frame_rate: ShareFrameRate::Fps30,
                best_for: ShareBestFor::Motion,
            },
            stream: StreamSettings {
                codec: hub_core::wire::AudioCodecProfile::H264_ANNEXB,
                width: 1280,
                height: 720,
                fps: 30,
                audio: false,
                source: TrackKind::CAMERA,
                low: true,
            },
        },
        events,
    )
    .unwrap();
    let watching = StreamSubscribe {
        encoding: Some(0),
        max_temporal: 0,
        decoders: VideoDecoders::H264_ANNEXB,
        max_height: 720,
        ext: Default::default(),
    };
    for peer in &peers[..3] {
        hub.sharer_watch(peer.peer.peer, TrackKind::CAMERA, watching.clone());
    }
    let generation = hub.published.get(&TrackKind::CAMERA).unwrap().generation;
    let capacity = |children| StreamCapacity {
        generation,
        children,
        relayed_children: children,
    };
    // The two main viewers report eight places; a camera's main never relays,
    // so the publisher keeps none of them.
    for peer in &peers[..2] {
        hub.publication_capacity(peer.peer.peer, TrackKind::CAMERA, capacity(8));
        assert_eq!(
            hub.published
                .get(&TrackKind::CAMERA)
                .unwrap()
                .tree
                .capacity(Some(peer.peer.peer))
                .children,
            0
        );
    }
    // The low viewer's report stands: its tree carries the low encoding.
    hub.publication_capacity(peers[2].peer.peer, TrackKind::CAMERA, capacity(8));
    assert_eq!(
        hub.published
            .get(&TrackKind::CAMERA)
            .unwrap()
            .tree
            .capacity(Some(peers[2].peer.peer))
            .children,
        8
    );
}

#[tokio::test(start_paused = true)]
async fn a_joining_viewer_of_a_large_audience_waits_for_the_next_keyframe() {
    use super::super::{
        ShareFrameRate, ShareQuality, ShareResolution, ShareSettings, StreamSettings,
    };
    fn camera() -> ShareSettings {
        ShareSettings {
            quality: ShareQuality {
                resolution: ShareResolution::P1080,
                frame_rate: ShareFrameRate::Fps30,
                best_for: ShareBestFor::Motion,
            },
            stream: StreamSettings {
                codec: hub_core::wire::AudioCodecProfile::H264_ANNEXB,
                width: 1280,
                height: 720,
                fps: 30,
                audio: false,
                source: TrackKind::CAMERA,
                low: true,
            },
        }
    }
    let watching = StreamSubscribe {
        encoding: Some(0),
        max_temporal: 0,
        decoders: VideoDecoders::H264_ANNEXB,
        max_height: 720,
        ext: Default::default(),
    };
    let mut hub = hub();
    let peers: Vec<_> = (2..=7).map(ControlsOnly::new).collect();
    for (index, peer) in peers.iter().enumerate() {
        hub.link_up(index as u64 + 2, peer.clone(), false);
    }
    let (events, mut wanted) = mpsc::channel(64);
    hub.start_share(camera(), events).unwrap();
    for peer in &peers[..4] {
        hub.sharer_watch(peer.peer.peer, TrackKind::CAMERA, watching.clone());
    }
    while wanted.try_recv().is_ok() {}
    // The fifth and sixth viewers join a large audience: no forced keyframe,
    // so they wait for the encoder's next regular one.
    for peer in &peers[4..] {
        hub.sharer_watch(peer.peer.peer, TrackKind::CAMERA, watching.clone());
    }
    while let Ok(event) = wanted.try_recv() {
        assert!(
            !matches!(event, SharerEvent::KeyframeWanted { .. }),
            "a large audience is not asked for a keyframe per joiner"
        );
    }

    // The first viewer of a small audience gets one at once.
    let mut small = self::hub();
    let peer = ControlsOnly::new(2);
    small.link_up(2, peer.clone(), false);
    let (events, mut wanted) = mpsc::channel(8);
    small.start_share(camera(), events).unwrap();
    while wanted.try_recv().is_ok() {}
    small.sharer_watch(peer.peer.peer, TrackKind::CAMERA, watching);
    let mut asked = false;
    while let Ok(event) = wanted.try_recv() {
        asked |= matches!(event, SharerEvent::KeyframeWanted { .. });
    }
    assert!(
        asked,
        "the first viewer of a small audience gets a keyframe"
    );
}

#[tokio::test(start_paused = true)]
async fn an_encoding_switch_starts_at_a_keyframe_and_stops_the_old_encoding() {
    use super::super::{
        ShareFrameRate, ShareQuality, ShareResolution, ShareSettings, StreamSettings,
    };
    let mut hub = hub();
    let peer = ControlsOnly::new(2);
    hub.link_up(2, peer.clone(), false);
    let (events, _events) = mpsc::channel(64);
    hub.start_share(
        ShareSettings {
            quality: ShareQuality {
                resolution: ShareResolution::P1080,
                frame_rate: ShareFrameRate::Fps30,
                best_for: ShareBestFor::Motion,
            },
            stream: StreamSettings {
                codec: hub_core::wire::AudioCodecProfile::H264_ANNEXB,
                width: 1280,
                height: 720,
                fps: 30,
                audio: false,
                source: TrackKind::CAMERA,
                low: true,
            },
        },
        events,
    )
    .unwrap();
    let subscribe = |encoding: u8| StreamSubscribe {
        encoding: Some(encoding),
        max_temporal: 0,
        decoders: VideoDecoders::H264_ANNEXB,
        max_height: 720,
        ext: Default::default(),
    };
    hub.sharer_watch(peer.peer.peer, TrackKind::CAMERA, subscribe(0));
    let main = LaneKey::own(TrackKind::CAMERA, 0);
    let low = LaneKey::own(TrackKind::CAMERA, 1);
    fn mux(hub: &ShareHub) -> &super::super::sender::LinkMux {
        hub.links
            .get(&2)
            .and_then(|link| link.mux.as_ref())
            .expect("the viewer's lane")
    }
    assert!(mux(&hub).has_lane(main));

    let frame = |encoding: u8, keyframe: bool, timestamp: u64| EncodedVideoFrame {
        track: TrackKind::CAMERA,
        encoding,
        temporal: 0,
        keyframe,
        capture_timestamp_us: timestamp,
        capture_unix_us: 0,
        codec: hub_core::wire::AudioCodecProfile::H264_ANNEXB,
        payload: vec![0x42; 16],
    };
    hub.push_local(frame(0, true, 1));
    assert_eq!(mux(&hub).video_waiting(main), [0], "a main frame goes out");

    // The viewer asks for low: the old main lane stops here, and the low
    // lane waits for a keyframe.
    hub.sharer_watch(peer.peer.peer, TrackKind::CAMERA, subscribe(1));
    settle().await;
    assert!(!mux(&hub).has_lane(main), "the old encoding's lane is gone");
    assert!(mux(&hub).has_lane(low));
    assert!(
        peer.received.lock().unwrap().iter().any(|control| matches!(
            control,
            StreamControl::Serving { serving, .. }
                if serving.encoding == Some(1) && serving.reason == StreamServing::UPLOAD
        )),
        "the viewer hears what it gets"
    );

    // A main frame after the switch reaches no lane.
    hub.push_local(frame(0, false, 2));
    assert!(mux(&hub).video_waiting(main).is_empty());
    assert!(mux(&hub).video_waiting(low).is_empty());
    // The low lane skips non-keyframes until the switch's keyframe.
    hub.push_local(frame(1, false, 3));
    assert!(mux(&hub).video_waiting(low).is_empty());
    hub.push_local(frame(1, true, 4));
    assert_eq!(
        mux(&hub).video_waiting(low),
        [0],
        "the first low frame that goes out is a keyframe"
    );
}

#[tokio::test(start_paused = true)]
async fn a_frame_of_a_codec_the_watched_info_does_not_name_reaches_no_child_and_no_viewer() {
    // MD-2: a generation-1 device relays only what it watches, and it never
    // watches a codec it cannot decode.
    let mut hub = hub();
    let root = ControlsOnly::new(2);
    let child = ControlsOnly::new(3);
    hub.link_up(2, root.clone(), false);
    hub.link_up(3, child.clone(), false);
    let mut events = watch(&mut hub, &root);
    hub.handle_stream_control(
        2,
        parent_control(
            TRACK,
            StreamParent {
                generation: 7,
                parent: None,
                depth: 1,
            },
        ),
    );
    hub.focus_on((root.peer.peer, TRACK), |hub| {
        hub.viewer_child(StreamChild {
            generation: 7,
            child: child.peer.peer,
            action: ChildAction::ADD,
        });
        Ok(())
    });
    while events.try_recv().is_ok() {}

    let future = hub_core::wire::AudioCodecProfile::from_code(77).unwrap();
    let frame: Arc<_> = ShareFrame::sign(
        &root.device,
        (hub.scope.room_id, hub.scope.channel_id),
        TRACK,
        7,
        0,
        0,
        0,
        0,
        EncodedVideoFrame {
            track: TRACK,
            encoding: 0,
            temporal: 0,
            keyframe: true,
            capture_timestamp_us: 1,
            capture_unix_us: 0,
            codec: future,
            payload: vec![42],
        },
    )
    .unwrap()
    .into();
    let (_, _, before) = hub.upload_link(3).expect("the child's link");
    assert_eq!(before.counters.offered_bytes, 0);
    hub.receive_frame(inbound_frame(2, frame));
    let (_, _, after) = hub.upload_link(3).expect("the child's link");
    assert_eq!(
        after.counters.offered_bytes, 0,
        "a child's lane takes no frame of an unannounced codec"
    );
    assert!(
        events.try_recv().is_err(),
        "the viewer raises no frame event for it"
    );
}

#[tokio::test(start_paused = true)]
async fn a_forged_frame_from_a_link_that_feeds_nothing_is_dropped_before_its_signature() {
    let mut hub = hub();
    let root = ControlsOnly::new(2);
    let mallory = ControlsOnly::new(4);
    hub.link_up(2, root.clone(), false);
    hub.link_up(4, mallory.clone(), false);
    let _events = watch(&mut hub, &root);
    hub.handle_stream_control(
        2,
        parent_control(
            TRACK,
            StreamParent {
                generation: 7,
                parent: None,
                depth: 1,
            },
        ),
    );
    // Mallory's frame claims the watched publisher but carries Mallory's
    // signature.
    let mut forged = ShareFrame::sign(
        &mallory.device,
        (hub.scope.room_id, hub.scope.channel_id),
        TRACK,
        7,
        0,
        0,
        0,
        0,
        EncodedVideoFrame {
            track: TRACK,
            encoding: 0,
            temporal: 0,
            keyframe: true,
            capture_timestamp_us: 1,
            capture_unix_us: 0,
            codec: hub_core::wire::AudioCodecProfile::H264_ANNEXB,
            payload: vec![42],
        },
    )
    .unwrap();
    forged.origin.sharer_device_id = root.peer.peer.device_id;
    hub.receive_frame(inbound_frame(4, Arc::new(forged)));
    assert_eq!(
        hub.links[&4].forged, 0,
        "a link that is not the committed parent is never verified or counted"
    );
}

#[tokio::test(start_paused = true)]
async fn camera_budget_order_lowers_one_viewer_to_low_before_full() {
    use super::super::{
        ShareFrameRate, ShareQuality, ShareResolution, ShareSettings, StreamSettings,
    };
    let mut hub = hub();
    let peers: Vec<_> = (2..=6).map(ControlsOnly::new).collect();
    for (index, peer) in peers.iter().enumerate() {
        hub.link_up(index as u64 + 2, peer.clone(), false);
    }
    let (events, _events) = mpsc::channel(64);
    let mut settings = ShareSettings {
        quality: ShareQuality {
            resolution: ShareResolution::P1080,
            frame_rate: ShareFrameRate::Fps30,
            best_for: ShareBestFor::Motion,
        },
        stream: StreamSettings {
            codec: hub_core::wire::AudioCodecProfile::H264_ANNEXB,
            width: 1280,
            height: 720,
            fps: 30,
            audio: false,
            source: TrackKind::CAMERA,
            low: true,
        },
    };
    settings.stream.source = TrackKind::CAMERA;
    hub.start_share(settings, events).unwrap();
    let watching = StreamSubscribe {
        encoding: Some(0),
        max_temporal: 0,
        decoders: VideoDecoders::H264_ANNEXB,
        max_height: 720,
        ext: Default::default(),
    };
    for peer in &peers {
        hub.sharer_watch(peer.peer.peer, TrackKind::CAMERA, watching.clone());
    }
    settle().await;
    let serving = |peer: &Arc<ControlsOnly>| {
        peer.received
            .lock()
            .unwrap()
            .iter()
            .filter_map(|control| match control {
                StreamControl::Serving { serving, .. } => Some(serving.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    // The upload carries two camera main lanes; the third is lowered to the
    // low encoding with Serving UPLOAD, and the rest follow.
    assert!(
        serving(&peers[0])
            .iter()
            .all(|serving| serving.encoding == Some(0))
    );
    assert!(
        serving(&peers[1])
            .iter()
            .all(|serving| serving.encoding == Some(0))
    );
    for peer in &peers[2..] {
        assert!(
            serving(peer).iter().any(|serving| {
                serving.encoding == Some(1) && serving.reason == StreamServing::UPLOAD
            }),
            "{:?}",
            serving(peer)
        );
    }
    let live = hub.published.get(&TrackKind::CAMERA).expect("camera live");
    assert_eq!(live.tree.viewers().len(), 5);
}

/// A camera viewer moved under a relay leaves no lane of the encoding it got
/// at the root on its link.
#[tokio::test(start_paused = true)]
async fn a_camera_viewer_moved_under_a_relay_stops_the_lane_it_was_fed() {
    use super::super::{
        ShareFrameRate, ShareQuality, ShareResolution, ShareSettings, StreamSettings,
        tree::Placement,
    };
    let mut hub = hub();
    let viewer = ControlsOnly::new(2);
    let relay = ControlsOnly::new(3);
    hub.link_up(2, viewer.clone(), false);
    hub.link_up(3, relay.clone(), false);
    let (events, _events) = mpsc::channel(64);
    let settings = ShareSettings {
        quality: ShareQuality {
            resolution: ShareResolution::P720,
            frame_rate: ShareFrameRate::Fps30,
            best_for: ShareBestFor::Motion,
        },
        stream: StreamSettings {
            codec: hub_core::wire::AudioCodecProfile::H264_ANNEXB,
            width: 1280,
            height: 720,
            fps: 30,
            audio: false,
            source: TrackKind::CAMERA,
            low: true,
        },
    };
    hub.start_share(settings, events).unwrap();
    hub.sharer_watch(
        viewer.peer.peer,
        TrackKind::CAMERA,
        StreamSubscribe {
            encoding: Some(0),
            max_temporal: 0,
            decoders: VideoDecoders::H264_ANNEXB,
            max_height: 720,
            ext: Default::default(),
        },
    );
    settle().await;
    let main = LaneKey::own(TrackKind::CAMERA, 0);
    let has_main = |hub: &ShareHub| {
        hub.link_of(viewer.peer.peer)
            .and_then(|link| link.mux.as_ref())
            .is_some_and(|mux| mux.has_lane(main))
    };
    assert!(has_main(&hub), "a root child is fed main");
    hub.assign(
        TrackKind::CAMERA,
        viewer.peer.peer,
        Placement {
            parent: Some(relay.peer.peer),
            depth: 2,
        },
    );
    assert!(!has_main(&hub), "the main lane stops with the move");
}

/// A watch whose caller went away while its control went out is taken back
/// on the publisher too, so the publisher never feeds a watch nobody holds.
#[tokio::test(start_paused = true)]
async fn a_watch_whose_caller_went_away_unsubscribes_at_once() {
    let mut hub = hub();
    let root = ControlsOnly::new(2);
    hub.link_up(2, root.clone(), false);
    let (events, _events) = mpsc::channel(8);
    let (reply, answered) = oneshot::channel();
    drop(answered);
    hub.start_watch(
        WatchRequest {
            id: 1,
            sharer: root.peer.peer,
            track: TRACK,
            decoders: VideoDecoders::H264_ANNEXB,
            ask: WatchAsk::MAIN,
            events,
        },
        &mut Some(reply),
    )
    .expect("the watch goes out");
    settle().await;
    let sent = root.received.lock().unwrap().clone();
    assert!(
        matches!(
            sent.as_slice(),
            [
                ..,
                StreamControl::Subscribe { .. },
                StreamControl::Unsubscribe { .. }
            ]
        ),
        "{sent:?}"
    );
    assert!(hub.subscriptions.is_empty());
}

/// A watch of a camera starts without a link to its publisher: it waits,
/// the link manager brings the link up, and only then does its control go
/// out.
#[tokio::test(start_paused = true)]
async fn a_watch_without_a_link_sends_its_control_when_the_link_stands() {
    let mut hub = hub();
    let root = ControlsOnly::new(2);
    let (events, _events) = mpsc::channel(8);
    let (reply, mut answered) = oneshot::channel();
    let mut reply = Some(reply);
    hub.start_watch(
        WatchRequest {
            id: 1,
            sharer: root.peer.peer,
            track: TRACK,
            decoders: VideoDecoders::H264_ANNEXB,
            ask: WatchAsk::MAIN,
            events,
        },
        &mut reply,
    )
    .expect("the watch waits for its link");
    assert!(answered.try_recv().is_err(), "no answer before the link");
    assert!(
        root.received.lock().unwrap().is_empty(),
        "no watch goes out without a link"
    );
    assert_eq!(
        hub.subscriptions_link_wants(),
        LinkWants {
            peers: BTreeSet::from([root.peer.peer]),
            upstream: BTreeSet::from([root.peer.peer]),
            downstream: BTreeSet::new(),
        },
        "the link manager is asked for the publisher, which it dials"
    );
    hub.link_up(2, root.clone(), false);
    settle().await;
    assert!(matches!(answered.try_recv(), Ok(Ok(()))));
    assert!(root.received.lock().unwrap().iter().any(|control| {
        matches!(control, StreamControl::Subscribe { track, .. } if *track == TRACK)
    }));
}

/// A watch whose publisher stays unreachable is refused only when
/// [`super::super::LINK_WAIT`] is over, never at once.
#[tokio::test(start_paused = true)]
async fn a_watch_is_unreachable_only_after_the_link_wait() {
    let mut hub = hub();
    let root = ControlsOnly::new(2);
    let (events, _events) = mpsc::channel(8);
    let (reply, mut answered) = oneshot::channel();
    let mut reply = Some(reply);
    hub.start_watch(
        WatchRequest {
            id: 1,
            sharer: root.peer.peer,
            track: TRACK,
            decoders: VideoDecoders::H264_ANNEXB,
            ask: WatchAsk::MAIN,
            events,
        },
        &mut reply,
    )
    .expect("the watch waits for its link");
    tokio::time::advance(super::super::LINK_WAIT / 2).await;
    hub.viewer_tick_all();
    assert!(answered.try_recv().is_err(), "not before the wait ends");
    tokio::time::advance(super::super::LINK_WAIT).await;
    hub.viewer_tick_all();
    assert!(matches!(
        answered.try_recv(),
        Ok(Err(ScreenShareError::SharerUnreachable))
    ));
    assert!(hub.subscriptions.is_empty());
}

/// `frame` as link `serial`'s reader hands it to the hub.
fn inbound_frame(serial: u64, frame: Arc<ShareFrame>) -> InboundFrame {
    InboundFrame::for_test(serial, frame)
}
