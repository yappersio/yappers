//! Tests for the scoped Space genesis-generation reducer (ADR 0055, plan
//! slice S3). Fixtures build real signed scoped operations with
//! `DeviceKeyBundle`, following the same patterns as
//! `scoped_log_staging.rs` and the hub-core scoped-control tests.

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_key_epoch::{ChannelKeyEpochIdBody, derive_channel_key_epoch_id},
    channel_object::{
        ChannelObjectCommitment, ChannelObjectIdentity, ChannelObjectKind, RoomScopedMessageIdBody,
        derive_channel_object_id,
    },
    channel_publication::{ChannelObjectPublication, ChannelPublicationKind},
    codec::encode_canonical_body,
    content::{
        CONTENT_AEAD_TAG_BYTES, CONTENT_CIPHER_SUITE, CONTENT_CONTAINER_PREFIX_BYTES,
        CONTENT_CONTAINER_VERSION, ContentDescriptorBinding, ContentKind,
    },
    ids::{AccountId, CiphertextBlobHash, ManifestId, RoomChannelId, RoomId, RoomOperationId},
    room::RoomName,
    room_channel::RoomChannelName,
    room_document::{RoomChannelIdBody, derive_room_channel_id},
    room_operation::RoomOperationKind,
    room_permissions::{RoomHistoryEntitlement, RoomPermissions},
    room_scope::{
        RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind, RoomScopedWriterLaneIdBody,
        derive_room_scope_id,
    },
    room_scoped_control::{
        ChannelKeyEpochAnnouncementAction, ChannelKeyEpochReasonKind,
        RoomChannelAccessGrantedAction, RoomChannelCreatedAction, RoomChannelCreatedKind,
        RoomScopedControlAction, RoomScopedGenesisIdBody, RoomSpaceCreatedAction,
        RoomSpaceCreatedKind, RoomTargetInviteAcceptanceAction, RoomTargetInviteAction,
        RoomTargetInviteCancellationAction, default_room_target_invite_expiry,
        derive_room_scoped_room_id,
    },
    room_scoped_operation::{
        RoomScopeProofReference, RoomScopedGrantKind, RoomScopedGrantReference,
        RoomScopedOperationAuthority, RoomScopedOperationIdBody, RoomScopedOperationUnsigned,
        SignedRoomScopedOperation, derive_room_scoped_operation_id,
    },
    room_scoped_writer::{
        RoomScopedSegmentIdBody, RoomScopedWriterActionKind, RoomScopedWriterOpenedAction,
    },
    room_target_join::{RoomTargetJoinRequestUnsigned, SignedRoomTargetJoinRequest},
    wire::{KeyWrapSuite, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};
use hub_room::{
    ScopedAuthorization, ScopedRejectReason, authorize_scoped_operation, reduce_scoped_space,
};

const OWNER: AccountId = AccountId::from_bytes([1; 32]);
const MEMBER: AccountId = AccountId::from_bytes([2; 32]);
const OUTSIDER: AccountId = AccountId::from_bytes([3; 32]);
const OWNER_MANIFEST: ManifestId = ManifestId::from_bytes([11; 32]);
const MEMBER_MANIFEST: ManifestId = ManifestId::from_bytes([21; 32]);
const OUTSIDER_MANIFEST: ManifestId = ManifestId::from_bytes([31; 32]);

struct Entropy(u8);

impl EntropySource for Entropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        bytes.fill(self.0);
        Ok(())
    }
}

fn device(seed: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(1, &mut Entropy(seed)).unwrap()
}

fn scope(
    kind: RoomScopeKind,
    room: RoomId,
    channel: Option<RoomChannelId>,
    subject: Option<AccountId>,
    grant: Option<RoomOperationId>,
) -> RoomScopeIdBody {
    RoomScopeIdBody {
        version: WireVersion::new(),
        kind,
        room_id: room,
        channel_id: channel,
        subject_account_id: subject,
        authority_grant_id: grant,
    }
}

fn space_scope(room: RoomId) -> RoomScopeIdBody {
    scope(RoomScopeKind::SPACE_GOVERNANCE, room, None, None, None)
}

fn channel_scope(room: RoomId, channel: RoomChannelId) -> RoomScopeIdBody {
    scope(
        RoomScopeKind::CHANNEL_AUTHORITY,
        room,
        Some(channel),
        None,
        None,
    )
}

