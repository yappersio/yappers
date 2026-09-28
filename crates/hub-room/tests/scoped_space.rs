//! Tests for the scoped Space genesis-generation reducer (ADR 0055, plan
//! slice S3). Fixtures build real signed scoped operations with
//! `DeviceKeyBundle`, following the same patterns as
//! `scoped_log_staging.rs` and the hub-core scoped-control tests.

use std::collections::BTreeSet;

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
        AccountId, ChannelKeyEpochId, CiphertextBlobHash, EncryptionKeyId, IrohEndpointId,
        MailboxInboxId, ManifestId, RoomCategoryId, RoomChannelId, RoomId, RoomOperationId,
    },
    room::RoomName,
    room_category::{RoomCategoryIdBody, derive_room_category_id},
    room_channel::{RoomChannelName, RoomChannelTopic},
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
        ChannelKeyEpochAnnouncementAction, ChannelKeyEpochReasonKind, RoomAdminAppointedAction,
        RoomAdminRemovedAction, RoomCategoryArchivedAction, RoomCategoryCreatedAction,
        RoomCategoryCreatedKind, RoomCategoryUpdatedAction, RoomChannelAccessGrantedAction,
        RoomChannelAccessGrantee, RoomChannelAccessMode, RoomChannelAccessRevokedAction,
        RoomChannelArchivedAction, RoomChannelCreatedAction, RoomChannelCreatedKind,
        RoomChannelPlacementSetAction, RoomChannelType, RoomChannelUpdatedAction,
        RoomDeviceRevokedAction, RoomMessagePinnedAction, RoomMessageUnpinnedAction,
        RoomObservedUnbanAction, RoomRevocationCutoffAction, RoomRoleAssignedAction,
        RoomRoleDefinedAction, RoomRoleDeletedAction, RoomRoleUnassignedAction,
        RoomRoleUpdatedAction, RoomScopedChainCutoff, RoomScopedChainCutoffs,
        RoomScopedControlAction, RoomScopedDenialAction, RoomScopedDenialKind,
        RoomScopedGenesisIdBody, RoomScopedJoinPolicy, RoomScopedSpaceAvatar,
        RoomScopedSpaceAvatarKey, RoomSpaceArchivedAction, RoomSpaceAvatarSetAction,
        RoomSpaceCreatedAction, RoomSpaceCreatedKind, RoomSpaceHistoryPolicySetAction,
        RoomSpaceJoinPolicySetAction, RoomSpaceUpdatedAction, RoomTargetInviteAcceptanceAction,
        RoomTargetInviteAction, RoomTargetInviteCancellationAction, SpaceMailboxRouteAction,
        default_room_target_invite_expiry, derive_room_scoped_room_id,
    },
    room_scoped_governance::{GovernanceHeader, GovernanceRecord},
    room_scoped_operation::{
        RoomScopeProofReference, RoomScopedGrantKind, RoomScopedGrantReference,
        RoomScopedOperationAuthority, RoomScopedOperationIdBody, RoomScopedOperationUnsigned,
        SignedRoomScopedOperation, derive_room_scoped_operation_id,
    },
    room_scoped_writer::{
        RoomScopedSegmentIdBody, RoomScopedWriterActionKind, RoomScopedWriterKeysSealedAction,
        RoomScopedWriterOpenedAction,
    },
    room_target_join::{RoomTargetJoinRequestUnsigned, SignedRoomTargetJoinRequest},
    wire::{
        ContentKeyCiphertext, Ed25519Signature, HpkeEncapsulation, KeyWrapSuite,
        SpaceMailboxIntakeSecret, WireVersion,
    },
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};
use hub_room::{
    ContentNeed, LanePosition, LaneVerdict, ScopedAttachmentOrigin, ScopedAuthorization,
    ScopedChannelHistory, ScopedHistoryAnchor, ScopedRejectReason, ScopedSpaceError,
    ScopedSpaceMailboxRoute, ScopedSpaceReduction, ScopedSpaceRole, ScopedSpaceState,
    ScopedVoiceStanding, authorize_scoped_operation, extend_scoped_space,
    extend_scoped_space_owned, lane_profile, reduce_scoped_space, reduce_scoped_space_extensible,
    retract_unadmitted,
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
/// A channel key epoch id no operation in these tests announces (ADR 0055
/// plan slice S32): what a publication binds when its epoch is beside the
/// point, or is meant never to arrive.
const UNANNOUNCED_EPOCH: ChannelKeyEpochId = ChannelKeyEpochId::from_bytes([250; 32]);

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

/// `account`'s writer lane in `channel` under its membership incarnation
/// `membership` (ADR 0055 plan slice S34b, owner decision 31).
fn writer_scope(
    room: RoomId,
    channel: RoomChannelId,
    account: AccountId,
    membership: RoomOperationId,
) -> RoomScopeIdBody {
    scope(
        RoomScopeKind::WRITER_LANE,
        room,
        Some(channel),
        Some(account),
        Some(membership),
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

/// A writer lane's authority: its membership incarnation, as a public
/// operation (ADR 0055 plan slice S34b, owner decision 31).
fn writer_authority(
    room: RoomId,
    channel: RoomChannelId,
    membership: RoomOperationId,
) -> RoomScopedOperationAuthority {
    RoomScopedOperationAuthority {
        space_proof: proof(space_scope(room)),
        channel_proof: Some(proof(channel_scope(room, channel))),
        authorizing_grant: RoomScopedGrantReference {
            kind: RoomScopedGrantKind::PUBLIC_OPERATION,
            operation_id: Some(membership),
        },
    }
}

/// `control` as a GOVERNANCE operation's body (ADR 0055 plan slice S46m): a
/// governance record with the empty header, which the fold never reads.
fn governance_body(control: &RoomScopedControlAction) -> Vec<u8> {
    encode_canonical_body(&GovernanceRecord {
        header: GovernanceHeader {
            writes: BoundedVec::new(vec![]).unwrap(),
            reads: BoundedVec::new(vec![]).unwrap(),
            authority: BoundedVec::new(vec![]).unwrap(),
        },
        action: control.clone(),
    })
    .unwrap()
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
        governance_body(&control),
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
    typed_channel_created_operation(
        author_key,
        author_account,
        author_manifest,
        room,
        nonce,
        created_at_ms,
        RoomChannelType::TEXT,
    )
}

/// Like [`channel_created_operation`], founding a channel of `channel_type`
/// (plan milestone M12).
fn typed_channel_created_operation(
    author_key: &DeviceKeyBundle,
    author_account: AccountId,
    author_manifest: ManifestId,
    room: RoomId,
    nonce: [u8; 32],
    created_at_ms: u64,
    channel_type: RoomChannelType,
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
        channel_type,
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
        governance_body(&control),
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
    invite_operation_by(
        owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        target,
        author_seq,
        previous,
        vec![],
        nonce,
        issued_at_ms,
    )
}

/// [`invite_created_operation_for`] issued by any account and naming
/// `causal_parents`: ADR 0055 owner decision 28's tests invite from a
/// member's own chain, and after a denial the invite must follow.
#[allow(clippy::too_many_arguments)]
fn invite_operation_by(
    issuer_key: &DeviceKeyBundle,
    issuer: AccountId,
    issuer_manifest: ManifestId,
    room: RoomId,
    target: AccountId,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    causal_parents: Vec<RoomOperationId>,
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
        issuer_key,
        issuer,
        issuer_manifest,
        author_seq,
        previous,
        causal_parents,
        space_authority(room),
        issued_at_ms,
        RoomOperationKind::GOVERNANCE,
        governance_body(&control),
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
        governance_body(&control),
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
    acceptance_operation_at(
        target_key,
        room,
        invite_operation_id,
        target,
        target_manifest,
        request,
        1,
        None,
        accepted_at_ms,
    )
}

/// [`acceptance_operation_for`] at any position of the target's own
/// Space-scope chain: ADR 0055 owner decision 28's rejoins continue the
/// chain a denied account's device already has.
#[allow(clippy::too_many_arguments)]
fn acceptance_operation_at(
    target_key: &DeviceKeyBundle,
    room: RoomId,
    invite_operation_id: RoomOperationId,
    target: AccountId,
    target_manifest: ManifestId,
    request: SignedRoomTargetJoinRequest,
    author_seq: u64,
    previous: Option<RoomOperationId>,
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
        author_seq,
        previous,
        vec![invite_operation_id],
        space_authority(room),
        accepted_at_ms,
        RoomOperationKind::GOVERNANCE,
        governance_body(&control),
    )
}

/// OWNER's read-write access grant in `channel` to `subject`'s membership
/// incarnation `subject_membership_operation_id` (ADR 0055 plan slice S34c).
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
        grantee: member_grantee(subject, subject_membership_operation_id),
        history: RoomHistoryEntitlement::ALL_RETAINED,
        mode: RoomChannelAccessMode::READ_WRITE,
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
        governance_body(&control),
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
        key_commitment: [13; 32],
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
        governance_body(&control),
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
        governance_body(&control),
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
        governance_body(&control),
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
        governance_body(&control),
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
        governance_body(&control),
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
        governance_body(&control),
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
        governance_body(&control),
    )
}

/// A [`ChannelEpochKeyGrant`] sealing one epoch's key to one device (ADR
/// 0055 plan slice S27b1, owner decision 26), under the target's membership
/// incarnation (plan slice S34b). Signature and HPKE/wrapped-key bytes are
/// fixed dummy nonzero values: this reducer never verifies a grant's own
/// device signature or opens its sealed key, only its shape and AAD
/// selectors -- see `hub_room::scoped_space`'s `authorize_keys_sealed`.
#[allow(clippy::too_many_arguments)]
fn sealed_grant(
    epoch_id: ChannelKeyEpochId,
    grantor_key: &DeviceKeyBundle,
    grantor_account: AccountId,
    grantor_manifest: ManifestId,
    target_account: AccountId,
    target_key: &DeviceKeyBundle,
    target_manifest: ManifestId,
    recipient_membership_operation_id: RoomOperationId,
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
                recipient_membership_operation_id,
                grant_sequence,
            },
            hpke_enc: HpkeEncapsulation::from_bytes([201; 32]),
            wrapped_content_key: ContentKeyCiphertext::from_bytes([202; 48]),
        },
        device_signature: Ed25519Signature::from_bytes([203; 64]),
    }
}

/// A writer-lane `KEYS_SEALED` (ADR 0055 plan slice S46a) carrying `grants`
/// of `epoch_id`, in `author_account`'s lane of `channel` under its
/// incarnation `membership`, at `author_seq` after `previous` in that lane.
#[allow(clippy::too_many_arguments)]
fn keys_sealed_operation(
    author_key: &DeviceKeyBundle,
    author_account: AccountId,
    author_manifest: ManifestId,
    room: RoomId,
    channel: RoomChannelId,
    membership: RoomOperationId,
    epoch_id: ChannelKeyEpochId,
    grants: Vec<ChannelEpochKeyGrant>,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let action = RoomScopedWriterKeysSealedAction {
        version: WireVersion::new(),
        kind: RoomScopedWriterActionKind::KEYS_SEALED,
        epoch_id,
        grants: BoundedVec::new(grants).unwrap(),
    };
    build_operation(
        writer_scope(room, channel, author_account, membership),
        author_key,
        author_account,
        author_manifest,
        author_seq,
        previous,
        vec![],
        writer_authority(room, channel, membership),
        created_at_ms,
        RoomOperationKind::WRITER_LANE_CONTROL,
        encode_canonical_body(&action).unwrap(),
    )
}

fn opened_operation(
    key: &DeviceKeyBundle,
    account: AccountId,
    manifest: ManifestId,
    room: RoomId,
    channel: RoomChannelId,
    membership: RoomOperationId,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    branch_nonce: [u8; 32],
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let lane = RoomScopedWriterLaneIdBody {
        version: WireVersion::new(),
        scope: writer_scope(room, channel, account, membership),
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
        writer_scope(room, channel, account, membership),
        key,
        account,
        manifest,
        author_seq,
        previous,
        vec![],
        writer_authority(room, channel, membership),
        created_at_ms,
        RoomOperationKind::WRITER_LANE_CONTROL,
        encode_canonical_body(&action).unwrap(),
    )
}

/// A `MESSAGE_CREATED` in `account`'s writer lane, bound to the channel key
/// epoch `epoch_id` (ADR 0055 plan slice S32).
#[allow(clippy::too_many_arguments)]
fn message_operation(
    key: &DeviceKeyBundle,
    account: AccountId,
    manifest: ManifestId,
    room: RoomId,
    channel: RoomChannelId,
    membership: RoomOperationId,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    nonce: [u8; 32],
    created_at_ms: u64,
    epoch_id: ChannelKeyEpochId,
) -> SignedRoomScopedOperation {
    let identity = ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: writer_scope(room, channel, account, membership),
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
        epoch_id,
    };
    build_operation(
        writer_scope(room, channel, account, membership),
        key,
        account,
        manifest,
        author_seq,
        previous,
        vec![],
        writer_authority(room, channel, membership),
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
#[allow(clippy::too_many_arguments)]
fn attachment_operation(
    key: &DeviceKeyBundle,
    account: AccountId,
    manifest: ManifestId,
    room: RoomId,
    channel: RoomChannelId,
    membership: RoomOperationId,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    nonce: [u8; 32],
    created_at_ms: u64,
    epoch_id: ChannelKeyEpochId,
) -> SignedRoomScopedOperation {
    let identity = ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: writer_scope(room, channel, account, membership),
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
        epoch_id,
    };
    build_operation(
        writer_scope(room, channel, account, membership),
        key,
        account,
        manifest,
        author_seq,
        previous,
        vec![],
        writer_authority(room, channel, membership),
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
/// one that authored the create. The revision binds `epoch_id`, which need
/// not be its create's (ADR 0055 plan slice S32).
#[allow(clippy::too_many_arguments)]
fn message_edit_operation(
    key: &DeviceKeyBundle,
    account: AccountId,
    manifest: ManifestId,
    room: RoomId,
    channel: RoomChannelId,
    membership: RoomOperationId,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    message: RoomScopedMessageIdBody,
    original_create_operation_id: RoomOperationId,
    object_nonce: [u8; 32],
    created_at_ms: u64,
    epoch_id: ChannelKeyEpochId,
) -> SignedRoomScopedOperation {
    let identity = ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: writer_scope(room, channel, account, membership),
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
        epoch_id,
    };
    build_operation(
        writer_scope(room, channel, account, membership),
        key,
        account,
        manifest,
        author_seq,
        previous,
        vec![],
        writer_authority(room, channel, membership),
        created_at_ms,
        RoomOperationKind::MESSAGE,
        encode_canonical_body(&publication).unwrap(),
    )
}

/// Builds a `MODERATION` operation carrying a channel message tombstone, in
/// the *actor's* own writer lane (`account`/`membership` are the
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
    membership: RoomOperationId,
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
        writer_scope(room, channel, account, membership),
        key,
        account,
        manifest,
        author_seq,
        previous,
        vec![],
        writer_authority(room, channel, membership),
        created_at_ms,
        RoomOperationKind::MODERATION,
        encode_canonical_body(&tombstone).unwrap(),
    )
}

/// One chain cutoff of a denial's subject (ADR 0055 owner decision 28): its
/// writer lane under its membership incarnation `membership` (plan slice
/// S34b), or with `None` its chain in the enclosing scope, for the device
/// `key` signs with. Its tip is a fixed id: the fold judges a chain by
/// sequence alone (ADR 0055 plan slice S46b), and the lane judge's tip
/// checks have their own tests.
fn chain_cutoff(
    membership: Option<RoomOperationId>,
    key: &DeviceKeyBundle,
    author_seq: u64,
) -> RoomScopedChainCutoff {
    RoomScopedChainCutoff {
        writer_membership_operation_id: membership,
        device_id: key.device_id(),
        device_generation: key.generation(),
        author_seq,
        last_operation_id: RoomOperationId::from_bytes([0x7e; 32]),
    }
}

/// `cutoffs` in the ascending chain order the carriers require.
fn sorted_cutoffs(mut cutoffs: Vec<RoomScopedChainCutoff>) -> RoomScopedChainCutoffs {
    cutoffs.sort_by_key(RoomScopedChainCutoff::chain);
    BoundedVec::new(cutoffs).unwrap()
}

/// A Space-scope denial of `subject` (ADR 0055 owner decision 28): a kick
/// (`GRANT_REVOKED`) or leave (`MEMBER_LEFT`, authored by its own subject)
/// ending the incarnation `membership` founded, or a ban (`ACCOUNT_BANNED`,
/// no membership), cutting the subject's Space-scope chains at `cutoffs`.
#[allow(clippy::too_many_arguments)]
fn denial_operation(
    author_key: &DeviceKeyBundle,
    author_account: AccountId,
    author_manifest: ManifestId,
    room: RoomId,
    kind: RoomScopedDenialKind,
    subject: AccountId,
    membership: Option<RoomOperationId>,
    cutoffs: Vec<RoomScopedChainCutoff>,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    causal_parents: Vec<RoomOperationId>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let action = RoomScopedDenialAction {
        version: WireVersion::new(),
        kind,
        subject_account_id: subject,
        grant_operation_id: membership,
        cutoffs: sorted_cutoffs(cutoffs),
    };
    let control = RoomScopedControlAction::denial(&action).unwrap();
    build_operation(
        space_scope(room),
        author_key,
        author_account,
        author_manifest,
        author_seq,
        previous,
        causal_parents,
        space_authority(room),
        created_at_ms,
        RoomOperationKind::GOVERNANCE,
        governance_body(&control),
    )
}

/// An unban of `subject` naming `observed_bans` (ADR 0055 owner decision
/// 28), which must be bans of the subject in its own causal past.
#[allow(clippy::too_many_arguments)]
fn unban_operation(
    author_key: &DeviceKeyBundle,
    author_account: AccountId,
    author_manifest: ManifestId,
    room: RoomId,
    subject: AccountId,
    mut observed_bans: Vec<RoomOperationId>,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    causal_parents: Vec<RoomOperationId>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    observed_bans.sort_unstable();
    let action = RoomObservedUnbanAction {
        version: WireVersion::new(),
        subject_account_id: subject,
        observed_ban_ids: BoundedVec::new(observed_bans).unwrap(),
    };
    let control = RoomScopedControlAction::observed_unban(&action).unwrap();
    build_operation(
        space_scope(room),
        author_key,
        author_account,
        author_manifest,
        author_seq,
        previous,
        causal_parents,
        space_authority(room),
        created_at_ms,
        RoomOperationKind::GOVERNANCE,
        governance_body(&control),
    )
}

/// One channel's cutoff record of the revocation `revocation` for `subject`
/// (ADR 0055 owner decisions 28 and 33) -- a Space one, or since plan slice
/// S34c one of the channel's own access grants -- in that channel's own
/// scope: the subject's channel-authority chains and writer lanes there, cut
/// at `cutoffs`. Its causal parents are the channel scope's own: a channel's
/// operation names no Space-scope one.
#[allow(clippy::too_many_arguments)]
fn revocation_record_operation(
    author_key: &DeviceKeyBundle,
    author_account: AccountId,
    author_manifest: ManifestId,
    room: RoomId,
    channel: RoomChannelId,
    revocation: RoomOperationId,
    subject: AccountId,
    cutoffs: Vec<RoomScopedChainCutoff>,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    causal_parents: Vec<RoomOperationId>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let action = RoomRevocationCutoffAction {
        version: WireVersion::new(),
        revocation_id: revocation,
        subject_account_id: subject,
        cutoffs: sorted_cutoffs(cutoffs),
    };
    let control = RoomScopedControlAction::revocation_cutoff(&action).unwrap();
    build_operation(
        channel_scope(room, channel),
        author_key,
        author_account,
        author_manifest,
        author_seq,
        previous,
        causal_parents,
        channel_grant_authority(room, channel),
        created_at_ms,
        RoomOperationKind::GOVERNANCE,
        governance_body(&control),
    )
}

/// One full, self-consistent world: genesis, a channel and its first key
/// epoch, an invite accepted by a second account, channel access grants for
/// both accounts, one opened writer lane per account -- the lane of its
/// membership incarnation (ADR 0055 plan slice S34b) -- and one message from
/// each, bound to that epoch.
struct World {
    room: RoomId,
    channel: RoomChannelId,
    owner_key: DeviceKeyBundle,
    member_key: DeviceKeyBundle,
    genesis_op: SignedRoomScopedOperation,
    channel_op: SignedRoomScopedOperation,
    epoch_op: SignedRoomScopedOperation,
    epoch_body: ChannelKeyEpochIdBody,
    epoch_id: ChannelKeyEpochId,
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
    build_world_with(member_permissions(0))
}

/// [`build_world`] with `default_member_permissions` as the Space's default
/// member mask: ADR 0055 plan slice S34a judges content against it.
fn build_world_with(default_member_permissions: RoomPermissions) -> World {
    let owner_key = device(1);
    let member_key = device(2);
    let (genesis_op, room) =
        genesis_operation_with_member_permissions(&owner_key, [9; 32], default_member_permissions);
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
    let epoch_body = channel_key_epoch_body(&owner_key, OWNER, room, channel, 1, [91; 32]);
    let epoch_id = derive_channel_key_epoch_id(&epoch_body).unwrap();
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
    // ADR 0055 plan slice S34b: each account writes in the lanes of its
    // membership incarnation -- OWNER's the genesis, MEMBER's its acceptance
    // -- which the access grants above give access to the channel.
    let owner_open = opened_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        genesis_op.unsigned.operation_id,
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
        accept_op.unsigned.operation_id,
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
        genesis_op.unsigned.operation_id,
        2,
        Some(owner_open.unsigned.operation_id),
        [61; 32],
        1_070,
        epoch_id,
    );
    let member_message = message_operation(
        &member_key,
        MEMBER,
        MEMBER_MANIFEST,
        room,
        channel,
        accept_op.unsigned.operation_id,
        2,
        Some(member_open.unsigned.operation_id),
        [62; 32],
        1_075,
        epoch_id,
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
        epoch_id,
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
    /// OWNER's membership incarnation, which its writer lanes belong to (ADR
    /// 0055 plan slice S34b): the Space genesis.
    fn owner_incarnation(&self) -> RoomOperationId {
        self.genesis_op.unsigned.operation_id
    }

    /// MEMBER's membership incarnation, which its writer lanes belong to:
    /// its acceptance.
    fn member_incarnation(&self) -> RoomOperationId {
        self.accept_op.unsigned.operation_id
    }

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
        expected.channel_lane_basis(world.channel, OWNER),
        Some(world.owner_incarnation())
    );
    assert_eq!(
        expected.channel_lane_basis(world.channel, MEMBER),
        Some(world.member_incarnation())
    );
    let owner_lane = (world.owner_key.device_id(), world.owner_key.generation());
    assert!(
        expected
            .writer_lane_devices(world.channel, OWNER, world.owner_incarnation())
            .is_some_and(|devices| devices.contains(&owner_lane))
    );
    let member_lane = (world.member_key.device_id(), world.member_key.generation());
    assert!(
        expected
            .writer_lane_devices(world.channel, MEMBER, world.member_incarnation())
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
        world.owner_incarnation(),
        3,
        Some(world.owner_message.unsigned.operation_id),
        owner_message_identity,
        world.owner_message.unsigned.operation_id,
        [71; 32],
        1_090,
        world.epoch_id,
    );
    let owner_delete_op = tombstone_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        world.owner_incarnation(),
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
        world.owner_incarnation(),
        5,
        Some(owner_delete_op.unsigned.operation_id),
        owner_message_identity,
        world.owner_message.unsigned.operation_id,
        [72; 32],
        1_100,
        world.epoch_id,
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
        world.member_incarnation(),
        3,
        Some(world.member_message.unsigned.operation_id),
        [66; 32],
        1_078,
        world.epoch_id,
    );
    let expected_attachment_origin = ScopedAttachmentOrigin {
        channel_id: world.channel,
        account_id: MEMBER,
        membership_operation_id: world.member_incarnation(),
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
    let owner_incarnation = genesis_op.unsigned.operation_id;
    let state =
        reduce_scoped_space(room, &[genesis_op, channel_op, owner_grant_op.clone()]).unwrap();
    assert!(
        state
            .rejection_reason(owner_grant_op.unsigned.operation_id)
            .is_none()
    );

    // The outsider was never a member or granted access; they forge a
    // message in a lane that names the owner's real, admitted membership
    // incarnation (ADR 0055 plan slice S34b), which is none of theirs.
    let forged = message_operation(
        &outsider_key,
        OUTSIDER,
        OUTSIDER_MANIFEST,
        room,
        channel,
        owner_incarnation,
        1,
        None,
        [55; 32],
        1_030,
        UNANNOUNCED_EPOCH,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &forged),
        ScopedAuthorization::Reject(ScopedRejectReason::WriterMembershipMismatch)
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
        world.owner_incarnation(),
        3,
        Some(world.owner_message.unsigned.operation_id),
        [65; 32],
        1_072,
        world.epoch_id,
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
            membership_operation_id: world.owner_incarnation(),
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
/// forges an `ATTACHMENT` publication in a lane that names the owner's real,
/// admitted membership incarnation. `authorize_attachment` resolves the same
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
    let owner_incarnation = genesis_op.unsigned.operation_id;
    let state = reduce_scoped_space(room, &[genesis_op, channel_op, owner_grant_op]).unwrap();

    let forged = attachment_operation(
        &outsider_key,
        OUTSIDER,
        OUTSIDER_MANIFEST,
        room,
        channel,
        owner_incarnation,
        1,
        None,
        [56; 32],
        1_030,
        UNANNOUNCED_EPOCH,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &forged),
        ScopedAuthorization::Reject(ScopedRejectReason::WriterMembershipMismatch)
    );
    assert_eq!(state.attachment_origin(forged.unsigned.operation_id), None);
}

/// An attachment's own writer-lane predecessor that has not arrived yet is
/// `Pending`, naming the exact missing operation id, never a rejection --
/// `writer_lane_context` resolves cleanly (the incarnation is real and
/// already admitted in this same reduction); it is `validate_direct_dependencies`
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
        world.owner_incarnation(),
        3,
        Some(world.owner_message.unsigned.operation_id),
        [65; 32],
        1_072,
        world.epoch_id,
    );
    let expected_scope = writer_scope(world.room, world.channel, OWNER, world.owner_incarnation());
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
            membership_operation_id: world.owner_incarnation(),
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

/// ADR 0055 plan slice S34b, owner decision 31: a writer lane names its own
/// author's membership incarnation. A real, granted member whose lane names
/// the owner's incarnation, or an admitted operation that founds no
/// incarnation at all -- here the owner's access grant -- is rejected; its
/// own incarnation's lane is admitted.
#[test]
fn writer_lane_under_another_accounts_incarnation_is_rejected() {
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
    let owner_incarnation = genesis_op.unsigned.operation_id;
    let member_incarnation = accept_op.unsigned.operation_id;
    let state = reduce_scoped_space(
        room,
        &[
            genesis_op,
            channel_op,
            owner_grant_op.clone(),
            invite_op,
            accept_op,
            member_grant_op,
        ],
    )
    .unwrap();
    assert_eq!(
        state.channel_lane_basis(channel, MEMBER),
        Some(member_incarnation)
    );

    // The member is a real, granted member, but claims the owner's
    // incarnation, then the owner's access grant, instead of its own.
    for foreign in [owner_incarnation, owner_grant_op.unsigned.operation_id] {
        let bad_open = opened_operation(
            &member_key,
            MEMBER,
            MEMBER_MANIFEST,
            room,
            channel,
            foreign,
            1,
            None,
            [66; 32],
            1_060,
        );
        assert_eq!(
            authorize_scoped_operation(&state, &bad_open),
            ScopedAuthorization::Reject(ScopedRejectReason::WriterMembershipMismatch)
        );
    }
    let open = opened_operation(
        &member_key,
        MEMBER,
        MEMBER_MANIFEST,
        room,
        channel,
        member_incarnation,
        1,
        None,
        [66; 32],
        1_060,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &open),
        ScopedAuthorization::Admit
    );
}

/// A lane naming an incarnation this reduction has not admitted yet waits
/// for it, reported in the Space scope an incarnation lives in (ADR 0055
/// plan slice S34b).
#[test]
fn missing_incarnation_is_pending_with_exact_reference() {
    let owner_key = device(1);
    let member_key = device(2);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
    let state = reduce_scoped_space(room, &[genesis_op, channel_op]).unwrap();

    let unknown_incarnation = RoomOperationId::from_bytes([200; 32]);
    let open = opened_operation(
        &member_key,
        MEMBER,
        MEMBER_MANIFEST,
        room,
        channel,
        unknown_incarnation,
        1,
        None,
        [77; 32],
        1_020,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &open),
        ScopedAuthorization::Pending {
            missing: vec![(space_scope(room), unknown_incarnation)],
        }
    );
}

/// Access is not part of a lane's identity (ADR 0055 plan slice S34b): a
/// member's content in the lane of its own incarnation waits while no access
/// grant names that incarnation in the channel, naming no reference, and is
/// admitted once one is.
#[test]
fn writer_lane_waits_for_access_to_its_channel() {
    let world = build_world();
    let without_grant: Vec<SignedRoomScopedOperation> = world
        .operations()
        .into_iter()
        .filter(|operation| {
            operation.unsigned.operation_id != world.member_grant_op.unsigned.operation_id
                && operation.unsigned.operation_id != world.placement_op.unsigned.operation_id
        })
        .collect();
    let state = reduce_scoped_space(world.room, &without_grant).unwrap();
    assert_eq!(state.channel_lane_basis(world.channel, MEMBER), None);
    assert!(!state.is_admitted(world.member_open.unsigned.operation_id));
    assert_eq!(
        authorize_scoped_operation(&state, &world.member_open),
        ScopedAuthorization::Pending {
            missing: Vec::new(),
        }
    );

    let state = reduce_scoped_space(world.room, &world.operations()).unwrap();
    assert!(state.is_effective(world.member_open.unsigned.operation_id));
    assert!(state.is_effective(world.member_message.unsigned.operation_id));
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
        governance_body(&control),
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
    // Both become ready at once, so canonical order admits the smaller
    // operation id first: the winner.
    let (winner, winner_body, loser, loser_body) =
        if candidate_a.unsigned.operation_id < candidate_b.unsigned.operation_id {
            (
                &candidate_a,
                candidate_a_body,
                &candidate_b,
                candidate_b_body,
            )
        } else {
            (
                &candidate_b,
                candidate_b_body,
                &candidate_a,
                candidate_a_body,
            )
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
    // ADR 0055 plan slice S32: the loser is admitted too and stays
    // resolvable, so what its issuer wrote under it stays readable.
    assert!(state_forward.is_effective(loser.unsigned.operation_id));
    let loser_id = derive_channel_key_epoch_id(&loser_body).unwrap();
    let kept = state_forward
        .channel_key_epoch_by_id(channel, loser_id)
        .unwrap();
    assert_eq!(kept.epoch_id, loser_id);
    assert_eq!(kept.epoch, 2);
    assert_eq!(kept.operation_id, loser.unsigned.operation_id);

    // A rotation that follows the loser still wins on a higher number.
    let successor_body = channel_key_epoch_body(&owner_key, OWNER, room, channel, 3, [94; 32]);
    let successor = channel_key_epoch_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        successor_body,
        ChannelKeyEpochReasonKind::MEMBERSHIP_CHANGED,
        Some(loser_body),
        4,
        Some(loser.unsigned.operation_id),
        1_025,
    );
    ops_forward.push(successor.clone());
    let state = reduce_scoped_space(room, &ops_forward).unwrap();
    let current = state.channel_key_epoch(channel).unwrap();
    assert_eq!(current.epoch_id_body, successor_body);
    assert_eq!(current.epoch, 3);
    assert!(state.channel_key_epoch_by_id(channel, loser_id).is_some());
    ops_forward.reverse();
    assert_eq!(reduce_scoped_space(room, &ops_forward).unwrap(), state);
}

/// ADR 0055 plan slice S32: a channel keeps every epoch it admits, each
/// resolvable by id, and its current one is the highest-numbered; an epoch
/// never resolves under another channel.
#[test]
fn every_admitted_epoch_stays_resolvable_and_the_highest_is_current() {
    let world = build_world();
    let (other_channel_op, other_channel) = channel_created_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        [5; 32],
        1_090,
    );
    let second_body = channel_key_epoch_body(
        &world.owner_key,
        OWNER,
        world.room,
        world.channel,
        2,
        [92; 32],
    );
    let second = channel_key_epoch_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        second_body,
        ChannelKeyEpochReasonKind::MEMBERSHIP_CHANGED,
        Some(world.epoch_body),
        6,
        Some(world.placement_op.unsigned.operation_id),
        1_100,
    );
    let third_body = channel_key_epoch_body(
        &world.owner_key,
        OWNER,
        world.room,
        world.channel,
        3,
        [93; 32],
    );
    let third = channel_key_epoch_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        third_body,
        ChannelKeyEpochReasonKind::ROTATED,
        Some(second_body),
        7,
        Some(second.unsigned.operation_id),
        1_110,
    );
    let ops = world.with(&[&other_channel_op, &second, &third]);
    let state = reduce_scoped_space(world.room, &ops).unwrap();

    let current = state.channel_key_epoch(world.channel).unwrap();
    assert_eq!(current.epoch_id_body, third_body);
    assert_eq!(current.epoch, 3);
    for (body, operation) in [
        (world.epoch_body, &world.epoch_op),
        (second_body, &second),
        (third_body, &third),
    ] {
        let epoch_id = derive_channel_key_epoch_id(&body).unwrap();
        let epoch = state
            .channel_key_epoch_by_id(world.channel, epoch_id)
            .unwrap();
        assert_eq!(epoch.epoch_id, epoch_id);
        assert_eq!(epoch.epoch_id_body, body);
        assert_eq!(epoch.operation_id, operation.unsigned.operation_id);
        assert!(
            state
                .channel_key_epoch_by_id(other_channel, epoch_id)
                .is_none()
        );
    }
    assert!(state.channel_key_epoch(other_channel).is_none());

    // A second announcement of an epoch already admitted is refused.
    let replay = channel_key_epoch_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        third_body,
        ChannelKeyEpochReasonKind::ROTATED,
        Some(second_body),
        8,
        Some(third.unsigned.operation_id),
        1_120,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &replay),
        ScopedAuthorization::Reject(ScopedRejectReason::ChannelKeyEpochAlreadyInitialized)
    );
    let mut reversed = ops;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(world.room, &reversed).unwrap(), state);
}

/// ADR 0055 plan slice S32: a channel object publication binds an admitted
/// epoch of its own channel. Bound to one no admitted announcement names, it
/// waits; bound to another channel's, it is rejected, whatever its kind;
/// bound to an epoch a rotation replaced -- written concurrently with the
/// rotation -- it is admitted like one bound to the current epoch. Content
/// extends a reduction exactly around all of it, while the announcement
/// that releases a waiting publication takes the full fold.
#[test]
fn publications_bind_an_admitted_epoch_of_their_own_channel() {
    let world = build_world();
    let member_incarnation = world.member_incarnation();
    let (other_channel_op, other_channel) = channel_created_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        [5; 32],
        1_090,
    );
    let other_epoch_body = channel_key_epoch_body(
        &world.owner_key,
        OWNER,
        world.room,
        other_channel,
        1,
        [95; 32],
    );
    let other_epoch_op = channel_key_epoch_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        other_channel,
        other_epoch_body,
        ChannelKeyEpochReasonKind::INITIAL,
        None,
        2,
        Some(other_channel_op.unsigned.operation_id),
        1_095,
    );
    let other_epoch_id = derive_channel_key_epoch_id(&other_epoch_body).unwrap();
    let second_body = channel_key_epoch_body(
        &world.owner_key,
        OWNER,
        world.room,
        world.channel,
        2,
        [92; 32],
    );
    let second_id = derive_channel_key_epoch_id(&second_body).unwrap();
    let second = channel_key_epoch_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        second_body,
        ChannelKeyEpochReasonKind::MEMBERSHIP_CHANGED,
        Some(world.epoch_body),
        6,
        Some(world.placement_op.unsigned.operation_id),
        1_100,
    );

    // MEMBER's lane after its first message, under the first epoch --
    // written without having seen the rotation -- and under the second.
    let concurrent = world.member_message_after(&world.member_message, 63, 1_105);
    let rotated = message_operation(
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        world.room,
        world.channel,
        member_incarnation,
        4,
        Some(concurrent.unsigned.operation_id),
        [64; 32],
        1_110,
        second_id,
    );
    let base = world.with(&[&other_channel_op, &other_epoch_op]);
    let before_rotation = reduce_scoped_space_extensible(world.room, &base).unwrap();
    let waiting = extend_scoped_space(&before_rotation, &[concurrent.clone(), rotated.clone()])
        .unwrap()
        .unwrap();
    let waiting_state = waiting.state();
    assert!(waiting_state.is_effective(concurrent.unsigned.operation_id));
    assert!(!waiting_state.is_admitted(rotated.unsigned.operation_id));
    assert_eq!(
        waiting_state.rejection_reason(rotated.unsigned.operation_id),
        None
    );
    assert_eq!(
        authorize_scoped_operation(waiting_state, &rotated),
        ScopedAuthorization::Pending { missing: vec![] }
    );
    assert_eq!(
        extend_scoped_space(&waiting, std::slice::from_ref(&second)).unwrap(),
        None
    );

    let mut with_rotation = base.clone();
    with_rotation.push(second.clone());
    let rotated_base = reduce_scoped_space_extensible(world.room, &with_rotation).unwrap();
    let mut all = with_rotation.clone();
    all.extend([concurrent.clone(), rotated.clone()]);
    let extended = extend_scoped_space(&rotated_base, &[concurrent.clone(), rotated.clone()])
        .unwrap()
        .unwrap();
    assert_eq!(
        extended,
        reduce_scoped_space_extensible(world.room, &all).unwrap()
    );
    let state = reduce_scoped_space(world.room, &all).unwrap();
    assert!(state.is_effective(concurrent.unsigned.operation_id));
    assert!(state.is_effective(rotated.unsigned.operation_id));
    assert_eq!(state.channel_key_epoch(world.channel).unwrap().epoch, 2);

    // Bound to another channel's epoch, or to one never announced.
    let foreign_message = message_operation(
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        world.room,
        world.channel,
        member_incarnation,
        5,
        Some(rotated.unsigned.operation_id),
        [65; 32],
        1_115,
        other_epoch_id,
    );
    let foreign_attachment = attachment_operation(
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        world.room,
        world.channel,
        member_incarnation,
        5,
        Some(rotated.unsigned.operation_id),
        [66; 32],
        1_115,
        other_epoch_id,
    );
    let foreign_edit = message_edit_operation(
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        world.room,
        world.channel,
        member_incarnation,
        5,
        Some(rotated.unsigned.operation_id),
        RoomScopedMessageIdBody {
            version: WireVersion::new(),
            room_id: world.room,
            channel_id: world.channel,
            author_account_id: MEMBER,
            nonce: [62; 32],
        },
        world.member_message.unsigned.operation_id,
        [67; 32],
        1_115,
        other_epoch_id,
    );
    for foreign in [&foreign_message, &foreign_attachment, &foreign_edit] {
        assert_eq!(
            authorize_scoped_operation(&state, foreign),
            ScopedAuthorization::Reject(ScopedRejectReason::ChannelKeyEpochMismatch)
        );
    }
    let unannounced = message_operation(
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        world.room,
        world.channel,
        member_incarnation,
        5,
        Some(rotated.unsigned.operation_id),
        [68; 32],
        1_115,
        UNANNOUNCED_EPOCH,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &unannounced),
        ScopedAuthorization::Pending { missing: vec![] }
    );

    let mut with_foreign = all.clone();
    with_foreign.push(foreign_message.clone());
    let folded = reduce_scoped_space(world.room, &with_foreign).unwrap();
    assert_eq!(
        folded.rejection_reason(foreign_message.unsigned.operation_id),
        Some(&ScopedRejectReason::ChannelKeyEpochMismatch)
    );
    with_foreign.reverse();
    assert_eq!(
        reduce_scoped_space(world.room, &with_foreign).unwrap(),
        folded
    );
}

