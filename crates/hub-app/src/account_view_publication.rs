use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::{Arc, PoisonError},
};

use hub_core::{
    account_view::{
        AccountDocumentFrontier, AccountDocumentFrontiers, AccountEvidenceFrontier,
        AccountGovernanceHeads, AccountPeerGovernanceFrontiers,
    },
    bounded::BoundedVec,
    codec::{decode_canonical_body, encode_canonical_body},
    document::RelationshipDocumentIdBody,
    domain::ProfileBannerKey,
    governance::SignedOp,
    ids::{AccountId, OperationId, PacketId},
    peer_governance::{
        PeerGovernanceEvidenceSetHashBody, PeerGovernanceFrontier,
        derive_peer_governance_evidence_set_hash,
    },
    relationship::SignedRelationshipEvent,
    relationship_publication::{RelationshipDocumentRecord, RelationshipDocumentRecordKind},
    relationship_smt::RelationshipLaneFreezeOpening,
    relationship_store::{
        RelationshipPeerSafetyGate, RelationshipQuarantineEntry, RelationshipQuarantineFrontier,
        RelationshipQuarantineSetHashBody, derive_relationship_quarantine_set_hash,
    },
    wire::{ContactState, SyncDocumentDescriptorKind, WireVersion},
};
use hub_store::{
    AccountViewCheckpointStoreError, AccountViewDocumentEvidence, AccountViewEvidenceStoreError,
    AccountViewPeerGovernanceEvidence, Store, UntrustedAccountViewEvidence,
};
use hub_viewbase::{
    AccountReducerInput, AccountRelationshipView, AccountViewBuildError, AppliedAccountCheckpoint,
    CompleteGovernance, CompleteGovernanceError, DocumentCatalog, DocumentCatalogError,
    ExternalContactEvidenceCatalog, ManifestCatalog, ManifestCatalogError,
    PrivateRelationshipPolicyInput, RelationshipDirectionInput, RelationshipDirectionQuarantine,
    RelationshipDocument, RelationshipDocumentError, RelationshipLaneInput,
    RelationshipLaneQuarantine, RelationshipLaneReduction, RelationshipLaneSelector,
    RelationshipPairInput, SourceReduceError, SourceReduction, ValidatedAccountViewCheckpoint,
    blocked_policy_peers, build_account_view, prepare_account_view_checkpoint,
    project_account_relationship, reduce_account, reduce_private_relationship_policies,
    reduce_relationship_direction, reduce_relationship_lane, reduce_relationship_pair,
    validate_complete_governance,
};

use hub_viewbase::{
    VerifiedSignatures,
    account_document::extract_saved_account_document_with_catalog,
    checkpoint::{RotatingCheckpointDocument, reduce_account_sources_with_rotation},
    reducer::reduce_account_with_rotation,
};

use crate::HubApp;
use crate::sync::{AccountDocumentDescriptor, DocumentError, DocumentLimits, SignedOpDocument};

