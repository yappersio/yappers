//! Pure, deterministic authority reducer for one Space on the scoped
//! protocol, genesis generation only (ADR 0055, plan slice S3).
//!
//! [`reduce_scoped_space`] takes an unordered set of structurally valid,
//! signature-verified [`SignedRoomScopedOperation`]s for one room and folds
//! them into a [`ScopedSpaceState`]. The result is identical for any
//! permutation of the input: operations are first placed into one canonical
//! order (a topological sort over `previous_operation_id`/`causal_parents`,
//! tie-broken by operation ID, independent of input order), then repeatedly
//! evaluated in that order until a full pass admits nothing new, which makes
//! the final state a deterministic fixed point of the input set rather than
//! of its arrival order.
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
//! `hub-core`, bans/revokes, writer-lane rollover/repair, message edits or
//! deletes, or any generation beyond genesis. Every one of those is a typed
//! [`ScopedRejectReason::Unsupported`] rejection, never a panic.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    channel_key_epoch::{ChannelKeyEpochIdBody, derive_channel_key_epoch_id},
    channel_publication::{ChannelPublicationKind, decode_scoped_channel_publication},
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    room::RoomName,
    room_channel::RoomChannelName,
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        ChannelKeyEpochAnnouncementAction, DecodedRoomScopedControlAction,
        RoomChannelAccessGrantedAction, RoomTargetInviteAcceptanceAction,
        RoomTargetInviteCancellationAction, decode_room_scoped_control_action,
        validate_channel_created_context, validate_channel_key_epoch_context,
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
    /// Every admitted operation, keyed by ID, retained so a later operation
    /// can resolve a direct dependency or a target-invite/channel-access
    /// reference against the exact evidence that admitted it.
    admitted: BTreeMap<RoomOperationId, SignedRoomScopedOperation>,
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
    #[error("this device has already opened a writer lane for this channel access grant")]
    WriterLaneAlreadyOpened,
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
}

/// Error from [`reduce_scoped_space`] itself, before any per-operation
/// authorization runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ScopedSpaceError {
    #[error("scoped space operation count {actual} exceeds the maximum of {limit}")]
    OperationLimit { actual: usize, limit: usize },
    #[error("scoped space operation belongs to a different room than requested")]
    WrongRoom,
}