/// ADR 0055 plan slice S32: sealed keys admit for any admitted epoch of
/// their channel, not only its current one -- so an epoch a rotation
/// replaced can still reach a device that lacks it -- while an epoch of
/// another channel is rejected and one no admitted announcement names
/// leaves the operation pending.
#[test]
fn sealed_keys_admit_for_an_epoch_a_rotation_replaced() {
    let world = build_world();
    let member_incarnation = world.member_incarnation();
    let second_body = channel_key_epoch_body(
        &world.owner_key,
        OWNER,
        world.room,
        world.channel,
        2,
        [92; 32],
    );
    let second = channel_key_epoch_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        second_body,
        ChannelKeyEpochReasonKind::MEMBERSHIP_CHANGED,
        Some(world.epoch_body),
        6,
        Some(world.placement_op.unsigned.operation_id),
        1_100,
    );
    let sealed_first = keys_sealed_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        world.owner_incarnation(),
        world.epoch_id,
        vec![sealed_grant(
            world.epoch_id,
            &world.owner_key,
            OWNER,
            OWNER_MANIFEST,
            MEMBER,
            &world.member_key,
            MEMBER_MANIFEST,
            member_incarnation,
            1,
        )],
        3,
        Some(world.owner_message.unsigned.operation_id),
        1_110,
    );
    let ops = world.with(&[&second, &sealed_first]);
    let state = reduce_scoped_space(world.room, &ops).unwrap();
    assert_eq!(state.channel_key_epoch(world.channel).unwrap().epoch, 2);
    assert!(state.is_effective(sealed_first.unsigned.operation_id));
    let grant = state
        .channel_epoch_key_grant(world.epoch_id, world.member_key.device_id())
        .unwrap();
    assert_eq!(grant.unsigned.aad.target_account_id, MEMBER);
    let sealed: Vec<_> = state.channel_epoch_key_grants(world.epoch_id).collect();
    assert_eq!(sealed, vec![grant]);
    let second_id = derive_channel_key_epoch_id(&second_body).unwrap();
    assert_eq!(state.channel_epoch_key_grants(second_id).count(), 0);

    let (other_channel_op, other_channel) = channel_created_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        [5; 32],
        1_120,
    );
    let other_epoch_body = channel_key_epoch_body(
        &world.owner_key,
        OWNER,
        world.room,
        other_channel,
        1,
        [95; 32],
    );
    let other_epoch_op = channel_key_epoch_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        other_channel,
        other_epoch_body,
        ChannelKeyEpochReasonKind::INITIAL,
        None,
        2,
        Some(other_channel_op.unsigned.operation_id),
        1_125,
    );
    let other_epoch_id = derive_channel_key_epoch_id(&other_epoch_body).unwrap();
    let with_other = {
        let mut operations = ops.clone();
        operations.extend([other_channel_op, other_epoch_op]);
        operations
    };
    let state = reduce_scoped_space(world.room, &with_other).unwrap();
    for (epoch_id, expected) in [
        (
            other_epoch_id,
            ScopedAuthorization::Reject(ScopedRejectReason::ChannelKeyEpochMismatch),
        ),
        (
            UNANNOUNCED_EPOCH,
            ScopedAuthorization::Pending { missing: vec![] },
        ),
    ] {
        let sealed = keys_sealed_operation(
            &world.owner_key,
            OWNER,
            OWNER_MANIFEST,
            world.room,
            world.channel,
            world.owner_incarnation(),
            epoch_id,
            vec![sealed_grant(
                epoch_id,
                &world.owner_key,
                OWNER,
                OWNER_MANIFEST,
                MEMBER,
                &world.member_key,
                MEMBER_MANIFEST,
                member_incarnation,
                2,
            )],
            4,
            Some(sealed_first.unsigned.operation_id),
            1_130,
        );
        assert_eq!(authorize_scoped_operation(&state, &sealed), expected);
    }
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
        governance_body(&control),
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
        world.owner_incarnation(),
        3,
        Some(world.owner_message.unsigned.operation_id),
        owner_message_identity,
        world.owner_message.unsigned.operation_id,
        [71; 32],
        1_090,
        world.epoch_id,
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
        world.owner_incarnation(),
        4,
        Some(first_edit.unsigned.operation_id),
        owner_message_identity,
        world.owner_message.unsigned.operation_id,
        [72; 32],
        1_095,
        world.epoch_id,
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
    let epoch_body = channel_key_epoch_body(&owner_key, OWNER, room, channel, 1, [91; 32]);
    let epoch_id = derive_channel_key_epoch_id(&epoch_body).unwrap();
    let epoch_op = channel_key_epoch_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        epoch_body,
        ChannelKeyEpochReasonKind::INITIAL,
        None,
        4,
        Some(member_grant_op.unsigned.operation_id),
        1_055,
    );
    let owner_message = message_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        genesis_op.unsigned.operation_id,
        1,
        None,
        [61; 32],
        1_060,
        epoch_id,
    );
    let member_incarnation = accept_op.unsigned.operation_id;
    let state = reduce_scoped_space(
        room,
        &[
            genesis_op,
            channel_op,
            owner_grant_op,
            invite_op,
            accept_op,
            member_grant_op,
            epoch_op,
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
        member_incarnation,
        1,
        None,
        member_message_identity,
        owner_message.unsigned.operation_id,
        [97; 32],
        1_070,
        epoch_id,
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
        world.owner_incarnation(),
        1,
        None,
        owner_message_identity,
        world.owner_message.unsigned.operation_id,
        [71; 32],
        1_090,
        world.epoch_id,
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
        world.owner_incarnation(),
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
        world.member_incarnation(),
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
        world.owner_incarnation(),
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
        world.owner_incarnation(),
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
        world.owner_incarnation(),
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
        governance_body(&control),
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

// ADR 0055 plan slice S46a (decision 95): sealed channel epoch keys in the
// sealer's own writer lane, judged as content.

#[test]
fn keys_sealed_admits_after_epoch_and_access_grant_and_resolves_via_accessor() {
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
        accept_op.unsigned.operation_id,
        1,
    );
    let sealed_op = keys_sealed_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        genesis_op.unsigned.operation_id,
        epoch_id,
        vec![grant.clone()],
        1,
        None,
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
fn keys_sealed_is_pending_before_epoch_announcement() {
    let owner_key = device(1);
    let member_key = device(2);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let owner_incarnation = genesis_op.unsigned.operation_id;
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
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
    let sealed_op = keys_sealed_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        owner_incarnation,
        epoch_id,
        vec![grant],
        1,
        None,
        1_020,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &sealed_op),
        ScopedAuthorization::Pending {
            missing: Vec::new(),
        }
    );
}

/// ADR 0055 plan slices S34b and S46a: a sealed key names its target's
/// membership incarnation, and waits for it on its own: the seal is admitted
/// and its grant counts for nobody until that incarnation is known.
#[test]
fn keys_sealed_grant_waits_for_its_target_incarnation() {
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
    let owner_incarnation = genesis_op.unsigned.operation_id;
    let base = vec![genesis_op, channel_op, epoch_op];
    let state = reduce_scoped_space(room, &base).unwrap();

    // Names a real, current epoch, but the target's own membership
    // incarnation has not been admitted anywhere in this reduction: the seal
    // is admitted, and the grant waits on its own.
    let unadmitted_incarnation = RoomOperationId::from_bytes([80; 32]);
    let grant = sealed_grant(
        epoch_id,
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        MEMBER,
        &member_key,
        MEMBER_MANIFEST,
        unadmitted_incarnation,
        1,
    );
    let sealed_op = keys_sealed_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        owner_incarnation,
        epoch_id,
        vec![grant],
        1,
        None,
        1_020,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &sealed_op),
        ScopedAuthorization::Admit
    );
    let mut ops = base;
    ops.push(sealed_op);
    let state = reduce_scoped_space(room, &ops).unwrap();
    assert!(
        state
            .channel_epoch_key_grant(epoch_id, member_key.device_id())
            .is_none()
    );
}

/// A seal is judged as content (ADR 0055 plan slice S46a): in a channel this
/// reduction does not hold, naming an epoch it has not seen, it waits for the
/// announcement exactly as a message would.
#[test]
fn keys_sealed_in_an_unknown_channel_waits_like_content() {
    let owner_key = device(1);
    let member_key = device(2);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let owner_incarnation = genesis_op.unsigned.operation_id;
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
    let sealed_op = keys_sealed_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        unknown_channel,
        owner_incarnation,
        epoch_id,
        vec![grant],
        1,
        None,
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
fn keys_sealed_rejects_epoch_mismatch() {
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
    let (other_channel_op, other_channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [5; 32], 1_011);
    let other_epoch_body =
        channel_key_epoch_body(&owner_key, OWNER, room, other_channel, 1, [95; 32]);
    let other_epoch_op = channel_key_epoch_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        other_channel,
        other_epoch_body,
        ChannelKeyEpochReasonKind::INITIAL,
        None,
        2,
        Some(other_channel_op.unsigned.operation_id),
        1_016,
    );
    let owner_incarnation = genesis_op.unsigned.operation_id;
    let state = reduce_scoped_space(
        room,
        &[
            genesis_op,
            channel_op,
            epoch_op,
            other_channel_op,
            other_epoch_op,
        ],
    )
    .unwrap();

    // Every grant is internally consistent with `wrong_epoch_id`, an epoch
    // this reduction admitted -- for the other channel. Only the reducer's
    // own comparison against the epoch's channel (ADR 0055 plan slice S32)
    // catches the mismatch.
    let wrong_epoch_id = derive_channel_key_epoch_id(&other_epoch_body).unwrap();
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
    let sealed_op = keys_sealed_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        owner_incarnation,
        wrong_epoch_id,
        vec![grant],
        1,
        None,
        1_020,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &sealed_op),
        ScopedAuthorization::Reject(ScopedRejectReason::ChannelKeyEpochMismatch)
    );
}

/// ADR 0055 plan slices S34b and S46a: a sealed key binds its target's
/// membership incarnation. A seal is judged as content, so one naming an
/// operation that founds no incarnation of the target -- another operation,
/// another account's incarnation, or the target's own access grant -- is
/// admitted, but its grant counts for nobody; one naming the target's
/// incarnation counts.
#[test]
fn sealed_keys_bind_the_recipient_incarnation() {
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
    let owner_incarnation = genesis_op.unsigned.operation_id;
    let member_incarnation = accept_op.unsigned.operation_id;
    let mut ops = vec![
        genesis_op,
        channel_op,
        epoch_op,
        invite_op,
        accept_op,
        member_grant_op,
    ];
    let state = reduce_scoped_space(room, &ops).unwrap();
    assert_eq!(
        state.channel_lane_basis(channel, MEMBER),
        Some(member_incarnation)
    );

    let sealed_to_member = |membership: RoomOperationId, author_seq, previous| {
        let grant = sealed_grant(
            epoch_id,
            &owner_key,
            OWNER,
            OWNER_MANIFEST,
            MEMBER,
            &member_key,
            MEMBER_MANIFEST,
            membership,
            1,
        );
        keys_sealed_operation(
            &owner_key,
            OWNER,
            OWNER_MANIFEST,
            room,
            channel,
            owner_incarnation,
            epoch_id,
            vec![grant],
            author_seq,
            previous,
            1_060,
        )
    };
    let foreign = [channel_op_id, owner_incarnation, member_grant_op_id];
    let mut previous = None;
    for (author_seq, foreign) in (1..).zip(foreign) {
        let sealed = sealed_to_member(foreign, author_seq, previous);
        let state = reduce_scoped_space(room, &ops).unwrap();
        assert_eq!(
            authorize_scoped_operation(&state, &sealed),
            ScopedAuthorization::Admit
        );
        previous = Some(sealed.unsigned.operation_id);
        ops.push(sealed);
    }
    let state = reduce_scoped_space(room, &ops).unwrap();
    assert!(
        state
            .channel_epoch_key_grant(epoch_id, member_key.device_id())
            .is_none()
    );
    ops.push(sealed_to_member(member_incarnation, 4, previous));
    let state = reduce_scoped_space(room, &ops).unwrap();
    let kept = state
        .channel_epoch_key_grant(epoch_id, member_key.device_id())
        .unwrap();
    assert_eq!(
        kept.unsigned.aad.recipient_membership_operation_id,
        member_incarnation
    );
}

/// Sealing an epoch key needs access to the channel and no permission bit
/// (ADR 0055 plan slice S34c, owner decision 32): MEMBER, without
/// manage_channels, seals its own device's key once OWNER granted it the
/// channel, and is refused without that grant; OWNER seals in every channel.
#[test]
fn keys_sealed_needs_access_and_no_permission_bit() {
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
    let owner_incarnation = genesis_op.unsigned.operation_id;
    let member_incarnation = accept_op.unsigned.operation_id;
    let ungranted = vec![genesis_op, channel_op, epoch_op, invite_op, accept_op];
    let mut granted = ungranted.clone();
    granted.push(member_grant_op);
    let state = reduce_scoped_space(room, &granted).unwrap();
    assert!(
        !state
            .permission_of(MEMBER)
            .unwrap()
            .contains(RoomPermissions::MANAGE_CHANNELS)
    );

    // MEMBER seals its own device's key to itself: the grantor/author
    // binding is satisfied (both MEMBER) and the referenced incarnation is
    // its own, so only its access to the channel decides.
    let member_self_grant = sealed_grant(
        epoch_id,
        &member_key,
        MEMBER,
        MEMBER_MANIFEST,
        MEMBER,
        &member_key,
        MEMBER_MANIFEST,
        member_incarnation,
        1,
    );
    let member_attempt = keys_sealed_operation(
        &member_key,
        MEMBER,
        MEMBER_MANIFEST,
        room,
        channel,
        member_incarnation,
        epoch_id,
        vec![member_self_grant],
        1,
        None,
        1_055,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &member_attempt),
        ScopedAuthorization::Admit
    );
    // Without the grant, no access source names MEMBER's incarnation yet:
    // like any content, the seal waits for one.
    let without_grant = reduce_scoped_space(room, &ungranted).unwrap();
    assert_eq!(
        authorize_scoped_operation(&without_grant, &member_attempt),
        ScopedAuthorization::Pending {
            missing: Vec::new(),
        }
    );

    // OWNER reads every channel: admitted.
    let owner_grant = sealed_grant(
        epoch_id,
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        MEMBER,
        &member_key,
        MEMBER_MANIFEST,
        member_incarnation,
        2,
    );
    let owner_attempt = keys_sealed_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        owner_incarnation,
        epoch_id,
        vec![owner_grant],
        1,
        None,
        1_055,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &owner_attempt),
        ScopedAuthorization::Admit
    );
}

#[test]
fn keys_sealed_rejects_grantor_author_binding_mismatch() {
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
    let owner_incarnation = genesis_op.unsigned.operation_id;
    let member_incarnation = accept_op.unsigned.operation_id;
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
    // authored by OWNER: `decode_room_scoped_writer_keys_sealed` binds every
    // grant's grantor to the operation's own author, so this fails before
    // the lane is ever judged.
    let mismatched_grantor_grant = sealed_grant(
        epoch_id,
        &member_key,
        MEMBER,
        MEMBER_MANIFEST,
        MEMBER,
        &member_key,
        MEMBER_MANIFEST,
        member_incarnation,
        1,
    );
    let sealed_op = keys_sealed_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        owner_incarnation,
        epoch_id,
        vec![mismatched_grantor_grant],
        1,
        None,
        1_060,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &sealed_op),
        ScopedAuthorization::Reject(ScopedRejectReason::InvalidChannelKeyEpochSealedContext)
    );
}

/// Two seals of one epoch key to one device (ADR 0055 plan slice S46a): the
/// grant of the seal with the smaller operation id counts, whatever order
/// they fold in.
#[test]
fn two_seals_to_one_device_keep_the_smaller_operation_id() {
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
    let owner_incarnation = genesis_op.unsigned.operation_id;
    let member_incarnation = accept_op.unsigned.operation_id;

    // Two seals in OWNER's lane, one after the other. A seal has no "already
    // sealed" guard, so both are admitted; `grant_sequence` (1 vs 2) is the
    // only thing that differs between their grants, letting this test tell
    // which one counts.
    let candidate_a = keys_sealed_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        owner_incarnation,
        epoch_id,
        vec![sealed_grant(
            epoch_id,
            &owner_key,
            OWNER,
            OWNER_MANIFEST,
            MEMBER,
            &member_key,
            MEMBER_MANIFEST,
            member_incarnation,
            1,
        )],
        1,
        None,
        1_060,
    );
    let candidate_b = keys_sealed_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        owner_incarnation,
        epoch_id,
        vec![sealed_grant(
            epoch_id,
            &owner_key,
            OWNER,
            OWNER_MANIFEST,
            MEMBER,
            &member_key,
            MEMBER_MANIFEST,
            member_incarnation,
            2,
        )],
        2,
        Some(candidate_a.unsigned.operation_id),
        1_061,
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
            world.owner_incarnation(),
            3,
            Some(owner_message_id),
            owner_message_identity,
            owner_message_id,
            [71; 32],
            first_at_ms,
            world.epoch_id,
        );
        let second_edit = message_edit_operation(
            &owner_second_device,
            OWNER,
            OWNER_MANIFEST,
            world.room,
            world.channel,
            world.owner_incarnation(),
            1,
            None,
            owner_message_identity,
            owner_message_id,
            [72; 32],
            second_at_ms,
            world.epoch_id,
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
    let owner_incarnation = world.owner_incarnation();
    let reopen = opened_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        owner_incarnation,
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
        .writer_lane_devices(world.channel, OWNER, owner_incarnation)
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
        world.owner_incarnation(),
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
        world.epoch_id,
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
/// the key that signs its operations, the account and membership
/// incarnation it writes under (ADR 0055 plan slice S34b), and its own
/// chain's head once the fixed governance is folded (`Some` only for a
/// device whose `OPENED` is part of it).
struct PropertyDevice {
    key: DeviceKeyBundle,
    account: AccountId,
    manifest: ManifestId,
    membership: RoomOperationId,
    opened: Option<(u64, RoomOperationId)>,
}

/// The property test's fixed governance: OWNER's Space with MEMBER and
/// THIRD accepted, one channel all three can access, its first key epoch,
/// which every publication binds, and one opened writer lane per account.
/// OWNER and MEMBER each have a second device with no operation yet, whose
/// first `OPENED`, if any, arrives with the random history instead.
struct PropertySpace {
    room: RoomId,
    channel: RoomChannelId,
    epoch_id: ChannelKeyEpochId,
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
        5,
        Some(third_grant_op.unsigned.operation_id),
        1_065,
    );
    let member_incarnation = member_accept_op.unsigned.operation_id;
    let third_incarnation = third_accept_op.unsigned.operation_id;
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
        epoch_op,
    ];

    let mut devices = Vec::new();
    let first_devices = [
        (owner_key, OWNER, OWNER_MANIFEST, genesis_id),
        (member_key, MEMBER, MEMBER_MANIFEST, member_incarnation),
        (third_key, THIRD, THIRD_MANIFEST, third_incarnation),
    ];
    for (index, (key, account, manifest, membership)) in first_devices.into_iter().enumerate() {
        let marker = 51 + index as u8;
        let opened = opened_operation(
            &key,
            account,
            manifest,
            room,
            channel,
            membership,
            1,
            None,
            [marker; 32],
            1_070 + u64::from(marker),
        );
        devices.push(PropertyDevice {
            key,
            account,
            manifest,
            membership,
            opened: Some((1, opened.unsigned.operation_id)),
        });
        governance.push(opened);
    }
    devices.push(PropertyDevice {
        key: device(21),
        account: OWNER,
        manifest: OWNER_MANIFEST,
        membership: genesis_id,
        opened: None,
    });
    devices.push(PropertyDevice {
        key: device(22),
        account: MEMBER,
        manifest: MEMBER_MANIFEST,
        membership: member_incarnation,
        opened: None,
    });
    PropertySpace {
        room,
        channel,
        epoch_id: derive_channel_key_epoch_id(&epoch_body).unwrap(),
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
    /// A reaction to this message (ADR 0055 plan slice S42b), which only
    /// OWNER holds `add_reactions` for.
    React(usize),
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
/// delete, edits by a non-author, which are rejected, and reactions to any
/// message, deleted or not, refused but for OWNER's. Timestamps never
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
            9 if !messages.is_empty() => PropertyAction::React(rng.below(messages.len())),
            _ => PropertyAction::Create,
        };
        let refused = match action {
            PropertyAction::Delete(target) => {
                lane.account != OWNER && messages[target].identity.author_account_id != lane.account
            }
            PropertyAction::ForeignEdit(target) => {
                messages[target].identity.author_account_id != lane.account
            }
            PropertyAction::React(_) => lane.account != OWNER,
            _ => false,
        };
        let operation = match action {
            PropertyAction::Open => opened_operation(
                &lane.key,
                lane.account,
                lane.manifest,
                space.room,
                space.channel,
                lane.membership,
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
                    lane.membership,
                    author_seq,
                    previous,
                    nonce,
                    created_at_ms,
                    space.epoch_id,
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
                lane.membership,
                author_seq,
                previous,
                nonce,
                created_at_ms,
                space.epoch_id,
            ),
            PropertyAction::Edit(target) => message_edit_operation(
                &lane.key,
                lane.account,
                lane.manifest,
                space.room,
                space.channel,
                lane.membership,
                author_seq,
                previous,
                messages[target].identity,
                messages[target].create_operation_id,
                nonce,
                created_at_ms,
                space.epoch_id,
            ),
            PropertyAction::Delete(target) => tombstone_operation(
                &lane.key,
                lane.account,
                lane.manifest,
                space.room,
                space.channel,
                lane.membership,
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
                lane.membership,
                author_seq,
                previous,
                RoomScopedMessageIdBody {
                    author_account_id: lane.account,
                    ..messages[target].identity
                },
                messages[target].create_operation_id,
                nonce,
                created_at_ms,
                space.epoch_id,
            ),
            PropertyAction::React(target) => reaction_operation(
                &lane.key,
                lane.account,
                lane.manifest,
                space.room,
                space.channel,
                lane.membership,
                author_seq,
                previous,
                nonce,
                created_at_ms,
                space.epoch_id,
                messages[target].create_operation_id,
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
    let mut saw_reaction = false;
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
        saw_reaction |= history.iter().any(|operation| {
            state
                .reactions(operation.unsigned.operation_id)
                .next()
                .is_some()
        });
    }
    assert!(
        saw_edited_and_deleted_message,
        "no seed produced a deleted message with an admitted edit"
    );
    assert!(saw_rejection, "no seed produced a rejected operation");
    assert!(saw_reaction, "no seed produced an admitted reaction");
}

/// ADR 0055 plan slice P2: a reduction extended by value equals a full
/// reduction whether its state was shared, and so copied, or taken over in
/// place -- and a shared state is left as it was -- and retracting
/// operations a reduction folded without admitting them leaves exactly the
/// reduction of the rest, while an admitted id among them is ignored: the
/// reduced-state cache's own shape for a batch whose candidates did not all
/// admit.
#[test]
fn owned_extension_and_retraction_equal_a_full_reduction_for_random_message_histories() {
    let space = build_property_space();
    let mut saw_retraction = false;
    for seed in 1..=PROPERTY_SEEDS {
        let history = random_message_history(&space, seed);
        let mut all = space.governance.clone();
        all.extend_from_slice(&history);
        let full = reduce_scoped_space_extensible(space.room, &all).unwrap();

        let mut rng = SplitMix64(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let split = rng.below(history.len() + 1);
        let mut prefix = space.governance.clone();
        prefix.extend_from_slice(&history[..split]);
        let previous = reduce_scoped_space_extensible(space.room, &prefix).unwrap();
        let copied = extend_scoped_space_owned(previous.clone(), &history[split..])
            .unwrap()
            .unwrap_or_else(|| panic!("seed {seed}: a message-kind delta extends"));
        assert_eq!(
            copied, full,
            "seed {seed}: copied extension from step {split}"
        );
        assert_eq!(
            previous,
            reduce_scoped_space_extensible(space.room, &prefix).unwrap(),
            "seed {seed}: a shared state is left as it was"
        );
        let in_place = extend_scoped_space_owned(previous, &history[split..])
            .unwrap()
            .unwrap_or_else(|| panic!("seed {seed}: a message-kind delta extends"));
        assert_eq!(
            in_place, full,
            "seed {seed}: in-place extension from step {split}"
        );

        let retracted: BTreeSet<RoomOperationId> = history
            .iter()
            .map(|operation| operation.unsigned.operation_id)
            .filter(|operation_id| !full.state().is_admitted(*operation_id))
            .filter(|_| rng.below(2) == 0)
            .collect();
        saw_retraction |= !retracted.is_empty();
        let rest: Vec<SignedRoomScopedOperation> = all
            .iter()
            .filter(|operation| !retracted.contains(&operation.unsigned.operation_id))
            .cloned()
            .collect();
        let expected = reduce_scoped_space_extensible(space.room, &rest).unwrap();
        let mut operation_ids = retracted;
        if let Some(admitted) = history
            .iter()
            .map(|operation| operation.unsigned.operation_id)
            .find(|operation_id| full.state().is_admitted(*operation_id))
        {
            operation_ids.insert(admitted);
        }
        assert_eq!(
            retract_unadmitted(full, &operation_ids),
            expected,
            "seed {seed}: retraction"
        );
    }
    assert!(saw_retraction, "no seed retracted an unadmitted operation");
}

// ADR 0055 plan slice S31a, owner decision 28: kick, ban, unban and leave,
// and each channel's cutoff record for them.

impl World {
    /// The world's operations followed by `extra`.
    fn with(&self, extra: &[&SignedRoomScopedOperation]) -> Vec<SignedRoomScopedOperation> {
        let mut operations = self.operations();
        operations.extend(extra.iter().copied().cloned());
        operations
    }

    /// OWNER's denial of MEMBER after `previous` in OWNER's Space chain,
    /// naming MEMBER's acceptance -- the scope's other head -- so MEMBER's
    /// Space chain is cut right there.
    fn deny_member(
        &self,
        kind: RoomScopedDenialKind,
        membership: Option<RoomOperationId>,
        previous: &SignedRoomScopedOperation,
        created_at_ms: u64,
    ) -> SignedRoomScopedOperation {
        denial_operation(
            &self.owner_key,
            OWNER,
            OWNER_MANIFEST,
            self.room,
            kind,
            MEMBER,
            membership,
            vec![chain_cutoff(None, &self.member_key, 1)],
            previous.unsigned.id_body.author_seq + 1,
            Some(previous.unsigned.operation_id),
            vec![self.accept_op.unsigned.operation_id],
            created_at_ms,
        )
    }

    /// OWNER's kick of MEMBER's incarnation (see [`World::deny_member`]).
    fn kick_member(
        &self,
        previous: &SignedRoomScopedOperation,
        created_at_ms: u64,
    ) -> SignedRoomScopedOperation {
        let membership = Some(self.accept_op.unsigned.operation_id);
        self.deny_member(
            RoomScopedDenialKind::GRANT_REVOKED,
            membership,
            previous,
            created_at_ms,
        )
    }

    /// OWNER's ban of MEMBER (see [`World::deny_member`]): it names no
    /// incarnation, and ends the one the acceptance it names founded.
    fn ban_member(
        &self,
        previous: &SignedRoomScopedOperation,
        created_at_ms: u64,
    ) -> SignedRoomScopedOperation {
        self.deny_member(
            RoomScopedDenialKind::ACCOUNT_BANNED,
            None,
            previous,
            created_at_ms,
        )
    }

    /// OWNER's cutoff record of `revocation` for MEMBER in the world's
    /// channel, after `placement_op` in OWNER's channel chain, keeping
    /// MEMBER's writer lane there up to `lane_cutoff`.
    fn member_lane_record(
        &self,
        revocation: &SignedRoomScopedOperation,
        lane_cutoff: u64,
    ) -> SignedRoomScopedOperation {
        let lane = chain_cutoff(
            Some(self.member_incarnation()),
            &self.member_key,
            lane_cutoff,
        );
        revocation_record_operation(
            &self.owner_key,
            OWNER,
            OWNER_MANIFEST,
            self.room,
            self.channel,
            revocation.unsigned.operation_id,
            MEMBER,
            vec![lane],
            6,
            Some(self.placement_op.unsigned.operation_id),
            vec![],
            revocation.unsigned.id_body.created_at_ms + 5,
        )
    }

    /// MEMBER's writer-lane cutoff in the world's channel for `denial_id`:
    /// what that channel's intersected cutoff records keep of the lane.
    fn member_lane_cutoff(&self, state: &ScopedSpaceState, denial_id: RoomOperationId) -> u64 {
        let record = state
            .revocation_record(denial_id, self.channel, MEMBER)
            .unwrap();
        record.cutoffs.cutoff(
            Some(self.member_incarnation()),
            self.member_key.device_id(),
            self.member_key.generation(),
        )
    }

    /// MEMBER's next message in its writer lane of the world, after
    /// `previous` there.
    fn member_message_after(
        &self,
        previous: &SignedRoomScopedOperation,
        nonce: u8,
        created_at_ms: u64,
    ) -> SignedRoomScopedOperation {
        message_operation(
            &self.member_key,
            MEMBER,
            MEMBER_MANIFEST,
            self.room,
            self.channel,
            self.member_incarnation(),
            previous.unsigned.id_body.author_seq + 1,
            Some(previous.unsigned.operation_id),
            [nonce; 32],
            created_at_ms,
            self.epoch_id,
        )
    }

    /// OWNER's invite of MEMBER after `previous` in OWNER's Space chain,
    /// naming `causal_parents`.
    fn invite_member_after(
        &self,
        previous: &SignedRoomScopedOperation,
        causal_parents: Vec<RoomOperationId>,
        nonce: u8,
        issued_at_ms: u64,
    ) -> SignedRoomScopedOperation {
        invite_operation_by(
            &self.owner_key,
            OWNER,
            OWNER_MANIFEST,
            self.room,
            MEMBER,
            previous.unsigned.id_body.author_seq + 1,
            Some(previous.unsigned.operation_id),
            causal_parents,
            [nonce; 32],
            issued_at_ms,
        )
    }

    /// MEMBER's acceptance of `invite` after `previous` in MEMBER's Space
    /// chain: a rejoin, or an attempt at one.
    fn member_rejoin(
        &self,
        invite: &SignedRoomScopedOperation,
        previous: &SignedRoomScopedOperation,
        nonce: u8,
        accepted_at_ms: u64,
    ) -> SignedRoomScopedOperation {
        let invite_id = invite.unsigned.operation_id;
        let request = join_request(
            &self.member_key,
            self.room,
            invite_id,
            [nonce; 32],
            accepted_at_ms,
        );
        acceptance_operation_at(
            &self.member_key,
            self.room,
            invite_id,
            MEMBER,
            MEMBER_MANIFEST,
            request,
            previous.unsigned.id_body.author_seq + 1,
            Some(previous.unsigned.operation_id),
            accepted_at_ms,
        )
    }
}

/// The membership incarnations the admitted denial `denial_id` ended.
fn ended_by(state: &ScopedSpaceState, denial_id: RoomOperationId) -> Vec<RoomOperationId> {
    state
        .denial(denial_id)
        .unwrap()
        .ended
        .iter()
        .copied()
        .collect()
}

/// A Space whose members hold permissions beyond the world's defaults:
/// OWNER's genesis, then MEMBER and THIRD each invited by OWNER and joined
/// -- for what a denied member's own governance does (ADR 0055 owner
/// decision 28).
struct SmallSpace {
    room: RoomId,
    owner_key: DeviceKeyBundle,
    member_key: DeviceKeyBundle,
    third_key: DeviceKeyBundle,
    genesis_op: SignedRoomScopedOperation,
    member_invite_op: SignedRoomScopedOperation,
    member_accept_op: SignedRoomScopedOperation,
    third_invite_op: SignedRoomScopedOperation,
    third_accept_op: SignedRoomScopedOperation,
}

impl SmallSpace {
    fn operations(&self) -> Vec<SignedRoomScopedOperation> {
        vec![
            self.genesis_op.clone(),
            self.member_invite_op.clone(),
            self.member_accept_op.clone(),
            self.third_invite_op.clone(),
            self.third_accept_op.clone(),
        ]
    }
}

/// The default member permissions, view and send, plus `extra_bits`.
fn member_permissions(extra_bits: u16) -> RoomPermissions {
    RoomPermissions::from_bits(
        RoomPermissions::VIEW_CHANNEL.bits() | RoomPermissions::SEND_MESSAGE.bits() | extra_bits,
    )
    .unwrap()
}

fn build_small_space(permissions: RoomPermissions) -> SmallSpace {
    let owner_key = device(1);
    let member_key = device(2);
    let third_key = device(4);
    let (genesis_op, room) =
        genesis_operation_with_member_permissions(&owner_key, [9; 32], permissions);
    let member_invite_op = invite_created_operation(
        &owner_key,
        room,
        2,
        Some(genesis_op.unsigned.operation_id),
        [21; 32],
        1_030,
    );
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
    SmallSpace {
        room,
        owner_key,
        member_key,
        third_key,
        genesis_op,
        member_invite_op,
        member_accept_op,
        third_invite_op,
        third_accept_op,
    }
}

/// A kick ends MEMBER's incarnation, and the channel's cutoff record cuts
/// MEMBER's writer lane (ADR 0055 owner decision 28): a message the kicker
/// had not admitted, concurrent with the kick, stays admitted as causal
/// evidence without effect, while the very same message, listed by the
/// record, keeps its effect. Its clock precedes the kick's either way:
/// wall clocks never decide.
#[test]
fn concurrent_kick_and_message_are_decided_by_the_channel_cutoff_never_by_clock() {
    let world = build_world();
    let accept_id = world.accept_op.unsigned.operation_id;
    let kick = world.kick_member(&world.category_op, 1_100);
    let kick_id = kick.unsigned.operation_id;
    let late = world.member_message_after(&world.member_message, 63, 1_090);
    let late_id = late.unsigned.operation_id;

    let record = world.member_lane_record(&kick, 2);
    let ops = world.with(&[&kick, &record, &late]);
    let state = reduce_scoped_space(world.room, &ops).unwrap();
    assert!(!state.is_member(MEMBER));
    assert_eq!(state.permission_of(MEMBER), None);
    assert_eq!(state.channel_lane_basis(world.channel, MEMBER), None);
    assert_eq!(
        state.members().collect::<Vec<_>>(),
        vec![(OWNER, world.genesis_op.unsigned.operation_id)]
    );
    assert!(!state.is_banned(MEMBER));
    let denial = state.denial(kick_id).unwrap();
    assert_eq!(denial.kind, RoomScopedDenialKind::GRANT_REVOKED);
    assert_eq!(denial.subject_account_id, MEMBER);
    let device_id = world.member_key.device_id();
    let generation = world.member_key.generation();
    assert_eq!(denial.cutoffs.cutoff(None, device_id, generation), 1);
    assert_eq!(ended_by(&state, kick_id), vec![accept_id]);
    assert_eq!(world.member_lane_cutoff(&state, kick_id), 2);
    assert!(state.is_effective(world.member_open.unsigned.operation_id));
    assert!(state.is_effective(world.member_message.unsigned.operation_id));
    assert!(state.is_admitted(late_id));
    assert!(!state.is_effective(late_id));
    assert_eq!(
        state.ineffective_reason(late_id),
        Some(&ScopedRejectReason::AfterDenialCutoff)
    );
    assert!(state.is_effective(world.owner_message.unsigned.operation_id));
    let mut reversed = ops;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(world.room, &reversed).unwrap(), state);

    // Had the kicker admitted the message, its record would list it.
    let listing_record = world.member_lane_record(&kick, 3);
    let listed = world.with(&[&kick, &listing_record, &late]);
    let state = reduce_scoped_space(world.room, &listed).unwrap();
    assert!(state.is_effective(late_id));
    assert!(!state.is_member(MEMBER));
}

/// A ban whose channel cutoff record has not arrived leaves its subject's
/// content in that channel pending -- neither shown nor rejected -- never
/// silently accepted (ADR 0055 owner decision 28); once the record
/// arrives, that content is judged against it. Content extends such a
/// reduction exactly, while the record, being governance, takes the full
/// fold.
#[test]
fn ban_without_its_channel_record_keeps_the_subjects_content_pending() {
    let world = build_world();
    let ban = world.ban_member(&world.category_op, 1_100);
    let ban_id = ban.unsigned.operation_id;
    let late = world.member_message_after(&world.member_message, 63, 1_110);

    let without_record = world.with(&[&ban, &late]);
    let state = reduce_scoped_space(world.room, &without_record).unwrap();
    assert!(state.is_banned(MEMBER));
    assert_eq!(
        state.effective_bans(MEMBER).collect::<Vec<_>>(),
        vec![ban_id]
    );
    assert!(!state.is_member(MEMBER));
    assert_eq!(
        ended_by(&state, ban_id),
        vec![world.accept_op.unsigned.operation_id]
    );
    for operation in [&world.member_open, &world.member_message, &late] {
        let operation_id = operation.unsigned.operation_id;
        assert!(!state.is_admitted(operation_id));
        assert_eq!(state.rejection_reason(operation_id), None);
    }
    assert_eq!(
        authorize_scoped_operation(&state, &world.member_open),
        ScopedAuthorization::Pending { missing: vec![] }
    );
    assert!(state.is_effective(world.owner_message.unsigned.operation_id));

    let pending = reduce_scoped_space_extensible(world.room, &world.with(&[&ban])).unwrap();
    let extended = extend_scoped_space(&pending, std::slice::from_ref(&late))
        .unwrap()
        .unwrap();
    assert_eq!(
        extended,
        reduce_scoped_space_extensible(world.room, &without_record).unwrap()
    );
    let record = world.member_lane_record(&ban, 2);
    assert_eq!(
        extend_scoped_space(&pending, std::slice::from_ref(&record)).unwrap(),
        None
    );

    let with_record = world.with(&[&ban, &record, &late]);
    let state = reduce_scoped_space(world.room, &with_record).unwrap();
    assert!(state.is_effective(world.member_open.unsigned.operation_id));
    assert!(state.is_effective(world.member_message.unsigned.operation_id));
    assert_eq!(
        state.ineffective_reason(late.unsigned.operation_id),
        Some(&ScopedRejectReason::AfterDenialCutoff)
    );
    assert!(state.is_banned(MEMBER));
}