fn writer_scope(
    room: RoomId,
    channel: RoomChannelId,
    account: AccountId,
    grant: RoomOperationId,
) -> RoomScopeIdBody {
    scope(
        RoomScopeKind::WRITER_LANE,
        room,
        Some(channel),
        Some(account),
        Some(grant),
    )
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

/// Shape-valid for any author: this reducer does not interpret
/// `authorizing_grant` as an authority chain (see the accompanying report),
/// so every space/channel-governance fixture below reuses the genesis grant
/// tag regardless of which account actually authors the operation.
fn space_authority(room: RoomId) -> RoomScopedOperationAuthority {
    RoomScopedOperationAuthority {
        space_proof: proof(space_scope(room)),
        channel_proof: None,
        authorizing_grant: RoomScopedGrantReference {
            kind: RoomScopedGrantKind::PUBLIC_GENESIS,
            operation_id: None,
        },
    }
}

fn channel_grant_authority(room: RoomId, channel: RoomChannelId) -> RoomScopedOperationAuthority {
    RoomScopedOperationAuthority {
        space_proof: proof(space_scope(room)),
        channel_proof: Some(proof(channel_scope(room, channel))),
        authorizing_grant: RoomScopedGrantReference {
            kind: RoomScopedGrantKind::PUBLIC_GENESIS,
            operation_id: None,
        },
    }
}

fn writer_authority(
    room: RoomId,
    channel: RoomChannelId,
    grant_operation_id: RoomOperationId,
) -> RoomScopedOperationAuthority {
    RoomScopedOperationAuthority {
        space_proof: proof(space_scope(room)),
        channel_proof: Some(proof(channel_scope(room, channel))),
        authorizing_grant: RoomScopedGrantReference {
            kind: RoomScopedGrantKind::CHANNEL_OPERATION,
            operation_id: Some(grant_operation_id),
        },
    }
}

fn build_operation(
    scope: RoomScopeIdBody,
    key: &DeviceKeyBundle,
    account: AccountId,
    manifest: ManifestId,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    causal_parents: Vec<RoomOperationId>,
    authority: RoomScopedOperationAuthority,
    created_at_ms: u64,
    kind: RoomOperationKind,
    payload: Vec<u8>,
) -> SignedRoomScopedOperation {
    let mut parents = causal_parents;
    parents.sort_unstable();
    parents.dedup();
    let body = RoomScopedOperationIdBody {
        version: WireVersion::new(),
        scope,
        author_account_id: account,
        author_device_id: key.device_id(),
        author_device_generation: key.generation(),
        author_manifest_id: manifest,
        author_seq,
        previous_operation_id: previous,
        causal_parents: BoundedVec::new(parents).unwrap(),
        authority,
        created_at_ms,
        operation_kind: kind,
        operation_body: BoundedBytes::new(payload).unwrap(),
    };
    key.sign_room_scoped_operation(RoomScopedOperationUnsigned {
        version: WireVersion::new(),
        operation_id: derive_room_scoped_operation_id(&body).unwrap(),
        id_body: body,
    })
    .unwrap()
}

fn genesis_operation(
    owner_key: &DeviceKeyBundle,
    nonce: [u8; 32],
) -> (SignedRoomScopedOperation, RoomId) {
    let default_permissions = RoomPermissions::from_bits(
        RoomPermissions::VIEW_CHANNEL.bits() | RoomPermissions::SEND_MESSAGE.bits(),
    )
    .unwrap();
    let action = RoomSpaceCreatedAction {
        version: WireVersion::new(),
        kind: RoomSpaceCreatedKind::GENESIS,
        genesis: RoomScopedGenesisIdBody {
            version: WireVersion::new(),
            creator_account_id: OWNER,
            creator_device_id: owner_key.device_id(),
            creator_device_generation: owner_key.generation(),
            nonce,
        },
        name: RoomName::new("Test Space".to_string()).unwrap(),
        default_member_permissions: default_permissions,
    };
    let room = derive_room_scoped_room_id(&action.genesis).unwrap();
    let control = RoomScopedControlAction::space_created(&action).unwrap();
    let operation = build_operation(
        space_scope(room),
        owner_key,
        OWNER,
        OWNER_MANIFEST,
        1,
        None,
        vec![],
        space_authority(room),
        1_000,
        RoomOperationKind::GOVERNANCE,
        encode_canonical_body(&control).unwrap(),
    );
    (operation, room)
}

fn channel_created_operation(
    author_key: &DeviceKeyBundle,
    author_account: AccountId,
    author_manifest: ManifestId,
    room: RoomId,
    nonce: [u8; 32],
    created_at_ms: u64,
) -> (SignedRoomScopedOperation, RoomChannelId) {
    let channel_body = RoomChannelIdBody {
        version: WireVersion::new(),
        room_id: room,
        nonce,
    };
    let channel_id = derive_room_channel_id(&channel_body).unwrap();
    let action = RoomChannelCreatedAction {
        version: WireVersion::new(),
        kind: RoomChannelCreatedKind::GENESIS,
        channel: channel_body,
        name: RoomChannelName::new("general".to_string()).unwrap(),
    };
    let control = RoomScopedControlAction::channel_created(&action).unwrap();
    let operation = build_operation(
        channel_scope(room, channel_id),
        author_key,
        author_account,
        author_manifest,
        1,
        None,
        vec![],
        space_authority(room),
        created_at_ms,
        RoomOperationKind::GOVERNANCE,
        encode_canonical_body(&control).unwrap(),
    );
    (operation, channel_id)
}

fn invite_created_operation(
    owner_key: &DeviceKeyBundle,
    room: RoomId,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    nonce: [u8; 32],
    issued_at_ms: u64,
) -> SignedRoomScopedOperation {
    let action = RoomTargetInviteAction {
        version: WireVersion::new(),
        target_account_id: MEMBER,
        invite_nonce: nonce,
        expires_at_ms: default_room_target_invite_expiry(issued_at_ms).unwrap(),
    };
    let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
    build_operation(
        space_scope(room),
        owner_key,
        OWNER,
        OWNER_MANIFEST,
        author_seq,
        previous,
        vec![],
        space_authority(room),
        issued_at_ms,
        RoomOperationKind::GOVERNANCE,
        encode_canonical_body(&control).unwrap(),
    )
}

fn cancellation_operation(
    owner_key: &DeviceKeyBundle,
    room: RoomId,
    invite_operation_id: RoomOperationId,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let action = RoomTargetInviteCancellationAction {
        version: WireVersion::new(),
        invite_operation_id,
    };
    let control = RoomScopedControlAction::target_invite_cancelled(&action).unwrap();
    // `previous` is expected to be the same device's invite operation (its
    // own chain predecessor in this scope), so the dependency is already
    // covered without repeating it as a causal parent.
    build_operation(
        space_scope(room),
        owner_key,
        OWNER,
        OWNER_MANIFEST,
        author_seq,
        previous,
        vec![],
        space_authority(room),
        created_at_ms,
        RoomOperationKind::GOVERNANCE,
        encode_canonical_body(&control).unwrap(),
    )
}

fn join_request(
    member_key: &DeviceKeyBundle,
    room: RoomId,
    invite_operation_id: RoomOperationId,
    nonce: [u8; 32],
    requested_at_ms: u64,
) -> SignedRoomTargetJoinRequest {
    member_key
        .sign_room_target_join_request(RoomTargetJoinRequestUnsigned {
            version: WireVersion::new(),
            room_id: room,
            invite_operation_id,
            requester_account_id: MEMBER,
            requester_device_id: member_key.device_id(),
            requester_device_generation: member_key.generation(),
            requester_manifest_id: MEMBER_MANIFEST,
            request_nonce: nonce,
            requested_at_ms,
        })
        .unwrap()
}

fn acceptance_operation(
    member_key: &DeviceKeyBundle,
    room: RoomId,
    invite_operation_id: RoomOperationId,
    request: SignedRoomTargetJoinRequest,
    accepted_at_ms: u64,
) -> SignedRoomScopedOperation {
    let action = RoomTargetInviteAcceptanceAction {
        version: WireVersion::new(),
        invite_operation_id,
        target_account_id: MEMBER,
        request,
    };
    let control = RoomScopedControlAction::target_invite_accepted(&action).unwrap();
    build_operation(
        space_scope(room),
        member_key,
        MEMBER,
        MEMBER_MANIFEST,
        1,
        None,
        vec![invite_operation_id],
        space_authority(room),
        accepted_at_ms,
        RoomOperationKind::GOVERNANCE,
        encode_canonical_body(&control).unwrap(),
    )
}

fn grant_operation(
    owner_key: &DeviceKeyBundle,
    room: RoomId,
    channel: RoomChannelId,
    subject: AccountId,
    subject_membership_operation_id: RoomOperationId,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let action = RoomChannelAccessGrantedAction {
        version: WireVersion::new(),
        subject_account_id: subject,
        subject_membership_operation_id,
        history: RoomHistoryEntitlement::ALL_RETAINED,
    };
    let control = RoomScopedControlAction::channel_access_granted(&action).unwrap();
    build_operation(
        channel_scope(room, channel),
        owner_key,
        OWNER,
        OWNER_MANIFEST,
        author_seq,
        previous,
        vec![],
        channel_grant_authority(room, channel),
        created_at_ms,
        RoomOperationKind::GOVERNANCE,
        encode_canonical_body(&control).unwrap(),
    )
}

fn channel_key_epoch_body(
    issuer_key: &DeviceKeyBundle,
    issuer_account: AccountId,
    room: RoomId,
    channel: RoomChannelId,
    epoch: u32,
    nonce: [u8; 32],
) -> ChannelKeyEpochIdBody {
    ChannelKeyEpochIdBody {
        version: WireVersion::new(),
        room_id: room,
        channel_id: channel,
        epoch,
        issuer_account_id: issuer_account,
        issuer_device_id: issuer_key.device_id(),
        issuer_device_generation: issuer_key.generation(),
        nonce,
    }
}

fn channel_key_epoch_operation(
    author_key: &DeviceKeyBundle,
    author_account: AccountId,
    author_manifest: ManifestId,
    room: RoomId,
    channel: RoomChannelId,
    epoch: ChannelKeyEpochIdBody,
    reason: ChannelKeyEpochReasonKind,
    previous_epoch: Option<ChannelKeyEpochIdBody>,
    author_seq: u64,
    previous_operation_id: Option<RoomOperationId>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let previous_epoch_id = previous_epoch.map(|body| derive_channel_key_epoch_id(&body).unwrap());
    let action = ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch,
        reason,
        previous_epoch_id,
    };
    let control = RoomScopedControlAction::channel_key_epoch(&action).unwrap();
    build_operation(
        channel_scope(room, channel),
        author_key,
        author_account,
        author_manifest,
        author_seq,
        previous_operation_id,
        vec![],
        channel_grant_authority(room, channel),
        created_at_ms,
        RoomOperationKind::GOVERNANCE,
        encode_canonical_body(&control).unwrap(),
    )
}

