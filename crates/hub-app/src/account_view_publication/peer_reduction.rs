//! P-2: the account part and the per-peer reduction of an account view.
//!
//! The account part reduces only the account's own core -- governance, manifests, sources,
//! account documents -- and produces the header plus a policy identity per peer. A peer part
//! reduces one relationship: its document, lanes, requests, pair and private policies, reusing
//! the H8 validated peer context. No peer part reads another peer row.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use hub_core::{
    account_view::{
        AccountDocumentFrontier, AccountDocumentFrontiers, AccountGovernanceHeads,
        AccountViewHeader, AccountViewPeerRow, AccountViewRetirementFrontier,
        TrustedRelationshipLaneHeads,
    },
    bounded::BoundedVec,
    ids::{AccountId, OperationId},
    wire::WireVersion,
};
use hub_store::{
    AccountViewDocumentEvidence, AccountViewPeerGovernanceEvidence, AccountViewRefreshWrite,
    AccountViewRelationshipReservation, PeerAccountViewEvidence, RefreshedPeerRow,
    UntrustedAccountViewEvidence,
};
use hub_viewbase::{
    AccountReducerInput, AccountRelationshipView, CompleteGovernance, DocumentCatalog,
    ManifestCatalog, PrivateRelationshipPolicyInput, RelationshipDirectionInput,
    RelationshipPairInput, SourceReduction, blocked_policy_peers, group_private_policies_by_peer,
    reduce_account, reduce_private_relationship_policies, reduce_relationship_direction,
    reduce_relationship_pair, validate_complete_governance,
};

use super::{
    AccountViewPublicationError, AccountViewRowsChange, GroupedRelationshipRecords,
    MissingPeerAuthority, PeerContext, build_manifest_catalog, grouped_pair_records,
    reduce_relationship_lanes, request_nodes,
};

