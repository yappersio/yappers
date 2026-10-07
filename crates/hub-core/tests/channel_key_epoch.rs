use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_epoch_key_grant::{
        ChannelEpochKeyGrant, ChannelEpochKeyGrantAad, ChannelEpochKeyGrantUnsigned,
    },
    channel_key_epoch::{ChannelKeyEpochIdBody, derive_channel_key_epoch_id},
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{
        AccountId, ChannelKeyEpochId, DeviceId, EncryptionKeyId, ManifestId, RoomChannelId, RoomId,
        RoomOperationId,
    },
    limits::{CHANNEL_KEY_EPOCH_ANNOUNCEMENT_ACTION_BYTES, CHANNEL_KEY_EPOCH_ID_BODY_BYTES},
    room_operation::RoomOperationKind,
    room_scope::{RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_control::*,
    room_scoped_governance::{GovernanceHeader, GovernanceRecord},
    room_scoped_operation::*,
    wire::{ContentKeyCiphertext, Ed25519Signature, HpkeEncapsulation, WireVersion},
};

fn scope(
    kind: RoomScopeKind,
    room_id: RoomId,
    channel_id: Option<RoomChannelId>,
) -> RoomScopeIdBody {
    RoomScopeIdBody {
        version: WireVersion::new(),
        kind,
        room_id,
        channel_id,
        subject_account_id: None,
        authority_grant_id: None,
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

// Zero signature is intentional: these fixtures exercise shape and context
// binding, not admission or signature verification.
fn signed(body: RoomScopedOperationIdBody) -> SignedRoomScopedOperation {
    SignedRoomScopedOperation {
        version: WireVersion::new(),
        unsigned: RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id: derive_room_scoped_operation_id(&body).unwrap(),
            id_body: body,
        },
        device_signature: Ed25519Signature::from_bytes([0; 64]),
    }
}

/// `action` as a GOVERNANCE operation's body (ADR 0055 plan slice S46m): a
/// governance record whose header is empty, which these checks never read.
fn governance_body(action: &RoomScopedControlAction) -> Vec<u8> {
    encode_canonical_body(&GovernanceRecord {
        header: GovernanceHeader {
            writes: BoundedVec::new(vec![]).unwrap(),
            reads: BoundedVec::new(vec![]).unwrap(),
            authority: BoundedVec::new(vec![]).unwrap(),
        },
        action: action.clone(),
    })
    .unwrap()
}

fn epoch_id_body(epoch: u32, generation: u32) -> ChannelKeyEpochIdBody {
    ChannelKeyEpochIdBody {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: RoomChannelId::from_bytes([2; 32]),
        epoch,
        issuer_account_id: AccountId::from_bytes([3; 32]),
        issuer_device_id: DeviceId::from_bytes([4; 32]),
        issuer_device_generation: generation,
        nonce: [5; 32],
    }
}

/// Builds a channel-authority-scoped, channel-key-epoch operation whose
/// author/device/generation exactly match `action.epoch`'s issuer fields.
fn epoch_announcement_operation(
    action: &ChannelKeyEpochAnnouncementAction,
) -> SignedRoomScopedOperation {
    let control = RoomScopedControlAction::channel_key_epoch(action).unwrap();
    let room_id = action.epoch.room_id;
    let channel_id = action.epoch.channel_id;
    let space_scope = scope(RoomScopeKind::SPACE_GOVERNANCE, room_id, None);
    let channel_scope = scope(RoomScopeKind::CHANNEL_AUTHORITY, room_id, Some(channel_id));
    signed(RoomScopedOperationIdBody {
        version: WireVersion::new(),
        scope: channel_scope,
        author_account_id: action.epoch.issuer_account_id,
        author_device_id: action.epoch.issuer_device_id,
        author_device_generation: action.epoch.issuer_device_generation,
        author_manifest_id: ManifestId::from_bytes([40; 32]),
        author_seq: 1,
        previous_operation_id: None,
        causal_parents: BoundedVec::new(vec![]).unwrap(),
        authority: RoomScopedOperationAuthority {
            space_proof: proof(space_scope),
            channel_proof: Some(proof(channel_scope)),
            authorizing_grant: RoomScopedGrantReference {
                kind: RoomScopedGrantKind::CHANNEL_OPERATION,
                operation_id: Some(RoomOperationId::from_bytes([50; 32])),
            },
        },
        created_at_ms: 2000,
        operation_kind: RoomOperationKind::GOVERNANCE,
        operation_body: BoundedBytes::new(governance_body(&control)).unwrap(),
    })
}

#[test]
fn channel_key_epoch_id_body_round_trips_and_hits_exact_ceiling() {
    for (epoch, generation) in [(1, 1), (u32::MAX, u32::MAX)] {
        let body = epoch_id_body(epoch, generation);
        let bytes = encode_canonical_body(&body).unwrap();
        assert!(bytes.len() <= CHANNEL_KEY_EPOCH_ID_BODY_BYTES);
        assert_eq!(
            decode_canonical_body::<ChannelKeyEpochIdBody>(&bytes).unwrap(),
            body
        );
        if epoch == u32::MAX {
            assert_eq!(bytes.len(), CHANNEL_KEY_EPOCH_ID_BODY_BYTES);
        }
    }
    let a = derive_channel_key_epoch_id(&epoch_id_body(1, 1)).unwrap();
    let b = derive_channel_key_epoch_id(&epoch_id_body(2, 1)).unwrap();
    assert_ne!(a, b);
}

#[test]
fn channel_key_epoch_id_body_rejects_zero_selectors() {
    let base = epoch_id_body(1, 1);
    let mut zero_room = base;
    zero_room.room_id = RoomId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&zero_room).is_err());
    let mut zero_channel = base;
    zero_channel.channel_id = RoomChannelId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&zero_channel).is_err());
    let mut zero_epoch = base;
    zero_epoch.epoch = 0;
    assert!(encode_canonical_body(&zero_epoch).is_err());
    let mut zero_account = base;
    zero_account.issuer_account_id = AccountId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&zero_account).is_err());
    let mut zero_device = base;
    zero_device.issuer_device_id = DeviceId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&zero_device).is_err());
    let mut zero_generation = base;
    zero_generation.issuer_device_generation = 0;
    assert!(encode_canonical_body(&zero_generation).is_err());
    let mut zero_nonce = base;
    zero_nonce.nonce = [0; 32];
    assert!(encode_canonical_body(&zero_nonce).is_err());
}