fn opened_operation(
    key: &DeviceKeyBundle,
    account: AccountId,
    manifest: ManifestId,
    room: RoomId,
    channel: RoomChannelId,
    grant_operation_id: RoomOperationId,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    branch_nonce: [u8; 32],
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let lane = RoomScopedWriterLaneIdBody {
        version: WireVersion::new(),
        scope: writer_scope(room, channel, account, grant_operation_id),
        device_id: key.device_id(),
        device_generation: key.generation(),
    };
    let segment = RoomScopedSegmentIdBody {
        version: WireVersion::new(),
        writer_lane: lane,
        segment_sequence: 1,
        predecessor_segment_ids: BoundedVec::new(vec![]).unwrap(),
        branch_nonce,
    };
    let action = RoomScopedWriterOpenedAction {
        version: WireVersion::new(),
        kind: RoomScopedWriterActionKind::OPENED,
        next_segment: segment,
    };
    build_operation(
        writer_scope(room, channel, account, grant_operation_id),
        key,
        account,
        manifest,
        author_seq,
        previous,
        vec![],
        writer_authority(room, channel, grant_operation_id),
        created_at_ms,
        RoomOperationKind::WRITER_LANE_CONTROL,
        encode_canonical_body(&action).unwrap(),
    )
}

fn message_operation(
    key: &DeviceKeyBundle,
    account: AccountId,
    manifest: ManifestId,
    room: RoomId,
    channel: RoomChannelId,
    grant_operation_id: RoomOperationId,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    nonce: [u8; 32],
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let identity = ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: writer_scope(room, channel, account, grant_operation_id),
        kind: ChannelObjectKind::MESSAGE_REVISION,
        author_account_id: account,
        author_device_id: key.device_id(),
        author_device_generation: key.generation(),
        object_nonce: nonce,
        message: Some(RoomScopedMessageIdBody {
            version: WireVersion::new(),
            room_id: room,
            channel_id: channel,
            author_account_id: account,
            nonce,
        }),
    };
    let identity_bytes = encode_canonical_body(&identity).unwrap().len() as u64;
    let commitment = ChannelObjectCommitment {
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
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([77; 32]),
            ciphertext_bytes: CONTENT_CONTAINER_PREFIX_BYTES as u64
                + CONTENT_AEAD_TAG_BYTES as u64
                + identity_bytes,
            expires_at_ms: None,
        },
    };
    let publication = ChannelObjectPublication {
        version: WireVersion::new(),
        kind: ChannelPublicationKind::MESSAGE_CREATED,
        commitment,
        original_create_operation_id: None,
    };
    build_operation(
        writer_scope(room, channel, account, grant_operation_id),
        key,
        account,
        manifest,
        author_seq,
        previous,
        vec![],
        writer_authority(room, channel, grant_operation_id),
        created_at_ms,
        RoomOperationKind::MESSAGE,
        encode_canonical_body(&publication).unwrap(),
    )
}

