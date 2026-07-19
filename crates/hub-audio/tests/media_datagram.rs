use hub_audio::{
    FLAG_DISCONTINUOUS, FLAG_FEC, FRAME_TIMESTAMP_STEP_US, MAX_MEDIA_PAYLOAD_BYTES,
    MEDIA_HEADER_BYTES, MEDIA_MAGIC, MEDIA_VERSION, MediaBinding, MediaDatagram,
    MediaDatagramError, decode_media_datagram, encode_media_datagram,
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
fn hau1_round_trip_has_fixed_little_endian_header() {
    let encoded = encode_media_datagram(&frame()).unwrap();

    assert_eq!(encoded.len(), MEDIA_HEADER_BYTES + 4);
    assert_eq!(&encoded[..4], &MEDIA_MAGIC);
    assert_eq!(&encoded[4..6], &MEDIA_VERSION.to_le_bytes());
    assert_eq!(
        &encoded[6..8],
        &(FLAG_FEC | FLAG_DISCONTINUOUS).to_le_bytes()
    );
    assert_eq!(&encoded[8..24], &[0xAB; 16]);
    assert_eq!(&encoded[24..28], &7u32.to_le_bytes());
    assert_eq!(&encoded[28..36], &42u64.to_le_bytes());
    assert_eq!(&encoded[36..44], &1_000_000u64.to_le_bytes());
    assert_eq!(&encoded[44..46], &960u16.to_le_bytes());
    assert_eq!(&encoded[46..48], &4u16.to_le_bytes());
    assert_eq!(decode_media_datagram(&encoded, binding()).unwrap(), frame());
}

#[test]
fn payload_bounds_are_exact() {
    let mut valid = frame();
    valid.payload = vec![1; MAX_MEDIA_PAYLOAD_BYTES];
    assert!(encode_media_datagram(&valid).is_ok());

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
}

#[test]
fn malformed_header_sizes_and_timestamp_fail_closed() {
    let encoded = encode_media_datagram(&frame()).unwrap();
    assert_eq!(
        decode_media_datagram(&encoded[..MEDIA_HEADER_BYTES - 1], binding()),
        Err(MediaDatagramError::Truncated)
    );

    let mut wrong_samples = encoded.clone();
    wrong_samples[44..46].copy_from_slice(&959u16.to_le_bytes());
    assert_eq!(
        decode_media_datagram(&wrong_samples, binding()),
        Err(MediaDatagramError::SamplesPerChannel)
    );

    let mut wrong_size = encoded.clone();
    wrong_size[46..48].copy_from_slice(&5u16.to_le_bytes());
    assert_eq!(
        decode_media_datagram(&wrong_size, binding()),
        Err(MediaDatagramError::SizeMismatch)
    );

    let mut zero_timestamp = encoded;
    zero_timestamp[36..44].copy_from_slice(&0u64.to_le_bytes());
    assert_eq!(
        decode_media_datagram(&zero_timestamp, binding()),
        Err(MediaDatagramError::ZeroCaptureTimestamp)
    );
}

#[test]
fn unknown_flags_and_wrong_binding_fail_closed() {
    let encoded = encode_media_datagram(&frame()).unwrap();
    let mut wrong_magic = encoded.clone();
    wrong_magic[0] = b'X';
    assert_eq!(
        decode_media_datagram(&wrong_magic, binding()),
        Err(MediaDatagramError::Magic)
    );
    let mut wrong_version = encoded.clone();
    wrong_version[4..6].copy_from_slice(&2u16.to_le_bytes());
    assert_eq!(
        decode_media_datagram(&wrong_version, binding()),
        Err(MediaDatagramError::Version(2))
    );
    let mut unknown_flags = encoded.clone();
    unknown_flags[6..8].copy_from_slice(&4u16.to_le_bytes());
    assert_eq!(
        decode_media_datagram(&unknown_flags, binding()),
        Err(MediaDatagramError::UnknownFlags(4))
    );

    let wrong_session = MediaBinding {
        session_id: [0xAC; 16],
        ..binding()
    };
    assert_eq!(
        decode_media_datagram(&encoded, wrong_session),
        Err(MediaDatagramError::WrongSession)
    );
    let wrong_epoch = MediaBinding {
        transport_epoch: 8,
        ..binding()
    };
    assert_eq!(
        decode_media_datagram(&encoded, wrong_epoch),
        Err(MediaDatagramError::WrongTransportEpoch)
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
