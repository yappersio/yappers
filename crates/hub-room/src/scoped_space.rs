//! Pure, deterministic authority reducer for one Space on the scoped
//! protocol, genesis generation only (ADR 0055, plan slice S3).
//!
//! [`reduce_scoped_space`] takes an unordered set of structurally valid,
//! signature-verified [`SignedRoomScopedOperation`]s for one room and folds
//! them into a [`ScopedSpaceState`]. The result is identical for any
//! permutation of the input: governance operations are folded first and
//! message-kind operations second (see "Two phases" below), and within each
//! phase operations are placed into one canonical order (a topological sort
//! over `previous_operation_id`/`causal_parents`, tie-broken by operation
//! ID, independent of input order), then repeatedly evaluated in that order
//! until a full pass admits nothing new, which makes the final state a
//! deterministic fixed point of the input set rather than of its arrival
//! order.
//!
//! [`reduce_scoped_space_extensible`] runs the same fold but returns a
//! [`ScopedSpaceReduction`], which also keeps every operation it could not
//! admit, and [`extend_scoped_space`] continues such a reduction's second
//! phase with new message-kind operations instead of refolding the whole set
//! (ADR 0055 plan slice S28b). That is exact only because every message-kind
//! fold (`MESSAGE`, `MODERATION`, `WRITER_LANE_CONTROL`) is independent of
//! the order its operations are applied in: admitting one never blocks
//! admitting another (an edit of a deleted message, a second tombstone and a
//! second `OPENED` of an open lane are all admitted, as no-ops where they
//! change nothing), and applying them commutes (a message's winning edit is
//! the one with the greatest `(created_at_ms, operation_id)`, never the one
//! applied last). Governance folds are not order-independent in that sense
//! -- several are plain overwrites that canonical order decides -- so any
//! governance operation always takes the full fold.
//!
//! [`authorize_scoped_operation`] is the pure per-operation decision this
//! reducer is built from: given the state admitted so far and one candidate
//! operation, it returns [`ScopedAuthorization::Admit`],
//! [`ScopedAuthorization::Pending`] (naming the exact missing evidence, which
//! may simply not have arrived yet), or [`ScopedAuthorization::Reject`] (a
//! permanent, typed reason). It authenticates nothing: signature and
//! historical-manifest verification are the caller's responsibility, exactly
//! as for every other scoped-support helper in this crate.
//!
//! Non-claims: this module does not implement RBAC roles, invite expiry
//! beyond the strict `[issued_at, expires_at)` window already checked by
//! `hub-core`, bans/revokes, writer-lane rollover/repair, or any generation
//! beyond genesis. Every one of those is a typed
//! [`ScopedRejectReason::Unsupported`] rejection, never a panic. Message
//! edit and delete (ADR 0055 plan slice S21) *are* implemented: see
//! [`authorize_message_edited`] and [`authorize_moderation`]. So is an
//! attachment's own origin admission (ADR 0055 plan slice S23, owner
//! decision 21): see [`authorize_attachment`] for what that is -- and, just
//! as importantly, is not.
//!
//! # Two phases
//!
//! The fold runs in two phases (ADR 0055 plan slice S30). Phase one folds
//! the governance operations (the Space and channel authority scopes) to
//! their fixed point; phase two folds the message-kind operations (writer
//! lane control, messages, edits, tombstones, attachments) to theirs against
//! the governance state phase one ended with; a final pass then records
//! every permanent rejection against the final state. Content is therefore
//! judged against final governance, never against whatever governance
//! canonical order happened to fold before it, which is what a revocation
//! concurrent with content needs in order to converge. While permissions
//! only grow, the result equals that of one fixed point over both kinds.
//!
//! The split is sound because governance is decidable from governance
//! alone. No governance authorization or fold reads what only content
//! populates (writer lanes, deleted messages, message edits, attachment
//! origins). Governance does resolve five operation-id references against
//! the admitted set content shares -- its own direct dependencies, an
//! acceptance's or cancellation's invite, an access grant's membership and
//! a sealed grant's access grant -- but none of them admits on a content
//! operation: a direct dependency that resolves to one is a
//! `CrossScopeDependency` rejection (see
//! [`validate_governance_dependencies`]), and the other four go on to look
//! the id up in governance state no content operation ever writes, which
//! fails and rejects. So content can only turn a governance verdict from
//! `Pending` into `Reject`, never into `Admit`: a fixed point over both
//! kinds admits exactly the governance phase one admits, and a governance
//! operation phase one leaves unadmitted is never admissible against the
//! final state either.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use hub_core::{
    channel_epoch_key_grant::ChannelEpochKeyGrant,
    channel_key_epoch::{ChannelKeyEpochIdBody, derive_channel_key_epoch_id},
    channel_publication::{
        ChannelObjectPublication, ChannelPublicationKind, decode_scoped_channel_publication,
        validate_channel_message_edit_context,
    },
    channel_tombstone::{decode_scoped_channel_tombstone, validate_channel_tombstone_context},
    fractional_index::OrderKey,
    ids::{
        AccountId, ChannelKeyEpochId, DeviceId, RoomCategoryId, RoomChannelId, RoomId,
        RoomOperationId,
    },
    room::RoomName,
    room_category::derive_room_category_id,
    room_channel::RoomChannelName,
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        ChannelKeyEpochAnnouncementAction, ChannelKeyEpochSealedAction,
        DecodedRoomScopedControlAction, RoomCategoryArchivedAction, RoomCategoryCreatedAction,
        RoomCategoryUpdatedAction, RoomChannelAccessGrantedAction, RoomChannelPlacementSetAction,
        RoomScopedJoinPolicy, RoomScopedSpaceAvatar, RoomTargetInviteAcceptanceAction,
        RoomTargetInviteCancellationAction, decode_room_scoped_control_action,
        validate_category_created_context, validate_channel_created_context,
        validate_channel_key_epoch_context, validate_channel_key_epoch_sealed_context,
        validate_space_created_context, validate_target_invite_acceptance_context,
        validate_target_invite_cancellation_context,
    },
    room_scoped_operation::{RoomScopedOperationIdBody, SignedRoomScopedOperation},
    room_scoped_writer::decode_room_scoped_writer_opened,
};

/// Bounds the number of operations accepted by one [`reduce_scoped_space`]
/// call. Chosen to match [`crate::MAX_SCOPED_LOG_ACTIONS`], the existing
/// per-document scope-log action bound: this reducer processes at most one
/// room's genesis-generation operations across all three scopes (space
/// governance, channel authority, writer lane), the same order of magnitude
/// as one scope-log document's own action limit.
pub const MAX_SCOPED_SPACE_OPERATIONS: usize = crate::MAX_SCOPED_LOG_ACTIONS;

/// The Space's immutable founding facts: its owner, display name and the
/// permission mask every accepted member holds until RBAC (M05).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceGenesis {
    pub owner_account_id: AccountId,
    pub name: RoomName,
    pub default_member_permissions: RoomPermissions,
    pub operation_id: RoomOperationId,
}

/// One open or resolved target invitation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceInvite {
    pub issuer_account_id: AccountId,
    pub target_account_id: AccountId,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    /// The acceptance operation ID, once consumed.
    pub accepted_by: Option<RoomOperationId>,
    pub cancelled: bool,
}

/// One created channel's authority-scope founding record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceChannel {
    pub operation_id: RoomOperationId,
    pub name: RoomChannelName,
}

/// One admitted `ATTACHMENT` publication's writer scope (ADR 0055 plan
/// slice S23, owner decision 21): the exact (channel, account, access-grant)
/// triple [`writer_lane_context`] resolved when this origin was admitted --
/// the same shape [`ScopedSpaceState::writer_lane_devices`] already keys on.
/// This is the entire admission fact this reducer keeps about an attachment;
/// see [`authorize_attachment`]'s doc comment for what it deliberately does
/// not keep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedAttachmentOrigin {
    pub channel_id: RoomChannelId,
    pub account_id: AccountId,
    pub writer_grant_operation_id: RoomOperationId,
}

/// A channel's current epoch key metadata (ADR 0055 owner decision 20): no
/// key material, just enough for a caller to know which epoch to encrypt
/// with and to detect a rotation. Superseded once a later, admitted
/// announcement replaces it in [`ScopedSpaceState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedChannelKeyEpoch {
    pub epoch_id_body: ChannelKeyEpochIdBody,
    pub epoch: u32,
    pub operation_id: RoomOperationId,
}

/// One Space channel category's current record (ADR 0055 plan slice S20):
/// display name, its fractional-index order key among sibling categories
/// (`hub_core::fractional_index`; total order is `(order_key, category_id)`,
/// never the key alone -- see that module's doc comment), and whether it
/// has been archived.
///
/// `CATEGORY_UPDATED` folds by plain field overwrite in
/// [`apply_admitted_governance`]: it carries no reference to "the state it
/// expected to update", so two concurrent updates to the same category
/// simply both apply in [`reduce_scoped_space`]'s canonical operation
/// order, and whichever is last to apply wins for the field(s) it touched.
/// That order is a pure function of the admitted operation *set* (see the
/// module documentation), never of the caller's input order, so the result
/// is still deterministic without this module inventing a second
/// tie-break mechanism on top of the one `reduce_scoped_space` already
/// guarantees.
///
/// Archiving only ever sets `archived`; it never touches `name` or
/// `order_key`, and -- more importantly -- it never touches any channel's
/// [`ScopedChannelPlacement`]. A category disappearing from the active set
/// must never make a channel disappear too, so an archived category's
/// name/order stay exactly as last admitted (in case something still wants
/// to show "archived: Old Category") and every existing placement into it
/// is left alone; the read side is responsible for treating a placement
/// naming an archived category as uncategorised (see
/// [`ScopedSpaceState::category`] and [`ScopedSpaceState::channel_placement`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceCategory {
    pub operation_id: RoomOperationId,
    pub name: RoomChannelName,
    pub order_key: OrderKey,
    pub archived: bool,
}

/// A channel's placement among its Space's categories (ADR 0055 plan slice
/// S20): `category_id` absent means uncategorised, and `order_key` places
/// the channel among its category's (or the uncategorised group's)
/// siblings, again as `(order_key, channel_id)`.
///
/// `category_id` is deliberately never validated against
/// [`ScopedSpaceState::category`] anywhere in this reducer -- see
/// `authorize_channel_placement_set`'s doc comment for why a channel's
/// visibility must not depend on unrelated Space-governance timing. A
/// caller reading this value back must itself treat a `category_id` that
/// [`ScopedSpaceState::category`] does not resolve, or resolves to an
/// archived category, as uncategorised.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedChannelPlacement {
    pub category_id: Option<RoomCategoryId>,
    pub order_key: OrderKey,
}

/// The Space's current members-only avatar (ADR 0055 plan slice S24a, owner
/// decision 22): the exact `SPACE_AVATAR_SET` operation id that set it,
/// alongside the carried image reference, content key and ciphertext
/// binding. `SPACE_AVATAR_SET` folds by the same plain-overwrite rule as
/// `CategoryUpdated`/`ChannelPlacementSet` (see [`apply_admitted_governance`]):
/// it carries no reference to "the state it expected to update", so two
/// concurrent sets simply both apply in [`reduce_scoped_space`]'s canonical
/// operation order, and whichever is last to apply wins. A cleared avatar
/// (`avatar: None` on the action) is an ordinary overwrite to "no avatar" --
/// see [`ScopedSpaceState::space_avatar`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceAvatarState {
    pub operation_id: RoomOperationId,
    pub avatar: RoomScopedSpaceAvatar,
}

/// The Space's current join-policy operation (ADR 0055 plan slice S25a,
/// owner decision 23): the exact `SPACE_JOIN_POLICY_SET` operation id that
/// set the current policy, alongside the policy value itself.
/// `SPACE_JOIN_POLICY_SET` folds by the same plain-overwrite rule as
/// `CategoryUpdated`/`ChannelPlacementSet`/`SpaceAvatarSet` (see
/// [`apply_admitted_governance`]): it carries no reference to "the state it
/// expected to update", so two concurrent sets simply both apply in
/// [`reduce_scoped_space`]'s canonical operation order, and whichever is
/// last to apply wins. `None` on [`ScopedSpaceState`] (no
/// `SPACE_JOIN_POLICY_SET` admitted yet) reads as `INVITE_ONLY` -- see
/// [`ScopedSpaceState::join_policy`] -- a Space is invite-only until its
/// owner opens it, never the reverse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedSpaceJoinPolicyState {
    pub operation_id: RoomOperationId,
    pub policy: RoomScopedJoinPolicy,
}

