#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_object::*,
    channel_publication::*,
    codec::decode_canonical_body,
    ids::*,
    room_operation::RoomOperationKind,
    room_scope::*,
    room_scoped_operation::*,
    wire::*,
};
fn bytes(source: &str, name: &str) -> Vec<u8> {
    let h = source
        .lines()
        .find_map(|line| line.strip_prefix(name).and_then(|v| v.strip_prefix('=')))
        .unwrap();
    (0..h.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap())
        .collect()
}
fn vector(name: &str) -> Vec<u8> {
    bytes(
        include_str!("../../../testdata/wire-v1/channel-publication-vectors.txt"),
        name,
    )
}
fn publication(name: &str) -> ChannelObjectPublication {
    let (kind, obj) = match name {
        "metadata" => (ChannelPublicationKind::METADATA, "metadata"),
        "create" => (ChannelPublicationKind::MESSAGE_CREATED, "message"),
        "edit" => (ChannelPublicationKind::MESSAGE_EDITED, "message"),
        "attachment" => (ChannelPublicationKind::ATTACHMENT, "attachment"),
        _ => (ChannelPublicationKind::MESSAGE_EDITED, "maximum"),
    };
    let names_create = kind == ChannelPublicationKind::MESSAGE_EDITED;
    ChannelObjectPublication {
        ext: Default::default(),
        version: WireVersion::new(),
        kind,
        commitment: decode_canonical_body(&bytes(
            include_str!("../../../testdata/wire-v1/channel-object-vectors.txt"),
            &format!("{obj}.commitment"),
        ))
        .unwrap(),
        original_create_operation_id: names_create.then_some(RoomOperationId::from_bytes([8; 32])),
        epoch_id: ChannelKeyEpochId::from_bytes([14; 32]),
    }
}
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
        ext: Default::default(),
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
            space_scope: public,
            channel_scope: Some(channel),
            authorizing_grant: RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_OPERATION,
                operation_id: Some(
                    identity
                        .scope
                        .authority_grant_id
                        .unwrap_or(RoomOperationId::from_bytes([4; 32])),
                ),
            },
        },
        created_at_ms: 1000,
        operation_kind: if value.kind == ChannelPublicationKind::METADATA {
            RoomOperationKind::METADATA
        } else {
            RoomOperationKind::MESSAGE
        },
        operation_body: BoundedBytes::new(encode_canonical_body(value).unwrap()).unwrap(),
    };
    let mut op = SignedRoomScopedOperation {
        version: WireVersion::new(),
        unsigned: RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id: RoomOperationId::from_bytes([1; 32]),
            id_body: body,
        },
        device_signature: Ed25519Signature::from_bytes([1; 64]),
    };
    rehash(&mut op);
    op
}
fn rehash(op: &mut SignedRoomScopedOperation) {
    op.unsigned.operation_id = derive_room_scoped_operation_id(&op.unsigned.id_body).unwrap();
}
fn refresh_content(value: &mut ChannelObjectPublication) {
    value.commitment.binding.content_id =
        derive_channel_object_id(&value.commitment.identity).unwrap();
}

