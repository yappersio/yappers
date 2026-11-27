#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    audience_key::{
        AudienceChannelBinding, AudienceRootContext, AudienceRootEpochIdBody,
        derive_audience_root_epoch_id,
    },
    bounded::{BoundedBytes, BoundedVec},
    channel_epoch_key_grant::{CompactKeyGrantAad, CompactKeyGrantDevice, CompactKeyGrantGroup},
    channel_key_epoch::{ChannelKeyEpochIdBody, derive_channel_key_epoch_id},
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body},
    ids::{
        AccountId, ChannelKeyEpochId, DeviceId, EncryptionKeyId, ManifestId, RoomChannelId, RoomId,
        RoomOperationId,
    },
    limits::{
        CHANNEL_KEY_EPOCH_ANNOUNCEMENT_ACTION_BYTES, CHANNEL_KEY_EPOCH_ID_BODY_BYTES,
        COMPACT_KEY_GRANT_AAD_BYTES,
    },
    room_operation::RoomOperationKind,
    room_scope::{RoomScopeIdBody, RoomScopeKind},
    room_scoped_control::*,
    room_scoped_governance::{GovernanceHeader, GovernanceRecord},
    room_scoped_operation::*,
    wire::{
        ChannelKeyHistoryLink, ContentKeyCiphertext, Ed25519Signature, HpkeEncapsulation,
        WireVersion,
    },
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
            ext: Default::default(),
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
        previous_epoch_id: None,
        key_commitment: [1; 32],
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
        ext: Default::default(),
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
            space_scope,
            channel_scope: Some(channel_scope),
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
        let mut body = epoch_id_body(epoch, generation);
        if epoch == u32::MAX {
            body.previous_epoch_id = Some(ChannelKeyEpochId::from_bytes([9; 32]));
        }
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
    let mut zero_commitment = base;
    zero_commitment.key_commitment = [0; 32];
    assert!(encode_canonical_body(&zero_commitment).is_err());
    let mut zero_previous = base;
    zero_previous.previous_epoch_id = Some(ChannelKeyEpochId::from_bytes([0; 32]));
    assert!(encode_canonical_body(&zero_previous).is_err());
}

/// Deep red-team finding 4: the epoch id commits to everything that defines
/// the epoch, including the key commitment and the epoch it replaces, so two
/// different announcements can never share an id. An absent or zero value
/// cannot stand in for either: shape validation refuses zero, and an absent
/// previous changes the id.
#[test]
fn channel_key_epoch_id_body_commits_to_previous_and_key_commitment() {
    let base = epoch_id_body(2, 1);
    let base_id = derive_channel_key_epoch_id(&base).unwrap();
    let mut other_key = base;
    other_key.key_commitment = [9; 32];
    assert_ne!(
        derive_channel_key_epoch_id(&other_key).unwrap(),
        base_id,
        "a different key commitment is a different epoch id"
    );
    let mut other_previous = base;
    other_previous.previous_epoch_id = Some(ChannelKeyEpochId::from_bytes([8; 32]));
    assert_ne!(
        derive_channel_key_epoch_id(&other_previous).unwrap(),
        base_id,
        "a different previous epoch is a different epoch id"
    );
    assert_eq!(
        derive_channel_key_epoch_id(&base).unwrap(),
        base_id,
        "the same body always derives the same id"
    );
}

#[test]
fn channel_key_epoch_announcement_round_trips_and_hits_exact_ceiling() {
    let initial = ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch: ChannelKeyEpochIdBody {
            previous_epoch_id: None,
            key_commitment: [13; 32],
            ..epoch_id_body(1, 1)
        },
        reason: ChannelKeyEpochReasonKind::INITIAL,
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
        epoch: ChannelKeyEpochIdBody {
            previous_epoch_id: Some(ChannelKeyEpochId::from_bytes([9; 32])),
            key_commitment: [13; 32],
            ..epoch_id_body(u32::MAX, u32::MAX)
        },
        reason: ChannelKeyEpochReasonKind::ROTATED,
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
        epoch: ChannelKeyEpochIdBody {
            previous_epoch_id: Some(ChannelKeyEpochId::from_bytes([9; 32])),
            key_commitment: [13; 32],
            ..epoch_id_body(1, 1)
        },
        reason: ChannelKeyEpochReasonKind::INITIAL,
        ext: Default::default(),
    };
    // INITIAL must not name a previous epoch.
    assert!(encode_canonical_body(&action).is_err());

    // MEMBERSHIP_CHANGED/ROTATED must name one.
    action.reason = ChannelKeyEpochReasonKind::MEMBERSHIP_CHANGED;
    action.epoch.previous_epoch_id = None;
    assert!(encode_canonical_body(&action).is_err());

    // A named previous epoch id must be nonzero.
    action.epoch.previous_epoch_id = Some(ChannelKeyEpochId::from_bytes([0; 32]));
    assert!(encode_canonical_body(&action).is_err());

    action.epoch.previous_epoch_id = Some(ChannelKeyEpochId::from_bytes([9; 32]));
    assert!(encode_canonical_body(&action).is_ok());

    // ADR 0055 plan slice S46a: the key commitment must be nonzero.
    action.epoch.key_commitment = [0; 32];
    assert!(encode_canonical_body(&action).is_err());
}