/// Genesis-generation authority state for one Space, folded from an
/// authorization-admitted subset of its scoped operations.
///
/// Non-claims mirror [`authorize_scoped_operation`]: this state carries no
/// role/RBAC authority, no writer-lane rollover, and no operation beyond
/// genesis generation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceState {
    room_id: RoomId,
    genesis: Option<ScopedSpaceGenesis>,
    /// Account to its current membership incarnation: the genesis operation
    /// for the owner, the accepting `TARGET_INVITE_ACCEPTED` operation for
    /// every other member.
    memberships: BTreeMap<AccountId, RoomOperationId>,
    invites: BTreeMap<RoomOperationId, ScopedSpaceInvite>,
    channels: BTreeMap<RoomChannelId, ScopedSpaceChannel>,
    /// (channel, subject account) to the exact `CHANNEL_ACCESS_GRANTED`
    /// operation ID that is the subject's current writer-scope authority.
    channel_access_grants: BTreeMap<(RoomChannelId, AccountId), RoomOperationId>,
    /// (channel, account, access-grant operation ID) to the set of that
    /// grant's device lanes that have an admitted `OPENED`.
    writer_lanes: BTreeMap<(RoomChannelId, AccountId, RoomOperationId), BTreeSet<(DeviceId, u32)>>,
    /// Each channel's current epoch key metadata.
    channel_key_epochs: BTreeMap<RoomChannelId, ScopedChannelKeyEpoch>,
    /// Every admitted category, active or archived (ADR 0055 plan slice S20).
    categories: BTreeMap<RoomCategoryId, ScopedSpaceCategory>,
    /// Every channel's current placement, once at least one
    /// `CHANNEL_PLACEMENT_SET` has been admitted for it.
    channel_placements: BTreeMap<RoomChannelId, ScopedChannelPlacement>,
    /// The Space's current members-only avatar, once at least one
    /// `SPACE_AVATAR_SET` has been admitted (ADR 0055 plan slice S24a, owner
    /// decision 22). `None` covers both "never set" and "explicitly cleared".
    space_avatar: Option<ScopedSpaceAvatarState>,
    /// The Space's current join policy, once at least one
    /// `SPACE_JOIN_POLICY_SET` has been admitted (ADR 0055 plan slice S25a,
    /// owner decision 23). `None` means the implicit `INVITE_ONLY` default
    /// still holds -- see [`ScopedSpaceState::join_policy`].
    join_policy: Option<ScopedSpaceJoinPolicyState>,
    /// Every admitted `CHANNEL_KEY_EPOCH_SEALED` grant (ADR 0055 plan slice
    /// S27b1, owner decision 26), keyed by (epoch id, target device id) so a
    /// later resolver can ask "does this device already have a sealed key
    /// for this epoch". When two admitted sealed operations both carry a
    /// grant for the same (epoch, target device) -- a benign duplicate, not
    /// a conflict this reducer needs to referee -- [`apply_admitted_governance`]
    /// keeps whichever carries the smaller operation id, regardless of which
    /// one [`reduce_scoped_space`]'s canonical operation order happens to
    /// apply last: unlike the plain-overwrite fields above (join policy,
    /// avatar, category fields), "last applied wins" would make the kept
    /// grant depend on that order, and this reducer's fixed point must not.
    channel_epoch_key_grants:
        BTreeMap<(ChannelKeyEpochId, DeviceId), (RoomOperationId, ChannelEpochKeyGrant)>,
    /// Every message create with an admitted tombstone (ADR 0055 plan slice
    /// S21), keyed by the create's own operation id. Deletion is terminal --
    /// nothing in this reducer ever removes an entry once added -- and wins
    /// over every edit of the same message on read (see
    /// [`ScopedSpaceState::is_message_deleted`]), never at admission: an
    /// edit of a deleted message and a second tombstone are both still
    /// admitted (ADR 0055 plan slice S28b; see [`authorize_message_edited`]
    /// and [`authorize_moderation`]), so whether a tombstone folded before
    /// or after them never changes what is admitted.
    deleted_messages: BTreeSet<RoomOperationId>,
    /// Each message create's winning edit (ADR 0055 plan slice S21), keyed
    /// by the create's own operation id: the admitted `MESSAGE_EDITED` with
    /// the greatest `(created_at_ms, operation_id)` -- the G9 display order
    /// -- stored as exactly that pair so [`apply_admitted_message`] can
    /// compare each newly admitted edit against it. Which edit folds last
    /// never decides the winner (ADR 0055 plan slice S28b), so the result is
    /// the same however a fold's operations are split across
    /// [`extend_scoped_space`] calls.
    message_edits: BTreeMap<RoomOperationId, (u64, RoomOperationId)>,
    /// Every admitted `ATTACHMENT` publication's origin (ADR 0055 plan slice
    /// S23, owner decision 21), keyed by its own operation id. Admission
    /// only -- see [`authorize_attachment`]'s doc comment for the exact
    /// boundary between what this reducer decides about an attachment and
    /// what it leaves entirely to the layer that decrypts message payloads.
    attachment_origins: BTreeMap<RoomOperationId, ScopedAttachmentOrigin>,
    /// Every admitted operation, keyed by ID, retained so a later operation
    /// can resolve a direct dependency or a target-invite/channel-access
    /// reference against the exact evidence that admitted it. Shared behind
    /// an `Arc` (ADR 0055 plan slice S28b) so cloning a state -- where every
    /// [`extend_scoped_space`] starts -- never deep-copies an operation.
    admitted: BTreeMap<RoomOperationId, Arc<SignedRoomScopedOperation>>,
    rejected: BTreeMap<RoomOperationId, ScopedRejectReason>,
}

impl ScopedSpaceState {
    fn empty(room_id: RoomId) -> Self {
        Self {
            room_id,
            genesis: None,
            memberships: BTreeMap::new(),
            invites: BTreeMap::new(),
            channels: BTreeMap::new(),
            channel_access_grants: BTreeMap::new(),
            writer_lanes: BTreeMap::new(),
            channel_key_epochs: BTreeMap::new(),
            categories: BTreeMap::new(),
            channel_placements: BTreeMap::new(),
            space_avatar: None,
            join_policy: None,
            channel_epoch_key_grants: BTreeMap::new(),
            deleted_messages: BTreeSet::new(),
            message_edits: BTreeMap::new(),
            attachment_origins: BTreeMap::new(),
            admitted: BTreeMap::new(),
            rejected: BTreeMap::new(),
        }
    }

    #[must_use]
    pub const fn room_id(&self) -> RoomId {
        self.room_id
    }

    #[must_use]
    pub fn owner_account_id(&self) -> Option<AccountId> {
        self.genesis
            .as_ref()
            .map(|genesis| genesis.owner_account_id)
    }

    #[must_use]
    pub fn name(&self) -> Option<&RoomName> {
        self.genesis.as_ref().map(|genesis| &genesis.name)
    }

    #[must_use]
    pub fn default_member_permissions(&self) -> Option<RoomPermissions> {
        self.genesis
            .as_ref()
            .map(|genesis| genesis.default_member_permissions)
    }

    #[must_use]
    pub fn genesis_operation_id(&self) -> Option<RoomOperationId> {
        self.genesis.as_ref().map(|genesis| genesis.operation_id)
    }

    #[must_use]
    pub fn membership(&self, account_id: AccountId) -> Option<RoomOperationId> {
        self.memberships.get(&account_id).copied()
    }

    #[must_use]
    pub fn is_member(&self, account_id: AccountId) -> bool {
        self.memberships.contains_key(&account_id)
    }

    /// The account's current permission mask: every assignable bit for the
    /// owner, [`ScopedSpaceGenesis::default_member_permissions`] for any
    /// other current member, `None` for a non-member or before genesis.
    #[must_use]
    pub fn permission_of(&self, account_id: AccountId) -> Option<RoomPermissions> {
        let genesis = self.genesis.as_ref()?;
        if !self.memberships.contains_key(&account_id) {
            return None;
        }
        if account_id == genesis.owner_account_id {
            Some(RoomPermissions::ALL_ASSIGNABLE)
        } else {
            Some(genesis.default_member_permissions)
        }
    }

    #[must_use]
    pub fn invite(&self, invite_operation_id: RoomOperationId) -> Option<&ScopedSpaceInvite> {
        self.invites.get(&invite_operation_id)
    }

    #[must_use]
    pub fn channel(&self, channel_id: RoomChannelId) -> Option<&ScopedSpaceChannel> {
        self.channels.get(&channel_id)
    }

    #[must_use]
    pub fn channel_access_grant(
        &self,
        channel_id: RoomChannelId,
        account_id: AccountId,
    ) -> Option<RoomOperationId> {
        self.channel_access_grants
            .get(&(channel_id, account_id))
            .copied()
    }

    #[must_use]
    pub fn writer_lane_devices(
        &self,
        channel_id: RoomChannelId,
        account_id: AccountId,
        grant_operation_id: RoomOperationId,
    ) -> Option<&BTreeSet<(DeviceId, u32)>> {
        self.writer_lanes
            .get(&(channel_id, account_id, grant_operation_id))
    }

    /// The channel's current epoch key metadata, if one has been announced
    /// and admitted yet. Slice K2 uses this to know which epoch to encrypt
    /// with and to detect a rotation.
    #[must_use]
    pub fn channel_key_epoch(&self, channel_id: RoomChannelId) -> Option<&ScopedChannelKeyEpoch> {
        self.channel_key_epochs.get(&channel_id)
    }

    /// One category's current record, active or archived. `None` covers
    /// both "never admitted" and "not yet folded" uniformly -- the same
    /// contract [`ScopedSpaceState::channel`] already has for a channel id.
    #[must_use]
    pub fn category(&self, category_id: RoomCategoryId) -> Option<&ScopedSpaceCategory> {
        self.categories.get(&category_id)
    }

    /// Every admitted category, active and archived alike, in ascending id
    /// order. Unlike the other accessors on this type this is a bulk
    /// listing rather than a point lookup: a category sidebar fundamentally
    /// needs to enumerate every category to render, not look one up by an
    /// id it already has (the way a channel or an invite is always reached
    /// through some other reference first). Filtering archived categories
    /// out of what a UI displays is the caller's job, exactly as filtering
    /// an unresolved [`ScopedChannelPlacement::category_id`] to
    /// "uncategorised" is.
    pub fn categories(&self) -> impl Iterator<Item = (RoomCategoryId, &ScopedSpaceCategory)> {
        self.categories.iter().map(|(id, category)| (*id, category))
    }

    /// A channel's current placement, if at least one `CHANNEL_PLACEMENT_SET`
    /// has been admitted for it. `None` means "never placed", which the read
    /// side treats the same as an explicit uncategorised placement at
    /// whatever default order it chooses -- this reducer does not invent an
    /// implicit placement for a channel that has never received one.
    #[must_use]
    pub fn channel_placement(&self, channel_id: RoomChannelId) -> Option<&ScopedChannelPlacement> {
        self.channel_placements.get(&channel_id)
    }

    /// The Space's current members-only avatar, if at least one
    /// `SPACE_AVATAR_SET` has been admitted (ADR 0055 plan slice S24a, owner
    /// decision 22). `None` covers "never set", "not yet folded" and
    /// "explicitly cleared" uniformly -- the same contract every other point
    /// accessor on this type already has (see
    /// [`ScopedSpaceState::channel`]'s doc comment).
    #[must_use]
    pub fn space_avatar(&self) -> Option<&ScopedSpaceAvatarState> {
        self.space_avatar.as_ref()
    }

    /// The Space's current join policy (ADR 0055 plan slice S25a, owner
    /// decision 23): `INVITE_ONLY` until at least one `SPACE_JOIN_POLICY_SET`
    /// has been admitted -- a Space is invite-only until its owner opens it
    /// -- then whichever policy [`reduce_scoped_space`]'s canonical
    /// operation order last applied. Unlike every point accessor above (see
    /// [`ScopedSpaceState::channel`]'s doc comment), this never returns an
    /// absence: a join policy is always well-defined, even before genesis.
    #[must_use]
    pub fn join_policy(&self) -> RoomScopedJoinPolicy {
        self.join_policy
            .as_ref()
            .map_or(RoomScopedJoinPolicy::INVITE_ONLY, |state| state.policy)
    }

    /// The exact `SPACE_JOIN_POLICY_SET` operation id that set the Space's
    /// current join policy, if at least one has been admitted (ADR 0055 plan
    /// slice S25a, owner decision 23). `None` means the policy is still the
    /// implicit `INVITE_ONLY` default [`ScopedSpaceState::join_policy`]
    /// returns for a Space no such operation has ever touched.
    #[must_use]
    pub fn join_policy_operation_id(&self) -> Option<RoomOperationId> {
        self.join_policy.as_ref().map(|state| state.operation_id)
    }

