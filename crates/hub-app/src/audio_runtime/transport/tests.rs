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
    for bytes in [vec![4, 0x2a], vec![2, 16, 0x2a], critical] {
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

#[tokio::test(start_paused = true)]
async fn video_key_grants_share_the_stream_control_budget() {
    let now = tokio::time::Instant::now();
    let mut streams = crate::audio_runtime::ForwardAdmission::with_burst(
        now,
        crate::audio_runtime::STREAM_CONTROL_BURST,
    );
    for _ in 0..crate::audio_runtime::STREAM_CONTROL_BURST {
        assert!(!stream_budget_spent(&mut streams));
    }
    assert!(stream_budget_spent(&mut streams), "the burst is spent");

    // A normal rotation sends one key a minute and never reaches the burst.
    let mut streams = crate::audio_runtime::ForwardAdmission::with_burst(
        now,
        crate::audio_runtime::STREAM_CONTROL_BURST,
    );
    for _ in 0..10 {
        assert!(!stream_budget_spent(&mut streams));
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
