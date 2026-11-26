//! A reader's indexed pin count and order. Ordinary channel refreshes inspect neither targets
//! nor pin operations. Membership/visibility changes reconcile in chunks of 64, and cursors
//! select targets before any message body is materialized. This derived view rebuilds cold.
use super::*;
use hub_core::{
    channel_publication::decode_scoped_channel_publication, room_scope::derive_room_scope_id,
};
use std::{collections::BTreeSet, ops::Bound, sync::Arc};

const RECONCILE_BATCH: usize = 64;
const MAX_CACHED_CHANNELS: usize = 4_096;
type Position = index::TimelinePosition;
type Chain = [u8; hub_store::LANE_CHAIN_KEY_BYTES];
type Window = (usize, Vec<(Position, RoomOperationId)>);
type ChainTargets = BTreeMap<(RoomId, Chain), BTreeSet<(RoomChannelId, RoomOperationId)>>;

#[derive(Default)]
pub(in crate::scoped_room) struct PinBook {
    channels: BTreeMap<(RoomId, RoomChannelId), Projection>,
    targets: BTreeMap<(RoomId, RoomOperationId), RoomChannelId>,
    chains: ChainTargets,
    working: BTreeSet<(RoomId, RoomChannelId)>,
    clock: u64,
    #[cfg(test)]
    pub(in crate::scoped_room) resolutions: usize,
    #[cfg(test)]
    pub(in crate::scoped_room) pin_reads: usize,
}

#[derive(Default)]
struct Projection {
    state: Option<Arc<GovernanceState>>,
    pins: BTreeMap<RoomOperationId, (RoomOperationId, Position)>,
    pending_pins: BTreeSet<RoomOperationId>,
    positions_need_refresh: bool,
    positions: BTreeMap<RoomOperationId, Position>,
    order: BTreeMap<Position, RoomOperationId>,
    shown: BTreeMap<RoomOperationId, Position>,
    target_chains: BTreeMap<RoomOperationId, BTreeSet<Chain>>,
    dirty: BTreeSet<RoomOperationId>,
    expires_at: Option<u64>,
    used_at: u64,
}

impl PinBook {
    fn remaining_work(&self, room: RoomId, channel: RoomChannelId) -> Option<(usize, usize)> {
        self.channels
            .get(&(room, channel))
            .map(|projection| (projection.pending_pins.len(), projection.dirty.len()))
    }
    fn forget_channel(&mut self, room: RoomId, channel: RoomChannelId) {
        if let Some(projection) = self.channels.remove(&(room, channel)) {
            for target in projection.positions.keys() {
                self.targets.remove(&(room, *target));
            }
            for (target, chains) in projection.target_chains {
                for chain in chains {
                    if let Some(targets) = self.chains.get_mut(&(room, chain)) {
                        targets.remove(&(channel, target));
                        if targets.is_empty() {
                            self.chains.remove(&(room, chain));
                        }
                    }
                }
            }
        }
    }
    pub(in crate::scoped_room) fn target_changed(&mut self, room: RoomId, target: RoomOperationId) {
        if let Some(channel) = self.targets.get(&(room, target))
            && let Some(projection) = self.channels.get_mut(&(room, *channel))
        {
            projection.dirty.insert(target);
        }
    }

    pub(in crate::scoped_room) fn chain_changed(&mut self, room: RoomId, chain: Chain) {
        if let Some(targets) = self.chains.get(&(room, chain)) {
            for (channel, target) in targets {
                if let Some(projection) = self.channels.get_mut(&(room, *channel)) {
                    projection.dirty.insert(*target);
                }
            }
        }
    }
}

