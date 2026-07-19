use hub_audio::{
    DecodedPlayout, EncoderSettings, FLAG_FEC, FRAME_SAMPLES_PER_CHANNEL, LiveEncoder,
    LivePlayoutEngine, MediaBinding, MediaDatagram, PlayoutSource,
};

fn binding() -> MediaBinding {
    MediaBinding {
        session_id: [7; 16],
        transport_epoch: 3,
    }
}

fn pcm_frame(phase: usize) -> Vec<i16> {
    (0..FRAME_SAMPLES_PER_CHANNEL)
        .map(|sample| (((sample + phase) % 400) as i16 - 200) * 40)
        .collect()
}

fn encoded_frames(fec: bool) -> Vec<MediaDatagram> {
    let mut encoder = LiveEncoder::new(EncoderSettings {
        bitrate_bps: 24_000,
        fec,
        packet_loss_percent: if fec { 20 } else { 0 },
    })
    .unwrap();
    (0..4)
        .map(|sequence| MediaDatagram {
            binding: binding(),
            flags: if fec { FLAG_FEC } else { 0 },
            sequence,
            capture_timestamp_us: 1_000_000 + sequence * 20_000,
            payload: encoder
                .encode(&pcm_frame(sequence as usize * FRAME_SAMPLES_PER_CHANNEL))
                .unwrap(),
        })
        .collect()
}

fn expect_frame(playout: DecodedPlayout, sequence: u64, source: PlayoutSource) {
    let DecodedPlayout::Frame {
        sequence: actual,
        pcm,
        source: actual_source,
    } = playout
    else {
        panic!("expected decoded frame")
    };
    assert_eq!(actual, sequence);
    assert_eq!(actual_source, source);
    assert_eq!(pcm.len(), FRAME_SAMPLES_PER_CHANNEL);
}

#[test]
fn missing_frame_uses_following_packet_fec_without_consuming_it() {
    let frames = encoded_frames(true);
    let mut engine = LivePlayoutEngine::new(binding()).unwrap();
    engine.push(frames[0].clone()).unwrap();
    engine.push(frames[2].clone()).unwrap();
    engine.push(frames[3].clone()).unwrap();

    expect_frame(engine.pop().unwrap(), 0, PlayoutSource::Packet);
    expect_frame(
        engine.pop().unwrap(),
        1,
        PlayoutSource::ForwardErrorCorrection,
    );
    expect_frame(engine.pop().unwrap(), 2, PlayoutSource::Packet);
}

#[test]
fn missing_frame_without_fec_uses_classical_plc() {
    let frames = encoded_frames(false);
    let mut engine = LivePlayoutEngine::new(binding()).unwrap();
    engine.push(frames[0].clone()).unwrap();
    engine.push(frames[2].clone()).unwrap();
    engine.push(frames[3].clone()).unwrap();

    expect_frame(engine.pop().unwrap(), 0, PlayoutSource::Packet);
    expect_frame(
        engine.pop().unwrap(),
        1,
        PlayoutSource::PacketLossConcealment,
    );
    expect_frame(engine.pop().unwrap(), 2, PlayoutSource::Packet);
}

#[test]
fn malformed_packet_is_concealed_without_stopping_playout() {
    let mut frames = encoded_frames(false);
    frames[0].payload = vec![0xff];
    let mut engine = LivePlayoutEngine::new(binding()).unwrap();
    for frame in frames.into_iter().take(3) {
        engine.push(frame).unwrap();
    }

    expect_frame(
        engine.pop().unwrap(),
        0,
        PlayoutSource::PacketLossConcealment,
    );
    expect_frame(engine.pop().unwrap(), 1, PlayoutSource::Packet);
}