    /// The sealed grant a `CHANNEL_KEY_EPOCH_SEALED` operation admitted for
    /// `device_id` in `epoch_id`, if any (ADR 0055 plan slice S27b1, owner
    /// decision 26). `None` covers both "never sealed to this device" and
    /// "not yet folded", the same contract every other point accessor on
    /// this type already has (see [`ScopedSpaceState::channel`]'s doc
    /// comment). S27b2 resolves a device's epoch key from this instead of
    /// the detached `ChannelEpochKeyGrant` sync carrier.
    #[must_use]
    pub fn channel_epoch_key_grant(
        &self,
        epoch_id: ChannelKeyEpochId,
        device_id: DeviceId,
    ) -> Option<&ChannelEpochKeyGrant> {
        self.channel_epoch_key_grants
            .get(&(epoch_id, device_id))
            .map(|(_, grant)| grant)
    }

    /// Whether the message this create founded has an admitted tombstone
    /// (ADR 0055 plan slice S21). `create_operation_id` is the
    /// `MESSAGE_CREATED` operation's own id, the same key
    /// [`ScopedSpaceState::message_edit`] uses -- a read side that already
    /// holds a message's create id can check both with no extra lookup.
    /// Delete beats edit unconditionally: once this is `true`, the message
    /// reads as deleted regardless of what `message_edit` returns for the
    /// same id.
    #[must_use]
    pub fn is_message_deleted(&self, create_operation_id: RoomOperationId) -> bool {
        self.deleted_messages.contains(&create_operation_id)
    }

    /// The winning admitted `MESSAGE_EDITED` operation id for the message
    /// this create founded, if any (ADR 0055 plan slice S21): the edit with
    /// the greatest `(created_at_ms, operation_id)`, the same G9 order the
    /// read side lists messages in, whatever order the edits folded in (plan
    /// slice S28b). `None` covers both "never edited" and "not yet folded",
    /// the same contract every other point accessor on this type already
    /// has (see [`ScopedSpaceState::channel`]'s doc comment). Meaningless
    /// once [`ScopedSpaceState::is_message_deleted`] is `true` for the same
    /// id -- the caller checks deletion first.
    #[must_use]
    pub fn message_edit(&self, create_operation_id: RoomOperationId) -> Option<RoomOperationId> {
        self.message_edits
            .get(&create_operation_id)
            .map(|(_, operation_id)| *operation_id)
    }

    /// Whether `operation_id` is an admitted `ATTACHMENT` publication, and if
    /// so, the exact channel and writer scope it was admitted in (ADR 0055
    /// plan slice S23, owner decision 21). `None` covers both "never
    /// admitted" and "not yet folded", the same contract every other point
    /// accessor on this type already has (see
    /// [`ScopedSpaceState::channel`]'s doc comment).
    ///
    /// This is the entire admission fact this reducer records for an
    /// attachment. Whether some message's encrypted reference actually binds
    /// this exact origin in its own channel, whether that message (or its
    /// reference) is still live, and whether the attachment is still
    /// referenced by any live message at all are questions this accessor
    /// cannot answer and does not try to -- see [`authorize_attachment`]'s
    /// doc comment for why, and for where those questions are answered
    /// instead.
    #[must_use]
    pub fn attachment_origin(
        &self,
        operation_id: RoomOperationId,
    ) -> Option<ScopedAttachmentOrigin> {
        self.attachment_origins.get(&operation_id).copied()
    }

    #[must_use]
    pub fn is_admitted(&self, operation_id: RoomOperationId) -> bool {
        self.admitted.contains_key(&operation_id)
    }

    #[must_use]
    pub fn rejection_reason(&self, operation_id: RoomOperationId) -> Option<&ScopedRejectReason> {
        self.rejected.get(&operation_id)
    }
}

/// The outcome of evaluating one scoped operation against admitted state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopedAuthorization {
    Admit,
    /// Evidence this operation needs is absent from the state evaluated so
    /// far but may simply not have arrived yet: each pair names the scope the
    /// missing operation belongs to and its exact operation ID.
    Pending {
        missing: Vec<(RoomScopeIdBody, RoomOperationId)>,
    },
    Reject(ScopedRejectReason),
}

/// A permanent, typed reason a scoped operation cannot be admitted to a
/// [`ScopedSpaceState`]. Distinct from [`ScopedAuthorization::Pending`],
/// which names evidence that could still arrive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ScopedRejectReason {
    #[error("scoped operation belongs to a different room")]
    WrongRoom,
    #[error("scoped operation kind or action is outside this slice's genesis-generation model")]
    Unsupported,
    #[error("scoped control action could not be decoded")]
    InvalidPayload,
    #[error("SPACE_CREATED context does not bind this operation as a valid genesis")]
    InvalidSpaceCreatedContext,
    #[error("a Space genesis has already been admitted for this room")]
    DuplicateSpaceGenesis,
    #[error("CHANNEL_CREATED context does not bind this operation as a valid channel genesis")]
    InvalidChannelCreatedContext,
    #[error("a channel with this identity already exists")]
    ChannelAlreadyExists,
    #[error("issuer lacks manage_channels permission")]
    ChannelCreatePermissionDenied,
    #[error("issuer lacks invite permission")]
    InvitePermissionDenied,
    #[error("target invite acceptance or cancellation context is invalid")]
    InvalidTargetInviteContext,
    #[error("target invite has already been cancelled")]
    TargetInviteAlreadyCancelled,
    #[error("target invite has already been accepted")]
    TargetInviteAlreadyAccepted,
    #[error("channel access grant's membership reference does not match its subject")]
    MembershipMismatch,
    #[error("channel access grant targets a channel absent from this reduction")]
    UnknownChannel,
    #[error("channel access has already been granted to this subject")]
    ChannelAccessAlreadyGranted,
    #[error("issuer lacks manage_channels permission for channel access grants")]
    ChannelAccessGrantPermissionDenied,
    #[error("writer lane scope selectors are invalid")]
    InvalidWriterLaneScope,
    #[error(
        "writer scope's authority grant does not match the subject's current channel access grant"
    )]
    WriterGrantMismatch,
    #[error("direct dependency resolves outside this operation's own scope")]
    CrossScopeDependency,
    #[error("writer lane operation's predecessor or causal sequence is invalid")]
    InvalidWriterLanePredecessor,
    #[error("a channel key epoch has already been initialized for this channel")]
    ChannelKeyEpochAlreadyInitialized,
    #[error("announcement's named previous epoch does not match the channel's current epoch")]
    ChannelKeyEpochMismatch,
    #[error("channel key epoch announcement context is invalid")]
    InvalidChannelKeyEpochContext,
    #[error("issuer lacks manage_channels permission for channel key epoch announcements")]
    ChannelKeyEpochPermissionDenied,
    #[error("channel key epoch sealed context is invalid")]
    InvalidChannelKeyEpochSealedContext,
    #[error(
        "channel key epoch sealed grant's access-grant reference does not match the target's \
         current channel access grant"
    )]
    ChannelKeyEpochSealedAccessMismatch,
    #[error("issuer lacks manage_channels permission for channel key epoch sealed grants")]
    ChannelKeyEpochSealedPermissionDenied,
    #[error("CATEGORY_CREATED context does not bind this operation to its claimed room")]
    InvalidCategoryCreatedContext,
    #[error("a category with this identity already exists")]
    CategoryAlreadyExists,
    #[error("issuer lacks manage_channels permission for category creation")]
    CategoryCreatePermissionDenied,
    #[error("category update or archive targets a category absent from this reduction")]
    UnknownCategory,
    #[error("issuer lacks manage_channels permission for category updates")]
    CategoryUpdatePermissionDenied,
    #[error("category has already been archived")]
    CategoryAlreadyArchived,
    #[error("issuer lacks manage_channels permission for category archival")]
    CategoryArchivePermissionDenied,
    #[error("issuer lacks manage_channels permission for channel placement")]
    ChannelPlacementPermissionDenied,
    #[error("issuer lacks manage_space permission for the Space avatar")]
    SpaceAvatarPermissionDenied,
    #[error("issuer lacks manage_space permission for the Space join policy")]
    SpaceJoinPolicyPermissionDenied,
    #[error("message edit does not bind its exact original create, or the create is not a message")]
    InvalidMessageEditContext,
    #[error("message edit's author does not match the original message's author")]
    MessageEditAuthorMismatch,
    #[error(
        "message tombstone does not bind its exact original create, or the create is not a message"
    )]
    InvalidMessageTombstoneContext,
    #[error("issuer is neither the message's author nor a delete_others_messages holder")]
    MessageDeletePermissionDenied,
}

/// Error from [`reduce_scoped_space`] or [`extend_scoped_space`] itself,
/// before any per-operation authorization runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ScopedSpaceError {
    #[error("scoped space operation count {actual} exceeds the maximum of {limit}")]
    OperationLimit { actual: usize, limit: usize },
    #[error("scoped space operation belongs to a different room than requested")]
    WrongRoom,
}

/// A reduction that can be continued (ADR 0055 plan slice S28b): the folded
/// [`ScopedSpaceState`] plus every folded operation it could not admit,
/// pending or rejected, which [`extend_scoped_space`] retries alongside the
/// operations it adds exactly as a full fold of the larger set would. The
/// state is shared behind an `Arc`, so a caller caching reductions hands the
/// same state to every reader without copying it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceReduction {
    state: Arc<ScopedSpaceState>,
    unadmitted: BTreeMap<RoomOperationId, Arc<SignedRoomScopedOperation>>,
}

impl ScopedSpaceReduction {
    /// The folded state, shared: cloning the `Arc` is the whole cost of
    /// handing it to another reader.
    #[must_use]
    pub fn state(&self) -> &Arc<ScopedSpaceState> {
        &self.state
    }

    /// Whether this reduction folded `operation_id`, admitted or not.
    #[must_use]
    pub fn contains(&self, operation_id: RoomOperationId) -> bool {
        self.state.admitted.contains_key(&operation_id)
            || self.unadmitted.contains_key(&operation_id)
    }

    /// How many distinct operations this reduction folded, admitted or not.
    #[must_use]
    pub fn operation_count(&self) -> usize {
        self.state.admitted.len() + self.unadmitted.len()
    }

    fn into_state(self) -> ScopedSpaceState {
        Arc::unwrap_or_clone(self.state)
    }
}

/// Folds an unordered, structurally valid, signature-verified set of scoped
/// operations for `room_id` into a [`ScopedSpaceState`]. Deterministic and
/// permutation-invariant: see the module documentation.
pub fn reduce_scoped_space(
    room_id: RoomId,
    operations: &[SignedRoomScopedOperation],
) -> Result<ScopedSpaceState, ScopedSpaceError> {
    reduce_scoped_space_extensible(room_id, operations).map(ScopedSpaceReduction::into_state)
}

/// [`reduce_scoped_space`], returned as a [`ScopedSpaceReduction`] that
/// [`extend_scoped_space`] can continue (ADR 0055 plan slice S28b).
pub fn reduce_scoped_space_extensible(
    room_id: RoomId,
    operations: &[SignedRoomScopedOperation],
) -> Result<ScopedSpaceReduction, ScopedSpaceError> {
    if operations.len() > MAX_SCOPED_SPACE_OPERATIONS {
        return Err(ScopedSpaceError::OperationLimit {
            actual: operations.len(),
            limit: MAX_SCOPED_SPACE_OPERATIONS,
        });
    }
    let mut candidates = BTreeMap::new();
    for operation in operations {
        if operation.unsigned.id_body.scope.room_id != room_id {
            return Err(ScopedSpaceError::WrongRoom);
        }
        candidates
            .entry(operation.unsigned.operation_id)
            .or_insert_with(|| Arc::new(operation.clone()));
    }
    Ok(fold_to_fixed_point(
        ScopedSpaceState::empty(room_id),
        candidates,
    ))
}

