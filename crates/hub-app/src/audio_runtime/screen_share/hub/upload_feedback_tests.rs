//! Component integration through actual ShareHub authoring/assignment/control paths.
//! No transport delivery/capacity proof is inferred from these control-only carriers.
use super::super::carrier::{CarrierError, CarrierFuture, FrameLane};
use super::super::frame::ShareFrame;
use super::*;
use hub_core::{
    ids::{AudioSessionId, RoomChannelId, RoomId},
    video_media::{
        ChildAction, StreamChild, StreamParent, StreamRefusal, StreamReport, StreamSubscribe,
        TrackKind,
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
    let (inbound, _) = mpsc::channel(8);
    let (link_wants, _) = watch::channel(BTreeSet::new());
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
    hub.start_watch(false, root.peer.peer, VideoDecoders::H264_ANNEXB, events)
        .expect("watch");
    hub.viewer_info(root.peer.peer, TRACK, stream_info());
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
    hub.viewer_parent(
        root.peer.peer,
        TRACK,
        StreamParent {
            generation: 7,
            parent: Some(old_parent.peer.peer),
            depth: 2,
        },
    );
    hub.viewer_parent(
        root.peer.peer,
        TRACK,
        StreamParent {
            generation: 7,
            parent: Some(parent.peer.peer),
            depth: 2,
        },
    );
    hub.viewer_tick();
    settle().await;
    assert_eq!(root.reports().len(), 1);
    assert_eq!(parent.reports(), root.reports());
    assert!(old_parent.reports().is_empty());
    hub.viewer_parent(
        root.peer.peer,
        TRACK,
        StreamParent {
            generation: 7,
            parent: None,
            depth: 1,
        },
    );
    hub.viewer_tick();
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
    hub.viewer_child(
        root.peer.peer,
        TRACK,
        StreamChild {
            generation: 7,
            child: child.peer.peer,
            action: ChildAction::ADD,
        },
    );
    let (binding, _, _) = hub.upload_link(3, true).expect("authorized child sender");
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
    hub.viewer_child(
        root.peer.peer,
        TRACK,
        StreamChild {
            generation: 7,
            child: child.peer.peer,
            action: ChildAction::PAUSE,
        },
    );
    let (paused, _, snapshot) = hub.upload_link(3, true).expect("paused owner remains");
    assert!(snapshot.paused);
    hub.handle_stream_control(3, report_control(changed_duplicate.clone()));
    assert_eq!(hub.upload_sampler.accepted_feedback(&paused), None);
    hub.viewer_child(
        root.peer.peer,
        TRACK,
        StreamChild {
            generation: 7,
            child: child.peer.peer,
            action: ChildAction::RESUME,
        },
    );
    let (resumed, _, _) = hub.upload_link(3, true).expect("resumed sender");
    assert!(!binding.matches(&resumed));
    assert_eq!(hub.upload_sampler.accepted_feedback(&resumed), None);
    hub.handle_stream_control(3, report_control(report(7)));
    assert_eq!(
        hub.upload_sampler.accepted_feedback(&resumed),
        Some(report(7))
    );
    hub.viewer_child(
        root.peer.peer,
        TRACK,
        StreamChild {
            generation: 7,
            child: child.peer.peer,
            action: ChildAction::REMOVE,
        },
    );
    assert!(hub.upload_link(3, true).is_none());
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
    hub.viewer_child(
        root.peer.peer,
        TRACK,
        StreamChild {
            generation: 7,
            child: child.peer.peer,
            action: ChildAction::ADD,
        },
    );
    let (old, _, _) = hub.upload_link(3, true).expect("first sender");
    let replacement = Arc::new(ControlsOnly {
        device: Arc::clone(&child.device),
        peer: child.peer,
        session: AudioSessionId::from_bytes([99; 16]),
        received: Mutex::new(Vec::new()),
    });
    hub.link_up(33, replacement.clone(), false);
    hub.viewer_child(
        root.peer.peer,
        TRACK,
        StreamChild {
            generation: 7,
            child: replacement.peer.peer,
            action: ChildAction::ADD,
        },
    );
    let (current, _, _) = hub.upload_link(33, true).expect("replacement sender");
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
                },
                stream: StreamSettings {
                    codec: hub_core::wire::AudioCodecProfile::H264_ANNEXB,
                    width: 1920,
                    height: 1080,
                    fps: 30,
                    audio: false,
                    source: hub_core::video_media::TrackKind::SCREEN,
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
    hub.sharer_watch(parent.peer.peer, watching.clone());
    hub.sharer_watch(moved.peer.peer, watching.clone());
    assert_eq!(hub.sharer.as_ref().unwrap().tree.root_children().len(), 2);
    hub.sharer_capacity(
        moved.peer.peer,
        StreamCapacity {
            generation,
            children: 8,
            relayed_children: 8,
        },
    );
    hub.sharer_watch(descendant.peer.peer, watching);
    assert_eq!(
        hub.sharer
            .as_ref()
            .unwrap()
            .tree
            .placement(descendant.peer.peer)
            .unwrap()
            .parent,
        Some(moved.peer.peer)
    );
    hub.sharer_capacity(
        parent.peer.peer,
        StreamCapacity {
            generation,
            children: 8,
            relayed_children: 8,
        },
    );
    let bitrate = hub.sharer.as_ref().unwrap().rate.bitrate_bps();
    assert!(hub.upload.record(
        super::super::upload_estimate::UploadWindow {
            failures: 1,
            ..Default::default()
        },
        Instant::now() + Duration::from_secs(1)
    ));
    hub.reconsider_upload_room();
    let sharer = hub.sharer.as_ref().unwrap();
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
        hub.links.get(&3).unwrap().share_sender.is_none(),
        "new relayed ownership drops only old direct sender"
    );
    assert!(hub.links.get(&2).unwrap().share_sender.is_some());
    let before = sharer.tree.placed();
    hub.reconsider_upload_room();
    assert_eq!(
        hub.sharer.as_ref().unwrap().tree.placed(),
        before,
        "an unchanged next tick does not churn placement"
    );

    // The same ownership rule applies to a relay's capacity report. Remove
    // its old child producer before assigning that child to the other parent.
    hub.sharer_capacity(
        moved.peer.peer,
        StreamCapacity {
            generation,
            children: 0,
            relayed_children: 0,
        },
    );
    assert_eq!(hub.sharer.as_ref().unwrap().rate.bitrate_bps(), bitrate);
    assert_eq!(
        hub.sharer
            .as_ref()
            .unwrap()
            .tree
            .placement(descendant.peer.peer)
            .unwrap()
            .parent,
        Some(parent.peer.peer)
    );
    assert_eq!(
        hub.sharer
            .as_ref()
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
        hub.start_watch(false, root.peer.peer, VideoDecoders::H264_ANNEXB, events),
        Err(ScreenShareError::SharerUnreachable)
    ));
    hub.handle_input(HubInput::StreamPermissions(BTreeSet::from([root
        .peer
        .peer])));
    hub.handle_stream_control(2, info_control(TRACK, info.clone()));
    assert!(hub.announced.contains_key(&root.peer.peer));
    let mut events = watch(&mut hub, &root);
    hub.viewer_child(
        root.peer.peer,
        TRACK,
        StreamChild {
            generation: 7,
            child: child.peer.peer,
            action: ChildAction::ADD,
        },
    );
    assert!(
        hub.viewer
            .as_ref()
            .unwrap()
            .children
            .contains(&child.peer.peer)
    );
    assert!(hub.link_of(child.peer.peer).unwrap().relay_sender.is_some());
    hub.handle_input(HubInput::StreamPermissions(BTreeSet::new()));
    assert!(hub.viewer.is_none());
    assert!(hub.announced.is_empty());
    assert!(hub.link_of(child.peer.peer).unwrap().relay_sender.is_none());
    let mut ended = false;
    while let Ok(event) = events.try_recv() {
        ended |= matches!(event, ViewerEvent::Ended(WatchEnd::Unavailable));
    }
    assert!(ended);
    // Subsequent controls cannot recreate child placement or announcement.
    hub.handle_stream_control(2, info_control(TRACK, info));
    hub.viewer_child(
        root.peer.peer,
        TRACK,
        StreamChild {
            generation: 7,
            child: child.peer.peer,
            action: ChildAction::ADD,
        },
    );
    assert!(hub.viewer.is_none());
    assert!(hub.announced.is_empty());
    // DM call policy is independent from channel permissions.
    hub.scope.key = ShareScopeKey::Call {
        call_id: AudioSessionId::from_bytes([9; 16]),
    };
    let (events, _) = mpsc::channel(8);
    assert!(
        hub.start_watch(false, root.peer.peer, VideoDecoders::H264_ANNEXB, events)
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
        hub.viewer_child(
            root.peer.peer,
            TRACK,
            StreamChild {
                generation: 7,
                child: ControlsOnly::new(index).peer.peer,
                action: ChildAction::ADD,
            },
        );
    }
    let wants = hub.viewer_link_wants();
    assert_eq!(
        wants.len(),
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
    hub.open_watch(0, true, root.peer.peer, VideoDecoders::H264_ANNEXB, sender)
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
        EncodedVideoFrame {
            keyframe: true,
            capture_timestamp_us: 0,
            codec: info.codec().unwrap(),
            payload: vec![42],
        },
    )
    .unwrap()
    .into();
    for serial in [999, 2] {
        hub.receive_frame(InboundFrame {
            serial,
            frame: Arc::clone(&frame),
        });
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
    hub.handle_input(HubInput::DecoderQueue(0, 3));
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

#[tokio::test]
async fn camera_preparation_is_bounded_authorized_and_incarnation_guarded_before_info() {
    use hub_core::voice_state::VoiceJoinId;
    let mut hub = hub();
    let join_id = VoiceJoinId::from_bytes([3; 16]);
    hub.scope.key = ShareScopeKey::Space {
        room_id: hub.scope.room_id,
        channel_id: hub.scope.channel_id,
        join_id,
    };
    let peers: Vec<_> = (10..15).map(|id| ControlsOnly::new(id).peer.peer).collect();
    hub.handle_input(HubInput::StreamPermissions(peers.iter().copied().collect()));
    assert!(hub.announced.is_empty());
    hub.prepare_cameras(
        join_id,
        peers[..super::super::cameras::CAMERA_LIMIT].to_vec(),
    )
    .unwrap();
    assert_eq!(
        hub.viewer_link_wants().len(),
        super::super::cameras::CAMERA_LIMIT
    );
    assert!(hub.prepare_cameras(join_id, peers.clone()).is_err());
    assert!(
        hub.prepare_cameras(VoiceJoinId::from_bytes([4; 16]), vec![])
            .is_err()
    );
    assert!(!hub.viewer_link_wants().is_empty());
    hub.handle_input(HubInput::StreamPermissions(BTreeSet::new()));
    assert!(hub.viewer_link_wants().is_empty());
    hub.handle_input(HubInput::StreamPermissions(peers.iter().copied().collect()));
    hub.stop_watches(WatchEnd::Stopped).unwrap();
    assert!(hub.viewer_link_wants().is_empty());
}

#[tokio::test(start_paused = true)]
async fn camera_intent_refuses_relay_parent_and_child_before_stream_info() {
    for assign_parent in [false, true] {
        let mut hub = hub();
        let root = ControlsOnly::new(2);
        let relay = ControlsOnly::new(3);
        hub.link_up(2, root.clone(), false);
        hub.link_up(3, relay.clone(), false);
        let info = stream_info();
        hub.handle_stream_control(
            2,
            info_control(hub_core::video_media::TrackKind::CAMERA, info),
        );
        let (events, mut received) = mpsc::channel(8);
        hub.open_watch(1, true, root.peer.peer, VideoDecoders::H264_ANNEXB, events)
            .unwrap();
        let status = hub.with_watch(1, |hub| hub.watch_status()).unwrap();
        assert!(status.generation.is_none());
        if assign_parent {
            hub.handle_stream_control(
                2,
                parent_control(
                    hub_core::video_media::TrackKind::CAMERA,
                    StreamParent {
                        generation: 7,
                        parent: Some(relay.peer.peer),
                        depth: 2,
                    },
                ),
            );
            assert!(!hub.cameras.contains_key(&root.peer.peer));
            assert!(matches!(
                received.try_recv(),
                Ok(ViewerEvent::Ended(WatchEnd::Unavailable))
            ));
        } else {
            // The REMOVE names another generation, so the answer shows which one was answered.
            for (generation, action) in [(7, ChildAction::ADD), (9, ChildAction::REMOVE)] {
                hub.handle_stream_control(
                    2,
                    child_control(
                        hub_core::video_media::TrackKind::CAMERA,
                        StreamChild {
                            generation,
                            child: relay.peer.peer,
                            action,
                        },
                    ),
                );
            }
            settle().await;
            // Only the ADD is answered: a REMOVE coming back is never reflected again.
            let received = root.received.lock().unwrap();
            let children: Vec<_> = received
                .iter()
                .filter_map(|control| match control {
                    StreamControl::Child { child, .. } => Some(*child),
                    _ => None,
                })
                .collect();
            assert_eq!(children.len(), 1);
            assert_eq!(children[0].child, relay.peer.peer);
            assert_eq!(children[0].action, ChildAction::REMOVE);
            assert_eq!(children[0].generation, 7);
            drop(received);
            assert!(!hub.viewer_link_wants().contains(&relay.peer.peer));
        }
        assert!(hub.link_of(relay.peer.peer).unwrap().relay_sender.is_none());
    }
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
    hub.open_watch(1, true, root.peer.peer, VideoDecoders::H264_ANNEXB, events)
        .unwrap();
    hub.handle_stream_control(
        2,
        refused_control(
            hub_core::video_media::TrackKind::CAMERA,
            hub_core::video_media::StreamRefusal::FULL,
        ),
    );
    assert!(hub.cameras.is_empty());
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

#[tokio::test]
async fn a_camera_watch_drops_frames_past_the_camera_cap() {
    let mut hub = hub();
    let root = ControlsOnly::new(2);
    hub.link_up(2, root.clone(), false);
    let info = stream_info();
    hub.handle_stream_control(
        2,
        info_control(hub_core::video_media::TrackKind::CAMERA, info.clone()),
    );
    let (events, _events) = mpsc::channel(32);
    hub.open_watch(0, true, root.peer.peer, VideoDecoders::H264_ANNEXB, events)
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
    let cap = super::super::viewer::CAMERA_FRAME_MAX_BYTES;
    for (payload, received) in [(cap, 0), (cap / 2, 1)] {
        let frame = ShareFrame::sign(
            &root.device,
            (hub.scope.room_id, hub.scope.channel_id),
            hub_core::video_media::TrackKind::CAMERA,
            7,
            0,
            EncodedVideoFrame {
                keyframe: true,
                capture_timestamp_us: 0,
                codec: info.codec().unwrap(),
                payload: vec![0; payload],
            },
        )
        .unwrap();
        hub.receive_frame(InboundFrame {
            serial: 2,
            frame: frame.into(),
        });
        let totals = hub.with_watch(0, |hub| hub.watch_status()).unwrap().totals;
        assert_eq!(totals.received_frames, received);
    }
}
