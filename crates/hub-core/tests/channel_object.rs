use hub_core::{
    channel_object::*,
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body, encode_canonical_body},
    content::{
        CONTENT_AEAD_TAG_BYTES, CONTENT_CIPHER_SUITE, CONTENT_CONTAINER_PREFIX_BYTES,
        CONTENT_CONTAINER_VERSION, CONTENT_MAX_CIPHERTEXT_BYTES, ContentDescriptorBinding,
        ContentKind,
    },
    ids::{
        AccountId, CiphertextBlobHash, ContentId, DeviceId, RoomChannelId, RoomId, RoomOperationId,
    },
    room_scope::{RoomScopeIdBody, RoomScopeKind},
    wire::{KeyWrapSuite, WireVersion},
};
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
fn message() -> RoomScopedMessageIdBody {
    RoomScopedMessageIdBody {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: RoomChannelId::from_bytes([2; 32]),
        author_account_id: AccountId::from_bytes([3; 32]),
        nonce: [7; 32],
    }
}
fn identity(kind: ChannelObjectKind) -> ChannelObjectIdentity {
    let metadata = kind == ChannelObjectKind::CHANNEL_METADATA;
    ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: RoomScopeIdBody {
            version: WireVersion::new(),
            kind: if metadata {
                RoomScopeKind::CHANNEL_AUTHORITY
            } else {
                RoomScopeKind::WRITER_LANE
            },
            room_id: message().room_id,
            channel_id: Some(message().channel_id),
            subject_account_id: (!metadata).then_some(message().author_account_id),
            authority_grant_id: (!metadata).then_some(RoomOperationId::from_bytes([4; 32])),
        },
        kind,
        author_account_id: message().author_account_id,
        author_device_id: DeviceId::from_bytes([5; 32]),
        author_device_generation: 1,
        object_nonce: [6; 32],
        message: (kind == ChannelObjectKind::MESSAGE_REVISION).then_some(message()),
    }
}
fn commitment(identity: ChannelObjectIdentity, bytes: u64) -> ChannelObjectCommitment {
    ChannelObjectCommitment {
        version: WireVersion::new(),
        identity,
        binding: ContentDescriptorBinding {
            version: WireVersion::new(),
            content_id: derive_channel_object_id(&identity).unwrap(),
            content_kind: ContentKind::FILE,
            container_version: CONTENT_CONTAINER_VERSION,
            cipher_suite: CONTENT_CIPHER_SUITE,
            key_wrap_suite: KeyWrapSuite::new(),
            revision: 1,
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([13; 32]),
            ciphertext_bytes: bytes,
            expires_at_ms: None,
        },
    }
}
#[test]
fn channel_object_identity_and_commitment_match_independent_vectors() {
    assert_eq!(
        encode_canonical_body(&message()).unwrap(),
        vector("message.body")
    );
    assert_eq!(
        derive_room_scoped_message_id(&message())
            .unwrap()
            .as_bytes()
            .as_slice(),
        vector("message.id")
    );
    for (name, kind, generation, bytes) in [
        ("metadata", ChannelObjectKind::CHANNEL_METADATA, 1, 4300),
        ("message", ChannelObjectKind::MESSAGE_REVISION, 1, 4300),
        ("attachment", ChannelObjectKind::ATTACHMENT, 1, 4300),
        (
            "maximum",
            ChannelObjectKind::MESSAGE_REVISION,
            u32::MAX,
            CONTENT_MAX_CIPHERTEXT_BYTES,
        ),
    ] {
        let id = ChannelObjectIdentity {
            author_device_generation: generation,
            ..identity(kind)
        };
        let encoded = encode_canonical_body(&id).unwrap();
        assert_eq!(encoded, vector(&format!("{name}.identity")));
        assert_eq!(
            decode_canonical_body::<ChannelObjectIdentity>(&encoded).unwrap(),
            id
        );
        assert_eq!(
            derive_channel_object_id(&id).unwrap().as_bytes().as_slice(),
            vector(&format!("{name}.content_id"))
        );
        let object = commitment(id, bytes);
        let encoded = encode_canonical_body(&object).unwrap();
        assert_eq!(encoded, vector(&format!("{name}.commitment")));
        assert_eq!(
            decode_canonical_body::<ChannelObjectCommitment>(&encoded).unwrap(),
            object
        );
        assert_eq!(
            derive_channel_object_commitment_digest(&object)
                .unwrap()
                .as_bytes()
                .as_slice(),
            vector(&format!("{name}.digest"))
        );
        if name == "maximum" {
            assert_eq!(
                encode_canonical_body(&id).unwrap().len(),
                hub_core::limits::CHANNEL_OBJECT_IDENTITY_BYTES
            );
            assert_eq!(
                encoded.len(),
                hub_core::limits::CHANNEL_OBJECT_COMMITMENT_BYTES
            );
        }
    }
}
#[test]
fn logical_message_owner_and_revision_identity_are_distinct() {
    let logical = message();
    let original = derive_room_scoped_message_id(&logical).unwrap();
    let other = RoomScopedMessageIdBody {
        author_account_id: AccountId::from_bytes([9; 32]),
        ..logical
    };
    assert_ne!(derive_room_scoped_message_id(&other).unwrap(), original);
    let first = identity(ChannelObjectKind::MESSAGE_REVISION);
    let sibling = ChannelObjectIdentity {
        author_device_id: DeviceId::from_bytes([9; 32]),
        object_nonce: [8; 32],
        ..first
    };
    assert_eq!(
        derive_room_scoped_message_id(&sibling.message.unwrap()).unwrap(),
        original
    );
    assert_ne!(
        derive_channel_object_id(&first).unwrap(),
        derive_channel_object_id(&sibling).unwrap()
    );
    let mut foreign = first;
    foreign.message = Some(other);
    assert!(foreign.validate_shape().is_err());
    let object = commitment(first, 4300);
    let mut alternate = object.clone();
    alternate.binding.ciphertext_blob_hash = CiphertextBlobHash::from_bytes([14; 32]);
    assert_eq!(
        derive_channel_object_id(&alternate.identity).unwrap(),
        object.binding.content_id
    );
    assert_ne!(
        derive_channel_object_commitment_digest(&alternate).unwrap(),
        derive_channel_object_commitment_digest(&object).unwrap()
    );
}
#[test]
fn channel_object_rejects_wrong_scope_owner_options_and_mutable_binding() {
    let base = identity(ChannelObjectKind::MESSAGE_REVISION);
    for field in 0..7 {
        let mut changed = base;
        match field {
            0 => changed.message = None,
            1 => changed.author_account_id = AccountId::from_bytes([9; 32]),
            2 => changed.author_device_id = DeviceId::from_bytes([0; 32]),
            3 => changed.author_device_generation = 0,
            4 => changed.object_nonce = [0; 32],
            5 => changed.scope.channel_id = Some(RoomChannelId::from_bytes([9; 32])),
            _ => changed.scope.kind = RoomScopeKind::SPACE_GOVERNANCE,
        };
        assert!(changed.validate_shape().is_err());
    }
    for kind in [
        ChannelObjectKind::ATTACHMENT,
        ChannelObjectKind::CHANNEL_METADATA,
    ] {
        let mut bad = identity(kind);
        bad.message = Some(message());
        assert!(bad.validate_shape().is_err());
    }
    let object = commitment(base, 4300);
    for field in 0..7 {
        let mut changed = object.clone();
        match field {
            0 => changed.binding.content_id = ContentId::from_bytes([0; 32]),
            1 => changed.binding.revision = 2,
            2 => changed.binding.expires_at_ms = Some(1),
            3 => changed.binding.cipher_suite = 2,
            4 => changed.binding.ciphertext_blob_hash = CiphertextBlobHash::from_bytes([0; 32]),
            5 => changed.binding.ciphertext_bytes = CONTENT_MAX_CIPHERTEXT_BYTES + 1,
            _ => changed.binding.ciphertext_bytes = CONTENT_CONTAINER_PREFIX_BYTES as u64,
        };
        assert!(changed.validate_shape().is_err());
    }
    let minimum = (CONTENT_CONTAINER_PREFIX_BYTES
        + CONTENT_AEAD_TAG_BYTES
        + encode_canonical_body(&base).unwrap().len()) as u64;
    commitment(base, minimum).validate_shape().unwrap();
    assert!(commitment(base, minimum - 1).validate_shape().is_err());
}