/// `action` announced in the Space scope, by its issuer.
fn space_epoch_announcement_operation(
    action: &ChannelKeyEpochAnnouncementAction,
) -> SignedRoomScopedOperation {
    let mut operation = epoch_announcement_operation(action);
    let body = &mut operation.unsigned.id_body;
    body.scope = scope(RoomScopeKind::SPACE_GOVERNANCE, action.epoch.room_id, None);
    body.authority.channel_scope = None;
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
            previous_epoch_id: None,
            key_commitment: [13; 32],
            ..epoch_id_body(1, 1)
        },
        reason: ChannelKeyEpochReasonKind::INITIAL,
        ext: Default::default(),
    };
    let announced = space_epoch_announcement_operation(&space_line);
    assert_eq!(
        decode_room_scoped_control_action(&announced).unwrap(),
        DecodedRoomScopedControlAction::ChannelKeyEpoch(Box::new(space_line.clone()))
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
        epoch: ChannelKeyEpochIdBody {
            previous_epoch_id: None,
            key_commitment: [13; 32],
            ..epoch_id_body(1, 1)
        },
        reason: ChannelKeyEpochReasonKind::INITIAL,
        ext: Default::default(),
    };
    let room_id = action.epoch.room_id;
    let channel_id = action.epoch.channel_id;
    let valid = epoch_announcement_operation(&action);
    validate_channel_key_epoch_context(&valid, None).unwrap();
    assert_eq!(
        decode_room_scoped_control_action(&valid).unwrap(),
        DecodedRoomScopedControlAction::ChannelKeyEpoch(Box::new(action))
    );

    // Missing channel proof: the scoped allow-list itself rejects this before
    // any binding check runs (mirrors CHANNEL_CREATED's own defense in depth).
    // The authorizing grant kind must change too: a CHANNEL_AUTHORITY-scope
    // operation with an absent channel proof and a CHANNEL_OPERATION grant is
    // rejected by shape alone, which would mask the allow-list check this
    // case exists to exercise.
    let mut no_proof = valid.clone();
    no_proof.unsigned.id_body.authority.channel_scope = None;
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
    wrong_channel.unsigned.id_body.authority.channel_scope = Some(other_channel_scope);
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
    wrong_room.unsigned.id_body.authority.space_scope = foreign_space_scope;
    wrong_room.unsigned.id_body.authority.channel_scope = Some(foreign_channel_scope);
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
            previous_epoch_id: Some(previous_id),
            key_commitment: [13; 32],
            ..previous
        },
        reason: ChannelKeyEpochReasonKind::ROTATED,
        ext: Default::default(),
    }
}

/// Deep audit 2026-11-12, M4: an epoch steps by exactly one -- one above the
/// previous epoch it names, 1 when it names none -- so no announcement jumps,
/// to `u32::MAX` least of all, past which no rotation could follow.
#[test]
fn epoch_announcement_steps_by_exactly_one() {
    let previous_body = epoch_id_body(5, 1);
    let previous_id = derive_channel_key_epoch_id(&previous_body).unwrap();

    for epoch in [5, 3, 7, u32::MAX] {
        let skipped =
            epoch_announcement_operation(&rotated_from(previous_body, previous_id, epoch));
        assert!(
            matches!(
                validate_channel_key_epoch_context(&skipped, Some(&previous_body)),
                Err(ChannelKeyEpochContextError::EpochNotNext)
            ),
            "epoch {epoch} after 5"
        );
    }

    let next = epoch_announcement_operation(&rotated_from(previous_body, previous_id, 6));
    validate_channel_key_epoch_context(&next, Some(&previous_body)).unwrap();

    // The last possible epoch has no successor.
    let last_body = epoch_id_body(u32::MAX, 1);
    let last_id = derive_channel_key_epoch_id(&last_body).unwrap();
    let after_last = epoch_announcement_operation(&rotated_from(last_body, last_id, u32::MAX));
    assert!(matches!(
        validate_channel_key_epoch_context(&after_last, Some(&last_body)),
        Err(ChannelKeyEpochContextError::EpochNotNext)
    ));

    // Named but not supplied for comparison.
    assert!(matches!(
        validate_channel_key_epoch_context(&next, None),
        Err(ChannelKeyEpochContextError::MissingPreviousEpoch)
    ));

    // Supplied previous does not match the named previous_epoch_id.
    let mut unrelated_previous = previous_body;
    unrelated_previous.nonce = [123; 32];
    assert!(matches!(
        validate_channel_key_epoch_context(&next, Some(&unrelated_previous)),
        Err(ChannelKeyEpochContextError::BindingMismatch)
    ));

    // INITIAL compares with nothing supplied and is epoch 1.
    let initial = |epoch: u32| {
        epoch_announcement_operation(&ChannelKeyEpochAnnouncementAction {
            version: WireVersion::new(),
            epoch: ChannelKeyEpochIdBody {
                previous_epoch_id: None,
                key_commitment: [13; 32],
                ..epoch_id_body(epoch, 1)
            },
            reason: ChannelKeyEpochReasonKind::INITIAL,
            ext: Default::default(),
        })
    };
    validate_channel_key_epoch_context(&initial(1), Some(&previous_body)).unwrap();
    for epoch in [2, u32::MAX] {
        assert!(matches!(
            validate_channel_key_epoch_context(&initial(epoch), None),
            Err(ChannelKeyEpochContextError::EpochNotNext)
        ));
    }
}