/// One full, self-consistent world: genesis, a channel, an invite accepted
/// by a second account, channel access grants for both accounts, one opened
/// writer lane per account and one message from each.
struct World {
    room: RoomId,
    channel: RoomChannelId,
    owner_key: DeviceKeyBundle,
    member_key: DeviceKeyBundle,
    genesis_op: SignedRoomScopedOperation,
    channel_op: SignedRoomScopedOperation,
    epoch_op: SignedRoomScopedOperation,
    epoch_body: ChannelKeyEpochIdBody,
    owner_grant_op: SignedRoomScopedOperation,
    invite_op: SignedRoomScopedOperation,
    accept_op: SignedRoomScopedOperation,
    member_grant_op: SignedRoomScopedOperation,
    owner_open: SignedRoomScopedOperation,
    member_open: SignedRoomScopedOperation,
    owner_message: SignedRoomScopedOperation,
    member_message: SignedRoomScopedOperation,
}

fn build_world() -> World {
    let owner_key = device(1);
    let member_key = device(2);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
    let epoch_body = channel_key_epoch_body(&owner_key, OWNER, room, channel, 1, [91; 32]);
    let epoch_op = channel_key_epoch_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        epoch_body,
        ChannelKeyEpochReasonKind::INITIAL,
        None,
        2,
        Some(channel_op.unsigned.operation_id),
        1_015,
    );
    let owner_grant_op = grant_operation(
        &owner_key,
        room,
        channel,
        OWNER,
        genesis_op.unsigned.operation_id,
        3,
        Some(epoch_op.unsigned.operation_id),
        1_020,
    );
    let invite_op = invite_created_operation(
        &owner_key,
        room,
        2,
        Some(genesis_op.unsigned.operation_id),
        [21; 32],
        1_030,
    );
    let request = join_request(
        &member_key,
        room,
        invite_op.unsigned.operation_id,
        [31; 32],
        1_035,
    );
    let accept_op = acceptance_operation(
        &member_key,
        room,
        invite_op.unsigned.operation_id,
        request,
        1_040,
    );
    let member_grant_op = grant_operation(
        &owner_key,
        room,
        channel,
        MEMBER,
        accept_op.unsigned.operation_id,
        4,
        Some(owner_grant_op.unsigned.operation_id),
        1_050,
    );
    let owner_open = opened_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        owner_grant_op.unsigned.operation_id,
        1,
        None,
        [51; 32],
        1_060,
    );
    let member_open = opened_operation(
        &member_key,
        MEMBER,
        MEMBER_MANIFEST,
        room,
        channel,
        member_grant_op.unsigned.operation_id,
        1,
        None,
        [52; 32],
        1_065,
    );
    let owner_message = message_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        owner_grant_op.unsigned.operation_id,
        2,
        Some(owner_open.unsigned.operation_id),
        [61; 32],
        1_070,
    );
    let member_message = message_operation(
        &member_key,
        MEMBER,
        MEMBER_MANIFEST,
        room,
        channel,
        member_grant_op.unsigned.operation_id,
        2,
        Some(member_open.unsigned.operation_id),
        [62; 32],
        1_075,
    );
    World {
        room,
        channel,
        owner_key,
        member_key,
        genesis_op,
        channel_op,
        epoch_op,
        epoch_body,
        owner_grant_op,
        invite_op,
        accept_op,
        member_grant_op,
        owner_open,
        member_open,
        owner_message,
        member_message,
    }
}

