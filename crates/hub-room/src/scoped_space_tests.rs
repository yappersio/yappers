//! Unit tests for the two-phase fold (ADR 0055 plan slice S30). The
//! integration tests in `tests/scoped_space.rs` cover what the public API
//! reaches; this module holds what needs the reducer's private state:
//! [`single_phase_reduction`], a copy of the single fixed point the two
//! phases replaced, and a property test proving both reach the same result
//! over random histories that mix governance and content -- and, for kicks,
//! bans, unbans, leaves and channel cutoff records (plan slice S31a), a
//! property test over random histories that mix those in too, and one more
//! that also mixes in roles and Admins (plan slice S33a). Fixtures follow
//! the integration tests' own.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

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
    channel_publication::{
        ChannelObjectPublication, ChannelPublicationKind, decode_scoped_channel_publication,
    },
    channel_tombstone::ChannelMessageTombstone,
    codec::encode_canonical_body,
    content::{
        CONTENT_AEAD_TAG_BYTES, CONTENT_CIPHER_SUITE, CONTENT_CONTAINER_PREFIX_BYTES,
        CONTENT_CONTAINER_VERSION, ContentDescriptorBinding, ContentKind, content_chunk_count,
    },
    fractional_index::OrderKey,
    ids::{
        AccountId, ChannelKeyEpochId, CiphertextBlobHash, DeviceId, EncryptionKeyId, ManifestId,
        RoomCategoryId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId,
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
        DecodedRoomScopedControlAction, RoomAdminAppointedAction, RoomAdminRemovedAction,
        RoomCategoryArchivedAction, RoomCategoryCreatedAction, RoomCategoryCreatedKind,
        RoomCategoryUpdatedAction, RoomChannelAccessGrantedAction, RoomChannelCreatedAction,
        RoomChannelCreatedKind, RoomChannelPlacementSetAction, RoomObservedUnbanAction,
        RoomPublicDenialCutoffAction, RoomRoleAssignedAction, RoomRoleDefinedAction,
        RoomRoleDeletedAction, RoomRoleUnassignedAction, RoomRoleUpdatedAction,
        RoomScopedChainCutoff, RoomScopedControlAction, RoomScopedDenialAction,
        RoomScopedDenialKind, RoomScopedGenesisIdBody, RoomScopedJoinPolicy, RoomScopedSpaceAvatar,
        RoomScopedSpaceAvatarKey, RoomSpaceAvatarSetAction, RoomSpaceCreatedAction,
        RoomSpaceCreatedKind, RoomSpaceJoinPolicySetAction, RoomTargetInviteAcceptanceAction,
        RoomTargetInviteAction, RoomTargetInviteCancellationAction,
        decode_room_scoped_control_action, default_room_target_invite_expiry,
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
    room_target_join::RoomTargetJoinRequestUnsigned,
    wire::{ContentKeyCiphertext, Ed25519Signature, HpkeEncapsulation, KeyWrapSuite, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};

use super::{
    ScopedAuthorization, ScopedSpaceReduction, ScopedSpaceState, apply_admitted_operation,
    authorize_scoped_operation, canonical_operation_order, extend_scoped_space, is_message_kind,
    reduce_scoped_space_extensible,
};

const OWNER: AccountId = AccountId::from_bytes([1; 32]);
const MEMBER: AccountId = AccountId::from_bytes([2; 32]);
const THIRD: AccountId = AccountId::from_bytes([4; 32]);
const OWNER_MANIFEST: ManifestId = ManifestId::from_bytes([11; 32]);
const MEMBER_MANIFEST: ManifestId = ManifestId::from_bytes([21; 32]);
const THIRD_MANIFEST: ManifestId = ManifestId::from_bytes([41; 32]);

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

/// The single fixed point [`super::fold_to_fixed_point`] ran before ADR 0055
/// plan slice S30 split it into two phases, kept only as the reference the
/// two phases must match while permissions only grow: every operation,
/// governance and content alike, evaluated in one canonical order, round
/// after round, then the same final rejection pass.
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
            let admissible = unadmitted.get(operation_id).is_some_and(|operation| {
                matches!(
                    authorize_scoped_operation(&state, operation),
                    ScopedAuthorization::Admit
                )
            });
            if !admissible {
                continue;
            }
            if let Some(operation) = unadmitted.remove(operation_id) {
                apply_admitted_operation(&mut state, operation);
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }

    for (operation_id, operation) in &unadmitted {
        if let ScopedAuthorization::Reject(reason) = authorize_scoped_operation(&state, operation) {
            state.rejected.insert(*operation_id, reason);
        }
    }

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
        version: WireVersion::new(),
        kind,
        commitment,
        original_create_operation_id,
        epoch_id,
    })
    .unwrap()
}

/// An `OPENED` of `author`'s own device lane in `writer`.
fn opened_payload(writer: RoomScopeIdBody, author: &Author, branch_nonce: [u8; 32]) -> Vec<u8> {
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
    })
    .unwrap()
}

fn tombstone_payload(message: ModelMessage) -> Vec<u8> {
    encode_canonical_body(&ChannelMessageTombstone {
        version: WireVersion::new(),
        message: message.identity,
        original_create_operation_id: message.create_operation_id,
    })
    .unwrap()
}