/// An unban lifts exactly the bans it names (ADR 0055 owner decision 28):
/// a ban concurrent with it, which it never saw, stays in force until a
/// later unban names that one too -- and lifting every ban restores no
/// membership.
#[test]
fn concurrent_ban_and_unban_leave_the_unseen_ban_in_force() {
    let world = build_world();
    let owner_second_device = device(9);
    let accept_id = world.accept_op.unsigned.operation_id;
    let first_ban = world.ban_member(&world.category_op, 1_100);
    let first_ban_id = first_ban.unsigned.operation_id;
    let unban = unban_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        MEMBER,
        vec![first_ban_id],
        5,
        Some(first_ban_id),
        vec![],
        1_110,
    );
    // OWNER's second device bans MEMBER again after the first ban,
    // concurrently with the unban.
    let second_ban = denial_operation(
        &owner_second_device,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        RoomScopedDenialKind::ACCOUNT_BANNED,
        MEMBER,
        None,
        vec![chain_cutoff(None, &world.member_key, 1)],
        1,
        None,
        vec![first_ban_id],
        1_110,
    );
    let second_ban_id = second_ban.unsigned.operation_id;

    let ops = world.with(&[&first_ban, &unban, &second_ban]);
    let state = reduce_scoped_space(world.room, &ops).unwrap();
    assert!(state.is_effective(unban.unsigned.operation_id));
    assert_eq!(
        state.effective_bans(MEMBER).collect::<Vec<_>>(),
        vec![second_ban_id]
    );
    assert_eq!(ended_by(&state, first_ban_id), vec![accept_id]);
    // The first ban, which the second follows, already ended MEMBER's only
    // incarnation.
    assert!(ended_by(&state, second_ban_id).is_empty());
    let mut reversed = ops;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(world.room, &reversed).unwrap(), state);

    let second_unban = unban_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        MEMBER,
        vec![first_ban_id, second_ban_id],
        6,
        Some(unban.unsigned.operation_id),
        vec![second_ban_id],
        1_120,
    );
    let lifted = world.with(&[&first_ban, &unban, &second_ban, &second_unban]);
    let state = reduce_scoped_space(world.room, &lifted).unwrap();
    assert!(!state.is_banned(MEMBER));
    assert_eq!(state.effective_bans(MEMBER).count(), 0);
    assert!(!state.is_member(MEMBER));
    assert_eq!(state.membership(MEMBER), None);
}

/// Neither an unban nor an earlier invite brings a banned account back (ADR
/// 0055 owner decision 28): a join through an invite issued before the ban
/// has no effect, and neither has one through an invite issued while the
/// ban held, even once it is lifted. Only an invite that follows the unban
/// founds a new incarnation.
#[test]
fn unban_restores_no_membership_and_revives_no_earlier_invite() {
    let world = build_world();
    let accept_id = world.accept_op.unsigned.operation_id;
    let invite_before = world.invite_member_after(&world.category_op, vec![], 22, 1_090);
    let ban = world.ban_member(&invite_before, 1_100);
    let ban_id = ban.unsigned.operation_id;
    let invite_during = world.invite_member_after(&ban, vec![], 23, 1_110);
    let unban = unban_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        MEMBER,
        vec![ban_id],
        invite_during.unsigned.id_body.author_seq + 1,
        Some(invite_during.unsigned.operation_id),
        vec![],
        1_120,
    );
    let invite_after = world.invite_member_after(&unban, vec![], 24, 1_130);
    let join_before = world.member_rejoin(&invite_before, &world.accept_op, 32, 1_140);
    let join_during = world.member_rejoin(&invite_during, &join_before, 33, 1_150);
    let join_after = world.member_rejoin(&invite_after, &join_during, 34, 1_160);
    let join_after_id = join_after.unsigned.operation_id;

    let mut lifted = world.with(&[&invite_before, &ban, &invite_during, &unban]);
    lifted.push(join_before.clone());
    lifted.push(join_during.clone());
    let state = reduce_scoped_space(world.room, &lifted).unwrap();
    assert!(!state.is_banned(MEMBER));
    assert!(!state.is_member(MEMBER));
    assert_eq!(ended_by(&state, ban_id), vec![accept_id]);
    assert_eq!(
        state.ineffective_reason(join_before.unsigned.operation_id),
        Some(&ScopedRejectReason::StaleInviteAfterDenial)
    );
    assert_eq!(
        state.ineffective_reason(join_during.unsigned.operation_id),
        Some(&ScopedRejectReason::BannedAccountJoin)
    );

    lifted.push(invite_after);
    lifted.push(join_after);
    let state = reduce_scoped_space(world.room, &lifted).unwrap();
    assert!(state.is_effective(join_after_id));
    assert_eq!(state.membership(MEMBER), Some(join_after_id));
    assert_eq!(
        state.permission_of(MEMBER),
        state.default_member_permissions()
    );
}

/// After a kick, MEMBER comes back only through an invite that follows it
/// (ADR 0055 owner decision 28): a join through an invite issued before the
/// kick has no effect, a join through a later one founds a new
/// incarnation, and MEMBER writes in that incarnation's lane (plan slice
/// S34b, owner decision 31), which the access grant naming it opens and no
/// record of the kick touches, while its old incarnation's lane stays cut
/// at the kick's record -- though MEMBER is a member again and the old
/// access grant still stands.
#[test]
fn rejoined_member_writes_in_a_new_lane_while_its_old_lane_stays_cut() {
    let world = build_world();
    let invite_before = world.invite_member_after(&world.category_op, vec![], 22, 1_090);
    let kick = world.kick_member(&invite_before, 1_100);
    let record = world.member_lane_record(&kick, 2);
    let invite_after = world.invite_member_after(&kick, vec![], 23, 1_110);
    let stale_join = world.member_rejoin(&invite_before, &world.accept_op, 32, 1_115);
    let rejoin = world.member_rejoin(&invite_after, &stale_join, 33, 1_120);
    let rejoin_id = rejoin.unsigned.operation_id;
    let new_grant = grant_operation(
        &world.owner_key,
        world.room,
        world.channel,
        MEMBER,
        rejoin_id,
        7,
        Some(record.unsigned.operation_id),
        1_125,
    );
    let new_open = opened_operation(
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        world.room,
        world.channel,
        rejoin_id,
        1,
        None,
        [54; 32],
        1_130,
    );
    let new_message = message_operation(
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        world.room,
        world.channel,
        rejoin_id,
        2,
        Some(new_open.unsigned.operation_id),
        [64; 32],
        1_135,
        world.epoch_id,
    );
    let old_lane_late = world.member_message_after(&world.member_message, 63, 1_140);

    let extra = [
        &invite_before,
        &kick,
        &record,
        &invite_after,
        &stale_join,
        &rejoin,
        &new_grant,
        &new_open,
        &new_message,
        &old_lane_late,
    ];
    let ops = world.with(&extra);
    let state = reduce_scoped_space(world.room, &ops).unwrap();
    assert_eq!(
        state.ineffective_reason(stale_join.unsigned.operation_id),
        Some(&ScopedRejectReason::StaleInviteAfterDenial)
    );
    assert_eq!(state.membership(MEMBER), Some(rejoin_id));
    assert_eq!(
        state.channel_lane_basis(world.channel, MEMBER),
        Some(rejoin_id)
    );
    assert!(state.is_effective(new_grant.unsigned.operation_id));
    assert!(state.is_effective(world.member_grant_op.unsigned.operation_id));
    assert!(state.is_effective(new_open.unsigned.operation_id));
    assert!(state.is_effective(new_message.unsigned.operation_id));
    let member_lane = (world.member_key.device_id(), world.member_key.generation());
    for incarnation in [world.member_incarnation(), rejoin_id] {
        assert!(
            state
                .writer_lane_devices(world.channel, MEMBER, incarnation)
                .is_some_and(|devices| devices.contains(&member_lane))
        );
    }
    assert_ne!(
        writer_scope(world.room, world.channel, MEMBER, rejoin_id),
        writer_scope(
            world.room,
            world.channel,
            MEMBER,
            world.member_incarnation()
        )
    );
    // The old lane keeps what the kick's record kept, and nothing after it.
    assert!(state.is_effective(world.member_message.unsigned.operation_id));
    assert_eq!(
        state.ineffective_reason(old_lane_late.unsigned.operation_id),
        Some(&ScopedRejectReason::AfterDenialCutoff)
    );
    let mut reversed = ops;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(world.room, &reversed).unwrap(), state);
}

/// The Space owner can be neither kicked nor banned, and cannot leave (ADR
/// 0055 owner decision 28), even by a member holding kick and ban: since plan
/// slice S38 such a denial, of the owner it had seen, is admitted without
/// effect, since a later transfer may make its subject a plain member.
#[test]
fn owner_can_be_neither_kicked_nor_banned_nor_leave() {
    let bits = RoomPermissions::KICK.bits() | RoomPermissions::BAN.bits();
    let space = build_small_space(member_permissions(bits));
    let genesis_id = space.genesis_op.unsigned.operation_id;
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let third_accept_id = space.third_accept_op.unsigned.operation_id;
    // OWNER's Space chain: genesis, then the two invites.
    let owner_chain = vec![chain_cutoff(None, &space.owner_key, 3)];
    let kick = denial_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        RoomScopedDenialKind::GRANT_REVOKED,
        OWNER,
        Some(genesis_id),
        owner_chain.clone(),
        2,
        Some(member_accept_id),
        vec![third_accept_id],
        1_060,
    );
    let ban = denial_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        RoomScopedDenialKind::ACCOUNT_BANNED,
        OWNER,
        None,
        owner_chain.clone(),
        2,
        Some(member_accept_id),
        vec![third_accept_id],
        1_060,
    );
    let leave = denial_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        RoomScopedDenialKind::MEMBER_LEFT,
        OWNER,
        Some(genesis_id),
        owner_chain,
        4,
        Some(space.third_invite_op.unsigned.operation_id),
        vec![member_accept_id, third_accept_id],
        1_060,
    );
    let state = reduce_scoped_space(space.room, &space.operations()).unwrap();
    for denial in [&kick, &ban, &leave] {
        assert_eq!(
            authorize_scoped_operation(&state, denial),
            ScopedAuthorization::NoEffect(ScopedRejectReason::OwnerCannotBeDenied)
        );
    }

    let denial_ids = [&kick, &ban, &leave].map(|denial| denial.unsigned.operation_id);
    let mut ops = space.operations();
    ops.extend([kick, ban, leave]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(state.is_member(OWNER));
    assert_eq!(
        state.permission_of(OWNER),
        Some(RoomPermissions::ALL_ASSIGNABLE)
    );
    for denial_id in denial_ids {
        assert_eq!(
            state.ineffective_reason(denial_id),
            Some(&ScopedRejectReason::OwnerCannotBeDenied)
        );
    }
}

/// A leave ends the leaver's own incarnation with a cutoff of its own
/// chains, needs no permission bit and is no ban (ADR 0055 owner decision
/// 28): the leaver may write its own channel cutoff records, its content
/// after them has no effect, and an invite that follows the leave brings
/// it back.
#[test]
fn leave_ends_the_leavers_own_incarnation_and_is_no_ban() {
    let world = build_world();
    let accept_id = world.accept_op.unsigned.operation_id;
    let member_incarnation = world.member_incarnation();
    let leave = denial_operation(
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        world.room,
        RoomScopedDenialKind::MEMBER_LEFT,
        MEMBER,
        Some(accept_id),
        vec![chain_cutoff(None, &world.member_key, 1)],
        2,
        Some(accept_id),
        vec![world.category_op.unsigned.operation_id],
        1_100,
    );
    let leave_id = leave.unsigned.operation_id;
    // The leaver's own record is its first operation in the channel's scope.
    let own_record = revocation_record_operation(
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        world.room,
        world.channel,
        leave_id,
        MEMBER,
        vec![chain_cutoff(Some(member_incarnation), &world.member_key, 2)],
        1,
        None,
        vec![world.placement_op.unsigned.operation_id],
        1_105,
    );
    let late = world.member_message_after(&world.member_message, 63, 1_110);

    let ops = world.with(&[&leave, &own_record, &late]);
    let state = reduce_scoped_space(world.room, &ops).unwrap();
    assert!(!state.is_member(MEMBER));
    assert!(!state.is_banned(MEMBER));
    assert_eq!(
        state.denial(leave_id).map(|denial| denial.kind),
        Some(RoomScopedDenialKind::MEMBER_LEFT)
    );
    assert_eq!(ended_by(&state, leave_id), vec![accept_id]);
    assert!(state.is_effective(own_record.unsigned.operation_id));
    assert_eq!(world.member_lane_cutoff(&state, leave_id), 2);
    assert!(state.is_effective(world.member_message.unsigned.operation_id));
    assert_eq!(
        state.ineffective_reason(late.unsigned.operation_id),
        Some(&ScopedRejectReason::AfterDenialCutoff)
    );

    let invite_after = world.invite_member_after(&world.category_op, vec![leave_id], 22, 1_110);
    let rejoin = world.member_rejoin(&invite_after, &leave, 32, 1_115);
    let rejoin_id = rejoin.unsigned.operation_id;
    let rejoined = world.with(&[&leave, &invite_after, &rejoin]);
    let state = reduce_scoped_space(world.room, &rejoined).unwrap();
    assert_eq!(state.membership(MEMBER), Some(rejoin_id));
}

/// Concurrent cutoffs intersect (ADR 0055 owner decision 28): two records
/// for one denial in one channel keep the smaller cutoff of each lane, a
/// lane either record leaves out keeps nothing, and a lane two concurrent
/// kicks both cut keeps the smallest cutoff any of their records gives it.
#[test]
fn concurrent_cutoffs_intersect() {
    let world = build_world();
    let owner_second_device = device(9);
    let accept_id = world.accept_op.unsigned.operation_id;
    let member_incarnation = world.member_incarnation();
    let placement_id = world.placement_op.unsigned.operation_id;
    let lane = |author_seq| chain_cutoff(Some(member_incarnation), &world.member_key, author_seq);
    let first_kick = world.kick_member(&world.category_op, 1_100);
    let first_kick_id = first_kick.unsigned.operation_id;
    let first_record = world.member_lane_record(&first_kick, 4);
    // OWNER's second device, concurrently: another record for the first
    // kick, then a kick of its own, with its own record.
    let second_record = revocation_record_operation(
        &owner_second_device,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        first_kick_id,
        MEMBER,
        vec![lane(3)],
        1,
        None,
        vec![placement_id],
        1_105,
    );
    let second_kick = denial_operation(
        &owner_second_device,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(accept_id),
        vec![chain_cutoff(None, &world.member_key, 1)],
        1,
        None,
        vec![accept_id, world.category_op.unsigned.operation_id],
        1_100,
    );
    let second_kick_id = second_kick.unsigned.operation_id;
    let second_kick_record = revocation_record_operation(
        &owner_second_device,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        second_kick_id,
        MEMBER,
        vec![lane(5)],
        2,
        Some(second_record.unsigned.operation_id),
        vec![],
        1_110,
    );
    let third = world.member_message_after(&world.member_message, 63, 1_120);
    let fourth = world.member_message_after(&third, 64, 1_125);

    let extra = [
        &first_kick,
        &first_record,
        &second_record,
        &second_kick,
        &second_kick_record,
        &third,
        &fourth,
    ];
    let state = reduce_scoped_space(world.room, &world.with(&extra)).unwrap();
    let first = state
        .revocation_record(first_kick_id, world.channel, MEMBER)
        .unwrap();
    assert_eq!(first.record_operation_ids.len(), 2);
    assert_eq!(world.member_lane_cutoff(&state, first_kick_id), 3);
    assert_eq!(world.member_lane_cutoff(&state, second_kick_id), 5);
    assert!(state.is_effective(third.unsigned.operation_id));
    assert_eq!(
        state.ineffective_reason(fourth.unsigned.operation_id),
        Some(&ScopedRejectReason::AfterDenialCutoff)
    );

    // A later record for the first kick that lists no lane at all.
    let blank_record = revocation_record_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        first_kick_id,
        MEMBER,
        vec![],
        7,
        Some(first_record.unsigned.operation_id),
        vec![],
        1_115,
    );
    let mut with_blank = world.with(&extra);
    with_blank.push(blank_record);
    let state = reduce_scoped_space(world.room, &with_blank).unwrap();
    assert_eq!(world.member_lane_cutoff(&state, first_kick_id), 0);
    for message in [&world.member_open, &world.member_message, &third] {
        assert_eq!(
            state.ineffective_reason(message.unsigned.operation_id),
            Some(&ScopedRejectReason::AfterDenialCutoff)
        );
    }
}

/// A denied member's governance after its cutoff has no effect (ADR 0055
/// owner decision 28): MEMBER's invite, concurrent with MEMBER's kick, is
/// admitted without effect, and so is the join through it and whatever the
/// joiner builds on that join, however canonical order folds them. Had the
/// kicker admitted the invite but not the join, the invite would keep its
/// effect while the join, used concurrently with the loss of its issuer's
/// right to invite, would not (plan slice S39); had it admitted the join
/// too, all three would keep their effect.
#[test]
fn a_kicked_members_invite_after_its_cutoff_has_no_effect_nor_a_join_through_it() {
    let space = build_small_space(member_permissions(RoomPermissions::INVITE.bits()));
    let outsider_key = device(3);
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let third_accept_id = space.third_accept_op.unsigned.operation_id;
    let invite = invite_operation_by(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        OUTSIDER,
        2,
        Some(member_accept_id),
        vec![third_accept_id],
        [25; 32],
        1_060,
    );
    let invite_id = invite.unsigned.operation_id;
    let request = join_request_for(
        &outsider_key,
        space.room,
        invite_id,
        OUTSIDER,
        OUTSIDER_MANIFEST,
        [35; 32],
        1_070,
    );
    let join = acceptance_operation_for(
        &outsider_key,
        space.room,
        invite_id,
        OUTSIDER,
        OUTSIDER_MANIFEST,
        request,
        1_070,
    );
    let join_id = join.unsigned.operation_id;
    let outsider_invite = invite_operation_by(
        &outsider_key,
        OUTSIDER,
        OUTSIDER_MANIFEST,
        space.room,
        THIRD,
        2,
        Some(join_id),
        vec![],
        [26; 32],
        1_080,
    );
    let outsider_invite_id = outsider_invite.unsigned.operation_id;
    let kick = |member_cutoff, causal_parents| {
        denial_operation(
            &space.owner_key,
            OWNER,
            OWNER_MANIFEST,
            space.room,
            RoomScopedDenialKind::GRANT_REVOKED,
            MEMBER,
            Some(member_accept_id),
            vec![chain_cutoff(None, &space.member_key, member_cutoff)],
            4,
            Some(space.third_invite_op.unsigned.operation_id),
            causal_parents,
            1_065,
        )
    };
    // OWNER kicks MEMBER concurrently, cutting MEMBER's Space chain at its
    // acceptance, before the invite.
    let concurrent_kick = kick(1, vec![member_accept_id, third_accept_id]);
    let mut ops = space.operations();
    ops.extend([invite.clone(), join.clone(), outsider_invite.clone()]);
    ops.push(concurrent_kick);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(!state.is_member(MEMBER));
    assert_eq!(state.invite(invite_id), None);
    assert_eq!(
        state.ineffective_reason(invite_id),
        Some(&ScopedRejectReason::AfterDenialCutoff)
    );
    assert!(!state.is_member(OUTSIDER));
    assert_eq!(
        state.ineffective_reason(join_id),
        Some(&ScopedRejectReason::IneffectiveReference)
    );
    assert_eq!(
        state.ineffective_reason(outsider_invite_id),
        Some(&ScopedRejectReason::IneffectiveReference)
    );
    assert!(state.is_member(THIRD));

    // Had the kicker admitted MEMBER's invite, the kick would cut MEMBER's
    // Space chain after it, and the join, which the kick had not seen and
    // which was signed after it, would still have no effect.
    let seeing_kick = kick(2, vec![invite_id, third_accept_id]);
    let mut ops = space.operations();
    ops.extend([invite.clone(), join.clone(), outsider_invite.clone()]);
    ops.push(seeing_kick);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(!state.is_member(MEMBER));
    assert!(state.is_effective(invite_id));
    assert!(!state.is_member(OUTSIDER));
    assert_eq!(
        state.ineffective_reason(join_id),
        Some(&ScopedRejectReason::InviteIssuerLostRight)
    );
    assert_eq!(
        state.ineffective_reason(outsider_invite_id),
        Some(&ScopedRejectReason::IneffectiveReference)
    );

    // Had it admitted the join too, all three would keep their effect.
    let later_kick = kick(2, vec![join_id, third_accept_id]);
    let mut ops = space.operations();
    ops.extend([invite, join, outsider_invite]);
    ops.push(later_kick);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(!state.is_member(MEMBER));
    assert!(state.is_effective(invite_id));
    assert_eq!(state.membership(OUTSIDER), Some(join_id));
    assert!(state.is_effective(outsider_invite_id));
}

/// In a channel's scope, a denied member's governance is cut by that
/// channel's cutoff record (ADR 0055 owner decision 28): MEMBER, who reads
/// the channel through OWNER's grant, places it; its first placement, which
/// the record keeps, stands, while the next one, concurrent with the kick,
/// has no effect, however canonical order folds it.
#[test]
fn a_kicked_members_channel_governance_after_its_record_has_no_effect() {
    let bits = RoomPermissions::MANAGE_CHANNELS.bits();
    let space = build_small_space(member_permissions(bits));
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let third_accept_id = space.third_accept_op.unsigned.operation_id;
    let (channel_op, channel) = channel_created_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        [4; 32],
        1_010,
    );
    let member_grant = grant_operation(
        &space.owner_key,
        space.room,
        channel,
        MEMBER,
        member_accept_id,
        2,
        Some(channel_op.unsigned.operation_id),
        1_050,
    );
    let member_grant_id = member_grant.unsigned.operation_id;
    let first_placement = placement_operation_by(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        channel,
        None,
        vec![member_grant_id],
        1_055,
    );
    let first_placement_id = first_placement.unsigned.operation_id;
    let second_placement = channel_placement_set_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        channel,
        Some(RoomCategoryId::from_bytes([99; 32])),
        OrderKey::first(),
        2,
        Some(first_placement_id),
        1_075,
    );
    let second_placement_id = second_placement.unsigned.operation_id;
    let kick = denial_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member_accept_id),
        vec![chain_cutoff(None, &space.member_key, 1)],
        4,
        Some(space.third_invite_op.unsigned.operation_id),
        vec![member_accept_id, third_accept_id],
        1_060,
    );
    let kick_id = kick.unsigned.operation_id;
    // Cuts MEMBER's channel-authority chain after its first placement.
    let record = revocation_record_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        channel,
        kick_id,
        MEMBER,
        vec![chain_cutoff(None, &space.member_key, 1)],
        3,
        Some(member_grant_id),
        vec![first_placement_id],
        1_065,
    );
    let mut ops = space.operations();
    ops.extend([
        channel_op,
        member_grant,
        first_placement,
        second_placement,
        kick,
    ]);
    // Until the record arrives, nothing tells the channel which of MEMBER's
    // placements the kick had seen: both wait for it (ADR 0055 plan slice
    // S34a), never skipped as if the kick had not reached the channel.
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    for placement_id in [first_placement_id, second_placement_id] {
        assert!(!state.is_admitted(placement_id));
        assert_eq!(state.rejection_reason(placement_id), None);
    }
    assert_eq!(
        state.unrecorded_losses(channel),
        BTreeSet::from([(kick_id, MEMBER)])
    );

    ops.push(record);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(state.is_effective(first_placement_id));
    assert_eq!(
        state.ineffective_reason(second_placement_id),
        Some(&ScopedRejectReason::AfterDenialCutoff)
    );
    let placement = state.channel_placement(channel).unwrap();
    assert_eq!(placement.category_id, None);
    assert!(state.unrecorded_losses(channel).is_empty());
}

/// A kick by a member whom a concurrent kick removed has no effect (ADR
/// 0055 owner decision 28), however canonical order folds the two: THIRD,
/// whom MEMBER kicked, stays a member. Had OWNER admitted MEMBER's kick
/// before kicking MEMBER, it would stand.
#[test]
fn a_kick_by_a_member_kicked_concurrently_has_no_effect() {
    let space = build_small_space(member_permissions(RoomPermissions::KICK.bits()));
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let third_accept_id = space.third_accept_op.unsigned.operation_id;
    let member_kick = denial_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        RoomScopedDenialKind::GRANT_REVOKED,
        THIRD,
        Some(third_accept_id),
        vec![chain_cutoff(None, &space.third_key, 1)],
        2,
        Some(member_accept_id),
        vec![third_accept_id],
        1_060,
    );
    let member_kick_id = member_kick.unsigned.operation_id;
    let owner_kick = |member_cutoff, causal_parents| {
        denial_operation(
            &space.owner_key,
            OWNER,
            OWNER_MANIFEST,
            space.room,
            RoomScopedDenialKind::GRANT_REVOKED,
            MEMBER,
            Some(member_accept_id),
            vec![chain_cutoff(None, &space.member_key, member_cutoff)],
            4,
            Some(space.third_invite_op.unsigned.operation_id),
            causal_parents,
            1_070,
        )
    };
    let concurrent_kick = owner_kick(1, vec![member_accept_id, third_accept_id]);
    let mut ops = space.operations();
    ops.extend([member_kick.clone(), concurrent_kick]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(!state.is_member(MEMBER));
    assert!(state.is_member(THIRD));
    assert_eq!(state.denial(member_kick_id), None);
    assert_eq!(
        state.ineffective_reason(member_kick_id),
        Some(&ScopedRejectReason::AfterDenialCutoff)
    );

    let seeing_kick = owner_kick(2, vec![member_kick_id]);
    let mut ops = space.operations();
    ops.extend([member_kick, seeing_kick]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(!state.is_member(MEMBER));
    assert!(!state.is_member(THIRD));
    assert!(state.is_effective(member_kick_id));
}

/// Revoke beats a concurrent grant (ADR 0055 owner decision 28): an access
/// grant under MEMBER's incarnation that OWNER issued concurrently with
/// MEMBER's kick is admitted but never gives MEMBER a current lane, and the
/// lane of that incarnation there (plan slice S34b) waits for that channel's
/// cutoff record -- which, its author having admitted nothing of that lane,
/// cuts all of it.
#[test]
fn a_grant_concurrent_with_a_kick_gives_no_access() {
    let world = build_world();
    let kick = world.kick_member(&world.category_op, 1_100);
    let kick_id = kick.unsigned.operation_id;
    let (second_channel_op, second_channel) = channel_created_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        [5; 32],
        1_090,
    );
    let concurrent_grant = grant_operation(
        &world.owner_key,
        world.room,
        second_channel,
        MEMBER,
        world.accept_op.unsigned.operation_id,
        2,
        Some(second_channel_op.unsigned.operation_id),
        1_095,
    );
    let concurrent_grant_id = concurrent_grant.unsigned.operation_id;
    let open = opened_operation(
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        world.room,
        second_channel,
        world.member_incarnation(),
        1,
        None,
        [55; 32],
        1_120,
    );
    let mut ops = world.with(&[&kick, &second_channel_op, &concurrent_grant, &open]);
    let state = reduce_scoped_space(world.room, &ops).unwrap();
    assert!(state.is_effective(concurrent_grant_id));
    assert_eq!(state.channel_lane_basis(second_channel, MEMBER), None);
    assert_eq!(
        authorize_scoped_operation(&state, &open),
        ScopedAuthorization::Pending { missing: vec![] }
    );

    let record = revocation_record_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        second_channel,
        kick_id,
        MEMBER,
        vec![],
        3,
        Some(concurrent_grant_id),
        vec![],
        1_105,
    );
    ops.push(record);
    let state = reduce_scoped_space(world.room, &ops).unwrap();
    assert_eq!(
        state.ineffective_reason(open.unsigned.operation_id),
        Some(&ScopedRejectReason::AfterDenialCutoff)
    );
    assert_eq!(
        state.writer_lane_devices(second_channel, MEMBER, world.member_incarnation()),
        None
    );
}

/// A denial binds its subject, the incarnation it ends and its own causal
/// past, and a channel cutoff record binds its Space denial's subject (ADR
/// 0055 owner decision 28): a kick names an incarnation of its subject and
/// waits until it arrives, a kick is never self-authored and a leave always
/// is, cutoffs keep everything of the subject the denial follows, and a
/// record waits for its denial.
#[test]
fn denials_and_records_bind_their_subject_membership_and_causal_past() {
    let world = build_world();
    let third_key = device(4);
    let accept_id = world.accept_op.unsigned.operation_id;
    let unarrived = RoomOperationId::from_bytes([200; 32]);
    let third_invite = invite_created_operation_for(
        &world.owner_key,
        world.room,
        THIRD,
        4,
        Some(world.category_op.unsigned.operation_id),
        [22; 32],
        1_090,
    );
    let third_invite_id = third_invite.unsigned.operation_id;
    let third_request = join_request_for(
        &third_key,
        world.room,
        third_invite_id,
        THIRD,
        THIRD_MANIFEST,
        [32; 32],
        1_095,
    );
    let third_join = acceptance_operation_for(
        &third_key,
        world.room,
        third_invite_id,
        THIRD,
        THIRD_MANIFEST,
        third_request,
        1_095,
    );
    let third_join_id = third_join.unsigned.operation_id;
    let kick = world.kick_member(&third_invite, 1_100);
    let kick_id = kick.unsigned.operation_id;
    let ops = world.with(&[&third_invite, &third_join, &kick]);
    let state = reduce_scoped_space(world.room, &ops).unwrap();
    assert!(state.is_member(THIRD));

    // OWNER's next Space operation: a denial of THIRD.
    let deny_third = |kind, membership, cutoffs, causal_parents| {
        denial_operation(
            &world.owner_key,
            OWNER,
            OWNER_MANIFEST,
            world.room,
            kind,
            THIRD,
            membership,
            cutoffs,
            6,
            Some(kick_id),
            causal_parents,
            1_110,
        )
    };
    let third_chain = vec![chain_cutoff(None, &third_key, 1)];
    let wrong_membership = deny_third(
        RoomScopedDenialKind::GRANT_REVOKED,
        Some(accept_id),
        third_chain.clone(),
        vec![third_join_id],
    );
    assert_eq!(
        authorize_scoped_operation(&state, &wrong_membership),
        ScopedAuthorization::Reject(ScopedRejectReason::DenialMembershipMismatch)
    );
    let waiting = deny_third(
        RoomScopedDenialKind::GRANT_REVOKED,
        Some(unarrived),
        third_chain.clone(),
        vec![third_join_id],
    );
    assert_eq!(
        authorize_scoped_operation(&state, &waiting),
        ScopedAuthorization::Pending {
            missing: vec![(space_scope(world.room), unarrived)],
        }
    );
    let below_past = deny_third(
        RoomScopedDenialKind::GRANT_REVOKED,
        Some(third_join_id),
        vec![],
        vec![third_join_id],
    );
    assert_eq!(
        authorize_scoped_operation(&state, &below_past),
        ScopedAuthorization::Reject(ScopedRejectReason::DenialCutoffBelowCausalPast)
    );
    let foreign_leave = deny_third(
        RoomScopedDenialKind::MEMBER_LEFT,
        Some(third_join_id),
        third_chain.clone(),
        vec![third_join_id],
    );
    assert_eq!(
        authorize_scoped_operation(&state, &foreign_leave),
        ScopedAuthorization::Reject(ScopedRejectReason::InvalidDenialContext)
    );
    let self_kick = denial_operation(
        &third_key,
        THIRD,
        THIRD_MANIFEST,
        world.room,
        RoomScopedDenialKind::GRANT_REVOKED,
        THIRD,
        Some(third_join_id),
        third_chain,
        2,
        Some(third_join_id),
        vec![],
        1_110,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &self_kick),
        ScopedAuthorization::Reject(ScopedRejectReason::InvalidDenialContext)
    );

    // Records in the world's channel: OWNER's next operation there.
    let owner_record = |revocation, subject| {
        revocation_record_operation(
            &world.owner_key,
            OWNER,
            OWNER_MANIFEST,
            world.room,
            world.channel,
            revocation,
            subject,
            vec![],
            6,
            Some(world.placement_op.unsigned.operation_id),
            vec![],
            1_110,
        )
    };
    // Another account than the kick's subject, or an operation that takes
    // nothing from anyone.
    for wrong in [
        owner_record(kick_id, THIRD),
        owner_record(third_invite_id, THIRD),
    ] {
        assert_eq!(
            authorize_scoped_operation(&state, &wrong),
            ScopedAuthorization::Reject(ScopedRejectReason::InvalidRevocationCutoffContext)
        );
    }
    let waiting_record = revocation_record_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        unarrived,
        MEMBER,
        vec![],
        6,
        Some(world.placement_op.unsigned.operation_id),
        vec![],
        1_110,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &waiting_record),
        ScopedAuthorization::Pending {
            missing: vec![(space_scope(world.room), unarrived)],
        }
    );
}

/// An unban names only bans of its own subject, each in its own causal
/// past, and waits for any that has not arrived (ADR 0055 owner decision
/// 28).
#[test]
fn unban_names_only_bans_of_its_subject_that_it_follows() {
    let world = build_world();
    let unarrived = RoomOperationId::from_bytes([200; 32]);
    let kick = world.kick_member(&world.category_op, 1_100);
    let kick_id = kick.unsigned.operation_id;
    let ban = world.ban_member(&kick, 1_110);
    let ban_id = ban.unsigned.operation_id;
    let state = reduce_scoped_space(world.room, &world.with(&[&kick, &ban])).unwrap();
    // OWNER's next Space operation: an unban of `subject`.
    let unban = |subject, observed| {
        unban_operation(
            &world.owner_key,
            OWNER,
            OWNER_MANIFEST,
            world.room,
            subject,
            observed,
            6,
            Some(ban_id),
            vec![],
            1_120,
        )
    };
    assert_eq!(
        authorize_scoped_operation(&state, &unban(MEMBER, vec![kick_id])),
        ScopedAuthorization::Reject(ScopedRejectReason::InvalidUnbanContext)
    );
    assert_eq!(
        authorize_scoped_operation(&state, &unban(THIRD, vec![ban_id])),
        ScopedAuthorization::Reject(ScopedRejectReason::InvalidUnbanContext)
    );
    assert_eq!(
        authorize_scoped_operation(&state, &unban(MEMBER, vec![unarrived])),
        ScopedAuthorization::Pending {
            missing: vec![(space_scope(world.room), unarrived)],
        }
    );
    assert_eq!(
        authorize_scoped_operation(&state, &unban(MEMBER, vec![ban_id])),
        ScopedAuthorization::Admit
    );
    // From a device whose own chain does not follow the ban.
    let blind_unban = unban_operation(
        &device(9),
        OWNER,
        OWNER_MANIFEST,
        world.room,
        MEMBER,
        vec![ban_id],
        1,
        None,
        vec![],
        1_120,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &blind_unban),
        ScopedAuthorization::Reject(ScopedRejectReason::UnbanDoesNotCoverBan)
    );
}

/// Kick, ban and unban each need their own permission bit, and a channel
/// cutoff record needs manage_channels (ADR 0055 owner decision 28): a
/// member holding only the default view and send is refused each.
#[test]
fn kick_ban_unban_and_cutoff_records_need_their_permission_bits() {
    let world = build_world();
    let third_key = device(4);
    let accept_id = world.accept_op.unsigned.operation_id;
    let third_invite = invite_created_operation_for(
        &world.owner_key,
        world.room,
        THIRD,
        4,
        Some(world.category_op.unsigned.operation_id),
        [22; 32],
        1_090,
    );
    let third_invite_id = third_invite.unsigned.operation_id;
    let third_request = join_request_for(
        &third_key,
        world.room,
        third_invite_id,
        THIRD,
        THIRD_MANIFEST,
        [32; 32],
        1_095,
    );
    let third_join = acceptance_operation_for(
        &third_key,
        world.room,
        third_invite_id,
        THIRD,
        THIRD_MANIFEST,
        third_request,
        1_095,
    );
    let third_join_id = third_join.unsigned.operation_id;
    let third_chain = vec![chain_cutoff(None, &third_key, 1)];
    let third_ban = denial_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        RoomScopedDenialKind::ACCOUNT_BANNED,
        THIRD,
        None,
        third_chain.clone(),
        5,
        Some(third_invite_id),
        vec![third_join_id],
        1_100,
    );
    let third_ban_id = third_ban.unsigned.operation_id;
    let ops = world.with(&[&third_invite, &third_join, &third_ban]);
    let state = reduce_scoped_space(world.room, &ops).unwrap();
    assert!(state.is_banned(THIRD));

    // MEMBER's next Space operation: a denial of THIRD.
    let member_denial = |kind, membership| {
        denial_operation(
            &world.member_key,
            MEMBER,
            MEMBER_MANIFEST,
            world.room,
            kind,
            THIRD,
            membership,
            third_chain.clone(),
            2,
            Some(accept_id),
            vec![third_join_id],
            1_110,
        )
    };
    let kick = member_denial(RoomScopedDenialKind::GRANT_REVOKED, Some(third_join_id));
    assert_eq!(
        authorize_scoped_operation(&state, &kick),
        ScopedAuthorization::Reject(ScopedRejectReason::KickPermissionDenied)
    );
    let ban = member_denial(RoomScopedDenialKind::ACCOUNT_BANNED, None);
    assert_eq!(
        authorize_scoped_operation(&state, &ban),
        ScopedAuthorization::Reject(ScopedRejectReason::BanPermissionDenied)
    );
    let unban = unban_operation(
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        world.room,
        THIRD,
        vec![third_ban_id],
        2,
        Some(accept_id),
        vec![third_ban_id],
        1_110,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &unban),
        ScopedAuthorization::Reject(ScopedRejectReason::UnbanPermissionDenied)
    );
    let record = revocation_record_operation(
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        world.room,
        world.channel,
        third_ban_id,
        THIRD,
        vec![],
        1,
        None,
        vec![world.placement_op.unsigned.operation_id],
        1_110,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &record),
        ScopedAuthorization::Reject(ScopedRejectReason::RevocationCutoffPermissionDenied)
    );
}

