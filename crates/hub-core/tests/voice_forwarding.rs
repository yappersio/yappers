//! P-VOICE-FORWARDERS: the signed voice frame bundle and the voice link's
//! forward attachment controls.

use hub_core::{
    codec::{
        CanonicalWireError, OpaqueExtensions, UnknownPart, decode_canonical_body,
        encode_canonical_body,
    },
    ids::{DeviceId, RoomChannelId, RoomId},
    voice_bundle::*,
    voice_link::{
        ForwardControl, ForwardDetachReason, ForwardRefusal, VoiceLinkFrame, VoiceLinkFrameKind,
        VoiceLinkShapeError,
    },
    voice_state::VoiceJoinId,
    wire::{AudioCodecProfile, Ed25519Signature, WireVersion},
};

const CAPTURE_US: u64 = 1_790_000_000_000_000;

fn join(first: u8) -> VoiceJoinId {
    let mut bytes = [0_u8; 16];
    for (offset, byte) in bytes.iter_mut().enumerate() {
        *byte = first + offset as u8;
    }
    VoiceJoinId::from_bytes(bytes)
}

fn entry(first: u8, payload: &[u8]) -> VoiceBundleEntry {
    VoiceBundleEntry {
        flags: VoiceFrameFlags::VOICED,
        level: 30,
        join_id: join(first),
        sequence: 300,
        capture_timestamp_us: CAPTURE_US,
        signature: Ed25519Signature::from_bytes([9; 64]),
        payload: payload.to_vec(),
    }
}

fn frame(kind: VoiceLinkFrameKind) -> VoiceLinkFrame {
    VoiceLinkFrame {
        version: WireVersion::new(),
        kind,
    }
}

#[test]
fn bundle_round_trips_zero_to_four_entries_and_keeps_golden_bytes() {
    // One entry, assembled byte by byte.
    let one = [entry(0x10, &[0xaa, 0xbb, 0xcc])];
    let mut golden = vec![1, 1, 0x04, 30];
    golden.extend(0x10_u8..0x20);
    golden.extend_from_slice(&300_u64.to_le_bytes());
    golden.extend_from_slice(&CAPTURE_US.to_le_bytes());
    golden.extend_from_slice(&[9; 64]);
    golden.extend_from_slice(&[3, 0, 0xaa, 0xbb, 0xcc]);
    let encoded = encode_voice_bundle(&one).unwrap();
    assert_eq!(encoded, golden);
    assert_eq!(encoded.len(), voice_bundle_len(&one));
    assert_eq!(VOICE_BUNDLE_ENTRY_HEADER_BYTES, 100);
    assert_eq!(decode_voice_bundle(&encoded).unwrap(), one);

    // An empty bundle is a keepalive: the version and a zero count.
    assert_eq!(encode_voice_bundle(&[]).unwrap(), [1, 0]);
    assert!(decode_voice_bundle(&[1, 0]).unwrap().is_empty());

    // Up to four speakers, each once; an unknown flag bit is kept.
    for count in 0..=VOICE_BUNDLE_MAX_ENTRIES {
        let entries: Vec<_> = (0..count)
            .map(|index| VoiceBundleEntry {
                flags: VoiceFrameFlags::from_bits(0x80) | VoiceFrameFlags::FEC,
                ..entry(0x10 + 0x20 * index as u8, &[index as u8 + 1; 60])
            })
            .collect();
        let encoded = encode_voice_bundle(&entries).unwrap();
        assert_eq!(decode_voice_bundle(&encoded).unwrap(), entries, "{count}");
    }

    // The largest payload fills the bound alone.
    let largest = [entry(0x10, &vec![1; VOICE_FRAME_PAYLOAD_MAX_BYTES])];
    assert_eq!(
        encode_voice_bundle(&largest).unwrap().len(),
        VOICE_BUNDLE_MAX_BYTES
    );
}