/// `grantor`'s sealed key for `epoch_id` to `target`'s device. Signature
/// and ciphertext bytes are fixed dummy values: the reducer checks only a
/// grant's shape and selectors.
fn sealed_grant(
    epoch_id: ChannelKeyEpochId,
    grantor: &Author,
    target: &Author,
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
                grantor_account_id: grantor.account,
                grantor_device_id: grantor.key.device_id(),
                grantor_device_generation: grantor.key.generation(),
                grantor_manifest_id: grantor.manifest,
                target_account_id: target.account,
                target_device_id: target.key.device_id(),
                target_device_generation: target.key.generation(),
                target_manifest_id: target.manifest,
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

/// One target invite a history issued to be admitted, and whether it is
/// still open as far as the history can tell.
#[derive(Clone, Copy)]
struct ModelInvite {
    operation_id: RoomOperationId,
    target: AccountId,
    open: bool,
}

/// One channel a history created to be admitted: the access grant it issued
/// each account there and every epoch it announced there to be admitted,
/// the channel's current one last (ADR 0055 plan slice S32).
struct ModelChannel {
    channel_id: RoomChannelId,
    grants: BTreeMap<AccountId, RoomOperationId>,
    epochs: Vec<ChannelKeyEpochIdBody>,
}

/// One category a history created to be admitted.
#[derive(Clone, Copy)]
struct ModelCategory {
    category_id: RoomCategoryId,
    archived: bool,
}

/// One message create a later step can edit or delete.
#[derive(Clone, Copy)]
struct ModelMessage {
    create_operation_id: RoomOperationId,
    identity: RoomScopedMessageIdBody,
}

/// One kick, ban or leave a history authored to be admitted.
#[derive(Clone, Copy)]
struct ModelDenial {
    operation_id: RoomOperationId,
    kind: RoomScopedDenialKind,
    subject: AccountId,
}

/// One role a history defined to be admitted, and whether it authored the
/// role's deletion to be admitted since.
#[derive(Clone, Copy)]
struct ModelRole {
    role_id: RoomOperationId,
    deleted: bool,
}

/// One role assignment -- or, for no role, Admin appointment -- a history
/// authored to be admitted and has not authored the removal of yet.
#[derive(Clone, Copy)]
struct ModelRoleGrant {
    operation_id: RoomOperationId,
    role_id: Option<RoomOperationId>,
}

/// Authors one random history, keeping what it issued and which of it the
/// reducer should admit. That guess only steers what later steps build on:
/// a wrong one, such as a race canonical order settles the other way,
/// merely leaves more operations pending or rejected, and the property
/// holds for those just the same.
struct HistoryBuilder<'a> {
    cast: &'a [Author],
    rng: SplitMix64,
    seed: u64,
    step: usize,
    room: RoomId,
    /// Whether steps also kick, ban, unban, leave and write channel cutoff
    /// records (ADR 0055 plan slice S31a).
    denials: bool,
    /// Whether steps also define, update, delete, assign and unassign roles
    /// and appoint and remove Admins (ADR 0055 plan slice S33a); a history
    /// with roles has denials too.
    roles: bool,
    /// Each device's chain head in each scope: its `author_seq` and id.
    chains: BTreeMap<(RoomScopeId, usize), (u64, RoomOperationId)>,
    /// Each scope's heads among the operations authored to be admitted.
    heads: BTreeMap<RoomScopeId, BTreeSet<RoomOperationId>>,
    operations: Vec<SignedRoomScopedOperation>,
    memberships: BTreeMap<AccountId, RoomOperationId>,
    invites: Vec<ModelInvite>,
    channels: Vec<ModelChannel>,
    categories: Vec<ModelCategory>,
    messages: Vec<ModelMessage>,
    /// Every denial authored to be admitted, and the bans among them no
    /// unban lifted yet.
    denied: Vec<ModelDenial>,
    bans: Vec<ModelDenial>,
    /// The access grants of incarnations a denial ended, whose lanes keep
    /// writing -- into their cut.
    retired: Vec<(RoomChannelId, AccountId, RoomOperationId)>,
    defined_roles: Vec<ModelRole>,
    role_grants: Vec<ModelRoleGrant>,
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

    /// The device authoring a governance step and whether it may: one of
    /// OWNER's two four times in five, else one of MEMBER's or THIRD's,
    /// whose governance the history takes as refused (see [`cast`]).
    fn governor(&mut self) -> (usize, bool) {
        if self.rng.below(5) == 0 {
            (2 + self.rng.below(3), false)
        } else {
            (self.rng.below(2), true)
        }
    }

    fn space_draft(&self, control: &RoomScopedControlAction) -> Draft {
        Draft {
            scope: space_scope(self.room),
            authority: space_authority(self.room),
            kind: RoomOperationKind::GOVERNANCE,
            payload: encode_canonical_body(control).unwrap(),
            parents: Vec::new(),
            name_heads: true,
        }
    }

    fn channel_draft(&self, channel: RoomChannelId, control: &RoomScopedControlAction) -> Draft {
        Draft {
            scope: channel_scope(self.room, channel),
            authority: channel_grant_authority(self.room, channel),
            kind: RoomOperationKind::GOVERNANCE,
            payload: encode_canonical_body(control).unwrap(),
            parents: Vec::new(),
            name_heads: true,
        }
    }

    /// Signs `draft` as `author`'s next operation in its scope and adds it to
    /// the history. `admissible` is whether the history authored it to be
    /// admitted: only such an operation becomes a head later operations
    /// name, and a refused one continues its device's chain only one time in
    /// four -- otherwise the device forks from its last operation rather
    /// than leave everything after it pending.
    fn sign(&mut self, author: usize, draft: Draft, admissible: bool) -> RoomOperationId {
        let scope_id = derive_room_scope_id(&draft.scope).unwrap();
        let (author_seq, previous) = match self.chains.get(&(scope_id, author)) {
            Some((author_seq, operation_id)) => (author_seq + 1, Some(*operation_id)),
            None => (1, None),
        };
        let mut parents = draft.parents;
        if draft.name_heads && self.rng.below(2) == 0 {
            parents.extend(self.heads.get(&scope_id).into_iter().flatten().copied());
        }
        parents.retain(|parent| Some(*parent) != previous);
        parents.sort_unstable();
        parents.dedup();
        let cast = self.cast;
        let signer = &cast[author];
        let body = RoomScopedOperationIdBody {
            version: WireVersion::new(),
            scope: draft.scope,
            author_account_id: signer.account,
            author_device_id: signer.key.device_id(),
            author_device_generation: signer.key.generation(),
            author_manifest_id: signer.manifest,
            author_seq,
            previous_operation_id: previous,
            causal_parents: BoundedVec::new(parents.clone()).unwrap(),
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
        if admissible || self.rng.below(4) == 0 {
            self.chains
                .insert((scope_id, author), (author_seq, operation_id));
        }
        if admissible {
            let heads = self.heads.entry(scope_id).or_default();
            heads.retain(|head| Some(*head) != previous && !parents.contains(head));
            heads.insert(operation_id);
        }
        // A refused operation repeated from the same fork point on the same
        // clock tick is byte-identical to the first; keep one copy.
        if !self
            .operations
            .iter()
            .any(|earlier| earlier.unsigned.operation_id == operation_id)
        {
            self.operations.push(operation);
        }
        operation_id
    }

    /// One random step. A history with denials also kicks, bans, unbans and
    /// leaves, and writes channel cutoff records twice as often as each; one
    /// with roles also defines, updates and deletes roles, assigns them twice
    /// as often, unassigns them, and appoints and removes Admins.
    fn random_step(&mut self) {
        let kinds = if self.roles {
            38
        } else if self.denials {
            30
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
            24 => self.kick(),
            25 => self.ban(),
            26 => self.unban(),
            27 => self.leave(),
            28 | 29 => self.record_cutoffs(),
            30 => self.define_role(),
            31 => self.update_role(),
            32 => self.delete_role(),
            33 | 34 => self.assign_role(),
            35 => self.unassign_role(),
            36 => self.appoint_admin(),
            37 => self.remove_admin(),
            _ => self.write_content(),
        }
    }

    fn invite(&mut self) {
        let (author, admissible) = self.governor();
        let target = [MEMBER, THIRD][self.rng.below(2)];
        let action = RoomTargetInviteAction {
            version: WireVersion::new(),
            target_account_id: target,
            invite_nonce: self.nonce(),
            expires_at_ms: default_room_target_invite_expiry(self.clock()).unwrap(),
        };
        let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
        let draft = self.space_draft(&control);
        let operation_id = self.sign(author, draft, admissible);
        if admissible {
            self.invites.push(ModelInvite {
                operation_id,
                target,
                open: true,
            });
        }
    }

    /// Accepts an invite from one of its target's devices, naming the invite
    /// as a causal parent; accepting an invite already accepted or cancelled
    /// is refused.
    fn accept(&mut self) {
        if self.invites.is_empty() {
            self.invite();
            return;
        }
        let index = self.rng.below(self.invites.len());
        let invite = self.invites[index];
        let devices = self.devices_of(invite.target);
        let author = devices[self.rng.below(devices.len())];
        let cast = self.cast;
        let requester = &cast[author];
        let request = requester
            .key
            .sign_room_target_join_request(RoomTargetJoinRequestUnsigned {
                version: WireVersion::new(),
                room_id: self.room,
                invite_operation_id: invite.operation_id,
                requester_account_id: invite.target,
                requester_device_id: requester.key.device_id(),
                requester_device_generation: requester.key.generation(),
                requester_manifest_id: requester.manifest,
                request_nonce: self.nonce(),
                requested_at_ms: self.clock(),
            })
            .unwrap();
        let action = RoomTargetInviteAcceptanceAction {
            version: WireVersion::new(),
            invite_operation_id: invite.operation_id,
            target_account_id: invite.target,
            request,
        };
        let control = RoomScopedControlAction::target_invite_accepted(&action).unwrap();
        let mut draft = self.space_draft(&control);
        draft.parents.push(invite.operation_id);
        let operation_id = self.sign(author, draft, invite.open);
        if invite.open {
            self.invites[index].open = false;
            self.memberships.insert(invite.target, operation_id);
        }
    }

    fn cancel_invite(&mut self) {
        if self.invites.is_empty() {
            self.invite();
            return;
        }
        let index = self.rng.below(self.invites.len());
        let invite = self.invites[index];
        let (author, privileged) = self.governor();
        let admissible = privileged && invite.open;
        let action = RoomTargetInviteCancellationAction {
            version: WireVersion::new(),
            invite_operation_id: invite.operation_id,
        };
        let control = RoomScopedControlAction::target_invite_cancelled(&action).unwrap();
        let draft = self.space_draft(&control);
        self.sign(author, draft, admissible);
        if admissible {
            self.invites[index].open = false;
        }
    }

    fn create_channel(&mut self) {
        let (author, admissible) = self.governor();
        let channel = RoomChannelIdBody {
            version: WireVersion::new(),
            room_id: self.room,
            nonce: self.nonce(),
        };
        let channel_id = derive_room_channel_id(&channel).unwrap();
        let action = RoomChannelCreatedAction {
            version: WireVersion::new(),
            kind: RoomChannelCreatedKind::GENESIS,
            channel,
            name: RoomChannelName::new("general".to_string()).unwrap(),
        };
        let control = RoomScopedControlAction::channel_created(&action).unwrap();
        // A channel's founding operation names no dependency and carries no
        // channel proof yet.
        let draft = Draft {
            scope: channel_scope(self.room, channel_id),
            authority: space_authority(self.room),
            kind: RoomOperationKind::GOVERNANCE,
            payload: encode_canonical_body(&control).unwrap(),
            parents: Vec::new(),
            name_heads: false,
        };
        self.sign(author, draft, admissible);
        if admissible {
            // Authoring announces a channel's first epoch right after
            // creating it.
            let epoch = self.sign_epoch(author, channel_id, None, true);
            self.channels.push(ModelChannel {
                channel_id,
                grants: BTreeMap::new(),
                epochs: vec![epoch],
            });
        }
    }

    /// Grants an account access to a channel under the membership the
    /// history last gave it; a second grant for the same account is refused.
    fn grant_access(&mut self) {
        if self.channels.is_empty() {
            self.create_channel();
            return;
        }
        let subject = [OWNER, MEMBER, THIRD][self.rng.below(3)];
        let Some(membership) = self.memberships.get(&subject).copied() else {
            self.accept();
            return;
        };
        let index = self.rng.below(self.channels.len());
        let (author, privileged) = self.governor();
        let channel_id = self.channels[index].channel_id;
        let admissible = privileged && !self.channels[index].grants.contains_key(&subject);
        let action = RoomChannelAccessGrantedAction {
            version: WireVersion::new(),
            subject_account_id: subject,
            subject_membership_operation_id: membership,
            history: RoomHistoryEntitlement::ALL_RETAINED,
        };
        let control = RoomScopedControlAction::channel_access_granted(&action).unwrap();
        let draft = self.channel_draft(channel_id, &control);
        let operation_id = self.sign(author, draft, admissible);
        if admissible {
            self.channels[index].grants.insert(subject, operation_id);
        }
    }

    /// Rotates a channel's epoch, naming its current one; a quarter of the
    /// announcements claim the first epoch again instead, which is refused.
    fn announce_epoch(&mut self) {
        if self.channels.is_empty() {
            self.create_channel();
            return;
        }
        let index = self.rng.below(self.channels.len());
        let (author, privileged) = self.governor();
        let channel_id = self.channels[index].channel_id;
        let stale = self.rng.below(4) == 0;
        let previous = self.channels[index]
            .epochs
            .last()
            .copied()
            .filter(|_| !stale);
        let admissible = privileged && !stale;
        let epoch = self.sign_epoch(author, channel_id, previous, admissible);
        if admissible {
            self.channels[index].epochs.push(epoch);
        }
    }

    /// Signs `author`'s announcement of `channel_id`'s epoch after
    /// `previous`, or of its first one, and returns the epoch's body.
    fn sign_epoch(
        &mut self,
        author: usize,
        channel_id: RoomChannelId,
        previous: Option<ChannelKeyEpochIdBody>,
        admissible: bool,
    ) -> ChannelKeyEpochIdBody {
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
        };
        let control = RoomScopedControlAction::channel_key_epoch(&action).unwrap();
        let draft = self.channel_draft(channel_id, &control);
        self.sign(author, draft, admissible);
        epoch
    }

    /// Seals one of a channel's epoch keys -- its current one or, since ADR
    /// 0055 plan slice S32, an earlier one it keeps -- to a random nonempty
    /// subset of the devices whose account the history granted access there.
    fn seal_epoch_keys(&mut self) {
        let sealable: Vec<usize> = self
            .channels
            .iter()
            .enumerate()
            .filter(|(_, channel)| !channel.grants.is_empty())
            .map(|(index, _)| index)
            .collect();
        if sealable.is_empty() {
            self.announce_epoch();
            return;
        }
        let index = sealable[self.rng.below(sealable.len())];
        let (author, admissible) = self.governor();
        let cast = self.cast;
        let channel_id = self.channels[index].channel_id;
        let epochs = &self.channels[index].epochs;
        let epoch = epochs[self.rng.below(epochs.len())];
        let epoch_id = derive_channel_key_epoch_id(&epoch).unwrap();
        let access_grants = &self.channels[index].grants;
        let mut grants = Vec::new();
        for target in cast {
            let Some(access_grant) = access_grants.get(&target.account) else {
                continue;
            };
            if grants.is_empty() || self.rng.below(2) == 0 {
                grants.push(sealed_grant(
                    epoch_id,
                    &cast[author],
                    target,
                    *access_grant,
                    self.step as u64,
                ));
            }
        }
        grants.sort_by_key(|grant| grant.unsigned.aad.target_device_id);
        let action = ChannelKeyEpochSealedAction {
            version: WireVersion::new(),
            epoch_id,
            grants: BoundedVec::new(grants).unwrap(),
        };
        let control = RoomScopedControlAction::channel_key_epoch_sealed(&action).unwrap();
        let draft = self.channel_draft(channel_id, &control);
        self.sign(author, draft, admissible);
    }

    fn create_category(&mut self) {
        let (author, admissible) = self.governor();
        let category = RoomCategoryIdBody {
            version: WireVersion::new(),
            room_id: self.room,
            nonce: self.nonce(),
        };
        let category_id = derive_room_category_id(&category).unwrap();
        let action = RoomCategoryCreatedAction {
            version: WireVersion::new(),
            kind: RoomCategoryCreatedKind::GENESIS,
            category,
            name: RoomChannelName::new("Lobby".to_string()).unwrap(),
            order_key: OrderKey::first(),
        };
        let control = RoomScopedControlAction::category_created(&action).unwrap();
        let draft = self.space_draft(&control);
        self.sign(author, draft, admissible);
        if admissible {
            self.categories.push(ModelCategory {
                category_id,
                archived: false,
            });
        }
    }

    fn update_category(&mut self) {
        if self.categories.is_empty() {
            self.create_category();
            return;
        }
        let index = self.rng.below(self.categories.len());
        let category_id = self.categories[index].category_id;
        let (author, admissible) = self.governor();
        let name = RoomChannelName::new(format!("Renamed {}", self.step)).unwrap();
        let action = RoomCategoryUpdatedAction {
            version: WireVersion::new(),
            category_id,
            name: Some(name),
            order_key: None,
        };
        let control = RoomScopedControlAction::category_updated(&action).unwrap();
        let draft = self.space_draft(&control);
        self.sign(author, draft, admissible);
    }

    /// Archives a category; archiving one already archived is refused.
    fn archive_category(&mut self) {
        if self.categories.is_empty() {
            self.create_category();
            return;
        }
        let index = self.rng.below(self.categories.len());
        let category = self.categories[index];
        let (author, privileged) = self.governor();
        let admissible = privileged && !category.archived;
        let action = RoomCategoryArchivedAction {
            version: WireVersion::new(),
            category_id: category.category_id,
        };
        let control = RoomScopedControlAction::category_archived(&action).unwrap();
        let draft = self.space_draft(&control);
        self.sign(author, draft, admissible);
        if admissible {
            self.categories[index].archived = true;
        }
    }

    fn place_channel(&mut self) {
        if self.channels.is_empty() {
            self.create_channel();
            return;
        }
        let index = self.rng.below(self.channels.len());
        let channel_id = self.channels[index].channel_id;
        let category_id = if self.categories.is_empty() || self.rng.below(3) == 0 {
            None
        } else {
            let category = self.rng.below(self.categories.len());
            Some(self.categories[category].category_id)
        };
        let (author, admissible) = self.governor();
        let action = RoomChannelPlacementSetAction {
            version: WireVersion::new(),
            category_id,
            order_key: OrderKey::first(),
        };
        let control = RoomScopedControlAction::channel_placement_set(&action).unwrap();
        let draft = self.channel_draft(channel_id, &control);
        self.sign(author, draft, admissible);
    }

    fn set_avatar(&mut self) {
        let (author, admissible) = self.governor();
        let fill = 1 + (self.step % 250) as u8;
        let avatar = (self.rng.below(4) != 0).then(|| space_avatar_fixture(fill, 64));
        let action = RoomSpaceAvatarSetAction {
            version: WireVersion::new(),
            avatar,
        };
        let control = RoomScopedControlAction::space_avatar_set(&action).unwrap();
        let draft = self.space_draft(&control);
        self.sign(author, draft, admissible);
    }

    fn set_join_policy(&mut self) {
        let (author, admissible) = self.governor();
        let policy = [
            RoomScopedJoinPolicy::INVITE_ONLY,
            RoomScopedJoinPolicy::APPROVAL,
            RoomScopedJoinPolicy::OPEN,
        ][self.rng.below(3)];
        let action = RoomSpaceJoinPolicySetAction {
            version: WireVersion::new(),
            policy,
        };
        let control = RoomScopedControlAction::space_join_policy_set(&action).unwrap();
        let draft = self.space_draft(&control);
        self.sign(author, draft, admissible);
    }

    /// The epoch a content step's publication binds, and whether the history
    /// takes it as admissible (ADR 0055 plan slice S32): mostly its
    /// channel's current epoch, one time in eight any epoch the channel
    /// keeps, and one time in eight each another channel's current epoch or
    /// one no step announced, which are rejected or left pending.
    fn bound_epoch(&mut self, channel_id: RoomChannelId) -> (ChannelKeyEpochId, bool) {
        let never_announced = (ChannelKeyEpochId::from_bytes(self.nonce()), false);
        let Some(channel) = self
            .channels
            .iter()
            .find(|channel| channel.channel_id == channel_id)
        else {
            return never_announced;
        };
        let epochs = &channel.epochs;
        let epoch = match self.rng.below(8) {
            0 => return never_announced,
            1 => {
                let foreign = self
                    .channels
                    .iter()
                    .find(|other| other.channel_id != channel_id)
                    .and_then(|other| other.epochs.last());
                return match foreign {
                    Some(epoch) => (derive_channel_key_epoch_id(epoch).unwrap(), false),
                    None => never_announced,
                };
            }
            2 => epochs[self.rng.below(epochs.len())],
            _ => epochs[epochs.len() - 1],
        };
        (derive_channel_key_epoch_id(&epoch).unwrap(), true)
    }

    /// One content operation by a device of an account the history granted
    /// access to a channel, in that account's writer lane there: a lane
    /// open, a message, an attachment, an edit of one of the account's own
    /// messages, a tombstone for any message in the channel (refused unless
    /// the account wrote it or is OWNER), or an edit claiming the editing
    /// account as the message's author (refused unless it is). Once a
    /// denial retired an access grant, a third of these steps write under
    /// one of those instead, however the denial's records cut its lanes. A
    /// publication binds the epoch [`HistoryBuilder::bound_epoch`] picks.
    fn write_content(&mut self) {
        let lanes: Vec<(RoomChannelId, AccountId, RoomOperationId)> = self
            .channels
            .iter()
            .flat_map(|channel| {
                channel
                    .grants
                    .iter()
                    .map(move |(account, grant)| (channel.channel_id, *account, *grant))
            })
            .collect();
        let retired = !self.retired.is_empty() && self.rng.below(3) == 0;
        if lanes.is_empty() && !retired {
            self.grant_access();
            return;
        }
        let (channel_id, account, grant) = if retired {
            self.retired[self.rng.below(self.retired.len())]
        } else {
            lanes[self.rng.below(lanes.len())]
        };
        let devices = self.devices_of(account);
        let author = devices[self.rng.below(devices.len())];
        let in_channel: Vec<ModelMessage> = self
            .messages
            .iter()
            .filter(|message| message.identity.channel_id == channel_id)
            .copied()
            .collect();
        let own: Vec<ModelMessage> = in_channel
            .iter()
            .filter(|message| message.identity.author_account_id == account)
            .copied()
            .collect();
        let cast = self.cast;
        let writer = writer_scope(self.room, channel_id, account, grant);
        let nonce = self.nonce();
        let (epoch_id, bound) = self.bound_epoch(channel_id);
        let mut created = None;
        let (kind, payload, admissible) = match self.rng.below(8) {
            0 => (
                RoomOperationKind::WRITER_LANE_CONTROL,
                opened_payload(writer, &cast[author], nonce),
                true,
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
                bound,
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
                    bound,
                )
            }
            4 | 5 if !in_channel.is_empty() => {
                let target = in_channel[self.rng.below(in_channel.len())];
                (
                    RoomOperationKind::MODERATION,
                    tombstone_payload(target),
                    account == OWNER || target.identity.author_account_id == account,
                )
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
                    bound && target.identity.author_account_id == account,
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
                // Only a create the history takes as admissible is one a
                // later step edits or deletes.
                created = bound.then_some(identity);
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
                    bound,
                )
            }
        };
        let draft = Draft {
            scope: writer,
            authority: writer_authority(self.room, channel_id, grant),
            kind,
            payload,
            parents: Vec::new(),
            name_heads: false,
        };
        let create_operation_id = self.sign(author, draft, admissible);
        if let Some(identity) = created {
            self.messages.push(ModelMessage {
                create_operation_id,
                identity,
            });
        }
    }

    /// Kicks MEMBER or THIRD out of the incarnation the history last gave
    /// it, or one time in six tries to kick OWNER, which is refused.
    fn kick(&mut self) {
        let subject = if self.rng.below(6) == 0 {
            OWNER
        } else {
            [MEMBER, THIRD][self.rng.below(2)]
        };
        let Some(membership) = self.memberships.get(&subject).copied() else {
            self.accept();
            return;
        };
        let (author, privileged) = self.governor();
        self.deny(
            author,
            RoomScopedDenialKind::GRANT_REVOKED,
            subject,
            Some(membership),
            privileged && subject != OWNER,
        );
    }

    /// Bans MEMBER or THIRD, whether it is a member or not.
    fn ban(&mut self) {
        let subject = [MEMBER, THIRD][self.rng.below(2)];
        let (author, admissible) = self.governor();
        self.deny(
            author,
            RoomScopedDenialKind::ACCOUNT_BANNED,
            subject,
            None,
            admissible,
        );
    }

    /// One of MEMBER's or THIRD's devices leaves the incarnation the
    /// history last gave its account.
    fn leave(&mut self) {
        let subject = [MEMBER, THIRD][self.rng.below(2)];
        let Some(membership) = self.memberships.get(&subject).copied() else {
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
            true,
        );
    }

    /// Signs `author`'s Space-scope denial of `subject`, naming the
    /// incarnation it ends, if any, and half the time the scope's heads,
    /// with the subject's Space chains cut as [`HistoryBuilder::cut_chains`]
    /// cuts them. One the history authored to be admitted ends the
    /// subject's membership and retires its access grants.
    fn deny(
        &mut self,
        author: usize,
        kind: RoomScopedDenialKind,
        subject: AccountId,
        membership: Option<RoomOperationId>,
        admissible: bool,
    ) {
        let scope = space_scope(self.room);
        let mut parents: Vec<RoomOperationId> = membership.into_iter().collect();
        if self.rng.below(2) == 0 {
            parents.extend(self.heads_in(scope));
        }
        let (cutoffs, below) = self.cut_chains(author, scope, &parents, subject);
        let action = RoomScopedDenialAction {
            version: WireVersion::new(),
            kind,
            subject_account_id: subject,
            grant_operation_id: membership,
            cutoffs: BoundedVec::new(cutoffs).unwrap(),
        };
        let control = RoomScopedControlAction::denial(&action).unwrap();
        let mut draft = self.space_draft(&control);
        draft.parents = parents;
        draft.name_heads = false;
        let admissible = admissible && !below;
        let operation_id = self.sign(author, draft, admissible);
        if !admissible {
            return;
        }
        let denial = ModelDenial {
            operation_id,
            kind,
            subject,
        };
        self.denied.push(denial);
        if kind == RoomScopedDenialKind::ACCOUNT_BANNED {
            self.bans.push(denial);
        }
        self.memberships.remove(&subject);
        for channel in &mut self.channels {
            if let Some(grant) = channel.grants.remove(&subject) {
                self.retired.push((channel.channel_id, subject, grant));
            }
        }
    }

    /// Lifts a random nonempty subset of one account's bans no unban lifted
    /// yet, naming them as causal parents -- or, one time in six, not
    /// naming them, which is refused unless its causal past holds them
    /// anyway.
    fn unban(&mut self) {
        if self.bans.is_empty() {
            self.ban();
            return;
        }
        let index = self.rng.below(self.bans.len());
        let subject = self.bans[index].subject;
        let mut observed = Vec::new();
        for ban in &self.bans {
            if ban.subject == subject && (observed.is_empty() || self.rng.below(2) == 0) {
                observed.push(ban.operation_id);
            }
        }
        observed.sort_unstable();
        let (author, privileged) = self.governor();
        let covered = self.rng.below(6) != 0;
        let action = RoomObservedUnbanAction {
            version: WireVersion::new(),
            subject_account_id: subject,
            observed_ban_ids: BoundedVec::new(observed.clone()).unwrap(),
        };
        let control = RoomScopedControlAction::observed_unban(&action).unwrap();
        let mut draft = self.space_draft(&control);
        if covered {
            draft.parents.clone_from(&observed);
        }
        let admissible = privileged && covered;
        self.sign(author, draft, admissible);
        if admissible {
            self.bans
                .retain(|ban| !observed.contains(&ban.operation_id));
        }
    }

    /// A channel's cutoff record for a denial the history authored, in a
    /// channel where the subject has lanes if there is one, by one of
    /// OWNER's devices -- or, for a leave, half the time by the leaver
    /// itself: the subject's channel-authority chains there, cut as
    /// [`HistoryBuilder::cut_chains`] cuts them, and each of its writer
    /// lanes there, cut anywhere up to the last position the history
    /// authored in it.
    fn record_cutoffs(&mut self) {
        if self.denied.is_empty() || self.channels.is_empty() {
            self.kick();
            return;
        }
        let denial = self.denied[self.rng.below(self.denied.len())];
        let with_lanes: Vec<RoomChannelId> = self
            .channels
            .iter()
            .map(|channel| channel.channel_id)
            .filter(|channel_id| !self.grants_of(*channel_id, denial.subject).is_empty())
            .collect();
        let channel_id = if with_lanes.is_empty() {
            let index = self.rng.below(self.channels.len());
            self.channels[index].channel_id
        } else {
            with_lanes[self.rng.below(with_lanes.len())]
        };
        let leave = denial.kind == RoomScopedDenialKind::MEMBER_LEFT;
        let (author, privileged) = if leave && self.rng.below(2) == 0 {
            let devices = self.devices_of(denial.subject);
            (devices[self.rng.below(devices.len())], true)
        } else {
            self.governor()
        };
        let scope = channel_scope(self.room, channel_id);
        let mut parents = vec![denial.operation_id];
        if self.rng.below(2) == 0 {
            parents.extend(self.heads_in(scope));
        }
        let (mut cutoffs, below) = self.cut_chains(author, scope, &parents, denial.subject);
        let cast = self.cast;
        for grant in self.grants_of(channel_id, denial.subject) {
            let writer = writer_scope(self.room, channel_id, denial.subject, grant);
            let writer_id = derive_room_scope_id(&writer).unwrap();
            for device in self.devices_of(denial.subject) {
                let authored = self
                    .chains
                    .get(&(writer_id, device))
                    .map_or(0, |(author_seq, _)| *author_seq);
                let author_seq = self.rng.below(authored as usize + 1) as u64;
                if author_seq > 0 {
                    cutoffs.push(RoomScopedChainCutoff {
                        writer_grant_operation_id: Some(grant),
                        device_id: cast[device].key.device_id(),
                        device_generation: cast[device].key.generation(),
                        author_seq,
                    });
                }
            }
        }
        cutoffs.sort_by_key(RoomScopedChainCutoff::chain);
        let action = RoomPublicDenialCutoffAction {
            version: WireVersion::new(),
            public_denial_id: denial.operation_id,
            subject_account_id: denial.subject,
            cutoffs: BoundedVec::new(cutoffs).unwrap(),
        };
        let control = RoomScopedControlAction::public_denial_cutoff(&action).unwrap();
        let mut draft = self.channel_draft(channel_id, &control);
        draft.parents = parents;
        draft.name_heads = false;
        self.sign(author, draft, privileged && !below);
    }

    /// A random mask of assignable bits.
    fn random_mask(&mut self) -> RoomPermissions {
        let bits = self.rng.next_u64() as u16 & RoomPermissions::ALL_ASSIGNABLE.bits();
        RoomPermissions::from_bits(bits).unwrap()
    }

    /// Defines a role with a random mask.
    fn define_role(&mut self) {
        let (author, admissible) = self.governor();
        let action = RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new(format!("Role {}", self.step)).unwrap(),
            permissions: self.random_mask(),
        };
        let control = RoomScopedControlAction::role_defined(&action).unwrap();
        let draft = self.space_draft(&control);
        let role_id = self.sign(author, draft, admissible);
        if admissible {
            self.defined_roles.push(ModelRole {
                role_id,
                deleted: false,
            });
        }
    }

    /// Renames a role and gives it a random mask, naming its definition.
    fn update_role(&mut self) {
        if self.defined_roles.is_empty() {
            self.define_role();
            return;
        }
        let index = self.rng.below(self.defined_roles.len());
        let role = self.defined_roles[index];
        let (author, privileged) = self.governor();
        let action = RoomRoleUpdatedAction {
            version: WireVersion::new(),
            role_id: role.role_id,
            name: RoomChannelName::new(format!("Role {}", self.step)).unwrap(),
            permissions: self.random_mask(),
        };
        let control = RoomScopedControlAction::role_updated(&action).unwrap();
        let mut draft = self.space_draft(&control);
        draft.parents.push(role.role_id);
        self.sign(author, draft, privileged && !role.deleted);
    }

    /// Deletes a role, naming its definition.
    fn delete_role(&mut self) {
        if self.defined_roles.is_empty() {
            self.define_role();
            return;
        }
        let index = self.rng.below(self.defined_roles.len());
        let role = self.defined_roles[index];
        let (author, privileged) = self.governor();
        let action = RoomRoleDeletedAction {
            version: WireVersion::new(),
            role_id: role.role_id,
        };
        let control = RoomScopedControlAction::role_deleted(&action).unwrap();
        let mut draft = self.space_draft(&control);
        draft.parents.push(role.role_id);
        let admissible = privileged && !role.deleted;
        self.sign(author, draft, admissible);
        if admissible {
            self.defined_roles[index].deleted = true;
        }
    }

    /// Assigns a role to MEMBER or THIRD under the incarnation the history
    /// last gave it -- or, one time in eight, to OWNER, which has no effect
    /// -- naming the role's definition and the incarnation.
    fn assign_role(&mut self) {
        if self.defined_roles.is_empty() {
            self.define_role();
            return;
        }
        let index = self.rng.below(self.defined_roles.len());
        let role = self.defined_roles[index];
        let subject = if self.rng.below(8) == 0 {
            OWNER
        } else {
            [MEMBER, THIRD][self.rng.below(2)]
        };
        let Some(membership) = self.memberships.get(&subject).copied() else {
            self.accept();
            return;
        };
        let (author, privileged) = self.governor();
        let action = RoomRoleAssignedAction {
            version: WireVersion::new(),
            role_id: role.role_id,
            subject_account_id: subject,
            subject_membership_operation_id: membership,
        };
        let control = RoomScopedControlAction::role_assigned(&action).unwrap();
        let mut draft = self.space_draft(&control);
        draft.parents.extend([role.role_id, membership]);
        let admissible = privileged && subject != OWNER && !role.deleted;
        let operation_id = self.sign(author, draft, admissible);
        if admissible {
            self.role_grants.push(ModelRoleGrant {
                operation_id,
                role_id: Some(role.role_id),
            });
        }
    }

    /// Unassigns one of the role assignments the history authored, naming
    /// it.
    fn unassign_role(&mut self) {
        let assignments: Vec<usize> = self
            .role_grants
            .iter()
            .enumerate()
            .filter(|(_, grant)| grant.role_id.is_some())
            .map(|(index, _)| index)
            .collect();
        if assignments.is_empty() {
            self.assign_role();
            return;
        }
        let index = assignments[self.rng.below(assignments.len())];
        let grant = self.role_grants[index];
        let (author, privileged) = self.governor();
        let action = RoomRoleUnassignedAction {
            version: WireVersion::new(),
            assignment_operation_id: grant.operation_id,
        };
        let control = RoomScopedControlAction::role_unassigned(&action).unwrap();
        let mut draft = self.space_draft(&control);
        draft.parents.push(grant.operation_id);
        self.sign(author, draft, privileged);
        if privileged {
            self.role_grants.remove(index);
        }
    }

    /// Appoints MEMBER or THIRD an Admin under the incarnation the history
    /// last gave it, naming the incarnation; only OWNER's appointment is
    /// admissible.
    fn appoint_admin(&mut self) {
        let subject = [MEMBER, THIRD][self.rng.below(2)];
        let Some(membership) = self.memberships.get(&subject).copied() else {
            self.accept();
            return;
        };
        let (author, owner) = self.governor();
        let action = RoomAdminAppointedAction {
            version: WireVersion::new(),
            subject_account_id: subject,
            subject_membership_operation_id: membership,
        };
        let control = RoomScopedControlAction::admin_appointed(&action).unwrap();
        let mut draft = self.space_draft(&control);
        draft.parents.push(membership);
        let operation_id = self.sign(author, draft, owner);
        if owner {
            self.role_grants.push(ModelRoleGrant {
                operation_id,
                role_id: None,
            });
        }
    }

    /// Removes one of the Admin appointments the history authored, naming
    /// it; only OWNER's removal is admissible.
    fn remove_admin(&mut self) {
        let appointments: Vec<usize> = self
            .role_grants
            .iter()
            .enumerate()
            .filter(|(_, grant)| grant.role_id.is_none())
            .map(|(index, _)| index)
            .collect();
        if appointments.is_empty() {
            self.appoint_admin();
            return;
        }
        let index = appointments[self.rng.below(appointments.len())];
        let grant = self.role_grants[index];
        let (author, owner) = self.governor();
        let action = RoomAdminRemovedAction {
            version: WireVersion::new(),
            appointment_operation_id: grant.operation_id,
        };
        let control = RoomScopedControlAction::admin_removed(&action).unwrap();
        let mut draft = self.space_draft(&control);
        draft.parents.push(grant.operation_id);
        self.sign(author, draft, owner);
        if owner {
            self.role_grants.remove(index);
        }
    }

    /// `subject`'s chain cutoffs in `scope` for the operation `author` is
    /// about to sign there naming `parents`, and whether one of them is cut
    /// below that operation's own causal past. Each of the subject's device
    /// chains is cut anywhere from the last position that causal past holds
    /// to the last one the history authored -- or, one time in eight where
    /// the causal past holds any of it, just below that, which is refused.
    fn cut_chains(
        &mut self,
        author: usize,
        scope: RoomScopeIdBody,
        parents: &[RoomOperationId],
        subject: AccountId,
    ) -> (Vec<RoomScopedChainCutoff>, bool) {
        let scope_id = derive_room_scope_id(&scope).unwrap();
        let mut roots = parents.to_vec();
        roots.extend(self.chains.get(&(scope_id, author)).map(|(_, head)| *head));
        let held = self.past_positions(&roots, subject, scope);
        let cast = self.cast;
        let mut cutoffs = Vec::new();
        let mut below = false;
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
                below = true;
            }
            if author_seq > 0 {
                cutoffs.push(RoomScopedChainCutoff {
                    writer_grant_operation_id: None,
                    device_id: chain.0,
                    device_generation: chain.1,
                    author_seq,
                });
            }
        }
        cutoffs.sort_by_key(RoomScopedChainCutoff::chain);
        (cutoffs, below)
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

    /// The heads of `scope` among the operations authored to be admitted.
    fn heads_in(&self, scope: RoomScopeIdBody) -> Vec<RoomOperationId> {
        let scope_id = derive_room_scope_id(&scope).unwrap();
        let heads = self.heads.get(&scope_id).into_iter().flatten();
        heads.copied().collect()
    }

    /// Every access grant the history issued `account` in `channel_id`,
    /// retired or current.
    fn grants_of(&self, channel_id: RoomChannelId, account: AccountId) -> Vec<RoomOperationId> {
        let mut grants = Vec::new();
        for (channel, holder, grant) in &self.retired {
            if *channel == channel_id && *holder == account {
                grants.push(*grant);
            }
        }
        for channel in &self.channels {
            if channel.channel_id == channel_id {
                grants.extend(channel.grants.get(&account).copied());
            }
        }
        grants
    }
}

