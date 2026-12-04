use hub_audio::ReceiverReport;
use hub_core::{
    audio::{AudioCodecProfile, AudioParticipant, AudioScope, AudioScopeKind, AudioSessionContext},
    audio_session::{AudioSessionParameters, AudioSessionParticipantBinding},
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, AudioSessionId, DeviceId, IrohEndpointId, ManifestId, PacketId},
    limits::{
        AUDIO_CHANNELS, AUDIO_FRAME_DURATION_MS, AUDIO_MAX_BITRATE_BPS, AUDIO_MAX_DURATION_MS,
        AUDIO_MIN_BITRATE_BPS, AUDIO_SAMPLE_RATE_HZ,
    },
    video_media::{StreamControl, StreamInfo, TrackKind},
    wire::{AudioAdmissionSecret, derive_audio_admission_capability_id},
};

use super::*;

/// Review N4: what a receiver report may say NetEq holds is the wire's own bound.
#[test]
fn the_reported_queue_bound_is_the_wire_bound() {
    assert_eq!(
        u16::from(hub_audio::RECEIVER_REPORT_MAX_QUEUE_FRAMES),
        hub_core::limits::AUDIO_JITTER_BUFFER_FRAMES
    );
}

#[test]
fn receiver_report_bridge_keeps_wire_observations_and_local_sender_feedback_separate() {
    let parameters = parameters();
    let wire = wire_report(
        4,
        parameters,
        ReceiverReport {
            transport_epoch: parameters.transport_epoch,
            highest_sequence: 25,
            received_frames: 22,
            lost_frames: 3,
            late_frames: 2,
            jitter_ms: 17,
            queue_frames: 5,
            send_pressure_drops: 9,
            rtt_ms: 80,
            interval_ms: 500,
        },
    );

    wire.validate_exact(parameters).unwrap();
    assert_eq!(wire.report_sequence, 4);
    assert_eq!(wire.jitter_us, 17_000);
    assert_eq!(wire.queue_depth_frames, 5);

    let engine = engine_report(wire, 7, 63);
    assert_eq!(engine.send_pressure_drops, 7);
    assert_eq!(engine.rtt_ms, 63);
    assert_eq!(engine.jitter_ms, 17);
    assert_eq!(engine.received_frames, 22);
    assert_eq!(engine.lost_frames, 3);
}

#[test]
fn a_newer_peers_control_is_skipped_and_a_malformed_one_ends_the_link() {
    let read = |bytes: &[u8]| {
        decode_canonical_body::<MediaControlMessage>(bytes).map_err(FrameIoError::Canonical)
    };
    let mut critical = encode_canonical_body(&MediaControlMessage::Stream(StreamControl::Info {
        track: TrackKind::SCREEN,
        info: StreamInfo {
            generation: 1,
            sound: false,
            encodings: hub_core::bounded::BoundedVec::new(vec![
                hub_core::video_media::EncodingInfo {
                    id: 0,
                    codec: AudioCodecProfile::VP8,
                    width: 640,
                    height: 360,
                    fps: 15,
                    bitrate_kbps: 600,
                    temporal_layers: 0,
                    ext: Default::default(),
                },
            ])
            .unwrap(),
            ext: Default::default(),
        },
    }))
    .unwrap();
    critical.extend_from_slice(&[3, 5, 1, 0]);
    // An unknown kind, a screen-share control of an unknown tag, a critical
    // field: each is skipped.
    for bytes in [vec![5, 0x2a], vec![2, 30, 0x2a], critical] {
        assert!(unreadable_control(&read(&bytes)), "{bytes:?}");
    }
    // A known kind cut short, a read failure and a control this build reads
    // are not.
    for bytes in [vec![0], vec![2, 1]] {
        assert!(!unreadable_control(&read(&bytes)), "{bytes:?}");
    }
    assert!(!unreadable_control(&Err(FrameIoError::ReadTimeout)));
    assert!(!unreadable_control(&read(&[2, 2, 2])));
}

#[test]
fn selected_rtt_conversion_is_bounded() {
    assert_eq!(selected_rtt_ms(None), 0);
    assert_eq!(selected_rtt_ms(Some(Duration::from_millis(42))), 42);
    assert_eq!(selected_rtt_ms(Some(Duration::from_secs(70))), 10_000);
}

