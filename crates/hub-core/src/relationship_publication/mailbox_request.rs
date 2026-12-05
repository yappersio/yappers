//! Exact RequestPlain requested-node records share the existing event key space.
//! Pure shape/identity checks establish no certificate or membership permission.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;
use crate::mailbox::request::RequestPlain;

/// Hashes canonical unsigned R, including ext and excluding only its signature.
/// Computing an ID does not authorize a node; admission additionally needs its
/// anchor, certificate, request signature and existing direction/lane authorization.
pub fn derive_relationship_mailbox_request_id(
    request: &RequestPlain,
) -> Result<RelationshipEventId, CanonicalWireError> {
    let unsigned = request.unsigned_bytes()?;
    Ok(RelationshipEventId::from_bytes(blake3::derive_key(
        IdentifierDomain::RelationshipMailboxRequest.as_str(),
        &unsigned,
    )))
}
/// L11: the incarnation of the request node `node_id` signed as `request`: the one its renewal
/// claims, or the node itself on a root node.
#[must_use]
pub fn relationship_request_incarnation(
    request: &RequestPlain,
    node_id: RelationshipEventId,
) -> RelationshipEventId {
    request
        .ext
        .incarnation
        .map_or(node_id, RelationshipEventId::from_bytes)
}
impl RelationshipDocumentRecord {
    /// Builds the exact signed R record only when its provenance anchor exists.
    /// The caller must complete the signature/latest membership checks before
    /// committing/syncing it. No requested lane event or peer signature is invented.
    pub fn mailbox_request(
        request: &RequestPlain,
    ) -> Result<Self, RelationshipPublicationBuildError> {
        if request.ext.author_manifest_id.is_none() {
            return Err(RelationshipPublicationBuildError::MissingMailboxRequestAnchor);
        }
        let id = derive_relationship_mailbox_request_id(request)?;
        Ok(Self {
            version: WireVersion::new(),
            record_kind: RelationshipDocumentRecordKind::MAILBOX_REQUEST,
            event_id: Some(id),
            freeze_evidence_id: None,
            value: RelationshipDocumentRecordBytes::new(
                crate::codec::encode_canonical_body_preserving_unknown(request)?,
            )?,
        })
    }
    pub(super) fn validate_mailbox_request_for_descriptor(
        &self,
        descriptor: &RelationshipDocumentIdBody,
    ) -> Result<(), RelationshipPublicationError> {
        if self.freeze_evidence_id.is_some() {
            return Err(RelationshipPublicationError::RecordKindMismatch);
        }
        let (request, _) = crate::codec::decode_canonical_body_preserving_unknown::<RequestPlain>(
            self.value.as_slice(),
        )
        .map_err(|_| RelationshipPublicationError::InvalidRecordValue)?;
        if request.ext.author_manifest_id.is_none() {
            return Err(RelationshipPublicationError::InvalidRecordValue);
        }
        if self.event_id
            != Some(
                derive_relationship_mailbox_request_id(&request)
                    .map_err(|_| RelationshipPublicationError::InvalidRecordValue)?,
            )
        {
            return Err(RelationshipPublicationError::RecordIdMismatch);
        }
        if !pair_matches(
            descriptor.owner_account,
            descriptor.peer_account,
            request.sender,
            request.recipient,
        ) || request.sender == request.recipient
        {
            return Err(RelationshipPublicationError::RecordSelectorMismatch);
        }
        Ok(())
    }
}
