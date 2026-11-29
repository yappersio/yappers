//! R1/R2/NET-10: a stranger's unanswered request never keeps the user's capacity once it
//! leaves the pending window. A pair that holds nothing but the peer's own requests (no lane
//! event, no request or decision of this account's) is forgotten whole when its request is
//! evicted for a newcomer or expires: document, request rows, reservation, arrival order and
//! the usage they held go in one write, so no live or retired peer slot, document or evicted
//! marker stays behind. The sender may ask again later. The peer's governance closure, no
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
        || reservation.is_retired()
        || reservation.hold.is_some()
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
    if hub_viewbase::relationship_document::latest_pending_inbound(&records, &descriptor.id_body)
        .is_none()
    {
        return Ok(false);
    }
    let lanes = {
        let index = write.open_table(schema::RELATIONSHIP_LANE_INDEX)?;
        let events = write.open_table(schema::RELATIONSHIP_EVENTS)?;
        repository::document_usage(local, peer, &index, &events)?
    };
    if lanes != (0, 0) {
        return Ok(false);
    }
    let nodes = request_nodes::usage(&records)?;
    request_nodes::rows::replace(write, local, peer, &[])?;
    let mut account = repository::read_account_usage(write, local)?;
    let mut directory = repository::read_directory_usage(write)?;
    repository::release_usage(&mut account, &mut directory, nodes.count, nodes.bytes)?;
    sync::apply_document_usage(
        &mut account,
        &mut directory,
        document.metrics().change_count,
        0,
        snapshot.bytes.len(),
        0,
        false,
    )?;
    repository::release_reservation(&mut account, &mut directory, true)?;
    if !crate::documents::remove_relationship_document_in_transaction(write, &descriptor)? {
        return Err(RelationshipStoreError::Corrupt(
            "stranger pair document vanished inside its write",
        ));
    }
    write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .remove(reservation_key.as_slice())?;
    retirement::forget_inbound_in_write(write, local, peer)?;
    crate::mailbox::control::forget_peer_authority_in_write(write, local, peer)
        .map_err(|_| RelationshipStoreError::Corrupt("stranger authority rows are invalid"))?;
    repository::persist_peer_usage(write, &account, &directory, peer)?;
    if account == crate::repository_usage::RelationshipUsage::zero(local) {
        // An account with no relationship rows keeps no usage row, as one that never had any.
        write
            .open_table(schema::RELATIONSHIP_USAGE)?
            .remove(local.as_bytes().as_slice())?;
    }
    Ok(true)
}

/// Whether `peer`'s pair under `local` holds nothing but the peer's own requests (whatever
/// holds it right now): a stranger's pair, which expiry forgets rather than signs for.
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
    if hub_viewbase::relationship_document::latest_pending_inbound(&records, &descriptor.id_body)
        .is_none()
    {
        return Ok(false);
    }
    let index = read.open_table(schema::RELATIONSHIP_LANE_INDEX)?;
    let events = read.open_table(schema::RELATIONSHIP_EVENTS)?;
    Ok(repository::document_usage(local, peer, &index, &events)? == (0, 0))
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

    /// Owner 2026-11-29: strangers' pending pairs live in their own window beside the friend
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
            super::repository::apply_usage_delta(
                &write,
                &mut usage,
                &mut directory_usage,
                0,
                0,
                true,
            ),
            Err(super::RelationshipStoreError::PeerQuotaExceeded)
        ));
        drop(write);
    }
}