// ADR 0055 plan slice S33a, owner decision 30: roles and the system Admin
// class.

/// A Space-scope control operation by `key`'s device of `account`, right
/// after `previous` in that device's Space chain -- its first operation
/// there for `None` -- naming `causal_parents`.
#[allow(clippy::too_many_arguments)]
fn space_control_operation(
    key: &DeviceKeyBundle,
    account: AccountId,
    manifest: ManifestId,
    room: RoomId,
    control: &RoomScopedControlAction,
    previous: Option<&SignedRoomScopedOperation>,
    causal_parents: Vec<RoomOperationId>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    build_operation(
        space_scope(room),
        key,
        account,
        manifest,
        previous.map_or(1, |previous| previous.unsigned.id_body.author_seq + 1),
        previous.map(|previous| previous.unsigned.operation_id),
        causal_parents,
        space_authority(room),
        created_at_ms,
        RoomOperationKind::GOVERNANCE,
        governance_body(control),
    )
}

fn role_name(name: &str) -> RoomChannelName {
    RoomChannelName::new(name.to_string()).unwrap()
}

fn role_defined_control(name: &str, permissions: RoomPermissions) -> RoomScopedControlAction {
    RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
        version: WireVersion::new(),
        name: role_name(name),
        permissions,
    })
    .unwrap()
}

fn role_updated_control(
    role_id: RoomOperationId,
    name: &str,
    permissions: RoomPermissions,
) -> RoomScopedControlAction {
    RoomScopedControlAction::role_updated(&RoomRoleUpdatedAction {
        version: WireVersion::new(),
        role_id,
        name: role_name(name),
        permissions,
    })
    .unwrap()
}

fn role_deleted_control(role_id: RoomOperationId) -> RoomScopedControlAction {
    RoomScopedControlAction::role_deleted(&RoomRoleDeletedAction {
        version: WireVersion::new(),
        role_id,
    })
    .unwrap()
}

fn role_assigned_control(
    role_id: RoomOperationId,
    subject: AccountId,
    membership: RoomOperationId,
) -> RoomScopedControlAction {
    RoomScopedControlAction::role_assigned(&RoomRoleAssignedAction {
        version: WireVersion::new(),
        role_id,
        subject_account_id: subject,
        subject_membership_operation_id: membership,
    })
    .unwrap()
}

fn role_unassigned_control(assignment: RoomOperationId) -> RoomScopedControlAction {
    RoomScopedControlAction::role_unassigned(&RoomRoleUnassignedAction {
        version: WireVersion::new(),
        assignment_operation_id: assignment,
    })
    .unwrap()
}

fn admin_appointed_control(
    subject: AccountId,
    membership: RoomOperationId,
) -> RoomScopedControlAction {
    RoomScopedControlAction::admin_appointed(&RoomAdminAppointedAction {
        version: WireVersion::new(),
        subject_account_id: subject,
        subject_membership_operation_id: membership,
    })
    .unwrap()
}

fn admin_removed_control(appointment: RoomOperationId) -> RoomScopedControlAction {
    RoomScopedControlAction::admin_removed(&RoomAdminRemovedAction {
        version: WireVersion::new(),
        appointment_operation_id: appointment,
    })
    .unwrap()
}

fn join_policy_control(policy: RoomScopedJoinPolicy) -> RoomScopedControlAction {
    RoomScopedControlAction::space_join_policy_set(&RoomSpaceJoinPolicySetAction {
        version: WireVersion::new(),
        policy,
    })
    .unwrap()
}

impl SmallSpace {
    /// The fixture's operations followed by `extra`.
    fn with(&self, extra: &[&SignedRoomScopedOperation]) -> Vec<SignedRoomScopedOperation> {
        let mut operations = self.operations();
        operations.extend(extra.iter().copied().cloned());
        operations
    }

    /// The Space scope's heads once the fixture is folded: MEMBER's and
    /// THIRD's acceptances, which cover everything else.
    fn heads(&self) -> Vec<RoomOperationId> {
        vec![
            self.member_accept_op.unsigned.operation_id,
            self.third_accept_op.unsigned.operation_id,
        ]
    }

    /// OWNER's first device's next Space operation after `previous`.
    fn owner_control(
        &self,
        control: &RoomScopedControlAction,
        previous: &SignedRoomScopedOperation,
        causal_parents: Vec<RoomOperationId>,
        created_at_ms: u64,
    ) -> SignedRoomScopedOperation {
        space_control_operation(
            &self.owner_key,
            OWNER,
            OWNER_MANIFEST,
            self.room,
            control,
            Some(previous),
            causal_parents,
            created_at_ms,
        )
    }

    /// MEMBER's next Space operation after `previous`.
    fn member_control(
        &self,
        control: &RoomScopedControlAction,
        previous: &SignedRoomScopedOperation,
        causal_parents: Vec<RoomOperationId>,
        created_at_ms: u64,
    ) -> SignedRoomScopedOperation {
        space_control_operation(
            &self.member_key,
            MEMBER,
            MEMBER_MANIFEST,
            self.room,
            control,
            Some(previous),
            causal_parents,
            created_at_ms,
        )
    }

    /// THIRD's next Space operation after `previous`.
    fn third_control(
        &self,
        control: &RoomScopedControlAction,
        previous: &SignedRoomScopedOperation,
        causal_parents: Vec<RoomOperationId>,
        created_at_ms: u64,
    ) -> SignedRoomScopedOperation {
        space_control_operation(
            &self.third_key,
            THIRD,
            THIRD_MANIFEST,
            self.room,
            control,
            Some(previous),
            causal_parents,
            created_at_ms,
        )
    }

    /// OWNER's role `name` with `permissions`: its first operation after the
    /// fixture, naming the scope's heads.
    fn define_role(&self, name: &str, permissions: RoomPermissions) -> SignedRoomScopedOperation {
        self.owner_control(
            &role_defined_control(name, permissions),
            &self.third_invite_op,
            self.heads(),
            1_060,
        )
    }
}

/// A role gives its holders its mask beside the Space's default member mask,
/// and a system Admin holds every assignable bit (ADR 0055 plan slice S33a,
/// owner decision 30): each uses them in the Space scope, the owner is a
/// class of its own, and the fold is the same whatever order it arrives in.
#[test]
fn roles_give_their_mask_and_admins_every_assignable_bit() {
    let space = build_small_space(member_permissions(0));
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let stewards = RoomPermissions::KICK.union(RoomPermissions::MANAGE_SPACE);
    let define = space.define_role("Stewards", stewards);
    let role_id = define.unsigned.operation_id;
    let assign = space.owner_control(
        &role_assigned_control(role_id, MEMBER, member_accept_id),
        &define,
        vec![],
        1_065,
    );
    let appoint = space.owner_control(
        &admin_appointed_control(THIRD, space.third_accept_op.unsigned.operation_id),
        &assign,
        vec![],
        1_070,
    );
    // MEMBER opens the Space through its role's manage_space, and THIRD, an
    // Admin, turns it to approval.
    let member_opens = space.member_control(
        &join_policy_control(RoomScopedJoinPolicy::OPEN),
        &space.member_accept_op,
        vec![appoint.unsigned.operation_id],
        1_075,
    );
    let third_approves = space.third_control(
        &join_policy_control(RoomScopedJoinPolicy::APPROVAL),
        &space.third_accept_op,
        vec![member_opens.unsigned.operation_id],
        1_080,
    );

    let ops = space.with(&[&define, &assign, &appoint, &member_opens, &third_approves]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    let role = ScopedSpaceRole {
        role_id,
        name: role_name("Stewards"),
        permissions: stewards,
    };
    assert_eq!(state.role(role_id), Some(role.clone()));
    assert_eq!(state.roles().collect::<Vec<_>>(), vec![role]);
    assert_eq!(state.member_roles(MEMBER), BTreeSet::from([role_id]));
    assert_eq!(
        state.permission_of(MEMBER),
        Some(member_permissions(stewards.bits()))
    );
    assert!(state.is_admin(THIRD));
    assert!(state.member_roles(THIRD).is_empty());
    assert_eq!(
        state.permission_of(THIRD),
        Some(RoomPermissions::ALL_ASSIGNABLE)
    );
    assert!(!state.is_admin(MEMBER));
    assert!(!state.is_admin(OWNER));
    assert!(state.is_effective(member_opens.unsigned.operation_id));
    assert!(state.is_effective(third_approves.unsigned.operation_id));
    assert_eq!(state.join_policy(), RoomScopedJoinPolicy::APPROVAL);
    let mut reversed = ops;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(space.room, &reversed).unwrap(), state);
}

/// A role removal beats every use of the role's bits concurrent with it and
/// leaves standing each use its author had seen (ADR 0055 plan slice S33a,
/// owner decision 30), however canonical order folds them: MEMBER's first
/// join policy change, which OWNER's unassignment saw, keeps its effect;
/// the second, concurrent with the unassignment, has none. An unassignment
/// that saw neither takes both.
#[test]
fn a_role_removal_beats_a_concurrent_use_and_leaves_the_uses_it_saw() {
    let space = build_small_space(member_permissions(0));
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let define = space.define_role("Stewards", RoomPermissions::MANAGE_SPACE);
    let role_id = define.unsigned.operation_id;
    let assign = space.owner_control(
        &role_assigned_control(role_id, MEMBER, member_accept_id),
        &define,
        vec![],
        1_065,
    );
    let assign_id = assign.unsigned.operation_id;
    let seen = space.member_control(
        &join_policy_control(RoomScopedJoinPolicy::OPEN),
        &space.member_accept_op,
        vec![assign_id],
        1_070,
    );
    let seen_id = seen.unsigned.operation_id;
    let concurrent = space.member_control(
        &join_policy_control(RoomScopedJoinPolicy::APPROVAL),
        &seen,
        vec![],
        1_080,
    );
    let concurrent_id = concurrent.unsigned.operation_id;
    let unassign = space.owner_control(
        &role_unassigned_control(assign_id),
        &assign,
        vec![seen_id],
        1_075,
    );

    let ops = space.with(&[&define, &assign, &seen, &concurrent, &unassign]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(state.member_roles(MEMBER).is_empty());
    assert_eq!(state.permission_of(MEMBER), Some(member_permissions(0)));
    assert!(state.is_effective(seen_id));
    assert_eq!(
        state.ineffective_reason(concurrent_id),
        Some(&ScopedRejectReason::PermissionRevoked)
    );
    assert_eq!(state.join_policy(), RoomScopedJoinPolicy::OPEN);
    let mut reversed = ops;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(space.room, &reversed).unwrap(), state);

    let blind = space.owner_control(&role_unassigned_control(assign_id), &assign, vec![], 1_075);
    let ops = space.with(&[&define, &assign, &seen, &concurrent, &blind]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    for use_id in [seen_id, concurrent_id] {
        assert_eq!(
            state.ineffective_reason(use_id),
            Some(&ScopedRejectReason::PermissionRevoked)
        );
    }
    assert_eq!(state.join_policy(), RoomScopedJoinPolicy::INVITE_ONLY);
}

/// Removal beats a concurrent addition (ADR 0055 plan slice S33a, owner
/// decision 30): an assignment of a role to MEMBER that OWNER's first device
/// authors without having seen its second device's unassignment of the same
/// role from MEMBER has no effect, whichever folds first, and only an
/// assignment that follows the unassignment gives the role back.
#[test]
fn removal_beats_a_concurrent_assignment_and_only_a_later_one_stands() {
    let space = build_small_space(member_permissions(0));
    let owner_second_device = device(9);
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let define = space.define_role("Stewards", RoomPermissions::MANAGE_SPACE);
    let role_id = define.unsigned.operation_id;
    let assign = role_assigned_control(role_id, MEMBER, member_accept_id);
    let first = space.owner_control(&assign, &define, vec![], 1_065);
    let first_id = first.unsigned.operation_id;
    let unassign = space_control_operation(
        &owner_second_device,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        &role_unassigned_control(first_id),
        None,
        vec![first_id],
        1_070,
    );
    let unassign_id = unassign.unsigned.operation_id;
    let concurrent = space.owner_control(&assign, &first, vec![], 1_075);
    let concurrent_id = concurrent.unsigned.operation_id;

    let ops = space.with(&[&define, &first, &unassign, &concurrent]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(state.is_effective(first_id));
    assert!(state.is_effective(unassign_id));
    assert_eq!(
        state.ineffective_reason(concurrent_id),
        Some(&ScopedRejectReason::ConcurrentRemoval)
    );
    assert!(state.member_roles(MEMBER).is_empty());
    let mut reversed = ops;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(space.room, &reversed).unwrap(), state);

    let later = space.owner_control(&assign, &concurrent, vec![unassign_id], 1_080);
    let ops = space.with(&[&define, &first, &unassign, &concurrent, &later]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(state.is_effective(later.unsigned.operation_id));
    assert_eq!(state.member_roles(MEMBER), BTreeSet::from([role_id]));
    assert_eq!(
        state.permission_of(MEMBER),
        Some(member_permissions(RoomPermissions::MANAGE_SPACE.bits()))
    );
}

/// Concurrent updates of one role that neither covers intersect their masks,
/// and the one with the greatest `(created_at_ms, operation_id)` names the
/// role (ADR 0055 plan slice S33a, owner decision 30); an update that follows
/// both replaces them.
#[test]
fn concurrent_role_updates_intersect_their_masks_and_the_latest_names_the_role() {
    let space = build_small_space(member_permissions(0));
    let owner_second_device = device(9);
    let crew = RoomPermissions::KICK
        .union(RoomPermissions::BAN)
        .union(RoomPermissions::INVITE);
    let define = space.define_role("Crew", crew);
    let role_id = define.unsigned.operation_id;
    let alpha = space.owner_control(
        &role_updated_control(
            role_id,
            "Alpha",
            RoomPermissions::KICK.union(RoomPermissions::BAN),
        ),
        &define,
        vec![],
        1_070,
    );
    let beta_update = role_updated_control(
        role_id,
        "Beta",
        RoomPermissions::BAN.union(RoomPermissions::INVITE),
    );
    let beta_at = |created_at_ms| {
        space_control_operation(
            &owner_second_device,
            OWNER,
            OWNER_MANIFEST,
            space.room,
            &beta_update,
            None,
            vec![role_id],
            created_at_ms,
        )
    };
    let beta = beta_at(1_080);

    let ops = space.with(&[&define, &alpha, &beta]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert_eq!(
        state.role(role_id),
        Some(ScopedSpaceRole {
            role_id,
            name: role_name("Beta"),
            permissions: RoomPermissions::BAN,
        })
    );
    let mut reversed = ops;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(space.room, &reversed).unwrap(), state);

    let gamma = space.owner_control(
        &role_updated_control(role_id, "Gamma", RoomPermissions::KICK),
        &alpha,
        vec![beta.unsigned.operation_id],
        1_090,
    );
    let ops = space.with(&[&define, &alpha, &beta, &gamma]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert_eq!(
        state.role(role_id),
        Some(ScopedSpaceRole {
            role_id,
            name: role_name("Gamma"),
            permissions: RoomPermissions::KICK,
        })
    );

    // On equal clocks the greater operation id names the role.
    let tied = beta_at(1_070);
    let ops = space.with(&[&define, &alpha, &tied]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    let name = if tied.unsigned.operation_id > alpha.unsigned.operation_id {
        "Beta"
    } else {
        "Alpha"
    };
    let role = state.role(role_id).unwrap();
    assert_eq!(role.name, role_name(name));
    assert_eq!(role.permissions, RoomPermissions::BAN);
}

/// Deleting a role ends every assignment of it and beats an assignment
/// concurrent with the deletion (ADR 0055 plan slice S33a, owner decision
/// 30); nothing that follows the deletion may name the role again.
#[test]
fn deleting_a_role_ends_its_assignments_and_beats_a_concurrent_one() {
    let space = build_small_space(member_permissions(0));
    let owner_second_device = device(9);
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let third_accept_id = space.third_accept_op.unsigned.operation_id;
    let define = space.define_role("Stewards", RoomPermissions::MANAGE_SPACE);
    let role_id = define.unsigned.operation_id;
    let assign = space.owner_control(
        &role_assigned_control(role_id, MEMBER, member_accept_id),
        &define,
        vec![],
        1_065,
    );
    let delete = space_control_operation(
        &owner_second_device,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        &role_deleted_control(role_id),
        None,
        vec![assign.unsigned.operation_id],
        1_070,
    );
    let delete_id = delete.unsigned.operation_id;
    let assign_third = role_assigned_control(role_id, THIRD, third_accept_id);
    let concurrent = space.owner_control(&assign_third, &assign, vec![], 1_075);

    let ops = space.with(&[&define, &assign, &delete, &concurrent]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(state.is_effective(delete_id));
    assert_eq!(state.role(role_id), None);
    assert_eq!(state.roles().count(), 0);
    assert!(state.member_roles(MEMBER).is_empty());
    assert_eq!(state.permission_of(MEMBER), Some(member_permissions(0)));
    assert_eq!(
        state.ineffective_reason(concurrent.unsigned.operation_id),
        Some(&ScopedRejectReason::ConcurrentRemoval)
    );
    let mut reversed = ops;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(space.room, &reversed).unwrap(), state);

    for control in [
        assign_third,
        role_updated_control(role_id, "Renamed", RoomPermissions::MANAGE_SPACE),
        role_deleted_control(role_id),
    ] {
        let after = space.owner_control(&control, &concurrent, vec![delete_id], 1_080);
        assert_eq!(
            authorize_scoped_operation(&state, &after),
            ScopedAuthorization::Reject(ScopedRejectReason::RoleDeleted)
        );
    }
}

/// An issuer puts into a role, and hands out a role carrying, only bits it
/// holds, and never touches its own roles to raise its own permissions (ADR
/// 0055 plan slice S33a, owner decision 30): MEMBER, whose role gives it
/// manage_roles and kick, defines and hands out a kick role, while every
/// operation of its granting ban, assigning itself a role or adding a bit to
/// its own role has no effect; THIRD, without manage_roles, is refused.
#[test]
fn issuers_grant_only_bits_they_hold_and_never_raise_their_own() {
    let space = build_small_space(member_permissions(0));
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let third_accept_id = space.third_accept_op.unsigned.operation_id;
    let managers = RoomPermissions::MANAGE_ROLES.union(RoomPermissions::KICK);
    let define_managers = space.define_role("Managers", managers);
    let managers_id = define_managers.unsigned.operation_id;
    let make_manager = space.owner_control(
        &role_assigned_control(managers_id, MEMBER, member_accept_id),
        &define_managers,
        vec![],
        1_065,
    );
    let define_banners = space.owner_control(
        &role_defined_control("Banners", RoomPermissions::BAN),
        &make_manager,
        vec![],
        1_070,
    );
    let banners_id = define_banners.unsigned.operation_id;
    let base = space.with(&[&define_managers, &make_manager, &define_banners]);
    let state = reduce_scoped_space(space.room, &base).unwrap();
    assert_eq!(
        state.permission_of(MEMBER),
        Some(member_permissions(managers.bits()))
    );

    // MEMBER's next Space operation, having seen all of that.
    let member_op = |control: &RoomScopedControlAction| {
        space.member_control(control, &space.member_accept_op, vec![banners_id], 1_080)
    };
    let kickers = member_op(&role_defined_control("Kickers", RoomPermissions::KICK));
    assert_eq!(
        authorize_scoped_operation(&state, &kickers),
        ScopedAuthorization::Admit
    );
    let with_view = managers.union(RoomPermissions::VIEW_CHANNEL);
    let kick_and_ban = RoomPermissions::KICK.union(RoomPermissions::BAN);
    for (control, reason) in [
        (
            role_defined_control("Bouncers", kick_and_ban),
            ScopedRejectReason::RoleGrantExceedsAuthor,
        ),
        (
            role_assigned_control(banners_id, THIRD, third_accept_id),
            ScopedRejectReason::RoleGrantExceedsAuthor,
        ),
        (
            role_assigned_control(managers_id, MEMBER, member_accept_id),
            ScopedRejectReason::RoleSelfEscalation,
        ),
        (
            role_updated_control(managers_id, "Managers", with_view),
            ScopedRejectReason::RoleSelfEscalation,
        ),
    ] {
        assert_eq!(
            authorize_scoped_operation(&state, &member_op(&control)),
            ScopedAuthorization::NoEffect(reason)
        );
    }
    // Renaming its own role adds no bit.
    let rename = member_op(&role_updated_control(managers_id, "Leads", managers));
    assert_eq!(
        authorize_scoped_operation(&state, &rename),
        ScopedAuthorization::Admit
    );
    let third_defines = space.third_control(
        &role_defined_control("Nobody", RoomPermissions::NONE),
        &space.third_accept_op,
        vec![banners_id],
        1_080,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &third_defines),
        ScopedAuthorization::Reject(ScopedRejectReason::RolePermissionDenied)
    );

    let kickers_id = kickers.unsigned.operation_id;
    let hand_out = space.member_control(
        &role_assigned_control(kickers_id, THIRD, third_accept_id),
        &kickers,
        vec![],
        1_085,
    );
    let mut ops = base;
    ops.extend([kickers, hand_out]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert_eq!(state.member_roles(THIRD), BTreeSet::from([kickers_id]));
    assert_eq!(
        state.permission_of(THIRD),
        Some(member_permissions(RoomPermissions::KICK.bits()))
    );
}

/// Only the owner appoints or removes an Admin, and only the owner kicks or
/// bans one or alters its roles (ADR 0055 plan slice S33a, owner decision
/// 30): MEMBER, holding kick, ban and manage_roles, has seen THIRD's
/// appointment, so its kick, ban and role changes of THIRD have no effect.
/// Once the owner removes the appointment, THIRD is an ordinary member and
/// MEMBER's kick stands; an appointment concurrent with the removal has no
/// effect, and one that follows it appoints THIRD again.
#[test]
fn only_the_owner_appoints_removes_kicks_or_bans_an_admin() {
    let bits = RoomPermissions::KICK.bits()
        | RoomPermissions::BAN.bits()
        | RoomPermissions::MANAGE_ROLES.bits();
    let space = build_small_space(member_permissions(bits));
    let owner_second_device = device(9);
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let third_accept_id = space.third_accept_op.unsigned.operation_id;
    let viewers = space.define_role("Viewers", RoomPermissions::VIEW_CHANNEL);
    let viewers_id = viewers.unsigned.operation_id;
    let pre_assign = space.owner_control(
        &role_assigned_control(viewers_id, THIRD, third_accept_id),
        &viewers,
        vec![],
        1_065,
    );
    let pre_assign_id = pre_assign.unsigned.operation_id;
    let appoint = space.owner_control(
        &admin_appointed_control(THIRD, third_accept_id),
        &pre_assign,
        vec![],
        1_070,
    );
    let appoint_id = appoint.unsigned.operation_id;
    let appointed = space.with(&[&viewers, &pre_assign, &appoint]);
    let state = reduce_scoped_space(space.room, &appointed).unwrap();
    assert!(state.is_admin(THIRD));

    let third_chain = vec![chain_cutoff(None, &space.third_key, 1)];
    // MEMBER's next Space operation, a denial of THIRD naming `causal_parent`.
    let member_denial = |kind, membership, causal_parent: &SignedRoomScopedOperation| {
        denial_operation(
            &space.member_key,
            MEMBER,
            MEMBER_MANIFEST,
            space.room,
            kind,
            THIRD,
            membership,
            third_chain.clone(),
            2,
            Some(member_accept_id),
            vec![causal_parent.unsigned.operation_id],
            causal_parent.unsigned.id_body.created_at_ms + 10,
        )
    };
    let member_op = |control: &RoomScopedControlAction| {
        space.member_control(control, &space.member_accept_op, vec![appoint_id], 1_080)
    };
    let genesis_id = space.genesis_op.unsigned.operation_id;
    for operation in [
        member_denial(
            RoomScopedDenialKind::GRANT_REVOKED,
            Some(third_accept_id),
            &appoint,
        ),
        member_denial(RoomScopedDenialKind::ACCOUNT_BANNED, None, &appoint),
        member_op(&role_assigned_control(viewers_id, THIRD, third_accept_id)),
        member_op(&role_unassigned_control(pre_assign_id)),
        member_op(&role_assigned_control(viewers_id, OWNER, genesis_id)),
    ] {
        assert_eq!(
            authorize_scoped_operation(&state, &operation),
            ScopedAuthorization::NoEffect(ScopedRejectReason::PrivilegedSubject)
        );
    }
    for control in [
        admin_appointed_control(MEMBER, member_accept_id),
        admin_removed_control(appoint_id),
    ] {
        assert_eq!(
            authorize_scoped_operation(&state, &member_op(&control)),
            ScopedAuthorization::Reject(ScopedRejectReason::AdminPermissionDenied)
        );
    }
    // The owner is no Admin itself, but may clear an Admin's roles and kick
    // one.
    let owner_op =
        |control: &RoomScopedControlAction| space.owner_control(control, &appoint, vec![], 1_080);
    let self_appointment = owner_op(&admin_appointed_control(OWNER, genesis_id));
    assert_eq!(
        authorize_scoped_operation(&state, &self_appointment),
        ScopedAuthorization::NoEffect(ScopedRejectReason::PrivilegedSubject)
    );
    let clear_roles = owner_op(&role_unassigned_control(pre_assign_id));
    assert_eq!(
        authorize_scoped_operation(&state, &clear_roles),
        ScopedAuthorization::Admit
    );
    let owner_kick = denial_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        RoomScopedDenialKind::GRANT_REVOKED,
        THIRD,
        Some(third_accept_id),
        third_chain.clone(),
        7,
        Some(appoint_id),
        vec![],
        1_080,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &owner_kick),
        ScopedAuthorization::Admit
    );

    let remove = space.owner_control(&admin_removed_control(appoint_id), &appoint, vec![], 1_085);
    let mut ops = appointed;
    ops.push(remove.clone());
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(!state.is_admin(THIRD));
    assert_eq!(state.permission_of(THIRD), Some(member_permissions(bits)));
    let member_kick = member_denial(
        RoomScopedDenialKind::GRANT_REVOKED,
        Some(third_accept_id),
        &remove,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &member_kick),
        ScopedAuthorization::Admit
    );

    let concurrent = space_control_operation(
        &owner_second_device,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        &admin_appointed_control(THIRD, third_accept_id),
        None,
        vec![appoint_id],
        1_090,
    );
    ops.push(concurrent.clone());
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert_eq!(
        state.ineffective_reason(concurrent.unsigned.operation_id),
        Some(&ScopedRejectReason::ConcurrentRemoval)
    );
    assert!(!state.is_admin(THIRD));
    let later = space.owner_control(
        &admin_appointed_control(THIRD, third_accept_id),
        &remove,
        vec![concurrent.unsigned.operation_id],
        1_095,
    );
    ops.push(later);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(state.is_admin(THIRD));
}

/// A role assignment ends with the membership incarnation it names (ADR 0055
/// plan slice S33a, owner decision 30): after a kick, MEMBER's rejoin brings
/// back no role, and its operations after the rejoin hold none of the old
/// assignment's bits, until a new assignment names the new incarnation.
#[test]
fn a_role_assignment_ends_with_the_incarnation_it_names() {
    let space = build_small_space(member_permissions(0));
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let define = space.define_role("Stewards", RoomPermissions::MANAGE_SPACE);
    let role_id = define.unsigned.operation_id;
    let assign = space.owner_control(
        &role_assigned_control(role_id, MEMBER, member_accept_id),
        &define,
        vec![],
        1_065,
    );
    let kick = denial_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member_accept_id),
        vec![chain_cutoff(None, &space.member_key, 1)],
        6,
        Some(assign.unsigned.operation_id),
        vec![],
        1_070,
    );
    let invite = invite_operation_by(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        MEMBER,
        7,
        Some(kick.unsigned.operation_id),
        vec![],
        [23; 32],
        1_075,
    );
    let invite_id = invite.unsigned.operation_id;
    let request = join_request(&space.member_key, space.room, invite_id, [33; 32], 1_080);
    let rejoin = acceptance_operation_at(
        &space.member_key,
        space.room,
        invite_id,
        MEMBER,
        MEMBER_MANIFEST,
        request,
        2,
        Some(member_accept_id),
        1_080,
    );
    let rejoin_id = rejoin.unsigned.operation_id;

    let ops = space.with(&[&define, &assign, &kick, &invite, &rejoin]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert_eq!(state.membership(MEMBER), Some(rejoin_id));
    assert!(state.member_roles(MEMBER).is_empty());
    assert_eq!(state.permission_of(MEMBER), Some(member_permissions(0)));
    let member_opens = space.member_control(
        &join_policy_control(RoomScopedJoinPolicy::OPEN),
        &rejoin,
        vec![],
        1_085,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &member_opens),
        ScopedAuthorization::Reject(ScopedRejectReason::SpaceJoinPolicyPermissionDenied)
    );

    let reassign = space.owner_control(
        &role_assigned_control(role_id, MEMBER, rejoin_id),
        &invite,
        vec![rejoin_id],
        1_085,
    );
    let ops = space.with(&[&define, &assign, &kick, &invite, &rejoin, &reassign]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert_eq!(state.member_roles(MEMBER), BTreeSet::from([role_id]));
    assert_eq!(
        state.permission_of(MEMBER),
        Some(member_permissions(RoomPermissions::MANAGE_SPACE.bits()))
    );
}

/// A role or Admin operation binds the role, assignment or appointment it
/// names (ADR 0055 plan slice S33a, owner decision 30): it waits for one that
/// has not arrived, is rejected when it names an operation of another kind or
/// one its author had not seen, and an assignment names a membership of its
/// own subject.
#[test]
fn role_operations_bind_the_role_assignment_or_appointment_they_name() {
    let space = build_small_space(member_permissions(0));
    let owner_second_device = device(9);
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let third_accept_id = space.third_accept_op.unsigned.operation_id;
    let unarrived = RoomOperationId::from_bytes([200; 32]);
    let define = space.define_role("Stewards", RoomPermissions::MANAGE_SPACE);
    let role_id = define.unsigned.operation_id;
    let assign = space.owner_control(
        &role_assigned_control(role_id, MEMBER, member_accept_id),
        &define,
        vec![],
        1_065,
    );
    let assign_id = assign.unsigned.operation_id;
    let appoint = space.owner_control(
        &admin_appointed_control(THIRD, third_accept_id),
        &assign,
        vec![],
        1_070,
    );
    let appoint_id = appoint.unsigned.operation_id;
    let state =
        reduce_scoped_space(space.room, &space.with(&[&define, &assign, &appoint])).unwrap();
    // OWNER's next Space operation.
    let verdict = |control: RoomScopedControlAction| {
        let operation = space.owner_control(&control, &appoint, vec![], 1_080);
        authorize_scoped_operation(&state, &operation)
    };

    for control in [
        role_updated_control(unarrived, "Stewards", RoomPermissions::MANAGE_SPACE),
        role_deleted_control(unarrived),
        role_assigned_control(unarrived, MEMBER, member_accept_id),
        role_assigned_control(role_id, MEMBER, unarrived),
        role_unassigned_control(unarrived),
        admin_appointed_control(THIRD, unarrived),
        admin_removed_control(unarrived),
    ] {
        assert_eq!(
            verdict(control),
            ScopedAuthorization::Pending {
                missing: vec![(space_scope(space.room), unarrived)],
            }
        );
    }
    let invite_id = space.member_invite_op.unsigned.operation_id;
    for control in [
        role_updated_control(invite_id, "Stewards", RoomPermissions::MANAGE_SPACE),
        role_assigned_control(appoint_id, MEMBER, member_accept_id),
        role_unassigned_control(role_id),
        admin_removed_control(assign_id),
    ] {
        assert_eq!(
            verdict(control),
            ScopedAuthorization::Reject(ScopedRejectReason::InvalidRoleContext)
        );
    }
    assert_eq!(
        verdict(role_assigned_control(role_id, MEMBER, third_accept_id)),
        ScopedAuthorization::Reject(ScopedRejectReason::MembershipMismatch)
    );
    // OWNER's second device has seen none of it.
    for control in [
        role_updated_control(role_id, "Stewards", RoomPermissions::MANAGE_SPACE),
        role_unassigned_control(assign_id),
        admin_removed_control(appoint_id),
    ] {
        let blind = space_control_operation(
            &owner_second_device,
            OWNER,
            OWNER_MANIFEST,
            space.room,
            &control,
            None,
            vec![],
            1_080,
        );
        assert_eq!(
            authorize_scoped_operation(&state, &blind),
            ScopedAuthorization::Reject(ScopedRejectReason::RoleReferenceNotCovered)
        );
    }
}

// ADR 0055 plan slice S34a, owner decision 33: every loss reaches a channel
// through a record there, and content checks the bits it needs.

/// A read-write access grant in `channel` of `subject`'s incarnation
/// `membership`, by `key`'s device of `account`, right after `previous` in
/// that device's channel chain -- its first operation there for `None` --
/// naming `causal_parents`: [`grant_operation`] by any member (see
/// [`access_grant_operation_by`]).
#[allow(clippy::too_many_arguments)]
fn grant_operation_by(
    key: &DeviceKeyBundle,
    account: AccountId,
    manifest: ManifestId,
    room: RoomId,
    channel: RoomChannelId,
    subject: AccountId,
    membership: RoomOperationId,
    previous: Option<&SignedRoomScopedOperation>,
    causal_parents: Vec<RoomOperationId>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    access_grant_operation_by(
        key,
        account,
        manifest,
        room,
        channel,
        member_grantee(subject, membership),
        RoomChannelAccessMode::READ_WRITE,
        previous,
        causal_parents,
        created_at_ms,
    )
}

/// A channel placement by `key`'s device of `account`, right after
/// `previous` in its channel chain, naming `causal_parents`.
#[allow(clippy::too_many_arguments)]
fn placement_operation_by(
    key: &DeviceKeyBundle,
    account: AccountId,
    manifest: ManifestId,
    room: RoomId,
    channel: RoomChannelId,
    previous: Option<&SignedRoomScopedOperation>,
    causal_parents: Vec<RoomOperationId>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let control = RoomScopedControlAction::channel_placement_set(&RoomChannelPlacementSetAction {
        version: WireVersion::new(),
        category_id: None,
        order_key: OrderKey::first(),
    })
    .unwrap();
    build_operation(
        channel_scope(room, channel),
        key,
        account,
        manifest,
        previous.map_or(1, |previous| previous.unsigned.id_body.author_seq + 1),
        previous.map(|previous| previous.unsigned.operation_id),
        causal_parents,
        channel_grant_authority(room, channel),
        created_at_ms,
        RoomOperationKind::GOVERNANCE,
        governance_body(&control),
    )
}

/// The small Space with a channel of OWNER's, which OWNER granted MEMBER
/// (ADR 0055 plan slice S34c), and a `Channel crew` role --
/// `manage_channels` -- OWNER assigned to MEMBER: MEMBER, a moderator of
/// channels only through that role.
struct CrewSpace {
    space: SmallSpace,
    channel: RoomChannelId,
    channel_op: SignedRoomScopedOperation,
    member_grant: SignedRoomScopedOperation,
    define: SignedRoomScopedOperation,
    assign: SignedRoomScopedOperation,
}

impl CrewSpace {
    fn operations(&self) -> Vec<SignedRoomScopedOperation> {
        let mut operations = self.space.operations();
        operations.extend([
            self.channel_op.clone(),
            self.member_grant.clone(),
            self.define.clone(),
            self.assign.clone(),
        ]);
        operations
    }

    /// The fixture's operations followed by `extra`.
    fn with(&self, extra: &[&SignedRoomScopedOperation]) -> Vec<SignedRoomScopedOperation> {
        let mut operations = self.operations();
        operations.extend(extra.iter().copied().cloned());
        operations
    }

    /// OWNER's record, in the channel, of `revocation` for MEMBER keeping
    /// MEMBER's channel-authority chain up to `cutoff` (nothing for 0), right
    /// after `previous` in the channel chain of OWNER's device `key`.
    fn member_record(
        &self,
        key: &DeviceKeyBundle,
        revocation: RoomOperationId,
        cutoff: u64,
        previous: Option<&SignedRoomScopedOperation>,
        causal_parents: Vec<RoomOperationId>,
    ) -> SignedRoomScopedOperation {
        let cutoffs = if cutoff == 0 {
            vec![]
        } else {
            vec![chain_cutoff(None, &self.space.member_key, cutoff)]
        };
        revocation_record_operation(
            key,
            OWNER,
            OWNER_MANIFEST,
            self.space.room,
            self.channel,
            revocation,
            MEMBER,
            cutoffs,
            previous.map_or(1, |previous| previous.unsigned.id_body.author_seq + 1),
            previous.map(|previous| previous.unsigned.operation_id),
            causal_parents,
            1_100,
        )
    }
}

fn build_crew_space() -> CrewSpace {
    let space = build_small_space(member_permissions(0));
    let (channel_op, channel) = channel_created_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        [4; 32],
        1_010,
    );
    let member_grant = grant_operation(
        &space.owner_key,
        space.room,
        channel,
        MEMBER,
        space.member_accept_op.unsigned.operation_id,
        2,
        Some(channel_op.unsigned.operation_id),
        1_055,
    );
    let define = space.define_role("Channel crew", RoomPermissions::MANAGE_CHANNELS);
    let assign = space.owner_control(
        &role_assigned_control(
            define.unsigned.operation_id,
            MEMBER,
            space.member_accept_op.unsigned.operation_id,
        ),
        &define,
        vec![],
        1_065,
    );
    CrewSpace {
        space,
        channel,
        channel_op,
        member_grant,
        define,
        assign,
    }
}