fn compact_aad(generation: u32) -> CompactKeyGrantAad {
    CompactKeyGrantAad {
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
    }
}

#[test]
fn compact_key_grant_aad_round_trips_and_hits_its_exact_ceiling() {
    for generation in [1, u32::MAX] {
        let value = compact_aad(generation);
        let aad = encode_canonical_body(&value).unwrap();
        assert_eq!(
            decode_canonical_body::<CompactKeyGrantAad>(&aad).unwrap(),
            value
        );
        if generation == u32::MAX {
            assert_eq!(aad.len(), COMPACT_KEY_GRANT_AAD_BYTES);
            assert_eq!(COMPACT_KEY_GRANT_AAD_BYTES, 299);
        }
    }
}

#[test]
fn compact_key_grant_rejects_zero_selectors_ciphertexts_and_trailing_bytes() {
    let original = compact_aad(1);
    macro_rules! zero {
        ($field:ident, $ty:ident) => {{
            let mut value = original;
            value.$field = $ty::from_bytes([0; 32]);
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

    let mut zero_grantor_generation = original;
    zero_grantor_generation.grantor_device_generation = 0;
    assert!(encode_canonical_body(&zero_grantor_generation).is_err());
    let mut zero_target_generation = original;
    zero_target_generation.target_device_generation = 0;
    assert!(encode_canonical_body(&zero_target_generation).is_err());

    let device = CompactKeyGrantDevice {
        device_id: DeviceId::from_bytes([6; 32]),
        device_generation: 1,
        hpke_enc: HpkeEncapsulation::from_bytes([10; 32]),
        wrapped_key: ContentKeyCiphertext::from_bytes([11; 48]),
        wrapped_history_key: None,
    };
    device.validate_shape().unwrap();
    let group = CompactKeyGrantGroup {
        target_account_id: AccountId::from_bytes([5; 32]),
        recipient_membership_operation_id: RoomOperationId::from_bytes([9; 32]),
        target_manifest_id: ManifestId::from_bytes([7; 32]),
        devices: BoundedVec::new(vec![device.clone()]).unwrap(),
    };
    group.validate_shape().unwrap();
    let mut zero_enc = device.clone();
    zero_enc.hpke_enc = HpkeEncapsulation::from_bytes([0; 32]);
    assert!(zero_enc.validate_shape().is_err());
    let mut zero_wrapped = device.clone();
    zero_wrapped.wrapped_key = ContentKeyCiphertext::from_bytes([0; 48]);
    assert!(zero_wrapped.validate_shape().is_err());
    let mut zero_generation = device;
    zero_generation.device_generation = 0;
    assert!(zero_generation.validate_shape().is_err());

    let canonical = encode_canonical_body(&original).unwrap();
    let mut trailing = canonical.clone();
    trailing.push(0);
    assert!(decode_canonical_body::<CompactKeyGrantAad>(&trailing).is_err());
    for end in 0..canonical.len() {
        assert!(decode_canonical_body::<CompactKeyGrantAad>(&canonical[..end]).is_err());
    }
}

/// A root carrier: a Space-line epoch whose binding names no operation and
/// whose root context carries the public audience.
fn root_carrier() -> ChannelKeyEpochAnnouncementAction {
    let room_id = RoomId::from_bytes([1; 32]);
    let line = derive_space_key_line_id(room_id);
    let epoch = ChannelKeyEpochIdBody {
        version: WireVersion::new(),
        room_id,
        channel_id: line,
        epoch: 1,
        issuer_account_id: AccountId::from_bytes([3; 32]),
        issuer_device_id: DeviceId::from_bytes([4; 32]),
        issuer_device_generation: 1,
        nonce: [6; 32],
        previous_epoch_id: None,
        key_commitment: [12; 32],
    };
    let carrier_id = derive_channel_key_epoch_id(&epoch).unwrap();
    let root_epoch = AudienceRootEpochIdBody {
        version: WireVersion::new(),
        room_id,
        audience_id: [7; 32],
        epoch: 1,
        issuer_account_id: epoch.issuer_account_id,
        issuer_device_id: epoch.issuer_device_id,
        issuer_device_generation: epoch.issuer_device_generation,
        nonce: carrier_id.into_bytes(),
    };
    let root_id = derive_audience_root_epoch_id(&root_epoch).unwrap();
    let root = AudienceRootContext {
        epoch: root_epoch,
        root_id,
        key_commitment: [8; 32],
        history_commitment: [9; 32],
        anchor: RoomScopedAnchor {
            space: BoundedVec::new(vec![RoomOperationId::from_bytes([10; 32])]).unwrap(),
            channel: BoundedVec::new(vec![]).unwrap(),
        },
        previous_root_id: None,
        ext: hub_core::audience_key::AudienceRootContextExtensions::default(),
    };
    let binding = AudienceChannelBinding {
        root_id,
        policy_stamp: [11; 32],
        audience_id: [7; 32],
        channel: line,
        epoch: carrier_id,
        operation: None,
    };
    ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch,
        reason: ChannelKeyEpochReasonKind::INITIAL,
        ext: ChannelKeyEpochExtensions {
            audience: Some(binding),
            audience_root: Some(root),
            ..Default::default()
        },
    }
}

#[test]
fn a_root_carrier_refuses_a_root_context_with_an_unknown_critical_field() {
    let mut carrier = root_carrier();
    let root = carrier.ext.audience_root.take().unwrap();
    let plain = hub_core::codec::encode_canonical_body(&root).unwrap();
    // The root's region ends its encoding: one unknown critical field 7, one value byte.
    let critical = [plain.as_slice(), &[3, 7, 1, 0xa5]].concat();
    let (unread, part) =
        hub_core::codec::decode_canonical_body_preserving_unknown::<AudienceRootContext>(&critical)
            .unwrap();
    assert_eq!(part, Some(UnknownPart::CriticalField(7)));
    carrier.ext.audience_root = Some(unread);
    assert!(matches!(
        hub_core::codec::encode_canonical_body(&carrier),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(7)))
    ));
}

