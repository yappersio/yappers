use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    domains::{SignatureDomain, signature_preimage},
    ids::{AccountId, DeviceId, RoomChannelId, RoomId},
    limits::{
        ALLOWED_CLOCK_SKEW_MS, PRESENCE_RENEWAL_MAX_MS, PRESENCE_RENEWAL_MIN_MS,
        PRESENCE_STATE_UNSIGNED_BYTES, SIGNED_PRESENCE_STATE_BYTES,
    },
    message::MessageType,
    presence_state::*,
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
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
        include_str!("../../../testdata/wire-v1/presence-state-vectors.txt"),
        name,
    )
}

const CREATED_AT_MS: u64 = 1_790_000_000_000;
const INCARNATION: PresenceIncarnation = PresenceIncarnation::from_bytes([
    0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e, 0x1f,
]);

// Byte offsets inside the canonical unsigned vector: V1 byte, three 32-byte
// ids, a one-byte generation, the 16-byte incarnation, a two-byte sequence,
// the flags byte and a six-byte creation time.
const GENERATION_AT: usize = 1 + 3 * 32;
const INCARNATION_AT: usize = GENERATION_AT + 1;
const FLAGS_AT: usize = INCARNATION_AT + 16 + 2;

/// The vector's state: sequence 300 of incarnation `INCARNATION`, online.
fn unsigned() -> PresenceStateUnsigned {
    PresenceStateUnsigned {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        account_id: AccountId::from_bytes([3; 32]),
        device_id: DeviceId::from_bytes([5; 32]),
        device_generation: 1,
        incarnation: INCARNATION,
        sequence: 300,
        flags: PresenceFlags::NONE,
        created_at_ms: CREATED_AT_MS,
        ext: PresenceStateExt::default(),
    }
}

/// The vector's state of a large Space: `state` renewed every ten minutes.
fn slow() -> PresenceStateUnsigned {
    PresenceStateUnsigned {
        ext: PresenceStateExt {
            renewal_ms: Some(PRESENCE_RENEWAL_MAX_MS),
            ..PresenceStateExt::default()
        },
        ..unsigned()
    }
}

/// The vector's hidden state, the next of the same incarnation 30 seconds
/// later: status sharing turned off.
fn hidden() -> PresenceStateUnsigned {
    PresenceStateUnsigned {
        sequence: 301,
        flags: PresenceFlags::OFFLINE | PresenceFlags::HIDDEN,
        created_at_ms: CREATED_AT_MS + 30_000,
        ..unsigned()
    }
}