impl World {
    fn operations(&self) -> Vec<SignedRoomScopedOperation> {
        vec![
            self.genesis_op.clone(),
            self.channel_op.clone(),
            self.epoch_op.clone(),
            self.owner_grant_op.clone(),
            self.invite_op.clone(),
            self.accept_op.clone(),
            self.member_grant_op.clone(),
            self.owner_open.clone(),
            self.member_open.clone(),
            self.owner_message.clone(),
            self.member_message.clone(),
        ]
    }
}

#[test]
fn reduce_is_permutation_invariant() {
    let world = build_world();
    let natural = world.operations();
    let expected = reduce_scoped_space(world.room, &natural).unwrap();

    assert_eq!(expected.owner_account_id(), Some(OWNER));
    assert!(expected.is_member(MEMBER));
    assert_eq!(
        expected.channel_access_grant(world.channel, OWNER),
        Some(world.owner_grant_op.unsigned.operation_id)
    );
    assert_eq!(
        expected.channel_access_grant(world.channel, MEMBER),
        Some(world.member_grant_op.unsigned.operation_id)
    );
    let owner_lane = (world.owner_key.device_id(), world.owner_key.generation());
    assert!(
        expected
            .writer_lane_devices(
                world.channel,
                OWNER,
                world.owner_grant_op.unsigned.operation_id
            )
            .is_some_and(|devices| devices.contains(&owner_lane))
    );
    let member_lane = (world.member_key.device_id(), world.member_key.generation());
    assert!(
        expected
            .writer_lane_devices(
                world.channel,
                MEMBER,
                world.member_grant_op.unsigned.operation_id,
            )
            .is_some_and(|devices| devices.contains(&member_lane))
    );
    assert!(expected.is_admitted(world.owner_message.unsigned.operation_id));
    assert!(expected.is_admitted(world.member_message.unsigned.operation_id));
    let current_epoch = expected.channel_key_epoch(world.channel).unwrap();
    assert_eq!(current_epoch.epoch_id_body, world.epoch_body);
    assert_eq!(current_epoch.epoch, 1);
    assert_eq!(
        current_epoch.operation_id,
        world.epoch_op.unsigned.operation_id
    );

    let mut reversed = natural.clone();
    reversed.reverse();
    assert_eq!(
        reduce_scoped_space(world.room, &reversed).unwrap(),
        expected
    );

    let scrambled_a = vec![
        world.member_message.clone(),
        world.owner_open.clone(),
        world.accept_op.clone(),
        world.channel_op.clone(),
        world.member_grant_op.clone(),
        world.genesis_op.clone(),
        world.owner_message.clone(),
        world.invite_op.clone(),
        world.member_open.clone(),
        world.epoch_op.clone(),
        world.owner_grant_op.clone(),
    ];
    assert_eq!(
        reduce_scoped_space(world.room, &scrambled_a).unwrap(),
        expected
    );

    let scrambled_b = vec![
        world.owner_grant_op.clone(),
        world.member_open.clone(),
        world.invite_op.clone(),
        world.owner_message.clone(),
        world.epoch_op.clone(),
        world.genesis_op.clone(),
        world.member_grant_op.clone(),
        world.channel_op.clone(),
        world.accept_op.clone(),
        world.owner_open.clone(),
        world.member_message.clone(),
    ];
    assert_eq!(
        reduce_scoped_space(world.room, &scrambled_b).unwrap(),
        expected
    );
}

#[test]
fn genesis_sets_owner_and_default_permissions() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let state = reduce_scoped_space(room, &[genesis_op.clone()]).unwrap();

    assert_eq!(state.owner_account_id(), Some(OWNER));
    assert_eq!(
        state.genesis_operation_id(),
        Some(genesis_op.unsigned.operation_id)
    );
    assert!(state.is_member(OWNER));
    assert_eq!(
        state.membership(OWNER),
        Some(genesis_op.unsigned.operation_id)
    );
    let expected_default = RoomPermissions::from_bits(
        RoomPermissions::VIEW_CHANNEL.bits() | RoomPermissions::SEND_MESSAGE.bits(),
    )
    .unwrap();
    assert_eq!(state.default_member_permissions(), Some(expected_default));
    assert_eq!(
        state.permission_of(OWNER),
        Some(RoomPermissions::ALL_ASSIGNABLE)
    );
    assert_eq!(state.permission_of(MEMBER), None);
}

