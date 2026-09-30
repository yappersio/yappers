//! Pure and store-only helpers shared by every scoped-room authoring and
//! import path in [`super`] (ADR 0055 plan slice S6): partition/scope
//! identity builders, genesis-generation proof construction, per-scope
//! author-chain and causal-parent derivation, and channel-membership
//! enumeration. Nothing here signs, authorizes or commits an operation --
//! that stays in `mod.rs`, next to the per-action shape it produces.

use std::collections::BTreeMap;
#[cfg(test)]
use std::sync::Arc;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_epoch_key_grant::ChannelEpochKeyGrant,
    codec::{CanonicalBody, encode_canonical_body},
    fractional_index::OrderKey,
    ids::{
        AccountId, ChannelKeyEpochId, DeviceId, RoomCategoryId, RoomChannelId, RoomId,
        RoomOperationId, RoomScopeId,
    },
    limits::ROOM_SCOPED_KEYS_SEALED_GRANTS,
    room_operation::{RoomOperationCausalParents, RoomOperationKind},
    room_permissions::RoomPermissions,
    room_scope::{
        RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind, RoomScopedWriterLaneIdBody,
        derive_room_scope_generation_id, derive_room_scope_id,
    },
    room_scope_frontier::{build_room_scope_frontier, derive_room_scope_frontier_commitment},
    room_scoped_control::RoomChannelAccessMode,
    room_scoped_operation::{
        RoomScopeProofReference, RoomScopedGrantKind, RoomScopedGrantReference,
        RoomScopedOperationAuthority, RoomScopedOperationIdBody, RoomScopedOperationUnsigned,
        SignedRoomScopedOperation, derive_room_scoped_operation_id,
    },
    room_scoped_writer::{
        RoomScopedSegmentIdBody, RoomScopedWriterActionKind, RoomScopedWriterKeysSealedAction,
        RoomScopedWriterOpenedAction, decode_room_scoped_writer_opened,
    },
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy};
use hub_room::{AcceptedRoomAccountAuthority, GovernanceState, LaneChainId, ScopedRejectReason};
use hub_store::{RoomScopedAuthorChain, Store};

use super::{ScopedChannelNeighbors, ScopedRoomError, index};
use crate::HubApp;

/// Every read this module performs against the durable admission store uses
/// this bound, matching `hub_room::MAX_SCOPED_LOG_ACTIONS`: the S3 reducer's
/// own per-`reduce_scoped_space`-call operation ceiling. A read this module
/// issues can never legitimately need more than what one such call could
/// ever have admitted for a room in the first place.
pub(super) const SCOPED_ROOM_WORK_LIMIT: u64 = hub_room::MAX_SCOPED_LOG_ACTIONS as u64;