#[test]
fn channel_key_epoch_announcement_round_trips_and_hits_exact_ceiling() {
    let initial = ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch: epoch_id_body(1, 1),
        reason: ChannelKeyEpochReasonKind::INITIAL,
        previous_epoch_id: None,
        key_commitment: [13; 32],
        ext: Default::default(),
    };
    let bytes = encode_canonical_body(&initial).unwrap();
    assert!(bytes.len() <= CHANNEL_KEY_EPOCH_ANNOUNCEMENT_ACTION_BYTES);
    assert_eq!(
        decode_canonical_body::<ChannelKeyEpochAnnouncementAction>(&bytes).unwrap(),
        initial
    );

    let rotated = ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch: epoch_id_body(u32::MAX, u32::MAX),
        reason: ChannelKeyEpochReasonKind::ROTATED,
        previous_epoch_id: Some(ChannelKeyEpochId::from_bytes([9; 32])),
        key_commitment: [13; 32],
        ext: Default::default(),
    };
    let bytes = encode_canonical_body(&rotated).unwrap();
    assert_eq!(bytes.len(), CHANNEL_KEY_EPOCH_ANNOUNCEMENT_ACTION_BYTES);
    assert_eq!(
        decode_canonical_body::<ChannelKeyEpochAnnouncementAction>(&bytes).unwrap(),
        rotated
    );
}

#[test]
fn channel_key_epoch_announcement_rejects_reason_previous_epoch_mismatch() {
    let mut action = ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch: epoch_id_body(1, 1),
        reason: ChannelKeyEpochReasonKind::INITIAL,
        previous_epoch_id: Some(ChannelKeyEpochId::from_bytes([9; 32])),
        key_commitment: [13; 32],
        ext: Default::default(),
    };
    // INITIAL must not name a previous epoch.
    assert!(encode_canonical_body(&action).is_err());

    // MEMBERSHIP_CHANGED/ROTATED must name one.
    action.reason = ChannelKeyEpochReasonKind::MEMBERSHIP_CHANGED;
    action.previous_epoch_id = None;
    assert!(encode_canonical_body(&action).is_err());

    // A named previous epoch id must be nonzero.
    action.previous_epoch_id = Some(ChannelKeyEpochId::from_bytes([0; 32]));
    assert!(encode_canonical_body(&action).is_err());

    action.previous_epoch_id = Some(ChannelKeyEpochId::from_bytes([9; 32]));
    assert!(encode_canonical_body(&action).is_ok());

    // ADR 0055 plan slice S46a: the key commitment must be nonzero.
    action.key_commitment = [0; 32];
    assert!(encode_canonical_body(&action).is_err());
}

