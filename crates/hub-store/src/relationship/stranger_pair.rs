//! R1/R2/NET-10: a stranger's unanswered request never keeps the user's capacity once it
//! leaves the pending window. A pair that holds nothing of this account's -- only the peer's
//! own requests and lane events (a withdrawal, a removal it sent), requests or not -- is forgotten whole when
//! its request is evicted for a newcomer, expires or is withdrawn: document, request rows, the
//! peer's lane events, reservation, arrival order and the usage they held go in one write, so
//! no live or retired peer slot, document or evicted marker stays behind. The sender may ask again later. The peer's governance closure, no
//! longer held by a reservation, becomes an ordinary cache entry the room budget evicts.
use super::{
    RelationshipStoreError, keys, repository, request_nodes, reservation, retirement, sync,
};
use crate::schema;
use hub_core::ids::AccountId;
use hub_viewbase::RelationshipDocument;
use redb::ReadableTable;

/// Forgets `peer`'s pair under `local` in `write` when it is a stranger's unanswered pair.
/// Returns whether it did; any other pair is left as it is.
pub(super) fn forget_in_write(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
) -> Result<bool, RelationshipStoreError> {
    let descriptor = request_nodes::descriptor(local, peer)?;
    let reservation_key = keys::reservation_key(local, descriptor.document_id);
    let Some(reservation) = write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .get(reservation_key.as_slice())?
        .map(|value| reservation::decode(value.value()))
        .transpose()?
    else {
        return Ok(false);
    };
    // A stranger's pair is always materialized: its document row and the materialized count
    // go together below, never one without the other (gc-account counts account documents
    // as all rows less this count).
    if reservation.descriptor != descriptor.id_body
        || !reservation.is_materialized()
        || reservation.publication_gate_count != 0
    {
        return Ok(false);
    }
    let Some(snapshot) = crate::documents::load_relationship_document_in_write(write, &descriptor)?
    else {
        return Ok(false);
    };
    let mut document = RelationshipDocument::load(descriptor.id_body.clone(), &snapshot.bytes)?;
    let records = document.records()?;
    if !holds_only_the_peers(&records, &descriptor.id_body)
        || local_lane_events_in(write, local, peer)? != 0
    {
        return Ok(false);
    }
    let nodes = request_nodes::usage(&records)?;
    request_nodes::rows::replace(write, local, peer, &[])?;
    let peer_lanes = forget_peer_lanes_in_write(write, local, peer)?;
    let mut account = repository::read_account_usage(write, local)?;
    let mut directory = repository::read_directory_usage(write)?;
    repository::release_usage(&mut account, &mut directory, nodes.count, nodes.bytes)?;
    repository::release_usage(&mut account, &mut directory, peer_lanes.0, peer_lanes.1)?;
    forget_whole_in_write(
        write,
        local,
        peer,
        (&descriptor, &reservation_key),
        (&mut account, &mut directory),
        (document.metrics().change_count, snapshot.bytes.len()),
    )?;
    Ok(true)
}

/// L11: forgets `peer`'s pair under `local` whole when its document holds no record any more
/// -- every incarnation it held is retired and its records deleted -- so a retired pair keeps
/// no reservation, document, arrival order or peer authority, only its retired-set entries.
/// Returns whether it did; a pair with a record left, a publication in flight or no
/// document is left as it is.
pub(super) fn forget_empty_in_write(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
) -> Result<bool, RelationshipStoreError> {
    let descriptor = request_nodes::descriptor(local, peer)?;
    let reservation_key = keys::reservation_key(local, descriptor.document_id);
    let Some(reservation) = write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .get(reservation_key.as_slice())?
        .map(|value| reservation::decode(value.value()))
        .transpose()?
    else {
        return Ok(false);
    };
    if reservation.descriptor != descriptor.id_body
        || !reservation.is_materialized()
        || reservation.publication_gate_count != 0
    {
        return Ok(false);
    }
    let Some(snapshot) = crate::documents::load_relationship_document_in_write(write, &descriptor)?
    else {
        return Ok(false);
    };
    let mut document = RelationshipDocument::load(descriptor.id_body.clone(), &snapshot.bytes)?;
    if !document.records()?.is_empty() {
        return Ok(false);
    }
    crate::dm_history_share::remove_dm_history_share_contact_in_write(write, local, peer)?;
    crate::device_route::remove_retired_peer_routes_in_write(write, local, peer)?;
    let mut evicted_key = local.as_bytes().to_vec();
    evicted_key.extend(peer.as_bytes());
    write
        .open_table(schema::RELATIONSHIP_EVICTED_INBOUND)?
        .remove(evicted_key.as_slice())?;
    let mut account = repository::read_account_usage(write, local)?;
    let mut directory = repository::read_directory_usage(write)?;
    forget_whole_in_write(
        write,
        local,
        peer,
        (&descriptor, &reservation_key),
        (&mut account, &mut directory),
        (document.metrics().change_count, snapshot.bytes.len()),
    )?;
    crate::account_evidence::touch_peer_in_write(write, local, peer)?;
    Ok(true)
}