/// G5: members get view and send, (plan milestone M12) join and speak in
/// voice channels and (ADR 0055 plan slice S42c, owner decision 75) react to
/// messages, beside whatever their roles add. Computed at compile time
/// so an invalid bit pattern is a build failure, never a runtime `Result`
/// this authoring code would otherwise have to thread through every genesis
/// call for a combination that can never actually be wrong.
pub(super) const DEFAULT_MEMBER_PERMISSIONS: RoomPermissions = match RoomPermissions::from_bits(
    RoomPermissions::VIEW_CHANNEL.bits()
        | RoomPermissions::SEND_MESSAGE.bits()
        | RoomPermissions::JOIN_VOICE.bits()
        | RoomPermissions::SPEAK.bits()
        | RoomPermissions::ADD_REACTIONS.bits(),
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

/// The envelope authority of every `SPACE_GOVERNANCE`-scope governance
/// record (and, reused as-is, `CHANNEL_CREATED`'s own genesis operation,
/// which carries no channel proof yet): the scope proofs. Its
/// `authorizing_grant` is the fixed `PUBLIC_GENESIS` tag; the right a record
/// acts under is the named authority its governance header carries (ADR
/// 0055 plan slice S46m, `super::governance`).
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
/// message projection, resolving a create's current edit back to the actual
/// operation carrying its text), for a caller that needs only one
/// already-identified operation. One durable point read (ADR 0055 plan
/// slice P3), never a copy of the scope's history.
pub(super) fn find_scope_operation(
    store: &Store,
    scope: RoomScopeIdBody,
    operation_id: RoomOperationId,
) -> Result<Option<SignedRoomScopedOperation>, ScopedRoomError> {
    let scope_id = derive_room_scope_id(&scope)?;
    Ok(store.room_scoped_durable_operation(scope_id, operation_id)?)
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
/// order at [`OrderKey::first`], the read side's default for "never
/// placed".
pub(super) fn resolved_channel_bucket(
    state: &GovernanceState,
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
    state: &GovernanceState,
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

/// The order key a freshly created channel's own `CHANNEL_PLACEMENT_SET`
/// carries (test round 1, backlog item D): the end of the uncategorised
/// bucket a new channel lands in, [`next_category_order_key`]'s rule for
/// channels -- [`OrderKey::after`] of the greatest key a live channel there
/// resolves to ([`resolved_channel_bucket`], so one never placed counts at
/// [`OrderKey::first`]), or [`OrderKey::first`] for an empty bucket. Without
/// it every new channel resolved to [`OrderKey::first`]: new channels listed
/// in the random order of their ids, and a move between two of them found
/// no key strictly between theirs. Fails with
/// [`ScopedRoomError::OrderKeyBoundReached`] in the vanishingly rare case
/// where that greatest key has no room left after it.
pub(super) fn next_channel_order_key(
    state: &GovernanceState,
    room_id: RoomId,
) -> Result<OrderKey, ScopedRoomError> {
    let max_key = state
        .channels()
        .filter(|(_, channel)| channel.archived.is_none())
        .map(|(channel_id, _)| resolved_channel_bucket(state, channel_id))
        .filter(|(category_id, _)| category_id.is_none())
        .map(|(_, order_key)| order_key)
        .max();
    let generated = match max_key {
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
    state: &GovernanceState,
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
    state: &GovernanceState,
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

/// Repairs a crowded group with ordinary placement operations. Equal keys
/// from older stores or concurrent moves still have the projection's `(key, id)`
/// order; a valid gap in that order must remain draggable.
pub(super) fn resolve_move_placements(
    state: &GovernanceState,
    room_id: RoomId,
    channel_id: RoomChannelId,
    target_category_id: Option<RoomCategoryId>,
    neighbors: ScopedChannelNeighbors,
) -> Result<Vec<(RoomChannelId, OrderKey)>, ScopedRoomError> {
    if neighbors.after == Some(channel_id) || neighbors.before == Some(channel_id) {
        return Err(ScopedRoomError::OrderKeyBoundReached { room_id });
    }
    match resolve_move_order_key(state, room_id, target_category_id, neighbors) {
        Ok(key) => return Ok(vec![(channel_id, key)]),
        Err(ScopedRoomError::OrderKeyBoundReached { .. }) => {}
        Err(error) => return Err(error),
    }
    let mut siblings: Vec<_> = state
        .channels()
        .filter(|(id, channel)| *id != channel_id && channel.archived.is_none())
        .map(|(id, _)| (id, resolved_channel_bucket(state, id)))
        .filter(|(_, (bucket, _))| *bucket == target_category_id)
        .map(|(id, (_, key))| (id, key))
        .collect();
    siblings.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    let after = neighbors
        .after
        .and_then(|id| siblings.iter().position(|(candidate, _)| *candidate == id));
    let before = neighbors
        .before
        .and_then(|id| siblings.iter().position(|(candidate, _)| *candidate == id));
    if after
        .zip(before)
        .is_some_and(|(after, before)| after + 1 != before)
        || (neighbors.after.is_some() && after.is_none())
        || (neighbors.before.is_some() && before.is_none())
    {
        return Err(ScopedRoomError::OrderKeyBoundReached { room_id });
    }
    let (Some(after), Some(before)) = (after, before) else {
        return Err(ScopedRoomError::OrderKeyBoundReached { room_id });
    };
    let tied_key = &siblings[after].1;
    if *tied_key != siblings[before].1 {
        return Err(ScopedRoomError::OrderKeyBoundReached { room_id });
    }
    let start = siblings
        .iter()
        .position(|(_, key)| key == tied_key)
        .unwrap();
    let end = siblings
        .iter()
        .rposition(|(_, key)| key == tied_key)
        .unwrap()
        + 1;
    let lower = start.checked_sub(1).map(|index| &siblings[index].1);
    let upper = siblings.get(end).map(|(_, key)| key);
    let above = upper.map_or_else(
        || tied_key.after(),
        |upper| OrderKey::between(tied_key, upper),
    );
    let below = lower.map_or_else(
        || tied_key.before(),
        |lower| OrderKey::between(lower, tied_key),
    );
    let mut group: Vec<_> = siblings[start..end].iter().map(|(id, _)| *id).collect();
    group.insert(after - start + 1, channel_id);
    for prefix in [above, below].into_iter().flatten() {
        let placements: Option<Vec<_>> = group
            .iter()
            .enumerate()
            .map(|(index, id)| {
                let mut bytes = prefix.as_bytes().to_vec();
                bytes.extend_from_slice(format!("!{:016x}", index + 1).as_bytes());
                let key = OrderKey::from_bytes(bytes).ok()?;
                if lower.is_some_and(|lower| key <= *lower)
                    || upper.is_some_and(|upper| key >= *upper)
                {
                    return None;
                }
                Some((*id, key))
            })
            .collect();
        if let Some(placements) = placements {
            return Ok(placements);
        }
    }
    Err(ScopedRoomError::OrderKeyBoundReached { room_id })
}

/// This device's next `author_seq`/`previous_operation_id` pair for `scope`:
/// `(1, None)` if it has never authored anything admitted there, else
/// `(highest + 1, Some(that operation's id))`. Scoped per (scope, account,
/// device, device generation), matching how the S3 reducer's own writer-lane
/// dependency check resolves a `previous_operation_id` reference (same
/// scope, `author_seq + 1`) and how governance-scope fixtures in
/// `hub-room`'s own tests restart this count at 1 in every new scope a
/// device participates in. Read from the store's author chain tips (ADR 0055
/// plan slice P3, `hub_store::Store::room_scoped_author_chain_tip`): one
/// point read, however much the device authored there, never a walk of the
/// scope; of two admitted operations sharing the highest `author_seq`, the
/// one with the greater id.
pub(super) fn next_author_step(
    store: &Store,
    scope: RoomScopeIdBody,
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
) -> Result<(u64, Option<RoomOperationId>), ScopedRoomError> {
    let chain = RoomScopedAuthorChain {
        room_id: scope.room_id,
        scope_id: derive_room_scope_id(&scope)?,
        author_account_id: account_id,
        author_device_id: device_id,
        author_device_generation: device_generation,
    };
    Ok(match store.room_scoped_author_chain_tip(&chain)? {
        Some(tip) => (
            tip.author_seq
                .checked_add(1)
                .ok_or(ScopedRoomError::AuthorSequenceExhausted)?,
            Some(tip.operation_id),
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

/// Every `WRITER_LANE` scope of `channel_id` this store holds, from its
/// registry of known scopes (ADR 0055 plan slices S21, S31b, S34b and S34d):
/// one per (account, membership incarnation) with an operation admitted
/// there, whatever gave that account access -- the owner, the Admin class, a
/// member grant, a role grant or a grant to everyone -- each once. That
/// includes a removed member's lanes: a kick, ban or leave cuts a lane at its
/// channel record's cutoff rather than erasing it, so what the member wrote
/// at or below that cutoff is still the channel's history, shown with its
/// author. A lane this store holds nothing of has nothing to fold either.
///
/// A writer lane is not a Space-wide singleton the way `space_scope`/
/// `channel_scope` are: there is one per (channel, account, membership
/// incarnation), so a caller that needs to see *every* member's own message
/// history for this channel -- not only one particular account's -- must
/// fold state or read raw operations over this whole set, never over one
/// `writer_scope` alone. [`fetch_channel_content_state`] (the fold behind
/// every message read) and `super::sync`'s visibility filter both need
/// exactly this set; the filter reads the registry once for every channel
/// ([`channel_writer_scopes_in`]). Reads go through the content index since
/// plan slice S46e, so only tests still collect the set on its own.
#[cfg(test)]
pub(super) fn channel_writer_scopes(
    app: &HubApp,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Result<Vec<RoomScopeIdBody>, ScopedRoomError> {
    let known = app.store().room_scoped_known_scopes(room_id)?;
    Ok(channel_writer_scopes_in(&known, channel_id).collect())
}

/// [`channel_writer_scopes`] out of `known`, a room's registry of known
/// scopes the caller already read (ADR 0055 plan slice S34e), so a caller
/// visiting every channel reads the registry once rather than once per
/// channel.
pub(super) fn channel_writer_scopes_in(
    known: &[RoomScopeIdBody],
    channel_id: RoomChannelId,
) -> impl Iterator<Item = RoomScopeIdBody> + '_ {
    known.iter().copied().filter(move |scope| {
        scope.kind == RoomScopeKind::WRITER_LANE && scope.channel_id == Some(channel_id)
    })
}

/// The scopes of `channel_id`'s content fold out of `known`, a room's
/// registry of known scopes the caller already read: its Space and channel
/// scopes plus every writer lane of it ([`channel_writer_scopes_in`]).
#[cfg(test)]
pub(super) fn channel_content_scopes(
    known: &[RoomScopeIdBody],
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<RoomScopeIdBody> {
    let mut scopes = vec![space_scope(room_id), channel_scope(room_id, channel_id)];
    scopes.extend(channel_writer_scopes_in(known, channel_id));
    scopes
}

/// `channel_id`'s whole content fold (ADR 0055 plan slice S31b): its Space
/// and channel scopes plus every writer lane this store holds of it
/// ([`channel_content_scopes`]), folded from scratch by the joint reducer. It
/// decides whether one of the channel's messages shows (admitted with
/// effect), waits (not admitted, until a denial's channel record for its
/// lane arrives) or never shows (admitted without effect), and it folds
/// every edit, tombstone and reaction of it.
///
/// Nothing in production folds it: reads, reactions and attachments go
/// through the content index (`super::index`), and a writer-lane operation
/// is judged by its lane position there (plan slices S46e and S46f). Tests
/// keep it as the oracle the index is compared against (plan slice S46h). A
/// fold the reducer refuses -- past its operation limit, say -- fails the
/// test.
#[cfg(test)]
pub(super) fn fetch_channel_content_state(
    app: &HubApp,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Result<Arc<hub_room::ScopedSpaceState>, ScopedRoomError> {
    let store = app.store();
    let known = store.room_scoped_known_scopes(room_id)?;
    let mut operations: BTreeMap<RoomOperationId, SignedRoomScopedOperation> = BTreeMap::new();
    for scope in channel_content_scopes(&known, room_id, channel_id) {
        for operation in fetch_scope_operations(store, scope)? {
            operations
                .entry(operation.unsigned.operation_id)
                .or_insert(operation);
        }
    }
    let operations: Vec<SignedRoomScopedOperation> = operations.into_values().collect();
    let state = hub_room::reduce_scoped_space(room_id, &operations)
        .expect("the joint reducer folds the channel's content");
    Ok(Arc::new(state))
}

/// Refuses anything `account_id` would author in `room_id` unless the
/// Space's genesis is admitted here ([`ScopedRoomError::SpaceNotFound`])
/// and `account_id` is currently a member of it
/// ([`ScopedRoomError::NotSpaceMember`]) -- ADR 0055 plan slice S31b: a
/// device whose account a kick, ban or leave removed authors nothing more
/// there, refused before anything is signed.
pub(super) fn require_space_member(
    state: &GovernanceState,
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

/// The membership incarnation `account_id` writes new content in
/// `channel_id` under -- a message, an edit, an attachment -- once `state`, the
/// Space and channel fold, shows it may (ADR 0055 plan slice S34d, owner
/// decision 32): refused before anything is signed with
/// [`ScopedRoomError::NoChannelAccess`] when it does not read the channel,
/// and with [`ScopedRoomError::Rejected`] carrying the reducer's own
/// `ChannelReadOnly` when every access source reaching it there is
/// read-only.
pub(super) fn writing_membership(
    state: &GovernanceState,
    room_id: RoomId,
    channel_id: RoomChannelId,
    account_id: AccountId,
) -> Result<RoomOperationId, ScopedRoomError> {
    let no_access = ScopedRoomError::NoChannelAccess {
        room_id,
        channel_id,
        account_id,
    };
    match state.channel_access(account_id, channel_id) {
        None => Err(no_access),
        Some(mode) if mode == RoomChannelAccessMode::READ_ONLY => Err(ScopedRoomError::Rejected(
            ScopedRejectReason::ChannelReadOnly,
        )),
        Some(_) => state
            .channel_lane_basis(channel_id, account_id)
            .ok_or(no_access),
    }
}

/// Groups `grants` by [`hub_core::channel_epoch_key_grant::ChannelEpochKeyGrantAad::epoch_id`],
/// sorts each group by strictly ascending `target_device_id` and drops an
/// exact duplicate target within a group, then chunks each group to at most
/// [`ROOM_SCOPED_KEYS_SEALED_GRANTS`] entries -- exactly the shape
/// [`RoomScopedWriterKeysSealedAction`]'s own shape check requires of one
/// operation's `grants` field (ADR 0055 plan slice S46a). Two different
/// epochs never share a chunk. Grouping is keyed through a [`BTreeMap`]
/// purely for a deterministic (ascending epoch id) chunk order, not because
/// callers depend on it. Pure and independent of any store, signing or
/// clock, so it is unit-tested directly.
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
        for chunk in group.chunks(ROOM_SCOPED_KEYS_SEALED_GRANTS) {
            chunks.push(chunk.to_vec());
        }
    }
    chunks
}

/// Where one writer-lane operation goes: its `author_seq`, previous
/// operation and causal parents ([`next_step_after`]).
pub(super) type WriterStep = (u64, Option<RoomOperationId>, RoomOperationCausalParents);

/// Signs `action`, a writer-lane control of `writer` -- `author`'s lane of
/// one channel under the membership incarnation `writer` names -- as
/// `device`'s operation at `step`, created at `now_ms`.
fn sign_writer_control(
    device: &DeviceKeyBundle,
    author: &AcceptedRoomAccountAuthority,
    writer: RoomScopeIdBody,
    step: WriterStep,
    action: &impl CanonicalBody,
    now_ms: u64,
) -> Result<SignedRoomScopedOperation, ScopedRoomError> {
    let (Some(channel_id), Some(membership)) = (writer.channel_id, writer.authority_grant_id)
    else {
        return Err(ScopedRoomError::Rejected(
            ScopedRejectReason::InvalidWriterLaneScope,
        ));
    };
    let (author_seq, previous_operation_id, causal_parents) = step;
    let id_body = RoomScopedOperationIdBody {
        version: WireVersion::new(),
        scope: writer,
        author_account_id: author.account_id(),
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: author.current_manifest().manifest_id,
        author_seq,
        previous_operation_id,
        causal_parents,
        authority: writer_authority(writer.room_id, channel_id, membership)?,
        created_at_ms: now_ms,
        operation_kind: RoomOperationKind::WRITER_LANE_CONTROL,
        operation_body: BoundedBytes::new(encode_canonical_body(action)?)?,
    };
    let operation_id = derive_room_scoped_operation_id(&id_body)?;
    Ok(
        device.sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })?,
    )
}

/// `device`'s writer-lane `OPENED` of `writer`, `author`'s lane of one
/// channel, at `step` (see [`sign_writer_control`]): the lane's first
/// segment, under a fresh branch nonce.
pub(super) fn sign_writer_opened(
    device: &DeviceKeyBundle,
    author: &AcceptedRoomAccountAuthority,
    writer: RoomScopeIdBody,
    step: WriterStep,
    now_ms: u64,
) -> Result<SignedRoomScopedOperation, ScopedRoomError> {
    let mut entropy = OsEntropy;
    let mut branch_nonce = [0_u8; 32];
    entropy.fill(&mut branch_nonce)?;
    let action = RoomScopedWriterOpenedAction {
        version: WireVersion::new(),
        kind: RoomScopedWriterActionKind::OPENED,
        next_segment: RoomScopedSegmentIdBody {
            version: WireVersion::new(),
            writer_lane: RoomScopedWriterLaneIdBody {
                version: WireVersion::new(),
                scope: writer,
                device_id: device.device_id(),
                device_generation: device.generation(),
            },
            segment_sequence: 1,
            predecessor_segment_ids: BoundedVec::new(Vec::new())?,
            branch_nonce,
        },
    };
    sign_writer_control(device, author, writer, step, &action, now_ms)
}

/// Wraps `grants` into one or more signed writer-lane `KEYS_SEALED`
/// operations ([`group_and_chunk_epoch_key_grants`], ADR 0055 plan slice
/// S46a) in `author`'s own writer lane of `channel_id`, under the membership
/// incarnation it reads the channel under in `state`, the room's governance
/// the grants were sealed against. `batch` holds the uncommitted operations
/// of the same batch they follow, in dependency order. A lane `device` has
/// not opened -- neither in the content index nor in `batch` -- is opened
/// first; each operation then comes right after `device`'s last one in the
/// lane, in `batch` or this call, else after the store's own chain, naming
/// the lane's current heads ([`next_step_after`]). A seal is content: the
/// content index judges it by its lane position when the batch commits,
/// needing read access to the channel alone. An empty `grants` list returns
/// no operations; an author that does not read the channel in `state` is
/// refused with [`ScopedRoomError::NoChannelAccess`].
#[allow(clippy::too_many_arguments)]
pub(super) fn author_keys_sealed_operations(
    app: &HubApp,
    device: &DeviceKeyBundle,
    author: &AcceptedRoomAccountAuthority,
    state: &GovernanceState,
    channel_id: RoomChannelId,
    batch: &[SignedRoomScopedOperation],
    grants: Vec<ChannelEpochKeyGrant>,
    now_ms: u64,
) -> Result<Vec<SignedRoomScopedOperation>, ScopedRoomError> {
    let chunks = group_and_chunk_epoch_key_grants(grants);
    if chunks.is_empty() {
        return Ok(Vec::new());
    }
    let room_id = author.room_id();
    let account_id = author.account_id();
    let membership = state.channel_lane_basis(channel_id, account_id).ok_or(
        ScopedRoomError::NoChannelAccess {
            room_id,
            channel_id,
            account_id,
        },
    )?;
    let store = app.store();
    let writer = writer_scope(room_id, channel_id, account_id, membership);
    let lane = LaneChainId {
        channel_id,
        account_id,
        membership,
        device_id: device.device_id(),
        device_generation: device.generation(),
    };
    let opened_in_batch = batch.iter().any(|operation| {
        let body = &operation.unsigned.id_body;
        body.scope == writer
            && body.author_device_id == device.device_id()
            && body.author_device_generation == device.generation()
            && decode_room_scoped_writer_opened(operation).is_ok()
    });
    let mut chain = batch.to_vec();
    let mut operations: Vec<SignedRoomScopedOperation> = Vec::new();
    if !opened_in_batch && !index::lane_open(store, room_id, lane)? {
        let step = next_step_after(store, writer, account_id, device, &chain)?;
        let opened = sign_writer_opened(device, author, writer, step, now_ms)?;
        chain.push(opened.clone());
        operations.push(opened);
    }
    for chunk in chunks {
        let Some(first) = chunk.first() else {
            continue;
        };
        let action = RoomScopedWriterKeysSealedAction {
            version: WireVersion::new(),
            kind: RoomScopedWriterActionKind::KEYS_SEALED,
            epoch_id: first.unsigned.aad.epoch_id,
            grants: BoundedVec::new(chunk)?,
        };
        let step = next_step_after(store, writer, account_id, device, &chain)?;
        let signed = sign_writer_control(device, author, writer, step, &action, now_ms)?;
        chain.push(signed.clone());
        operations.push(signed);
    }
    Ok(operations)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        channel_epoch_key_grant::{ChannelEpochKeyGrantAad, ChannelEpochKeyGrantUnsigned},
        ids::{EncryptionKeyId, ManifestId},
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

    /// ADR 0055 plan slice S46a: 129 grants for one epoch (one over the
    /// `ROOM_SCOPED_KEYS_SEALED_GRANTS` bound of 128) become two chunks --
    /// 128 then 1 -- each sorted by strictly ascending target device, with a
    /// duplicate target dropped rather than carried through to either chunk.
    #[test]
    fn one_grant_over_the_bound_becomes_two_chunks_sorted_and_deduped() {
        let mut grants: Vec<ChannelEpochKeyGrant> =
            (1..=129_u8).map(|device| grant(1, device)).collect();
        grants.push(grant(1, 5)); // exact duplicate target device
        grants.reverse(); // deliberately unsorted input

        let chunks = group_and_chunk_epoch_key_grants(grants);

        assert_eq!(chunks.len(), 2, "{chunks:?}");
        assert_eq!(chunks[0].len(), ROOM_SCOPED_KEYS_SEALED_GRANTS);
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
            (1..=129_u8).collect::<Vec<_>>(),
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
    /// [`super::ScopedRoomUseCases::seal_current_epoch`] relies on for a
    /// channel with no admitted epoch yet.
    #[test]
    fn no_grants_produce_no_chunks() {
        assert!(group_and_chunk_epoch_key_grants(Vec::new()).is_empty());
    }
}
