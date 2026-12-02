#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::decode_canonical_body,
    fractional_index::OrderKey,
    ids::{
        AccountId, DeviceId, ManifestId, RoomCategoryId, RoomChannelId, RoomId, RoomOperationId,
    },
    limits::{
        ROOM_CATEGORY_ARCHIVED_ACTION_BYTES, ROOM_CATEGORY_CREATED_ACTION_BYTES,
        ROOM_CATEGORY_UPDATED_ACTION_BYTES, ROOM_CHANNEL_CREATED_ACTION_BYTES,
        ROOM_CHANNEL_PLACEMENT_SET_ACTION_BYTES, ROOM_SPACE_CREATED_ACTION_BYTES,
    },
    room::RoomName,
    room_category::RoomCategoryIdBody,
    room_channel::RoomChannelName,
    room_document::{RoomChannelIdBody, derive_room_channel_id},
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scope::{RoomScopeIdBody, RoomScopeKind},
    room_scoped_control::*,
    room_scoped_governance::{GovernanceHeader, GovernanceRecord},
    room_scoped_operation::*,
    room_target_join::{RoomTargetJoinRequestUnsigned, SignedRoomTargetJoinRequest},
    wire::{Ed25519Signature, WireVersion},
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

fn genesis_body() -> RoomScopedGenesisIdBody {
    RoomScopedGenesisIdBody {
        version: WireVersion::new(),
        space_kind: hub_core::room_scoped_control::SpaceKind::SPACE,
        group_channels: None,
        creator_account_id: AccountId::from_bytes([2; 32]),
        creator_device_id: DeviceId::from_bytes([5; 32]),
        creator_device_generation: 1,
        nonce: [9; 32],
    }
}

fn space_action() -> RoomSpaceCreatedAction {
    RoomSpaceCreatedAction {
        version: WireVersion::new(),
        kind: RoomSpaceCreatedKind::GENESIS,
        genesis: genesis_body(),
        name: RoomName::new("Test Space".to_string()).unwrap(),
        default_member_permissions: RoomPermissions::from_bits(
            RoomPermissions::VIEW_CHANNEL.bits() | RoomPermissions::SEND_MESSAGE.bits(),
        ),
        ext: Default::default(),
    }
}

fn space_created_operation(
    action: &RoomSpaceCreatedAction,
    room_id: RoomId,
) -> SignedRoomScopedOperation {
    let control = RoomScopedControlAction::space_created(action).unwrap();
    let space_scope = scope(RoomScopeKind::SPACE_GOVERNANCE, room_id, None);
    signed(RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope: space_scope,
        author_account_id: action.genesis.creator_account_id,
        author_device_id: action.genesis.creator_device_id,
        author_device_generation: action.genesis.creator_device_generation,
        author_manifest_id: ManifestId::from_bytes([3; 32]),
        author_seq: 1,
        previous_operation_id: None,
        causal_parents: BoundedVec::new(vec![]).unwrap(),
        authority: RoomScopedOperationAuthority {
            space_scope,
            channel_scope: None,
            authorizing_grant: RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_GENESIS,
                operation_id: None,
            },
        },
        created_at_ms: 1000,
        operation_kind: RoomOperationKind::GOVERNANCE,
        operation_body: BoundedBytes::new(governance_body(&control)).unwrap(),
    })
}

#[test]
fn space_created_round_trips_and_binds_room_id() {
    let action = space_action();
    let bytes = encode_canonical_body(&action).unwrap();
    assert!(bytes.len() <= ROOM_SPACE_CREATED_ACTION_BYTES);
    assert_eq!(
        decode_canonical_body::<RoomSpaceCreatedAction>(&bytes).unwrap(),
        action
    );

    let room_id = derive_room_scoped_room_id(&action.genesis).unwrap();
    let operation = space_created_operation(&action, room_id);
    assert_eq!(
        decode_room_scoped_control_action(&operation).unwrap(),
        DecodedRoomScopedControlAction::SpaceCreated(action.clone())
    );
    validate_space_created_context(&operation).unwrap();

    // A different genesis nonce derives a different, non-colliding room ID.
    let mut other_genesis = action.genesis;
    other_genesis.nonce = [10; 32];
    assert_ne!(derive_room_scoped_room_id(&other_genesis).unwrap(), room_id);
}

