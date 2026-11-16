use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    domains::{SignatureDomain, signature_preimage},
    ids::{AccountId, DeviceId, RoomChannelId, RoomId},
    limits::{
        ALLOWED_CLOCK_SKEW_MS, SIGNED_VOICE_STATE_BYTES, VOICE_STATE_EXTENSION_BYTES,
        VOICE_STATE_MAX_AGE_MS, VOICE_STATE_UNSIGNED_BYTES,
    },
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    voice_state::*,
    wire::{Ed25519Signature, WireVersion},
};

fn bytes(source: &str, name: &str) -> Vec<u8> {
    let hex = source
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn vector(name: &str) -> Vec<u8> {
    bytes(
        include_str!("../../../testdata/wire-v1/voice-state-vectors.txt"),
        name,
    )
}

const CREATED_AT_MS: u64 = 1_790_000_000_000;
const JOIN_ID: VoiceJoinId = VoiceJoinId::from_bytes([
    0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e, 0x1f,
]);

// Byte offsets inside the canonical unsigned vector: V1 byte, four 32-byte
// ids, a one-byte generation, the 16-byte join id, a two-byte sequence, the
// flags byte and a six-byte creation time.
const GENERATION_AT: usize = 1 + 4 * 32;
const JOIN_ID_AT: usize = GENERATION_AT + 1;
const FLAGS_AT: usize = JOIN_ID_AT + 16 + 2;

/// The vector's state: sequence 300 of join `JOIN_ID`, self muted and
/// deafened.
fn unsigned() -> VoiceStateUnsigned {
    VoiceStateUnsigned {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: RoomChannelId::from_bytes([2; 32]),
        account_id: AccountId::from_bytes([3; 32]),
        device_id: DeviceId::from_bytes([5; 32]),
        device_generation: 1,
        join_id: JOIN_ID,
        sequence: 300,
        flags: VoiceStateFlags::SELF_MUTED | VoiceStateFlags::SELF_DEAFENED,
        created_at_ms: CREATED_AT_MS,
        ext: VoiceStateExt::default(),
    }
}

/// The vector's leaving state, the next of the same join 30 seconds later.
fn leaving() -> VoiceStateUnsigned {
    VoiceStateUnsigned {
        sequence: 301,
        flags: VoiceStateFlags::LEAVING,
        created_at_ms: CREATED_AT_MS + 30_000,
        ..unsigned()
    }
}

fn signed(unsigned: VoiceStateUnsigned) -> SignedVoiceState {
    SignedVoiceState {
        version: WireVersion::new(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([9; 64]),
    }
}

fn with_flags(flags: VoiceStateFlags) -> VoiceStateUnsigned {
    VoiceStateUnsigned {
        flags,
        ..unsigned()
    }
}

fn with_tracks(tracks: PublishedTracks) -> VoiceStateUnsigned {
    VoiceStateUnsigned {
        ext: VoiceStateExt {
            tracks: Some(tracks),
            ..VoiceStateExt::default()
        },
        ..unsigned()
    }
}

#[test]
fn voice_state_matches_independent_vectors() {
    for (name, expected) in [("state", unsigned()), ("leaving", leaving())] {
        let encoded = encode_canonical_body(&expected).unwrap();
        assert_eq!(encoded, vector(&format!("{name}.unsigned")), "{name}");
        assert_eq!(
            decode_canonical_body::<VoiceStateUnsigned>(&encoded).unwrap(),
            expected,
            "{name}"
        );

        let signed_bytes = vector(&format!("{name}.signed"));
        let decoded: SignedVoiceState = decode_canonical_body(&signed_bytes).unwrap();
        assert_eq!(decoded.unsigned, expected, "{name}");
        assert_eq!(
            decoded.device_signature.as_bytes().to_vec(),
            vector(&format!("{name}.signature")),
            "{name}"
        );
        assert_eq!(encode_canonical_body(&decoded).unwrap(), signed_bytes);
    }
    assert_eq!(
        signature_preimage(
            SignatureDomain::VoiceState,
            &encode_canonical_body(&unsigned()).unwrap()
        )
        .unwrap(),
        vector("state.preimage")
    );
}

#[test]
fn voice_state_meets_its_exact_bounds() {
    // Every core varint at its widest: the core bound, the region absent at
    // the body's end and one zero length byte inside a signed state.
    let maximal = VoiceStateUnsigned {
        device_generation: u32::MAX,
        sequence: u64::MAX,
        created_at_ms: u64::MAX,
        ..unsigned()
    };
    assert_eq!(VOICE_STATE_EXTENSION_BYTES, 256);
    assert_eq!(
        encode_canonical_body(&maximal).unwrap().len(),
        VOICE_STATE_UNSIGNED_BYTES - VOICE_STATE_EXTENSION_BYTES
    );
    assert_eq!(
        encode_canonical_body(&signed(maximal.clone()))
            .unwrap()
            .len(),
        SIGNED_VOICE_STATE_BYTES - VOICE_STATE_EXTENSION_BYTES + 1
    );
    // Every known field at its widest stays far inside the region's cap.
    let extended = VoiceStateUnsigned {
        ext: VoiceStateExt {
            voice_features: Some(VoiceFeatures::from_bits(u16::MAX)),
            forward_capacity: Some(u8::MAX),
            forwarding: Some(()),
            joined_at_ms: Some(u64::MAX),
            ..VoiceStateExt::default()
        },
        ..maximal
    };
    let encoded = encode_canonical_body(&extended).unwrap();
    assert!(encoded.len() <= VOICE_STATE_UNSIGNED_BYTES);
    assert!(encode_canonical_body(&signed(extended)).unwrap().len() <= SIGNED_VOICE_STATE_BYTES);

    // Trailing bytes and a later wire version do not decode.
    let mut trailing = vector("state.signed");
    trailing.push(0);
    assert!(decode_canonical_body::<SignedVoiceState>(&trailing).is_err());
    let mut unsigned_version = vector("state.unsigned");
    unsigned_version[0] = 2;
    assert!(decode_canonical_body::<VoiceStateUnsigned>(&unsigned_version).is_err());
    for version_at in [0, 1] {
        let mut signed_version = vector("state.signed");
        signed_version[version_at] = 2;
        assert!(decode_canonical_body::<SignedVoiceState>(&signed_version).is_err());
    }
}

#[test]
fn voice_state_rejects_zero_ids_generation_sequence_and_time() {
    let cases = [
        (
            VoiceStateUnsigned {
                room_id: RoomId::from_bytes([0; 32]),
                ..unsigned()
            },
            VoiceStateShapeError::ZeroRoomId,
        ),
        (
            VoiceStateUnsigned {
                channel_id: RoomChannelId::from_bytes([0; 32]),
                ..unsigned()
            },
            VoiceStateShapeError::ZeroChannelId,
        ),
        (
            VoiceStateUnsigned {
                account_id: AccountId::from_bytes([0; 32]),
                ..unsigned()
            },
            VoiceStateShapeError::ZeroAccountId,
        ),
        (
            VoiceStateUnsigned {
                device_id: DeviceId::from_bytes([0; 32]),
                ..unsigned()
            },
            VoiceStateShapeError::ZeroDeviceId,
        ),
        (
            VoiceStateUnsigned {
                device_generation: 0,
                ..unsigned()
            },
            VoiceStateShapeError::ZeroDeviceGeneration,
        ),
        (
            VoiceStateUnsigned {
                join_id: VoiceJoinId::from_bytes([0; 16]),
                ..unsigned()
            },
            VoiceStateShapeError::ZeroJoinId,
        ),
        (
            VoiceStateUnsigned {
                sequence: 0,
                ..unsigned()
            },
            VoiceStateShapeError::ZeroSequence,
        ),
        (
            VoiceStateUnsigned {
                created_at_ms: 0,
                ..unsigned()
            },
            VoiceStateShapeError::ZeroCreatedAt,
        ),
    ];
    for (invalid, expected) in cases {
        assert_eq!(invalid.validate_shape(), Err(expected));
        assert!(encode_canonical_body(&invalid).is_err());
        assert_eq!(signed(invalid.clone()).validate_shape(), Err(expected));
        assert!(encode_canonical_body(&signed(invalid)).is_err());
    }

    // The same rules hold on decode: a zero room, a zero generation, a zero
    // join id and a zero sequence, each patched into the vector.
    let valid = vector("state.unsigned");
    let mut zero_room = valid.clone();
    zero_room[1..33].fill(0);
    let mut zero_generation = valid.clone();
    zero_generation[GENERATION_AT] = 0;
    let mut zero_join = valid.clone();
    zero_join[JOIN_ID_AT..JOIN_ID_AT + 16].fill(0);
    let zero_sequence = [&valid[..FLAGS_AT - 2], &[0_u8][..], &valid[FLAGS_AT..]].concat();
    for invalid in [zero_room, zero_generation, zero_join, zero_sequence] {
        assert!(decode_canonical_body::<VoiceStateUnsigned>(&invalid).is_err());
    }
}

#[test]
fn unknown_voice_state_flag_bits_are_kept_and_ignored() {
    assert_eq!(VoiceStateFlags::NONE.bits(), 0);
    assert_eq!(VoiceStateFlags::SELF_MUTED.bits(), 1);
    assert_eq!(VoiceStateFlags::SELF_DEAFENED.bits(), 2);
    assert_eq!(VoiceStateFlags::LEAVING.bits(), 4);
    for bits in 0..=u8::MAX {
        let flags = VoiceStateFlags::from_bits(bits);
        assert_eq!(flags.bits(), bits);
        assert_eq!(flags.known().bits(), bits & 0x07);
    }
    let both = VoiceStateFlags::SELF_MUTED | VoiceStateFlags::SELF_DEAFENED;
    assert!(both.contains(VoiceStateFlags::SELF_MUTED));
    assert!(both.contains(VoiceStateFlags::SELF_DEAFENED));
    assert!(!both.contains(VoiceStateFlags::LEAVING));
    // Bit 3 is unassigned now that tracks live in the extension region: a
    // newer build's bit is kept and means nothing here.
    let future = VoiceStateFlags::from_bits(1 << 3);
    let live = both | future;
    assert!(live.contains(future));
    assert_eq!(live.without(future), both);

    // Every flags byte decodes, an unknown bit included, and re-encodes as
    // received, so the signature still covers it; a leaving state with an
    // unknown bit is still only leaving.
    let mut encoded = vector("state.unsigned");
    assert_eq!(encoded[FLAGS_AT], 3);
    for byte in [0, 1, 2, 3, 8, 0x0b, 0x10, 0x1b, 0x80, 0x14] {
        encoded[FLAGS_AT] = byte;
        let decoded = decode_canonical_body::<VoiceStateUnsigned>(&encoded).unwrap();
        assert_eq!(decoded.flags.bits(), byte);
        assert_eq!(encode_canonical_body(&decoded).unwrap(), encoded);
    }
}

/// WF-15: the retired streaming flag bit and video field are recorded as
/// reserved, so neither number is reused by a later field.
#[test]
fn the_retired_streaming_flag_bit_and_video_field_stay_reserved() {
    assert_eq!(VoiceStateFlags::RESERVED_BITS, 1 << 3);
    assert_eq!(
        VoiceStateFlags::from_bits(1 << 3).known(),
        VoiceStateFlags::NONE
    );
    assert_eq!(VoiceStateExt::RESERVED_FIELDS, &[10]);

    // Field 10 travels as an unknown, ignorable field, byte for byte.
    let mut encoded = vector("state.unsigned");
    encoded.extend_from_slice(&[3, 10, 1, 1]);
    let decoded = decode_canonical_body::<VoiceStateUnsigned>(&encoded).unwrap();
    assert_eq!(
        decoded.ext.unknown.iter().collect::<Vec<_>>(),
        [(10, [1_u8].as_slice())]
    );
    assert_eq!(encode_canonical_body(&decoded).unwrap(), encoded);
}

#[test]
fn voice_state_ext_round_trips_and_a_bare_state_reads_capacity_as_zero() {
    // A state without a region is a mesh-only build: no features, capacity
    // 0, not forwarding.
    let old = decode_canonical_body::<VoiceStateUnsigned>(&vector("state.unsigned")).unwrap();
    assert_eq!(old.ext, VoiceStateExt::default());
    assert_eq!(old.ext.features(), VoiceFeatures::NONE);
    assert_eq!(old.ext.capacity(), 0);
    assert!(!old.ext.is_forwarding());
    assert_eq!(old.ext.tracks(), PublishedTracks::NONE);

    let forwarder = VoiceStateUnsigned {
        ext: VoiceStateExt {
            voice_features: Some(VoiceFeatures::FORWARDED_RECEIVE),
            forward_capacity: Some(12),
            forwarding: Some(()),
            joined_at_ms: Some(CREATED_AT_MS - 5_000),
            ..VoiceStateExt::default()
        },
        ..unsigned()
    };
    let encoded = encode_canonical_body(&forwarder).unwrap();
    // The core as before, then the region: length 16, then each field by
    // number with its value's length, the join time a six-byte varint.
    let core = vector("state.unsigned");
    assert_eq!(&encoded[..core.len()], core.as_slice());
    assert_eq!(
        &encoded[core.len()..core.len() + 11],
        &[16, 2, 1, 1, 4, 1, 12, 6, 0, 8, 6]
    );
    assert_eq!(encoded.len(), core.len() + 17);
    let decoded = decode_canonical_body::<VoiceStateUnsigned>(&encoded).unwrap();
    assert_eq!(decoded, forwarder);
    assert!(
        decoded
            .ext
            .features()
            .contains(VoiceFeatures::FORWARDED_RECEIVE)
    );
    assert_eq!(decoded.ext.capacity(), 12);
    assert!(decoded.ext.is_forwarding());

    // Inside a signed state the region keeps its length prefix and round
    // trips the same.
    let signed_bytes = encode_canonical_body(&signed(forwarder.clone())).unwrap();
    assert_eq!(
        decode_canonical_body::<SignedVoiceState>(&signed_bytes)
            .unwrap()
            .unsigned,
        forwarder
    );

    // An unknown ignorable field is kept byte for byte; an empty region
    // written out, and a zero join time, are refused.
    let mut unknown = core.clone();
    unknown.extend_from_slice(&[3, 14, 1, 0x2a]);
    let kept = decode_canonical_body::<VoiceStateUnsigned>(&unknown).unwrap();
    assert_eq!(kept.ext.unknown.len(), 1);
    assert_eq!(encode_canonical_body(&kept).unwrap(), unknown);
    let mut empty = core.clone();
    empty.push(0);
    assert!(decode_canonical_body::<VoiceStateUnsigned>(&empty).is_err());
    let zero_joined = VoiceStateUnsigned {
        ext: VoiceStateExt {
            joined_at_ms: Some(0),
            ..VoiceStateExt::default()
        },
        ..unsigned()
    };
    assert_eq!(
        zero_joined.validate_shape(),
        Err(VoiceStateShapeError::ZeroJoinedAt)
    );
}

#[test]
fn leaving_state_carries_no_mute_or_deafen_flag_and_ignores_its_tracks() {
    with_flags(VoiceStateFlags::LEAVING)
        .validate_shape()
        .unwrap();
    assert_eq!(
        VoiceStateUnsigned {
            flags: VoiceStateFlags::LEAVING,
            ..with_tracks(PublishedTracks::NONE)
        }
        .validate_shape(),
        Ok(())
    );
    for flags in [
        VoiceStateFlags::LEAVING | VoiceStateFlags::SELF_MUTED,
        VoiceStateFlags::LEAVING | VoiceStateFlags::SELF_DEAFENED,
        VoiceStateFlags::LEAVING | VoiceStateFlags::SELF_MUTED | VoiceStateFlags::SELF_DEAFENED,
    ] {
        assert_eq!(
            with_flags(flags).validate_shape(),
            Err(VoiceStateShapeError::LeavingWithMediaFlags)
        );
    }
    // Tracks are an even, ignorable field: a leaving state that names them
    // stays a valid leave, also when a bit is one this build does not know.
    for tracks in [
        PublishedTracks::CAMERA,
        PublishedTracks::SCREEN,
        PublishedTracks::SCREEN | PublishedTracks::SCREEN_SOUND,
        PublishedTracks::from_bits(1 << 5),
        PublishedTracks::from_bits(u32::MAX),
    ] {
        assert_eq!(
            VoiceStateUnsigned {
                flags: VoiceStateFlags::LEAVING,
                ..with_tracks(tracks)
            }
            .validate_shape(),
            Ok(()),
            "{tracks:?}"
        );
    }

    let mut encoded = vector("leaving.unsigned");
    assert_eq!(encoded[FLAGS_AT], 4);
    for byte in [5, 6, 7] {
        encoded[FLAGS_AT] = byte;
        assert!(decode_canonical_body::<VoiceStateUnsigned>(&encoded).is_err());
    }
}

#[test]
fn signed_voice_state_rejects_a_zero_signature() {
    let mut zero = signed(unsigned());
    zero.device_signature = Ed25519Signature::from_bytes([0; 64]);
    assert_eq!(
        zero.validate_shape(),
        Err(VoiceStateShapeError::ZeroSignature)
    );

    let mut encoded = vector("state.signed");
    let signature_at = encoded.len() - 64;
    encoded[signature_at..].fill(0);
    assert!(decode_canonical_body::<SignedVoiceState>(&encoded).is_err());
}

#[test]
fn voice_state_is_fresh_for_ninety_seconds_and_the_clock_skew_ahead() {
    let state = unsigned();
    for now_ms in [
        CREATED_AT_MS,
        CREATED_AT_MS + VOICE_STATE_MAX_AGE_MS,
        CREATED_AT_MS - ALLOWED_CLOCK_SKEW_MS,
    ] {
        assert!(state.is_fresh_at(now_ms), "{now_ms}");
    }
    for now_ms in [
        CREATED_AT_MS + VOICE_STATE_MAX_AGE_MS + 1,
        CREATED_AT_MS - ALLOWED_CLOCK_SKEW_MS - 1,
        0,
        u64::MAX,
    ] {
        assert!(!state.is_fresh_at(now_ms), "{now_ms}");
    }
    assert_eq!(VOICE_STATE_MAX_AGE_MS, 90_000);

    // The extremes of the clock neither overflow nor count as fresh.
    let earliest = VoiceStateUnsigned {
        created_at_ms: 1,
        ..unsigned()
    };
    assert!(earliest.is_fresh_at(1));
    assert!(!earliest.is_fresh_at(u64::MAX));
    let latest = VoiceStateUnsigned {
        created_at_ms: u64::MAX,
        ..unsigned()
    };
    assert!(latest.is_fresh_at(u64::MAX));
    assert!(!latest.is_fresh_at(0));
}

#[test]
fn a_later_state_of_the_same_join_supersedes() {
    let held = unsigned();
    let next = VoiceStateUnsigned {
        sequence: 301,
        flags: VoiceStateFlags::NONE,
        ..unsigned()
    };
    assert!(next.supersedes(&held));
    assert!(leaving().supersedes(&held));
    assert!(!held.supersedes(&next));
    assert!(!held.supersedes(&held));

    // Within a join the sequence decides, whatever the clock says.
    let backdated = VoiceStateUnsigned {
        created_at_ms: CREATED_AT_MS - 1,
        ..next.clone()
    };
    assert!(backdated.supersedes(&held));

    // A state reusing the join id on another device, device generation or
    // channel supersedes nothing.
    for reused in [
        VoiceStateUnsigned {
            device_id: DeviceId::from_bytes([6; 32]),
            ..next.clone()
        },
        VoiceStateUnsigned {
            device_generation: 2,
            ..next.clone()
        },
        VoiceStateUnsigned {
            channel_id: RoomChannelId::from_bytes([7; 32]),
            ..next.clone()
        },
    ] {
        assert!(!reused.supersedes(&held));
        assert!(!held.supersedes(&reused));
    }
}

#[test]
fn a_newer_join_supersedes_by_creation_time_then_join_id() {
    let held = unsigned();
    let rejoin = VoiceStateUnsigned {
        join_id: VoiceJoinId::from_bytes([0x01; 16]),
        sequence: 1,
        created_at_ms: CREATED_AT_MS + 1,
        ..unsigned()
    };
    assert!(rejoin.supersedes(&held));
    assert!(!held.supersedes(&rejoin));

    // An older join never supersedes, whatever its sequence.
    let older = VoiceStateUnsigned {
        sequence: u64::MAX,
        created_at_ms: CREATED_AT_MS - 1,
        ..rejoin.clone()
    };
    assert!(!older.supersedes(&held));
    assert!(held.supersedes(&older));

    // At the same creation time the greater join id wins.
    let greater = VoiceStateUnsigned {
        join_id: VoiceJoinId::from_bytes([0xf0; 16]),
        created_at_ms: CREATED_AT_MS,
        ..rejoin.clone()
    };
    let lesser = VoiceStateUnsigned {
        join_id: VoiceJoinId::from_bytes([0x01; 16]),
        created_at_ms: CREATED_AT_MS,
        ..rejoin.clone()
    };
    assert!(greater.supersedes(&held));
    assert!(held.supersedes(&lesser));
    assert!(!lesser.supersedes(&held));

    // One live presence per account per Space: a newer join from another
    // device of the account, in another channel of the Space, supersedes.
    let elsewhere = VoiceStateUnsigned {
        device_id: DeviceId::from_bytes([6; 32]),
        channel_id: RoomChannelId::from_bytes([7; 32]),
        ..rejoin.clone()
    };
    assert!(elsewhere.supersedes(&held));
    assert!(!held.supersedes(&elsewhere));
}

#[test]
fn states_of_another_space_or_account_never_supersede() {
    let held = unsigned();
    for other in [
        VoiceStateUnsigned {
            room_id: RoomId::from_bytes([8; 32]),
            ..unsigned()
        },
        VoiceStateUnsigned {
            account_id: AccountId::from_bytes([4; 32]),
            ..unsigned()
        },
    ] {
        let later = VoiceStateUnsigned {
            sequence: 301,
            created_at_ms: CREATED_AT_MS + 1,
            join_id: VoiceJoinId::from_bytes([0xf0; 16]),
            ..other.clone()
        };
        for candidate in [other, later] {
            assert!(!candidate.supersedes(&held));
            assert!(!held.supersedes(&candidate));
        }
    }
}

#[test]
fn voice_state_topic_is_its_channel_authority_scope() {
    let channel = RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::CHANNEL_AUTHORITY,
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: Some(RoomChannelId::from_bytes([2; 32])),
        subject_account_id: None,
        authority_grant_id: None,
    };
    let topic = unsigned().topic().unwrap();
    assert_eq!(topic, derive_room_scope_id(&channel).unwrap());
    assert_eq!(
        topic.as_bytes().to_vec(),
        bytes(
            include_str!("../../../testdata/wire-v1/room-scoped-session-vectors.txt"),
            "channel_topic",
        )
    );
}

#[test]
fn published_tracks_are_optional_signed_extension_twelve_and_keep_unknown_bits() {
    let plain = unsigned();
    let old = encode_canonical_body(&plain).unwrap();
    let mut camera = plain.clone();
    camera.ext.tracks = Some(PublishedTracks::CAMERA);
    let bytes = encode_canonical_body(&camera).unwrap();
    assert_eq!(&bytes[..old.len()], old.as_slice());
    // Region length 3, field 12 (even, ignorable), value length 1, value 1.
    assert_eq!(&bytes[old.len()..], &[3, 12, 1, 1]);
    let decoded = decode_canonical_body::<VoiceStateUnsigned>(&bytes).unwrap();
    assert_eq!(decoded.ext.tracks(), PublishedTracks::CAMERA);
    assert!(
        decode_canonical_body::<VoiceStateUnsigned>(&old)
            .unwrap()
            .ext
            .tracks()
            .is_empty()
    );
    let mut camera_and_screen = plain.clone();
    camera_and_screen.ext.tracks =
        Some(PublishedTracks::CAMERA | PublishedTracks::SCREEN | PublishedTracks::SCREEN_SOUND);
    let decoded = decode_canonical_body::<VoiceStateUnsigned>(
        &encode_canonical_body(&camera_and_screen).unwrap(),
    )
    .unwrap();
    assert_eq!(decoded.ext.tracks(), camera_and_screen.ext.tracks.unwrap());
    assert!(decoded.ext.tracks().contains(PublishedTracks::CAMERA));
    assert!(decoded.ext.tracks().contains(PublishedTracks::SCREEN));
    assert!(decoded.ext.tracks().contains(PublishedTracks::SCREEN_SOUND));

    // A newer build's track bit is kept, and the field stays ignorable; the
    // set is a u32, so a track past the eighth bit fits.
    let mut unknown = plain.clone();
    unknown.ext.tracks = Some(PublishedTracks::from_bits(1 << 20));
    let encoded = encode_canonical_body(&unknown).unwrap();
    let decoded = decode_canonical_body::<VoiceStateUnsigned>(&encoded).unwrap();
    assert_eq!(decoded.ext.tracks().bits(), 1 << 20);
    assert_eq!(encode_canonical_body(&decoded).unwrap(), encoded);

    let mut malformed = old.clone();
    malformed.extend_from_slice(&[4, 12, 1, 1]);
    assert!(decode_canonical_body::<VoiceStateUnsigned>(&malformed).is_err());
}
