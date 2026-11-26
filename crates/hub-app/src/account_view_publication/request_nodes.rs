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
#[expect(
    clippy::too_many_arguments,
    reason = "Binds document evidence, both current directions and the durable historical-anchor cache."
)]
pub(super) fn reduce(
    store: &Store,
    requests: Vec<RequestPlain>,
    freeze_openings: std::sync::Arc<[RelationshipLaneFreezeOpening]>,
    local_operations: &[hub_core::governance::GovernanceEnvelope],
    peer_operations: &[hub_core::governance::GovernanceEnvelope],
    local_governance: &CompleteGovernance,
    local_manifests: &ManifestCatalog,
    peers: &BTreeMap<AccountId, std::sync::Arc<PeerContext>>,
    descriptor: &RelationshipDocumentIdBody,
) -> Result<Requests, AccountViewPublicationError> {
    let evicted = store
        .relationships()
        .evicted_inbound_request(descriptor.owner_account, descriptor.peer_account)?;
    let mut output = Requests {
        local: Vec::new(),
        peer: Vec::new(),
    };
    let unavailable_manifests = ManifestCatalog::new();
    let mut local_catalog = std::borrow::Cow::Borrowed(local_manifests);
    let mut peer_catalog = std::borrow::Cow::Borrowed(
        peers
            .get(&descriptor.peer_account)
            .map_or(&unavailable_manifests, |peer| &peer.manifests),
    );
    for request in requests {
        // A request this device dropped locally to make fair room is not projected at all.
        if request.sender == descriptor.peer_account
            && evicted.is_some_and(|request_id| request_id == request.request_id)
        {
            continue;
        }
        let local = request.sender == descriptor.owner_account;
        let governance = if local {
            Some(local_governance)
        } else {
            peers.get(&request.sender).map(|peer| &peer.governance)
        };
        if hub_crypto::mailbox::verify_live_request_signature(&request, request.recipient).is_err()
        {
            // Critical future certificate semantics remain retained, inert in the document.
            continue;
        }
        let request_manifests = if local {
            &mut local_catalog
        } else {
            &mut peer_catalog
        };
        let operations = if local {
            local_operations
        } else if request.sender == descriptor.peer_account {
            peer_operations
        } else {
            &[]
        };
        let reduce = |manifests: &ManifestCatalog| {
            reduce_relationship_request(RelationshipRequestInput {
                freeze_openings: std::sync::Arc::clone(&freeze_openings),
                owner: descriptor.owner_account,
                peer: descriptor.peer_account,
                request: &request,
                governance,
                manifests,
            })
        };
        let mut node = reduce(request_manifests.as_ref());
        let missing = matches!(
            node.status(),
            hub_viewbase::RelationshipRequestStatus::Buffered(
                hub_viewbase::RelationshipLaneBufferReason::MissingManifest { .. }
            )
        );
        let authorized = matches!(
            node.status(),
            hub_viewbase::RelationshipRequestStatus::Accepted
                | hub_viewbase::RelationshipRequestStatus::Rejected(
                    hub_viewbase::RelationshipLaneRejectionReason::FreezeExcluded
                )
        );
        if (missing || authorized)
            && let Some(governance) = governance
        {
            use hub_store::mailbox::requests::RequestAnchorResolution;
            let resolution = if missing {
                store.mailbox().resolve_request_anchor(
                    &request,
                    operations,
                    governance,
                    request_manifests.to_mut(),
                )
            } else {
                store
                    .mailbox()
                    .check_request_anchor_binding(&request, operations, governance)
                    .map(|binding| {
                        binding.map_or_else(RequestAnchorResolution::from, |()| {
                            RequestAnchorResolution::Ready
                        })
                    })
            };
            node = match resolution {
                Ok(RequestAnchorResolution::Ready) if missing => reduce(request_manifests.as_ref()),
                Ok(RequestAnchorResolution::Ready) => node,
                Ok(RequestAnchorResolution::GovernanceUnavailable) => {
                    RelationshipRequestReduction::buffered(
                        hub_viewbase::RelationshipLaneBufferReason::GovernanceUnavailable,
                    )
                }
                Ok(RequestAnchorResolution::Unauthorized) => {
                    RelationshipRequestReduction::unauthorized_author()
                }
                _ if !missing => RelationshipRequestReduction::buffered(
                    hub_viewbase::RelationshipLaneBufferReason::GovernanceUnavailable,
                ),
                _ => node,
            };
        }
        if local {
            output.local.push(node);
        } else {
            output.peer.push(node);
        }
    }
    Ok(output)
}
