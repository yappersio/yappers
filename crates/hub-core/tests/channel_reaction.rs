use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_object::*,
    channel_publication::*,
    channel_reaction::*,
    codec::{decode_canonical_body, encode_canonical_body},
    ids::*,
    room_operation::RoomOperationKind,
    room_scope::*,
    room_scoped_operation::*,
    wire::*,
};

const THUMBS_UP: &str = "\u{1F44D}";

fn emoji(value: &str) -> ChannelReactionEmoji {
    ChannelReactionEmoji::new(value.to_string()).unwrap()
}

fn payload(value: &str, present: bool) -> ChannelReactionPayload {
    ChannelReactionPayload {
        version: WireVersion::new(),
        target_create_operation_id: RoomOperationId::from_bytes([0x31; 32]),
        emoji: emoji(value),
        present,
    }
}

/// A payload assembled field by field: V1 byte, the 32-byte target, the
/// emoji behind its one-byte length prefix, and the present byte.
fn payload_bytes(value: &str, present: bool) -> Vec<u8> {
    let mut bytes = vec![0x01];
    bytes.extend([0x31; 32]);
    bytes.push(value.len() as u8);
    bytes.extend(value.as_bytes());
    bytes.push(u8::from(present));
    bytes
}

#[test]
fn reaction_payload_matches_independently_assembled_bytes_at_its_exact_bound() {
    for present in [true, false] {
        let value = payload(THUMBS_UP, present);
        let bytes = encode_canonical_body(&value).unwrap();
        assert_eq!(bytes, payload_bytes(THUMBS_UP, present));
        assert_eq!(
            decode_canonical_body::<ChannelReactionPayload>(&bytes).unwrap(),
            value
        );
    }
    // One grapheme of exactly 64 bytes: a two-byte letter carrying 31
    // two-byte combining marks.
    let longest = format!("\u{E9}{}", "\u{301}".repeat(31));
    assert_eq!(longest.len(), CHANNEL_REACTION_EMOJI_BYTES);
    let bytes = encode_canonical_body(&payload(&longest, true)).unwrap();
    assert_eq!(bytes, payload_bytes(&longest, true));
    assert_eq!(bytes.len(), CHANNEL_REACTION_PAYLOAD_BYTES);
    assert!(ChannelReactionEmoji::new(format!("{longest}\u{301}")).is_err());
}

#[test]
fn reaction_emoji_is_exactly_one_grapheme_free_of_whitespace_and_controls() {
    for valid in [
        THUMBS_UP,
        // A skin tone modifier, a family ZWJ sequence, a flag's regional
        // indicator pair, a heart with its emoji presentation selector and
        // a keycap: each one extended grapheme cluster.
        "\u{1F44D}\u{1F3FD}",
        "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}",
        "\u{1F1F9}\u{1F1F7}",
        "\u{2764}\u{FE0F}",
        "1\u{FE0F}\u{20E3}",
    ] {
        assert_eq!(validate_reaction_emoji(valid), Ok(()), "{valid:?}");
        payload(valid, true).validate_shape().unwrap();
    }
    for invalid in [
        "",
        "\u{1F44D}\u{1F44E}",
        "\u{1F1F9}\u{1F1F7}\u{1F1F9}",
        "ab",
        " ",
        "\u{A0}",
        "\t",
        "\n",
        "\u{7}",
        "\u{1F44D} ",
    ] {
        assert_eq!(
            validate_reaction_emoji(invalid),
            Err(ChannelReactionError::InvalidEmoji),
            "{invalid:?}"
        );
        let value = payload(invalid, true);
        assert_eq!(
            value.validate_shape(),
            Err(ChannelReactionError::InvalidEmoji)
        );
        assert!(encode_canonical_body(&value).is_err());
        let bytes = payload_bytes(invalid, true);
        assert!(decode_canonical_body::<ChannelReactionPayload>(&bytes).is_err());
    }
}

#[test]
fn reaction_payload_rejects_a_zero_target_and_noncanonical_bytes() {
    let zero = ChannelReactionPayload {
        target_create_operation_id: RoomOperationId::from_bytes([0; 32]),
        ..payload(THUMBS_UP, true)
    };
    assert_eq!(
        zero.validate_shape(),
        Err(ChannelReactionError::InvalidShape)
    );
    assert!(encode_canonical_body(&zero).is_err());
    let rejects = |bytes: &[u8]| decode_canonical_body::<ChannelReactionPayload>(bytes).is_err();
    let valid = payload_bytes(THUMBS_UP, true);
    // An unknown version, a present byte other than 0 or 1, a trailing
    // byte and a truncated body.
    let mut version = valid.clone();
    version[0] = 2;
    assert!(rejects(&version));
    let mut present = valid.clone();
    *present.last_mut().unwrap() = 2;
    assert!(rejects(&present));
    let mut trailing = valid.clone();
    trailing.push(0);
    assert!(rejects(&trailing));
    assert!(rejects(&valid[..valid.len() - 1]));
    assert!(rejects(&vec![1; CHANNEL_REACTION_PAYLOAD_BYTES + 1]));
}