#[test]
fn publication_vectors_and_scoped_unsigned_match_independent_bytes() {
    for name in ["metadata", "create", "edit", "attachment", "maximum_edit"] {
        let value = publication(name);
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(encoded, vector(&format!("{name}.publication")));
        assert_eq!(
            decode_canonical_body::<ChannelObjectPublication>(&encoded).unwrap(),
            value
        );
        assert_eq!(
            decode_scoped_channel_publication(&envelope(&value)).unwrap(),
            value
        );
        if name == "maximum_edit" {
            assert_eq!(
                encoded.len(),
                CHANNEL_OBJECT_PUBLICATION_BYTES - hub_core::limits::SMALL_EXTENSION_BYTES
            );
        }
    }
    let op = envelope(&publication("create"));
    assert_eq!(
        encode_canonical_body(&op.unsigned).unwrap(),
        vector("create.unsigned")
    );
    assert_eq!(
        op.unsigned.operation_id.as_bytes().as_slice(),
        vector("create.operation_id")
    );
}
#[test]
#[ignore = "manual golden fixture regeneration"]
fn print_channel_publication_scoped_vectors() {
    let op = envelope(&publication("create"));
    let hex = |bytes: &[u8]| {
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    println!(
        "create.operation_id={}",
        hex(op.unsigned.operation_id.as_bytes())
    );
    println!(
        "create.unsigned={}",
        hex(&encode_canonical_body(&op.unsigned).unwrap())
    );
}

#[test]
fn publication_rejects_unknown_encodings_and_wrong_options() {
    let raw = vector("create.publication");
    // 5 was the lane reaction, retired by #51; 6 was never known.
    for (offset, value) in [(0, 2), (1, 0), (1, 6)] {
        let mut bad = raw.clone();
        bad[offset] = value;
        assert!(decode_canonical_body::<ChannelObjectPublication>(&bad).is_err());
    }
    let mut bad = raw.clone();
    bad.push(0);
    assert!(decode_canonical_body::<ChannelObjectPublication>(&bad).is_err());
    let mut bad = raw.clone();
    bad.splice(1..2, [0x82, 0]);
    assert!(decode_canonical_body::<ChannelObjectPublication>(&bad).is_err());
    for end in 0..raw.len() {
        assert!(decode_canonical_body::<ChannelObjectPublication>(&raw[..end]).is_err());
    }
    let mut bad = publication("create");
    bad.original_create_operation_id = Some(RoomOperationId::from_bytes([8; 32]));
    assert!(encode_canonical_body(&bad).is_err());
    let mut bad = publication("edit");
    bad.original_create_operation_id = None;
    assert!(encode_canonical_body(&bad).is_err());
    bad.original_create_operation_id = Some(RoomOperationId::from_bytes([0; 32]));
    assert!(encode_canonical_body(&bad).is_err());
    // A kind this build does not know (5, the lane reaction retired by #51,
    // among them) decodes as unknown, never as malformed.
    assert!(ChannelPublicationKind::from_code(5).is_err());
    let mut unknown = raw.clone();
    unknown[1] = 5;
    assert!(matches!(
        decode_canonical_body::<ChannelObjectPublication>(&unknown),
        Err(hub_core::codec::CanonicalWireError::Unknown(_))
    ));
    // 6 is the mini app update (webxdc S5), 7 to 11 the Yapps app records; 12 is the next
    // unknown kind.
    for code in 6..=11 {
        assert!(ChannelPublicationKind::from_code(code).is_ok(), "{code}");
    }
    assert!(ChannelPublicationKind::from_code(12).is_err());
    let mut newer = raw.clone();
    newer[1] = 12;
    assert!(matches!(
        decode_canonical_body::<ChannelObjectPublication>(&newer),
        Err(hub_core::codec::CanonicalWireError::Unknown(_))
    ));
}
/// ADR 0055 plan slice S32: every publication binds the nonzero id of the
/// epoch whose key encrypted its object, as its last field.
#[test]
fn publication_binds_a_nonzero_epoch_as_its_last_field() {
    for name in ["metadata", "create", "edit", "attachment", "maximum_edit"] {
        let raw = vector(&format!("{name}.publication"));
        assert_eq!(&raw[raw.len() - 32..], &[14_u8; 32], "{name}");
        let mut zeroed = raw.clone();
        let tail = zeroed.len() - 32;
        zeroed[tail..].fill(0);
        assert!(decode_canonical_body::<ChannelObjectPublication>(&zeroed).is_err());
        let mut bad = publication(name);
        bad.epoch_id = ChannelKeyEpochId::from_bytes([0; 32]);
        assert!(encode_canonical_body(&bad).is_err(), "{name}");
    }
    let create = publication("create");
    let mut rebound = create.clone();
    rebound.epoch_id = ChannelKeyEpochId::from_bytes([15; 32]);
    assert_ne!(
        envelope(&create).unsigned.operation_id,
        envelope(&rebound).unsigned.operation_id,
        "the epoch binding is part of the signed publication"
    );
}
#[test]
fn envelope_context_mismatches_fail_after_valid_id_recomputation() {
    let original = envelope(&publication("metadata"));
    for index in 0..5 {
        let mut changed = original.clone();
        match index {
            0 => changed.unsigned.id_body.operation_kind = RoomOperationKind::MESSAGE,
            1 => changed.unsigned.id_body.author_account_id = AccountId::from_bytes([20; 32]),
            2 => changed.unsigned.id_body.author_device_id = DeviceId::from_bytes([20; 32]),
            3 => changed.unsigned.id_body.author_device_generation = 2,
            _ => {
                let scope = RoomScopeIdBody {
                    channel_id: Some(RoomChannelId::from_bytes([20; 32])),
                    ..changed.unsigned.id_body.scope
                };
                changed.unsigned.id_body.scope = scope;
                changed.unsigned.id_body.authority.channel_scope = Some(scope);
            }
        }
        rehash(&mut changed);
        assert!(decode_scoped_channel_publication(&changed).is_err());
    }
}
#[test]
fn edit_context_preserves_logical_message_across_sibling_and_new_grant() {
    let create = envelope(&publication("create"));
    let mut edit = publication("edit");
    edit.original_create_operation_id = Some(create.unsigned.operation_id);
    edit.commitment.identity.object_nonce = [20; 32];
    edit.commitment.identity.author_device_id = DeviceId::from_bytes([21; 32]);
    edit.commitment.identity.scope.authority_grant_id = Some(RoomOperationId::from_bytes([22; 32]));
    refresh_content(&mut edit);
    let mut op = envelope(&edit);
    op.unsigned.id_body.authority.authorizing_grant.operation_id =
        edit.commitment.identity.scope.authority_grant_id;
    rehash(&mut op);
    validate_channel_message_edit_context(&op, &create).unwrap();
    let mut unchanged = publication("edit");
    unchanged.original_create_operation_id = Some(create.unsigned.operation_id);
    assert!(validate_channel_message_edit_context(&envelope(&unchanged), &create).is_err());
    for index in 0..4 {
        let mut changed = edit.clone();
        match index {
            0 => changed.original_create_operation_id = Some(RoomOperationId::from_bytes([23; 32])),
            1 => {
                let a = AccountId::from_bytes([23; 32]);
                changed.commitment.identity.author_account_id = a;
                changed.commitment.identity.scope.subject_account_id = Some(a);
                changed
                    .commitment
                    .identity
                    .message
                    .as_mut()
                    .unwrap()
                    .author_account_id = a;
            }
            2 => {
                let c = RoomChannelId::from_bytes([23; 32]);
                changed.commitment.identity.scope.channel_id = Some(c);
                changed
                    .commitment
                    .identity
                    .message
                    .as_mut()
                    .unwrap()
                    .channel_id = c;
            }
            _ => changed.commitment.identity.message.as_mut().unwrap().nonce = [23; 32],
        }
        refresh_content(&mut changed);
        let mut changed_op = envelope(&changed);
        changed_op
            .unsigned
            .id_body
            .authority
            .authorizing_grant
            .operation_id = changed.commitment.identity.scope.authority_grant_id;
        rehash(&mut changed_op);
        assert!(validate_channel_message_edit_context(&changed_op, &create).is_err());
    }
    assert!(
        validate_channel_message_edit_context(&op, &envelope(&publication("attachment"))).is_err()
    );
}

/// Webxdc S5: a mini app update publication carries an `APP_UPDATE` object
/// and names the create of its instance message; anything else is refused.
#[test]
fn an_app_update_publication_names_its_instance_create() {
    let object = ChannelObjectIdentity {
        kind: ChannelObjectKind::APP_UPDATE,
        message: None,
        ..publication("attachment").commitment.identity
    };
    let attachment = publication("attachment");
    let commitment = ChannelObjectCommitment {
        identity: object,
        binding: hub_core::content::ContentDescriptorBinding {
            content_id: derive_channel_object_id(&object).unwrap(),
            ..attachment.commitment.binding
        },
        ..attachment.commitment
    };
    let update = ChannelObjectPublication {
        kind: ChannelPublicationKind::APP_UPDATE,
        commitment,
        original_create_operation_id: Some(RoomOperationId::from_bytes([8; 32])),
        ..attachment.clone()
    };
    update.validate_shape().unwrap();
    let raw = encode_canonical_body(&update).unwrap();
    assert_eq!(
        decode_canonical_body::<ChannelObjectPublication>(&raw).unwrap(),
        update
    );
    assert_eq!(
        decode_scoped_channel_publication(&envelope(&update))
            .unwrap()
            .kind,
        ChannelPublicationKind::APP_UPDATE
    );

    let mut no_instance = update.clone();
    no_instance.original_create_operation_id = None;
    assert!(no_instance.validate_shape().is_err());
    let mut zero_instance = update.clone();
    zero_instance.original_create_operation_id = Some(RoomOperationId::from_bytes([0; 32]));
    assert!(zero_instance.validate_shape().is_err());
    let mut wrong_object = attachment;
    wrong_object.kind = ChannelPublicationKind::APP_UPDATE;
    wrong_object.original_create_operation_id = Some(RoomOperationId::from_bytes([8; 32]));
    assert!(wrong_object.validate_shape().is_err());
}