/// `action` announced in the Space scope, by its issuer.
fn space_epoch_announcement_operation(
    action: &ChannelKeyEpochAnnouncementAction,
) -> SignedRoomScopedOperation {
    let mut operation = epoch_announcement_operation(action);
    let body = &mut operation.unsigned.id_body;
    body.scope = scope(RoomScopeKind::SPACE_GOVERNANCE, action.epoch.room_id, None);
    body.authority.channel_proof = None;
    body.authority.authorizing_grant = RoomScopedGrantReference {
        kind: RoomScopedGrantKind::PUBLIC_OPERATION,
        operation_id: Some(RoomOperationId::from_bytes([51; 32])),
    };
    operation.unsigned.operation_id =
        derive_room_scoped_operation_id(&operation.unsigned.id_body).unwrap();
    operation
}

/// P-KEY-BUNDLE section 1: an epoch of the Space's key line is announced in
/// the Space scope, and decodes and binds there; one naming a channel there
/// is in the wrong scope.
#[test]
fn space_line_epoch_announcement_lives_in_the_space_scope() {
    let room_id = RoomId::from_bytes([1; 32]);
    let space_line = ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch: ChannelKeyEpochIdBody {
            channel_id: derive_space_key_line_id(room_id),
            ..epoch_id_body(1, 1)
        },
        reason: ChannelKeyEpochReasonKind::INITIAL,
        previous_epoch_id: None,
        key_commitment: [13; 32],
        ext: Default::default(),
    };
    let announced = space_epoch_announcement_operation(&space_line);
    assert_eq!(
        decode_room_scoped_control_action(&announced).unwrap(),
        DecodedRoomScopedControlAction::ChannelKeyEpoch(space_line.clone())
    );
    validate_channel_key_epoch_context(&announced, None).unwrap();

    let channel_line = ChannelKeyEpochAnnouncementAction {
        epoch: epoch_id_body(1, 1),
        ..space_line
    };
    assert!(matches!(
        decode_room_scoped_control_action(&space_epoch_announcement_operation(&channel_line)),
        Err(RoomScopedControlDecodeError::WrongScope)
    ));
}

#[test]
fn epoch_announcement_requires_matching_channel_scope_and_issuer() {
    let action = ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch: epoch_id_body(1, 1),
        reason: ChannelKeyEpochReasonKind::INITIAL,
        previous_epoch_id: None,
        key_commitment: [13; 32],
        ext: Default::default(),
    };
    let room_id = action.epoch.room_id;
    let channel_id = action.epoch.channel_id;
    let valid = epoch_announcement_operation(&action);
    validate_channel_key_epoch_context(&valid, None).unwrap();
    assert_eq!(
        decode_room_scoped_control_action(&valid).unwrap(),
        DecodedRoomScopedControlAction::ChannelKeyEpoch(action)
    );

    // Missing channel proof: the scoped allow-list itself rejects this before
    // any binding check runs (mirrors CHANNEL_CREATED's own defense in depth).
    // The authorizing grant kind must change too: a CHANNEL_AUTHORITY-scope
    // operation with an absent channel proof and a CHANNEL_OPERATION grant is
    // rejected by shape alone, which would mask the allow-list check this
    // case exists to exercise.
    let mut no_proof = valid.clone();
    no_proof.unsigned.id_body.authority.channel_proof = None;
    no_proof.unsigned.id_body.authority.authorizing_grant = RoomScopedGrantReference {
        kind: RoomScopedGrantKind::PUBLIC_OPERATION,
        operation_id: Some(RoomOperationId::from_bytes([51; 32])),
    };
    no_proof.unsigned.operation_id =
        derive_room_scoped_operation_id(&no_proof.unsigned.id_body).unwrap();
    assert!(matches!(
        validate_channel_key_epoch_context(&no_proof, None),
        Err(ChannelKeyEpochContextError::Control(_))
    ));

    // Scope names a different channel than the announced epoch.
    let mut wrong_channel = valid.clone();
    let other_channel_id = RoomChannelId::from_bytes([77; 32]);
    let other_channel_scope = scope(
        RoomScopeKind::CHANNEL_AUTHORITY,
        room_id,
        Some(other_channel_id),
    );
    wrong_channel.unsigned.id_body.scope = other_channel_scope;
    wrong_channel.unsigned.id_body.authority.channel_proof = Some(proof(other_channel_scope));
    wrong_channel.unsigned.operation_id =
        derive_room_scoped_operation_id(&wrong_channel.unsigned.id_body).unwrap();
    assert!(matches!(
        validate_channel_key_epoch_context(&wrong_channel, None),
        Err(ChannelKeyEpochContextError::BindingMismatch)
    ));

    // Scope names a different room than the announced epoch.
    let mut wrong_room = valid.clone();
    let foreign_room_id = RoomId::from_bytes([88; 32]);
    let foreign_space_scope = scope(RoomScopeKind::SPACE_GOVERNANCE, foreign_room_id, None);
    let foreign_channel_scope = scope(
        RoomScopeKind::CHANNEL_AUTHORITY,
        foreign_room_id,
        Some(channel_id),
    );
    wrong_room.unsigned.id_body.scope = foreign_channel_scope;
    wrong_room.unsigned.id_body.authority.space_proof = proof(foreign_space_scope);
    wrong_room.unsigned.id_body.authority.channel_proof = Some(proof(foreign_channel_scope));
    wrong_room.unsigned.operation_id =
        derive_room_scoped_operation_id(&wrong_room.unsigned.id_body).unwrap();
    assert!(matches!(
        validate_channel_key_epoch_context(&wrong_room, None),
        Err(ChannelKeyEpochContextError::BindingMismatch)
    ));

    // Author account/device/generation must equal the announced issuer.
    let mutations: [fn(&mut SignedRoomScopedOperation); 3] = [
        |op| op.unsigned.id_body.author_account_id = AccountId::from_bytes([99; 32]),
        |op| op.unsigned.id_body.author_device_id = DeviceId::from_bytes([99; 32]),
        |op| op.unsigned.id_body.author_device_generation = 7,
    ];
    for mutate in mutations {
        let mut other = valid.clone();
        mutate(&mut other);
        other.unsigned.operation_id =
            derive_room_scoped_operation_id(&other.unsigned.id_body).unwrap();
        assert!(matches!(
            validate_channel_key_epoch_context(&other, None),
            Err(ChannelKeyEpochContextError::BindingMismatch)
        ));
    }
}

