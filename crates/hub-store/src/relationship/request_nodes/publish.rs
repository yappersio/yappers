//! Persists one verified RequestPlain node in the caller's existing durable writer.
//! No intent can become visible before its own relationship document (I15/I34).
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;
use crate::{RelationshipDocumentSnapshot, schema};
use hub_core::mailbox::request::RequestPlain;
use hub_viewbase::{RelationshipDocumentBaseline, prepare_relationship_document_publication};
use redb::ReadableTable;
#[cfg(test)]
mod tests;

/// The caller has verified the request and its latest active sender authority,
/// and rechecks that exact authority fingerprint in this same transaction.
/// Incoming admission additionally checks the fresh contact projection before
/// calling this writer; staged/rejected control evidence must never call it.
pub(crate) fn publish_in_write(
    write: &WriteTransaction,
    local: AccountId,
    request: &RequestPlain,
) -> Result<RelationshipDocumentSnapshot, RelationshipStoreError> {
    publish(write, local, request, None)
}

/// Consumes a fresh local projection proof before publishing either direction's node.
pub(crate) fn publish_admitted_in_write(
    write: &WriteTransaction,
    local: AccountId,
    request: &RequestPlain,
    growth: &super::super::PreparedRelationshipGrowthAdmission,
) -> Result<RelationshipDocumentSnapshot, RelationshipStoreError> {
    let peer = if request.sender == local {
        request.recipient
    } else {
        request.sender
    };
    let checked = super::super::admission::check_in_write(write, growth, local, peer)?;
    publish(write, local, request, Some(&checked))
}

/// The bounded source that carried one request: the mailbox store that introduced it, the
/// direct endpoint of a live card, or the sender itself when neither is carried. The window
/// groups pending requests by this key, never by their self-asserted name or time.
pub(crate) fn request_source(request: &RequestPlain) -> [u8; 32] {
    if let Some(mailbox) = &request.ext.mailbox
        && let Ok(locator) = mailbox.authority.decode()
        && let Some(route) = locator.routes.as_slice().first()
        && let Ok(route) = route.decode()
        && let Ok(store) = route.store.decode()
    {
        let mut source = [0_u8; 32];
        source[0] = 1;
        source[1..17].copy_from_slice(store.store_id.as_bytes());
        return source;
    }
    if let Some(card) = &request.ext.direct_card
        && let Ok(card) =
            hub_core::codec::decode_canonical_body::<hub_core::hub_card::HubCard>(card.as_slice())
    {
        let mut source = [0_u8; 32];
        source[0] = 2;
        source[1..].copy_from_slice(&card.unsigned.iroh_endpoint_id.as_bytes()[..31]);
        return source;
    }
    let mut source = [0_u8; 32];
    source[0] = 3;
    source[1..].copy_from_slice(&request.sender.as_bytes()[..31]);
    source
}