pub(crate) struct PreparedAccountViewPublication {
    pub(crate) evidence: UntrustedAccountViewEvidence,
    pub(crate) checkpoint: Arc<ValidatedAccountViewCheckpoint>,
    pub(crate) base: hub_viewbase::AccountReduction,
    pub(crate) relationships: Vec<AccountRelationshipView>,
    /// The account's source chains as the view reduced them, and the account checkpoint they
    /// reduced under (P-ACCOUNT-LOG AL5).
    pub(crate) sources: Vec<SourceReduction>,
    pub(crate) applied_checkpoint: Option<AppliedAccountCheckpoint>,
    #[cfg(test)]
    pub(crate) used_cached_authority: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum PrepareAcceptedArtifactIngressError {
    #[error(transparent)]
    Store(Box<hub_store::PreparedAcceptedArtifactIngressError>),
    #[error(transparent)]
    Evidence(#[from] AccountViewEvidenceStoreError),
    #[error(transparent)]
    Publication(Box<AccountViewPublicationError>),
}

impl From<hub_store::PreparedAcceptedArtifactIngressError> for PrepareAcceptedArtifactIngressError {
    fn from(error: hub_store::PreparedAcceptedArtifactIngressError) -> Self {
        Self::Store(Box::new(error))
    }
}

impl From<AccountViewPublicationError> for PrepareAcceptedArtifactIngressError {
    fn from(error: AccountViewPublicationError) -> Self {
        Self::Publication(Box::new(error))
    }
}

/// C25: per account, its last published view's profile operation and that profile's banner.
pub(crate) type ProfileBanners = BTreeMap<AccountId, (OperationId, Option<ProfileBannerKey>)>;

impl HubApp {
    pub(crate) fn prepare_accepted_artifact_ingress(
        &self,
        authority: hub_store::PreparedArtifactAuthorityIngress,
        local_account: AccountId,
        peer_account: AccountId,
    ) -> Result<hub_store::PreparedAcceptedArtifactIngress, PrepareAcceptedArtifactIngressError>
    {
        if authority.peer_delta().is_none() {
            return Ok(self
                .store()
                .account_views()
                .prepare_current_accepted_artifact_ingress(
                    authority,
                    local_account,
                    peer_account,
                )?);
        }
        let projected_peer = authority.projected_peer_governance_evidence();
        let evidence = self
            .store()
            .account_views()
            .load_checkpoint_candidate(local_account)?
            .with_projected_peer_governance(projected_peer)?;
        let prepared = prepare_account_view_from_evidence(self.store(), evidence, false, None)?;
        let PreparedAccountViewPublication {
            evidence,
            checkpoint,
            ..
        } = prepared;
        self.store()
            .account_views()
            .prepare_projected_accepted_artifact_ingress(
                authority,
                evidence,
                &checkpoint,
                peer_account,
            )
            .map_err(Into::into)
    }

    pub fn rebuild_account_view(
        &self,
        account_id: AccountId,
    ) -> Result<hub_core::account_view::AccountViewCheckpoint, RebuildAccountViewError> {
        Ok(self
            .rebuild_account_view_preparation(account_id)?
            .checkpoint
            .checkpoint()
            .clone())
    }

    /// Return the same rebuilt/published preparation for snapshot-bound authoring.
    pub(crate) fn rebuild_account_view_preparation(
        &self,
        account_id: AccountId,
    ) -> Result<PreparedAccountViewPublication, RebuildAccountViewError> {
        let prepared = self.prepare_rebuilt_account_view(account_id)?;
        run_rebuilt_view_pre_publish_hook(self, account_id);
        self.publish_rebuilt_account_view(prepared)
    }

    /// Plan slice S47: `account_id`'s view as it stands now -- the stored
    /// checkpoint while it matches the current evidence, else one rebuilt and
    /// published here. Evidence moves without a rebuild whenever a peer's
    /// governance is stored, as every Space session's handshake does, so a
    /// reader that presents the account -- its projection, its contacts, its
    /// own profile -- reads it through this rather than through the stored
    /// checkpoint alone. Concurrent readers of a stale view share one
    /// rebuild: each waits behind the account's gate, and every one after the
    /// first finds the view the first published.
    pub(crate) fn current_account_view(
        &self,
        account_id: AccountId,
    ) -> Result<hub_core::account_view::AccountViewCheckpoint, RebuildAccountViewError> {
        if let Some(checkpoint) = self
            .store()
            .account_views()
            .load_current_checkpoint(account_id)?
        {
            return Ok(checkpoint);
        }
        // R-DESK-1: waiting for another reader's rebuild, and rebuilding, block
        // on the store; from async code they run without holding a worker.
        crate::run_store_work(|| -> Result<_, RebuildAccountViewError> {
            let gate = Arc::clone(
                self.account_view_refreshes
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .entry(account_id)
                    .or_default(),
            );
            let _refreshing = gate.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(checkpoint) = self
                .store()
                .account_views()
                .load_current_checkpoint(account_id)?
            {
                return Ok(checkpoint);
            }
            #[cfg(test)]
            self.account_view_refresh_count
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            self.rebuild_account_view(account_id)
        })
    }

    /// P-NO-CAPS D2: the block of `peer_account` standing for `account_id`, from the block
    /// index its last published view wrote. A reader that must see the current blocks reads
    /// [`Self::current_account_view`] first.
    pub(crate) fn account_block(
        &self,
        account_id: AccountId,
        peer_account: AccountId,
    ) -> Result<Option<OperationId>, RebuildAccountViewError> {
        self.store()
            .account_block(account_id, peer_account)
            .map_err(|error| AccountViewCheckpointStoreError::from(error).into())
    }

    /// Test-only: how many rebuilds [`Self::current_account_view`] ran.
    #[cfg(test)]
    pub(crate) fn account_view_refreshes_for_test(&self) -> u64 {
        self.account_view_refresh_count
            .load(std::sync::atomic::Ordering::Acquire)
    }

    pub(crate) fn rebuild_account_reduction(
        &self,
        account_id: AccountId,
    ) -> Result<hub_viewbase::AccountReduction, RebuildAccountViewError> {
        let prepared = self.prepare_rebuilt_account_view(account_id)?;
        Ok(self.publish_rebuilt_account_view(prepared)?.base)
    }

    /// Publishes a rebuilt checkpoint and returns its preparation.
    fn publish_rebuilt_account_view(
        &self,
        mut prepared: PreparedAccountViewPublication,
    ) -> Result<PreparedAccountViewPublication, RebuildAccountViewError> {
        let receipt = self
            .store()
            .account_views()
            .publish_rebuilt_checkpoint_with_receipt(&prepared.evidence, &prepared.checkpoint)?;
        self.remember_network_route_projection(Arc::clone(&prepared.checkpoint), receipt);
        // Derived CF2-lite flags follow a successful trusted publication. At
        // most 64 rows are examined, with a persistent in-process cursor. A
        // changed batch invalidates that publication, so refresh once without
        // recursively running another maintenance batch.
        let reservations = prepared.evidence.reservations();
        let account = prepared.evidence.account_id();
        let after = self.action_slots.retirement_cursor(account);
        let start = after.map_or(0, |after| {
            reservations.partition_point(|row| row.document_id <= after)
        });
        let end = start.saturating_add(64).min(reservations.len());
        let selected = &reservations[start..end];
        let next_cursor = if end < reservations.len() {
            selected.last().map(|row| row.document_id)
        } else {
            None
        };
        let peers = selected
            .iter()
            .filter(|row| {
                row.retired
                    != prepared
                        .checkpoint
                        .retirements()
                        .contains_key(&row.descriptor.peer_account)
            })
            .map(|row| row.descriptor.peer_account)
            .collect::<Vec<_>>();
        if !peers.is_empty() {
            let proofs = self
                .store()
                .relationships()
                .prepare_retirement_batch(&prepared.evidence, &prepared.checkpoint, &peers)
                .map_err(|error| {
                    AccountViewPublicationError::Store(AccountViewEvidenceStoreError::Relationship(
                        error,
                    ))
                })?;
            let outcomes = self
                .store()
                .relationships()
                .apply_retirement_batch(&proofs)
                .map_err(|error| {
                    AccountViewPublicationError::Store(AccountViewEvidenceStoreError::Relationship(
                        error,
                    ))
                })?;
            if outcomes.iter().any(|(_, outcome)| {
                matches!(
                    outcome,
                    hub_store::RelationshipRetirementOutcome::Applied
                        | hub_store::RelationshipRetirementOutcome::Reactivated
                )
            }) {
                prepared = self.prepare_rebuilt_account_view(account)?;
                let receipt = self
                    .store()
                    .account_views()
                    .publish_rebuilt_checkpoint_with_receipt(
                        &prepared.evidence,
                        &prepared.checkpoint,
                    )?;
                self.remember_network_route_projection(Arc::clone(&prepared.checkpoint), receipt);
            }
        }
        self.action_slots
            .set_retirement_cursor(account, next_cursor);
        self.remember_profile_banner(&prepared.base);
        Ok(prepared)
    }

    fn remember_profile_banner(&self, reduction: &hub_viewbase::AccountReduction) {
        let account_id = reduction.snapshot().id_body.account_id;
        let profile = reduction.profile();
        let mut banners = self
            .profile_banners
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match &profile.profile {
            Some(selected) => {
                banners.insert(account_id, (selected.operation_id, profile.banner.clone()));
            }
            None => {
                banners.remove(&account_id);
            }
        }
    }

    /// C25: the banner of `account_id`'s profile operation `operation_id`, which a view the
    /// caller read selected. The stored view keeps its shape without the banner, so the banner of
    /// each published view's profile is kept in memory, and read here; a cold app rebuilds the
    /// view once. `None` when a newer profile replaced that operation: the caller reads the view
    /// again.
    pub(crate) fn profile_banner(
        &self,
        account_id: AccountId,
        operation_id: OperationId,
    ) -> Result<Option<Option<ProfileBannerKey>>, RebuildAccountViewError> {
        if let Some(banner) = self.remembered_profile_banner(account_id, operation_id) {
            return Ok(Some(banner));
        }
        let reduction = self.rebuild_account_reduction(account_id)?;
        let profile = reduction.profile();
        Ok(profile
            .profile
            .as_ref()
            .filter(|selected| selected.operation_id == operation_id)
            .map(|_| profile.banner.clone()))
    }

    fn remembered_profile_banner(
        &self,
        account_id: AccountId,
        operation_id: OperationId,
    ) -> Option<Option<ProfileBannerKey>> {
        self.profile_banners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&account_id)
            .filter(|(selected, _)| *selected == operation_id)
            .map(|(_, banner)| banner.clone())
    }

    pub fn complete_pairing_catch_up(
        &self,
        session_id: hub_core::ids::PairingSessionId,
        account_id: AccountId,
    ) -> Result<hub_core::account_view::AccountViewCheckpoint, RebuildAccountViewError> {
        let prepared = self.prepare_rebuilt_account_view(account_id)?;
        self.complete_prepared_pairing_catch_up(session_id, prepared)
    }

    pub(crate) fn prepare_rebuilt_account_view(
        &self,
        account_id: AccountId,
    ) -> Result<PreparedAccountViewPublication, RebuildAccountViewError> {
        let authority = self.cached_current_authority(account_id)?;
        Ok(prepare_rebuilt_account_view_with_authority(
            self.store(),
            account_id,
            authority.as_deref(),
        )?)
    }

    pub(crate) fn complete_prepared_pairing_catch_up(
        &self,
        session_id: hub_core::ids::PairingSessionId,
        prepared: PreparedAccountViewPublication,
    ) -> Result<hub_core::account_view::AccountViewCheckpoint, RebuildAccountViewError> {
        let checkpoint = prepared.checkpoint.checkpoint().clone();
        let receipt = self
            .store()
            .account_views()
            .publish_pairing_ready_checkpoint_with_receipt(
                session_id,
                &prepared.evidence,
                &prepared.checkpoint,
            )?;
        self.remember_network_route_projection(Arc::clone(&prepared.checkpoint), receipt);
        Ok(checkpoint)
    }
}

#[cfg(test)]
type RebuiltViewPrePublishHook = Box<dyn FnOnce(&HubApp) + Send + 'static>;

#[cfg(test)]
static REBUILT_VIEW_PRE_PUBLISH_HOOKS: std::sync::OnceLock<
    std::sync::Mutex<BTreeMap<AccountId, RebuiltViewPrePublishHook>>,
> = std::sync::OnceLock::new();

#[cfg(test)]
pub(crate) fn set_rebuilt_view_pre_publish_hook(
    account_id: AccountId,
    hook: RebuiltViewPrePublishHook,
) {
    REBUILT_VIEW_PRE_PUBLISH_HOOKS
        .get_or_init(|| std::sync::Mutex::new(BTreeMap::new()))
        .lock()
        .expect("rebuilt view test hook lock")
        .insert(account_id, hook);
}

#[cfg(test)]
fn run_rebuilt_view_pre_publish_hook(app: &HubApp, account_id: AccountId) {
    let hook = REBUILT_VIEW_PRE_PUBLISH_HOOKS
        .get_or_init(|| std::sync::Mutex::new(BTreeMap::new()))
        .lock()
        .expect("rebuilt view test hook lock")
        .remove(&account_id);
    if let Some(hook) = hook {
        hook(app);
    }
}

#[cfg(not(test))]
fn run_rebuilt_view_pre_publish_hook(_app: &HubApp, _account_id: AccountId) {}

pub(crate) fn prepare_account_view_publication(
    store: &Store,
    account_id: AccountId,
    packet_id: PacketId,
) -> Result<PreparedAccountViewPublication, AccountViewPublicationError> {
    let evidence = store
        .account_views()
        .load_publication_candidate(account_id, packet_id)?;
    prepare_account_view_from_evidence(store, evidence, true, None)
}

pub(crate) fn prepare_rebuilt_account_view(
    store: &Store,
    account_id: AccountId,
) -> Result<PreparedAccountViewPublication, AccountViewPublicationError> {
    prepare_rebuilt_account_view_with_authority(store, account_id, None)
}

/// A staging gate forbids ordinary checkpoint publication, but growth admission
/// still needs the complete signed current evidence. This preparation is used
/// only to produce the Store's CAS-bound size proof, never to publish a view.
pub(crate) fn prepare_growth_account_view(
    store: &Store,
    account_id: AccountId,
    peer: Option<AccountId>,
) -> Result<PreparedAccountViewPublication, AccountViewPublicationError> {
    let evidence = store
        .account_views()
        .load_growth_candidate(account_id, peer)?;
    prepare_account_view_from_evidence(store, evidence, false, None)
}

pub(crate) fn prepare_rebuilt_account_view_with_authority(
    store: &Store,
    account_id: AccountId,
    authority: Option<&crate::CurrentManifestAuthority>,
) -> Result<PreparedAccountViewPublication, AccountViewPublicationError> {
    let evidence = store
        .account_views()
        .load_checkpoint_candidate(account_id)?;
    let authority = match authority {
        Some(authority) => {
            let durable_frontier = store.governance().persisted_frontier_token(account_id)?;
            (authority.governance().reduction().governance_heads == durable_frontier)
                .then_some(authority)
        }
        None => None,
    };
    prepare_account_view_from_evidence(store, evidence, false, authority)
}

pub(crate) fn prepare_checkpoint_candidate_with_peer_governance(
    store: &Store,
    account_id: AccountId,
) -> Result<Option<PreparedAccountViewPublication>, AccountViewPublicationError> {
    let evidence = store
        .account_views()
        .load_checkpoint_candidate(account_id)?;
    if evidence.peer_governance().is_empty() {
        return Ok(None);
    }
    prepare_account_view_from_evidence(store, evidence, false, None).map(Some)
}

fn prepare_account_view_from_evidence(
    store: &Store,
    evidence: UntrustedAccountViewEvidence,
    finalize_publication: bool,
    cached_authority: Option<&crate::CurrentManifestAuthority>,
) -> Result<PreparedAccountViewPublication, AccountViewPublicationError> {
    prepare_account_view_from_evidence_with_rotation(
        store,
        evidence,
        finalize_publication,
        cached_authority,
        false,
    )
}

/// Consumer preparation only. This is intentionally not wired into startup, sync,
/// rebuild or authoring: those paths must keep generation-one admission until
/// durable origins, staged ingress and recovery have passed their activation gates.
#[allow(dead_code)]
pub(crate) fn prepare_rotating_account_view_candidate(
    store: &Store,
    account_id: AccountId,
) -> Result<PreparedAccountViewPublication, AccountViewPublicationError> {
    let evidence = store
        .account_views()
        .load_checkpoint_candidate(account_id)?;
    prepare_account_view_from_evidence_with_rotation(store, evidence, false, None, true)
}

fn prepare_account_view_from_evidence_with_rotation(
    store: &Store,
    evidence: UntrustedAccountViewEvidence,
    finalize_publication: bool,
    cached_authority: Option<&crate::CurrentManifestAuthority>,
    allow_rotation: bool,
) -> Result<PreparedAccountViewPublication, AccountViewPublicationError> {
    let account_id = evidence.account_id();
    let cached_authority = cached_authority.filter(|authority| {
        authority.manifest().id_body.account_id == account_id
            && authority.governance().reduction().governance_heads == evidence.governance_frontier()
            && crate::canonical_governance_set_matches(
                authority.operations(),
                evidence.governance(),
            )
    });
    #[cfg(test)]
    let used_cached_authority = cached_authority.is_some();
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
            Some(extend_manifest_catalog(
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
    let (applied_checkpoint, source_reductions, account_documents) = reduce_local_account_evidence(
        store,
        account_id,
        local_governance,
        local_manifests,
        &evidence,
        allow_rotation,
    )?;
    let document_catalog = DocumentCatalog::new(account_id, &account_documents)?;
    let external = ExternalContactEvidenceCatalog::empty();
    let input = AccountReducerInput {
        account_id,
        governance: local_governance,
        sources: &source_reductions,
        documents: &document_catalog,
        external_contacts: &external,
    };
    let base = match applied_checkpoint
        .as_ref()
        .filter(|checkpoint| checkpoint.core_generation() >= 2)
    {
        Some(checkpoint) => reduce_account_with_rotation(input, checkpoint)?,
        None => reduce_account(input)?,
    };
    let accepted_source_operations = source_reductions
        .iter()
        .flat_map(SourceReduction::accepted)
        .collect::<Vec<_>>();
    let peer_contexts = build_peer_contexts(evidence.peer_governance())?;
    let (relationships, unrelated_blocks) = reduce_relationships(
        account_id,
        &evidence,
        local_governance,
        local_manifests,
        &peer_contexts,
        &accepted_source_operations,
    )?;
    let built = build_account_view(&base, &relationships, evidence.evidence_token())?;
    let frontier = build_evidence_frontier(
        &evidence,
        built.snapshot().id_body.source_heads.clone(),
        finalize_publication,
    )?;
    let checkpoint = prepare_account_view_checkpoint(&built, frontier, unrelated_blocks)?;
    Ok(PreparedAccountViewPublication {
        evidence,
        checkpoint: Arc::new(checkpoint),
        base,
        relationships,
        sources: source_reductions,
        applied_checkpoint,
        #[cfg(test)]
        used_cached_authority,
    })
}

fn reduce_local_account_evidence(
    store: &Store,
    account_id: AccountId,
    governance: &CompleteGovernance,
    manifests: &ManifestCatalog,
    evidence: &UntrustedAccountViewEvidence,
    allow_rotation: bool,
) -> Result<
    (
        Option<AppliedAccountCheckpoint>,
        Vec<SourceReduction>,
        Vec<hub_core::governance::DocumentIdBody>,
    ),
    AccountViewPublicationError,
> {
    let mut operations_by_selector =
        BTreeMap::<(hub_core::ids::DeviceId, u32), Vec<SignedOp>>::new();
    let mut canonical = HashSet::new();
    for source in evidence.sources() {
        let selector = (source.selector.device_id, source.selector.device_generation);
        for operation in &source.operations {
            canonical.insert(encode_canonical_body(operation)?);
            operations_by_selector
                .entry(selector)
                .or_default()
                .push(operation.clone());
        }
    }
    // Union live documents and retained descriptor-only origins in the same
    // revision/CAS snapshot before extracting a carried container. Original
    // signed operations and verified provenance remain mandatory.
    let mut descriptors = if allow_rotation {
        evidence.origin_descriptors().to_vec()
    } else {
        // Retained history must never consume the legacy live-catalog budget.
        Vec::new()
    };
    for document in evidence.documents().iter().filter(|document| {
        document.descriptor.descriptor_kind == SyncDocumentDescriptorKind::ACCOUNT
    }) {
        let body = document
            .descriptor
            .account
            .clone()
            .ok_or(AccountViewPublicationError::EvidenceMismatch)?;
        AccountDocumentDescriptor::new(account_id, body.clone())?;
        descriptors.push(body);
    }
    // Live rows and retained origins may name the same original document. Validate
    // each descriptor before deduplicating; metadata alone never accepts an op.
    let mut unique = BTreeMap::new();
    for body in descriptors {
        let descriptor = AccountDocumentDescriptor::new(account_id, body.clone())?;
        if let Some(previous) = unique.insert(descriptor.document_id, body.clone())
            && previous != body
        {
            return Err(AccountViewPublicationError::EvidenceMismatch);
        }
    }
    let mut descriptors: Vec<_> = unique.into_values().collect();
    let catalog = DocumentCatalog::new(account_id, &descriptors)?;
    let mut rotations = BTreeMap::new();
    for document in evidence.documents().iter().filter(|document| {
        document.descriptor.descriptor_kind == SyncDocumentDescriptorKind::ACCOUNT
    }) {
        let body = document
            .descriptor
            .account
            .clone()
            .ok_or(AccountViewPublicationError::EvidenceMismatch)?;
        let descriptor = AccountDocumentDescriptor::new(account_id, body.clone())?;
        let (extracted, heads) = if allow_rotation {
            extract_saved_account_document_with_catalog(
                &descriptor,
                &document.bytes,
                DocumentLimits::production(),
                &catalog,
            )?
        } else {
            SignedOpDocument::extract_saved(
                descriptor.clone(),
                &document.bytes,
                DocumentLimits::production(),
            )?
        };
        if heads != document.heads {
            return Err(AccountViewPublicationError::EvidenceMismatch);
        }
        if allow_rotation
            && body.document_kind == hub_core::wire::DocumentKind::ACCOUNT_CORE
            && body.generation >= 2
        {
            let provenance =
                RotatingCheckpointDocument::from_extracted(&descriptor, &catalog, &extracted)
                    .ok_or(AccountViewPublicationError::EvidenceMismatch)?;
            if rotations.insert(body.generation, provenance).is_some() {
                return Err(AccountViewPublicationError::EvidenceMismatch);
            }
        }
        for operation in extracted.operations {
            if !canonical.insert(encode_canonical_body(&operation)?) {
                continue;
            }
            let body = &operation.unsigned.id_body;
            operations_by_selector
                .entry((body.author_device_id, body.author_device_generation))
                .or_default()
                .push(operation);
        }
    }
    descriptors.sort_by_key(|body| {
        hub_core::governance::derive_document_id(body)
            .expect("validated account document descriptor derives")
    });
    // Every chain reduces under the account's winning checkpoint, which links a covered
    // selector over its pruned activity operations (P-ACCOUNT-LOG AL5).
    let reduced = if rotations.is_empty() {
        crate::rebuild::reduce_account_sources_once_verified(
            store,
            account_id,
            governance,
            &operations_by_selector,
            manifests,
        )
    } else {
        // The rotation consumer verifies original signatures and source acceptance;
        // extraction alone is never authority for carried records.
        reduce_account_sources_with_rotation(
            account_id,
            governance,
            &operations_by_selector,
            manifests,
            &VerifiedSignatures::default(),
            &catalog,
            &rotations,
        )
    };
    if !rotations.is_empty()
        && reduced
            .checkpoint()
            .is_none_or(|checkpoint| checkpoint.core_generation() < 2)
    {
        // An incomplete/invalid higher-generation checkpoint cannot silently fall
        // back to the legacy fold and publish a guessed account state.
        return Err(AccountViewPublicationError::EvidenceMismatch);
    }
    let (applied, by_selector) = reduced.into_parts();
    let mut reductions = Vec::with_capacity(by_selector.len());
    for reduction in by_selector.into_values() {
        reductions.push(reduction?);
    }
    Ok((applied, reductions, descriptors))
}

struct PeerContext {
    governance: CompleteGovernance,
    manifests: ManifestCatalog,
}

fn build_peer_contexts(
    peers: &[AccountViewPeerGovernanceEvidence],
) -> Result<BTreeMap<AccountId, PeerContext>, AccountViewPublicationError> {
    let mut contexts = BTreeMap::new();
    for peer in peers.iter().filter(|peer| peer.frontier.is_some()) {
        let governance = validate_complete_governance(peer.peer_account, &peer.operations)?;
        let current = governance
            .reduction()
            .manifest
            .clone()
            .map_err(hub_viewbase::AccountReduceError::from)?;
        let mut manifests = ManifestCatalog::new();
        manifests.seed_from_complete_governance(&current, &peer.operations, &governance)?;
        let anchor = manifests.trusted_manifest_anchor(current.manifest_id)?;
        let known_operations = peer
            .operations
            .iter()
            .map(|operation| operation.unsigned.governance_op_id)
            .collect::<BTreeSet<_>>();
        for manifest in &peer.manifests {
            if manifest.id_body.account_id != peer.peer_account {
                return Err(AccountViewPublicationError::EvidenceMismatch);
            }
        }
        manifests.validate_and_insert_from_trusted_anchor_batch(
            peer.manifests.iter().filter(|manifest| {
                let available = manifest
                    .id_body
                    .governance_heads
                    .as_slice()
                    .iter()
                    .all(|head| known_operations.contains(head));
                if !available {
                    tracing::warn!(
                        peer = ?peer.peer_account,
                        manifest = ?manifest.manifest_id,
                        "account view: peer manifest awaits governance refresh"
                    );
                }
                available && manifest.manifest_id != current.manifest_id
            }),
            &anchor,
        )?;
        contexts.insert(
            peer.peer_account,
            PeerContext {
                governance,
                manifests,
            },
        );
    }
    Ok(contexts)
}

fn build_manifest_catalog(
    account_id: AccountId,
    governance: &CompleteGovernance,
    operations: &[hub_core::governance::RootGovernanceEnvelope],
    persisted: &[hub_core::manifest::DeviceManifest],
) -> Result<ManifestCatalog, AccountViewPublicationError> {
    let current = governance
        .reduction()
        .manifest
        .clone()
        .map_err(hub_viewbase::AccountReduceError::from)?;
    let mut catalog = ManifestCatalog::new();
    catalog.seed_from_complete_governance(&current, operations, governance)?;
    extend_manifest_catalog(account_id, catalog, current.manifest_id, persisted)
}

fn extend_manifest_catalog(
    account_id: AccountId,
    mut catalog: ManifestCatalog,
    current_manifest_id: hub_core::ids::ManifestId,
    persisted: &[hub_core::manifest::DeviceManifest],
) -> Result<ManifestCatalog, AccountViewPublicationError> {
    let anchor = catalog.trusted_manifest_anchor(current_manifest_id)?;
    for manifest in persisted {
        if manifest.id_body.account_id != account_id {
            return Err(AccountViewPublicationError::EvidenceMismatch);
        }
    }
    catalog.validate_and_insert_from_trusted_anchor_batch(
        persisted
            .iter()
            .filter(|manifest| manifest.manifest_id != current_manifest_id),
        &anchor,
    )?;
    Ok(catalog)
}

pub(crate) fn validate_synced_relationship_records(
    local_account: AccountId,
    descriptor: &RelationshipDocumentIdBody,
    records: &[RelationshipDocumentRecord],
    evidence: &UntrustedAccountViewEvidence,
) -> Result<Vec<RelationshipLaneReduction>, AccountViewPublicationError> {
    if evidence.account_id() != local_account || descriptor.owner_account != local_account {
        return Err(AccountViewPublicationError::SyncedRelationshipDescriptorMismatch);
    }
    let local_governance = validate_complete_governance(local_account, evidence.governance())?;
    if local_governance.reduction().governance_heads != evidence.governance_frontier() {
        return Err(AccountViewPublicationError::SyncedRelationshipGovernanceMismatch);
    }
    let local_manifests = build_manifest_catalog(
        local_account,
        &local_governance,
        evidence.governance(),
        evidence.manifests(),
    )?;
    let peers = build_peer_contexts(evidence.peer_governance())?;
    let grouped = group_relationship_records(descriptor, records)?;
    reduce_relationship_lanes(
        local_account,
        descriptor.peer_account,
        evidence,
        &local_governance,
        &local_manifests,
        &peers,
        grouped,
        MissingPeerAuthority::Reject,
    )
}

struct GroupedRelationshipRecords {
    events: BTreeMap<RelationshipLaneSelector, Vec<SignedRelationshipEvent>>,
    openings: BTreeMap<RelationshipLaneSelector, Vec<RelationshipLaneFreezeOpening>>,
}

fn group_relationship_records(
    descriptor: &RelationshipDocumentIdBody,
    records: &[RelationshipDocumentRecord],
) -> Result<GroupedRelationshipRecords, AccountViewPublicationError> {
    let mut events = BTreeMap::new();
    let mut openings = BTreeMap::new();
    for record in records {
        record
            .validate_for_descriptor(descriptor)
            .map_err(|_| AccountViewPublicationError::EvidenceMismatch)?;
        if record.record_kind == RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
            let event = decode_canonical_body::<SignedRelationshipEvent>(record.value.as_slice())?;
            let body = &event.unsigned.id_body;
            events
                .entry(RelationshipLaneSelector {
                    event_account: body.account_id,
                    peer_account: body.peer_account,
                    device_id: body.author_device_id,
                    device_generation: body.author_device_generation,
                })
                .or_insert_with(Vec::new)
                .push(event);
        } else {
            let opening =
                decode_canonical_body::<RelationshipLaneFreezeOpening>(record.value.as_slice())?;
            let head = &opening.lane_head;
            openings
                .entry(RelationshipLaneSelector {
                    event_account: head.account_id,
                    peer_account: head.peer_account,
                    device_id: head.device_id,
                    device_generation: head.device_generation,
                })
                .or_insert_with(Vec::new)
                .push(opening);
        }
    }
    if openings
        .keys()
        .any(|selector| !events.contains_key(selector))
    {
        return Err(AccountViewPublicationError::EvidenceMismatch);
    }
    Ok(GroupedRelationshipRecords { events, openings })
}

#[derive(Clone, Copy)]
enum MissingPeerAuthority {
    Buffer,
    Reject,
}

#[allow(clippy::too_many_arguments)]
fn reduce_relationship_lanes(
    local_account: AccountId,
    peer_account: AccountId,
    evidence: &UntrustedAccountViewEvidence,
    local_governance: &CompleteGovernance,
    local_manifests: &ManifestCatalog,
    peers: &BTreeMap<AccountId, PeerContext>,
    grouped: GroupedRelationshipRecords,
    missing_peer_authority: MissingPeerAuthority,
) -> Result<Vec<RelationshipLaneReduction>, AccountViewPublicationError> {
    let mut reductions = Vec::new();
    for (selector, lane_events) in grouped.events {
        let (governance, manifests) = if selector.event_account == local_account {
            (local_governance, local_manifests)
        } else {
            let Some(peer) = peers.get(&peer_account) else {
                if matches!(missing_peer_authority, MissingPeerAuthority::Buffer) {
                    continue;
                }
                return Err(AccountViewPublicationError::SyncedRelationshipPeerAuthorityMissing);
            };
            (&peer.governance, &peer.manifests)
        };
        let quarantine = evidence
            .lane_quarantine()
            .iter()
            .find(|row| {
                row.event_account == selector.event_account
                    && row.peer_account == selector.peer_account
                    && row.device_id == selector.device_id
                    && row.device_generation == selector.device_generation
            })
            .map(|row| {
                // SAFETY: candidate rows came from the exclusive store snapshot after full audit.
                unsafe { RelationshipLaneQuarantine::restore_trusted_store_record(row) }
            })
            .transpose()?
            .unwrap_or_default();
        reductions.push(reduce_relationship_lane(RelationshipLaneInput {
            selector,
            governance,
            events: &lane_events,
            freeze_openings: grouped.openings.get(&selector).map_or(&[], Vec::as_slice),
            manifests,
            quarantine,
        })?);
    }
    Ok(reductions)
}

fn reduce_relationships(
    local_account: AccountId,
    evidence: &UntrustedAccountViewEvidence,
    local_governance: &CompleteGovernance,
    local_manifests: &ManifestCatalog,
    peers: &BTreeMap<AccountId, PeerContext>,
    source_operations: &[&hub_viewbase::AcceptedSourceOperation],
) -> Result<
    (
        Vec<AccountRelationshipView>,
        BTreeMap<AccountId, OperationId>,
    ),
    AccountViewPublicationError,
> {
    let documents = evidence
        .documents()
        .iter()
        .filter_map(|document| {
            document
                .descriptor
                .relationship
                .as_ref()
                .map(|descriptor| (descriptor.peer_account, document))
        })
        .collect::<BTreeMap<_, _>>();
    let mut views = Vec::new();
    for reservation in evidence.reservations() {
        let peer_account = reservation.descriptor.peer_account;
        let records = match documents.get(&peer_account) {
            Some(document) => relationship_records(document)?,
            None if !reservation.materialized => Vec::new(),
            None => return Err(AccountViewPublicationError::EvidenceMismatch),
        };
        let grouped = group_relationship_records(&reservation.descriptor, &records)?;
        let reductions = reduce_relationship_lanes(
            local_account,
            peer_account,
            evidence,
            local_governance,
            local_manifests,
            peers,
            grouped,
            MissingPeerAuthority::Buffer,
        )?;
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
            event_account: local_account,
            peer_account,
            lanes: &local_lanes,
            quarantine: direction_quarantine(evidence, local_account, peer_account)?,
        })?;
        let peer_direction = reduce_relationship_direction(RelationshipDirectionInput {
            event_account: peer_account,
            peer_account: local_account,
            lanes: &peer_lanes,
            quarantine: direction_quarantine(evidence, peer_account, local_account)?,
        })?;
        let pair = reduce_relationship_pair(RelationshipPairInput {
            local_account,
            peer_account,
            local_direction: &local_direction,
            peer_direction: &peer_direction,
        })?;
        let policies = reduce_private_relationship_policies(PrivateRelationshipPolicyInput {
            local_account,
            peer_account,
            source_operations,
            public_pair: &pair,
        })?;
        views.push(project_account_relationship(&pair, &policies)?);
    }
    // P-NO-CAPS D2: an account blocked with nothing else between the two -- no request, so
    // no relationship document reserved -- has its pair reduced over no public event. A block
    // that stands goes to the block index, never to the contacts, so no count refuses it and
    // it takes no relationship slot.
    let reserved: BTreeSet<AccountId> = evidence
        .reservations()
        .iter()
        .map(|reservation| reservation.descriptor.peer_account)
        .collect();
    let mut unrelated_blocks = BTreeMap::new();
    for peer_account in blocked_policy_peers(local_account, source_operations) {
        if reserved.contains(&peer_account) {
            continue;
        }
        let local_direction = reduce_relationship_direction(RelationshipDirectionInput {
            event_account: local_account,
            peer_account,
            lanes: &[],
            quarantine: direction_quarantine(evidence, local_account, peer_account)?,
        })?;
        let peer_direction = reduce_relationship_direction(RelationshipDirectionInput {
            event_account: peer_account,
            peer_account: local_account,
            lanes: &[],
            quarantine: direction_quarantine(evidence, peer_account, local_account)?,
        })?;
        let pair = reduce_relationship_pair(RelationshipPairInput {
            local_account,
            peer_account,
            local_direction: &local_direction,
            peer_direction: &peer_direction,
        })?;
        let policies = reduce_private_relationship_policies(PrivateRelationshipPolicyInput {
            local_account,
            peer_account,
            source_operations,
            public_pair: &pair,
        })?;
        let view = project_account_relationship(&pair, &policies)?;
        if let Some(contact) = view.contact() {
            let block = contact
                .private_policy_operation_id
                .filter(|_| contact.state == ContactState::BLOCKED)
                .ok_or(AccountViewPublicationError::EvidenceMismatch)?;
            unrelated_blocks.insert(peer_account, block);
        }
    }
    Ok((views, unrelated_blocks))
}