/// Continues `previous` with `delta` (ADR 0055 plan slice S28b). The result
/// equals [`reduce_scoped_space_extensible`] over every operation `previous`
/// folded plus `delta`, but only `delta` and the operations `previous` could
/// not admit are evaluated: nothing `previous` admitted is authorized or
/// applied again, and the final rejection pass is redone over whatever is
/// still unadmitted.
///
/// `Ok(None)` means an extension would not be exact and the caller must
/// fold the whole set instead: some `delta` operation is not message-kind
/// (`MESSAGE`, `MODERATION`, `WRITER_LANE_CONTROL`) or is already admitted
/// in `previous`, or `previous` holds an unadmitted operation that is not
/// message-kind. With no governance operation arriving or still waiting,
/// phase one of a full fold would reproduce `previous`'s governance exactly
/// (see "Two phases" in the module documentation), so an extension only
/// continues phase two: message-kind admission depends only on that final
/// governance and on which operations are admitted, and admitting one
/// message-kind operation never blocks another, so evaluating only the
/// unadmitted and new operations reaches the same fixed point a full fold
/// does. Governance folds give no such guarantee (several are plain
/// overwrites decided by canonical order), which is why a governance
/// operation, arriving or waiting, always takes the full fold.
///
/// Fails exactly as [`reduce_scoped_space`] would over the combined set: a
/// `delta` operation from another room, or more than
/// [`MAX_SCOPED_SPACE_OPERATIONS`] distinct operations in total.
pub fn extend_scoped_space(
    previous: &ScopedSpaceReduction,
    delta: &[SignedRoomScopedOperation],
) -> Result<Option<ScopedSpaceReduction>, ScopedSpaceError> {
    let room_id = previous.state.room_id;
    if delta
        .iter()
        .any(|operation| operation.unsigned.id_body.scope.room_id != room_id)
    {
        return Err(ScopedSpaceError::WrongRoom);
    }
    let governance_waiting = previous
        .unadmitted
        .values()
        .any(|operation| !is_message_kind(operation));
    let inexact_delta = delta.iter().any(|operation| {
        !is_message_kind(operation) || previous.state.is_admitted(operation.unsigned.operation_id)
    });
    if governance_waiting || inexact_delta {
        return Ok(None);
    }
    let mut candidates = previous.unadmitted.clone();
    for operation in delta {
        candidates
            .entry(operation.unsigned.operation_id)
            .or_insert_with(|| Arc::new(operation.clone()));
    }
    let total = previous.state.admitted.len() + candidates.len();
    if total > MAX_SCOPED_SPACE_OPERATIONS {
        return Err(ScopedSpaceError::OperationLimit {
            actual: total,
            limit: MAX_SCOPED_SPACE_OPERATIONS,
        });
    }
    let mut state = (*previous.state).clone();
    state.rejected.clear();
    Ok(Some(fold_to_fixed_point(state, candidates)))
}

/// Whether `operation` has one of the three message-kind operation kinds,
/// whose folds are independent of the order they are applied in (see the
/// module documentation): the kinds [`fold_to_fixed_point`]'s second phase
/// folds, and the only kinds [`extend_scoped_space`] folds incrementally.
fn is_message_kind(operation: &SignedRoomScopedOperation) -> bool {
    matches!(
        operation.unsigned.id_body.operation_kind,
        RoomOperationKind::MESSAGE
            | RoomOperationKind::MODERATION
            | RoomOperationKind::WRITER_LANE_CONTROL
    )
}

/// The two-phase fold [`reduce_scoped_space_extensible`] and
/// [`extend_scoped_space`] share (see "Two phases" in the module
/// documentation): the governance operations in `unadmitted` are admitted
/// into `state` first, then the message-kind ones against the governance
/// that leaves, each phase by [`admit_to_fixed_point`]; whatever is still
/// unadmitted is then evaluated once more against the final state to record
/// every permanent rejection. An extension hands this no governance
/// operation, so for it only the second phase does anything.
fn fold_to_fixed_point(
    mut state: ScopedSpaceState,
    unadmitted: BTreeMap<RoomOperationId, Arc<SignedRoomScopedOperation>>,
) -> ScopedSpaceReduction {
    let (mut content, mut governance): (BTreeMap<_, _>, BTreeMap<_, _>) = unadmitted
        .into_iter()
        .partition(|(_, operation)| is_message_kind(operation));
    admit_to_fixed_point(&mut state, &mut governance);
    admit_to_fixed_point(&mut state, &mut content);
    let mut unadmitted = governance;
    unadmitted.append(&mut content);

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

/// One phase of [`fold_to_fixed_point`]: `unadmitted` is evaluated against
/// `state` in canonical order ([`canonical_operation_order`]), round after
/// round, until a full round admits nothing new; every operation admitted
/// leaves `unadmitted` and is applied to `state`. An operation that is not
/// yet admittable (Pending or even a currently-Reject-worthy ordering
/// artifact, such as a channel creation evaluated before its Space genesis)
/// is simply retried next round, so a decision only ever hardens once the
/// state stops changing.
fn admit_to_fixed_point(
    state: &mut ScopedSpaceState,
    unadmitted: &mut BTreeMap<RoomOperationId, Arc<SignedRoomScopedOperation>>,
) {
    let order = canonical_operation_order(unadmitted);
    loop {
        let mut progressed = false;
        for operation_id in &order {
            let admissible = unadmitted.get(operation_id).is_some_and(|operation| {
                matches!(
                    authorize_scoped_operation(state, operation),
                    ScopedAuthorization::Admit
                )
            });
            if !admissible {
                continue;
            }
            if let Some(operation) = unadmitted.remove(operation_id) {
                apply_admitted_operation(state, operation);
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }
}

/// A topological order over `previous_operation_id`/`causal_parents` edges
/// restricted to operations present in `by_id`, tie-broken by operation ID.
/// This depends only on the operation *set*, never on `by_id`'s iteration or
/// the caller's original input order, which is what makes
/// [`reduce_scoped_space`]'s fixed point permutation-invariant. An edge to an
/// operation outside `by_id` is simply ignored: that operation is already
/// admitted (by the first phase, or in the reduction [`extend_scoped_space`]
/// continues), absent, or folded by the other phase, which a direct
/// dependency may never legitimately name (see
/// [`validate_governance_dependencies`] and [`validate_direct_dependencies`]).
/// A cycle (malformed or adversarial input; unreachable through validly
/// signed chains) leaves its members out of the topological prefix; they are
/// appended afterwards in ID order so every operation is still scheduled
/// exactly once.
fn canonical_operation_order(
    by_id: &BTreeMap<RoomOperationId, Arc<SignedRoomScopedOperation>>,
) -> Vec<RoomOperationId> {
    let mut in_degree: BTreeMap<RoomOperationId, usize> = BTreeMap::new();
    let mut dependents: BTreeMap<RoomOperationId, Vec<RoomOperationId>> = BTreeMap::new();
    for operation_id in by_id.keys() {
        in_degree.insert(*operation_id, 0);
    }
    for (operation_id, operation) in by_id {
        let body = &operation.unsigned.id_body;
        let mut dependencies = body.causal_parents.as_slice().to_vec();
        if let Some(previous) = body.previous_operation_id {
            dependencies.push(previous);
        }
        dependencies.sort_unstable();
        dependencies.dedup();
        for dependency in dependencies {
            if by_id.contains_key(&dependency) {
                if let Some(degree) = in_degree.get_mut(operation_id) {
                    *degree += 1;
                }
                dependents
                    .entry(dependency)
                    .or_default()
                    .push(*operation_id);
            }
        }
    }

    let mut ready: BTreeSet<RoomOperationId> = in_degree
        .iter()
        .filter(|(_, degree)| **degree == 0)
        .map(|(operation_id, _)| *operation_id)
        .collect();
    let mut ordered: BTreeSet<RoomOperationId> = BTreeSet::new();
    let mut order = Vec::with_capacity(by_id.len());
    while let Some(next) = ready.iter().next().copied() {
        ready.remove(&next);
        ordered.insert(next);
        order.push(next);
        if let Some(children) = dependents.get(&next) {
            for child in children {
                if let Some(degree) = in_degree.get_mut(child) {
                    *degree = degree.saturating_sub(1);
                    if *degree == 0 {
                        ready.insert(*child);
                    }
                }
            }
        }
    }
    if order.len() != by_id.len() {
        for operation_id in by_id.keys() {
            if !ordered.contains(operation_id) {
                order.push(*operation_id);
            }
        }
    }
    order
}

/// The pure per-operation decision [`reduce_scoped_space`] is built from.
/// Never mutates or authenticates anything: signature and historical-manifest
/// verification remain the caller's responsibility.
pub fn authorize_scoped_operation(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    let body = &operation.unsigned.id_body;
    if body.scope.room_id != state.room_id {
        return ScopedAuthorization::Reject(ScopedRejectReason::WrongRoom);
    }
    match body.operation_kind {
        RoomOperationKind::GOVERNANCE => authorize_governance(state, operation),
        RoomOperationKind::WRITER_LANE_CONTROL => authorize_writer_lane_control(state, operation),
        RoomOperationKind::MESSAGE => authorize_message(state, operation),
        RoomOperationKind::MODERATION => authorize_moderation(state, operation),
        _ => ScopedAuthorization::Reject(ScopedRejectReason::Unsupported),
    }
}

fn authorize_governance(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    if let Err(verdict) = validate_governance_dependencies(state, operation) {
        return verdict;
    }
    let decoded = match decode_room_scoped_control_action(operation) {
        Ok(decoded) => decoded,
        Err(_) => return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload),
    };
    match decoded {
        DecodedRoomScopedControlAction::SpaceCreated(_) => {
            authorize_space_created(state, operation)
        }
        DecodedRoomScopedControlAction::ChannelCreated(_) => {
            authorize_channel_created(state, operation)
        }
        DecodedRoomScopedControlAction::TargetInviteCreated(_) => {
            authorize_target_invite_created(state, operation)
        }
        DecodedRoomScopedControlAction::TargetInviteAccepted(action) => {
            authorize_target_invite_accepted(state, operation, &action)
        }
        DecodedRoomScopedControlAction::TargetInviteCancelled(action) => {
            authorize_target_invite_cancelled(state, operation, &action)
        }
        DecodedRoomScopedControlAction::ChannelAccessGranted(action) => {
            authorize_channel_access_granted(state, operation, &action)
        }
        DecodedRoomScopedControlAction::ChannelKeyEpoch(action) => {
            authorize_channel_key_epoch(state, operation, &action)
        }
        DecodedRoomScopedControlAction::CategoryCreated(action) => {
            authorize_category_created(state, operation, &action)
        }
        DecodedRoomScopedControlAction::CategoryUpdated(action) => {
            authorize_category_updated(state, operation, &action)
        }
        DecodedRoomScopedControlAction::CategoryArchived(action) => {
            authorize_category_archived(state, operation, &action)
        }
        DecodedRoomScopedControlAction::ChannelPlacementSet(action) => {
            authorize_channel_placement_set(state, operation, &action)
        }
        DecodedRoomScopedControlAction::SpaceAvatarSet(_) => {
            authorize_space_avatar_set(state, operation)
        }
        DecodedRoomScopedControlAction::SpaceJoinPolicySet(_) => {
            authorize_space_join_policy_set(state, operation)
        }
        DecodedRoomScopedControlAction::ChannelKeyEpochSealed(action) => {
            authorize_channel_key_epoch_sealed(state, operation, &action)
        }
        DecodedRoomScopedControlAction::Denial(_)
        | DecodedRoomScopedControlAction::ObservedUnban(_)
        | DecodedRoomScopedControlAction::PublicDenialCutoff(_) => {
            // Grant revocation, bans and observed-unban are M05 (RBAC/ban) work.
            ScopedAuthorization::Reject(ScopedRejectReason::Unsupported)
        }
    }
}

/// The `SPACE_GOVERNANCE`/`CHANNEL_AUTHORITY` counterpart of the writer-lane
/// dependency check below: `previous_operation_id` (a device's own chain)
/// and `causal_parents` (same-scope cross-device references, such as an
/// acceptance naming its invite) that are not yet admitted anywhere are
/// named as missing evidence, never a rejection and never silently masked
/// by a downstream check -- such as permission -- that would otherwise blame
/// the wrong cause for an operation that simply has not seen its
/// predecessor yet.
///
/// A dependency that resolves to an admitted message-kind operation is a
/// `CrossScopeDependency` rejection (ADR 0055 plan slice S30): such an
/// operation lives in a writer lane, never in a governance scope, and
/// admitting on it would make governance depend on content, which the two
/// phases (see the module documentation) rule out. Until that operation is
/// admitted, the dependency is simply missing, like any other. Unlike
/// [`validate_direct_dependencies`], this does not check sequence
/// continuity or reject any other resolved-but-wrong-scope reference: this
/// slice has no per-device chain-continuity rule for governance-scope
/// operations (see the accompanying report).
fn validate_governance_dependencies(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> Result<(), ScopedAuthorization> {
    let body = &operation.unsigned.id_body;
    let mut candidates = body.causal_parents.as_slice().to_vec();
    if let Some(previous) = body.previous_operation_id {
        candidates.push(previous);
    }
    candidates.sort_unstable();
    candidates.dedup();

    let mut missing = Vec::new();
    for candidate_id in candidates {
        match state.admitted.get(&candidate_id) {
            None => missing.push((body.scope, candidate_id)),
            Some(parent) if is_message_kind(parent) => {
                return Err(ScopedAuthorization::Reject(
                    ScopedRejectReason::CrossScopeDependency,
                ));
            }
            Some(_) => {}
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(ScopedAuthorization::Pending { missing })
    }
}

fn authorize_space_created(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    if validate_space_created_context(operation).is_err() {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidSpaceCreatedContext);
    }
    if state.genesis.is_some() {
        return ScopedAuthorization::Reject(ScopedRejectReason::DuplicateSpaceGenesis);
    }
    ScopedAuthorization::Admit
}

fn authorize_channel_created(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    if validate_channel_created_context(operation).is_err() {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidChannelCreatedContext);
    }
    let body = &operation.unsigned.id_body;
    // `validate_channel_created_context` only binds the carried channel body
    // to this scope; it does not require this to be the channel scope's
    // structurally first operation, so the reducer enforces that itself.
    let is_channel_genesis_sequence = body.author_seq == 1
        && body.previous_operation_id.is_none()
        && body.causal_parents.is_empty();
    if !is_channel_genesis_sequence {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidChannelCreatedContext);
    }
    let Some(channel_id) = body.scope.channel_id else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidChannelCreatedContext);
    };
    if state.channels.contains_key(&channel_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::ChannelAlreadyExists);
    }
    match state.permission_of(body.author_account_id) {
        Some(permissions) if permissions.contains(RoomPermissions::MANAGE_CHANNELS) => {
            ScopedAuthorization::Admit
        }
        _ => ScopedAuthorization::Reject(ScopedRejectReason::ChannelCreatePermissionDenied),
    }
}

