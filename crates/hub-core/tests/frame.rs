use hub_core::{
    audio_media::ENCRYPTED_MEDIA_FRAME_FORMAT,
    codec::{CanonicalWireError, UnknownPart, decode_wire_frame},
    frame::{
        FRAME_FLAGS, FRAME_HEADER_LEN, FRAME_MAGIC, FrameError, FrameHeader, WIRE_VERSION,
        decode_frame, encode_frame,
    },
    limits::{FORMAT_LEVEL, RECEIPT_CARRIER_BODY_BYTES},
    message::MessageType,
    receipt::Receipt,
    room_scoped_control::GOVERNANCE_RULES_VERSION,
    video_media::{VIDEO_FRAME_MAGIC, VIDEO_FRAME_VERSION},
    voice_bundle::VOICE_BUNDLE_VERSION,
    wire::{KeyWrapSuite, WireVersion},
};

#[test]
fn a_frame_of_another_version_is_unknown_and_critical() {
    let mut bytes = encode_frame(MessageType::Receipt, b"").unwrap();
    bytes[4..6].copy_from_slice(&[0, 2]);
    assert!(matches!(
        decode_wire_frame::<Receipt>(&bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::FrameVersion(2)))
    ));
    assert!(UnknownPart::FrameVersion(2).is_critical());
}

#[test]
fn a_frame_with_a_flag_is_unknown_and_critical() {
    let mut bytes = encode_frame(MessageType::Receipt, b"").unwrap();
    bytes[11] = 1;
    assert!(matches!(
        decode_wire_frame::<Receipt>(&bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::FrameFlags(1)))
    ));
    assert!(UnknownPart::FrameFlags(1).is_critical());
}

#[test]
fn a_frame_with_bad_magic_stays_malformed() {
    let mut bytes = encode_frame(MessageType::Receipt, b"").unwrap();
    bytes[0] ^= 0xff;
    assert!(matches!(
        decode_wire_frame::<Receipt>(&bytes),
        Err(CanonicalWireError::Frame(FrameError::InvalidMagic))
    ));
}

#[test]
fn the_generation_one_constants_are_pinned() {
    assert_eq!(WireVersion::CODE, 1);
    assert_eq!(WIRE_VERSION, 1);
    assert_eq!(FRAME_FLAGS, 0);
    assert_eq!(FRAME_MAGIC, *b"HUB\0");
    // Outside the frame, on audio, video, voice and Space governance wire.
    assert_eq!(VOICE_BUNDLE_VERSION, 1);
    assert_eq!(VIDEO_FRAME_VERSION, 1);
    assert_eq!(VIDEO_FRAME_MAGIC, *b"HVF1");
    assert_eq!(ENCRYPTED_MEDIA_FRAME_FORMAT, 1);
    assert_eq!(KeyWrapSuite::KEM_ID, 0x0020);
    assert_eq!(KeyWrapSuite::KDF_ID, 0x0001);
    assert_eq!(KeyWrapSuite::AEAD_ID, 0x0003);
    // The DM ring's seven `CallSignal` codes (1..=7) are pinned by
    // `hub_net::live_audio::ring::tests::the_call_signal_codes_are_pinned`;
    // hub-core cannot depend on hub-net.
    //
    // ADR 0064: the generation-1 tag shipped format level 1. Level 2 adds the
    // DM poll and DM GIF parked-content decoders, so the rows parked at level 1
    // run again once at startup.
    assert_eq!(FORMAT_LEVEL, 1);
    //
    // A checkpoint action's `rules` (`GOVERNANCE_RULES_VERSION`) is the one
    // version field that may differ: a checkpoint of another rules version is
    // stored without effect here.
    assert_eq!(GOVERNANCE_RULES_VERSION, 1);
}

#[test]
fn frame_header_has_exact_big_endian_layout() {
    let header = FrameHeader::new(MessageType::Packet, 0x0102).unwrap();
    let encoded = header.encode();

    assert_eq!(encoded.len(), FRAME_HEADER_LEN);
    assert_eq!(&encoded[..4], &FRAME_MAGIC);
    assert_eq!(&encoded[4..6], &WIRE_VERSION.to_be_bytes());
    assert_eq!(&encoded[6..8], &MessageType::Packet.code().to_be_bytes());
    assert_eq!(&encoded[8..12], &[0, 0, 0, 0]);
    assert_eq!(&encoded[12..16], &[0, 0, 1, 2]);
    assert_eq!(FrameHeader::decode(&encoded).unwrap(), header);
    assert_eq!(header.wire_version(), WIRE_VERSION);
    assert_eq!(header.message_type(), MessageType::Packet);
    assert_eq!(header.flags(), 0);
    assert_eq!(header.body_len(), 0x0102);
}

