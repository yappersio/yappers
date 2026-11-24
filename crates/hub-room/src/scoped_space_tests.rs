//! Unit tests for the two-phase fold (ADR 0055 plan slice S30). The
//! integration tests in `tests/scoped_space.rs` cover what the public API
//! reaches; this module holds what needs the reducer's private state:
//! [`single_phase_reduction`], a copy of the single fixed point the two
//! phases replaced, and a property test proving both reach the same result
//! over random histories that mix governance and content -- and, for kicks,
//! bans, unbans, leaves and their channel records (plan slice S31a), a
//! property test over random histories that mix those in too, and one more
//! that also mixes in roles, Admins, their losses and those losses' channel
//! records (plan slices S33a and S34a). Every history grants channel access
//! to members and to everyone, read-write or read-only, and one with
//! revocations also revokes access grants and records those losses, while one
//! with roles also grants roles access (plan slice S34c). One more property
//! test also mixes in device losses and their records (plan slice S37g),
//! after which the revoked devices go on authoring, and one more ownership
//! transfers (plan slice S38), after which the new owner governs. The
//! histories build on
//! what the reducer admits of them so far, never on a guess. Fixtures follow
//! the integration tests' own. Last come the content judge's tests (plan
//! slice S46b): statement tips, lane forks, lane profiles against judging
//! each position alone, and content fingerprints.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_epoch_key_grant::{CompactKeyGrantDevice, CompactKeyGrantGroup},
    channel_key_epoch::{ChannelKeyEpochIdBody, derive_channel_key_epoch_id},
    channel_object::{
        ChannelObjectCommitment, ChannelObjectIdentity, ChannelObjectKind, RoomScopedMessageIdBody,
        derive_channel_object_id,
    },
    channel_publication::{
        ChannelObjectPublication, ChannelPublicationKind, decode_scoped_channel_publication,
    },
    channel_tombstone::ChannelMessageTombstone,
    codec::{decode_canonical_body, encode_canonical_body},
    content::{
        CONTENT_AEAD_TAG_BYTES, CONTENT_CIPHER_SUITE, CONTENT_CONTAINER_PREFIX_BYTES,
        CONTENT_CONTAINER_VERSION, ContentDescriptorBinding, ContentKind, content_chunk_count,
    },
    fractional_index::OrderKey,
    ids::{
        AccountId, ChannelKeyEpochId, CiphertextBlobHash, DeviceId, ManifestId, RoomCategoryId,
        RoomChannelId, RoomId, RoomOperationId, RoomScopeId,
    },
    room::RoomName,
    room_category::RoomCategoryIdBody,
    room_channel::RoomChannelName,
    room_document::{RoomChannelIdBody, derive_room_channel_id},
    room_metadata::{
        RoomAvatarContentRef, RoomAvatarMediaType, derive_room_branding_blob_hash,
        derive_room_branding_id,
    },
    room_operation::RoomOperationKind,
    room_permissions::{RoomHistoryEntitlement, RoomPermissions},
    room_scope::{
        RoomScopeIdBody, RoomScopeKind, RoomScopedWriterLaneIdBody, derive_room_scope_id,
    },
    room_scoped_control::{
        ChannelKeyEpochAnnouncementAction, ChannelKeyEpochReasonKind,
        DecodedRoomScopedControlAction, RoomAdminAppointedAction, RoomAdminRemovedAction,
        RoomCategoryArchivedAction, RoomCategoryCreatedAction, RoomCategoryCreatedKind,
        RoomCategoryUpdatedAction, RoomChannelAccessGrantedAction, RoomChannelAccessGrantee,
        RoomChannelAccessMode, RoomChannelAccessRevokedAction, RoomChannelAppLedgerFlags,
        RoomChannelAppSetAction, RoomChannelCreatedAction, RoomChannelCreatedKind,
        RoomChannelPlacementSetAction, RoomChannelType, RoomObservedUnbanAction,
        RoomOwnershipAcceptedAction, RoomOwnershipOfferClosedAction, RoomOwnershipOfferedAction,
        RoomRevocationCutoffAction, RoomRoleAssignedAction, RoomRoleDefinedAction,
        RoomRoleDeletedAction, RoomRoleUnassignedAction, RoomRoleUpdatedAction,
        RoomScopedChainCutoff, RoomScopedControlAction, RoomScopedDenialAction,
        RoomScopedDenialKind, RoomScopedGenesisIdBody, RoomScopedJoinPolicy, RoomScopedSpaceAvatar,
        RoomScopedSpaceAvatarKey, RoomSpaceAvatarSetAction, RoomSpaceCreatedAction,
        RoomSpaceCreatedKind, RoomSpaceJoinPolicySetAction, RoomTargetInviteAcceptanceAction,
        RoomTargetInviteAction, RoomTargetInviteCancellationAction,
        decode_room_scoped_control_action, default_room_target_invite_expiry,
        derive_room_scoped_room_id,
    },
    room_scoped_governance::{GovernanceHeader, GovernanceRecord},
    room_scoped_operation::{
        RoomScopedAnchor, RoomScopedGrantKind, RoomScopedGrantReference,
        RoomScopedOperationAuthority, RoomScopedOperationIdBody, RoomScopedOperationUnsigned,
        SignedRoomScopedOperation, derive_room_scoped_operation_id,
    },
    room_scoped_writer::{
        RoomScopedSegmentIdBody, RoomScopedWriterActionKind, RoomScopedWriterKeysSealedV2Action,
        RoomScopedWriterOpenedAction, RoomScopedWriterOpenedExtensions,
    },
    room_target_join::RoomTargetJoinRequestUnsigned,
    wire::{ContentKeyCiphertext, HpkeEncapsulation, KeyWrapSuite, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};

use super::{
    ContentNeed, GovernanceView, LaneChainId, LaneChainOperations, LanePosition, LaneVerdict,
    ScopedAuthorization, ScopedChainCutoffs, ScopedChannelHistory, ScopedHistoryAnchor,
    ScopedRejectReason, ScopedSpaceReduction, ScopedSpaceState, StatementReading, StatementTip,
    apply_admitted_operation, apply_ineffective_operation, authorize_scoped_operation,
    canonical_operation_order, content_fingerprint, extend_scoped_space, is_message_kind,
    lane_profile, lane_standing_at, reduce_scoped_space, reduce_scoped_space_extensible,
    settle_unadmitted,
};

const OWNER: AccountId = AccountId::from_bytes([1; 32]);
const MEMBER: AccountId = AccountId::from_bytes([2; 32]);
const THIRD: AccountId = AccountId::from_bytes([4; 32]);
const OWNER_MANIFEST: ManifestId = ManifestId::from_bytes([11; 32]);
const MEMBER_MANIFEST: ManifestId = ManifestId::from_bytes([21; 32]);
const THIRD_MANIFEST: ManifestId = ManifestId::from_bytes([41; 32]);

/// Plan slice S1's authority: `install_app` grants an app pin, and
/// `manage_space` implies it, in the fold's own standing.
#[test]
fn manage_space_implies_install_app_in_the_fold() {
    use crate::scoped_space::judge::{ChannelAccess, Standing};
    let denied = ScopedRejectReason::InstallAppPermissionDenied;
    let standing = |mask| Standing {
        kept: Some(mask),
        reach: Some(mask),
        had: Some(mask),
        lost: ScopedRejectReason::AfterDenialCutoff,
        access: ChannelAccess::NONE,
    };
    for mask in [RoomPermissions::INSTALL_APP, RoomPermissions::MANAGE_SPACE] {
        assert_eq!(
            standing(mask).verdict_install_app(denied),
            ScopedAuthorization::Admit
        );
    }
    assert_eq!(
        standing(RoomPermissions::MANAGE_CHANNELS).verdict_install_app(denied),
        ScopedAuthorization::Reject(denied)
    );
}

/// Seeds the property test below runs, and the random steps each of its
/// histories takes after the Space's genesis.
const MIXED_SEEDS: u64 = 40;
const MIXED_STEPS: usize = 60;
/// Seeds the denial property test below runs, over histories of
/// [`MIXED_STEPS`] steps too.
const DENIAL_SEEDS: u64 = 40;
/// Seeds the role property test below runs, over histories of
/// [`MIXED_STEPS`] steps too.
const ROLE_SEEDS: u64 = 40;
/// Seeds the device loss property test below runs, over histories of
/// [`MIXED_STEPS`] steps too.
const DEVICE_SEEDS: u64 = 40;
/// Seeds the ownership transfer property test below runs, over histories of
/// [`MIXED_STEPS`] steps too.
const OWNERSHIP_SEEDS: u64 = 40;

/// The single fixed point [`super::fold_to_fixed_point`] ran before ADR 0055
/// plan slice S30 split it into two phases, kept only as the reference the
/// two phases must match while permissions only grow: every operation,
/// governance and content alike, evaluated in one canonical order, round
/// after round, admitted with effect or without as each phase admits it,
/// then the same final pass over what is left ([`settle_unadmitted`]).
fn single_phase_reduction(
    room_id: RoomId,
    operations: &[SignedRoomScopedOperation],
) -> ScopedSpaceReduction {
    let mut unadmitted = BTreeMap::new();
    for operation in operations {
        unadmitted
            .entry(operation.unsigned.operation_id)
            .or_insert_with(|| Arc::new(operation.clone()));
    }
    let mut state = ScopedSpaceState::empty(room_id);
    let order = canonical_operation_order(&unadmitted);
    loop {
        let mut progressed = false;
        for operation_id in &order {
            let Some(operation) = unadmitted.get(operation_id) else {
                continue;
            };
            let ineffective = match authorize_scoped_operation(&state, operation) {
                ScopedAuthorization::Admit => None,
                ScopedAuthorization::NoEffect(reason) => Some(reason),
                ScopedAuthorization::Pending { .. } | ScopedAuthorization::Reject(_) => continue,
            };
            if let Some(operation) = unadmitted.remove(operation_id) {
                match ineffective {
                    None => apply_admitted_operation(&mut state, operation),
                    Some(reason) => apply_ineffective_operation(&mut state, operation, reason),
                }
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }
    settle_unadmitted(&mut state, &unadmitted);

    ScopedSpaceReduction {
        state: Arc::new(state),
        unadmitted,
    }
}

struct Entropy(u8);

impl EntropySource for Entropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        bytes.fill(self.0);
        Ok(())
    }
}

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

/// A 32-byte nonce unique to one (seed, step) pair and never all-zero, as
/// every nonce these fixtures carry must be.
fn property_nonce(seed: u64, step: usize) -> [u8; 32] {
    let mut nonce = [0xA5; 32];
    nonce[..8].copy_from_slice(&seed.to_le_bytes());
    nonce[8..16].copy_from_slice(&(step as u64).to_le_bytes());
    nonce
}

/// One device authoring in the random histories: the key that signs its
/// operations and the account and manifest it authors under.
struct Author {
    key: DeviceKeyBundle,
    account: AccountId,
    manifest: ManifestId,
}