#[test]
fn non_member_message_rejected() {
    let owner_key = device(1);
    let outsider_key = device(3);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
    let owner_grant_op = grant_operation(
        &owner_key,
        room,
        channel,
        OWNER,
        genesis_op.unsigned.operation_id,
        2,
        Some(channel_op.unsigned.operation_id),
        1_020,
    );
    let state =
        reduce_scoped_space(room, &[genesis_op, channel_op, owner_grant_op.clone()]).unwrap();
    assert!(
        state
            .rejection_reason(owner_grant_op.unsigned.operation_id)
            .is_none()
    );

    // The outsider was never a member or granted access; they forge a
    // message that reuses the owner's real, admitted grant operation ID.
    let forged = message_operation(
        &outsider_key,
        OUTSIDER,
        OUTSIDER_MANIFEST,
        room,
        channel,
        owner_grant_op.unsigned.operation_id,
        1,
        None,
        [55; 32],
        1_030,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &forged),
        ScopedAuthorization::Reject(ScopedRejectReason::WriterGrantMismatch)
    );
}

#[test]
fn channel_create_requires_permission() {
    let owner_key = device(1);
    let member_key = device(2);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let invite_op = invite_created_operation(
        &owner_key,
        room,
        2,
        Some(genesis_op.unsigned.operation_id),
        [21; 32],
        1_030,
    );
    let request = join_request(
        &member_key,
        room,
        invite_op.unsigned.operation_id,
        [31; 32],
        1_035,
    );
    let accept_op = acceptance_operation(
        &member_key,
        room,
        invite_op.unsigned.operation_id,
        request,
        1_040,
    );
    let state = reduce_scoped_space(room, &[genesis_op, invite_op, accept_op]).unwrap();
    assert!(state.is_member(MEMBER));
    assert!(
        !state
            .permission_of(MEMBER)
            .unwrap()
            .contains(RoomPermissions::MANAGE_CHANNELS)
    );

    let (attempt, _) =
        channel_created_operation(&member_key, MEMBER, MEMBER_MANIFEST, room, [41; 32], 1_045);
    assert_eq!(
        authorize_scoped_operation(&state, &attempt),
        ScopedAuthorization::Reject(ScopedRejectReason::ChannelCreatePermissionDenied)
    );
}

#[test]
fn expired_invite_acceptance_rejected() {
    let owner_key = device(1);
    let member_key = device(2);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let issued_at_ms = 1_000;
    let invite_op = invite_created_operation(
        &owner_key,
        room,
        2,
        Some(genesis_op.unsigned.operation_id),
        [21; 32],
        issued_at_ms,
    );
    let expires_at_ms = default_room_target_invite_expiry(issued_at_ms).unwrap();
    let request = join_request(
        &member_key,
        room,
        invite_op.unsigned.operation_id,
        [31; 32],
        expires_at_ms,
    );
    // Signed acceptance time at or after expiry is rejected.
    let accept_op = acceptance_operation(
        &member_key,
        room,
        invite_op.unsigned.operation_id,
        request,
        expires_at_ms,
    );
    let state = reduce_scoped_space(room, &[genesis_op, invite_op]).unwrap();
    assert_eq!(
        authorize_scoped_operation(&state, &accept_op),
        ScopedAuthorization::Reject(ScopedRejectReason::InvalidTargetInviteContext)
    );
}

#[test]
fn cancelled_invite_cannot_be_accepted() {
    let owner_key = device(1);
    let member_key = device(2);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let invite_op = invite_created_operation(
        &owner_key,
        room,
        2,
        Some(genesis_op.unsigned.operation_id),
        [21; 32],
        1_000,
    );
    let cancel_op = cancellation_operation(
        &owner_key,
        room,
        invite_op.unsigned.operation_id,
        3,
        Some(invite_op.unsigned.operation_id),
        1_005,
    );
    let request = join_request(
        &member_key,
        room,
        invite_op.unsigned.operation_id,
        [31; 32],
        1_010,
    );
    let accept_op = acceptance_operation(
        &member_key,
        room,
        invite_op.unsigned.operation_id,
        request,
        1_010,
    );

    let state = reduce_scoped_space(room, &[genesis_op, invite_op.clone(), cancel_op]).unwrap();
    assert!(
        state
            .invite(invite_op.unsigned.operation_id)
            .unwrap()
            .cancelled
    );
    assert_eq!(
        authorize_scoped_operation(&state, &accept_op),
        ScopedAuthorization::Reject(ScopedRejectReason::TargetInviteAlreadyCancelled)
    );
}