fn relationship_records(
    document: &AccountViewDocumentEvidence,
) -> Result<
    Vec<hub_core::relationship_publication::RelationshipDocumentRecord>,
    AccountViewPublicationError,
> {
    let descriptor = document
        .descriptor
        .relationship
        .clone()
        .ok_or(AccountViewPublicationError::EvidenceMismatch)?;
    let mut relationship = RelationshipDocument::load(descriptor, &document.bytes)?;
    if relationship.save()?.heads != document.heads {
        return Err(AccountViewPublicationError::EvidenceMismatch);
    }
    Ok(relationship.records()?)
}

fn direction_quarantine(
    evidence: &UntrustedAccountViewEvidence,
    event_account: AccountId,
    peer_account: AccountId,
) -> Result<RelationshipDirectionQuarantine, AccountViewPublicationError> {
    evidence
        .selector_quarantine()
        .iter()
        .find(|row| row.event_account == event_account && row.peer_account == peer_account)
        .map(|row| {
            // SAFETY: candidate rows came from the exclusive store snapshot after full audit.
            unsafe { RelationshipDirectionQuarantine::restore_trusted_store_record(row) }
        })
        .transpose()
        .map(|value| value.unwrap_or_default())
        .map_err(Into::into)
}

fn build_evidence_frontier(
    evidence: &UntrustedAccountViewEvidence,
    source_heads: hub_core::view::TrustedSourceHeads,
    finalize_publication: bool,
) -> Result<AccountEvidenceFrontier, AccountViewPublicationError> {
    let governance_heads = AccountGovernanceHeads::new(evidence.governance_frontier().to_vec())?;
    let documents = evidence
        .documents()
        .iter()
        .map(|document| AccountDocumentFrontier {
            document_id: document.document_id,
            descriptor: document.descriptor.clone(),
            revision: document.revision,
            heads: BoundedVec::new(document.heads.clone())
                .expect("store document head bound fits sync head bound"),
        })
        .collect::<Vec<_>>();
    let peer_governance = evidence
        .peer_governance()
        .iter()
        .map(|peer| {
            peer.frontier.clone().map_or_else(
                || empty_peer_frontier(evidence.account_id(), peer.peer_account),
                Ok,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(AccountEvidenceFrontier {
        version: WireVersion::new(),
        account_id: evidence.account_id(),
        governance_heads,
        source_heads,
        quarantine: if finalize_publication {
            synthetic_quarantine_frontier(evidence)?
        } else {
            evidence.quarantine_frontier().clone()
        },
        documents: AccountDocumentFrontiers::new(documents)?,
        peer_governance: AccountPeerGovernanceFrontiers::new(peer_governance)?,
    })
}

fn empty_peer_frontier(
    local: AccountId,
    peer: AccountId,
) -> Result<PeerGovernanceFrontier, AccountViewPublicationError> {
    let body = PeerGovernanceEvidenceSetHashBody::new(local, peer, Vec::new())?;
    Ok(PeerGovernanceFrontier {
        version: hub_core::wire::WireVersion::new(),
        local_account: local,
        peer_account: peer,
        revision: 0,
        evidence_set_hash: derive_peer_governance_evidence_set_hash(&body)?,
        record_count: 0,
        canonical_bytes: 0,
        refresh_required: true,
    })
}

fn synthetic_quarantine_frontier(
    evidence: &UntrustedAccountViewEvidence,
) -> Result<RelationshipQuarantineFrontier, AccountViewPublicationError> {
    let publication = evidence
        .publication()
        .ok_or(AccountViewPublicationError::EvidenceMismatch)?;
    let mut entries = evidence
        .lane_quarantine()
        .iter()
        .cloned()
        .map(RelationshipQuarantineEntry::lane)
        .collect::<Vec<_>>();
    entries.extend(
        evidence
            .selector_quarantine()
            .iter()
            .cloned()
            .map(RelationshipQuarantineEntry::selector),
    );
    for reservation in evidence.reservations() {
        let decrement = reservation.document_id == publication.document_id;
        let gates = reservation
            .publication_gate_count
            .checked_sub(u32::from(decrement))
            .ok_or(AccountViewPublicationError::EvidenceMismatch)?;
        if gates != 0 || reservation.hold.is_some() {
            let gate = RelationshipPeerSafetyGate::new(
                evidence.account_id(),
                reservation.document_id,
                reservation.descriptor.peer_account,
                gates,
                reservation.hold.clone(),
            )
            .map_err(|_| AccountViewPublicationError::EvidenceMismatch)?;
            entries.push(RelationshipQuarantineEntry::peer_gate(gate));
        }
    }
    let body = RelationshipQuarantineSetHashBody::from_entries(evidence.account_id(), entries)?;
    RelationshipQuarantineFrontier::new(
        evidence.account_id(),
        evidence
            .quarantine_frontier()
            .revision
            .checked_add(1)
            .ok_or(AccountViewPublicationError::EvidenceMismatch)?,
        derive_relationship_quarantine_set_hash(&body)?,
        body.entries
            .as_slice()
            .iter()
            .filter(|entry| entry.lane.is_some())
            .count() as u32,
        body.entries
            .as_slice()
            .iter()
            .filter(|entry| entry.selector.is_some())
            .count() as u32,
        body.entries
            .as_slice()
            .iter()
            .filter(|entry| entry.peer_gate.is_some())
            .count() as u32,
    )
    .map_err(|_| AccountViewPublicationError::EvidenceMismatch)
}

#[derive(Debug, thiserror::Error)]
pub enum AccountViewPublicationError {
    #[error(transparent)]
    Store(#[from] AccountViewEvidenceStoreError),
    #[error(transparent)]
    GovernanceStore(#[from] hub_store::GovernanceStoreError),
    #[error(transparent)]
    Governance(#[from] CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] ManifestCatalogError),
    #[error(transparent)]
    DocumentCatalog(#[from] DocumentCatalogError),
    #[error(transparent)]
    Source(#[from] SourceReduceError),
    #[error(transparent)]
    Account(#[from] hub_viewbase::AccountReduceError),
    #[error(transparent)]
    Document(#[from] DocumentError),
    #[error(transparent)]
    RelationshipDocument(#[from] RelationshipDocumentError),
    #[error(transparent)]
    View(#[from] AccountViewBuildError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error(transparent)]
    PeerGovernance(#[from] hub_core::peer_governance::PeerGovernanceError),
    #[error(transparent)]
    RelationshipStoreShape(#[from] hub_core::relationship_store::RelationshipStoreShapeError),
    #[error(transparent)]
    RelationshipStoreBuild(#[from] hub_core::relationship_store::RelationshipStoreBuildError),
    #[error(transparent)]
    RelationshipPolicy(#[from] hub_core::relationship_policy::RelationshipPolicyError),
    #[error(transparent)]
    Lane(#[from] hub_viewbase::RelationshipLaneReduceError),
    #[error(transparent)]
    Direction(#[from] hub_viewbase::RelationshipDirectionReduceError),
    #[error(transparent)]
    Pair(#[from] hub_viewbase::RelationshipPairReduceError),
    #[error(transparent)]
    Private(#[from] hub_viewbase::PrivateRelationshipPolicyReduceError),
    #[error("account-view evidence cross references mismatch")]
    EvidenceMismatch,
    #[error("synced relationship evidence targets a different account or descriptor owner")]
    SyncedRelationshipDescriptorMismatch,
    #[error("synced relationship evidence governance frontier changed during validation")]
    SyncedRelationshipGovernanceMismatch,
    #[error("synced relationship evidence has no authority for a peer-authored lane")]
    SyncedRelationshipPeerAuthorityMissing,
}

#[derive(Debug, thiserror::Error)]
pub enum RebuildAccountViewError {
    #[error(transparent)]
    Prepare(Box<AccountViewPublicationError>),
    #[error(transparent)]
    Store(#[from] AccountViewCheckpointStoreError),
    #[error(transparent)]
    Authority(#[from] crate::SyncAuthorityStateError),
}

impl From<AccountViewPublicationError> for RebuildAccountViewError {
    fn from(error: AccountViewPublicationError) -> Self {
        Self::Prepare(Box::new(error))
    }
}

/// R-SYNC-4: peer governance persisted for a peer without a relationship -- a Space member, a
/// stranger -- never reaches the account view, so no number of them can make it unreadable.
#[cfg(test)]
mod relationship_peer_scope_tests {
    use hub_core::{
        governance::GovernanceRefs,
        ids::{IrohEndpointId, MailboxInboxId},
    };
    use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};

    use super::*;
    use crate::{AccountInitializationOutcome, InitialVaultProtector};

    /// One past the 512 peers the account view used to read every closure of.
    const NON_RELATIONSHIP_PEERS: usize = 513;

    struct CountingEntropy(u64);

    impl EntropySource for CountingEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            self.0 = self.0.wrapping_add(1);
            let counter = self.0.to_le_bytes();
            for (index, byte) in destination.iter_mut().enumerate() {
                *byte = counter[index % counter.len()] ^ index.to_le_bytes()[0];
            }
            Ok(())
        }
    }

    #[test]
    fn unsupported_rotation_evidence_preserves_good_view_and_reopens() {
        let directory = tempfile::tempdir().unwrap();
        let password = hub_crypto::VaultPassword::new("rotation-admission-test");
        let account_id;
        let good;
        {
            let app = HubApp::open(Some(directory.path())).unwrap();
            let AccountInitializationOutcome::Ready(initialized) = app
                .create_seeded_account_fixture(
                    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
                    InitialVaultProtector::Password(&password),
                ).unwrap()
            else { panic!("generation-one account must activate"); };
            account_id = initialized.identity().account_id();
            good = app.current_account_view(account_id).unwrap();
            // A generation-three document without its accepted checkpoint must not
            // enter live evidence and invalidate an otherwise usable account view.
            let higher =
                hub_viewbase::account_document::AccountDocumentDescriptor::account_core_generation(
                    account_id, 3,
                )
                .unwrap();
            assert!(hub_store::DocumentDescriptor::new(account_id, higher.body).is_err());
            assert_eq!(
                app.store()
                    .account_views()
                    .load_current_checkpoint(account_id)
                    .unwrap(),
                Some(good.clone())
            );
            assert_eq!(app.current_account_view(account_id).unwrap(), good);
            assert_eq!(
                app.rebuild_account_view(account_id).unwrap().snapshot,
                good.snapshot
            );
        }
        let reopened =
            HubApp::open(Some(directory.path())).expect("unsupported rotation must not brick open");
        assert_eq!(
            reopened.current_account_view(account_id).unwrap().snapshot,
            good.snapshot
        );
        assert_eq!(
            reopened.rebuild_account_view(account_id).unwrap().snapshot,
            good.snapshot
        );
    }

    #[test]
    fn account_view_rebuild_survives_513_non_relationship_peer_closures() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let password = hub_crypto::VaultPassword::new("relationship-peer-scope-test");
        let AccountInitializationOutcome::Ready(initialized) = app
            .create_seeded_account_fixture(
                "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
                InitialVaultProtector::Password(&password),
            )
            .unwrap()
        else {
            panic!("fresh store must create account");
        };
        let account_id = initialized.identity().account_id();
        let mut entropy = CountingEntropy(0);
        for _ in 0..NON_RELATIONSHIP_PEERS {
            let root = AccountMnemonic::generate(&mut entropy)
                .unwrap()
                .derive_root_signing_key()
                .unwrap();
            let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
            let authorization = root
                .authorize_device(
                    &device,
                    IrohEndpointId::from_bytes([7; 32]),
                    MailboxInboxId::from_bytes([8; 32]),
                    GovernanceRefs::new(Vec::new()).unwrap(),
                    0,
                )
                .unwrap();
            app.store()
                .peer_governance()
                .merge_verified_closure(account_id, root.account_id(), &[authorization])
                .unwrap();
        }

        let rebuilt = app.rebuild_account_view(account_id).unwrap();
        assert!(rebuilt.frontier.peer_governance.as_slice().is_empty());
        assert!(rebuilt.snapshot.id_body.contacts.as_slice().is_empty());
        assert_eq!(
            app.store()
                .account_views()
                .load_current_checkpoint(account_id)
                .unwrap(),
            Some(rebuilt)
        );
    }
}
