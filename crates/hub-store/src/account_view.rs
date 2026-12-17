use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

mod pair_view_cache;
pub use pair_view_cache::RequestVerdicts;
pub(crate) use pair_view_cache::{PairViewCache, RequestVerdictCache};
mod peer_context_cache;
pub use peer_context_cache::{PeerContextCache, ValidatedPeerContext};
#[cfg(any(test, feature = "test-support"))]
pub use peer_context_cache::{
    record_peer_context_validation_for_test, take_peer_context_validations_for_test,
};

mod fold;
pub use fold::AccountViewFold;
pub use fold::HeaderPatch;
mod current;
pub use current::CurrentAccountView;
pub(crate) mod rows;
#[cfg(any(test, feature = "test-support"))]
pub use rows::take_account_view_bytes_for_test;

#[cfg(any(test, feature = "test-support"))]
thread_local! { static CHECKPOINT_DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
#[cfg(any(test, feature = "test-support"))]
pub fn take_account_checkpoint_decodes_for_test() -> usize {
    CHECKPOINT_DECODES.with(|count| count.replace(0))
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    /// Whole-account evidence loads -- every relationship document, reservation and peer
    /// governance -- this thread ran, for the per-action cost measurements.
    static FULL_EVIDENCE_LOADS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static TEST_CORE_WRITES: std::cell::Cell<Option<(AccountId, usize)>> = const { std::cell::Cell::new(None) };
    static TEST_DIRTY_PEER_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(any(test, feature = "test-support"))]
fn record_dirty_peer_visits_for_test(visits: usize) {
    TEST_DIRTY_PEER_VISITS.set(TEST_DIRTY_PEER_VISITS.get() + visits);
}
/// How many whole-account evidence loads this thread ran since the last call.
#[cfg(any(test, feature = "test-support"))]
pub fn take_full_evidence_loads_for_test() -> usize {
    FULL_EVIDENCE_LOADS.with(|count| count.replace(0))
}

use hub_core::{
    account_view::{
        AccountViewCheckpoint, AccountViewHeader, AccountViewPeerRow, AccountViewState,
    },
    codec::{decode_canonical_body, encode_canonical_body},
    document::{RelationshipDocumentIdBody, SyncDocumentDescriptor},
    governance::{GovernanceEnvelope, SignedOp},
    ids::{AccountId, DeviceId, DocumentId, GovernanceOpId, OperationId, PacketId},
    manifest::DeviceManifest,
    peer_governance::{
        PeerGovernanceEvidenceSetHashBody, PeerGovernanceFrontier,
        derive_peer_governance_evidence_set_hash,
    },
    relationship_publication::{RelationshipPublication, RelationshipPublicationState},
    relationship_store::RelationshipPeerHold,
    sender_authority::ArtifactSubject,
    view::SpaceDirectoryViews,
    wire::{ContactState, SyncDocumentDescriptorKind},
};
use hub_viewbase::{
    AccountDocumentDescriptor, BlockInterval, DocumentCatalog, DocumentLimits, ManifestCatalog,
    ValidatedAccountViewCheckpoint,
    checkpoint::{RotatingCheckpointDocument, reduce_verified_account_sources_with_rotation},
    extract_saved_account_document, validate_complete_governance,
};
use redb::{ReadableDatabase, ReadableTable, WriteTransaction};

use crate::{
    DocumentHead, DocumentStoreError, GovernanceStoreError, ManifestStoreError,
    RelationshipStoreError, SourceHead, SourceSelector, SourceStoreError, Store, StoreError,
    documents, governance, manifest, peer_governance,
    relationship::{keys, reservation},
    schema, source_log,
};

pub(crate) mod prepared_cas;
pub(crate) use prepared_cas::PreparedAccountEvidenceCas;
pub(crate) mod publication_receipt;
pub use publication_receipt::PublishedAccountViewReceipt;

#[cfg(test)]
mod revision_tests;

/// Opaque proof that one exact account-view evidence snapshot and target
/// source head were current when a root revoke ceremony was prepared.
#[derive(Debug, PartialEq, Eq)]
pub struct PreparedRevokeAccountEvidence {
    selector: SourceSelector,
    expected_head: Option<SourceHead>,
    evidence: PreparedAccountEvidenceCas,
    digest: [u8; 32],
    _seal: PreparedRevokeAccountEvidenceSeal,
}

#[derive(Debug, PartialEq, Eq)]
struct PreparedRevokeAccountEvidenceSeal;

impl PreparedRevokeAccountEvidence {
    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.selector.account_id
    }

    #[must_use]
    pub const fn device_id(&self) -> DeviceId {
        self.selector.device_id
    }

    #[must_use]
    pub const fn device_generation(&self) -> u32 {
        self.selector.device_generation
    }

    #[must_use]
    pub const fn expected_head(&self) -> Option<SourceHead> {
        self.expected_head
    }
}