/// Folds an unordered, structurally valid, signature-verified set of scoped
/// operations for `room_id` into a [`ScopedSpaceState`]. Deterministic and
/// permutation-invariant: see the module documentation.
pub fn reduce_scoped_space(
    room_id: RoomId,
    operations: &[SignedRoomScopedOperation],
) -> Result<ScopedSpaceState, ScopedSpaceError> {
    if operations.len() > MAX_SCOPED_SPACE_OPERATIONS {
        return Err(ScopedSpaceError::OperationLimit {
            actual: operations.len(),
            limit: MAX_SCOPED_SPACE_OPERATIONS,
        });
    }
    let mut by_id: BTreeMap<RoomOperationId, &SignedRoomScopedOperation> = BTreeMap::new();
    for operation in operations {
        if operation.unsigned.id_body.scope.room_id != room_id {
            return Err(ScopedSpaceError::WrongRoom);
        }
        by_id
            .entry(operation.unsigned.operation_id)
            .or_insert(operation);
    }

    let order = canonical_operation_order(&by_id);
    let mut state = ScopedSpaceState::empty(room_id);
    let mut admitted_ids: BTreeSet<RoomOperationId> = BTreeSet::new();

    // Fixed-point rounds: an operation that is not yet admittable (Pending or
    // even a currently-Reject-worthy ordering artifact, such as a channel
    // creation evaluated before its Space genesis) is simply retried next
    // round, so a decision only ever hardens once the state stops changing.
    loop {
        let mut progressed = false;
        for operation_id in &order {
            if admitted_ids.contains(operation_id) {
                continue;
            }
            let Some(operation) = by_id.get(operation_id).copied() else {
                continue;
            };
            if let ScopedAuthorization::Admit = authorize_scoped_operation(&state, operation) {
                apply_admitted_operation(&mut state, operation);
                admitted_ids.insert(*operation_id);
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }

    for operation_id in &order {
        if admitted_ids.contains(operation_id) {
            continue;
        }
        let Some(operation) = by_id.get(operation_id).copied() else {
            continue;
        };
        if let ScopedAuthorization::Reject(reason) = authorize_scoped_operation(&state, operation) {
            state.rejected.insert(*operation_id, reason);
        }
    }

    Ok(state)
}

/// A topological order over `previous_operation_id`/`causal_parents` edges
/// restricted to operations present in `by_id`, tie-broken by operation ID.
/// This depends only on the operation *set*, never on `by_id`'s iteration or
/// the caller's original input order, which is what makes
/// [`reduce_scoped_space`]'s fixed point permutation-invariant. A cycle
/// (malformed or adversarial input; unreachable through validly signed
/// chains) leaves its members out of the topological prefix; they are
/// appended afterwards in ID order so every operation is still scheduled
/// exactly once.
fn canonical_operation_order(
    by_id: &BTreeMap<RoomOperationId, &SignedRoomScopedOperation>,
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
        _ => ScopedAuthorization::Reject(ScopedRejectReason::Unsupported),
    }
}

fn authorize_governance(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    let missing = missing_same_scope_dependencies(state, operation);
    if !missing.is_empty() {
        return ScopedAuthorization::Pending { missing };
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
/// by a downstream check — such as permission — that would otherwise blame
/// the wrong cause for an operation that simply has not seen its
/// predecessor yet. Unlike [`validate_direct_dependencies`], this does not
/// check sequence continuity or reject a resolved-but-wrong-scope
/// reference: this slice has no per-device chain-continuity rule for
/// governance-scope operations (see the accompanying report).
fn missing_same_scope_dependencies(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> Vec<(RoomScopeIdBody, RoomOperationId)> {
    let body = &operation.unsigned.id_body;
    let mut candidates = body.causal_parents.as_slice().to_vec();
    if let Some(previous) = body.previous_operation_id {
        candidates.push(previous);
    }
    candidates.sort_unstable();
    candidates.dedup();
    candidates
        .into_iter()
        .filter(|id| !state.admitted.contains_key(id))
        .map(|id| (body.scope, id))
        .collect()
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
    let (channel_id, account_id, grant_id) = match writer_lane_context(state, operation) {
        Ok(context) => context,
        Err(verdict) => return verdict,
    };
    if let Err(verdict) = validate_direct_dependencies(state, operation) {
        return verdict;
    }
    let body = &operation.unsigned.id_body;
    let device_lane = (body.author_device_id, body.author_device_generation);
    let already_opened = state
        .writer_lanes
        .get(&(channel_id, account_id, grant_id))
        .is_some_and(|devices| devices.contains(&device_lane));
    if already_opened {
        return ScopedAuthorization::Reject(ScopedRejectReason::WriterLaneAlreadyOpened);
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
    if publication.kind != ChannelPublicationKind::MESSAGE_CREATED {
        // Edits, attachments and deletes/tombstones are deferred (M07/M10).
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

/// Applies an operation `authorize_scoped_operation` has already admitted.
/// Trusts that admission without re-checking it, and never fails: every
/// value it reads back out has already round-tripped through decoding once
/// during authorization.
fn apply_admitted_operation(state: &mut ScopedSpaceState, operation: &SignedRoomScopedOperation) {
    let operation_id = operation.unsigned.operation_id;
    let body = &operation.unsigned.id_body;
    match body.operation_kind {
        RoomOperationKind::GOVERNANCE => {
            apply_admitted_governance(state, operation, operation_id, body);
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
        _ => {}
    }
    state.admitted.insert(operation_id, operation.clone());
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
        DecodedRoomScopedControlAction::Denial(_)
        | DecodedRoomScopedControlAction::ObservedUnban(_)
        | DecodedRoomScopedControlAction::PublicDenialCutoff(_) => {}
    }
}
