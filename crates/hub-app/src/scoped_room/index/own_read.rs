//! Existing local marker reconciliation after durable index commit, never staged authority.
use super::*;

impl IndexBatch<'_> {
    pub(super) fn track_own_read(&mut self, operation_id: RoomOperationId, row: &ContentRow) {
        if matches!(row.kind, ContentKind::Create | ContentKind::Reaction)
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
            let _ =
                app.publish_state_invalidation(account, [crate::StateInvalidationScope::SpaceList]);
        }
    })
}

pub(in crate::scoped_room) fn reconcile_own_read_for_commit(
    app: &HubApp,
    room_id: RoomId,
    candidates: &[RoomOperationId],
    fresh_sources: &BTreeSet<RoomOperationId>,
) -> Result<bool, ScopedRoomError> {
    let result = reconcile_own_read_through_inner(app, room_id, candidates, fresh_sources);
    if result.is_err()
        && let Ok(account) = app.scoped_room_runtime.local_account_id(app.store())
    {
        // The index commit may already be durable. A previously warm room must
        // retry its inferred marker on the next Ready read, without a restart.
        app.scoped_room_runtime
            .invalidate_own_read_ready(account, room_id);
    }
    result
}

fn reconcile_own_read_through_inner(
    app: &HubApp,
    room_id: RoomId,
    candidates: &[RoomOperationId],
    fresh_sources: &BTreeSet<RoomOperationId>,
) -> Result<bool, ScopedRoomError> {
    if candidates.is_empty() {
        return Ok(false);
    }
    let Ok(account) = app.scoped_room_runtime.local_account_id(app.store()) else {
        return Ok(false);
    };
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
            ContentKind::Reaction => {
                let chain = batch.chain_state(row.chain, &state)?;
                if chain.profile.at(row.seq).held[ContentKind::Reaction.need().index()].is_some() {
                    continue;
                }
                let Some(target) = row.target else {
                    continue;
                };
                target
            }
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
        if row.kind == ContentKind::Reaction
            && batch.join(source, &row, target, &create)? != Join::Valid
        {
            continue;
        }
        let listed = batch.listing(target, &create)?;
        if !listed.shown || listed.deleted {
            continue;
        }
        // G9 order belongs to the create, never a reaction timestamp or arbitrary account claim.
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
    let mut late_delta = RoomScopedIndexDelta::default();
    for (channel, (at, operation)) in positions {
        let previous = app
            .store()
            .room_scoped_read_marker(account, room_id, channel)?;
        if previous.is_none_or(|position| {
            (position.created_at_ms, position.operation_id) < (at, operation)
        }) {
            app.store().advance_room_scoped_read_marker(
                account,
                room_id,
                channel,
                RoomScopedReadMarkerPosition::new(at, operation),
            )?;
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
        app.store().commit_room_scoped_index(&late_delta)?;
        changed = true;
    }
    Ok(changed)
}

/// Cold upgrade/recovery reads never consume late rows: their observation order is unknown.
/// Called only with the room lock held and its index Ready; no recursive ready read.
pub(in crate::scoped_room) fn bootstrap_own_read(
    app: &HubApp,
    room_id: RoomId,
) -> Result<(), ScopedRoomError> {
    let Ok(account) = app.scoped_room_runtime.local_account_id(app.store()) else {
        return Ok(());
    };
    if app.scoped_room_runtime.own_read_ready(account, room_id) {
        return Ok(());
    }
    // Own scope closures are authenticated durable admission records; retain the
    // existing 10,000-operation work bound per scope and never truncate a proof.
    // Process one scope at a time rather than collecting the room's entire history.
    let mut after = None;
    loop {
        let scopes = app
            .store()
            .room_scoped_known_scopes_page(room_id, after, 128)?;
        if scopes.is_empty() {
            break;
        }
        for scope in &scopes {
            if scope.kind != RoomScopeKind::WRITER_LANE || scope.subject_account_id != Some(account)
            {
                continue;
            }
            let operations = authoring::fetch_scope_operations(app.store(), *scope)?;
            let candidates = operations
                .iter()
                .filter(|operation| operation.unsigned.id_body.author_account_id == account)
                .map(|operation| operation.unsigned.operation_id)
                .collect::<Vec<_>>();
            reconcile_own_read_through(app, room_id, &candidates, &BTreeSet::new())?;
        }
        after = scopes.last().map(derive_room_scope_id).transpose()?;
    }
    // Mark only after complete successful scan/revalidation. Eviction costs a later
    // safe cold scan; it never grants authority or rewrites stored format.
    app.scoped_room_runtime
        .note_own_read_ready(account, room_id);
    Ok(())
}

pub(in crate::scoped_room) fn own_read_needs_bootstrap(app: &HubApp, room_id: RoomId) -> bool {
    app.scoped_room_runtime
        .local_account_id(app.store())
        .is_ok_and(|account| !app.scoped_room_runtime.own_read_ready(account, room_id))
}