impl ScopedRoomUseCases {
    pub(in crate::scoped_room) fn pin_window(
        &self,
        room: RoomId,
        channel: RoomChannelId,
        before: Option<ScopedMessageCursor>,
        limit: usize,
    ) -> Result<Window, ScopedRoomError> {
        let owner = self.room_owner(room)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        index::ensure_index_ready_held(&self.app, room)?;
        let state = governance::state(&self.app, room)?;
        let local = self.local_account_id()?;
        let Some(history) = state.channel_history(local, channel) else {
            return Ok((0, Vec::new()));
        };
        let now = self.app.scoped_room_runtime.word_filters().now_ms()?;
        let mut book = self
            .app
            .scoped_room_runtime
            .pin_projection
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !book.channels.contains_key(&(room, channel))
            && book.channels.len() >= MAX_CACHED_CHANNELS
            && let Some((&(old_room, old_channel), _)) = book
                .channels
                .iter()
                .min_by_key(|(_, projection)| projection.used_at)
        {
            book.forget_channel(old_room, old_channel);
        }
        let mut projection = book.channels.remove(&(room, channel)).unwrap_or_default();
        book.clock = book.clock.wrapping_add(1);
        projection.used_at = book.clock;
        // The owner lock excludes index writers while this entry is temporarily removed.
        let result = (|| {
            if projection
                .state
                .as_ref()
                .is_none_or(|old| !Arc::ptr_eq(old, &state))
            {
                let mut pins = BTreeMap::new();
                let mut pending = BTreeSet::new();
                for (pin, target) in state.live_pins(channel) {
                    let position = projection
                        .pins
                        .get(&pin)
                        .map_or((0, pin), |(_, position)| *position);
                    if !projection.pins.contains_key(&pin) || projection.pending_pins.contains(&pin)
                    {
                        pending.insert(pin);
                    }
                    pins.insert(pin, (target, position));
                }
                projection.pins = pins;
                projection.pending_pins = pending;
                projection.positions_need_refresh = true;
                projection.state = Some(Arc::clone(&state));
            }
            // Cold pin timestamps are work too: never read the entire pin set in one call.
            let pending: Vec<_> = projection
                .pending_pins
                .iter()
                .take(RECONCILE_BATCH)
                .copied()
                .collect();
            for pin in pending {
                #[cfg(test)]
                {
                    book.pin_reads += 1;
                }
                let operation = authoring::find_scope_operation(
                    self.app.store(),
                    authoring::channel_scope(room, channel),
                    pin,
                )?;
                if let Some((_, position)) = projection.pins.get_mut(&pin) {
                    *position = (
                        operation.map_or(0, |op| op.unsigned.id_body.created_at_ms),
                        pin,
                    );
                }
                projection.pending_pins.remove(&pin);
            }
            if !projection.pending_pins.is_empty() {
                return Err(ScopedRoomError::Pending { missing: 0 });
            }
            if projection.positions_need_refresh {
                let mut positions: BTreeMap<_, Position> = BTreeMap::new();
                for (target, position) in projection.pins.values() {
                    positions
                        .entry(*target)
                        .and_modify(|old| *old = (*old).max(*position))
                        .or_insert(*position);
                }
                // Governance can change history, moderation privileges or approvals as well as pins.
                projection
                    .dirty
                    .extend(projection.positions.keys().chain(positions.keys()).copied());
                for target in projection.positions.keys() {
                    book.targets.remove(&(room, *target));
                }
                for target in positions.keys() {
                    book.targets.insert((room, *target), channel);
                }
                projection.positions = positions;
                projection.positions_need_refresh = false;
            }
            if projection.expires_at.is_some_and(|expiry| now >= expiry) {
                projection
                    .dirty
                    .extend(projection.positions.keys().copied());
                projection.expires_at = None;
            }
            let reader = self.held_reader(&state)?;
            if !projection.dirty.is_empty() {
                let batch: Vec<_> = projection
                    .dirty
                    .iter()
                    .take(RECONCILE_BATCH)
                    .copied()
                    .collect();
                for target in batch {
                    let resolved: Result<(), ScopedRoomError> = (|| {
                        if let Some(old) = projection.shown.remove(&target) {
                            projection.order.remove(&old);
                        }
                        for chain in projection.target_chains.remove(&target).unwrap_or_default() {
                            if let Some(targets) = book.chains.get_mut(&(room, chain)) {
                                targets.remove(&(channel, target));
                                if targets.is_empty() {
                                    book.chains.remove(&(room, chain));
                                }
                            }
                        }
                        let Some(position) = projection.positions.get(&target).copied() else {
                            return Ok(());
                        };
                        #[cfg(test)]
                        {
                            book.resolutions += 1;
                        }
                        let Some(message) = self.resolve_message(room, channel, target)? else {
                            return Ok(());
                        };
                        for operation in
                            std::iter::once(&message.create).chain(message.current.as_ref())
                        {
                            let body = &operation.unsigned.id_body;
                            let chain = hub_store::lane_chain_key(
                                derive_room_scope_id(&body.scope)?,
                                body.author_device_id,
                                body.author_device_generation,
                            );
                            book.chains
                                .entry((room, chain))
                                .or_default()
                                .insert((channel, target));
                            projection
                                .target_chains
                                .entry(target)
                                .or_default()
                                .insert(chain);
                        }
                        // ADR 0066 section 7: a pin dated before the message
                        // it pins, beyond the clock skew, shows nothing.
                        if message.deleted
                            || !history.shows(message.create.unsigned.id_body.created_at_ms)
                            || hub_core::channel_publication::dated_before_target(
                                position.0,
                                &message.create,
                            )
                        {
                            return Ok(());
                        }
                        let Some(current) = message.current.as_ref() else {
                            return Ok(());
                        };
                        // Resolve the same held-review visibility as the Pins page, without materializing a view.
                        let publication = decode_scoped_channel_publication(current)?;
                        if let Some(key) = super::super::cached_channel_epoch_key(
                            &self.app,
                            &state,
                            channel,
                            publication.epoch_id,
                        )? && let Some(plaintext) =
                            super::super::derived::open_publication(current, &key, |digest| {
                                Ok(self
                                    .app
                                    .store()
                                    .room_scoped_object(digest)?
                                    .map(|object| std::borrow::Cow::Owned(object.ciphertext)))
                            })?
                            && let Ok(body) =
                                hub_core::channel_message_payload::ChannelMessageBody::decode(
                                    &plaintext,
                                )
                        {
                            let filtered = self.filter_revision(
                                &state,
                                channel,
                                current,
                                body.payload.text.map(|text| text.into_inner()),
                                &[],
                            )?;
                            if let Some(review) = &filtered.review
                                && review.expires_at_ms > now
                            {
                                projection.expires_at = Some(
                                    projection.expires_at.map_or(review.expires_at_ms, |old| {
                                        old.min(review.expires_at_ms)
                                    }),
                                );
                            }
                            if !reader.shows_review(
                                current.unsigned.id_body.author_account_id,
                                filtered.review.as_ref(),
                            ) {
                                return Ok(());
                            }
                        }
                        projection.order.insert(position, target);
                        projection.shown.insert(target, position);
                        Ok(())
                    })();
                    if resolved.is_ok() {
                        projection.dirty.remove(&target);
                    }
                    resolved?;
                }
            }
            if !projection.dirty.is_empty() {
                return Err(ScopedRoomError::Pending { missing: 0 });
            }
            let upper = before.map_or(Bound::Unbounded, |cursor| {
                Bound::Excluded((cursor.created_at_ms(), cursor.operation_id()))
            });
            let page = projection
                .order
                .range((Bound::Unbounded, upper))
                .rev()
                .take(limit)
                .map(|(p, target)| (*p, *target))
                .collect();
            Ok((projection.order.len(), page))
        })();
        book.channels.insert((room, channel), projection);
        if matches!(result, Err(ScopedRoomError::Pending { missing: 0 }))
            && !book.working.contains(&(room, channel))
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            book.working.insert((room, channel));
            let app = Arc::clone(&self.app);
            handle.spawn_blocking(move || {
                let mut remaining = app
                    .scoped_room_runtime
                    .pin_projection
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remaining_work(room, channel);
                while let Err(ScopedRoomError::Pending { missing: 0 }) =
                    app.scoped_rooms().pin_window(room, channel, None, 0)
                {
                    let next = app
                        .scoped_room_runtime
                        .pin_projection
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remaining_work(room, channel);
                    // Permission/index maintenance owns waits that made no pin progress.
                    // Its next invalidation resumes us; this worker must not spin on them.
                    if next == remaining {
                        break;
                    }
                    remaining = next;
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                app.scoped_room_runtime
                    .pin_projection
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .working
                    .remove(&(room, channel));
                if let Ok(local) = app.scoped_rooms().local_account_id() {
                    let _ = app.publish_state_invalidation(
                        local,
                        [
                            StateInvalidationScope::Space { room_id: room },
                            StateInvalidationScope::SpaceChannel {
                                room_id: room,
                                channel_id: channel,
                            },
                        ],
                    );
                }
            });
        }
        result
    }
}
