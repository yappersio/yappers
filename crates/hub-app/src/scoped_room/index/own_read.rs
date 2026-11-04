//! Existing local marker reconciliation after durable index commit, never staged authority.
use super::*;

impl IndexBatch<'_> {
    pub(super) fn track_own_read(&mut self, operation_id: RoomOperationId, row: &ContentRow) {
        if row.kind == ContentKind::Create
            && self
                .app
                .scoped_room_runtime
                .local_account_id(self.app.store())
                .is_ok_and(|account| account == row.chain.lane.account_id)
        {
            self.own_read_candidates.insert(operation_id);
        }
    }
}

/// A new admitted own source may retire only its exact existing-create prefix.
/// Recomputed/rebuilt sources reconcile the marker without consuming late arrivals.
pub(in crate::scoped_room) fn reconcile_own_read_through(
    app: &HubApp,
    room_id: RoomId,
    candidates: &[RoomOperationId],
    fresh_sources: &BTreeSet<RoomOperationId>,
) -> Result<(), ScopedRoomError> {
    reconcile_own_read_for_commit(app, room_id, candidates, fresh_sources).map(|changed| {
        if changed && let Ok(account) = app.scoped_room_runtime.local_account_id(app.store()) {
            app.scoped_room_runtime
                .invalidate_dashboard(&[crate::StateInvalidationScope::Space { room_id }]);
            let _ = app.publish_state_invalidation(
                account,
                [
                    crate::StateInvalidationScope::SpaceList,
                    crate::StateInvalidationScope::SpaceDashboard { room_id },
                ],
            );
        }
    })
}

pub(in crate::scoped_room) fn reconcile_own_read_for_commit(
    app: &HubApp,
    room_id: RoomId,
    candidates: &[RoomOperationId],
    fresh_sources: &BTreeSet<RoomOperationId>,
) -> Result<bool, ScopedRoomError> {
    reconcile_own_read_for_commit_with_before_write(app, room_id, candidates, fresh_sources, || {})
}

pub(in crate::scoped_room) fn reconcile_own_read_for_commit_with_before_write(
    app: &HubApp,
    room_id: RoomId,
    candidates: &[RoomOperationId],
    fresh_sources: &BTreeSet<RoomOperationId>,
    before_write: impl FnOnce(),
) -> Result<bool, ScopedRoomError> {
    if candidates.is_empty() {
        return Ok(false);
    }
    let Ok(account) = app.scoped_room_runtime.local_account_id(app.store()) else {
        return Ok(false);
    };
    let crate::scoped_room::space_directory::ReadHintAdmission::Current(evidence_revision) =
        crate::scoped_room::space_directory::read_hint_admission(app, room_id)
    else {
        app.scoped_room_runtime
            .invalidate_own_read_ready(account, room_id);
        return Ok(false);
    };
    let mut before_write = Some(before_write);
    let result = reconcile_own_read_through_inner(
        app,
        room_id,
        candidates,
        fresh_sources,
        account,
        evidence_revision,
        &mut before_write,
    );
    if result.as_ref().map_or(true, |outcome| outcome.deferred) {
        // The index commit may already be durable. A previously warm room must
        // retry its inferred marker on the next Ready read, without a restart.
        app.scoped_room_runtime
            .invalidate_own_read_ready(account, room_id);
    }
    match result {
        Ok(outcome) => {
            if outcome.changed {
                app.sibling_wake.read_changed();
            }
            Ok(outcome.changed && !outcome.deferred)
        }
        Err(error) => {
            // The source/index is already committed. Ancillary own-read
            // reconciliation never makes its author retry that durable source.
            tracing::warn!(
                ?room_id,
                ?error,
                "own-read metadata deferred after durable commit"
            );
            Ok(false)
        }
    }
}

#[derive(Default)]
struct OwnReadReconciliation {
    changed: bool,
    deferred: bool,
}