/// A role taken from a moderator reaches a channel through the
/// unassignment's record there (ADR 0055 plan slice S34a, owner decision
/// 33): MEMBER, who reads the channel through OWNER's grant, grants THIRD
/// the channel through its role, then acts in the channel again
/// concurrently with the unassignment. With no record the channel cannot
/// tell which of the two the unassignment had seen, so both wait; a record
/// keeping the first gives it back its effect and leaves the second without
/// one; one keeping neither takes both; and concurrent records intersect.
#[test]
fn a_demoted_moderators_channel_actions_stand_as_the_unassignments_record_says() {
    let crew = build_crew_space();
    let space = &crew.space;
    let channel_op_id = crew.channel_op.unsigned.operation_id;
    let owner_second_device = device(9);
    let third_incarnation = space.third_accept_op.unsigned.operation_id;
    // MEMBER's first two operations in the channel's scope, after OWNER's
    // grant of it, the scope's head.
    let grant = grant_operation_by(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        crew.channel,
        THIRD,
        third_incarnation,
        None,
        vec![crew.member_grant.unsigned.operation_id],
        1_070,
    );
    let grant_id = grant.unsigned.operation_id;
    let placement = placement_operation_by(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        crew.channel,
        Some(&grant),
        vec![],
        1_080,
    );
    let placement_id = placement.unsigned.operation_id;
    let state = reduce_scoped_space(space.room, &crew.with(&[&grant, &placement])).unwrap();
    assert_eq!(
        state.channel_lane_basis(crew.channel, THIRD),
        Some(third_incarnation)
    );
    assert!(state.is_effective(placement_id));

    let unassign = space.owner_control(
        &role_unassigned_control(crew.assign.unsigned.operation_id),
        &crew.assign,
        vec![],
        1_075,
    );
    let unassign_id = unassign.unsigned.operation_id;
    let demoted = crew.with(&[&grant, &placement, &unassign]);
    let state = reduce_scoped_space(space.room, &demoted).unwrap();
    assert!(state.member_roles(MEMBER).is_empty());
    for operation_id in [grant_id, placement_id] {
        assert!(!state.is_admitted(operation_id));
        assert_eq!(state.rejection_reason(operation_id), None);
    }
    assert_eq!(state.channel_lane_basis(crew.channel, THIRD), None);
    assert_eq!(
        state.unrecorded_losses(crew.channel),
        BTreeSet::from([(unassign_id, MEMBER)])
    );
    assert_eq!(state.loss_subjects(unassign_id), BTreeSet::from([MEMBER]));

    // The unassignment's author had admitted the grant, not the placement.
    let keeping_grant = crew.member_record(
        &space.owner_key,
        unassign_id,
        1,
        Some(&crew.member_grant),
        vec![grant_id],
    );
    let mut recorded = demoted.clone();
    recorded.push(keeping_grant.clone());
    let state = reduce_scoped_space(space.room, &recorded).unwrap();
    assert!(state.is_effective(grant_id));
    assert_eq!(
        state.channel_lane_basis(crew.channel, THIRD),
        Some(third_incarnation)
    );
    assert_eq!(
        state.ineffective_reason(placement_id),
        Some(&ScopedRejectReason::PermissionRevoked)
    );
    assert!(state.unrecorded_losses(crew.channel).is_empty());
    let mut reversed = recorded;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(space.room, &reversed).unwrap(), state);

    // A record keeping nothing of MEMBER's chain takes both.
    let keeping_nothing = crew.member_record(
        &space.owner_key,
        unassign_id,
        0,
        Some(&crew.member_grant),
        vec![],
    );
    let mut cut = demoted.clone();
    cut.push(keeping_nothing);
    let state = reduce_scoped_space(space.room, &cut).unwrap();
    for operation_id in [grant_id, placement_id] {
        assert_eq!(
            state.ineffective_reason(operation_id),
            Some(&ScopedRejectReason::PermissionRevoked)
        );
    }
    assert_eq!(state.channel_lane_basis(crew.channel, THIRD), None);

    // Concurrent records of one loss intersect: one keeping both of MEMBER's
    // operations and one keeping only the grant keep only the grant.
    let keeping_both = crew.member_record(
        &owner_second_device,
        unassign_id,
        2,
        None,
        vec![channel_op_id, placement_id],
    );
    let mut both = demoted.clone();
    both.push(keeping_both.clone());
    let state = reduce_scoped_space(space.room, &both).unwrap();
    assert!(state.is_effective(placement_id));
    both.push(keeping_grant);
    let state = reduce_scoped_space(space.room, &both).unwrap();
    let record = state
        .revocation_record(unassign_id, crew.channel, MEMBER)
        .unwrap();
    assert_eq!(record.record_operation_ids.len(), 2);
    assert!(state.is_effective(grant_id));
    assert_eq!(
        state.ineffective_reason(placement_id),
        Some(&ScopedRejectReason::PermissionRevoked)
    );
}

/// A kick reaches a channel only through its record there, even for a
/// member acting through a role (ADR 0055 plan slice S34a, owner decision
/// 33): MEMBER's placement, concurrent with its kick, waits while the
/// channel holds no record of the kick -- the kick is never skipped as if it
/// had not reached the channel -- and has no effect once a record that had
/// not admitted it arrives.
#[test]
fn a_kicked_role_holder_cannot_act_in_a_channel_without_the_kicks_record() {
    let crew = build_crew_space();
    let space = &crew.space;
    let kick = denial_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(space.member_accept_op.unsigned.operation_id),
        vec![chain_cutoff(None, &space.member_key, 1)],
        6,
        Some(crew.assign.unsigned.operation_id),
        vec![],
        1_070,
    );
    let kick_id = kick.unsigned.operation_id;
    let placement = placement_operation_by(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        crew.channel,
        None,
        vec![crew.member_grant.unsigned.operation_id],
        1_080,
    );
    let placement_id = placement.unsigned.operation_id;
    let state = reduce_scoped_space(space.room, &crew.with(&[&placement])).unwrap();
    assert!(state.is_effective(placement_id));

    let kicked = crew.with(&[&kick, &placement]);
    let state = reduce_scoped_space(space.room, &kicked).unwrap();
    assert!(!state.is_member(MEMBER));
    assert!(!state.is_admitted(placement_id));
    assert_eq!(state.rejection_reason(placement_id), None);
    assert_eq!(
        authorize_scoped_operation(&state, &placement),
        ScopedAuthorization::Pending { missing: vec![] }
    );
    assert_eq!(
        state.unrecorded_losses(crew.channel),
        BTreeSet::from([(kick_id, MEMBER)])
    );

    let record = crew.member_record(
        &space.owner_key,
        kick_id,
        0,
        Some(&crew.member_grant),
        vec![],
    );
    let mut recorded = kicked;
    recorded.push(record);
    let state = reduce_scoped_space(space.room, &recorded).unwrap();
    assert_eq!(
        state.ineffective_reason(placement_id),
        Some(&ScopedRejectReason::AfterDenialCutoff)
    );
    assert!(state.unrecorded_losses(crew.channel).is_empty());
}

/// A role's `delete_others_messages` reaches content (ADR 0055 plan slice
/// S34a): MEMBER, a janitor through its role, deletes OWNER's message from
/// its own lane. Once the role is taken away, the channel's record of the
/// unassignment decides: the tombstone it keeps stands, and a later one of
/// another message of OWNER's has no effect; with no record both wait.
#[test]
fn a_roles_delete_others_messages_admits_a_tombstone_until_the_unassignments_record() {
    let world = build_world();
    let accept_id = world.accept_op.unsigned.operation_id;
    let define = space_control_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        &role_defined_control("Janitors", RoomPermissions::DELETE_OTHERS_MESSAGES),
        Some(&world.category_op),
        vec![accept_id],
        1_090,
    );
    let assign = space_control_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        &role_assigned_control(define.unsigned.operation_id, MEMBER, accept_id),
        Some(&define),
        vec![],
        1_095,
    );
    let owner_identity = |nonce| RoomScopedMessageIdBody {
        version: WireVersion::new(),
        room_id: world.room,
        channel_id: world.channel,
        author_account_id: OWNER,
        nonce,
    };
    let second_owner_message = message_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        world.owner_incarnation(),
        3,
        Some(world.owner_message.unsigned.operation_id),
        [65; 32],
        1_096,
        world.epoch_id,
    );
    let first_delete = tombstone_operation(
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        world.room,
        world.channel,
        accept_id,
        3,
        Some(world.member_message.unsigned.operation_id),
        owner_identity([61; 32]),
        world.owner_message.unsigned.operation_id,
        1_100,
    );
    let second_delete = tombstone_operation(
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        world.room,
        world.channel,
        accept_id,
        4,
        Some(first_delete.unsigned.operation_id),
        owner_identity([65; 32]),
        second_owner_message.unsigned.operation_id,
        1_110,
    );
    let assigned = world.with(&[&define, &assign, &second_owner_message, &first_delete]);
    let state = reduce_scoped_space(world.room, &assigned).unwrap();
    assert!(state.is_effective(first_delete.unsigned.operation_id));
    assert!(state.is_message_deleted(world.owner_message.unsigned.operation_id));

    let unassign = space_control_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        &role_unassigned_control(assign.unsigned.operation_id),
        Some(&assign),
        vec![],
        1_105,
    );
    let unassign_id = unassign.unsigned.operation_id;
    let extra = [
        &define,
        &assign,
        &second_owner_message,
        &first_delete,
        &second_delete,
        &unassign,
    ];
    let state = reduce_scoped_space(world.room, &world.with(&extra)).unwrap();
    assert!(state.is_effective(unassign_id));
    for tombstone in [&first_delete, &second_delete] {
        let tombstone_id = tombstone.unsigned.operation_id;
        assert!(!state.is_admitted(tombstone_id));
        assert_eq!(state.rejection_reason(tombstone_id), None);
    }
    assert!(!state.is_message_deleted(world.owner_message.unsigned.operation_id));

    // The unassignment's record keeps MEMBER's lane up to its first delete.
    let record = world.member_lane_record(&unassign, 3);
    let mut recorded = world.with(&extra);
    recorded.push(record);
    let state = reduce_scoped_space(world.room, &recorded).unwrap();
    assert!(state.is_effective(first_delete.unsigned.operation_id));
    assert!(state.is_message_deleted(world.owner_message.unsigned.operation_id));
    assert_eq!(
        state.ineffective_reason(second_delete.unsigned.operation_id),
        Some(&ScopedRejectReason::PermissionRevoked)
    );
    assert!(!state.is_message_deleted(second_owner_message.unsigned.operation_id));
    // MEMBER's own messages need no role: `send_message` is the default's.
    assert!(state.is_effective(world.member_message.unsigned.operation_id));
    let mut reversed = recorded;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(world.room, &reversed).unwrap(), state);
}

/// A publication needs `send_message` at its lane position (ADR 0055 plan
/// slice S34a): in a Space whose members may only view, MEMBER may open its
/// lane but its message is rejected, while OWNER's stands; a role giving
/// `send_message` lets the very same message in.
#[test]
fn a_publication_needs_send_message() {
    let world = build_world_with(RoomPermissions::VIEW_CHANNEL);
    let accept_id = world.accept_op.unsigned.operation_id;
    let member_message_id = world.member_message.unsigned.operation_id;
    let state = reduce_scoped_space(world.room, &world.operations()).unwrap();
    assert!(state.is_effective(world.member_open.unsigned.operation_id));
    assert!(state.is_effective(world.owner_message.unsigned.operation_id));
    assert!(!state.is_admitted(member_message_id));
    assert_eq!(
        state.rejection_reason(member_message_id),
        Some(&ScopedRejectReason::SendMessagePermissionDenied)
    );

    let define = space_control_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        &role_defined_control("Speakers", RoomPermissions::SEND_MESSAGE),
        Some(&world.category_op),
        vec![accept_id],
        1_090,
    );
    let assign = space_control_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        &role_assigned_control(define.unsigned.operation_id, MEMBER, accept_id),
        Some(&define),
        vec![],
        1_095,
    );
    let state = reduce_scoped_space(world.room, &world.with(&[&define, &assign])).unwrap();
    assert!(state.is_effective(member_message_id));
}

/// A governance operation naming an operation of another scope as a direct
/// dependency is rejected, as content already is (ADR 0055 plan slice
/// S34a): a channel's placement naming a Space-scope operation, a Space-scope
/// invite naming a channel's operation, and a record naming its own
/// revocation, which it binds by its id alone. Each waits while that
/// dependency is missing.
#[test]
fn governance_with_a_cross_scope_causal_parent_is_rejected() {
    let world = build_world();
    let category_id = world.category_op.unsigned.operation_id;
    let placement_id = world.placement_op.unsigned.operation_id;
    let kick = world.kick_member(&world.category_op, 1_100);
    let kick_id = kick.unsigned.operation_id;
    let placement = placement_operation_by(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        Some(&world.placement_op),
        vec![category_id],
        1_100,
    );
    let invite = invite_operation_by(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        THIRD,
        5,
        Some(kick_id),
        vec![placement_id],
        [26; 32],
        1_110,
    );
    let record = revocation_record_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        kick_id,
        MEMBER,
        vec![],
        6,
        Some(world.placement_op.unsigned.operation_id),
        vec![kick_id],
        1_110,
    );
    let ops = world.with(&[&kick, &placement, &invite, &record]);
    let state = reduce_scoped_space(world.room, &ops).unwrap();
    for operation in [&placement, &invite, &record] {
        let operation_id = operation.unsigned.operation_id;
        assert!(!state.is_admitted(operation_id));
        assert_eq!(
            state.rejection_reason(operation_id),
            Some(&ScopedRejectReason::CrossScopeDependency)
        );
    }
    let mut reversed = ops;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(world.room, &reversed).unwrap(), state);

    let without_kick = reduce_scoped_space(world.room, &world.operations()).unwrap();
    assert_eq!(
        authorize_scoped_operation(&without_kick, &record),
        ScopedAuthorization::Pending {
            missing: vec![(channel_scope(world.room, world.channel), kick_id)],
        }
    );
}

// ADR 0055 plan slice S33b: a denial's own author records it, and what an
// unassignment or an Admin removal names.

/// A denial's own author records it in a channel's scope without
/// manage_channels (ADR 0055 plan slices S33b and S34a): MEMBER, whose role
/// gives it kick alone, kicks THIRD, and its record of the kick in a channel
/// where THIRD holds a grant of its own stands, so the channel no longer
/// waits on the kick; MEMBER reads that channel through a grant to everyone,
/// as a record needs access to its channel (plan slice S34c). The record is
/// MEMBER's own chain in that channel, though it holds no lane there, so once
/// OWNER kicks MEMBER that chain waits on a record of MEMBER's kick there,
/// and the record with it. Its record of OWNER's kick of THIRD is refused as
/// before: anyone but the denial's own author still needs manage_channels.
#[test]
fn a_denials_own_author_records_it_without_manage_channels() {
    let space = build_small_space(member_permissions(0));
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let third_accept_id = space.third_accept_op.unsigned.operation_id;
    let third_chain = vec![chain_cutoff(None, &space.third_key, 1)];
    let (channel_op, channel) = channel_created_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        [4; 32],
        1_010,
    );
    let third_grant = grant_operation(
        &space.owner_key,
        space.room,
        channel,
        THIRD,
        third_accept_id,
        2,
        Some(channel_op.unsigned.operation_id),
        1_055,
    );
    let everyone = access_grant_operation_by(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        channel,
        RoomChannelAccessGrantee::Everyone,
        RoomChannelAccessMode::READ_WRITE,
        Some(&third_grant),
        vec![],
        1_056,
    );
    let everyone_id = everyone.unsigned.operation_id;
    let define = space.define_role("Moderators", RoomPermissions::KICK);
    let assign = space.owner_control(
        &role_assigned_control(define.unsigned.operation_id, MEMBER, member_accept_id),
        &define,
        vec![],
        1_065,
    );
    let assign_id = assign.unsigned.operation_id;
    let member_kick = denial_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        RoomScopedDenialKind::GRANT_REVOKED,
        THIRD,
        Some(third_accept_id),
        third_chain.clone(),
        2,
        Some(member_accept_id),
        vec![assign_id],
        1_070,
    );
    let member_kick_id = member_kick.unsigned.operation_id;
    let base = [&channel_op, &third_grant, &everyone, &define, &assign];
    let mut kicked = base.to_vec();
    kicked.push(&member_kick);
    let state = reduce_scoped_space(space.room, &space.with(&kicked)).unwrap();
    assert!(state.is_effective(member_kick_id));
    assert!(!state.is_member(THIRD));
    assert_eq!(
        state.unrecorded_losses(channel),
        BTreeSet::from([(member_kick_id, THIRD)])
    );

    // MEMBER's first operation in the channel's scope: THIRD wrote nothing
    // there, so the record lists nothing of its. It names only the channel's
    // head, never the kick in the Space's scope.
    let member_record = |revocation_id| {
        revocation_record_operation(
            &space.member_key,
            MEMBER,
            MEMBER_MANIFEST,
            space.room,
            channel,
            revocation_id,
            THIRD,
            vec![],
            1,
            None,
            vec![everyone_id],
            1_075,
        )
    };
    let record = member_record(member_kick_id);
    let record_id = record.unsigned.operation_id;
    assert_eq!(
        authorize_scoped_operation(&state, &record),
        ScopedAuthorization::Admit
    );
    kicked.push(&record);
    let state = reduce_scoped_space(space.room, &space.with(&kicked)).unwrap();
    assert!(state.is_effective(record_id));
    assert!(
        state
            .revocation_record(member_kick_id, channel, THIRD)
            .is_some()
    );
    assert!(state.unrecorded_losses(channel).is_empty());

    // The record is MEMBER's own chain in the channel's scope, though it
    // holds no lane there: once OWNER kicks MEMBER, that chain -- the record
    // with it -- waits on a record of MEMBER's kick there.
    let member_kicked = denial_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member_accept_id),
        vec![chain_cutoff(None, &space.member_key, 2)],
        6,
        Some(assign_id),
        vec![member_kick_id],
        1_080,
    );
    let member_kicked_id = member_kicked.unsigned.operation_id;
    kicked.push(&member_kicked);
    let state = reduce_scoped_space(space.room, &space.with(&kicked)).unwrap();
    assert!(state.is_effective(member_kicked_id));
    assert!(!state.is_admitted(record_id));
    assert_eq!(state.rejection_reason(record_id), None);
    assert_eq!(
        state.unrecorded_losses(channel),
        BTreeSet::from([(member_kick_id, THIRD), (member_kicked_id, MEMBER)])
    );

    let owner_kick = denial_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        RoomScopedDenialKind::GRANT_REVOKED,
        THIRD,
        Some(third_accept_id),
        third_chain,
        6,
        Some(assign_id),
        vec![],
        1_070,
    );
    let owner_kick_id = owner_kick.unsigned.operation_id;
    let mut owner_kicked = base.to_vec();
    owner_kicked.push(&owner_kick);
    let state = reduce_scoped_space(space.room, &space.with(&owner_kicked)).unwrap();
    assert_eq!(
        state.unrecorded_losses(channel),
        BTreeSet::from([(owner_kick_id, THIRD)])
    );
    assert_eq!(
        authorize_scoped_operation(&state, &member_record(owner_kick_id)),
        ScopedAuthorization::Reject(ScopedRejectReason::RevocationCutoffPermissionDenied)
    );
}

/// What an unassignment or an Admin removal names (ADR 0055 plan slice
/// S33b): every assignment of the role to the member's current incarnation,
/// or every Admin appointment of it, that no removal ended -- the assignment
/// that follows an unassignment, not the one it ended -- and nothing once the
/// role is deleted or the appointment removed.
#[test]
fn role_assignments_and_admin_appointments_name_what_still_stands() {
    let space = build_small_space(member_permissions(0));
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let third_accept_id = space.third_accept_op.unsigned.operation_id;
    let define = space.define_role("Stewards", RoomPermissions::MANAGE_SPACE);
    let role_id = define.unsigned.operation_id;
    let assign = role_assigned_control(role_id, MEMBER, member_accept_id);
    let first = space.owner_control(&assign, &define, vec![], 1_065);
    let unassign = space.owner_control(
        &role_unassigned_control(first.unsigned.operation_id),
        &first,
        vec![],
        1_070,
    );
    let second = space.owner_control(&assign, &unassign, vec![], 1_075);
    let appoint = space.owner_control(
        &admin_appointed_control(THIRD, third_accept_id),
        &second,
        vec![],
        1_080,
    );
    let appoint_id = appoint.unsigned.operation_id;
    let granted = [&define, &first, &unassign, &second, &appoint];
    let state = reduce_scoped_space(space.room, &space.with(&granted)).unwrap();
    assert_eq!(
        state.role_assignments(MEMBER, role_id),
        BTreeSet::from([second.unsigned.operation_id])
    );
    assert!(state.role_assignments(THIRD, role_id).is_empty());
    assert_eq!(
        state.admin_appointments(THIRD),
        BTreeSet::from([appoint_id])
    );
    assert!(state.admin_appointments(MEMBER).is_empty());

    let delete = space.owner_control(&role_deleted_control(role_id), &appoint, vec![], 1_085);
    let remove = space.owner_control(&admin_removed_control(appoint_id), &delete, vec![], 1_090);
    let mut removed = granted.to_vec();
    removed.extend([&delete, &remove]);
    let state = reduce_scoped_space(space.room, &space.with(&removed)).unwrap();
    assert!(state.role_assignments(MEMBER, role_id).is_empty());
    assert!(state.admin_appointments(THIRD).is_empty());
}

// ADR 0055 plan slice S34c, owner decision 32: a channel's access list, its
// sources of access and private channels.

/// A channel access grantee: `account`'s membership incarnation
/// `membership`.
fn member_grantee(account: AccountId, membership: RoomOperationId) -> RoomChannelAccessGrantee {
    RoomChannelAccessGrantee::Member {
        account_id: account,
        membership_operation_id: membership,
    }
}

/// A control operation in `channel`'s scope by `key`'s device of
/// `account`, right after `previous` in that device's channel chain -- its
/// first operation there for `None` -- naming `causal_parents`.
#[allow(clippy::too_many_arguments)]
fn channel_control_operation(
    key: &DeviceKeyBundle,
    account: AccountId,
    manifest: ManifestId,
    room: RoomId,
    channel: RoomChannelId,
    control: &RoomScopedControlAction,
    previous: Option<&SignedRoomScopedOperation>,
    causal_parents: Vec<RoomOperationId>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    build_operation(
        channel_scope(room, channel),
        key,
        account,
        manifest,
        previous.map_or(1, |previous| previous.unsigned.id_body.author_seq + 1),
        previous.map(|previous| previous.unsigned.operation_id),
        causal_parents,
        channel_grant_authority(room, channel),
        created_at_ms,
        RoomOperationKind::GOVERNANCE,
        governance_body(control),
    )
}

/// An access grant in `channel` to `grantee`, read-write or read-only as
/// `mode` says, by `key`'s device of `account` (see
/// [`channel_control_operation`]).
#[allow(clippy::too_many_arguments)]
fn access_grant_operation_by(
    key: &DeviceKeyBundle,
    account: AccountId,
    manifest: ManifestId,
    room: RoomId,
    channel: RoomChannelId,
    grantee: RoomChannelAccessGrantee,
    mode: RoomChannelAccessMode,
    previous: Option<&SignedRoomScopedOperation>,
    causal_parents: Vec<RoomOperationId>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let action = RoomChannelAccessGrantedAction {
        version: WireVersion::new(),
        grantee,
        history: RoomHistoryEntitlement::ALL_RETAINED,
        mode,
    };
    let control = RoomScopedControlAction::channel_access_granted(&action).unwrap();
    channel_control_operation(
        key,
        account,
        manifest,
        room,
        channel,
        &control,
        previous,
        causal_parents,
        created_at_ms,
    )
}

/// A revocation in `channel` of the access grant `grant`, by `key`'s device
/// of `account` (see [`channel_control_operation`]).
#[allow(clippy::too_many_arguments)]
fn access_revocation_operation_by(
    key: &DeviceKeyBundle,
    account: AccountId,
    manifest: ManifestId,
    room: RoomId,
    channel: RoomChannelId,
    grant: RoomOperationId,
    previous: Option<&SignedRoomScopedOperation>,
    causal_parents: Vec<RoomOperationId>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let action = RoomChannelAccessRevokedAction {
        version: WireVersion::new(),
        grant_operation_id: grant,
    };
    let control = RoomScopedControlAction::channel_access_revoked(&action).unwrap();
    channel_control_operation(
        key,
        account,
        manifest,
        room,
        channel,
        &control,
        previous,
        causal_parents,
        created_at_ms,
    )
}

/// The small Space with a channel of OWNER's and its first key epoch, which
/// no grant opens to anyone yet: private, read by OWNER alone.
struct ChannelSpace {
    space: SmallSpace,
    channel: RoomChannelId,
    channel_op: SignedRoomScopedOperation,
    epoch_op: SignedRoomScopedOperation,
    epoch_id: ChannelKeyEpochId,
}

impl ChannelSpace {
    fn operations(&self) -> Vec<SignedRoomScopedOperation> {
        let mut operations = self.space.operations();
        operations.extend([self.channel_op.clone(), self.epoch_op.clone()]);
        operations
    }

    /// The fixture's operations followed by `extra`.
    fn with(&self, extra: &[&SignedRoomScopedOperation]) -> Vec<SignedRoomScopedOperation> {
        let mut operations = self.operations();
        operations.extend(extra.iter().copied().cloned());
        operations
    }

    /// OWNER's first device's grant of the channel to `grantee`, right after
    /// `previous` in its channel chain, naming `causal_parents`.
    fn owner_grant(
        &self,
        grantee: RoomChannelAccessGrantee,
        mode: RoomChannelAccessMode,
        previous: &SignedRoomScopedOperation,
        causal_parents: Vec<RoomOperationId>,
        created_at_ms: u64,
    ) -> SignedRoomScopedOperation {
        access_grant_operation_by(
            &self.space.owner_key,
            OWNER,
            OWNER_MANIFEST,
            self.space.room,
            self.channel,
            grantee,
            mode,
            Some(previous),
            causal_parents,
            created_at_ms,
        )
    }

    /// OWNER's first device's revocation of `grant`, right after `previous`
    /// in its channel chain, naming `causal_parents`.
    fn owner_revocation(
        &self,
        grant: &SignedRoomScopedOperation,
        previous: &SignedRoomScopedOperation,
        causal_parents: Vec<RoomOperationId>,
        created_at_ms: u64,
    ) -> SignedRoomScopedOperation {
        access_revocation_operation_by(
            &self.space.owner_key,
            OWNER,
            OWNER_MANIFEST,
            self.space.room,
            self.channel,
            grant.unsigned.operation_id,
            Some(previous),
            causal_parents,
            created_at_ms,
        )
    }

    /// OWNER's first device's record in the channel of the loss `revocation`
    /// for `subject`, cutting its chains there at `cutoffs`, right after
    /// `previous` in its channel chain -- the scope's head.
    fn owner_record(
        &self,
        revocation: &SignedRoomScopedOperation,
        subject: AccountId,
        cutoffs: Vec<RoomScopedChainCutoff>,
        previous: &SignedRoomScopedOperation,
        created_at_ms: u64,
    ) -> SignedRoomScopedOperation {
        revocation_record_operation(
            &self.space.owner_key,
            OWNER,
            OWNER_MANIFEST,
            self.space.room,
            self.channel,
            revocation.unsigned.operation_id,
            subject,
            cutoffs,
            previous.unsigned.id_body.author_seq + 1,
            Some(previous.unsigned.operation_id),
            vec![],
            created_at_ms,
        )
    }

    /// `account`'s message in the channel, in the lane of its incarnation
    /// `membership` of `key`'s device, right after `previous` there -- its
    /// first there for `None` -- bound to the channel's epoch.
    #[allow(clippy::too_many_arguments)]
    fn message(
        &self,
        key: &DeviceKeyBundle,
        account: AccountId,
        manifest: ManifestId,
        membership: RoomOperationId,
        previous: Option<&SignedRoomScopedOperation>,
        nonce: u8,
        created_at_ms: u64,
    ) -> SignedRoomScopedOperation {
        message_operation(
            key,
            account,
            manifest,
            self.space.room,
            self.channel,
            membership,
            previous.map_or(1, |previous| previous.unsigned.id_body.author_seq + 1),
            previous.map(|previous| previous.unsigned.operation_id),
            [nonce; 32],
            created_at_ms,
            self.epoch_id,
        )
    }
}

fn build_channel_space(permissions: RoomPermissions) -> ChannelSpace {
    build_typed_channel_space(permissions, RoomChannelType::TEXT)
}

/// Like [`build_channel_space`], with a channel of `channel_type` (plan
/// milestone M12).
fn build_typed_channel_space(
    permissions: RoomPermissions,
    channel_type: RoomChannelType,
) -> ChannelSpace {
    let space = build_small_space(permissions);
    let (channel_op, channel) = typed_channel_created_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        [4; 32],
        1_010,
        channel_type,
    );
    let epoch_body =
        channel_key_epoch_body(&space.owner_key, OWNER, space.room, channel, 1, [91; 32]);
    let epoch_op = channel_key_epoch_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        channel,
        epoch_body,
        ChannelKeyEpochReasonKind::INITIAL,
        None,
        2,
        Some(channel_op.unsigned.operation_id),
        1_015,
    );
    ChannelSpace {
        space,
        channel,
        channel_op,
        epoch_op,
        epoch_id: derive_channel_key_epoch_id(&epoch_body).unwrap(),
    }
}

/// A member reads a channel only through a source of access (ADR 0055 plan
/// slice S34c, owner decision 32): OWNER reads every channel and MEMBER the
/// one OWNER granted it, while THIRD, whom nothing grants it, reads none --
/// though it holds manage_channels, its placement of the channel and its
/// grant of it to itself are refused, and its content waits for a grant. A
/// channel no grant opens to everyone is private. MEMBER founds a channel
/// of its own and grants itself access in its next operation there, holding
/// none before.
#[test]
fn a_member_without_any_source_of_access_has_none() {
    let bits = RoomPermissions::MANAGE_CHANNELS.bits();
    let fixture = build_channel_space(member_permissions(bits));
    let space = &fixture.space;
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let third_accept_id = space.third_accept_op.unsigned.operation_id;
    let read_write = Some(RoomChannelAccessMode::READ_WRITE);
    let member_grant = fixture.owner_grant(
        member_grantee(MEMBER, member_accept_id),
        RoomChannelAccessMode::READ_WRITE,
        &fixture.epoch_op,
        vec![],
        1_055,
    );
    let member_grant_id = member_grant.unsigned.operation_id;
    let state = reduce_scoped_space(space.room, &fixture.with(&[&member_grant])).unwrap();
    assert_eq!(state.channel_access(OWNER, fixture.channel), read_write);
    assert_eq!(state.channel_access(MEMBER, fixture.channel), read_write);
    assert_eq!(state.channel_access(THIRD, fixture.channel), None);
    assert_eq!(state.channel_access(OUTSIDER, fixture.channel), None);
    assert_eq!(
        state.channel_readers(fixture.channel),
        BTreeSet::from([OWNER, MEMBER])
    );
    assert!(state.is_private(fixture.channel));
    let unknown = RoomChannelId::from_bytes([77; 32]);
    assert_eq!(state.channel_access(OWNER, unknown), None);
    assert!(!state.is_private(unknown));

    // THIRD's first operations in the channel's scope, naming its head.
    let placement = placement_operation_by(
        &space.third_key,
        THIRD,
        THIRD_MANIFEST,
        space.room,
        fixture.channel,
        None,
        vec![member_grant_id],
        1_060,
    );
    let self_grant = access_grant_operation_by(
        &space.third_key,
        THIRD,
        THIRD_MANIFEST,
        space.room,
        fixture.channel,
        member_grantee(THIRD, third_accept_id),
        RoomChannelAccessMode::READ_WRITE,
        None,
        vec![member_grant_id],
        1_060,
    );
    for operation in [&placement, &self_grant] {
        assert_eq!(
            authorize_scoped_operation(&state, operation),
            ScopedAuthorization::Reject(ScopedRejectReason::ChannelAccessDenied)
        );
    }
    let message = fixture.message(
        &space.third_key,
        THIRD,
        THIRD_MANIFEST,
        third_accept_id,
        None,
        63,
        1_060,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &message),
        ScopedAuthorization::Pending { missing: vec![] }
    );

    let (own_channel_op, own_channel) = channel_created_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        [5; 32],
        1_060,
    );
    let founder_grant = access_grant_operation_by(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        own_channel,
        member_grantee(MEMBER, member_accept_id),
        RoomChannelAccessMode::READ_WRITE,
        Some(&own_channel_op),
        vec![],
        1_065,
    );
    let mut ops = fixture.with(&[&member_grant, &own_channel_op]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert_eq!(state.channel_access(MEMBER, own_channel), None);
    assert_eq!(state.channel_access(OWNER, own_channel), read_write);
    assert_eq!(
        authorize_scoped_operation(&state, &founder_grant),
        ScopedAuthorization::Admit
    );
    ops.push(founder_grant);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert_eq!(state.channel_access(MEMBER, own_channel), read_write);
    assert!(state.is_private(own_channel));
    assert_eq!(
        state.channel_readers(own_channel),
        BTreeSet::from([OWNER, MEMBER])
    );
}

/// A role grant gives a channel to every holder of the role, and a role
/// loss takes that access through its records there (ADR 0055 plan slice
/// S34c, owner decisions 32 and 33): MEMBER reads and writes OWNER's
/// channel as a holder of `Readers`, which OWNER grants it. Once OWNER
/// unassigns the role, MEMBER's access is gone and its messages wait for
/// the unassignment's record there, which keeps the first and takes the
/// second.
#[test]
fn role_access_ends_at_the_unassignments_record() {
    let fixture = build_channel_space(member_permissions(0));
    let space = &fixture.space;
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let define = space.define_role("Readers", RoomPermissions::VIEW_CHANNEL);
    let role_id = define.unsigned.operation_id;
    let assign = space.owner_control(
        &role_assigned_control(role_id, MEMBER, member_accept_id),
        &define,
        vec![],
        1_065,
    );
    let role_grant = fixture.owner_grant(
        RoomChannelAccessGrantee::Role { role_id },
        RoomChannelAccessMode::READ_WRITE,
        &fixture.epoch_op,
        vec![],
        1_070,
    );
    let first = fixture.message(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        member_accept_id,
        None,
        61,
        1_075,
    );
    let first_id = first.unsigned.operation_id;
    let second = fixture.message(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        member_accept_id,
        Some(&first),
        62,
        1_085,
    );
    let second_id = second.unsigned.operation_id;
    let granted = [&define, &assign, &role_grant, &first];
    let state = reduce_scoped_space(space.room, &fixture.with(&granted)).unwrap();
    assert_eq!(state.member_roles(MEMBER), BTreeSet::from([role_id]));
    assert_eq!(
        state.channel_access(MEMBER, fixture.channel),
        Some(RoomChannelAccessMode::READ_WRITE)
    );
    assert_eq!(state.channel_access(THIRD, fixture.channel), None);
    assert!(state.is_private(fixture.channel));
    assert_eq!(
        state.channel_lane_basis(fixture.channel, MEMBER),
        Some(member_accept_id)
    );
    assert_eq!(
        state
            .live_access_grants(fixture.channel)
            .get(&role_grant.unsigned.operation_id),
        Some(&(
            RoomChannelAccessGrantee::Role { role_id },
            RoomChannelAccessMode::READ_WRITE
        ))
    );
    assert!(state.is_effective(first_id));

    let unassign = space.owner_control(
        &role_unassigned_control(assign.unsigned.operation_id),
        &assign,
        vec![],
        1_080,
    );
    let unassign_id = unassign.unsigned.operation_id;
    let mut unassigned = granted.to_vec();
    unassigned.extend([&unassign, &second]);
    let state = reduce_scoped_space(space.room, &fixture.with(&unassigned)).unwrap();
    assert_eq!(state.channel_access(MEMBER, fixture.channel), None);
    assert_eq!(
        state.channel_readers(fixture.channel),
        BTreeSet::from([OWNER])
    );
    for message_id in [first_id, second_id] {
        assert!(!state.is_admitted(message_id));
        assert_eq!(state.rejection_reason(message_id), None);
    }
    assert_eq!(
        state.unrecorded_losses(fixture.channel),
        BTreeSet::from([(unassign_id, MEMBER)])
    );
    assert_eq!(
        state.loss_incarnations(unassign_id, MEMBER),
        BTreeSet::from([member_accept_id])
    );

    // OWNER had admitted MEMBER's first message, not its second.
    let record = fixture.owner_record(
        &unassign,
        MEMBER,
        vec![chain_cutoff(Some(member_accept_id), &space.member_key, 1)],
        &role_grant,
        1_090,
    );
    unassigned.push(&record);
    let ops = fixture.with(&unassigned);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(state.is_effective(first_id));
    assert_eq!(
        state.ineffective_reason(second_id),
        Some(&ScopedRejectReason::ChannelAccessRevoked)
    );
    assert!(state.unrecorded_losses(fixture.channel).is_empty());
    let mut reversed = ops;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(space.room, &reversed).unwrap(), state);
}

/// The Admin class reads every channel (ADR 0055 plan slice S34c, owner
/// decision 32): THIRD, an Admin, reads and writes OWNER's private channel
/// and another one open to everyone read-only. Once OWNER removes it, THIRD
/// reads only the open one, and read-only; its messages in the private one
/// wait for the removal's record there, which keeps the first and takes the
/// second, while the open one, where THIRD holds no chain, waits for none.
#[test]
fn an_admin_reads_every_channel_and_loses_a_private_one_at_the_removals_record() {
    let fixture = build_channel_space(member_permissions(0));
    let space = &fixture.space;
    let third_accept_id = space.third_accept_op.unsigned.operation_id;
    let read_write = Some(RoomChannelAccessMode::READ_WRITE);
    let read_only = Some(RoomChannelAccessMode::READ_ONLY);
    let (open_op, open) = channel_created_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        [5; 32],
        1_012,
    );
    let everyone = access_grant_operation_by(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        open,
        RoomChannelAccessGrantee::Everyone,
        RoomChannelAccessMode::READ_ONLY,
        Some(&open_op),
        vec![],
        1_020,
    );
    let appoint = space.owner_control(
        &admin_appointed_control(THIRD, third_accept_id),
        &space.third_invite_op,
        space.heads(),
        1_060,
    );
    let first = fixture.message(
        &space.third_key,
        THIRD,
        THIRD_MANIFEST,
        third_accept_id,
        None,
        71,
        1_065,
    );
    let first_id = first.unsigned.operation_id;
    let second = fixture.message(
        &space.third_key,
        THIRD,
        THIRD_MANIFEST,
        third_accept_id,
        Some(&first),
        72,
        1_075,
    );
    let second_id = second.unsigned.operation_id;
    let appointed = [&open_op, &everyone, &appoint, &first];
    let state = reduce_scoped_space(space.room, &fixture.with(&appointed)).unwrap();
    assert!(state.is_admin(THIRD));
    assert_eq!(state.channel_access(THIRD, fixture.channel), read_write);
    assert_eq!(state.channel_access(THIRD, open), read_write);
    assert_eq!(state.channel_access(MEMBER, fixture.channel), None);
    assert_eq!(state.channel_access(MEMBER, open), read_only);
    assert!(state.is_private(fixture.channel));
    assert!(!state.is_private(open));
    assert_eq!(
        state.channel_readers(fixture.channel),
        BTreeSet::from([OWNER, THIRD])
    );
    assert_eq!(
        state.channel_readers(open),
        BTreeSet::from([OWNER, MEMBER, THIRD])
    );
    assert!(state.is_effective(first_id));

    let remove = space.owner_control(
        &admin_removed_control(appoint.unsigned.operation_id),
        &appoint,
        vec![],
        1_070,
    );
    let remove_id = remove.unsigned.operation_id;
    let mut removed = appointed.to_vec();
    removed.extend([&remove, &second]);
    let state = reduce_scoped_space(space.room, &fixture.with(&removed)).unwrap();
    assert!(!state.is_admin(THIRD));
    assert_eq!(state.channel_access(THIRD, fixture.channel), None);
    assert_eq!(state.channel_access(THIRD, open), read_only);
    for message_id in [first_id, second_id] {
        assert!(!state.is_admitted(message_id));
        assert_eq!(state.rejection_reason(message_id), None);
    }
    assert_eq!(
        state.unrecorded_losses(fixture.channel),
        BTreeSet::from([(remove_id, THIRD)])
    );
    assert!(state.unrecorded_losses(open).is_empty());

    // OWNER had admitted THIRD's first message, not its second.
    let record = fixture.owner_record(
        &remove,
        THIRD,
        vec![chain_cutoff(Some(third_accept_id), &space.third_key, 1)],
        &fixture.epoch_op,
        1_080,
    );
    removed.push(&record);
    let state = reduce_scoped_space(space.room, &fixture.with(&removed)).unwrap();
    assert!(state.is_effective(first_id));
    assert_eq!(
        state.ineffective_reason(second_id),
        Some(&ScopedRejectReason::ChannelAccessRevoked)
    );
    assert!(state.unrecorded_losses(fixture.channel).is_empty());
}