fn signed(unsigned: PresenceStateUnsigned) -> SignedPresenceState {
    SignedPresenceState {
        version: WireVersion::new(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([9; 64]),
    }
}

#[test]
fn presence_state_matches_independent_vectors() {
    for (name, expected) in [
        ("state", unsigned()),
        ("hidden", hidden()),
        ("slow", slow()),
        (
            "mirror",
            PresenceStateUnsigned {
                ext: PresenceStateExt {
                    mirror: Some(()),
                    ..PresenceStateExt::default()
                },
                ..unsigned()
            },
        ),
    ] {
        let encoded = encode_canonical_body(&expected).unwrap();
        assert_eq!(encoded, vector(&format!("{name}.unsigned")), "{name}");
        assert_eq!(
            decode_canonical_body::<PresenceStateUnsigned>(&encoded).unwrap(),
            expected,
            "{name}"
        );

        let signed_bytes = vector(&format!("{name}.signed"));
        let decoded: SignedPresenceState = decode_canonical_body(&signed_bytes).unwrap();
        assert_eq!(decoded.unsigned, expected, "{name}");
        assert_eq!(
            decoded.device_signature.as_bytes().to_vec(),
            vector(&format!("{name}.signature")),
            "{name}"
        );
        assert_eq!(encode_canonical_body(&decoded).unwrap(), signed_bytes);
        assert_eq!(decoded.unsigned.mirror(), name == "mirror");
        if name == "mirror" {
            assert_eq!(
                signature_preimage(SignatureDomain::PresenceState, &encoded).unwrap(),
                vector("mirror.preimage")
            );
        }
    }
    assert_eq!(
        signature_preimage(
            SignatureDomain::PresenceState,
            &encode_canonical_body(&unsigned()).unwrap()
        )
        .unwrap(),
        vector("state.preimage")
    );
}

#[test]
fn presence_state_signs_under_its_own_domain() {
    assert_eq!(
        SignatureDomain::PresenceState.as_bytes(),
        b"hub.presence-state-signature.v1"
    );
    assert_eq!(
        SignatureDomain::PresenceState.message_type(),
        MessageType::RoomScoped
    );
    let body = encode_canonical_body(&unsigned()).unwrap();
    for other in [
        SignatureDomain::RoomScopedOperation,
        SignatureDomain::VoiceState,
        SignatureDomain::TypingSignal,
    ] {
        assert_ne!(
            signature_preimage(SignatureDomain::PresenceState, &body).unwrap(),
            signature_preimage(other, &body).unwrap()
        );
    }
}

#[test]
fn presence_state_meets_its_exact_bounds() {
    // Every fixed field at its widest takes 139 bytes. An empty region is
    // left off a bare body and takes its one length byte inside a signed
    // state; the region's cap leaves 255 bytes for fields.
    let widest = PresenceStateUnsigned {
        device_generation: u32::MAX,
        sequence: u64::MAX,
        created_at_ms: u64::MAX,
        ..unsigned()
    };
    assert_eq!(encode_canonical_body(&widest).unwrap().len(), 139);
    assert_eq!(
        encode_canonical_body(&signed(widest.clone()))
            .unwrap()
            .len(),
        1 + 140 + 64
    );
    assert_eq!(PRESENCE_STATE_UNSIGNED_BYTES, 395);
    assert_eq!(SIGNED_PRESENCE_STATE_BYTES, 460);
    let renewed = PresenceStateUnsigned {
        ext: PresenceStateExt {
            renewal_ms: Some(PRESENCE_RENEWAL_MAX_MS),
            ..PresenceStateExt::default()
        },
        ..widest
    };
    assert!(encode_canonical_body(&renewed).unwrap().len() <= PRESENCE_STATE_UNSIGNED_BYTES);

    // Trailing bytes and a later wire version do not decode.
    let mut trailing = vector("state.signed");
    trailing.push(0);
    assert!(decode_canonical_body::<SignedPresenceState>(&trailing).is_err());
    let mut unsigned_version = vector("state.unsigned");
    unsigned_version[0] = 2;
    assert!(decode_canonical_body::<PresenceStateUnsigned>(&unsigned_version).is_err());
    for version_at in [0, 1] {
        let mut signed_version = vector("state.signed");
        signed_version[version_at] = 2;
        assert!(decode_canonical_body::<SignedPresenceState>(&signed_version).is_err());
    }
}

#[test]
fn presence_state_rejects_zero_ids_generation_incarnation_sequence_and_time() {
    let cases = [
        (
            PresenceStateUnsigned {
                room_id: RoomId::from_bytes([0; 32]),
                ..unsigned()
            },
            PresenceStateShapeError::ZeroRoomId,
        ),
        (
            PresenceStateUnsigned {
                account_id: AccountId::from_bytes([0; 32]),
                ..unsigned()
            },
            PresenceStateShapeError::ZeroAccountId,
        ),
        (
            PresenceStateUnsigned {
                device_id: DeviceId::from_bytes([0; 32]),
                ..unsigned()
            },
            PresenceStateShapeError::ZeroDeviceId,
        ),
        (
            PresenceStateUnsigned {
                device_generation: 0,
                ..unsigned()
            },
            PresenceStateShapeError::ZeroDeviceGeneration,
        ),
        (
            PresenceStateUnsigned {
                incarnation: PresenceIncarnation::from_bytes([0; 16]),
                ..unsigned()
            },
            PresenceStateShapeError::ZeroIncarnation,
        ),
        (
            PresenceStateUnsigned {
                sequence: 0,
                ..unsigned()
            },
            PresenceStateShapeError::ZeroSequence,
        ),
        (
            PresenceStateUnsigned {
                created_at_ms: 0,
                ..unsigned()
            },
            PresenceStateShapeError::ZeroCreatedAt,
        ),
    ];
    for (invalid, expected) in cases {
        assert_eq!(invalid.validate_shape(), Err(expected));
        assert!(encode_canonical_body(&invalid).is_err());
        assert_eq!(signed(invalid.clone()).validate_shape(), Err(expected));
        assert!(encode_canonical_body(&signed(invalid)).is_err());
    }

    // The same rules hold on decode: a zero room, a zero generation, a zero
    // incarnation and a zero sequence, each patched into the vector.
    let valid = vector("state.unsigned");
    let mut zero_room = valid.clone();
    zero_room[1..33].fill(0);
    let mut zero_generation = valid.clone();
    zero_generation[GENERATION_AT] = 0;
    let mut zero_incarnation = valid.clone();
    zero_incarnation[INCARNATION_AT..INCARNATION_AT + 16].fill(0);
    let zero_sequence = [&valid[..FLAGS_AT - 2], &[0_u8][..], &valid[FLAGS_AT..]].concat();
    for invalid in [zero_room, zero_generation, zero_incarnation, zero_sequence] {
        assert!(decode_canonical_body::<PresenceStateUnsigned>(&invalid).is_err());
    }
}

#[test]
fn presence_flags_are_a_closed_set_and_hidden_needs_offline() {
    assert_eq!(PresenceFlags::NONE.bits(), 0);
    assert_eq!(PresenceFlags::OFFLINE.bits(), 1);
    assert_eq!(PresenceFlags::HIDDEN.bits(), 2);
    for bits in 0..=3 {
        assert_eq!(PresenceFlags::from_bits(bits).unwrap().bits(), bits);
    }
    for bits in [4, 8, 0x80, 0xff] {
        assert_eq!(
            PresenceFlags::from_bits(bits),
            Err(PresenceStateShapeError::UnknownFlags)
        );
    }
    let both = PresenceFlags::OFFLINE | PresenceFlags::HIDDEN;
    assert!(both.contains(PresenceFlags::OFFLINE));
    assert!(both.contains(PresenceFlags::HIDDEN));
    assert!(!PresenceFlags::OFFLINE.contains(PresenceFlags::HIDDEN));

    for flags in [PresenceFlags::NONE, PresenceFlags::OFFLINE, both] {
        PresenceStateUnsigned {
            flags,
            ..unsigned()
        }
        .validate_shape()
        .unwrap();
    }
    assert_eq!(
        PresenceStateUnsigned {
            flags: PresenceFlags::HIDDEN,
            ..unsigned()
        }
        .validate_shape(),
        Err(PresenceStateShapeError::HiddenWithoutOffline)
    );

    // Every valid flags byte decodes; hidden alone and an unknown bit do not.
    let mut encoded = vector("state.unsigned");
    assert_eq!(encoded[FLAGS_AT], 0);
    assert_eq!(vector("hidden.unsigned")[FLAGS_AT], 3);
    for byte in [0, 1, 3] {
        encoded[FLAGS_AT] = byte;
        let decoded = decode_canonical_body::<PresenceStateUnsigned>(&encoded).unwrap();
        assert_eq!(decoded.flags.bits(), byte);
    }
    for byte in [2, 4, 7, 0x80] {
        encoded[FLAGS_AT] = byte;
        assert!(decode_canonical_body::<PresenceStateUnsigned>(&encoded).is_err());
    }
}

#[test]
fn signed_presence_state_rejects_a_zero_signature() {
    let mut zero = signed(unsigned());
    zero.device_signature = Ed25519Signature::from_bytes([0; 64]);
    assert_eq!(
        zero.validate_shape(),
        Err(PresenceStateShapeError::ZeroSignature)
    );

    let mut encoded = vector("state.signed");
    let signature_at = encoded.len() - 64;
    encoded[signature_at..].fill(0);
    assert!(decode_canonical_body::<SignedPresenceState>(&encoded).is_err());
}

#[test]
fn presence_state_is_fresh_for_its_expiry_and_the_clock_skew() {
    for state in [unsigned(), slow()] {
        let max_age_ms = state.expiry_ms() + ALLOWED_CLOCK_SKEW_MS;
        assert_eq!(state.max_age_ms(), max_age_ms);
        for now_ms in [
            CREATED_AT_MS,
            CREATED_AT_MS + max_age_ms,
            CREATED_AT_MS - ALLOWED_CLOCK_SKEW_MS,
        ] {
            assert!(state.is_fresh_at(now_ms), "{now_ms}");
        }
        for now_ms in [
            CREATED_AT_MS + max_age_ms + 1,
            CREATED_AT_MS - ALLOWED_CLOCK_SKEW_MS - 1,
            0,
            u64::MAX,
        ] {
            assert!(!state.is_fresh_at(now_ms), "{now_ms}");
        }
    }
    // Two and a half renewals: a minute's state expires after 150 seconds,
    // ten minutes' after 25 minutes.
    assert_eq!(unsigned().renewal_ms(), PRESENCE_RENEWAL_MIN_MS);
    assert_eq!(unsigned().expiry_ms(), 150_000);
    assert_eq!(slow().renewal_ms(), PRESENCE_RENEWAL_MAX_MS);
    assert_eq!(slow().expiry_ms(), 1_500_000);

    // The extremes of the clock neither overflow nor count as fresh.
    let earliest = PresenceStateUnsigned {
        created_at_ms: 1,
        ..unsigned()
    };
    assert!(earliest.is_fresh_at(1));
    assert!(!earliest.is_fresh_at(u64::MAX));
    let latest = PresenceStateUnsigned {
        created_at_ms: u64::MAX,
        ..unsigned()
    };
    assert!(latest.is_fresh_at(u64::MAX));
    assert!(!latest.is_fresh_at(0));
}

#[test]
fn a_later_state_of_the_same_incarnation_supersedes() {
    let held = unsigned();
    let next = PresenceStateUnsigned {
        sequence: 301,
        ..unsigned()
    };
    assert!(next.supersedes(&held));
    assert!(hidden().supersedes(&held));
    assert!(!held.supersedes(&next));
    assert!(!held.supersedes(&held));

    // Within an incarnation the sequence decides, whatever the clock says.
    let backdated = PresenceStateUnsigned {
        created_at_ms: CREATED_AT_MS - 1,
        ..next.clone()
    };
    assert!(backdated.supersedes(&held));

    // A state reusing the incarnation under another device generation
    // supersedes nothing.
    let regenerated = PresenceStateUnsigned {
        device_generation: 2,
        ..next
    };
    assert!(!regenerated.supersedes(&held));
    assert!(!held.supersedes(&regenerated));
}

#[test]
fn a_newer_incarnation_supersedes_by_creation_time_then_incarnation() {
    let held = unsigned();
    let restarted = PresenceStateUnsigned {
        incarnation: PresenceIncarnation::from_bytes([0x01; 16]),
        sequence: 1,
        created_at_ms: CREATED_AT_MS + 1,
        ..unsigned()
    };
    assert!(restarted.supersedes(&held));
    assert!(!held.supersedes(&restarted));

    // An older incarnation never supersedes, whatever its sequence.
    let older = PresenceStateUnsigned {
        sequence: u64::MAX,
        created_at_ms: CREATED_AT_MS - 1,
        ..restarted.clone()
    };
    assert!(!older.supersedes(&held));
    assert!(held.supersedes(&older));

    // At the same creation time the greater incarnation wins.
    let greater = PresenceStateUnsigned {
        incarnation: PresenceIncarnation::from_bytes([0xf0; 16]),
        created_at_ms: CREATED_AT_MS,
        ..restarted.clone()
    };
    let lesser = PresenceStateUnsigned {
        incarnation: PresenceIncarnation::from_bytes([0x01; 16]),
        created_at_ms: CREATED_AT_MS,
        ..restarted.clone()
    };
    assert!(greater.supersedes(&held));
    assert!(held.supersedes(&lesser));
    assert!(!lesser.supersedes(&held));

    // A restart under a new device generation is a new incarnation too.
    let regenerated = PresenceStateUnsigned {
        device_generation: 2,
        ..restarted
    };
    assert!(regenerated.supersedes(&held));
}

#[test]
fn states_of_another_space_account_or_device_never_supersede() {
    let held = unsigned();
    for other in [
        PresenceStateUnsigned {
            room_id: RoomId::from_bytes([8; 32]),
            ..unsigned()
        },
        PresenceStateUnsigned {
            account_id: AccountId::from_bytes([4; 32]),
            ..unsigned()
        },
        PresenceStateUnsigned {
            device_id: DeviceId::from_bytes([6; 32]),
            ..unsigned()
        },
    ] {
        let later = PresenceStateUnsigned {
            sequence: 301,
            created_at_ms: CREATED_AT_MS + 1,
            incarnation: PresenceIncarnation::from_bytes([0xf0; 16]),
            ..other.clone()
        };
        for candidate in [other, later] {
            assert!(!candidate.supersedes(&held));
            assert!(!held.supersedes(&candidate));
        }
    }
}

/// P-PRESENCE-SCALE D1: the renewal grows with the Space past 100 members,
/// from one minute to at most ten; a region naming one minute or less, or
/// more than ten, makes no state.
#[test]
fn renewal_interval_scales_with_members() {
    for (members, renewal_ms) in [
        (0, 60_000),
        (2, 60_000),
        (100, 60_000),
        (101, 60_600),
        (500, 300_000),
        (1_000, 600_000),
        (5_000, 600_000),
        (20_000, 600_000),
        (usize::MAX, 600_000),
    ] {
        assert_eq!(presence_renewal_ms(members), renewal_ms, "{members}");
    }
    for renewal_ms in [1, PRESENCE_RENEWAL_MIN_MS, PRESENCE_RENEWAL_MAX_MS + 1] {
        let invalid = PresenceStateUnsigned {
            ext: PresenceStateExt {
                renewal_ms: Some(renewal_ms),
                ..PresenceStateExt::default()
            },
            ..unsigned()
        };
        assert_eq!(
            invalid.validate_shape(),
            Err(PresenceStateShapeError::InvalidRenewal)
        );
        assert!(encode_canonical_body(&invalid).is_err());
    }
    slow().validate_shape().unwrap();
}

/// P-PRESENCE-SCALE D1: a state's gossip id names its signed bytes: two
/// states never share one, and a field this build does not know changes it.
#[test]
fn presence_gossip_id_names_the_signed_state() {
    let state = signed(unsigned());
    let id = derive_presence_gossip_id(&state).unwrap();
    assert_eq!(id, derive_presence_gossip_id(&state.clone()).unwrap());
    assert_ne!(id, derive_presence_gossip_id(&signed(hidden())).unwrap());
    assert_ne!(id, derive_presence_gossip_id(&signed(slow())).unwrap());
    let mut resigned = state;
    resigned.device_signature = Ed25519Signature::from_bytes([10; 64]);
    assert_ne!(id, derive_presence_gossip_id(&resigned).unwrap());
}

#[test]
fn presence_state_topic_is_its_space_governance_scope() {
    let space = RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::SPACE_GOVERNANCE,
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    };
    let topic = unsigned().topic().unwrap();
    assert_eq!(topic, derive_room_scope_id(&space).unwrap());
    assert_eq!(
        topic.as_bytes().to_vec(),
        bytes(
            include_str!("../../../testdata/wire-v1/room-scoped-session-vectors.txt"),
            "space_topic",
        )
    );

    // No channel's topic is the Space's.
    let channel = RoomScopeIdBody {
        kind: RoomScopeKind::CHANNEL_AUTHORITY,
        channel_id: Some(RoomChannelId::from_bytes([2; 32])),
        ..space
    };
    assert_ne!(topic, derive_room_scope_id(&channel).unwrap());
}
