use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body, encode_canonical_body},
    direct_message::{POLL_OPTIONS, PollExt, PollOption, PollOptions, PollQuestion},
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    room_scoped_poll::*,
    room_scoped_session::*,
    wire::{Ed25519Signature, WireVersion},
};

fn question(text: &str) -> PollQuestion {
    PollQuestion::new(text.to_owned()).unwrap()
}

fn option(text: &str) -> PollOption {
    PollOption::new(text.to_owned()).unwrap()
}

fn payload() -> PollDefinitionPayload {
    PollDefinitionPayload {
        version: WireVersion::new(),
        question: question("Lunch?"),
        options: PollOptions::new(vec![option("Pizza"), option("Sushi")]).unwrap(),
        multiple: true,
        show_voters: false,
        ends_at_ms: Some(1_000),
        ext: PollExt::default(),
    }
}

fn definition() -> RoomScopedPollDefinitionState {
    RoomScopedPollDefinitionState {
        version: WireVersion::new(),
        unsigned: RoomScopedPollDefinitionStateUnsigned {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            channel_id: RoomChannelId::from_bytes([2; 32]),
            target_create_operation_id: RoomOperationId::from_bytes([3; 32]),
            author_account_id: AccountId::from_bytes([4; 32]),
            membership_operation_id: RoomOperationId::from_bytes([5; 32]),
            device_id: DeviceId::from_bytes([6; 32]),
            device_generation: 1,
            sealed: SealedPollDefinition {
                nonce: [7; POLL_SEAL_NONCE_BYTES],
                ciphertext: BoundedBytes::new(vec![8; 30]).unwrap(),
            },
            ext: PollDefinitionStateExt::default(),
        },
        device_signature: Ed25519Signature::from_bytes([9; 64]),
    }
}

fn vote(voter: u8, revision: u64) -> RoomScopedPollVoteState {
    RoomScopedPollVoteState {
        version: WireVersion::new(),
        unsigned: RoomScopedPollVoteStateUnsigned {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            channel_id: RoomChannelId::from_bytes([2; 32]),
            target_create_operation_id: RoomOperationId::from_bytes([3; 32]),
            voter_account_id: AccountId::from_bytes([voter; 32]),
            membership_operation_id: RoomOperationId::from_bytes([5; 32]),
            device_id: DeviceId::from_bytes([6; 32]),
            device_generation: 1,
            revision,
            voted_at_ms: 900,
            sealed: SealedPollVote {
                nonce: [7; POLL_SEAL_NONCE_BYTES],
                ciphertext: BoundedBytes::new(vec![8; 30]).unwrap(),
            },
            ext: PollVoteStateExt::default(),
        },
        device_signature: Ed25519Signature::from_bytes([9; 64]),
    }
}

fn end() -> RoomScopedPollEndState {
    RoomScopedPollEndState {
        version: WireVersion::new(),
        unsigned: RoomScopedPollEndStateUnsigned {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            channel_id: RoomChannelId::from_bytes([2; 32]),
            target_create_operation_id: RoomOperationId::from_bytes([3; 32]),
            author_account_id: AccountId::from_bytes([4; 32]),
            membership_operation_id: RoomOperationId::from_bytes([5; 32]),
            device_id: DeviceId::from_bytes([6; 32]),
            device_generation: 1,
            ended_at_ms: 1_000,
            ext: PollEndStateExt::default(),
        },
        device_signature: Ed25519Signature::from_bytes([9; 64]),
    }
}

fn frame(kind: RoomScopedFrameKind) -> RoomScopedFrame {
    RoomScopedFrame {
        version: WireVersion::new(),
        kind,
    }
}