fn reconcile_own_read_through_inner(
    app: &HubApp,
    room_id: RoomId,
    candidates: &[RoomOperationId],
    fresh_sources: &BTreeSet<RoomOperationId>,
    account: AccountId,
    evidence_revision: hub_store::RoomScopedReadHintEvidence,
    before_write: &mut Option<impl FnOnce()>,
) -> Result<OwnReadReconciliation, ScopedRoomError> {
    if candidates.is_empty() {
        return Ok(OwnReadReconciliation::default());
    }
    let mut batch = IndexBatch::new(app, room_id);
    let state = batch.state()?;
    let mut positions = BTreeMap::<RoomChannelId, TimelinePosition>::new();
    let mut fresh_positions = BTreeMap::<RoomChannelId, TimelinePosition>::new();
    for &source in candidates {
        let Some(row) = batch.content(source)? else {
            continue;
        };
        if row.chain.lane.account_id != account || row.standing != ContentStanding::Effective {
            continue;
        }
        let channel = row.chain.lane.channel_id;
        if state.channel_lane_basis(channel, account).is_none() {
            continue;
        }
        let Some(history) = state.channel_history(account, channel) else {
            continue;
        };
        let target = match row.kind {
            ContentKind::Create => source,
            _ => continue,
        };
        let Some(create) = batch.content(target)? else {
            continue;
        };
        if create.kind != ContentKind::Create
            || create.chain.lane.channel_id != channel
            || !history.shows(create.created_at_ms)
            || crate::scoped_room::blocks::is_blocked(app, create.chain.lane.account_id)
        {
            continue;
        }
        let listed = batch.listing(target, &create)?;
        if !listed.shown || listed.deleted {
            continue;
        }
        // G9 order belongs to the create, never an arbitrary account claim.
        let position = (create.created_at_ms, target);
        positions
            .entry(channel)
            .and_modify(|current| *current = (*current).max(position))
            .or_insert(position);
        if fresh_sources.contains(&source) {
            fresh_positions
                .entry(channel)
                .and_modify(|current| *current = (*current).max(position))
                .or_insert(position);
        }
    }
    let mut changed = false;
    let mut late_delta = RoomScopedIndexDelta::for_room(room_id);
    for (channel, (at, operation)) in positions {
        let previous = match app
            .store()
            .room_scoped_read_marker(account, room_id, channel)
        {
            Ok(previous) => previous,
            Err(error) => {
                tracing::warn!(?room_id, ?error, "own-read marker lookup deferred");
                return Ok(OwnReadReconciliation {
                    changed,
                    deferred: true,
                });
            }
        };
        if previous.is_none_or(|position| {
            (position.created_at_ms, position.operation_id) < (at, operation)
        }) {
            if let Some(before_write) = before_write.take() {
                before_write();
            }
            let advanced = app
                .store()
                .advance_room_scoped_read_marker_if_evidence_current(
                    account,
                    room_id,
                    channel,
                    RoomScopedReadMarkerPosition::new(at, operation),
                    evidence_revision,
                );
            if !matches!(advanced, Ok(Some(_))) {
                if let Err(error) = advanced {
                    tracing::warn!(?room_id, ?error, "own-read marker metadata deferred");
                }
                return Ok(OwnReadReconciliation {
                    changed,
                    deferred: true,
                });
            }
            changed = true;
        }
        let Some(prefix) = fresh_positions.get(&channel) else {
            continue;
        };
        let (start, end) = late_unread_range(account, room_id, channel);
        for (key, value) in app.store().room_scoped_index_range(
            Table::LateUnread,
            &start,
            &end,
            MAX_LATE_UNREAD_PER_CHANNEL,
        )? {
            let id =
                RoomOperationId::from_bytes(value.as_slice().try_into().map_err(|_| corrupt())?);
            let Some(create) = batch.content(id)? else {
                continue;
            };
            if create.kind == ContentKind::Create
                && create.chain.lane.channel_id == channel
                && (create.created_at_ms, id) <= *prefix
            {
                late_delta.delete(Table::LateUnread, &key);
            }
        }
    }
    if !late_delta.is_empty() {
        let cleared = app
            .store()
            .commit_room_scoped_read_hint_delta_if_evidence_current(
                account,
                evidence_revision,
                &late_delta,
            );
        if !matches!(cleared, Ok(true)) {
            if let Err(error) = cleared {
                tracing::warn!(?room_id, ?error, "own-read late metadata deferred");
            }
            return Ok(OwnReadReconciliation {
                changed,
                deferred: true,
            });
        }
        changed = true;
    }
    Ok(OwnReadReconciliation {
        changed,
        deferred: app
            .store()
            .room_scoped_read_hint_evidence(account)
            .map_or(true, |revision| revision != evidence_revision),
    })
}

/// How many of each own lane chain's newest positions a bootstrap offers as
/// candidates (P2.1, A-1): what the content index holds of the chain, never
/// its closure.
const BOOTSTRAP_POSITIONS: usize = 256;

/// Cold upgrade/recovery reads never consume late rows: their observation order is unknown.
/// Called only with the room lock held and its index Ready; no recursive ready read.
///
/// P2.1 (ADR 0057 D10, A-1): the local account's lanes come from each channel's lane rows and
/// their newest positions from the chain positions -- one bounded range read per chain -- never
/// from loading a lane's closure, however long the lane grew.
pub(in crate::scoped_room) fn bootstrap_own_read(
    app: &HubApp,
    room_id: RoomId,
) -> Result<(), ScopedRoomError> {
    bootstrap_own_read_with_interleaving(app, room_id, || {}, || {})
}

