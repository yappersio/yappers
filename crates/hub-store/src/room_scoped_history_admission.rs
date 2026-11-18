//! Local matched-history commit context. No unsigned peer tuple seeds a floor:
//! a seed names a signed operation of the page, and the floor it makes comes
//! from that operation's own body.
use crate::{
    RoomScopedAdmissionBatch, RoomScopedAdmissionError, RoomScopedAdmissionOutcome,
    RoomScopedAuthorChain, RoomScopedBackfillCursor, RoomScopedHistoryWindow, Store,
    room_scoped_admission::{self, author_chain_tip_key},
    room_scoped_index::physical::AUTHOR_TIP_ROWS,
    room_scoped_lane_floor::{self, RoomScopedLaneFloor},
    schema,
};
use hub_core::{
    ids::{DeviceId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    room_scope::{RoomScopeKind, derive_room_scope_id},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::RoomScopedHistoryFloor,
};
use hub_room::VerifiedRoomScopedOperation;
use redb::ReadableTable;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub struct RoomScopedHistoryAdmissionContext {
    pub room: RoomId,
    pub channel: RoomChannelId,
    pub window: RoomScopedHistoryWindow,
    pub expected_cursor: Option<RoomScopedBackfillCursor>,
    pub next: RoomScopedBackfillCursor,
    pub expected_room_revision: u64,
    /// A chain pull lands beside the channel's window pass and leaves its
    /// cursor exactly as it was.
    pub keep_cursor: bool,
    pub required_operations: Vec<RoomOperationId>,
    pub required_scopes: BTreeMap<RoomOperationId, RoomScopeId>,
    /// The page's seeds: each the lowest required operation of a chain this
    /// device holds nothing of (a cold chain, which it then holds from the
    /// seed) or holds only from a floor above it with nothing below (where
    /// the seed starts a lower segment).
    pub seeds: Vec<RoomScopedHistoryFloor>,
}

/// One chain as the floor table keys it: lane scope, device, generation.
type ChainKey = (RoomScopeId, DeviceId, u32);

impl Store {
    /// Ordinary signature/authority/anchor admission must already have succeeded.
    /// Signed new boundaries, Originals, objects, index and cursor share one writer.
    ///
    /// Every chain the page reaches either continues what this device holds
    /// -- above its tip, or from its lower segment's top by its link -- or is
    /// seeded: a cold chain's floor is set at its seed before the batch
    /// lands, and a seed below a floor starts the chain's lower segment,
    /// which the batch, committed lowest position first, raises one linked
    /// position at a time and merges with the floor once it reaches it
    /// (`crate::room_scoped_lane_floor`). A cold chain or a run below a
    /// floor that neither seeds nor goes on from the segment's top, a seed
    /// that is not its chain's lowest required operation, or a seeded chain
    /// not ending held from its seed refuses the whole commit.
    pub fn commit_room_scoped_history_admission(
        &self,
        batch: &RoomScopedAdmissionBatch,
        context: &RoomScopedHistoryAdmissionContext,
        seed_tokens: &[VerifiedRoomScopedOperation],
        work_limit: u64,
    ) -> Result<RoomScopedAdmissionOutcome, RoomScopedAdmissionError> {
        if context.room != batch.room_id
            || context.required_operations.len() > 64
            || context.seeds.len() > hub_core::limits::ROOM_SCOPED_SESSION_HISTORY_PAGE_FLOORS
            || seed_tokens.len() > hub_core::limits::ROOM_SCOPED_SESSION_HISTORY_PAGE_FLOORS
        {
            return Err(RoomScopedAdmissionError::InvalidHistoryContext);
        }
        let required: BTreeSet<_> = context.required_operations.iter().copied().collect();
        if required.len() != context.required_operations.len()
            || context.required_scopes.len() != required.len()
            || !context
                .required_scopes
                .keys()
                .all(|id| required.contains(id))
        {
            return Err(RoomScopedAdmissionError::InvalidHistoryContext);
        }
        if (batch.operations.len() + batch.objects.len()) as u64 > work_limit {
            return Err(RoomScopedAdmissionError::WorkLimit {
                items: (batch.operations.len() + batch.objects.len()) as u64,
                work_limit,
            });
        }
        let prepared = room_scoped_admission::prepare_admission_batch(batch)?;
        let write = self.begin_durable_write()?;
        let revision = room_scoped_admission::room_revision(
            &write.open_table(schema::ROOM_SCOPED_CHAIN_ROWS)?,
            context.room,
        )?;
        if revision != context.expected_room_revision {
            return Err(RoomScopedAdmissionError::StaleHistoryContext);
        }
        if !context.keep_cursor
            && !crate::room_scoped_history_window::compare_cursor_in_write(
                &write,
                context.room,
                context.channel,
                context.window,
                context.expected_cursor,
                context.next,
            )?
        {
            return Err(RoomScopedAdmissionError::StaleHistoryContext);
        }
        let mut minimum: BTreeMap<ChainKey, &VerifiedRoomScopedOperation> = BTreeMap::new();
        for token in batch.operations.as_slice() {
            let operation = token.operation();
            let body = &operation.unsigned.id_body;
            if !required.contains(&operation.unsigned.operation_id) {
                continue;
            }
            if body.scope.room_id != context.room
                || body.scope.kind != RoomScopeKind::WRITER_LANE
                || body.scope.channel_id != Some(context.channel)
                || body.scope.subject_account_id != Some(body.author_account_id)
            {
                return Err(RoomScopedAdmissionError::InvalidHistoryContext);
            }
            let scope = derive_room_scope_id(&body.scope)?;
            let chain = (scope, body.author_device_id, body.author_device_generation);
            let entry = minimum.entry(chain).or_insert(token);
            if (body.author_seq, operation.unsigned.operation_id)
                < (
                    entry.operation().unsigned.id_body.author_seq,
                    entry.operation().unsigned.operation_id,
                )
            {
                *entry = token;
            }
        }
        // A page continues at most one chain and seeds at most
        // `ROOM_SCOPED_SESSION_HISTORY_PAGE_FLOORS` more (W5).
        if minimum.len() > hub_core::limits::ROOM_SCOPED_SESSION_HISTORY_PAGE_FLOORS + 1 {
            return Err(RoomScopedAdmissionError::InvalidHistoryContext);
        }
        // Each seed's signed operation, matched to its claim.
        let mut seeded: BTreeMap<ChainKey, &SignedRoomScopedOperation> = BTreeMap::new();
        for advertised in &context.seeds {
            let Some(token) = seed_tokens
                .iter()
                .find(|token| token.operation().unsigned.operation_id == advertised.operation_id)
            else {
                return Err(RoomScopedAdmissionError::InvalidHistoryContext);
            };
            let operation = token.operation();
            let body = &operation.unsigned.id_body;
            let scope = derive_room_scope_id(&body.scope)?;
            let actual = hub_core::room_scoped_governance::derive_room_scoped_chain_ref(
                &hub_core::room_scoped_governance::RoomScopedChainRefIdBody {
                    version: hub_core::wire::WireVersion::new(),
                    scope: body.scope,
                    account_id: body.author_account_id,
                    device_id: body.author_device_id,
                    device_generation: body.author_device_generation,
                },
            )?;
            let chain = (scope, body.author_device_id, body.author_device_generation);
            let lowest = minimum
                .get(&chain)
                .map(|lowest| lowest.operation().unsigned.operation_id);
            if actual != advertised.chain
                || body.author_seq != advertised.seq
                || body.scope.room_id != context.room
                || body.scope.channel_id != Some(context.channel)
                || body.scope.kind != RoomScopeKind::WRITER_LANE
                || lowest != Some(advertised.operation_id)
                || seeded.insert(chain, operation).is_some()
            {
                return Err(RoomScopedAdmissionError::InvalidHistoryContext);
            }
        }
        // The seeded chains below a floor, and every chain the page reaches
        // below its floor, by the floor they held it from.
        let mut lowered: BTreeMap<ChainKey, RoomScopedLaneFloor> = BTreeMap::new();
        let mut filled: BTreeMap<ChainKey, RoomScopedLaneFloor> = BTreeMap::new();
        for (chain, lowest) in &minimum {
            let (scope, device, generation) = *chain;
            let body = &lowest.operation().unsigned.id_body;
            let has_tip = AUTHOR_TIP_ROWS
                .get(
                    &write.open_table(schema::ROOM_SCOPED_CHAIN_ROWS)?,
                    &author_chain_tip_key(&RoomScopedAuthorChain {
                        room_id: context.room,
                        scope_id: scope,
                        author_account_id: body.author_account_id,
                        author_device_id: device,
                        author_device_generation: generation,
                    }),
                )?
                .is_some();
            let held = room_scoped_lane_floor::chain_in_write(&write, scope, device, generation)?;
            let floor = held.map(|(floor, _)| floor);
            let lower = held.and_then(|(_, lower)| lower);
            let cold = !has_tip && floor.is_none();
            let below = floor.filter(|floor| body.author_seq < floor.seq);
            // A run going on within the lower segment, from a held position
            // at most its top: by the top's link, or along another branch.
            let continues = match (lower, body.previous_operation_id) {
                (Some(lower), Some(previous)) => {
                    body.author_seq > lower.start()
                        && body.author_seq <= lower.top_seq.saturating_add(1)
                        && room_scoped_lane_floor::held_in_write(&write, scope, previous)?
                }
                _ => false,
            };
            if let Some(floor) = below {
                filled.insert(*chain, floor);
            }
            match (seeded.get(chain), below) {
                (None, None) if !cold => {}
                (None, Some(_)) if continues => {}
                (Some(seed), _) if cold => {
                    if let Some(floor) = RoomScopedLaneFloor::at(seed) {
                        // Exact sequence/id/previous come from the verified
                        // signed Original, never from the advertised claim.
                        room_scoped_lane_floor::set_lane_floor_in_write(
                            &write,
                            scope,
                            device,
                            generation,
                            Some(floor),
                        )?;
                    }
                }
                (Some(seed), Some(floor)) if lower.is_none() => {
                    if !room_scoped_lane_floor::begin_lower_segment_in_write(&write, scope, seed)? {
                        return Err(RoomScopedAdmissionError::InvalidHistoryContext);
                    }
                    lowered.insert(*chain, floor);
                }
                _ => return Err(RoomScopedAdmissionError::InvalidHistoryContext),
            }
        }
        let outcome = room_scoped_admission::commit_room_scoped_admission_batch_in_transaction(
            &write, &prepared,
        )?;
        for id in &required {
            let scope = context.required_scopes[id];
            let mut key = [0; 64];
            key[..32].copy_from_slice(scope.as_bytes());
            key[32..].copy_from_slice(id.as_bytes());
            let encoded = write
                .open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)?
                .get(key.as_slice())?
                .map(|value| value.value().to_vec())
                .ok_or(RoomScopedAdmissionError::InvalidHistoryContext)?;
            let operation = crate::room_scoped_durable::decode_operation_row(&encoded, scope, *id)?;
            let body = &operation.unsigned.id_body;
            if body.scope.room_id != context.room
                || body.scope.channel_id != Some(context.channel)
                || body.scope.kind != RoomScopeKind::WRITER_LANE
            {
                return Err(RoomScopedAdmissionError::InvalidHistoryContext);
            }
        }
        for token in seed_tokens {
            let operation = token.operation();
            let scope = derive_room_scope_id(&operation.unsigned.id_body.scope)?;
            let mut key = [0; 64];
            key[..32].copy_from_slice(scope.as_bytes());
            key[32..].copy_from_slice(operation.unsigned.operation_id.as_bytes());
            let actual_bytes = write
                .open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)?
                .get(key.as_slice())?
                .map(|value| value.value().to_vec());
            let expected = hub_core::codec::encode_canonical_body(operation)?;
            if actual_bytes.as_deref() != Some(expected.as_slice()) {
                return Err(RoomScopedAdmissionError::InvalidHistoryContext);
            }
        }
        // A cold chain is held from its seed. A seeded chain below a floor
        // holds a lower segment from its seed, or one that reached the floor
        // and merged: it is held from the seed.
        for (chain, seed) in &seeded {
            let (scope, device, generation) = *chain;
            let held = room_scoped_lane_floor::chain_in_write(&write, scope, device, generation)?;
            let from = RoomScopedLaneFloor::at(seed);
            let merged = held == from.map(|floor| (floor, None));
            let open = lowered.get(chain).is_some_and(|floor| {
                held.is_some_and(|(now, lower)| {
                    now == *floor
                        && lower.is_some_and(|lower| {
                            lower.from == from && lower.top_seq >= seed.unsigned.id_body.author_seq
                        })
                })
            });
            if !merged && !open {
                return Err(RoomScopedAdmissionError::InvalidHistoryContext);
            }
        }
        // Every chain the page reaches below its floor merged with it, or
        // holds its lower segment up to the highest operation the page
        // landed there: nothing else moved the segment in this commit.
        for (chain, floor) in &filled {
            let (scope, device, generation) = *chain;
            let mut highest = None;
            for token in batch.operations.as_slice() {
                let operation = token.operation();
                let body = &operation.unsigned.id_body;
                if !required.contains(&operation.unsigned.operation_id)
                    || (body.author_device_id, body.author_device_generation)
                        != (device, generation)
                    || body.author_seq >= floor.seq
                    || derive_room_scope_id(&body.scope)? != scope
                {
                    continue;
                }
                highest = highest.max(Some((body.author_seq, operation.unsigned.operation_id)));
            }
            let held = room_scoped_lane_floor::chain_in_write(&write, scope, device, generation)?;
            let merged = held.is_none_or(|(now, _)| now != *floor);
            let raised = held.is_some_and(|(_, lower)| {
                lower.is_some_and(|lower| Some((lower.top_seq, lower.top)) == highest)
            });
            if !merged && !raised {
                return Err(RoomScopedAdmissionError::InvalidHistoryContext);
            }
        }
        room_scoped_admission::commit_durable_write(self, write)?;
        if !batch.index.is_empty()
            || outcome
                .operations
                .iter()
                .chain(&outcome.objects)
                .any(|item| *item == crate::RoomScopedAdmissionItem::Inserted)
        {
            self.note_mirror_source_change(Some(context.room));
        }
        Ok(outcome)
    }
}
