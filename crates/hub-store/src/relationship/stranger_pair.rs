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
    if reservation.descriptor != descriptor.id_body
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
    repository::release_reservation(&mut account, &mut directory, reservation.is_materialized())?;
    crate::documents::remove_relationship_document_in_transaction(write, &descriptor)?;
    write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .remove(reservation_key.as_slice())?;
    retirement::forget_inbound_in_write(write, local, peer)?;
    repository::persist_peer_usage(write, &account, &directory, peer)?;
    if account == crate::repository_usage::RelationshipUsage::zero(local) {
        // An account with no relationship rows keeps no usage row, as one that never had any.
        write
            .open_table(schema::RELATIONSHIP_USAGE)?
            .remove(local.as_bytes().as_slice())?;
    }
    Ok(true)
}
