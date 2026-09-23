//! Tests for the scoped Space genesis-generation reducer (ADR 0055, plan
//! slice S3). Fixtures build real signed scoped operations with
//! `DeviceKeyBundle`, following the same patterns as
//! `scoped_log_staging.rs` and the hub-core scoped-control tests.

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_epoch_key_grant::{
        ChannelEpochKeyGrant, ChannelEpochKeyGrantAad, ChannelEpochKeyGrantUnsigned,
    },
    channel_key_epoch::{ChannelKeyEpochIdBody, derive_channel_key_epoch_id},
    channel_object::{
        ChannelObjectCommitment, ChannelObjectIdentity, ChannelObjectKind, RoomScopedMessageIdBody,
        derive_channel_object_id,
    },
    channel_publication::{ChannelObjectPublication, ChannelPublicationKind},
    channel_tombstone::ChannelMessageTombstone,
    codec::encode_canonical_body,
    content::{
        CONTENT_AEAD_TAG_BYTES, CONTENT_CIPHER_SUITE, CONTENT_CONTAINER_PREFIX_BYTES,
        CONTENT_CONTAINER_VERSION, ContentDescriptorBinding, ContentKind, content_chunk_count,
    },
    fractional_index::OrderKey,
    ids::{
        AccountId, ChannelKeyEpochId, CiphertextBlobHash, EncryptionKeyId, ManifestId,
        RoomCategoryId, RoomChannelId, RoomId, RoomOperationId,
    },
    room::RoomName,
    room_category::{RoomCategoryIdBody, derive_room_category_id},
    room_channel::RoomChannelName,
    room_document::{RoomChannelIdBody, derive_room_channel_id},
    room_metadata::{
        RoomAvatarContentRef, RoomAvatarMediaType, derive_room_branding_blob_hash,
        derive_room_branding_id,
    },
    room_operation::RoomOperationKind,
    room_permissions::{RoomHistoryEntitlement, RoomPermissions},
    room_scope::{
        RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind, RoomScopedWriterLaneIdBody,
        derive_room_scope_id,
    },
    room_scoped_control::{
        ChannelKeyEpochAnnouncementAction, ChannelKeyEpochReasonKind, ChannelKeyEpochSealedAction,
        RoomCategoryArchivedAction, RoomCategoryCreatedAction, RoomCategoryCreatedKind,
        RoomCategoryUpdatedAction, RoomChannelAccessGrantedAction, RoomChannelCreatedAction,
        RoomChannelCreatedKind, RoomChannelPlacementSetAction, RoomScopedControlAction,
        RoomScopedGenesisIdBody, RoomScopedJoinPolicy, RoomScopedSpaceAvatar,
        RoomScopedSpaceAvatarKey, RoomSpaceAvatarSetAction, RoomSpaceCreatedAction,
        RoomSpaceCreatedKind, RoomSpaceJoinPolicySetAction, RoomTargetInviteAcceptanceAction,
        RoomTargetInviteAction, RoomTargetInviteCancellationAction,
        default_room_target_invite_expiry, derive_room_scoped_room_id,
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
    wire::{ContentKeyCiphertext, Ed25519Signature, HpkeEncapsulation, KeyWrapSuite, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};
use hub_room::{
    ScopedAttachmentOrigin, ScopedAuthorization, ScopedRejectReason, ScopedSpaceError,
    ScopedSpaceReduction, authorize_scoped_operation, extend_scoped_space, reduce_scoped_space,
    reduce_scoped_space_extensible,
};

const OWNER: AccountId = AccountId::from_bytes([1; 32]);
const MEMBER: AccountId = AccountId::from_bytes([2; 32]);
const OUTSIDER: AccountId = AccountId::from_bytes([3; 32]);
/// ADR 0055 plan slice S28b's property test Space has a third member.
const THIRD: AccountId = AccountId::from_bytes([4; 32]);
const OWNER_MANIFEST: ManifestId = ManifestId::from_bytes([11; 32]);
const MEMBER_MANIFEST: ManifestId = ManifestId::from_bytes([21; 32]);
const OUTSIDER_MANIFEST: ManifestId = ManifestId::from_bytes([31; 32]);
const THIRD_MANIFEST: ManifestId = ManifestId::from_bytes([41; 32]);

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
    genesis_operation_with_member_permissions(owner_key, nonce, default_permissions)
}

/// Like [`genesis_operation`], but with a caller-chosen
/// `default_member_permissions` mask instead of the fixed view+send default.
/// ADR 0055 plan slice S21's "a member holding `delete_others_messages` still
/// cannot edit someone else's message" test needs a member permission mask
/// this slice's other fixtures never otherwise produce.
fn genesis_operation_with_member_permissions(
    owner_key: &DeviceKeyBundle,
    nonce: [u8; 32],
    default_member_permissions: RoomPermissions,
) -> (SignedRoomScopedOperation, RoomId) {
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
        default_member_permissions,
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
    invite_created_operation_for(
        owner_key,
        room,
        MEMBER,
        author_seq,
        previous,
        nonce,
        issued_at_ms,
    )
}

