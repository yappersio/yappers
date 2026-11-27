//! Current request-node values share `v1/rel` accounting with signed lane events.
//! Domain-separated identity disambiguates the two current consent artifacts.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;
use hub_core::{
    codec::decode_canonical_body_preserving_unknown, mailbox::request::RequestPlain,
    relationship_publication::derive_relationship_mailbox_request_id,
};

pub(super) fn record(
    bytes: &[u8],
    id: [u8; 32],
    descriptor: &RelationshipDocumentIdBody,
) -> Option<Result<RelationshipDocumentRecord, RelationshipDocumentError>> {
    let (request, _) = decode_canonical_body_preserving_unknown::<RequestPlain>(bytes).ok()?;
    if derive_relationship_mailbox_request_id(&request)
        .ok()?
        .into_bytes()
        != id
    {
        return None;
    }
    Some(
        RelationshipDocumentRecord::mailbox_request(&request)
            .map_err(|_| RelationshipDocumentError::InvalidChange)
            .and_then(|record| {
                record
                    .validate_for_descriptor(descriptor)
                    .map_err(RelationshipDocumentError::InvalidRecord)?;
                Ok(record)
            }),
    )
}

/// The latest request of a pair that is only a stranger's pending inbound request: every record
/// is a request the peer signed to the owner, with no lane event, freeze or own request beside
/// it. Latest is the projection's order: signed creation time, then node id. `None` for every
/// other document, whose history is ordinary append-only history.
pub fn latest_pending_inbound(
    records: &[RelationshipDocumentRecord],
    descriptor: &RelationshipDocumentIdBody,
) -> Option<RelationshipDocumentRecord> {
    let mut latest: Option<((u64, [u8; 32]), &RelationshipDocumentRecord)> = None;
    for record in records {
        if record.record_kind != RelationshipDocumentRecordKind::MAILBOX_REQUEST {
            return None;
        }
        let (request, _) =
            decode_canonical_body_preserving_unknown::<RequestPlain>(record.value.as_slice())
                .ok()?;
        if request.sender != descriptor.peer_account
            || request.recipient != descriptor.owner_account
        {
            return None;
        }
        let order = (request.created_at, record.event_id?.into_bytes());
        if latest.as_ref().is_none_or(|(current, _)| order > *current) {
            latest = Some((order, record));
        }
    }
    latest.map(|(_, record)| record.clone())
}