/// The random histories' devices, in this order: OWNER's two, MEMBER's two
/// and THIRD's one. Only OWNER holds more than the default view and send
/// permissions, so every governance operation the other three author is
/// refused -- except, in histories with denials, the invites and kicks
/// members may also issue, and in histories with roles, whatever their roles
/// give them (see [`random_mixed_history`]).
fn cast() -> Vec<Author> {
    [
        (1, OWNER, OWNER_MANIFEST),
        (11, OWNER, OWNER_MANIFEST),
        (2, MEMBER, MEMBER_MANIFEST),
        (12, MEMBER, MEMBER_MANIFEST),
        (4, THIRD, THIRD_MANIFEST),
    ]
    .into_iter()
    .map(|(seed, account, manifest)| Author {
        key: DeviceKeyBundle::generate(1, &mut Entropy(seed)).unwrap(),
        account,
        manifest,
    })
    .collect()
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

fn space_authority(room: RoomId) -> RoomScopedOperationAuthority {
    RoomScopedOperationAuthority {
        space_scope: space_scope(room),
        channel_scope: None,
        authorizing_grant: RoomScopedGrantReference {
            kind: RoomScopedGrantKind::PUBLIC_GENESIS,
            operation_id: None,
        },
    }
}

fn channel_grant_authority(room: RoomId, channel: RoomChannelId) -> RoomScopedOperationAuthority {
    RoomScopedOperationAuthority {
        space_scope: space_scope(room),
        channel_scope: Some(channel_scope(room, channel)),
        authorizing_grant: RoomScopedGrantReference {
            kind: RoomScopedGrantKind::PUBLIC_GENESIS,
            operation_id: None,
        },
    }
}

fn writer_authority(
    room: RoomId,
    channel: RoomChannelId,
    membership: RoomOperationId,
) -> RoomScopedOperationAuthority {
    RoomScopedOperationAuthority {
        space_scope: space_scope(room),
        channel_scope: Some(channel_scope(room, channel)),
        authorizing_grant: RoomScopedGrantReference {
            kind: RoomScopedGrantKind::PUBLIC_OPERATION,
            operation_id: Some(membership),
        },
    }
}

/// A channel object publication in `writer`'s lane, bound to `epoch_id`: a
/// message create or revision when `message` names its identity, else an
/// attachment.
fn publication_payload(
    writer: RoomScopeIdBody,
    author: &Author,
    kind: ChannelPublicationKind,
    object_nonce: [u8; 32],
    message: Option<RoomScopedMessageIdBody>,
    original_create_operation_id: Option<RoomOperationId>,
    epoch_id: ChannelKeyEpochId,
) -> Vec<u8> {
    let identity = ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: writer,
        kind: if message.is_some() {
            ChannelObjectKind::MESSAGE_REVISION
        } else {
            ChannelObjectKind::ATTACHMENT
        },
        author_account_id: author.account,
        author_device_id: author.key.device_id(),
        author_device_generation: author.key.generation(),
        object_nonce,
        message,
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
    encode_canonical_body(&ChannelObjectPublication {
        ext: Default::default(),
        version: WireVersion::new(),
        kind,
        commitment,
        original_create_operation_id,
        epoch_id,
    })
    .unwrap()
}

/// An anchor naming the Space head `head` alone (P-SPACE-AUTHZ section 1).
fn head_anchor(head: RoomOperationId) -> RoomScopedAnchor {
    RoomScopedAnchor {
        space: BoundedVec::new(vec![head]).unwrap(),
        channel: BoundedVec::new(vec![]).unwrap(),
    }
}

/// An `OPENED` of `author`'s own device lane in `writer`, written under
/// `anchor`.
fn opened_payload(
    writer: RoomScopeIdBody,
    author: &Author,
    branch_nonce: [u8; 32],
    anchor: RoomScopedAnchor,
) -> Vec<u8> {
    encode_canonical_body(&RoomScopedWriterOpenedAction {
        version: WireVersion::new(),
        kind: RoomScopedWriterActionKind::OPENED,
        next_segment: RoomScopedSegmentIdBody {
            version: WireVersion::new(),
            writer_lane: RoomScopedWriterLaneIdBody {
                version: WireVersion::new(),
                scope: writer,
                device_id: author.key.device_id(),
                device_generation: author.key.generation(),
            },
            segment_sequence: 1,
            predecessor_segment_ids: BoundedVec::new(vec![]).unwrap(),
            branch_nonce,
        },
        ext: RoomScopedWriterOpenedExtensions {
            anchor: Some(anchor),
            ..Default::default()
        },
    })
    .unwrap()
}

/// `control` as a GOVERNANCE operation's body (ADR 0055 plan slice S46m): a
/// governance record with the empty header, which the fold never reads.
fn governance_payload(control: &RoomScopedControlAction) -> Vec<u8> {
    encode_canonical_body(&GovernanceRecord {
        header: GovernanceHeader {
            writes: BoundedVec::new(vec![]).unwrap(),
            reads: BoundedVec::new(vec![]).unwrap(),
            authority: BoundedVec::new(vec![]).unwrap(),
            ext: Default::default(),
        },
        action: control.clone(),
    })
    .unwrap()
}

fn tombstone_payload(message: ModelMessage) -> Vec<u8> {
    encode_canonical_body(&ChannelMessageTombstone {
        ext: Default::default(),
        version: WireVersion::new(),
        message: message.identity,
        original_create_operation_id: message.create_operation_id,
    })
    .unwrap()
}

/// `target`'s device's compact sealed key. Ciphertext bytes are fixed dummy
/// values: the reducer judges a seal as content and never opens it.
fn sealed_device(target: &Author) -> CompactKeyGrantDevice {
    CompactKeyGrantDevice {
        device_id: target.key.device_id(),
        device_generation: target.key.generation(),
        hpke_enc: HpkeEncapsulation::from_bytes([201; 32]),
        wrapped_key: ContentKeyCiphertext::from_bytes([202; 48]),
        wrapped_history_key: None,
    }
}

/// A structurally valid Space avatar whose ciphertext size follows the
/// content container formula for `encoded_bytes`.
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

/// One operation a step is about to author, before [`HistoryBuilder::sign`]
/// places it on its author's chain in `scope`: `parents` are causal parents
/// it must name, and `name_heads` lets it also name the scope's current
/// heads half the time, as authoring always does.
struct Draft {
    scope: RoomScopeIdBody,
    authority: RoomScopedOperationAuthority,
    kind: RoomOperationKind,
    payload: Vec<u8>,
    parents: Vec<RoomOperationId>,
    name_heads: bool,
}

/// One message create a later step can edit or delete once the fold admits
/// it.
#[derive(Clone, Copy)]
struct ModelMessage {
    create_operation_id: RoomOperationId,
    identity: RoomScopedMessageIdBody,
}

/// Authors one random history on what the reducer admits of it (ADR 0055
/// plan slice S34a): every step starts from a fold of the history built so
/// far ([`HistoryBuilder::settle`]), and every operation it signs is applied
/// to that fold as the fold takes it there, so the heads a step names and
/// the invites, memberships, channels, epochs, access grants, categories,
/// denials, roles and losses it builds on are the fold's own, never a guess.
/// A race canonical order settles otherwise in the full history merely
/// leaves more operations pending or refused, and the property holds for
/// those just the same.
struct HistoryBuilder<'a> {
    cast: &'a [Author],
    rng: SplitMix64,
    seed: u64,
    step: usize,
    room: RoomId,
    /// Whether steps also kick, ban, unban, leave and record losses in
    /// channels (ADR 0055 plan slice S31a).
    denials: bool,
    /// Whether steps also define, update, delete, assign and unassign roles
    /// and appoint and remove Admins (ADR 0055 plan slice S33a); a history
    /// with roles has denials too.
    roles: bool,
    /// Whether steps also state device losses and record them in channels
    /// (ADR 0055 plan slice S37g); a history with device losses has roles and
    /// denials too.
    devices: bool,
    /// Whether steps also transfer the Space's ownership and record the
    /// transfers in channels (ADR 0055 plan slice S38); a history with
    /// transfers has device losses too.
    transfers: bool,
    /// Whether steps also create app rooms and pin their mini apps (plan
    /// slice S1). Off by default: the app steps take the draws of two
    /// content steps, so only a test that wants pins in its history pays for
    /// them and every other seed keeps the history it drew before.
    apps: bool,
    /// Each device's last operation in each scope: its `author_seq` and id.
    chains: BTreeMap<(RoomScopeId, usize), (u64, RoomOperationId)>,
    operations: Vec<SignedRoomScopedOperation>,
    /// The fold of `operations` as of this step's start, with every operation
    /// the step signed since applied as that fold takes it.
    state: ScopedSpaceState,
    /// Whether `state` is the fold of `operations`, but for content signed
    /// since: content never changes governance, and what a later step
    /// builds on it is applied as it is signed.
    settled: bool,
    /// Every target invite signed, with its target.
    invites: Vec<(RoomOperationId, AccountId)>,
    /// Every message create signed.
    messages: Vec<ModelMessage>,
}