#[test]
fn writer_grant_must_be_subject_access_grant() {
    let owner_key = device(1);
    let member_key = device(2);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
    let owner_grant_op = grant_operation(
        &owner_key,
        room,
        channel,
        OWNER,
        genesis_op.unsigned.operation_id,
        2,
        Some(channel_op.unsigned.operation_id),
        1_020,
    );
    let invite_op = invite_created_operation(
        &owner_key,
        room,
        2,
        Some(genesis_op.unsigned.operation_id),
        [21; 32],
        1_030,
    );
    let request = join_request(
        &member_key,
        room,
        invite_op.unsigned.operation_id,
        [31; 32],
        1_035,
    );
    let accept_op = acceptance_operation(
        &member_key,
        room,
        invite_op.unsigned.operation_id,
        request,
        1_040,
    );
    let member_grant_op = grant_operation(
        &owner_key,
        room,
        channel,
        MEMBER,
        accept_op.unsigned.operation_id,
        3,
        Some(owner_grant_op.unsigned.operation_id),
        1_050,
    );
    let state = reduce_scoped_space(
        room,
        &[
            genesis_op,
            channel_op,
            owner_grant_op.clone(),
            invite_op,
            accept_op,
            member_grant_op.clone(),
        ],
    )
    .unwrap();
    assert_eq!(
        state.channel_access_grant(channel, MEMBER),
        Some(member_grant_op.unsigned.operation_id)
    );

    // The member is a real, granted member, but claims the owner's grant
    // operation ID instead of their own.
    let bad_open = opened_operation(
        &member_key,
        MEMBER,
        MEMBER_MANIFEST,
        room,
        channel,
        owner_grant_op.unsigned.operation_id,
        1,
        None,
        [66; 32],
        1_060,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &bad_open),
        ScopedAuthorization::Reject(ScopedRejectReason::WriterGrantMismatch)
    );
}

#[test]
fn missing_grant_is_pending_with_exact_reference() {
    let owner_key = device(1);
    let member_key = device(2);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
    let state = reduce_scoped_space(room, &[genesis_op, channel_op]).unwrap();

    let unknown_grant_id = RoomOperationId::from_bytes([200; 32]);
    let open = opened_operation(
        &member_key,
        MEMBER,
        MEMBER_MANIFEST,
        room,
        channel,
        unknown_grant_id,
        1,
        None,
        [77; 32],
        1_020,
    );
    let expected_scope = channel_scope(room, channel);
    assert_eq!(
        authorize_scoped_operation(&state, &open),
        ScopedAuthorization::Pending {
            missing: vec![(expected_scope, unknown_grant_id)],
        }
    );
}

#[test]
fn unsupported_generation_is_rejected() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let state = reduce_scoped_space(room, &[genesis_op.clone()]).unwrap();

    let bogus = build_operation(
        space_scope(room),
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        2,
        Some(genesis_op.unsigned.operation_id),
        vec![],
        space_authority(room),
        1_100,
        RoomOperationKind::GENERATION_CHECKPOINT,
        vec![9; 16],
    );
    assert_eq!(
        authorize_scoped_operation(&state, &bogus),
        ScopedAuthorization::Reject(ScopedRejectReason::Unsupported)
    );
}

#[test]
fn governance_op_with_missing_previous_is_pending() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    // The genesis this invite's own device chain depends on was never
    // admitted into this state (an empty reduction, standing in for "not
    // yet arrived"). The missing previous_operation_id must be Pending,
    // never Admit or Reject: without genesis there is no owner to check
    // INVITE permission against, but that must not surface as a permission
    // denial for evidence that simply has not shown up yet.
    let state = reduce_scoped_space(room, &[]).unwrap();
    let invite_op = invite_created_operation(
        &owner_key,
        room,
        2,
        Some(genesis_op.unsigned.operation_id),
        [21; 32],
        1_030,
    );
    let expected_scope = space_scope(room);
    assert_eq!(
        authorize_scoped_operation(&state, &invite_op),
        ScopedAuthorization::Pending {
            missing: vec![(expected_scope, genesis_op.unsigned.operation_id)],
        }
    );
}

#[test]
fn channel_key_epoch_requires_manage_channels() {
    let owner_key = device(1);
    let member_key = device(2);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
    let invite_op = invite_created_operation(
        &owner_key,
        room,
        2,
        Some(genesis_op.unsigned.operation_id),
        [21; 32],
        1_030,
    );
    let request = join_request(
        &member_key,
        room,
        invite_op.unsigned.operation_id,
        [31; 32],
        1_035,
    );
    let accept_op = acceptance_operation(
        &member_key,
        room,
        invite_op.unsigned.operation_id,
        request,
        1_040,
    );
    let state = reduce_scoped_space(room, &[genesis_op, channel_op, invite_op, accept_op]).unwrap();
    assert!(state.is_member(MEMBER));

    // The member is a real current member but holds only the default
    // (view + send) permissions, not manage_channels.
    let epoch_body = channel_key_epoch_body(&member_key, MEMBER, room, channel, 1, [95; 32]);
    let attempt = channel_key_epoch_operation(
        &member_key,
        MEMBER,
        MEMBER_MANIFEST,
        room,
        channel,
        epoch_body,
        ChannelKeyEpochReasonKind::INITIAL,
        None,
        1,
        None,
        1_050,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &attempt),
        ScopedAuthorization::Reject(ScopedRejectReason::ChannelKeyEpochPermissionDenied)
    );
}