fn authorize_target_invite_created(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    let body = &operation.unsigned.id_body;
    match state.permission_of(body.author_account_id) {
        Some(permissions) if permissions.contains(RoomPermissions::INVITE) => {
            ScopedAuthorization::Admit
        }
        _ => ScopedAuthorization::Reject(ScopedRejectReason::InvitePermissionDenied),
    }
}

fn authorize_target_invite_accepted(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomTargetInviteAcceptanceAction,
) -> ScopedAuthorization {
    let body = &operation.unsigned.id_body;
    // Conventional MVP choice (no ADR text pins this down): a target invite
    // is accepted by a self-authored operation from the target account
    // itself, matching how every other self-service join in this codebase
    // works. See the accompanying report for the recorded gap.
    if body.author_account_id != action.target_account_id {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidTargetInviteContext);
    }
    let Some(invitation) = state.admitted.get(&action.invite_operation_id) else {
        return ScopedAuthorization::Pending {
            missing: vec![(body.authority.space_proof.scope, action.invite_operation_id)],
        };
    };
    let Some(invite) = state.invites.get(&action.invite_operation_id) else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidTargetInviteContext);
    };
    if invite.cancelled {
        return ScopedAuthorization::Reject(ScopedRejectReason::TargetInviteAlreadyCancelled);
    }
    if invite.accepted_by.is_some() {
        return ScopedAuthorization::Reject(ScopedRejectReason::TargetInviteAlreadyAccepted);
    }
    if validate_target_invite_acceptance_context(invitation, operation).is_err() {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidTargetInviteContext);
    }
    ScopedAuthorization::Admit
}

fn authorize_target_invite_cancelled(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomTargetInviteCancellationAction,
) -> ScopedAuthorization {
    let body = &operation.unsigned.id_body;
    let Some(invitation) = state.admitted.get(&action.invite_operation_id) else {
        return ScopedAuthorization::Pending {
            missing: vec![(body.authority.space_proof.scope, action.invite_operation_id)],
        };
    };
    let Some(invite) = state.invites.get(&action.invite_operation_id) else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidTargetInviteContext);
    };
    if invite.cancelled {
        return ScopedAuthorization::Reject(ScopedRejectReason::TargetInviteAlreadyCancelled);
    }
    if invite.accepted_by.is_some() {
        return ScopedAuthorization::Reject(ScopedRejectReason::TargetInviteAlreadyAccepted);
    }
    if validate_target_invite_cancellation_context(invitation, operation).is_err() {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidTargetInviteContext);
    }
    // Conventional MVP choice: cancellation follows the same permission bit
    // as issuance (INVITE), not issuer identity, so an owner or another
    // invite-capable member may withdraw an invite too.
    match state.permission_of(body.author_account_id) {
        Some(permissions) if permissions.contains(RoomPermissions::INVITE) => {
            ScopedAuthorization::Admit
        }
        _ => ScopedAuthorization::Reject(ScopedRejectReason::InvitePermissionDenied),
    }
}

fn authorize_channel_access_granted(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomChannelAccessGrantedAction,
) -> ScopedAuthorization {
    let body = &operation.unsigned.id_body;
    let Some(channel_id) = body.scope.channel_id else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
    };
    if !state
        .admitted
        .contains_key(&action.subject_membership_operation_id)
    {
        return ScopedAuthorization::Pending {
            missing: vec![(
                body.authority.space_proof.scope,
                action.subject_membership_operation_id,
            )],
        };
    }
    if state.memberships.get(&action.subject_account_id)
        != Some(&action.subject_membership_operation_id)
    {
        return ScopedAuthorization::Reject(ScopedRejectReason::MembershipMismatch);
    }
    // The channel itself carries no operation-ID reference a `Pending` could
    // name; within one closed `reduce_scoped_space` call there is nothing
    // further to wait for, so an unknown channel is a hard rejection rather
    // than a named gap. See the accompanying report for this recorded gap.
    if !state.channels.contains_key(&channel_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnknownChannel);
    }
    if state
        .channel_access_grants
        .contains_key(&(channel_id, action.subject_account_id))
    {
        return ScopedAuthorization::Reject(ScopedRejectReason::ChannelAccessAlreadyGranted);
    }
    // Conventional MVP choice: issuance is gated on manage_channels, the
    // closest existing permission bit to "manage a channel's membership";
    // the owner's self-grant (G4) is simply a consequence of the owner
    // holding every assignable bit, not a separate identity special-case.
    match state.permission_of(body.author_account_id) {
        Some(permissions) if permissions.contains(RoomPermissions::MANAGE_CHANNELS) => {
            ScopedAuthorization::Admit
        }
        _ => ScopedAuthorization::Reject(ScopedRejectReason::ChannelAccessGrantPermissionDenied),
    }
}

/// Announces the channel's current epoch key (ADR 0055 owner decision 20).
///
/// The channel must exist, else `Reject(UnknownChannel)`: like channel
/// access grants, an epoch id names no operation a `Pending` could point
/// to, so an unknown channel is a hard rejection within this closed
/// reduction rather than a named gap.
///
/// The announcement's own `previous_epoch_id` (an opaque
/// [`hub_core::ids::ChannelKeyEpochId`] hash, not an operation ID) is
/// resolved against the channel's currently recorded epoch, never a
/// broader history: only the current epoch's full body is retained, so
/// only it can be supplied to [`validate_channel_key_epoch_context`].
/// - No current epoch and no previous named: this is the first epoch;
///   `ChannelKeyEpochAnnouncementAction::validate_shape` already forces
///   `INITIAL` whenever `previous_epoch_id` is absent, so nothing further
///   to check here.
/// - No current epoch but a previous is named: this reduction has not
///   admitted a current epoch for this channel yet -- genuinely missing
///   evidence, not evidence that contradicts a claim, so `Pending`. There
///   is no operation ID to name (a `ChannelKeyEpochId` is not one), so the
///   missing list is deliberately empty; see the accompanying report.
/// - A current epoch exists but the announcement names no previous (or a
///   different one): the current epoch is definite, known evidence that
///   contradicts the claim, so `Reject`, never `Pending`. The same branch
///   also rejects the loser of two concurrent same-number announcements
///   once the winner has been admitted (see [`apply_admitted_governance`]).
/// - A current epoch exists and the announcement names exactly it: defer
///   to [`validate_channel_key_epoch_context`] for the strictly-increasing
///   epoch-number check and issuer/scope binding.
fn authorize_channel_key_epoch(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &ChannelKeyEpochAnnouncementAction,
) -> ScopedAuthorization {
    let body = &operation.unsigned.id_body;
    let Some(channel_id) = body.scope.channel_id else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
    };
    if !state.channels.contains_key(&channel_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnknownChannel);
    }
    let current = state.channel_key_epochs.get(&channel_id);
    let context_previous = match (action.previous_epoch_id, current) {
        (None, None) => None,
        (None, Some(_)) => {
            return ScopedAuthorization::Reject(
                ScopedRejectReason::ChannelKeyEpochAlreadyInitialized,
            );
        }
        (Some(_), None) => {
            return ScopedAuthorization::Pending {
                missing: Vec::new(),
            };
        }
        (Some(claimed), Some(current)) => {
            let Ok(current_id) = derive_channel_key_epoch_id(&current.epoch_id_body) else {
                return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
            };
            if claimed != current_id {
                return ScopedAuthorization::Reject(ScopedRejectReason::ChannelKeyEpochMismatch);
            }
            Some(&current.epoch_id_body)
        }
    };
    if validate_channel_key_epoch_context(operation, context_previous).is_err() {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidChannelKeyEpochContext);
    }
    match state.permission_of(body.author_account_id) {
        Some(permissions) if permissions.contains(RoomPermissions::MANAGE_CHANNELS) => {
            ScopedAuthorization::Admit
        }
        _ => ScopedAuthorization::Reject(ScopedRejectReason::ChannelKeyEpochPermissionDenied),
    }
}

/// Admits sealed channel epoch key grants for one epoch (ADR 0055 plan slice
/// S27b1, owner decision 26): up to `ROOM_CHANNEL_KEY_EPOCH_SEALED_GRANTS`
/// [`hub_core::channel_epoch_key_grant::ChannelEpochKeyGrant`]s, each already
/// bound (by [`validate_channel_key_epoch_sealed_context`]) to this
/// operation's own author as their grantor. Sits between
/// [`authorize_channel_access_granted`] and [`authorize_channel_key_epoch`]:
/// like the former, a grant whose `recipient_access_grant_operation_id` has
/// not arrived in this reduction yet is `Pending`, never `Reject`, and an
/// arrived-but-wrong reference is a hard, permanent mismatch (channel access
/// grants are admitted at most once per (channel, account) -- see
/// [`authorize_channel_access_granted`]'s own `ChannelAccessAlreadyGranted`
/// guard -- so once a referenced grant is admitted, whether it actually
/// matches its claimed target account can never later flip); like the
/// latter, `epoch_id` is resolved against the channel's own recorded current
/// epoch, never a broader history.
///
/// The channel must exist, else `Reject(UnknownChannel)` -- the same rule
/// [`authorize_channel_key_epoch`] itself uses. Unlike that announcement,
/// this action never *establishes* a channel's epoch, so there is no "no
/// current epoch yet, and none named" case to treat as a fresh genesis: with
/// no current epoch admitted at all, every sealed grant here is necessarily
/// evidence this reduction has not admitted yet, so the whole operation is
/// simply `Pending` with an empty missing list -- the same shape
/// [`authorize_channel_key_epoch`] itself already uses for "genuinely
/// missing evidence with no operation id to name".
fn authorize_channel_key_epoch_sealed(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &ChannelKeyEpochSealedAction,
) -> ScopedAuthorization {
    let body = &operation.unsigned.id_body;
    let Some(channel_id) = body.scope.channel_id else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
    };
    if !state.channels.contains_key(&channel_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnknownChannel);
    }
    if validate_channel_key_epoch_sealed_context(operation).is_err() {
        return ScopedAuthorization::Reject(
            ScopedRejectReason::InvalidChannelKeyEpochSealedContext,
        );
    }
    let Some(current) = state.channel_key_epochs.get(&channel_id) else {
        return ScopedAuthorization::Pending {
            missing: Vec::new(),
        };
    };
    let Ok(current_id) = derive_channel_key_epoch_id(&current.epoch_id_body) else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
    };
    if current_id != action.epoch_id {
        return ScopedAuthorization::Reject(ScopedRejectReason::ChannelKeyEpochMismatch);
    }
    let mut missing = Vec::new();
    for grant in action.grants.as_slice() {
        let aad = &grant.unsigned.aad;
        let access_grant_operation_id = aad.recipient_access_grant_operation_id;
        if !state.admitted.contains_key(&access_grant_operation_id) {
            missing.push((body.scope, access_grant_operation_id));
            continue;
        }
        if state.channel_access_grant(channel_id, aad.target_account_id)
            != Some(access_grant_operation_id)
        {
            return ScopedAuthorization::Reject(
                ScopedRejectReason::ChannelKeyEpochSealedAccessMismatch,
            );
        }
    }
    if !missing.is_empty() {
        return ScopedAuthorization::Pending { missing };
    }
    match state.permission_of(body.author_account_id) {
        Some(permissions) if permissions.contains(RoomPermissions::MANAGE_CHANNELS) => {
            ScopedAuthorization::Admit
        }
        _ => ScopedAuthorization::Reject(ScopedRejectReason::ChannelKeyEpochSealedPermissionDenied),
    }
}