/// Read-only access reads a channel and publishes nothing there (ADR 0055
/// plan slice S34c, owner decision 32): MEMBER, granted the channel
/// read-only, opens its lane there, but its message and its attachment are
/// refused; once a read-write grant to everyone joins that grant, the
/// stronger one counts and the same message is admitted.
#[test]
fn read_only_access_rejects_publications() {
    let fixture = build_channel_space(member_permissions(0));
    let space = &fixture.space;
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let read_only_grant = fixture.owner_grant(
        member_grantee(MEMBER, member_accept_id),
        RoomChannelAccessMode::READ_ONLY,
        &fixture.epoch_op,
        vec![],
        1_055,
    );
    let open = opened_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        fixture.channel,
        member_accept_id,
        1,
        None,
        [52; 32],
        1_060,
    );
    let open_id = open.unsigned.operation_id;
    let message = fixture.message(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        member_accept_id,
        Some(&open),
        62,
        1_065,
    );
    let message_id = message.unsigned.operation_id;
    let attachment = attachment_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        fixture.channel,
        member_accept_id,
        2,
        Some(open_id),
        [72; 32],
        1_065,
        fixture.epoch_id,
    );
    let mut ops = fixture.with(&[&read_only_grant, &open, &message]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert_eq!(
        state.channel_access(MEMBER, fixture.channel),
        Some(RoomChannelAccessMode::READ_ONLY)
    );
    assert!(state.is_effective(open_id));
    assert_eq!(
        state.rejection_reason(message_id),
        Some(&ScopedRejectReason::ChannelReadOnly)
    );
    assert_eq!(
        authorize_scoped_operation(&state, &attachment),
        ScopedAuthorization::Reject(ScopedRejectReason::ChannelReadOnly)
    );

    let everyone = fixture.owner_grant(
        RoomChannelAccessGrantee::Everyone,
        RoomChannelAccessMode::READ_WRITE,
        &read_only_grant,
        vec![],
        1_070,
    );
    ops.push(everyone);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert_eq!(
        state.channel_access(MEMBER, fixture.channel),
        Some(RoomChannelAccessMode::READ_WRITE)
    );
    assert!(!state.is_private(fixture.channel));
    assert!(state.is_effective(message_id));
}

/// Revoke beats a concurrent grant to the same grantee (ADR 0055 plan slice
/// S34c, owner decision 32): OWNER grants MEMBER the channel and revokes
/// that grant, while OWNER's second device, which had seen neither, grants
/// it MEMBER again. Neither of the two follows the other, so that grant has
/// no effect, however canonical order folds them, and MEMBER reads nothing;
/// a grant to THIRD concurrent with the revocation stands, and a grant to
/// MEMBER that follows the revocation gives access again.
#[test]
fn a_grant_concurrent_with_a_revocation_of_its_grantee_has_no_effect() {
    let fixture = build_channel_space(member_permissions(0));
    let space = &fixture.space;
    let owner_second_device = device(9);
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let third_accept_id = space.third_accept_op.unsigned.operation_id;
    let read_write = RoomChannelAccessMode::READ_WRITE;
    let grant = fixture.owner_grant(
        member_grantee(MEMBER, member_accept_id),
        read_write,
        &fixture.epoch_op,
        vec![],
        1_055,
    );
    let revocation = fixture.owner_revocation(&grant, &grant, vec![], 1_060);
    let revocation_id = revocation.unsigned.operation_id;
    // The second device's first operations in the channel's scope, after
    // the head it had seen: the epoch.
    let concurrent = access_grant_operation_by(
        &owner_second_device,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        fixture.channel,
        member_grantee(MEMBER, member_accept_id),
        read_write,
        None,
        vec![fixture.epoch_op.unsigned.operation_id],
        1_058,
    );
    let concurrent_id = concurrent.unsigned.operation_id;
    let third_grant = access_grant_operation_by(
        &owner_second_device,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        fixture.channel,
        member_grantee(THIRD, third_accept_id),
        read_write,
        Some(&concurrent),
        vec![],
        1_062,
    );
    let third_grant_id = third_grant.unsigned.operation_id;
    let ops = fixture.with(&[&grant, &revocation, &concurrent, &third_grant]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(state.is_effective(revocation_id));
    assert_eq!(
        state.ineffective_reason(concurrent_id),
        Some(&ScopedRejectReason::ConcurrentRemoval)
    );
    assert_eq!(state.channel_access(MEMBER, fixture.channel), None);
    assert_eq!(state.channel_lane_basis(fixture.channel, MEMBER), None);
    assert!(state.is_effective(third_grant_id));
    assert_eq!(
        state.channel_access(THIRD, fixture.channel),
        Some(read_write)
    );
    let mut reversed = ops.clone();
    reversed.reverse();
    assert_eq!(reduce_scoped_space(space.room, &reversed).unwrap(), state);

    let regrant = fixture.owner_grant(
        member_grantee(MEMBER, member_accept_id),
        read_write,
        &revocation,
        vec![third_grant_id],
        1_070,
    );
    let regrant_id = regrant.unsigned.operation_id;
    let mut regranted = ops;
    regranted.push(regrant);
    let state = reduce_scoped_space(space.room, &regranted).unwrap();
    assert!(state.is_effective(regrant_id));
    assert_eq!(
        state.channel_access(MEMBER, fixture.channel),
        Some(read_write)
    );
}

/// A grant to everyone gives every member the channel, and its revocation
/// takes it from every member no other source reaches, through the
/// revocation's records there (ADR 0055 plan slice S34c, owner decisions 32
/// and 33): MEMBER writes through that grant alone, THIRD through a grant of
/// its own as well. Once OWNER revokes it, the channel is private again and
/// MEMBER's messages wait for the revocation's record there, which keeps
/// the first and takes the second, while THIRD's stand whatever its record
/// says. The owner, whose access no grant gives, loses nothing.
#[test]
fn an_everyone_grant_reaches_every_member_until_its_revocations_records() {
    let fixture = build_channel_space(member_permissions(0));
    let space = &fixture.space;
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let third_accept_id = space.third_accept_op.unsigned.operation_id;
    let read_write = Some(RoomChannelAccessMode::READ_WRITE);
    let everyone = fixture.owner_grant(
        RoomChannelAccessGrantee::Everyone,
        RoomChannelAccessMode::READ_WRITE,
        &fixture.epoch_op,
        vec![],
        1_055,
    );
    let third_grant = fixture.owner_grant(
        member_grantee(THIRD, third_accept_id),
        RoomChannelAccessMode::READ_WRITE,
        &everyone,
        vec![],
        1_056,
    );
    let member_first = fixture.message(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        member_accept_id,
        None,
        61,
        1_060,
    );
    let member_second = fixture.message(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        member_accept_id,
        Some(&member_first),
        62,
        1_075,
    );
    let third_first = fixture.message(
        &space.third_key,
        THIRD,
        THIRD_MANIFEST,
        third_accept_id,
        None,
        71,
        1_062,
    );
    let third_second = fixture.message(
        &space.third_key,
        THIRD,
        THIRD_MANIFEST,
        third_accept_id,
        Some(&third_first),
        72,
        1_076,
    );
    let member_first_id = member_first.unsigned.operation_id;
    let member_second_id = member_second.unsigned.operation_id;
    let third_ids = [
        third_first.unsigned.operation_id,
        third_second.unsigned.operation_id,
    ];
    let open = [&everyone, &third_grant, &member_first, &third_first];
    let state = reduce_scoped_space(space.room, &fixture.with(&open)).unwrap();
    assert!(!state.is_private(fixture.channel));
    for account in [OWNER, MEMBER, THIRD] {
        assert_eq!(state.channel_access(account, fixture.channel), read_write);
    }
    assert_eq!(
        state.channel_readers(fixture.channel),
        BTreeSet::from([OWNER, MEMBER, THIRD])
    );
    assert!(state.is_effective(member_first_id));

    let revocation = fixture.owner_revocation(&everyone, &third_grant, vec![], 1_070);
    let revocation_id = revocation.unsigned.operation_id;
    let mut revoked = open.to_vec();
    revoked.extend([&revocation, &member_second, &third_second]);
    let state = reduce_scoped_space(space.room, &fixture.with(&revoked)).unwrap();
    assert!(state.is_private(fixture.channel));
    assert_eq!(state.channel_access(MEMBER, fixture.channel), None);
    assert_eq!(state.channel_access(THIRD, fixture.channel), read_write);
    assert_eq!(
        state.channel_readers(fixture.channel),
        BTreeSet::from([OWNER, THIRD])
    );
    for message_id in [member_first_id, member_second_id] {
        assert!(!state.is_admitted(message_id));
        assert_eq!(state.rejection_reason(message_id), None);
    }
    for message_id in third_ids {
        assert!(state.is_effective(message_id));
    }
    assert_eq!(
        state.loss_subjects(revocation_id),
        BTreeSet::from([MEMBER, THIRD])
    );
    assert_eq!(
        state.unrecorded_losses(fixture.channel),
        BTreeSet::from([(revocation_id, MEMBER), (revocation_id, THIRD)])
    );
    let owner_record = fixture.owner_record(&revocation, OWNER, vec![], &revocation, 1_080);
    assert_eq!(
        authorize_scoped_operation(&state, &owner_record),
        ScopedAuthorization::Reject(ScopedRejectReason::InvalidRevocationCutoffContext)
    );

    // OWNER had admitted MEMBER's first message, not its second, and none
    // of THIRD's.
    let member_record = fixture.owner_record(
        &revocation,
        MEMBER,
        vec![chain_cutoff(Some(member_accept_id), &space.member_key, 1)],
        &revocation,
        1_080,
    );
    let third_record = fixture.owner_record(&revocation, THIRD, vec![], &member_record, 1_081);
    revoked.extend([&member_record, &third_record]);
    let state = reduce_scoped_space(space.room, &fixture.with(&revoked)).unwrap();
    assert!(state.is_effective(member_first_id));
    assert_eq!(
        state.ineffective_reason(member_second_id),
        Some(&ScopedRejectReason::ChannelAccessRevoked)
    );
    for message_id in third_ids {
        assert!(state.is_effective(message_id));
    }
    assert!(state.unrecorded_losses(fixture.channel).is_empty());
}

/// A revocation names an access grant of its own channel that it follows
/// (ADR 0055 plan slice S34c, owner decision 32): it waits in the channel's
/// scope for a grant that has not arrived, is rejected when it names an
/// operation that is no grant, another channel's grant, or a grant outside
/// its own causal past, and needs manage_channels beside access to the
/// channel.
#[test]
fn a_channel_access_revocation_binds_a_grant_of_its_own_channel_it_follows() {
    let fixture = build_channel_space(member_permissions(0));
    let space = &fixture.space;
    let owner_second_device = device(9);
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let epoch_op_id = fixture.epoch_op.unsigned.operation_id;
    let (other_op, other) = channel_created_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        [5; 32],
        1_012,
    );
    let other_grant = access_grant_operation_by(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        other,
        RoomChannelAccessGrantee::Everyone,
        RoomChannelAccessMode::READ_WRITE,
        Some(&other_op),
        vec![],
        1_020,
    );
    let grant = fixture.owner_grant(
        member_grantee(MEMBER, member_accept_id),
        RoomChannelAccessMode::READ_WRITE,
        &fixture.epoch_op,
        vec![],
        1_055,
    );
    let grant_id = grant.unsigned.operation_id;
    let ops = fixture.with(&[&other_op, &other_grant, &grant]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    // OWNER's next operation in the channel's scope.
    let revoke = |named| fixture.owner_revocation(named, &grant, vec![], 1_060);
    let unarrived = RoomOperationId::from_bytes([200; 32]);
    let revoke_unarrived = access_revocation_operation_by(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        fixture.channel,
        unarrived,
        Some(&grant),
        vec![],
        1_060,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &revoke_unarrived),
        ScopedAuthorization::Pending {
            missing: vec![(channel_scope(space.room, fixture.channel), unarrived)],
        }
    );
    for named in [&fixture.epoch_op, &other_grant] {
        assert_eq!(
            authorize_scoped_operation(&state, &revoke(named)),
            ScopedAuthorization::Reject(ScopedRejectReason::InvalidChannelAccessRevocationContext)
        );
    }
    assert_eq!(
        authorize_scoped_operation(&state, &revoke(&grant)),
        ScopedAuthorization::Admit
    );
    // OWNER's second device had not seen the grant.
    let blind = access_revocation_operation_by(
        &owner_second_device,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        fixture.channel,
        grant_id,
        None,
        vec![epoch_op_id],
        1_060,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &blind),
        ScopedAuthorization::Reject(ScopedRejectReason::ChannelAccessGrantNotCovered)
    );
    // MEMBER reads the channel through that very grant, but lacks
    // manage_channels.
    let member_revoke = access_revocation_operation_by(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        fixture.channel,
        grant_id,
        None,
        vec![grant_id],
        1_060,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &member_revoke),
        ScopedAuthorization::Reject(ScopedRejectReason::ChannelAccessRevokePermissionDenied)
    );
}

// Plan milestone M12: voice channels -- a channel type fixed at creation,
// who may join and speak, and no content in a voice channel yet.

/// Both voice bits, `join_voice` and `speak`.
fn voice_bits() -> u16 {
    RoomPermissions::JOIN_VOICE
        .union(RoomPermissions::SPEAK)
        .bits()
}

/// Who takes part in a voice channel follows its access (plan milestone
/// M12, ADR 0055 owner decision 32): with `join_voice` and `speak` in the
/// default mask, OWNER and MEMBER, whom OWNER grants the private channel
/// read-write, speak; THIRD, whom the channel leaves out, takes no part until
/// a read-only grant lets it listen; an outsider, a text channel and an
/// unknown channel give nobody any standing.
#[test]
fn voice_standing_follows_channel_access() {
    let fixture =
        build_typed_channel_space(member_permissions(voice_bits()), RoomChannelType::VOICE);
    let space = &fixture.space;
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let third_accept_id = space.third_accept_op.unsigned.operation_id;
    let speak = Some(ScopedVoiceStanding::Speak);
    let member_grant = fixture.owner_grant(
        member_grantee(MEMBER, member_accept_id),
        RoomChannelAccessMode::READ_WRITE,
        &fixture.epoch_op,
        vec![],
        1_055,
    );
    let state = reduce_scoped_space(space.room, &fixture.with(&[&member_grant])).unwrap();
    assert_eq!(
        state.channel_type(fixture.channel),
        Some(RoomChannelType::VOICE)
    );
    assert!(state.is_private(fixture.channel));
    assert_eq!(state.voice_standing(OWNER, fixture.channel), speak);
    assert_eq!(state.voice_standing(MEMBER, fixture.channel), speak);
    assert_eq!(
        state.permission_of(THIRD),
        Some(member_permissions(voice_bits()))
    );
    assert_eq!(state.voice_standing(THIRD, fixture.channel), None);
    assert_eq!(state.voice_standing(OUTSIDER, fixture.channel), None);
    let unknown = RoomChannelId::from_bytes([77; 32]);
    assert_eq!(state.channel_type(unknown), None);
    assert_eq!(state.voice_standing(OWNER, unknown), None);

    let third_grant = fixture.owner_grant(
        member_grantee(THIRD, third_accept_id),
        RoomChannelAccessMode::READ_ONLY,
        &member_grant,
        vec![],
        1_060,
    );
    let ops = fixture.with(&[&member_grant, &third_grant]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert_eq!(
        state.voice_standing(THIRD, fixture.channel),
        Some(ScopedVoiceStanding::Listen)
    );
    assert_eq!(state.voice_standing(MEMBER, fixture.channel), speak);
    let mut reversed = ops;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(space.room, &reversed).unwrap(), state);

    let text = build_channel_space(member_permissions(voice_bits()));
    let state = reduce_scoped_space(text.space.room, &text.operations()).unwrap();
    assert_eq!(
        state.channel_type(text.channel),
        Some(RoomChannelType::TEXT)
    );
    assert_eq!(state.voice_standing(OWNER, text.channel), None);
}

/// Joining needs `join_voice` and speaking `speak` beside read-write access
/// (plan milestone M12, ADR 0055 owner decision 30): with neither in the
/// default mask, MEMBER reads the voice channel and never joins it; a role
/// with `join_voice` alone lets it listen, while THIRD, an Admin, speaks
/// without any grant; a role with both lets it speak, until an update of the
/// role narrows its mask to `speak` alone, which leaves MEMBER no standing.
#[test]
fn voice_standing_follows_roles_and_the_admin_class() {
    let fixture = build_typed_channel_space(member_permissions(0), RoomChannelType::VOICE);
    let space = &fixture.space;
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let member_grant = fixture.owner_grant(
        member_grantee(MEMBER, member_accept_id),
        RoomChannelAccessMode::READ_WRITE,
        &fixture.epoch_op,
        vec![],
        1_055,
    );
    let state = reduce_scoped_space(space.room, &fixture.with(&[&member_grant])).unwrap();
    assert_eq!(
        state.channel_access(MEMBER, fixture.channel),
        Some(RoomChannelAccessMode::READ_WRITE)
    );
    assert_eq!(state.voice_standing(MEMBER, fixture.channel), None);
    assert_eq!(state.voice_standing(THIRD, fixture.channel), None);

    let listeners = space.define_role("Listeners", RoomPermissions::JOIN_VOICE);
    let assign = space.owner_control(
        &role_assigned_control(listeners.unsigned.operation_id, MEMBER, member_accept_id),
        &listeners,
        vec![],
        1_065,
    );
    let appoint = space.owner_control(
        &admin_appointed_control(THIRD, space.third_accept_op.unsigned.operation_id),
        &assign,
        vec![],
        1_070,
    );
    let ops = fixture.with(&[&member_grant, &listeners, &assign, &appoint]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert_eq!(
        state.voice_standing(MEMBER, fixture.channel),
        Some(ScopedVoiceStanding::Listen)
    );
    assert!(state.is_admin(THIRD));
    assert_eq!(
        state.voice_standing(THIRD, fixture.channel),
        Some(ScopedVoiceStanding::Speak)
    );

    let voice = space.define_role("Voice", RoomPermissions::from_bits(voice_bits()).unwrap());
    let voice_id = voice.unsigned.operation_id;
    let assign = space.owner_control(
        &role_assigned_control(voice_id, MEMBER, member_accept_id),
        &voice,
        vec![],
        1_065,
    );
    let ops = fixture.with(&[&member_grant, &voice, &assign]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert_eq!(
        state.voice_standing(MEMBER, fixture.channel),
        Some(ScopedVoiceStanding::Speak)
    );
    let narrow = space.owner_control(
        &role_updated_control(voice_id, "Voice", RoomPermissions::SPEAK),
        &assign,
        vec![],
        1_075,
    );
    let ops = fixture.with(&[&member_grant, &voice, &assign, &narrow]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(state.is_effective(narrow.unsigned.operation_id));
    let held = state.permission_of(MEMBER).unwrap();
    assert!(held.contains(RoomPermissions::SPEAK));
    assert!(!held.contains(RoomPermissions::JOIN_VOICE));
    assert_eq!(state.voice_standing(MEMBER, fixture.channel), None);
}

/// A voice channel carries no content yet (plan milestone M12): MEMBER,
/// granted it read-write, opens its lane there, but its message, its
/// attachment and a tombstone of that message are refused, and so is
/// OWNER's message. The very same message is admitted in a text channel.
#[test]
fn a_voice_channel_refuses_content() {
    let fixture = build_typed_channel_space(member_permissions(0), RoomChannelType::VOICE);
    let space = &fixture.space;
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let refused = ScopedRejectReason::VoiceChannelContent;
    let member_grant = fixture.owner_grant(
        member_grantee(MEMBER, member_accept_id),
        RoomChannelAccessMode::READ_WRITE,
        &fixture.epoch_op,
        vec![],
        1_055,
    );
    let open = opened_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        fixture.channel,
        member_accept_id,
        1,
        None,
        [52; 32],
        1_060,
    );
    let open_id = open.unsigned.operation_id;
    let message = fixture.message(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        member_accept_id,
        Some(&open),
        62,
        1_065,
    );
    let message_id = message.unsigned.operation_id;
    let owner_message = fixture.message(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.genesis_op.unsigned.operation_id,
        None,
        63,
        1_065,
    );
    let attachment = attachment_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        fixture.channel,
        member_accept_id,
        2,
        Some(open_id),
        [72; 32],
        1_065,
        fixture.epoch_id,
    );
    let tombstone = tombstone_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        fixture.channel,
        member_accept_id,
        2,
        Some(open_id),
        RoomScopedMessageIdBody {
            version: WireVersion::new(),
            room_id: space.room,
            channel_id: fixture.channel,
            author_account_id: MEMBER,
            nonce: [62; 32],
        },
        message_id,
        1_070,
    );
    let ops = fixture.with(&[&member_grant, &open, &message, &owner_message]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(state.is_effective(open_id));
    for operation in [&message, &owner_message] {
        assert!(!state.is_admitted(operation.unsigned.operation_id));
        assert_eq!(
            state.rejection_reason(operation.unsigned.operation_id),
            Some(&refused)
        );
    }
    for operation in [&attachment, &tombstone] {
        assert_eq!(
            authorize_scoped_operation(&state, operation),
            ScopedAuthorization::Reject(refused)
        );
    }

    let text = build_channel_space(member_permissions(0));
    let text_grant = text.owner_grant(
        member_grantee(MEMBER, member_accept_id),
        RoomChannelAccessMode::READ_WRITE,
        &text.epoch_op,
        vec![],
        1_055,
    );
    let ops = text.with(&[&text_grant, &open, &message]);
    let state = reduce_scoped_space(text.space.room, &ops).unwrap();
    assert!(state.is_effective(message_id));
}

/// A tombstone in a voice channel is refused by the fold's moderation, and
/// the lane profile the content index stores it by refuses it alike (ADR 0055
/// plan slice S46d; orchestrator decision): MEMBER's tombstone of its own
/// message there, whose lane is open with effect, stands without effect for
/// `VoiceChannelContent` in its chain's profile, for what a tombstone needs,
/// while the lane's `OPENED` keeps its effect. In a text channel the same
/// position's tombstone need is admitted.
#[test]
fn a_voice_channel_tombstone_profile_refuses_it_as_the_fold_does() {
    let fixture = build_typed_channel_space(member_permissions(0), RoomChannelType::VOICE);
    let space = &fixture.space;
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let refused = ScopedRejectReason::VoiceChannelContent;
    let member_grant = fixture.owner_grant(
        member_grantee(MEMBER, member_accept_id),
        RoomChannelAccessMode::READ_WRITE,
        &fixture.epoch_op,
        vec![],
        1_055,
    );
    let open = opened_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        fixture.channel,
        member_accept_id,
        1,
        None,
        [52; 32],
        1_060,
    );
    let message = fixture.message(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        member_accept_id,
        Some(&open),
        62,
        1_065,
    );
    let tombstone = tombstone_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        fixture.channel,
        member_accept_id,
        2,
        Some(open.unsigned.operation_id),
        RoomScopedMessageIdBody {
            version: WireVersion::new(),
            room_id: space.room,
            channel_id: fixture.channel,
            author_account_id: MEMBER,
            nonce: [62; 32],
        },
        message.unsigned.operation_id,
        1_070,
    );
    let ops = fixture.with(&[&member_grant, &open]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(state.is_effective(open.unsigned.operation_id));
    assert_eq!(
        authorize_scoped_operation(&state, &tombstone),
        ScopedAuthorization::Reject(refused)
    );
    assert_eq!(ContentNeed::of(&tombstone), Some(ContentNeed::Tombstone));
    let position = LanePosition::of(&tombstone).expect("a writer-lane position");
    let profile = lane_profile(&state, position.chain, |_| true);
    let segment = profile.at(position.author_seq);
    assert_eq!(
        segment.reach[ContentNeed::Tombstone.index()],
        LaneVerdict::NoEffect(refused)
    );
    assert!(!segment.shown(ContentNeed::Tombstone));
    assert!(segment.shown(ContentNeed::Lane));

    let text = build_channel_space(member_permissions(0));
    let text_grant = text.owner_grant(
        member_grantee(MEMBER, member_accept_id),
        RoomChannelAccessMode::READ_WRITE,
        &text.epoch_op,
        vec![],
        1_055,
    );
    let state = reduce_scoped_space(text.space.room, &text.with(&[&text_grant, &open])).unwrap();
    let profile = lane_profile(&state, position.chain, |_| true);
    assert!(
        profile
            .at(position.author_seq)
            .shown(ContentNeed::Tombstone)
    );
}

/// A channel's type is the one its founding `CHANNEL_CREATED` names (plan
/// milestone M12): a later `CHANNEL_CREATED` of the same channel naming a
/// voice type is no founding operation and is refused, and of two
/// concurrent ones exactly one founds the channel, with its own type,
/// whatever order the fold is handed them in.
#[test]
fn a_channels_type_is_fixed_by_its_creation() {
    let fixture = build_channel_space(member_permissions(0));
    let space = &fixture.space;
    let owner_second_device = device(9);
    let voice = RoomScopedControlAction::channel_created(&RoomChannelCreatedAction {
        version: WireVersion::new(),
        kind: RoomChannelCreatedKind::GENESIS,
        channel_type: RoomChannelType::VOICE,
        channel: RoomChannelIdBody {
            version: WireVersion::new(),
            room_id: space.room,
            nonce: [4; 32],
        },
        name: RoomChannelName::new("general".to_string()).unwrap(),
    })
    .unwrap();
    let later = build_operation(
        channel_scope(space.room, fixture.channel),
        &owner_second_device,
        OWNER,
        OWNER_MANIFEST,
        1,
        None,
        vec![fixture.epoch_op.unsigned.operation_id],
        space_authority(space.room),
        1_060,
        RoomOperationKind::GOVERNANCE,
        governance_body(&voice),
    );
    let state = reduce_scoped_space(space.room, &fixture.with(&[&later])).unwrap();
    assert_eq!(
        state.rejection_reason(later.unsigned.operation_id),
        Some(&ScopedRejectReason::InvalidChannelCreatedContext)
    );
    let channel = state.channel(fixture.channel).unwrap();
    assert_eq!(
        channel.operation_id,
        fixture.channel_op.unsigned.operation_id
    );
    assert_eq!(channel.channel_type, RoomChannelType::TEXT);
    assert_eq!(
        state.channel_type(fixture.channel),
        Some(RoomChannelType::TEXT)
    );

    let (concurrent, concurrent_channel) = typed_channel_created_operation(
        &owner_second_device,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        [4; 32],
        1_005,
        RoomChannelType::VOICE,
    );
    assert_eq!(concurrent_channel, fixture.channel);
    let ops = fixture.with(&[&concurrent]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    let founding = state.channel(fixture.channel).unwrap().operation_id;
    let (loser, channel_type) = if founding == fixture.channel_op.unsigned.operation_id {
        (&concurrent, RoomChannelType::TEXT)
    } else {
        assert_eq!(founding, concurrent.unsigned.operation_id);
        (&fixture.channel_op, RoomChannelType::VOICE)
    };
    assert_eq!(state.channel_type(fixture.channel), Some(channel_type));
    assert_eq!(
        state.rejection_reason(loser.unsigned.operation_id),
        Some(&ScopedRejectReason::ChannelAlreadyExists)
    );
    let mut reversed = ops;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(space.room, &reversed).unwrap(), state);
}

// Plan milestone M07, slice M07d: Space mailbox routes.

/// A route to the hosted mailbox, inbox and intake secret `fill` fills.
fn mailbox_route_action(fill: u8) -> SpaceMailboxRouteAction {
    SpaceMailboxRouteAction {
        version: WireVersion::new(),
        mailbox_endpoint_id: IrohEndpointId::from_bytes([fill; 32]),
        inbox_id: MailboxInboxId::from_bytes([fill; 32]),
        intake_secret: SpaceMailboxIntakeSecret::from_bytes([fill; 32]),
    }
}

fn mailbox_route_control(fill: u8) -> RoomScopedControlAction {
    let route = mailbox_route_action(fill);
    RoomScopedControlAction::space_mailbox_route(&route).unwrap()
}

/// A route names no subject (plan slice M07d): MEMBER's route is MEMBER's
/// alone, under the incarnation its acceptance founded, and OWNER's is
/// OWNER's, under the genesis. THIRD advertised none, and an account that
/// is no member advertises nothing.
#[test]
fn a_member_advertises_only_its_own_mailbox_route() {
    let space = build_small_space(member_permissions(0));
    let member_route = space.member_control(
        &mailbox_route_control(0x41),
        &space.member_accept_op,
        vec![],
        1_060,
    );
    let owner_route = space.owner_control(
        &mailbox_route_control(0x51),
        &space.third_invite_op,
        space.heads(),
        1_060,
    );
    let outsider_route = space_control_operation(
        &device(3),
        OUTSIDER,
        OUTSIDER_MANIFEST,
        space.room,
        &mailbox_route_control(0x61),
        None,
        space.heads(),
        1_060,
    );
    let member_route_id = member_route.unsigned.operation_id;
    let owner_route_id = owner_route.unsigned.operation_id;
    let outsider_route_id = outsider_route.unsigned.operation_id;
    let ops = space.with(&[&member_route, &owner_route, &outsider_route]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();

    assert_eq!(
        state.mailbox_route(MEMBER),
        Some(&ScopedSpaceMailboxRoute {
            operation_id: member_route_id,
            membership_operation_id: space.member_accept_op.unsigned.operation_id,
            route: mailbox_route_action(0x41),
        })
    );
    assert_eq!(
        state.mailbox_route(OWNER),
        Some(&ScopedSpaceMailboxRoute {
            operation_id: owner_route_id,
            membership_operation_id: space.genesis_op.unsigned.operation_id,
            route: mailbox_route_action(0x51),
        })
    );
    assert_eq!(state.mailbox_route(THIRD), None);
    assert_eq!(state.mailbox_route(OUTSIDER), None);
    assert!(!state.is_admitted(outsider_route_id));
    assert_eq!(
        state.rejection_reason(outsider_route_id),
        Some(&ScopedRejectReason::SpaceMailboxRouteNotMember)
    );
    assert_eq!(
        state
            .mailbox_routes()
            .map(|(account_id, route)| (account_id, route.operation_id))
            .collect::<Vec<_>>(),
        vec![(OWNER, owner_route_id), (MEMBER, member_route_id)]
    );
    let mut reversed = ops;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(space.room, &reversed).unwrap(), state);
}

/// A route lives in the Space scope only (plan slice M07d, owner decision
/// 41): the very same route in a channel's authority scope is refused, and
/// routes nowhere.
#[test]
fn a_mailbox_route_lives_in_the_space_scope_only() {
    let world = build_world();
    let control = mailbox_route_control(0x41);
    let in_channel = build_operation(
        channel_scope(world.room, world.channel),
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        1,
        None,
        vec![],
        channel_grant_authority(world.room, world.channel),
        1_100,
        RoomOperationKind::GOVERNANCE,
        governance_body(&control),
    );
    let in_channel_id = in_channel.unsigned.operation_id;
    let state = reduce_scoped_space(world.room, &world.with(&[&in_channel])).unwrap();
    assert!(!state.is_admitted(in_channel_id));
    assert_eq!(
        state.rejection_reason(in_channel_id),
        Some(&ScopedRejectReason::InvalidPayload)
    );
    assert_eq!(state.mailbox_route(MEMBER), None);

    let in_space = space_control_operation(
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        world.room,
        &control,
        Some(&world.accept_op),
        vec![],
        1_100,
    );
    let state = reduce_scoped_space(world.room, &world.with(&[&in_space])).unwrap();
    assert_eq!(
        state.mailbox_route(MEMBER).map(|route| route.operation_id),
        Some(in_space.unsigned.operation_id)
    );
}

