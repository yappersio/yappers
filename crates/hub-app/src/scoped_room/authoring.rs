//! Pure and store-only helpers shared by every scoped-room authoring and
//! import path in [`super`] (ADR 0055 plan slice S6): partition/scope
//! identity builders, genesis-generation proof construction, per-scope
//! author-chain and causal-parent derivation, and channel-membership
//! enumeration. Nothing here signs, authorizes or commits an operation --
//! that stays in `mod.rs`, next to the per-action shape it produces.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_epoch_key_grant::ChannelEpochKeyGrant,
    channel_publication::{ChannelPublicationKind, decode_scoped_channel_publication},
    channel_tombstone::decode_scoped_channel_tombstone,
    codec::encode_canonical_body,
    fractional_index::OrderKey,
    ids::{
        AccountId, ChannelKeyEpochId, DeviceId, ManifestId, RoomCategoryId, RoomChannelId, RoomId,
        RoomOperationId, RoomScopeId,
    },
    limits::ROOM_CHANNEL_KEY_EPOCH_SEALED_GRANTS,
    room_operation::{RoomOperationCausalParents, RoomOperationKind},
    room_permissions::RoomPermissions,
    room_scope::{
        RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind, derive_room_scope_generation_id,
        derive_room_scope_id,
    },
    room_scope_frontier::{build_room_scope_frontier, derive_room_scope_frontier_commitment},
    room_scoped_control::{
        ChannelKeyEpochSealedAction, DecodedRoomScopedControlAction, RoomChannelAccessGrantee,
        RoomScopedControlAction, decode_room_scoped_control_action,
    },
    room_scoped_operation::{
        RoomScopeProofReference, RoomScopedGrantKind, RoomScopedGrantReference,
        RoomScopedOperationAuthority, RoomScopedOperationIdBody, RoomScopedOperationUnsigned,
        SignedRoomScopedOperation, derive_room_scoped_operation_id,
    },
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::ScopedSpaceState;
use hub_store::Store;

use super::{ScopedChannelNeighbors, ScopedRoomError, reduced_state_cache, require_admit};
use crate::HubApp;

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