/// [`invite_created_operation`] for any target account, not only MEMBER:
/// ADR 0055 plan slice S28b's property test invites THIRD as well.
fn invite_created_operation_for(
    owner_key: &DeviceKeyBundle,
    room: RoomId,
    target: AccountId,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    nonce: [u8; 32],
    issued_at_ms: u64,
) -> SignedRoomScopedOperation {
    let action = RoomTargetInviteAction {
        version: WireVersion::new(),
        target_account_id: target,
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
    join_request_for(
        member_key,
        room,
        invite_operation_id,
        MEMBER,
        MEMBER_MANIFEST,
        nonce,
        requested_at_ms,
    )
}

/// [`join_request`] from any requesting account, not only MEMBER (ADR 0055
/// plan slice S28b's property test: THIRD joins too).
fn join_request_for(
    requester_key: &DeviceKeyBundle,
    room: RoomId,
    invite_operation_id: RoomOperationId,
    requester: AccountId,
    requester_manifest: ManifestId,
    nonce: [u8; 32],
    requested_at_ms: u64,
) -> SignedRoomTargetJoinRequest {
    requester_key
        .sign_room_target_join_request(RoomTargetJoinRequestUnsigned {
            version: WireVersion::new(),
            room_id: room,
            invite_operation_id,
            requester_account_id: requester,
            requester_device_id: requester_key.device_id(),
            requester_device_generation: requester_key.generation(),
            requester_manifest_id: requester_manifest,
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
    acceptance_operation_for(
        member_key,
        room,
        invite_operation_id,
        MEMBER,
        MEMBER_MANIFEST,
        request,
        accepted_at_ms,
    )
}

/// [`acceptance_operation`] by any invited account, not only MEMBER (ADR
/// 0055 plan slice S28b's property test: THIRD accepts too).
fn acceptance_operation_for(
    target_key: &DeviceKeyBundle,
    room: RoomId,
    invite_operation_id: RoomOperationId,
    target: AccountId,
    target_manifest: ManifestId,
    request: SignedRoomTargetJoinRequest,
    accepted_at_ms: u64,
) -> SignedRoomScopedOperation {
    let action = RoomTargetInviteAcceptanceAction {
        version: WireVersion::new(),
        invite_operation_id,
        target_account_id: target,
        request,
    };
    let control = RoomScopedControlAction::target_invite_accepted(&action).unwrap();
    build_operation(
        space_scope(room),
        target_key,
        target,
        target_manifest,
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

#[allow(clippy::too_many_arguments)]
fn category_created_operation(
    author_key: &DeviceKeyBundle,
    author_account: AccountId,
    author_manifest: ManifestId,
    room: RoomId,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    nonce: [u8; 32],
    name: &str,
    order_key: OrderKey,
    created_at_ms: u64,
) -> (SignedRoomScopedOperation, RoomCategoryId) {
    let category_body = RoomCategoryIdBody {
        version: WireVersion::new(),
        room_id: room,
        nonce,
    };
    let category_id = derive_room_category_id(&category_body).unwrap();
    let action = RoomCategoryCreatedAction {
        version: WireVersion::new(),
        kind: RoomCategoryCreatedKind::GENESIS,
        category: category_body,
        name: RoomChannelName::new(name.to_string()).unwrap(),
        order_key,
    };
    let control = RoomScopedControlAction::category_created(&action).unwrap();
    let operation = build_operation(
        space_scope(room),
        author_key,
        author_account,
        author_manifest,
        author_seq,
        previous,
        vec![],
        space_authority(room),
        created_at_ms,
        RoomOperationKind::GOVERNANCE,
        encode_canonical_body(&control).unwrap(),
    );
    (operation, category_id)
}

#[allow(clippy::too_many_arguments)]
fn category_updated_operation(
    author_key: &DeviceKeyBundle,
    author_account: AccountId,
    author_manifest: ManifestId,
    room: RoomId,
    category_id: RoomCategoryId,
    name: Option<&str>,
    order_key: Option<OrderKey>,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let action = RoomCategoryUpdatedAction {
        version: WireVersion::new(),
        category_id,
        name: name.map(|name| RoomChannelName::new(name.to_string()).unwrap()),
        order_key,
    };
    let control = RoomScopedControlAction::category_updated(&action).unwrap();
    build_operation(
        space_scope(room),
        author_key,
        author_account,
        author_manifest,
        author_seq,
        previous,
        vec![],
        space_authority(room),
        created_at_ms,
        RoomOperationKind::GOVERNANCE,
        encode_canonical_body(&control).unwrap(),
    )
}

fn category_archived_operation(
    author_key: &DeviceKeyBundle,
    author_account: AccountId,
    author_manifest: ManifestId,
    room: RoomId,
    category_id: RoomCategoryId,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let action = RoomCategoryArchivedAction {
        version: WireVersion::new(),
        category_id,
    };
    let control = RoomScopedControlAction::category_archived(&action).unwrap();
    build_operation(
        space_scope(room),
        author_key,
        author_account,
        author_manifest,
        author_seq,
        previous,
        vec![],
        space_authority(room),
        created_at_ms,
        RoomOperationKind::GOVERNANCE,
        encode_canonical_body(&control).unwrap(),
    )
}

#[allow(clippy::too_many_arguments)]
fn channel_placement_set_operation(
    author_key: &DeviceKeyBundle,
    author_account: AccountId,
    author_manifest: ManifestId,
    room: RoomId,
    channel: RoomChannelId,
    category_id: Option<RoomCategoryId>,
    order_key: OrderKey,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let action = RoomChannelPlacementSetAction {
        version: WireVersion::new(),
        category_id,
        order_key,
    };
    let control = RoomScopedControlAction::channel_placement_set(&action).unwrap();
    build_operation(
        channel_scope(room, channel),
        author_key,
        author_account,
        author_manifest,
        author_seq,
        previous,
        vec![],
        channel_grant_authority(room, channel),
        created_at_ms,
        RoomOperationKind::GOVERNANCE,
        encode_canonical_body(&control).unwrap(),
    )
}

/// A structurally valid `RoomScopedSpaceAvatar` fixture (ADR 0055 plan slice
/// S24a): `ciphertext_bytes` is derived from `encoded_bytes` with the exact
/// same formula `RoomScopedSpaceAvatar::validate_shape` checks it against
/// (one content-container chunk for any size this small), rather than a
/// hand-picked number that could silently drift from that formula. This
/// reducer only ever inspects the carrier's shape, never the actual
/// ciphertext bytes -- see `hub-crypto`'s own `space_avatar` tests for the
/// real encrypt/open round trip.
fn space_avatar_fixture(fill: u8, encoded_bytes: u32) -> RoomScopedSpaceAvatar {
    let encoded = vec![fill; encoded_bytes as usize];
    let chunk_count = content_chunk_count(u64::from(encoded_bytes)).unwrap();
    let ciphertext_bytes = chunk_count
        .checked_mul(CONTENT_AEAD_TAG_BYTES as u64)
        .and_then(|tags| tags.checked_add(u64::from(encoded_bytes)))
        .and_then(|value| value.checked_add(CONTENT_CONTAINER_PREFIX_BYTES as u64))
        .unwrap();
    RoomScopedSpaceAvatar {
        version: WireVersion::new(),
        image: RoomAvatarContentRef {
            version: WireVersion::new(),
            branding_id: derive_room_branding_id(&encoded),
            blob_hash: derive_room_branding_blob_hash(&encoded),
            encoded_bytes,
            media_type: RoomAvatarMediaType::PNG,
            pixel_width: 4,
            pixel_height: 4,
        },
        content_key: RoomScopedSpaceAvatarKey::from_bytes([fill; 32]),
        ciphertext_blob_hash: CiphertextBlobHash::from_bytes([fill.wrapping_add(1); 32]),
        ciphertext_bytes,
    }
}

#[allow(clippy::too_many_arguments)]
fn space_avatar_set_operation(
    author_key: &DeviceKeyBundle,
    author_account: AccountId,
    author_manifest: ManifestId,
    room: RoomId,
    avatar: Option<RoomScopedSpaceAvatar>,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let action = RoomSpaceAvatarSetAction {
        version: WireVersion::new(),
        avatar,
    };
    let control = RoomScopedControlAction::space_avatar_set(&action).unwrap();
    build_operation(
        space_scope(room),
        author_key,
        author_account,
        author_manifest,
        author_seq,
        previous,
        vec![],
        space_authority(room),
        created_at_ms,
        RoomOperationKind::GOVERNANCE,
        encode_canonical_body(&control).unwrap(),
    )
}

#[allow(clippy::too_many_arguments)]
fn space_join_policy_set_operation(
    author_key: &DeviceKeyBundle,
    author_account: AccountId,
    author_manifest: ManifestId,
    room: RoomId,
    policy: RoomScopedJoinPolicy,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let action = RoomSpaceJoinPolicySetAction {
        version: WireVersion::new(),
        policy,
    };
    let control = RoomScopedControlAction::space_join_policy_set(&action).unwrap();
    build_operation(
        space_scope(room),
        author_key,
        author_account,
        author_manifest,
        author_seq,
        previous,
        vec![],
        space_authority(room),
        created_at_ms,
        RoomOperationKind::GOVERNANCE,
        encode_canonical_body(&control).unwrap(),
    )
}

/// A [`ChannelEpochKeyGrant`] sealing one epoch's key to one device (ADR
/// 0055 plan slice S27b1, owner decision 26). Signature and HPKE/wrapped-key
/// bytes are fixed dummy nonzero values: this reducer never verifies a
/// grant's own device signature or opens its sealed key, only its shape and
/// AAD selectors -- see
/// `hub_room::scoped_space::authorize_channel_key_epoch_sealed`.
#[allow(clippy::too_many_arguments)]
fn sealed_grant(
    epoch_id: ChannelKeyEpochId,
    grantor_key: &DeviceKeyBundle,
    grantor_account: AccountId,
    grantor_manifest: ManifestId,
    target_account: AccountId,
    target_key: &DeviceKeyBundle,
    target_manifest: ManifestId,
    recipient_access_grant_operation_id: RoomOperationId,
    grant_sequence: u64,
) -> ChannelEpochKeyGrant {
    ChannelEpochKeyGrant {
        version: WireVersion::new(),
        unsigned: ChannelEpochKeyGrantUnsigned {
            version: WireVersion::new(),
            aad: ChannelEpochKeyGrantAad {
                version: WireVersion::new(),
                epoch_id,
                grantor_account_id: grantor_account,
                grantor_device_id: grantor_key.device_id(),
                grantor_device_generation: grantor_key.generation(),
                grantor_manifest_id: grantor_manifest,
                target_account_id: target_account,
                target_device_id: target_key.device_id(),
                target_device_generation: target_key.generation(),
                target_manifest_id: target_manifest,
                target_encryption_key_id: EncryptionKeyId::from_bytes([200; 32]),
                recipient_access_grant_operation_id,
                grant_sequence,
            },
            hpke_enc: HpkeEncapsulation::from_bytes([201; 32]),
            wrapped_content_key: ContentKeyCiphertext::from_bytes([202; 48]),
        },
        device_signature: Ed25519Signature::from_bytes([203; 64]),
    }
}

#[allow(clippy::too_many_arguments)]
fn channel_key_epoch_sealed_operation(
    author_key: &DeviceKeyBundle,
    author_account: AccountId,
    author_manifest: ManifestId,
    room: RoomId,
    channel: RoomChannelId,
    epoch_id: ChannelKeyEpochId,
    grants: Vec<ChannelEpochKeyGrant>,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let action = ChannelKeyEpochSealedAction {
        version: WireVersion::new(),
        epoch_id,
        grants: BoundedVec::new(grants).unwrap(),
    };
    let control = RoomScopedControlAction::channel_key_epoch_sealed(&action).unwrap();
    build_operation(
        channel_scope(room, channel),
        author_key,
        author_account,
        author_manifest,
        author_seq,
        previous,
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

/// Builds an `ATTACHMENT` publication (ADR 0055 plan slice S23, owner
/// decision 21): the author's own immutable channel-object publication in
/// their own writer lane, exactly like [`message_operation`]'s
/// `MESSAGE_CREATED` except `kind: ChannelObjectKind::ATTACHMENT` and
/// `message: None` -- an attachment carries no logical message identity of
/// its own (see `ChannelObjectIdentity::validate_shape`'s `ATTACHMENT`
/// branch, which requires exactly that).
fn attachment_operation(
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
        kind: ChannelObjectKind::ATTACHMENT,
        author_account_id: account,
        author_device_id: key.device_id(),
        author_device_generation: key.generation(),
        object_nonce: nonce,
        message: None,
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
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([97; 32]),
            ciphertext_bytes: CONTENT_CONTAINER_PREFIX_BYTES as u64
                + CONTENT_AEAD_TAG_BYTES as u64
                + identity_bytes,
            expires_at_ms: None,
        },
    };
    let publication = ChannelObjectPublication {
        version: WireVersion::new(),
        kind: ChannelPublicationKind::ATTACHMENT,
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

/// Builds a `MESSAGE_EDITED` publication naming `original_create_operation_id`
/// as the exact create it revises. `message` must be the *original* create's
/// own message identity (room, channel, author, nonce) -- reusing exactly
/// that value is what `validate_channel_message_edit_context` calls "the
/// same message identity" -- while `object_nonce` must differ from every
/// other revision's, so the derived content id differs the way the "genuinely
/// different content id" check requires. `key`/`account`/`manifest` are the
/// editor's; for a same-account, different-device edit (sibling devices may
/// author revisions in the same message identity) pass a key other than the
/// one that authored the create.
#[allow(clippy::too_many_arguments)]
fn message_edit_operation(
    key: &DeviceKeyBundle,
    account: AccountId,
    manifest: ManifestId,
    room: RoomId,
    channel: RoomChannelId,
    grant_operation_id: RoomOperationId,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    message: RoomScopedMessageIdBody,
    original_create_operation_id: RoomOperationId,
    object_nonce: [u8; 32],
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let identity = ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: writer_scope(room, channel, account, grant_operation_id),
        kind: ChannelObjectKind::MESSAGE_REVISION,
        author_account_id: account,
        author_device_id: key.device_id(),
        author_device_generation: key.generation(),
        object_nonce,
        message: Some(message),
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
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([87; 32]),
            ciphertext_bytes: CONTENT_CONTAINER_PREFIX_BYTES as u64
                + CONTENT_AEAD_TAG_BYTES as u64
                + identity_bytes,
            expires_at_ms: None,
        },
    };
    let publication = ChannelObjectPublication {
        version: WireVersion::new(),
        kind: ChannelPublicationKind::MESSAGE_EDITED,
        commitment,
        original_create_operation_id: Some(original_create_operation_id),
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

/// Builds a `MODERATION` operation carrying a channel message tombstone, in
/// the *actor's* own writer lane (`account`/`grant_operation_id` are the
/// actor's, not necessarily the message author's -- `decode_scoped_channel_tombstone`'s
/// own doc comment: "the actor can differ from the message author").
/// `message`/`original_create_operation_id` must be the target create's own
/// message identity and operation id.
#[allow(clippy::too_many_arguments)]
fn tombstone_operation(
    key: &DeviceKeyBundle,
    account: AccountId,
    manifest: ManifestId,
    room: RoomId,
    channel: RoomChannelId,
    grant_operation_id: RoomOperationId,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    message: RoomScopedMessageIdBody,
    original_create_operation_id: RoomOperationId,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let tombstone = ChannelMessageTombstone {
        version: WireVersion::new(),
        message,
        original_create_operation_id,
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
        RoomOperationKind::MODERATION,
        encode_canonical_body(&tombstone).unwrap(),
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
    category_op: SignedRoomScopedOperation,
    category_id: RoomCategoryId,
    placement_op: SignedRoomScopedOperation,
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
    // Owner's own SPACE_GOVERNANCE chain continues past invite_op (its
    // last operation there); owner's own CHANNEL_AUTHORITY chain continues
    // past member_grant_op (its last operation there). ADR 0055 plan slice
    // S20: a category and the existing channel's placement into it.
    let (category_op, category_id) = category_created_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        3,
        Some(invite_op.unsigned.operation_id),
        [81; 32],
        "General",
        OrderKey::first(),
        1_080,
    );
    let placement_op = channel_placement_set_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        Some(category_id),
        OrderKey::first(),
        5,
        Some(member_grant_op.unsigned.operation_id),
        1_085,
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
        category_op,
        category_id,
        placement_op,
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
            self.category_op.clone(),
            self.placement_op.clone(),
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
    let category = expected.category(world.category_id).unwrap();
    assert_eq!(category.name.as_str(), "General");
    assert!(!category.archived);
    let placement = expected.channel_placement(world.channel).unwrap();
    assert_eq!(placement.category_id, Some(world.category_id));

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
        world.placement_op.clone(),
        world.category_op.clone(),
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
        world.category_op.clone(),
        world.channel_op.clone(),
        world.accept_op.clone(),
        world.owner_open.clone(),
        world.member_message.clone(),
        world.placement_op.clone(),
    ];
    assert_eq!(
        reduce_scoped_space(world.room, &scrambled_b).unwrap(),
        expected
    );

    // ADR 0055 plan slice S21: an edit and a delete for `world.owner_message`,
    // chained in OWNER's own writer lane (edit then delete, the only order a
    // single lane's own `author_seq` can express), folded alongside the same
    // four array arrangements already proven above. `reduce_scoped_space`
    // computes its canonical order from the operation *set*, never from the
    // caller's array order, so this proves -- rather than merely asserts --
    // that "delete beats edit" comes out identical on every replica no
    // matter what order the two happen to arrive in over the network.
    let owner_message_identity = RoomScopedMessageIdBody {
        version: WireVersion::new(),
        room_id: world.room,
        channel_id: world.channel,
        author_account_id: OWNER,
        nonce: [61; 32],
    };
    let owner_edit_op = message_edit_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        world.owner_grant_op.unsigned.operation_id,
        3,
        Some(world.owner_message.unsigned.operation_id),
        owner_message_identity,
        world.owner_message.unsigned.operation_id,
        [71; 32],
        1_090,
    );
    let owner_delete_op = tombstone_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        world.owner_grant_op.unsigned.operation_id,
        4,
        Some(owner_edit_op.unsigned.operation_id),
        owner_message_identity,
        world.owner_message.unsigned.operation_id,
        1_095,
    );

    let with_race = {
        let mut ops = natural.clone();
        ops.push(owner_edit_op.clone());
        ops.push(owner_delete_op.clone());
        ops
    };
    let expected_with_race = reduce_scoped_space(world.room, &with_race).unwrap();
    assert!(expected_with_race.is_message_deleted(world.owner_message.unsigned.operation_id));
    assert_eq!(
        expected_with_race.message_edit(world.owner_message.unsigned.operation_id),
        Some(owner_edit_op.unsigned.operation_id)
    );

    let mut race_reversed = with_race.clone();
    race_reversed.reverse();
    assert_eq!(
        reduce_scoped_space(world.room, &race_reversed).unwrap(),
        expected_with_race
    );

    let mut race_scrambled_a = scrambled_a.clone();
    race_scrambled_a.push(owner_delete_op.clone());
    race_scrambled_a.push(owner_edit_op.clone());
    assert_eq!(
        reduce_scoped_space(world.room, &race_scrambled_a).unwrap(),
        expected_with_race
    );

    let mut race_scrambled_b = scrambled_b.clone();
    race_scrambled_b.insert(0, owner_delete_op.clone());
    race_scrambled_b.insert(0, owner_edit_op.clone());
    assert_eq!(
        reduce_scoped_space(world.room, &race_scrambled_b).unwrap(),
        expected_with_race
    );

    // The other half of "delete beats edit" (ADR 0055 plan slice S28b): an
    // edit authored after the tombstone already folded is admitted like any
    // other edit -- admission never depends on whether a tombstone folded
    // first -- and becomes the message's winning edit, yet the message still
    // reads as deleted, under every arrangement of the same set.
    let late_edit_op = message_edit_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        world.owner_grant_op.unsigned.operation_id,
        5,
        Some(owner_delete_op.unsigned.operation_id),
        owner_message_identity,
        world.owner_message.unsigned.operation_id,
        [72; 32],
        1_100,
    );
    assert_eq!(
        authorize_scoped_operation(&expected_with_race, &late_edit_op),
        ScopedAuthorization::Admit
    );
    let with_late_edit = {
        let mut ops = with_race.clone();
        ops.push(late_edit_op.clone());
        ops
    };
    let expected_with_late_edit = reduce_scoped_space(world.room, &with_late_edit).unwrap();
    assert!(expected_with_late_edit.is_admitted(late_edit_op.unsigned.operation_id));
    assert!(expected_with_late_edit.is_message_deleted(world.owner_message.unsigned.operation_id));
    assert_eq!(
        expected_with_late_edit.message_edit(world.owner_message.unsigned.operation_id),
        Some(late_edit_op.unsigned.operation_id)
    );
    let mut late_edit_reversed = with_late_edit.clone();
    late_edit_reversed.reverse();
    assert_eq!(
        reduce_scoped_space(world.room, &late_edit_reversed).unwrap(),
        expected_with_late_edit
    );

    // ADR 0055 plan slice S23, owner decision 21: an attachment origin folds
    // into the same permutation-invariant fixed point as everything else
    // above, needing only the writer-lane context and direct dependencies a
    // MESSAGE_CREATED needs (see `authorize_attachment`). Chained after
    // `member_message` in MEMBER's own writer lane, independent of the
    // edit/delete race chained above in OWNER's, so this proves the new
    // admission rule folds order-independently without disturbing (or
    // depending on) that race.
    let member_attachment_op = attachment_operation(
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        world.room,
        world.channel,
        world.member_grant_op.unsigned.operation_id,
        3,
        Some(world.member_message.unsigned.operation_id),
        [66; 32],
        1_078,
    );
    let expected_attachment_origin = ScopedAttachmentOrigin {
        channel_id: world.channel,
        account_id: MEMBER,
        writer_grant_operation_id: world.member_grant_op.unsigned.operation_id,
    };

    let with_attachment = {
        let mut ops = natural.clone();
        ops.push(member_attachment_op.clone());
        ops
    };
    let expected_with_attachment = reduce_scoped_space(world.room, &with_attachment).unwrap();
    assert_eq!(
        expected_with_attachment.attachment_origin(member_attachment_op.unsigned.operation_id),
        Some(expected_attachment_origin)
    );

    let mut attachment_reversed = with_attachment.clone();
    attachment_reversed.reverse();
    assert_eq!(
        reduce_scoped_space(world.room, &attachment_reversed).unwrap(),
        expected_with_attachment
    );

    let mut attachment_scrambled_a = scrambled_a.clone();
    attachment_scrambled_a.push(member_attachment_op.clone());
    assert_eq!(
        reduce_scoped_space(world.room, &attachment_scrambled_a).unwrap(),
        expected_with_attachment
    );

    let mut attachment_scrambled_b = scrambled_b.clone();
    attachment_scrambled_b.insert(0, member_attachment_op);
    assert_eq!(
        reduce_scoped_space(world.room, &attachment_scrambled_b).unwrap(),
        expected_with_attachment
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

/// ADR 0055 plan slice S23, owner decision 21: an `ATTACHMENT` publication
/// in its author's own writer lane, with the same evidence a
/// `MESSAGE_CREATED` needs, is admitted -- and
/// [`ScopedSpaceState::attachment_origin`] then reports exactly which
/// channel and writer scope it was admitted in.
#[test]
fn attachment_publication_is_admitted_and_recorded_as_an_origin() {
    let world = build_world();
    let attachment_op = attachment_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        world.owner_grant_op.unsigned.operation_id,
        3,
        Some(world.owner_message.unsigned.operation_id),
        [65; 32],
        1_072,
    );
    let mut ops = world.operations();
    ops.push(attachment_op.clone());
    let state = reduce_scoped_space(world.room, &ops).unwrap();

    assert!(state.is_admitted(attachment_op.unsigned.operation_id));
    assert_eq!(
        state.attachment_origin(attachment_op.unsigned.operation_id),
        Some(ScopedAttachmentOrigin {
            channel_id: world.channel,
            account_id: OWNER,
            writer_grant_operation_id: world.owner_grant_op.unsigned.operation_id,
        })
    );
    // A `MESSAGE_CREATED` operation id is never mistaken for an admitted
    // attachment origin, even though both ride `RoomOperationKind::MESSAGE`.
    assert_eq!(
        state.attachment_origin(world.owner_message.unsigned.operation_id),
        None
    );
}

/// The attachment counterpart of `non_member_message_rejected`: an outsider
/// forges an `ATTACHMENT` publication that reuses the owner's real, admitted
/// grant operation ID. `authorize_attachment` resolves the same
/// `writer_lane_context` a `MESSAGE_CREATED` does, so it is refused the same
/// way.
#[test]
fn attachment_in_anothers_writer_lane_is_refused() {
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

    let forged = attachment_operation(
        &outsider_key,
        OUTSIDER,
        OUTSIDER_MANIFEST,
        room,
        channel,
        owner_grant_op.unsigned.operation_id,
        1,
        None,
        [56; 32],
        1_030,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &forged),
        ScopedAuthorization::Reject(ScopedRejectReason::WriterGrantMismatch)
    );
    assert_eq!(state.attachment_origin(forged.unsigned.operation_id), None);
}

/// An attachment's own writer-lane predecessor that has not arrived yet is
/// `Pending`, naming the exact missing operation id, never a rejection --
/// `writer_lane_context` resolves cleanly (the grant is real and already
/// admitted in this same reduction); it is `validate_direct_dependencies`
/// that finds the gap. The same non-punitive-on-reordering treatment
/// `authorize_message_created` already gets applies identically here (see
/// `authorize_attachment`'s doc comment). Mirrors
/// `edit_of_unarrived_create_is_pending_then_admitted`'s own
/// remove-then-restore shape.
#[test]
fn attachment_with_unarrived_direct_dependency_is_pending() {
    let world = build_world();
    // `owner_message`, OWNER's own writer-lane predecessor this attachment
    // chains after, has not arrived yet -- e.g. still in flight over the
    // network.
    let mut ops_without_predecessor = world.operations();
    ops_without_predecessor
        .retain(|op| op.unsigned.operation_id != world.owner_message.unsigned.operation_id);
    let state_without_predecessor =
        reduce_scoped_space(world.room, &ops_without_predecessor).unwrap();

    let attachment_op = attachment_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        world.owner_grant_op.unsigned.operation_id,
        3,
        Some(world.owner_message.unsigned.operation_id),
        [65; 32],
        1_072,
    );
    let expected_scope = writer_scope(
        world.room,
        world.channel,
        OWNER,
        world.owner_grant_op.unsigned.operation_id,
    );
    assert_eq!(
        authorize_scoped_operation(&state_without_predecessor, &attachment_op),
        ScopedAuthorization::Pending {
            missing: vec![(expected_scope, world.owner_message.unsigned.operation_id)],
        }
    );

    // Once the predecessor arrives (the normal, complete world), the very
    // same operation admits and its origin is recorded.
    let mut ops = world.operations();
    ops.push(attachment_op.clone());
    let healed = reduce_scoped_space(world.room, &ops).unwrap();
    assert!(healed.is_admitted(attachment_op.unsigned.operation_id));
    assert_eq!(
        healed.attachment_origin(attachment_op.unsigned.operation_id),
        Some(ScopedAttachmentOrigin {
            channel_id: world.channel,
            account_id: OWNER,
            writer_grant_operation_id: world.owner_grant_op.unsigned.operation_id,
        })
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

/// A governance operation naming a message-kind operation as a direct
/// dependency is never admitted (ADR 0055 plan slice S30): governance is
/// decided from governance alone, so the dependency is missing while the
/// message is absent and a `CrossScopeDependency` rejection once the message
/// is admitted, whatever order the same set arrives in.
#[test]
fn governance_depending_on_content_is_never_admitted() {
    let world = build_world();
    let owner_message_id = world.owner_message.unsigned.operation_id;
    let action = RoomTargetInviteAction {
        version: WireVersion::new(),
        target_account_id: THIRD,
        invite_nonce: [23; 32],
        expires_at_ms: default_room_target_invite_expiry(1_090).unwrap(),
    };
    let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
    // OWNER's own Space chain continues past `category_op`, its last
    // operation there, but the invite also names OWNER's message.
    let invite = build_operation(
        space_scope(world.room),
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        4,
        Some(world.category_op.unsigned.operation_id),
        vec![owner_message_id],
        space_authority(world.room),
        1_090,
        RoomOperationKind::GOVERNANCE,
        encode_canonical_body(&control).unwrap(),
    );
    let invite_id = invite.unsigned.operation_id;

    let mut ops = world.operations();
    ops.push(invite.clone());
    let state = reduce_scoped_space(world.room, &ops).unwrap();
    assert!(state.is_admitted(owner_message_id));
    assert!(!state.is_admitted(invite_id));
    assert_eq!(
        state.rejection_reason(invite_id),
        Some(&ScopedRejectReason::CrossScopeDependency)
    );
    ops.reverse();
    assert_eq!(reduce_scoped_space(world.room, &ops).unwrap(), state);

    let without_message: Vec<SignedRoomScopedOperation> = ops
        .into_iter()
        .filter(|operation| operation.unsigned.operation_id != owner_message_id)
        .collect();
    let pending = reduce_scoped_space(world.room, &without_message).unwrap();
    assert!(!pending.is_admitted(invite_id));
    assert_eq!(pending.rejection_reason(invite_id), None);
    assert_eq!(
        authorize_scoped_operation(&pending, &invite),
        ScopedAuthorization::Pending {
            missing: vec![(space_scope(world.room), owner_message_id)],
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

// ADR 0055 plan slice S20: categories and channel ordering.

#[test]
fn category_and_placement_operations_require_manage_channels() {
    let owner_key = device(1);
    let member_key = device(2);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
    let channel_op_id = channel_op.unsigned.operation_id;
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
    let (category_op, category_id) = category_created_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        3,
        Some(invite_op.unsigned.operation_id),
        [41; 32],
        "General",
        OrderKey::first(),
        1_045,
    );
    let state = reduce_scoped_space(
        room,
        &[
            genesis_op,
            channel_op,
            invite_op,
            accept_op,
            category_op.clone(),
        ],
    )
    .unwrap();
    assert!(state.is_member(MEMBER));
    assert!(
        !state
            .permission_of(MEMBER)
            .unwrap()
            .contains(RoomPermissions::MANAGE_CHANNELS)
    );
    assert!(state.category(category_id).is_some());

    // MEMBER holds only the default (view + send) permissions: every one of
    // the four new kinds is refused, each with its own specific reason.
    let (member_category_attempt, _) = category_created_operation(
        &member_key,
        MEMBER,
        MEMBER_MANIFEST,
        room,
        1,
        None,
        [42; 32],
        "Member's",
        OrderKey::first(),
        1_050,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &member_category_attempt),
        ScopedAuthorization::Reject(ScopedRejectReason::CategoryCreatePermissionDenied)
    );

    let member_update_attempt = category_updated_operation(
        &member_key,
        MEMBER,
        MEMBER_MANIFEST,
        room,
        category_id,
        Some("Renamed"),
        None,
        1,
        None,
        1_050,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &member_update_attempt),
        ScopedAuthorization::Reject(ScopedRejectReason::CategoryUpdatePermissionDenied)
    );

    let member_archive_attempt = category_archived_operation(
        &member_key,
        MEMBER,
        MEMBER_MANIFEST,
        room,
        category_id,
        1,
        None,
        1_050,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &member_archive_attempt),
        ScopedAuthorization::Reject(ScopedRejectReason::CategoryArchivePermissionDenied)
    );

    let member_placement_attempt = channel_placement_set_operation(
        &member_key,
        MEMBER,
        MEMBER_MANIFEST,
        room,
        channel,
        Some(category_id),
        OrderKey::first(),
        1,
        None,
        1_050,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &member_placement_attempt),
        ScopedAuthorization::Reject(ScopedRejectReason::ChannelPlacementPermissionDenied)
    );

    // OWNER holds every assignable bit: the same four kinds are admitted.
    let owner_update = category_updated_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        category_id,
        Some("Renamed"),
        None,
        4,
        Some(category_op.unsigned.operation_id),
        1_055,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &owner_update),
        ScopedAuthorization::Admit
    );

    let owner_archive = category_archived_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        category_id,
        4,
        Some(category_op.unsigned.operation_id),
        1_055,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &owner_archive),
        ScopedAuthorization::Admit
    );

    let owner_placement = channel_placement_set_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        Some(category_id),
        OrderKey::first(),
        2,
        Some(channel_op_id),
        1_055,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &owner_placement),
        ScopedAuthorization::Admit
    );
}