fn publish(
    write: &WriteTransaction,
    local: AccountId,
    request: &RequestPlain,
    growth: Option<&super::super::admission::CheckedRelationshipGrowthAdmission>,
) -> Result<RelationshipDocumentSnapshot, RelationshipStoreError> {
    let peer = if request.sender == local {
        request.recipient
    } else if request.recipient == local {
        request.sender
    } else {
        return Err(RelationshipStoreError::InvalidVerifiedEvent);
    };
    let descriptor = descriptor(local, peer)?;
    let baseline = crate::documents::load_relationship_document_in_write(write, &descriptor)?;
    let record = RelationshipDocumentRecord::mailbox_request(request)
        .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
    let publication = prepare_relationship_document_publication(
        descriptor.id_body.clone(),
        baseline
            .as_ref()
            .map(|snapshot| RelationshipDocumentBaseline {
                revision: snapshot.revision,
                heads: &snapshot.heads,
                bytes: &snapshot.bytes,
            }),
        &[record],
    )?;
    if let Some(previous) = &baseline
        && previous.heads == publication.heads()
    {
        return Ok(previous.clone());
    }
    if request.sender == peer
        && super::open_inbound_count(publication.records(), peer)?
            > super::MAX_INBOUND_REQUEST_NODES_PER_PEER
    {
        return Err(RelationshipStoreError::EventCountQuotaExceeded);
    }
    super::super::admission::require_growth_in_write(write, local, peer, None, growth)?;
    let _ = hub_crypto::mailbox::verify_live_request_signature(request, request.recipient)
        .map_err(|_| RelationshipStoreError::InvalidVerifiedEvent)?;
    if crate::account_blocks::is_blocked_in_write(write, local, peer)? {
        return Err(RelationshipStoreError::SyncedDocumentRejected(
            "request sender is blocked",
        ));
    }
    let reservation_key = keys::reservation_key(local, descriptor.document_id);
    let existing = write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .get(reservation_key.as_slice())?
        .map(|value| reservation::decode(value.value()))
        .transpose()?;
    if existing.as_ref().is_some_and(|row| {
        row.descriptor != descriptor.id_body
            || row.publication_gate_count != 0
            || row.hold.is_some()
    }) {
        return Err(RelationshipStoreError::PublicationCasConflict);
    }
    let mut reservation = existing.unwrap_or_else(|| {
        reservation::RelationshipPeerReservation::reserved(
            local,
            descriptor.document_id,
            descriptor.id_body.clone(),
        )
    });
    let created = write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .get(reservation_key.as_slice())?
        .is_none();
    if created
        && crate::documents::account_document_count(local, &write.open_table(schema::DOCUMENTS)?)?
            > repository::MAX_ACCOUNT_DOCUMENTS_WITH_RELATIONSHIPS
    {
        return Err(RelationshipStoreError::AccountDocumentReserveUnavailable);
    }
    let previous_nodes = if let Some(previous) = &baseline {
        let mut document = RelationshipDocument::load(descriptor.id_body.clone(), &previous.bytes)?;
        usage(&document.records()?)?
    } else {
        Usage::default()
    };
    let next_nodes = usage(publication.records())?;
    rows::put(write, local, peer, publication.records())?;
    let mut account = repository::read_account_usage(write, local)?;
    let mut directory = repository::read_directory_usage(write)?;
    repository::apply_usage_delta(
        write,
        &mut account,
        &mut directory,
        next_nodes
            .count
            .checked_sub(previous_nodes.count)
            .ok_or(RelationshipStoreError::InvalidDocumentPublication)?,
        next_nodes
            .bytes
            .checked_sub(previous_nodes.bytes)
            .ok_or(RelationshipStoreError::InvalidDocumentPublication)?,
        created,
    )?;
    let document = crate::documents::replace_relationship_document_in_transaction(
        write,
        &descriptor,
        publication.expected_document_revision(),
        publication.heads(),
        publication.bytes(),
    )?;
    let materialized = reservation.materialize()?;
    super::super::sync::apply_document_usage(
        &mut account,
        &mut directory,
        publication.previous_metrics().change_count,
        publication.next_metrics().change_count,
        baseline.as_ref().map_or(0, |document| document.bytes.len()),
        document.bytes.len(),
        materialized,
    )?;
    write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .insert(
            reservation_key.as_slice(),
            reservation::encode(&reservation)?.as_slice(),
        )?;
    if request.sender != local
        && let Some(growth) = growth
    {
        super::super::retirement::record_inbound_in_write(
            write,
            local,
            peer,
            hub_core::ids::FriendRequestId::from_bytes(request.request_id),
            hub_core::relationship_publication::derive_relationship_mailbox_request_id(request)
                .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?,
            reservation.is_retired() || growth.ended_pair,
            request_source(request),
        )?;
    }
    repository::persist_peer_usage(write, &account, &directory, peer)?;
    Ok(document)
}
