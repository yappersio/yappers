use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    domains::{SignatureDomain, signature_preimage},
    ids::{AccountId, DeviceId, RoomChannelId, RoomId},
    limits::{
        ALLOWED_CLOCK_SKEW_MS, SIGNED_TYPING_SIGNAL_BYTES, TYPING_DISPLAY_MS, TYPING_MAX_AGE_MS,
        TYPING_REPEAT_MS, TYPING_SIGNAL_UNSIGNED_BYTES,
    },
    message::MessageType,
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    typing_signal::*,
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
        include_str!("../../../testdata/wire-v1/typing-signal-vectors.txt"),
        name,
    )
}

const CREATED_AT_MS: u64 = 1_790_000_000_000;

// Byte offsets inside the canonical unsigned vector: V1 byte, four 32-byte
// ids, a one-byte generation, the flags byte and a six-byte creation time.
const GENERATION_AT: usize = 1 + 4 * 32;
const FLAGS_AT: usize = GENERATION_AT + 1;

/// The vector's signal: the user types.
fn unsigned() -> TypingSignalUnsigned {
    TypingSignalUnsigned {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: RoomChannelId::from_bytes([2; 32]),
        account_id: AccountId::from_bytes([3; 32]),
        device_id: DeviceId::from_bytes([5; 32]),
        device_generation: 1,
        flags: TypingFlags::NONE,
        created_at_ms: CREATED_AT_MS,
    }
}

/// The vector's STOPPED signal, three seconds later.
fn stopped() -> TypingSignalUnsigned {
    TypingSignalUnsigned {
        flags: TypingFlags::STOPPED,
        created_at_ms: CREATED_AT_MS + 3_000,
        ..unsigned()
    }
}

fn signed(unsigned: TypingSignalUnsigned) -> SignedTypingSignal {
    SignedTypingSignal {
        version: WireVersion::new(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([9; 64]),
    }
}

#[test]
fn typing_signal_matches_independent_vectors() {
    for (name, expected) in [("typing", unsigned()), ("stopped", stopped())] {
        let encoded = encode_canonical_body(&expected).unwrap();
        assert_eq!(encoded, vector(&format!("{name}.unsigned")), "{name}");
        assert_eq!(
            decode_canonical_body::<TypingSignalUnsigned>(&encoded).unwrap(),
            expected,
            "{name}"
        );

        let signed_bytes = vector(&format!("{name}.signed"));
        let decoded: SignedTypingSignal = decode_canonical_body(&signed_bytes).unwrap();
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
            SignatureDomain::TypingSignal,
            &encode_canonical_body(&unsigned()).unwrap()
        )
        .unwrap(),
        vector("typing.preimage")
    );
}

#[test]
fn typing_signal_signs_under_its_own_domain() {
    assert_eq!(
        SignatureDomain::TypingSignal.as_bytes(),
        b"hub.typing-signal-signature.v1"
    );
    assert_eq!(
        SignatureDomain::TypingSignal.message_type(),
        MessageType::RoomScoped
    );
    let body = encode_canonical_body(&unsigned()).unwrap();
    for other in [
        SignatureDomain::RoomScopedOperation,
        SignatureDomain::VoiceState,
        SignatureDomain::PresenceState,
    ] {
        assert_ne!(
            signature_preimage(SignatureDomain::TypingSignal, &body).unwrap(),
            signature_preimage(other, &body).unwrap()
        );
    }
}

#[test]
fn typing_signal_meets_its_exact_bounds() {
    let maximal = TypingSignalUnsigned {
        device_generation: u32::MAX,
        created_at_ms: u64::MAX,
        ..unsigned()
    };
    assert_eq!(
        encode_canonical_body(&maximal).unwrap().len(),
        TYPING_SIGNAL_UNSIGNED_BYTES
    );
    assert_eq!(
        encode_canonical_body(&signed(maximal)).unwrap().len(),
        SIGNED_TYPING_SIGNAL_BYTES
    );
    assert_eq!(TYPING_SIGNAL_UNSIGNED_BYTES, 145);
    assert_eq!(SIGNED_TYPING_SIGNAL_BYTES, 210);

    // Trailing bytes and a later wire version do not decode.
    let mut trailing = vector("typing.signed");
    trailing.push(0);
    assert!(decode_canonical_body::<SignedTypingSignal>(&trailing).is_err());
    let mut unsigned_version = vector("typing.unsigned");
    unsigned_version[0] = 2;
    assert!(decode_canonical_body::<TypingSignalUnsigned>(&unsigned_version).is_err());
    for version_at in [0, 1] {
        let mut signed_version = vector("typing.signed");
        signed_version[version_at] = 2;
        assert!(decode_canonical_body::<SignedTypingSignal>(&signed_version).is_err());
    }
}