#[test]
fn category_updated_and_archived_reject_unknown_category() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let state = reduce_scoped_space(room, &[genesis_op]).unwrap();
    let unknown_category_id = RoomCategoryId::from_bytes([201; 32]);

    // Neither names an operation id a `Pending` verdict could point to (a
    // `RoomCategoryId` is not one), so -- like an access grant naming an
    // unknown channel -- a category this reduction has never admitted is a
    // hard rejection within this closed reduction, not a named gap. If the
    // matching CATEGORY_CREATED simply had not been folded yet this round,
    // the fixed-point loop would retry these next round once it had.
    //
    // author_seq 1 with no previous operation, exactly like the
    // member-permission one-shot attempts above: these are evaluated with a
    // single `authorize_scoped_operation` call, never admitted into a real
    // chain, and `RoomScopedOperationIdBody::validate_shape` requires
    // author_seq 1 to pair with `previous_operation_id: None` (seq >= 2
    // requires a nonzero previous), independent of whether the reducer
    // would ever actually need to resolve that predecessor.
    let update = category_updated_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        unknown_category_id,
        Some("Ghost"),
        None,
        1,
        None,
        1_020,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &update),
        ScopedAuthorization::Reject(ScopedRejectReason::UnknownCategory)
    );

    let archive = category_archived_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        unknown_category_id,
        1,
        None,
        1_020,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &archive),
        ScopedAuthorization::Reject(ScopedRejectReason::UnknownCategory)
    );
}