#[test]
fn bundle_rejects_count_over_four_overrun_and_trailing_bytes() {
    let five: Vec<_> = (0..5)
        .map(|index| entry(0x10 + 0x20 * index, &[1]))
        .collect();
    assert_eq!(
        encode_voice_bundle(&five),
        Err(VoiceBundleError::TooManyEntries(5))
    );
    let same = [entry(0x10, &[1]), entry(0x10, &[2])];
    assert_eq!(
        encode_voice_bundle(&same),
        Err(VoiceBundleError::DuplicateSpeaker)
    );
    let too_long = [entry(0x10, &vec![1; VOICE_FRAME_PAYLOAD_MAX_BYTES + 1])];
    assert!(encode_voice_bundle(&too_long).is_err());
    let full = [
        entry(0x10, &[1; 300]),
        entry(0x30, &[1; 300]),
        entry(0x50, &[1; 300]),
    ];
    assert!(matches!(
        encode_voice_bundle(&full),
        Err(VoiceBundleError::TooLarge(_))
    ));
    for invalid in [
        VoiceBundleEntry {
            level: VOICE_LEVEL_SILENT + 1,
            ..entry(0x10, &[1])
        },
        VoiceBundleEntry {
            sequence: 0,
            ..entry(0x10, &[1])
        },
        VoiceBundleEntry {
            capture_timestamp_us: 0,
            ..entry(0x10, &[1])
        },
        VoiceBundleEntry {
            join_id: VoiceJoinId::from_bytes([0; 16]),
            ..entry(0x10, &[1])
        },
        entry(0x10, &[]),
    ] {
        assert!(encode_voice_bundle(&[invalid]).is_err());
    }

    let valid = encode_voice_bundle(&[entry(0x10, &[1, 2, 3])]).unwrap();
    let mut count_five = valid.clone();
    count_five[1] = 5;
    assert_eq!(
        decode_voice_bundle(&count_five),
        Err(VoiceBundleError::TooManyEntries(5))
    );
    let mut overrun = valid.clone();
    let len_at = valid.len() - 5;
    overrun[len_at] = 4;
    assert_eq!(
        decode_voice_bundle(&overrun),
        Err(VoiceBundleError::Truncated)
    );
    let mut trailing = valid.clone();
    trailing.push(0);
    assert_eq!(
        decode_voice_bundle(&trailing),
        Err(VoiceBundleError::TrailingBytes(1))
    );
    let mut version = valid.clone();
    version[0] = 2;
    assert_eq!(
        decode_voice_bundle(&version),
        Err(VoiceBundleError::Version(2))
    );
    assert_eq!(decode_voice_bundle(&[1]), Err(VoiceBundleError::Truncated));
    assert!(decode_voice_bundle(&valid[..valid.len() - 1]).is_err());
}

#[test]
fn a_bundle_entry_rebuilds_the_origin_its_speaker_signed() {
    let entry = entry(0x10, &[0xaa; 60]);
    let origin = entry.origin(
        RoomId::from_bytes([1; 32]),
        RoomChannelId::from_bytes([2; 32]),
        DeviceId::from_bytes([5; 32]),
    );
    origin.validate_shape().unwrap();
    assert_eq!(origin.join_id, entry.join_id);
    assert_eq!(origin.sequence, entry.sequence);
    assert_eq!(origin.level, entry.level);
    assert_eq!(origin.codec, AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS);
    assert_eq!(origin.payload_digest, voice_payload_digest(&[0xaa; 60]));
    assert_ne!(origin.payload_digest, voice_payload_digest(&[0xab; 60]));

    let encoded = encode_canonical_body(&origin).unwrap();
    assert!(encoded.len() <= VOICE_FRAME_ORIGIN_BYTES);
    assert_eq!(
        decode_canonical_body::<VoiceFrameOrigin>(&encoded).unwrap(),
        origin
    );
    let maximal = VoiceFrameOrigin {
        sequence: u64::MAX,
        capture_timestamp_us: u64::MAX,
        codec: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
        ..origin
    };
    assert_eq!(
        encode_canonical_body(&maximal).unwrap().len(),
        VOICE_FRAME_ORIGIN_BYTES - 2,
        "the codec's varint takes one byte of its three"
    );
    for invalid in [
        VoiceFrameOrigin {
            codec: AudioCodecProfile::OPUS_STEREO_48K_20MS,
            ..origin
        },
        VoiceFrameOrigin {
            level: 200,
            ..origin
        },
        VoiceFrameOrigin {
            speaker_device_id: DeviceId::from_bytes([0; 32]),
            ..origin
        },
    ] {
        assert!(encode_canonical_body(&invalid).is_err());
    }
}