fn rotated_from(
    previous: ChannelKeyEpochIdBody,
    previous_id: ChannelKeyEpochId,
    epoch: u32,
) -> ChannelKeyEpochAnnouncementAction {
    ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch: ChannelKeyEpochIdBody {
            epoch,
            nonce: [11; 32],
            ..previous
        },
        reason: ChannelKeyEpochReasonKind::ROTATED,
        previous_epoch_id: Some(previous_id),
        key_commitment: [13; 32],
        ext: Default::default(),
    }
}

#[test]
fn epoch_announcement_rejects_non_increasing_epoch() {
    let previous_body = epoch_id_body(5, 1);
    let previous_id = derive_channel_key_epoch_id(&previous_body).unwrap();

    let equal = epoch_announcement_operation(&rotated_from(previous_body, previous_id, 5));
    assert!(matches!(
        validate_channel_key_epoch_context(&equal, Some(&previous_body)),
        Err(ChannelKeyEpochContextError::NonIncreasingEpoch)
    ));

    let smaller = epoch_announcement_operation(&rotated_from(previous_body, previous_id, 3));
    assert!(matches!(
        validate_channel_key_epoch_context(&smaller, Some(&previous_body)),
        Err(ChannelKeyEpochContextError::NonIncreasingEpoch)
    ));

    let greater = epoch_announcement_operation(&rotated_from(previous_body, previous_id, 6));
    validate_channel_key_epoch_context(&greater, Some(&previous_body)).unwrap();

    // Named but not supplied for comparison.
    assert!(matches!(
        validate_channel_key_epoch_context(&greater, None),
        Err(ChannelKeyEpochContextError::MissingPreviousEpoch)
    ));

    // Supplied previous does not match the named previous_epoch_id.
    let mut unrelated_previous = previous_body;
    unrelated_previous.nonce = [123; 32];
    assert!(matches!(
        validate_channel_key_epoch_context(&greater, Some(&unrelated_previous)),
        Err(ChannelKeyEpochContextError::BindingMismatch)
    ));

    // INITIAL never compares, regardless of what is supplied.
    let initial = epoch_announcement_operation(&ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch: epoch_id_body(1, 1),
        reason: ChannelKeyEpochReasonKind::INITIAL,
        previous_epoch_id: None,
        key_commitment: [13; 32],
        ext: Default::default(),
    });
    validate_channel_key_epoch_context(&initial, Some(&previous_body)).unwrap();
}