#[test]
fn space_created_rejects_wrong_scope_author_grant_or_room() {
    let action = space_action();
    let room_id = derive_room_scoped_room_id(&action.genesis).unwrap();
    let valid = space_created_operation(&action, room_id);
    validate_space_created_context(&valid).unwrap();

    // SPACE_CREATED cannot appear at all outside public governance.
    let mut wrong_scope = valid.clone();
    wrong_scope.unsigned.id_body.scope = scope(
        RoomScopeKind::CHANNEL_AUTHORITY,
        room_id,
        Some(RoomChannelId::from_bytes([6; 32])),
    );
    wrong_scope.unsigned.operation_id =
        derive_room_scoped_operation_id(&wrong_scope.unsigned.id_body).unwrap();
    assert!(matches!(
        validate_space_created_context(&wrong_scope),
        Err(RoomSpaceCreatedContextError::Control(_))
    ));

    let mutations: [fn(&mut SignedRoomScopedOperation); 5] = [
        |op| op.unsigned.id_body.author_account_id = AccountId::from_bytes([99; 32]),
        |op| {
            op.unsigned.id_body.authority.authorizing_grant = RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_OPERATION,
                operation_id: Some(RoomOperationId::from_bytes([1; 32])),
            };
        },
        |op| {
            // Keep the space scope consistent with the mutated scope
            // so this fails on the room-id binding, not general operation shape.
            op.unsigned.id_body.scope.room_id = RoomId::from_bytes([1; 32]);
            op.unsigned.id_body.authority.space_scope = op.unsigned.id_body.scope;
        },
        |op| {
            op.unsigned.id_body.author_seq = 2;
            op.unsigned.id_body.previous_operation_id = Some(RoomOperationId::from_bytes([1; 32]));
        },
        |op| {
            op.unsigned.id_body.causal_parents =
                BoundedVec::new(vec![RoomOperationId::from_bytes([1; 32])]).unwrap();
        },
    ];
    for mutate in mutations {
        let mut other = valid.clone();
        mutate(&mut other);
        other.unsigned.operation_id =
            derive_room_scoped_operation_id(&other.unsigned.id_body).unwrap();
        assert!(matches!(
            validate_space_created_context(&other),
            Err(RoomSpaceCreatedContextError::BindingMismatch)
        ));
    }
}

#[test]
fn space_created_rejects_zero_nonce_and_trailing_bytes() {
    let action = space_action();
    let bytes = encode_canonical_body(&action).unwrap();

    let mut zero_nonce = action.clone();
    zero_nonce.genesis.nonce = [0; 32];
    assert!(encode_canonical_body(&zero_nonce).is_err());

    let mut zero_account = action.clone();
    zero_account.genesis.creator_account_id = AccountId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&zero_account).is_err());

    let mut zero_device = action.clone();
    zero_device.genesis.creator_device_id = DeviceId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&zero_device).is_err());

    let mut zero_generation = action.clone();
    zero_generation.genesis.creator_device_generation = 0;
    assert!(encode_canonical_body(&zero_generation).is_err());

    let mut empty_name = action.clone();
    empty_name.name = RoomName::new(String::new()).unwrap();
    assert!(encode_canonical_body(&empty_name).is_err());

    for version in [0, 2] {
        let mut invalid = bytes.clone();
        invalid[0] = version;
        assert!(decode_canonical_body::<RoomSpaceCreatedAction>(&invalid).is_err());
    }
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(decode_canonical_body::<RoomSpaceCreatedAction>(&trailing).is_err());
    assert!(decode_canonical_body::<RoomSpaceCreatedAction>(&bytes[..bytes.len() - 1]).is_err());
}

