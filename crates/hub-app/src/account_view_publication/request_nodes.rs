//! Relationship document requests are revalidated on every account-view reduction.
//! Buffered/future/invalid nodes confer no consent and no ticket capability (I15).
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;
use hub_core::mailbox::request::RequestPlain;
use hub_viewbase::{
    RelationshipRequestInput, RelationshipRequestReduction, reduce_relationship_request,
};

/// Revalidated nodes grouped only by their authenticated document direction.
pub(super) struct Requests {
    /// Locally authored requested nodes; no sibling send intent is created.
    pub(super) local: Vec<RelationshipRequestReduction>,
    /// Peer-authored requested nodes, subject to the existing private projection.
    pub(super) peer: Vec<RelationshipRequestReduction>,
}

/// Reuses complete governance/catalog evidence and persisted lane denials.
pub(super) fn reduce(
    requests: Vec<RequestPlain>,
    freeze_openings: std::sync::Arc<[RelationshipLaneFreezeOpening]>,
    evidence: &UntrustedAccountViewEvidence,
    local_governance: &CompleteGovernance,
    local_manifests: &ManifestCatalog,
    peers: &BTreeMap<AccountId, PeerContext>,
    descriptor: &RelationshipDocumentIdBody,
) -> Result<Requests, AccountViewPublicationError> {
    let mut output = Requests {
        local: Vec::new(),
        peer: Vec::new(),
    };
    let unavailable_manifests = ManifestCatalog::new();
    for request in requests {
        let local = request.sender == descriptor.owner_account;
        let (governance, manifests) = if local {
            (Some(local_governance), local_manifests)
        } else if let Some(peer) = peers.get(&request.sender) {
            (Some(&peer.governance), &peer.manifests)
        } else {
            (None, &unavailable_manifests)
        };
        let certificate = match request.certificate.decode() {
            Ok(certificate) => certificate,
            // Critical future certificate semantics remain retained, inert in the document.
            Err(hub_core::codec::CanonicalWireError::Unknown(_)) => continue,
            Err(error) => return Err(error.into()),
        };
        let quarantine = evidence
            .lane_quarantine()
            .iter()
            .find(|row| {
                row.event_account == request.sender
                    && row.peer_account == request.recipient
                    && row.device_id == certificate.device_id
                    && row.device_generation == certificate.device_generation
            })
            .map(|row| {
                // SAFETY: these rows are from the audited exclusive-store evidence snapshot.
                unsafe { RelationshipLaneQuarantine::restore_trusted_store_record(row) }
            })
            .transpose()?
            .unwrap_or_default();
        let node = reduce_relationship_request(RelationshipRequestInput {
            freeze_openings: std::sync::Arc::clone(&freeze_openings),
            owner: descriptor.owner_account,
            peer: descriptor.peer_account,
            request: &request,
            governance,
            manifests,
            quarantine,
        });
        if local {
            output.local.push(node);
        } else {
            output.peer.push(node);
        }
    }
    Ok(output)
}
