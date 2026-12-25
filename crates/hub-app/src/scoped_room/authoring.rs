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
    channel_epoch_key_grant::CompactKeyGrantGroup,
    codec::{CanonicalBody, encode_canonical_body},
    fractional_index::OrderKey,
    ids::{
        AccountId, ChannelKeyEpochId, DeviceId, RoomCategoryId, RoomChannelId, RoomId,
        RoomOperationId, RoomScopeId,
    },
    key_bundle::KeyBundleEntry,
    limits::{
        KEY_GRANT_DEVICES_PER_ACCOUNT, ROOM_SCOPED_ANCHOR_HEADS, ROOM_SCOPED_KEYS_SEALED_GROUPS,
    },
    room_operation::{RoomOperationCausalParents, RoomOperationKind},
    room_permissions::RoomPermissions,
    room_scope::{
        RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind, RoomScopedWriterLaneIdBody,
        derive_room_scope_generation_id, derive_room_scope_id,
    },
    room_scope_frontier::{build_room_scope_frontier, derive_room_scope_frontier_commitment},
    room_scoped_control::RoomChannelAccessMode,
    room_scoped_operation::{
        RoomScopedAnchor, RoomScopedGrantKind, RoomScopedGrantReference,
        RoomScopedOperationAuthority, RoomScopedOperationIdBody, RoomScopedOperationUnsigned,
        SignedRoomScopedOperation, derive_room_scoped_operation_id,
    },
    room_scoped_writer::{
        RoomScopedSegmentIdBody, RoomScopedWriterActionKind, RoomScopedWriterAnchoredAction,
        RoomScopedWriterKeysSealedAction, RoomScopedWriterOpenedAction,
        RoomScopedWriterOpenedExtensions, decode_room_scoped_writer_opened,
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
/// voice channels, (ADR 0055 plan slice S42c, decision 75) react to
/// messages and (2026-11-18 soundboard design, section 3.2) play sounds,
/// and (docs/design/threads.md) start and write in threads, beside whatever
/// their roles add.
pub(super) const DEFAULT_MEMBER_PERMISSIONS: RoomPermissions = RoomPermissions::from_bits(
    RoomPermissions::VIEW_CHANNEL.bits()
        | RoomPermissions::SEND_MESSAGE.bits()
        | RoomPermissions::JOIN_VOICE.bits()
        | RoomPermissions::SPEAK.bits()
        | RoomPermissions::ADD_REACTIONS.bits()
        | RoomPermissions::ATTACH_FILES.bits()
        | RoomPermissions::STREAM.bits()
        | RoomPermissions::USE_SOUNDBOARD.bits()
        | RoomPermissions::THREADS_DEFAULT.bits(),
);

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
/// slice S34b, decision 31).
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

/// The scope's canonical genesis-generation body: the empty frontier's own
/// manifest commitment, exactly as `hub_room`'s durable admission store
/// computes it for a genesis-only scope (this slice's own bound, G6).
/// Duplicated with public `hub-core` functions rather than exposed from
/// `hub-store`, matching how every other module in this codebase that needs
/// this derivation (for example
/// `room_support_staging::checkpoint_acceptance`) keeps its own copy of the
/// same small, ADR-specified formula.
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
/// which carries no channel scope yet): the Space scope. Its
/// `authorizing_grant` is the fixed `PUBLIC_GENESIS` tag; the right a record
/// acts under is the named authority its governance header carries (ADR
/// 0055 plan slice S46m, `super::governance`).
pub(super) fn space_authority(
    room_id: RoomId,
) -> Result<RoomScopedOperationAuthority, ScopedRoomError> {
    Ok(RoomScopedOperationAuthority {
        space_scope: space_scope(room_id),
        channel_scope: None,
        authorizing_grant: RoomScopedGrantReference {
            kind: RoomScopedGrantKind::PUBLIC_GENESIS,
            operation_id: None,
        },
    })
}

/// Authority for a `CHANNEL_AUTHORITY`-scope action issued after the
/// channel's own genesis (today, only `CHANNEL_ACCESS_GRANTED`): unlike the
/// channel's founding operation, this one must carry a channel scope or
/// `decode_room_scoped_control_action` rejects it.
pub(super) fn channel_grant_authority(
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Result<RoomScopedOperationAuthority, ScopedRoomError> {
    Ok(RoomScopedOperationAuthority {
        space_scope: space_scope(room_id),
        channel_scope: Some(channel_scope(room_id, channel_id)),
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
/// decision 31).
pub(super) fn writer_authority(
    room_id: RoomId,
    channel_id: RoomChannelId,
    membership_operation_id: RoomOperationId,
) -> Result<RoomScopedOperationAuthority, ScopedRoomError> {
    Ok(RoomScopedOperationAuthority {
        space_scope: space_scope(room_id),
        channel_scope: Some(channel_scope(room_id, channel_id)),
        authorizing_grant: RoomScopedGrantReference {
            kind: RoomScopedGrantKind::PUBLIC_OPERATION,
            operation_id: Some(membership_operation_id),
        },
    })
}

/// The exact durable closure `hub_store::Store::room_scoped_admission_operations`
/// already reports for this scope's genesis generation: empty when nothing
/// has ever been admitted for it. Refused past [`SCOPED_ROOM_WORK_LIMIT`]
/// operations, so only tests read a scope whole; production walks a scope
/// through `hub_store::Store::room_scoped_durable_scope_reader`.
#[cfg(any(test, feature = "swarm-hooks"))]
pub(super) fn fetch_scope_operations(
    store: &Store,
    scope: RoomScopeIdBody,
) -> Result<Vec<SignedRoomScopedOperation>, ScopedRoomError> {
    #[cfg(any(test, feature = "swarm-hooks"))]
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
/// ([`resolve_move_placements`]'s own neighbour resolution) must agree on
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

/// Keys that land a new item at the end of `siblings` (one bucket's current
/// `(key, id)` order): [`OrderKey::after`] of the last key, or
/// [`OrderKey::first`] for an empty bucket, with no sibling touched; or,
/// once that last key has no room left after it, the latest gap that does
/// have room, respaced ([`respace_around`]) -- the new item's key plus the
/// siblings whose keys change with it. `movable` says which siblings the
/// author may re-place.
///
/// Never fails. `after` only fails on a key of nothing but `MAX_DIGIT`
/// bytes at the full length, and no other key shares that key's value, so
/// the gap just before the first sibling holding it always takes a single
/// key. That is where a new item lands when siblings the author cannot
/// re-place (channels it was revoked from, whose keys its view keeps
/// frozen) close the bucket: just before them, on every replica alike.
fn append_placements<I: Copy>(
    siblings: &[(I, OrderKey)],
    movable: impl Fn(I) -> bool,
    room_id: RoomId,
) -> Result<(OrderKey, Vec<(I, OrderKey)>), ScopedRoomError> {
    let fast = siblings
        .last()
        .map_or_else(|| Ok(OrderKey::first()), |(_, last)| last.after());
    if let Ok(key) = fast {
        return Ok((key, Vec::new()));
    }
    (0..=siblings.len())
        .rev()
        .find_map(|gap| respace_around(siblings, gap, &movable))
        .ok_or(ScopedRoomError::OrderKeyBoundReached { room_id })
}

/// Places one item at `insert_at` of `siblings` (one bucket's current
/// `(key, id)` order, the item itself left out): a single fresh key between
/// its two neighbours when one fits, otherwise the smallest run of siblings
/// around that spot, widened step by step, that [`OrderKey::spread`] can
/// respace together with the item. Returns the item's key and the siblings
/// whose keys change; every sibling outside the run keeps its key and its
/// place.
///
/// Only siblings `movable` accepts ever join the run -- for channels, the
/// ones the author reads (`movable_channel`): a placement on a channel the
/// author cannot read is refused, so such a sibling is a fixed bound the run
/// never crosses. With every sibling movable the whole bucket between open
/// ends always fits, so the order can never get stuck; `None` only when
/// unmovable siblings hem the spot in so tightly that no respacing between
/// them fits.
///
/// Respacing by an author who does not read some siblings can change where
/// the channels it reads sit relative to those hidden ones, as other
/// readers see the list. That is inherent to not seeing them: it reveals
/// nothing to the author, and every replica folds the same placements to
/// the same order.
pub(super) fn respace_around<I: Copy>(
    siblings: &[(I, OrderKey)],
    insert_at: usize,
    movable: impl Fn(I) -> bool,
) -> Option<(OrderKey, Vec<(I, OrderKey)>)> {
    let insert_at = insert_at.min(siblings.len());
    let mut first = insert_at;
    while first > 0 && movable(siblings[first - 1].0) {
        first -= 1;
    }
    let mut last = insert_at;
    while last < siblings.len() && movable(siblings[last].0) {
        last += 1;
    }
    let (mut start, mut end) = (insert_at, insert_at);
    loop {
        let lo = start.checked_sub(1).map(|index| &siblings[index].1);
        let hi = siblings.get(end).map(|(_, key)| key);
        if start == end {
            let single = match (lo, hi) {
                (None, None) => Ok(OrderKey::first()),
                (Some(lo), None) => lo.after(),
                (None, Some(hi)) => hi.before(),
                (Some(lo), Some(hi)) => OrderKey::between(lo, hi),
            };
            if let Ok(key) = single {
                return Some((key, Vec::new()));
            }
        }
        if let Ok(mut keys) = OrderKey::spread(lo, hi, end - start + 1) {
            let own = keys.remove(insert_at - start);
            let changed = siblings[start..end]
                .iter()
                .zip(keys)
                .filter(|((_, old), new)| old != new)
                .map(|((id, _), new)| (*id, new))
                .collect();
            return Some((own, changed));
        }
        if start == first && end == last {
            return None;
        }
        let widen = (end - start).max(1);
        start = start.saturating_sub(widen).max(first);
        end = end.saturating_add(widen).min(last);
    }
}

/// The active categories in their `(key, id)` order.
fn category_siblings(state: &GovernanceState) -> Vec<(RoomCategoryId, OrderKey)> {
    let mut siblings: Vec<_> = state
        .categories()
        .filter(|(_, category)| !category.archived)
        .map(|(category_id, category)| (category_id, category.order_key.clone()))
        .collect();
    siblings.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    siblings
}

/// The live channels showing in `bucket` ([`resolved_channel_bucket`]),
/// `without` left out, in their `(key, id)` order -- the order
/// [`super::ScopedRoomUseCases::channels`] lists them in.
fn channel_siblings(
    state: &GovernanceState,
    bucket: Option<RoomCategoryId>,
    without: Option<RoomChannelId>,
) -> Vec<(RoomChannelId, OrderKey)> {
    let mut siblings: Vec<_> = state
        .channels()
        .filter(|(id, channel)| Some(*id) != without && channel.archived.is_none())
        .map(|(id, _)| (id, resolved_channel_bucket(state, id)))
        .filter(|(_, (resolved, _))| *resolved == bucket)
        .map(|(id, (_, key))| (id, key))
        .collect();
    siblings.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    siblings
}

/// The order key a freshly created category should carry to land at the end
/// of the Space's current, active category list (ADR 0055 plan slice S20;
/// see [`super::ScopedRoomUseCases::create_category`]'s own doc for why
/// "append at the end" needs no caller-supplied neighbours the way a
/// channel move does), plus the active categories whose keys must change
/// with it ([`append_placements`]; empty unless the last key had no room
/// left after it). Archived categories are excluded from "current" here for
/// the same reason [`super::ScopedRoomUseCases::categories`] excludes them
/// from what it returns: archiving is terminal, so an archived category's
/// own order key is dead weight that should never influence where a *new*,
/// live category lands. The last key in `(key, id)` order is the maximum
/// key, so [`OrderKey::after`] of it sorts strictly after every active
/// category, including two that already share that key from a past
/// concurrent creation.
pub(super) fn next_category_placements(
    state: &GovernanceState,
    room_id: RoomId,
) -> Result<(OrderKey, Vec<(RoomCategoryId, OrderKey)>), ScopedRoomError> {
    append_placements(&category_siblings(state), |_| true, room_id)
}

/// The order key a freshly created channel's own `CHANNEL_PLACEMENT_SET`
/// carries (test round 1, backlog item D): the end of the uncategorised
/// bucket a new channel lands in, by [`next_category_placements`]'s rule
/// for channels -- a channel never placed counts at [`OrderKey::first`]
/// ([`resolved_channel_bucket`]) -- plus the uncategorised channels whose
/// keys must change with it, empty unless the last key had no room left.
/// Without it every new channel resolved to [`OrderKey::first`]: new
/// channels listed in the random order of their ids, and a move between two
/// of them found no key strictly between theirs.
pub(super) fn next_channel_placements(
    state: &GovernanceState,
    room_id: RoomId,
    account_id: AccountId,
) -> Result<(OrderKey, Vec<(RoomChannelId, OrderKey)>), ScopedRoomError> {
    append_placements(
        &channel_siblings(state, None, None),
        movable_channel(state, account_id),
        room_id,
    )
}

/// Whether `account_id` may re-place a sibling channel while respacing: it
/// must read the channel, or the placement is refused
/// (`ScopedRejectReason::ChannelAccessDenied`) and with it the whole batch.
fn movable_channel(
    state: &GovernanceState,
    account_id: AccountId,
) -> impl Fn(RoomChannelId) -> bool + '_ {
    move |channel_id| state.channel_access(account_id, channel_id).is_some()
}

/// Resolves one [`super::ScopedChannelNeighbors`] side to the exact
/// [`OrderKey`] [`resolve_move_placements`] should generate against, or the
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

/// Every placement [`super::ScopedRoomUseCases::move_channel`] writes, from
/// the caller's own neighbour references rather than a caller-computed key
/// (ADR 0055 plan slice S20; see [`super::ScopedChannelNeighbors`]'s own doc
/// for the four shapes and which `OrderKey` generator each maps to). Both
/// neighbour sides are resolved against `target_category_id` -- the bucket
/// this move places `channel_id` into -- via [`resolve_channel_neighbor`],
/// which is also where an unknown or wrong-bucket neighbour is refused; the
/// placements themselves come from [`plan_move`]. A neighbour naming the
/// moved channel itself, or a stale pair [`plan_move`] cannot honour, is
/// refused as [`ScopedRoomError::OrderKeyBoundReached`] so the caller
/// re-reads the list; so is a spot that only channels `account_id` cannot
/// read hem in ([`respace_around`]).
pub(super) fn resolve_move_placements(
    state: &GovernanceState,
    room_id: RoomId,
    account_id: AccountId,
    channel_id: RoomChannelId,
    target_category_id: Option<RoomCategoryId>,
    neighbors: ScopedChannelNeighbors,
) -> Result<Vec<(RoomChannelId, OrderKey)>, ScopedRoomError> {
    let refused = ScopedRoomError::OrderKeyBoundReached { room_id };
    if neighbors.after == Some(channel_id) || neighbors.before == Some(channel_id) {
        return Err(refused);
    }
    let after = resolve_channel_neighbor(state, room_id, target_category_id, neighbors.after)?;
    let before = resolve_channel_neighbor(state, room_id, target_category_id, neighbors.before)?;
    let siblings = channel_siblings(state, target_category_id, Some(channel_id));
    let (own, changed) = plan_move(
        &siblings,
        neighbors.after.zip(after),
        neighbors.before.zip(before),
        movable_channel(state, account_id),
    )
    .ok_or(refused)?;
    let mut placements = vec![(channel_id, own)];
    placements.extend(changed);
    Ok(placements)
}

/// Where one moved item lands among `siblings` (its bucket's current
/// `(key, id)` order, the item itself left out), given the neighbours it
/// should sit after and before, each with its current key: the item's key
/// and the siblings whose keys change with it.
///
/// Whenever a single fresh key fits, that is the whole move:
/// [`OrderKey::between`] the two neighbours, [`OrderKey::after`] the one it
/// follows, [`OrderKey::before`] the one it precedes, or
/// [`OrderKey::first`] with neither. Otherwise -- the spot has run out of
/// room, or the neighbours share one key from concurrent moves or an older
/// store -- the item goes in by the neighbours' positions and the run
/// around it is respaced ([`respace_around`]), which always fits, so no
/// number of moves can leave a bucket where a valid move finds no keys.
/// That fallback needs the neighbours still adjacent as the author sees
/// them -- only siblings `movable` refuses (channels it does not read, which
/// its list hides) may sit between them -- or the one named neighbour still
/// present; the item then takes the first gap there with room, nearest the
/// named neighbour. `None` for a stale pair, never a placement somewhere the
/// caller did not ask for, and `None` when siblings `movable` refuses hem
/// every such gap in too tightly.
pub(super) fn plan_move<I: Copy + PartialEq>(
    siblings: &[(I, OrderKey)],
    after: Option<(I, OrderKey)>,
    before: Option<(I, OrderKey)>,
    movable: impl Fn(I) -> bool,
) -> Option<(OrderKey, Vec<(I, OrderKey)>)> {
    let fast = match (&after, &before) {
        (None, None) => Ok(OrderKey::first()),
        (Some((_, after)), None) => after.after(),
        (None, Some((_, before))) => before.before(),
        (Some((_, after)), Some((_, before))) => OrderKey::between(after, before),
    };
    if let Ok(key) = fast {
        return Some((key, Vec::new()));
    }
    let position = |neighbor: &Option<(I, OrderKey)>| {
        neighbor
            .as_ref()
            .map(|(id, _)| siblings.iter().position(|(candidate, _)| candidate == id))
    };
    let hidden = |(id, _): &(I, OrderKey)| !movable(*id);
    let gaps: Vec<usize> = match (position(&after), position(&before)) {
        (Some(Some(after)), Some(Some(before)))
            if after < before && siblings[after + 1..before].iter().all(hidden) =>
        {
            (after + 1..=before).collect()
        }
        (Some(Some(after)), None) => {
            let hidden_run = siblings[after + 1..]
                .iter()
                .take_while(|s| hidden(s))
                .count();
            (after + 1..=after + 1 + hidden_run).collect()
        }
        (None, Some(Some(before))) => {
            let hidden_run = siblings[..before]
                .iter()
                .rev()
                .take_while(|s| hidden(s))
                .count();
            (before - hidden_run..=before).rev().collect()
        }
        _ => return None,
    };
    gaps.into_iter()
        .find_map(|gap| respace_around(siblings, gap, &movable))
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

/// The causal parents an operation names when its scope holds `heads` and
/// its own chain's previous operation is `previous`: every head but
/// `previous`, ascending by id, and when there are more than an operation
/// may name (`ROOM_OPERATION_CAUSAL_PARENTS`), the smallest ids. The
/// author's next operation names the next ones, so a scope with many heads
/// is merged a step at a time instead of refusing every write.
pub(super) fn bounded_parents(
    mut heads: Vec<RoomOperationId>,
    previous: Option<RoomOperationId>,
) -> RoomOperationCausalParents {
    if let Some(previous) = previous {
        heads.retain(|head| *head != previous);
    }
    heads.sort_unstable();
    heads.dedup();
    heads.truncate(hub_core::limits::ROOM_OPERATION_CAUSAL_PARENTS);
    hub_core::bounded::BoundedVec::new(heads).expect("truncated to the bound")
}

/// `scope`'s current heads (from `Store::room_scoped_heads`) minus
/// `previous`: every head, or the 32 smallest when the scope holds more
/// than an operation may name. Together with `previous` itself the operation
/// depends on that many heads of the scope's frontier, and its successors
/// name the rest, so a large scope is merged a step at a time.
pub(super) fn causal_parents_excluding(
    store: &Store,
    scope: RoomScopeIdBody,
    previous: Option<RoomOperationId>,
) -> Result<RoomOperationCausalParents, ScopedRoomError> {
    let scope_id = derive_room_scope_id(&scope)?;
    let generation_id = genesis_generation_id(scope_id)?;
    let heads = store.room_scoped_heads(scope_id, generation_id)?;
    Ok(bounded_parents(heads, previous))
}

/// Where an own governance record of this device in `scope` goes, and the
/// earliest time it may be signed at ([`governance_step`]).
pub(super) struct GovernanceStep {
    pub(super) author_seq: u64,
    pub(super) previous: Option<RoomOperationId>,
    pub(super) causal_parents: RoomOperationCausalParents,
    /// ADR 0062 H4, N4 and ADR 0066 section 7: the signed time of the
    /// author's own previous operation, and of each named parent less the
    /// future-dated slack. A record signed at or after it is never dated
    /// before its own chain, which every member refuses for a loss, nor more
    /// than the slack before what it names (`ClockBeforeParent`), whatever
    /// this clock says.
    pub(super) floor_ms: u64,
}

/// The newest record of one chain at or below a time: `(time, id, seq)`.
type NewestWithin<'a> =
    dyn Fn(&hub_core::ids::ChainRef, u64) -> Option<(u64, RoomOperationId, u64)> + 'a;

/// CLK-1 / SP-5: `step` ([`next_step_after`]) kept within `bound_ms`, this
/// device's clock plus the future-dated slack while our servers agree it is
/// right (`governance::own_chain_bound_ms`; `None` keeps the step as it is,
/// since a clock far behind cannot be told from records signed far ahead
/// without them). A record of this device's chain signed while its clock was
/// far ahead is held `FutureDated` by every member, and by this device too
/// once its clock is set right, so a record resting on it would wait with it
/// until real time reaches that date. When the step's previous record is
/// dated past the bound, the step goes on from the chain's newest record
/// within it instead (`newest_within`, the evaluator's own index of the chain,
/// so after the first such step every later one continues that branch
/// linearly, whatever names it meanwhile), or starts the chain afresh when
/// every record of it is dated past the bound and it is held from its first;
/// a chain it cannot read back that far is refused politely. It names no
/// parent dated past the bound. The first record so signed is one
/// same-sequence fork of the far-dated one, which governance judges like any
/// fork; members that never held the far-dated record see a linear chain.
/// Its floor is within the bound as well, so a corrected clock signs records
/// every member admits now. One read per named parent, as the floor needs.
pub(super) fn governance_step(
    store: &Store,
    scope: RoomScopeIdBody,
    batch: &[SignedRoomScopedOperation],
    step: (u64, Option<RoomOperationId>, RoomOperationCausalParents),
    bound_ms: Option<u64>,
    newest_within: &NewestWithin<'_>,
) -> Result<GovernanceStep, ScopedRoomError> {
    let bound_ms = bound_ms.unwrap_or(u64::MAX);
    let scope_id = derive_room_scope_id(&scope)?;
    let signed =
        |id: RoomOperationId| -> Result<Option<SignedRoomScopedOperation>, ScopedRoomError> {
            match batch
                .iter()
                .find(|operation| operation.unsigned.operation_id == id)
            {
                Some(operation) => Ok(Some(operation.clone())),
                None => Ok(store.room_scoped_durable_operation(scope_id, id)?),
            }
        };
    let (mut author_seq, mut previous, parents) = step;
    let mut previous_at = 0;
    if let Some(id) = previous
        && let Some(operation) = signed(id)?
    {
        let body = &operation.unsigned.id_body;
        if body.created_at_ms <= bound_ms {
            previous_at = body.created_at_ms;
        } else {
            let chain = hub_room::governance_chain_ref(body).ok_or(ScopedRoomError::Rejected(
                ScopedRejectReason::InvalidPayload,
            ))?;
            match newest_within(&chain, bound_ms) {
                Some((seq, resumed, signed_at)) => {
                    author_seq = seq
                        .checked_add(1)
                        .ok_or(ScopedRoomError::AuthorSequenceExhausted)?;
                    previous = Some(resumed);
                    previous_at = signed_at;
                }
                None => {
                    // Every record of the chain held is dated past the bound: start afresh
                    // only when the chain is held back to its first record.
                    let mut at = body.previous_operation_id;
                    while let Some(earlier) = at {
                        let Some(operation) = signed(earlier)? else {
                            return Err(ScopedRoomError::Pending { missing: 1 });
                        };
                        at = operation.unsigned.id_body.previous_operation_id;
                    }
                    (author_seq, previous) = (1, None);
                }
            }
        }
    }
    let mut floor_ms = previous_at;
    let mut kept = Vec::with_capacity(parents.as_slice().len());
    for named in parents.as_slice().iter().copied() {
        if Some(named) == previous {
            continue;
        }
        match signed(named)? {
            Some(operation) if operation.unsigned.id_body.created_at_ms > bound_ms => {}
            Some(operation) => {
                floor_ms = floor_ms.max(
                    operation
                        .unsigned
                        .id_body
                        .created_at_ms
                        .saturating_sub(hub_room::FUTURE_DATED_MS),
                );
                kept.push(named);
            }
            None => kept.push(named),
        }
    }
    Ok(GovernanceStep {
        author_seq,
        previous,
        causal_parents: BoundedVec::new(kept)?,
        floor_ms,
    })
}

/// ADR 0062 N2: a device its account removed at `removed_at_ms`, whose past a fix bounds.
#[derive(Clone, Copy, Debug)]
pub(super) struct RemovedDevice {
    pub(super) account_id: AccountId,
    pub(super) device_id: DeviceId,
    pub(super) generation: u32,
    pub(super) removed_at_ms: u64,
}

impl RemovedDevice {
    /// Whether `operation` is this device's, signed at or after its removal.
    fn signed_after(&self, operation: &SignedRoomScopedOperation) -> bool {
        let body = &operation.unsigned.id_body;
        body.author_account_id == self.account_id
            && body.author_device_id == self.device_id
            && body.author_device_generation == self.generation
            && body.created_at_ms >= self.removed_at_ms
    }
}

/// ADR 0062 N2: `parents` with every record `removed` signed at or after its removal replaced
/// by what it rests on, so a fix never has such a record in its causal past.
pub(super) fn parents_before_removal(
    store: &Store,
    scope: RoomScopeIdBody,
    parents: RoomOperationCausalParents,
    removed: RemovedDevice,
) -> Result<RoomOperationCausalParents, ScopedRoomError> {
    let scope_id = derive_room_scope_id(&scope)?;
    let mut kept = std::collections::BTreeSet::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut work: Vec<RoomOperationId> = parents.as_slice().to_vec();
    while let Some(operation_id) = work.pop() {
        if !seen.insert(operation_id) {
            continue;
        }
        match store.room_scoped_durable_operation(scope_id, operation_id)? {
            Some(operation) if removed.signed_after(&operation) => {
                let body = &operation.unsigned.id_body;
                work.extend(body.previous_operation_id);
                work.extend(body.causal_parents.as_slice().iter().copied());
            }
            _ => {
                kept.insert(operation_id);
            }
        }
    }
    Ok(BoundedVec::new(kept.into_iter().collect())?)
}

/// ADR 0062 N2: the newest record of `removed`'s chain in `scope` signed before its removal,
/// as `(seq, id)`, walking back from the chain's tip this store holds.
pub(super) fn top_before_removal(
    store: &Store,
    scope: RoomScopeIdBody,
    removed: RemovedDevice,
) -> Result<Option<(u64, RoomOperationId)>, ScopedRoomError> {
    let scope_id = derive_room_scope_id(&scope)?;
    let (_, mut current) = next_author_step(
        store,
        scope,
        removed.account_id,
        removed.device_id,
        removed.generation,
    )?;
    while let Some(operation_id) = current {
        let Some(operation) = store.room_scoped_durable_operation(scope_id, operation_id)? else {
            return Ok(None);
        };
        if !removed.signed_after(&operation) {
            return Ok(Some((operation.unsigned.id_body.author_seq, operation_id)));
        }
        current = operation.unsigned.id_body.previous_operation_id;
    }
    Ok(None)
}

/// Every `WRITER_LANE` scope of `channel_id` this store holds, from its
/// registry of known scopes (ADR 0055 plan slices S21, S31b, S34b and S34d):
/// one per (account, membership incarnation) with an operation admitted
/// there, whatever gave that account access -- the owner, the Admin class, a
/// member grant, a role grant or a grant to everyone -- each once. That
/// includes a removed member's lanes: a kick, ban or leave refuses only what
/// the member signed after it (ADR 0066) rather than erasing the lane, so
/// what the member wrote before it is still the channel's history, shown
/// with its author. A lane this store holds nothing of has nothing to fold either.
///
/// A writer lane is not a Space-wide singleton the way `space_scope`/
/// `channel_scope` are: there is one per (channel, account, membership
/// incarnation), so a caller that needs to see *every* member's own message
/// history for this channel -- not only one particular account's -- must
/// fold state or read raw operations over this whole set, never over one
/// `writer_scope` alone. Reads go through the content index since plan
/// slice S46e, and `super::sync`'s visibility filter reads a channel's lanes
/// from its lane rows since P2.1, so only tests still collect the set from
/// the registry.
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
/// scopes the caller already read (ADR 0055 plan slice S34e).
#[cfg(test)]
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

/// One epoch's key sealed to one device as a compact grant (P-KEY-BUNDLE),
/// before [`author_keys_sealed_operations`] carries it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SealedEpochKey {
    pub(super) epoch_id: ChannelKeyEpochId,
    pub(super) entry: KeyBundleEntry,
}

/// Groups `keys` by epoch and target account into the compact groups one
/// `KEYS_SEALED` each carries (P-KEY-BUNDLE D4): each group's devices
/// ascending, an exact duplicate device dropped, at most
/// [`KEY_GRANT_DEVICES_PER_ACCOUNT`] a group. Ordered by epoch, then account,
/// for a deterministic batch. Pure, so it is unit-tested directly.
pub(super) fn group_sealed_keys(
    keys: Vec<SealedEpochKey>,
) -> Result<Vec<(ChannelKeyEpochId, CompactKeyGrantGroup)>, ScopedRoomError> {
    let mut by_account: BTreeMap<(ChannelKeyEpochId, AccountId), Vec<KeyBundleEntry>> =
        BTreeMap::new();
    for key in keys {
        by_account
            .entry((key.epoch_id, key.entry.target_account_id))
            .or_default()
            .push(key.entry);
    }
    let mut groups = Vec::new();
    for ((epoch_id, account_id), mut entries) in by_account {
        entries.sort_by_key(|entry| entry.device.device_id);
        entries.dedup_by_key(|entry| entry.device.device_id);
        for chunk in entries.chunks(KEY_GRANT_DEVICES_PER_ACCOUNT) {
            let Some(first) = chunk.first() else {
                continue;
            };
            let devices = chunk.iter().map(|entry| entry.device.clone()).collect();
            groups.push((
                epoch_id,
                CompactKeyGrantGroup {
                    target_account_id: account_id,
                    recipient_membership_operation_id: first.recipient_membership_operation_id,
                    target_manifest_id: first.target_manifest_id,
                    devices: BoundedVec::new(devices)?,
                },
            ));
        }
    }
    Ok(groups)
}

/// Deals `groups` ([`group_sealed_keys`]'s) into what each `KEYS_SEALED`
/// carries: groups of one epoch, at most [`ROOM_SCOPED_KEYS_SEALED_GROUPS`]
/// and no account twice, as the action's shape asks. An account with more
/// devices than one group holds has its second group in a second operation,
/// beside every other account's second one, and so on.
fn sealed_key_batches(
    groups: Vec<(ChannelKeyEpochId, CompactKeyGrantGroup)>,
) -> Vec<(ChannelKeyEpochId, Vec<CompactKeyGrantGroup>)> {
    let mut turns: BTreeMap<(ChannelKeyEpochId, usize), Vec<CompactKeyGrantGroup>> =
        BTreeMap::new();
    let mut last: Option<(ChannelKeyEpochId, AccountId)> = None;
    let mut turn = 0;
    for (epoch_id, group) in groups {
        let owner = (epoch_id, group.target_account_id);
        turn = if last == Some(owner) { turn + 1 } else { 0 };
        last = Some(owner);
        turns.entry((epoch_id, turn)).or_default().push(group);
    }
    turns
        .into_iter()
        .flat_map(|((epoch_id, _), groups)| {
            groups
                .chunks(ROOM_SCOPED_KEYS_SEALED_GROUPS)
                .map(|chunk| (epoch_id, chunk.to_vec()))
                .collect::<Vec<_>>()
        })
        .collect()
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
        ext: Default::default(),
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

/// `device`'s writer-lane `ANCHORED` of `writer` at `step` (see
/// [`sign_writer_control`]): the lane's operations from it on are written
/// under `anchor` (P-SPACE-AUTHZ).
pub(super) fn sign_writer_anchored(
    device: &DeviceKeyBundle,
    author: &AcceptedRoomAccountAuthority,
    writer: RoomScopeIdBody,
    step: WriterStep,
    anchor: RoomScopedAnchor,
    now_ms: u64,
) -> Result<SignedRoomScopedOperation, ScopedRoomError> {
    let action = RoomScopedWriterAnchoredAction {
        version: WireVersion::new(),
        kind: RoomScopedWriterActionKind::ANCHORED,
        anchor,
        ext: Default::default(),
    };
    sign_writer_control(device, author, writer, step, &action, now_ms)
}

/// The anchor this device writes under now in `room_id` (P-SPACE-AUTHZ
/// section 1): the Space scope's heads this store holds and, for a lane of
/// `channel_id`, that channel's authority-scope heads, each the newest
/// [`ROOM_SCOPED_ANCHOR_HEADS`] by when `state`, the room's governance, says
/// they were signed.
pub(super) fn current_anchor(
    store: &Store,
    state: &GovernanceState,
    room_id: RoomId,
    channel_id: Option<RoomChannelId>,
) -> Result<RoomScopedAnchor, ScopedRoomError> {
    let newest = |scope: RoomScopeIdBody| -> Result<Vec<RoomOperationId>, ScopedRoomError> {
        let scope_id = derive_room_scope_id(&scope)?;
        let mut heads = store.room_scoped_heads(scope_id, genesis_generation_id(scope_id)?)?;
        heads.sort_unstable_by_key(|head| {
            std::cmp::Reverse((state.created_at(*head).unwrap_or(0), *head))
        });
        heads.truncate(ROOM_SCOPED_ANCHOR_HEADS);
        heads.sort_unstable();
        heads.dedup();
        Ok(heads)
    };
    let space = newest(space_scope(room_id))?;
    let channel = match channel_id {
        Some(channel_id) => newest(channel_scope(room_id, channel_id))?,
        None => Vec::new(),
    };
    Ok(RoomScopedAnchor {
        space: BoundedVec::new(space)?,
        channel: BoundedVec::new(channel)?,
    })
}

/// Current durable anchor extended by this one uncommitted founding batch.
pub(super) fn current_anchor_after(
    store: &Store,
    state: &GovernanceState,
    room_id: RoomId,
    channel_id: Option<RoomChannelId>,
    batch: &[SignedRoomScopedOperation],
) -> Result<RoomScopedAnchor, ScopedRoomError> {
    let mut anchor = current_anchor(store, state, room_id, channel_id)?;
    for (scope, part) in [
        (Some(space_scope(room_id)), &mut anchor.space),
        (
            channel_id.map(|channel| channel_scope(room_id, channel)),
            &mut anchor.channel,
        ),
    ] {
        let Some(scope) = scope else {
            continue;
        };
        let mut heads = part.as_slice().to_vec();
        for operation in batch
            .iter()
            .filter(|operation| operation.unsigned.id_body.scope == scope)
        {
            let body = &operation.unsigned.id_body;
            heads.retain(|id| {
                Some(*id) != body.previous_operation_id
                    && !body.causal_parents.as_slice().contains(id)
            });
            heads.push(operation.unsigned.operation_id);
        }
        heads.sort_unstable();
        heads.dedup();
        *part = BoundedVec::new(heads)?;
    }
    Ok(anchor)
}

/// `device`'s writer-lane `OPENED` of `writer`, `author`'s lane of one
/// channel, at `step` (see [`sign_writer_control`]): the lane's first
/// segment, under a fresh branch nonce.
pub(super) fn sign_writer_opened(
    device: &DeviceKeyBundle,
    author: &AcceptedRoomAccountAuthority,
    writer: RoomScopeIdBody,
    step: WriterStep,
    anchor: RoomScopedAnchor,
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
        ext: RoomScopedWriterOpenedExtensions {
            anchor: Some(anchor),
            ..Default::default()
        },
    };
    sign_writer_control(device, author, writer, step, &action, now_ms)
}

/// Wraps `grants` into signed writer-lane `KEYS_SEALED` operations, their
/// account groups ([`group_sealed_keys`]) at most
/// [`ROOM_SCOPED_KEYS_SEALED_GROUPS`] an operation and one epoch each (ADR
/// 0055 plan slice S46a, P-KEY-BUNDLE D4), in `author`'s own writer lane of
/// `channel_id`, under the membership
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
    grants: Vec<SealedEpochKey>,
    now_ms: u64,
) -> Result<Vec<SignedRoomScopedOperation>, ScopedRoomError> {
    author_keys_sealed_operations_with_root(
        app, device, author, state, channel_id, batch, grants, now_ms, None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn author_keys_sealed_operations_with_root(
    app: &HubApp,
    device: &DeviceKeyBundle,
    author: &AcceptedRoomAccountAuthority,
    state: &GovernanceState,
    channel_id: RoomChannelId,
    batch: &[SignedRoomScopedOperation],
    grants: Vec<SealedEpochKey>,
    now_ms: u64,
    audience_root: Option<[u8; 32]>,
) -> Result<Vec<SignedRoomScopedOperation>, ScopedRoomError> {
    let groups = group_sealed_keys(grants)?;
    if groups.is_empty() {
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
        let anchor = current_anchor_after(store, state, room_id, Some(channel_id), batch)?;
        let opened = sign_writer_opened(device, author, writer, step, anchor, now_ms)?;
        chain.push(opened.clone());
        operations.push(opened);
    }
    for (epoch_id, chunk) in sealed_key_batches(groups) {
        let action = RoomScopedWriterKeysSealedAction {
            version: WireVersion::new(),
            kind: RoomScopedWriterActionKind::KEYS_SEALED,
            epoch_id,
            groups: BoundedVec::new(chunk)?,
            ext: hub_core::room_scoped_writer::AudienceGrantExtensions {
                audience_root,
                ..Default::default()
            },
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
        channel_epoch_key_grant::CompactKeyGrantDevice,
        ids::ManifestId,
        limits::ROOM_SCOPED_ORDER_KEY_BYTES,
        wire::{ContentKeyCiphertext, HpkeEncapsulation},
    };

    /// S3: every head but the operation's own previous one is named.
    #[test]
    fn bounded_parents_names_every_head_but_the_previous() {
        let heads: Vec<RoomOperationId> = (1..=5)
            .rev()
            .map(|marker| RoomOperationId::from_bytes([marker; 32]))
            .collect();
        let previous = RoomOperationId::from_bytes([3; 32]);
        let parents = bounded_parents(heads, Some(previous));
        let named: Vec<RoomOperationId> = parents.as_slice().to_vec();
        assert_eq!(
            named,
            [1, 2, 4, 5]
                .into_iter()
                .map(|marker| RoomOperationId::from_bytes([marker; 32]))
                .collect::<Vec<_>>()
        );
    }

    /// S3: past the number of parents an operation may name, the smallest ids
    /// are named; the next operation names the next ones.
    #[test]
    fn bounded_parents_names_the_smallest_ids_past_the_bound() {
        let heads: Vec<RoomOperationId> = (1..=40)
            .rev()
            .map(|marker| RoomOperationId::from_bytes([marker; 32]))
            .collect();
        let parents = bounded_parents(heads.clone(), None);
        let named: Vec<RoomOperationId> = parents.as_slice().to_vec();
        assert_eq!(named.len(), hub_core::limits::ROOM_OPERATION_CAUSAL_PARENTS);
        assert_eq!(
            named,
            (1..=32)
                .map(|marker| RoomOperationId::from_bytes([marker; 32]))
                .collect::<Vec<_>>()
        );
        let previous = RoomOperationId::from_bytes([1; 32]);
        let next: Vec<RoomOperationId> = bounded_parents(heads, Some(previous)).as_slice().to_vec();
        assert_eq!(
            next,
            (2..=33)
                .map(|marker| RoomOperationId::from_bytes([marker; 32]))
                .collect::<Vec<_>>()
        );
    }

    /// A shape-irrelevant sealed key of `epoch_marker` to `device_marker` of
    /// `account_marker`: [`group_sealed_keys`] never validates shape.
    fn key(epoch_marker: u8, account_marker: u8, device_marker: u8) -> SealedEpochKey {
        SealedEpochKey {
            epoch_id: ChannelKeyEpochId::from_bytes([epoch_marker; 32]),
            entry: KeyBundleEntry {
                target_account_id: AccountId::from_bytes([account_marker; 32]),
                recipient_membership_operation_id: RoomOperationId::from_bytes([7; 32]),
                target_manifest_id: ManifestId::from_bytes([5; 32]),
                device: CompactKeyGrantDevice {
                    device_id: DeviceId::from_bytes([device_marker; 32]),
                    device_generation: 1,
                    hpke_enc: HpkeEncapsulation::from_bytes([8; 32]),
                    wrapped_key: ContentKeyCiphertext::from_bytes([9; 48]),
                    wrapped_history_key: None,
                },
            },
        }
    }

    /// One group per epoch and account, its devices ascending and a duplicate
    /// dropped; two epochs or two accounts never share a group.
    #[test]
    fn sealed_keys_group_by_epoch_and_account_sorted_and_deduped() {
        let keys = vec![
            key(1, 4, 3),
            key(1, 4, 1),
            key(1, 4, 3),
            key(1, 6, 2),
            key(2, 4, 1),
        ];
        let groups = group_sealed_keys(keys).unwrap();
        let shape: Vec<(u8, u8, Vec<u8>)> = groups
            .iter()
            .map(|(epoch_id, group)| {
                (
                    epoch_id.as_bytes()[0],
                    group.target_account_id.as_bytes()[0],
                    group
                        .devices
                        .as_slice()
                        .iter()
                        .map(|device| device.device_id.as_bytes()[0])
                        .collect(),
                )
            })
            .collect();
        assert_eq!(
            shape,
            vec![(1, 4, vec![1, 3]), (1, 6, vec![2]), (2, 4, vec![1])]
        );
        assert!(group_sealed_keys(Vec::new()).unwrap().is_empty());
    }

    /// 0.0.3: an account with a sixth device had two groups in one operation, whose shape
    /// refuses an account named twice, so no channel could be keyed at all. Every batch is a
    /// valid action, and together they carry each device once.
    #[test]
    fn an_account_with_more_devices_than_a_group_is_sealed_over_several_operations() {
        for (accounts, devices, operations) in [(1, 5, 1), (1, 6, 2), (3, 12, 3), (70, 6, 4)] {
            let keys: Vec<SealedEpochKey> = (1..=accounts)
                .flat_map(|account| (1..=devices).map(move |device| key(1, account, device)))
                .collect();
            let batches = sealed_key_batches(group_sealed_keys(keys).unwrap());
            assert_eq!(
                batches.len(),
                operations,
                "{accounts} accounts of {devices}"
            );
            let mut sealed = Vec::new();
            for (epoch_id, groups) in batches {
                sealed.extend(groups.iter().flat_map(|group| {
                    group
                        .devices
                        .as_slice()
                        .iter()
                        .map(|device| (group.target_account_id, device.device_id))
                }));
                RoomScopedWriterKeysSealedAction {
                    version: WireVersion::new(),
                    kind: RoomScopedWriterActionKind::KEYS_SEALED,
                    epoch_id,
                    groups: BoundedVec::new(groups).unwrap(),
                    ext: Default::default(),
                }
                .validate_shape()
                .unwrap();
            }
            let every = sealed.len();
            sealed.sort_unstable();
            sealed.dedup();
            assert_eq!(every, usize::from(accounts) * usize::from(devices));
            assert_eq!(sealed.len(), every);
        }
    }

    /// Small deterministic generator, so the randomised move tests replay.
    struct Xorshift(u64);

    impl Xorshift {
        fn below(&mut self, bound: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            usize::try_from(self.0 % u64::try_from(bound).unwrap()).unwrap()
        }
    }

    fn order_key(bytes: &[u8]) -> OrderKey {
        OrderKey::from_bytes(bytes.to_vec()).unwrap()
    }

    /// A bucket of `u32` ids, sorted the way the read side sorts channels.
    fn sorted(bucket: &mut [(u32, OrderKey)]) {
        bucket.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    }

    /// One random move, applied exactly as `move_channel` applies its
    /// placements: the moved item may go to the top, the bottom, or between
    /// any two adjacent items, and the bucket must then list it right there
    /// with everyone else in their old relative order.
    fn random_move(random: &mut Xorshift, bucket: &mut Vec<(u32, OrderKey)>) {
        let moved = bucket[random.below(bucket.len())].0;
        let siblings: Vec<_> = bucket
            .iter()
            .filter(|(id, _)| *id != moved)
            .cloned()
            .collect();
        let target = random.below(siblings.len() + 1);
        let after = target.checked_sub(1).map(|index| siblings[index].clone());
        let before = siblings.get(target).cloned();
        let (own, changed) = plan_move(&siblings, after, before, |_| true)
            .unwrap_or_else(|| panic!("no placement for {moved} at {target} in {bucket:?}"));
        let mut expected: Vec<u32> = siblings.iter().map(|(id, _)| *id).collect();
        expected.insert(target, moved);

        bucket.retain(|(id, _)| *id != moved);
        bucket.push((moved, own));
        for (id, key) in changed {
            bucket
                .iter_mut()
                .find(|(candidate, _)| *candidate == id)
                .unwrap()
                .1 = key;
        }
        sorted(bucket);
        let listed: Vec<u32> = bucket.iter().map(|(id, _)| *id).collect();
        assert_eq!(listed, expected);
    }

    /// External findings round 4, #1: thousands of random moves -- to the
    /// top, to the bottom, between any two -- never run out of keys, and
    /// keys stay strictly ordered, so the order is never stuck.
    #[test]
    fn random_moves_never_get_stuck_and_keep_keys_strict() {
        let mut random = Xorshift(0x2545_F491_4F6C_DD1D);
        for size in [2, 3, 7, 40] {
            let mut bucket = Vec::new();
            for id in 0..size {
                let (key, changed) =
                    append_placements(&bucket, |_| true, RoomId::from_bytes([1; 32])).unwrap();
                assert!(changed.is_empty());
                bucket.push((id, key));
            }
            for _ in 0..5_000 {
                random_move(&mut random, &mut bucket);
                assert!(bucket.windows(2).all(|pair| pair[0].1 < pair[1].1));
                assert!(
                    bucket
                        .iter()
                        .all(|(_, key)| key.as_bytes().len() <= ROOM_SCOPED_ORDER_KEY_BYTES)
                );
            }
        }
    }

    /// The same, hammering one spot: always to the top, always to the
    /// bottom, always between the first two.
    #[test]
    fn crowding_one_spot_respaces_instead_of_failing() {
        type Pick = fn(usize) -> (usize, usize);
        let picks: [Pick; 3] = [|len| (len - 1, 0), |_| (0, usize::MAX), |len| (len - 1, 1)];
        for pick in picks {
            let mut bucket: Vec<(u32, OrderKey)> = (0..4_u8)
                .map(|id| (u32::from(id), order_key(&[0x40 + id])))
                .collect();
            let mut respaced = 0;
            for _ in 0..10_000 {
                let (from, target) = pick(bucket.len());
                let moved = bucket[from].0;
                let siblings: Vec<_> = bucket
                    .iter()
                    .filter(|(id, _)| *id != moved)
                    .cloned()
                    .collect();
                let target = target.min(siblings.len());
                let after = target.checked_sub(1).map(|index| siblings[index].clone());
                let before = siblings.get(target).cloned();
                let (own, changed) = plan_move(&siblings, after, before, |_| true).unwrap();
                respaced += usize::from(!changed.is_empty());
                bucket.retain(|(id, _)| *id != moved);
                bucket.push((moved, own));
                for (id, key) in changed {
                    bucket
                        .iter_mut()
                        .find(|(candidate, _)| *candidate == id)
                        .unwrap()
                        .1 = key;
                }
                sorted(&mut bucket);
                assert!(bucket.windows(2).all(|pair| pair[0].1 < pair[1].1));
            }
            // Respacing is the rare backstop, not the normal path.
            assert!(respaced < 200, "{respaced}");
        }
    }

    /// Keys a peer may legally hold -- the smallest key, keys equal to
    /// their trailing-`MIN_DIGIT` spelling, full-length keys, ties -- never
    /// make a local move fail: the run around them is respaced.
    #[test]
    fn moves_around_hostile_but_valid_keys_still_succeed() {
        let full_low = vec![b'!'; ROOM_SCOPED_ORDER_KEY_BYTES];
        let full_high = vec![b'~'; ROOM_SCOPED_ORDER_KEY_BYTES];
        let mut bucket: Vec<(u32, OrderKey)> = vec![
            (0, order_key(b"!")),
            (1, order_key(b"!!")),
            (2, order_key(&full_low)),
            (3, order_key(b"O")),
            (4, order_key(b"O!")),
            (5, order_key(b"O!")),
            (6, order_key(b"O!!")),
            (7, order_key(&full_high)),
        ];
        sorted(&mut bucket);
        // Every spot has room for every item, before the smallest key too.
        for moved in 0..8 {
            let siblings: Vec<_> = bucket
                .iter()
                .filter(|(id, _)| *id != moved)
                .cloned()
                .collect();
            for target in 0..=siblings.len() {
                let after = target.checked_sub(1).map(|index| siblings[index].clone());
                let before = siblings.get(target).cloned();
                assert!(
                    plan_move(&siblings, after, before, |_| true).is_some(),
                    "{moved} at {target}"
                );
            }
        }
        let mut random = Xorshift(0x1234_5678_9ABC_DEF1);
        for _ in 0..5_000 {
            random_move(&mut random, &mut bucket);
        }
    }

    /// A stale pair -- neighbours that share a key but are not adjacent in
    /// `(key, id)` order -- is refused rather than placed elsewhere.
    #[test]
    fn a_stale_neighbour_pair_is_refused() {
        let key = order_key(b"O");
        let siblings = vec![(1_u32, key.clone()), (2, key.clone())];
        assert!(
            plan_move(
                &siblings,
                Some((2, key.clone())),
                Some((1, key.clone())),
                |_| true
            )
            .is_none()
        );
        let (own, changed) = plan_move(
            &siblings,
            Some((1, key.clone())),
            Some((2, key.clone())),
            |_| true,
        )
        .unwrap();
        let mut bucket = siblings.clone();
        bucket.push((3, own));
        for (id, new) in changed {
            bucket
                .iter_mut()
                .find(|(candidate, _)| *candidate == id)
                .unwrap()
                .1 = new;
        }
        sorted(&mut bucket);
        assert_eq!(
            bucket.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            vec![1, 3, 2]
        );
    }

    /// Appending never runs out either: once the last key is full, the tail
    /// is respaced with the new item at the end.
    #[test]
    fn appending_after_a_full_last_key_respaces_the_tail() {
        let room_id = RoomId::from_bytes([1; 32]);
        let mut bucket: Vec<(u32, OrderKey)> = vec![
            (0, order_key(b"O")),
            (1, order_key(&[b'~'; ROOM_SCOPED_ORDER_KEY_BYTES])),
        ];
        for id in 2..3_000 {
            let (key, changed) = append_placements(&bucket, |_| true, room_id).unwrap();
            for (sibling, new) in changed {
                bucket
                    .iter_mut()
                    .find(|(candidate, _)| *candidate == sibling)
                    .unwrap()
                    .1 = new;
            }
            bucket.push((id, key));
            let before = bucket.clone();
            sorted(&mut bucket);
            assert_eq!(bucket, before, "appended item must land last");
            assert!(bucket.windows(2).all(|pair| pair[0].1 < pair[1].1));
        }
    }

    /// Review follow-up: a sibling the author cannot read is never
    /// re-placed (its placement would be refused, and the whole move with
    /// it); it bounds the respaced run instead.
    #[test]
    fn respacing_never_re_places_an_unmovable_sibling() {
        let unmovable = |id: u32| id % 2 == 1;
        let room_id = RoomId::from_bytes([1; 32]);
        let mut random = Xorshift(0x0BAD_5EED_1234_5678);
        let mut bucket = Vec::new();
        for id in 0..12 {
            let (key, _) = append_placements(&bucket, |_| true, room_id).unwrap();
            bucket.push((id, key));
        }
        for _ in 0..5_000 {
            let movable: Vec<u32> = bucket
                .iter()
                .map(|(id, _)| *id)
                .filter(|id| !unmovable(*id))
                .collect();
            let moved = movable[random.below(movable.len())];
            let siblings: Vec<_> = bucket
                .iter()
                .filter(|(id, _)| *id != moved)
                .cloned()
                .collect();
            let target = random.below(siblings.len() + 1);
            let after = target.checked_sub(1).map(|index| siblings[index].clone());
            let before = siblings.get(target).cloned();
            let (own, changed) = plan_move(&siblings, after, before, |id| !unmovable(id)).unwrap();
            assert!(changed.iter().all(|(id, _)| !unmovable(*id)), "{changed:?}");
            let mut expected: Vec<u32> = siblings.iter().map(|(id, _)| *id).collect();
            expected.insert(target, moved);
            bucket.retain(|(id, _)| *id != moved);
            bucket.push((moved, own));
            for (id, key) in changed {
                bucket
                    .iter_mut()
                    .find(|(candidate, _)| *candidate == id)
                    .unwrap()
                    .1 = key;
            }
            sorted(&mut bucket);
            assert_eq!(
                bucket.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
                expected
            );
        }
        // Two unmovable siblings sharing a key leave no room between them:
        // refused, never re-placed.
        let key = order_key(b"O");
        let siblings = vec![(1_u32, key.clone()), (3, key.clone())];
        let hemmed = plan_move(
            &siblings,
            Some((1, key.clone())),
            Some((3, key.clone())),
            |id| !unmovable(id),
        );
        assert!(hemmed.is_none());
        assert!(respace_around(&siblings, 1, |id| !unmovable(id)).is_none());
        // The same pair, movable, is respaced.
        assert!(respace_around(&siblings, 1, |_| true).is_some());
    }

    /// Applies one plan's placements to `bucket` and re-sorts it.
    fn apply(
        bucket: &mut Vec<(u32, OrderKey)>,
        item: u32,
        own: OrderKey,
        changed: Vec<(u32, OrderKey)>,
    ) {
        bucket.retain(|(id, _)| *id != item);
        bucket.push((item, own));
        for (id, key) in changed {
            bucket
                .iter_mut()
                .find(|(candidate, _)| *candidate == id)
                .unwrap()
                .1 = key;
        }
        sorted(bucket);
    }

    /// Review follow-up (major): a channel the author was revoked from keeps
    /// its key frozen in the author's view. Frozen last at the largest key,
    /// it used to refuse every create by that author for good; the new
    /// channel now lands just before it, every time, the same way on every
    /// replica.
    #[test]
    fn appending_past_a_frozen_largest_key_lands_just_before_it() {
        let room_id = RoomId::from_bytes([1; 32]);
        let frozen = order_key(&[b'~'; ROOM_SCOPED_ORDER_KEY_BYTES]);
        let movable = |id: u32| id != 99;
        for start in [vec![(0, order_key(b"O")), (1, order_key(b"P"))], Vec::new()] {
            let mut bucket = start;
            bucket.push((99, frozen.clone()));
            sorted(&mut bucket);
            for item in 100..600 {
                let plan = append_placements(&bucket, movable, room_id).unwrap();
                assert_eq!(plan, append_placements(&bucket, movable, room_id).unwrap());
                let (own, changed) = plan;
                assert!(changed.iter().all(|(id, _)| movable(*id)), "{changed:?}");
                apply(&mut bucket, item, own, changed);
                let listed: Vec<u32> = bucket.iter().map(|(id, _)| *id).collect();
                assert_eq!(listed[listed.len() - 2..], [item, 99]);
                assert_eq!(bucket.last().unwrap().1, frozen);
            }
        }
    }

    /// Review follow-up: neighbours that are adjacent in what the author
    /// sees -- a channel it does not read sits between them in its state --
    /// still take a move when no single key fits, and the hidden channel is
    /// never re-placed.
    #[test]
    fn a_move_between_visible_neighbours_crosses_a_hidden_sibling() {
        let key = order_key(b"O");
        let hidden = |id: u32| id == 2;
        let siblings = vec![(1_u32, key.clone()), (2, key.clone()), (3, key.clone())];
        let (own, changed) = plan_move(
            &siblings,
            Some((1, key.clone())),
            Some((3, key.clone())),
            |id| !hidden(id),
        )
        .expect("adjacent in the author's view");
        assert!(changed.iter().all(|(id, _)| !hidden(*id)), "{changed:?}");
        let mut bucket = siblings.clone();
        apply(&mut bucket, 4, own, changed);
        let visible: Vec<u32> = bucket
            .iter()
            .map(|(id, _)| *id)
            .filter(|id| !hidden(*id))
            .collect();
        assert_eq!(visible, vec![1, 4, 3]);
        // A visible channel between the two is a stale pair, as before.
        assert!(
            plan_move(
                &siblings,
                Some((1, key.clone())),
                Some((3, key.clone())),
                |_| true
            )
            .is_none()
        );
    }

    /// Review follow-up: a bucket of nothing but hidden channels, all frozen
    /// on the same largest key, still takes a create: the first one lands
    /// first, on `before` of that key, and later ones keep landing just
    /// before the hidden run, the same way every time.
    #[test]
    fn appending_to_an_all_hidden_bucket_at_the_largest_key_lands_first() {
        let room_id = RoomId::from_bytes([1; 32]);
        let frozen = order_key(&[b'~'; ROOM_SCOPED_ORDER_KEY_BYTES]);
        let movable = |id: u32| id < 90;
        let mut bucket: Vec<(u32, OrderKey)> = (97..100).map(|id| (id, frozen.clone())).collect();
        let plan = append_placements(&bucket, movable, room_id).unwrap();
        assert_eq!(plan, append_placements(&bucket, movable, room_id).unwrap());
        assert_eq!(plan, (frozen.before().unwrap(), Vec::new()));
        let (own, changed) = plan;
        apply(&mut bucket, 0, own, changed);
        assert_eq!(
            bucket.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            vec![0, 97, 98, 99]
        );
        for item in 1..50 {
            let plan = append_placements(&bucket, movable, room_id).unwrap();
            assert_eq!(plan, append_placements(&bucket, movable, room_id).unwrap());
            let (own, changed) = plan;
            assert!(changed.iter().all(|(id, _)| movable(*id)), "{changed:?}");
            apply(&mut bucket, item, own, changed);
            let listed: Vec<u32> = bucket.iter().map(|(id, _)| *id).collect();
            assert_eq!(listed[listed.len() - 4..], [item, 97, 98, 99]);
            assert!(
                bucket[bucket.len() - 3..]
                    .iter()
                    .all(|(_, key)| *key == frozen)
            );
        }
    }
}