#[test]
fn channel_object_id_binds_each_valid_identity_field() {
    let original = identity(ChannelObjectKind::MESSAGE_REVISION);
    let id = derive_channel_object_id(&original).unwrap();
    for field in 0..8 {
        let mut changed = original;
        match field {
            0 => {
                changed.scope.room_id = RoomId::from_bytes([22; 32]);
                changed.message.as_mut().unwrap().room_id = changed.scope.room_id;
            }
            1 => {
                changed.scope.channel_id = Some(RoomChannelId::from_bytes([22; 32]));
                changed.message.as_mut().unwrap().channel_id = changed.scope.channel_id.unwrap();
            }
            2 => {
                changed.author_account_id = AccountId::from_bytes([22; 32]);
                changed.scope.subject_account_id = Some(changed.author_account_id);
                changed.message.as_mut().unwrap().author_account_id = changed.author_account_id;
            }
            3 => changed.scope.authority_grant_id = Some(RoomOperationId::from_bytes([22; 32])),
            4 => changed.author_device_id = DeviceId::from_bytes([22; 32]),
            5 => changed.author_device_generation = 2,
            6 => changed.object_nonce = [22; 32],
            _ => changed.message.as_mut().unwrap().nonce = [22; 32],
        }
        changed.validate_shape().unwrap();
        assert_ne!(derive_channel_object_id(&changed).unwrap(), id);
    }
    for kind in [
        ChannelObjectKind::CHANNEL_METADATA,
        ChannelObjectKind::ATTACHMENT,
    ] {
        assert_ne!(derive_channel_object_id(&identity(kind)).unwrap(), id);
    }
    let original = commitment(original, 4300);
    let mut changed = original.clone();
    changed.binding.ciphertext_bytes += 1;
    assert_ne!(
        derive_channel_object_commitment_digest(&original).unwrap(),
        derive_channel_object_commitment_digest(&changed).unwrap()
    );
}
#[test]
fn channel_object_rejects_unknown_and_noncanonical_encodings() {
    // 4 named the lane reaction's object, retired by #51.
    assert!(ChannelObjectKind::from_code(4).is_none());
    assert!(postcard::from_bytes::<ChannelObjectKind>(&[4]).is_err());
    let bytes = vector("message.identity");
    for version in [0, 2] {
        let mut bad = bytes.clone();
        bad[0] = version;
        assert!(decode_canonical_body::<ChannelObjectIdentity>(&bad).is_err());
    }
    let mut overlong = bytes.clone();
    overlong[0] = 0x81;
    overlong.insert(1, 0);
    assert!(decode_canonical_body::<ChannelObjectIdentity>(&overlong).is_err());
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(decode_canonical_body::<ChannelObjectIdentity>(&trailing).is_err());
    assert!(decode_canonical_body::<ChannelObjectIdentity>(&bytes[..bytes.len() - 1]).is_err());
    assert!(
        decode_canonical_body::<ChannelObjectCommitment>(&vec![
            0;
            hub_core::limits::CHANNEL_OBJECT_COMMITMENT_BYTES
                + 1
        ])
        .is_err()
    );
}
#[test]
fn channel_object_naming_a_newer_kind_or_suite_decodes_as_unknown() {
    let unknown = |bytes: &[u8]| match decode_canonical_body::<ChannelObjectCommitment>(bytes) {
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(code))) => code,
        other => panic!("expected an unknown kind, got {other:?}"),
    };
    let base = commitment(identity(ChannelObjectKind::ATTACHMENT), 4300);
    base.validate_shape().unwrap();

    let mut identity_kind = identity(ChannelObjectKind::ATTACHMENT);
    // 5 is the mini app update (webxdc S5), 6 to 10 the Yapps app records; 11 is the next
    // unknown kind.
    identity_kind.kind = ChannelObjectKind::from_code(11).unwrap();
    assert!(!identity_kind.kind.is_known());
    assert!(matches!(
        decode_canonical_body::<ChannelObjectIdentity>(
            &postcard::to_allocvec(&identity_kind).unwrap()
        ),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(11)))
    ));

    let mut content_kind = base.clone();
    content_kind.binding.content_kind = ContentKind::from_code(9).unwrap();
    assert_eq!(unknown(&postcard::to_allocvec(&content_kind).unwrap()), 9);

    let mut cipher = base.clone();
    cipher.binding.cipher_suite = 7;
    assert_eq!(unknown(&postcard::to_allocvec(&cipher).unwrap()), 7);

    let mut suite = base.clone();
    suite.binding.key_wrap_suite = postcard::from_bytes(&[0x20, 0x01, 0x05]).unwrap();
    assert_eq!(unknown(&postcard::to_allocvec(&suite).unwrap()), 5);

    // A known kind with a broken binding stays malformed.
    let mut zero_revision = base;
    zero_revision.binding.revision = 0;
    assert!(matches!(
        decode_canonical_body::<ChannelObjectCommitment>(
            &postcard::to_allocvec(&zero_revision).unwrap()
        ),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}

/// Webxdc S5: a mini app update is an object of its author's own writer lane
/// carrying no message identity, like an attachment origin.
#[test]
fn an_app_update_object_lives_in_its_authors_lane_without_a_message() {
    let update = identity(ChannelObjectKind::APP_UPDATE);
    assert!(ChannelObjectKind::APP_UPDATE.is_known());
    update.validate_shape().unwrap();
    commitment(update, 4300).validate_shape().unwrap();

    let mut with_message = update;
    with_message.message = Some(message());
    assert!(with_message.validate_shape().is_err());

    let mut other_lane = update;
    other_lane.scope.subject_account_id = Some(AccountId::from_bytes([9; 32]));
    assert!(other_lane.validate_shape().is_err());

    let mut channel_scope = update;
    channel_scope.scope.kind = RoomScopeKind::CHANNEL_AUTHORITY;
    channel_scope.scope.subject_account_id = None;
    channel_scope.scope.authority_grant_id = None;
    assert!(channel_scope.validate_shape().is_err());
}
