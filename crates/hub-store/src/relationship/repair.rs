//! Test round 2026-10-15 #43: rebuild what the relationship audit can derive from the signed
//! event rows -- the lane index and reduction caches, and a relationship document that no
//! longer loads. Signed event rows are never changed or dropped.
use super::{
    RelationshipStoreError,
    codec::{decode_event, encode_reduction},
    keys, reduction,
    repository::{
        MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY, durable_write, persist_usage, read_account_usage,
        read_directory_usage, relationship_document,
    },
};
use crate::{RelationshipDocumentDescriptor, Store, StoreError, schema};
use hub_core::{
    ids::{AccountId, RelationshipEventId},
    relationship::SignedRelationshipEvent,
    relationship_publication::RelationshipDocumentRecord,
};
use hub_viewbase::{RelationshipDocument, RelationshipLaneSelector};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn rebuild_derived(store: &Store) -> Result<(), StoreError> {
    let database = store.database();
    let documents = rebuild_unloadable_documents(&database).map_err(super::audit::audit_error)?;
    if rebuild_inner(&database).map_err(super::audit::audit_error)? || documents {
        store.note_relationship_index_repair();
    }
    Ok(())
}

/// Replaces every relationship document that no longer loads with one rebuilt from its event
/// rows, which the audit holds equal to the document's events. A freeze opening lived only in
/// the lost bytes; the next sibling sync brings it back, as it merges by union.
fn rebuild_unloadable_documents(database: &redb::Database) -> Result<bool, RelationshipStoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let inventory = crate::documents::relationship_document_inventory(&read)?;
    // Per account: the documents' change counts and bytes, rebuilt ones as rebuilt.
    let mut totals = BTreeMap::<AccountId, (u64, u64)>::new();
    let mut rebuilt = Vec::new();
    let events = read
        .open_table(schema::RELATIONSHIP_EVENTS)
        .map_err(StoreError::from)?;
    for ((account, document_id), summary) in &inventory {
        let body = summary.descriptor.id_body.clone();
        let loaded = RelationshipDocument::load(body.clone(), &summary.bytes)
            .ok()
            .and_then(|mut document| {
                let heads = document.save().ok()?.heads;
                (heads == summary.heads).then(|| document.metrics().change_count)
            });
        let (changes, bytes) = match loaded {
            Some(changes) => (changes, summary.byte_len),
            None => {
                let mut records = Vec::new();
                // Event keys share the reservation keys' account-prefixed layout.
                let (start, end) = keys::reservation_account_range(*account);
                for entry in events
                    .range(start.as_slice()..=end.as_slice())
                    .map_err(StoreError::from)?
                {
                    let (key, value) = entry.map_err(StoreError::from)?;
                    let (_, event_id) = keys::decode_event_key(key.value())?;
                    let event = decode_event(*account, event_id, value.value())?;
                    let body = &event.unsigned.id_body;
                    let selector = RelationshipLaneSelector {
                        event_account: body.account_id,
                        peer_account: body.peer_account,
                        device_id: body.author_device_id,
                        device_generation: body.author_device_generation,
                    };
                    if relationship_document(*account, selector)?.1 == *document_id {
                        records.push(
                            RelationshipDocumentRecord::relationship_event(&event)
                                .map_err(|_| RelationshipStoreError::InvalidVerifiedEvent)?,
                        );
                    }
                }
                if records.is_empty() {
                    // Nothing to rebuild from: the document stays for the sibling re-fetch.
                    continue;
                }
                let mut document = RelationshipDocument::new(body.clone())?;
                document.apply_records(&records)?;
                let snapshot = document.save()?;
                let changes = document.metrics().change_count;
                let bytes = snapshot.bytes.len();
                rebuilt.push((summary.descriptor.clone(), summary.revision, snapshot));
                (changes, bytes)
            }
        };
        let total = totals.entry(*account).or_default();
        total.0 += changes as u64;
        total.1 += bytes as u64;
    }
    drop(events);
    drop(read);
    if rebuilt.is_empty() {
        return Ok(false);
    }
    let mut write = database.begin_write().map_err(StoreError::from)?;
    durable_write(&mut write)?;
    let accounts = rebuilt
        .iter()
        .map(|(descriptor, _, _)| descriptor.account_id())
        .collect::<BTreeSet<_>>();
    for (descriptor, revision, snapshot) in &rebuilt {
        crate::documents::replace_relationship_document_in_transaction(
            &write,
            &RelationshipDocumentDescriptor::new(descriptor.id_body.clone())?,
            Some(*revision),
            &snapshot.heads,
            &snapshot.bytes,
        )?;
    }
    for account in accounts {
        let (changes, bytes) = totals.get(&account).copied().unwrap_or_default();
        let mut usage = read_account_usage(&write, account)?;
        let mut directory = read_directory_usage(&write)?;
        let corrupt = || RelationshipStoreError::Corrupt("relationship usage underflows");
        directory.record_count = directory
            .record_count
            .checked_sub(usage.record_count)
            .ok_or_else(corrupt)?
            + changes;
        directory.saved_document_bytes = directory
            .saved_document_bytes
            .checked_sub(usage.saved_document_bytes)
            .ok_or_else(corrupt)?
            + bytes;
        usage.record_count = changes;
        usage.saved_document_bytes = bytes;
        persist_usage(&write, &usage, &directory)?;
    }
    write.commit().map_err(StoreError::from)?;
    Ok(true)
}