/// Removes the pair's document and reservation, releases their usage (the caller released its
/// records' already), and forgets its arrival order and peer authority.
fn forget_whole_in_write(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
    (descriptor, reservation_key): (&crate::RelationshipDocumentDescriptor, &[u8; 64]),
    (account, directory): (
        &mut crate::repository_usage::RelationshipUsage,
        &mut crate::repository_usage::RelationshipDirectoryUsage,
    ),
    (change_count, document_bytes): (usize, usize),
) -> Result<(), RelationshipStoreError> {
    sync::apply_document_usage(
        account,
        directory,
        change_count,
        0,
        document_bytes,
        0,
        false,
    )?;
    repository::release_reservation(account, directory, true)?;
    if !crate::documents::remove_relationship_document_in_transaction(write, descriptor)? {
        return Err(RelationshipStoreError::Corrupt(
            "pair document vanished inside its write",
        ));
    }
    write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .remove(reservation_key.as_slice())?;
    retirement::forget_inbound_in_write(write, local, peer)?;
    crate::mailbox::control::forget_peer_authority_in_write(write, local, peer)
        .map_err(|_| RelationshipStoreError::Corrupt("stranger authority rows are invalid"))?;
    repository::persist_peer_usage(write, account, directory, peer)?;
    if *account == crate::repository_usage::RelationshipUsage::zero(local) {
        // An account with no relationship rows keeps no usage row, as one that never had any.
        write
            .open_table(schema::RELATIONSHIP_USAGE)?
            .remove(local.as_bytes().as_slice())?;
    }
    Ok(())
}

/// Whether `records` hold only the peer's own requests to this account and the peer's own
/// lane events, at least one record among them: nothing of this account's. A pair of the
/// peer's lane events with no request (a decision that came with nothing asked, REL-3) is a
/// stranger's too; a pair with no record at all is left to [`forget_empty_in_write`].
fn holds_only_the_peers(
    records: &[hub_core::relationship_publication::RelationshipDocumentRecord],
    descriptor: &hub_core::document::RelationshipDocumentIdBody,
) -> bool {
    use hub_core::relationship_publication::RelationshipDocumentRecordKind as Kind;
    for record in records {
        if record.record_kind == Kind::MAILBOX_REQUEST {
            let Ok((request, _)) = hub_core::codec::decode_canonical_body_preserving_unknown::<
                hub_core::mailbox::request::RequestPlain,
            >(record.value.as_slice()) else {
                return false;
            };
            if request.sender != descriptor.peer_account
                || request.recipient != descriptor.owner_account
            {
                return false;
            }
        } else if record.record_kind == Kind::RELATIONSHIP_EVENT {
            let Ok(event) = hub_core::codec::decode_canonical_body::<
                hub_core::relationship::SignedRelationshipEvent,
            >(record.value.as_slice()) else {
                return false;
            };
            if event.unsigned.id_body.account_id != descriptor.peer_account {
                return false;
            }
        } else {
            return false;
        }
    }
    !records.is_empty()
}

/// How many lane events this account authored toward `peer`: any makes the pair its own.
fn local_lane_events_in<T>(
    read: &T,
    local: AccountId,
    peer: AccountId,
) -> Result<usize, RelationshipStoreError>
where
    T: LaneIndexSource,
{
    let (start, end) = keys::document_range(local, local, peer);
    read.count_index(start.as_slice()..=end.as_slice())
}

/// Read access to the lane index from either kind of transaction.
trait LaneIndexSource {
    fn count_index(
        &self,
        range: std::ops::RangeInclusive<&[u8]>,
    ) -> Result<usize, RelationshipStoreError>;
}
impl LaneIndexSource for redb::WriteTransaction {
    fn count_index(
        &self,
        range: std::ops::RangeInclusive<&[u8]>,
    ) -> Result<usize, RelationshipStoreError> {
        let index = self.open_table(schema::RELATIONSHIP_LANE_INDEX)?;
        let mut count = 0;
        for entry in index.range(range)? {
            entry?;
            count += 1;
        }
        Ok(count)
    }
}
impl LaneIndexSource for redb::ReadTransaction {
    fn count_index(
        &self,
        range: std::ops::RangeInclusive<&[u8]>,
    ) -> Result<usize, RelationshipStoreError> {
        let index = self.open_table(schema::RELATIONSHIP_LANE_INDEX)?;
        let mut count = 0;
        for entry in index.range(range)? {
            entry?;
            count += 1;
        }
        Ok(count)
    }
}