#[test]
fn category_cannot_be_archived_twice() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let (category_op, category_id) = category_created_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        2,
        Some(genesis_op.unsigned.operation_id),
        [41; 32],
        "General",
        OrderKey::first(),
        1_010,
    );
    let archive_op = category_archived_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        category_id,
        3,
        Some(category_op.unsigned.operation_id),
        1_020,
    );
    let state = reduce_scoped_space(room, &[genesis_op, category_op, archive_op.clone()]).unwrap();
    assert!(state.category(category_id).unwrap().archived);
    assert!(
        state
            .rejection_reason(archive_op.unsigned.operation_id)
            .is_none()
    );

    let second_archive = category_archived_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        category_id,
        4,
        Some(archive_op.unsigned.operation_id),
        1_030,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &second_archive),
        ScopedAuthorization::Reject(ScopedRejectReason::CategoryAlreadyArchived)
    );
}

#[test]
fn concurrent_category_updates_fold_deterministically() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let (category_op, category_id) = category_created_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        2,
        Some(genesis_op.unsigned.operation_id),
        [41; 32],
        "General",
        OrderKey::first(),
        1_010,
    );

    // Two independent renames, both claiming author_seq 3 and both naming
    // category_op as their predecessor: a genuine concurrent fork, exactly
    // as `concurrent_same_number_epochs_resolve_deterministically` forks
    // two epoch announcements from the same device.
    let candidate_a = category_updated_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        category_id,
        Some("Alpha"),
        None,
        3,
        Some(category_op.unsigned.operation_id),
        1_020,
    );
    let candidate_b = category_updated_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        category_id,
        Some("Bravo"),
        None,
        3,
        Some(category_op.unsigned.operation_id),
        1_020,
    );
    // Unlike the epoch chain (which rejects the loser via a mismatched
    // previous-epoch pointer), CATEGORY_UPDATED has no such reference to
    // conflict on, so both candidates are admitted and simply overwrite in
    // `reduce_scoped_space`'s canonical operation order -- ascending by
    // operation id whenever two operations are equally ready, so the
    // greater id is the one applied last and therefore wins.
    let winner_name = if candidate_a.unsigned.operation_id > candidate_b.unsigned.operation_id {
        "Alpha"
    } else {
        "Bravo"
    };

    let base = [genesis_op.clone(), category_op.clone()];
    let mut ops_forward = base.to_vec();
    ops_forward.push(candidate_a.clone());
    ops_forward.push(candidate_b.clone());
    let state_forward = reduce_scoped_space(room, &ops_forward).unwrap();

    let mut ops_reversed = base.to_vec();
    ops_reversed.push(candidate_b.clone());
    ops_reversed.push(candidate_a.clone());
    let state_reversed = reduce_scoped_space(room, &ops_reversed).unwrap();

    assert_eq!(state_forward, state_reversed);
    assert!(state_forward.is_admitted(candidate_a.unsigned.operation_id));
    assert!(state_forward.is_admitted(candidate_b.unsigned.operation_id));
    assert_eq!(
        state_forward.category(category_id).unwrap().name.as_str(),
        winner_name
    );
}

#[test]
fn concurrent_channel_placements_fold_deterministically() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
    let order_key_a = OrderKey::first();
    let order_key_b = OrderKey::first().after().unwrap();

    let candidate_a = channel_placement_set_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        None,
        order_key_a.clone(),
        2,
        Some(channel_op.unsigned.operation_id),
        1_020,
    );
    let candidate_b = channel_placement_set_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        None,
        order_key_b.clone(),
        2,
        Some(channel_op.unsigned.operation_id),
        1_020,
    );
    let winner_order_key = if candidate_a.unsigned.operation_id > candidate_b.unsigned.operation_id
    {
        order_key_a
    } else {
        order_key_b
    };

    let base = [genesis_op.clone(), channel_op.clone()];
    let mut ops_forward = base.to_vec();
    ops_forward.push(candidate_a.clone());
    ops_forward.push(candidate_b.clone());
    let state_forward = reduce_scoped_space(room, &ops_forward).unwrap();

    let mut ops_reversed = base.to_vec();
    ops_reversed.push(candidate_b.clone());
    ops_reversed.push(candidate_a.clone());
    let state_reversed = reduce_scoped_space(room, &ops_reversed).unwrap();

    assert_eq!(state_forward, state_reversed);
    assert!(state_forward.is_admitted(candidate_a.unsigned.operation_id));
    assert!(state_forward.is_admitted(candidate_b.unsigned.operation_id));
    assert_eq!(
        state_forward.channel_placement(channel).unwrap().order_key,
        winner_order_key
    );
}

#[test]
fn placement_naming_unknown_category_is_admitted_and_unresolved_on_read() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
    let unknown_category_id = RoomCategoryId::from_bytes([202; 32]);

    // Owner decision 17 (ADR 0055, "scoped dependencies") forces `Pending`
    // only for a same-scope structural reference -- this operation's own
    // `previous_operation_id`/`causal_parents` -- never for a cross-scope
    // semantic reference like a placement's category id, so this must not
    // stall, and it must not hard-reject either: a channel's visibility
    // must never depend on whether its category happens to exist yet.
    let placement = channel_placement_set_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        Some(unknown_category_id),
        OrderKey::first(),
        2,
        Some(channel_op.unsigned.operation_id),
        1_020,
    );
    let state = reduce_scoped_space(room, &[genesis_op, channel_op, placement.clone()]).unwrap();
    assert!(state.is_admitted(placement.unsigned.operation_id));
    let recorded = state.channel_placement(channel).unwrap();
    assert_eq!(recorded.category_id, Some(unknown_category_id));
    // The read side is what resolves this to "uncategorised": joining the
    // two accessors, `category()` has nothing for an id this reduction
    // never admitted.
    assert!(state.category(unknown_category_id).is_none());
}

#[test]
fn placement_naming_archived_category_is_admitted_and_still_resolves_to_the_archived_record() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
    let (category_op, category_id) = category_created_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        2,
        Some(genesis_op.unsigned.operation_id),
        [41; 32],
        "General",
        OrderKey::first(),
        1_015,
    );
    let archive_op = category_archived_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        category_id,
        3,
        Some(category_op.unsigned.operation_id),
        1_020,
    );
    let placement = channel_placement_set_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        Some(category_id),
        OrderKey::first(),
        2,
        Some(channel_op.unsigned.operation_id),
        1_025,
    );
    let state = reduce_scoped_space(
        room,
        &[
            genesis_op,
            channel_op,
            category_op,
            archive_op,
            placement.clone(),
        ],
    )
    .unwrap();
    assert!(state.is_admitted(placement.unsigned.operation_id));
    let recorded = state.channel_placement(channel).unwrap();
    assert_eq!(recorded.category_id, Some(category_id));
    // Never hidden or archived by category state: the placement record is
    // untouched, and the category record itself is still there too, just
    // archived -- the read side treats that as uncategorised, this reducer
    // does not rewrite or drop the placement because of it.
    assert!(state.category(category_id).unwrap().archived);
}

// ADR 0055 plan slice S24a: the members-only Space avatar.

#[test]
fn owner_sets_space_avatar_and_state_exposes_it() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let avatar = space_avatar_fixture(31, 512);
    let set_op = space_avatar_set_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        Some(avatar.clone()),
        2,
        Some(genesis_op.unsigned.operation_id),
        1_010,
    );
    let set_op_id = set_op.unsigned.operation_id;
    let state = reduce_scoped_space(room, &[genesis_op, set_op]).unwrap();
    assert!(state.is_admitted(set_op_id));
    let recorded = state.space_avatar().unwrap();
    assert_eq!(recorded.operation_id, set_op_id);
    assert_eq!(recorded.avatar, avatar);
}

#[test]
fn space_avatar_set_requires_manage_space() {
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
    let invite_op_id = invite_op.unsigned.operation_id;
    let request = join_request(&member_key, room, invite_op_id, [31; 32], 1_035);
    let accept_op = acceptance_operation(&member_key, room, invite_op_id, request, 1_040);
    let state = reduce_scoped_space(room, &[genesis_op, invite_op, accept_op]).unwrap();
    assert!(state.is_member(MEMBER));
    assert!(
        !state
            .permission_of(MEMBER)
            .unwrap()
            .contains(RoomPermissions::MANAGE_SPACE)
    );

    // MEMBER holds only the default (view + send) permissions: refused.
    let member_attempt = space_avatar_set_operation(
        &member_key,
        MEMBER,
        MEMBER_MANIFEST,
        room,
        Some(space_avatar_fixture(41, 128)),
        1,
        None,
        1_050,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &member_attempt),
        ScopedAuthorization::Reject(ScopedRejectReason::SpaceAvatarPermissionDenied)
    );

    // OWNER holds every assignable bit, including manage_space: admitted.
    let owner_attempt = space_avatar_set_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        Some(space_avatar_fixture(42, 128)),
        3,
        Some(invite_op_id),
        1_050,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &owner_attempt),
        ScopedAuthorization::Admit
    );
}

#[test]
fn space_avatar_set_rejects_non_space_scope() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
    let channel_op_id = channel_op.unsigned.operation_id;
    let state = reduce_scoped_space(room, &[genesis_op, channel_op]).unwrap();

    // SPACE_AVATAR_SET is Space-governance-only: the Space avatar is
    // members-only, and only parties who see SPACE_GOVERNANCE's operations
    // ever see its content key. An otherwise well-formed action carried by a
    // channel-authority-scoped operation is out of partition.
    let action = RoomSpaceAvatarSetAction {
        version: WireVersion::new(),
        avatar: Some(space_avatar_fixture(21, 256)),
    };
    let control = RoomScopedControlAction::space_avatar_set(&action).unwrap();
    let wrong_scope = build_operation(
        channel_scope(room, channel),
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        2,
        Some(channel_op_id),
        vec![],
        channel_grant_authority(room, channel),
        1_020,
        RoomOperationKind::GOVERNANCE,
        encode_canonical_body(&control).unwrap(),
    );
    assert_eq!(
        authorize_scoped_operation(&state, &wrong_scope),
        ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload)
    );
}

#[test]
fn space_avatar_set_then_clear_leaves_no_avatar() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let set_op = space_avatar_set_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        Some(space_avatar_fixture(51, 200)),
        2,
        Some(genesis_op.unsigned.operation_id),
        1_010,
    );
    let set_op_id = set_op.unsigned.operation_id;
    let clear_op = space_avatar_set_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        None,
        3,
        Some(set_op_id),
        1_020,
    );
    let clear_op_id = clear_op.unsigned.operation_id;
    let state = reduce_scoped_space(room, &[genesis_op, set_op, clear_op]).unwrap();
    assert!(state.is_admitted(clear_op_id));
    assert!(state.space_avatar().is_none());
}

#[test]
fn concurrent_space_avatar_sets_fold_deterministically() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);

    // Two independent avatars, both claiming author_seq 2 and both naming
    // the genesis as their predecessor: a genuine concurrent fork, exactly
    // as `concurrent_category_updates_fold_deterministically` forks two
    // renames of the same category.
    let avatar_a = space_avatar_fixture(61, 100);
    let avatar_b = space_avatar_fixture(71, 200);
    let candidate_a = space_avatar_set_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        Some(avatar_a.clone()),
        2,
        Some(genesis_op.unsigned.operation_id),
        1_020,
    );
    let candidate_b = space_avatar_set_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        Some(avatar_b.clone()),
        2,
        Some(genesis_op.unsigned.operation_id),
        1_020,
    );
    // SPACE_AVATAR_SET has no reference to conflict on either, so both
    // candidates are admitted and simply overwrite in `reduce_scoped_space`'s
    // canonical operation order -- the greater operation id applies last and
    // therefore wins.
    let winner_avatar = if candidate_a.unsigned.operation_id > candidate_b.unsigned.operation_id {
        avatar_a
    } else {
        avatar_b
    };

    let base = [genesis_op.clone()];
    let mut ops_forward = base.to_vec();
    ops_forward.push(candidate_a.clone());
    ops_forward.push(candidate_b.clone());
    let state_forward = reduce_scoped_space(room, &ops_forward).unwrap();

    let mut ops_reversed = base.to_vec();
    ops_reversed.push(candidate_b.clone());
    ops_reversed.push(candidate_a.clone());
    let state_reversed = reduce_scoped_space(room, &ops_reversed).unwrap();

    assert_eq!(state_forward, state_reversed);
    assert!(state_forward.is_admitted(candidate_a.unsigned.operation_id));
    assert!(state_forward.is_admitted(candidate_b.unsigned.operation_id));
    assert_eq!(state_forward.space_avatar().unwrap().avatar, winner_avatar);
}

// ADR 0055 plan slice S21: message edit and delete.