fn rebuild_inner(database: &redb::Database) -> Result<bool, RelationshipStoreError> {
    let mut write = database.begin_write().map_err(StoreError::from)?;
    durable_write(&mut write)?;
    let mut lanes = BTreeMap::<
        (AccountId, RelationshipLaneSelector),
        BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
    >::new();
    {
        let events = write
            .open_table(schema::RELATIONSHIP_EVENTS)
            .map_err(StoreError::from)?;
        if events.len().map_err(StoreError::from)? > MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY {
            return Err(RelationshipStoreError::EventCountQuotaExceeded);
        }
        for entry in events.iter().map_err(StoreError::from)? {
            let (key, value) = entry.map_err(StoreError::from)?;
            let (account, event_id) = keys::decode_event_key(key.value())?;
            let event = decode_event(account, event_id, value.value())?;
            let body = &event.unsigned.id_body;
            let selector = RelationshipLaneSelector {
                event_account: body.account_id,
                peer_account: body.peer_account,
                device_id: body.author_device_id,
                device_generation: body.author_device_generation,
            };
            let lane = lanes.entry((account, selector)).or_default();
            lane.insert(event_id, event);
            if lane.len() > hub_core::limits::RELATIONSHIP_LANE_EVENTS {
                return Err(RelationshipStoreError::LaneOverflowRequiresQuarantine);
            }
        }
    }
    // Compute and validate every expected cache before changing a table.
    let mut expected_index = BTreeMap::<Vec<u8>, AccountId>::new();
    let mut expected_reductions = BTreeMap::<Vec<u8>, (AccountId, Vec<u8>)>::new();
    for ((account, selector), events) in &lanes {
        for (event_id, event) in events {
            expected_index.insert(
                keys::lane_index_key(
                    *account,
                    *selector,
                    event.unsigned.id_body.lane_seq,
                    *event_id,
                )
                .to_vec(),
                *account,
            );
        }
        expected_reductions.insert(
            keys::lane_selector_key(*account, *selector).to_vec(),
            (
                *account,
                encode_reduction(
                    &reduction::reduce(*selector, events)?
                        .persisted(*account, *selector, events)?,
                )?,
            ),
        );
    }
    let mut changed = false;
    let mut affected_accounts = BTreeSet::new();
    {
        let index = write
            .open_table(schema::RELATIONSHIP_LANE_INDEX)
            .map_err(StoreError::from)?;
        for (key, account) in &expected_index {
            if index
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .is_none_or(|value| !value.value().is_empty())
            {
                changed = true;
                affected_accounts.insert(*account);
            }
        }
        for entry in index.iter().map_err(StoreError::from)? {
            let (key, _) = entry.map_err(StoreError::from)?;
            if !expected_index.contains_key(key.value()) {
                changed = true;
                // An orphan selector only identifies which unsigned projection to
                // invalidate; it is never promoted to signed provenance.
                if let Ok((account, _, _, _)) = keys::decode_lane_index_key(key.value()) {
                    affected_accounts.insert(account);
                }
            }
        }
        let reductions = write
            .open_table(schema::RELATIONSHIP_LANE_REDUCTION)
            .map_err(StoreError::from)?;
        for (key, (account, expected)) in &expected_reductions {
            if reductions
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .is_none_or(|value| value.value() != expected.as_slice())
            {
                changed = true;
                affected_accounts.insert(*account);
            }
        }
        for entry in reductions.iter().map_err(StoreError::from)? {
            let (key, _) = entry.map_err(StoreError::from)?;
            if !expected_reductions.contains_key(key.value()) {
                changed = true;
                if let Ok((account, _)) = keys::decode_lane_selector_key(key.value()) {
                    affected_accounts.insert(account);
                }
            }
        }
    }
    if !changed {
        // The failed audit may concern immutable source/document evidence, not
        // these caches. Do not churn current receipts or wake identical retries.
        return Ok(false);
    }
    write
        .delete_table(schema::RELATIONSHIP_LANE_INDEX)
        .map_err(StoreError::from)?;
    write
        .delete_table(schema::RELATIONSHIP_LANE_REDUCTION)
        .map_err(StoreError::from)?;
    {
        let mut index = write
            .open_table(schema::RELATIONSHIP_LANE_INDEX)
            .map_err(StoreError::from)?;
        let mut reductions = write
            .open_table(schema::RELATIONSHIP_LANE_REDUCTION)
            .map_err(StoreError::from)?;
        for key in expected_index.keys() {
            index
                .insert(key.as_slice(), [].as_slice())
                .map_err(StoreError::from)?;
        }
        for (key, (_, value)) in &expected_reductions {
            reductions
                .insert(key.as_slice(), value.as_slice())
                .map_err(StoreError::from)?;
        }
    }
    for account in affected_accounts {
        crate::account_evidence::touch_in_write(&write, account)?;
    }
    write.commit().map_err(StoreError::from)?;
    Ok(true)
}