/// A channel announcement bound to a root carrier by `operation`.
fn bound_announcement() -> ChannelKeyEpochAnnouncementAction {
    ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch: ChannelKeyEpochIdBody {
            previous_epoch_id: None,
            key_commitment: [13; 32],
            ..epoch_id_body(1, 1)
        },
        reason: ChannelKeyEpochReasonKind::INITIAL,
        ext: ChannelKeyEpochExtensions {
            audience: Some(AudienceChannelBinding {
                root_id: [20; 32],
                policy_stamp: [21; 32],
                audience_id: [7; 32],
                channel: RoomChannelId::from_bytes([2; 32]),
                epoch: ChannelKeyEpochId::from_bytes([22; 32]),
                operation: Some(RoomOperationId::from_bytes([23; 32])),
            }),
            ..Default::default()
        },
    }
}

#[test]
fn a_bound_channel_announcement_carries_no_bundle() {
    let bound = bound_announcement();
    bound.validate_shape().unwrap();
    let mut bundled = bound.clone();
    bundled.ext.key_bundle = Some(ChannelKeyBundleCommitment {
        hash: [1; 32],
        bytes: 1,
        chunks: 1,
    });
    assert!(bundled.validate_shape().is_err());
}

#[test]
fn an_audience_announcement_carries_no_channel_history_link() {
    let mut bound = bound_announcement();
    bound.ext.history = Some(ChannelKeyHistory {
        key_commitment: [1; 32],
        link: Some(ChannelKeyHistoryLink::from_bytes(
            [2; ChannelKeyHistoryLink::BYTE_LEN],
        )),
    });
    assert!(bound.validate_shape().is_err());

    bound.ext.history = Some(ChannelKeyHistory {
        key_commitment: [1; 32],
        link: None,
    });
    bound.validate_shape().unwrap();
}

#[test]
fn a_root_carrier_may_commit_to_a_bundle() {
    let mut carrier = root_carrier();
    carrier.ext.key_bundle = Some(ChannelKeyBundleCommitment {
        hash: [7; 32],
        bytes: 1,
        chunks: 1,
    });
    carrier.validate_shape().unwrap();
    let encoded = encode_canonical_body(&carrier).unwrap();
    assert_eq!(
        decode_canonical_body::<ChannelKeyEpochAnnouncementAction>(&encoded).unwrap(),
        carrier
    );
}