#[cfg(test)]
thread_local! {
    /// Peer reductions run since the last call, for the cost tests.
    static PEER_REDUCTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Account-part folds run since the last call, for the cost tests.
    static ACCOUNT_FOLDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Whole-peer folds (own device/manifest dependency moved) since the last call.
    static FULL_PEER_FOLDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many peers the account-view refresh reduced since the last call.
#[cfg(test)]
pub(crate) fn take_peer_reductions_for_test() -> usize {
    PEER_REDUCTIONS.with(|count| count.replace(0))
}

/// How many account-part folds the refresh ran since the last call.
#[cfg(test)]
pub(crate) fn take_account_folds_for_test() -> usize {
    ACCOUNT_FOLDS.with(|count| count.replace(0))
}

/// How many whole-peer folds the refresh ran since the last call.
#[cfg(test)]
pub(crate) fn take_full_peer_folds_for_test() -> usize {
    FULL_PEER_FOLDS.with(|count| count.replace(0))
}

fn note_peer_reduction() {
    #[cfg(test)]
    PEER_REDUCTIONS.with(|count| count.set(count.get() + 1));
}

/// The account half of a per-peer view.
pub(super) struct AccountPart {
    pub(super) account_id: AccountId,
    pub(super) evidence: UntrustedAccountViewEvidence,
    pub(super) header: AccountViewHeader,
    pub(super) local_dep: [u8; 32],
    pub(super) governance: CompleteGovernance,
    pub(super) manifests: ManifestCatalog,
    pub(super) sources: Vec<SourceReduction>,
    pub(super) base: hub_viewbase::AccountReduction,
    pub(super) applied_checkpoint: Option<hub_viewbase::AppliedAccountCheckpoint>,
}

/// The account-only preparation a friend action or a profile write needs: no relationship peer
/// is read, so it costs the account core and never a whole fold.
pub(crate) struct AccountAuthoring {
    pub(super) part: AccountPart,
}

impl AccountAuthoring {
    pub(crate) fn reduction(&self) -> &hub_viewbase::AccountReduction {
        &self.part.base
    }

    pub(crate) fn core_target_generation(&self) -> u32 {
        self.part
            .applied_checkpoint
            .as_ref()
            .map_or(1, |checkpoint| checkpoint.core_generation())
    }

    pub(crate) fn core_authoring_target(
        &self,
    ) -> Result<
        crate::sync::account_core_target::AccountCoreTarget,
        crate::sync::account_core_target::AccountCoreAuthoringError,
    > {
        use crate::sync::account_core_target::{AccountCoreAuthoringError, AccountCoreTarget};
        let account = self.part.account_id;
        let Some(checkpoint) = self.part.applied_checkpoint.as_ref() else {
            return AccountCoreTarget::generation_one(account);
        };
        let descriptor = crate::sync::AccountDocumentDescriptor::account_core_generation(
            account,
            checkpoint.core_generation(),
        )?;
        if !self
            .part
            .evidence
            .documents()
            .iter()
            .any(|document| document.document_id == descriptor.document_id)
        {
            return Err(AccountCoreAuthoringError::MissingContainer);
        }
        Ok(AccountCoreTarget::from_checkpoint(
            descriptor,
            checkpoint.checkpoint(),
        ))
    }
}

/// One peer's freshly reduced row and the block index rows written beside it.
pub(super) struct PeerReduction {
    pub(super) row: AccountViewPeerRow,
    pub(super) block: Option<OperationId>,
    pub(super) intervals: Vec<hub_viewbase::BlockInterval>,
}

/// The local dependency a header records: the local governance heads and the trusted manifest
/// ids. Mirrors the store's row rule.
pub(super) fn local_dep(
    governance_heads: &[hub_core::ids::GovernanceOpId],
    manifests: &[hub_core::manifest::DeviceManifest],
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("hub.account-view-local-dep.v1");
    hasher.update(&(governance_heads.len() as u64).to_be_bytes());
    for head in governance_heads {
        hasher.update(head.as_bytes());
    }
    let mut manifest_ids = manifests
        .iter()
        .map(|manifest| manifest.manifest_id)
        .collect::<Vec<_>>();
    manifest_ids.sort_unstable();
    manifest_ids.dedup();
    hasher.update(&(manifest_ids.len() as u64).to_be_bytes());
    for manifest_id in manifest_ids {
        hasher.update(manifest_id.as_bytes());
    }
    *hasher.finalize().as_bytes()
}

/// A peer's accepted-policy identity.
pub(super) fn policy_digest(policies: &[&hub_viewbase::AcceptedSourceOperation]) -> [u8; 32] {
    if policies.is_empty() {
        return hub_core::account_view::empty_peer_policy_digest();
    }
    let mut hasher = blake3::Hasher::new_derive_key("hub.account-view-peer-policy.v1");
    hasher.update(&(policies.len() as u64).to_be_bytes());
    for policy in policies {
        hasher.update(policy.operation().unsigned.operation_id.as_bytes());
    }
    *hasher.finalize().as_bytes()
}

/// Reduces the account's own core to the header and the base snapshot.
pub(super) fn prepare_account_part(
    account_id: AccountId,
    evidence: UntrustedAccountViewEvidence,
    cached_authority: Option<&crate::CurrentManifestAuthority>,
) -> Result<AccountPart, AccountViewPublicationError> {
    let cached_authority = cached_authority.filter(|authority| {
        authority.manifest().id_body.account_id == account_id
            && authority.governance().reduction().governance_heads == evidence.governance_frontier()
            && crate::canonical_governance_set_matches(
                authority.operations(),
                evidence.governance(),
            )
    });
    let validated_governance = if cached_authority.is_none() {
        Some(validate_complete_governance(
            account_id,
            evidence.governance(),
        )?)
    } else {
        None
    };
    let local_governance = cached_authority.map_or_else(
        || {
            validated_governance
                .as_ref()
                .expect("uncached governance is validated")
        },
        crate::CurrentManifestAuthority::governance,
    );
    if local_governance.reduction().governance_heads != evidence.governance_frontier() {
        return Err(AccountViewPublicationError::EvidenceMismatch);
    }
    if evidence
        .manifests()
        .iter()
        .any(|manifest| manifest.id_body.account_id != account_id)
    {
        return Err(AccountViewPublicationError::EvidenceMismatch);
    }
    let owned_manifests = match cached_authority {
        Some(authority)
            if evidence
                .manifests()
                .iter()
                .any(|manifest| manifest.manifest_id != authority.manifest().manifest_id) =>
        {
            Some(super::extend_manifest_catalog(
                account_id,
                authority.catalog().clone(),
                authority.manifest().manifest_id,
                evidence.manifests(),
            )?)
        }
        Some(_) => None,
        None => Some(build_manifest_catalog(
            account_id,
            local_governance,
            evidence.governance(),
            evidence.manifests(),
        )?),
    };
    let local_manifests = owned_manifests.as_ref().map_or_else(
        || {
            cached_authority
                .expect("cached authority without historical manifests")
                .catalog()
        },
        |catalog| catalog,
    );
    let (applied_checkpoint, source_reductions, account_documents, _rotation_diagnostics) =
        super::reduce_local_account_evidence(
            account_id,
            local_governance,
            local_manifests,
            &evidence,
            evidence.reduction_anchor(),
        )?;
    let document_catalog = DocumentCatalog::new(account_id, &account_documents)?;
    let input = AccountReducerInput {
        account_id,
        governance: local_governance,
        sources: &source_reductions,
        documents: &document_catalog,
    };
    let base = match applied_checkpoint.as_ref() {
        Some(checkpoint) => hub_viewbase::reducer::reduce_account_with_rotation(input, checkpoint)?,
        None => reduce_account(input)?,
    };
    let snapshot = base.snapshot();
    let documents = evidence
        .documents()
        .iter()
        .filter(|document| document.descriptor.relationship.is_none())
        .map(|document| {
            Ok::<_, AccountViewPublicationError>(AccountDocumentFrontier {
                document_id: document.document_id,
                descriptor: document.descriptor.clone(),
                revision: document.revision,
                heads: BoundedVec::new(document.heads.clone())
                    .map_err(|_| AccountViewPublicationError::EvidenceMismatch)?,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let header = AccountViewHeader {
        version: WireVersion::new(),
        account_id,
        manifest: snapshot.id_body.manifest.clone(),
        source_heads: snapshot.id_body.source_heads.clone(),
        governance_heads: AccountGovernanceHeads::new(evidence.governance_frontier().to_vec())
            .map_err(|_| AccountViewPublicationError::EvidenceMismatch)?,
        profile: snapshot.id_body.profile.clone(),
        space_directory: snapshot.id_body.space_directory.clone(),
        documents: AccountDocumentFrontiers::new(documents)
            .map_err(|_| AccountViewPublicationError::EvidenceMismatch)?,
        local_dep: local_dep(evidence.governance_frontier(), evidence.manifests()),
    };
    header
        .validate_shape()
        .map_err(|_| AccountViewPublicationError::EvidenceMismatch)?;
    let local_dep = header.local_dep;
    Ok(AccountPart {
        account_id,
        evidence,
        header,
        local_dep,
        governance: local_governance.clone(),
        manifests: local_manifests.clone(),
        sources: source_reductions,
        base,
        applied_checkpoint,
    })
}

/// What a pair reduction reads of the account beside the pair's own evidence.
pub(super) struct PairAuthority<'a> {
    pub(super) local_account: AccountId,
    pub(super) local_operations: &'a [hub_core::governance::GovernanceEnvelope],
    pub(super) local_governance: &'a CompleteGovernance,
    pub(super) local_manifests: &'a ManifestCatalog,
    /// [`local_dep`] of the local governance heads and manifests the two fields above hold.
    pub(super) local_dep: [u8; 32],
    pub(super) peers: &'a BTreeMap<AccountId, Arc<PeerContext>>,
}

#[cfg(test)]
thread_local! {
    /// While set, pair reductions neither read nor fill the pair view cache (the oracle).
    static PAIR_VIEW_CACHE_BYPASS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The pairs reduced from their evidence (cache misses) since the last call.
    static PAIR_VIEWS_REDUCED: std::cell::RefCell<Vec<(AccountId, AccountId)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Runs `fold` with every pair reduced from its evidence, never from the pair view cache: the
/// oracle a cached fold must equal.
#[cfg(test)]
pub(crate) fn without_pair_view_cache<T>(fold: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            PAIR_VIEW_CACHE_BYPASS.with(|bypass| bypass.set(self.0));
        }
    }
    let _restore = Restore(PAIR_VIEW_CACHE_BYPASS.with(|bypass| bypass.replace(true)));
    fold()
}

/// Whether this thread reduces without the pair caches (the oracle runs).
#[cfg(test)]
pub(super) fn pair_view_cache_bypassed() -> bool {
    PAIR_VIEW_CACHE_BYPASS.with(std::cell::Cell::get)
}

/// The `(local, peer)` pairs reduced from their evidence since the last call, the oracle's
/// reductions excluded.
#[cfg(test)]
pub(crate) fn take_pair_views_reduced_for_test() -> Vec<(AccountId, AccountId)> {
    PAIR_VIEWS_REDUCED.with(|reduced| std::mem::take(&mut *reduced.borrow_mut()))
}

/// M19 3.1: the identity of every input a pair reduction reads -- the pair's document
/// revision, the local authority (`local_dep`), the peer's validated context, the account's
/// policies for the peer and the request this device dropped locally. The pair view cache
/// keys its entry by it, so any moved input is a miss.
fn pair_view_key(
    authority: &PairAuthority<'_>,
    reservation: &AccountViewRelationshipReservation,
    document: Option<&AccountViewDocumentEvidence>,
    peer_identity: Option<[u8; 32]>,
    policy_digest: &[u8; 32],
    evicted: Option<[u8; 16]>,
) -> [u8; 32] {
    let peer_account = reservation.descriptor.peer_account;
    let mut hasher = blake3::Hasher::new_derive_key("hub.account-view-pair-view.v1");
    hasher.update(authority.local_account.as_bytes());
    hasher.update(peer_account.as_bytes());
    hasher.update(reservation.descriptor.owner_account.as_bytes());
    hasher.update(&reservation.descriptor.generation.to_be_bytes());
    hasher.update(reservation.document_id.as_bytes());
    hasher.update(&[u8::from(reservation.materialized)]);
    match document {
        Some(document) => {
            hasher.update(&[1]);
            hasher.update(document.document_id.as_bytes());
            hasher.update(&(document.heads.len() as u64).to_be_bytes());
            for head in &document.heads {
                hasher.update(head);
            }
        }
        None => {
            hasher.update(&[0]);
        }
    }
    hasher.update(&authority.local_dep);
    match peer_identity {
        Some(peer) => {
            hasher.update(&[1]);
            hasher.update(&peer);
        }
        None => {
            hasher.update(&[0]);
        }
    }
    hasher.update(policy_digest);
    match evicted {
        Some(request) => {
            hasher.update(&[1]);
            hasher.update(&request);
        }
        None => {
            hasher.update(&[0]);
        }
    }
    *hasher.finalize().as_bytes()
}

/// M19 3.1: one relationship pair's view, from the pair view cache while every input it reads
/// is unchanged, else reduced from the pair's evidence and kept. The whole-account fold and
/// the per-peer refresh both reduce through it, so neither reduces an unchanged pair again.
pub(super) fn reduce_pair_view(
    store: &hub_store::Store,
    authority: &PairAuthority<'_>,
    reservation: &AccountViewRelationshipReservation,
    document: Option<&AccountViewDocumentEvidence>,
    peer_governance: Option<&AccountViewPeerGovernanceEvidence>,
    policies: &[&hub_viewbase::AcceptedSourceOperation],
) -> Result<Arc<AccountRelationshipView>, AccountViewPublicationError> {
    let local_account = authority.local_account;
    let descriptor = &reservation.descriptor;
    let peer_account = descriptor.peer_account;
    #[cfg(test)]
    let bypass = pair_view_cache_bypassed();
    #[cfg(not(test))]
    let bypass = false;
    let evicted = store
        .relationships()
        .evicted_inbound_request(descriptor.owner_account, peer_account)?;
    // The peer's validated context, when the pair reduces under one.
    let peer_identity = peer_governance
        .filter(|peer| peer.frontier.is_some() && authority.peers.contains_key(&peer_account))
        .map(super::peer_context_key);
    let key = pair_view_key(
        authority,
        reservation,
        document,
        peer_identity,
        &policy_digest(policies),
        evicted,
    );
    if !bypass
        && let Some(view) =
            store
                .account_views()
                .cached_pair_view(local_account, peer_account, &key)
    {
        return Ok(view);
    }
    let mut grouped = match document {
        Some(document) => grouped_pair_records(descriptor, document)?,
        None if !reservation.materialized => GroupedRelationshipRecords::default(),
        None => return Err(AccountViewPublicationError::EvidenceMismatch),
    };
    // L11: the incarnations the account's RETIREs retired count as gone here too, before this
    // device's retired set has folded them in and deleted their records.
    grouped.drop_incarnations(&hub_viewbase::retired_incarnations(
        local_account,
        peer_account,
        policies,
    ))?;
    // REL-22: the incarnations the pair's request records start, read before the reduction
    // takes them.
    let mut held_incarnations = grouped.request_incarnations()?;
    let previous_verdicts = if bypass {
        Arc::default()
    } else {
        store
            .account_views()
            .request_verdicts(local_account, peer_account)
    };
    let mut request_nodes = request_nodes::reduce(
        store,
        &previous_verdicts,
        request_nodes::RequestAuthorities {
            local: authority.local_dep,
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
        authority.local_operations,
        peer_governance.map_or(&[][..], |peer| peer.operations.as_slice()),
        authority.local_governance,
        authority.local_manifests,
        authority.peers,
        descriptor,
        evicted,
    )?;
    held_incarnations.extend(request_nodes.held_incarnations());
    let mut reductions = reduce_relationship_lanes(
        local_account,
        peer_account,
        authority.local_governance,
        authority.local_manifests,
        authority.peers,
        grouped,
        MissingPeerAuthority::Buffer,
    )?;
    hub_viewbase::retain_held_incarnations_past_selector_bound(&mut reductions, &held_incarnations);
    let mut local_lanes = Vec::new();
    let mut peer_lanes = Vec::new();
    for reduction in reductions {
        if reduction.selector().event_account == local_account {
            local_lanes.push(reduction);
        } else {
            peer_lanes.push(reduction);
        }
    }
    let local_direction = reduce_relationship_direction(RelationshipDirectionInput {
        requests: &request_nodes.local,
        event_account: local_account,
        peer_account,
        lanes: &local_lanes,
    })?;
    let peer_direction = reduce_relationship_direction(RelationshipDirectionInput {
        requests: &request_nodes.peer,
        event_account: peer_account,
        peer_account: local_account,
        lanes: &peer_lanes,
    })?;
    let reduced = (|| -> Result<AccountRelationshipView, AccountViewPublicationError> {
        let pair = reduce_relationship_pair(RelationshipPairInput {
            local_account,
            peer_account,
            local_direction: &local_direction,
            peer_direction: &peer_direction,
        })?;
        let policies = reduce_private_relationship_policies(PrivateRelationshipPolicyInput {
            local_account,
            peer_account,
            source_operations: policies,
            public_pair: &pair,
        })?;
        Ok(hub_viewbase::project_account_relationship(
            &pair, &policies,
        )?)
    })();
    let view = match reduced {
        Ok(view) => view,
        // VB-2: a pair whose public evidence does not reduce (a work or size limit) is denied --
        // no contact from it, only the account's own blocks -- instead of failing every
        // account-view rebuild.
        Err(error) => {
            tracing::warn!(
                peer = ?peer_account,
                %error,
                "account view: a relationship pair does not reduce; it is denied"
            );
            super::policy_only_view(local_account, peer_account, policies)?
        }
    };
    let view = Arc::new(view);
    if !bypass && !request_nodes.transient {
        store.account_views().remember_request_verdicts(
            local_account,
            peer_account,
            std::mem::take(&mut request_nodes.verdicts),
        );
        #[cfg(test)]
        PAIR_VIEWS_REDUCED.with(|reduced| reduced.borrow_mut().push((local_account, peer_account)));
        store.account_views().remember_pair_view(
            local_account,
            peer_account,
            key,
            Arc::clone(&view),
        );
    }
    Ok(view)
}

/// Reduces one relationship peer to its row and block index rows.
pub(super) fn reduce_peer(
    store: &hub_store::Store,
    part: &AccountPart,
    peer_account: AccountId,
    evidence: &PeerAccountViewEvidence,
    policies: &[&hub_viewbase::AcceptedSourceOperation],
    peers: &BTreeMap<AccountId, Arc<PeerContext>>,
) -> Result<PeerReduction, AccountViewPublicationError> {
    note_peer_reduction();
    let reservation = &evidence.reservation;
    let descriptor = &reservation.descriptor;
    if descriptor.owner_account != part.account_id
        || descriptor.peer_account != peer_account
        || (evidence.document.is_some() != reservation.materialized)
    {
        return Err(AccountViewPublicationError::EvidenceMismatch);
    }
    let view = reduce_pair_view(
        store,
        &PairAuthority {
            local_account: part.account_id,
            local_operations: part.evidence.governance(),
            local_governance: &part.governance,
            local_manifests: &part.manifests,
            local_dep: part.local_dep,
            peers,
        },
        reservation,
        evidence.document.as_ref(),
        Some(&evidence.peer_governance),
        policies,
    )?;
    let block_intervals = view.block_intervals().to_vec();
    let block = view
        .contact()
        .filter(|contact| contact.state == hub_core::wire::ContactState::BLOCKED)
        .and_then(|contact| contact.private_policy_operation_id);
    let row = AccountViewPeerRow {
        version: WireVersion::new(),
        account_id: part.account_id,
        peer_account,
        contact: view.contact().cloned(),
        relationship_heads: TrustedRelationshipLaneHeads::new(view.relationship_heads().to_vec())
            .map_err(|_| AccountViewPublicationError::EvidenceMismatch)?,
        document: evidence
            .document
            .as_ref()
            .map(|document| AccountDocumentFrontier {
                document_id: document.document_id,
                descriptor: document.descriptor.clone(),
                revision: document.revision,
                heads: BoundedVec::new(document.heads.clone())
                    .unwrap_or_else(|_| BoundedVec::new(Vec::new()).expect("empty is bounded")),
            }),
        peer_governance: evidence.peer_governance.frontier.clone(),
        retirement_frontier: AccountViewRetirementFrontier::new(
            view.retirement_frontier().to_vec(),
        )
        .map_err(|_| AccountViewPublicationError::EvidenceMismatch)?,
        retirement_incarnations: AccountViewRetirementFrontier::new(
            view.retirement_incarnations().to_vec(),
        )
        .map_err(|_| AccountViewPublicationError::EvidenceMismatch)?,
        pending_inbound: view.pending_inbound(),
        policy_digest: policy_digest(policies),
        row_hash: [0; 32],
    };
    let row = AccountViewPeerRow {
        row_hash: row.derive_row_hash(),
        ..row
    };
    row.validate_shape()
        .map_err(|_| AccountViewPublicationError::EvidenceMismatch)?;
    Ok(PeerReduction {
        row,
        block,
        intervals: block_intervals,
    })
}

/// What one refresh pass prepared from the state it read: the rows of the peers that moved,
/// and the header and unrelated blocks when the header must be rebuilt. Nothing is written.
struct PreparedRefresh {
    header_missing: bool,
    part: AccountPart,
    rows: Vec<RefreshedPeerRow>,
    /// L11: the peers whose RETIREs among the account's sources name incarnations this
    /// device's retired set lacks -- a sibling's, synced -- with those incarnations.
    retiring: Vec<(AccountId, Vec<hub_core::ids::RelationshipEventId>)>,
    unrelated_blocks: BTreeMap<AccountId, OperationId>,
    unrelated_intervals: BTreeMap<AccountId, Vec<hub_viewbase::BlockInterval>>,
    reserved: BTreeSet<AccountId>,
}

/// P-2: reduces the account part and the peers `snapshot` says moved: every dirty peer, and on
/// a header rebuild every peer whose local dependency or policies moved.
fn prepare_refresh(
    app: &crate::HubApp,
    account_id: AccountId,
    snapshot: &hub_store::AccountViewRefreshState,
) -> Result<PreparedRefresh, super::RebuildAccountViewError> {
    let store = app.store();
    let dirty = snapshot.dirty.iter().copied().collect::<BTreeMap<_, _>>();
    let header_missing = snapshot.header.is_none();
    #[cfg(test)]
    if header_missing {
        ACCOUNT_FOLDS.with(|count| count.set(count.get() + 1));
    }
    let evidence = store
        .account_views()
        .load_account_evidence_in_read(account_id)
        .map_err(|error| {
            super::RebuildAccountViewError::Prepare(Box::new(AccountViewPublicationError::Store(
                error,
            )))
        })?;
    let authority = app.cached_current_authority(account_id)?;
    let part = prepare_account_part(account_id, evidence, authority.as_deref())?;
    let accepted = part
        .sources
        .iter()
        .flat_map(SourceReduction::accepted)
        .collect::<Vec<_>>();
    let policies = group_private_policies_by_peer(account_id, &accepted);
    let digests = policies
        .iter()
        .map(|(peer, policies)| (*peer, policy_digest(policies)))
        .collect::<BTreeMap<_, _>>();
    // Only a header rebuild reconciles unrelated blocks, and only it reads the reserved set;
    // a peer-only publication never copies every peer key.
    let reserved = if header_missing {
        snapshot.peers.keys().copied().collect::<BTreeSet<_>>()
    } else {
        BTreeSet::new()
    };
    let mut rebuild = dirty.keys().copied().collect::<BTreeSet<_>>();
    let no_policies_digest = policy_digest(&[]);
    if header_missing {
        if part.local_dep != snapshot.state.local_dep {
            #[cfg(test)]
            FULL_PEER_FOLDS.with(|count| count.set(count.get() + 1));
            rebuild.extend(reserved.iter().copied());
        } else {
            for (peer, row) in snapshot.peers.iter() {
                if row.policy_digest != digests.get(peer).copied().unwrap_or(no_policies_digest) {
                    rebuild.insert(*peer);
                }
            }
        }
    }
    let mut rows = Vec::with_capacity(rebuild.len());
    let mut retiring = Vec::new();
    if header_missing {
        // A new RETIRE comes with the account's sources, so only a header rebuild reads them.
        for (peer, peer_policies) in &policies {
            let named = hub_viewbase::retired_incarnations(account_id, *peer, peer_policies);
            if named.is_empty() {
                continue;
            }
            let held = store
                .relationships()
                .retired_incarnations(account_id, *peer)
                .map_err(|error| {
                    super::RebuildAccountViewError::Prepare(Box::new(
                        AccountViewPublicationError::Relationship(error),
                    ))
                })?;
            let missing: Vec<_> = named.difference(&held).copied().collect();
            if !missing.is_empty() {
                retiring.push((*peer, missing));
            }
        }
    }
    for peer_account in rebuild {
        let expected_mark = dirty.get(&peer_account).copied();
        let Some(peer_evidence) = store
            .account_views()
            .load_peer_evidence_in_read(account_id, peer_account)
            .map_err(|error| {
                super::RebuildAccountViewError::Prepare(Box::new(
                    AccountViewPublicationError::Store(error),
                ))
            })?
        else {
            if expected_mark.is_some() {
                // A pair forgotten or retired and deleted leaves the peer unrelated, and its
                // block (a private policy, never part of the pair) still stands: the index row
                // follows the policies alone, as for any account blocked with no relationship.
                // A peer-only refresh never reconciles unrelated blocks, so writing `None` here
                // would lift the block until the next header rebuild (Cross-machine #6).
                let (block, intervals) = super::unrelated_block(
                    account_id,
                    peer_account,
                    policies.get(&peer_account).map_or(&[][..], Vec::as_slice),
                )?;
                rows.push(RefreshedPeerRow {
                    peer_account,
                    expected_mark,
                    row: None,
                    block,
                    intervals,
                });
            }
            continue;
        };
        let contexts = super::build_peer_contexts_without_retaining(
            store,
            account_id,
            std::slice::from_ref(&peer_evidence.peer_governance),
        )?;
        let reduction = reduce_peer(
            store,
            &part,
            peer_account,
            &peer_evidence,
            policies.get(&peer_account).map_or(&[][..], Vec::as_slice),
            &contexts,
        )?;
        rows.push(RefreshedPeerRow {
            peer_account,
            expected_mark,
            row: Some(reduction.row),
            block: reduction.block,
            intervals: reduction.intervals,
        });
    }
    let mut unrelated_blocks = BTreeMap::new();
    let mut unrelated_intervals = BTreeMap::new();
    if header_missing {
        for peer_account in blocked_policy_peers(account_id, &accepted) {
            if reserved.contains(&peer_account) {
                continue;
            }
            let (block, intervals) = super::unrelated_block(
                account_id,
                peer_account,
                policies.get(&peer_account).map_or(&[][..], Vec::as_slice),
            )?;
            if !intervals.is_empty() {
                unrelated_intervals.insert(peer_account, intervals);
            }
            if let Some(block) = block {
                unrelated_blocks.insert(peer_account, block);
            }
        }
    }
    Ok(PreparedRefresh {
        header_missing,
        part,
        rows,
        retiring,
        unrelated_blocks,
        unrelated_intervals,
        reserved,
    })
}

/// M19 3.4, SW-23: the account's current view for a reader that must not wait for a
/// relationship publication in flight: the published header and rows, with the rows of every
/// peer that moved since reduced again, as the refresh would publish them. Nothing is
/// published, and the whole account is never folded: the pairs that did not move keep their
/// published rows.
pub(crate) fn read_account_view_unpublished(
    app: &crate::HubApp,
    account_id: AccountId,
) -> Result<hub_store::CurrentAccountView, super::RebuildAccountViewError> {
    let store = app.store();
    let snapshot = store.account_views().refresh_state(account_id)?;
    if snapshot.header.is_some()
        && snapshot.dirty.is_empty()
        && let Some(view) = store.account_views().current_view(account_id)?
    {
        return Ok(view);
    }
    let prepared = prepare_refresh(app, account_id, &snapshot)?;
    let header = snapshot
        .header
        .clone()
        .unwrap_or_else(|| prepared.part.header.clone());
    let mut peers = (*snapshot.peers).clone();
    for refreshed in prepared.rows {
        match refreshed.row {
            Some(row) => {
                peers.insert(refreshed.peer_account, Arc::new(row));
            }
            None => {
                peers.remove(&refreshed.peer_account);
            }
        }
    }
    Ok(hub_store::CurrentAccountView::unpublished(
        snapshot.state.clone(),
        Arc::new(header),
        Arc::new(peers),
    ))
}

/// P-2: the ordinary refresh. It reads the header and dirty marks, reduces only the peers the
/// account part says moved, and publishes their rows with per-peer compare-and-swap. A friend
/// request costs one peer row and the account core; a profile edit costs the header alone.
///
/// SW-23: a relationship publication in flight holds its gate until it publishes its own view;
/// an ordinary refresh refuses meanwhile, exactly as the whole-view rebuild does, so no friend
/// decision reads or publishes a view that races it. Only the publication itself refreshes
/// under its own gate (`gate` is [`super::PublicationGate::OwnPublication`]).
pub(super) fn refresh_account_view(
    app: &crate::HubApp,
    account_id: AccountId,
    gate: super::PublicationGate,
) -> Result<Option<Arc<hub_store::CurrentAccountView>>, super::RebuildAccountViewError> {
    let store = app.store();
    let within_own_publication = gate == super::PublicationGate::OwnPublication;
    for _ in 0..super::VIEW_PUBLICATION_ATTEMPTS {
        if !within_own_publication
            && store
                .account_views()
                .publication_in_flight(account_id)
                .map_err(hub_store::AccountViewCheckpointStoreError::from)?
        {
            return Err(super::RebuildAccountViewError::Prepare(Box::new(
                AccountViewPublicationError::Store(
                    hub_store::AccountViewEvidenceStoreError::PublicationInFlight,
                ),
            )));
        }
        let snapshot = store.account_views().refresh_state(account_id)?;
        if snapshot.header.is_some() && snapshot.dirty.is_empty() {
            return Ok(store
                .account_views()
                .current_view(account_id)?
                .map(Arc::new));
        }
        let PreparedRefresh {
            header_missing,
            part,
            rows,
            retiring,
            unrelated_blocks,
            unrelated_intervals,
            reserved,
        } = prepare_refresh(app, account_id, &snapshot)?;
        if header_missing {
            // The header carries the profile this refresh publishes; the banner of that profile
            // is kept beside it as a whole-view publication keeps it.
            app.remember_profile_facts(&part.base);
        }
        let write = AccountViewRefreshWrite {
            header: header_missing.then(|| part.header.clone()),
            header_account_touch: snapshot.state.account_touch,
            peers: rows,
            unrelated_blocks,
            unrelated_intervals,
            reserved_peers: reserved,
            within_own_publication,
        };
        let Some(outcome) = store
            .account_views()
            .publish_refreshed_rows(account_id, &write)?
        else {
            continue;
        };
        // The contexts of every peer the committed row set still holds stay; a peer a
        // publication removed loses its context in the same pass.
        let mut present = snapshot.peers.keys().copied().collect::<BTreeSet<_>>();
        for (peer, row) in &outcome.peers {
            if row.is_some() {
                present.insert(*peer);
            } else {
                present.remove(peer);
            }
        }
        store
            .account_views()
            .retain_peer_contexts(account_id, &present);
        store
            .account_views()
            .retain_pair_views(account_id, &present);
        let header_patch = match &outcome.header {
            Some(header) => hub_store::HeaderPatch::Replaced(Arc::new(header.clone())),
            None => hub_store::HeaderPatch::Unchanged,
        };
        let changed_peers = outcome
            .peers
            .iter()
            .map(|(peer, _)| *peer)
            .collect::<Vec<_>>();
        store.account_view_fold().patch(
            account_id,
            outcome.state,
            header_patch,
            outcome
                .peers
                .into_iter()
                .map(|(peer, row)| (peer, row.map(Arc::new)))
                .collect(),
        );
        app.report_view_rows_change(
            account_id,
            AccountViewRowsChange::from_parts(outcome.header.is_some(), changed_peers),
        );
        if outcome.rows_published != write.peers.len() {
            continue;
        }
        if !retiring.is_empty() {
            // L11: a sibling's RETIRE folds into this device's retired set, which deletes the
            // retired incarnations' records (and a pair left with none), then the view reads
            // the store again.
            for (peer_account, incarnations) in retiring {
                if let Err(error) = store.relationships().retire_incarnations(
                    account_id,
                    peer_account,
                    &incarnations,
                ) {
                    tracing::warn!(
                        ?error,
                        peer = ?peer_account,
                        "account view: a sibling's retirement was not folded"
                    );
                }
            }
            continue;
        }
        #[cfg(test)]
        super::assert_rows_match_oracle(store, account_id);
        return Ok(store
            .account_views()
            .current_view(account_id)?
            .map(Arc::new));
    }
    Err(super::RebuildAccountViewError::Store(
        hub_store::AccountViewCheckpointStoreError::CandidateChanged,
    ))
}
