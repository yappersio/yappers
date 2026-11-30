//! Test round 2026-10-15 #43: rebuild what the relationship audit can derive from the signed
//! event rows -- the lane index and reduction caches, and a relationship document that no
//! longer loads. Signed event rows are never changed or dropped.
use super::{
    RelationshipStoreError,
    codec::{decode_event, encode_reduction},
    keys, reduction,
    repository::{
        MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY, persist_account_usage, read_account_usage,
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
    let read = database.begin_read()?;
    let inventory = crate::documents::relationship_document_inventory(&read)?;
    // Per account: the documents' change counts and bytes, rebuilt ones as rebuilt.
    let mut totals = BTreeMap::<AccountId, (u64, u64)>::new();
    let mut rebuilt = Vec::new();
    let events = read.open_table(schema::RELATIONSHIP_EVENTS)?;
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
                for entry in events.range(start.as_slice()..=end.as_slice())? {
                    let (key, value) = entry?;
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
                records.extend(super::request_nodes::rows::records(
                    *account,
                    summary.descriptor.id_body.peer_account,
                    &read.open_table(schema::RELATIONSHIP_REQUEST_NODES)?,
                )?);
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
    let write = crate::durable_write(database)?;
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
        persist_account_usage(&write, &usage, &directory)?;
    }
    write.commit()?;
    Ok(true)
}

fn rebuild_inner(database: &redb::Database) -> Result<bool, RelationshipStoreError> {
    let write = crate::durable_write(database)?;
    let mut lanes = BTreeMap::<
        (AccountId, RelationshipLaneSelector, u32),
        BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
    >::new();
    {
        let events = write.open_table(schema::RELATIONSHIP_EVENTS)?;
        if events.len()? > MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY {
            return Err(RelationshipStoreError::EventCountQuotaExceeded);
        }
        for entry in events.iter()? {
            let (key, value) = entry?;
            let (account, event_id) = keys::decode_event_key(key.value())?;
            let event = decode_event(account, event_id, value.value())?;
            let body = &event.unsigned.id_body;
            let selector = RelationshipLaneSelector {
                event_account: body.account_id,
                peer_account: body.peer_account,
                device_id: body.author_device_id,
                device_generation: body.author_device_generation,
            };
            let lane = lanes
                .entry((account, selector, body.lane_epoch()))
                .or_default();
            lane.insert(event_id, event);
        }
    }
    // Compute and validate every expected cache before changing a table.
    let mut expected_index = BTreeMap::<Vec<u8>, (AccountId, AccountId)>::new();
    let mut expected_reductions = BTreeMap::<Vec<u8>, (AccountId, Vec<u8>)>::new();
    for ((account, selector, epoch), events) in &lanes {
        for (event_id, event) in events {
            expected_index.insert(
                keys::lane_index_key(
                    *account,
                    *selector,
                    *epoch,
                    event.unsigned.id_body.lane_seq,
                    *event_id,
                )
                .to_vec(),
                (*account, selector.peer_account),
            );
        }
        expected_reductions.insert(
            keys::epoch_lane_key(*account, *selector, *epoch).to_vec(),
            (
                *account,
                encode_reduction(
                    &reduction::reduce(*selector, *epoch, events)?
                        .persisted(*account, *selector, events)?,
                )?,
            ),
        );
    }
    let expected_directions = super::direction_usage::expected(
        &write.open_table(schema::RELATIONSHIP_EVENTS)?,
        &write.open_table(schema::RELATIONSHIP_REQUEST_NODES)?,
    )?;
    let mut changed =
        super::direction_usage::stored(&write.open_table(schema::RELATIONSHIP_DIRECTION_USAGE)?)?
            != expected_directions;
    let mut affected_peers = BTreeSet::<(AccountId, AccountId)>::new();
    let mut affected_accounts = BTreeSet::<AccountId>::new();
    {
        let index = write.open_table(schema::RELATIONSHIP_LANE_INDEX)?;
        for (key, (account, peer)) in &expected_index {
            if index
                .get(key.as_slice())?
                .is_none_or(|value| !value.value().is_empty())
            {
                changed = true;
                affected_peers.insert((*account, *peer));
            }
        }
        for entry in index.iter()? {
            let (key, _) = entry?;
            if !expected_index.contains_key(key.value()) {
                changed = true;
                // An orphan selector only identifies which unsigned projection to
                // invalidate; it is never promoted to signed provenance.
                if let Ok((account, selector, _, _, _)) = keys::decode_lane_index_key(key.value()) {
                    affected_peers.insert((account, selector.peer_account));
                }
            }
        }
        let reductions = write.open_table(schema::RELATIONSHIP_LANE_REDUCTION)?;
        for (key, (account, expected)) in &expected_reductions {
            if reductions
                .get(key.as_slice())?
                .is_none_or(|value| value.value() != expected.as_slice())
            {
                changed = true;
                if let Ok((_, selector, _)) = keys::decode_epoch_lane_key(key) {
                    affected_peers.insert((*account, selector.peer_account));
                } else {
                    affected_accounts.insert(*account);
                }
            }
        }
        for entry in reductions.iter()? {
            let (key, _) = entry?;
            if !expected_reductions.contains_key(key.value()) {
                changed = true;
                if let Ok((account, selector, _)) = keys::decode_epoch_lane_key(key.value()) {
                    affected_peers.insert((account, selector.peer_account));
                }
            }
        }
    }
    if !changed {
        // The failed audit may concern immutable source/document evidence, not
        // these caches. Do not churn current receipts or wake identical retries.
        return Ok(false);
    }
    super::direction_usage::replace_all(&write, &expected_directions)?;
    write.delete_table(schema::RELATIONSHIP_LANE_INDEX)?;
    write.delete_table(schema::RELATIONSHIP_LANE_REDUCTION)?;
    {
        let mut index = write.open_table(schema::RELATIONSHIP_LANE_INDEX)?;
        let mut reductions = write.open_table(schema::RELATIONSHIP_LANE_REDUCTION)?;
        for key in expected_index.keys() {
            index.insert(key.as_slice(), [].as_slice())?;
        }
        for (key, (_, value)) in &expected_reductions {
            reductions.insert(key.as_slice(), value.as_slice())?;
        }
    }
    for (account, peer_account) in affected_peers {
        crate::account_evidence::touch_peer_in_write(&write, account, peer_account)?;
    }
    for account in affected_accounts {
        crate::account_evidence::touch_account_in_write(&write, account)?;
    }
    write.commit()?;
    Ok(true)
}