/// The payloads and states round-trip at their stated bounds, and the vote
/// payload is exact at 259 bytes with a full region.
#[test]
fn poll_payloads_and_states_round_trip_at_their_bounds() {
    let base = payload();
    let encoded = encode_canonical_body(&base).unwrap();
    assert_eq!(
        decode_canonical_body::<PollDefinitionPayload>(&encoded).unwrap(),
        base
    );

    let maximum = PollDefinitionPayload {
        question: question(&"🦀".repeat(300)),
        options: PollOptions::new(
            (1..=10_u32)
                .map(|index| {
                    option(
                        &char::from_u32(0x1f400 + index)
                            .unwrap()
                            .to_string()
                            .repeat(80),
                    )
                })
                .collect(),
        )
        .unwrap(),
        ends_at_ms: Some(u64::MAX),
        ..payload()
    };
    assert_eq!(
        encode_canonical_body(&maximum).unwrap().len(),
        POLL_DEFINITION_PAYLOAD_CORE_BYTES
    );
    let mut with_region = maximum;
    with_region.ext = postcard::from_bytes(&region_bytes(256, 100)).unwrap();
    assert_eq!(
        encode_canonical_body(&with_region).unwrap().len(),
        POLL_DEFINITION_PAYLOAD_BYTES
    );

    let vote_payload = PollVotePayload {
        version: WireVersion::new(),
        choices: (1 << 10) - 1,
        ext: postcard::from_bytes(&region_bytes(256, 100)).unwrap(),
    };
    let encoded = encode_canonical_body(&vote_payload).unwrap();
    assert_eq!(encoded.len(), POLL_VOTE_PAYLOAD_BYTES);
    assert_eq!(
        decode_canonical_body::<PollVotePayload>(&encoded).unwrap(),
        vote_payload
    );

    let definition = definition();
    let encoded = encode_canonical_body(&definition).unwrap();
    assert!(encoded.len() <= ROOM_SCOPED_POLL_DEFINITION_BYTES);
    assert_eq!(
        decode_canonical_body::<RoomScopedPollDefinitionState>(&encoded).unwrap(),
        definition
    );
    let vote_state = vote(10, 1);
    let encoded = encode_canonical_body(&vote_state).unwrap();
    assert!(encoded.len() <= ROOM_SCOPED_POLL_VOTE_BYTES);
    assert_eq!(
        decode_canonical_body::<RoomScopedPollVoteState>(&encoded).unwrap(),
        vote_state
    );
    let end = end();
    let encoded = encode_canonical_body(&end).unwrap();
    assert!(encoded.len() <= ROOM_SCOPED_POLL_END_BYTES);
    assert_eq!(
        decode_canonical_body::<RoomScopedPollEndState>(&encoded).unwrap(),
        end
    );
    assert_eq!(
        (
            ROOM_SCOPED_POLL_DEFINITION_BYTES,
            ROOM_SCOPED_POLL_VOTE_BYTES,
            ROOM_SCOPED_POLL_END_BYTES
        ),
        (5_264, 840, 529)
    );
}

#[test]
fn poll_shapes_refuse_zero_ids_bad_choices_and_zero_times() {
    let mut zero = definition();
    zero.unsigned.author_account_id = AccountId::from_bytes([0; 32]);
    assert_eq!(
        zero.validate_shape(),
        Err(RoomScopedPollShapeError::ZeroSelector)
    );

    let mut bad_choices = PollVotePayload {
        version: WireVersion::new(),
        choices: 1 << 10,
        ext: PollVoteExt::default(),
    };
    assert_eq!(
        bad_choices.validate_shape(),
        Err(RoomScopedPollShapeError::InvalidChoices)
    );
    bad_choices.choices = 1 << 9;
    bad_choices.validate_shape().unwrap();

    let mut zero_revision = vote(10, 0);
    assert_eq!(
        zero_revision.validate_shape(),
        Err(RoomScopedPollShapeError::ZeroRevision)
    );
    zero_revision.unsigned.revision = 1;
    zero_revision.unsigned.voted_at_ms = 0;
    assert_eq!(
        zero_revision.validate_shape(),
        Err(RoomScopedPollShapeError::ZeroRevision)
    );

    let mut zero_end = end();
    zero_end.unsigned.ended_at_ms = 0;
    assert_eq!(
        zero_end.validate_shape(),
        Err(RoomScopedPollShapeError::InvalidEnd)
    );

    let mut zero_signature = definition();
    zero_signature.device_signature = Ed25519Signature::from_bytes([0; 64]);
    assert_eq!(
        zero_signature.validate_shape(),
        Err(RoomScopedPollShapeError::ZeroSignature)
    );

    let mut duplicate = payload();
    duplicate.options = PollOptions::new(vec![option("a"), option("a")]).unwrap();
    assert_eq!(
        duplicate.validate_shape(),
        Err(RoomScopedPollShapeError::InvalidDefinition)
    );
}