#[test]
fn author_edits_own_message_and_second_edit_supersedes_first() {
    let world = build_world();
    let owner_message_identity = RoomScopedMessageIdBody {
        version: WireVersion::new(),
        room_id: world.room,
        channel_id: world.channel,
        author_account_id: OWNER,
        nonce: [61; 32],
    };
    let first_edit = message_edit_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        world.owner_grant_op.unsigned.operation_id,
        3,
        Some(world.owner_message.unsigned.operation_id),
        owner_message_identity,
        world.owner_message.unsigned.operation_id,
        [71; 32],
        1_090,
    );
    let mut ops_after_first = world.operations();
    ops_after_first.push(first_edit.clone());
    let state_after_first = reduce_scoped_space(world.room, &ops_after_first).unwrap();
    assert!(state_after_first.is_admitted(first_edit.unsigned.operation_id));
    assert_eq!(
        state_after_first.message_edit(world.owner_message.unsigned.operation_id),
        Some(first_edit.unsigned.operation_id)
    );
    assert!(!state_after_first.is_message_deleted(world.owner_message.unsigned.operation_id));

    // A second edit, chained after the first in OWNER's own writer lane,
    // supersedes it: both stay admitted, but the current edit moves on.
    let second_edit = message_edit_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        world.owner_grant_op.unsigned.operation_id,
        4,
        Some(first_edit.unsigned.operation_id),
        owner_message_identity,
        world.owner_message.unsigned.operation_id,
        [72; 32],
        1_095,
    );
    let mut ops_after_second = ops_after_first;
    ops_after_second.push(second_edit.clone());
    let state_after_second = reduce_scoped_space(world.room, &ops_after_second).unwrap();
    assert!(state_after_second.is_admitted(first_edit.unsigned.operation_id));
    assert!(state_after_second.is_admitted(second_edit.unsigned.operation_id));
    assert_eq!(
        state_after_second.message_edit(world.owner_message.unsigned.operation_id),
        Some(second_edit.unsigned.operation_id)
    );
}

#[test]
fn member_cannot_edit_others_message_even_with_delete_permission() {
    let owner_key = device(1);
    let member_key = device(2);
    let permissions_with_delete = RoomPermissions::from_bits(
        RoomPermissions::VIEW_CHANNEL.bits()
            | RoomPermissions::SEND_MESSAGE.bits()
            | RoomPermissions::DELETE_OTHERS_MESSAGES.bits(),
    )
    .unwrap();
    let (genesis_op, room) =
        genesis_operation_with_member_permissions(&owner_key, [9; 32], permissions_with_delete);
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
    let owner_message = message_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        owner_grant_op.unsigned.operation_id,
        1,
        None,
        [61; 32],
        1_060,
    );
    let state = reduce_scoped_space(
        room,
        &[
            genesis_op,
            channel_op,
            owner_grant_op,
            invite_op,
            accept_op,
            member_grant_op.clone(),
            owner_message.clone(),
        ],
    )
    .unwrap();
    assert!(state.is_member(MEMBER));
    assert!(
        state
            .permission_of(MEMBER)
            .unwrap()
            .contains(RoomPermissions::DELETE_OTHERS_MESSAGES)
    );
    assert!(state.is_admitted(owner_message.unsigned.operation_id));

    // MEMBER holds delete_others_messages, but that bit governs deletion,
    // never editing: `hub-core`'s own identity shape rules force any
    // publication MEMBER authors to carry a message identity whose
    // `author_account_id` is MEMBER, which can never equal OWNER's real
    // message identity -- so this is refused as a create-reference mismatch,
    // the same outcome an editor with no permissions at all would get.
    let member_message_identity = RoomScopedMessageIdBody {
        version: WireVersion::new(),
        room_id: room,
        channel_id: channel,
        author_account_id: MEMBER,
        nonce: [98; 32],
    };
    let member_edit_attempt = message_edit_operation(
        &member_key,
        MEMBER,
        MEMBER_MANIFEST,
        room,
        channel,
        member_grant_op.unsigned.operation_id,
        1,
        None,
        member_message_identity,
        owner_message.unsigned.operation_id,
        [97; 32],
        1_070,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &member_edit_attempt),
        ScopedAuthorization::Reject(ScopedRejectReason::InvalidMessageEditContext)
    );
}

#[test]
fn edit_of_unarrived_create_is_pending_then_admitted() {
    let world = build_world();
    // A sibling device of OWNER's: "sibling devices may author revisions"
    // (`RoomScopedMessageIdBody`'s own doc comment), and a fresh device's
    // own writer-lane chain starts at author_seq 1 with no predecessor,
    // which keeps `validate_direct_dependencies` trivially satisfied so the
    // only source of a `Pending` verdict below is the missing create itself.
    let owner_second_device = device(9);
    let owner_message_identity = RoomScopedMessageIdBody {
        version: WireVersion::new(),
        room_id: world.room,
        channel_id: world.channel,
        author_account_id: OWNER,
        nonce: [61; 32],
    };
    let edit = message_edit_operation(
        &owner_second_device,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        world.owner_grant_op.unsigned.operation_id,
        1,
        None,
        owner_message_identity,
        world.owner_message.unsigned.operation_id,
        [71; 32],
        1_090,
    );

    let mut ops_without_create = world.operations();
    ops_without_create
        .retain(|op| op.unsigned.operation_id != world.owner_message.unsigned.operation_id);
    let state_without_create = reduce_scoped_space(world.room, &ops_without_create).unwrap();
    let expected_scope = channel_scope(world.room, world.channel);
    assert_eq!(
        authorize_scoped_operation(&state_without_create, &edit),
        ScopedAuthorization::Pending {
            missing: vec![(expected_scope, world.owner_message.unsigned.operation_id)],
        }
    );

    let mut ops_with_create = world.operations();
    ops_with_create.push(edit.clone());
    let state = reduce_scoped_space(world.room, &ops_with_create).unwrap();
    assert!(state.is_admitted(edit.unsigned.operation_id));
    assert_eq!(
        state.message_edit(world.owner_message.unsigned.operation_id),
        Some(edit.unsigned.operation_id)
    );
}

#[test]
fn author_deletes_own_message() {
    let world = build_world();
    let owner_message_identity = RoomScopedMessageIdBody {
        version: WireVersion::new(),
        room_id: world.room,
        channel_id: world.channel,
        author_account_id: OWNER,
        nonce: [61; 32],
    };
    let delete_op = tombstone_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        world.owner_grant_op.unsigned.operation_id,
        3,
        Some(world.owner_message.unsigned.operation_id),
        owner_message_identity,
        world.owner_message.unsigned.operation_id,
        1_090,
    );
    let mut ops = world.operations();
    ops.push(delete_op.clone());
    let state = reduce_scoped_space(world.room, &ops).unwrap();
    assert!(state.is_admitted(delete_op.unsigned.operation_id));
    assert!(state.is_message_deleted(world.owner_message.unsigned.operation_id));
    assert!(
        state
            .rejection_reason(delete_op.unsigned.operation_id)
            .is_none()
    );
}

#[test]
fn delete_permission_gates_deleting_others_messages() {
    let world = build_world();
    let base_state = reduce_scoped_space(world.room, &world.operations()).unwrap();
    assert!(
        !base_state
            .permission_of(MEMBER)
            .unwrap()
            .contains(RoomPermissions::DELETE_OTHERS_MESSAGES)
    );
    assert!(
        base_state
            .permission_of(OWNER)
            .unwrap()
            .contains(RoomPermissions::DELETE_OTHERS_MESSAGES)
    );

    // MEMBER holds only the default view+send permissions: deleting OWNER's
    // message is refused, even though the tombstone itself is otherwise
    // well-formed (same channel, real create reference).
    let owner_message_identity = RoomScopedMessageIdBody {
        version: WireVersion::new(),
        room_id: world.room,
        channel_id: world.channel,
        author_account_id: OWNER,
        nonce: [61; 32],
    };
    let member_attempt = tombstone_operation(
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        world.room,
        world.channel,
        world.member_grant_op.unsigned.operation_id,
        3,
        Some(world.member_message.unsigned.operation_id),
        owner_message_identity,
        world.owner_message.unsigned.operation_id,
        1_090,
    );
    assert_eq!(
        authorize_scoped_operation(&base_state, &member_attempt),
        ScopedAuthorization::Reject(ScopedRejectReason::MessageDeletePermissionDenied)
    );

    // OWNER holds every assignable bit, delete_others_messages included:
    // deleting MEMBER's message -- a genuinely different author -- is
    // admitted through that bit, not through authorship.
    let member_message_identity = RoomScopedMessageIdBody {
        version: WireVersion::new(),
        room_id: world.room,
        channel_id: world.channel,
        author_account_id: MEMBER,
        nonce: [62; 32],
    };
    let owner_delete = tombstone_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        world.owner_grant_op.unsigned.operation_id,
        3,
        Some(world.owner_message.unsigned.operation_id),
        member_message_identity,
        world.member_message.unsigned.operation_id,
        1_090,
    );
    assert_eq!(
        authorize_scoped_operation(&base_state, &owner_delete),
        ScopedAuthorization::Admit
    );
}

#[test]
fn second_tombstone_for_same_message_is_an_idempotent_admission() {
    let world = build_world();
    let owner_message_identity = RoomScopedMessageIdBody {
        version: WireVersion::new(),
        room_id: world.room,
        channel_id: world.channel,
        author_account_id: OWNER,
        nonce: [61; 32],
    };
    let first_tombstone = tombstone_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        world.owner_grant_op.unsigned.operation_id,
        3,
        Some(world.owner_message.unsigned.operation_id),
        owner_message_identity,
        world.owner_message.unsigned.operation_id,
        1_090,
    );
    let mut ops = world.operations();
    ops.push(first_tombstone.clone());
    let state = reduce_scoped_space(world.room, &ops).unwrap();
    assert!(state.is_message_deleted(world.owner_message.unsigned.operation_id));
    assert!(
        state
            .rejection_reason(first_tombstone.unsigned.operation_id)
            .is_none()
    );

    // ADR 0055 plan slice S28b: a second tombstone for the same create,
    // chained after the first in OWNER's own writer lane, is admitted as an
    // idempotent no-op rather than rejected -- which of two tombstones folds
    // first must never decide what is admitted -- and the message simply
    // stays deleted.
    let second_tombstone = tombstone_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        world.owner_grant_op.unsigned.operation_id,
        4,
        Some(first_tombstone.unsigned.operation_id),
        owner_message_identity,
        world.owner_message.unsigned.operation_id,
        1_095,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &second_tombstone),
        ScopedAuthorization::Admit
    );
    ops.push(second_tombstone.clone());
    let state = reduce_scoped_space(world.room, &ops).unwrap();
    assert!(state.is_admitted(second_tombstone.unsigned.operation_id));
    assert!(
        state
            .rejection_reason(second_tombstone.unsigned.operation_id)
            .is_none()
    );
    assert!(state.is_message_deleted(world.owner_message.unsigned.operation_id));
}

// ADR 0055 plan slice S25a, owner decision 23: the Space join policy.

#[test]
fn fresh_space_reads_invite_only_join_policy() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let state = reduce_scoped_space(room, &[genesis_op]).unwrap();
    assert_eq!(state.join_policy(), RoomScopedJoinPolicy::INVITE_ONLY);
    assert!(state.join_policy_operation_id().is_none());
}

#[test]
fn owner_sets_join_policy_to_approval_then_open() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let approval_op = space_join_policy_set_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        RoomScopedJoinPolicy::APPROVAL,
        2,
        Some(genesis_op.unsigned.operation_id),
        1_010,
    );
    let approval_op_id = approval_op.unsigned.operation_id;
    let after_approval =
        reduce_scoped_space(room, &[genesis_op.clone(), approval_op.clone()]).unwrap();
    assert_eq!(after_approval.join_policy(), RoomScopedJoinPolicy::APPROVAL);
    assert_eq!(
        after_approval.join_policy_operation_id(),
        Some(approval_op_id)
    );

    // The owner opens the Space further still: the policy and its recorded
    // operation id both follow the latest admitted set.
    let open_op = space_join_policy_set_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        RoomScopedJoinPolicy::OPEN,
        3,
        Some(approval_op_id),
        1_020,
    );
    let open_op_id = open_op.unsigned.operation_id;
    let after_open = reduce_scoped_space(room, &[genesis_op, approval_op, open_op]).unwrap();
    assert_eq!(after_open.join_policy(), RoomScopedJoinPolicy::OPEN);
    assert_eq!(after_open.join_policy_operation_id(), Some(open_op_id));
}