/// The Space's genesis by OWNER's first device, then [`MIXED_STEPS`] random
/// steps, each authoring one operation: governance (invites, acceptances,
/// cancellations, channels, access grants, epoch announcements, sealed
/// keys, categories and their updates and archival, placements, the avatar,
/// the join policy) or content (lane opens, messages, attachments, edits,
/// tombstones), each continuing its author's own chain in its scope. No
/// governance operation names content as a dependency, and nothing is
/// older than what it depends on. Content ids are random, so content
/// routinely sorts before the governance it depends on.
///
/// With `denials`, steps also kick, ban, unban, leave and write channel
/// cutoff records, and members also hold invite and kick, so a denied
/// member's own governance and denials of a denial's author occur. With
/// `roles` as well, steps also define, update, delete, assign and unassign
/// roles with random masks and appoint and remove Admins, so members use
/// bits their roles give them, concurrently with those roles' revocations.
fn random_mixed_history(
    cast: &[Author],
    seed: u64,
    denials: bool,
    roles: bool,
) -> (RoomId, Vec<SignedRoomScopedOperation>) {
    let owner = &cast[0];
    let genesis = RoomScopedGenesisIdBody {
        version: WireVersion::new(),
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
        denials: denials || roles,
        roles,
        chains: BTreeMap::new(),
        heads: BTreeMap::new(),
        operations: Vec::new(),
        memberships: BTreeMap::new(),
        invites: Vec::new(),
        channels: Vec::new(),
        categories: Vec::new(),
        messages: Vec::new(),
        denied: Vec::new(),
        bans: Vec::new(),
        retired: Vec::new(),
        defined_roles: Vec::new(),
        role_grants: Vec::new(),
    };
    let mut member_bits = RoomPermissions::VIEW_CHANNEL.bits();
    member_bits |= RoomPermissions::SEND_MESSAGE.bits();
    if denials || roles {
        member_bits |= RoomPermissions::INVITE.bits() | RoomPermissions::KICK.bits();
    }
    let default_member_permissions = RoomPermissions::from_bits(member_bits).unwrap();
    let action = RoomSpaceCreatedAction {
        version: WireVersion::new(),
        kind: RoomSpaceCreatedKind::GENESIS,
        genesis,
        name: RoomName::new("Mixed Space".to_string()).unwrap(),
        default_member_permissions,
    };
    let control = RoomScopedControlAction::space_created(&action).unwrap();
    // The first operation in the Space scope: no head to name yet.
    let draft = builder.space_draft(&control);
    let genesis_operation_id = builder.sign(0, draft, true);
    builder.memberships.insert(OWNER, genesis_operation_id);
    for step in 1..=MIXED_STEPS {
        builder.step = step;
        builder.random_step();
    }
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
        let (room, history) = random_mixed_history(&cast, seed, false, false);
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
        // `None` (no access grant in the history) never sorts after anything.
        saw_content_before_its_grant |= history.iter().any(|operation| {
            let operation_id = operation.unsigned.operation_id;
            let grant = operation.unsigned.id_body.scope.authority_grant_id;
            is_message_kind(operation)
                && state.is_admitted(operation_id)
                && grant.and_then(|grant| position.get(&grant)) > position.get(&operation_id)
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

/// The property kicks, bans, unbans, leaves and channel cutoff records rest
/// on (ADR 0055 plan slice S31a, owner decision 28), over random histories
/// that mix them into every other governance and content kind (see
/// [`assert_folds_order_independently_and_extends_exactly`]).
#[test]
fn denials_fold_order_independently_and_extend_exactly_over_random_histories() {
    let cast = cast();
    let mut saw_denial = false;
    let mut saw_ineffective_governance = false;
    let mut saw_ineffective_content = false;
    let mut saw_pending_content = false;
    for seed in 1..=DENIAL_SEEDS {
        let (room, history) = random_mixed_history(&cast, seed, true, false);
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

/// The property roles and the Admin class rest on (ADR 0055 plan slice
/// S33a, owner decision 30), over random histories that also define,
/// update, delete, assign and unassign roles and appoint and remove Admins
/// beside every denial, governance and content kind (see
/// [`assert_folds_order_independently_and_extends_exactly`]): members use
/// what their roles give them concurrently with those roles' revocations,
/// and a role change never re-judges content.
///
/// Few of these histories keep a role assignment standing to the end: the
/// builder treats every governance operation a member authors as
/// unprivileged, while members hold `invite` and `kick` by default here, so
/// a cancellation or kick it expects to fail takes effect and what it
/// builds on the invite or membership after it stays pending. The
/// integration tests cover role semantics case by case; this one only
/// asks that some seed admits an assignment with effect.
#[test]
fn roles_fold_order_independently_and_extend_exactly_over_random_histories() {
    let cast = cast();
    let mut saw_role = false;
    let mut saw_effective_assignment = false;
    let mut saw_admin = false;
    for seed in 1..=ROLE_SEEDS {
        let (room, history) = random_mixed_history(&cast, seed, true, true);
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
            saw_admin |= state.is_admin(account);
        }
    }
    assert!(saw_role, "no seed left a role standing");
    assert!(
        saw_effective_assignment,
        "no seed admitted a role assignment with effect"
    );
    assert!(saw_admin, "no seed left an Admin");
}