fn channel_body(room_id: RoomId, nonce: [u8; 32]) -> RoomChannelIdBody {
    RoomChannelIdBody {
        version: WireVersion::new(),
        room_id,
        nonce,
    }
}

fn channel_action(channel: RoomChannelIdBody) -> RoomChannelCreatedAction {
    RoomChannelCreatedAction {
        version: WireVersion::new(),
        kind: RoomChannelCreatedKind::GENESIS,
        channel_type: RoomChannelType::TEXT,
        channel,
        name: RoomChannelName::new("general".to_string()).unwrap(),
        icon: None,
        ext: Default::default(),
    }
}

fn channel_created_operation(
    action: &RoomChannelCreatedAction,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> SignedRoomScopedOperation {
    let control = RoomScopedControlAction::channel_created(action).unwrap();
    let space_scope = scope(RoomScopeKind::SPACE_GOVERNANCE, room_id, None);
    let channel_scope = scope(RoomScopeKind::CHANNEL_AUTHORITY, room_id, Some(channel_id));
    signed(RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope: channel_scope,
        author_account_id: AccountId::from_bytes([2; 32]),
        author_device_id: DeviceId::from_bytes([5; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([3; 32]),
        author_seq: 1,
        previous_operation_id: None,
        causal_parents: BoundedVec::new(vec![]).unwrap(),
        authority: RoomScopedOperationAuthority {
            space_scope,
            channel_scope: None,
            authorizing_grant: RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_GENESIS,
                operation_id: None,
            },
        },
        created_at_ms: 1000,
        operation_kind: RoomOperationKind::GOVERNANCE,
        operation_body: BoundedBytes::new(governance_body(&control)).unwrap(),
    })
}

#[test]
fn channel_created_round_trips_and_binds_channel_scope() {
    let room_id = RoomId::from_bytes([1; 32]);
    let channel = channel_body(room_id, [4; 32]);
    let action = channel_action(channel);
    let bytes = encode_canonical_body(&action).unwrap();
    assert!(bytes.len() <= ROOM_CHANNEL_CREATED_ACTION_BYTES);
    assert_eq!(
        decode_canonical_body::<RoomChannelCreatedAction>(&bytes).unwrap(),
        action
    );

    let channel_id = derive_room_channel_id(&channel).unwrap();
    let operation = channel_created_operation(&action, room_id, channel_id);
    assert_eq!(
        decode_room_scoped_control_action(&operation).unwrap(),
        DecodedRoomScopedControlAction::ChannelCreated(action.clone())
    );
    validate_channel_created_context(&operation).unwrap();
}

#[test]
fn channel_created_rejects_channel_scope_and_foreign_room() {
    let room_id = RoomId::from_bytes([1; 32]);
    let channel = channel_body(room_id, [4; 32]);
    let action = channel_action(channel);
    let channel_id = derive_room_channel_id(&channel).unwrap();
    let valid = channel_created_operation(&action, room_id, channel_id);
    validate_channel_created_context(&valid).unwrap();

    // A channel proof means this is not the channel's first operation. The
    // scoped allow-list already gates CHANNEL_CREATED on its absence, so
    // this surfaces as a decode-level rejection rather than a binding one;
    // the context checker's own redundant check is defense in depth for a
    // caller that skips that allow-list.
    let mut with_proof = valid.clone();
    let channel_scope = with_proof.unsigned.id_body.scope;
    with_proof.unsigned.id_body.authority.channel_scope = Some(channel_scope);
    with_proof.unsigned.operation_id =
        derive_room_scoped_operation_id(&with_proof.unsigned.id_body).unwrap();
    assert!(matches!(
        validate_channel_created_context(&with_proof),
        Err(RoomChannelCreatedContextError::Control(_))
    ));

    // The carried channel body names a different room than the enclosing scope.
    let foreign_action = channel_action(channel_body(RoomId::from_bytes([9; 32]), [4; 32]));
    let mut foreign = valid.clone();
    let control = RoomScopedControlAction::channel_created(&foreign_action).unwrap();
    foreign.unsigned.id_body.operation_body = BoundedBytes::new(governance_body(&control)).unwrap();
    foreign.unsigned.operation_id =
        derive_room_scoped_operation_id(&foreign.unsigned.id_body).unwrap();
    assert!(matches!(
        validate_channel_created_context(&foreign),
        Err(RoomChannelCreatedContextError::BindingMismatch)
    ));

    // The scope's channel id no longer matches the one derived from the body.
    let mut wrong_channel_id = valid.clone();
    wrong_channel_id.unsigned.id_body.scope.channel_id = Some(RoomChannelId::from_bytes([8; 32]));
    wrong_channel_id.unsigned.operation_id =
        derive_room_scoped_operation_id(&wrong_channel_id.unsigned.id_body).unwrap();
    assert!(matches!(
        validate_channel_created_context(&wrong_channel_id),
        Err(RoomChannelCreatedContextError::BindingMismatch)
    ));
}

// ADR 0055 plan slice S20: categories and channel ordering.

fn category_body(room_id: RoomId, nonce: [u8; 32]) -> RoomCategoryIdBody {
    RoomCategoryIdBody {
        version: WireVersion::new(),
        room_id,
        nonce,
    }
}

fn category_action(category: RoomCategoryIdBody, order_key: OrderKey) -> RoomCategoryCreatedAction {
    RoomCategoryCreatedAction {
        version: WireVersion::new(),
        kind: RoomCategoryCreatedKind::GENESIS,
        category,
        name: RoomChannelName::new("General".to_string()).unwrap(),
        order_key,
        ext: Default::default(),
    }
}

fn category_created_operation(
    action: &RoomCategoryCreatedAction,
    room_id: RoomId,
) -> SignedRoomScopedOperation {
    let control = RoomScopedControlAction::category_created(action).unwrap();
    let space_scope = scope(RoomScopeKind::SPACE_GOVERNANCE, room_id, None);
    signed(RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope: space_scope,
        author_account_id: AccountId::from_bytes([2; 32]),
        author_device_id: DeviceId::from_bytes([5; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([3; 32]),
        author_seq: 1,
        previous_operation_id: None,
        causal_parents: BoundedVec::new(vec![]).unwrap(),
        authority: RoomScopedOperationAuthority {
            space_scope,
            channel_scope: None,
            authorizing_grant: RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_GENESIS,
                operation_id: None,
            },
        },
        created_at_ms: 1000,
        operation_kind: RoomOperationKind::GOVERNANCE,
        operation_body: BoundedBytes::new(governance_body(&control)).unwrap(),
    })
}

fn channel_placement_operation(
    action: &RoomChannelPlacementSetAction,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> SignedRoomScopedOperation {
    let control = RoomScopedControlAction::channel_placement_set(action).unwrap();
    let space_scope = scope(RoomScopeKind::SPACE_GOVERNANCE, room_id, None);
    let channel_scope = scope(RoomScopeKind::CHANNEL_AUTHORITY, room_id, Some(channel_id));
    // author_seq 1 with no previous operation, exactly like
    // `channel_created_operation` above: this is a standalone fixture for
    // shape/partition checks, never admitted into a real chain, and
    // `RoomScopedOperationIdBody::validate_shape` requires author_seq 1 to
    // pair with `previous_operation_id: None` (author_seq >= 2 requires a
    // nonzero previous) regardless of the channel proof carried alongside.
    signed(RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope: channel_scope,
        author_account_id: AccountId::from_bytes([2; 32]),
        author_device_id: DeviceId::from_bytes([5; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([3; 32]),
        author_seq: 1,
        previous_operation_id: None,
        causal_parents: BoundedVec::new(vec![]).unwrap(),
        authority: RoomScopedOperationAuthority {
            space_scope,
            channel_scope: Some(channel_scope),
            authorizing_grant: RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_GENESIS,
                operation_id: None,
            },
        },
        created_at_ms: 1000,
        operation_kind: RoomOperationKind::GOVERNANCE,
        operation_body: BoundedBytes::new(governance_body(&control)).unwrap(),
    })
}

#[test]
fn category_created_round_trips_and_binds_room() {
    let room_id = RoomId::from_bytes([1; 32]);
    let category = category_body(room_id, [4; 32]);
    let action = category_action(category, OrderKey::first());
    let bytes = encode_canonical_body(&action).unwrap();
    assert!(bytes.len() <= ROOM_CATEGORY_CREATED_ACTION_BYTES);
    assert_eq!(
        decode_canonical_body::<RoomCategoryCreatedAction>(&bytes).unwrap(),
        action
    );

    let operation = category_created_operation(&action, room_id);
    assert_eq!(
        decode_room_scoped_control_action(&operation).unwrap(),
        DecodedRoomScopedControlAction::CategoryCreated(action.clone())
    );
    validate_category_created_context(&operation).unwrap();

    // Category lifecycle lives only in SPACE_GOVERNANCE, unlike
    // CHANNEL_PLACEMENT_SET, which lives in the channel's own scope.
    let mut wrong_scope = operation.clone();
    let channel_scope = scope(
        RoomScopeKind::CHANNEL_AUTHORITY,
        room_id,
        Some(RoomChannelId::from_bytes([6; 32])),
    );
    wrong_scope.unsigned.id_body.scope = channel_scope;
    wrong_scope.unsigned.id_body.authority.channel_scope = Some(channel_scope);
    wrong_scope.unsigned.operation_id =
        derive_room_scoped_operation_id(&wrong_scope.unsigned.id_body).unwrap();
    assert!(matches!(
        decode_room_scoped_control_action(&wrong_scope),
        Err(RoomScopedControlDecodeError::WrongScope)
    ));

    // The carried id body names a different room than the enclosing scope.
    let foreign_action = category_action(
        category_body(RoomId::from_bytes([9; 32]), [4; 32]),
        OrderKey::first(),
    );
    let mut foreign = operation;
    let control = RoomScopedControlAction::category_created(&foreign_action).unwrap();
    foreign.unsigned.id_body.operation_body = BoundedBytes::new(governance_body(&control)).unwrap();
    foreign.unsigned.operation_id =
        derive_room_scoped_operation_id(&foreign.unsigned.id_body).unwrap();
    assert!(matches!(
        validate_category_created_context(&foreign),
        Err(RoomCategoryCreatedContextError::BindingMismatch)
    ));
}

#[test]
fn category_created_rejects_zero_nonce_empty_name_and_empty_order_key() {
    let room_id = RoomId::from_bytes([1; 32]);
    let category = category_body(room_id, [4; 32]);
    let action = category_action(category, OrderKey::first());
    let bytes = encode_canonical_body(&action).unwrap();

    let mut zero_nonce = action.clone();
    zero_nonce.category.nonce = [0; 32];
    assert!(encode_canonical_body(&zero_nonce).is_err());

    let mut zero_room = action.clone();
    zero_room.category.room_id = RoomId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&zero_room).is_err());

    let mut empty_name = action.clone();
    empty_name.name = RoomChannelName::new(String::new()).unwrap();
    assert!(encode_canonical_body(&empty_name).is_err());

    // `OrderKey` refuses empty bytes at construction, so an empty order key
    // cannot be built directly the way an empty name can (the byte bound
    // alone permits zero bytes; only the containing action's own
    // non-emptiness rule catches that case, for both fields). This
    // corrupts the wire form instead: the order key is this action's last
    // field, so truncating its single content byte and zeroing the
    // now-final length-prefix byte encodes an empty one.
    let mut empty_order_key = bytes[..bytes.len() - 1].to_vec();
    *empty_order_key.last_mut().unwrap() = 0;
    assert!(decode_canonical_body::<RoomCategoryCreatedAction>(&empty_order_key).is_err());

    for version in [0, 2] {
        let mut invalid = bytes.clone();
        invalid[0] = version;
        assert!(decode_canonical_body::<RoomCategoryCreatedAction>(&invalid).is_err());
    }
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(decode_canonical_body::<RoomCategoryCreatedAction>(&trailing).is_err());
    assert!(decode_canonical_body::<RoomCategoryCreatedAction>(&bytes[..bytes.len() - 1]).is_err());
}

