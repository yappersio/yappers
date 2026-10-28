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
    codec::decode_canonical_body_preserving_unknown, mailbox_next::request::RequestPlain,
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