/// Sealed proof that one Accepted contact was present in an account-view
/// checkpoint whose complete persisted evidence was current when prepared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreparedCurrentAcceptedContact {
    local_account: AccountId,
    peer_account: AccountId,
    evidence: PreparedAccountEvidenceCas,
    digest: [u8; 32],
    _seal: PreparedCurrentAcceptedContactSeal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreparedProjectedAcceptedContact {
    local_account: AccountId,
    peer_account: AccountId,
    evidence: PreparedAccountEvidenceCas,
    evidence_token: [u8; 32],
    checkpoint: AccountViewCheckpoint,
    header: AccountViewHeader,
    peers: BTreeMap<AccountId, AccountViewPeerRow>,
    /// P-NO-CAPS D2: the checkpoint's block index, installed beside it.
    blocks: BTreeMap<AccountId, OperationId>,
    /// The checkpoint's block intervals, recorded beside the index.
    block_intervals: BTreeMap<AccountId, Vec<BlockInterval>>,
    projected_peer_frontier: PeerGovernanceFrontier,
    projected_peer_evidence: AccountViewPeerGovernanceEvidence,
    digest: [u8; 32],
    _seal: PreparedProjectedAcceptedContactSeal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PreparedProjectedAcceptedContactSeal;

/// Sealed authority plus account-contact proof for generic accepted packets.
#[derive(Debug)]
pub struct PreparedAcceptedArtifactIngress {
    authority: crate::PreparedArtifactAuthorityIngress,
    contact: PreparedAcceptedArtifactContact,
    digest: [u8; 32],
    _seal: PreparedAcceptedArtifactIngressSeal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PreparedAcceptedArtifactContact {
    Current(Box<PreparedCurrentAcceptedContact>),
    Projected(Box<PreparedProjectedAcceptedContact>),
}

#[derive(Debug)]
struct PreparedAcceptedArtifactIngressSeal;

#[derive(Debug, thiserror::Error)]
pub enum PreparedAcceptedArtifactIngressError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Evidence(#[from] AccountViewEvidenceStoreError),
    #[error(transparent)]
    Checkpoint(#[from] AccountViewCheckpointStoreError),
    #[error("current account-view checkpoint is unavailable")]
    AccountViewUnavailable,
    #[error("peer is not an accepted contact in the current account view")]
    ContactNotAccepted,
    #[error("account-view evidence changed before accepted artifact ingress committed")]
    AccountEvidenceCasChanged,
    #[error("prepared accepted artifact ingress is invalid")]
    InvalidPrepared,
}

store_error_from_redb!(PreparedAcceptedArtifactIngressError);

impl PreparedAcceptedArtifactIngress {
    #[must_use]
    pub const fn authority(&self) -> &crate::PreparedArtifactAuthorityIngress {
        &self.authority
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PreparedCurrentAcceptedContactSeal;

impl PreparedCurrentAcceptedContact {
    pub(crate) const fn digest(&self) -> [u8; 32] {
        self.digest
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountViewSourceChainEvidence {
    pub selector: SourceSelector,
    pub head: SourceHead,
    pub operations: Vec<SignedOp>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountViewDocumentEvidence {
    pub document_id: DocumentId,
    pub descriptor: SyncDocumentDescriptor,
    pub revision: u64,
    pub heads: Vec<DocumentHead>,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountViewPeerGovernanceEvidence {
    pub peer_account: AccountId,
    pub frontier: Option<PeerGovernanceFrontier>,
    pub operations: Vec<GovernanceEnvelope>,
    pub manifests: Vec<DeviceManifest>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountViewRelationshipReservation {
    pub document_id: DocumentId,
    pub descriptor: RelationshipDocumentIdBody,
    pub materialized: bool,
    pub publication_gate_count: u32,
    pub hold: Option<RelationshipPeerHold>,
}

/// P-2: one relationship peer's view evidence, read with four point reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerAccountViewEvidence {
    pub reservation: AccountViewRelationshipReservation,
    pub document: Option<AccountViewDocumentEvidence>,
    pub peer_governance: AccountViewPeerGovernanceEvidence,
}

/// P-2: what a refresh read before deciding what to rebuild.
#[derive(Clone, Debug)]
pub struct AccountViewRefreshState {
    pub state: AccountViewState,
    pub header: Option<AccountViewHeader>,
    pub dirty: Vec<(AccountId, u64)>,
    pub peers: Arc<BTreeMap<AccountId, Arc<AccountViewPeerRow>>>,
}

/// P-2: one peer row a refresh publishes, and the dirty mark it saw when it loaded the evidence.
#[derive(Clone, Debug)]
pub struct RefreshedPeerRow {
    pub peer_account: AccountId,
    pub expected_mark: Option<u64>,
    pub row: Option<AccountViewPeerRow>,
    pub block: Option<OperationId>,
    pub intervals: Vec<BlockInterval>,
}

/// P-2: one CAS-guarded row publication.
#[derive(Clone, Debug)]
pub struct AccountViewRefreshWrite {
    pub header: Option<AccountViewHeader>,
    pub header_account_touch: u64,
    pub peers: Vec<RefreshedPeerRow>,
    pub unrelated_blocks: BTreeMap<AccountId, OperationId>,
    pub unrelated_intervals: BTreeMap<AccountId, Vec<BlockInterval>>,
    pub reserved_peers: std::collections::BTreeSet<AccountId>,
    /// SW-23: `true` only for the refresh a relationship publication runs under its own gate;
    /// every other refresh loses while any publication of the account is in flight.
    pub within_own_publication: bool,
}

/// The rows a committed refresh published, for the in-memory fold.
#[derive(Clone, Debug)]
pub struct AccountViewRefreshOutcome {
    pub state: AccountViewState,
    pub header: Option<AccountViewHeader>,
    pub peers: Vec<(AccountId, Option<AccountViewPeerRow>)>,
    pub rows_published: usize,
}

/// The account-only data Space admission needs at a particular core revision.
pub enum SpaceAdmissionDirectorySource {
    Header(SpaceDirectoryViews),
    Evidence(Box<UntrustedAccountViewEvidence>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UntrustedAccountViewEvidence {
    /// This candidate's identity: its account, the evidence revision it was read at and what
    /// it adds to the stored evidence. The checkpoint validated from it carries it.
    evidence_token: [u8; 32],
    growth_only: bool,
    prepared_cas: Option<prepared_cas::PreparedAccountEvidenceCas>,
    account_id: AccountId,
    /// Rule G (AP-5): the sticky account-core generation this device applied or was seeded with;
    /// one when it has none.
    anchor_generation: u32,
    /// Rule G catch-up (L17): the anchor this device reduces under
    /// ([`hub_viewbase::checkpoint::reduction_anchor`]).
    reduction_anchor: u32,
    publication: Option<RelationshipPublication>,
    governance_frontier: Vec<GovernanceOpId>,
    governance: Vec<GovernanceEnvelope>,
    sources: Vec<AccountViewSourceChainEvidence>,
    manifests: Vec<DeviceManifest>,
    documents: Vec<AccountViewDocumentEvidence>,
    origin_descriptors: Vec<hub_core::governance::DocumentIdBody>,
    peer_governance: Vec<AccountViewPeerGovernanceEvidence>,
    reservations: Vec<AccountViewRelationshipReservation>,
}

impl UntrustedAccountViewEvidence {
    pub fn evidence_token(&self) -> [u8; 32] {
        self.evidence_token
    }
    pub fn account_id(&self) -> AccountId {
        self.account_id
    }
    /// Rule G (AP-5): the sticky account-core generation this device applied or was seeded with.
    pub fn anchor_generation(&self) -> u32 {
        self.anchor_generation
    }
    /// Rule G catch-up (L17): the anchor checkpoints are judged under, which a device that has
    /// not raised its anchor for days raises further ([`hub_viewbase::checkpoint::reduction_anchor`]).
    pub fn reduction_anchor(&self) -> u32 {
        self.reduction_anchor
    }
    pub fn publication(&self) -> Option<&RelationshipPublication> {
        self.publication.as_ref()
    }
    pub fn governance_frontier(&self) -> &[GovernanceOpId] {
        &self.governance_frontier
    }
    pub fn governance(&self) -> &[GovernanceEnvelope] {
        &self.governance
    }
    pub fn sources(&self) -> &[AccountViewSourceChainEvidence] {
        &self.sources
    }
    pub fn manifests(&self) -> &[DeviceManifest] {
        &self.manifests
    }
    pub fn documents(&self) -> &[AccountViewDocumentEvidence] {
        &self.documents
    }
    /// Deterministic retained origins, loaded in this candidate's evidence/CAS snapshot.
    /// These rows carry no signature or acceptance authority.
    pub fn origin_descriptors(&self) -> &[hub_core::governance::DocumentIdBody] {
        &self.origin_descriptors
    }
    pub fn peer_governance(&self) -> &[AccountViewPeerGovernanceEvidence] {
        &self.peer_governance
    }
    pub fn reservations(&self) -> &[AccountViewRelationshipReservation] {
        &self.reservations
    }

    /// Projects one peer's proposed validated closure over complete pre-M2
    /// evidence. The sealed evidence CAS intentionally remains pre-M2.
    pub fn with_projected_peer_governance(
        mut self,
        mut projected: AccountViewPeerGovernanceEvidence,
    ) -> Result<Self, AccountViewEvidenceStoreError> {
        if self.publication.is_some()
            || projected.peer_account == self.account_id
            || projected.frontier.as_ref().is_none_or(|frontier| {
                frontier.local_account != self.account_id
                    || frontier.peer_account != projected.peer_account
            })
        {
            return Err(AccountViewEvidenceStoreError::InvalidCrossEvidence);
        }
        let index = match self
            .peer_governance
            .binary_search_by_key(&projected.peer_account, |peer| peer.peer_account)
        {
            Ok(index) => {
                projected
                    .manifests
                    .extend(std::mem::take(&mut self.peer_governance[index].manifests));
                projected
                    .manifests
                    .sort_by_key(|manifest| manifest.manifest_id);
                projected
                    .manifests
                    .dedup_by_key(|manifest| manifest.manifest_id);
                self.peer_governance[index] = projected;
                index
            }
            Err(index) => {
                self.peer_governance.insert(index, projected);
                index
            }
        };
        validate_cross_evidence(
            self.account_id,
            self.publication.as_ref(),
            &self.documents,
            &self.peer_governance,
            &self.reservations,
            self.growth_only,
        )?;
        self.evidence_token =
            derive_projected_token(self.evidence_token, &self.peer_governance[index])?;
        Ok(self)
    }

    pub(crate) fn into_prepared_projected_accepted_contact(
        mut self,
        validated: &ValidatedAccountViewCheckpoint,
        peer_account: AccountId,
    ) -> Result<PreparedProjectedAcceptedContact, PreparedAcceptedArtifactIngressError> {
        let checkpoint = validated.checkpoint();
        let projected_peer_evidence = self
            .peer_governance
            .binary_search_by_key(&peer_account, |peer| peer.peer_account)
            .ok()
            .and_then(|index| self.peer_governance.get(index))
            .cloned()
            .ok_or(AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
        let projected_peer_frontier = projected_peer_evidence
            .frontier
            .clone()
            .ok_or(AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
        let accepted = checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .binary_search_by_key(&peer_account, |contact| contact.peer_account)
            .ok()
            .is_some_and(|index| {
                checkpoint.snapshot.id_body.contacts.as_slice()[index].state
                    == ContactState::ACCEPTED
            });
        if self.publication.is_some()
            || self.account_id == peer_account
            || projected_peer_frontier.local_account != self.account_id
            || projected_peer_frontier.peer_account != peer_account
            || checkpoint.account_id != self.account_id
            || checkpoint.frontier.account_id != self.account_id
            || validated.evidence_token() != self.evidence_token
            || checkpoint.validate_integrity().is_err()
            || validate_checkpoint_candidate_shape(checkpoint, &self).is_err()
        {
            return Err(AccountViewEvidenceStoreError::InvalidCrossEvidence.into());
        }
        // The packet's authority for the peer is ahead of this device's (none yet, or older),
        // so it is projected; this device's view still decides whether the peer is an
        // accepted contact.
        if !accepted {
            return Err(PreparedAcceptedArtifactIngressError::ContactNotAccepted);
        }
        let local_dep = rows::local_dep(&self.governance_frontier, &self.manifests);
        let (header, rows) = rows::row_set_from_validated(checkpoint, validated, local_dep)?;
        let evidence = self
            .prepared_cas
            .take()
            .ok_or(AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
        let mut prepared = PreparedProjectedAcceptedContact {
            local_account: self.account_id,
            peer_account,
            evidence,
            evidence_token: self.evidence_token,
            checkpoint: checkpoint.clone(),
            header,
            peers: rows,
            blocks: validated.blocks().clone(),
            block_intervals: validated.block_intervals().clone(),
            projected_peer_frontier,
            projected_peer_evidence,
            digest: [0; 32],
            _seal: PreparedProjectedAcceptedContactSeal,
        };
        prepared.digest = derive_prepared_projected_accepted_contact_digest(&prepared)
            .map_err(|_| AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
        Ok(prepared)
    }

    /// Consumes one store-created checkpoint candidate and its opaque validated
    /// reduction into a sealed revoke proof. The target cutoff comes only from
    /// the trusted checkpoint, which includes synchronized account documents
    /// as well as local source rows.
    pub fn into_prepared_revoke_account_evidence(
        mut self,
        validated: &ValidatedAccountViewCheckpoint,
        selector: SourceSelector,
    ) -> Result<PreparedRevokeAccountEvidence, AccountViewEvidenceStoreError> {
        let checkpoint = validated.checkpoint();
        if self.account_id != selector.account_id
            || self.publication.is_some()
            || checkpoint.account_id != self.account_id
            || checkpoint.frontier.account_id != self.account_id
            || checkpoint.snapshot.id_body.account_id != self.account_id
            || validated.evidence_token() != self.evidence_token
        {
            return Err(AccountViewEvidenceStoreError::InvalidCrossEvidence);
        }
        checkpoint
            .validate_integrity()
            .map_err(|_| AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
        validate_checkpoint_candidate_shape(checkpoint, &self)
            .map_err(|_| AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
        let checkpoint_head = checkpoint
            .snapshot
            .id_body
            .source_heads
            .as_slice()
            .iter()
            .find(|head| {
                head.device_id == selector.device_id
                    && head.device_generation == selector.device_generation
            })
            .map(|head| SourceHead {
                source_seq: head.source_seq,
                operation_id: head.operation_id,
            });
        let expected_head = derive_revoke_target_head(&self, selector)?;
        if checkpoint_head != expected_head {
            return Err(AccountViewEvidenceStoreError::InvalidCrossEvidence);
        }
        let evidence = self
            .prepared_cas
            .take()
            .ok_or(AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
        let mut prepared = PreparedRevokeAccountEvidence {
            selector,
            expected_head,
            evidence,
            digest: [0; 32],
            _seal: PreparedRevokeAccountEvidenceSeal,
        };
        prepared.digest = derive_prepared_revoke_account_evidence_digest(&prepared);
        Ok(prepared)
    }

    pub(crate) fn prepared_account_cas(&self) -> Option<&PreparedAccountEvidenceCas> {
        self.prepared_cas.as_ref()
    }
}

fn derive_revoke_target_head(
    evidence: &UntrustedAccountViewEvidence,
    selector: SourceSelector,
) -> Result<Option<SourceHead>, AccountViewEvidenceStoreError> {
    let governance = validate_complete_governance(selector.account_id, evidence.governance())
        .map_err(|_| AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
    if governance.reduction().governance_heads != evidence.governance_frontier() {
        return Err(AccountViewEvidenceStoreError::InvalidCrossEvidence);
    }
    let current = governance
        .reduction()
        .manifest
        .clone()
        .map_err(|_| AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
    let mut manifests = ManifestCatalog::new();
    manifests
        .seed_from_complete_governance(&current, evidence.governance(), &governance)
        .map_err(|_| AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
    let anchor = manifests
        .trusted_manifest_anchor(current.manifest_id)
        .map_err(|_| AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
    if evidence
        .manifests()
        .iter()
        .any(|manifest| manifest.id_body.account_id != selector.account_id)
    {
        return Err(AccountViewEvidenceStoreError::InvalidCrossEvidence);
    }
    manifests
        .insert_store_trusted_batch(
            evidence
                .manifests()
                .iter()
                .filter(|manifest| manifest.manifest_id != current.manifest_id),
            &anchor,
        )
        .map_err(|_| AccountViewEvidenceStoreError::InvalidCrossEvidence)?;

    // Every chain of the account, so the account's checkpoint links the target over its pruned
    // operations (P-ACCOUNT-LOG AL5, AL6).
    let mut chains = BTreeMap::<(DeviceId, u32), Vec<SignedOp>>::new();
    let mut canonical = HashSet::new();
    for source in evidence.sources() {
        for operation in &source.operations {
            let bytes = encode_canonical_body(operation)
                .map_err(|_| AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
            if canonical.insert(bytes) {
                chains
                    .entry((source.selector.device_id, source.selector.device_generation))
                    .or_default()
                    .push(operation.clone());
            }
        }
    }
    let mut descriptors = Vec::new();
    let mut rotations = BTreeMap::new();
    for document in evidence.documents().iter().filter(|document| {
        document.descriptor.descriptor_kind == SyncDocumentDescriptorKind::ACCOUNT
    }) {
        let body = document
            .descriptor
            .account
            .clone()
            .ok_or(AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
        let descriptor = AccountDocumentDescriptor::new(selector.account_id, body.clone())
            .map_err(|_| AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
        let (extracted, heads) = extract_saved_account_document(
            &descriptor,
            &document.bytes,
            DocumentLimits::production(),
        )
        .map_err(|_| AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
        if heads != document.heads {
            return Err(AccountViewEvidenceStoreError::InvalidCrossEvidence);
        }
        // A rotated account core (P-ACCOUNT-LOG AL6) links its covered selectors too.
        if let Some(container) = RotatingCheckpointDocument::from_extracted(&descriptor, &extracted)
        {
            rotations.insert(container.generation(), container);
        }
        descriptors.push(body);
        for operation in extracted.operations {
            let bytes = encode_canonical_body(&operation)
                .map_err(|_| AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
            if canonical.insert(bytes) {
                let body = &operation.unsigned.id_body;
                chains
                    .entry((body.author_device_id, body.author_device_generation))
                    .or_default()
                    .push(operation);
            }
        }
    }
    chains
        .entry((selector.device_id, selector.device_generation))
        .or_default();
    let documents = DocumentCatalog::new(selector.account_id, &descriptors)
        .map_err(|_| AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
    let mut reductions = reduce_verified_account_sources_with_rotation(
        selector.account_id,
        &governance,
        &chains,
        &manifests,
        &documents,
        &rotations,
        evidence.reduction_anchor(),
    )
    .into_parts()
    .1;
    let reduction = reductions
        .remove(&(selector.device_id, selector.device_generation))
        .ok_or(AccountViewEvidenceStoreError::InvalidCrossEvidence)?
        .map_err(|_| AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
    // A covered head stands for the pruned activity operations up to it.
    let covered = reduction.covered().map(|head| SourceHead {
        source_seq: head.source_seq,
        operation_id: head.operation_id,
    });
    Ok(reduction
        .accepted()
        .iter()
        .map(|accepted| {
            let operation = accepted.operation();
            SourceHead {
                source_seq: operation.unsigned.id_body.source_seq,
                operation_id: operation.unsigned.operation_id,
            }
        })
        .chain(covered)
        .max_by_key(|head| (head.source_seq, head.operation_id)))
}

pub struct AccountViewRepository<'store> {
    store: &'store Store,
}

/// One durable read-snapshot for product account and device projection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrentAccountProjectionSource {
    pub view: Option<CurrentAccountView>,
    /// A read-only fold outside the published rows, when no stored view is current.
    pub checkpoint: Option<Arc<AccountViewCheckpoint>>,
    pub governance_frontier: Vec<GovernanceOpId>,
    pub governance_operations: Vec<GovernanceEnvelope>,
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read()?;
    let headers = read.open_table(schema::ACCOUNT_VIEW_HEADER)?;
    for entry in headers.iter()? {
        let (key, value) = entry?;
        let account = account_key(key.value())?;
        let header = decode_canonical_body::<AccountViewHeader>(value.value())
            .map_err(|_| StoreError::Corrupt("account-view header is invalid"))?;
        header
            .validate_shape()
            .map_err(|_| StoreError::Corrupt("account-view header is invalid"))?;
        if header.account_id != account {
            return Err(StoreError::Corrupt(
                "account-view header names another account",
            ));
        }
        let state = rows::read_state(&read, account)?
            .ok_or(StoreError::Corrupt("account-view header has no state row"))?;
        let peers = rows::peer_map(&read, account)?;
        rows::validate_state_rows(&state, &peers)?;
    }
    let states = read.open_table(schema::ACCOUNT_VIEW_STATE)?;
    for entry in states.iter()? {
        let (key, value) = entry?;
        let account = account_key(key.value())?;
        let state = decode_canonical_body::<AccountViewState>(value.value())
            .map_err(|_| StoreError::Corrupt("account-view state is invalid"))?;
        state
            .validate_shape()
            .map_err(|_| StoreError::Corrupt("account-view state is invalid"))?;
        if state.account_id != account {
            return Err(StoreError::Corrupt(
                "account-view state names another account",
            ));
        }
    }
    let peers = read.open_table(schema::ACCOUNT_VIEW_PEERS)?;
    for entry in peers.iter()? {
        let (key, value) = entry?;
        let (account, peer) = peer_key_parts(key.value())?;
        let row = decode_canonical_body::<AccountViewPeerRow>(value.value())
            .map_err(|_| StoreError::Corrupt("account-view peer row is invalid"))?;
        row.validate_shape()
            .map_err(|_| StoreError::Corrupt("account-view peer row is invalid"))?;
        if row.account_id != account || row.peer_account != peer {
            return Err(StoreError::Corrupt(
                "account-view peer row names another account or peer",
            ));
        }
    }
    let dirty = read.open_table(schema::ACCOUNT_VIEW_DIRTY_PEERS)?;
    for entry in dirty.iter()? {
        let (key, value) = entry?;
        peer_key_parts(key.value())?;
        let _ = value.value();
    }
    let revisions = read.open_table(schema::ACCOUNT_EVIDENCE_REVISION)?;
    for entry in revisions.iter()? {
        let (key, _) = entry?;
        if key.value().len() != AccountId::BYTE_LEN {
            return Err(StoreError::Corrupt(
                "account evidence revision key is invalid",
            ));
        }
    }
    Ok(())
}

fn account_key(key: &[u8]) -> Result<AccountId, StoreError> {
    <[u8; AccountId::BYTE_LEN]>::try_from(key)
        .map(AccountId::from_bytes)
        .map_err(|_| StoreError::Corrupt("account-view key is invalid"))
}

fn peer_key_parts(key: &[u8]) -> Result<(AccountId, AccountId), StoreError> {
    if key.len() != 2 * AccountId::BYTE_LEN {
        return Err(StoreError::Corrupt("account-view peer key is invalid"));
    }
    let account = account_key(&key[..AccountId::BYTE_LEN])?;
    let peer = account_key(&key[AccountId::BYTE_LEN..])?;
    if account == peer {
        return Err(StoreError::Corrupt(
            "account-view peer key names one account twice",
        ));
    }
    Ok((account, peer))
}

/// The repair after a failed [`audit`] (R-STORE-3): an invalid header, state or peer row drops
/// the account's header and marks every peer dirty, so the next read rebuilds the account part
/// and the rows it cannot trust; a valid account is untouched. A revision row whose key names no
/// account and an invalid dirty mark are dropped. The app always starts.
pub(crate) fn drop_invalid_checkpoints(database: &redb::Database) -> Result<(), StoreError> {
    // Picked and deleted in one write transaction, so a publication published meanwhile is
    // judged as it is when deleted (R-STORE-9).
    let write = crate::durable_write(database)?;
    let mut invalid_accounts = std::collections::BTreeSet::new();
    for entry in write.open_table(schema::ACCOUNT_VIEW_HEADER)?.iter()? {
        let (key, value) = entry?;
        let Ok(account) = account_key(key.value()) else {
            continue;
        };
        let valid = decode_canonical_body::<AccountViewHeader>(value.value())
            .is_ok_and(|header| header.validate_shape().is_ok() && header.account_id == account);
        if !valid {
            invalid_accounts.insert(account);
        }
    }
    for entry in write.open_table(schema::ACCOUNT_VIEW_STATE)?.iter()? {
        let (key, value) = entry?;
        let Ok(account) = account_key(key.value()) else {
            continue;
        };
        let valid = decode_canonical_body::<AccountViewState>(value.value())
            .is_ok_and(|state| state.validate_shape().is_ok() && state.account_id == account);
        if !valid {
            invalid_accounts.insert(account);
        }
    }
    let mut stale_peer_keys = Vec::new();
    for entry in write.open_table(schema::ACCOUNT_VIEW_PEERS)?.iter()? {
        let (key, value) = entry?;
        let Ok((account, peer)) = peer_key_parts(key.value()) else {
            stale_peer_keys.push((key.value().to_vec(), None));
            continue;
        };
        let valid = decode_canonical_body::<AccountViewPeerRow>(value.value()).is_ok_and(|row| {
            row.validate_shape().is_ok() && row.account_id == account && row.peer_account == peer
        });
        if !valid {
            stale_peer_keys.push((key.value().to_vec(), Some(account)));
            invalid_accounts.insert(account);
        }
    }
    for account in &invalid_accounts {
        // Keys only: the row this repair is about to delete may be the one that cannot decode.
        for peer in rows::peer_keys_in_write(&write, *account)? {
            rows::mark_dirty(
                &write,
                *account,
                peer,
                crate::account_evidence::revision_in_write(&write, *account)?,
            )?;
        }
    }
    let mut stale_revisions = Vec::new();
    for entry in write
        .open_table(schema::ACCOUNT_EVIDENCE_REVISION)?
        .iter()?
    {
        let (key, _) = entry?;
        if key.value().len() != AccountId::BYTE_LEN {
            stale_revisions.push(key.value().to_vec());
        }
    }
    let mut stale_dirty = Vec::new();
    for entry in write.open_table(schema::ACCOUNT_VIEW_DIRTY_PEERS)?.iter()? {
        let (key, _) = entry?;
        if peer_key_parts(key.value()).is_err() {
            stale_dirty.push(key.value().to_vec());
        }
    }
    if invalid_accounts.is_empty()
        && stale_revisions.is_empty()
        && stale_peer_keys.is_empty()
        && stale_dirty.is_empty()
    {
        return Ok(());
    }
    for account in &invalid_accounts {
        rows::remove_header(&write, *account)?;
        write
            .open_table(schema::ACCOUNT_VIEW_STATE)?
            .remove(account.as_bytes().as_slice())?;
    }
    for (key, account) in stale_peer_keys {
        write
            .open_table(schema::ACCOUNT_VIEW_PEERS)?
            .remove(key.as_slice())?;
        if let Some(account) = account {
            let peer = account_key(&key[AccountId::BYTE_LEN..])?;
            rows::mark_dirty(
                &write,
                account,
                peer,
                crate::account_evidence::revision_in_write(&write, account)?,
            )?;
        }
    }
    {
        let mut revisions = write.open_table(schema::ACCOUNT_EVIDENCE_REVISION)?;
        for key in &stale_revisions {
            revisions.remove(key.as_slice())?;
        }
    }
    {
        let mut dirty = write.open_table(schema::ACCOUNT_VIEW_DIRTY_PEERS)?;
        for key in &stale_dirty {
            dirty.remove(key.as_slice())?;
        }
    }
    write.commit()?;
    Ok(())
}

impl<'store> AccountViewRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    /// The store's elapsed queue clock, which the catch-up allowance counts (H22).
    fn clock_ms(&self) -> u64 {
        self.store.queue_clock().total_ms()
    }

    /// One point read of the durable evidence revision. Derived checkpoint
    /// publication does not move it; source, authority and document writes do.
    pub fn evidence_revision(&self, account_id: AccountId) -> Result<u64, StoreError> {
        let read = self.store.database().begin_read()?;
        crate::account_evidence::revision_in_read(&read, account_id)
    }

    /// Rule G (AP-5): the sticky account-core generation this device applied or was seeded with;
    /// one when the account has no row.
    pub fn anchor_generation(
        &self,
        account_id: AccountId,
    ) -> Result<u32, AccountViewCheckpointStoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::ACCOUNT_CORE_ANCHORS)?;
        let Some(value) = table.get(account_id.as_bytes().as_slice())? else {
            return Ok(1);
        };
        let (generation, _) =
            decode_core_anchor(value.value()).ok_or(AccountViewCheckpointStoreError::Store(
                StoreError::Corrupt("account core anchor is not a generation"),
            ))?;
        Ok(generation.max(1))
    }

    /// Rule G catch-up (L17): the anchor this device judges checkpoints under now
    /// ([`hub_viewbase::checkpoint::reduction_anchor`]).
    pub fn reduction_anchor(
        &self,
        account_id: AccountId,
    ) -> Result<u32, AccountViewCheckpointStoreError> {
        let read = self.store.database().begin_read()?;
        Ok(reduction_anchor_in_read(
            &read,
            account_id,
            self.store.queue_clock().total_ms(),
        )?)
    }

    /// Rule G (AP-5): records a generation this device applied or was seeded with. The anchor
    /// only rises, and a publication never removes it.
    pub fn seed_core_anchor(
        &self,
        account_id: AccountId,
        generation: u32,
    ) -> Result<(), AccountViewCheckpointStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        raise_core_anchor_in_write(self.store, &write, account_id, generation)?;
        write.commit()?;
        Ok(())
    }

    /// Compare exact process publication provenance and durable currentness
    /// without decoding or hashing any checkpoint bytes.
    pub fn receipt_is_current(
        &self,
        receipt: &PublishedAccountViewReceipt,
    ) -> Result<bool, StoreError> {
        let registry = self
            .store
            .account_view_publications
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if registry.current.get(&receipt.account_id()) != Some(receipt) {
            return Ok(false);
        }
        let read = self.store.database().begin_read()?;
        if crate::account_evidence::revision_in_read(&read, receipt.account_id())?
            != receipt.revision()
        {
            return Ok(false);
        }
        Ok(rows::dirty_peers(&read, receipt.account_id())?.is_empty()
            && read
                .open_table(schema::ACCOUNT_VIEW_HEADER)?
                .get(receipt.account_id().as_bytes().as_slice())?
                .is_some()
            && rows::state_or_empty(&read, receipt.account_id())?.view_root == receipt.view_root())
    }

    pub(crate) fn prepare_current_checkpoint_cas(
        &self,
        receipt: &PublishedAccountViewReceipt,
        validated: &ValidatedAccountViewCheckpoint,
    ) -> Result<PreparedAccountEvidenceCas, AccountViewCheckpointStoreError> {
        if !receipt.matches(validated) {
            return Err(AccountViewCheckpointStoreError::CandidateMismatch);
        }
        let registry = self
            .store
            .account_view_publications
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if registry.current.get(&receipt.account_id()) != Some(receipt) {
            return Err(AccountViewCheckpointStoreError::CandidateChanged);
        }
        let read = self.store.database().begin_read()?;
        let proof = prepared_cas::prepare_in_read(&read, receipt.account_id(), None)?;
        if proof.revision() != receipt.revision()
            || read
                .open_table(schema::ACCOUNT_VIEW_HEADER)?
                .get(receipt.account_id().as_bytes().as_slice())?
                .is_none()
        {
            return Err(AccountViewCheckpointStoreError::CandidateChanged);
        }
        Ok(proof)
    }

    pub fn load_publication_candidate(
        &self,
        account_id: AccountId,
        packet_id: PacketId,
    ) -> Result<UntrustedAccountViewEvidence, AccountViewEvidenceStoreError> {
        let read = self.store.database().begin_read()?;
        let publication_key = keys::publication_key(account_id, packet_id);
        let publication = read
            .open_table(schema::RELATIONSHIP_PUBLICATION)?
            .get(publication_key.as_slice())?
            .map(|value| {
                crate::relationship::codec::decode_row::<RelationshipPublication>(value.value())
            })
            .transpose()
            .map_err(|_| AccountViewEvidenceStoreError::InvalidPublication)?
            .ok_or(AccountViewEvidenceStoreError::MissingPublication)?;
        publication
            .validate_shape()
            .map_err(|_| AccountViewEvidenceStoreError::InvalidPublication)?;
        if publication.local_account != account_id
            || publication.packet_id != packet_id
            || publication.state != RelationshipPublicationState::PUBLISHED
        {
            return Err(AccountViewEvidenceStoreError::InvalidPublication);
        }
        if read
            .open_table(schema::RELATIONSHIP_STAGING)?
            .get(publication_key.as_slice())?
            .is_some()
        {
            return Err(AccountViewEvidenceStoreError::InvalidPublication);
        }

        load_evidence_in_read(&read, account_id, Some(publication), self.clock_ms())
    }

    pub fn load_checkpoint_candidate(
        &self,
        account_id: AccountId,
    ) -> Result<UntrustedAccountViewEvidence, AccountViewEvidenceStoreError> {
        let read = self.store.database().begin_read()?;
        load_evidence_in_read(&read, account_id, None, self.clock_ms())
    }

    /// A read-only candidate: the complete evidence for a fold that publishes nothing, so a
    /// relationship publication's gate does not refuse it.
    pub fn load_read_candidate(
        &self,
        account_id: AccountId,
    ) -> Result<UntrustedAccountViewEvidence, AccountViewEvidenceStoreError> {
        let read = self.store.database().begin_read()?;
        note_evidence_load();
        load_evidence_in_read_inner(
            &read,
            account_id,
            None,
            None,
            true,
            EvidenceScope::Full,
            self.clock_ms(),
        )
    }

    /// The checkpoint candidate a sibling's relationship document with `peer_account` is
    /// validated against: [`Self::load_checkpoint_candidate`], plus that peer's stored governance
    /// when the account holds no reservation for it yet. A sibling's first copy of a new
    /// relationship is what creates the reservation here, so its peer's authority must count
    /// before one exists (R-SYNC-4).
    pub fn load_relationship_sync_candidate(
        &self,
        account_id: AccountId,
        peer_account: AccountId,
    ) -> Result<UntrustedAccountViewEvidence, AccountViewEvidenceStoreError> {
        let read = self.store.database().begin_read()?;
        note_evidence_load();
        load_evidence_in_read_inner(
            &read,
            account_id,
            None,
            Some(peer_account),
            false,
            EvidenceScope::Full,
            self.clock_ms(),
        )
    }

    pub fn prepare_current_accepted_artifact_ingress(
        &self,
        authority: crate::PreparedArtifactAuthorityIngress,
        local_account: AccountId,
        peer_account: AccountId,
    ) -> Result<PreparedAcceptedArtifactIngress, PreparedAcceptedArtifactIngressError> {
        if authority.peer_delta().is_some()
            || authority.proposed_governance_frontier().local_account != local_account
            || authority.proposed_governance_frontier().peer_account != peer_account
        {
            return Err(PreparedAcceptedArtifactIngressError::InvalidPrepared);
        }
        let read = self.store.database().begin_read()?;
        let current = prepare_current_accepted_contact_in_read(&read, local_account, peer_account)
            .map_err(map_prepared_current_accepted_contact_error)?;
        prepare_accepted_artifact_ingress(
            authority,
            PreparedAcceptedArtifactContact::Current(Box::new(current)),
        )
    }

    pub(crate) fn bind_projected_accepted_artifact_ingress(
        &self,
        authority: crate::PreparedArtifactAuthorityIngress,
        projected: PreparedProjectedAcceptedContact,
    ) -> Result<PreparedAcceptedArtifactIngress, PreparedAcceptedArtifactIngressError> {
        let Some(delta) = authority.peer_delta() else {
            return Err(PreparedAcceptedArtifactIngressError::InvalidPrepared);
        };
        let governance_cas = authority.evaluation().governance_cas();
        if delta.local_account() != projected.local_account
            || delta.peer_account() != projected.peer_account
            || delta.expected_cas() != governance_cas.expected()
            || delta.proposed_cas() != governance_cas.proposed()
            || authority.proposed_governance_frontier() != &projected.projected_peer_frontier
            || projected.projected_peer_evidence.frontier.as_ref()
                != Some(&projected.projected_peer_frontier)
            || projected.projected_peer_evidence.operations
                != delta.proposed_governance().operations()
            || !projected
                .projected_peer_evidence
                .manifests
                .iter()
                .any(|manifest| manifest == delta.proposed_manifest())
        {
            return Err(PreparedAcceptedArtifactIngressError::InvalidPrepared);
        }
        prepare_accepted_artifact_ingress(
            authority,
            PreparedAcceptedArtifactContact::Projected(Box::new(projected)),
        )
    }

    pub fn prepare_projected_accepted_artifact_ingress(
        &self,
        authority: crate::PreparedArtifactAuthorityIngress,
        evidence: UntrustedAccountViewEvidence,
        validated: &ValidatedAccountViewCheckpoint,
        peer_account: AccountId,
    ) -> Result<PreparedAcceptedArtifactIngress, PreparedAcceptedArtifactIngressError> {
        let projected =
            evidence.into_prepared_projected_accepted_contact(validated, peer_account)?;
        self.bind_projected_accepted_artifact_ingress(authority, projected)
    }

    /// MEDIUM-4: whether `peer_account` is an Accepted contact of `local_account` by the last
    /// view published for it, neither the account's own evidence nor the pair's having changed
    /// since. A contact check that finds no current view authorizes against it, as the in-write
    /// check does: only other relationship peers' evidence moved, which cannot change this
    /// contact. `false` says nothing more than that the current view is needed.
    /// A current keyed certificate: Some(false) is a definite refusal, None needs a fresh view.
    pub fn accepted_contact_status(
        &self,
        local: AccountId,
        peer: AccountId,
    ) -> Result<Option<bool>, StoreError> {
        crate::account_evidence::accepted_status_in_read(
            &self.store.database().begin_read()?,
            local,
            peer,
        )
    }

    pub fn accepted_contact_since_published(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
    ) -> Result<bool, StoreError> {
        let read = self.store.database().begin_read()?;
        crate::account_evidence::accepted_since_published_in_read(
            &read,
            local_account,
            peer_account,
        )
    }

    /// H8: the validated context kept for `peer_account` while its evidence identity is `key`.
    pub fn cached_peer_context(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        key: &[u8; 32],
    ) -> Option<std::sync::Arc<ValidatedPeerContext>> {
        self.store
            .peer_context_cache
            .get(local_account, peer_account, key)
    }

    /// H8: keeps `context` as `peer_account`'s validated context for `key`.
    pub fn remember_peer_context(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        key: [u8; 32],
        context: std::sync::Arc<ValidatedPeerContext>,
    ) {
        self.store
            .peer_context_cache
            .put(local_account, peer_account, key, context);
    }

    /// H8: drops cached contexts of `local_account` for peers the rebuild no longer reads.
    pub fn retain_peer_contexts(
        &self,
        local_account: AccountId,
        present: &std::collections::BTreeSet<AccountId>,
    ) {
        self.store
            .peer_context_cache
            .retain_peers(local_account, present);
    }

    /// M19 3.1: the view kept for the pair `(local_account, peer_account)` while its input
    /// identity is `key`.
    pub fn cached_pair_view(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        key: &[u8; 32],
    ) -> Option<std::sync::Arc<hub_viewbase::AccountRelationshipView>> {
        self.store
            .pair_view_cache
            .get(local_account, peer_account, key)
    }

    /// M19 3.1: keeps `view` as the pair's view for the input identity `key`.
    pub fn remember_pair_view(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        key: [u8; 32],
        view: std::sync::Arc<hub_viewbase::AccountRelationshipView>,
    ) {
        self.store
            .pair_view_cache
            .put(local_account, peer_account, key, view);
    }

    /// M19 3.1, 3.3: drops the kept views and request verdicts of `local_account`'s pairs
    /// outside `present`.
    pub fn retain_pair_views(
        &self,
        local_account: AccountId,
        present: &std::collections::BTreeSet<AccountId>,
    ) {
        self.store
            .pair_view_cache
            .retain_peers(local_account, present);
        self.store
            .request_verdict_cache
            .retain_peers(local_account, present);
    }

    /// M19 3.3: the request verdicts the pair's last reduction kept.
    pub fn request_verdicts(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
    ) -> std::sync::Arc<RequestVerdicts> {
        self.store
            .request_verdict_cache
            .get(local_account, peer_account)
    }

    /// M19 3.3: keeps the request verdicts of the pair's latest reduction, replacing the last.
    pub fn remember_request_verdicts(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        verdicts: RequestVerdicts,
    ) {
        self.store
            .request_verdict_cache
            .put(local_account, peer_account, verdicts);
    }

    /// P-2: the account's current view as the fold holds it: the header row exists and no peer
    /// is dirty. Three `Arc` clones, no checkpoint materialisation.
    pub fn current_view(
        &self,
        account_id: AccountId,
    ) -> Result<Option<CurrentAccountView>, AccountViewCheckpointStoreError> {
        let read = self.store.database().begin_read()?;
        let state = rows::state_or_empty(&read, account_id)?;
        if !rows::dirty_peers(&read, account_id)?.is_empty() {
            return Ok(None);
        }
        drop(read);
        let fold = self
            .store
            .account_view_fold
            .snapshot(&self.store.database(), account_id)?;
        if !fold.valid || fold.state != state {
            return Ok(None);
        }
        let Some(header) = fold.header else {
            return Ok(None);
        };
        Ok(Some(CurrentAccountView::new(
            fold.state,
            header,
            fold.peers,
            fold.checkpoint,
        )))
    }

    /// The canonical checkpoint shape of the current view, materialised on demand and cached
    /// per view revision. Only callers that need the whole body use this.
    pub fn materialize_current_checkpoint(
        &self,
        account_id: AccountId,
    ) -> Result<Option<Arc<AccountViewCheckpoint>>, AccountViewCheckpointStoreError> {
        let Some(view) = self.current_view(account_id)? else {
            return Ok(None);
        };
        if let Some(checkpoint) = view.cached_checkpoint() {
            return Ok(Some(checkpoint));
        }
        let checkpoint = Arc::new(
            view.materialize_checkpoint()
                .map_err(AccountViewCheckpointStoreError::Store)?,
        );
        #[cfg(any(test, feature = "test-support"))]
        CHECKPOINT_DECODES.with(|count| count.set(count.get() + 1));
        self.store.account_view_fold.cache_checkpoint(
            account_id,
            view.state(),
            Arc::clone(&checkpoint),
        );
        Ok(Some(checkpoint))
    }

    pub fn load_current_projection_source(
        &self,
        account_id: AccountId,
    ) -> Result<CurrentAccountProjectionSource, AccountViewCheckpointStoreError> {
        let read = self.store.database().begin_read()?;
        let view = self.current_view(account_id)?;
        let governance = governance::snapshot_in_read(&read, account_id)?;
        let Some(view) = view else {
            return Ok(CurrentAccountProjectionSource {
                view: None,
                checkpoint: None,
                governance_frontier: governance.frontier,
                governance_operations: governance.operations,
            });
        };
        // A stored view is current while its header exists and no peer is dirty
        // (`account_evidence`), so the evidence is neither loaded nor hashed here.
        #[cfg(test)]
        check_evidence_oracle(self.store, &read, account_id);
        let current = view.header().governance_heads.as_slice() == governance.frontier;
        Ok(CurrentAccountProjectionSource {
            view: current.then_some(view),
            checkpoint: None,
            governance_frontier: governance.frontier,
            governance_operations: governance.operations,
        })
    }

    /// The account's header while it is current: the header row exists. One point read, or the
    /// fold when its state stamp still matches.
    pub fn current_header(
        &self,
        account_id: AccountId,
    ) -> Result<Option<AccountViewHeader>, AccountViewCheckpointStoreError> {
        let read = self.store.database().begin_read()?;
        Ok(rows::read_header(&read, account_id)?)
    }

    /// `peer_account`'s contact while its row is current: the header exists and the peer has no
    /// dirty mark. `None` means no relationship or a row that must be refreshed first.
    pub fn current_contact(
        &self,
        account_id: AccountId,
        peer_account: AccountId,
    ) -> Result<Option<hub_core::view::ContactView>, AccountViewCheckpointStoreError> {
        Ok(self
            .current_view(account_id)?
            .and_then(|view| view.contact(peer_account).cloned()))
    }

    /// P-2: the validated shape of a current materialised checkpoint, with a fresh process
    /// receipt. The peer rows come from the warm fold, so nothing scans the row table.
    pub fn validated_view_for_checkpoint(
        &self,
        checkpoint: AccountViewCheckpoint,
    ) -> Result<
        (
            std::sync::Arc<ValidatedAccountViewCheckpoint>,
            PublishedAccountViewReceipt,
        ),
        AccountViewCheckpointStoreError,
    > {
        let account_id = checkpoint.account_id;
        // Only a fully current view carries a whole-view receipt: the header exists, no peer is
        // dirty, and the caller's checkpoint is exactly the rows this store holds.
        let Some(view) = self.current_view(account_id)? else {
            return Err(AccountViewCheckpointStoreError::CandidateMismatch);
        };
        if view
            .materialize_checkpoint()
            .map_err(AccountViewCheckpointStoreError::Store)?
            != checkpoint
        {
            return Err(AccountViewCheckpointStoreError::CandidateMismatch);
        }
        let state = view.state().clone();
        let read = self.store.database().begin_read()?;
        let blocks = crate::account_blocks::account_blocks_in_read(&read, account_id)?;
        drop(read);
        let mut intervals = BTreeMap::new();
        for peer in blocks.keys() {
            let peer_intervals = self.store.account_block_intervals(account_id, *peer)?;
            if !peer_intervals.is_empty() {
                intervals.insert(*peer, peer_intervals);
            }
        }
        let mut retirement_frontiers = BTreeMap::new();
        let mut pending_inbound = std::collections::BTreeSet::new();
        let mut live_friend_slots = 0;
        let mut visit = |peer: &AccountId, row: &AccountViewPeerRow| {
            if !row.retirement_incarnations.is_empty() {
                retirement_frontiers.insert(
                    *peer,
                    hub_viewbase::PendingRetirement {
                        incarnations: row.retirement_incarnations.as_slice().to_vec(),
                        heads: row.retirement_frontier.as_slice().to_vec(),
                    },
                );
            }
            if row.pending_inbound {
                pending_inbound.insert(*peer);
            }
            live_friend_slots += usize::from(row.is_live_friend_slot());
        };
        for (peer, row) in view.peers() {
            visit(peer, row);
        }
        let validated =
            std::sync::Arc::new(ValidatedAccountViewCheckpoint::from_materialized_rows(
                checkpoint,
                state.view_root,
                blocks,
                intervals,
                retirement_frontiers,
                live_friend_slots,
                pending_inbound,
            ));
        let revision = {
            let read = self.store.database().begin_read()?;
            crate::account_evidence::revision_in_read(&read, account_id)?
        };
        let mut provenance = self
            .store
            .account_view_publications
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let receipt = provenance.prepare(revision, state.view_root, &validated)?;
        provenance.committed(receipt.clone());
        drop(provenance);
        Ok((validated, receipt))
    }

    /// P-2: loads only the account half of the evidence: governance, sources, the account's own
    /// documents and manifests. Relationship documents, reservations and peer governance stay
    /// out; a refresh reads each dirty peer with [`Self::load_peer_evidence_in_read`].
    pub fn load_account_evidence_in_read(
        &self,
        account_id: AccountId,
    ) -> Result<UntrustedAccountViewEvidence, AccountViewEvidenceStoreError> {
        let read = self.store.database().begin_read()?;
        self.load_account_core_snapshot(read, account_id)
    }

    /// Reads the account core revision and the directory (or its fold input)
    /// from one snapshot. An already observed revision needs only a point read.
    pub fn space_admission_directory_source(
        &self,
        account_id: AccountId,
        seen: Option<u64>,
    ) -> Result<Option<(u64, SpaceAdmissionDirectorySource)>, AccountViewEvidenceStoreError> {
        let read = self.store.database().begin_read()?;
        let generation = rows::state_or_empty(&read, account_id)?.account_touch;
        if seen.is_some_and(|seen| seen >= generation) {
            return Ok(None);
        }
        let source = match rows::read_header(&read, account_id)? {
            Some(header) => SpaceAdmissionDirectorySource::Header(header.space_directory),
            None => SpaceAdmissionDirectorySource::Evidence(Box::new(
                self.load_account_core_snapshot(read, account_id)?,
            )),
        };
        Ok(Some((generation, source)))
    }

    fn load_account_core_snapshot(
        &self,
        read: redb::ReadTransaction,
        account_id: AccountId,
    ) -> Result<UntrustedAccountViewEvidence, AccountViewEvidenceStoreError> {
        note_evidence_load();
        let evidence = load_evidence_in_read_inner(
            &read,
            account_id,
            None,
            None,
            false,
            EvidenceScope::Account,
            self.clock_ms(),
        )?;
        drop(read);
        #[cfg(any(test, feature = "test-support"))]
        self.commit_test_core_write(account_id);
        Ok(evidence)
    }

    /// Injects account-core writes after the following evidence snapshots are read.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_core_writes_after_read_for_test(&self, account: AccountId, writes: usize) {
        TEST_CORE_WRITES.set((writes > 0).then_some((account, writes)));
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn take_remaining_core_writes_for_test(&self) -> usize {
        TEST_CORE_WRITES
            .replace(None)
            .map_or(0, |(_, remaining)| remaining)
    }

    #[cfg(any(test, feature = "test-support"))]
    fn commit_test_core_write(&self, account: AccountId) {
        if let Some((target, remaining)) = TEST_CORE_WRITES.get()
            && account == target
        {
            self.set_core_writes_after_read_for_test(account, remaining - 1);
            touch_account_evidence_for_test(self.store, account);
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn mark_peers_dirty_for_test(&self, account: AccountId, peers: &[AccountId]) {
        let write = self.store.database().begin_write().unwrap();
        for peer in peers {
            crate::account_evidence::touch_peer_in_write(&write, account, *peer).unwrap();
        }
        write.commit().unwrap();
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn take_dirty_peer_visits_for_test(&self) -> usize {
        TEST_DIRTY_PEER_VISITS.replace(0)
    }

    /// P-2: one peer's view evidence -- its reservation, relationship document, governance pair
    /// and trusted manifests -- in one read snapshot. Four point reads, never a scan. `None`
    /// when the account holds no reservation for `peer_account` (a stranger, or a forgotten
    /// stranger's pair), so the cost never depends on how many relationships it holds.
    pub fn load_peer_evidence_in_read(
        &self,
        account_id: AccountId,
        peer_account: AccountId,
    ) -> Result<Option<PeerAccountViewEvidence>, AccountViewEvidenceStoreError> {
        let read = self.store.database().begin_read()?;
        load_peer_evidence_from_read(&read, account_id, peer_account)
    }

    /// SW-23: whether a relationship publication of `account_id` is in flight -- staged, its gate
    /// held, its own view not yet published. Every gate a reservation holds has its marker row,
    /// keyed by the account first, so this is one bounded range read, never a walk over the
    /// account's relationships. An ordinary view refresh refuses while it answers `true`, as the
    /// whole-view rebuild does.
    pub fn publication_in_flight(&self, account_id: AccountId) -> Result<bool, StoreError> {
        let read = self.store.database().begin_read()?;
        Ok(publication_marker_present(
            &read.open_table(schema::RELATIONSHIP_PUBLICATION)?,
            account_id,
        )?)
    }

    /// P-2: the state, header, dirty marks and rows a refresh starts from. The rows come from
    /// the in-memory fold when its stamp still describes them, so a warm refresh never scans.
    pub fn refresh_state(
        &self,
        account_id: AccountId,
    ) -> Result<AccountViewRefreshState, AccountViewCheckpointStoreError> {
        let read = self.store.database().begin_read()?;
        let state = rows::state_or_empty(&read, account_id)?;
        let header = rows::read_header(&read, account_id)?;
        let dirty = rows::dirty_peers(&read, account_id)?;
        let fold = self
            .store
            .account_view_fold
            .snapshot(&self.store.database(), account_id)?;
        let peers = if fold.valid && fold.state == state {
            fold.peers
        } else {
            Arc::new(
                rows::peer_map(&read, account_id)?
                    .into_iter()
                    .map(|(peer, row)| (peer, Arc::new(row)))
                    .collect(),
            )
        };
        Ok(AccountViewRefreshState {
            state,
            header,
            dirty,
            peers,
        })
    }

    /// P-2: publishes the rows a refresh rebuilt in one transaction. The header publishes only
    /// while no account-wide touch happened since `header_account_touch`; a peer row only while
    /// its dirty mark still holds `expected_mark`. Every other peer's write is irrelevant.
    /// `None` means the account moved again and the refresh must run again.
    pub fn publish_refreshed_rows(
        &self,
        account_id: AccountId,
        write_rows: &AccountViewRefreshWrite,
    ) -> Result<Option<AccountViewRefreshOutcome>, AccountViewCheckpointStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        // SW-23: a relationship publication staged after the refresh read its evidence holds
        // its gate until it publishes its own view; the refresh loses and its next attempt
        // refuses up front ([`Self::publication_in_flight`]).
        if !write_rows.within_own_publication
            && publication_marker_present(
                &write.open_table(schema::RELATIONSHIP_PUBLICATION)?,
                account_id,
            )?
        {
            return Ok(None);
        }
        let mut state = rows::read_state_in_write(&write, account_id)?
            .unwrap_or_else(|| AccountViewState::empty(account_id));
        let header_rebuilt = write_rows.header.is_some();
        if header_rebuilt && state.account_touch != write_rows.header_account_touch {
            return Ok(None);
        }
        let mut header_published = false;
        if let Some(header) = &write_rows.header {
            rows::write_header(&write, header)?;
            state.header_hash = hub_core::account_view::derive_account_view_header_hash(header);
            state.local_dep = header.local_dep;
            header_published = true;
        }
        let mut published = Vec::new();
        for peer in &write_rows.peers {
            let mark = rows::read_dirty_mark_in_write(&write, account_id, peer.peer_account)?;
            if mark != peer.expected_mark {
                continue;
            }
            let old = rows::read_peer_row_in_write(&write, account_id, peer.peer_account)?;
            apply_peer_delta(&mut state, old.as_ref(), peer.row.as_ref());
            match &peer.row {
                Some(row) => rows::write_peer_row(&write, row)?,
                None => rows::remove_peer_row(&write, account_id, peer.peer_account)?,
            }
            crate::account_blocks::replace_peer_in_write(
                &write,
                account_id,
                peer.peer_account,
                peer.block,
            )?;
            crate::account_blocks::record_intervals_in_write(
                &write,
                account_id,
                &BTreeMap::from([(peer.peer_account, peer.intervals.clone())]),
            )?;
            if !peer.row.as_ref().is_some_and(rows::row_is_accepted) {
                crate::profile_cache::reclaim_peer_in_write(&write, account_id, peer.peer_account)?;
                crate::webxdc_state::reclaim_pending_of_author_in_write(
                    &write,
                    account_id,
                    peer.peer_account,
                )?;
            }
            rows::clear_dirty(&write, account_id, peer.peer_account)?;
            published.push((peer.peer_account, peer.row.clone()));
        }
        if header_rebuilt {
            crate::account_blocks::replace_unrelated_in_write(
                &write,
                account_id,
                &write_rows.reserved_peers,
                &write_rows.unrelated_blocks,
            )?;
            crate::account_blocks::record_intervals_in_write(
                &write,
                account_id,
                &write_rows.unrelated_intervals,
            )?;
        }
        if !header_published && published.is_empty() {
            // Nothing this refresh built could publish; the caller reads the rows again.
            return Ok(None);
        }
        state.view_revision = state.view_revision.saturating_add(1);
        state.view_root =
            hub_core::account_view::derive_view_root(&state.header_hash, &state.peers_acc);
        rows::write_state(&write, &state)?;
        write.commit()?;
        Ok(Some(AccountViewRefreshOutcome {
            state,
            header: write_rows.header.clone(),
            peers: published,
            rows_published: write_rows.peers.len(),
        }))
    }

    pub fn publish_validated_checkpoint_with_receipt(
        &self,
        candidate: &UntrustedAccountViewEvidence,
        validated: &ValidatedAccountViewCheckpoint,
    ) -> Result<PublishedAccountViewReceipt, AccountViewCheckpointStoreError> {
        let checkpoint = validated.checkpoint();
        if checkpoint.account_id != candidate.account_id
            || checkpoint.frontier.account_id != candidate.account_id
            || checkpoint.snapshot.id_body.account_id != candidate.account_id
        {
            return Err(AccountViewCheckpointStoreError::CandidateMismatch);
        }
        if validated.evidence_token() != candidate.evidence_token {
            return Err(AccountViewCheckpointStoreError::CandidateMismatch);
        }
        checkpoint
            .validate_integrity()
            .map_err(|_| AccountViewCheckpointStoreError::InvalidCheckpoint)?;
        validate_checkpoint_candidate_shape(checkpoint, candidate)?;
        let publication = candidate
            .publication
            .as_ref()
            .ok_or(AccountViewCheckpointStoreError::InvalidPublication)?;
        let marker_bytes = crate::relationship::codec::encode_row(publication)
            .map_err(|_| AccountViewCheckpointStoreError::InvalidPublication)?;

        let write = crate::durable_write(&self.store.database())?;
        // Writers acquire Redb first, then provenance; hold through commit and
        // registration. Readers hold provenance while opening an MVCC read.
        let mut provenance = self
            .store
            .account_view_publications
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        check_prepared_account_evidence_in_write(
            &write,
            candidate
                .prepared_account_cas()
                .ok_or(AccountViewCheckpointStoreError::CandidateMismatch)?,
        )?;

        let reservation_key = keys::reservation_key(candidate.account_id, publication.document_id);
        let mut target_reservation = write
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
            .get(reservation_key.as_slice())?
            .map(|value| reservation::decode(value.value()))
            .transpose()?
            .ok_or(AccountViewCheckpointStoreError::CandidateChanged)?;
        if !target_reservation.is_materialized()
            || target_reservation.publication_gate_count == 0
            || target_reservation.document_id != publication.document_id
        {
            return Err(AccountViewCheckpointStoreError::CandidateChanged);
        }
        target_reservation.decrement_publication_gate()?;
        write
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
            .insert(
                reservation_key.as_slice(),
                reservation::encode(&target_reservation)?.as_slice(),
            )?;

        let mut account_usage =
            crate::relationship::read_account_usage(&write, candidate.account_id)?;
        let mut directory_usage = crate::relationship::read_directory_usage(&write)?;
        let marker_bytes = u64::try_from(marker_bytes.len())
            .map_err(|_| AccountViewCheckpointStoreError::InvalidPublication)?;
        account_usage.active_publication_count = account_usage
            .active_publication_count
            .checked_sub(1)
            .ok_or(AccountViewCheckpointStoreError::UsageMismatch)?;
        directory_usage.active_publication_count = directory_usage
            .active_publication_count
            .checked_sub(1)
            .ok_or(AccountViewCheckpointStoreError::UsageMismatch)?;
        account_usage.active_publication_bytes = account_usage
            .active_publication_bytes
            .checked_sub(marker_bytes)
            .ok_or(AccountViewCheckpointStoreError::UsageMismatch)?;
        directory_usage.active_publication_bytes = directory_usage
            .active_publication_bytes
            .checked_sub(marker_bytes)
            .ok_or(AccountViewCheckpointStoreError::UsageMismatch)?;

        let publication_key = keys::publication_key(candidate.account_id, publication.packet_id);
        {
            let mut publications = write.open_table(schema::RELATIONSHIP_PUBLICATION)?;
            if publications.remove(publication_key.as_slice())?.is_none() {
                return Err(AccountViewCheckpointStoreError::CandidateChanged);
            }
        }
        crate::relationship::persist_usage(&write, &account_usage, &directory_usage)?;
        // The publication's own writes above moved the evidence revision, so every other
        // candidate of the account is stale; the rows written after them are current.
        let published = self.write_view_rows_in_write(&write, candidate, validated)?;
        let revision = crate::account_evidence::revision_in_write(&write, candidate.account_id)?;
        let receipt = provenance.prepare(revision, published.state.view_root, validated)?;
        write.commit()?;
        provenance.committed(receipt.clone());
        drop(provenance);
        self.patch_view_fold(candidate.account_id, &published);
        #[cfg(test)]
        record_evidence_oracle(self.store, candidate.account_id);
        Ok(receipt)
    }

    pub fn publish_rebuilt_checkpoint(
        &self,
        candidate: &UntrustedAccountViewEvidence,
        validated: &ValidatedAccountViewCheckpoint,
    ) -> Result<(), AccountViewCheckpointStoreError> {
        self.publish_rebuilt_checkpoint_with_receipt(candidate, validated)
            .map(|_| ())
    }

    pub fn publish_rebuilt_checkpoint_with_receipt(
        &self,
        candidate: &UntrustedAccountViewEvidence,
        validated: &ValidatedAccountViewCheckpoint,
    ) -> Result<PublishedAccountViewReceipt, AccountViewCheckpointStoreError> {
        if candidate.publication.is_some() {
            return Err(AccountViewCheckpointStoreError::InvalidPublication);
        }
        let checkpoint = validated.checkpoint();
        if checkpoint.account_id != candidate.account_id
            || checkpoint.frontier.account_id != candidate.account_id
            || checkpoint.snapshot.id_body.account_id != candidate.account_id
            || validated.evidence_token() != candidate.evidence_token
        {
            return Err(AccountViewCheckpointStoreError::CandidateMismatch);
        }
        checkpoint
            .validate_integrity()
            .map_err(|_| AccountViewCheckpointStoreError::InvalidCheckpoint)?;
        validate_checkpoint_candidate_shape(checkpoint, candidate)?;
        let write = crate::durable_write(&self.store.database())?;
        // Writers acquire Redb first, then provenance; hold through commit and
        // registration. Readers hold provenance while opening an MVCC read.
        let mut provenance = self
            .store
            .account_view_publications
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        check_prepared_account_evidence_in_write(
            &write,
            candidate
                .prepared_account_cas()
                .ok_or(AccountViewCheckpointStoreError::CandidateMismatch)?,
        )?;
        if let Some(generation) = validated.anchor_generation() {
            raise_core_anchor_in_write(self.store, &write, candidate.account_id, generation)?;
        }
        let published = self.write_view_rows_in_write(&write, candidate, validated)?;
        let revision = crate::account_evidence::revision_in_write(&write, candidate.account_id)?;
        let receipt = provenance.prepare(revision, published.state.view_root, validated)?;
        write.commit()?;
        provenance.committed(receipt.clone());
        drop(provenance);
        self.patch_view_fold(candidate.account_id, &published);
        #[cfg(test)]
        record_evidence_oracle(self.store, candidate.account_id);
        Ok(receipt)
    }

    pub fn publish_pairing_ready_checkpoint_with_receipt(
        &self,
        session_id: hub_core::ids::PairingSessionId,
        candidate: &UntrustedAccountViewEvidence,
        validated: &ValidatedAccountViewCheckpoint,
    ) -> Result<PublishedAccountViewReceipt, AccountViewCheckpointStoreError> {
        let _identity = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::identity_init::pairing_attempt::require_active(self.store, session_id)?;
        if candidate.publication.is_some() {
            return Err(AccountViewCheckpointStoreError::InvalidPublication);
        }
        let checkpoint = validated.checkpoint();
        if checkpoint.account_id != candidate.account_id
            || checkpoint.frontier.account_id != candidate.account_id
            || checkpoint.snapshot.id_body.account_id != candidate.account_id
            || validated.evidence_token() != candidate.evidence_token
        {
            return Err(AccountViewCheckpointStoreError::CandidateMismatch);
        }
        checkpoint
            .validate_integrity()
            .map_err(|_| AccountViewCheckpointStoreError::InvalidCheckpoint)?;
        validate_checkpoint_candidate_shape(checkpoint, candidate)?;
        let checkpoint_bytes = encode_canonical_body(checkpoint)
            .map_err(|_| AccountViewCheckpointStoreError::InvalidCheckpoint)?;
        let read = self.store.database().begin_read()?;
        let prepared = crate::pairing_catch_up::prepare_ready_transition_in_read(
            &read,
            candidate,
            validated,
            checkpoint_bytes,
            validated.blocks(),
            validated.block_intervals(),
        )?;
        if crate::pairing_bootstrap::bootstrap_snapshot_in_read(&read, candidate.account_id)
            .map_err(|_| StoreError::IdentityInitCorrupt("invalid pairing ready attempt"))?
            .is_none_or(|bootstrap| bootstrap.bundle.session_id != session_id)
        {
            return Err(AccountViewCheckpointStoreError::CandidateMismatch);
        }
        drop(read);
        crate::pairing_catch_up::verify_prepared_ready_transition(&prepared)?;
        let write = crate::durable_write(&self.store.database())?;
        // Writers acquire Redb first, then provenance; hold through commit and
        // registration. Readers hold provenance while opening an MVCC read.
        let mut provenance = self
            .store
            .account_view_publications
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::pairing_catch_up::apply_ready_transition_in_write(&write, &prepared)?;
        let revision = crate::account_evidence::revision_in_write(&write, candidate.account_id)?;
        let receipt = provenance.prepare(revision, prepared.view_root(), validated)?;
        write.commit()?;
        provenance.committed(receipt.clone());
        drop(provenance);
        #[cfg(test)]
        record_evidence_oracle(self.store, candidate.account_id);
        Ok(receipt)
    }

    /// Writes a validated whole view as rows inside the caller's transaction.
    fn write_view_rows_in_write(
        &self,
        write: &redb::WriteTransaction,
        candidate: &UntrustedAccountViewEvidence,
        validated: &ValidatedAccountViewCheckpoint,
    ) -> Result<PublishedRows, AccountViewCheckpointStoreError> {
        let checkpoint = validated.checkpoint();
        let local_dep = rows::local_dep(candidate.governance_frontier(), candidate.manifests());
        let (header, peers) = rows::row_set_from_validated(checkpoint, validated, local_dep)?;
        let previous = rows::read_state_in_write(write, candidate.account_id)?;
        let state = rows::state_for_publication(previous.as_ref(), &header, &peers);
        rows::apply_row_set_in_write(write, &header, &peers, &state)?;
        crate::account_blocks::replace_in_write(write, candidate.account_id, validated.blocks())?;
        crate::account_blocks::record_intervals_in_write(
            write,
            candidate.account_id,
            validated.block_intervals(),
        )?;
        Ok(PublishedRows {
            header,
            peers,
            state,
        })
    }

    /// Patches the in-memory fold after a committed whole-view publication.
    fn patch_view_fold(&self, account_id: AccountId, published: &PublishedRows) {
        self.store.account_view_fold.patch(
            account_id,
            published.state.clone(),
            HeaderPatch::Replaced(std::sync::Arc::new(published.header.clone())),
            published
                .peers
                .iter()
                .map(|(peer, row)| (*peer, Some(std::sync::Arc::new(row.clone()))))
                .collect(),
        );
    }
}

/// Subtracts an old peer row from the counters and adds the new one.
fn apply_peer_delta(
    state: &mut AccountViewState,
    old: Option<&AccountViewPeerRow>,
    new: Option<&AccountViewPeerRow>,
) {
    let old_contact = old.is_some_and(|row| row.contact.is_some());
    let new_contact = new.is_some_and(|row| row.contact.is_some());
    let old_live = old.is_some_and(AccountViewPeerRow::is_live_friend_slot);
    let new_live = new.is_some_and(AccountViewPeerRow::is_live_friend_slot);
    let old_pending = old.is_some_and(|row| row.pending_inbound);
    let new_pending = new.is_some_and(|row| row.pending_inbound);
    let old_heads = old.map_or(0, |row| row.relationship_heads.len() as u32);
    let new_heads = new.map_or(0, |row| row.relationship_heads.len() as u32);
    state.contact_count = state
        .contact_count
        .saturating_sub(u32::from(old_contact))
        .saturating_add(u32::from(new_contact));
    state.live_friend_slots = state
        .live_friend_slots
        .saturating_sub(u32::from(old_live))
        .saturating_add(u32::from(new_live));
    state.pending_inbound_count = state
        .pending_inbound_count
        .saturating_sub(u32::from(old_pending))
        .saturating_add(u32::from(new_pending));
    state.lane_head_count = state
        .lane_head_count
        .saturating_sub(old_heads)
        .saturating_add(new_heads);
    match (old, new) {
        (None, Some(_)) => state.peer_count = state.peer_count.saturating_add(1),
        (Some(_), None) => state.peer_count = state.peer_count.saturating_sub(1),
        _ => {}
    }
    if let Some(old) = old {
        state.peers_acc = hub_core::account_view::wrapping_sub_256(state.peers_acc, old.row_hash);
    }
    if let Some(new) = new {
        state.peers_acc = hub_core::account_view::wrapping_add_256(state.peers_acc, new.row_hash);
    }
}

/// A committed whole-view publication's rows.
struct PublishedRows {
    header: AccountViewHeader,
    peers: BTreeMap<AccountId, AccountViewPeerRow>,
    state: AccountViewState,
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn put_trusted_checkpoint_for_test(store: &Store, checkpoint: &AccountViewCheckpoint) {
    let write = store.database().begin_write().unwrap();
    let (header, peers) = rows::row_set_from_checkpoint(checkpoint).unwrap();
    let previous = rows::read_state_in_write(&write, checkpoint.account_id).unwrap();
    let state = rows::state_for_publication(previous.as_ref(), &header, &peers);
    rows::apply_row_set_in_write(&write, &header, &peers, &state).unwrap();
    write.commit().unwrap();
    store.account_view_fold.patch(
        checkpoint.account_id,
        state,
        HeaderPatch::Replaced(std::sync::Arc::new(header)),
        peers
            .into_iter()
            .map(|(peer, row)| (peer, Some(std::sync::Arc::new(row))))
            .collect(),
    );
    #[cfg(test)]
    record_evidence_oracle(store, checkpoint.account_id);
}

#[cfg(test)]
thread_local! {
    /// The account evidence loads this thread ran for a candidate, for the cost tests.
    static EVIDENCE_LOADS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many times this thread loaded an account's evidence for a candidate.
#[cfg(test)]
pub(crate) fn evidence_loads_for_test() -> u64 {
    EVIDENCE_LOADS.get()
}

/// Counts one evidence load for the cost tests; nothing outside tests.
fn note_evidence_load() {
    #[cfg(test)]
    EVIDENCE_LOADS.set(EVIDENCE_LOADS.get() + 1);
}

/// The test oracle of the evidence revision (P-ACCOUNT-LOG, Tests): after a checkpoint is
/// published, the full evidence token at the revision it stands at. A later read that finds the
/// checkpoint at that revision asserts the token did not move, so a writer that changed the
/// evidence without [`crate::account_evidence::touch_in_write`] fails the suite.
#[cfg(test)]
fn record_evidence_oracle(store: &Store, account_id: AccountId) {
    let Ok(read) = store.database().begin_read() else {
        return;
    };
    let present = read
        .open_table(schema::ACCOUNT_VIEW_HEADER)
        .ok()
        .and_then(|table| {
            table
                .get(account_id.as_bytes().as_slice())
                .ok()
                .map(|value| value.is_some())
        })
        .unwrap_or(false);
    let Ok(revision) = crate::account_evidence::revision_in_read(&read, account_id) else {
        return;
    };
    let token = load_evidence_in_read_inner(
        &read,
        account_id,
        None,
        None,
        false,
        EvidenceScope::Full,
        store.queue_clock().total_ms(),
    )
    .ok()
    .and_then(|evidence| derive_evidence_token(&evidence).ok());
    let mut oracle = store
        .account_evidence_oracle
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match token.filter(|_| present) {
        Some(token) => {
            oracle.insert(account_id, (revision, token));
        }
        None => {
            oracle.remove(&account_id);
        }
    }
}

#[cfg(test)]
fn check_evidence_oracle(store: &Store, read: &redb::ReadTransaction, account_id: AccountId) {
    let Some((revision, token)) = store
        .account_evidence_oracle
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&account_id)
        .copied()
    else {
        return;
    };
    if crate::account_evidence::revision_in_read(read, account_id).ok() != Some(revision) {
        return;
    }
    let Some(current) = load_evidence_in_read_inner(
        read,
        account_id,
        None,
        None,
        false,
        EvidenceScope::Full,
        store.queue_clock().total_ms(),
    )
    .ok()
    .and_then(|evidence| derive_evidence_token(&evidence).ok()) else {
        return;
    };
    assert_eq!(
        current, token,
        "account-view evidence changed without an evidence revision bump"
    );
}

/// Rule G (AP-5): `new = max(stored, generation)`, never lowered or removed. Every applied
/// generation, at or below the anchor too, also records when it applied, from which the
/// catch-up allowance counts (L17): on the store's elapsed queue clock
/// ([`crate::Store::queue_clock`], hostile audit of land/c2 H22), never the raw wall clock, so
/// a clock pushed forward never widens it.
pub(crate) fn raise_core_anchor_in_write(
    store: &crate::Store,
    write: &redb::WriteTransaction,
    account_id: AccountId,
    generation: u32,
) -> Result<(), StoreError> {
    raise_core_anchor_at_in_write(
        write,
        account_id,
        generation,
        store.queue_clock().total_ms(),
    )
}

/// [`raise_core_anchor_in_write`] at an explicit instant.
pub(crate) fn raise_core_anchor_at_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    generation: u32,
    now_ms: u64,
) -> Result<(), StoreError> {
    let mut table = write.open_table(schema::ACCOUNT_CORE_ANCHORS)?;
    let stored = table
        .get(account_id.as_bytes().as_slice())?
        .and_then(|value| decode_core_anchor(value.value()));
    let raised = stored.map_or(1, |(stored, _)| stored).max(generation);
    if stored != Some((raised, now_ms)) {
        table.insert(
            account_id.as_bytes().as_slice(),
            encode_core_anchor(raised, now_ms).as_slice(),
        )?;
    }
    Ok(())
}

/// An anchor row: the generation, then when a generation last applied, on the elapsed clock.
fn encode_core_anchor(generation: u32, raised_at_ms: u64) -> [u8; 12] {
    let mut value = [0_u8; 12];
    value[..4].copy_from_slice(&generation.to_be_bytes());
    value[4..].copy_from_slice(&raised_at_ms.to_be_bytes());
    value
}

fn decode_core_anchor(value: &[u8]) -> Option<(u32, u64)> {
    let value: &[u8; 12] = value.try_into().ok()?;
    Some((
        u32::from_be_bytes(value[..4].try_into().ok()?),
        u64::from_be_bytes(value[4..].try_into().ok()?),
    ))
}

/// The sticky anchor of `account_id` (one when none) and the anchor it reduces under now.
fn anchors_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    clock_ms: u64,
) -> Result<(u32, u32), StoreError> {
    let stored = read
        .open_table(schema::ACCOUNT_CORE_ANCHORS)?
        .get(account_id.as_bytes().as_slice())?
        .and_then(|value| decode_core_anchor(value.value()));
    let anchor = stored.map_or(1, |(generation, _)| generation).max(1);
    let reduction =
        hub_viewbase::checkpoint::reduction_anchor(anchor, stored.map(|(_, at)| at), clock_ms);
    Ok((anchor, reduction))
}

pub(crate) fn reduction_anchor_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    clock_ms: u64,
) -> Result<u32, StoreError> {
    Ok(anchors_in_read(read, account_id, clock_ms)?.1)
}

/// How much of an account's evidence a load reads (P-2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EvidenceScope {
    /// Every relationship document, reservation and peer governance too.
    Full,
    /// Only the account half: governance, sources, own documents and manifests.
    Account,
}

fn load_evidence_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    publication: Option<RelationshipPublication>,
    clock_ms: u64,
) -> Result<UntrustedAccountViewEvidence, AccountViewEvidenceStoreError> {
    note_evidence_load();
    load_evidence_in_read_inner(
        read,
        account_id,
        publication,
        None,
        false,
        EvidenceScope::Full,
        clock_ms,
    )
}

/// Whether `table` (the relationship publication markers) holds any marker of `account_id`.
fn publication_marker_present(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account_id: AccountId,
) -> Result<bool, redb::StorageError> {
    let start = keys::publication_key(account_id, PacketId::from_bytes([0; 32]));
    let end = keys::publication_key(account_id, PacketId::from_bytes([0xff; 32]));
    Ok(table
        .range(start.as_slice()..=end.as_slice())?
        .next()
        .transpose()?
        .is_some())
}

/// The generation-one relationship document of the pair and its id: the key every per-peer
/// evidence read starts from.
fn pair_document_id(
    account_id: AccountId,
    peer_account: AccountId,
) -> Result<(RelationshipDocumentIdBody, DocumentId), AccountViewEvidenceStoreError> {
    let descriptor = RelationshipDocumentIdBody {
        version: hub_core::wire::WireVersion::new(),
        owner_account: account_id,
        peer_account,
        generation: 1,
    };
    let document_id = hub_core::document::derive_relationship_document_id(&descriptor)
        .map_err(|_| AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
    Ok((descriptor, document_id))
}

/// Test-only: how often [`load_peer_evidence_from_read`] warned of a document with no
/// reservation.
#[cfg(test)]
pub(crate) static MISSING_RESERVATION_WARNINGS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// P-2: one peer's evidence with point reads only. `None` when the account holds no
/// reservation for the peer -- a stranger's forgotten pair (R1/R2) leaves none, and its row
/// goes from the view; a reservation that does not name the pair is refused.
fn load_peer_evidence_from_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    peer_account: AccountId,
) -> Result<Option<PeerAccountViewEvidence>, AccountViewEvidenceStoreError> {
    if account_id == peer_account {
        return Ok(None);
    }
    let (descriptor, document_id) = pair_document_id(account_id, peer_account)?;
    let Some(reservation) = read
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .get(keys::reservation_key(account_id, document_id).as_slice())?
        .map(|value| reservation::decode(value.value()))
        .transpose()?
    else {
        // A forgotten stranger's pair leaves no document or request rows either; anything
        // left behind means a reservation went missing.
        if crate::documents::load_relationship_document_in_read(
            read,
            &crate::documents::RelationshipDocumentDescriptor {
                id_body: descriptor.clone(),
                document_id,
            },
        )?
        .is_some()
        {
            tracing::warn!(
                "account view: a relationship document has no reservation; its row is left out"
            );
            #[cfg(test)]
            MISSING_RESERVATION_WARNINGS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        return Ok(None);
    };
    let reservation = Some(reservation)
        .filter(|reservation| {
            reservation.descriptor.owner_account == account_id
                && reservation.document_id == document_id
                && reservation.descriptor == descriptor
        })
        .ok_or(AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
    let document = if reservation.is_materialized() {
        let descriptor = crate::documents::RelationshipDocumentDescriptor {
            id_body: descriptor.clone(),
            document_id,
        };
        crate::documents::load_relationship_document_in_read(read, &descriptor)?.map(|document| {
            AccountViewDocumentEvidence {
                document_id,
                descriptor: SyncDocumentDescriptor::relationship(descriptor.id_body.clone()),
                revision: document.revision,
                heads: document.heads,
                bytes: document.bytes,
            }
        })
    } else {
        None
    };
    let persisted = peer_governance::pair_snapshot_in_read(read, account_id, peer_account)
        .map_err(|_| AccountViewEvidenceStoreError::InvalidPeerGovernance)?;
    let peer_governance = relationship_peer_evidence(
        peer_account,
        persisted,
        manifest::trusted_snapshot_in_read(read, peer_account)?,
    );
    Ok(Some(PeerAccountViewEvidence {
        reservation: {
            let materialized = reservation.is_materialized();
            AccountViewRelationshipReservation {
                document_id: reservation.document_id,
                descriptor: reservation.descriptor,
                materialized,
                publication_gate_count: reservation.publication_gate_count,
                hold: reservation.hold,
            }
        },
        document,
        peer_governance,
    }))
}

/// Loads `account_id`'s complete evidence in one read snapshot, with the revision guard of that
/// snapshot. The candidate token names the snapshot's revision and what the candidate adds.
fn load_evidence_in_read_inner(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    publication: Option<RelationshipPublication>,
    sync_peer: Option<AccountId>,
    growth_only: bool,
    scope: EvidenceScope,
    clock_ms: u64,
) -> Result<UntrustedAccountViewEvidence, AccountViewEvidenceStoreError> {
    let (anchor_generation, reduction_anchor) = anchors_in_read(read, account_id, clock_ms)?;
    let governance = governance::snapshot_in_read(read, account_id)?;
    let sources = source_log::account_snapshot_in_read(read, account_id)?
        .into_iter()
        .map(|source| AccountViewSourceChainEvidence {
            selector: source.selector,
            head: source.head,
            operations: source.operations,
        })
        .collect();
    let manifests = manifest::trusted_snapshot_in_read(read, account_id)?;
    #[cfg(any(test, feature = "test-support"))]
    if scope == EvidenceScope::Full {
        FULL_EVIDENCE_LOADS.with(|count| count.set(count.get() + 1));
    }
    let loaded_documents = match scope {
        EvidenceScope::Full => documents::account_view_documents_in_read(read, account_id)?,
        EvidenceScope::Account => documents::account_documents_in_read(read, account_id)?,
    };
    let documents = loaded_documents
        .into_iter()
        .map(|document| AccountViewDocumentEvidence {
            document_id: document.document_id,
            descriptor: document.descriptor,
            revision: document.revision,
            heads: document.heads,
            bytes: document.bytes,
        })
        .collect::<Vec<_>>();
    let origin_descriptors = documents::origins::snapshot_in_read(read, account_id)?;
    let reservations = if scope == EvidenceScope::Full {
        reservation::account_snapshot_in_read(read, account_id)?
            .into_iter()
            .map(|reservation| AccountViewRelationshipReservation {
                document_id: reservation.document_id,
                descriptor: reservation.descriptor,
                materialized: reservation.materialized,
                publication_gate_count: reservation.publication_gate_count,
                hold: reservation.hold,
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    // R-SYNC-4: the view rests on its relationship peers' governance only, one pair each.
    // Space members and every other peer met without a relationship stay out of the evidence,
    // so neither their number nor their writes reach the account view.
    let mut peer_governance = Vec::with_capacity(reservations.len());
    for reservation in &reservations {
        let peer_account = reservation.descriptor.peer_account;
        let persisted = peer_governance::pair_snapshot_in_read(read, account_id, peer_account)
            .map_err(|_| AccountViewEvidenceStoreError::InvalidPeerGovernance)?;
        peer_governance.push(relationship_peer_evidence(
            peer_account,
            persisted,
            manifest::trusted_snapshot_in_read(read, peer_account)?,
        ));
    }
    if let Some(peer_account) = sync_peer
        && peer_account != account_id
        && !peer_governance
            .iter()
            .any(|peer| peer.peer_account == peer_account)
        && let Some(persisted) =
            peer_governance::pair_snapshot_in_read(read, account_id, peer_account)
                .map_err(|_| AccountViewEvidenceStoreError::InvalidPeerGovernance)?
    {
        peer_governance.push(relationship_peer_evidence(
            peer_account,
            Some(persisted),
            manifest::trusted_snapshot_in_read(read, peer_account)?,
        ));
    }
    peer_governance.sort_by_key(|peer| peer.peer_account);
    validate_cross_evidence(
        account_id,
        publication.as_ref(),
        &documents,
        &peer_governance,
        &reservations,
        growth_only,
    )?;
    let prepared_cas = prepared_cas::prepare_in_read(read, account_id, publication.as_ref())?;
    let mut evidence_token = derive_candidate_token(
        account_id,
        prepared_cas.revision(),
        publication.as_ref(),
        sync_peer,
    )?;
    if growth_only {
        evidence_token =
            blake3::derive_key("hub.relationship-growth-candidate.v1", &evidence_token);
    }
    Ok(UntrustedAccountViewEvidence {
        evidence_token,
        growth_only,
        prepared_cas: Some(prepared_cas),
        account_id,
        anchor_generation,
        reduction_anchor,
        publication,
        governance_frontier: governance.frontier,
        governance: governance.operations,
        sources,
        manifests,
        documents,
        origin_descriptors,
        peer_governance,
        reservations,
    })
}

fn relationship_peer_evidence(
    peer_account: AccountId,
    persisted: Option<peer_governance::PeerGovernanceReadSnapshot>,
    manifests: Vec<DeviceManifest>,
) -> AccountViewPeerGovernanceEvidence {
    match persisted {
        Some(persisted) => AccountViewPeerGovernanceEvidence {
            peer_account,
            frontier: Some(persisted.frontier),
            operations: persisted.operations,
            manifests,
        },
        None => AccountViewPeerGovernanceEvidence {
            peer_account,
            frontier: None,
            operations: Vec::new(),
            manifests,
        },
    }
}

pub(crate) fn check_prepared_account_evidence_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedAccountEvidenceCas,
) -> Result<(), AccountViewCheckpointStoreError> {
    prepared_cas::check_in_write(write, prepared)
}

pub(crate) fn check_prepared_account_evidence_in_read(
    read: &redb::ReadTransaction,
    prepared: &PreparedAccountEvidenceCas,
) -> Result<(), AccountViewCheckpointStoreError> {
    prepared_cas::check_in_read(read, prepared)
}

pub(crate) fn check_prepared_revoke_account_evidence_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedRevokeAccountEvidence,
) -> Result<(), AccountViewCheckpointStoreError> {
    if prepared.selector.account_id != prepared.evidence.account_id()
        || prepared.digest != derive_prepared_revoke_account_evidence_digest(prepared)
    {
        return Err(AccountViewCheckpointStoreError::CandidateMismatch);
    }
    prepared_cas::check_in_write(write, &prepared.evidence)?;
    Ok(())
}

fn derive_prepared_revoke_account_evidence_digest(
    prepared: &PreparedRevokeAccountEvidence,
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("hub.prepared-revoke-account-evidence.v1");
    hasher.update(prepared.selector.account_id.as_bytes());
    hasher.update(prepared.selector.device_id.as_bytes());
    hasher.update(&prepared.selector.device_generation.to_be_bytes());
    match prepared.expected_head {
        Some(head) => {
            hasher.update(&[1]);
            hasher.update(&head.source_seq.to_be_bytes());
            hasher.update(head.operation_id.as_bytes());
        }
        None => {
            hasher.update(&[0]);
        }
    }
    hasher.update(&prepared.evidence.digest());
    *hasher.finalize().as_bytes()
}

pub(crate) fn prepare_current_accepted_contact_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<PreparedCurrentAcceptedContact, PreparedCurrentAcceptedContactError> {
    if local_account == peer_account {
        return Err(PreparedCurrentAcceptedContactError::ContactNotAccepted);
    }
    match crate::account_evidence::accepted_status_in_read(read, local_account, peer_account)? {
        Some(true) => {}
        Some(false) => return Err(PreparedCurrentAcceptedContactError::ContactNotAccepted),
        None => return Err(PreparedCurrentAcceptedContactError::AccountViewUnavailable),
    }
    let evidence = prepared_cas::prepare_in_read(read, local_account, None)?;
    let mut prepared = PreparedCurrentAcceptedContact {
        local_account,
        peer_account,
        evidence,
        digest: [0; 32],
        _seal: PreparedCurrentAcceptedContactSeal,
    };
    prepared.digest = derive_prepared_current_accepted_contact_digest(&prepared);
    Ok(prepared)
}

pub(crate) fn check_prepared_current_accepted_contact_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedCurrentAcceptedContact,
) -> Result<(), PreparedCurrentAcceptedContactError> {
    if prepared.local_account == prepared.peer_account
        || prepared.evidence.account_id() != prepared.local_account
    {
        return Err(PreparedCurrentAcceptedContactError::InvalidPrepared);
    }
    prepared_cas::check_sealed_in_write(write, &prepared.evidence).map_err(|error| match error {
        AccountViewCheckpointStoreError::Store(error) => {
            PreparedCurrentAcceptedContactError::Store(error)
        }
        AccountViewCheckpointStoreError::CandidateChanged => {
            PreparedCurrentAcceptedContactError::PreparedStateChanged
        }
        _ => PreparedCurrentAcceptedContactError::InvalidPrepared,
    })
}

pub(crate) fn verify_prepared_current_accepted_contact(
    prepared: &PreparedCurrentAcceptedContact,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<(), PreparedCurrentAcceptedContactError> {
    if local_account == peer_account
        || prepared.local_account != local_account
        || prepared.peer_account != peer_account
        || prepared.evidence.account_id() != local_account
        || prepared.digest != derive_prepared_current_accepted_contact_digest(prepared)
    {
        return Err(PreparedCurrentAcceptedContactError::InvalidPrepared);
    }
    prepared_cas::verify_prepared(&prepared.evidence).map_err(|error| match error {
        AccountViewCheckpointStoreError::Store(error) => {
            PreparedCurrentAcceptedContactError::Store(error)
        }
        _ => PreparedCurrentAcceptedContactError::InvalidPrepared,
    })
}

#[cfg(test)]
impl PreparedCurrentAcceptedContact {
    pub(crate) fn corrupt_digest_for_test(&mut self) {
        self.digest[0] ^= 0xff;
    }
}

fn derive_prepared_current_accepted_contact_digest(
    prepared: &PreparedCurrentAcceptedContact,
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("hub.current-accepted-contact.v1");
    hasher.update(prepared.local_account.as_bytes());
    hasher.update(prepared.peer_account.as_bytes());
    hasher.update(&prepared.evidence.digest());
    *hasher.finalize().as_bytes()
}

fn prepare_accepted_artifact_ingress(
    authority: crate::PreparedArtifactAuthorityIngress,
    contact: PreparedAcceptedArtifactContact,
) -> Result<PreparedAcceptedArtifactIngress, PreparedAcceptedArtifactIngressError> {
    let (local_account, peer_account, contact_digest) = match &contact {
        PreparedAcceptedArtifactContact::Current(current) => {
            (current.local_account, current.peer_account, current.digest)
        }
        PreparedAcceptedArtifactContact::Projected(projected) => (
            projected.local_account,
            projected.peer_account,
            projected.digest,
        ),
    };
    if authority.proposed_governance_frontier().local_account != local_account
        || authority.proposed_governance_frontier().peer_account != peer_account
    {
        return Err(PreparedAcceptedArtifactIngressError::InvalidPrepared);
    }
    let mut prepared = PreparedAcceptedArtifactIngress {
        authority,
        contact,
        digest: [0; 32],
        _seal: PreparedAcceptedArtifactIngressSeal,
    };
    prepared.digest = derive_prepared_accepted_artifact_ingress_digest(
        prepared.authority.proposed_governance_frontier(),
        prepared.authority.digest(),
        contact_digest,
    )?;
    Ok(prepared)
}

pub(crate) fn check_prepared_accepted_artifact_ingress_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedAcceptedArtifactIngress,
    local_account: AccountId,
    peer_account: AccountId,
    packet_id: PacketId,
) -> Result<(), PreparedAcceptedArtifactIngressError> {
    if prepared.authority.packet_id() != packet_id
        || prepared.authority.artifact_subject() != ArtifactSubject::packet(packet_id)
    {
        return Err(PreparedAcceptedArtifactIngressError::InvalidPrepared);
    }
    let contact_digest = match &prepared.contact {
        PreparedAcceptedArtifactContact::Current(current) => {
            if current.local_account != local_account || current.peer_account != peer_account {
                return Err(PreparedAcceptedArtifactIngressError::InvalidPrepared);
            }
            check_prepared_current_accepted_contact_in_write(write, current)
                .map_err(map_prepared_current_accepted_contact_error)?;
            current.digest
        }
        PreparedAcceptedArtifactContact::Projected(projected) => {
            if projected.local_account != local_account || projected.peer_account != peer_account {
                return Err(PreparedAcceptedArtifactIngressError::InvalidPrepared);
            }
            if projected.digest != derive_prepared_projected_accepted_contact_digest(projected)? {
                return Err(PreparedAcceptedArtifactIngressError::InvalidPrepared);
            }
            prepared_cas::check_sealed_in_write(write, &projected.evidence).map_err(|error| {
                match error {
                    AccountViewCheckpointStoreError::Store(error) => {
                        PreparedAcceptedArtifactIngressError::Store(error)
                    }
                    AccountViewCheckpointStoreError::CandidateChanged => {
                        PreparedAcceptedArtifactIngressError::AccountEvidenceCasChanged
                    }
                    error => PreparedAcceptedArtifactIngressError::Checkpoint(error),
                }
            })?;
            projected.digest
        }
    };
    if prepared.digest
        != derive_prepared_accepted_artifact_ingress_digest(
            prepared.authority.proposed_governance_frontier(),
            prepared.authority.digest(),
            contact_digest,
        )?
    {
        return Err(PreparedAcceptedArtifactIngressError::InvalidPrepared);
    }
    Ok(())
}

pub(crate) fn install_prepared_projected_accepted_contact_in_write(
    store: &Store,
    write: &redb::WriteTransaction,
    prepared: &PreparedAcceptedArtifactIngress,
) -> Result<(), PreparedAcceptedArtifactIngressError> {
    let PreparedAcceptedArtifactContact::Projected(projected) = &prepared.contact else {
        return Ok(());
    };
    if prepared.authority.proposed_governance_frontier() != &projected.projected_peer_frontier {
        return Err(PreparedAcceptedArtifactIngressError::InvalidPrepared);
    }
    // Compound ingress does not produce a receipt. Conservative invalidation
    // precedes row replacement and remains safe on a later rollback.
    store
        .account_view_publications
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .invalidate(projected.local_account);
    let previous = rows::read_state_in_write(write, projected.local_account)?;
    let state = rows::state_for_publication(previous.as_ref(), &projected.header, &projected.peers);
    rows::apply_row_set_in_write(write, &projected.header, &projected.peers, &state)?;
    crate::account_blocks::replace_in_write(write, projected.local_account, &projected.blocks)?;
    crate::account_blocks::record_intervals_in_write(
        write,
        projected.local_account,
        &projected.block_intervals,
    )?;
    Ok(())
}

fn derive_prepared_projected_accepted_contact_digest(
    prepared: &PreparedProjectedAcceptedContact,
) -> Result<[u8; 32], PreparedAcceptedArtifactIngressError> {
    let checkpoint = encode_canonical_body(&prepared.checkpoint)
        .map_err(|_| PreparedAcceptedArtifactIngressError::InvalidPrepared)?;
    let frontier = encode_canonical_body(&prepared.projected_peer_frontier)
        .map_err(|_| PreparedAcceptedArtifactIngressError::InvalidPrepared)?;
    let mut hasher = blake3::Hasher::new_derive_key("hub.prepared-projected-accepted-contact.v1");
    hasher.update(prepared.local_account.as_bytes());
    hasher.update(prepared.peer_account.as_bytes());
    hasher.update(&prepared.evidence.digest());
    hasher.update(&prepared.evidence_token);
    hasher.update(&checkpoint);
    hasher.update(&(prepared.blocks.len() as u64).to_be_bytes());
    for (peer_account, block) in &prepared.blocks {
        hasher.update(peer_account.as_bytes());
        hasher.update(block.as_bytes());
    }
    crate::account_blocks::hash_intervals(&mut hasher, &prepared.block_intervals);
    hasher.update(&frontier);
    Ok(*hasher.finalize().as_bytes())
}

fn derive_prepared_accepted_artifact_ingress_digest(
    frontier: &PeerGovernanceFrontier,
    authority_digest: [u8; 32],
    contact_digest: [u8; 32],
) -> Result<[u8; 32], PreparedAcceptedArtifactIngressError> {
    let frontier = encode_canonical_body(frontier)
        .map_err(|_| PreparedAcceptedArtifactIngressError::InvalidPrepared)?;
    let mut hasher = blake3::Hasher::new_derive_key("hub.prepared-accepted-artifact-ingress.v1");
    hasher.update(&frontier);
    hasher.update(&authority_digest);
    hasher.update(&contact_digest);
    Ok(*hasher.finalize().as_bytes())
}

fn map_prepared_current_accepted_contact_error(
    error: PreparedCurrentAcceptedContactError,
) -> PreparedAcceptedArtifactIngressError {
    match error {
        PreparedCurrentAcceptedContactError::Store(error) => {
            PreparedAcceptedArtifactIngressError::Store(error)
        }
        PreparedCurrentAcceptedContactError::AccountViewUnavailable => {
            PreparedAcceptedArtifactIngressError::AccountViewUnavailable
        }
        PreparedCurrentAcceptedContactError::ContactNotAccepted => {
            PreparedAcceptedArtifactIngressError::ContactNotAccepted
        }
        PreparedCurrentAcceptedContactError::PreparedStateChanged => {
            PreparedAcceptedArtifactIngressError::AccountEvidenceCasChanged
        }
        PreparedCurrentAcceptedContactError::InvalidPrepared => {
            PreparedAcceptedArtifactIngressError::InvalidPrepared
        }
    }
}

/// A candidate's identity: its account, the evidence revision it was read at, and what it holds
/// beyond the stored evidence. A validated checkpoint carries it, so a checkpoint is published
/// only with the candidate it was validated from.
fn derive_candidate_token(
    account_id: AccountId,
    revision: u64,
    publication: Option<&RelationshipPublication>,
    sync_peer: Option<AccountId>,
) -> Result<[u8; 32], AccountViewEvidenceStoreError> {
    let mut hasher = blake3::Hasher::new_derive_key("hub.account-view-candidate-token.v1");
    hasher.update(account_id.as_bytes());
    hasher.update(&revision.to_be_bytes());
    match publication {
        Some(publication) => {
            hasher.update(&[1]);
            hash_canonical(&mut hasher, publication)?;
        }
        None => {
            hasher.update(&[0]);
        }
    }
    match sync_peer {
        Some(peer_account) => {
            hasher.update(&[1]);
            hasher.update(peer_account.as_bytes());
        }
        None => {
            hasher.update(&[0]);
        }
    }
    Ok(*hasher.finalize().as_bytes())
}

/// The token of a candidate that a peer's proposed governance was projected into.
fn derive_projected_token(
    candidate_token: [u8; 32],
    projected: &AccountViewPeerGovernanceEvidence,
) -> Result<[u8; 32], AccountViewEvidenceStoreError> {
    let mut hasher =
        blake3::Hasher::new_derive_key("hub.account-view-projected-candidate-token.v1");
    hasher.update(&candidate_token);
    hash_peer_governance(&mut hasher, projected)?;
    Ok(*hasher.finalize().as_bytes())
}

fn hash_peer_governance(
    hasher: &mut blake3::Hasher,
    peer: &AccountViewPeerGovernanceEvidence,
) -> Result<(), AccountViewEvidenceStoreError> {
    hasher.update(peer.peer_account.as_bytes());
    match &peer.frontier {
        Some(frontier) => {
            hasher.update(&[1]);
            hash_canonical(hasher, frontier)?;
        }
        None => {
            hasher.update(&[0]);
        }
    };
    hash_len(hasher, peer.operations.len());
    for operation in &peer.operations {
        hash_canonical(hasher, operation)?;
    }
    hash_len(hasher, peer.manifests.len());
    for manifest in &peer.manifests {
        hash_canonical(hasher, manifest)?;
    }
    Ok(())
}

/// The full evidence token, the test oracle of the evidence revision (see
/// [`record_evidence_oracle`]): a hash of every row the evidence loader read.
#[cfg(test)]
fn derive_evidence_token(
    evidence: &UntrustedAccountViewEvidence,
) -> Result<[u8; 32], AccountViewEvidenceStoreError> {
    let mut hasher = blake3::Hasher::new_derive_key("hub.account-view-evidence-token.v1");
    hasher.update(evidence.account_id.as_bytes());
    if let Some(publication) = &evidence.publication {
        hasher.update(&[1]);
        hash_canonical(&mut hasher, publication)?;
    } else {
        hasher.update(&[0]);
    }
    hash_len(&mut hasher, evidence.governance_frontier.len());
    for operation_id in &evidence.governance_frontier {
        hasher.update(operation_id.as_bytes());
    }
    hash_len(&mut hasher, evidence.governance.len());
    for operation in &evidence.governance {
        hash_canonical(&mut hasher, operation)?;
    }
    hash_len(&mut hasher, evidence.sources.len());
    for source in &evidence.sources {
        hasher.update(source.selector.account_id.as_bytes());
        hasher.update(source.selector.device_id.as_bytes());
        hasher.update(&source.selector.device_generation.to_be_bytes());
        hasher.update(&source.head.source_seq.to_be_bytes());
        hasher.update(source.head.operation_id.as_bytes());
        hash_len(&mut hasher, source.operations.len());
        for operation in &source.operations {
            hash_canonical(&mut hasher, operation)?;
        }
    }
    hash_len(&mut hasher, evidence.manifests.len());
    for manifest in &evidence.manifests {
        hash_canonical(&mut hasher, manifest)?;
    }
    hash_len(&mut hasher, evidence.origin_descriptors.len());
    for descriptor in &evidence.origin_descriptors {
        hash_canonical(&mut hasher, descriptor)?;
    }
    hash_len(&mut hasher, evidence.documents.len());
    for document in &evidence.documents {
        hasher.update(document.document_id.as_bytes());
        hasher.update(&document.revision.to_be_bytes());
        hash_canonical(&mut hasher, &document.descriptor)?;
        hash_len(&mut hasher, document.heads.len());
        for head in &document.heads {
            hasher.update(head);
        }
        hasher.update(blake3::hash(&document.bytes).as_bytes());
    }
    hash_len(&mut hasher, evidence.peer_governance.len());
    for peer in &evidence.peer_governance {
        hash_peer_governance(&mut hasher, peer)?;
    }
    hash_len(&mut hasher, evidence.reservations.len());
    for reservation in &evidence.reservations {
        hasher.update(reservation.document_id.as_bytes());
        hash_canonical(&mut hasher, &reservation.descriptor)?;
        hasher.update(&[u8::from(reservation.materialized)]);
        hasher.update(&reservation.publication_gate_count.to_be_bytes());
        if let Some(hold) = &reservation.hold {
            hasher.update(&[1]);
            hash_canonical(&mut hasher, hold)?;
        } else {
            hasher.update(&[0]);
        }
    }
    Ok(*hasher.finalize().as_bytes())
}

fn hash_len(hasher: &mut blake3::Hasher, value: usize) {
    hasher.update(&u64::try_from(value).unwrap_or(u64::MAX).to_be_bytes());
}

fn hash_canonical<T: hub_core::codec::CanonicalBody>(
    hasher: &mut blake3::Hasher,
    value: &T,
) -> Result<(), AccountViewEvidenceStoreError> {
    let bytes = encode_canonical_body(value)
        .map_err(|_| AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
    hash_len(hasher, bytes.len());
    hasher.update(&bytes);
    Ok(())
}

/// Checks the currently materialized relationship view inside the caller's
/// write transaction. Missing or invalid checkpoints fail closed, except that
/// with no current view a contact the last published view accepted stands
/// while neither the account's own evidence nor the pair's has changed since
/// (MEDIUM-4, [`crate::account_evidence`]): a burst of other relationship
/// peers' evidence writes leaves no view to publish, and only those writes
/// moved the evidence.
pub(crate) fn require_accepted_contact_in_write(
    write: &WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<(), AcceptedContactInWriteError> {
    if local_account == peer_account {
        return Err(AcceptedContactInWriteError::NotAccepted);
    }
    // The row and its dirty mark are read in this enqueue's own write.
    match crate::account_evidence::accepted_status_in_write(write, local_account, peer_account)? {
        Some(true) => Ok(()),
        Some(false) => Err(AcceptedContactInWriteError::NotAccepted),
        None => Err(AcceptedContactInWriteError::AccountViewUnavailable),
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum AcceptedContactInWriteError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("current account-view checkpoint is unavailable")]
    AccountViewUnavailable,
    #[error("peer is not an accepted contact in the current account view")]
    NotAccepted,
}

store_error_from_redb!(AcceptedContactInWriteError);

#[derive(Debug, thiserror::Error)]
pub(crate) enum PreparedCurrentAcceptedContactError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("current account-view checkpoint is unavailable")]
    AccountViewUnavailable,
    #[error("peer is not an accepted contact in the current account view")]
    ContactNotAccepted,
    #[error("accepted-contact prepared state changed before commit")]
    PreparedStateChanged,
    #[error("accepted-contact prepared transition is invalid")]
    InvalidPrepared,
}

store_error_from_redb!(PreparedCurrentAcceptedContactError);

pub(crate) fn validate_checkpoint_candidate_shape(
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    candidate: &UntrustedAccountViewEvidence,
) -> Result<(), AccountViewCheckpointStoreError> {
    if candidate.growth_only {
        return Err(AccountViewCheckpointStoreError::CandidateMismatch);
    }
    validate_growth_candidate_shape(checkpoint, candidate)
}

pub(crate) fn validate_growth_candidate_shape(
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    candidate: &UntrustedAccountViewEvidence,
) -> Result<(), AccountViewCheckpointStoreError> {
    // Trusted source heads are reducer output over both local source logs and
    // synchronized account documents. They are bound by the validated
    // checkpoint's evidence token and the exact source/document CAS guards;
    // the local source-log rows are not a one-to-one source-head catalog.
    if checkpoint.frontier.governance_heads.as_slice() != candidate.governance_frontier
        || checkpoint.frontier.documents.len() != candidate.documents.len()
        || checkpoint
            .frontier
            .documents
            .as_slice()
            .iter()
            .zip(&candidate.documents)
            .any(|(frontier, evidence)| {
                frontier.document_id != evidence.document_id
                    || frontier.descriptor != evidence.descriptor
                    || frontier.revision != evidence.revision
                    || frontier.heads.as_slice() != evidence.heads
            })
        || checkpoint.frontier.peer_governance.len() != candidate.peer_governance.len()
    {
        return Err(AccountViewCheckpointStoreError::CandidateMismatch);
    }
    for (frontier, evidence) in checkpoint
        .frontier
        .peer_governance
        .as_slice()
        .iter()
        .zip(&candidate.peer_governance)
    {
        let expected = match &evidence.frontier {
            Some(expected) => expected.clone(),
            None => empty_peer_frontier(candidate.account_id, evidence.peer_account)?,
        };
        if *frontier != expected {
            return Err(AccountViewCheckpointStoreError::CandidateMismatch);
        }
    }
    Ok(())
}

fn empty_peer_frontier(
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<PeerGovernanceFrontier, AccountViewCheckpointStoreError> {
    let body = PeerGovernanceEvidenceSetHashBody::new(local_account, peer_account, Vec::new())
        .map_err(|_| AccountViewCheckpointStoreError::CandidateMismatch)?;
    Ok(PeerGovernanceFrontier {
        version: hub_core::wire::WireVersion::new(),
        local_account,
        peer_account,
        revision: 0,
        evidence_set_hash: derive_peer_governance_evidence_set_hash(&body)
            .map_err(|_| AccountViewCheckpointStoreError::CandidateMismatch)?,
        record_count: 0,
        canonical_bytes: 0,
        refresh_required: true,
    })
}

fn validate_cross_evidence(
    account_id: AccountId,
    publication: Option<&RelationshipPublication>,
    documents: &[AccountViewDocumentEvidence],
    peer_governance: &[AccountViewPeerGovernanceEvidence],
    reservations: &[AccountViewRelationshipReservation],
    growth_only: bool,
) -> Result<(), AccountViewEvidenceStoreError> {
    if !documents
        .windows(2)
        .all(|pair| pair[0].document_id < pair[1].document_id)
        || !peer_governance
            .windows(2)
            .all(|pair| pair[0].peer_account < pair[1].peer_account)
        || !reservations
            .windows(2)
            .all(|pair| pair[0].document_id < pair[1].document_id)
    {
        return Err(AccountViewEvidenceStoreError::InvalidCrossEvidence);
    }
    if let Some(publication) = publication {
        let reservation = reservations
            .iter()
            .find(|reservation| reservation.document_id == publication.document_id)
            .ok_or(AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
        let document = documents
            .iter()
            .find(|document| document.document_id == publication.document_id)
            .ok_or(AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
        let target_peer = peer_governance
            .iter()
            .find(|peer| peer.peer_account == reservation.descriptor.peer_account)
            .ok_or(AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
        if !reservation.materialized
            || reservation.publication_gate_count == 0
            || reservation.descriptor.owner_account != account_id
            || document.revision < publication.published_document_revision
            || document.descriptor.relationship.as_ref() != Some(&reservation.descriptor)
            || target_peer.frontier.is_none()
            || target_peer.operations.is_empty()
        {
            return Err(AccountViewEvidenceStoreError::InvalidCrossEvidence);
        }
    } else if !growth_only {
        if reservations
            .iter()
            .any(|reservation| reservation.descriptor.owner_account != account_id)
        {
            return Err(AccountViewEvidenceStoreError::InvalidCrossEvidence);
        }
        // SW-23: a relationship publication in flight holds its gate until its own view is
        // published; an ordinary candidate waits for that.
        if reservations
            .iter()
            .any(|reservation| reservation.publication_gate_count != 0)
        {
            return Err(AccountViewEvidenceStoreError::PublicationInFlight);
        }
    }
    for reservation in reservations {
        let document = documents
            .binary_search_by_key(&reservation.document_id, |document| document.document_id)
            .ok()
            .map(|index| &documents[index]);
        if reservation.materialized != document.is_some()
            || document.is_some_and(|document| {
                document.descriptor.relationship.as_ref() != Some(&reservation.descriptor)
            })
        {
            return Err(AccountViewEvidenceStoreError::InvalidCrossEvidence);
        }
    }
    for document in documents
        .iter()
        .filter(|document| document.descriptor.relationship.is_some())
    {
        if reservations
            .binary_search_by_key(&document.document_id, |reservation| reservation.document_id)
            .is_err()
        {
            return Err(AccountViewEvidenceStoreError::InvalidCrossEvidence);
        }
    }
    let reservation_peers = reservations
        .iter()
        .map(|reservation| reservation.descriptor.peer_account)
        .collect::<std::collections::BTreeSet<_>>();
    let frontier_peers = peer_governance
        .iter()
        .map(|peer| peer.peer_account)
        .collect::<std::collections::BTreeSet<_>>();
    if !reservation_peers.is_subset(&frontier_peers)
        || peer_governance.iter().any(|peer| {
            peer.frontier.as_ref().is_some_and(|frontier| {
                frontier.local_account != account_id || frontier.peer_account != peer.peer_account
            }) || peer.frontier.is_none() && !peer.operations.is_empty()
        })
    {
        return Err(AccountViewEvidenceStoreError::InvalidCrossEvidence);
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum AccountViewEvidenceStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Governance(#[from] GovernanceStoreError),
    #[error(transparent)]
    Source(#[from] SourceStoreError),
    #[error(transparent)]
    Manifest(#[from] ManifestStoreError),
    #[error(transparent)]
    Document(#[from] DocumentStoreError),
    #[error(transparent)]
    Relationship(#[from] RelationshipStoreError),
    #[error("published relationship marker is missing")]
    MissingPublication,
    #[error("relationship publication marker is invalid")]
    InvalidPublication,
    #[error("peer-governance snapshot is invalid")]
    InvalidPeerGovernance,
    #[error("account-view evidence snapshot has inconsistent cross references")]
    InvalidCrossEvidence,
    #[error("a relationship publication is in flight; its account view is not published yet")]
    PublicationInFlight,
}

store_error_from_redb!(AccountViewEvidenceStoreError);

#[derive(Debug, thiserror::Error)]
pub enum AccountViewCheckpointStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Governance(#[from] GovernanceStoreError),
    #[error(transparent)]
    Source(#[from] SourceStoreError),
    #[error(transparent)]
    Manifest(#[from] ManifestStoreError),
    #[error(transparent)]
    Document(#[from] DocumentStoreError),
    #[error(transparent)]
    Relationship(#[from] RelationshipStoreError),
    #[error(transparent)]
    PairingCatchUp(Box<crate::PairingCatchUpStoreError>),
    #[error("account-view publication candidate changed")]
    CandidateChanged,
    #[error("account-view checkpoint does not match its publication candidate")]
    CandidateMismatch,
    #[error("account-view checkpoint is invalid")]
    InvalidCheckpoint,
    #[error("relationship publication marker is invalid")]
    InvalidPublication,
    #[error("relationship publication usage does not cover its marker")]
    UsageMismatch,
    #[error("peer-governance evidence is invalid")]
    PeerGovernance,
}

store_error_from_redb!(AccountViewCheckpointStoreError);

impl From<crate::PairingCatchUpStoreError> for AccountViewCheckpointStoreError {
    fn from(error: crate::PairingCatchUpStoreError) -> Self {
        Self::PairingCatchUp(Box::new(error))
    }
}

impl From<crate::peer_governance::PeerGovernanceStoreError> for AccountViewCheckpointStoreError {
    fn from(_: crate::peer_governance::PeerGovernanceStoreError) -> Self {
        Self::PeerGovernance
    }
}

/// Test-only: a write of `account_id`'s account-view evidence that changes none of it, which drops
/// the stored view as every evidence write does.
#[cfg(any(test, feature = "test-support"))]
pub fn touch_account_evidence_for_test(store: &Store, account_id: AccountId) {
    let write = store.database().begin_write().unwrap();
    crate::account_evidence::touch_account_in_write(&write, account_id).unwrap();
    write.commit().unwrap();
}

/// Test-only: the stored bytes of `account_id`'s current account-view checkpoint row.
#[cfg(any(test, feature = "test-support"))]
pub fn checkpoint_row_bytes(store: &Store, account_id: AccountId) -> Option<usize> {
    let read = store.database().begin_read().unwrap();
    let header = rows::read_header(&read, account_id).unwrap()?;
    let state = rows::read_state(&read, account_id).unwrap()?;
    let mut bytes = rows::encoded_len(&header) + rows::encoded_len(&state);
    for (_, row) in rows::peer_rows(&read, account_id).unwrap() {
        bytes += rows::encoded_len(&row);
    }
    Some(bytes)
}

/// Installs trusted projection fixtures with the same certificate/fences as real publication.
#[cfg(any(test, feature = "test-support"))]
pub fn install_account_checkpoint_for_test(store: &Store, checkpoint: &AccountViewCheckpoint) {
    checkpoint.validate_integrity().unwrap();
    let write = store.database().begin_write().unwrap();
    let (header, peers) = rows::row_set_from_checkpoint(checkpoint).unwrap();
    let previous = rows::read_state_in_write(&write, checkpoint.account_id).unwrap();
    let state = rows::state_for_publication(previous.as_ref(), &header, &peers);
    rows::apply_row_set_in_write(&write, &header, &peers, &state).unwrap();
    write.commit().unwrap();
    store.account_view_fold.patch(
        checkpoint.account_id,
        state,
        HeaderPatch::Replaced(std::sync::Arc::new(header)),
        peers
            .into_iter()
            .map(|(peer, row)| (peer, Some(std::sync::Arc::new(row))))
            .collect(),
    );
}
/// Test-only: whether a projection source still pins the account's fold peer map.
#[cfg(any(test, feature = "test-support"))]
pub fn account_view_peers_shared_for_test(store: &Store, account_id: AccountId) -> bool {
    store.account_view_fold.peers_shared_for_test(account_id)
}

/// Test-only: holds one relationship publication gate on the pair, as a staged publication does.
#[cfg(any(test, feature = "test-support"))]
pub fn hold_relationship_publication_gate_for_test(
    store: &Store,
    local: AccountId,
    peer: AccountId,
) {
    let write = store.database().begin_write().unwrap();
    crate::relationship::reservation::hold_publication_gate_for_test(&write, local, peer);
    write.commit().unwrap();
}

#[cfg(any(test, feature = "test-support"))]
pub fn reserve_relationship_peers_for_test(store: &Store, local: AccountId, peers: &[AccountId]) {
    let write = store.database().begin_write().unwrap();
    for peer in peers {
        crate::relationship::reservation::install_reserved_for_test(&write, local, *peer);
        crate::relationship::reservation::install_materialized_for_test(
            &write,
            &RelationshipDocumentIdBody {
                version: hub_core::wire::WireVersion::new(),
                owner_account: local,
                peer_account: *peer,
                generation: 1,
            },
        );
    }
    write.commit().unwrap();
}

#[cfg(test)]
mod audit_tests {
    use super::*;
    use hub_core::{
        account_view::{
            AccountEvidenceFrontier, AccountGovernanceHeads, AccountPeerGovernanceFrontiers,
            AccountViewCheckpoint, AccountViewIdBody, AccountViewSnapshot,
            TrustedRelationshipLaneHeads, derive_account_view_id,
        },
        bounded::BoundedVec,
        governance::{GovernanceEnvelope, GovernanceRefs},
        ids::{AccountId, IrohEndpointId},
        view::SpaceDirectoryViews,
        wire::WireVersion,
    };
    use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
    use hub_viewbase::{ManifestCatalog, ValidatedManifest, validate_complete_governance};

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            self.0 = self.0.wrapping_add(1);
            destination.fill(self.0);
            Ok(())
        }
    }

    struct Fixture {
        account: AccountId,
        checkpoint: AccountViewCheckpoint,
    }

    impl Fixture {
        fn install(store: &Store) -> Self {
            let root = AccountMnemonic::generate(&mut PatternEntropy(1))
                .unwrap()
                .derive_root_signing_key()
                .unwrap();
            let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
            let operations = vec![
                root.authorize_device(
                    &device,
                    IrohEndpointId::from_bytes([31; 32]),
                    GovernanceRefs::new(Vec::new()).unwrap(),
                    0,
                )
                .unwrap(),
            ];
            let validated = validated_manifest(&operations);
            let manifest = validated.manifest().clone();
            store
                .governance()
                .merge_closure(&operations, manifest.id_body.governance_heads.as_slice())
                .unwrap();
            store.manifests().put_trusted(&validated).unwrap();

            let account = root.account_id();
            let governance_heads = manifest.id_body.governance_heads.as_slice().to_vec();
            let id_body = AccountViewIdBody {
                version: WireVersion::new(),
                account_id: account,
                manifest,
                source_heads: BoundedVec::new(Vec::new()).unwrap(),
                relationship_heads: TrustedRelationshipLaneHeads::new(Vec::new()).unwrap(),
                profile: None,
                contacts: BoundedVec::new(Vec::new()).unwrap(),
                space_directory: SpaceDirectoryViews::new(Vec::new()).unwrap(),
            };
            let checkpoint = AccountViewCheckpoint {
                version: WireVersion::new(),
                account_id: account,
                frontier: AccountEvidenceFrontier {
                    version: WireVersion::new(),
                    account_id: account,
                    governance_heads: AccountGovernanceHeads::new(governance_heads).unwrap(),
                    source_heads: BoundedVec::new(Vec::new()).unwrap(),
                    documents: BoundedVec::new(Vec::new()).unwrap(),
                    peer_governance: AccountPeerGovernanceFrontiers::new(Vec::new()).unwrap(),
                },
                snapshot: AccountViewSnapshot {
                    version: WireVersion::new(),
                    view_id: derive_account_view_id(&id_body).unwrap(),
                    id_body,
                },
            };
            checkpoint.validate_integrity().unwrap();
            put_trusted_checkpoint_for_test(store, &checkpoint);
            Self {
                account,
                checkpoint,
            }
        }
    }

    fn validated_manifest(operations: &[GovernanceEnvelope]) -> ValidatedManifest {
        let authority =
            validate_complete_governance(operations[0].unsigned.id_body.account_id, operations)
                .unwrap()
                .authority_snapshot()
                .unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(authority.manifest(), operations)
            .unwrap();
        catalog
            .validated_manifest(authority.manifest().manifest_id)
            .unwrap()
    }

    /// HIGH: the repair must not decode the corrupt peer row it is about to delete.
    #[test]
    fn account_view_repair_removes_an_undecodable_peer_row() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let fixture = Fixture::install(&store);
        let peer = AccountId::from_bytes([88; 32]);
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::ACCOUNT_VIEW_PEERS)
            .unwrap()
            .insert(
                rows::peer_key(fixture.account, peer).as_slice(),
                b"invalid".as_slice(),
            )
            .unwrap();
        write.commit().unwrap();
        assert!(audit(&store.database()).is_err());

        drop_invalid_checkpoints(&store.database()).unwrap();
        audit(&store.database()).unwrap();
        let read = store.database().begin_read().unwrap();
        assert!(
            read.open_table(schema::ACCOUNT_VIEW_PEERS)
                .unwrap()
                .get(rows::peer_key(fixture.account, peer).as_slice())
                .unwrap()
                .is_none(),
            "the corrupt row is deleted"
        );
        assert!(
            rows::read_dirty_mark(&read, fixture.account, peer)
                .unwrap()
                .is_some(),
            "the corrupt peer is marked dirty so the next refresh rebuilds it"
        );
    }

    #[test]
    fn account_view_audit_rejects_an_invalid_header_and_the_repair_drops_only_it() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let fixture = Fixture::install(&store);
        audit(&store.database()).unwrap();

        let other = AccountId::from_bytes([77; 32]);
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::ACCOUNT_VIEW_HEADER)
            .unwrap()
            .insert(other.as_bytes().as_slice(), b"invalid".as_slice())
            .unwrap();
        write
            .open_table(schema::ACCOUNT_VIEW_STATE)
            .unwrap()
            .insert(other.as_bytes().as_slice(), b"invalid".as_slice())
            .unwrap();
        write
            .open_table(schema::ACCOUNT_EVIDENCE_REVISION)
            .unwrap()
            .insert([7_u8; 3].as_slice(), 1)
            .unwrap();
        write.commit().unwrap();
        assert!(audit(&store.database()).is_err());

        drop_invalid_checkpoints(&store.database()).unwrap();
        audit(&store.database()).unwrap();
        assert_eq!(
            store
                .account_views()
                .materialize_current_checkpoint(fixture.account)
                .unwrap(),
            Some(std::sync::Arc::new(fixture.checkpoint))
        );
        let read = store.database().begin_read().unwrap();
        assert!(
            read.open_table(schema::ACCOUNT_VIEW_HEADER)
                .unwrap()
                .get(other.as_bytes().as_slice())
                .unwrap()
                .is_none()
        );
        assert!(
            read.open_table(schema::ACCOUNT_VIEW_STATE)
                .unwrap()
                .get(other.as_bytes().as_slice())
                .unwrap()
                .is_none()
        );
    }
}