#[test]
fn category_updated_rejects_zero_id_and_requires_a_change() {
    let category_id = RoomCategoryId::from_bytes([7; 32]);

    let mut zero_id = RoomCategoryUpdatedAction {
        version: WireVersion::new(),
        category_id: RoomCategoryId::from_bytes([0; 32]),
        name: Some(RoomChannelName::new("Renamed".to_string()).unwrap()),
        order_key: None,
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&zero_id).is_err());
    zero_id.category_id = category_id;
    encode_canonical_body(&zero_id).unwrap();

    // Neither a new name nor a new order key: not a meaningful update.
    let empty_update = RoomCategoryUpdatedAction {
        version: WireVersion::new(),
        category_id,
        name: None,
        order_key: None,
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&empty_update).is_err());

    let mut empty_name = empty_update;
    empty_name.name = Some(RoomChannelName::new(String::new()).unwrap());
    assert!(encode_canonical_body(&empty_name).is_err());

    // An order key alone, with no rename, is a valid, meaningful update.
    let order_key_only = RoomCategoryUpdatedAction {
        version: WireVersion::new(),
        category_id,
        name: None,
        order_key: Some(OrderKey::first()),
        ext: Default::default(),
    };
    let bytes = encode_canonical_body(&order_key_only).unwrap();
    assert!(bytes.len() <= ROOM_CATEGORY_UPDATED_ACTION_BYTES);
    assert_eq!(
        decode_canonical_body::<RoomCategoryUpdatedAction>(&bytes).unwrap(),
        order_key_only
    );

    // Same wire-corruption trick as CATEGORY_CREATED's empty order key:
    // last field, so truncate its content byte and zero the length prefix.
    let mut empty_order_key = bytes[..bytes.len() - 1].to_vec();
    *empty_order_key.last_mut().unwrap() = 0;
    assert!(decode_canonical_body::<RoomCategoryUpdatedAction>(&empty_order_key).is_err());
}