/// Polls: one frame carries one poll's definition, page and end; a foreign
/// topic, an unordered voter page or a cursor behind the page is refused.
#[test]
fn poll_frames_round_trip_and_check_their_topic_target_and_order() {
    let definition = definition();
    let topic = definition.unsigned.topic().unwrap();
    let target = definition.unsigned.target_create_operation_id;
    let first = vote(10, 1);
    let second = vote(11, 1);
    let page = RoomScopedPollStatePage {
        target,
        definition: Some(definition.clone()),
        votes: BoundedVec::new(vec![first.clone(), second.clone()]).unwrap(),
        end: Some(end()),
        next: None,
    };
    let states = frame(RoomScopedFrameKind::PollStates {
        topic,
        poll: page.clone(),
    });
    let bytes = encode_canonical_body(&states).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&bytes).unwrap(),
        states
    );

    let mut foreign = page.clone();
    foreign.definition.as_mut().unwrap().unsigned.channel_id = RoomChannelId::from_bytes([7; 32]);
    assert!(
        frame(RoomScopedFrameKind::PollStates {
            topic,
            poll: foreign,
        })
        .validate_shape()
        .is_err()
    );
    let unordered = RoomScopedPollStatePage {
        target,
        definition: None,
        votes: BoundedVec::new(vec![second, first.clone()]).unwrap(),
        end: None,
        next: None,
    };
    assert!(
        frame(RoomScopedFrameKind::PollStates {
            topic,
            poll: unordered,
        })
        .validate_shape()
        .is_err()
    );
    let cursor = RoomScopedPollCursor {
        target,
        voter: AccountId::from_bytes([12; 32]),
    };
    let paged = RoomScopedPollStatePage {
        target,
        definition: None,
        votes: BoundedVec::new(vec![first]).unwrap(),
        end: None,
        next: Some(cursor),
    };
    frame(RoomScopedFrameKind::PollStates { topic, poll: paged })
        .validate_shape()
        .unwrap();
    let empty = RoomScopedPollStatePage {
        target,
        definition: None,
        votes: BoundedVec::default(),
        end: None,
        next: None,
    };
    assert!(
        frame(RoomScopedFrameKind::PollStates { topic, poll: empty })
            .validate_shape()
            .is_err()
    );

    let summary = |target: u8, ended| RoomScopedPollSummary {
        target: RoomOperationId::from_bytes([target; 32]),
        definition_digest: None,
        votes: (0, [0; 16]),
        ended_at_ms: ended,
    };
    let want = frame(RoomScopedFrameKind::PollStatesWant {
        topic,
        targets: BoundedVec::new(vec![summary(1, None), summary(2, Some(5))]).unwrap(),
        cursor: None,
        ext: Default::default(),
    });
    let bytes = encode_canonical_body(&want).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&bytes).unwrap(),
        want
    );
    assert!(
        frame(RoomScopedFrameKind::PollStatesWant {
            topic,
            targets: BoundedVec::new(vec![summary(2, None), summary(1, None)]).unwrap(),
            cursor: None,
            ext: Default::default(),
        })
        .validate_shape()
        .is_err()
    );
    assert!(
        frame(RoomScopedFrameKind::PollStatesWant {
            topic,
            targets: BoundedVec::new(vec![summary(1, Some(0))]).unwrap(),
            cursor: None,
            ext: Default::default(),
        })
        .validate_shape()
        .is_err()
    );
}

/// Polls: a definition's state id is stable and changes with its bytes; the
/// vote order is revision then device; choices helpers count set bits.
#[test]
fn poll_state_ids_orders_and_choice_helpers_are_stable() {
    let definition = definition();
    assert_eq!(
        definition.state_id().unwrap(),
        definition.state_id().unwrap()
    );
    let mut other = definition.clone();
    other.unsigned.device_generation = 2;
    assert_ne!(definition.state_id().unwrap(), other.state_id().unwrap());

    let low = vote(10, 1).unsigned;
    let mut high = low.clone();
    high.revision += 1;
    assert!(high.order() > low.order());
    let mut tie = low.clone();
    tie.device_id = DeviceId::from_bytes([9; 32]);
    assert!(tie.order() > low.order());

    assert!(choices_has(0b101, 0) && choices_has(0b101, 2));
    assert!(!choices_has(0b101, 1));
    assert!(!choices_has(0b101, POLL_OPTIONS));
    assert_eq!(choices_count(0b101), 2);
}

/// Polls: an unknown frame tag is unknown, never malformed.
#[test]
fn an_unknown_poll_frame_tag_stays_unknown() {
    let value = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::Close {
            code: RoomScopedCloseCode::DONE,
            retry_after_ms: None,
        },
    };
    let mut bytes = encode_canonical_body(&value).unwrap();
    bytes[1] = 127;
    assert!(matches!(
        decode_canonical_body::<RoomScopedFrame>(&bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(127)))
    ));
}

fn region_bytes(encoded_len: usize, field: u8) -> Vec<u8> {
    let entries = encoded_len - 2;
    let value = entries - 1 - 2;
    assert!((128..1 << 14).contains(&entries) && (128..1 << 14).contains(&value));
    let mut raw = vec![(entries as u8) | 0x80, (entries >> 7) as u8, field];
    raw.extend_from_slice(&[(value as u8) | 0x80, (value >> 7) as u8]);
    raw.resize(raw.len() + value, 0x5a);
    raw
}
