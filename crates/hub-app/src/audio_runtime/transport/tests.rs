use hub_audio::ReceiverReport;
use hub_core::{
    audio::{AudioCodecProfile, AudioParticipant, AudioScope, AudioScopeKind, AudioSessionContext},
    audio_session::{AudioSessionParameters, AudioSessionParticipantBinding},
    ids::{AccountId, AudioSessionId, DeviceId, IrohEndpointId, ManifestId, PacketId},
    limits::{
        AUDIO_CHANNELS, AUDIO_FRAME_DURATION_MS, AUDIO_MAX_BITRATE_BPS, AUDIO_MAX_DURATION_MS,
        AUDIO_MIN_BITRATE_BPS, AUDIO_SAMPLE_RATE_HZ,
    },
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
fn selected_rtt_conversion_is_bounded() {
    assert_eq!(selected_rtt_ms(None), 0);
    assert_eq!(selected_rtt_ms(Some(Duration::from_millis(42))), 42);
    assert_eq!(selected_rtt_ms(Some(Duration::from_secs(70))), 10_000);
}

#[test]
fn session_metrics_include_partial_reports_and_saturate() {
    let mut metrics = LiveAudioSessionMetrics {
        sent_frames: u64::MAX,
        playout_frames: u64::MAX,
        packet_frames: u64::MAX,
        send_pressure_drops: u64::MAX,
        ..LiveAudioSessionMetrics::default()
    };
    metrics.observe_sent_frame();
    metrics.observe_playout(PlayoutSource::Packet);
    metrics.observe_send_pressure_drop();
    metrics.observe_receiver_report(ReceiverReport {
        transport_epoch: 2,
        highest_sequence: 3,
        received_frames: 2,
        lost_frames: 1,
        late_frames: 1,
        jitter_ms: 19,
        queue_frames: 3,
        send_pressure_drops: 0,
        rtt_ms: 0,
        interval_ms: hub_audio::RECEIVER_REPORT_INTERVAL_MS,
    });
    metrics.observe_receiver_report(ReceiverReport {
        transport_epoch: 2,
        highest_sequence: 4,
        received_frames: 1,
        lost_frames: 0,
        late_frames: 0,
        jitter_ms: 7,
        queue_frames: 1,
        send_pressure_drops: 0,
        rtt_ms: 0,
        interval_ms: hub_audio::RECEIVER_REPORT_INTERVAL_MS,
    });

    assert_eq!(metrics.sent_frames, u64::MAX);
    assert_eq!(metrics.playout_frames, u64::MAX);
    assert_eq!(metrics.packet_frames, u64::MAX);
    assert_eq!(metrics.send_pressure_drops, u64::MAX);
    assert_eq!(metrics.received_frames, 3);
    assert_eq!(metrics.lost_frames, 1);
    assert_eq!(metrics.late_frames, 1);
    assert_eq!(metrics.max_jitter_ms, 19);
    assert_eq!(metrics.max_queue_frames, 3);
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
            addressing_generation: 12,
        },
        answerer: AudioSessionParticipantBinding {
            participant: answerer,
            endpoint_id: IrohEndpointId::from_bytes([13; 32]),
            addressing_generation: 14,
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