/// Drops the peer's own lane events toward `local` -- their rows, lane index, every lane
/// reduction of the peer's lanes in the pair (an epoch whose events already went keeps its
/// reduction otherwise) and the peer's direction usage of them -- and returns the event count
/// and bytes they held.
fn forget_peer_lanes_in_write(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
) -> Result<(u64, u64), RelationshipStoreError> {
    let (start, end) = keys::document_range(local, peer, local);
    let indexed = {
        let index = write.open_table(schema::RELATIONSHIP_LANE_INDEX)?;
        let mut indexed = Vec::new();
        for entry in index.range(start.as_slice()..=end.as_slice())? {
            let (key, _) = entry?;
            let (_, _, _, _, event_id) = keys::decode_lane_index_key(key.value())?;
            indexed.push((key.value().to_vec(), event_id));
        }
        indexed
    };
    let (mut count, mut bytes) = (0_u64, 0_u64);
    for (key, event_id) in indexed {
        write
            .open_table(schema::RELATIONSHIP_LANE_INDEX)?
            .remove(key.as_slice())?;
        let event_key = keys::event_key(local, event_id);
        if let Some(value) = write
            .open_table(schema::RELATIONSHIP_EVENTS)?
            .remove(event_key.as_slice())?
        {
            bytes = bytes
                .checked_add(super::codec::stored_event_bytes(value.value())?)
                .ok_or(RelationshipStoreError::Corrupt("peer lane bytes overflow"))?;
            count += 1;
        }
    }
    {
        let (start, end) = keys::document_epoch_range(local, peer, local);
        let mut reductions = write.open_table(schema::RELATIONSHIP_LANE_REDUCTION)?;
        let epochs = reductions
            .range(start.as_slice()..=end.as_slice())?
            .map(|entry| entry.map(|(key, _)| key.value().to_vec()))
            .collect::<Result<Vec<_>, _>>()?;
        for epoch in epochs {
            reductions.remove(epoch.as_slice())?;
        }
    }
    super::direction_usage::remove_events(write, local, peer, peer, count, bytes)?;
    Ok((count, bytes))
}

/// Whether `peer`'s pair under `local` holds nothing of this account's (whatever holds it
/// right now): a stranger's pair, which expiry forgets rather than signs for.
pub(super) fn is_stranger_pair_in_read(
    read: &redb::ReadTransaction,
    local: AccountId,
    peer: AccountId,
) -> Result<bool, RelationshipStoreError> {
    let descriptor = request_nodes::descriptor(local, peer)?;
    let Some(snapshot) = crate::documents::load_relationship_document_in_read(read, &descriptor)?
    else {
        return Ok(false);
    };
    let records =
        RelationshipDocument::load(descriptor.id_body.clone(), &snapshot.bytes)?.records()?;
    Ok(holds_only_the_peers(&records, &descriptor.id_body)
        && local_lane_events_in(read, local, peer)? == 0)
}

impl super::RelationshipRepository<'_> {
    /// [`is_stranger_pair_in_read`] on the current store.
    pub fn is_stranger_pair(
        &self,
        local: AccountId,
        peer: AccountId,
    ) -> Result<bool, RelationshipStoreError> {
        use redb::ReadableDatabase;
        let read = self.store.database().begin_read()?;
        is_stranger_pair_in_read(&read, local, peer)
    }
}

#[cfg(test)]
mod tests {
    use crate::Store;
    use hub_core::{
        ids::AccountId,
        limits::{MAX_PENDING_INBOUND_REQUESTS, MAX_RELATIONSHIP_PEERS, MAX_RELATIONSHIP_ROWS},
    };

    fn peer(index: usize) -> AccountId {
        let mut bytes = [0_u8; 32];
        bytes[..8].copy_from_slice(&(index as u64 + 1).to_be_bytes());
        AccountId::from_bytes(bytes)
    }

    /// Decision 2026-11-29: strangers' pending pairs live in their own window beside the friend
    /// slots. A user with one friend slot left and a full window of strangers' requests can
    /// still add a friend; the reservation bound refuses only past both.
    #[test]
    fn a_full_stranger_window_never_takes_the_last_friend_slot() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let account = AccountId::from_bytes([0xA1; 32]);
        let write = crate::durable_write(&store.database()).unwrap();
        let filled = MAX_RELATIONSHIP_PEERS - 1 + MAX_PENDING_INBOUND_REQUESTS;
        for index in 0..filled {
            super::super::reservation::install_reserved_for_test(&write, account, peer(index));
        }
        // The new friend takes the last friend slot beside the full stranger window.
        super::super::reservation::install_reserved_for_test(&write, account, peer(filled));
        assert_eq!(filled + 1, MAX_RELATIONSHIP_ROWS);
        let mut usage = super::repository::read_account_usage(&write, account).unwrap();
        let mut directory_usage = super::repository::read_directory_usage(&write).unwrap();
        assert!(matches!(
            super::repository::apply_usage_delta(&mut usage, &mut directory_usage, 0, 0, true,),
            Err(super::RelationshipStoreError::PeerQuotaExceeded)
        ));
        drop(write);
    }
}