fn budget_info() -> StreamInfo {
    StreamInfo {
        generation: 1,
        sound: false,
        encodings: hub_core::bounded::BoundedVec::new(vec![hub_core::video_media::EncodingInfo {
            id: 0,
            codec: AudioCodecProfile::H264_ANNEXB,
            width: 1_280,
            height: 720,
            fps: 30,
            bitrate_kbps: 2_500,
            temporal_layers: 0,
            ext: Default::default(),
        }])
        .unwrap(),
        ext: Default::default(),
    }
}

fn budget_grant() -> SignedMediaKeyGrant {
    let aad = hub_core::audio_media::MediaKeyGrantAad {
        version: WireVersion::new(),
        room_id: hub_core::ids::RoomId::from_bytes([1; 32]),
        channel_id: hub_core::ids::RoomChannelId::from_bytes([2; 32]),
        session_id: AudioSessionId::from_bytes([3; 16]),
        sender_account_id: AccountId::from_bytes([4; 32]),
        sender_device_id: DeviceId::from_bytes([5; 32]),
        sender_device_generation: 1,
        receiver_account_id: AccountId::from_bytes([6; 32]),
        receiver_device_id: DeviceId::from_bytes([7; 32]),
        receiver_device_generation: 1,
        receiver_encryption_key_id: hub_core::ids::EncryptionKeyId::from_bytes([8; 32]),
        key_epoch: 1,
        grant_sequence: 1,
        issued_at_ms: 1,
        expires_at_ms: 2,
    };
    SignedMediaKeyGrant {
        version: WireVersion::new(),
        unsigned: hub_core::audio_media::MediaKeyGrantUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            aad,
            hpke_enc: hub_core::wire::HpkeEncapsulation::from_bytes([9; 32]),
            wrapped_key: hub_core::wire::ContentKeyCiphertext::from_bytes([10; 48]),
        },
        device_signature: hub_core::wire::Ed25519Signature::from_bytes([11; 64]),
    }
}

/// The controls a 1:1 call's first second sends on one link when both sides
/// publish and watch camera and screen.
fn first_second_burst() -> Vec<MediaControlMessage> {
    let stream = |control| MediaControlMessage::Stream(control);
    let info = || budget_info();
    let subscribe = || StreamControl::Subscribe {
        track: TrackKind::CAMERA,
        request: hub_core::video_media::StreamSubscribe {
            encoding: Some(0),
            max_temporal: 0,
            decoders: hub_core::video_media::VideoDecoders::H264_ANNEXB,
            max_height: 0,
            ext: Default::default(),
        },
    };
    let serving = || StreamControl::Serving {
        track: TrackKind::CAMERA,
        serving: hub_core::video_media::StreamServing {
            generation: 1,
            encoding: Some(1),
            reason: hub_core::video_media::StreamServing::RELAY_BUDGET,
            ext: Default::default(),
        },
    };
    let parent = || StreamControl::Parent {
        track: TrackKind::CAMERA,
        parent: hub_core::video_media::StreamParent {
            generation: 1,
            parent: None,
            depth: 1,
        },
    };
    let capacity = || StreamControl::Capacity {
        track: TrackKind::SCREEN,
        capacity: hub_core::video_media::StreamCapacity {
            generation: 1,
            children: 8,
            relayed_children: 8,
        },
    };
    let progress = || StreamControl::Progress {
        track: TrackKind::SCREEN,
        progress: hub_core::video_media::StreamProgress {
            generation: 1,
            encoding: 0,
            sequence: 1,
        },
    };
    let report = || {
        MediaControlMessage::ReceiverReport(hub_core::audio_session::AudioReceiverReport {
            version: WireVersion::new(),
            session_id: AudioSessionId::from_bytes([1; 16]),
            transport_epoch: 1,
            report_sequence: 1,
            highest_sequence: 1,
            interval_ms: 500,
            received_frames: 1,
            lost_frames: 0,
            late_frames: 0,
            queue_depth_frames: 0,
            jitter_us: 0,
        })
    };
    vec![
        stream(StreamControl::Info {
            track: TrackKind::CAMERA,
            info: info(),
        }),
        stream(StreamControl::Info {
            track: TrackKind::SCREEN,
            info: info(),
        }),
        stream(subscribe()),
        stream(subscribe()),
        stream(StreamControl::Info {
            track: TrackKind::CAMERA,
            info: info(),
        }),
        stream(serving()),
        stream(parent()),
        stream(StreamControl::Info {
            track: TrackKind::SCREEN,
            info: info(),
        }),
        stream(serving()),
        stream(parent()),
        MediaControlMessage::VideoKey(budget_grant()),
        report(),
        report(),
        stream(capacity()),
        stream(capacity()),
        stream(progress()),
        stream(progress()),
    ]
}

