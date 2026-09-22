//! Pure and store-only helpers shared by every scoped-room authoring and
//! import path in [`super`] (ADR 0055 plan slice S6): partition/scope
//! identity builders, genesis-generation proof construction, per-scope
//! author-chain and causal-parent derivation, and channel-membership
//! enumeration. Nothing here signs, authorizes or commits an operation --
//! that stays in `mod.rs`, next to the per-action shape it produces.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    fractional_index::OrderKey,
    ids::{
        AccountId, DeviceId, RoomCategoryId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId,
    },
    room_permissions::RoomPermissions,
    room_scope::{
        RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind, derive_room_scope_generation_id,
        derive_room_scope_id,
    },
    room_scope_frontier::{build_room_scope_frontier, derive_room_scope_frontier_commitment},
    room_scoped_control::{DecodedRoomScopedControlAction, decode_room_scoped_control_action},
    room_scoped_operation::{
        RoomScopeProofReference, RoomScopedGrantKind, RoomScopedGrantReference,
        RoomScopedOperationAuthority, SignedRoomScopedOperation,
    },
    wire::WireVersion,
};
use hub_room::ScopedSpaceState;
use hub_store::Store;

use super::{ScopedChannelNeighbors, ScopedRoomError};

/// Every read this module performs against the durable admission store uses
/// this bound, matching `hub_room::MAX_SCOPED_LOG_ACTIONS`: the S3 reducer's
/// own per-`reduce_scoped_space`-call operation ceiling. A read this module
/// issues can never legitimately need more than what one such call could
/// ever have admitted for a room in the first place.
pub(super) const SCOPED_ROOM_WORK_LIMIT: u64 = hub_room::MAX_SCOPED_LOG_ACTIONS as u64;

/// G5: members get view plus send until RBAC (M05) adds assignable roles.
/// Computed at compile time so an invalid bit pattern is a build failure,
/// never a runtime `Result` this authoring code would otherwise have to
/// thread through every genesis call for a combination that can never
/// actually be wrong.
pub(super) const DEFAULT_MEMBER_PERMISSIONS: RoomPermissions = match RoomPermissions::from_bits(
    RoomPermissions::VIEW_CHANNEL.bits() | RoomPermissions::SEND_MESSAGE.bits(),
) {
    Ok(permissions) => permissions,
    Err(_) => panic!("default scoped member permission bits must be valid"),
};

pub(super) fn space_scope(room_id: RoomId) -> RoomScopeIdBody {
    RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::SPACE_GOVERNANCE,
        room_id,
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    }
}

pub(super) fn channel_scope(room_id: RoomId, channel_id: RoomChannelId) -> RoomScopeIdBody {
    RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::CHANNEL_AUTHORITY,
        room_id,
        channel_id: Some(channel_id),
        subject_account_id: None,
        authority_grant_id: None,
    }
}

pub(super) fn writer_scope(
    room_id: RoomId,
    channel_id: RoomChannelId,
    account_id: AccountId,
    grant_operation_id: RoomOperationId,
) -> RoomScopeIdBody {
    RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::WRITER_LANE,
        room_id,
        channel_id: Some(channel_id),
        subject_account_id: Some(account_id),
        authority_grant_id: Some(grant_operation_id),
    }
}

/// The scope's canonical genesis-generation frontier proof: the empty
/// frontier's own manifest commitment, exactly as `hub_room`'s durable
/// admission store computes it for a genesis-only scope (this slice's own
/// bound, G6). Duplicated with public `hub-core` functions rather than
/// exposed from `hub-store`, matching how every other module in this
/// codebase that needs this derivation (for example
/// `room_support_staging::checkpoint_acceptance`) keeps its own copy of the
/// same small, ADR-specified formula.
pub(super) fn genesis_scope_proof(
    scope: RoomScopeIdBody,
) -> Result<RoomScopeProofReference, ScopedRoomError> {
    let scope_id = derive_room_scope_id(&scope)?;
    let generation = genesis_generation_body(scope_id)?;
    Ok(RoomScopeProofReference { scope, generation })
}

fn genesis_generation_body(
    scope_id: RoomScopeId,
) -> Result<RoomScopeGenerationIdBody, ScopedRoomError> {
    let (manifest, _pages) = build_room_scope_frontier(scope_id, &[])?;
    let frontier_commitment = derive_room_scope_frontier_commitment(&manifest)?;
    Ok(RoomScopeGenerationIdBody {
        version: WireVersion::new(),
        scope_id,
        frontier_commitment,
    })
}