#[test]
fn join_policy_set_requires_manage_space() {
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
    let invite_op_id = invite_op.unsigned.operation_id;
    let request = join_request(&member_key, room, invite_op_id, [31; 32], 1_035);
    let accept_op = acceptance_operation(&member_key, room, invite_op_id, request, 1_040);
    let state = reduce_scoped_space(room, &[genesis_op, invite_op, accept_op]).unwrap();
    assert!(state.is_member(MEMBER));
    assert!(
        !state
            .permission_of(MEMBER)
            .unwrap()
            .contains(RoomPermissions::MANAGE_SPACE)
    );

    // MEMBER holds only the default (view + send) permissions: refused.
    let member_attempt = space_join_policy_set_operation(
        &member_key,
        MEMBER,
        MEMBER_MANIFEST,
        room,
        RoomScopedJoinPolicy::OPEN,
        1,
        None,
        1_050,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &member_attempt),
        ScopedAuthorization::Reject(ScopedRejectReason::SpaceJoinPolicyPermissionDenied)
    );

    // OWNER holds every assignable bit, including manage_space: admitted.
    let owner_attempt = space_join_policy_set_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        RoomScopedJoinPolicy::APPROVAL,
        3,
        Some(invite_op_id),
        1_050,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &owner_attempt),
        ScopedAuthorization::Admit
    );
}

#[test]
fn join_policy_set_rejects_non_space_scope() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
    let channel_op_id = channel_op.unsigned.operation_id;
    let state = reduce_scoped_space(room, &[genesis_op, channel_op]).unwrap();

    // SPACE_JOIN_POLICY_SET is Space-governance-only, exactly like
    // SPACE_AVATAR_SET: an otherwise well-formed action carried by a
    // channel-authority-scoped operation is out of partition.
    let action = RoomSpaceJoinPolicySetAction {
        version: WireVersion::new(),
        policy: RoomScopedJoinPolicy::OPEN,
    };
    let control = RoomScopedControlAction::space_join_policy_set(&action).unwrap();
    let wrong_scope = build_operation(
        channel_scope(room, channel),
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        2,
        Some(channel_op_id),
        vec![],
        channel_grant_authority(room, channel),
        1_020,
        RoomOperationKind::GOVERNANCE,
        encode_canonical_body(&control).unwrap(),
    );
    assert_eq!(
        authorize_scoped_operation(&state, &wrong_scope),
        ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload)
    );
}

#[test]
fn concurrent_join_policy_sets_fold_deterministically_under_every_permutation() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);

    // Two independent policy sets, both claiming author_seq 2 and both
    // naming the genesis as their predecessor: a genuine concurrent fork,
    // exactly as `concurrent_space_avatar_sets_fold_deterministically` forks
    // two sets of the same avatar field. Two elements have exactly two
    // permutations, both checked below.
    let candidate_a = space_join_policy_set_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        RoomScopedJoinPolicy::APPROVAL,
        2,
        Some(genesis_op.unsigned.operation_id),
        1_020,
    );
    let candidate_b = space_join_policy_set_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        RoomScopedJoinPolicy::OPEN,
        2,
        Some(genesis_op.unsigned.operation_id),
        1_020,
    );
    // SPACE_JOIN_POLICY_SET has no reference to conflict on either, so both
    // candidates are admitted and simply overwrite in `reduce_scoped_space`'s
    // canonical operation order -- the greater operation id applies last and
    // therefore wins.
    let winner_policy = if candidate_a.unsigned.operation_id > candidate_b.unsigned.operation_id {
        RoomScopedJoinPolicy::APPROVAL
    } else {
        RoomScopedJoinPolicy::OPEN
    };

    let base = [genesis_op.clone()];
    let mut ops_forward = base.to_vec();
    ops_forward.push(candidate_a.clone());
    ops_forward.push(candidate_b.clone());
    let state_forward = reduce_scoped_space(room, &ops_forward).unwrap();

    let mut ops_reversed = base.to_vec();
    ops_reversed.push(candidate_b.clone());
    ops_reversed.push(candidate_a.clone());
    let state_reversed = reduce_scoped_space(room, &ops_reversed).unwrap();

    assert_eq!(state_forward, state_reversed);
    assert!(state_forward.is_admitted(candidate_a.unsigned.operation_id));
    assert!(state_forward.is_admitted(candidate_b.unsigned.operation_id));
    assert_eq!(state_forward.join_policy(), winner_policy);
}

// ADR 0055 plan slice S27b1, owner decision 26: sealed channel epoch key
// grants, moved into the channel's own operation log beside CHANNEL_KEY_EPOCH.

#[test]
fn channel_key_epoch_sealed_admits_after_epoch_and_access_grant_and_resolves_via_accessor() {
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
    let epoch_id = derive_channel_key_epoch_id(&epoch_body).unwrap();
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
        Some(epoch_op.unsigned.operation_id),
        1_050,
    );
    let grant = sealed_grant(
        epoch_id,
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        MEMBER,
        &member_key,
        MEMBER_MANIFEST,
        member_grant_op.unsigned.operation_id,
        1,
    );
    let sealed_op = channel_key_epoch_sealed_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        epoch_id,
        vec![grant.clone()],
        4,
        Some(member_grant_op.unsigned.operation_id),
        1_060,
    );
    let state = reduce_scoped_space(
        room,
        &[
            genesis_op,
            channel_op,
            epoch_op,
            invite_op,
            accept_op,
            member_grant_op,
            sealed_op.clone(),
        ],
    )
    .unwrap();
    assert!(state.is_admitted(sealed_op.unsigned.operation_id));
    assert_eq!(
        state.channel_epoch_key_grant(epoch_id, member_key.device_id()),
        Some(&grant)
    );
    // No grant was ever sealed to the owner's own device.
    assert!(
        state
            .channel_epoch_key_grant(epoch_id, owner_key.device_id())
            .is_none()
    );
}

#[test]
fn channel_key_epoch_sealed_is_pending_before_epoch_announcement() {
    let owner_key = device(1);
    let member_key = device(2);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
    let channel_op_id = channel_op.unsigned.operation_id;
    let state = reduce_scoped_space(room, &[genesis_op, channel_op]).unwrap();
    assert!(state.channel_key_epoch(channel).is_none());

    // No CHANNEL_KEY_EPOCH has been admitted for this channel at all yet, so
    // this reduction simply has not admitted it -- not a claim that
    // contradicts known evidence -- and must be Pending, never Reject, the
    // same shape `authorize_channel_key_epoch` itself uses for its own
    // "no current epoch, but one was named" case.
    let epoch_id = ChannelKeyEpochId::from_bytes([91; 32]);
    let grant = sealed_grant(
        epoch_id,
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        MEMBER,
        &member_key,
        MEMBER_MANIFEST,
        RoomOperationId::from_bytes([80; 32]),
        1,
    );
    let sealed_op = channel_key_epoch_sealed_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        epoch_id,
        vec![grant],
        2,
        Some(channel_op_id),
        1_020,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &sealed_op),
        ScopedAuthorization::Pending {
            missing: Vec::new(),
        }
    );
}

#[test]
fn channel_key_epoch_sealed_is_pending_before_target_access_grant() {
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
    let epoch_op_id = epoch_op.unsigned.operation_id;
    let epoch_id = derive_channel_key_epoch_id(&epoch_body).unwrap();
    let state = reduce_scoped_space(room, &[genesis_op, channel_op, epoch_op]).unwrap();

    // Names a real, current epoch, but the target's own CHANNEL_ACCESS_GRANTED
    // has not been admitted anywhere in this reduction: genuinely missing
    // evidence, so this is Pending naming the exact reference, the same
    // shape `missing_grant_is_pending_with_exact_reference` already proves
    // for a writer lane's own grant reference.
    let unadmitted_grant_op_id = RoomOperationId::from_bytes([80; 32]);
    let grant = sealed_grant(
        epoch_id,
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        MEMBER,
        &member_key,
        MEMBER_MANIFEST,
        unadmitted_grant_op_id,
        1,
    );
    let sealed_op = channel_key_epoch_sealed_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        epoch_id,
        vec![grant],
        3,
        Some(epoch_op_id),
        1_020,
    );
    let expected_scope = channel_scope(room, channel);
    assert_eq!(
        authorize_scoped_operation(&state, &sealed_op),
        ScopedAuthorization::Pending {
            missing: vec![(expected_scope, unadmitted_grant_op_id)],
        }
    );
}

#[test]
fn channel_key_epoch_sealed_rejects_unknown_channel() {
    let owner_key = device(1);
    let member_key = device(2);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let state = reduce_scoped_space(room, &[genesis_op]).unwrap();

    let unknown_channel = RoomChannelId::from_bytes([250; 32]);
    let epoch_id = ChannelKeyEpochId::from_bytes([91; 32]);
    let grant = sealed_grant(
        epoch_id,
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        MEMBER,
        &member_key,
        MEMBER_MANIFEST,
        RoomOperationId::from_bytes([80; 32]),
        1,
    );
    let sealed_op = channel_key_epoch_sealed_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        unknown_channel,
        epoch_id,
        vec![grant],
        1,
        None,
        1_020,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &sealed_op),
        ScopedAuthorization::Reject(ScopedRejectReason::UnknownChannel)
    );
}

#[test]
fn channel_key_epoch_sealed_rejects_epoch_mismatch() {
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
    let epoch_op_id = epoch_op.unsigned.operation_id;
    let state = reduce_scoped_space(room, &[genesis_op, channel_op, epoch_op]).unwrap();

    // Every grant is internally consistent with `wrong_epoch_id`, so only
    // the reducer's own comparison against the channel's actually recorded
    // current epoch (derived from `epoch_body`) catches the mismatch.
    let wrong_epoch_id = ChannelKeyEpochId::from_bytes([250; 32]);
    let grant = sealed_grant(
        wrong_epoch_id,
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        MEMBER,
        &member_key,
        MEMBER_MANIFEST,
        RoomOperationId::from_bytes([80; 32]),
        1,
    );
    let sealed_op = channel_key_epoch_sealed_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        wrong_epoch_id,
        vec![grant],
        3,
        Some(epoch_op_id),
        1_020,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &sealed_op),
        ScopedAuthorization::Reject(ScopedRejectReason::ChannelKeyEpochMismatch)
    );
}

#[test]
fn channel_key_epoch_sealed_rejects_access_grant_mismatch() {
    let owner_key = device(1);
    let member_key = device(2);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
    let channel_op_id = channel_op.unsigned.operation_id;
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
        Some(channel_op_id),
        1_015,
    );
    let epoch_op_id = epoch_op.unsigned.operation_id;
    let epoch_id = derive_channel_key_epoch_id(&epoch_body).unwrap();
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
        Some(epoch_op_id),
        1_050,
    );
    let member_grant_op_id = member_grant_op.unsigned.operation_id;
    let state = reduce_scoped_space(
        room,
        &[
            genesis_op,
            channel_op,
            epoch_op,
            invite_op,
            accept_op,
            member_grant_op,
        ],
    )
    .unwrap();
    assert_eq!(
        state.channel_access_grant(channel, MEMBER),
        Some(member_grant_op_id)
    );

    // References `channel_op` -- a real, admitted operation, but not
    // MEMBER's channel access grant -- instead of `member_grant_op`: known,
    // present evidence that contradicts the claim, so this is a hard
    // Reject, never Pending.
    let grant = sealed_grant(
        epoch_id,
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        MEMBER,
        &member_key,
        MEMBER_MANIFEST,
        channel_op_id,
        1,
    );
    let sealed_op = channel_key_epoch_sealed_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        epoch_id,
        vec![grant],
        4,
        Some(member_grant_op_id),
        1_060,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &sealed_op),
        ScopedAuthorization::Reject(ScopedRejectReason::ChannelKeyEpochSealedAccessMismatch)
    );
}

#[test]
fn channel_key_epoch_sealed_requires_manage_channels() {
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
    let epoch_op_id = epoch_op.unsigned.operation_id;
    let epoch_id = derive_channel_key_epoch_id(&epoch_body).unwrap();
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
        Some(epoch_op_id),
        1_050,
    );
    let member_grant_op_id = member_grant_op.unsigned.operation_id;
    let state = reduce_scoped_space(
        room,
        &[
            genesis_op,
            channel_op,
            epoch_op,
            invite_op,
            accept_op,
            member_grant_op,
        ],
    )
    .unwrap();
    assert!(
        !state
            .permission_of(MEMBER)
            .unwrap()
            .contains(RoomPermissions::MANAGE_CHANNELS)
    );

    // MEMBER seals its own device's key to itself: the grantor/author
    // binding is satisfied (both MEMBER) and the referenced access grant
    // resolves correctly, so only the missing manage_channels permission
    // refuses this.
    let member_self_grant = sealed_grant(
        epoch_id,
        &member_key,
        MEMBER,
        MEMBER_MANIFEST,
        MEMBER,
        &member_key,
        MEMBER_MANIFEST,
        member_grant_op_id,
        1,
    );
    let member_attempt = channel_key_epoch_sealed_operation(
        &member_key,
        MEMBER,
        MEMBER_MANIFEST,
        room,
        channel,
        epoch_id,
        vec![member_self_grant],
        1,
        None,
        1_055,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &member_attempt),
        ScopedAuthorization::Reject(ScopedRejectReason::ChannelKeyEpochSealedPermissionDenied)
    );

    // OWNER holds every assignable bit, including manage_channels: admitted.
    let owner_grant = sealed_grant(
        epoch_id,
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        MEMBER,
        &member_key,
        MEMBER_MANIFEST,
        member_grant_op_id,
        2,
    );
    let owner_attempt = channel_key_epoch_sealed_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        epoch_id,
        vec![owner_grant],
        4,
        Some(member_grant_op_id),
        1_055,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &owner_attempt),
        ScopedAuthorization::Admit
    );
}

