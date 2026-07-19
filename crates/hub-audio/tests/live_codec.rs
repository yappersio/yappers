use hub_audio::{
    EncoderSettings, FRAME_SAMPLES_PER_CHANNEL, LiveCodecError, LiveDecoder, LiveEncoder,
    MAX_MEDIA_PAYLOAD_BYTES,
};

fn settings() -> EncoderSettings {
    EncoderSettings {
        bitrate_bps: 24_000,
        fec: false,
        packet_loss_percent: 0,
    }
}

fn voice_frame(phase: usize) -> Vec<i16> {
    (0..FRAME_SAMPLES_PER_CHANNEL)
        .map(|sample| {
            let position = (sample + phase) as f32 / 48_000.0;
            (position.mul_add(440.0 * std::f32::consts::TAU, 0.0).sin() * 8_000.0) as i16
        })
        .collect()
}

#[test]
fn live_opus_round_trip_is_one_bounded_twenty_ms_frame() {
    let pcm = voice_frame(0);
    let mut encoder = LiveEncoder::new(settings()).unwrap();
    let packet = encoder.encode(&pcm).unwrap();
    assert!(!packet.is_empty());
    assert!(packet.len() <= MAX_MEDIA_PAYLOAD_BYTES);

    let decoded = LiveDecoder::new().unwrap().decode(&packet).unwrap();
    assert_eq!(decoded.len(), FRAME_SAMPLES_PER_CHANNEL);
    assert!(decoded.iter().any(|sample| *sample != 0));
}

#[test]
fn runtime_adaptation_preserves_encoder_state_and_bounds() {
    let mut encoder = LiveEncoder::new(settings()).unwrap();
    let adapted = EncoderSettings {
        bitrate_bps: 16_000,
        fec: true,
        packet_loss_percent: 20,
    };
    encoder.apply_settings(adapted).unwrap();
    assert_eq!(encoder.settings(), adapted);
    assert!(encoder.encode(&voice_frame(10)).unwrap().len() <= MAX_MEDIA_PAYLOAD_BYTES);

    for invalid in [
        EncoderSettings {
            bitrate_bps: 15_999,
            ..settings()
        },
        EncoderSettings {
            bitrate_bps: 48_001,
            ..settings()
        },
        EncoderSettings {
            packet_loss_percent: 31,
            ..settings()
        },
    ] {
        assert_eq!(
            encoder.apply_settings(invalid),
            Err(LiveCodecError::Settings)
        );
    }
}

#[test]
fn decoder_exposes_fec_and_classical_plc_without_empty_packet_ambiguity() {
    let fec = EncoderSettings {
        bitrate_bps: 24_000,
        fec: true,
        packet_loss_percent: 20,
    };
    let mut encoder = LiveEncoder::new(fec).unwrap();
    let first = encoder.encode(&voice_frame(0)).unwrap();
    let next = encoder
        .encode(&voice_frame(FRAME_SAMPLES_PER_CHANNEL))
        .unwrap();
    let mut decoder = LiveDecoder::new().unwrap();
    decoder.decode(&first).unwrap();
    assert_eq!(
        decoder.recover_fec(&next).unwrap().len(),
        FRAME_SAMPLES_PER_CHANNEL
    );
    assert_eq!(
        decoder.conceal_loss().unwrap().len(),
        FRAME_SAMPLES_PER_CHANNEL
    );
    assert_eq!(decoder.decode(&[]), Err(LiveCodecError::PacketSize));
    assert_eq!(
        decoder.recover_fec(&vec![0; MAX_MEDIA_PAYLOAD_BYTES + 1]),
        Err(LiveCodecError::PacketSize)
    );
}

#[test]
fn malformed_pcm_and_packet_fail_closed() {
    let mut encoder = LiveEncoder::new(settings()).unwrap();
    assert_eq!(
        encoder.encode(&vec![0; FRAME_SAMPLES_PER_CHANNEL - 1]),
        Err(LiveCodecError::PcmFrameSize)
    );
    let mut decoder = LiveDecoder::new().unwrap();
    assert_eq!(decoder.decode(&[0xff]), Err(LiveCodecError::Decode));
}