fn vector(name: &str) -> Vec<u8> {
    let hex = include_str!("../../../testdata/wire-v1/channel-object-vectors.txt")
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

fn publication(
    kind: ChannelPublicationKind,
    commitment: ChannelObjectCommitment,
    original_create_operation_id: Option<RoomOperationId>,
) -> ChannelObjectPublication {
    ChannelObjectPublication {
        version: WireVersion::new(),
        kind,
        commitment,
        original_create_operation_id,
        epoch_id: ChannelKeyEpochId::from_bytes([14; 32]),
    }
}

fn proof(scope: RoomScopeIdBody) -> RoomScopeProofReference {
    RoomScopeProofReference {
        scope,
        generation: RoomScopeGenerationIdBody {
            version: WireVersion::new(),
            scope_id: derive_room_scope_id(&scope).unwrap(),
            frontier_commitment: [7; 32],
        },
    }
}

/// `value` in its object's own writer lane, as a `MESSAGE` operation.
fn envelope(value: &ChannelObjectPublication) -> SignedRoomScopedOperation {
    let identity = &value.commitment.identity;
    let public = RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::SPACE_GOVERNANCE,
        room_id: identity.scope.room_id,
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    };
    let channel = RoomScopeIdBody {
        kind: RoomScopeKind::CHANNEL_AUTHORITY,
        channel_id: identity.scope.channel_id,
        ..public
    };
    let body = RoomScopedOperationIdBody {
        version: WireVersion::new(),
        scope: identity.scope,
        author_account_id: identity.author_account_id,
        author_device_id: identity.author_device_id,
        author_device_generation: identity.author_device_generation,
        author_manifest_id: ManifestId::from_bytes([9; 32]),
        author_seq: 1,
        previous_operation_id: None,
        causal_parents: BoundedVec::new(vec![]).unwrap(),
        authority: RoomScopedOperationAuthority {
            space_proof: proof(public),
            channel_proof: Some(proof(channel)),
            authorizing_grant: RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_OPERATION,
                operation_id: identity.scope.authority_grant_id,
            },
        },
        created_at_ms: 1000,
        operation_kind: RoomOperationKind::MESSAGE,
        operation_body: BoundedBytes::new(encode_canonical_body(value).unwrap()).unwrap(),
    };
    SignedRoomScopedOperation {
        version: WireVersion::new(),
        unsigned: RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id: derive_room_scoped_operation_id(&body).unwrap(),
            id_body: body,
        },
        device_signature: Ed25519Signature::from_bytes([1; 64]),
    }
}

fn create() -> SignedRoomScopedOperation {
    let commitment = decode_canonical_body(&vector("message.commitment")).unwrap();
    let value = publication(ChannelPublicationKind::MESSAGE_CREATED, commitment, None);
    envelope(&value)
}

fn reaction_to(target: RoomOperationId) -> SignedRoomScopedOperation {
    let commitment = decode_canonical_body(&vector("reaction.commitment")).unwrap();
    let value = publication(ChannelPublicationKind::REACTION, commitment, Some(target));
    envelope(&value)
}

#[test]
fn reaction_context_binds_a_message_create_of_its_own_channel() {
    let create = create();
    let reaction = reaction_to(create.unsigned.operation_id);
    validate_channel_reaction_context(&reaction, &create).unwrap();

    // A reaction naming another operation, or naming an edit.
    let stray = reaction_to(RoomOperationId::from_bytes([23; 32]));
    let commitment: ChannelObjectCommitment =
        decode_canonical_body(&vector("message.commitment")).unwrap();
    let edit = publication(
        ChannelPublicationKind::MESSAGE_EDITED,
        commitment.clone(),
        Some(RoomOperationId::from_bytes([8; 32])),
    );
    let edit = envelope(&edit);
    let reaction_to_edit = reaction_to(edit.unsigned.operation_id);
    // A create of another channel.
    let mut foreign = commitment;
    let other_channel = RoomChannelId::from_bytes([9; 32]);
    foreign.identity.scope.channel_id = Some(other_channel);
    foreign.identity.message.as_mut().unwrap().channel_id = other_channel;
    foreign.binding.content_id = derive_channel_object_id(&foreign.identity).unwrap();
    let foreign = publication(ChannelPublicationKind::MESSAGE_CREATED, foreign, None);
    let foreign = envelope(&foreign);
    let reaction_to_foreign = reaction_to(foreign.unsigned.operation_id);
    for (reaction, target) in [
        (&stray, &create),
        (&reaction_to_edit, &edit),
        (&reaction_to_foreign, &foreign),
    ] {
        assert_eq!(
            validate_channel_reaction_context(reaction, target),
            Err(ChannelReactionError::InvalidTargetReference)
        );
    }
    // Only a reaction reacts.
    assert_eq!(
        validate_channel_reaction_context(&create, &create),
        Err(ChannelReactionError::InvalidReaction)
    );
}
