use hub_audio::{
    FLAG_DISCONTINUOUS, FLAG_FEC, FRAME_TIMESTAMP_STEP_US, JitterBuffer, MAX_MEDIA_PAYLOAD_BYTES,
    MEDIA_HEADER_BYTES, MediaBinding, MediaDatagram, MediaDatagramError, Playout,
    decode_media_datagram, encode_media_datagram,
};

fn binding() -> MediaBinding {
    MediaBinding {
        session_id: [0xAB; 16],
        transport_epoch: 7,
    }
}

fn frame() -> MediaDatagram {
    MediaDatagram {
        binding: binding(),
        flags: FLAG_FEC | FLAG_DISCONTINUOUS,
        sequence: 42,
        capture_timestamp_us: 1_000_000,
        payload: vec![1, 2, 3, 4],
    }
}

#[test]
fn a_frame_round_trips_with_a_seventeen_byte_header() {
    let encoded = encode_media_datagram(&frame()).unwrap();

    assert_eq!(MEDIA_HEADER_BYTES, 17);
    assert_eq!(encoded.len(), 17 + 4);
    assert_eq!(encoded[0], (FLAG_FEC | FLAG_DISCONTINUOUS) as u8);
    assert_eq!(&encoded[1..9], &42u64.to_le_bytes());
    assert_eq!(&encoded[9..17], &1_000_000u64.to_le_bytes());
    assert_eq!(&encoded[17..], &[1, 2, 3, 4]);
    assert_eq!(decode_media_datagram(&encoded, binding()).unwrap(), frame());
}

#[test]
fn payload_bounds_are_exact() {
    let mut valid = frame();
    valid.payload = vec![1; MAX_MEDIA_PAYLOAD_BYTES];
    let encoded = encode_media_datagram(&valid).unwrap();
    assert_eq!(encoded.len(), MEDIA_HEADER_BYTES + MAX_MEDIA_PAYLOAD_BYTES);
    assert_eq!(decode_media_datagram(&encoded, binding()).unwrap(), valid);

    valid.payload.clear();
    assert_eq!(
        encode_media_datagram(&valid),
        Err(MediaDatagramError::PayloadSize(0))
    );
    valid.payload = vec![1; MAX_MEDIA_PAYLOAD_BYTES + 1];
    assert_eq!(
        encode_media_datagram(&valid),
        Err(MediaDatagramError::PayloadSize(MAX_MEDIA_PAYLOAD_BYTES + 1))
    );
    assert_eq!(
        decode_media_datagram(
            &[0; MEDIA_HEADER_BYTES + MAX_MEDIA_PAYLOAD_BYTES + 1],
            binding()
        ),
        Err(MediaDatagramError::PayloadSize(MAX_MEDIA_PAYLOAD_BYTES + 1))
    );
}

#[test]
fn a_short_or_empty_frame_fails_closed() {
    let encoded = encode_media_datagram(&frame()).unwrap();
    assert_eq!(
        decode_media_datagram(&encoded[..MEDIA_HEADER_BYTES - 1], binding()),
        Err(MediaDatagramError::Truncated)
    );
    assert_eq!(
        decode_media_datagram(&[0; MEDIA_HEADER_BYTES], binding()),
        Err(MediaDatagramError::PayloadSize(0))
    );
}

#[test]
fn an_unknown_flag_bit_is_kept_and_plays() {
    let mut unknown = frame();
    unknown.flags = FLAG_FEC | (1 << 2);
    let encoded = encode_media_datagram(&unknown).unwrap();
    assert_eq!(encoded[0], (FLAG_FEC as u8) | (1 << 2));
    let decoded = decode_media_datagram(&encoded, binding()).unwrap();
    assert_eq!(decoded.flags, FLAG_FEC | (1 << 2));

    let mut jitter = JitterBuffer::new(binding());
    jitter.push(decoded).unwrap();
    jitter
        .push(MediaDatagram {
            sequence: 43,
            ..frame()
        })
        .unwrap();
    jitter
        .push(MediaDatagram {
            sequence: 44,
            ..frame()
        })
        .unwrap();
    let Playout::Frame(played) = jitter.pop() else {
        panic!("the first frame should be ready");
    };
    assert_eq!(played.sequence, 42);
    assert_eq!(played.flags, FLAG_FEC | (1 << 2));
}

#[test]
fn the_decoded_frame_takes_the_expected_binding() {
    let encoded = encode_media_datagram(&frame()).unwrap();
    let expected = MediaBinding {
        session_id: [0xAC; 16],
        transport_epoch: 8,
    };
    let decoded = decode_media_datagram(&encoded, expected).unwrap();
    assert_eq!(decoded.binding, expected);
    assert_eq!(decoded.binding.transport_epoch, 8);
}

#[test]
fn a_zero_capture_timestamp_is_refused() {
    let mut encoded = vec![0; MEDIA_HEADER_BYTES];
    encoded.extend_from_slice(&[1, 2, 3, 4]);
    encoded[0] = FLAG_FEC as u8;
    assert_eq!(
        decode_media_datagram(&encoded, binding()),
        Err(MediaDatagramError::ZeroCaptureTimestamp)
    );
}

#[test]
fn zero_binding_values_are_invalid() {
    assert_eq!(
        MediaBinding {
            session_id: [0; 16],
            transport_epoch: 1,
        }
        .validate(),
        Err(MediaDatagramError::ZeroSessionId)
    );
    assert_eq!(
        MediaBinding {
            session_id: [1; 16],
            transport_epoch: 0,
        }
        .validate(),
        Err(MediaDatagramError::ZeroTransportEpoch)
    );
    assert_eq!(FRAME_TIMESTAMP_STEP_US, 20_000);
}