#[test]
fn category_archived_rejects_zero_id_and_round_trips() {
    let mut action = RoomCategoryArchivedAction {
        version: WireVersion::new(),
        category_id: RoomCategoryId::from_bytes([0; 32]),
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&action).is_err());

    action.category_id = RoomCategoryId::from_bytes([7; 32]);
    let bytes = encode_canonical_body(&action).unwrap();
    assert_eq!(bytes.len(), ROOM_CATEGORY_ARCHIVED_ACTION_BYTES);
    assert_eq!(
        decode_canonical_body::<RoomCategoryArchivedAction>(&bytes).unwrap(),
        action
    );

    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(decode_canonical_body::<RoomCategoryArchivedAction>(&trailing).is_err());
    let truncated = &bytes[..bytes.len() - 1];
    assert!(decode_canonical_body::<RoomCategoryArchivedAction>(truncated).is_err());
}

#[test]
fn channel_placement_set_rejects_zero_category_id_and_requires_channel_scope() {
    let room_id = RoomId::from_bytes([1; 32]);
    let channel_id = RoomChannelId::from_bytes([6; 32]);

    let mut zero_category = RoomChannelPlacementSetAction {
        version: WireVersion::new(),
        category_id: Some(RoomCategoryId::from_bytes([0; 32])),
        order_key: OrderKey::first(),
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&zero_category).is_err());
    // Absent is the "uncategorised" state, distinct from a zero id: always valid.
    zero_category.category_id = None;
    encode_canonical_body(&zero_category).unwrap();

    let action = RoomChannelPlacementSetAction {
        version: WireVersion::new(),
        category_id: Some(RoomCategoryId::from_bytes([7; 32])),
        order_key: OrderKey::first(),
        ext: Default::default(),
    };
    let bytes = encode_canonical_body(&action).unwrap();
    assert!(bytes.len() <= ROOM_CHANNEL_PLACEMENT_SET_ACTION_BYTES);
    assert_eq!(
        decode_canonical_body::<RoomChannelPlacementSetAction>(&bytes).unwrap(),
        action
    );

    // Same wire-corruption trick again: order_key is this action's last
    // field too, and it is never optional.
    let mut empty_order_key = bytes[..bytes.len() - 1].to_vec();
    *empty_order_key.last_mut().unwrap() = 0;
    assert!(decode_canonical_body::<RoomChannelPlacementSetAction>(&empty_order_key).is_err());
    // External findings round 4, #2: a key byte below the generator's
    // alphabet (here a control byte where `first()`'s digit was) is refused
    // at decode, so a peer cannot place a channel on a key no local move
    // could ever sort before or between.
    for bad in [0x00, 0x20, 0x7F] {
        let mut hostile = bytes.clone();
        *hostile.last_mut().unwrap() = bad;
        assert!(
            decode_canonical_body::<RoomChannelPlacementSetAction>(&hostile).is_err(),
            "{bad:#x}"
        );
    }

    let operation = channel_placement_operation(&action, room_id, channel_id);
    assert_eq!(
        decode_room_scoped_control_action(&operation).unwrap(),
        DecodedRoomScopedControlAction::ChannelPlacementSet(action)
    );

    // A space-governance-scoped attempt is out of partition: placement
    // lives only in the channel's own CHANNEL_AUTHORITY scope.
    let mut wrong_scope = operation.clone();
    wrong_scope.unsigned.id_body.scope = scope(RoomScopeKind::SPACE_GOVERNANCE, room_id, None);
    wrong_scope.unsigned.id_body.authority.channel_scope = None;
    wrong_scope.unsigned.operation_id =
        derive_room_scoped_operation_id(&wrong_scope.unsigned.id_body).unwrap();
    assert!(matches!(
        decode_room_scoped_control_action(&wrong_scope),
        Err(RoomScopedControlDecodeError::WrongScope)
    ));

    // No channel proof (the channel scope's first operation) cannot be
    // CHANNEL_PLACEMENT_SET either: a placement is never a channel's own
    // founding record, unlike CHANNEL_CREATED.
    let mut no_proof = operation;
    no_proof.unsigned.id_body.authority.channel_scope = None;
    no_proof.unsigned.operation_id =
        derive_room_scoped_operation_id(&no_proof.unsigned.id_body).unwrap();
    assert!(matches!(
        decode_room_scoped_control_action(&no_proof),
        Err(RoomScopedControlDecodeError::WrongScope)
    ));
}