/// `account_id`'s writer lane in `channel_id` under its membership
/// incarnation `membership_operation_id` -- the Space genesis for the owner,
/// its accepting `TARGET_INVITE_ACCEPTED` for anyone else (ADR 0055 plan
/// slice S34b, owner decision 31).
pub(super) fn writer_scope(
    room_id: RoomId,
    channel_id: RoomChannelId,
    account_id: AccountId,
    membership_operation_id: RoomOperationId,
) -> RoomScopeIdBody {
    RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::WRITER_LANE,
        room_id,
        channel_id: Some(channel_id),
        subject_account_id: Some(account_id),
        authority_grant_id: Some(membership_operation_id),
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
/// `MESSAGE`, `MODERATION`). Unlike the two authorities above, hub-core's own
/// shape validator requires exactly this `PUBLIC_OPERATION` grant naming the
/// writer scope's own membership incarnation (ADR 0055 plan slice S34b,
/// owner decision 31).
pub(super) fn writer_authority(
    room_id: RoomId,
    channel_id: RoomChannelId,
    membership_operation_id: RoomOperationId,
) -> Result<RoomScopedOperationAuthority, ScopedRoomError> {
    Ok(RoomScopedOperationAuthority {
        space_proof: genesis_scope_proof(space_scope(room_id))?,
        channel_proof: Some(genesis_scope_proof(channel_scope(room_id, channel_id))?),
        authorizing_grant: RoomScopedGrantReference {
            kind: RoomScopedGrantKind::PUBLIC_OPERATION,
            operation_id: Some(membership_operation_id),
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
///
/// Served by `app`'s reduced-state cache (ADR 0055 plan slice S28b; see
/// [`super::reduced_state_cache`]): unchanged heads return the cached state
/// itself -- hence the shared `Arc` -- and new message-kind operations extend
/// it rather than refolding the scopes' whole history.
pub(super) fn fetch_state(
    app: &HubApp,
    room_id: RoomId,
    scopes: &[RoomScopeIdBody],
) -> Result<Arc<ScopedSpaceState>, ScopedRoomError> {
    let reduction = reduced_state_cache::reduce_scopes(
        app.scoped_room_runtime.reduced_states(),
        app.store(),
        room_id,
        scopes,
    )?;
    Ok(Arc::clone(reduction.state()))
}

/// [`fetch_state`], plus `extra`: operations already signed but not yet
/// committed to the store. A caller chaining several operations in one
/// author lane -- [`author_channel_key_epoch_sealed_operations`]'s own
/// per-chunk `require_admit` check (ADR 0055 plan slice S27b2) -- needs each
/// one checked against a state that already includes every operation its
/// batch authored so far, and admission (`super::admission`) folds its
/// candidates the same way. The committed operations come from the
/// reduced-state cache exactly as for [`fetch_state`], and `extra` extends
/// that reduction whenever `hub_room::extend_scoped_space` can do so exactly
/// (ADR 0055 plan slice S28b); otherwise everything is folded from scratch.
/// The result is never cached: the store does not hold `extra`. `extra` wins
/// over a same-id durable row (unreachable in practice: a freshly authored
/// operation's content-derived id can never already be durable, and
/// admission never folds a candidate that already is).
pub(super) fn fetch_state_with(
    app: &HubApp,
    room_id: RoomId,
    scopes: &[RoomScopeIdBody],
    extra: &[SignedRoomScopedOperation],
) -> Result<Arc<ScopedSpaceState>, ScopedRoomError> {
    let store = app.store();
    let committed = reduced_state_cache::reduce_scopes(
        app.scoped_room_runtime.reduced_states(),
        store,
        room_id,
        scopes,
    )?;
    if extra.is_empty() {
        return Ok(Arc::clone(committed.state()));
    }
    #[cfg(test)]
    let _extend_timer = super::metrics::Timer::start(super::metrics::Phase::ExtendScopedSpace);
    let extended = hub_room::extend_scoped_space(&committed, extra)?;
    #[cfg(test)]
    drop(_extend_timer);
    if let Some(extended) = extended {
        return Ok(Arc::clone(extended.state()));
    }

    let mut by_id: BTreeMap<RoomOperationId, SignedRoomScopedOperation> = BTreeMap::new();
    for scope in scopes {
        for operation in fetch_scope_operations(store, *scope)? {
            by_id
                .entry(operation.unsigned.operation_id)
                .or_insert(operation);
        }
    }
    for operation in extra {
        by_id.insert(operation.unsigned.operation_id, operation.clone());
    }
    let operations: Vec<_> = by_id.into_values().collect();
    #[cfg(test)]
    let _timer = super::metrics::Timer::start(super::metrics::Phase::ReduceScopedSpace);
    Ok(Arc::new(hub_room::reduce_scoped_space(
        room_id,
        &operations,
    )?))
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

/// Where `device`'s next operation in `scope` goes when it follows `batch`
/// -- operations of one batch authored before it, not committed yet, in
/// dependency order (ADR 0055 plan slice S32): right after `device`'s last
/// operation in `batch` there, naming no other causal parent, since that
/// operation already names every head the store had; or, when `batch` holds
/// none there, `device`'s next step after the store's own chain
/// ([`next_author_step`]), naming the scope's current heads
/// ([`causal_parents_excluding`]).
pub(super) fn next_step_after(
    store: &Store,
    scope: RoomScopeIdBody,
    account_id: AccountId,
    device: &DeviceKeyBundle,
    batch: &[SignedRoomScopedOperation],
) -> Result<(u64, Option<RoomOperationId>, RoomOperationCausalParents), ScopedRoomError> {
    let in_batch = batch.iter().rev().find(|operation| {
        let body = &operation.unsigned.id_body;
        body.scope == scope
            && body.author_account_id == account_id
            && body.author_device_id == device.device_id()
            && body.author_device_generation == device.generation()
    });
    if let Some(predecessor) = in_batch {
        let author_seq = predecessor
            .unsigned
            .id_body
            .author_seq
            .checked_add(1)
            .ok_or(ScopedRoomError::AuthorSequenceExhausted)?;
        return Ok((
            author_seq,
            Some(predecessor.unsigned.operation_id),
            BoundedVec::new(Vec::new())?,
        ));
    }
    let (author_seq, previous) = next_author_step(
        store,
        scope,
        account_id,
        device.device_id(),
        device.generation(),
    )?;
    let causal_parents = causal_parents_excluding(store, scope, previous)?;
    Ok((author_seq, previous, causal_parents))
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
) -> Result<RoomOperationCausalParents, ScopedRoomError> {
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

/// Every `CHANNEL_ACCESS_GRANTED` to a member among `channel_operations` --
/// one channel scope's admitted operations, as [`fetch_scope_operations`]
/// reads them -- as (grant operation id, subject account, subject membership
/// incarnation) triples, current or not: a kick, ban or leave ends a grant's
/// membership incarnation without removing the grant, and the lanes of that
/// incarnation keep everything at or below their cutoff (ADR 0055 owner
/// decisions 28 and 31). A grant to a role or to everyone (plan slice S34c)
/// names no incarnation and is left out. `ScopedSpaceState` answers only one
/// exact (channel, account) pair's *current* lane
/// (`ScopedSpaceState::channel_lane_basis`) and enumerates no grant, so the
/// grants are decoded from the scope's own operations and each caller
/// filters them against its own fold -- `is_effective` for every grant whose
/// lanes still count.
pub(super) fn channel_access_grants(
    channel_operations: &[SignedRoomScopedOperation],
) -> Vec<(RoomOperationId, AccountId, RoomOperationId)> {
    let mut grants = Vec::new();
    for operation in channel_operations {
        if let Ok(DecodedRoomScopedControlAction::ChannelAccessGranted(action)) =
            decode_room_scoped_control_action(operation)
            && let RoomChannelAccessGrantee::Member {
                account_id,
                membership_operation_id,
            } = action.grantee
        {
            grants.push((
                operation.unsigned.operation_id,
                account_id,
                membership_operation_id,
            ));
        }
    }
    grants
}

/// Every `WRITER_LANE` scope of `channel_id` an access grant with effect
/// opens (ADR 0055 plan slices S21, S31b and S34b): one [`writer_scope`] per
/// (account, membership incarnation) a grant [`channel_access_grants`] names
/// that `is_effective` in the Space and channel fold, each once. That
/// includes a removed member's lanes: a kick, ban or leave cuts a lane at
/// its channel record's cutoff rather than erasing it, so what the member
/// wrote at or below that cutoff is still the channel's history, shown with
/// its author. An incarnation only a grant without effect names is left out,
/// since nothing in its lanes can take effect either.
///
/// A writer lane is not a Space-wide singleton the way `space_scope`/
/// `channel_scope` are: there is one per (channel, account, membership
/// incarnation), so a caller that needs to see *every* member's own message
/// history for this channel -- not only one particular account's -- must
/// fold state or read raw operations over this whole set, never over one
/// `writer_scope` alone. [`fetch_channel_content_state`] (the fold behind
/// every message read), [`super::ScopedRoomUseCases::edit_text`]/
/// [`super::ScopedRoomUseCases::delete_message`] (whose own candidate
/// operation can reference *any* member's create, not only the acting
/// account's -- see each method's own doc) and `super::sync`'s visibility
/// filter all need exactly this set.
pub(super) fn channel_writer_scopes(
    app: &HubApp,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Result<Vec<RoomScopeIdBody>, ScopedRoomError> {
    let channel = channel_scope(room_id, channel_id);
    let context_state = fetch_state(app, room_id, &[space_scope(room_id), channel])?;
    let channel_operations = fetch_scope_operations(app.store(), channel)?;
    let grants = channel_access_grants(&channel_operations);
    let lanes: BTreeSet<(AccountId, RoomOperationId)> = grants
        .into_iter()
        .filter(|(grant_operation_id, _, _)| context_state.is_effective(*grant_operation_id))
        .map(|(_, account_id, membership_operation_id)| (account_id, membership_operation_id))
        .collect();
    Ok(lanes
        .into_iter()
        .map(|(account_id, membership_operation_id)| {
            writer_scope(room_id, channel_id, account_id, membership_operation_id)
        })
        .collect())
}

/// The channel and author of the message `operation` names beside its own
/// lane, when it is a tombstone or an edit (ADR 0055 plan slice S34b): a
/// moderator's tombstone lives in its own lane, not the lane of the message
/// it deletes, and an author's edit lives in the lane of the incarnation it
/// writes under, which need not be the one the message was created in.
/// `None` for anything else, whose references never leave its own lane.
pub(super) fn referenced_message_author(
    operation: &SignedRoomScopedOperation,
) -> Option<(RoomChannelId, AccountId)> {
    let message = match operation.unsigned.id_body.operation_kind {
        RoomOperationKind::MODERATION => decode_scoped_channel_tombstone(operation).ok()?.message,
        RoomOperationKind::MESSAGE => {
            let publication = decode_scoped_channel_publication(operation).ok()?;
            if publication.kind != ChannelPublicationKind::MESSAGE_EDITED {
                return None;
            }
            publication.commitment.identity.message?
        }
        _ => return None,
    };
    Some((message.channel_id, message.author_account_id))
}

/// Every writer lane of each (channel, author) pair in `authors` this store
/// holds (ADR 0055 plan slice S34b), read once from its registry of known
/// scopes: the lanes a tombstone's or an edit's create may live in
/// ([`referenced_message_author`]), which admission folds with it so a
/// create admitted in an earlier batch resolves. A lane this store does not
/// hold yet holds nothing to resolve either; its create stays missing and is
/// chased as ever. Reads nothing for an empty `authors`.
pub(super) fn held_writer_lanes(
    store: &Store,
    room_id: RoomId,
    authors: &BTreeSet<(RoomChannelId, AccountId)>,
) -> Result<Vec<RoomScopeIdBody>, ScopedRoomError> {
    if authors.is_empty() {
        return Ok(Vec::new());
    }
    Ok(store
        .room_scoped_known_scopes(room_id)?
        .into_iter()
        .filter(|scope| {
            scope.kind == RoomScopeKind::WRITER_LANE
                && scope
                    .channel_id
                    .zip(scope.subject_account_id)
                    .is_some_and(|author| authors.contains(&author))
        })
        .collect())
}

/// `channel_id`'s whole content fold (ADR 0055 plan slice S31b): its Space
/// and channel scopes plus every writer lane [`channel_writer_scopes`]
/// names. It decides whether one of the channel's messages shows (admitted
/// with effect), waits (not admitted, until a denial's channel record for
/// its lane arrives) or never shows (admitted without effect), and it folds
/// every edit and tombstone of it.
pub(super) fn fetch_channel_content_state(
    app: &HubApp,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Result<Arc<ScopedSpaceState>, ScopedRoomError> {
    let mut scopes = vec![space_scope(room_id), channel_scope(room_id, channel_id)];
    scopes.extend(channel_writer_scopes(app, room_id, channel_id)?);
    fetch_state(app, room_id, &scopes)
}

/// Refuses anything `account_id` would author in `room_id` unless the
/// Space's genesis is admitted here ([`ScopedRoomError::SpaceNotFound`])
/// and `account_id` is currently a member of it
/// ([`ScopedRoomError::NotSpaceMember`]) -- ADR 0055 plan slice S31b: a
/// device whose account a kick, ban or leave removed authors nothing more
/// there, refused before anything is signed.
pub(super) fn require_space_member(
    state: &ScopedSpaceState,
    room_id: RoomId,
    account_id: AccountId,
) -> Result<(), ScopedRoomError> {
    if state.genesis_operation_id().is_none() {
        return Err(ScopedRoomError::SpaceNotFound { room_id });
    }
    if !state.is_member(account_id) {
        return Err(ScopedRoomError::NotSpaceMember {
            room_id,
            account_id,
        });
    }
    Ok(())
}

/// Every account that ever joined `room_id`'s Space: the owner (named by the
/// admitted `SPACE_CREATED` genesis) plus every account with an admitted
/// `TARGET_INVITE_ACCEPTED` in the space-governance scope, whether or not a
/// kick, ban or leave has since ended that membership (ADR 0055 plan slice
/// S31b). `ScopedSpaceState` enumerates only current members
/// (`ScopedSpaceState::members`), which is what a caller asking "who is a
/// member now" uses; this answers "who ever was", decoded from the scope's
/// own admitted operations, which is what tells a removed member (joined
/// here, no current membership) apart from an account this device has
/// simply not seen join yet -- `scoped_room::session_runtime`'s own teardown
/// of a removed member's session, and `super::sync`'s authority relay,
/// which keeps relaying a removed author's authority so its accepted prefix
/// stays verifiable.
pub(super) fn space_joined_accounts(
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

/// Groups `grants` by [`hub_core::channel_epoch_key_grant::ChannelEpochKeyGrantAad::epoch_id`],
/// sorts each group by strictly ascending `target_device_id` and drops an
/// exact duplicate target within a group, then chunks each group to at most
/// [`ROOM_CHANNEL_KEY_EPOCH_SEALED_GRANTS`] entries -- exactly the shape
/// [`hub_core::room_scoped_control::ChannelKeyEpochSealedAction::validate_shape`]
/// requires of one operation's own `grants` field (ADR 0055 plan slice
/// S27b2, owner decision 26). Two different epochs never share a chunk.
/// Grouping is keyed through a [`BTreeMap`] purely for a deterministic
/// (ascending epoch id) chunk order, not because callers depend on it. Pure
/// and independent of any store, signing or clock, so it is unit-tested
/// directly.
pub(super) fn group_and_chunk_epoch_key_grants(
    grants: Vec<ChannelEpochKeyGrant>,
) -> Vec<Vec<ChannelEpochKeyGrant>> {
    let mut by_epoch: BTreeMap<ChannelKeyEpochId, Vec<ChannelEpochKeyGrant>> = BTreeMap::new();
    for grant in grants {
        by_epoch
            .entry(grant.unsigned.aad.epoch_id)
            .or_default()
            .push(grant);
    }
    let mut chunks = Vec::new();
    for (_epoch_id, mut group) in by_epoch {
        group.sort_by_key(|grant| grant.unsigned.aad.target_device_id);
        group.dedup_by_key(|grant| grant.unsigned.aad.target_device_id);
        for chunk in group.chunks(ROOM_CHANNEL_KEY_EPOCH_SEALED_GRANTS) {
            chunks.push(chunk.to_vec());
        }
    }
    chunks
}

/// Wraps `grants` into one or more signed `CHANNEL_KEY_EPOCH_SEALED`
/// operations ([`group_and_chunk_epoch_key_grants`]) in `channel_id`'s own
/// `CHANNEL_AUTHORITY` scope, each continuing `device`'s chain there one
/// step at a time. `batch` holds the uncommitted operations of the same
/// batch they follow, in dependency order: the first sealed operation comes
/// right after `device`'s last operation in `batch` in the channel scope --
/// an epoch announcement or an access grant -- naming no other causal
/// parent, since that operation already names every head the store had, or,
/// when `batch` holds none there (ADR 0055 plan slice S32: a key sealed on
/// its own to a member that lacks it), after the store's own chain, naming
/// the scope's current heads ([`next_step_after`]); every later chunk comes
/// right after the one before it. `created_at_ms` is `now_ms`, never earlier
/// than the operation each sealed operation depends on. Each operation is
/// checked with `require_admit` against a state that already includes
/// `batch` and every operation authored earlier in this same call
/// ([`fetch_state_with`]). Shared by every author of an epoch
/// ([`super::ScopedRoomUseCases::author_channel_epoch`]) and every seal of
/// one to a member ([`super::ScopedRoomUseCases::grant_channel_access`] and
/// [`super::ScopedRoomUseCases::refresh_channel_epoch`]). An empty `grants`
/// list simply returns no operations.
#[allow(clippy::too_many_arguments)]
pub(super) fn author_channel_key_epoch_sealed_operations(
    app: &HubApp,
    device: &DeviceKeyBundle,
    room_id: RoomId,
    channel_id: RoomChannelId,
    account_id: AccountId,
    manifest_id: ManifestId,
    batch: &[SignedRoomScopedOperation],
    grants: Vec<ChannelEpochKeyGrant>,
    now_ms: u64,
) -> Result<Vec<SignedRoomScopedOperation>, ScopedRoomError> {
    let space = space_scope(room_id);
    let channel = channel_scope(room_id, channel_id);
    let authority = channel_grant_authority(room_id, channel_id)?;

    let mut chain = batch.to_vec();
    let mut operations: Vec<SignedRoomScopedOperation> = Vec::new();
    for chunk in group_and_chunk_epoch_key_grants(grants) {
        let Some(first) = chunk.first() else {
            continue;
        };
        let epoch_id = first.unsigned.aad.epoch_id;
        let action = ChannelKeyEpochSealedAction {
            version: WireVersion::new(),
            epoch_id,
            grants: BoundedVec::new(chunk)?,
        };
        let control = RoomScopedControlAction::channel_key_epoch_sealed(&action)?;
        let (author_seq, previous, causal_parents) =
            next_step_after(app.store(), channel, account_id, device, &chain)?;
        let id_body = RoomScopedOperationIdBody {
            version: WireVersion::new(),
            scope: channel,
            author_account_id: account_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: manifest_id,
            author_seq,
            previous_operation_id: previous,
            causal_parents,
            authority,
            created_at_ms: now_ms,
            operation_kind: RoomOperationKind::GOVERNANCE,
            operation_body: BoundedBytes::new(encode_canonical_body(&control)?)?,
        };
        let operation_id = derive_room_scoped_operation_id(&id_body)?;
        let signed = device.sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })?;

        let state = fetch_state_with(app, room_id, &[space, channel], &chain)?;
        require_admit(&state, &signed)?;

        chain.push(signed.clone());
        operations.push(signed);
    }
    Ok(operations)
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

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        channel_epoch_key_grant::{ChannelEpochKeyGrantAad, ChannelEpochKeyGrantUnsigned},
        ids::EncryptionKeyId,
        wire::{ContentKeyCiphertext, Ed25519Signature, HpkeEncapsulation},
    };

    /// A shape-irrelevant fixture grant naming `epoch_marker`/`device_marker`
    /// as its own epoch id/target device -- [`group_and_chunk_epoch_key_grants`]
    /// is pure and never validates shape (that is `hub_room`'s own reducer
    /// job), so every other field is a fixed, otherwise-meaningless value.
    fn grant(epoch_marker: u8, device_marker: u8) -> ChannelEpochKeyGrant {
        let aad = ChannelEpochKeyGrantAad {
            version: WireVersion::new(),
            epoch_id: ChannelKeyEpochId::from_bytes([epoch_marker; 32]),
            grantor_account_id: AccountId::from_bytes([1; 32]),
            grantor_device_id: DeviceId::from_bytes([2; 32]),
            grantor_device_generation: 1,
            grantor_manifest_id: ManifestId::from_bytes([3; 32]),
            target_account_id: AccountId::from_bytes([4; 32]),
            target_device_id: DeviceId::from_bytes([device_marker; 32]),
            target_device_generation: 1,
            target_manifest_id: ManifestId::from_bytes([5; 32]),
            target_encryption_key_id: EncryptionKeyId::from_bytes([6; 32]),
            recipient_membership_operation_id: RoomOperationId::from_bytes([7; 32]),
            grant_sequence: 1,
        };
        ChannelEpochKeyGrant {
            version: WireVersion::new(),
            unsigned: ChannelEpochKeyGrantUnsigned {
                version: WireVersion::new(),
                aad,
                hpke_enc: HpkeEncapsulation::from_bytes([8; 32]),
                wrapped_content_key: ContentKeyCiphertext::from_bytes([9; 48]),
            },
            device_signature: Ed25519Signature::from_bytes([10; 64]),
        }
    }

    fn target_device_marker(grant: &ChannelEpochKeyGrant) -> u8 {
        grant.unsigned.aad.target_device_id.as_bytes()[0]
    }

    /// ADR 0055 plan slice S27b2: 17 grants for one epoch (one over the
    /// `ROOM_CHANNEL_KEY_EPOCH_SEALED_GRANTS` bound of 16) become two
    /// chunks -- 16 then 1 -- each sorted by strictly ascending target
    /// device, with a duplicate target dropped rather than carried through
    /// to either chunk.
    #[test]
    fn seventeen_grants_for_one_epoch_become_two_chunks_sorted_and_deduped() {
        let mut grants: Vec<ChannelEpochKeyGrant> =
            (1..=17_u8).map(|device| grant(1, device)).collect();
        grants.push(grant(1, 5)); // exact duplicate target device
        grants.reverse(); // deliberately unsorted input

        let chunks = group_and_chunk_epoch_key_grants(grants);

        assert_eq!(chunks.len(), 2, "{chunks:?}");
        assert_eq!(chunks[0].len(), ROOM_CHANNEL_KEY_EPOCH_SEALED_GRANTS);
        assert_eq!(chunks[1].len(), 1);

        for chunk in &chunks {
            let devices: Vec<u8> = chunk.iter().map(target_device_marker).collect();
            let mut sorted = devices.clone();
            sorted.sort_unstable();
            assert_eq!(
                devices, sorted,
                "each chunk must be sorted by strictly ascending target device"
            );
        }

        let mut all_devices: Vec<u8> = chunks.iter().flatten().map(target_device_marker).collect();
        all_devices.sort_unstable();
        assert_eq!(
            all_devices,
            (1..=17_u8).collect::<Vec<_>>(),
            "the duplicate target device is dropped; every other device is kept exactly once"
        );
    }

    /// Two different epochs' grants, even for the same target device, never
    /// share one chunk.
    #[test]
    fn two_epochs_never_share_a_chunk() {
        let grants = vec![grant(1, 9), grant(2, 9)];

        let chunks = group_and_chunk_epoch_key_grants(grants);

        assert_eq!(chunks.len(), 2, "{chunks:?}");
        assert_eq!(chunks[0].len(), 1);
        assert_eq!(chunks[1].len(), 1);
        assert_ne!(
            chunks[0][0].unsigned.aad.epoch_id, chunks[1][0].unsigned.aad.epoch_id,
            "each chunk must carry exactly one epoch's own grants"
        );
    }

    /// An empty input produces no chunks at all -- the degenerate case
    /// [`super::ScopedRoomUseCases::seal_current_epoch_to_member`] relies
    /// on for a channel with no admitted epoch yet.
    #[test]
    fn no_grants_produce_no_chunks() {
        assert!(group_and_chunk_epoch_key_grants(Vec::new()).is_empty());
    }
}