/// Founds a category (ADR 0055 plan slice S20). `validate_category_created_context`
/// binds the carried id body to this operation's own scope (room match);
/// this function adds the two facts only the reducer's accumulated state
/// can supply: the derived identity must not already be admitted (mirrors
/// `authorize_channel_created`'s `ChannelAlreadyExists` guard -- a
/// collision only really happens on a replayed/duplicate operation, since
/// the id's nonce is random, but the check costs nothing and matches every
/// other "created" action's own defence in depth), and the author must
/// hold `manage_channels`.
fn authorize_category_created(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomCategoryCreatedAction,
) -> ScopedAuthorization {
    if validate_category_created_context(operation).is_err() {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidCategoryCreatedContext);
    }
    let Ok(category_id) = derive_room_category_id(&action.category) else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
    };
    if state.categories.contains_key(&category_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::CategoryAlreadyExists);
    }
    let body = &operation.unsigned.id_body;
    match state.permission_of(body.author_account_id) {
        Some(permissions) if permissions.contains(RoomPermissions::MANAGE_CHANNELS) => {
            ScopedAuthorization::Admit
        }
        _ => ScopedAuthorization::Reject(ScopedRejectReason::CategoryCreatePermissionDenied),
    }
}

/// Renames and/or moves a category (ADR 0055 plan slice S20). The category
/// must already be admitted, else `Reject(UnknownCategory)`: like a channel
/// access grant's channel id, `category_id` names no operation a `Pending`
/// could point to, so a category this reduction has never admitted is a
/// hard rejection rather than a named gap -- if the matching
/// `CATEGORY_CREATED` simply has not been folded yet this round,
/// `reduce_scoped_space`'s fixed-point loop retries this operation next
/// round once it has (exactly as an out-of-order `CHANNEL_ACCESS_GRANTED`
/// self-heals against a not-yet-admitted channel).
///
/// Deliberately does not compare against the category's current name/order
/// or reject an update to an already-archived category: see
/// `ScopedSpaceCategory`'s doc comment for why plain overwrite is this
/// action's entire concurrency story, and `RoomCategoryArchivedAction`'s
/// doc comment for why archival leaves a category's other fields alone.
fn authorize_category_updated(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomCategoryUpdatedAction,
) -> ScopedAuthorization {
    if !state.categories.contains_key(&action.category_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnknownCategory);
    }
    let body = &operation.unsigned.id_body;
    match state.permission_of(body.author_account_id) {
        Some(permissions) if permissions.contains(RoomPermissions::MANAGE_CHANNELS) => {
            ScopedAuthorization::Admit
        }
        _ => ScopedAuthorization::Reject(ScopedRejectReason::CategoryUpdatePermissionDenied),
    }
}

/// Archives a category (ADR 0055 plan slice S20), terminal like target
/// invite cancellation: the category must exist (`Reject(UnknownCategory)`,
/// same self-healing reasoning as `authorize_category_updated`) and must
/// not already be archived (`Reject(CategoryAlreadyArchived)`, mirroring
/// `TargetInviteAlreadyCancelled`). That second check is also this action's
/// entire concurrency story: two concurrent archives of the same category
/// both name the same, unambiguous terminal state, so whichever is first in
/// `reduce_scoped_space`'s canonical operation order is admitted and the
/// other is rejected as redundant -- deterministic without any additional
/// causal-descent bookkeeping the legacy (pre-scoped) category system needs
/// to distinguish a concurrent archive from a stale sequential one.
fn authorize_category_archived(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomCategoryArchivedAction,
) -> ScopedAuthorization {
    let Some(category) = state.categories.get(&action.category_id) else {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnknownCategory);
    };
    if category.archived {
        return ScopedAuthorization::Reject(ScopedRejectReason::CategoryAlreadyArchived);
    }
    let body = &operation.unsigned.id_body;
    match state.permission_of(body.author_account_id) {
        Some(permissions) if permissions.contains(RoomPermissions::MANAGE_CHANNELS) => {
            ScopedAuthorization::Admit
        }
        _ => ScopedAuthorization::Reject(ScopedRejectReason::CategoryArchivePermissionDenied),
    }
}

/// Places a channel in a category and/or an order (ADR 0055 plan slice
/// S20). The channel this placement lives in must exist
/// (`Reject(UnknownChannel)`, same shape as `authorize_channel_key_epoch`'s
/// own check), but `action.category_id` is deliberately **not** resolved
/// against [`ScopedSpaceState::category`] here, whether the id is unknown
/// to this reduction or names an archived category.
///
/// Owner decision 17 (ADR 0055, "scoped dependencies") forces `Pending`
/// only for a same-scope structural reference -- an operation's own
/// `previous_operation_id` or same-scope `causal_parents`, which
/// [`validate_governance_dependencies`] already applies uniformly to every
/// governance operation before this function ever runs. A placement's
/// `category_id` is neither of those: it is a cross-scope semantic
/// reference (this operation lives in the channel's own
/// `CHANNEL_AUTHORITY` scope; categories live in `SPACE_GOVERNANCE`) that
/// names no operation id a `Pending` verdict could point to, so decision 17
/// does not reach it, and this reducer does not invent a stall for it: an
/// admission budget that depended on Space-governance arrival order would
/// make a channel's visibility hostage to unrelated category timing, and a
/// hard rejection (the `UnknownChannel`-style treatment
/// `authorize_channel_access_granted` gives an unresolved channel id) would
/// make a channel's placement fail permanently just because its category
/// was created a moment later or was archived after the fact. Instead this
/// action is admitted whenever its own channel exists and the author holds
/// `manage_channels`, and the read side treats a `category_id` that
/// [`ScopedSpaceState::category`] does not resolve to a current, active
/// category as uncategorised (see [`ScopedChannelPlacement`]'s doc
/// comment) -- so a channel is never hidden by its category's state.
fn authorize_channel_placement_set(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    _action: &RoomChannelPlacementSetAction,
) -> ScopedAuthorization {
    let body = &operation.unsigned.id_body;
    let Some(channel_id) = body.scope.channel_id else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
    };
    if !state.channels.contains_key(&channel_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnknownChannel);
    }
    match state.permission_of(body.author_account_id) {
        Some(permissions) if permissions.contains(RoomPermissions::MANAGE_CHANNELS) => {
            ScopedAuthorization::Admit
        }
        _ => ScopedAuthorization::Reject(ScopedRejectReason::ChannelPlacementPermissionDenied),
    }
}

/// Sets or clears the Space's members-only avatar (ADR 0055 plan slice S24a,
/// owner decision 22). Unlike `authorize_category_created`/
/// `authorize_channel_created`, no dedicated context validator is needed:
/// `RoomSpaceAvatarSetAction` embeds no room-bound identity of its own to
/// bind (its `avatar`, when present, carries only the legacy image
/// reference and crypto material, not a scope or room selector), so there is
/// nothing beyond scope partition to check -- and that partition is already
/// enforced by `decode_room_scoped_control_action`'s own SPACE_GOVERNANCE-only
/// allow-list before this function is ever reached, exactly as it already is
/// for `authorize_target_invite_created`, which needs no separate scope
/// check for the identical reason. The Space owner holds every assignable
/// bit (including `manage_space`); an ordinary member holds only the
/// Space's default permissions and is refused. Concurrency is a plain
/// overwrite, exactly like `CategoryUpdated`/`ChannelPlacementSet`: see
/// [`apply_admitted_governance`]'s own `SpaceAvatarSet` arm.
fn authorize_space_avatar_set(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    let body = &operation.unsigned.id_body;
    match state.permission_of(body.author_account_id) {
        Some(permissions) if permissions.contains(RoomPermissions::MANAGE_SPACE) => {
            ScopedAuthorization::Admit
        }
        _ => ScopedAuthorization::Reject(ScopedRejectReason::SpaceAvatarPermissionDenied),
    }
}

/// Sets the Space's join policy (ADR 0055 plan slice S25a, owner decision
/// 23). Unlike `authorize_category_created`/`authorize_channel_created`, no
/// dedicated context validator is needed: `RoomSpaceJoinPolicySetAction`
/// embeds no room-bound identity of its own to bind -- it carries only a
/// closed policy code, not a scope or room selector -- so there is nothing
/// beyond scope partition to check, and that partition is already enforced
/// by `decode_room_scoped_control_action`'s own SPACE_GOVERNANCE-only
/// allow-list before this function is ever reached, exactly as it already is
/// for `authorize_space_avatar_set`. The Space owner holds every assignable
/// bit (including `manage_space`); an ordinary member holds only the Space's
/// default permissions and is refused. Concurrency is a plain overwrite,
/// exactly like `CategoryUpdated`/`ChannelPlacementSet`/`SpaceAvatarSet`: see
/// [`apply_admitted_governance`]'s own `SpaceJoinPolicySet` arm.
fn authorize_space_join_policy_set(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    let body = &operation.unsigned.id_body;
    match state.permission_of(body.author_account_id) {
        Some(permissions) if permissions.contains(RoomPermissions::MANAGE_SPACE) => {
            ScopedAuthorization::Admit
        }
        _ => ScopedAuthorization::Reject(ScopedRejectReason::SpaceJoinPolicyPermissionDenied),
    }
}