fn invite_operation() -> SignedRoomScopedOperation {
    let action = RoomScopedControlAction::target_invite_created(&RoomTargetInviteAction {
        version: WireVersion::new(),
        target_account_id: AccountId::from_bytes([8; 32]),
        invite_nonce: [9; 32],
        expires_at_ms: default_room_target_invite_expiry(1000).unwrap(),
        ext: Default::default(),
    })
    .unwrap();
    let space_scope = scope(
        RoomScopeKind::SPACE_GOVERNANCE,
        RoomId::from_bytes([1; 32]),
        None,
    );
    signed(RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope: space_scope,
        author_account_id: AccountId::from_bytes([2; 32]),
        author_device_id: DeviceId::from_bytes([5; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([3; 32]),
        author_seq: 1,
        previous_operation_id: None,
        causal_parents: BoundedVec::new(vec![]).unwrap(),
        authority: RoomScopedOperationAuthority {
            space_scope,
            channel_scope: None,
            authorizing_grant: RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_GENESIS,
                operation_id: None,
            },
        },
        created_at_ms: 1000,
        operation_kind: RoomOperationKind::GOVERNANCE,
        operation_body: BoundedBytes::new(governance_body(&action)).unwrap(),
    })
}

fn join_request(invite_operation_id: RoomOperationId) -> SignedRoomTargetJoinRequest {
    SignedRoomTargetJoinRequest {
        version: WireVersion::new(),
        unsigned: RoomTargetJoinRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            invite_operation_id,
            requester_account_id: AccountId::from_bytes([8; 32]),
            requester_device_id: DeviceId::from_bytes([7; 32]),
            requester_device_generation: 1,
            requester_manifest_id: ManifestId::from_bytes([10; 32]),
            request_nonce: [11; 32],
            requested_at_ms: 1001,
        },
        device_signature: Ed25519Signature::from_bytes([0; 64]),
    }
}