#[test]
fn first_epoch_must_be_initial_and_second_must_name_previous() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
    let first_body = channel_key_epoch_body(&owner_key, OWNER, room, channel, 1, [91; 32]);
    let first_op = channel_key_epoch_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        first_body,
        ChannelKeyEpochReasonKind::INITIAL,
        None,
        2,
        Some(channel_op.unsigned.operation_id),
        1_015,
    );
    let state = reduce_scoped_space(room, &[genesis_op, channel_op, first_op.clone()]).unwrap();
    let current = state.channel_key_epoch(channel).unwrap();
    assert_eq!(current.epoch_id_body, first_body);
    assert_eq!(current.epoch, 1);

    // A second announcement that also claims INITIAL (naming no previous)
    // is rejected: the channel already has a current epoch, so the first
    // epoch cannot be re-initialized.
    let bad_second_body = channel_key_epoch_body(&owner_key, OWNER, room, channel, 2, [92; 32]);
    let bad_second = channel_key_epoch_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        bad_second_body,
        ChannelKeyEpochReasonKind::INITIAL,
        None,
        3,
        Some(first_op.unsigned.operation_id),
        1_020,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &bad_second),
        ScopedAuthorization::Reject(ScopedRejectReason::ChannelKeyEpochAlreadyInitialized)
    );

    // A properly chained second announcement -- naming the first epoch as
    // its previous, with a strictly greater epoch number -- is admitted.
    let good_second_body = channel_key_epoch_body(&owner_key, OWNER, room, channel, 2, [93; 32]);
    let good_second = channel_key_epoch_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        good_second_body,
        ChannelKeyEpochReasonKind::ROTATED,
        Some(first_body),
        3,
        Some(first_op.unsigned.operation_id),
        1_020,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &good_second),
        ScopedAuthorization::Admit
    );
}

#[test]
fn epoch_announcement_with_unknown_previous_is_pending() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
    let state = reduce_scoped_space(room, &[genesis_op, channel_op.clone()]).unwrap();
    assert!(state.channel_key_epoch(channel).is_none());

    // Names a previous epoch that was never admitted anywhere in this
    // reduction: the channel has no current epoch at all yet, so this
    // reduction simply has not admitted it -- not a claim that contradicts
    // known evidence -- and must be Pending, never Reject.
    let unseen_previous = channel_key_epoch_body(&owner_key, OWNER, room, channel, 1, [96; 32]);
    let announcement_body = channel_key_epoch_body(&owner_key, OWNER, room, channel, 2, [97; 32]);
    let announcement = channel_key_epoch_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        announcement_body,
        ChannelKeyEpochReasonKind::ROTATED,
        Some(unseen_previous),
        2,
        Some(channel_op.unsigned.operation_id),
        1_020,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &announcement),
        ScopedAuthorization::Pending {
            missing: Vec::new(),
        }
    );
}

#[test]
fn concurrent_same_number_epochs_resolve_deterministically() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
    let first_body = channel_key_epoch_body(&owner_key, OWNER, room, channel, 1, [91; 32]);
    let first_op = channel_key_epoch_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        first_body,
        ChannelKeyEpochReasonKind::INITIAL,
        None,
        2,
        Some(channel_op.unsigned.operation_id),
        1_015,
    );

    // Two independent rotations, both claiming epoch 2 and both naming the
    // same real first epoch as their previous: a genuine concurrent fork.
    let candidate_a_body = channel_key_epoch_body(&owner_key, OWNER, room, channel, 2, [92; 32]);
    let candidate_a = channel_key_epoch_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        candidate_a_body,
        ChannelKeyEpochReasonKind::ROTATED,
        Some(first_body),
        3,
        Some(first_op.unsigned.operation_id),
        1_020,
    );
    let candidate_b_body = channel_key_epoch_body(&owner_key, OWNER, room, channel, 2, [93; 32]);
    let candidate_b = channel_key_epoch_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        candidate_b_body,
        ChannelKeyEpochReasonKind::ROTATED,
        Some(first_body),
        3,
        Some(first_op.unsigned.operation_id),
        1_020,
    );
    let (winner, winner_body, loser) =
        if candidate_a.unsigned.operation_id < candidate_b.unsigned.operation_id {
            (&candidate_a, candidate_a_body, &candidate_b)
        } else {
            (&candidate_b, candidate_b_body, &candidate_a)
        };

    let base = [genesis_op.clone(), channel_op.clone(), first_op.clone()];
    let mut ops_forward = base.to_vec();
    ops_forward.push(candidate_a.clone());
    ops_forward.push(candidate_b.clone());
    let state_forward = reduce_scoped_space(room, &ops_forward).unwrap();

    let mut ops_reversed = base.to_vec();
    ops_reversed.push(candidate_b.clone());
    ops_reversed.push(candidate_a.clone());
    let state_reversed = reduce_scoped_space(room, &ops_reversed).unwrap();

    assert_eq!(state_forward, state_reversed);
    let current = state_forward.channel_key_epoch(channel).unwrap();
    assert_eq!(current.epoch_id_body, winner_body);
    assert_eq!(current.operation_id, winner.unsigned.operation_id);
    assert_eq!(
        state_forward.rejection_reason(loser.unsigned.operation_id),
        Some(&ScopedRejectReason::ChannelKeyEpochMismatch)
    );
}