/// Common writer-lane context for `OPENED` and `MESSAGE_CREATED`: resolves
/// the exact (channel, account, access-grant) triple the operation's
/// `WRITER_LANE` scope claims, distinguishing genuinely missing evidence
/// (never seen anywhere in this reduction) from evidence that is present but
/// contradicts the claim (a real but mismatched grant).
fn writer_lane_context(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> Result<(RoomChannelId, AccountId, RoomOperationId), ScopedAuthorization> {
    let body = &operation.unsigned.id_body;
    let scope = body.scope;
    let (Some(channel_id), Some(account_id), Some(grant_id)) = (
        scope.channel_id,
        scope.subject_account_id,
        scope.authority_grant_id,
    ) else {
        return Err(ScopedAuthorization::Reject(
            ScopedRejectReason::InvalidWriterLaneScope,
        ));
    };
    let recorded = state
        .channel_access_grants
        .get(&(channel_id, account_id))
        .copied();
    if recorded != Some(grant_id) {
        let reference_scope = body
            .authority
            .channel_proof
            .map_or(scope, |proof| proof.scope);
        return if state.admitted.contains_key(&grant_id) {
            Err(ScopedAuthorization::Reject(
                ScopedRejectReason::WriterGrantMismatch,
            ))
        } else {
            Err(ScopedAuthorization::Pending {
                missing: vec![(reference_scope, grant_id)],
            })
        };
    }
    Ok((channel_id, account_id, grant_id))
}

/// Direct-dependency resolution for one writer-lane operation, generalising
/// the same structural rule `author_lane::scoped::validate_scoped_support_dependency`
/// checks against a signature-verified operation pair: same-lane
/// (account/device/device-generation) predecessors must be the exact next
/// sequence, same-lane causal parents must be strictly earlier, cross-lane
/// causal parents may be any order, and every dependency must resolve inside
/// this operation's own scope. This reducer takes already
/// signature-verified input, so it resolves dependencies against
/// [`ScopedSpaceState::admitted`] directly rather than through that helper's
/// `VerifiedScopedSupportSignature` wrapper.
fn validate_direct_dependencies(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> Result<(), ScopedAuthorization> {
    let body = &operation.unsigned.id_body;
    let mut candidates = body.causal_parents.as_slice().to_vec();
    if let Some(previous) = body.previous_operation_id {
        candidates.push(previous);
    }
    candidates.sort_unstable();
    candidates.dedup();

    let mut missing = Vec::new();
    for candidate_id in candidates {
        let Some(parent) = state.admitted.get(&candidate_id) else {
            missing.push((body.scope, candidate_id));
            continue;
        };
        let parent_body = &parent.unsigned.id_body;
        if parent_body.scope != body.scope {
            return Err(ScopedAuthorization::Reject(
                ScopedRejectReason::CrossScopeDependency,
            ));
        }
        let is_previous = body.previous_operation_id == Some(candidate_id);
        let same_lane = parent_body.author_account_id == body.author_account_id
            && parent_body.author_device_id == body.author_device_id
            && parent_body.author_device_generation == body.author_device_generation;
        if is_previous {
            if !same_lane || parent_body.author_seq.checked_add(1) != Some(body.author_seq) {
                return Err(ScopedAuthorization::Reject(
                    ScopedRejectReason::InvalidWriterLanePredecessor,
                ));
            }
        } else if same_lane && parent_body.author_seq >= body.author_seq {
            return Err(ScopedAuthorization::Reject(
                ScopedRejectReason::InvalidWriterLanePredecessor,
            ));
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(ScopedAuthorization::Pending { missing })
    }
}

/// Admits a `WRITER_LANE_CONTROL` `OPENED`: the device's own writer lane
/// context and direct dependencies, exactly as [`authorize_message_created`]
/// checks them for a create, and nothing more. An `OPENED` for a device lane
/// that is already open is admitted as an idempotent no-op (ADR 0055 plan
/// slice S28b) -- its apply is a set insert -- never rejected: rejecting it
/// would make whichever of two concurrent opens folds first the admitted
/// one, so what is admitted, and everything chained after the other open,
/// would depend on fold order.
fn authorize_writer_lane_control(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    // ROLLED/REPAIRED transitions decode to a different, larger payload shape
    // than OPENED; rollover/repair is deferred (M04), so anything this OPENED
    // decoder rejects is out of this slice's scope, not a panic.
    if decode_room_scoped_writer_opened(operation).is_err() {
        return ScopedAuthorization::Reject(ScopedRejectReason::Unsupported);
    }
    if let Err(verdict) = writer_lane_context(state, operation) {
        return verdict;
    }
    if let Err(verdict) = validate_direct_dependencies(state, operation) {
        return verdict;
    }
    ScopedAuthorization::Admit
}

fn authorize_message(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    let publication = match decode_scoped_channel_publication(operation) {
        Ok(publication) => publication,
        Err(_) => return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload),
    };
    match publication.kind {
        ChannelPublicationKind::MESSAGE_CREATED => authorize_message_created(state, operation),
        ChannelPublicationKind::MESSAGE_EDITED => {
            authorize_message_edited(state, operation, &publication)
        }
        // Attachments ride this same MESSAGE operation kind as a distinct
        // publication kind (ADR 0055 plan slice S23, owner decision 21): see
        // `authorize_attachment`.
        ChannelPublicationKind::ATTACHMENT => authorize_attachment(state, operation),
        // `decode_scoped_channel_publication` already rejects a METADATA
        // publication carried by a MESSAGE-kind envelope -- the only way
        // this function is ever reached -- so every publication kind this
        // match can actually see on honest input is covered above. This arm
        // exists only because `ChannelPublicationKind` is a bounded newtype
        // over `u16`, not a real exhaustive enum the compiler can check
        // without one.
        _ => ScopedAuthorization::Reject(ScopedRejectReason::Unsupported),
    }
}

fn authorize_message_created(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    if let Err(verdict) = writer_lane_context(state, operation) {
        return verdict;
    }
    if let Err(verdict) = validate_direct_dependencies(state, operation) {
        return verdict;
    }
    ScopedAuthorization::Admit
}

/// Admits an `ATTACHMENT` publication (ADR 0055 plan slice S23, owner
/// decision 21): an attachment's own immutable channel-object publication in
/// its creator's writer scope. Exactly [`authorize_message_created`]'s own
/// checks -- the same [`writer_lane_context`] and
/// [`validate_direct_dependencies`] a `MESSAGE_CREATED` passes -- and nothing
/// more, because `decode_scoped_channel_publication` (already run by the
/// caller, `authorize_message`) and `ChannelObjectPublication::validate_shape`
/// (via `ChannelObjectIdentity::validate_shape`'s `ATTACHMENT` branch) have
/// already forced this operation into the author's own `WRITER_LANE` scope
/// with no message identity before this function ever runs. There is no
/// edit/create-pair context to resolve here the way
/// [`authorize_message_edited`] resolves one: an attachment is immutable, one
/// publication is its entire history.
///
/// **What this deliberately does not do, and why.** An attachment
/// *reference* -- which message points at this origin, under what file name,
/// media type and size -- lives inside that message's own encrypted payload
/// (`hub_core::channel_message_payload::ChannelMessageAttachmentReference`),
/// and this reducer decrypts nothing; it only ever sees signed operations and
/// the plaintext canonical bodies carried directly on them. So this function,
/// and [`ScopedSpaceState::attachment_origin`] which records its result, only
/// ever decide "is this operation an admitted `ATTACHMENT` publication, and
/// in which channel and writer scope". They do not and cannot decide whether
/// some message's reference actually binds this origin in the same channel,
/// whether a tombstone on that message disables the reference, or whether
/// this attachment is still referenced by any live message at all -- those
/// are all resolved later, by the layer that decrypts message payloads (a
/// later ADR 0055 plan slice S23 part, in `hub-app`). Nothing here, or
/// anywhere else in this reducer, adds a field to any signed carrier that
/// would expose a reference (its file name, media type or size) in
/// plaintext: that would leak those facts outside the message key, which
/// owner decision 21 forbids. Deleting an attachment origin itself is
/// likewise out of scope here -- a tombstone only ever targets a
/// `MESSAGE_CREATED` (see [`authorize_moderation`] and
/// `hub_core::channel_tombstone`) -- so a message's references, not the
/// origin publication, are what the decrypting read side disables.
fn authorize_attachment(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    if let Err(verdict) = writer_lane_context(state, operation) {
        return verdict;
    }
    if let Err(verdict) = validate_direct_dependencies(state, operation) {
        return verdict;
    }
    ScopedAuthorization::Admit
}

/// Admits a `MESSAGE_EDITED` publication (ADR 0055 plan slice S21): a
/// revision of an already-admitted `MESSAGE_CREATED` in the same message
/// identity. The fresh object nonce a revision carries already gives it an
/// independent content key (see `derive_channel_message_key` in
/// `hub-crypto`), so this function's whole job is admission, not crypto.
///
/// Checks run in this order, each for its own reason:
///
/// 1. **The editor's own writer lane and direct dependencies**, exactly as
///    [`authorize_message_created`] checks them for a create: structurally
///    an edit is just another operation in its author's own `WRITER_LANE`
///    chain, and needs the same evidence a create does before anything
///    about *which* message it edits is even considered.
/// 2. **The referenced create is admitted.** `original_create_operation_id`
///    is a [`RoomOperationId`] reference, the same shape of evidence
///    `authorize_target_invite_accepted`'s `invite_operation_id` and
///    `authorize_channel_access_granted`'s `subject_membership_operation_id`
///    already resolve against [`ScopedSpaceState::admitted`]: absent means
///    "not in this reduction yet", not "wrong", so this is `Pending` naming
///    the exact id, never a hard `Reject`. Owner decision 17 (ADR 0055,
///    "scoped dependencies") only *forces* `Pending` for a same-scope
///    structural reference (`previous_operation_id`/same-scope
///    `causal_parents`); it does not reach a cross-carrier semantic
///    reference like this one, the same distinction
///    `authorize_channel_placement_set`'s doc comment draws for a
///    placement's `category_id`. But unlike that `category_id`, this
///    reference names an operation, and step 4 below cannot be decided
///    without it (the create is what tells us who the message's author is).
///    So this reducer extends decision 17's non-punitive-on-reordering
///    treatment to this reference too, on the same reasoning the two
///    governance examples above already establish: missing evidence that
///    may simply not have arrived yet must not turn a valid edit into a
///    permanent rejection. It cannot stall forever, because the create is
///    admitted or rejected entirely on its own terms the moment it arrives,
///    and `reduce_scoped_space`'s fixed-point loop then retries this edit
///    automatically.
///
///    This particular reference happens to be same-scope in practice (an
///    edit and its create both end up in the editor's own `WRITER_LANE`,
///    since step 4 forces editor == author) -- but that is a consequence of
///    this action's own rule, not of decision 17 reaching further than the
///    governance cases above. Contrast [`authorize_moderation`], whose
///    equivalent reference is routinely cross-scope.
/// 3. **[`validate_channel_message_edit_context`] accepts the pair**: kind
///    checks, the exact create-operation-id binding, matching message
///    identity, a genuinely different content id. A pair that fails this is
///    definite, known-bad evidence, not something a later arrival could
///    fix, so `Reject`, never `Pending`.
/// 4. **The editor is the original author.** `hub-core`'s own identity shape
///    rules (`ChannelObjectIdentity::validate_shape`'s
///    `message.author_account_id == self.author_account_id` rule, combined
///    with `decode_scoped_channel_publication`'s envelope/identity
///    cross-check) already make it impossible to construct a *shape-valid*
///    edit whose message identity resolves to someone else's create and
///    still pass step 3 -- so on honest wire data this can never actually
///    fire. It stays an explicit, direct comparison of the two operations'
///    own `author_account_id` anyway, the same belt-and-suspenders choice
///    [`writer_lane_context`] already makes for the grant it resolves:
///    "nobody edits someone else's message, whatever their permissions" is a
///    rule this reducer states plainly, not one a reader has to re-derive
///    from a chain of shape invariants in a different crate.
///
/// Deliberately **not** checked: whether the message is already deleted
/// (ADR 0055 plan slice S28b). An edit of a deleted message is admitted like
/// any other: rejecting it would make admission depend on whether the
/// tombstone happened to fold first, and [`extend_scoped_space`] relies on
/// no message-kind admission ever depending on fold order. Delete still
/// beats edit, on read -- [`ScopedSpaceState::is_message_deleted`] wins over
/// [`ScopedSpaceState::message_edit`] whatever the latter reports (see
/// [`ScopedSpaceState`]'s `deleted_messages` field doc comment). Refusing to
/// *author* such an edit is a caller's own rule, not an admission rule.
fn authorize_message_edited(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    publication: &ChannelObjectPublication,
) -> ScopedAuthorization {
    if let Err(verdict) = writer_lane_context(state, operation) {
        return verdict;
    }
    if let Err(verdict) = validate_direct_dependencies(state, operation) {
        return verdict;
    }
    let body = &operation.unsigned.id_body;
    // `ChannelObjectPublication::validate_shape`, already run by the
    // caller's `decode_scoped_channel_publication`, forces this to `Some`
    // whenever `publication.kind` is `MESSAGE_EDITED`.
    let Some(create_operation_id) = publication.original_create_operation_id else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
    };
    let Some(original) = state.admitted.get(&create_operation_id) else {
        let scope = body
            .authority
            .channel_proof
            .map_or(body.scope, |proof| proof.scope);
        return ScopedAuthorization::Pending {
            missing: vec![(scope, create_operation_id)],
        };
    };
    if validate_channel_message_edit_context(operation, original).is_err() {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidMessageEditContext);
    }
    if original.unsigned.id_body.author_account_id != body.author_account_id {
        return ScopedAuthorization::Reject(ScopedRejectReason::MessageEditAuthorMismatch);
    }
    ScopedAuthorization::Admit
}