fn acceptance_operation(
    request: SignedRoomTargetJoinRequest,
    invite_operation_id: RoomOperationId,
) -> SignedRoomScopedOperation {
    let accepted = RoomTargetInviteAcceptanceAction {
        version: WireVersion::new(),
        invite_operation_id,
        target_account_id: AccountId::from_bytes([8; 32]),
        request,
        ext: Default::default(),
    };
    let action = RoomScopedControlAction::target_invite_accepted(&accepted).unwrap();
    let space_scope = scope(
        RoomScopeKind::SPACE_GOVERNANCE,
        RoomId::from_bytes([1; 32]),
        None,
    );
    signed(RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope: space_scope,
        author_account_id: AccountId::from_bytes([12; 32]),
        author_device_id: DeviceId::from_bytes([5; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([3; 32]),
        author_seq: 2,
        previous_operation_id: Some(RoomOperationId::from_bytes([20; 32])),
        causal_parents: BoundedVec::new(vec![invite_operation_id]).unwrap(),
        authority: RoomScopedOperationAuthority {
            space_scope,
            channel_scope: None,
            authorizing_grant: RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_OPERATION,
                operation_id: Some(RoomOperationId::from_bytes([14; 32])),
            },
        },
        created_at_ms: 1002,
        operation_kind: RoomOperationKind::GOVERNANCE,
        operation_body: BoundedBytes::new(governance_body(&action)).unwrap(),
    })
}