#[test]
fn channel_key_epoch_sealed_rejects_grantor_author_binding_mismatch() {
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
    let epoch_op_id = epoch_op.unsigned.operation_id;
    let epoch_id = derive_channel_key_epoch_id(&epoch_body).unwrap();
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
        Some(epoch_op_id),
        1_050,
    );
    let member_grant_op_id = member_grant_op.unsigned.operation_id;
    let state = reduce_scoped_space(
        room,
        &[
            genesis_op,
            channel_op,
            epoch_op,
            invite_op,
            accept_op,
            member_grant_op,
        ],
    )
    .unwrap();

    // The grant's own grantor is MEMBER, but the enclosing operation is
    // authored by OWNER: `validate_channel_key_epoch_sealed_context` binds
    // every grant's grantor to the operation's own author, so this fails
    // context validation before permission is ever considered.
    let mismatched_grantor_grant = sealed_grant(
        epoch_id,
        &member_key,
        MEMBER,
        MEMBER_MANIFEST,
        MEMBER,
        &member_key,
        MEMBER_MANIFEST,
        member_grant_op_id,
        1,
    );
    let sealed_op = channel_key_epoch_sealed_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        epoch_id,
        vec![mismatched_grantor_grant],
        4,
        Some(member_grant_op_id),
        1_060,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &sealed_op),
        ScopedAuthorization::Reject(ScopedRejectReason::InvalidChannelKeyEpochSealedContext)
    );
}

#[test]
fn concurrent_channel_key_epoch_sealed_grants_keep_smaller_operation_id() {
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
    let epoch_op_id = epoch_op.unsigned.operation_id;
    let epoch_id = derive_channel_key_epoch_id(&epoch_body).unwrap();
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
        Some(epoch_op_id),
        1_050,
    );
    let member_grant_op_id = member_grant_op.unsigned.operation_id;

    // Two independent sealed operations, both claiming author_seq 4 and both
    // naming `member_grant_op` as their predecessor: a genuine concurrent
    // fork, exactly as `concurrent_join_policy_sets_fold_deterministically_
    // under_every_permutation` forks two writes of the same field.
    // CHANNEL_KEY_EPOCH_SEALED has no "already sealed" guard the way
    // CHANNEL_ACCESS_GRANTED does, so both are independently admitted;
    // `grant_sequence` (1 vs 2) is the only thing that differs between the
    // two candidates' grants, letting this test tell which one the reducer
    // actually kept.
    let candidate_a = channel_key_epoch_sealed_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        epoch_id,
        vec![sealed_grant(
            epoch_id,
            &owner_key,
            OWNER,
            OWNER_MANIFEST,
            MEMBER,
            &member_key,
            MEMBER_MANIFEST,
            member_grant_op_id,
            1,
        )],
        4,
        Some(member_grant_op_id),
        1_060,
    );
    let candidate_b = channel_key_epoch_sealed_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        epoch_id,
        vec![sealed_grant(
            epoch_id,
            &owner_key,
            OWNER,
            OWNER_MANIFEST,
            MEMBER,
            &member_key,
            MEMBER_MANIFEST,
            member_grant_op_id,
            2,
        )],
        4,
        Some(member_grant_op_id),
        1_060,
    );
    let winner_sequence = if candidate_a.unsigned.operation_id < candidate_b.unsigned.operation_id {
        1
    } else {
        2
    };

    let base = [
        genesis_op.clone(),
        channel_op.clone(),
        epoch_op.clone(),
        invite_op.clone(),
        accept_op.clone(),
        member_grant_op.clone(),
    ];
    let mut ops_forward = base.to_vec();
    ops_forward.push(candidate_a.clone());
    ops_forward.push(candidate_b.clone());
    let state_forward = reduce_scoped_space(room, &ops_forward).unwrap();

    let mut ops_reversed = base.to_vec();
    ops_reversed.push(candidate_b.clone());
    ops_reversed.push(candidate_a.clone());
    let state_reversed = reduce_scoped_space(room, &ops_reversed).unwrap();

    assert_eq!(state_forward, state_reversed);
    assert!(state_forward.is_admitted(candidate_a.unsigned.operation_id));
    assert!(state_forward.is_admitted(candidate_b.unsigned.operation_id));
    let winner = state_forward
        .channel_epoch_key_grant(epoch_id, member_key.device_id())
        .unwrap();
    assert_eq!(winner.unsigned.aad.grant_sequence, winner_sequence);
}

// ADR 0055 plan slice S28b: order-independent message folds, and the
// incremental extension they make exact.

/// Two edits of one message by two devices of its author -- concurrent,
/// neither depending on the other -- resolve to the edit with the greatest
/// `(created_at_ms, operation_id)` whatever order they fold in: the later
/// clock wins, and an equal clock falls back to the greater operation id.
#[test]
fn concurrent_edits_resolve_to_the_greatest_created_at_then_operation_id() {
    let world = build_world();
    let owner_second_device = device(9);
    let owner_message_id = world.owner_message.unsigned.operation_id;
    let owner_message_identity = RoomScopedMessageIdBody {
        version: WireVersion::new(),
        room_id: world.room,
        channel_id: world.channel,
        author_account_id: OWNER,
        nonce: [61; 32],
    };
    for (first_at_ms, second_at_ms) in [(1_090, 1_095), (1_095, 1_090), (1_090, 1_090)] {
        let first_edit = message_edit_operation(
            &world.owner_key,
            OWNER,
            OWNER_MANIFEST,
            world.room,
            world.channel,
            world.owner_grant_op.unsigned.operation_id,
            3,
            Some(owner_message_id),
            owner_message_identity,
            owner_message_id,
            [71; 32],
            first_at_ms,
        );
        let second_edit = message_edit_operation(
            &owner_second_device,
            OWNER,
            OWNER_MANIFEST,
            world.room,
            world.channel,
            world.owner_grant_op.unsigned.operation_id,
            1,
            None,
            owner_message_identity,
            owner_message_id,
            [72; 32],
            second_at_ms,
        );
        let winner = [&first_edit, &second_edit]
            .into_iter()
            .max_by_key(|edit| {
                (
                    edit.unsigned.id_body.created_at_ms,
                    edit.unsigned.operation_id,
                )
            })
            .unwrap()
            .unsigned
            .operation_id;

        let mut ops = world.operations();
        ops.push(first_edit.clone());
        ops.push(second_edit.clone());
        let state = reduce_scoped_space(world.room, &ops).unwrap();
        assert!(state.is_admitted(first_edit.unsigned.operation_id));
        assert!(state.is_admitted(second_edit.unsigned.operation_id));
        assert_eq!(state.message_edit(owner_message_id), Some(winner));

        ops.reverse();
        assert_eq!(reduce_scoped_space(world.room, &ops).unwrap(), state);
    }
}

/// A second `OPENED` for a device lane that is already open -- here forked
/// at `author_seq` 1 beside the first, so the two are concurrent -- is an
/// idempotent admission: both opens are admitted and the lane is recorded
/// once, whichever folds first.
#[test]
fn reopening_an_open_writer_lane_is_an_idempotent_admission() {
    let world = build_world();
    let owner_grant_id = world.owner_grant_op.unsigned.operation_id;
    let reopen = opened_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        owner_grant_id,
        1,
        None,
        [53; 32],
        1_061,
    );
    let base_state = reduce_scoped_space(world.room, &world.operations()).unwrap();
    assert_eq!(
        authorize_scoped_operation(&base_state, &reopen),
        ScopedAuthorization::Admit
    );

    let mut ops = world.operations();
    ops.push(reopen.clone());
    let state = reduce_scoped_space(world.room, &ops).unwrap();
    assert!(state.is_admitted(world.owner_open.unsigned.operation_id));
    assert!(state.is_admitted(reopen.unsigned.operation_id));
    let owner_lane = (world.owner_key.device_id(), world.owner_key.generation());
    let devices = state
        .writer_lane_devices(world.channel, OWNER, owner_grant_id)
        .unwrap();
    assert_eq!(devices.len(), 1);
    assert!(devices.contains(&owner_lane));

    ops.reverse();
    assert_eq!(reduce_scoped_space(world.room, &ops).unwrap(), state);
}

/// [`extend_scoped_space`] declines (`Ok(None)`) every delta it could not
/// fold exactly -- a governance operation, an operation already admitted,
/// or any delta at all while the previous reduction still holds an
/// unadmitted governance operation -- and fails like a full fold on another
/// room's operation. An empty delta leaves a reduction as it was.
#[test]
fn extension_declines_what_it_cannot_fold_exactly() {
    let world = build_world();
    let all = world.operations();
    let without = |excluded: &SignedRoomScopedOperation| -> Vec<SignedRoomScopedOperation> {
        all.iter()
            .filter(|operation| operation.unsigned.operation_id != excluded.unsigned.operation_id)
            .cloned()
            .collect()
    };
    let owner_edit = message_edit_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        world.owner_grant_op.unsigned.operation_id,
        3,
        Some(world.owner_message.unsigned.operation_id),
        RoomScopedMessageIdBody {
            version: WireVersion::new(),
            room_id: world.room,
            channel_id: world.channel,
            author_account_id: OWNER,
            nonce: [61; 32],
        },
        world.owner_message.unsigned.operation_id,
        [71; 32],
        1_090,
    );

    let full = reduce_scoped_space_extensible(world.room, &all).unwrap();
    assert_eq!(extend_scoped_space(&full, &[]).unwrap(), Some(full.clone()));
    assert!(
        extend_scoped_space(&full, std::slice::from_ref(&owner_edit))
            .unwrap()
            .is_some()
    );

    let before_placement =
        reduce_scoped_space_extensible(world.room, &without(&world.placement_op)).unwrap();
    assert_eq!(
        extend_scoped_space(&before_placement, std::slice::from_ref(&world.placement_op)).unwrap(),
        None
    );

    assert_eq!(
        extend_scoped_space(&full, std::slice::from_ref(&world.owner_message)).unwrap(),
        None
    );

    // Without MEMBER's acceptance, MEMBER's channel access grant waits.
    let without_acceptance =
        reduce_scoped_space_extensible(world.room, &without(&world.accept_op)).unwrap();
    assert!(
        !without_acceptance
            .state()
            .is_admitted(world.member_grant_op.unsigned.operation_id)
    );
    assert_eq!(
        extend_scoped_space(&without_acceptance, std::slice::from_ref(&owner_edit)).unwrap(),
        None
    );

    let (other_room_genesis, _) = genesis_operation(&world.owner_key, [8; 32]);
    assert_eq!(
        extend_scoped_space(&full, &[other_room_genesis]),
        Err(ScopedSpaceError::WrongRoom)
    );
}

/// Seeds the property test below runs, and the random message-kind steps it
/// generates for each.
const PROPERTY_SEEDS: u64 = 48;
const PROPERTY_STEPS: usize = 36;

/// SplitMix64: a tiny seeded generator, so the property test needs no new
/// dependency and a failing seed replays exactly.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        value ^ (value >> 31)
    }

    /// A value in `0..bound`; `bound` must be nonzero.
    fn below(&mut self, bound: usize) -> usize {
        (self.next_u64() % bound as u64) as usize
    }
}

/// One device writing into its account's writer lane in the property test:
/// the key that signs its operations, the account and channel access grant
/// it writes under, and its own chain's head once the fixed governance is
/// folded (`Some` only for a device whose `OPENED` is part of it).
struct PropertyDevice {
    key: DeviceKeyBundle,
    account: AccountId,
    manifest: ManifestId,
    grant: RoomOperationId,
    opened: Option<(u64, RoomOperationId)>,
}

/// The property test's fixed governance: OWNER's Space with MEMBER and
/// THIRD accepted, one channel all three can access, and one opened writer
/// lane per account. OWNER and MEMBER each have a second device with no
/// operation yet, whose first `OPENED`, if any, arrives with the random
/// history instead.
struct PropertySpace {
    room: RoomId,
    channel: RoomChannelId,
    governance: Vec<SignedRoomScopedOperation>,
    devices: Vec<PropertyDevice>,
}

