//! Local matched-history commit context. No unsigned peer tuple seeds a floor.
use crate::{
    RoomScopedAdmissionBatch, RoomScopedAdmissionError, RoomScopedAdmissionOutcome,
    RoomScopedAuthorChain, RoomScopedBackfillCursor, RoomScopedHistoryWindow, Store, StoreError,
    room_scoped_admission::{self, author_chain_tip_key},
    room_scoped_lane_floor::{self, RoomScopedLaneFloor},
    schema,
};
use hub_core::{
    ids::{RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    room_scope::{RoomScopeKind, derive_room_scope_id},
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
    pub requested_since: u64,
    pub required_operations: Vec<RoomOperationId>,
    pub required_scopes: BTreeMap<RoomOperationId, RoomScopeId>,
    pub final_floors: Vec<RoomScopedHistoryFloor>,
}

impl Store {
    /// Ordinary signature/authority/anchor admission must already have succeeded.
    /// Signed new boundaries, Originals, objects, index and cursor share one writer.
    pub fn commit_room_scoped_history_admission(
        &self,
        batch: &RoomScopedAdmissionBatch,
        context: &RoomScopedHistoryAdmissionContext,
        floor_tokens: &[VerifiedRoomScopedOperation],
        work_limit: u64,
    ) -> Result<RoomScopedAdmissionOutcome, RoomScopedAdmissionError> {
        if context.room != batch.room_id
            || context.required_operations.len() > 64
            || context.final_floors.len() > 8
            || floor_tokens.len() > 8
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
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        let revision = write
            .open_table(schema::ROOM_SCOPED_ADMISSION_REVISION)
            .map_err(StoreError::from)?
            .get(context.room.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map_or(0, |value| value.value());
        if revision != context.expected_room_revision {
            return Err(RoomScopedAdmissionError::StaleHistoryContext);
        }
        if !crate::room_scoped_history_window::compare_cursor_in_write(
            &write,
            context.room,
            context.channel,
            context.window,
            context.expected_cursor,
            context.next,
        )? {
            return Err(RoomScopedAdmissionError::StaleHistoryContext);
        }
        let mut minimum = BTreeMap::new();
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
        if minimum.len() > 8 {
            return Err(RoomScopedAdmissionError::InvalidHistoryContext);
        }
        for token in minimum.values() {
            let operation = token.operation();
            let body = &operation.unsigned.id_body;
            let Some(floor) = RoomScopedLaneFloor::at(operation) else {
                continue;
            };
            let scope = derive_room_scope_id(&body.scope)?;
            let chain = RoomScopedAuthorChain {
                room_id: context.room,
                scope_id: scope,
                author_account_id: body.author_account_id,
                author_device_id: body.author_device_id,
                author_device_generation: body.author_device_generation,
            };
            let has_tip = write
                .open_table(schema::ROOM_SCOPED_AUTHOR_CHAIN_TIPS)
                .map_err(StoreError::from)?
                .get(author_chain_tip_key(&chain).as_slice())
                .map_err(StoreError::from)?
                .is_some();
            let has_floor = write
                .open_table(schema::ROOM_SCOPED_LANE_FLOORS)
                .map_err(StoreError::from)?
                .get(
                    crate::lane_chain_key(
                        scope,
                        body.author_device_id,
                        body.author_device_generation,
                    )
                    .as_slice(),
                )
                .map_err(StoreError::from)?
                .is_some();
            if !has_tip && !has_floor {
                // Exact sequence/id/previous come from the verified signed
                // Original, never from context.final_floors.
                room_scoped_lane_floor::set_lane_floor_in_write(
                    &write,
                    scope,
                    body.author_device_id,
                    body.author_device_generation,
                    Some(floor),
                )?;
            }
        }
        let outcome = room_scoped_admission::commit_room_scoped_admission_batch_in_transaction(
            &write, batch,
        )?;
        for id in &required {
            let scope = context.required_scopes[id];
            let mut key = [0; 64];
            key[..32].copy_from_slice(scope.as_bytes());
            key[32..].copy_from_slice(id.as_bytes());
            let encoded = write
                .open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)
                .map_err(StoreError::from)?
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec())
                .ok_or(RoomScopedAdmissionError::InvalidHistoryContext)?;
            let operation = crate::room_scoped_durable::decode_operation_row(&encoded, scope, *id)?;
            let body = &operation.unsigned.id_body;
            if body.scope.room_id != context.room
                || body.scope.channel_id != Some(context.channel)
                || body.scope.kind != RoomScopeKind::WRITER_LANE
                || body.created_at_ms < context.requested_since
            {
                return Err(RoomScopedAdmissionError::InvalidHistoryContext);
            }
        }
        let mut seen = BTreeSet::new();
        for advertised in &context.final_floors {
            if !seen.insert(advertised.chain) {
                return Err(RoomScopedAdmissionError::InvalidHistoryContext);
            }
            let Some(token) = floor_tokens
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
            if actual != advertised.chain
                || body.author_seq != advertised.seq
                || body.scope.room_id != context.room
                || body.scope.channel_id != Some(context.channel)
                || body.scope.kind != RoomScopeKind::WRITER_LANE
            {
                return Err(RoomScopedAdmissionError::InvalidHistoryContext);
            }
            let mut key = [0; 64];
            key[..32].copy_from_slice(scope.as_bytes());
            key[32..].copy_from_slice(operation.unsigned.operation_id.as_bytes());
            let actual_bytes = write
                .open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)
                .map_err(StoreError::from)?
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec());
            let expected = hub_core::codec::encode_canonical_body(operation)?;
            if actual_bytes.as_deref() != Some(expected.as_slice()) {
                return Err(RoomScopedAdmissionError::InvalidHistoryContext);
            }
            let key =
                crate::lane_chain_key(scope, body.author_device_id, body.author_device_generation);
            let floor = write
                .open_table(schema::ROOM_SCOPED_LANE_FLOORS)
                .map_err(StoreError::from)?
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .and_then(|value| RoomScopedLaneFloor::decode(value.value()));
            if floor.is_some_and(|floor| floor.seq > advertised.seq) {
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