#[test]
fn acceptance_carries_inline_join_request_and_checks_binding() {
    let invite = invite_operation();
    let request = join_request(invite.unsigned.operation_id);
    let acceptance = acceptance_operation(request.clone(), invite.unsigned.operation_id);
    validate_target_invite_acceptance_context(&invite, &acceptance).unwrap();

    let DecodedRoomScopedControlAction::TargetInviteAccepted(accepted) =
        decode_room_scoped_control_action(&acceptance).unwrap()
    else {
        panic!("acceptance");
    };
    assert_eq!(accepted.request, request);
}

#[test]
fn acceptance_rejects_mismatched_inline_request() {
    let invite = invite_operation();
    let valid_request = join_request(invite.unsigned.operation_id);
    let valid = acceptance_operation(valid_request.clone(), invite.unsigned.operation_id);
    validate_target_invite_acceptance_context(&invite, &valid).unwrap();

    // Wrong invite id inside the inline request.
    let wrong_invite = join_request(RoomOperationId::from_bytes([99; 32]));
    let bad = acceptance_operation(wrong_invite, invite.unsigned.operation_id);
    assert!(matches!(
        validate_target_invite_acceptance_context(&invite, &bad),
        Err(RoomTargetInviteContextError::BindingMismatch)
    ));

    // Wrong requester account inside the inline request.
    let mut mismatched_requester = valid_request.clone();
    mismatched_requester.unsigned.requester_account_id = AccountId::from_bytes([50; 32]);
    let bad = acceptance_operation(mismatched_requester, invite.unsigned.operation_id);
    assert!(matches!(
        validate_target_invite_acceptance_context(&invite, &bad),
        Err(RoomTargetInviteContextError::BindingMismatch)
    ));

    // Wrong room id inside the inline request.
    let mut foreign_room = valid_request;
    foreign_room.unsigned.room_id = RoomId::from_bytes([77; 32]);
    let bad = acceptance_operation(foreign_room, invite.unsigned.operation_id);
    assert!(matches!(
        validate_target_invite_acceptance_context(&invite, &bad),
        Err(RoomTargetInviteContextError::BindingMismatch)
    ));
}