fn build_property_space() -> PropertySpace {
    let owner_key = device(1);
    let member_key = device(2);
    let third_key = device(3);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let genesis_id = genesis_op.unsigned.operation_id;
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
    let owner_grant_op = grant_operation(
        &owner_key,
        room,
        channel,
        OWNER,
        genesis_id,
        2,
        Some(channel_op.unsigned.operation_id),
        1_020,
    );
    let member_invite_op =
        invite_created_operation(&owner_key, room, 2, Some(genesis_id), [21; 32], 1_030);
    let member_request = join_request(
        &member_key,
        room,
        member_invite_op.unsigned.operation_id,
        [31; 32],
        1_035,
    );
    let member_accept_op = acceptance_operation(
        &member_key,
        room,
        member_invite_op.unsigned.operation_id,
        member_request,
        1_040,
    );
    let third_invite_op = invite_created_operation_for(
        &owner_key,
        room,
        THIRD,
        3,
        Some(member_invite_op.unsigned.operation_id),
        [22; 32],
        1_045,
    );
    let third_request = join_request_for(
        &third_key,
        room,
        third_invite_op.unsigned.operation_id,
        THIRD,
        THIRD_MANIFEST,
        [32; 32],
        1_047,
    );
    let third_accept_op = acceptance_operation_for(
        &third_key,
        room,
        third_invite_op.unsigned.operation_id,
        THIRD,
        THIRD_MANIFEST,
        third_request,
        1_050,
    );
    let member_grant_op = grant_operation(
        &owner_key,
        room,
        channel,
        MEMBER,
        member_accept_op.unsigned.operation_id,
        3,
        Some(owner_grant_op.unsigned.operation_id),
        1_055,
    );
    let third_grant_op = grant_operation(
        &owner_key,
        room,
        channel,
        THIRD,
        third_accept_op.unsigned.operation_id,
        4,
        Some(member_grant_op.unsigned.operation_id),
        1_060,
    );
    let owner_grant = owner_grant_op.unsigned.operation_id;
    let member_grant = member_grant_op.unsigned.operation_id;
    let third_grant = third_grant_op.unsigned.operation_id;
    let mut governance = vec![
        genesis_op,
        channel_op,
        owner_grant_op,
        member_invite_op,
        member_accept_op,
        third_invite_op,
        third_accept_op,
        member_grant_op,
        third_grant_op,
    ];

    let mut devices = Vec::new();
    let first_devices = [
        (owner_key, OWNER, OWNER_MANIFEST, owner_grant),
        (member_key, MEMBER, MEMBER_MANIFEST, member_grant),
        (third_key, THIRD, THIRD_MANIFEST, third_grant),
    ];
    for (index, (key, account, manifest, grant)) in first_devices.into_iter().enumerate() {
        let marker = 51 + index as u8;
        let opened = opened_operation(
            &key,
            account,
            manifest,
            room,
            channel,
            grant,
            1,
            None,
            [marker; 32],
            1_070 + u64::from(marker),
        );
        devices.push(PropertyDevice {
            key,
            account,
            manifest,
            grant,
            opened: Some((1, opened.unsigned.operation_id)),
        });
        governance.push(opened);
    }
    devices.push(PropertyDevice {
        key: device(21),
        account: OWNER,
        manifest: OWNER_MANIFEST,
        grant: owner_grant,
        opened: None,
    });
    devices.push(PropertyDevice {
        key: device(22),
        account: MEMBER,
        manifest: MEMBER_MANIFEST,
        grant: member_grant,
        opened: None,
    });
    PropertySpace {
        room,
        channel,
        governance,
        devices,
    }
}

/// What one step of the property test's random history authors.
#[derive(Clone, Copy)]
enum PropertyAction {
    Open,
    Create,
    Attach,
    /// An edit of this message by one of its author's own devices.
    Edit(usize),
    /// A tombstone for this message, by any member.
    Delete(usize),
    /// An edit of this message claiming the editing account as its author,
    /// which binds the create it names only if that account wrote it.
    ForeignEdit(usize),
}

/// One message create a later step can edit or delete.
struct PropertyMessage {
    create_operation_id: RoomOperationId,
    identity: RoomScopedMessageIdBody,
}

/// A 32-byte nonce unique to one (seed, step) pair and never all-zero, as
/// every nonce these fixtures carry must be.
fn property_nonce(seed: u64, step: usize) -> [u8; 32] {
    let mut nonce = [0xA5; 32];
    nonce[..8].copy_from_slice(&seed.to_le_bytes());
    nonce[8..16].copy_from_slice(&(step as u64).to_le_bytes());
    nonce
}

/// [`PROPERTY_STEPS`] random message-kind operations over `space`'s fixed
/// governance, each continuing its own device's chain: writer lane opens
/// (including a second open of a lane already open), creates, attachments,
/// edits by either of the author's devices (so two devices edit one message
/// concurrently), tombstones by any member (double deletes, and deletes of
/// someone else's message with and without permission), edits after a
/// delete, and edits by a non-author, which are rejected. Timestamps never
/// decrease from one step to the next -- nothing is older than what it
/// depends on -- and two consecutive steps share one, so equal
/// `created_at_ms` ties occur. A refused operation continues its device's
/// chain only half the time; otherwise the device forks from its last
/// operation rather than leave everything after it pending.
fn random_message_history(space: &PropertySpace, seed: u64) -> Vec<SignedRoomScopedOperation> {
    let mut rng = SplitMix64(seed);
    let mut chains: Vec<Option<(u64, RoomOperationId)>> =
        space.devices.iter().map(|lane| lane.opened).collect();
    let mut messages: Vec<PropertyMessage> = Vec::new();
    let mut history: Vec<SignedRoomScopedOperation> = Vec::with_capacity(PROPERTY_STEPS);
    for step in 0..PROPERTY_STEPS {
        let index = rng.below(space.devices.len());
        let lane = &space.devices[index];
        let (author_seq, previous) = match chains[index] {
            Some((author_seq, operation_id)) => (author_seq + 1, Some(operation_id)),
            None => (1, None),
        };
        let created_at_ms = 2_000 + step as u64 / 2;
        let nonce = property_nonce(seed, step);
        let own_messages: Vec<usize> = messages
            .iter()
            .enumerate()
            .filter(|(_, message)| message.identity.author_account_id == lane.account)
            .map(|(position, _)| position)
            .collect();
        let action = match rng.below(12) {
            0 => PropertyAction::Open,
            1 => PropertyAction::Attach,
            2..=4 if !own_messages.is_empty() => {
                PropertyAction::Edit(own_messages[rng.below(own_messages.len())])
            }
            5..=7 if !messages.is_empty() => PropertyAction::Delete(rng.below(messages.len())),
            8 if !messages.is_empty() => PropertyAction::ForeignEdit(rng.below(messages.len())),
            _ => PropertyAction::Create,
        };
        let refused = match action {
            PropertyAction::Delete(target) => {
                lane.account != OWNER && messages[target].identity.author_account_id != lane.account
            }
            PropertyAction::ForeignEdit(target) => {
                messages[target].identity.author_account_id != lane.account
            }
            _ => false,
        };
        let operation = match action {
            PropertyAction::Open => opened_operation(
                &lane.key,
                lane.account,
                lane.manifest,
                space.room,
                space.channel,
                lane.grant,
                author_seq,
                previous,
                nonce,
                created_at_ms,
            ),
            PropertyAction::Create => {
                let operation = message_operation(
                    &lane.key,
                    lane.account,
                    lane.manifest,
                    space.room,
                    space.channel,
                    lane.grant,
                    author_seq,
                    previous,
                    nonce,
                    created_at_ms,
                );
                messages.push(PropertyMessage {
                    create_operation_id: operation.unsigned.operation_id,
                    identity: RoomScopedMessageIdBody {
                        version: WireVersion::new(),
                        room_id: space.room,
                        channel_id: space.channel,
                        author_account_id: lane.account,
                        nonce,
                    },
                });
                operation
            }
            PropertyAction::Attach => attachment_operation(
                &lane.key,
                lane.account,
                lane.manifest,
                space.room,
                space.channel,
                lane.grant,
                author_seq,
                previous,
                nonce,
                created_at_ms,
            ),
            PropertyAction::Edit(target) => message_edit_operation(
                &lane.key,
                lane.account,
                lane.manifest,
                space.room,
                space.channel,
                lane.grant,
                author_seq,
                previous,
                messages[target].identity,
                messages[target].create_operation_id,
                nonce,
                created_at_ms,
            ),
            PropertyAction::Delete(target) => tombstone_operation(
                &lane.key,
                lane.account,
                lane.manifest,
                space.room,
                space.channel,
                lane.grant,
                author_seq,
                previous,
                messages[target].identity,
                messages[target].create_operation_id,
                created_at_ms,
            ),
            PropertyAction::ForeignEdit(target) => message_edit_operation(
                &lane.key,
                lane.account,
                lane.manifest,
                space.room,
                space.channel,
                lane.grant,
                author_seq,
                previous,
                RoomScopedMessageIdBody {
                    author_account_id: lane.account,
                    ..messages[target].identity
                },
                messages[target].create_operation_id,
                nonce,
                created_at_ms,
            ),
        };
        if !refused || rng.below(2) == 0 {
            chains[index] = Some((author_seq, operation.unsigned.operation_id));
        }
        // A refused tombstone repeated from the same fork point on the same
        // clock tick is byte-identical to the first; keep one copy.
        let operation_id = operation.unsigned.operation_id;
        if !history
            .iter()
            .any(|earlier| earlier.unsigned.operation_id == operation_id)
        {
            history.push(operation);
        }
    }
    history
}

/// Asserts that extending the reduction of `space`'s governance plus
/// `prefix` by `delta` equals `full`, the reduction of everything at once.
fn assert_extends_to(
    space: &PropertySpace,
    prefix: &[SignedRoomScopedOperation],
    delta: &[SignedRoomScopedOperation],
    full: &ScopedSpaceReduction,
    context: &str,
) {
    let mut prefix_operations = space.governance.clone();
    prefix_operations.extend_from_slice(prefix);
    let previous = reduce_scoped_space_extensible(space.room, &prefix_operations).unwrap();
    let extended = extend_scoped_space(&previous, delta)
        .unwrap()
        .unwrap_or_else(|| panic!("{context}: a message-kind delta extends"));
    assert_eq!(&extended, full, "{context}");
}

/// The property [`extend_scoped_space`] promises, over random message-kind
/// histories: extending the reduction of any prefix by the rest equals
/// reducing everything at once -- the whole state, every unadmitted
/// operation and every rejection alike -- however the history is split: at
/// a random point; as a random subset, so prefix operations depend on delta
/// operations and delta operations sort before prefix ones in canonical
/// order; with only the smallest operation id arriving last; and as a chain
/// of extensions, the reduced-state cache's own shape.
#[test]
fn extension_equals_a_full_reduction_for_random_message_histories() {
    let space = build_property_space();
    let mut saw_edited_and_deleted_message = false;
    let mut saw_rejection = false;
    for seed in 1..=PROPERTY_SEEDS {
        let history = random_message_history(&space, seed);
        let mut all = space.governance.clone();
        all.extend_from_slice(&history);
        let full = reduce_scoped_space_extensible(space.room, &all).unwrap();

        let mut reversed = all.clone();
        reversed.reverse();
        assert_eq!(
            reduce_scoped_space_extensible(space.room, &reversed).unwrap(),
            full,
            "seed {seed}: reversed input"
        );

        let mut rng = SplitMix64(seed.wrapping_mul(0x2545_F491_4F6C_DD1D));
        let split = rng.below(history.len() + 1);
        assert_extends_to(
            &space,
            &history[..split],
            &history[split..],
            &full,
            &format!("seed {seed}: suffix from step {split}"),
        );

        let (prefix, delta): (Vec<_>, Vec<_>) =
            history.iter().cloned().partition(|_| rng.below(2) == 0);
        assert_extends_to(
            &space,
            &prefix,
            &delta,
            &full,
            &format!("seed {seed}: random subset"),
        );

        if let Some(smallest) = history
            .iter()
            .min_by_key(|operation| operation.unsigned.operation_id)
        {
            let smallest_id = smallest.unsigned.operation_id;
            let rest: Vec<SignedRoomScopedOperation> = history
                .iter()
                .filter(|operation| operation.unsigned.operation_id != smallest_id)
                .cloned()
                .collect();
            assert_extends_to(
                &space,
                &rest,
                std::slice::from_ref(smallest),
                &full,
                &format!("seed {seed}: smallest id last"),
            );
        }

        let mut chunks: [Vec<SignedRoomScopedOperation>; 3] = Default::default();
        for operation in &history {
            chunks[rng.below(3)].push(operation.clone());
        }
        let mut folded = space.governance.clone();
        folded.extend_from_slice(&chunks[0]);
        let mut reduction = reduce_scoped_space_extensible(space.room, &folded).unwrap();
        for (position, chunk) in chunks.iter().enumerate().skip(1) {
            reduction = extend_scoped_space(&reduction, chunk)
                .unwrap()
                .unwrap_or_else(|| panic!("seed {seed}: chunk {position} extends"));
            folded.extend_from_slice(chunk);
            assert_eq!(
                reduction,
                reduce_scoped_space_extensible(space.room, &folded).unwrap(),
                "seed {seed}: chained extension through chunk {position}"
            );
        }

        let state = full.state();
        saw_edited_and_deleted_message |= history.iter().any(|operation| {
            let create_operation_id = operation.unsigned.operation_id;
            state.is_message_deleted(create_operation_id)
                && state.message_edit(create_operation_id).is_some()
        });
        saw_rejection |= history.iter().any(|operation| {
            state
                .rejection_reason(operation.unsigned.operation_id)
                .is_some()
        });
    }
    assert!(
        saw_edited_and_deleted_message,
        "no seed produced a deleted message with an admitted edit"
    );
    assert!(saw_rejection, "no seed produced a rejected operation");
}