impl HistoryBuilder<'_> {
    fn nonce(&self) -> [u8; 32] {
        property_nonce(self.seed, self.step)
    }

    /// Never earlier than anything a step can depend on, and shared by two
    /// consecutive steps, so equal `created_at_ms` ties occur.
    fn clock(&self) -> u64 {
        1_000 + self.step as u64 / 2
    }

    fn devices_of(&self, account: AccountId) -> Vec<usize> {
        self.cast
            .iter()
            .enumerate()
            .filter(|(_, author)| author.account == account)
            .map(|(index, _)| index)
            .collect()
    }

    /// Folds the history built so far, unless only content was signed since
    /// the last fold: what the next operations build on.
    fn settle(&mut self) {
        if !self.settled {
            self.state = reduce_scoped_space(self.room, &self.operations).unwrap();
            self.settled = true;
        }
    }

    /// The device authoring a governance step: one of the current owner's
    /// four times in five -- OWNER's two until a transfer (ADR 0055 plan
    /// slice S38) -- else one of MEMBER's or THIRD's, which hold only what
    /// the Space's default mask and their roles give them (see [`cast`]).
    fn governor(&mut self) -> usize {
        if self.rng.below(5) == 0 {
            2 + self.rng.below(3)
        } else {
            let owner = self.state.owner_account_id().unwrap_or(OWNER);
            let devices = self.devices_of(owner);
            devices[self.rng.below(devices.len())]
        }
    }

    fn space_draft(&self, control: &RoomScopedControlAction) -> Draft {
        Draft {
            scope: space_scope(self.room),
            authority: space_authority(self.room),
            kind: RoomOperationKind::GOVERNANCE,
            payload: governance_payload(control),
            parents: Vec::new(),
            name_heads: true,
        }
    }

    fn channel_draft(&self, channel: RoomChannelId, control: &RoomScopedControlAction) -> Draft {
        Draft {
            scope: channel_scope(self.room, channel),
            authority: channel_grant_authority(self.room, channel),
            kind: RoomOperationKind::GOVERNANCE,
            payload: governance_payload(control),
            parents: Vec::new(),
            name_heads: true,
        }
    }

    /// Where `author`'s next operation in `scope` goes, as its `author_seq`
    /// and previous operation: after its last one there when the fold
    /// admitted that -- or, one time in four, even when not, leaving what
    /// follows waiting on it -- else after its last one there the fold
    /// admitted, forking its chain, and first in a chain with none.
    fn place(&mut self, author: usize, scope: &RoomScopeIdBody) -> (u64, Option<RoomOperationId>) {
        let scope_id = derive_room_scope_id(scope).unwrap();
        let Some((author_seq, last)) = self.chains.get(&(scope_id, author)).copied() else {
            return (1, None);
        };
        if self.state.is_admitted(last) || self.rng.below(4) == 0 {
            return (author_seq + 1, Some(last));
        }
        let device = self.cast[author].key.device_id();
        let head = self
            .operations
            .iter()
            .map(|operation| &operation.unsigned)
            .filter(|unsigned| {
                unsigned.id_body.scope == *scope
                    && unsigned.id_body.author_device_id == device
                    && self.state.is_admitted(unsigned.operation_id)
            })
            .max_by_key(|unsigned| unsigned.id_body.author_seq);
        match head {
            Some(unsigned) => (unsigned.id_body.author_seq + 1, Some(unsigned.operation_id)),
            None => (1, None),
        }
    }

    /// Signs `draft` as `author`'s next operation in its scope (see
    /// [`HistoryBuilder::place`]), adds it to the history and applies it to
    /// the fold as the fold takes it there. Returns its id and whether the
    /// fold admitted it, with effect or without.
    fn sign(&mut self, author: usize, draft: Draft) -> (RoomOperationId, bool) {
        let place = self.place(author, &draft.scope);
        self.sign_at(author, draft, place)
    }

    /// [`HistoryBuilder::sign`] at a place [`HistoryBuilder::place`] chose.
    /// A channel-scope governance record naming no anchor is written under
    /// one naming the Space's genesis, as every honest author anchors one
    /// (P-SPACE-AUTHZ section 1); it holds no loss.
    fn sign_at(
        &mut self,
        author: usize,
        mut draft: Draft,
        place: (u64, Option<RoomOperationId>),
    ) -> (RoomOperationId, bool) {
        let channel_record = draft.kind == RoomOperationKind::GOVERNANCE
            && draft.scope.kind == RoomScopeKind::CHANNEL_AUTHORITY;
        if channel_record && let Some(genesis) = self.operations.first() {
            let mut record: GovernanceRecord = decode_canonical_body(&draft.payload).unwrap();
            if record.action.anchor().is_none() {
                record.action = record
                    .action
                    .anchored(head_anchor(genesis.unsigned.operation_id));
                draft.payload = encode_canonical_body(&record).unwrap();
            }
        }
        self.sign_exactly_at(author, draft, place)
    }

    /// [`HistoryBuilder::sign_at`], signing `draft` exactly as it is.
    fn sign_exactly_at(
        &mut self,
        author: usize,
        draft: Draft,
        (author_seq, previous): (u64, Option<RoomOperationId>),
    ) -> (RoomOperationId, bool) {
        let scope_id = derive_room_scope_id(&draft.scope).unwrap();
        if draft.kind == RoomOperationKind::GOVERNANCE {
            self.settled = false;
        }
        let mut parents = draft.parents;
        if draft.name_heads && self.rng.below(2) == 0 {
            parents.extend(self.heads_in(&draft.scope));
        }
        parents.retain(|parent| Some(*parent) != previous);
        parents.sort_unstable();
        parents.dedup();
        let cast = self.cast;
        let signer = &cast[author];
        let body = RoomScopedOperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            scope: draft.scope,
            author_account_id: signer.account,
            author_device_id: signer.key.device_id(),
            author_device_generation: signer.key.generation(),
            author_manifest_id: signer.manifest,
            author_seq,
            previous_operation_id: previous,
            causal_parents: BoundedVec::new(parents).unwrap(),
            authority: draft.authority,
            created_at_ms: self.clock(),
            operation_kind: draft.kind,
            operation_body: BoundedBytes::new(draft.payload).unwrap(),
        };
        let operation = signer
            .key
            .sign_room_scoped_operation(RoomScopedOperationUnsigned {
                version: WireVersion::new(),
                operation_id: derive_room_scoped_operation_id(&body).unwrap(),
                id_body: body,
            })
            .unwrap();
        let operation_id = operation.unsigned.operation_id;
        self.chains
            .insert((scope_id, author), (author_seq, operation_id));
        // A refused operation repeated from the same fork point on the same
        // clock tick is byte-identical to the first; keep one copy.
        if self
            .operations
            .iter()
            .any(|earlier| earlier.unsigned.operation_id == operation_id)
        {
            return (operation_id, self.state.is_admitted(operation_id));
        }
        let admitted = match authorize_scoped_operation(&self.state, &operation) {
            ScopedAuthorization::Admit => {
                apply_admitted_operation(&mut self.state, Arc::new(operation.clone()));
                true
            }
            ScopedAuthorization::NoEffect(reason) => {
                apply_ineffective_operation(&mut self.state, Arc::new(operation.clone()), reason);
                true
            }
            ScopedAuthorization::Pending { .. } | ScopedAuthorization::Reject(_) => false,
        };
        self.operations.push(operation);
        (operation_id, admitted)
    }

    /// One random step on the history folded so far. A history with denials
    /// also kicks, bans, unbans and leaves, records losses in channels twice
    /// as often as each, grants channel access once more and revokes a grant
    /// as often as it kicks; one with roles also defines, updates and
    /// deletes roles, assigns them twice as often, unassigns them, and
    /// appoints and removes Admins; one with device losses also states them
    /// twice as often as it kicks, and records losses twice as often again;
    /// one with transfers also transfers the Space twice as often as it
    /// kicks; one with apps also creates app rooms and pins their mini apps.
    fn random_step(&mut self) {
        self.settle();
        let kinds = if self.transfers {
            46
        } else if self.devices {
            44
        } else if self.roles {
            40
        } else if self.denials {
            32
        } else {
            24
        };
        match self.rng.below(kinds) {
            0 => self.invite(),
            1 | 2 => self.accept(),
            3 => self.cancel_invite(),
            4 => self.create_channel(),
            5 | 6 => self.grant_access(),
            7 => self.announce_epoch(),
            8 => self.seal_epoch_keys(),
            9 => self.create_category(),
            10 => self.update_category(),
            11 => self.archive_category(),
            12 => self.place_channel(),
            13 => self.set_avatar(),
            14 => self.set_join_policy(),
            15 if self.apps => self.create_app_channel(),
            16 if self.apps => self.set_channel_app(),
            24 => self.kick(),
            25 => self.ban(),
            26 => self.unban(),
            27 => self.leave(),
            28 | 29 => self.record_cutoffs(),
            30 => self.grant_access(),
            31 => self.revoke_access(),
            32 => self.define_role(),
            33 => self.update_role(),
            34 => self.delete_role(),
            35 | 36 => self.assign_role(),
            37 => self.unassign_role(),
            38 => self.appoint_admin(),
            39 => self.remove_admin(),
            42 | 43 => self.record_cutoffs(),
            44 | 45 => self.transfer_ownership(),
            _ => self.write_content(),
        }
    }

    /// ADR 0063: offers the Space to one of the other accounts under its
    /// current membership, naming the membership -- three times in four from
    /// one of the current owner's devices, else from a governing one, whose
    /// offer only the owner's admits. Three times in four one of the heir's
    /// devices then accepts, and the old owner records the acceptance at
    /// once half the time (see [`HistoryBuilder::record_at_once`]); else
    /// the heir declines or the owner withdraws.
    fn transfer_ownership(&mut self) {
        let owner = self.state.owner_account_id().unwrap_or(OWNER);
        let targets: Vec<(AccountId, RoomOperationId)> = [OWNER, MEMBER, THIRD]
            .into_iter()
            .filter(|account| *account != owner)
            .filter_map(|account| Some((account, self.state.membership(account)?)))
            .collect();
        if targets.is_empty() {
            self.accept();
            return;
        }
        let (target, membership) = targets[self.rng.below(targets.len())];
        let owner_devices = self.devices_of(owner);
        let author = if self.rng.below(4) != 0 {
            owner_devices[self.rng.below(owner_devices.len())]
        } else {
            self.governor()
        };
        let action = RoomOwnershipOfferedAction {
            version: WireVersion::new(),
            new_owner_account_id: target,
            new_owner_membership_operation_id: membership,
            account_signature: hub_core::wire::Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::ownership_offered(&action).unwrap();
        let mut draft = self.space_draft(&control);
        draft.parents.push(membership);
        let (offer_id, _) = self.sign(author, draft);
        self.settle();
        let heir_devices = self.devices_of(target);
        let heir = heir_devices[self.rng.below(heir_devices.len())];
        if self.rng.below(4) != 0 {
            let action = RoomOwnershipAcceptedAction {
                version: WireVersion::new(),
                offer_operation_id: offer_id,
                account_signature: hub_core::wire::Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::ownership_accepted(&action).unwrap();
            let mut draft = self.space_draft(&control);
            draft.parents.push(offer_id);
            let (acceptance_id, _) = self.sign(heir, draft);
            self.record_at_once(author, acceptance_id);
        } else {
            let closer = if self.rng.below(2) == 0 { heir } else { author };
            let action = RoomOwnershipOfferClosedAction {
                version: WireVersion::new(),
                offer_operation_id: offer_id,
                account_signature: hub_core::wire::Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::ownership_offer_closed(&action).unwrap();
            let mut draft = self.space_draft(&control);
            draft.parents.push(offer_id);
            self.sign(closer, draft);
        }
    }

    fn invite(&mut self) {
        let author = self.governor();
        let target = [MEMBER, THIRD][self.rng.below(2)];
        let action = RoomTargetInviteAction {
            version: WireVersion::new(),
            target_account_id: target,
            invite_nonce: self.nonce(),
            expires_at_ms: default_room_target_invite_expiry(self.clock()).unwrap(),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
        let draft = self.space_draft(&control);
        let (operation_id, _) = self.sign(author, draft);
        self.invites.push((operation_id, target));
    }

    /// Accepts an invite the fold admitted from one of its target's devices,
    /// naming the invite as a causal parent: three times in four one still
    /// open, if any is. Accepting one accepted or cancelled already is
    /// refused.
    fn accept(&mut self) {
        let admitted: Vec<(RoomOperationId, AccountId)> = self
            .invites
            .iter()
            .copied()
            .filter(|(invite_id, _)| self.state.is_admitted(*invite_id))
            .collect();
        let open: Vec<(RoomOperationId, AccountId)> = admitted
            .iter()
            .copied()
            .filter(|(invite_id, _)| {
                self.state
                    .invite(*invite_id)
                    .is_some_and(|invite| invite.accepted_by.is_none() && !invite.cancelled)
            })
            .collect();
        let candidates = if !open.is_empty() && self.rng.below(4) != 0 {
            open
        } else {
            admitted
        };
        if candidates.is_empty() {
            self.invite();
            return;
        }
        let (invite_id, target) = candidates[self.rng.below(candidates.len())];
        let devices = self.devices_of(target);
        let author = devices[self.rng.below(devices.len())];
        let cast = self.cast;
        let requester = &cast[author];
        let request = requester
            .key
            .sign_room_target_join_request(RoomTargetJoinRequestUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                room_id: self.room,
                invite_operation_id: invite_id,
                requester_account_id: target,
                requester_device_id: requester.key.device_id(),
                requester_device_generation: requester.key.generation(),
                requester_manifest_id: requester.manifest,
                request_nonce: self.nonce(),
                requested_at_ms: self.clock(),
            })
            .unwrap();
        let action = RoomTargetInviteAcceptanceAction {
            version: WireVersion::new(),
            invite_operation_id: invite_id,
            target_account_id: target,
            request,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::target_invite_accepted(&action).unwrap();
        let mut draft = self.space_draft(&control);
        draft.parents.push(invite_id);
        self.sign(author, draft);
    }

    /// Cancels an invite the fold admitted; cancelling one accepted or
    /// cancelled already is refused.
    fn cancel_invite(&mut self) {
        let admitted: Vec<RoomOperationId> = self
            .invites
            .iter()
            .map(|(invite_id, _)| *invite_id)
            .filter(|invite_id| self.state.is_admitted(*invite_id))
            .collect();
        if admitted.is_empty() {
            self.invite();
            return;
        }
        let invite_id = admitted[self.rng.below(admitted.len())];
        let author = self.governor();
        let action = RoomTargetInviteCancellationAction {
            version: WireVersion::new(),
            invite_operation_id: invite_id,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::target_invite_cancelled(&action).unwrap();
        let draft = self.space_draft(&control);
        self.sign(author, draft);
    }

    /// Every channel the fold admitted.
    fn channel_ids(&self) -> Vec<RoomChannelId> {
        self.state.channels.keys().copied().collect()
    }

    /// Creates a text channel and, when the fold admits it, announces its
    /// first epoch right after, as authoring does.
    fn create_channel(&mut self) {
        self.create_channel_of_type(RoomChannelType::TEXT);
    }

    /// Creates an app room (plan slice S1).
    fn create_app_channel(&mut self) {
        self.create_channel_of_type(RoomChannelType::APP);
    }

    /// Creates a channel of `channel_type` and, when the fold admits it,
    /// announces its first epoch right after, as authoring does.
    fn create_channel_of_type(&mut self, channel_type: RoomChannelType) {
        let author = self.governor();
        let channel = RoomChannelIdBody {
            version: WireVersion::new(),
            room_id: self.room,
            nonce: self.nonce(),
        };
        let channel_id = derive_room_channel_id(&channel).unwrap();
        let action = RoomChannelCreatedAction {
            version: WireVersion::new(),
            kind: RoomChannelCreatedKind::GENESIS,
            channel_type,
            channel,
            name: RoomChannelName::new("general".to_string()).unwrap(),
            icon: None,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::channel_created(&action).unwrap();
        // A channel's founding operation names no dependency and carries no
        // channel proof yet.
        let draft = Draft {
            scope: channel_scope(self.room, channel_id),
            authority: space_authority(self.room),
            kind: RoomOperationKind::GOVERNANCE,
            payload: governance_payload(&control),
            parents: Vec::new(),
            name_heads: false,
        };
        let (_, admitted) = self.sign(author, draft);
        if admitted {
            self.sign_epoch(author, channel_id, None);
        }
    }

    /// Pins an app room's mini app (plan slice S1): an app room the fold
    /// admitted, created first when there is none. The author is a governor,
    /// so a member without `install_app` sometimes has its pin refused; three
    /// times in four the pin names the current one, so upgrades follow and
    /// concurrent pins occur too. Of those, half keep the current epoch and
    /// mode (an upgrade), a quarter start the next epoch, and a quarter draw
    /// any epoch and mode, which the fold may refuse (HUNT-apps-7/10/11). The
    /// draws are the ones this step always took, so every history keeps its
    /// shape.
    fn set_channel_app(&mut self) {
        let apps: Vec<RoomChannelId> = self
            .state
            .channels
            .iter()
            .filter(|(_, channel)| {
                channel.channel_type == RoomChannelType::APP && channel.archived.is_none()
            })
            .map(|(channel_id, _)| *channel_id)
            .collect();
        let Some(channel_id) = apps.get(self.rng.below(apps.len().max(1))).copied() else {
            self.create_app_channel();
            return;
        };
        let author = self.governor();
        let mut parents = Vec::new();
        let mut followed = None;
        if self.rng.below(4) != 0
            && let Some((pin, current)) = self.state.channel_app(channel_id)
        {
            parents.push(pin);
            followed = Some((current.state_epoch, current.ledger));
        }
        let bundle = CiphertextBlobHash::from_bytes(self.nonce());
        let size = 1_000 + self.rng.below(1_000) as u64;
        let drawn_epoch = self.rng.below(8) as u32;
        let drawn_ledger = if self.rng.below(2) == 0 {
            RoomChannelAppLedgerFlags::LEDGER
        } else {
            RoomChannelAppLedgerFlags::OFF
        };
        let (state_epoch, ledger) = match followed {
            Some((epoch, ledger)) if drawn_epoch < 4 => (epoch, ledger),
            Some((epoch, _)) if drawn_epoch < 6 => (epoch.saturating_add(1), drawn_ledger),
            _ => (drawn_epoch, drawn_ledger),
        };
        let action = RoomChannelAppSetAction {
            version: WireVersion::new(),
            bundle,
            size,
            state_epoch,
            ledger,
            name: RoomChannelName::new(format!("App {}", self.step)).unwrap(),
            icon_hash: None,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::channel_app_set(&action).unwrap();
        let mut draft = self.channel_draft(channel_id, &control);
        draft.parents = parents;
        self.sign(author, draft);
    }

    /// Grants access to a channel (ADR 0055 plan slice S34c): one time in
    /// eight to everyone, in a history with roles three times in eight to a
    /// role the fold admitted -- one MEMBER or THIRD holds, if either holds
    /// any -- else to an account under its current membership; read-only one
    /// time in four. A grant naming a grantee it follows a live grant to
    /// there is refused, and one concurrent with a revocation of such a grant
    /// has no effect.
    fn grant_access(&mut self) {
        let channels = self.channel_ids();
        if channels.is_empty() {
            self.create_channel();
            return;
        }
        let channel_id = channels[self.rng.below(channels.len())];
        let held: Vec<RoomOperationId> = [MEMBER, THIRD]
            .into_iter()
            .flat_map(|account| self.state.member_roles(account))
            .collect();
        let roles = if held.is_empty() {
            self.role_ids()
        } else {
            held
        };
        let grantee = match self.rng.below(8) {
            0 => RoomChannelAccessGrantee::Everyone,
            1..=3 if self.roles && !roles.is_empty() => RoomChannelAccessGrantee::Role {
                role_id: roles[self.rng.below(roles.len())],
            },
            _ => {
                let subject = [OWNER, MEMBER, THIRD][self.rng.below(3)];
                let Some(membership) = self.state.membership(subject) else {
                    self.accept();
                    return;
                };
                RoomChannelAccessGrantee::Member {
                    account_id: subject,
                    membership_operation_id: membership,
                }
            }
        };
        let mode = if self.rng.below(4) == 0 {
            RoomChannelAccessMode::READ_ONLY
        } else {
            RoomChannelAccessMode::READ_WRITE
        };
        let author = self.governor();
        let action = RoomChannelAccessGrantedAction {
            version: WireVersion::new(),
            grantee,
            history: RoomHistoryEntitlement::ALL_RETAINED,
            mode,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::channel_access_granted(&action).unwrap();
        let draft = self.channel_draft(channel_id, &control);
        self.sign(author, draft);
    }

    /// Revokes a channel access grant the fold admitted with effect, naming
    /// it, then half the time records at once what that takes (ADR 0055
    /// plan slice S34c): five times in six one still live, if any is, else
    /// any -- a second revocation of a grant is a loss of its own, as a
    /// second unassignment of a role is.
    fn revoke_access(&mut self) {
        let every: Vec<(RoomOperationId, RoomChannelId)> = self
            .state
            .access_grants
            .iter()
            .map(|(grant_id, grant)| (*grant_id, grant.channel_id))
            .collect();
        let live: Vec<(RoomOperationId, RoomChannelId)> = every
            .iter()
            .copied()
            .filter(|(grant_id, _)| self.state.grant_live(*grant_id))
            .collect();
        let candidates = if !live.is_empty() && self.rng.below(6) != 0 {
            live
        } else {
            every
        };
        if candidates.is_empty() {
            self.grant_access();
            return;
        }
        let (grant_id, channel_id) = candidates[self.rng.below(candidates.len())];
        let author = self.governor();
        let action = RoomChannelAccessRevokedAction {
            version: WireVersion::new(),
            grant_operation_id: grant_id,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::channel_access_revoked(&action)
            .unwrap()
            .automatically_cut(hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]));
        let mut draft = self.channel_draft(channel_id, &control);
        draft.parents.push(grant_id);
        let (revocation_id, _) = self.sign(author, draft);
        self.record_at_once(author, revocation_id);
    }

    /// Rotates a channel's epoch, naming its current one; a quarter of the
    /// announcements claim the first epoch again instead, which is refused
    /// once the channel has one.
    fn announce_epoch(&mut self) {
        let channels = self.channel_ids();
        if channels.is_empty() {
            self.create_channel();
            return;
        }
        let channel_id = channels[self.rng.below(channels.len())];
        let author = self.governor();
        let stale = self.rng.below(4) == 0;
        let previous = self
            .state
            .channel_key_epoch(channel_id)
            .map(|epoch| epoch.epoch_id_body)
            .filter(|_| !stale);
        self.sign_epoch(author, channel_id, previous);
    }

    /// Signs `author`'s announcement of `channel_id`'s epoch after
    /// `previous`, or of its first one.
    fn sign_epoch(
        &mut self,
        author: usize,
        channel_id: RoomChannelId,
        previous: Option<ChannelKeyEpochIdBody>,
    ) {
        let reason = if previous.is_some() {
            ChannelKeyEpochReasonKind::ROTATED
        } else {
            ChannelKeyEpochReasonKind::INITIAL
        };
        let cast = self.cast;
        let issuer = &cast[author];
        let epoch = ChannelKeyEpochIdBody {
            version: WireVersion::new(),
            room_id: self.room,
            channel_id,
            epoch: previous.map_or(1, |body| body.epoch + 1),
            issuer_account_id: issuer.account,
            issuer_device_id: issuer.key.device_id(),
            issuer_device_generation: issuer.key.generation(),
            nonce: self.nonce(),
        };
        let action = ChannelKeyEpochAnnouncementAction {
            version: WireVersion::new(),
            epoch,
            reason,
            previous_epoch_id: previous.map(|body| derive_channel_key_epoch_id(&body).unwrap()),
            key_commitment: self.nonce(),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::channel_key_epoch(&action).unwrap();
        let draft = self.channel_draft(channel_id, &control);
        self.sign(author, draft);
    }

    /// Every epoch the fold admitted in `channel_id`, current or not.
    fn epochs_of(&self, channel_id: RoomChannelId) -> Vec<ChannelKeyEpochIdBody> {
        self.state
            .channel_key_epochs
            .values()
            .map(|epoch| epoch.epoch_id_body)
            .filter(|body| body.channel_id == channel_id)
            .collect()
    }

    /// Seals one of a channel's epoch keys -- its current one or, since ADR
    /// 0055 plan slice S32, an earlier one it keeps -- to a random nonempty
    /// subset of the devices of the accounts holding access there, each
    /// under its current membership incarnation (plan slices S34b and S34c),
    /// as a `KEYS_SEALED_V2` in the lane of one of those accounts' devices
    /// (P-KEY-BUNDLE D4).
    fn seal_epoch_keys(&mut self) {
        let mut sealable: Vec<(RoomChannelId, BTreeMap<AccountId, RoomOperationId>)> = Vec::new();
        for channel_id in self.channel_ids() {
            let holders: BTreeMap<AccountId, RoomOperationId> = [OWNER, MEMBER, THIRD]
                .into_iter()
                .filter(|account| self.state.channel_access(*account, channel_id).is_some())
                .filter_map(|account| Some((account, self.state.membership(account)?)))
                .collect();
            if !holders.is_empty() && !self.epochs_of(channel_id).is_empty() {
                sealable.push((channel_id, holders));
            }
        }
        if sealable.is_empty() {
            self.announce_epoch();
            return;
        }
        let (channel_id, holders) = sealable.swap_remove(self.rng.below(sealable.len()));
        let sealers: Vec<(&AccountId, &RoomOperationId)> = holders.iter().collect();
        let (&sealer, &sealer_membership) = sealers[self.rng.below(sealers.len())];
        let devices = self.devices_of(sealer);
        let author = devices[self.rng.below(devices.len())];
        let epochs = self.epochs_of(channel_id);
        let epoch = epochs[self.rng.below(epochs.len())];
        let epoch_id = derive_channel_key_epoch_id(&epoch).unwrap();
        let cast = self.cast;
        let mut sealed: BTreeMap<
            AccountId,
            (RoomOperationId, ManifestId, Vec<CompactKeyGrantDevice>),
        > = BTreeMap::new();
        for target in cast {
            let Some(membership) = holders.get(&target.account) else {
                continue;
            };
            if sealed.is_empty() || self.rng.below(2) == 0 {
                sealed
                    .entry(target.account)
                    .or_insert_with(|| (*membership, target.manifest, Vec::new()))
                    .2
                    .push(sealed_device(target));
            }
        }
        let groups = sealed
            .into_iter()
            .map(|(account, (membership, manifest, mut devices))| {
                devices.sort_by_key(|device| device.device_id);
                CompactKeyGrantGroup {
                    target_account_id: account,
                    recipient_membership_operation_id: membership,
                    target_manifest_id: manifest,
                    devices: BoundedVec::new(devices).unwrap(),
                }
            })
            .collect();
        let action = RoomScopedWriterKeysSealedV2Action {
            version: WireVersion::new(),
            kind: RoomScopedWriterActionKind::KEYS_SEALED_V2,
            epoch_id,
            groups: BoundedVec::new(groups).unwrap(),
            ext: Default::default(),
        };
        let draft = Draft {
            scope: writer_scope(self.room, channel_id, sealer, sealer_membership),
            authority: writer_authority(self.room, channel_id, sealer_membership),
            kind: RoomOperationKind::WRITER_LANE_CONTROL,
            payload: encode_canonical_body(&action).unwrap(),
            parents: Vec::new(),
            name_heads: false,
        };
        self.sign(author, draft);
    }

    /// Every category the fold admitted, archived or not.
    fn category_ids(&self) -> Vec<RoomCategoryId> {
        self.state.categories.keys().copied().collect()
    }

    fn create_category(&mut self) {
        let author = self.governor();
        let category = RoomCategoryIdBody {
            version: WireVersion::new(),
            room_id: self.room,
            nonce: self.nonce(),
        };
        let action = RoomCategoryCreatedAction {
            version: WireVersion::new(),
            kind: RoomCategoryCreatedKind::GENESIS,
            category,
            name: RoomChannelName::new("Lobby".to_string()).unwrap(),
            order_key: OrderKey::first(),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::category_created(&action).unwrap();
        let draft = self.space_draft(&control);
        self.sign(author, draft);
    }

    fn update_category(&mut self) {
        let categories = self.category_ids();
        if categories.is_empty() {
            self.create_category();
            return;
        }
        let category_id = categories[self.rng.below(categories.len())];
        let author = self.governor();
        let name = RoomChannelName::new(format!("Renamed {}", self.step)).unwrap();
        let action = RoomCategoryUpdatedAction {
            version: WireVersion::new(),
            category_id,
            name: Some(name),
            order_key: None,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::category_updated(&action).unwrap();
        let draft = self.space_draft(&control);
        self.sign(author, draft);
    }

    /// Archives a category; archiving one already archived is refused.
    fn archive_category(&mut self) {
        let categories = self.category_ids();
        if categories.is_empty() {
            self.create_category();
            return;
        }
        let category_id = categories[self.rng.below(categories.len())];
        let author = self.governor();
        let action = RoomCategoryArchivedAction {
            version: WireVersion::new(),
            category_id,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::category_archived(&action).unwrap();
        let draft = self.space_draft(&control);
        self.sign(author, draft);
    }

    fn place_channel(&mut self) {
        let channels = self.channel_ids();
        if channels.is_empty() {
            self.create_channel();
            return;
        }
        let channel_id = channels[self.rng.below(channels.len())];
        let categories = self.category_ids();
        let category_id = if categories.is_empty() || self.rng.below(3) == 0 {
            None
        } else {
            Some(categories[self.rng.below(categories.len())])
        };
        let author = self.governor();
        let action = RoomChannelPlacementSetAction {
            version: WireVersion::new(),
            category_id,
            order_key: OrderKey::first(),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::channel_placement_set(&action).unwrap();
        let draft = self.channel_draft(channel_id, &control);
        self.sign(author, draft);
    }

    fn set_avatar(&mut self) {
        let author = self.governor();
        let fill = 1 + (self.step % 250) as u8;
        let avatar = (self.rng.below(4) != 0).then(|| space_avatar_fixture(fill, 64));
        let action = RoomSpaceAvatarSetAction {
            version: WireVersion::new(),
            avatar,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::space_avatar_set(&action).unwrap();
        let draft = self.space_draft(&control);
        self.sign(author, draft);
    }

    fn set_join_policy(&mut self) {
        let author = self.governor();
        let policy = [
            RoomScopedJoinPolicy::INVITE_ONLY,
            RoomScopedJoinPolicy::APPROVAL,
            RoomScopedJoinPolicy::OPEN,
        ][self.rng.below(3)];
        let action = RoomSpaceJoinPolicySetAction {
            version: WireVersion::new(),
            policy,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::space_join_policy_set(&action).unwrap();
        let draft = self.space_draft(&control);
        self.sign(author, draft);
    }

    /// The epoch a content step's publication binds (ADR 0055 plan slice
    /// S32): mostly its channel's current epoch, one time in eight any epoch
    /// the channel keeps, and one time in eight each another channel's
    /// current epoch or one no step announced, which are rejected or left
    /// pending.
    fn bound_epoch(&mut self, channel_id: RoomChannelId) -> ChannelKeyEpochId {
        let never_announced = ChannelKeyEpochId::from_bytes(self.nonce());
        let Some(current) = self.state.channel_key_epoch(channel_id) else {
            return never_announced;
        };
        let current = current.epoch_id;
        let foreign = self
            .state
            .current_channel_key_epochs
            .iter()
            .find(|(other, _)| **other != channel_id)
            .map(|(_, epoch_id)| *epoch_id);
        match self.rng.below(8) {
            0 => never_announced,
            1 => foreign.unwrap_or(never_announced),
            2 => {
                let epochs = self.epochs_of(channel_id);
                let epoch = epochs[self.rng.below(epochs.len())];
                derive_channel_key_epoch_id(&epoch).unwrap()
            }
            _ => current,
        }
    }

    /// One content operation by a device of an account with access to a
    /// channel (ADR 0055 plan slice S34c), in its writer lane there -- the
    /// lane of its current membership incarnation (plan slice S34b): a lane
    /// open, a message, an attachment, an edit of one of the account's own
    /// messages, a tombstone for any message in the channel (refused unless
    /// the account wrote it or holds delete_others_messages), or an edit
    /// claiming the editing account as the message's author (refused unless
    /// it is); a publication with read-only access only is refused too. Once
    /// a member grant's lane is no current one -- a denial ended its
    /// incarnation, or its access is gone -- a third of these steps write in
    /// one such lane instead, however the losses' records cut them. A
    /// publication binds the epoch [`HistoryBuilder::bound_epoch`] picks.
    fn write_content(&mut self) {
        let mut current = BTreeSet::new();
        for channel_id in self.channel_ids() {
            for account_id in [OWNER, MEMBER, THIRD] {
                if self.state.channel_access(account_id, channel_id).is_some()
                    && let Some(membership) = self.state.membership(account_id)
                {
                    current.insert((channel_id, account_id, membership));
                }
            }
        }
        let mut retired = BTreeSet::new();
        for grant in self.state.access_grants.values() {
            if let RoomChannelAccessGrantee::Member {
                account_id,
                membership_operation_id,
            } = grant.grantee
            {
                let lane = (grant.channel_id, account_id, membership_operation_id);
                if !current.contains(&lane) {
                    retired.insert(lane);
                }
            }
        }
        let current: Vec<(RoomChannelId, AccountId, RoomOperationId)> =
            current.into_iter().collect();
        let retired: Vec<(RoomChannelId, AccountId, RoomOperationId)> =
            retired.into_iter().collect();
        let write_retired = !retired.is_empty() && self.rng.below(3) == 0;
        if current.is_empty() && !write_retired {
            self.grant_access();
            return;
        }
        let (channel_id, account, membership) = if write_retired {
            retired[self.rng.below(retired.len())]
        } else {
            current[self.rng.below(current.len())]
        };
        let devices = self.devices_of(account);
        let author = devices[self.rng.below(devices.len())];
        let in_channel: Vec<ModelMessage> = self
            .messages
            .iter()
            .filter(|message| {
                message.identity.channel_id == channel_id
                    && self.state.is_admitted(message.create_operation_id)
            })
            .copied()
            .collect();
        let own: Vec<ModelMessage> = in_channel
            .iter()
            .filter(|message| message.identity.author_account_id == account)
            .copied()
            .collect();
        let cast = self.cast;
        let writer = writer_scope(self.room, channel_id, account, membership);
        let nonce = self.nonce();
        let epoch_id = self.bound_epoch(channel_id);
        let mut created = None;
        // As an honest author does, a chain opens under an anchor
        // (P-SPACE-AUTHZ section 1): one naming the lane's incarnation.
        let fresh = !self
            .chains
            .contains_key(&(derive_room_scope_id(&writer).unwrap(), author));
        let draw = if fresh { 0 } else { self.rng.below(8) };
        let (kind, payload) = match draw {
            0 => (
                RoomOperationKind::WRITER_LANE_CONTROL,
                opened_payload(writer, &cast[author], nonce, head_anchor(membership)),
            ),
            1 => (
                RoomOperationKind::MESSAGE,
                publication_payload(
                    writer,
                    &cast[author],
                    ChannelPublicationKind::ATTACHMENT,
                    nonce,
                    None,
                    None,
                    epoch_id,
                ),
            ),
            2 | 3 if !own.is_empty() => {
                let target = own[self.rng.below(own.len())];
                (
                    RoomOperationKind::MESSAGE,
                    publication_payload(
                        writer,
                        &cast[author],
                        ChannelPublicationKind::MESSAGE_EDITED,
                        nonce,
                        Some(target.identity),
                        Some(target.create_operation_id),
                        epoch_id,
                    ),
                )
            }
            4 | 5 if !in_channel.is_empty() => {
                let target = in_channel[self.rng.below(in_channel.len())];
                (RoomOperationKind::MODERATION, tombstone_payload(target))
            }
            6 if !in_channel.is_empty() => {
                let target = in_channel[self.rng.below(in_channel.len())];
                let identity = RoomScopedMessageIdBody {
                    author_account_id: account,
                    ..target.identity
                };
                (
                    RoomOperationKind::MESSAGE,
                    publication_payload(
                        writer,
                        &cast[author],
                        ChannelPublicationKind::MESSAGE_EDITED,
                        nonce,
                        Some(identity),
                        Some(target.create_operation_id),
                        epoch_id,
                    ),
                )
            }
            _ => {
                let identity = RoomScopedMessageIdBody {
                    version: WireVersion::new(),
                    room_id: self.room,
                    channel_id,
                    author_account_id: account,
                    nonce,
                };
                created = Some(identity);
                (
                    RoomOperationKind::MESSAGE,
                    publication_payload(
                        writer,
                        &cast[author],
                        ChannelPublicationKind::MESSAGE_CREATED,
                        nonce,
                        Some(identity),
                        None,
                        epoch_id,
                    ),
                )
            }
        };
        let draft = Draft {
            scope: writer,
            authority: writer_authority(self.room, channel_id, membership),
            kind,
            payload,
            parents: Vec::new(),
            name_heads: false,
        };
        let (create_operation_id, _) = self.sign(author, draft);
        if let Some(identity) = created {
            self.messages.push(ModelMessage {
                create_operation_id,
                identity,
            });
        }
    }

    /// Kicks MEMBER or THIRD out of its current membership, or one time in
    /// six tries to kick OWNER, which is refused.
    fn kick(&mut self) {
        let subject = if self.rng.below(6) == 0 {
            OWNER
        } else {
            [MEMBER, THIRD][self.rng.below(2)]
        };
        let Some(membership) = self.state.membership(subject) else {
            self.accept();
            return;
        };
        let author = self.governor();
        self.deny(
            author,
            RoomScopedDenialKind::GRANT_REVOKED,
            subject,
            Some(membership),
        );
    }

    /// Bans MEMBER or THIRD, whether it is a member or not.
    fn ban(&mut self) {
        let subject = [MEMBER, THIRD][self.rng.below(2)];
        let author = self.governor();
        self.deny(author, RoomScopedDenialKind::ACCOUNT_BANNED, subject, None);
    }

    /// One of MEMBER's or THIRD's devices leaves its current membership.
    fn leave(&mut self) {
        let subject = [MEMBER, THIRD][self.rng.below(2)];
        let Some(membership) = self.state.membership(subject) else {
            self.accept();
            return;
        };
        let devices = self.devices_of(subject);
        let author = devices[self.rng.below(devices.len())];
        self.deny(
            author,
            RoomScopedDenialKind::MEMBER_LEFT,
            subject,
            Some(membership),
        );
    }

    /// Signs `author`'s Space-scope denial of `subject`, naming the
    /// incarnation it ends, if any, and half the time the scope's heads,
    /// with the subject's Space chains cut as [`HistoryBuilder::cut_chains`]
    /// cuts them, then half the time records it at once (see
    /// [`HistoryBuilder::record_at_once`]).
    fn deny(
        &mut self,
        author: usize,
        kind: RoomScopedDenialKind,
        subject: AccountId,
        membership: Option<RoomOperationId>,
    ) {
        let scope = space_scope(self.room);
        let mut parents: Vec<RoomOperationId> = membership.into_iter().collect();
        if self.rng.below(2) == 0 {
            parents.extend(self.heads_in(&scope));
        }
        let place = self.place(author, &scope);
        let cutoffs = self.cut_chains(scope, &parents, place.1, subject);
        let action = RoomScopedDenialAction {
            version: WireVersion::new(),
            kind,
            subject_account_id: subject,
            grant_operation_id: membership,
            cutoffs: BoundedVec::new(cutoffs).unwrap(),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::denial(&action).unwrap();
        let control = if kind == RoomScopedDenialKind::MEMBER_LEFT {
            control
        } else {
            control.automatically_cut(hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]))
        };
        let mut draft = self.space_draft(&control);
        draft.parents = parents;
        draft.name_heads = false;
        let (denial_id, _) = self.sign_at(author, draft, place);
        self.record_at_once(author, denial_id);
    }

    /// Lifts a random nonempty subset of the bans in force on one account,
    /// naming them as causal parents -- or, one time in six, not naming
    /// them, which is refused unless its causal past holds them anyway.
    fn unban(&mut self) {
        let banned: Vec<AccountId> = [MEMBER, THIRD]
            .into_iter()
            .filter(|account| self.state.effective_bans(*account).next().is_some())
            .collect();
        if banned.is_empty() {
            self.ban();
            return;
        }
        let subject = banned[self.rng.below(banned.len())];
        let bans: Vec<RoomOperationId> = self.state.effective_bans(subject).collect();
        let mut observed = Vec::new();
        for ban in bans {
            if observed.is_empty() || self.rng.below(2) == 0 {
                observed.push(ban);
            }
        }
        observed.sort_unstable();
        let author = self.governor();
        let covered = self.rng.below(6) != 0;
        let action = RoomObservedUnbanAction {
            version: WireVersion::new(),
            subject_account_id: subject,
            observed_ban_ids: BoundedVec::new(observed.clone()).unwrap(),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::observed_unban(&action).unwrap();
        let mut draft = self.space_draft(&control);
        if covered {
            draft.parents = observed;
        }
        self.sign(author, draft);
    }

    /// Records a loss in a channel (see [`HistoryBuilder::loss_to_record`]),
    /// by the device [`HistoryBuilder::record_author`] picks.
    fn record_cutoffs(&mut self) {
        let Some((channel_id, revocation_id, subject)) = self.loss_to_record() else {
            self.kick();
            return;
        };
        let author = self.record_author(revocation_id, subject);
        self.record(author, channel_id, revocation_id, subject);
    }

    /// A loss a record step records, and the channel it records it in: three
    /// times in four one the fold finds unrecorded there while its subject
    /// holds a chain there, if there is one; else half the time one the
    /// channel has a record of already, which a concurrent record intersects;
    /// else any denial, in any channel.
    fn loss_to_record(&mut self) -> Option<(RoomChannelId, RoomOperationId, AccountId)> {
        let channels = self.channel_ids();
        let mut unrecorded = Vec::new();
        for channel_id in &channels {
            for (revocation_id, subject) in self.state.unrecorded_losses(*channel_id) {
                unrecorded.push((*channel_id, revocation_id, subject));
            }
        }
        if !unrecorded.is_empty() && self.rng.below(4) != 0 {
            return Some(unrecorded[self.rng.below(unrecorded.len())]);
        }
        let recorded: Vec<(RoomChannelId, RoomOperationId, AccountId)> = self
            .state
            .revocation_records
            .keys()
            .map(|(revocation_id, channel_id, subject)| (*channel_id, *revocation_id, *subject))
            .collect();
        if !recorded.is_empty() && self.rng.below(2) == 0 {
            return Some(recorded[self.rng.below(recorded.len())]);
        }
        let denials: Vec<(RoomOperationId, AccountId)> = self
            .state
            .denials
            .iter()
            .map(|(denial_id, denial)| (*denial_id, denial.subject_account_id))
            .collect();
        if channels.is_empty() || denials.is_empty() {
            return None;
        }
        let (denial_id, subject) = denials[self.rng.below(denials.len())];
        Some((channels[self.rng.below(channels.len())], denial_id, subject))
    }

    /// The device recording the loss `revocation_id` of `subject`: for a
    /// leave, half the time one of the leaver's own, which needs no
    /// permission or access for it; else one time in four one of the loss's
    /// author's, which needs no permission either; else a governing one,
    /// which needs manage_channels -- and for a device loss (plan slice
    /// S37g), a subject no longer reading the channel. Either of these needs
    /// access to the channel too (ADR 0055 plan slice S34c).
    fn record_author(&mut self, revocation_id: RoomOperationId, subject: AccountId) -> usize {
        let leave = self
            .state
            .denial(revocation_id)
            .is_some_and(|denial| denial.kind == RoomScopedDenialKind::MEMBER_LEFT);
        let loss_author = self
            .state
            .admitted
            .get(&revocation_id)
            .map_or(subject, |revocation| {
                revocation.unsigned.id_body.author_account_id
            });
        let account = if leave && self.rng.below(2) == 0 {
            subject
        } else if self.rng.below(4) == 0 {
            loss_author
        } else {
            return self.governor();
        };
        let devices = self.devices_of(account);
        devices[self.rng.below(devices.len())]
    }

    /// Signs `author`'s record of the loss `revocation_id` of `subject` in
    /// `channel_id`, naming the channel's heads half the time and nothing of
    /// another scope: the subject's channel-authority chains there cut as
    /// [`HistoryBuilder::cut_chains`] cuts them, and each of its writer lanes
    /// there cut anywhere up to the last position the history authored in
    /// it -- for a device loss (ADR 0055 plan slice S37g), only its device's.
    fn record(
        &mut self,
        author: usize,
        channel_id: RoomChannelId,
        revocation_id: RoomOperationId,
        subject: AccountId,
    ) {
        let scope = channel_scope(self.room, channel_id);
        let parents = if self.rng.below(2) == 0 {
            self.heads_in(&scope)
        } else {
            Vec::new()
        };
        let place = self.place(author, &scope);
        let mut cutoffs = self.cut_chains(scope, &parents, place.1, subject);
        let cast = self.cast;
        for membership in self.lanes_of(channel_id, subject) {
            let writer = writer_scope(self.room, channel_id, subject, membership);
            let writer_id = derive_room_scope_id(&writer).unwrap();
            for device in self.devices_of(subject) {
                let authored = self
                    .chains
                    .get(&(writer_id, device))
                    .map_or(0, |(author_seq, _)| *author_seq);
                let author_seq = self.rng.below(authored as usize + 1) as u64;
                if author_seq > 0 {
                    cutoffs.push(RoomScopedChainCutoff {
                        writer_membership_operation_id: Some(membership),
                        device_id: cast[device].key.device_id(),
                        device_generation: cast[device].key.generation(),
                        author_seq,
                        last_operation_id: self.tip_at(&writer, device, author_seq),
                    });
                }
            }
        }
        cutoffs.sort_by_key(RoomScopedChainCutoff::chain);
        let action = RoomRevocationCutoffAction {
            version: WireVersion::new(),
            revocation_id,
            subject_account_id: subject,
            cutoffs: BoundedVec::new(cutoffs).unwrap(),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::revocation_cutoff(&action).unwrap();
        let mut draft = self.channel_draft(channel_id, &control);
        draft.parents = parents;
        draft.name_heads = false;
        self.sign_at(author, draft, place);
    }

    /// Half the time, records the revocation `revocation_id` at once, as
    /// authoring a loss does (ADR 0055 plan slice S34a): folds the history
    /// with it, then has `author` record it for each subject in every channel
    /// the fold finds waiting on such a record.
    fn record_at_once(&mut self, author: usize, revocation_id: RoomOperationId) {
        if self.rng.below(2) == 0 {
            return;
        }
        self.settle();
        for channel_id in self.channel_ids() {
            for (loss, subject) in self.state.unrecorded_losses(channel_id) {
                if loss == revocation_id {
                    self.record(author, channel_id, loss, subject);
                }
            }
        }
    }

    /// A random mask of assignable bits.
    fn random_mask(&mut self) -> RoomPermissions {
        let bits = self.rng.next_u64() & RoomPermissions::ALL_ASSIGNABLE.bits();
        RoomPermissions::from_bits(bits)
    }

    /// Every role whose definition the fold admitted with effect, deleted or
    /// not.
    fn role_ids(&self) -> Vec<RoomOperationId> {
        self.state.roles.keys().copied().collect()
    }

    /// Defines a role with a random mask.
    fn define_role(&mut self) {
        let author = self.governor();
        let action = RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new(format!("Role {}", self.step)).unwrap(),
            permissions: self.random_mask(),
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::role_defined(&action).unwrap();
        let draft = self.space_draft(&control);
        self.sign(author, draft);
    }

    /// Renames a role and gives it a random mask, naming its definition,
    /// then half the time records at once what that takes from its holders.
    fn update_role(&mut self) {
        let roles = self.role_ids();
        if roles.is_empty() {
            self.define_role();
            return;
        }
        let role_id = roles[self.rng.below(roles.len())];
        let author = self.governor();
        let action = RoomRoleUpdatedAction {
            version: WireVersion::new(),
            role_id,
            name: RoomChannelName::new(format!("Role {}", self.step)).unwrap(),
            permissions: self.random_mask(),
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::role_updated(&action).unwrap();
        let control = if self
            .state
            .role(role_id)
            .is_some_and(|role| !action.permissions.contains(role.permissions))
        {
            control.automatically_cut(hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]))
        } else {
            control
        };
        let mut draft = self.space_draft(&control);
        draft.parents.push(role_id);
        let (update_id, _) = self.sign(author, draft);
        self.record_at_once(author, update_id);
    }

    /// Deletes a role, naming its definition, then half the time records at
    /// once what that takes from its holders.
    fn delete_role(&mut self) {
        let roles = self.role_ids();
        if roles.is_empty() {
            self.define_role();
            return;
        }
        let role_id = roles[self.rng.below(roles.len())];
        let author = self.governor();
        let action = RoomRoleDeletedAction {
            version: WireVersion::new(),
            role_id,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::role_deleted(&action)
            .unwrap()
            .automatically_cut(hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]));
        let mut draft = self.space_draft(&control);
        draft.parents.push(role_id);
        let (deletion_id, _) = self.sign(author, draft);
        self.record_at_once(author, deletion_id);
    }

    /// Assigns a role to MEMBER or THIRD under its current membership -- or,
    /// one time in eight, to OWNER, which has no effect -- naming the role's
    /// definition and the membership.
    fn assign_role(&mut self) {
        let roles = self.role_ids();
        if roles.is_empty() {
            self.define_role();
            return;
        }
        let role_id = roles[self.rng.below(roles.len())];
        let subject = if self.rng.below(8) == 0 {
            OWNER
        } else {
            [MEMBER, THIRD][self.rng.below(2)]
        };
        let Some(membership) = self.state.membership(subject) else {
            self.accept();
            return;
        };
        let author = self.governor();
        let action = RoomRoleAssignedAction {
            version: WireVersion::new(),
            role_id,
            subject_account_id: subject,
            subject_membership_operation_id: membership,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::role_assigned(&action).unwrap();
        let mut draft = self.space_draft(&control);
        draft.parents.extend([role_id, membership]);
        self.sign(author, draft);
    }

    /// Role assignments -- or, for `admin`, Admin appointments -- with effect
    /// a removal can name: three times in four the ones no removal ended
    /// yet, if there are any, else every one.
    fn grants_to_remove(&mut self, admin: bool) -> Vec<RoomOperationId> {
        let state = &self.state;
        let mut every = Vec::new();
        let mut standing = Vec::new();
        for (grant_id, grant) in &state.role_grants {
            if grant.role_id.is_none() != admin {
                continue;
            }
            every.push(*grant_id);
            if !state.grant_removed(grant) {
                standing.push(*grant_id);
            }
        }
        if !standing.is_empty() && self.rng.below(4) != 0 {
            standing
        } else {
            every
        }
    }

    /// Unassigns a role, naming its assignment, then half the time records
    /// at once what that takes.
    fn unassign_role(&mut self) {
        let assignments = self.grants_to_remove(false);
        if assignments.is_empty() {
            self.assign_role();
            return;
        }
        let assignment_id = assignments[self.rng.below(assignments.len())];
        let author = self.governor();
        let action = RoomRoleUnassignedAction {
            version: WireVersion::new(),
            assignment_operation_id: assignment_id,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::role_unassigned(&action)
            .unwrap()
            .automatically_cut(hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]));
        let mut draft = self.space_draft(&control);
        draft.parents.push(assignment_id);
        let (unassignment_id, _) = self.sign(author, draft);
        self.record_at_once(author, unassignment_id);
    }

    /// Appoints MEMBER or THIRD an Admin under its current membership,
    /// naming the membership; only OWNER's appointment is admitted.
    fn appoint_admin(&mut self) {
        let subject = [MEMBER, THIRD][self.rng.below(2)];
        let Some(membership) = self.state.membership(subject) else {
            self.accept();
            return;
        };
        let author = self.governor();
        let action = RoomAdminAppointedAction {
            version: WireVersion::new(),
            subject_account_id: subject,
            subject_membership_operation_id: membership,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::admin_appointed(&action).unwrap();
        let mut draft = self.space_draft(&control);
        draft.parents.push(membership);
        self.sign(author, draft);
    }

    /// Removes an Admin, naming its appointment, then half the time records
    /// at once what that takes; only OWNER's removal is admitted.
    fn remove_admin(&mut self) {
        let appointments = self.grants_to_remove(true);
        if appointments.is_empty() {
            self.appoint_admin();
            return;
        }
        let appointment_id = appointments[self.rng.below(appointments.len())];
        let author = self.governor();
        let action = RoomAdminRemovedAction {
            version: WireVersion::new(),
            appointment_operation_id: appointment_id,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::admin_removed(&action)
            .unwrap()
            .automatically_cut(hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]));
        let mut draft = self.space_draft(&control);
        draft.parents.push(appointment_id);
        let (removal_id, _) = self.sign(author, draft);
        self.record_at_once(author, removal_id);
    }

    /// `subject`'s chain cutoffs in `scope` for an operation there naming
    /// `parents` after `previous`. Each of the subject's device chains is cut
    /// anywhere from the last position that operation's causal past holds to
    /// the last one the history authored -- or, one time in eight where the
    /// causal past holds any of it, just below that, which is refused.
    fn cut_chains(
        &mut self,
        scope: RoomScopeIdBody,
        parents: &[RoomOperationId],
        previous: Option<RoomOperationId>,
        subject: AccountId,
    ) -> Vec<RoomScopedChainCutoff> {
        let scope_id = derive_room_scope_id(&scope).unwrap();
        let mut roots = parents.to_vec();
        roots.extend(previous);
        let held = self.past_positions(&roots, subject, scope);
        let cast = self.cast;
        let mut cutoffs = Vec::new();
        for device in self.devices_of(subject) {
            let chain = (cast[device].key.device_id(), cast[device].key.generation());
            let past = held.get(&chain).copied().unwrap_or(0);
            let authored = self
                .chains
                .get(&(scope_id, device))
                .map_or(past, |(author_seq, _)| (*author_seq).max(past));
            let mut author_seq = past + self.rng.below((authored - past + 1) as usize) as u64;
            if past > 0 && self.rng.below(8) == 0 {
                author_seq = past - 1;
            }
            if author_seq > 0 {
                cutoffs.push(RoomScopedChainCutoff {
                    writer_membership_operation_id: None,
                    device_id: chain.0,
                    device_generation: chain.1,
                    author_seq,
                    last_operation_id: self.tip_at(&scope, device, author_seq),
                });
            }
        }
        cutoffs.sort_by_key(RoomScopedChainCutoff::chain);
        cutoffs
    }

    /// The last `author_seq` of each of `account`'s device chains in `scope`
    /// among `roots` and every operation they causally depend on.
    fn past_positions(
        &self,
        roots: &[RoomOperationId],
        account: AccountId,
        scope: RoomScopeIdBody,
    ) -> BTreeMap<(DeviceId, u32), u64> {
        let by_id: BTreeMap<RoomOperationId, &SignedRoomScopedOperation> = self
            .operations
            .iter()
            .map(|operation| (operation.unsigned.operation_id, operation))
            .collect();
        let mut positions = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut frontier = roots.to_vec();
        while let Some(operation_id) = frontier.pop() {
            if !seen.insert(operation_id) {
                continue;
            }
            let Some(operation) = by_id.get(&operation_id) else {
                continue;
            };
            let body = &operation.unsigned.id_body;
            if body.author_account_id == account && body.scope == scope {
                let chain = (body.author_device_id, body.author_device_generation);
                let position = positions.entry(chain).or_insert(0);
                *position = body.author_seq.max(*position);
            }
            frontier.extend(body.causal_parents.as_slice());
            frontier.extend(body.previous_operation_id);
        }
        positions
    }

    /// The operation at `author_seq` of `device`'s chain in `scope`, the tip
    /// a cutoff there names (ADR 0055 plan slice S46b): of two the history
    /// signed at one position, which only a fork holds, the one with the
    /// greater id, as authoring states it. Every position up to a chain's
    /// last one is signed, since each operation follows one of its chain.
    fn tip_at(&self, scope: &RoomScopeIdBody, device: usize, author_seq: u64) -> RoomOperationId {
        let key = &self.cast[device].key;
        self.operations
            .iter()
            .map(|operation| &operation.unsigned)
            .filter(|unsigned| {
                let body = &unsigned.id_body;
                body.scope == *scope
                    && body.author_device_id == key.device_id()
                    && body.author_device_generation == key.generation()
                    && body.author_seq == author_seq
            })
            .map(|unsigned| unsigned.operation_id)
            .max()
            .expect("every position up to a chain's last one is signed")
    }

    /// The heads of `scope` among the operations the fold admitted: those no
    /// other one there names as its previous operation or a causal parent.
    fn heads_in(&self, scope: &RoomScopeIdBody) -> Vec<RoomOperationId> {
        let mut heads = BTreeSet::new();
        let mut named: BTreeSet<RoomOperationId> = BTreeSet::new();
        for operation in &self.operations {
            let body = &operation.unsigned.id_body;
            if body.scope != *scope || !self.state.is_admitted(operation.unsigned.operation_id) {
                continue;
            }
            heads.insert(operation.unsigned.operation_id);
            named.extend(body.previous_operation_id);
            named.extend(body.causal_parents.as_slice());
        }
        heads.retain(|head| !named.contains(head));
        heads.into_iter().collect()
    }

    /// The membership incarnation of every writer lane of `account` in
    /// `channel_id`, current or not, each once: one a member grant with
    /// effect names there, or one the history wrote in there whatever gave
    /// it access (ADR 0055 plan slices S34b and S34c).
    fn lanes_of(&self, channel_id: RoomChannelId, account: AccountId) -> Vec<RoomOperationId> {
        let granted = self
            .state
            .channel_access_grants
            .get(&(channel_id, account))
            .into_iter()
            .flatten()
            .filter_map(|grant_id| self.state.access_grants.get(grant_id))
            .filter_map(|grant| match grant.grantee {
                RoomChannelAccessGrantee::Member {
                    membership_operation_id,
                    ..
                } => Some(membership_operation_id),
                _ => None,
            });
        let written = self
            .operations
            .iter()
            .map(|operation| operation.unsigned.id_body.scope)
            .filter(|scope| {
                scope.kind == RoomScopeKind::WRITER_LANE
                    && scope.channel_id == Some(channel_id)
                    && scope.subject_account_id == Some(account)
            })
            .filter_map(|scope| scope.authority_grant_id);
        let lanes: BTreeSet<RoomOperationId> = granted.chain(written).collect();
        lanes.into_iter().collect()
    }
}

/// The Space's genesis by OWNER's first device, then [`MIXED_STEPS`] random
/// steps, each authoring one operation on what the reducer admits of the
/// history so far (see [`HistoryBuilder`]): governance (invites,
/// acceptances, cancellations, channels, access grants, epoch
/// announcements, sealed keys, categories and their updates and archival,
/// placements, the avatar, the join policy) or content (lane opens,
/// messages, attachments, edits, tombstones), each continuing its author's
/// own chain in its scope. No operation names another scope's as a
/// dependency, and nothing is older than what it depends on. Content ids are
/// random, so content routinely sorts before the governance it depends on.
///
/// With `denials`, steps also kick, ban, unban, leave and record losses in
/// channels, and members also hold invite and kick, so a denied member's own
/// governance and denials of a denial's author occur. With `devices`, steps
/// also state device losses, and every other kind above as well. With
/// `roles` as well,
/// steps also define, update, delete, assign and unassign roles with random
/// masks and appoint and remove Admins, so members use bits their roles give
/// them, concurrently with those roles' revocations. A revocation is
/// recorded in the channels waiting on it at once half the time, as
/// authoring does, and otherwise by a later step, if any. With `apps`, steps
/// also create app rooms and pin their mini apps; without, two fewer content
/// steps draw, so every other seed keeps the history it drew before the app
/// steps existed.
fn random_mixed_history(
    cast: &[Author],
    seed: u64,
    denials: bool,
    roles: bool,
    devices: bool,
    transfers: bool,
    apps: bool,
) -> (RoomId, Vec<SignedRoomScopedOperation>) {
    let devices = devices || transfers;
    let roles = roles || devices;
    let denials = denials || roles;
    let owner = &cast[0];
    let genesis = RoomScopedGenesisIdBody {
        version: WireVersion::new(),
        space_kind: hub_core::room_scoped_control::SpaceKind::SPACE,
        group_channels: None,
        creator_account_id: owner.account,
        creator_device_id: owner.key.device_id(),
        creator_device_generation: owner.key.generation(),
        nonce: property_nonce(seed, 0),
    };
    let room = derive_room_scoped_room_id(&genesis).unwrap();
    let mut builder = HistoryBuilder {
        cast,
        rng: SplitMix64(seed),
        seed,
        step: 0,
        room,
        denials,
        roles,
        devices,
        transfers,
        apps,
        chains: BTreeMap::new(),
        operations: Vec::new(),
        state: ScopedSpaceState::empty(room),
        settled: true,
        invites: Vec::new(),
        messages: Vec::new(),
    };
    let mut member_bits = RoomPermissions::VIEW_CHANNEL.bits();
    member_bits |= RoomPermissions::SEND_MESSAGE.bits();
    if denials {
        member_bits |= RoomPermissions::INVITE.bits() | RoomPermissions::KICK.bits();
    }
    let default_member_permissions = RoomPermissions::from_bits(member_bits);
    let action = RoomSpaceCreatedAction {
        version: WireVersion::new(),
        kind: RoomSpaceCreatedKind::GENESIS,
        genesis,
        name: RoomName::new("Mixed Space".to_string()).unwrap(),
        default_member_permissions,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::space_created(&action).unwrap();
    // The first operation in the Space scope: no head to name yet.
    let draft = builder.space_draft(&control);
    builder.sign(0, draft);
    for step in 1..=MIXED_STEPS {
        builder.step = step;
        builder.random_step();
    }
    (room, builder.operations)
}

/// One hand-built history in which MEMBER reads a channel through a role
/// (ADR 0055 plan slices S33a and S34c): OWNER invites MEMBER, who joins,
/// defines a role, assigns it to MEMBER, creates a channel and grants the
/// role access there. The role property test runs it beside its random
/// histories, whose draws move with every rule that changes what a history
/// admits.
fn role_reader_history(cast: &[Author]) -> (RoomId, Vec<SignedRoomScopedOperation>) {
    let seed = 1_000;
    let owner = &cast[0];
    let genesis = RoomScopedGenesisIdBody {
        version: WireVersion::new(),
        space_kind: hub_core::room_scoped_control::SpaceKind::SPACE,
        group_channels: None,
        creator_account_id: owner.account,
        creator_device_id: owner.key.device_id(),
        creator_device_generation: owner.key.generation(),
        nonce: property_nonce(seed, 0),
    };
    let room = derive_room_scoped_room_id(&genesis).unwrap();
    let mut builder = HistoryBuilder {
        cast,
        rng: SplitMix64(seed),
        seed,
        step: 0,
        room,
        denials: true,
        roles: true,
        devices: false,
        transfers: false,
        apps: false,
        chains: BTreeMap::new(),
        operations: Vec::new(),
        state: ScopedSpaceState::empty(room),
        settled: true,
        invites: Vec::new(),
        messages: Vec::new(),
    };
    // Every step signs on its author's chain, naming exactly `parents`.
    let sign = |builder: &mut HistoryBuilder<'_>,
                author: usize,
                mut draft: Draft,
                parents: Vec<RoomOperationId>| {
        draft.parents = parents;
        draft.name_heads = false;
        builder.sign(author, draft).0
    };
    let action = RoomSpaceCreatedAction {
        version: WireVersion::new(),
        kind: RoomSpaceCreatedKind::GENESIS,
        genesis,
        name: RoomName::new("Role Space".to_string()).unwrap(),
        default_member_permissions: RoomPermissions::VIEW_CHANNEL,
        ext: Default::default(),
    };
    let draft = builder.space_draft(&RoomScopedControlAction::space_created(&action).unwrap());
    let genesis_id = sign(&mut builder, 0, draft, Vec::new());

    builder.step = 1;
    let action = RoomTargetInviteAction {
        version: WireVersion::new(),
        target_account_id: MEMBER,
        invite_nonce: builder.nonce(),
        expires_at_ms: default_room_target_invite_expiry(builder.clock()).unwrap(),
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
    let draft = builder.space_draft(&control);
    let invite = sign(&mut builder, 0, draft, vec![genesis_id]);

    builder.step = 2;
    let requester = &cast[2];
    let request = requester
        .key
        .sign_room_target_join_request(RoomTargetJoinRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            room_id: room,
            invite_operation_id: invite,
            requester_account_id: MEMBER,
            requester_device_id: requester.key.device_id(),
            requester_device_generation: requester.key.generation(),
            requester_manifest_id: requester.manifest,
            request_nonce: builder.nonce(),
            requested_at_ms: builder.clock(),
        })
        .unwrap();
    let action = RoomTargetInviteAcceptanceAction {
        version: WireVersion::new(),
        invite_operation_id: invite,
        target_account_id: MEMBER,
        request,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::target_invite_accepted(&action).unwrap();
    let draft = builder.space_draft(&control);
    let member = sign(&mut builder, 2, draft, vec![invite]);

    builder.step = 3;
    let action = RoomRoleDefinedAction {
        version: WireVersion::new(),
        name: RoomChannelName::new("Readers".to_string()).unwrap(),
        permissions: RoomPermissions::SEND_MESSAGE,
        color: None,
        badge: None,
        hoist: false,
        ext: Default::default(),
    };
    let draft = builder.space_draft(&RoomScopedControlAction::role_defined(&action).unwrap());
    let role = sign(&mut builder, 0, draft, vec![member]);

    builder.step = 4;
    let action = RoomRoleAssignedAction {
        version: WireVersion::new(),
        role_id: role,
        subject_account_id: MEMBER,
        subject_membership_operation_id: member,
        ext: Default::default(),
    };
    let draft = builder.space_draft(&RoomScopedControlAction::role_assigned(&action).unwrap());
    sign(&mut builder, 0, draft, vec![role, member]);

    builder.step = 5;
    let channel = RoomChannelIdBody {
        version: WireVersion::new(),
        room_id: room,
        nonce: builder.nonce(),
    };
    let channel_id = derive_room_channel_id(&channel).unwrap();
    let action = RoomChannelCreatedAction {
        version: WireVersion::new(),
        kind: RoomChannelCreatedKind::GENESIS,
        channel_type: RoomChannelType::TEXT,
        channel,
        name: RoomChannelName::new("readers".to_string()).unwrap(),
        icon: None,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::channel_created(&action).unwrap();
    let draft = Draft {
        scope: channel_scope(room, channel_id),
        authority: space_authority(room),
        kind: RoomOperationKind::GOVERNANCE,
        payload: governance_payload(&control),
        parents: Vec::new(),
        name_heads: false,
    };
    sign(&mut builder, 0, draft, Vec::new());

    builder.step = 6;
    let action = RoomChannelAccessGrantedAction {
        version: WireVersion::new(),
        grantee: RoomChannelAccessGrantee::Role { role_id: role },
        history: RoomHistoryEntitlement::ALL_RETAINED,
        mode: RoomChannelAccessMode::READ_WRITE,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::channel_access_granted(&action).unwrap();
    let draft = builder.channel_draft(channel_id, &control);
    sign(&mut builder, 0, draft, Vec::new());
    (room, builder.operations)
}

/// The property the two phases rest on (ADR 0055 plan slice S30): while
/// permissions only grow, folding governance to its fixed point before
/// content reaches exactly what one fixed point over both did -- the whole
/// state, every unadmitted operation and every rejection alike -- over
/// random histories mixing every governance and content kind this reducer
/// admits but denials, which take permissions away, in which content often
/// sorts before the access grant it writes under. Every seed also checks
/// that a reversed input folds the same, that no leftover operation is
/// admissible against the final state and each one's recorded rejection is
/// its final verdict, and that without the governance the fold left
/// unadmitted, a message-kind delta extends a reduction exactly and every
/// content verdict stays the same.
#[test]
fn two_phase_fold_equals_one_fixed_point_over_random_mixed_histories() {
    let cast = cast();
    let mut saw_content_before_its_grant = false;
    let mut saw_content_bound_to_a_replaced_epoch = false;
    let mut saw_rejected_governance = false;
    let mut saw_rejected_content = false;
    let mut saw_pending = false;
    for seed in 1..=MIXED_SEEDS {
        let (room, history) = random_mixed_history(&cast, seed, false, false, false, false, false);
        let full = reduce_scoped_space_extensible(room, &history).unwrap();
        assert_eq!(full, single_phase_reduction(room, &history), "seed {seed}");

        let mut reversed = history.clone();
        reversed.reverse();
        assert_eq!(
            reduce_scoped_space_extensible(room, &reversed).unwrap(),
            full,
            "seed {seed}: reversed input"
        );

        let state = full.state();
        for operation in &history {
            let operation_id = operation.unsigned.operation_id;
            if state.is_admitted(operation_id) {
                continue;
            }
            let rejection = match authorize_scoped_operation(state, operation) {
                ScopedAuthorization::Admit | ScopedAuthorization::NoEffect(_) => {
                    panic!("seed {seed}: a leftover operation is admissible")
                }
                ScopedAuthorization::Pending { .. } => None,
                ScopedAuthorization::Reject(reason) => Some(reason),
            };
            assert_eq!(
                state.rejection_reason(operation_id),
                rejection.as_ref(),
                "seed {seed}"
            );
            match (rejection, is_message_kind(operation)) {
                (None, _) => saw_pending = true,
                (Some(_), false) => saw_rejected_governance = true,
                (Some(_), true) => saw_rejected_content = true,
            }
        }

        // The one canonical order the single fixed point walks.
        let by_id: BTreeMap<RoomOperationId, Arc<SignedRoomScopedOperation>> = history
            .iter()
            .map(|operation| (operation.unsigned.operation_id, Arc::new(operation.clone())))
            .collect();
        let position: BTreeMap<RoomOperationId, usize> = canonical_operation_order(&by_id)
            .into_iter()
            .enumerate()
            .map(|(position, operation_id)| (operation_id, position))
            .collect();
        // Since ADR 0055 plan slice S34b a lane names its author's
        // incarnation, and the member grant it writes under is one naming
        // that incarnation in its channel (plan slice S34c).
        saw_content_before_its_grant |= history.iter().any(|operation| {
            let operation_id = operation.unsigned.operation_id;
            let scope = operation.unsigned.id_body.scope;
            let lane = (
                scope.channel_id,
                scope.subject_account_id,
                scope.authority_grant_id,
            );
            is_message_kind(operation)
                && state.is_admitted(operation_id)
                && state.access_grants.iter().any(|(grant_id, grant)| {
                    let RoomChannelAccessGrantee::Member {
                        account_id,
                        membership_operation_id,
                    } = grant.grantee
                    else {
                        return false;
                    };
                    lane == (
                        Some(grant.channel_id),
                        Some(account_id),
                        Some(membership_operation_id),
                    ) && position.get(grant_id) > position.get(&operation_id)
                })
        });
        // ADR 0055 plan slice S32: what was written under an epoch a
        // rotation replaced stays admitted.
        saw_content_bound_to_a_replaced_epoch |= history.iter().any(|operation| {
            let channel = operation.unsigned.id_body.scope.channel_id;
            let current = channel.and_then(|channel_id| state.channel_key_epoch(channel_id));
            state.is_admitted(operation.unsigned.operation_id)
                && decode_scoped_channel_publication(operation).is_ok_and(|publication| {
                    current.is_some_and(|current| current.epoch_id != publication.epoch_id)
                })
        });

        let (content, governance): (Vec<_>, Vec<_>) =
            history.iter().cloned().partition(is_message_kind);
        let mut settled: Vec<SignedRoomScopedOperation> = governance
            .into_iter()
            .filter(|operation| state.is_admitted(operation.unsigned.operation_id))
            .collect();
        let mut rng = SplitMix64(seed.wrapping_mul(0x2545_F491_4F6C_DD1D));
        let (prefix, delta): (Vec<_>, Vec<_>) =
            content.iter().cloned().partition(|_| rng.below(2) == 0);
        let mut base = settled.clone();
        base.extend(prefix);
        let previous = reduce_scoped_space_extensible(room, &base).unwrap();
        let extended = extend_scoped_space(&previous, &delta)
            .unwrap()
            .unwrap_or_else(|| panic!("seed {seed}: a message-kind delta extends"));
        settled.extend(content.iter().cloned());
        assert_eq!(
            extended,
            reduce_scoped_space_extensible(room, &settled).unwrap(),
            "seed {seed}: extension"
        );
        for operation in &content {
            let operation_id = operation.unsigned.operation_id;
            assert_eq!(
                extended.state().is_admitted(operation_id),
                state.is_admitted(operation_id),
                "seed {seed}: content admission without unadmitted governance"
            );
            assert_eq!(
                extended.state().rejection_reason(operation_id),
                state.rejection_reason(operation_id),
                "seed {seed}: content rejection without unadmitted governance"
            );
        }
    }
    assert!(
        saw_content_before_its_grant,
        "no seed admitted content sorted before its access grant"
    );
    assert!(
        saw_content_bound_to_a_replaced_epoch,
        "no seed admitted content bound to an epoch a rotation replaced"
    );
    assert!(saw_rejected_governance, "no seed rejected governance");
    assert!(saw_rejected_content, "no seed rejected content");
    assert!(saw_pending, "no seed left an operation pending");
}

/// What the revocation properties below rest on, checked for one history:
/// a full fold is the same whatever order its input arrives in, reversed or
/// shuffled; no leftover operation is admissible against the final state,
/// and each one's recorded rejection is its final verdict; and without the
/// governance a fold of it alone would not admit, a message-kind delta
/// extends a reduction exactly as a full fold of the larger set folds it --
/// content admitted with effect or without, pending or rejected alike.
/// Returns the full fold.
fn assert_folds_order_independently_and_extends_exactly(
    room: RoomId,
    history: &[SignedRoomScopedOperation],
    seed: u64,
) -> ScopedSpaceReduction {
    let full = reduce_scoped_space_extensible(room, history).unwrap();

    let mut reversed = history.to_vec();
    reversed.reverse();
    assert_eq!(
        reduce_scoped_space_extensible(room, &reversed).unwrap(),
        full,
        "seed {seed}: reversed input"
    );
    let mut rng = SplitMix64(seed.wrapping_mul(0x2545_F491_4F6C_DD1D));
    let mut shuffled = history.to_vec();
    for index in (1..shuffled.len()).rev() {
        shuffled.swap(index, rng.below(index + 1));
    }
    assert_eq!(
        reduce_scoped_space_extensible(room, &shuffled).unwrap(),
        full,
        "seed {seed}: shuffled input"
    );

    let state = full.state();
    for operation in history {
        let operation_id = operation.unsigned.operation_id;
        if state.is_admitted(operation_id) {
            continue;
        }
        let rejection = match authorize_scoped_operation(state, operation) {
            ScopedAuthorization::Admit | ScopedAuthorization::NoEffect(_) => {
                panic!("seed {seed}: a leftover operation is admissible")
            }
            ScopedAuthorization::Pending { .. } => None,
            ScopedAuthorization::Reject(reason) => Some(reason),
        };
        assert_eq!(
            state.rejection_reason(operation_id),
            rejection.as_ref(),
            "seed {seed}"
        );
    }

    // Governance a fold of it alone admits in full, so a reduction of it and
    // any content has no governance waiting and extends.
    let (content, mut settled): (Vec<_>, Vec<_>) =
        history.iter().cloned().partition(is_message_kind);
    loop {
        let reduction = reduce_scoped_space_extensible(room, &settled).unwrap();
        let folded = reduction.state();
        let before = settled.len();
        settled.retain(|operation| folded.is_admitted(operation.unsigned.operation_id));
        if settled.len() == before {
            break;
        }
    }
    let (prefix, delta): (Vec<_>, Vec<_>) =
        content.iter().cloned().partition(|_| rng.below(2) == 0);
    let mut base = settled.clone();
    base.extend(prefix);
    let previous = reduce_scoped_space_extensible(room, &base).unwrap();
    let extended = extend_scoped_space(&previous, &delta)
        .unwrap()
        .unwrap_or_else(|| panic!("seed {seed}: a message-kind delta extends"));
    settled.extend(content);
    assert_eq!(
        extended,
        reduce_scoped_space_extensible(room, &settled).unwrap(),
        "seed {seed}: extension"
    );
    full
}

/// The property kicks, bans, unbans, leaves and their records in channels
/// rest on (ADR 0055 plan slice S31a, owner decisions 28 and 33), over
/// random histories that mix them into every other governance and content
/// kind (see [`assert_folds_order_independently_and_extends_exactly`]).
#[test]
fn denials_fold_order_independently_and_extend_exactly_over_random_histories() {
    let cast = cast();
    let mut saw_denial = false;
    let mut saw_ineffective_governance = false;
    let mut saw_ineffective_content = false;
    let mut saw_pending_content = false;
    for seed in 1..=DENIAL_SEEDS {
        let (room, history) = random_mixed_history(&cast, seed, true, false, false, false, false);
        let full = assert_folds_order_independently_and_extends_exactly(room, &history, seed);
        let state = full.state();
        for operation in &history {
            let operation_id = operation.unsigned.operation_id;
            let is_content = is_message_kind(operation);
            if state.is_admitted(operation_id) {
                if !state.is_effective(operation_id) {
                    saw_ineffective_content |= is_content;
                    saw_ineffective_governance |= !is_content;
                }
            } else if is_content && state.rejection_reason(operation_id).is_none() {
                saw_pending_content = true;
            }
        }
        saw_denial |= history
            .iter()
            .any(|operation| state.denial(operation.unsigned.operation_id).is_some());
    }
    assert!(saw_denial, "no seed admitted a denial with effect");
    assert!(
        saw_ineffective_governance,
        "no seed admitted governance without effect"
    );
    assert!(
        saw_ineffective_content,
        "no seed admitted content without effect"
    );
    assert!(saw_pending_content, "no seed left content pending");
}

/// Whether `operation` revokes a role or the Admin class (ADR 0055 plan
/// slice S34a): an unassignment, a role update or deletion, or an Admin
/// removal.
fn is_role_revocation(operation: &SignedRoomScopedOperation) -> bool {
    matches!(
        decode_room_scoped_control_action(operation),
        Ok(DecodedRoomScopedControlAction::RoleUnassigned(_)
            | DecodedRoomScopedControlAction::RoleUpdated(_)
            | DecodedRoomScopedControlAction::RoleDeleted(_)
            | DecodedRoomScopedControlAction::AdminRemoved(_))
    )
}

/// Whether `operation` revokes a channel access grant (ADR 0055 plan slice
/// S34c).
fn is_access_revocation(operation: &SignedRoomScopedOperation) -> bool {
    matches!(
        decode_room_scoped_control_action(operation),
        Ok(DecodedRoomScopedControlAction::ChannelAccessRevoked(_))
    )
}

/// The property roles and the Admin class rest on (ADR 0055 plan slices
/// S33a and S34a, owner decisions 30 and 33), over random histories that
/// also define, update, delete, assign and unassign roles and appoint and
/// remove Admins beside every denial, governance and content kind (see
/// [`assert_folds_order_independently_and_extends_exactly`]): members use
/// what their roles give them concurrently with those roles' revocations,
/// which reach channels through records, and a role change never re-judges
/// content. Some seed must end with a member holding a role, and some seed
/// must record in a channel a role or Admin revocation that took something
/// from its subject. The same histories grant channels to members, roles and
/// everyone and revoke those grants (plan slice S34c): some seed must end
/// with a member reading a channel through a role, some with a channel open
/// to everyone, and some seed must record in a channel an access revocation
/// that took something from its subject. Beside its random seeds it runs
/// [`role_reader_history`], so a member reading a channel through a role
/// never rests on what a seed happens to draw.
#[test]
fn roles_fold_order_independently_and_extend_exactly_over_random_histories() {
    let cast = cast();
    let mut saw_role = false;
    let mut saw_effective_assignment = false;
    let mut saw_member_role = false;
    let mut saw_admin = false;
    let mut saw_recorded_role_loss = false;
    let mut saw_role_access = false;
    let mut saw_open_channel = false;
    let mut saw_recorded_access_loss = false;
    let random = (1..=ROLE_SEEDS).map(|seed| {
        (
            seed,
            random_mixed_history(&cast, seed, true, true, false, false, false),
        )
    });
    let built = std::iter::once((ROLE_SEEDS + 1, role_reader_history(&cast)));
    for (seed, (room, history)) in random.chain(built) {
        let full = assert_folds_order_independently_and_extends_exactly(room, &history, seed);
        let state = full.state();
        saw_role |= state.roles().next().is_some();
        saw_effective_assignment |= history.iter().any(|operation| {
            matches!(
                decode_room_scoped_control_action(operation),
                Ok(DecodedRoomScopedControlAction::RoleAssigned(_))
            ) && state.is_effective(operation.unsigned.operation_id)
        });
        for account in [MEMBER, THIRD] {
            let roles = state.member_roles(account);
            saw_member_role |= !roles.is_empty();
            saw_admin |= state.is_admin(account);
            saw_role_access |= state.access_grants.iter().any(|(grant_id, grant)| {
                let RoomChannelAccessGrantee::Role { role_id } = grant.grantee else {
                    return false;
                };
                roles.contains(&role_id) && state.grant_live(*grant_id)
            });
        }
        saw_open_channel |= state
            .channels
            .keys()
            .any(|channel_id| !state.is_private(*channel_id));
        for operation in &history {
            let Ok(DecodedRoomScopedControlAction::RevocationCutoff(record)) =
                decode_room_scoped_control_action(operation)
            else {
                continue;
            };
            let recorded = state.is_effective(operation.unsigned.operation_id)
                && !state
                    .loss_incarnations(record.revocation_id, record.subject_account_id)
                    .is_empty();
            let revocation = state.admitted.get(&record.revocation_id);
            saw_recorded_role_loss |=
                recorded && revocation.is_some_and(|revocation| is_role_revocation(revocation));
            saw_recorded_access_loss |=
                recorded && revocation.is_some_and(|revocation| is_access_revocation(revocation));
        }
    }
    assert!(saw_role, "no seed left a role standing");
    assert!(
        saw_effective_assignment,
        "no seed admitted a role assignment with effect"
    );
    assert!(saw_member_role, "no seed left a member holding a role");
    assert!(saw_admin, "no seed left an Admin");
    assert!(
        saw_recorded_role_loss,
        "no seed recorded a role loss in a channel"
    );
    assert!(
        saw_role_access,
        "no seed left a member reading a channel through a role"
    );
    assert!(saw_open_channel, "no seed left a channel open to everyone");
    assert!(
        saw_recorded_access_loss,
        "no seed recorded an access revocation in a channel"
    );
}

/// The property ownership transfers rest on (ADR 0055 plan slice S38), over
/// random histories that mix them into every other governance and content
/// kind (see [`assert_folds_order_independently_and_extends_exactly`]): the
/// owner the fold ends with, and what every old and new owner authored, are
/// the same whatever order the history folds in. Some seed must admit a
/// transfer with effect, some seed must end with another owner than the
/// founder, and some seed must record a transfer in a channel.
#[test]
fn ownership_transfers_fold_order_independently_and_extend_exactly_over_random_histories() {
    let cast = cast();
    let mut saw_transfer = false;
    let mut saw_new_owner = false;
    let mut saw_recorded_transfer = false;
    for seed in 1..=OWNERSHIP_SEEDS {
        let (room, history) = random_mixed_history(&cast, seed, true, true, true, true, false);
        let full = assert_folds_order_independently_and_extends_exactly(room, &history, seed);
        let state = full.state();
        saw_new_owner |= state.owner_account_id() != Some(OWNER);
        for operation in &history {
            let operation_id = operation.unsigned.operation_id;
            saw_transfer |= state.transfers.contains_key(&operation_id);
            if let Ok(DecodedRoomScopedControlAction::RevocationCutoff(record)) =
                decode_room_scoped_control_action(operation)
            {
                saw_recorded_transfer |= state.is_effective(operation_id)
                    && state.transfers.contains_key(&record.revocation_id);
            }
        }
    }
    assert!(saw_transfer, "no seed admitted a transfer with effect");
    assert!(saw_new_owner, "no seed ended with another owner");
    assert!(
        saw_recorded_transfer,
        "no seed recorded a transfer in a channel"
    );
}

/// Statements state a tip with every lane cutoff (ADR 0055 plan slice
/// S46b): a chain keeps each tip its intersected statements state, so its
/// cutoff is the smallest, and a chain one of them leaves out keeps nothing.
#[test]
fn chain_cutoffs_keep_every_stated_tip_and_the_smallest_cutoff() {
    let id = |fill: u8| RoomOperationId::from_bytes([fill; 32]);
    let device = DeviceId::from_bytes([10; 32]);
    let lane = Some(id(14));
    let cutoff = |membership, author_seq, tip: u8| RoomScopedChainCutoff {
        writer_membership_operation_id: membership,
        device_id: device,
        device_generation: 1,
        author_seq,
        last_operation_id: id(tip),
    };
    let statement = |entries: Vec<RoomScopedChainCutoff>| {
        ScopedChainCutoffs::from_list(&BoundedVec::new(entries).unwrap())
    };
    let first = statement(vec![cutoff(None, 3, 31), cutoff(lane, 7, 32)]);
    assert_eq!(first.cutoff(None, device, 1), 3);
    assert_eq!(first.cutoff(lane, device, 1), 7);
    assert_eq!(
        first.tips(lane, device, 1).collect::<Vec<_>>(),
        vec![(7, id(32))]
    );
    assert_eq!(first.cutoff(lane, device, 2), 0);

    // A concurrent statement of the same loss keeps the lane on another tip
    // and leaves the authority chain out.
    let second = statement(vec![cutoff(lane, 5, 33)]);
    let intersected = first.intersect(&second);
    assert_eq!(intersected, second.intersect(&first));
    assert_eq!(intersected.cutoff(lane, device, 1), 5);
    assert_eq!(
        intersected.tips(lane, device, 1).collect::<Vec<_>>(),
        vec![(5, id(33)), (7, id(32))]
    );
    assert_eq!(intersected.cutoff(None, device, 1), 0);
    assert_eq!(intersected.tips(None, device, 1).count(), 0);
}

/// A forked lane chain (ADR 0055 plan slice S46b, design risk T18): from the
/// lowest position holding two stored operations on, an operation keeps its
/// effect only on a stored statement tip's predecessor path; below it, and
/// on a chain that never forked, every one keeps it.
#[test]
fn lane_forks_keep_only_a_stored_tip_path_from_the_fork_on() {
    let id = |fill: u8| RoomOperationId::from_bytes([fill; 32]);
    let tip = |fill: u8, cutoff: u64| StatementTip {
        loss_id: id(0x70),
        cutoff,
        tip: id(fill),
        stored: true,
    };
    let equivocation = Some(ScopedRejectReason::Equivocation);
    // 1 <- 2 <- 0x3a <- 0x4a, and a second branch 0x3b <- 0x4b off 2.
    let mut chain = LaneChainOperations::default();
    for (fill, author_seq, previous) in [
        (1, 1, None),
        (2, 2, Some(1)),
        (0x3a, 3, Some(2)),
        (0x4a, 4, Some(0x3a)),
        (0x3b, 3, Some(2)),
        (0x4b, 4, Some(0x3b)),
    ] {
        chain.insert(id(fill), author_seq, previous.map(id));
    }
    assert_eq!(chain.fork_floor(), Some(3));
    assert!(chain.contains(id(0x4b)));

    // Without a statement, both branches lose their effect from the fork on.
    let forks = chain.forks(&[]);
    assert_eq!(forks.floor(), Some(3));
    assert_eq!(forks.verdict(id(1), 1), None);
    assert_eq!(forks.verdict(id(2), 2), None);
    for (fill, author_seq) in [(0x3a, 3), (0x4a, 4), (0x3b, 3), (0x4b, 4)] {
        assert_eq!(forks.verdict(id(fill), author_seq), equivocation);
    }

    // A statement naming 0x4a keeps its path, and nothing of the other
    // branch.
    let forks = chain.forks(&[tip(0x4a, 4)]);
    assert_eq!(forks.verdict(id(0x3a), 3), None);
    assert_eq!(forks.verdict(id(0x4a), 4), None);
    assert_eq!(forks.verdict(id(0x3b), 3), equivocation);
    assert_eq!(forks.verdict(id(0x4b), 4), equivocation);

    // A tip at 0x3b keeps 0x3b alone, and a tip the chain does not store
    // keeps nothing.
    let forks = chain.forks(&[tip(0x3b, 3), tip(0x5c, 5)]);
    assert_eq!(forks.verdict(id(0x3b), 3), None);
    assert_eq!(forks.verdict(id(0x4b), 4), equivocation);
    assert_eq!(forks.verdict(id(0x3a), 3), equivocation);

    let mut straight = LaneChainOperations::default();
    straight.insert(id(1), 1, None);
    straight.insert(id(2), 2, Some(id(1)));
    assert_eq!(straight.fork_floor(), None);
    let forks = straight.forks(&[]);
    assert_eq!(forks.floor(), None);
    assert_eq!(forks.verdict(id(2), 2), None);
}

/// Design test 5 (ADR 0055 plan slice S46b) for one history, against any
/// [`GovernanceView`]: every lane chain's profile equals judging each of its
/// positions alone, up to one past its last signed one, under the anchors
/// `fold`, the history's fold, reads for it. A segment's
/// verdicts are the `Reach` judgment of every position it holds, a position
/// `Reach` admits waits at most in the `Kept` judgment, and a position is
/// shown exactly where `Kept` admits it and no statement's tip at or above it
/// is missing. Returns whether some profile has more than one segment.
fn assert_profile_equals_per_op_judgment<G: GovernanceView>(
    view: &G,
    fold: &ScopedSpaceState,
    history: &[SignedRoomScopedOperation],
    seed: u64,
) -> bool {
    let stored: BTreeSet<RoomOperationId> = history
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    let mut chains: BTreeMap<LaneChainId, u64> = BTreeMap::new();
    for position in history.iter().filter_map(LanePosition::of) {
        let last = chains.entry(position.chain).or_default();
        *last = (*last).max(position.author_seq);
    }
    let mut split = false;
    for (chain, last) in chains {
        let anchors = fold.chain_anchors(&chain);
        let profile = lane_profile(view, chain, &anchors, |operation_id| {
            stored.contains(&operation_id)
        });
        split |= profile.segments.len() > 1;
        for author_seq in 1..=last + 1 {
            let segment = profile.at(author_seq);
            let position = chain.at(author_seq);
            let reach = lane_standing_at(view, &anchors, &position, StatementReading::Reach);
            let kept = lane_standing_at(view, &anchors, &position, StatementReading::Kept);
            let tip_missing = profile
                .tips
                .iter()
                .any(|tip| !tip.stored && author_seq <= tip.cutoff);
            for need in ContentNeed::ALL {
                let context = format!("seed {seed}: {chain:?} at {author_seq}, {need:?}");
                let expected = match reach.verdict(need) {
                    ScopedAuthorization::Admit => LaneVerdict::Admit,
                    ScopedAuthorization::NoEffect(reason) | ScopedAuthorization::Reject(reason) => {
                        LaneVerdict::NoEffect(*reason)
                    }
                    ScopedAuthorization::Pending { .. } => LaneVerdict::NoSource,
                };
                assert_eq!(segment.reach[need.index()], expected, "{context}");
                let kept_verdict = kept.verdict(need);
                if expected == LaneVerdict::Admit {
                    assert!(
                        matches!(
                            kept_verdict,
                            ScopedAuthorization::Admit | ScopedAuthorization::Pending { .. }
                        ),
                        "{context}: a position reach admits has no effect"
                    );
                }
                let shown = *kept_verdict == ScopedAuthorization::Admit && !tip_missing;
                assert_eq!(segment.shown(need), shown, "{context}");
            }
        }
    }
    split
}

/// Design test 5 over the fold (ADR 0055 plan slice S46b): over random
/// histories with every loss kind, each lane chain's profile equals judging
/// each position alone (see [`assert_profile_equals_per_op_judgment`]), and
/// every content operation the fold admits with effect is shown by its
/// chain's profile for what it needs. Some seed must split a profile.
#[test]
fn profile_equals_per_op_judgment() {
    let cast = cast();
    let mut saw_split_profile = false;
    let mut saw_effective_content = false;
    for seed in 1..=DEVICE_SEEDS {
        let (room, history) = random_mixed_history(&cast, seed, true, true, true, false, false);
        let state = reduce_scoped_space(room, &history).unwrap();
        saw_split_profile |= assert_profile_equals_per_op_judgment(&state, &state, &history, seed);
        for operation in &history {
            let (Some(position), Some(need)) =
                (LanePosition::of(operation), ContentNeed::of(operation))
            else {
                continue;
            };
            if !state.is_effective(operation.unsigned.operation_id) {
                continue;
            }
            saw_effective_content = true;
            // Under the anchors the fold judged it under: its own path's.
            let anchors = state
                .anchors_of(operation)
                .expect("a writer-lane operation");
            let profile = lane_profile(&state, position.chain, &anchors, |_| true);
            assert!(
                profile.at(position.author_seq).shown(need),
                "seed {seed}: {position:?} is effective but not shown for {need:?}"
            );
        }
    }
    assert!(saw_split_profile, "no seed split a lane profile");
    assert!(
        saw_effective_content,
        "no seed admitted content with effect"
    );
}

/// Content fingerprints (ADR 0055 plan slice S46b): of a history's first
/// half and the whole of it, a (channel, account) pair whose fingerprint
/// stayed the same gives each of its lane chains the same profile, so a
/// governance change that leaves a fingerprint alone re-judges nothing of
/// that pair. Some pair must change and some must stay.
#[test]
fn equal_content_fingerprints_give_equal_lane_profiles() {
    let cast = cast();
    let mut saw_changed = false;
    let mut saw_unchanged = false;
    for seed in 1..=DEVICE_SEEDS {
        let (room, history) = random_mixed_history(&cast, seed, true, true, true, false, false);
        let earlier = reduce_scoped_space(room, &history[..history.len() / 2]).unwrap();
        let later = reduce_scoped_space(room, &history).unwrap();
        let chains: BTreeSet<LaneChainId> = history.iter().filter_map(LaneChainId::of).collect();
        for chain in chains {
            let fingerprints = [&earlier, &later]
                .map(|state| content_fingerprint(state, chain.channel_id, chain.account_id));
            if fingerprints[0] != fingerprints[1] {
                saw_changed = true;
                continue;
            }
            saw_unchanged = true;
            // Anchors are lane content, re-judged by their own arrival: both
            // states are read under the same ones.
            let anchors = later.chain_anchors(&chain);
            let profiles =
                [&earlier, &later].map(|state| lane_profile(state, chain, &anchors, |_| true));
            assert_eq!(profiles[0], profiles[1], "seed {seed}: {chain:?}");
        }
    }
    assert!(saw_changed, "no seed changed a content fingerprint");
    assert!(saw_unchanged, "no seed kept a content fingerprint");
}

/// The subject-model evaluator's tests (ADR 0055 plan slice S46k), here to
/// reuse this module's history builders and the fold as their oracle.
#[path = "governance/tests.rs"]
mod subject_model;

/// HUNT-sync-3/4: a `FROM_GRANT` reader is shown content from its anchor's signed time less
/// `ALLOWED_CLOCK_SKEW_MS` on, and nothing below that floor; an anchor near the epoch floors
/// at zero.
#[test]
fn a_history_anchor_shows_from_its_skew_floor() {
    let skew = hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    let anchor = ScopedHistoryAnchor {
        created_at_ms: 10 * skew,
        operation_id: RoomOperationId::from_bytes([7; 32]),
    };
    let history = ScopedChannelHistory::FromAnchor(anchor);
    assert_eq!(anchor.floor_ms(), 9 * skew);
    assert!(history.shows(9 * skew));
    assert!(!history.shows(9 * skew - 1));
    assert!(ScopedChannelHistory::AllRetained.shows(0));
    let early = ScopedHistoryAnchor {
        created_at_ms: skew / 2,
        ..anchor
    };
    assert_eq!(early.floor_ms(), 0);
}