/// Admits a `MODERATION` operation carrying a channel message tombstone
/// (ADR 0055 plan slice S21): deletes an already-admitted message, possibly
/// on behalf of an actor other than its author.
///
/// Checks mirror [`authorize_message_edited`], with the differences that
/// function's own doc comment predicts:
///
/// 1. **The actor's own writer lane and direct dependencies.**
///    `decode_scoped_channel_tombstone` already requires this operation's
///    own scope to be a `WRITER_LANE` (and, via
///    `RoomScopedOperationIdBody::validate_shape`, that lane's subject is
///    the actor) and same-channel with the message it targets -- see that
///    function's own doc comment for exactly what it enforces, which this
///    function does not repeat. It is the *actor's* lane, not the message
///    author's, whenever they differ, so a moderator deletes through their
///    own chain, never the victim's.
/// 2. **The target create is admitted**, else `Pending` naming it -- same
///    reasoning as [`authorize_message_edited`] step 2: a
///    [`RoomOperationId`] reference this reducer cannot decide the
///    operation without (here, to learn the message's author for step 4),
///    so absence is missing evidence, not contradicted evidence. Unlike an
///    edit's reference to its own create, this one is routinely
///    **cross-scope**: the tombstone lives in the actor's own
///    `WRITER_LANE`, but the create it names lives in the *original
///    author's* `WRITER_LANE` -- a different scope whenever the actor is
///    not the author. Decision 17 does not distinguish same- from
///    cross-scope operation-id references -- it simply does not reach a
///    semantic reference like this one either way (see
///    [`authorize_message_edited`] step 2) -- so this reducer applies the
///    identical "missing evidence, not contradicted evidence" reasoning
///    regardless of which side of that split a given tombstone lands on.
///    The scope named in the `Pending` tuple is the best this reducer can
///    state without the very evidence it is waiting for: the channel
///    authority scope every `WRITER_LANE` operation's own authority already
///    proves (`body.authority.channel_proof`, guaranteed `Some` for a
///    `WRITER_LANE` operation by `RoomScopedOperationAuthority::validate_shape`),
///    not the exact writer lane the create turns out to live in -- this
///    reducer cannot name that lane yet because it does not yet know the
///    author, which is exactly the fact it is waiting on the create to
///    supply. This cannot stall forever: the create is admitted or rejected
///    entirely on its own terms the moment it arrives, independent of this
///    tombstone, and `reduce_scoped_space`'s fixed-point loop retries this
///    operation automatically once it has.
/// 3. **[`validate_channel_tombstone_context`] accepts the pair**: the
///    create really is a `MESSAGE_CREATED`, the tombstone's claimed
///    operation id really is the create's, and the create's message
///    identity really is the one the tombstone names. Known-bad evidence,
///    so `Reject`, never `Pending`.
/// 4. **The actor holds deletion authority**: either they are the message's
///    own author (deleting your own message needs no extra bit, the same
///    way every self-service action in this reducer works), or they hold
///    [`RoomPermissions::DELETE_OTHERS_MESSAGES`] under the state folded so
///    far -- checked the same way every other permission bit in this module
///    is, through [`ScopedSpaceState::permission_of`].
///
/// Deliberately **not** checked: whether the message is already deleted
/// (ADR 0055 plan slice S28b). A second tombstone for the same create is
/// admitted as an idempotent no-op -- [`apply_admitted_moderation`] only
/// inserts into a set -- rather than rejected the way a second
/// `CATEGORY_ARCHIVED` is: rejecting it would make which of two concurrent
/// tombstones is admitted, and everything chained after the other one,
/// depend on fold order, which [`extend_scoped_space`] relies on never
/// happening for a message-kind operation.
fn authorize_moderation(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    let tombstone = match decode_scoped_channel_tombstone(operation) {
        Ok(tombstone) => tombstone,
        Err(_) => return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload),
    };
    if let Err(verdict) = writer_lane_context(state, operation) {
        return verdict;
    }
    if let Err(verdict) = validate_direct_dependencies(state, operation) {
        return verdict;
    }
    let body = &operation.unsigned.id_body;
    let create_operation_id = tombstone.original_create_operation_id;
    let Some(original) = state.admitted.get(&create_operation_id) else {
        let scope = body
            .authority
            .channel_proof
            .map_or(body.scope, |proof| proof.scope);
        return ScopedAuthorization::Pending {
            missing: vec![(scope, create_operation_id)],
        };
    };
    if validate_channel_tombstone_context(operation, original).is_err() {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidMessageTombstoneContext);
    }
    let original_author = original.unsigned.id_body.author_account_id;
    let actor = body.author_account_id;
    let may_delete = actor == original_author
        || state.permission_of(actor).is_some_and(|permissions| {
            permissions.contains(RoomPermissions::DELETE_OTHERS_MESSAGES)
        });
    if !may_delete {
        return ScopedAuthorization::Reject(ScopedRejectReason::MessageDeletePermissionDenied);
    }
    ScopedAuthorization::Admit
}

/// Applies an operation `authorize_scoped_operation` has already admitted.
/// Trusts that admission without re-checking it, and never fails: every
/// value it reads back out has already round-tripped through decoding once
/// during authorization. An `OPENED` for a device lane that is already open
/// is a no-op set insert (see [`authorize_writer_lane_control`]).
fn apply_admitted_operation(
    state: &mut ScopedSpaceState,
    operation: Arc<SignedRoomScopedOperation>,
) {
    let operation_id = operation.unsigned.operation_id;
    let body = &operation.unsigned.id_body;
    match body.operation_kind {
        RoomOperationKind::GOVERNANCE => {
            apply_admitted_governance(state, &operation, operation_id, body);
        }
        RoomOperationKind::WRITER_LANE_CONTROL => {
            if let (Some(channel_id), Some(account_id), Some(grant_id)) = (
                body.scope.channel_id,
                body.scope.subject_account_id,
                body.scope.authority_grant_id,
            ) {
                state
                    .writer_lanes
                    .entry((channel_id, account_id, grant_id))
                    .or_default()
                    .insert((body.author_device_id, body.author_device_generation));
            }
        }
        RoomOperationKind::MESSAGE => apply_admitted_message(state, &operation, operation_id),
        RoomOperationKind::MODERATION => apply_admitted_moderation(state, &operation),
        _ => {}
    }
    state.admitted.insert(operation_id, operation);
}

/// `MESSAGE_CREATED` needs no bookkeeping beyond `admitted` itself (its own
/// `apply_admitted_operation` insert, right after this call returns).
/// `MESSAGE_EDITED` records its create's winning edit: the greater of the
/// current winner's and this edit's `(created_at_ms, operation_id)`, the G9
/// order (ADR 0055 plan slice S28b). Comparing keys, rather than letting the
/// last edit applied overwrite the rest the way `CategoryUpdated`'s fields
/// do, makes the winner the same whatever order the edits fold in -- across
/// [`extend_scoped_space`] calls as much as within one canonical order.
/// `ATTACHMENT` (ADR 0055 plan slice S23, owner decision 21) records its own
/// origin: a plain first-write, since `authorize_attachment` already
/// required a fresh `WRITER_LANE` operation id, which cannot collide with
/// one already admitted.
fn apply_admitted_message(
    state: &mut ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    operation_id: RoomOperationId,
) {
    let Ok(publication) = decode_scoped_channel_publication(operation) else {
        return;
    };
    let body = &operation.unsigned.id_body;
    match publication.kind {
        ChannelPublicationKind::MESSAGE_EDITED => {
            if let Some(create_operation_id) = publication.original_create_operation_id {
                let key = (body.created_at_ms, operation_id);
                let winner = state
                    .message_edits
                    .entry(create_operation_id)
                    .or_insert(key);
                if key > *winner {
                    *winner = key;
                }
            }
        }
        ChannelPublicationKind::ATTACHMENT => {
            if let (Some(channel_id), Some(account_id), Some(grant_id)) = (
                body.scope.channel_id,
                body.scope.subject_account_id,
                body.scope.authority_grant_id,
            ) {
                state.attachment_origins.insert(
                    operation_id,
                    ScopedAttachmentOrigin {
                        channel_id,
                        account_id,
                        writer_grant_operation_id: grant_id,
                    },
                );
            }
        }
        _ => {}
    }
}

/// Records a tombstone's target as deleted: a set insert, so a second
/// tombstone for the same create (admitted as an idempotent no-op, see
/// [`authorize_moderation`]) changes nothing, and the order two tombstones
/// fold in never matters.
fn apply_admitted_moderation(state: &mut ScopedSpaceState, operation: &SignedRoomScopedOperation) {
    let Ok(tombstone) = decode_scoped_channel_tombstone(operation) else {
        return;
    };
    state
        .deleted_messages
        .insert(tombstone.original_create_operation_id);
}

fn apply_admitted_governance(
    state: &mut ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    operation_id: RoomOperationId,
    body: &RoomScopedOperationIdBody,
) {
    let Ok(decoded) = decode_room_scoped_control_action(operation) else {
        return;
    };
    match decoded {
        DecodedRoomScopedControlAction::SpaceCreated(action) => {
            state
                .memberships
                .insert(action.genesis.creator_account_id, operation_id);
            state.genesis = Some(ScopedSpaceGenesis {
                owner_account_id: action.genesis.creator_account_id,
                name: action.name,
                default_member_permissions: action.default_member_permissions,
                operation_id,
            });
        }
        DecodedRoomScopedControlAction::ChannelCreated(action) => {
            if let Some(channel_id) = body.scope.channel_id {
                state.channels.insert(
                    channel_id,
                    ScopedSpaceChannel {
                        operation_id,
                        name: action.name,
                    },
                );
            }
        }
        DecodedRoomScopedControlAction::TargetInviteCreated(action) => {
            state.invites.insert(
                operation_id,
                ScopedSpaceInvite {
                    issuer_account_id: body.author_account_id,
                    target_account_id: action.target_account_id,
                    issued_at_ms: body.created_at_ms,
                    expires_at_ms: action.expires_at_ms,
                    accepted_by: None,
                    cancelled: false,
                },
            );
        }
        DecodedRoomScopedControlAction::TargetInviteAccepted(action) => {
            if let Some(invite) = state.invites.get_mut(&action.invite_operation_id) {
                invite.accepted_by = Some(operation_id);
            }
            state
                .memberships
                .insert(action.target_account_id, operation_id);
        }
        DecodedRoomScopedControlAction::TargetInviteCancelled(action) => {
            if let Some(invite) = state.invites.get_mut(&action.invite_operation_id) {
                invite.cancelled = true;
            }
        }
        DecodedRoomScopedControlAction::ChannelAccessGranted(action) => {
            if let Some(channel_id) = body.scope.channel_id {
                state
                    .channel_access_grants
                    .insert((channel_id, action.subject_account_id), operation_id);
            }
        }
        DecodedRoomScopedControlAction::ChannelKeyEpoch(action) => {
            if let Some(channel_id) = body.scope.channel_id {
                state.channel_key_epochs.insert(
                    channel_id,
                    ScopedChannelKeyEpoch {
                        epoch_id_body: action.epoch,
                        epoch: action.epoch.epoch,
                        operation_id,
                    },
                );
            }
        }
        // `authorize_category_created` already rejected a colliding id, so
        // this insert is a plain first-write; `derive_room_category_id`
        // failing here would mean the payload changed shape between
        // authorization and application, which cannot happen within one
        // `reduce_scoped_space` call (see this function's own doc comment).
        DecodedRoomScopedControlAction::CategoryCreated(action) => {
            if let Ok(category_id) = derive_room_category_id(&action.category) {
                state.categories.insert(
                    category_id,
                    ScopedSpaceCategory {
                        operation_id,
                        name: action.name,
                        order_key: action.order_key,
                        archived: false,
                    },
                );
            }
        }
        // Plain field overwrite, applied in `reduce_scoped_space`'s
        // canonical order: see `ScopedSpaceCategory`'s doc comment for why
        // that alone makes concurrent updates fold deterministically.
        DecodedRoomScopedControlAction::CategoryUpdated(action) => {
            if let Some(category) = state.categories.get_mut(&action.category_id) {
                if let Some(name) = action.name {
                    category.name = name;
                }
                if let Some(order_key) = action.order_key {
                    category.order_key = order_key;
                }
            }
        }
        // Only the `archived` flag; name and order_key are left exactly as
        // last admitted (see `ScopedSpaceCategory`'s doc comment).
        DecodedRoomScopedControlAction::CategoryArchived(action) => {
            if let Some(category) = state.categories.get_mut(&action.category_id) {
                category.archived = true;
            }
        }
        // Plain overwrite, same rule as CategoryUpdated: the channel's
        // scope (not the action) supplies which channel this placement is
        // for, exactly as ChannelAccessGranted/ChannelKeyEpoch read their
        // channel id from `body.scope.channel_id` rather than the action.
        DecodedRoomScopedControlAction::ChannelPlacementSet(action) => {
            if let Some(channel_id) = body.scope.channel_id {
                state.channel_placements.insert(
                    channel_id,
                    ScopedChannelPlacement {
                        category_id: action.category_id,
                        order_key: action.order_key,
                    },
                );
            }
        }
        // Plain overwrite, same rule as CategoryUpdated/ChannelPlacementSet:
        // a `None` avatar overwrites to "no avatar", an ordinary outcome,
        // not a distinct "clear" operation.
        DecodedRoomScopedControlAction::SpaceAvatarSet(action) => {
            state.space_avatar = action.avatar.map(|avatar| ScopedSpaceAvatarState {
                operation_id,
                avatar,
            });
        }
        // Plain overwrite, same rule as CategoryUpdated/ChannelPlacementSet/
        // SpaceAvatarSet: whichever SPACE_JOIN_POLICY_SET
        // `reduce_scoped_space`'s canonical order applies last wins.
        DecodedRoomScopedControlAction::SpaceJoinPolicySet(action) => {
            state.join_policy = Some(ScopedSpaceJoinPolicyState {
                operation_id,
                policy: action.policy,
            });
        }
        // Unlike the plain-overwrite fields above, "whichever
        // `reduce_scoped_space` applies last wins" is not this field's rule:
        // see `ScopedSpaceState`'s own `channel_epoch_key_grants` doc
        // comment for why the smaller operation id is kept regardless of
        // fold order.
        DecodedRoomScopedControlAction::ChannelKeyEpochSealed(action) => {
            let epoch_id = action.epoch_id;
            for grant in action.grants.into_inner() {
                let key = (epoch_id, grant.unsigned.aad.target_device_id);
                let keep_new = match state.channel_epoch_key_grants.get(&key) {
                    Some((existing_operation_id, _)) => operation_id < *existing_operation_id,
                    None => true,
                };
                if keep_new {
                    state
                        .channel_epoch_key_grants
                        .insert(key, (operation_id, grant));
                }
            }
        }
        DecodedRoomScopedControlAction::Denial(_)
        | DecodedRoomScopedControlAction::ObservedUnban(_)
        | DecodedRoomScopedControlAction::PublicDenialCutoff(_) => {}
    }
}

#[cfg(test)]
#[path = "scoped_space_tests.rs"]
mod tests;