pub(super) fn genesis_generation_id(
    scope_id: RoomScopeId,
) -> Result<hub_core::ids::RoomScopeGenerationId, ScopedRoomError> {
    let body = genesis_generation_body(scope_id)?;
    Ok(derive_room_scope_generation_id(&body)?)
}

/// Authority for every `SPACE_GOVERNANCE`-scope governance action in this
/// slice (`SPACE_CREATED`, target invite create/accept, and, reused as-is,
/// `CHANNEL_CREATED`'s own genesis operation, which carries no channel proof
/// yet). `authorizing_grant` stays the placeholder `PUBLIC_GENESIS` tag: the
/// S3 reducer decides admission from folded state
/// (`ScopedSpaceState::permission_of`), not from this reference, exactly as
/// the reducer's own test fixtures do (see the S6 report).
pub(super) fn space_authority(
    room_id: RoomId,
) -> Result<RoomScopedOperationAuthority, ScopedRoomError> {
    Ok(RoomScopedOperationAuthority {
        space_proof: genesis_scope_proof(space_scope(room_id))?,
        channel_proof: None,
        authorizing_grant: RoomScopedGrantReference {
            kind: RoomScopedGrantKind::PUBLIC_GENESIS,
            operation_id: None,
        },
    })
}

/// Authority for a `CHANNEL_AUTHORITY`-scope action issued after the
/// channel's own genesis (today, only `CHANNEL_ACCESS_GRANTED`): unlike the
/// channel's founding operation, this one must carry a channel proof or
/// `decode_room_scoped_control_action` rejects it.
pub(super) fn channel_grant_authority(
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Result<RoomScopedOperationAuthority, ScopedRoomError> {
    Ok(RoomScopedOperationAuthority {
        space_proof: genesis_scope_proof(space_scope(room_id))?,
        channel_proof: Some(genesis_scope_proof(channel_scope(room_id, channel_id))?),
        authorizing_grant: RoomScopedGrantReference {
            kind: RoomScopedGrantKind::PUBLIC_GENESIS,
            operation_id: None,
        },
    })
}

/// Authority for a `WRITER_LANE`-scope action (`WRITER_LANE_CONTROL` OPENED,
/// `MESSAGE`). Unlike the two authorities above, hub-core's own shape
/// validator requires exactly this `CHANNEL_OPERATION` grant naming the
/// writer scope's own `authority_grant_id`.
pub(super) fn writer_authority(
    room_id: RoomId,
    channel_id: RoomChannelId,
    grant_operation_id: RoomOperationId,
) -> Result<RoomScopedOperationAuthority, ScopedRoomError> {
    Ok(RoomScopedOperationAuthority {
        space_proof: genesis_scope_proof(space_scope(room_id))?,
        channel_proof: Some(genesis_scope_proof(channel_scope(room_id, channel_id))?),
        authorizing_grant: RoomScopedGrantReference {
            kind: RoomScopedGrantKind::CHANNEL_OPERATION,
            operation_id: Some(grant_operation_id),
        },
    })
}

/// The exact durable closure `hub_store::Store::room_scoped_admission_operations`
/// already reports for this scope's genesis generation: empty when nothing
/// has ever been admitted for it.
pub(super) fn fetch_scope_operations(
    store: &Store,
    scope: RoomScopeIdBody,
) -> Result<Vec<SignedRoomScopedOperation>, ScopedRoomError> {
    #[cfg(test)]
    let _timer = super::metrics::Timer::start(super::metrics::Phase::FetchScopeOperations);
    let scope_id = derive_room_scope_id(&scope)?;
    let generation_id = genesis_generation_id(scope_id)?;
    Ok(store.room_scoped_admission_operations(scope_id, generation_id, SCOPED_ROOM_WORK_LIMIT)?)
}

/// One exact operation from `scope`'s own durable history, by id, or `None`
/// if `scope` holds no such operation. A targeted point lookup for a caller
/// that already knows precisely which lane an operation must live in (ADR
/// 0055 plan slice S21: [`super::projection::ScopedRoomUseCases`]'s own
/// message projection, resolving a create's current edit --
/// `hub_room::ScopedSpaceState::message_edit` -- back to the actual
/// operation carrying its text), cheaper than [`fetch_state`]'s "fold every
/// candidate scope" shape for a caller that does not need a fold at all,
/// only one already-identified operation.
pub(super) fn find_scope_operation(
    store: &Store,
    scope: RoomScopeIdBody,
    operation_id: RoomOperationId,
) -> Result<Option<SignedRoomScopedOperation>, ScopedRoomError> {
    Ok(fetch_scope_operations(store, scope)?
        .into_iter()
        .find(|operation| operation.unsigned.operation_id == operation_id))
}

/// Folds every admitted operation across `scopes` into one
/// [`ScopedSpaceState`], the exact input `hub_room::authorize_scoped_operation`
/// needs to decide a candidate operation touching any of them. Callers name
/// only the scopes relevant to the action they are about to author or
/// import; see each call site for which scopes that is.
pub(super) fn fetch_state(
    store: &Store,
    room_id: RoomId,
    scopes: &[RoomScopeIdBody],
) -> Result<ScopedSpaceState, ScopedRoomError> {
    let mut by_id: BTreeMap<RoomOperationId, SignedRoomScopedOperation> = BTreeMap::new();
    for scope in scopes {
        for operation in fetch_scope_operations(store, *scope)? {
            by_id
                .entry(operation.unsigned.operation_id)
                .or_insert(operation);
        }
    }
    let operations: Vec<_> = by_id.into_values().collect();
    #[cfg(test)]
    let _timer = super::metrics::Timer::start(super::metrics::Phase::ReduceScopedSpace);
    Ok(hub_room::reduce_scoped_space(room_id, &operations)?)
}

/// Resolves `channel_id`'s current placement to the exact `(bucket,
/// order_key)` pair both the read side
/// ([`super::ScopedRoomUseCases::channels`]) and the authoring side
/// ([`resolve_move_order_key`]'s own neighbour resolution) must agree on
/// (ADR 0055 plan slice S20) -- centralised here so the two can never
/// disagree about which bucket a channel is currently showing in. `bucket`
/// is `None` (uncategorised) for a channel with no admitted
/// `CHANNEL_PLACEMENT_SET` at all, or whose latest one names a category
/// this reduction does not resolve to a current, active category -- exactly
/// the "reads as uncategorised" rule `hub_room::ScopedChannelPlacement`'s
/// own doc comment states (S20a deliberately admits a dangling or archived
/// category reference rather than stalling the placement; this is that
/// rule's read half), applied here once rather than re-implemented at each
/// call site. A channel with no admitted placement at all seeds its own
/// order at [`OrderKey::first`], the same default
/// `hub_room::ScopedSpaceState::channel_placement`'s own doc comment hands
/// the read side for "never placed".
pub(super) fn resolved_channel_bucket(
    state: &ScopedSpaceState,
    channel_id: RoomChannelId,
) -> (Option<RoomCategoryId>, OrderKey) {
    match state.channel_placement(channel_id) {
        Some(placement) => {
            let category_id = placement.category_id.filter(|category_id| {
                state
                    .category(*category_id)
                    .is_some_and(|category| !category.archived)
            });
            (category_id, placement.order_key.clone())
        }
        None => (None, OrderKey::first()),
    }
}

/// The order key a freshly created category should carry to land at the end
/// of the Space's current, active category list (ADR 0055 plan slice S20;
/// see [`super::ScopedRoomUseCases::create_category`]'s own doc for why
/// "append at the end" needs no caller-supplied neighbours the way a
/// channel move does). Archived categories are excluded from "current"
/// here for the same reason [`super::ScopedRoomUseCases::categories`]
/// excludes them from what it returns: archiving is terminal, so an
/// archived category's own order key is dead weight that should never
/// influence where a *new*, live category lands. An empty active list seeds
/// with [`OrderKey::first`]; otherwise this is [`OrderKey::after`] of the
/// active list's current maximum key alone -- the key value by itself, not
/// the `(key, id)` pair [`super::ScopedRoomUseCases::channels`]'s own sort
/// uses, is enough to guarantee the fresh key sorts strictly after every
/// currently active category, including two that happen to already share
/// that same maximum key from a past concurrent creation. Fails with
/// [`ScopedRoomError::OrderKeyBoundReached`] in the vanishingly rare case
/// where that maximum key already has no room left after it.
pub(super) fn next_category_order_key(
    state: &ScopedSpaceState,
    room_id: RoomId,
) -> Result<OrderKey, ScopedRoomError> {
    let max_active_key = state
        .categories()
        .filter(|(_, category)| !category.archived)
        .map(|(_, category)| category.order_key.clone())
        .max();
    let generated = match max_active_key {
        Some(max_key) => max_key.after(),
        None => Ok(OrderKey::first()),
    };
    generated.map_err(|_| ScopedRoomError::OrderKeyBoundReached { room_id })
}

/// Resolves one [`super::ScopedChannelNeighbors`] side to the exact
/// [`OrderKey`] [`resolve_move_order_key`] should generate against, or the
/// typed refusal [`super::ScopedRoomUseCases::move_channel`] surfaces when
/// the named channel cannot anchor this move (ADR 0055 plan slice S20; see
/// that method's own doc for the two distinct refusals this can produce).
/// `None` in, `None` out: an absent neighbour needs no resolution at all.
fn resolve_channel_neighbor(
    state: &ScopedSpaceState,
    room_id: RoomId,
    target_category_id: Option<RoomCategoryId>,
    neighbor_channel_id: Option<RoomChannelId>,
) -> Result<Option<OrderKey>, ScopedRoomError> {
    let Some(neighbor_channel_id) = neighbor_channel_id else {
        return Ok(None);
    };
    if state.channel(neighbor_channel_id).is_none() {
        return Err(ScopedRoomError::UnknownChannelNeighbor {
            room_id,
            neighbor_channel_id,
        });
    }
    let (bucket, order_key) = resolved_channel_bucket(state, neighbor_channel_id);
    if bucket != target_category_id {
        return Err(ScopedRoomError::ChannelNeighborWrongBucket {
            room_id,
            neighbor_channel_id,
        });
    }
    Ok(Some(order_key))
}

/// Generates the fresh order key [`super::ScopedRoomUseCases::move_channel`]
/// writes into its `CHANNEL_PLACEMENT_SET`, from the caller's own neighbour
/// references rather than a caller-computed key (ADR 0055 plan slice S20;
/// see [`super::ScopedChannelNeighbors`]'s own doc for the four shapes this
/// resolves and which `OrderKey` generator each maps to). Both neighbour
/// sides are resolved against `target_category_id` -- the bucket this move
/// itself is placing `channel_id` into -- via
/// [`resolve_channel_neighbor`], which is also where an unknown or
/// wrong-bucket neighbour is refused.
///
/// Maps every failure from the generator itself --
/// `hub_core::fractional_index::OrderKeyError::BoundReached` (no room left
/// at this position) and `hub_core::fractional_index::OrderKeyError::NotOrdered`
/// (`between` only: the resolved `after`/`before` keys are no longer in
/// that relative order, almost always because a concurrent move already
/// changed one of them since the caller last read the channel list) -- to
/// the single [`ScopedRoomError::OrderKeyBoundReached`] refusal: both name
/// the same caller-visible remedy ("this exact position cannot be computed;
/// re-read the current order and choose different neighbours"), so this
/// module does not invent a second name for a distinction the caller would
/// act on identically either way.
pub(super) fn resolve_move_order_key(
    state: &ScopedSpaceState,
    room_id: RoomId,
    target_category_id: Option<RoomCategoryId>,
    neighbors: ScopedChannelNeighbors,
) -> Result<OrderKey, ScopedRoomError> {
    let after = resolve_channel_neighbor(state, room_id, target_category_id, neighbors.after)?;
    let before = resolve_channel_neighbor(state, room_id, target_category_id, neighbors.before)?;
    let generated = match (after, before) {
        (None, None) => Ok(OrderKey::first()),
        (Some(after), None) => after.after(),
        (None, Some(before)) => before.before(),
        (Some(after), Some(before)) => OrderKey::between(&after, &before),
    };
    generated.map_err(|_| ScopedRoomError::OrderKeyBoundReached { room_id })
}

/// This device's next `author_seq`/`previous_operation_id` pair for `scope`:
/// `(1, None)` if it has never authored anything admitted there, else
/// `(highest + 1, Some(that operation's id))`. Scoped per (scope, account,
/// device, device generation), matching how the S3 reducer's own writer-lane
/// dependency check resolves a `previous_operation_id` reference (same
/// scope, `author_seq + 1`) and how governance-scope fixtures in
/// `hub-room`'s own tests restart this count at 1 in every new scope a
/// device participates in.
pub(super) fn next_author_step(
    store: &Store,
    scope: RoomScopeIdBody,
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
) -> Result<(u64, Option<RoomOperationId>), ScopedRoomError> {
    let operations = fetch_scope_operations(store, scope)?;
    let last = operations
        .iter()
        .filter(|operation| {
            let body = &operation.unsigned.id_body;
            body.author_account_id == account_id
                && body.author_device_id == device_id
                && body.author_device_generation == device_generation
        })
        .max_by_key(|operation| operation.unsigned.id_body.author_seq);
    Ok(match last {
        Some(operation) => (
            operation
                .unsigned
                .id_body
                .author_seq
                .checked_add(1)
                .ok_or(ScopedRoomError::AuthorSequenceExhausted)?,
            Some(operation.unsigned.operation_id),
        ),
        None => (1, None),
    })
}

/// `scope`'s current heads (from `Store::room_scoped_heads`) minus
/// `previous`, the exact "causal_parents = heads - previous" rule this
/// slice uses for every authored operation: together with `previous` itself
/// the operation ends up depending on the scope's complete current
/// frontier, never a strict subset of it.
pub(super) fn causal_parents_excluding(
    store: &Store,
    scope: RoomScopeIdBody,
    previous: Option<RoomOperationId>,
) -> Result<hub_core::room_operation::RoomOperationCausalParents, ScopedRoomError> {
    let scope_id = derive_room_scope_id(&scope)?;
    let generation_id = genesis_generation_id(scope_id)?;
    let mut heads = store.room_scoped_heads(scope_id, generation_id)?;
    if let Some(previous) = previous {
        heads.retain(|head| *head != previous);
    }
    heads.sort_unstable();
    heads.dedup();
    Ok(hub_core::bounded::BoundedVec::new(heads)?)
}

/// Every account with a currently admitted `CHANNEL_ACCESS_GRANTED` for
/// `channel_id`, decoded directly from the channel scope's own durable
/// operations. This slice's reducer never revokes a channel-access grant
/// (revocation is `Unsupported`/rejected, M05 territory), so "appears here"
/// and "is a current member" coincide; a later slice that adds revocation
/// must stop relying on that coincidence. This sidesteps a real gap:
/// `ScopedSpaceState` folds exactly this membership internally but exposes
/// no accessor to enumerate it (only a single `(channel, account)` lookup),
/// so recipient-device resolution (G10) cannot be read back out of the
/// reducer's own state and is recomputed here instead. See the S6 report.
pub(super) fn channel_member_accounts(
    store: &Store,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Result<BTreeSet<AccountId>, ScopedRoomError> {
    let mut members = BTreeSet::new();
    for operation in fetch_scope_operations(store, channel_scope(room_id, channel_id))? {
        if let Ok(DecodedRoomScopedControlAction::ChannelAccessGranted(action)) =
            decode_room_scoped_control_action(&operation)
        {
            members.insert(action.subject_account_id);
        }
    }
    Ok(members)
}

/// Every current member's own `WRITER_LANE` scope for `channel_id` (ADR
/// 0055 plan slice S21): resolves each account [`channel_member_accounts`]
/// names to its current channel-access grant
/// (`ScopedSpaceState::channel_access_grant`) and builds that account's own
/// [`writer_scope`] from it. Skips an account this cannot resolve a grant
/// for (unreachable in practice -- `channel_member_accounts` itself only
/// ever names an account by decoding its own `CHANNEL_ACCESS_GRANTED`, so
/// the grant this looks up always exists -- kept total rather than
/// panicking).
///
/// A writer lane is not a Space-wide singleton the way `space_scope`/
/// `channel_scope` are: there is one per (channel, account), so a caller
/// that needs to see *every* member's own message history for this
/// channel -- not only one particular account's -- must fold state or read
/// raw operations over this whole set, never over one `writer_scope`
/// alone. `super::projection::ScopedRoomUseCases`'s own
/// `channel_message_operations` (every admitted message in a channel) and
/// [`super::ScopedRoomUseCases::edit_text`]/
/// [`super::ScopedRoomUseCases::delete_message`] (whose own candidate
/// operation can reference *any* member's create, not only the acting
/// account's -- see each method's own doc) all need exactly this set.
pub(super) fn channel_writer_scopes(
    store: &Store,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Result<Vec<RoomScopeIdBody>, ScopedRoomError> {
    let context_state = fetch_state(
        store,
        room_id,
        &[space_scope(room_id), channel_scope(room_id, channel_id)],
    )?;
    let member_accounts = channel_member_accounts(store, room_id, channel_id)?;
    let mut scopes = Vec::with_capacity(member_accounts.len());
    for account_id in member_accounts {
        if let Some(grant_id) = context_state.channel_access_grant(channel_id, account_id) {
            scopes.push(writer_scope(room_id, channel_id, account_id, grant_id));
        }
    }
    Ok(scopes)
}

/// Every account currently a member of `room_id`'s Space: the owner (named
/// by the admitted `SPACE_CREATED` genesis) plus every account whose
/// `TARGET_INVITE_ACCEPTED` is admitted into the space-governance scope.
/// Mirrors [`channel_member_accounts`]'s own membership-by-decoding
/// technique and the same reasoning for why: `ScopedSpaceState` folds this
/// membership internally (`memberships`) but exposes lookup only by exact
/// account id (`is_member`/`membership`), never enumeration, so a caller
/// that needs the full member set -- `scoped_room::session_runtime`'s own
/// dial-out reconciliation, listing who to keep a session alive with --
/// recomputes it directly from the scope's own admitted operations instead.
/// This slice's reducer never revokes Space membership once accepted, so
/// "appears here" and "is a current member" coincide, exactly as
/// `channel_member_accounts`'s own doc comment already records for channel
/// membership.
pub(super) fn space_member_accounts(
    store: &Store,
    room_id: RoomId,
) -> Result<BTreeSet<AccountId>, ScopedRoomError> {
    let mut members = BTreeSet::new();
    for operation in fetch_scope_operations(store, space_scope(room_id))? {
        match decode_room_scoped_control_action(&operation) {
            Ok(DecodedRoomScopedControlAction::SpaceCreated(action)) => {
                members.insert(action.genesis.creator_account_id);
            }
            Ok(DecodedRoomScopedControlAction::TargetInviteAccepted(action)) => {
                members.insert(action.target_account_id);
            }
            _ => {}
        }
    }
    Ok(members)
}

/// This call's next strictly-increasing grant sequence for one exact
/// (grantor device, target device) pair (G10, reused by K2b for channel
/// epoch key grants): the durable high-water
/// (`Store::room_scoped_key_grant_sequence`) plus however many sequences
/// `cache` has already handed out for `target_device_id` earlier in the
/// *same* authoring call. A single durable read per target device per call,
/// seeded into `cache` on first use and incremented locally after that, is
/// required whenever one call seals more than one artifact (for example
/// several retained epochs' worth of history) to the same device: reading
/// the durable high-water fresh each time would hand out the same sequence
/// more than once, since nothing is committed yet mid-call for a later read
/// to see.
pub(super) fn next_epoch_grant_sequence(
    store: &Store,
    cache: &mut BTreeMap<DeviceId, u64>,
    grantor_device_id: DeviceId,
    target_device_id: DeviceId,
) -> Result<u64, ScopedRoomError> {
    let current = match cache.get(&target_device_id) {
        Some(sequence) => *sequence,
        None => store
            .room_scoped_key_grant_sequence(grantor_device_id, target_device_id)?
            .unwrap_or(0),
    };
    let next = current
        .checked_add(1)
        .ok_or(ScopedRoomError::GrantSequenceExhausted)?;
    cache.insert(target_device_id, next);
    Ok(next)
}

/// The scopes an already-signed operation itself names: its own scope, the
/// space-governance scope its `space_proof` always carries, and the
/// channel-authority scope its `channel_proof` carries when present. Used by
/// `import_operations`, which (unlike every authoring method in `mod.rs`)
/// does not already know which scopes a caller-supplied operation touches
/// ahead of time; every one of those scopes is fully self-described by the
/// operation's own envelope, so no store lookup is needed to discover them.
pub(super) fn relevant_scopes_for_operation(
    operation: &SignedRoomScopedOperation,
) -> Result<Vec<RoomScopeIdBody>, ScopedRoomError> {
    let body = &operation.unsigned.id_body;
    let mut by_scope_id: BTreeMap<RoomScopeId, RoomScopeIdBody> = BTreeMap::new();
    let mut candidates = vec![body.authority.space_proof.scope, body.scope];
    if let Some(channel_proof) = body.authority.channel_proof {
        candidates.push(channel_proof.scope);
    }
    for scope in candidates {
        by_scope_id.insert(derive_room_scope_id(&scope)?, scope);
    }
    Ok(by_scope_id.into_values().collect())
}
