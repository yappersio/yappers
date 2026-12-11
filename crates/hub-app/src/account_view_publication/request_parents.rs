//! Private block parents come only from current shared request/direction authorization.
//! Evidence must match the caller's published public frontier before any node is selected.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;
use hub_core::ids::RelationshipEventId;
use hub_store::PeerAccountViewEvidence;
mod order;

struct ReducedDirections {
    local: hub_viewbase::RelationshipDirectionReduction,
    peer: hub_viewbase::RelationshipDirectionReduction,
    times: BTreeMap<RelationshipEventId, u64>,
}

/// Returns authorized requested nodes newest-first per author, in deterministic author order.
/// This reads the account half once and `peer`'s evidence with point reads, and grants no
/// transport capability.
pub(crate) fn requested_parents<'a>(
    store: &Store,
    local: AccountId,
    peer: AccountId,
    view: impl Into<PublishedPairView<'a>>,
) -> Result<Vec<Vec<RelationshipEventId>>, AccountViewPublicationError> {
    let evidence = PairRequestEvidence::load(store, local, view)?;
    let Some(reduced) = evidence.reduce_directions(store, local, peer)? else {
        return Ok(Vec::new());
    };
    order::group(&reduced.local, &reduced.peer, &reduced.times)
        .map_err(|_| AccountViewPublicationError::EvidenceMismatch)
}

/// The public events `local` and `peer`'s relationship reduction accepted for the pair at
/// `view`, in event-id order. Empty when the pair has no relationship document or its public
/// history does not reduce: the view denies such a pair as a whole.
pub(crate) fn accepted_pair_events<'a>(
    store: &Store,
    local: AccountId,
    peer: AccountId,
    view: impl Into<PublishedPairView<'a>>,
) -> Result<Vec<hub_viewbase::AcceptedPairRelationshipEvent>, AccountViewPublicationError> {
    PairRequestEvidence::load(store, local, view)?.accepted_pair_events(store, local, peer)
}

/// The published view a pair's evidence must match: a materialized checkpoint, or the current
/// per-peer view a friend action already holds. Either answers for one peer with a point
/// lookup, so checking one pair never walks every relationship.
#[derive(Clone, Copy)]
pub(crate) enum PublishedPairView<'a> {
    /// A whole materialized checkpoint; its frontier lists are sorted, so a lookup is a search.
    Checkpoint(&'a hub_core::account_view::AccountViewCheckpoint),
    /// The current view's header and peer rows.
    Current(&'a hub_store::CurrentAccountView),
}

impl<'a> From<&'a hub_core::account_view::AccountViewCheckpoint> for PublishedPairView<'a> {
    fn from(checkpoint: &'a hub_core::account_view::AccountViewCheckpoint) -> Self {
        Self::Checkpoint(checkpoint)
    }
}

impl<'a> From<&'a hub_store::CurrentAccountView> for PublishedPairView<'a> {
    fn from(view: &'a hub_store::CurrentAccountView) -> Self {
        Self::Current(view)
    }
}

impl PublishedPairView<'_> {
    fn account_id(&self) -> AccountId {
        match self {
            Self::Checkpoint(checkpoint) => checkpoint.account_id,
            Self::Current(view) => view.account_id(),
        }
    }

    fn governance_heads(&self) -> &[hub_core::ids::GovernanceOpId] {
        match self {
            Self::Checkpoint(checkpoint) => checkpoint.frontier.governance_heads.as_slice(),
            Self::Current(view) => view.header().governance_heads.as_slice(),
        }
    }

    /// The relationship document frontier the view published for `peer`'s `document_id`.
    fn document(
        &self,
        peer: AccountId,
        document_id: hub_core::ids::DocumentId,
    ) -> Option<AccountDocumentFrontier> {
        match self {
            Self::Checkpoint(checkpoint) => {
                let documents = checkpoint.frontier.documents.as_slice();
                documents
                    .binary_search_by_key(&document_id, |document| document.document_id)
                    .ok()
                    .and_then(|index| documents.get(index))
                    .cloned()
            }
            Self::Current(view) => view
                .peer(peer)
                .and_then(|row| row.document.clone())
                .filter(|document| document.document_id == document_id),
        }
    }

    /// The governance frontier the view published for `peer`; a row without one stands for the
    /// empty frontier, as a materialized checkpoint states it.
    fn peer_governance(
        &self,
        local: AccountId,
        peer: AccountId,
    ) -> Result<Option<PeerGovernanceFrontier>, AccountViewPublicationError> {
        match self {
            Self::Checkpoint(checkpoint) => {
                let frontiers = checkpoint.frontier.peer_governance.as_slice();
                Ok(frontiers
                    .binary_search_by_key(&peer, |frontier| frontier.peer_account)
                    .ok()
                    .and_then(|index| frontiers.get(index))
                    .cloned())
            }
            Self::Current(view) => view
                .peer(peer)
                .map(|row| {
                    row.peer_governance
                        .clone()
                        .map_or_else(|| empty_peer_frontier(local, peer), Ok)
                })
                .transpose(),
        }
    }
}