pub(in crate::scoped_room) fn bootstrap_own_read_with_interleaving(
    app: &HubApp,
    room_id: RoomId,
    before_write: impl FnOnce(),
    before_ready: impl FnOnce(),
) -> Result<(), ScopedRoomError> {
    let Ok(account) = app.scoped_room_runtime.local_account_id(app.store()) else {
        return Ok(());
    };
    let crate::scoped_room::space_directory::ReadHintAdmission::Current(evidence_revision) =
        crate::scoped_room::space_directory::read_hint_admission(app, room_id)
    else {
        app.scoped_room_runtime
            .invalidate_own_read_ready(account, room_id);
        return Ok(());
    };
    if app
        .scoped_room_runtime
        .own_read_ready_at_revision(account, room_id, evidence_revision)
    {
        return Ok(());
    }
    let state = governance::state(app, room_id)?;
    let mut changed = false;
    let mut before_write = Some(before_write);
    for (channel_id, _) in state.channels() {
        for (lane_account, membership) in channel_lanes(app.store(), room_id, channel_id)? {
            if lane_account != account {
                continue;
            }
            let lane = authoring::writer_scope(room_id, channel_id, account, membership);
            let candidates = newest_positions(app.store(), derive_room_scope_id(&lane)?)?;
            // The room-level departure proof was checked once above, not once per lane.
            let outcome = reconcile_own_read_through_inner(
                app,
                room_id,
                &candidates,
                &BTreeSet::new(),
                account,
                evidence_revision,
                &mut before_write,
            )?;
            if outcome.deferred {
                app.scoped_room_runtime
                    .invalidate_own_read_ready(account, room_id);
                return Ok(());
            }
            changed |= outcome.changed;
        }
    }
    before_ready();
    if app
        .store()
        .room_scoped_read_hint_evidence(account)
        .map_or(true, |revision| revision != evidence_revision)
    {
        app.scoped_room_runtime
            .invalidate_own_read_ready(account, room_id);
        return Ok(());
    }
    if changed {
        app.scoped_room_runtime
            .invalidate_dashboard(&[crate::StateInvalidationScope::Space { room_id }]);
        let _ = app.publish_state_invalidation(
            account,
            [
                crate::StateInvalidationScope::SpaceList,
                crate::StateInvalidationScope::SpaceDashboard { room_id },
            ],
        );
    }
    // Mark only after complete successful scan/revalidation. Eviction costs a later
    // safe cold scan; it never grants authority or rewrites stored format.
    app.scoped_room_runtime
        .note_own_read_ready_at_revision(account, room_id, evidence_revision);
    Ok(())
}

/// The operations at the newest [`BOOTSTRAP_POSITIONS`] positions of each chain of the lane
/// `lane_scope`, as the content index holds them.
fn newest_positions(
    store: &Store,
    lane_scope: RoomScopeId,
) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
    let (first, last) = (
        lane_chain_key(lane_scope, DeviceId::from_bytes(ZERO_ID), 0),
        lane_chain_key(lane_scope, DeviceId::from_bytes(MAX_ID), u32::MAX),
    );
    let mut candidates = Vec::new();
    for (chain, _) in store.room_scoped_index_range(Table::Chains, &first, &last, usize::MAX)? {
        let mut start = chain.clone();
        start.extend_from_slice(&0_u64.to_be_bytes());
        start.extend_from_slice(&ZERO_ID);
        let mut end = chain;
        end.extend_from_slice(&u64::MAX.to_be_bytes());
        end.extend_from_slice(&MAX_ID);
        for (key, _) in store.room_scoped_index_range_reverse(
            Table::ChainPositions,
            &start,
            &end,
            BOOTSTRAP_POSITIONS,
        )? {
            let (_, operation_id) = position_of(&key)?;
            candidates.push(operation_id);
        }
    }
    Ok(candidates)
}

pub(in crate::scoped_room) fn own_read_needs_bootstrap(app: &HubApp, room_id: RoomId) -> bool {
    app.scoped_room_runtime
        .local_account_id(app.store())
        .is_ok_and(|account| {
            app.store()
                .room_scoped_read_hint_evidence(account)
                .map_or(true, |revision| {
                    !app.scoped_room_runtime
                        .own_read_ready_at_revision(account, room_id, revision)
                })
        })
}