/// A member's latest route wins (plan slice M07d): a route that follows
/// another replaces it, from the same device or from another device of the
/// same account, and the replaced route stays admitted as it was.
#[test]
fn a_members_latest_mailbox_route_wins() {
    let space = build_small_space(member_permissions(0));
    let first = space.member_control(
        &mailbox_route_control(0x41),
        &space.member_accept_op,
        vec![],
        1_060,
    );
    let second = space.member_control(&mailbox_route_control(0x42), &first, vec![], 1_070);
    let second_id = second.unsigned.operation_id;
    let ops = space.with(&[&first, &second]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(state.is_effective(first.unsigned.operation_id));
    assert_eq!(
        state.mailbox_route(MEMBER),
        Some(&ScopedSpaceMailboxRoute {
            operation_id: second_id,
            membership_operation_id: space.member_accept_op.unsigned.operation_id,
            route: mailbox_route_action(0x42),
        })
    );
    let mut reversed = ops;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(space.room, &reversed).unwrap(), state);

    let other_device = device(12);
    let third = space_control_operation(
        &other_device,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        &mailbox_route_control(0x43),
        None,
        vec![second_id],
        1_080,
    );
    let ops = space.with(&[&third, &second, &first]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert_eq!(
        state.mailbox_route(MEMBER).map(|route| route.operation_id),
        Some(third.unsigned.operation_id)
    );
}

/// Two concurrent routes of one member, from two of its devices (plan slice
/// M07d), are both admitted, and canonical order picks the live one the
/// same way whatever order the fold is handed them in; a route that
/// follows both settles it.
#[test]
fn concurrent_mailbox_routes_of_one_member_resolve_deterministically() {
    let space = build_small_space(member_permissions(0));
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let first_device = space.member_control(
        &mailbox_route_control(0x41),
        &space.member_accept_op,
        vec![],
        1_060,
    );
    let other_device = device(12);
    let second_device = space_control_operation(
        &other_device,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        &mailbox_route_control(0x42),
        None,
        vec![member_accept_id],
        1_060,
    );
    let first_id = first_device.unsigned.operation_id;
    let second_id = second_device.unsigned.operation_id;
    let ops = space.with(&[&first_device, &second_device]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(state.is_effective(first_id));
    assert!(state.is_effective(second_id));
    let live = state.mailbox_route(MEMBER).unwrap().operation_id;
    assert!(live == first_id || live == second_id);
    for shift in 0..ops.len() {
        let mut rotated = ops.clone();
        rotated.rotate_left(shift);
        assert_eq!(reduce_scoped_space(space.room, &rotated).unwrap(), state);
        rotated.reverse();
        assert_eq!(reduce_scoped_space(space.room, &rotated).unwrap(), state);
    }

    let settling = space.member_control(
        &mailbox_route_control(0x43),
        &first_device,
        vec![second_id],
        1_070,
    );
    let ops = space.with(&[&first_device, &second_device, &settling]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert_eq!(
        state.mailbox_route(MEMBER).map(|route| route.operation_id),
        Some(settling.unsigned.operation_id)
    );
}

/// A route ends with the membership incarnation it was authored under (plan
/// slice M07d): a kick that had seen it ends it with the incarnation; a ban
/// that had not seen it leaves it without effect; after a leave and a
/// rejoin the old route stays with the ended incarnation, and only a route
/// the rejoined member authors again routes to it.
#[test]
fn a_mailbox_route_ends_with_the_membership_that_authored_it() {
    let world = build_world();
    let accept_id = world.accept_op.unsigned.operation_id;
    let route = space_control_operation(
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        world.room,
        &mailbox_route_control(0x41),
        Some(&world.accept_op),
        vec![],
        1_095,
    );
    let route_id = route.unsigned.operation_id;
    let state = reduce_scoped_space(world.room, &world.with(&[&route])).unwrap();
    assert_eq!(
        state
            .mailbox_route(MEMBER)
            .map(|route| route.membership_operation_id),
        Some(accept_id)
    );

    let kick = denial_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(accept_id),
        vec![chain_cutoff(None, &world.member_key, 2)],
        world.category_op.unsigned.id_body.author_seq + 1,
        Some(world.category_op.unsigned.operation_id),
        vec![route_id],
        1_100,
    );
    let state = reduce_scoped_space(world.room, &world.with(&[&route, &kick])).unwrap();
    assert!(state.is_effective(kick.unsigned.operation_id));
    assert!(state.is_effective(route_id));
    assert_eq!(state.mailbox_route(MEMBER), None);
    assert_eq!(state.mailbox_routes().count(), 0);

    let ban = world.ban_member(&world.category_op, 1_100);
    let state = reduce_scoped_space(world.room, &world.with(&[&route, &ban])).unwrap();
    assert!(state.is_banned(MEMBER));
    assert_eq!(
        state.ineffective_reason(route_id),
        Some(&ScopedRejectReason::AfterDenialCutoff)
    );
    assert_eq!(state.mailbox_route(MEMBER), None);

    let leave = denial_operation(
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        world.room,
        RoomScopedDenialKind::MEMBER_LEFT,
        MEMBER,
        Some(accept_id),
        vec![chain_cutoff(None, &world.member_key, 2)],
        3,
        Some(route_id),
        vec![world.category_op.unsigned.operation_id],
        1_100,
    );
    let leave_id = leave.unsigned.operation_id;
    let invite_after = world.invite_member_after(&world.category_op, vec![leave_id], 22, 1_110);
    let rejoin = world.member_rejoin(&invite_after, &leave, 32, 1_115);
    let rejoin_id = rejoin.unsigned.operation_id;
    let rejoined = world.with(&[&route, &leave, &invite_after, &rejoin]);
    let state = reduce_scoped_space(world.room, &rejoined).unwrap();
    assert_eq!(state.membership(MEMBER), Some(rejoin_id));
    assert!(state.is_effective(route_id));
    assert_eq!(state.mailbox_route(MEMBER), None);

    let new_route = space_control_operation(
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        world.room,
        &mailbox_route_control(0x42),
        Some(&rejoin),
        vec![],
        1_120,
    );
    let ops = world.with(&[&route, &leave, &invite_after, &rejoin, &new_route]);
    let state = reduce_scoped_space(world.room, &ops).unwrap();
    assert_eq!(
        state.mailbox_route(MEMBER),
        Some(&ScopedSpaceMailboxRoute {
            operation_id: new_route.unsigned.operation_id,
            membership_operation_id: rejoin_id,
            route: mailbox_route_action(0x42),
        })
    );
    let mut reversed = ops;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(world.room, &reversed).unwrap(), state);
}

// ADR 0055 plan slice S35: history entitlement.

fn history_policy_control(history: RoomHistoryEntitlement) -> RoomScopedControlAction {
    RoomScopedControlAction::space_history_policy_set(&RoomSpaceHistoryPolicySetAction {
        version: WireVersion::new(),
        history,
    })
    .unwrap()
}

/// A read-write access grant to `grantee` reading `history`.
fn history_grant_control(
    grantee: RoomChannelAccessGrantee,
    history: RoomHistoryEntitlement,
) -> RoomScopedControlAction {
    RoomScopedControlAction::channel_access_granted(&RoomChannelAccessGrantedAction {
        version: WireVersion::new(),
        grantee,
        history,
        mode: RoomChannelAccessMode::READ_WRITE,
    })
    .unwrap()
}

/// OWNER's setting of the Space's history policy to `history`, after
/// `previous` in OWNER's Space chain, naming `causal_parents`.
fn owner_history_policy(
    owner_key: &DeviceKeyBundle,
    room: RoomId,
    history: RoomHistoryEntitlement,
    previous: &SignedRoomScopedOperation,
    causal_parents: Vec<RoomOperationId>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    space_control_operation(
        owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        &history_policy_control(history),
        Some(previous),
        causal_parents,
        created_at_ms,
    )
}

/// A Space whose history policy turns `FROM_GRANT` right after its genesis,
/// with one open channel -- its first epoch, then a read-write grant to
/// everyone of every retained epoch -- and MEMBER joined after the setting.
struct HistorySpace {
    room: RoomId,
    channel: RoomChannelId,
    owner_key: DeviceKeyBundle,
    member_key: DeviceKeyBundle,
    genesis_op: SignedRoomScopedOperation,
    policy_op: SignedRoomScopedOperation,
    channel_op: SignedRoomScopedOperation,
    epoch_op: SignedRoomScopedOperation,
    epoch_id: ChannelKeyEpochId,
    everyone_op: SignedRoomScopedOperation,
    invite_op: SignedRoomScopedOperation,
    accept_op: SignedRoomScopedOperation,
}

impl HistorySpace {
    fn operations(&self) -> Vec<SignedRoomScopedOperation> {
        vec![
            self.genesis_op.clone(),
            self.policy_op.clone(),
            self.channel_op.clone(),
            self.epoch_op.clone(),
            self.everyone_op.clone(),
            self.invite_op.clone(),
            self.accept_op.clone(),
        ]
    }

    /// The fixture's operations followed by `extra`.
    fn with(&self, extra: &[&SignedRoomScopedOperation]) -> Vec<SignedRoomScopedOperation> {
        let mut operations = self.operations();
        operations.extend(extra.iter().copied().cloned());
        operations
    }

    /// MEMBER's membership incarnation: its acceptance, signed at 1_040.
    fn member_incarnation(&self) -> RoomOperationId {
        self.accept_op.unsigned.operation_id
    }

    /// OWNER's next message in its writer lane of the open channel, after
    /// `previous` there, signed at `created_at_ms`.
    fn owner_message_after(
        &self,
        previous: &SignedRoomScopedOperation,
        nonce: u8,
        created_at_ms: u64,
    ) -> SignedRoomScopedOperation {
        message_operation(
            &self.owner_key,
            OWNER,
            OWNER_MANIFEST,
            self.room,
            self.channel,
            self.genesis_op.unsigned.operation_id,
            previous.unsigned.id_body.author_seq + 1,
            Some(previous.unsigned.operation_id),
            [nonce; 32],
            created_at_ms,
            self.epoch_id,
        )
    }
}

fn build_history_space() -> HistorySpace {
    let owner_key = device(1);
    let member_key = device(2);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let policy_op = owner_history_policy(
        &owner_key,
        room,
        RoomHistoryEntitlement::FROM_GRANT,
        &genesis_op,
        vec![],
        1_005,
    );
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
    let epoch_body = channel_key_epoch_body(&owner_key, OWNER, room, channel, 1, [91; 32]);
    let epoch_id = derive_channel_key_epoch_id(&epoch_body).unwrap();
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
    let everyone_op = channel_control_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        &history_grant_control(
            RoomChannelAccessGrantee::Everyone,
            RoomHistoryEntitlement::ALL_RETAINED,
        ),
        Some(&epoch_op),
        vec![],
        1_020,
    );
    let invite_op = invite_operation_by(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        MEMBER,
        3,
        Some(policy_op.unsigned.operation_id),
        vec![],
        [21; 32],
        1_030,
    );
    let invite_id = invite_op.unsigned.operation_id;
    let request = join_request(&member_key, room, invite_id, [31; 32], 1_035);
    let accept_op = acceptance_operation(&member_key, room, invite_id, request, 1_040);
    HistorySpace {
        room,
        channel,
        owner_key,
        member_key,
        genesis_op,
        policy_op,
        channel_op,
        epoch_op,
        epoch_id,
        everyone_op,
        invite_op,
        accept_op,
    }
}

#[test]
fn a_fresh_space_gives_new_members_every_retained_history() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let genesis_id = genesis_op.unsigned.operation_id;
    let state = reduce_scoped_space(room, &[genesis_op]).unwrap();
    assert_eq!(state.history_policy(), RoomHistoryEntitlement::ALL_RETAINED);
    assert!(state.history_policy_operation_id().is_none());
    assert_eq!(
        state.join_history(genesis_id),
        Some(RoomHistoryEntitlement::ALL_RETAINED)
    );
}

#[test]
fn history_policy_set_requires_manage_space_and_the_latest_setting_is_the_policy() {
    let space = build_history_space();
    let state = reduce_scoped_space(space.room, &space.operations()).unwrap();
    assert!(state.is_member(MEMBER));
    assert_eq!(state.history_policy(), RoomHistoryEntitlement::FROM_GRANT);
    assert_eq!(
        state.history_policy_operation_id(),
        Some(space.policy_op.unsigned.operation_id)
    );

    // MEMBER holds only the default (view + send) permissions: refused.
    let member_attempt = space_control_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        &history_policy_control(RoomHistoryEntitlement::ALL_RETAINED),
        Some(&space.accept_op),
        vec![],
        1_050,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &member_attempt),
        ScopedAuthorization::Reject(ScopedRejectReason::SpaceHistoryPolicyPermissionDenied)
    );

    // OWNER holds manage_space: its setting is admitted and, applied last,
    // is the policy, while the join before it keeps the one it followed.
    let reset = owner_history_policy(
        &space.owner_key,
        space.room,
        RoomHistoryEntitlement::ALL_RETAINED,
        &space.invite_op,
        vec![space.member_incarnation()],
        1_050,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &reset),
        ScopedAuthorization::Admit
    );
    let after = reduce_scoped_space(space.room, &space.with(&[&reset])).unwrap();
    assert_eq!(after.history_policy(), RoomHistoryEntitlement::ALL_RETAINED);
    assert_eq!(
        after.history_policy_operation_id(),
        Some(reset.unsigned.operation_id)
    );
    assert_eq!(
        after.join_history(space.member_incarnation()),
        Some(RoomHistoryEntitlement::FROM_GRANT)
    );
}

#[test]
fn history_policy_set_rejects_non_space_scope() {
    let owner_key = device(1);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let (channel_op, channel) =
        channel_created_operation(&owner_key, OWNER, OWNER_MANIFEST, room, [4; 32], 1_010);
    let state = reduce_scoped_space(room, &[genesis_op, channel_op.clone()]).unwrap();

    // Space-governance only, like the join policy: carried by a
    // channel-authority operation it is out of partition.
    let wrong_scope = channel_control_operation(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        channel,
        &history_policy_control(RoomHistoryEntitlement::FROM_GRANT),
        Some(&channel_op),
        vec![],
        1_020,
    );
    assert_eq!(
        authorize_scoped_operation(&state, &wrong_scope),
        ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload)
    );
}

/// Two settings forking OWNER's chain are both admitted and overwrite in
/// canonical order, as the join policy does -- the greater operation id
/// applies last and wins -- and a join whose invite follows both reads that
/// same winner, whatever order the operations arrive in.
#[test]
fn concurrent_history_policy_sets_fold_deterministically_under_every_permutation() {
    let owner_key = device(1);
    let member_key = device(2);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let from_grant = owner_history_policy(
        &owner_key,
        room,
        RoomHistoryEntitlement::FROM_GRANT,
        &genesis_op,
        vec![],
        1_020,
    );
    let all_retained = owner_history_policy(
        &owner_key,
        room,
        RoomHistoryEntitlement::ALL_RETAINED,
        &genesis_op,
        vec![],
        1_020,
    );
    let from_grant_id = from_grant.unsigned.operation_id;
    let all_retained_id = all_retained.unsigned.operation_id;
    let winner = if from_grant_id > all_retained_id {
        RoomHistoryEntitlement::FROM_GRANT
    } else {
        RoomHistoryEntitlement::ALL_RETAINED
    };
    let invite = invite_operation_by(
        &owner_key,
        OWNER,
        OWNER_MANIFEST,
        room,
        MEMBER,
        3,
        Some(from_grant_id),
        vec![all_retained_id],
        [21; 32],
        1_030,
    );
    let invite_id = invite.unsigned.operation_id;
    let request = join_request(&member_key, room, invite_id, [31; 32], 1_035);
    let accept = acceptance_operation(&member_key, room, invite_id, request, 1_040);
    let accept_id = accept.unsigned.operation_id;

    let operations = vec![genesis_op, from_grant, all_retained, invite, accept];
    let forward = reduce_scoped_space(room, &operations).unwrap();
    let mut reversed = operations;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(room, &reversed).unwrap(), forward);
    assert!(forward.is_admitted(from_grant_id));
    assert!(forward.is_admitted(all_retained_id));
    assert_eq!(forward.history_policy(), winner);
    assert_eq!(forward.join_history(accept_id), Some(winner));
}

/// A join reads the history policy in its own acceptance's causal past, not
/// the Space's current one: MEMBER's invite precedes OWNER's `FROM_GRANT`
/// setting, so MEMBER's join is concurrent with it and reads every retained
/// history, while THIRD's invite follows it.
#[test]
fn a_join_reads_the_history_policy_in_its_own_causal_past() {
    let owner_key = device(1);
    let member_key = device(2);
    let third_key = device(4);
    let (genesis_op, room) = genesis_operation(&owner_key, [9; 32]);
    let member_invite = invite_created_operation(
        &owner_key,
        room,
        2,
        Some(genesis_op.unsigned.operation_id),
        [21; 32],
        1_020,
    );
    let setting = owner_history_policy(
        &owner_key,
        room,
        RoomHistoryEntitlement::FROM_GRANT,
        &member_invite,
        vec![],
        1_030,
    );
    let third_invite = invite_created_operation_for(
        &owner_key,
        room,
        THIRD,
        4,
        Some(setting.unsigned.operation_id),
        [22; 32],
        1_040,
    );
    let member_invite_id = member_invite.unsigned.operation_id;
    let request = join_request(&member_key, room, member_invite_id, [31; 32], 1_050);
    let member_accept = acceptance_operation(&member_key, room, member_invite_id, request, 1_050);
    let third_invite_id = third_invite.unsigned.operation_id;
    let third_request = join_request_for(
        &third_key,
        room,
        third_invite_id,
        THIRD,
        THIRD_MANIFEST,
        [32; 32],
        1_060,
    );
    let third_accept = acceptance_operation_for(
        &third_key,
        room,
        third_invite_id,
        THIRD,
        THIRD_MANIFEST,
        third_request,
        1_060,
    );
    let member_id = member_accept.unsigned.operation_id;
    let third_id = third_accept.unsigned.operation_id;

    let operations = vec![
        genesis_op,
        member_invite,
        setting,
        third_invite,
        member_accept,
        third_accept,
    ];
    let state = reduce_scoped_space(room, &operations).unwrap();
    assert!(state.is_member(MEMBER) && state.is_member(THIRD));
    assert_eq!(state.history_policy(), RoomHistoryEntitlement::FROM_GRANT);
    assert_eq!(
        state.join_history(member_id),
        Some(RoomHistoryEntitlement::ALL_RETAINED)
    );
    assert_eq!(
        state.join_history(third_id),
        Some(RoomHistoryEntitlement::FROM_GRANT)
    );
    // Only a join founds an incarnation with a join history.
    assert_eq!(state.join_history(member_invite_id), None);
    let mut reversed = operations;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(room, &reversed).unwrap(), state);
}

/// A rejoin is judged afresh: MEMBER's first join, before any setting,
/// reads every retained history, and its rejoin after OWNER's `FROM_GRANT`
/// setting and a kick reads only from the rejoin on.
#[test]
fn a_rejoin_reads_the_history_policy_afresh() {
    let world = build_world();
    let setting = owner_history_policy(
        &world.owner_key,
        world.room,
        RoomHistoryEntitlement::FROM_GRANT,
        &world.category_op,
        vec![],
        1_090,
    );
    let kick = world.kick_member(&setting, 1_100);
    let invite = world.invite_member_after(&kick, vec![], 22, 1_110);
    let rejoin = world.member_rejoin(&invite, &world.accept_op, 32, 1_115);
    let rejoin_id = rejoin.unsigned.operation_id;
    let operations = world.with(&[&setting, &kick, &invite, &rejoin]);
    let state = reduce_scoped_space(world.room, &operations).unwrap();
    assert_eq!(state.membership(MEMBER), Some(rejoin_id));
    assert_eq!(
        state.join_history(world.member_incarnation()),
        Some(RoomHistoryEntitlement::ALL_RETAINED)
    );
    assert_eq!(
        state.join_history(rejoin_id),
        Some(RoomHistoryEntitlement::FROM_GRANT)
    );
}

/// Who reads what of an open channel: the owner everything, MEMBER -- joined
/// under `FROM_GRANT` -- from its join on, an outsider nothing, and MEMBER
/// everything once the owner appoints it an Admin.
#[test]
fn owner_and_admins_read_every_channel_whole_and_a_member_from_its_join() {
    let space = build_history_space();
    let state = reduce_scoped_space(space.room, &space.operations()).unwrap();
    assert_eq!(
        state.channel_history(OWNER, space.channel),
        Some(ScopedChannelHistory::AllRetained)
    );
    let from_join = ScopedHistoryAnchor {
        created_at_ms: 1_040,
        operation_id: space.member_incarnation(),
    };
    assert_eq!(
        state.channel_history(MEMBER, space.channel),
        Some(ScopedChannelHistory::FromAnchor(from_join))
    );
    assert_eq!(state.channel_history(OUTSIDER, space.channel), None);

    let appointment = space_control_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        &admin_appointed_control(MEMBER, space.member_incarnation()),
        Some(&space.invite_op),
        vec![space.member_incarnation()],
        1_050,
    );
    let appointed = reduce_scoped_space(space.room, &space.with(&[&appointment])).unwrap();
    assert!(appointed.is_admin(MEMBER));
    assert_eq!(
        appointed.channel_history(MEMBER, space.channel),
        Some(ScopedChannelHistory::AllRetained)
    );
}

/// A `FROM_GRANT` member is shown the open channel's content from its join
/// on: OWNER's message signed before the join is hidden, while one signed
/// after it shows though OWNER's writer lane never saw the join -- no lane
/// can, so the signed times decide -- and so does MEMBER's own. Hidden
/// content stays admitted with effect, and the owner is shown all of it.
#[test]
fn a_from_grant_member_is_shown_content_from_its_anchor_on() {
    let space = build_history_space();
    let owner_open = opened_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        space.channel,
        space.genesis_op.unsigned.operation_id,
        1,
        None,
        [51; 32],
        1_021,
    );
    let before = space.owner_message_after(&owner_open, 61, 1_025);
    let concurrent = space.owner_message_after(&before, 62, 1_045);
    let member_open = opened_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        space.channel,
        space.member_incarnation(),
        1,
        None,
        [52; 32],
        1_050,
    );
    let after = message_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        space.channel,
        space.member_incarnation(),
        2,
        Some(member_open.unsigned.operation_id),
        [63; 32],
        1_055,
        space.epoch_id,
    );
    let operations = space.with(&[&owner_open, &before, &concurrent, &member_open, &after]);
    let state = reduce_scoped_space(space.room, &operations).unwrap();
    let history = state.channel_history(MEMBER, space.channel).unwrap();
    for (message, shown) in [(&before, false), (&concurrent, true), (&after, true)] {
        assert!(state.is_effective(message.unsigned.operation_id));
        assert_eq!(history.shows(message.unsigned.id_body.created_at_ms), shown);
    }
    let owner_history = state.channel_history(OWNER, space.channel).unwrap();
    assert!(owner_history.shows(before.unsigned.id_body.created_at_ms));
}

/// A private channel's grant decides its grantee's history there, whatever
/// the join gave: MEMBER, joined under `FROM_GRANT`, reads one private
/// channel whole through an `ALL_RETAINED` grant, and another only from its
/// `FROM_GRANT` grant on.
#[test]
fn a_private_channel_grant_decides_its_grantees_history() {
    let space = build_history_space();
    let grantee = member_grantee(MEMBER, space.member_incarnation());
    let (whole_op, whole) = channel_created_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        [5; 32],
        1_100,
    );
    let whole_grant = channel_control_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        whole,
        &history_grant_control(grantee, RoomHistoryEntitlement::ALL_RETAINED),
        Some(&whole_op),
        vec![],
        1_110,
    );
    let (from_op, from) = channel_created_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        [6; 32],
        1_200,
    );
    let from_grant = channel_control_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        from,
        &history_grant_control(grantee, RoomHistoryEntitlement::FROM_GRANT),
        Some(&from_op),
        vec![],
        1_210,
    );
    let from_grant_anchor = ScopedHistoryAnchor {
        created_at_ms: 1_210,
        operation_id: from_grant.unsigned.operation_id,
    };
    let operations = space.with(&[&whole_op, &whole_grant, &from_op, &from_grant]);
    let state = reduce_scoped_space(space.room, &operations).unwrap();
    assert!(state.is_private(whole) && state.is_private(from));
    assert_eq!(
        state.channel_history(MEMBER, whole),
        Some(ScopedChannelHistory::AllRetained)
    );
    assert_eq!(
        state.channel_history(MEMBER, from),
        Some(ScopedChannelHistory::FromAnchor(from_grant_anchor))
    );
}

/// An open channel reads no more than its grant to everyone gives: MEMBER
/// joined before any setting, so its join reads every retained history and
/// it reads the world's channel whole, but a channel opened to everyone
/// `FROM_GRANT` shows it only what follows that grant.
#[test]
fn an_open_channels_grant_to_everyone_caps_what_a_join_gives() {
    let world = build_world();
    let (open_op, open) = channel_created_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        [7; 32],
        1_100,
    );
    let everyone = channel_control_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        open,
        &history_grant_control(
            RoomChannelAccessGrantee::Everyone,
            RoomHistoryEntitlement::FROM_GRANT,
        ),
        Some(&open_op),
        vec![],
        1_110,
    );
    let from_grant = ScopedHistoryAnchor {
        created_at_ms: 1_110,
        operation_id: everyone.unsigned.operation_id,
    };
    let state = reduce_scoped_space(world.room, &world.with(&[&open_op, &everyone])).unwrap();
    assert_eq!(
        state.join_history(world.member_incarnation()),
        Some(RoomHistoryEntitlement::ALL_RETAINED)
    );
    assert_eq!(
        state.channel_history(MEMBER, world.channel),
        Some(ScopedChannelHistory::AllRetained)
    );
    assert_eq!(
        state.channel_history(MEMBER, open),
        Some(ScopedChannelHistory::FromAnchor(from_grant))
    );
    assert_eq!(
        state.channel_history(OWNER, open),
        Some(ScopedChannelHistory::AllRetained)
    );
}

// ADR 0055 plan slices S41b, S42b and S44d: channel and Space names, topics
// and deletion, pins, reactions and typing standing.

fn channel_updated_control(name: Option<&str>, topic: Option<&str>) -> RoomScopedControlAction {
    RoomScopedControlAction::channel_updated(&RoomChannelUpdatedAction {
        version: WireVersion::new(),
        name: name.map(|name| RoomChannelName::new(name.to_string()).unwrap()),
        topic: topic.map(|topic| RoomChannelTopic::new(topic.to_string()).unwrap()),
    })
    .unwrap()
}

fn channel_archived_control() -> RoomScopedControlAction {
    RoomScopedControlAction::channel_archived(&RoomChannelArchivedAction {
        version: WireVersion::new(),
    })
    .unwrap()
}

fn space_updated_control(name: &str) -> RoomScopedControlAction {
    RoomScopedControlAction::space_updated(&RoomSpaceUpdatedAction {
        version: WireVersion::new(),
        name: RoomName::new(name.to_string()).unwrap(),
    })
    .unwrap()
}

fn space_archived_control() -> RoomScopedControlAction {
    RoomScopedControlAction::space_archived(&RoomSpaceArchivedAction {
        version: WireVersion::new(),
    })
    .unwrap()
}

fn pin_control(message: RoomOperationId) -> RoomScopedControlAction {
    RoomScopedControlAction::message_pinned(&RoomMessagePinnedAction {
        version: WireVersion::new(),
        message_create_operation_id: message,
    })
    .unwrap()
}

fn unpin_control(pin: RoomOperationId) -> RoomScopedControlAction {
    RoomScopedControlAction::message_unpinned(&RoomMessageUnpinnedAction {
        version: WireVersion::new(),
        pin_operation_id: pin,
    })
    .unwrap()
}

/// A `REACTION` publication in `account`'s writer lane naming the message
/// create `target` in clear, bound to the channel key epoch `epoch_id` (ADR
/// 0055 plan slice S42b): its object carries no message identity, like an
/// [`attachment_operation`]'s.
#[allow(clippy::too_many_arguments)]
fn reaction_operation(
    key: &DeviceKeyBundle,
    account: AccountId,
    manifest: ManifestId,
    room: RoomId,
    channel: RoomChannelId,
    membership: RoomOperationId,
    author_seq: u64,
    previous: Option<RoomOperationId>,
    nonce: [u8; 32],
    created_at_ms: u64,
    epoch_id: ChannelKeyEpochId,
    target: RoomOperationId,
) -> SignedRoomScopedOperation {
    let identity = ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: writer_scope(room, channel, account, membership),
        kind: ChannelObjectKind::REACTION,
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
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([107; 32]),
            ciphertext_bytes: CONTENT_CONTAINER_PREFIX_BYTES as u64
                + CONTENT_AEAD_TAG_BYTES as u64
                + identity_bytes,
            expires_at_ms: None,
        },
    };
    let publication = ChannelObjectPublication {
        version: WireVersion::new(),
        kind: ChannelPublicationKind::REACTION,
        commitment,
        original_create_operation_id: Some(target),
        epoch_id,
    };
    build_operation(
        writer_scope(room, channel, account, membership),
        key,
        account,
        manifest,
        author_seq,
        previous,
        vec![],
        writer_authority(room, channel, membership),
        created_at_ms,
        RoomOperationKind::MESSAGE,
        encode_canonical_body(&publication).unwrap(),
    )
}

impl ChannelSpace {
    /// OWNER's first device's `control` in the channel's scope, right after
    /// `previous` in its channel chain.
    fn owner_channel_control(
        &self,
        control: &RoomScopedControlAction,
        previous: &SignedRoomScopedOperation,
        created_at_ms: u64,
    ) -> SignedRoomScopedOperation {
        channel_control_operation(
            &self.space.owner_key,
            OWNER,
            OWNER_MANIFEST,
            self.space.room,
            self.channel,
            control,
            Some(previous),
            vec![],
            created_at_ms,
        )
    }

    /// `account`'s reaction in the channel to `target`, in the lane of its
    /// incarnation `membership` of `key`'s device, right after `previous`
    /// there -- its first there for `None` -- bound to the channel's epoch.
    #[allow(clippy::too_many_arguments)]
    fn reaction(
        &self,
        key: &DeviceKeyBundle,
        account: AccountId,
        manifest: ManifestId,
        membership: RoomOperationId,
        previous: Option<&SignedRoomScopedOperation>,
        nonce: u8,
        created_at_ms: u64,
        target: RoomOperationId,
    ) -> SignedRoomScopedOperation {
        reaction_operation(
            key,
            account,
            manifest,
            self.space.room,
            self.channel,
            membership,
            previous.map_or(1, |previous| previous.unsigned.id_body.author_seq + 1),
            previous.map(|previous| previous.unsigned.operation_id),
            [nonce; 32],
            created_at_ms,
            self.epoch_id,
            target,
        )
    }
}

/// A channel's name and topic are plain overwrites in its own scope (ADR
/// 0055 plan slice S41b): OWNER renames its channel and sets a topic, then
/// clears the topic. MEMBER, holding `manage_channels`, is refused while it
/// reads nothing of the channel and renames it once OWNER grants it; a
/// member reading and writing the channel without the bit renames and
/// deletes nothing.
#[test]
fn channel_updates_need_manage_channels_and_access_and_overwrite_each_field() {
    let bits = RoomPermissions::MANAGE_CHANNELS.bits();
    let fixture = build_channel_space(member_permissions(bits));
    let space = &fixture.space;
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let refused_rename = channel_control_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        fixture.channel,
        &channel_updated_control(Some("hall"), None),
        None,
        vec![fixture.epoch_op.unsigned.operation_id],
        1_070,
    );
    let state = reduce_scoped_space(space.room, &fixture.operations()).unwrap();
    assert_eq!(state.channel(fixture.channel).unwrap().topic, None);
    assert_eq!(
        authorize_scoped_operation(&state, &refused_rename),
        ScopedAuthorization::Reject(ScopedRejectReason::ChannelAccessDenied)
    );

    let member_grant = fixture.owner_grant(
        member_grantee(MEMBER, member_accept_id),
        RoomChannelAccessMode::READ_WRITE,
        &fixture.epoch_op,
        vec![],
        1_055,
    );
    let rename = fixture.owner_channel_control(
        &channel_updated_control(Some("lobby"), Some("Rules:\nbe kind")),
        &member_grant,
        1_057,
    );
    let clear =
        fixture.owner_channel_control(&channel_updated_control(None, Some("")), &rename, 1_060);
    let member_rename = channel_control_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        fixture.channel,
        &channel_updated_control(Some("hall"), None),
        None,
        vec![member_grant.unsigned.operation_id],
        1_070,
    );
    let state = reduce_scoped_space(space.room, &fixture.with(&[&member_grant, &rename])).unwrap();
    let channel = state.channel(fixture.channel).unwrap();
    assert_eq!(channel.name.as_str(), "lobby");
    assert_eq!(
        channel.topic.as_ref().map(RoomChannelTopic::as_str),
        Some("Rules:\nbe kind")
    );
    let ops = fixture.with(&[&member_grant, &rename, &clear, &member_rename]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(state.is_effective(member_rename.unsigned.operation_id));
    let channel = state.channel(fixture.channel).unwrap();
    assert!(["lobby", "hall"].contains(&channel.name.as_str()));
    assert_eq!(channel.topic, None);

    let plain = build_channel_space(member_permissions(0));
    let plain_grant = plain.owner_grant(
        member_grantee(MEMBER, plain.space.member_accept_op.unsigned.operation_id),
        RoomChannelAccessMode::READ_WRITE,
        &plain.epoch_op,
        vec![],
        1_055,
    );
    let state = reduce_scoped_space(plain.space.room, &plain.with(&[&plain_grant])).unwrap();
    for (control, refused) in [
        (
            channel_updated_control(Some("hall"), None),
            ScopedRejectReason::ChannelUpdatePermissionDenied,
        ),
        (
            channel_archived_control(),
            ScopedRejectReason::ChannelArchivePermissionDenied,
        ),
    ] {
        let operation = channel_control_operation(
            &plain.space.member_key,
            MEMBER,
            MEMBER_MANIFEST,
            plain.space.room,
            plain.channel,
            &control,
            None,
            vec![plain_grant.unsigned.operation_id],
            1_060,
        );
        assert_eq!(
            authorize_scoped_operation(&state, &operation),
            ScopedAuthorization::Reject(refused)
        );
    }
}

/// Concurrent renames and topics of one channel fold by plain overwrite in
/// canonical order (ADR 0055 plan slice S41b): OWNER, MEMBER and THIRD each
/// update the channel without having seen the others' updates, and every
/// order of the input folds to one state, in which each field holds one of
/// its writers' values.
#[test]
fn concurrent_channel_renames_and_topics_fold_to_one_state_under_every_permutation() {
    let bits = RoomPermissions::MANAGE_CHANNELS.bits();
    let fixture = build_channel_space(member_permissions(bits));
    let space = &fixture.space;
    let member_grant = fixture.owner_grant(
        member_grantee(MEMBER, space.member_accept_op.unsigned.operation_id),
        RoomChannelAccessMode::READ_WRITE,
        &fixture.epoch_op,
        vec![],
        1_055,
    );
    let third_grant = fixture.owner_grant(
        member_grantee(THIRD, space.third_accept_op.unsigned.operation_id),
        RoomChannelAccessMode::READ_WRITE,
        &member_grant,
        vec![],
        1_056,
    );
    let heads = vec![third_grant.unsigned.operation_id];
    let owner_update = fixture.owner_channel_control(
        &channel_updated_control(Some("alpha"), Some("one")),
        &third_grant,
        1_060,
    );
    let member_update = channel_control_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        fixture.channel,
        &channel_updated_control(Some("beta"), None),
        None,
        heads.clone(),
        1_060,
    );
    let third_update = channel_control_operation(
        &space.third_key,
        THIRD,
        THIRD_MANIFEST,
        space.room,
        fixture.channel,
        &channel_updated_control(None, Some("two")),
        None,
        heads,
        1_060,
    );
    let updates = [&owner_update, &member_update, &third_update];
    let mut folded: Option<ScopedSpaceState> = None;
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let mut extra = vec![&member_grant, &third_grant];
        extra.extend(order.map(|index| updates[index]));
        let state = reduce_scoped_space(space.room, &fixture.with(&extra)).unwrap();
        for update in updates {
            assert!(state.is_effective(update.unsigned.operation_id));
        }
        let first = folded.get_or_insert_with(|| state.clone());
        assert_eq!(&state, first, "order {order:?}");
    }
    let state = folded.unwrap();
    let channel = state.channel(fixture.channel).unwrap();
    assert!(["alpha", "beta"].contains(&channel.name.as_str()));
    let topic = channel.topic.as_ref().map(RoomChannelTopic::as_str);
    assert!(topic == Some("one") || topic == Some("two"), "{topic:?}");
}

/// Deleting a channel is terminal and idempotent (ADR 0055 plan slice
/// S41b): OWNER's and MEMBER's concurrent deletions are both admitted and
/// the first one the fold applies is kept, whatever the input order. A
/// rename after a deletion is admitted all the same, and so is content:
/// nothing about admission changes once a channel is deleted.
#[test]
fn deleting_a_channel_is_terminal_idempotent_and_changes_no_admission() {
    let bits = RoomPermissions::MANAGE_CHANNELS.bits();
    let fixture = build_channel_space(member_permissions(bits));
    let space = &fixture.space;
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let member_grant = fixture.owner_grant(
        member_grantee(MEMBER, member_accept_id),
        RoomChannelAccessMode::READ_WRITE,
        &fixture.epoch_op,
        vec![],
        1_055,
    );
    let owner_archive =
        fixture.owner_channel_control(&channel_archived_control(), &member_grant, 1_060);
    let member_archive = channel_control_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        fixture.channel,
        &channel_archived_control(),
        None,
        vec![member_grant.unsigned.operation_id],
        1_060,
    );
    let member_rename = channel_control_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        fixture.channel,
        &channel_updated_control(Some("gone"), None),
        Some(&member_archive),
        vec![],
        1_065,
    );
    let message = fixture.message(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        member_accept_id,
        None,
        61,
        1_070,
    );
    let state = reduce_scoped_space(space.room, &fixture.with(&[&member_grant])).unwrap();
    assert!(!state.is_channel_archived(fixture.channel));

    let archives = [
        owner_archive.unsigned.operation_id,
        member_archive.unsigned.operation_id,
    ];
    let ops = fixture.with(&[
        &member_grant,
        &owner_archive,
        &member_archive,
        &member_rename,
        &message,
    ]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(state.is_channel_archived(fixture.channel));
    let channel = state.channel(fixture.channel).unwrap();
    assert!(archives.contains(&channel.archived.unwrap()));
    assert_eq!(channel.name.as_str(), "gone");
    for operation in [&owner_archive, &member_archive, &member_rename, &message] {
        assert!(state.is_effective(operation.unsigned.operation_id));
    }
    assert!(!state.is_archived());
    assert!(!state.is_channel_archived(RoomChannelId::from_bytes([77; 32])));
    let mut reversed = ops;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(space.room, &reversed).unwrap(), state);
}