#[test]
fn forward_controls_round_trip_with_ignorable_ext_fields() {
    let controls = [
        ForwardControl::Attach {
            generation: 0x0102_0304,
            ext: OpaqueExtensions::default(),
        },
        ForwardControl::Attached {
            generation: 7,
            ext: OpaqueExtensions::default(),
        },
        ForwardControl::Refused {
            generation: 7,
            reason: ForwardRefusal::FULL,
        },
        ForwardControl::Detach {
            generation: 7,
            reason: ForwardDetachReason::RETIRING,
        },
    ];
    for (control, tag) in controls.into_iter().zip(6_u8..) {
        let value = frame(VoiceLinkFrameKind::Forward(control));
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(encoded[1], tag);
        assert_eq!(
            decode_canonical_body::<VoiceLinkFrame>(&encoded).unwrap(),
            value
        );
    }

    // An attachment with no field leaves its region out: V1, tag, generation.
    let attach = encode_canonical_body(&frame(VoiceLinkFrameKind::Forward(
        ForwardControl::Attach {
            generation: 5,
            ext: OpaqueExtensions::default(),
        },
    )))
    .unwrap();
    assert_eq!(attach, [1, 6, 5]);

    // A newer build's ignorable field is kept byte for byte; a critical one
    // makes the frame unknown.
    let mut ignorable = attach.clone();
    ignorable.extend_from_slice(&[3, 2, 1, 4]);
    let kept = decode_canonical_body::<VoiceLinkFrame>(&ignorable).unwrap();
    assert_eq!(encode_canonical_body(&kept).unwrap(), ignorable);
    let mut critical = attach.clone();
    critical.extend_from_slice(&[3, 3, 1, 4]);
    assert!(matches!(
        decode_canonical_body::<VoiceLinkFrame>(&critical),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));

    // An unknown reason code is kept; a zero one, or a zero generation, is
    // refused.
    let mut unknown_reason = encode_canonical_body(&frame(VoiceLinkFrameKind::Forward(
        ForwardControl::Refused {
            generation: 7,
            reason: ForwardRefusal::FULL,
        },
    )))
    .unwrap();
    let reason_at = unknown_reason.len() - 1;
    unknown_reason[reason_at] = 0x40;
    assert!(matches!(
        decode_canonical_body::<VoiceLinkFrame>(&unknown_reason).unwrap().kind,
        VoiceLinkFrameKind::Forward(ForwardControl::Refused { reason, .. }) if reason.code() == 0x40
    ));
    unknown_reason[reason_at] = 0;
    assert!(decode_canonical_body::<VoiceLinkFrame>(&unknown_reason).is_err());
    assert_eq!(
        frame(VoiceLinkFrameKind::Forward(ForwardControl::Detach {
            generation: 0,
            reason: ForwardDetachReason::LEAVING,
        }))
        .validate_shape(),
        Err(VoiceLinkShapeError::ZeroForwardGeneration)
    );
}

#[test]
fn unknown_voice_link_tags_are_unknown_and_unsupported_names_only_unknown_tags() {
    let mut unknown =
        encode_canonical_body(&frame(VoiceLinkFrameKind::Heartbeat { sequence: 9 })).unwrap();
    unknown[1] = 0x20;
    assert!(matches!(
        decode_canonical_body::<VoiceLinkFrame>(&unknown),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(0x20)))
    ));

    let answer = frame(VoiceLinkFrameKind::Unsupported { tag: 0x20 });
    let encoded = encode_canonical_body(&answer).unwrap();
    assert_eq!(encoded, [1, 10, 0x20]);
    assert_eq!(
        decode_canonical_body::<VoiceLinkFrame>(&encoded).unwrap(),
        answer
    );
    for known in [1_u16, 5, 6, 10, 12] {
        assert_eq!(
            frame(VoiceLinkFrameKind::Unsupported { tag: known }).validate_shape(),
            Err(VoiceLinkShapeError::InvalidUnsupportedTag)
        );
    }
    // No build writes the placeholder of an unknown tag.
    assert!(encode_canonical_body(&frame(VoiceLinkFrameKind::Unknown { tag: 0x20 })).is_err());
}