fn epoch_grant(generation: u32, sequence: u64) -> ChannelEpochKeyGrant {
    ChannelEpochKeyGrant {
        version: WireVersion::new(),
        unsigned: ChannelEpochKeyGrantUnsigned {
            version: WireVersion::new(),
            aad: ChannelEpochKeyGrantAad {
                version: WireVersion::new(),
                epoch_id: ChannelKeyEpochId::from_bytes([1; 32]),
                grantor_account_id: AccountId::from_bytes([2; 32]),
                grantor_device_id: DeviceId::from_bytes([3; 32]),
                grantor_device_generation: generation,
                grantor_manifest_id: ManifestId::from_bytes([4; 32]),
                target_account_id: AccountId::from_bytes([5; 32]),
                target_device_id: DeviceId::from_bytes([6; 32]),
                target_device_generation: generation,
                target_manifest_id: ManifestId::from_bytes([7; 32]),
                target_encryption_key_id: EncryptionKeyId::from_bytes([8; 32]),
                recipient_membership_operation_id: RoomOperationId::from_bytes([9; 32]),
                grant_sequence: sequence,
            },
            hpke_enc: HpkeEncapsulation::from_bytes([10; 32]),
            wrapped_content_key: ContentKeyCiphertext::from_bytes([11; 48]),
        },
        device_signature: Ed25519Signature::from_bytes([12; 64]),
    }
}

#[test]
fn channel_epoch_key_grant_round_trips_and_hits_exact_ceilings() {
    for (generation, sequence) in [(1, 1), (u32::MAX, u64::MAX)] {
        let value = epoch_grant(generation, sequence);
        let aad = encode_canonical_body(&value.unsigned.aad).unwrap();
        let unsigned = encode_canonical_body(&value.unsigned).unwrap();
        let signed = encode_canonical_body(&value).unwrap();
        assert_eq!(
            decode_canonical_body::<ChannelEpochKeyGrantAad>(&aad).unwrap(),
            value.unsigned.aad
        );
        assert_eq!(
            decode_canonical_body::<ChannelEpochKeyGrantUnsigned>(&unsigned).unwrap(),
            value.unsigned
        );
        assert_eq!(
            decode_canonical_body::<ChannelEpochKeyGrant>(&signed).unwrap(),
            value
        );
        if generation == u32::MAX {
            assert_eq!((aad.len(), unsigned.len(), signed.len()), (309, 390, 455));
        }
    }
}

#[test]
fn epoch_grant_rejects_zero_selectors_and_trailing_bytes() {
    let original = epoch_grant(1, 1);
    macro_rules! zero {
        ($field:ident, $ty:ident) => {{
            let mut value = original.clone();
            value.unsigned.aad.$field = $ty::from_bytes([0; 32]);
            assert!(encode_canonical_body(&value).is_err());
        }};
    }
    zero!(epoch_id, ChannelKeyEpochId);
    zero!(grantor_account_id, AccountId);
    zero!(grantor_device_id, DeviceId);
    zero!(grantor_manifest_id, ManifestId);
    zero!(target_account_id, AccountId);
    zero!(target_device_id, DeviceId);
    zero!(target_manifest_id, ManifestId);
    zero!(target_encryption_key_id, EncryptionKeyId);
    zero!(recipient_membership_operation_id, RoomOperationId);

    let mut zero_grantor_generation = original.clone();
    zero_grantor_generation
        .unsigned
        .aad
        .grantor_device_generation = 0;
    assert!(encode_canonical_body(&zero_grantor_generation).is_err());
    let mut zero_target_generation = original.clone();
    zero_target_generation.unsigned.aad.target_device_generation = 0;
    assert!(encode_canonical_body(&zero_target_generation).is_err());
    let mut zero_sequence = original.clone();
    zero_sequence.unsigned.aad.grant_sequence = 0;
    assert!(encode_canonical_body(&zero_sequence).is_err());
    let mut zero_enc = original.clone();
    zero_enc.unsigned.hpke_enc = HpkeEncapsulation::from_bytes([0; 32]);
    assert!(encode_canonical_body(&zero_enc).is_err());
    let mut zero_wrapped = original.clone();
    zero_wrapped.unsigned.wrapped_content_key = ContentKeyCiphertext::from_bytes([0; 48]);
    assert!(encode_canonical_body(&zero_wrapped).is_err());
    let mut zero_signature = original.clone();
    zero_signature.device_signature = Ed25519Signature::from_bytes([0; 64]);
    assert!(encode_canonical_body(&zero_signature).is_err());

    let canonical = encode_canonical_body(&original).unwrap();
    let mut trailing = canonical.clone();
    trailing.push(0);
    assert!(decode_canonical_body::<ChannelEpochKeyGrant>(&trailing).is_err());
    for end in 0..canonical.len() {
        assert!(decode_canonical_body::<ChannelEpochKeyGrant>(&canonical[..end]).is_err());
    }
}