#[tokio::test(start_paused = true)]
async fn the_control_budget_holds_a_dual_track_calls_first_second_and_limits_video_keys() {
    let now = tokio::time::Instant::now();
    let mut reports = crate::audio_runtime::ForwardAdmission::with_burst(
        now,
        crate::audio_runtime::RECEIVER_REPORT_BURST,
    );
    let mut streams = crate::audio_runtime::ForwardAdmission::with_burst(
        now,
        crate::audio_runtime::STREAM_CONTROL_BURST,
    );
    let burst = first_second_burst();
    assert_eq!(burst.len(), 17);
    for control in &burst {
        assert!(
            control_budget_allows(control, &mut reports, &mut streams, now),
            "{control:?} fits the first second's budget"
        );
    }

    // Video key grants share the stream-control budget.
    let key = MediaControlMessage::VideoKey(budget_grant());
    let mut reports = crate::audio_runtime::ForwardAdmission::with_burst(
        now,
        crate::audio_runtime::RECEIVER_REPORT_BURST,
    );
    let mut streams = crate::audio_runtime::ForwardAdmission::with_burst(
        now,
        crate::audio_runtime::STREAM_CONTROL_BURST,
    );
    for index in 0..65 {
        assert_eq!(
            control_budget_allows(&key, &mut reports, &mut streams, now),
            index < crate::audio_runtime::STREAM_CONTROL_BURST,
            "key {index}"
        );
    }

    // A normal rotation sends one key a minute and never reaches the burst.
    let mut reports = crate::audio_runtime::ForwardAdmission::with_burst(
        now,
        crate::audio_runtime::RECEIVER_REPORT_BURST,
    );
    let mut streams = crate::audio_runtime::ForwardAdmission::with_burst(
        now,
        crate::audio_runtime::STREAM_CONTROL_BURST,
    );
    for _ in 0..10 {
        assert!(control_budget_allows(
            &key,
            &mut reports,
            &mut streams,
            tokio::time::Instant::now()
        ));
        tokio::time::advance(Duration::from_secs(60)).await;
    }
}

fn parameters() -> AudioSessionParameters {
    let offerer = participant(2, 3, 4, 5);
    let answerer = participant(6, 7, 8, 9);
    let context = AudioSessionContext {
        session_id: AudioSessionId::from_bytes([1; 16]),
        offerer,
        answerer,
        scope: AudioScope {
            kind: AudioScopeKind::DIRECT,
            room_id: None,
            room_authority: None,
        },
        codec_profile: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
        channels: AUDIO_CHANNELS,
        sample_rate_hz: AUDIO_SAMPLE_RATE_HZ,
        frame_duration_ms: AUDIO_FRAME_DURATION_MS,
        min_bitrate_bps: AUDIO_MIN_BITRATE_BPS,
        max_bitrate_bps: AUDIO_MAX_BITRATE_BPS,
        max_duration_ms: AUDIO_MAX_DURATION_MS,
    };
    AudioSessionParameters {
        context,
        offer_packet_id: PacketId::from_bytes([10; 32]),
        admission_capability_id: derive_audio_admission_capability_id(
            &AudioAdmissionSecret::from_bytes([15; 32]),
        ),
        offerer: AudioSessionParticipantBinding {
            participant: offerer,
            endpoint_id: IrohEndpointId::from_bytes([11; 32]),
        },
        answerer: AudioSessionParticipantBinding {
            participant: answerer,
            endpoint_id: IrohEndpointId::from_bytes([13; 32]),
        },
        selected_bitrate_bps: 24_000,
        transport_epoch: 2,
        accepted_at_ms: 1_000,
        absolute_deadline_ms: 1_000 + AUDIO_MAX_DURATION_MS,
    }
}

fn participant(account: u8, device: u8, generation: u32, manifest: u8) -> AudioParticipant {
    AudioParticipant {
        account_id: AccountId::from_bytes([account; 32]),
        device_id: DeviceId::from_bytes([device; 32]),
        device_generation: generation,
        manifest_id: ManifestId::from_bytes([manifest; 32]),
    }
}