/// A deletion whose author lost `manage_channels` concurrently has no
/// effect (ADR 0055 plan slice S41b, owner decision 33): MEMBER, a channel
/// moderator through its role, deletes the channel concurrently with the
/// role's unassignment, and the unassignment's record there, keeping
/// nothing of MEMBER's channel chain, leaves the channel standing.
#[test]
fn a_deletion_by_an_author_losing_manage_channels_concurrently_has_no_effect() {
    let crew = build_crew_space();
    let space = &crew.space;
    let archive = channel_control_operation(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        space.room,
        crew.channel,
        &channel_archived_control(),
        None,
        vec![crew.member_grant.unsigned.operation_id],
        1_070,
    );
    let archive_id = archive.unsigned.operation_id;
    let state = reduce_scoped_space(space.room, &crew.with(&[&archive])).unwrap();
    assert!(state.is_effective(archive_id));
    assert!(state.is_channel_archived(crew.channel));

    let unassign = space.owner_control(
        &role_unassigned_control(crew.assign.unsigned.operation_id),
        &crew.assign,
        vec![],
        1_075,
    );
    let record = crew.member_record(
        &space.owner_key,
        unassign.unsigned.operation_id,
        0,
        Some(&crew.member_grant),
        vec![],
    );
    let ops = crew.with(&[&archive, &unassign, &record]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert_eq!(
        state.ineffective_reason(archive_id),
        Some(&ScopedRejectReason::PermissionRevoked)
    );
    assert!(!state.is_channel_archived(crew.channel));
}

/// A Space rename needs `manage_space` and folds by plain overwrite, and
/// only the owner deletes the Space, terminally and idempotently (ADR 0055
/// plan slice S41b): MEMBER renames the Space but cannot delete it, OWNER's
/// two devices delete it concurrently, and a rename after the deletion is
/// admitted all the same.
#[test]
fn space_renames_need_manage_space_and_only_the_owner_deletes_the_space() {
    let space = build_small_space(member_permissions(RoomPermissions::MANAGE_SPACE.bits()));
    let third_accept_id = space.third_accept_op.unsigned.operation_id;
    let rename = space.member_control(
        &space_updated_control("Renamed"),
        &space.member_accept_op,
        vec![third_accept_id],
        1_060,
    );
    let member_archive = space.member_control(&space_archived_control(), &rename, vec![], 1_065);
    let state = reduce_scoped_space(space.room, &space.with(&[&rename])).unwrap();
    assert_eq!(state.name().map(RoomName::as_str), Some("Renamed"));
    assert_eq!(
        authorize_scoped_operation(&state, &member_archive),
        ScopedAuthorization::Reject(ScopedRejectReason::SpaceArchiveNotOwner)
    );
    assert!(!state.is_archived());

    let owner_archive = space.owner_control(
        &space_archived_control(),
        &space.third_invite_op,
        space.heads(),
        1_070,
    );
    let second_archive = space_control_operation(
        &device(9),
        OWNER,
        OWNER_MANIFEST,
        space.room,
        &space_archived_control(),
        None,
        space.heads(),
        1_070,
    );
    let late_rename = space.member_control(
        &space_updated_control("After"),
        &rename,
        vec![owner_archive.unsigned.operation_id],
        1_080,
    );
    let ops = space.with(&[&rename, &owner_archive, &second_archive, &late_rename]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(state.is_archived());
    for operation in [&owner_archive, &second_archive, &late_rename] {
        assert!(state.is_effective(operation.unsigned.operation_id));
    }
    assert_eq!(state.name().map(RoomName::as_str), Some("After"));
    let mut reversed = ops;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(space.room, &reversed).unwrap(), state);

    let plain = build_small_space(member_permissions(0));
    let refused = plain.member_control(
        &space_updated_control("Renamed"),
        &plain.member_accept_op,
        vec![plain.third_accept_op.unsigned.operation_id],
        1_060,
    );
    let state = reduce_scoped_space(plain.room, &plain.operations()).unwrap();
    assert_eq!(state.name().map(RoomName::as_str), Some("Test Space"));
    assert_eq!(
        authorize_scoped_operation(&state, &refused),
        ScopedAuthorization::Reject(ScopedRejectReason::SpaceUpdatePermissionDenied)
    );
}

/// Nobody takes part in a deleted channel's voice or types in a deleted
/// channel, whether the channel itself or its Space was deleted (ADR 0055
/// plan slices S41b and S44d), though every member keeps reading it.
#[test]
fn a_deleted_channel_or_space_ends_voice_and_typing_standing() {
    let voice = build_typed_channel_space(member_permissions(voice_bits()), RoomChannelType::VOICE);
    let text = build_channel_space(member_permissions(0));
    let read_write = Some(RoomChannelAccessMode::READ_WRITE);
    for fixture in [&voice, &text] {
        let member_accept_id = fixture.space.member_accept_op.unsigned.operation_id;
        let grant = fixture.owner_grant(
            member_grantee(MEMBER, member_accept_id),
            RoomChannelAccessMode::READ_WRITE,
            &fixture.epoch_op,
            vec![],
            1_055,
        );
        let channel_archive =
            fixture.owner_channel_control(&channel_archived_control(), &grant, 1_060);
        let space_archive = fixture.space.owner_control(
            &space_archived_control(),
            &fixture.space.third_invite_op,
            fixture.space.heads(),
            1_060,
        );
        let state = reduce_scoped_space(fixture.space.room, &fixture.with(&[&grant])).unwrap();
        let is_voice = state.channel_type(fixture.channel) == Some(RoomChannelType::VOICE);
        for account in [OWNER, MEMBER] {
            assert_eq!(
                state.voice_standing(account, fixture.channel),
                is_voice.then_some(ScopedVoiceStanding::Speak)
            );
            assert_eq!(state.typing_standing(account, fixture.channel), !is_voice);
        }
        for deletion in [&channel_archive, &space_archive] {
            let ops = fixture.with(&[&grant, deletion]);
            let state = reduce_scoped_space(fixture.space.room, &ops).unwrap();
            assert!(state.is_effective(deletion.unsigned.operation_id));
            for account in [OWNER, MEMBER] {
                assert_eq!(state.voice_standing(account, fixture.channel), None);
                assert!(!state.typing_standing(account, fixture.channel));
                assert_eq!(state.channel_access(account, fixture.channel), read_write);
            }
        }
    }
}

/// Typing counts from an account that reads and writes a text channel now
/// (plan slice S44d): the owner, an Admin, and a member a read-write member,
/// role or everyone grant reaches; never a read-only reader, a member a
/// private channel leaves out, an outsider, a voice or unknown channel, a
/// kicked or banned member, or a member whose only grant the same fold
/// revokes.
#[test]
fn typing_standing_needs_read_write_access_to_a_text_channel() {
    let fixture = build_channel_space(member_permissions(0));
    let space = &fixture.space;
    let channel = fixture.channel;
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let third_accept_id = space.third_accept_op.unsigned.operation_id;
    let state = reduce_scoped_space(space.room, &fixture.operations()).unwrap();
    assert!(state.typing_standing(OWNER, channel));
    for account in [MEMBER, THIRD, OUTSIDER] {
        assert!(!state.typing_standing(account, channel));
    }
    assert!(!state.typing_standing(OWNER, RoomChannelId::from_bytes([77; 32])));

    // A read-write member grant for MEMBER, a read-only one for THIRD, and
    // then an Admin appointment for THIRD.
    let member_grant = fixture.owner_grant(
        member_grantee(MEMBER, member_accept_id),
        RoomChannelAccessMode::READ_WRITE,
        &fixture.epoch_op,
        vec![],
        1_055,
    );
    let third_grant = fixture.owner_grant(
        member_grantee(THIRD, third_accept_id),
        RoomChannelAccessMode::READ_ONLY,
        &member_grant,
        vec![],
        1_056,
    );
    let granted = fixture.with(&[&member_grant, &third_grant]);
    let state = reduce_scoped_space(space.room, &granted).unwrap();
    assert!(state.typing_standing(MEMBER, channel));
    assert!(!state.typing_standing(THIRD, channel));
    let appoint = space.owner_control(
        &admin_appointed_control(THIRD, third_accept_id),
        &space.third_invite_op,
        space.heads(),
        1_060,
    );
    let ops = fixture.with(&[&member_grant, &third_grant, &appoint]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(state.is_admin(THIRD));
    assert!(state.typing_standing(THIRD, channel));

    // A read-write grant to a role THIRD holds, or to everyone.
    let writers = space.define_role("Writers", RoomPermissions::VIEW_CHANNEL);
    let writers_id = writers.unsigned.operation_id;
    let assign = space.owner_control(
        &role_assigned_control(writers_id, THIRD, third_accept_id),
        &writers,
        vec![],
        1_065,
    );
    let role_grant = fixture.owner_grant(
        RoomChannelAccessGrantee::Role {
            role_id: writers_id,
        },
        RoomChannelAccessMode::READ_WRITE,
        &member_grant,
        vec![],
        1_070,
    );
    let ops = fixture.with(&[&member_grant, &writers, &assign, &role_grant]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(state.typing_standing(THIRD, channel));
    let everyone = fixture.owner_grant(
        RoomChannelAccessGrantee::Everyone,
        RoomChannelAccessMode::READ_WRITE,
        &member_grant,
        vec![],
        1_070,
    );
    let ops = fixture.with(&[&member_grant, &everyone]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(state.typing_standing(THIRD, channel));

    // A grant the same fold revokes gives nothing.
    let revocation = fixture.owner_revocation(&member_grant, &member_grant, vec![], 1_075);
    let ops = fixture.with(&[&member_grant, &revocation]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(!state.typing_standing(MEMBER, channel));

    // A kicked or banned member types nowhere.
    for (kind, membership) in [
        (RoomScopedDenialKind::GRANT_REVOKED, Some(member_accept_id)),
        (RoomScopedDenialKind::ACCOUNT_BANNED, None),
    ] {
        let denial = denial_operation(
            &space.owner_key,
            OWNER,
            OWNER_MANIFEST,
            space.room,
            kind,
            MEMBER,
            membership,
            vec![chain_cutoff(None, &space.member_key, 1)],
            4,
            Some(space.third_invite_op.unsigned.operation_id),
            space.heads(),
            1_080,
        );
        let ops = fixture.with(&[&member_grant, &denial]);
        let state = reduce_scoped_space(space.room, &ops).unwrap();
        assert!(!state.is_member(MEMBER));
        assert!(!state.typing_standing(MEMBER, channel));
    }

    // A voice channel carries no typing.
    let voice = build_typed_channel_space(member_permissions(0), RoomChannelType::VOICE);
    let state = reduce_scoped_space(voice.space.room, &voice.operations()).unwrap();
    assert!(!state.typing_standing(OWNER, voice.channel));
}

/// A channel's pins are an observed-remove set (ADR 0055 plan slice S41b):
/// OWNER pins a message and unpins it, which ends that pin alone, while a
/// pin of the same message concurrent with the unpin stays live, whatever
/// the input order. A pin following a live pin of the same message is a
/// duplicate; an unpin names only a pin of its own channel in its causal
/// past; and both need `delete_others_messages` beside access.
#[test]
fn pins_are_an_observed_remove_set_gated_by_delete_others_messages() {
    let fixture = build_channel_space(member_permissions(0));
    let space = &fixture.space;
    let owner_second_device = device(9);
    let target = RoomOperationId::from_bytes([61; 32]);
    let other_target = RoomOperationId::from_bytes([62; 32]);
    let member_grant = fixture.owner_grant(
        member_grantee(MEMBER, space.member_accept_op.unsigned.operation_id),
        RoomChannelAccessMode::READ_WRITE,
        &fixture.epoch_op,
        vec![],
        1_055,
    );
    let member_grant_id = member_grant.unsigned.operation_id;
    let pin = fixture.owner_channel_control(&pin_control(target), &member_grant, 1_060);
    let pin_id = pin.unsigned.operation_id;
    let state = reduce_scoped_space(space.room, &fixture.with(&[&member_grant, &pin])).unwrap();
    assert!(state.is_effective(pin_id));
    assert_eq!(
        state.live_pins(fixture.channel).collect::<Vec<_>>(),
        vec![(pin_id, target)]
    );
    let duplicate = fixture.owner_channel_control(&pin_control(target), &pin, 1_065);
    assert_eq!(
        authorize_scoped_operation(&state, &duplicate),
        ScopedAuthorization::Reject(ScopedRejectReason::PinAlreadyLive)
    );
    let second = fixture.owner_channel_control(&pin_control(other_target), &pin, 1_065);
    assert_eq!(
        authorize_scoped_operation(&state, &second),
        ScopedAuthorization::Admit
    );

    let unpin = fixture.owner_channel_control(&unpin_control(pin_id), &pin, 1_070);
    let concurrent = channel_control_operation(
        &owner_second_device,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        fixture.channel,
        &pin_control(target),
        None,
        vec![member_grant_id],
        1_068,
    );
    let repin = fixture.owner_channel_control(&pin_control(target), &unpin, 1_075);
    let ops = fixture.with(&[&member_grant, &pin, &unpin, &concurrent, &repin]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    for operation in [&pin, &unpin, &concurrent, &repin] {
        assert!(state.is_effective(operation.unsigned.operation_id));
    }
    let mut live = vec![
        (concurrent.unsigned.operation_id, target),
        (repin.unsigned.operation_id, target),
    ];
    live.sort();
    assert_eq!(state.live_pins(fixture.channel).collect::<Vec<_>>(), live);
    let mut reversed = ops.clone();
    reversed.reverse();
    assert_eq!(reduce_scoped_space(space.room, &reversed).unwrap(), state);

    // An unpin of an operation that is no pin of this channel in its own
    // causal past: none at all, one it never saw, one that is no pin, and
    // another channel's.
    let (other_channel_op, other_channel) = channel_created_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        [6; 32],
        1_012,
    );
    let other_pin = channel_control_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        other_channel,
        &pin_control(target),
        Some(&other_channel_op),
        vec![],
        1_062,
    );
    let mut with_other = ops;
    with_other.extend([other_channel_op, other_pin.clone()]);
    let state = reduce_scoped_space(space.room, &with_other).unwrap();
    assert!(state.is_effective(other_pin.unsigned.operation_id));
    for named in [
        RoomOperationId::from_bytes([63; 32]),
        concurrent.unsigned.operation_id,
        member_grant_id,
        other_pin.unsigned.operation_id,
    ] {
        let stray = fixture.owner_channel_control(&unpin_control(named), &repin, 1_080);
        assert_eq!(
            authorize_scoped_operation(&state, &stray),
            ScopedAuthorization::Reject(ScopedRejectReason::UnknownPin)
        );
    }

    // MEMBER reads and writes the channel but lacks delete_others_messages.
    for control in [
        pin_control(other_target),
        unpin_control(repin.unsigned.operation_id),
    ] {
        let operation = channel_control_operation(
            &space.member_key,
            MEMBER,
            MEMBER_MANIFEST,
            space.room,
            fixture.channel,
            &control,
            None,
            vec![repin.unsigned.operation_id],
            1_085,
        );
        assert_eq!(
            authorize_scoped_operation(&state, &operation),
            ScopedAuthorization::Reject(ScopedRejectReason::PinPermissionDenied)
        );
    }
}

/// A reaction needs `add_reactions` and read access, and waits for its
/// target (ADR 0055 plan slice S42b): MEMBER, reading and writing, and
/// THIRD, reading only, react to OWNER's message and both reactions stand,
/// whatever the input order. Without a source of access a reaction waits for
/// one, and without the message for it by name; a target that is no message
/// create of the reaction's own channel refuses it, and so do a reader
/// without the bit and a voice channel.
#[test]
fn reactions_need_add_reactions_and_read_access_and_wait_for_their_target() {
    let bits = RoomPermissions::ADD_REACTIONS.bits();
    let fixture = build_channel_space(member_permissions(bits));
    let space = &fixture.space;
    let genesis_id = space.genesis_op.unsigned.operation_id;
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let third_accept_id = space.third_accept_op.unsigned.operation_id;
    let member_grant = fixture.owner_grant(
        member_grantee(MEMBER, member_accept_id),
        RoomChannelAccessMode::READ_WRITE,
        &fixture.epoch_op,
        vec![],
        1_055,
    );
    let third_grant = fixture.owner_grant(
        member_grantee(THIRD, third_accept_id),
        RoomChannelAccessMode::READ_ONLY,
        &member_grant,
        vec![],
        1_056,
    );
    let message = fixture.message(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        genesis_id,
        None,
        60,
        1_060,
    );
    let message_id = message.unsigned.operation_id;
    let member_reaction = fixture.reaction(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        member_accept_id,
        None,
        61,
        1_065,
        message_id,
    );
    let third_reaction = fixture.reaction(
        &space.third_key,
        THIRD,
        THIRD_MANIFEST,
        third_accept_id,
        None,
        62,
        1_066,
        message_id,
    );
    let ops = fixture.with(&[
        &member_grant,
        &third_grant,
        &message,
        &member_reaction,
        &third_reaction,
    ]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    let mut reactions = vec![
        member_reaction.unsigned.operation_id,
        third_reaction.unsigned.operation_id,
    ];
    reactions.sort();
    for reaction_id in &reactions {
        assert!(state.is_effective(*reaction_id));
    }
    assert_eq!(state.reactions(message_id).collect::<Vec<_>>(), reactions);
    let mut reversed = ops;
    reversed.reverse();
    assert_eq!(reduce_scoped_space(space.room, &reversed).unwrap(), state);

    let state = reduce_scoped_space(space.room, &fixture.with(&[&message])).unwrap();
    assert_eq!(
        authorize_scoped_operation(&state, &member_reaction),
        ScopedAuthorization::Pending { missing: vec![] }
    );
    let state =
        reduce_scoped_space(space.room, &fixture.with(&[&member_grant, &third_grant])).unwrap();
    assert_eq!(
        authorize_scoped_operation(&state, &member_reaction),
        ScopedAuthorization::Pending {
            missing: vec![(channel_scope(space.room, fixture.channel), message_id)],
        }
    );
    assert_eq!(state.reactions(message_id).count(), 0);

    // A message of another channel, an attachment and a grant are no
    // message create of this channel.
    let (other_channel_op, other_channel) = channel_created_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        [6; 32],
        1_012,
    );
    let other_epoch_body = channel_key_epoch_body(
        &space.owner_key,
        OWNER,
        space.room,
        other_channel,
        1,
        [92; 32],
    );
    let other_epoch_op = channel_key_epoch_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        other_channel,
        other_epoch_body,
        ChannelKeyEpochReasonKind::INITIAL,
        None,
        2,
        Some(other_channel_op.unsigned.operation_id),
        1_014,
    );
    let other_message = message_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        other_channel,
        genesis_id,
        1,
        None,
        [63; 32],
        1_060,
        derive_channel_key_epoch_id(&other_epoch_body).unwrap(),
    );
    let attachment = attachment_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        fixture.channel,
        genesis_id,
        2,
        Some(message_id),
        [64; 32],
        1_062,
        fixture.epoch_id,
    );
    let ops = fixture.with(&[
        &member_grant,
        &third_grant,
        &message,
        &attachment,
        &other_channel_op,
        &other_epoch_op,
        &other_message,
    ]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    for target in [&other_message, &attachment, &member_grant] {
        let target_id = target.unsigned.operation_id;
        assert!(state.is_effective(target_id));
        let reaction = fixture.reaction(
            &space.member_key,
            MEMBER,
            MEMBER_MANIFEST,
            member_accept_id,
            None,
            65,
            1_070,
            target_id,
        );
        assert_eq!(
            authorize_scoped_operation(&state, &reaction),
            ScopedAuthorization::Reject(ScopedRejectReason::InvalidReactionTarget)
        );
    }

    let plain = build_channel_space(member_permissions(0));
    let plain_accept_id = plain.space.member_accept_op.unsigned.operation_id;
    let plain_grant = plain.owner_grant(
        member_grantee(MEMBER, plain_accept_id),
        RoomChannelAccessMode::READ_WRITE,
        &plain.epoch_op,
        vec![],
        1_055,
    );
    let plain_message = plain.message(
        &plain.space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        plain.space.genesis_op.unsigned.operation_id,
        None,
        60,
        1_060,
    );
    let refused = plain.reaction(
        &plain.space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        plain_accept_id,
        None,
        61,
        1_065,
        plain_message.unsigned.operation_id,
    );
    let ops = plain.with(&[&plain_grant, &plain_message]);
    let state = reduce_scoped_space(plain.space.room, &ops).unwrap();
    assert_eq!(
        authorize_scoped_operation(&state, &refused),
        ScopedAuthorization::Reject(ScopedRejectReason::ReactionPermissionDenied)
    );

    let voice = build_typed_channel_space(member_permissions(bits), RoomChannelType::VOICE);
    let voice_reaction = voice.reaction(
        &voice.space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        voice.space.genesis_op.unsigned.operation_id,
        None,
        61,
        1_065,
        RoomOperationId::from_bytes([61; 32]),
    );
    let state = reduce_scoped_space(voice.space.room, &voice.operations()).unwrap();
    assert_eq!(
        authorize_scoped_operation(&state, &voice_reaction),
        ScopedAuthorization::Reject(ScopedRejectReason::VoiceChannelContent)
    );
}

/// A reaction is content of its reactor's own lane (ADR 0055 plan slice
/// S42b): one to a deleted message is admitted all the same, as an edit of
/// one is, while one MEMBER wrote in a lane its kick's record cuts has no
/// effect and counts for nothing.
#[test]
fn a_reaction_to_a_deleted_message_stands_and_one_in_a_cut_lane_has_no_effect() {
    let fixture = build_channel_space(member_permissions(RoomPermissions::ADD_REACTIONS.bits()));
    let space = &fixture.space;
    let genesis_id = space.genesis_op.unsigned.operation_id;
    let member_accept_id = space.member_accept_op.unsigned.operation_id;
    let member_grant = fixture.owner_grant(
        member_grantee(MEMBER, member_accept_id),
        RoomChannelAccessMode::READ_WRITE,
        &fixture.epoch_op,
        vec![],
        1_055,
    );
    let message = fixture.message(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        genesis_id,
        None,
        60,
        1_060,
    );
    let message_id = message.unsigned.operation_id;
    let tombstone = tombstone_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        fixture.channel,
        genesis_id,
        2,
        Some(message_id),
        RoomScopedMessageIdBody {
            version: WireVersion::new(),
            room_id: space.room,
            channel_id: fixture.channel,
            author_account_id: OWNER,
            nonce: [60; 32],
        },
        message_id,
        1_062,
    );
    let reaction = fixture.reaction(
        &space.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        member_accept_id,
        None,
        61,
        1_065,
        message_id,
    );
    let reaction_id = reaction.unsigned.operation_id;
    let ops = fixture.with(&[&member_grant, &message, &tombstone, &reaction]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert!(state.is_message_deleted(message_id));
    assert!(state.is_effective(reaction_id));
    assert_eq!(
        state.reactions(message_id).collect::<Vec<_>>(),
        vec![reaction_id]
    );

    let kick = denial_operation(
        &space.owner_key,
        OWNER,
        OWNER_MANIFEST,
        space.room,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member_accept_id),
        vec![chain_cutoff(None, &space.member_key, 1)],
        4,
        Some(space.third_invite_op.unsigned.operation_id),
        space.heads(),
        1_070,
    );
    let record = fixture.owner_record(&kick, MEMBER, vec![], &member_grant, 1_075);
    let ops = fixture.with(&[&member_grant, &message, &reaction, &kick, &record]);
    let state = reduce_scoped_space(space.room, &ops).unwrap();
    assert_eq!(
        state.ineffective_reason(reaction_id),
        Some(&ScopedRejectReason::AfterDenialCutoff)
    );
    assert_eq!(state.reactions(message_id).count(), 0);
}

// ADR 0055 plan slice S37g, owner decision 88: device losses.

/// A device loss: `author_key`'s statement, as `author`, that `subject`
/// revoked `revoked`'s device in manifest `[99; 32]`, cutting that device's
/// Space-scope chain at `cutoffs`, after `previous` in `author_key`'s Space
/// chain and naming `causal_parents`.
#[allow(clippy::too_many_arguments)]
fn device_loss_operation(
    author_key: &DeviceKeyBundle,
    author: AccountId,
    author_manifest: ManifestId,
    room: RoomId,
    subject: AccountId,
    revoked: &DeviceKeyBundle,
    cutoffs: Vec<RoomScopedChainCutoff>,
    previous: Option<&SignedRoomScopedOperation>,
    causal_parents: Vec<RoomOperationId>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let action = RoomDeviceRevokedAction {
        version: WireVersion::new(),
        subject_account_id: subject,
        device_id: revoked.device_id(),
        device_generation: revoked.generation(),
        revoking_manifest_id: ManifestId::from_bytes([99; 32]),
        cutoffs: sorted_cutoffs(cutoffs),
    };
    let control = RoomScopedControlAction::device_revoked(&action).unwrap();
    space_control_operation(
        author_key,
        author,
        author_manifest,
        room,
        &control,
        previous,
        causal_parents,
        created_at_ms,
    )
}

/// OWNER's second device writes in the world's channel, its account revokes
/// it, and it goes on signing under its older manifest: a message, then a
/// kick of MEMBER. OWNER's first device states the loss, having admitted
/// nothing of the device's Space chain, and the channel's record keeps its
/// lane up to its first message: the kick and the later message are admitted
/// without effect, the earlier message keeps its effect, in whatever order
/// the operations fold. A fold holding the device's operations but not its
/// loss -- a peer that has not learned of the revocation -- admits both with
/// effect, and the loss's arrival recomputes them. While the channel holds no
/// record of the loss the device's content there waits, and content extends
/// a fold of the governance exactly.
#[test]
fn a_revoked_devices_message_and_kick_after_its_loss_have_no_effect() {
    let world = build_world();
    let revoked = device(9);
    let incarnation = world.owner_incarnation();
    let accept_id = world.accept_op.unsigned.operation_id;
    let open = opened_operation(
        &revoked,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        incarnation,
        1,
        None,
        [53; 32],
        1_090,
    );
    let before = message_operation(
        &revoked,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        incarnation,
        2,
        Some(open.unsigned.operation_id),
        [65; 32],
        1_095,
        world.epoch_id,
    );
    let after = message_operation(
        &revoked,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        incarnation,
        3,
        Some(before.unsigned.operation_id),
        [66; 32],
        1_120,
        world.epoch_id,
    );
    let kick = denial_operation(
        &revoked,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(accept_id),
        vec![chain_cutoff(None, &world.member_key, 1)],
        1,
        None,
        vec![accept_id],
        1_125,
    );
    let loss = device_loss_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        OWNER,
        &revoked,
        vec![],
        Some(&world.category_op),
        vec![],
        1_110,
    );
    let loss_id = loss.unsigned.operation_id;
    let record = revocation_record_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        loss_id,
        OWNER,
        vec![chain_cutoff(Some(incarnation), &revoked, 2)],
        6,
        Some(world.placement_op.unsigned.operation_id),
        vec![],
        1_115,
    );

    let unaware =
        reduce_scoped_space(world.room, &world.with(&[&open, &before, &after, &kick])).unwrap();
    assert!(!unaware.is_member(MEMBER));
    assert!(unaware.is_effective(kick.unsigned.operation_id));
    assert!(unaware.is_effective(after.unsigned.operation_id));

    let ops = world.with(&[&open, &before, &after, &kick, &loss, &record]);
    let state = reduce_scoped_space(world.room, &ops).unwrap();
    let stated = state.device_loss(loss_id).unwrap();
    assert_eq!(stated.subject_account_id, OWNER);
    assert_eq!(
        (stated.device_id, stated.device_generation),
        (revoked.device_id(), revoked.generation())
    );
    assert!(state.device_lost(OWNER, revoked.device_id(), revoked.generation()));
    assert!(!state.device_lost(OWNER, world.owner_key.device_id(), 1));
    assert!(state.is_member(MEMBER));
    for cut in [&kick, &after] {
        let operation_id = cut.unsigned.operation_id;
        assert!(state.is_admitted(operation_id));
        assert_eq!(
            state.ineffective_reason(operation_id),
            Some(&ScopedRejectReason::DeviceRevoked)
        );
    }
    for kept in [
        &open,
        &before,
        &record,
        &world.owner_message,
        &world.member_message,
    ] {
        assert!(state.is_effective(kept.unsigned.operation_id));
    }
    assert!(state.unrecorded_losses(world.channel).is_empty());
    let mut reversed = ops.clone();
    reversed.reverse();
    assert_eq!(reduce_scoped_space(world.room, &reversed).unwrap(), state);

    let waiting = reduce_scoped_space(
        world.room,
        &world.with(&[&open, &before, &after, &kick, &loss]),
    )
    .unwrap();
    for held in [&open, &before, &after] {
        let operation_id = held.unsigned.operation_id;
        assert!(!waiting.is_admitted(operation_id));
        assert_eq!(waiting.rejection_reason(operation_id), None);
    }
    assert_eq!(
        authorize_scoped_operation(&waiting, &open),
        ScopedAuthorization::Pending { missing: vec![] }
    );
    assert_eq!(
        waiting.unrecorded_losses(world.channel),
        BTreeSet::from([(loss_id, OWNER)])
    );
    assert_eq!(
        waiting.ineffective_reason(kick.unsigned.operation_id),
        Some(&ScopedRejectReason::DeviceRevoked)
    );

    let governance =
        reduce_scoped_space_extensible(world.room, &world.with(&[&kick, &loss, &record])).unwrap();
    let extended = extend_scoped_space(&governance, &[open, before, after])
        .unwrap()
        .unwrap();
    assert_eq!(
        extended,
        reduce_scoped_space_extensible(world.room, &ops).unwrap()
    );
}

/// Two devices of OWNER state the loss of a third concurrently, each with
/// the device's chains as it had admitted them: the first had seen both of
/// its invites, the second only the first, and their records in the channel
/// keep its lane up to three and two. The losses intersect in the Space scope
/// and the records in the channel, so the smaller cutoff wins wherever the
/// operations fold -- and while one loss has no record in the channel, the
/// device's content there waits for it.
#[test]
fn concurrent_device_losses_intersect_to_the_smaller_cutoff() {
    let world = build_world();
    let revoked = device(9);
    let sibling = device(10);
    let incarnation = world.owner_incarnation();
    let placement_id = world.placement_op.unsigned.operation_id;
    let first_invite = invite_operation_by(
        &revoked,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        THIRD,
        1,
        None,
        vec![world.category_op.unsigned.operation_id],
        [71; 32],
        1_090,
    );
    let second_invite = invite_operation_by(
        &revoked,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        THIRD,
        2,
        Some(first_invite.unsigned.operation_id),
        vec![],
        [72; 32],
        1_095,
    );
    let open = opened_operation(
        &revoked,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        incarnation,
        1,
        None,
        [54; 32],
        1_090,
    );
    let first_message = message_operation(
        &revoked,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        incarnation,
        2,
        Some(open.unsigned.operation_id),
        [67; 32],
        1_092,
        world.epoch_id,
    );
    let second_message = message_operation(
        &revoked,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        incarnation,
        3,
        Some(first_message.unsigned.operation_id),
        [68; 32],
        1_097,
        world.epoch_id,
    );
    let wide = device_loss_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        OWNER,
        &revoked,
        vec![chain_cutoff(None, &revoked, 2)],
        Some(&world.category_op),
        vec![second_invite.unsigned.operation_id],
        1_100,
    );
    let narrow = device_loss_operation(
        &sibling,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        OWNER,
        &revoked,
        vec![chain_cutoff(None, &revoked, 1)],
        None,
        vec![first_invite.unsigned.operation_id],
        1_100,
    );
    let wide_record = revocation_record_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        wide.unsigned.operation_id,
        OWNER,
        vec![chain_cutoff(Some(incarnation), &revoked, 3)],
        6,
        Some(placement_id),
        vec![],
        1_105,
    );
    let narrow_record = revocation_record_operation(
        &sibling,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        narrow.unsigned.operation_id,
        OWNER,
        vec![chain_cutoff(Some(incarnation), &revoked, 2)],
        1,
        None,
        vec![placement_id],
        1_105,
    );
    let extra = [
        &first_invite,
        &second_invite,
        &open,
        &first_message,
        &second_message,
        &wide,
        &narrow,
        &wide_record,
        &narrow_record,
    ];

    let ops = world.with(&extra);
    let state = reduce_scoped_space(world.room, &ops).unwrap();
    for loss in [&wide, &narrow, &wide_record, &narrow_record] {
        assert!(state.is_effective(loss.unsigned.operation_id));
    }
    for kept in [&first_invite, &open, &first_message] {
        assert!(state.is_effective(kept.unsigned.operation_id));
    }
    for cut in [&second_invite, &second_message] {
        assert_eq!(
            state.ineffective_reason(cut.unsigned.operation_id),
            Some(&ScopedRejectReason::DeviceRevoked)
        );
    }
    let mut reversed = ops.clone();
    reversed.reverse();
    assert_eq!(reduce_scoped_space(world.room, &reversed).unwrap(), state);
    let mut rotated = ops.clone();
    rotated.rotate_left(ops.len() / 2);
    assert_eq!(reduce_scoped_space(world.room, &rotated).unwrap(), state);

    let without_narrow_record = world.with(&extra[..extra.len() - 1]);
    let waiting = reduce_scoped_space(world.room, &without_narrow_record).unwrap();
    for held in [&open, &first_message, &second_message] {
        let operation_id = held.unsigned.operation_id;
        assert!(!waiting.is_admitted(operation_id));
        assert_eq!(waiting.rejection_reason(operation_id), None);
    }
    assert_eq!(
        waiting.unrecorded_losses(world.channel),
        BTreeSet::from([(narrow.unsigned.operation_id, OWNER)])
    );
    assert!(waiting.is_effective(first_invite.unsigned.operation_id));
}

/// A revoked device forks its chain in a channel's authority scope: a second
/// placement at a sequence the record of its loss there keeps, which the
/// record never saw. Only what the record's causal past holds keeps its
/// effect there, so the fork has none -- as a forged access grant would
/// not -- in whatever order the operations fold.
#[test]
fn a_revoked_devices_fork_in_a_channels_authority_scope_has_no_effect() {
    let world = build_world();
    let revoked = device(9);
    let placement_id = world.placement_op.unsigned.operation_id;
    let kept = placement_operation_by(
        &revoked,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        None,
        vec![placement_id],
        1_090,
    );
    let fork = placement_operation_by(
        &revoked,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        None,
        vec![placement_id],
        1_120,
    );
    let loss = device_loss_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        OWNER,
        &revoked,
        vec![],
        Some(&world.category_op),
        vec![],
        1_100,
    );
    let record = revocation_record_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        loss.unsigned.operation_id,
        OWNER,
        vec![chain_cutoff(None, &revoked, 1)],
        6,
        Some(placement_id),
        vec![kept.unsigned.operation_id],
        1_105,
    );

    let unaware = reduce_scoped_space(world.room, &world.with(&[&kept, &fork])).unwrap();
    assert_eq!(unaware.ineffective_reason(fork.unsigned.operation_id), None);

    let ops = world.with(&[&kept, &fork, &loss, &record]);
    let state = reduce_scoped_space(world.room, &ops).unwrap();
    assert!(state.is_effective(record.unsigned.operation_id));
    assert_eq!(state.ineffective_reason(kept.unsigned.operation_id), None);
    assert!(state.is_admitted(fork.unsigned.operation_id));
    assert_eq!(
        state.ineffective_reason(fork.unsigned.operation_id),
        Some(&ScopedRejectReason::DeviceRevoked)
    );
    let mut reversed = ops.clone();
    reversed.reverse();
    assert_eq!(reduce_scoped_space(world.room, &reversed).unwrap(), state);
}

/// A device loss names a device of its own author's account, never the
/// author's own device, and keeps what of that device its causal past holds;
/// it needs no bit, only an account that ever joined the Space, and has no
/// effect after an effective loss of the same device. A channel's record of
/// it lists the revoked device's chains alone, is never the revoked device's
/// own, and needs `manage_channels` from another account -- which records it
/// only where the device's account no longer reads.
#[test]
fn device_losses_and_their_records_bind_their_account_device_and_causal_past() {
    let world = build_world();
    let revoked = device(9);
    let state = reduce_scoped_space(world.room, &world.operations()).unwrap();
    let judge = |state: &ScopedSpaceState, operation: &SignedRoomScopedOperation| {
        authorize_scoped_operation(state, operation)
    };
    let loss_of = |subject: AccountId, lost: &DeviceKeyBundle| {
        device_loss_operation(
            &world.owner_key,
            OWNER,
            OWNER_MANIFEST,
            world.room,
            subject,
            lost,
            vec![],
            Some(&world.category_op),
            vec![],
            1_100,
        )
    };
    for invalid in [
        loss_of(MEMBER, &world.member_key),
        loss_of(OWNER, &world.owner_key),
    ] {
        assert_eq!(
            judge(&state, &invalid),
            ScopedAuthorization::Reject(ScopedRejectReason::InvalidDeviceLossContext)
        );
    }

    // The loss follows an invite of the device it cuts at 0.
    let invite = invite_operation_by(
        &revoked,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        THIRD,
        1,
        None,
        vec![world.category_op.unsigned.operation_id],
        [73; 32],
        1_090,
    );
    let with_invite = reduce_scoped_space(world.room, &world.with(&[&invite])).unwrap();
    let below = device_loss_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        OWNER,
        &revoked,
        vec![],
        Some(&world.category_op),
        vec![invite.unsigned.operation_id],
        1_100,
    );
    assert_eq!(
        judge(&with_invite, &below),
        ScopedAuthorization::Reject(ScopedRejectReason::DenialCutoffBelowCausalPast)
    );

    // An account that never joined, and a member that holds no bit beyond
    // the default mask.
    let outsider = device(3);
    let stranger = device_loss_operation(
        &outsider,
        OUTSIDER,
        OUTSIDER_MANIFEST,
        world.room,
        OUTSIDER,
        &device(13),
        vec![],
        None,
        vec![world.category_op.unsigned.operation_id],
        1_100,
    );
    assert_eq!(
        judge(&state, &stranger),
        ScopedAuthorization::Reject(ScopedRejectReason::DeviceLossNotMember)
    );
    let member_loss = device_loss_operation(
        &world.member_key,
        MEMBER,
        MEMBER_MANIFEST,
        world.room,
        MEMBER,
        &device(12),
        vec![],
        Some(&world.accept_op),
        vec![],
        1_100,
    );
    assert_eq!(judge(&state, &member_loss), ScopedAuthorization::Admit);

    let loss = loss_of(OWNER, &revoked);
    let loss_id = loss.unsigned.operation_id;
    let with_loss = reduce_scoped_space(world.room, &world.with(&[&loss])).unwrap();
    assert!(with_loss.is_effective(loss_id));
    let again = device_loss_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        OWNER,
        &revoked,
        vec![],
        Some(&loss),
        vec![],
        1_101,
    );
    assert_eq!(
        judge(&with_loss, &again),
        ScopedAuthorization::NoEffect(ScopedRejectReason::DeviceAlreadyLost)
    );
    let placement_id = world.placement_op.unsigned.operation_id;
    let record_by = |key: &DeviceKeyBundle,
                     account: AccountId,
                     manifest: ManifestId,
                     cutoffs: Vec<RoomScopedChainCutoff>| {
        revocation_record_operation(
            key,
            account,
            manifest,
            world.room,
            world.channel,
            loss_id,
            OWNER,
            cutoffs,
            1,
            None,
            vec![placement_id],
            1_105,
        )
    };
    let incarnation = world.owner_incarnation();
    let own_record = record_by(
        &device(10),
        OWNER,
        OWNER_MANIFEST,
        vec![chain_cutoff(Some(incarnation), &revoked, 1)],
    );
    assert_eq!(judge(&with_loss, &own_record), ScopedAuthorization::Admit);
    for invalid in [
        record_by(&revoked, OWNER, OWNER_MANIFEST, vec![]),
        record_by(
            &device(10),
            OWNER,
            OWNER_MANIFEST,
            vec![chain_cutoff(Some(incarnation), &world.owner_key, 2)],
        ),
    ] {
        assert_eq!(
            judge(&with_loss, &invalid),
            ScopedAuthorization::Reject(ScopedRejectReason::InvalidRevocationCutoffContext)
        );
    }
    assert_eq!(
        judge(
            &with_loss,
            &record_by(&world.member_key, MEMBER, MEMBER_MANIFEST, vec![])
        ),
        ScopedAuthorization::Reject(ScopedRejectReason::RevocationCutoffPermissionDenied)
    );

    // OWNER holds `manage_channels`, but records MEMBER's loss of a device
    // only once MEMBER no longer reads the channel.
    let member_loss_id = member_loss.unsigned.operation_id;
    let moderator_record = revocation_record_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        world.channel,
        member_loss_id,
        MEMBER,
        vec![],
        6,
        Some(placement_id),
        vec![],
        1_110,
    );
    let reading = reduce_scoped_space(world.room, &world.with(&[&member_loss])).unwrap();
    assert!(reading.is_effective(member_loss_id));
    assert_eq!(
        judge(&reading, &moderator_record),
        ScopedAuthorization::Reject(ScopedRejectReason::DeviceLossRecordNotOwed)
    );
    let accept_id = world.accept_op.unsigned.operation_id;
    let kick = denial_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(accept_id),
        vec![chain_cutoff(None, &world.member_key, 2)],
        world.category_op.unsigned.id_body.author_seq + 1,
        Some(world.category_op.unsigned.operation_id),
        vec![member_loss_id],
        1_105,
    );
    let gone = reduce_scoped_space(world.room, &world.with(&[&member_loss, &kick])).unwrap();
    assert!(gone.is_effective(kick.unsigned.operation_id));
    assert!(gone.is_effective(member_loss_id));
    assert_eq!(gone.channel_access(MEMBER, world.channel), None);
    assert_eq!(judge(&gone, &moderator_record), ScopedAuthorization::Admit);
}

/// A revoked device forks its Space-scope chain: a second operation at a
/// sequence its loss's cutoff keeps, which the loss never saw. Only what the
/// loss's causal past holds keeps its effect, so the fork has none, in
/// whatever order the operations fold.
#[test]
fn a_revoked_devices_fork_below_its_cutoff_has_no_effect_in_the_space_scope() {
    let world = build_world();
    let revoked = device(9);
    let category_id = world.category_op.unsigned.operation_id;
    let invite = invite_operation_by(
        &revoked,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        THIRD,
        1,
        None,
        vec![category_id],
        [73; 32],
        1_090,
    );
    let fork = invite_operation_by(
        &revoked,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        THIRD,
        1,
        None,
        vec![category_id],
        [74; 32],
        1_120,
    );
    let loss = device_loss_operation(
        &world.owner_key,
        OWNER,
        OWNER_MANIFEST,
        world.room,
        OWNER,
        &revoked,
        vec![chain_cutoff(None, &revoked, 1)],
        Some(&world.category_op),
        vec![invite.unsigned.operation_id],
        1_100,
    );

    let unaware = reduce_scoped_space(world.room, &world.with(&[&invite, &fork])).unwrap();
    assert!(unaware.is_effective(fork.unsigned.operation_id));

    let ops = world.with(&[&invite, &fork, &loss]);
    let state = reduce_scoped_space(world.room, &ops).unwrap();
    assert!(state.is_effective(loss.unsigned.operation_id));
    assert!(state.is_effective(invite.unsigned.operation_id));
    assert!(state.is_admitted(fork.unsigned.operation_id));
    assert_eq!(
        state.ineffective_reason(fork.unsigned.operation_id),
        Some(&ScopedRejectReason::DeviceRevoked)
    );
    let mut reversed = ops.clone();
    reversed.reverse();
    assert_eq!(reduce_scoped_space(world.room, &reversed).unwrap(), state);
}