#[test]
fn frame_round_trip_borrows_exact_body() {
    let body = b"canonical-body";
    let encoded = encode_frame(MessageType::Receipt, body).unwrap();
    let decoded = decode_frame(&encoded).unwrap();

    assert_eq!(decoded.header.message_type(), MessageType::Receipt);
    assert_eq!(decoded.body, body);
}

#[test]
fn frame_rejects_header_before_reading_body() {
    assert_eq!(
        FrameHeader::decode(&[0; FRAME_HEADER_LEN - 1]),
        Err(FrameError::HeaderTooShort {
            actual: FRAME_HEADER_LEN - 1
        })
    );

    let mut invalid = FrameHeader::new(MessageType::Packet, 0).unwrap().encode();
    invalid[0] ^= 0xff;
    assert_eq!(FrameHeader::decode(&invalid), Err(FrameError::InvalidMagic));

    let mut invalid = FrameHeader::new(MessageType::Packet, 0).unwrap().encode();
    invalid[5] = 2;
    assert_eq!(
        FrameHeader::decode(&invalid),
        Err(FrameError::UnsupportedVersion(2))
    );

    let mut invalid = FrameHeader::new(MessageType::Packet, 0).unwrap().encode();
    invalid[11] = 1;
    assert_eq!(
        FrameHeader::decode(&invalid),
        Err(FrameError::UnsupportedFlags(1))
    );

    let mut invalid = FrameHeader::new(MessageType::Packet, 0).unwrap().encode();
    invalid[6..8].copy_from_slice(&0xffff_u16.to_be_bytes());
    assert_eq!(
        FrameHeader::decode(&invalid),
        Err(FrameError::UnknownMessageType(0xffff))
    );

    // A retired message type's code is refused as invalid, never read as unknown.
    for &code in MessageType::RESERVED_CODES {
        let mut reserved = FrameHeader::new(MessageType::Packet, 0).unwrap().encode();
        reserved[6..8].copy_from_slice(&code.to_be_bytes());
        assert_eq!(
            FrameHeader::decode(&reserved),
            Err(FrameError::ReservedMessageType(code))
        );
    }
}

#[test]
fn frame_rejects_type_specific_oversize_before_body() {
    for accepted in [RECEIPT_CARRIER_BODY_BYTES - 1, RECEIPT_CARRIER_BODY_BYTES] {
        let header = FrameHeader::new(MessageType::Receipt, accepted).unwrap();
        assert_eq!(header.body_len(), accepted as u32);
        assert_eq!(FrameHeader::decode(&header.encode()).unwrap(), header);
    }

    assert_eq!(
        FrameHeader::new(MessageType::Receipt, RECEIPT_CARRIER_BODY_BYTES + 1),
        Err(FrameError::BodyTooLarge {
            message_type: MessageType::Receipt,
            actual: RECEIPT_CARRIER_BODY_BYTES + 1,
            max: RECEIPT_CARRIER_BODY_BYTES,
        })
    );

    let mut header = FrameHeader::new(MessageType::Receipt, 0).unwrap().encode();
    header[12..16].copy_from_slice(&((RECEIPT_CARRIER_BODY_BYTES + 1) as u32).to_be_bytes());

    assert_eq!(
        FrameHeader::decode(&header),
        Err(FrameError::BodyTooLarge {
            message_type: MessageType::Receipt,
            actual: RECEIPT_CARRIER_BODY_BYTES + 1,
            max: RECEIPT_CARRIER_BODY_BYTES,
        })
    );
}

#[test]
fn frame_rejects_trailing_or_missing_body_bytes() {
    let mut encoded = encode_frame(MessageType::Receipt, b"abc").unwrap();
    encoded.push(0);
    assert_eq!(
        decode_frame(&encoded),
        Err(FrameError::BodyLengthMismatch {
            declared: 3,
            actual: 4,
        })
    );

    encoded.pop();
    encoded.pop();
    assert_eq!(
        decode_frame(&encoded),
        Err(FrameError::BodyLengthMismatch {
            declared: 3,
            actual: 2,
        })
    );
}
