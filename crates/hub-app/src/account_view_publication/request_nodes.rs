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
    /// Every verdict of this reduction by the identity of what it read (M19 3.3), for the
    /// pair's next reduction.
    pub(super) verdicts: hub_store::RequestVerdicts,
    /// Whether a verdict rested on a store error: then nothing derived from this reduction is
    /// kept (review).
    pub(super) transient: bool,
}

impl Requests {
    /// REL-22: the incarnations of the request nodes this reduction kept, in both directions.
    pub(super) fn held_incarnations(
        &self,
    ) -> impl Iterator<Item = hub_core::ids::RelationshipEventId> + '_ {
        self.local
            .iter()
            .chain(&self.peer)
            .filter_map(RelationshipRequestReduction::held_incarnation)
    }
}

/// M19 3.3: the identities of the authority each request author's verdict is checked under:
/// the local account's governance heads and manifests ([`super::peer_reduction::local_dep`])
/// and the peer's validated context ([`super::peer_context_key`]), `None` while it has none.
#[derive(Clone, Copy)]
pub(super) struct RequestAuthorities {
    pub(super) local: [u8; 32],
    pub(super) peer: Option<[u8; 32]>,
}

#[cfg(test)]
thread_local! {
    /// Request verdicts computed (not reused) on this thread since the last call.
    static VERDICTS_COMPUTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Test-only: how many request verdicts were computed on this thread since the last call.
#[cfg(test)]
pub(crate) fn take_request_verdicts_computed_for_test() -> usize {
    VERDICTS_COMPUTED.with(|computed| computed.replace(0))
}

/// The identity of everything `request`'s verdict reads: the pair, the request itself, its
/// author's authority and the pair's freeze openings (`openings`, their digest).
fn verdict_key(
    descriptor: &RelationshipDocumentIdBody,
    request: &RequestPlain,
    author: Option<[u8; 32]>,
    openings: &[u8; 32],
) -> Result<[u8; 32], AccountViewPublicationError> {
    let mut hasher = blake3::Hasher::new_derive_key("hub.account-view-request-verdict.v1");
    hasher.update(descriptor.owner_account.as_bytes());
    hasher.update(descriptor.peer_account.as_bytes());
    let request = encode_canonical_body(request)?;
    hasher.update(&(request.len() as u64).to_be_bytes());
    hasher.update(&request);
    match author {
        Some(author) => {
            hasher.update(&[1]);
            hasher.update(&author);
        }
        None => {
            hasher.update(&[0]);
        }
    }
    hasher.update(openings);
    Ok(*hasher.finalize().as_bytes())
}

/// The digest of the freeze openings every verdict of the pair is checked against.
fn openings_digest(
    openings: &[RelationshipLaneFreezeOpening],
) -> Result<[u8; 32], AccountViewPublicationError> {
    let mut hasher = blake3::Hasher::new_derive_key("hub.account-view-request-openings.v1");
    hasher.update(&(openings.len() as u64).to_be_bytes());
    for opening in openings {
        let bytes = encode_canonical_body(opening)?;
        hasher.update(&(bytes.len() as u64).to_be_bytes());
        hasher.update(&bytes);
    }
    Ok(*hasher.finalize().as_bytes())
}

/// Reuses complete governance/catalog evidence and persisted lane denials. A request whose
/// verdict `previous` holds for the same request, author authority and freeze openings takes
/// it as it is; only the others are checked (M19 3.3).
#[expect(
    clippy::too_many_arguments,
    reason = "Binds document evidence, both current directions and the durable historical-anchor cache."
)]
pub(super) fn reduce(
    store: &Store,
    previous: &hub_store::RequestVerdicts,
    authorities: RequestAuthorities,
    requests: Vec<RequestPlain>,
    freeze_openings: std::sync::Arc<[RelationshipLaneFreezeOpening]>,
    local_operations: &[hub_core::governance::GovernanceEnvelope],
    peer_operations: &[hub_core::governance::GovernanceEnvelope],
    local_governance: &CompleteGovernance,
    local_manifests: &ManifestCatalog,
    peers: &BTreeMap<AccountId, std::sync::Arc<PeerContext>>,
    descriptor: &RelationshipDocumentIdBody,
    evicted: Option<[u8; 16]>,
) -> Result<Requests, AccountViewPublicationError> {
    let mut output = Requests {
        local: Vec::new(),
        peer: Vec::new(),
        verdicts: hub_store::RequestVerdicts::new(),
        transient: false,
    };
    let openings = openings_digest(&freeze_openings)?;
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
        let author = if local {
            Some(authorities.local)
        } else if request.sender == descriptor.peer_account {
            authorities.peer
        } else {
            None
        };
        let key = verdict_key(descriptor, &request, author, &openings)?;
        if let Some(node) = previous.get(&key) {
            output.verdicts.insert(key, node.clone());
            if local {
                output.local.push(node.clone());
            } else {
                output.peer.push(node.clone());
            }
            continue;
        }
        // M4: the test-build oracle reduces every pair without the caches after each
        // publication; its work is not the per-action work counted here.
        #[cfg(test)]
        if !super::peer_reduction::pair_view_cache_bypassed() {
            VERDICTS_COMPUTED.with(|computed| computed.set(computed.get() + 1));
        }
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
        // Review: a verdict that rests on a store error is used once and never kept, so the
        // next reduction asks again.
        let mut transient = false;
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
            transient = resolution.is_err();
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
        if transient {
            output.transient = true;
        } else {
            output.verdicts.insert(key, node.clone());
        }
        if local {
            output.local.push(node);
        } else {
            output.peer.push(node);
        }
    }
    Ok(output)
}