/// The account half of a pair reduction, validated once against the published view. Each
/// peer's evidence is then read with point reads and checked against that peer's published
/// frontier alone (REL-3), so a pass over several peers loads the account half once and no
/// pair costs a walk over every relationship.
pub(crate) struct PairRequestEvidence<'a> {
    view: PublishedPairView<'a>,
    account: UntrustedAccountViewEvidence,
    governance: CompleteGovernance,
    manifests: ManifestCatalog,
}

#[cfg(test)]
thread_local! {
    /// Account-half evidence loads this thread ran for pair reductions, for the REL-3 cost test.
    static EVIDENCE_LOADS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many pair-reduction evidence loads this thread ran.
#[cfg(test)]
pub(crate) fn evidence_loads_for_test() -> u64 {
    EVIDENCE_LOADS.get()
}

/// Resets the pair-reduction evidence-load counter.
#[cfg(test)]
pub(crate) fn reset_evidence_loads_for_test() {
    EVIDENCE_LOADS.set(0);
}

fn note_evidence_load() {
    #[cfg(test)]
    EVIDENCE_LOADS.set(EVIDENCE_LOADS.get() + 1);
}

impl<'a> PairRequestEvidence<'a> {
    /// Loads and validates the account half -- governance, sources and manifests, never a
    /// relationship. Refused when its governance is not the view's.
    pub(crate) fn load(
        store: &Store,
        local: AccountId,
        view: impl Into<PublishedPairView<'a>>,
    ) -> Result<Self, AccountViewPublicationError> {
        note_evidence_load();
        let view = view.into();
        let account = store.account_views().load_account_evidence_in_read(local)?;
        if view.account_id() != local || account.governance_frontier() != view.governance_heads() {
            return Err(AccountViewPublicationError::EvidenceMismatch);
        }
        let governance = validate_complete_governance(local, account.governance())?;
        let manifests = build_manifest_catalog(
            local,
            &governance,
            account.governance(),
            account.manifests(),
        )?;
        Ok(Self {
            view,
            account,
            governance,
            manifests,
        })
    }

    pub(crate) fn accepted_pair_events(
        &self,
        store: &Store,
        local: AccountId,
        peer: AccountId,
    ) -> Result<Vec<hub_viewbase::AcceptedPairRelationshipEvent>, AccountViewPublicationError> {
        let Some(reduced) = self.reduce_directions(store, local, peer)? else {
            return Ok(Vec::new());
        };
        match reduce_relationship_pair(RelationshipPairInput {
            local_account: local,
            peer_account: peer,
            local_direction: &reduced.local,
            peer_direction: &reduced.peer,
        }) {
            Ok(pair) => Ok(pair.accepted().to_vec()),
            // VB-2: a pair that does not reduce is denied, never a failure of the whole view.
            Err(_) => Ok(Vec::new()),
        }
    }

    /// `peer`'s evidence, read with point reads and refused unless its relationship document
    /// and governance frontier are exactly the ones the view published for the peer. `None`
    /// when the pair holds no relationship document.
    fn peer_evidence(
        &self,
        store: &Store,
        local: AccountId,
        peer: AccountId,
    ) -> Result<Option<PeerAccountViewEvidence>, AccountViewPublicationError> {
        let Some(evidence) = store
            .account_views()
            .load_peer_evidence_in_read(local, peer)?
        else {
            // No reservation: the view must hold nothing for the pair either.
            return if self.view.peer_governance(local, peer)?.is_some() {
                Err(AccountViewPublicationError::EvidenceMismatch)
            } else {
                Ok(None)
            };
        };
        let reservation = &evidence.reservation;
        if reservation.descriptor.owner_account != local
            || reservation.descriptor.peer_account != peer
            || reservation.materialized != evidence.document.is_some()
        {
            return Err(AccountViewPublicationError::EvidenceMismatch);
        }
        let document = evidence
            .document
            .as_ref()
            .map(|document| {
                Ok::<_, hub_core::bounded::LimitError>(AccountDocumentFrontier {
                    document_id: document.document_id,
                    descriptor: document.descriptor.clone(),
                    revision: document.revision,
                    heads: BoundedVec::new(document.heads.clone())?,
                })
            })
            .transpose()?;
        let governance = evidence
            .peer_governance
            .frontier
            .clone()
            .map_or_else(|| empty_peer_frontier(local, peer), Ok)?;
        if document != self.view.document(peer, reservation.document_id)
            || Some(governance) != self.view.peer_governance(local, peer)?
        {
            return Err(AccountViewPublicationError::EvidenceMismatch);
        }
        Ok(evidence.document.is_some().then_some(evidence))
    }

    fn reduce_directions(
        &self,
        store: &Store,
        local: AccountId,
        peer: AccountId,
    ) -> Result<Option<ReducedDirections>, AccountViewPublicationError> {
        let Some(evidence) = self.peer_evidence(store, local, peer)? else {
            return Ok(None);
        };
        let descriptor = &evidence.reservation.descriptor;
        let document = evidence
            .document
            .as_ref()
            .ok_or(AccountViewPublicationError::EvidenceMismatch)?;
        let peers = build_peer_contexts_without_retaining(
            store,
            local,
            std::slice::from_ref(&evidence.peer_governance),
        )?;
        let mut grouped = grouped_pair_records(descriptor, document)?;
        // REL-22: past the selector bound, only lanes of an incarnation a request starts stay.
        let mut held_incarnations = grouped.request_incarnations()?;
        let mut times = BTreeMap::new();
        for request in &grouped.requests {
            times.insert(
                hub_core::relationship_publication::derive_relationship_mailbox_request_id(
                    request,
                )?,
                request.created_at,
            );
        }
        // M19 3.3: the verdicts the pair's last account-view reduction kept, under the same
        // authorities, are reused; this read keeps nothing.
        let peer_identity = evidence
            .peer_governance
            .frontier
            .is_some()
            .then(|| super::peer_context_key(&evidence.peer_governance))
            .filter(|_| peers.contains_key(&peer));
        let requests = request_nodes::reduce(
            store,
            &store.account_views().request_verdicts(local, peer),
            request_nodes::RequestAuthorities {
                local: super::peer_reduction::local_dep(
                    self.account.governance_frontier(),
                    self.account.manifests(),
                ),
                peer: peer_identity,
            },
            std::mem::take(&mut grouped.requests),
            grouped
                .openings
                .values()
                .flatten()
                .cloned()
                .collect::<Vec<_>>()
                .into(),
            self.account.governance(),
            evidence.peer_governance.operations.as_slice(),
            &self.governance,
            &self.manifests,
            &peers,
            descriptor,
            store
                .relationships()
                .evicted_inbound_request(descriptor.owner_account, descriptor.peer_account)?,
        )?;
        held_incarnations.extend(requests.held_incarnations());
        let mut lanes = reduce_relationship_lanes(
            local,
            peer,
            &self.governance,
            &self.manifests,
            &peers,
            grouped,
            MissingPeerAuthority::Buffer,
        )?;
        hub_viewbase::retain_held_incarnations_past_selector_bound(&mut lanes, &held_incarnations);
        let (local_lanes, peer_lanes): (Vec<_>, Vec<_>) = lanes
            .into_iter()
            .partition(|lane| lane.selector().event_account == local);
        let local_direction = reduce_relationship_direction(RelationshipDirectionInput {
            event_account: local,
            peer_account: peer,
            lanes: &local_lanes,
            requests: &requests.local,
        })?;
        let peer_direction = reduce_relationship_direction(RelationshipDirectionInput {
            event_account: peer,
            peer_account: local,
            lanes: &peer_lanes,
            requests: &requests.peer,
        })?;
        Ok(Some(ReducedDirections {
            local: local_direction,
            peer: peer_direction,
            times,
        }))
    }
}