#[test]
fn typing_signal_rejects_zero_ids_generation_and_time() {
    let cases = [
        (
            TypingSignalUnsigned {
                room_id: RoomId::from_bytes([0; 32]),
                ..unsigned()
            },
            TypingSignalShapeError::ZeroRoomId,
        ),
        (
            TypingSignalUnsigned {
                channel_id: RoomChannelId::from_bytes([0; 32]),
                ..unsigned()
            },
            TypingSignalShapeError::ZeroChannelId,
        ),
        (
            TypingSignalUnsigned {
                account_id: AccountId::from_bytes([0; 32]),
                ..unsigned()
            },
            TypingSignalShapeError::ZeroAccountId,
        ),
        (
            TypingSignalUnsigned {
                device_id: DeviceId::from_bytes([0; 32]),
                ..unsigned()
            },
            TypingSignalShapeError::ZeroDeviceId,
        ),
        (
            TypingSignalUnsigned {
                device_generation: 0,
                ..unsigned()
            },
            TypingSignalShapeError::ZeroDeviceGeneration,
        ),
        (
            TypingSignalUnsigned {
                created_at_ms: 0,
                ..unsigned()
            },
            TypingSignalShapeError::ZeroCreatedAt,
        ),
    ];
    for (invalid, expected) in cases {
        assert_eq!(invalid.validate_shape(), Err(expected));
        assert!(encode_canonical_body(&invalid).is_err());
        assert_eq!(signed(invalid).validate_shape(), Err(expected));
        assert!(encode_canonical_body(&signed(invalid)).is_err());
    }

    // The same rules hold on decode: a zero channel, a zero generation and a
    // zero creation time, each patched into the vector.
    let valid = vector("typing.unsigned");
    let mut zero_channel = valid.clone();
    zero_channel[33..65].fill(0);
    let mut zero_generation = valid.clone();
    zero_generation[GENERATION_AT] = 0;
    let zero_time = [&valid[..=FLAGS_AT], &[0_u8][..]].concat();
    for invalid in [zero_channel, zero_generation, zero_time] {
        assert!(decode_canonical_body::<TypingSignalUnsigned>(&invalid).is_err());
    }
}

#[test]
fn typing_flags_are_a_closed_set() {
    assert_eq!(TypingFlags::NONE.bits(), 0);
    assert_eq!(TypingFlags::STOPPED.bits(), 1);
    for bits in 0..=1 {
        assert_eq!(TypingFlags::from_bits(bits).unwrap().bits(), bits);
    }
    for bits in [2, 4, 0x80, 0xff] {
        assert_eq!(
            TypingFlags::from_bits(bits),
            Err(TypingSignalShapeError::UnknownFlags)
        );
    }
    assert!(TypingFlags::STOPPED.contains(TypingFlags::STOPPED));
    assert!(!TypingFlags::NONE.contains(TypingFlags::STOPPED));

    let mut encoded = vector("typing.unsigned");
    assert_eq!(encoded[FLAGS_AT], 0);
    assert_eq!(vector("stopped.unsigned")[FLAGS_AT], 1);
    for byte in [0, 1] {
        encoded[FLAGS_AT] = byte;
        let decoded = decode_canonical_body::<TypingSignalUnsigned>(&encoded).unwrap();
        assert_eq!(decoded.flags.bits(), byte);
    }
    for byte in [2, 3, 0x80] {
        encoded[FLAGS_AT] = byte;
        assert!(decode_canonical_body::<TypingSignalUnsigned>(&encoded).is_err());
    }
}

#[test]
fn signed_typing_signal_rejects_a_zero_signature() {
    let mut zero = signed(unsigned());
    zero.device_signature = Ed25519Signature::from_bytes([0; 64]);
    assert_eq!(
        zero.validate_shape(),
        Err(TypingSignalShapeError::ZeroSignature)
    );

    let mut encoded = vector("typing.signed");
    let signature_at = encoded.len() - 64;
    encoded[signature_at..].fill(0);
    assert!(decode_canonical_body::<SignedTypingSignal>(&encoded).is_err());
}

#[test]
fn typing_signal_is_fresh_for_thirty_seconds_and_the_clock_skew_ahead() {
    let signal = unsigned();
    for now_ms in [
        CREATED_AT_MS,
        CREATED_AT_MS + TYPING_MAX_AGE_MS,
        CREATED_AT_MS - ALLOWED_CLOCK_SKEW_MS,
    ] {
        assert!(signal.is_fresh_at(now_ms), "{now_ms}");
    }
    for now_ms in [
        CREATED_AT_MS + TYPING_MAX_AGE_MS + 1,
        CREATED_AT_MS - ALLOWED_CLOCK_SKEW_MS - 1,
        0,
        u64::MAX,
    ] {
        assert!(!signal.is_fresh_at(now_ms), "{now_ms}");
    }
    assert_eq!(TYPING_REPEAT_MS, 5_000);
    assert_eq!(TYPING_DISPLAY_MS, 8_000);
    assert_eq!(TYPING_MAX_AGE_MS, 30_000);

    // The extremes of the clock neither overflow nor count as fresh.
    let earliest = TypingSignalUnsigned {
        created_at_ms: 1,
        ..unsigned()
    };
    assert!(earliest.is_fresh_at(1));
    assert!(!earliest.is_fresh_at(u64::MAX));
    let latest = TypingSignalUnsigned {
        created_at_ms: u64::MAX,
        ..unsigned()
    };
    assert!(latest.is_fresh_at(u64::MAX));
    assert!(!latest.is_fresh_at(0));
}

#[test]
fn typing_signal_topic_is_its_channel_authority_scope() {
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
