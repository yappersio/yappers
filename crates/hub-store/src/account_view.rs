use std::collections::{BTreeMap, HashSet};
#[cfg(any(test, feature = "test-support"))]
thread_local! { static CHECKPOINT_DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
#[cfg(any(test, feature = "test-support"))]
pub fn take_account_checkpoint_decodes_for_test() -> usize {
    CHECKPOINT_DECODES.with(|count| count.replace(0))
}

use hub_core::{
    account_view::AccountViewCheckpoint,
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
    relationship_store::{
        RelationshipPeerHold, RelationshipQuarantineFrontier, RelationshipSelectorQuarantine,
        StoredRelationshipLaneQuarantine,
    },
    sender_authority::ArtifactSubject,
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
    relationship::{keys, quarantine, reservation},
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
    #[error("current account-view checkpoint is invalid")]
    InvalidAccountView,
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
    pub retired: bool,
    pub document_id: DocumentId,
    pub descriptor: RelationshipDocumentIdBody,
    pub materialized: bool,
    pub publication_gate_count: u32,
    pub hold: Option<RelationshipPeerHold>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UntrustedAccountViewEvidence {
    /// This candidate's identity: its account, the evidence revision it was read at and what
    /// it adds to the stored evidence. The checkpoint validated from it carries it.
    evidence_token: [u8; 32],
    growth_only: bool,
    prepared_cas: Option<prepared_cas::PreparedAccountEvidenceCas>,
    account_id: AccountId,
    /// AP-5: the account-checkpoint operation the last published view applied.
    applied_checkpoint: Option<OperationId>,
    publication: Option<RelationshipPublication>,
    governance_frontier: Vec<GovernanceOpId>,
    governance: Vec<GovernanceEnvelope>,
    sources: Vec<AccountViewSourceChainEvidence>,
    manifests: Vec<DeviceManifest>,
    documents: Vec<AccountViewDocumentEvidence>,
    origin_descriptors: Vec<hub_core::governance::DocumentIdBody>,
    quarantine_frontier: RelationshipQuarantineFrontier,
    lane_quarantine: Vec<StoredRelationshipLaneQuarantine>,
    selector_quarantine: Vec<RelationshipSelectorQuarantine>,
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
    /// AP-5: the account-checkpoint operation the last published view applied.
    pub fn applied_checkpoint(&self) -> Option<OperationId> {
        self.applied_checkpoint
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
    pub fn quarantine_frontier(&self) -> &RelationshipQuarantineFrontier {
        &self.quarantine_frontier
    }
    pub fn lane_quarantine(&self) -> &[StoredRelationshipLaneQuarantine] {
        &self.lane_quarantine
    }
    pub fn selector_quarantine(&self) -> &[RelationshipSelectorQuarantine] {
        &self.selector_quarantine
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
            || checkpoint.frontier.quarantine != self.quarantine_frontier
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
        .validate_and_insert_from_trusted_anchor_batch(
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
        evidence.applied_checkpoint(),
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
    pub checkpoint: Option<AccountViewCheckpoint>,
    pub governance_frontier: Vec<GovernanceOpId>,
    pub governance_operations: Vec<GovernanceEnvelope>,
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read()?;
    let table = read.open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)?;
    let mut count = 0_usize;
    for entry in table.iter()? {
        let (key, value) = entry?;
        count = count
            .checked_add(1)
            .filter(|count| *count <= 4_096)
            .ok_or(StoreError::Corrupt(
                "account-view checkpoint count exceeds account bound",
            ))?;
        if !valid_checkpoint_row(key.value(), value.value()) {
            return Err(StoreError::Corrupt("account-view checkpoint is invalid"));
        }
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
    for entry in read
        .open_table(schema::ACCOUNT_VIEW_ACCEPTED_CONTACTS)?
        .iter()?
    {
        let (key, value) = entry?;
        if !valid_accepted_contacts_row(key.value(), value.value()) {
            return Err(StoreError::Corrupt("accepted-contact record is invalid"));
        }
    }
    for entry in read
        .open_table(schema::ACCOUNT_VIEW_ACCEPTED_PEERS)?
        .iter()?
    {
        let (key, value) = entry?;
        if !crate::account_evidence::valid_accepted_peer_row(key.value(), value.value()) {
            return Err(StoreError::Corrupt(
                "accepted-contact keyed certificate is invalid",
            ));
        }
    }
    for entry in read
        .open_table(schema::ACCOUNT_VIEW_TOUCHED_PAIRS)?
        .iter()?
    {
        let (key, value) = entry?;
        if !valid_touched_pair_row(key.value(), value.value()) {
            return Err(StoreError::Corrupt("touched relationship pair is invalid"));
        }
    }
    Ok(())
}

/// MEDIUM-4: an accepted-contact record keyed by its account.
fn valid_accepted_contacts_row(key: &[u8], value: &[u8]) -> bool {
    key.len() == AccountId::BYTE_LEN && crate::account_evidence::valid_accepted_contacts(value)
}

/// MEDIUM-4: a touched pair, keyed by its local account and peer, with no value.
fn valid_touched_pair_row(key: &[u8], value: &[u8]) -> bool {
    key.len() == 2 * AccountId::BYTE_LEN && value.is_empty()
}

/// A checkpoint row that decodes, passes its integrity check and names its key's account.
fn valid_checkpoint_row(key: &[u8], value: &[u8]) -> bool {
    <[u8; AccountId::BYTE_LEN]>::try_from(key)
        .ok()
        .map(AccountId::from_bytes)
        .is_some_and(|account_id| {
            decode_canonical_body::<AccountViewCheckpoint>(value).is_ok_and(|checkpoint| {
                checkpoint.validate_integrity().is_ok() && checkpoint.account_id == account_id
            })
        })
}

/// The repair after a failed [`audit`] (R-STORE-3): a checkpoint is derived from the account's
/// sources, so every checkpoint row that fails the audit's row checks is dropped, and the next
/// read of its view rebuilds it. A revision row whose key names no account is dropped too, and
/// so is an invalid accepted-contact record or touched pair (MEDIUM-4), with the accepted-contact
/// record of every account whose checkpoint was dropped: the next published view records it
/// again. Valid accounts are untouched.
pub(crate) fn drop_invalid_checkpoints(database: &redb::Database) -> Result<(), StoreError> {
    // Picked and deleted in one write transaction, so a checkpoint published meanwhile is
    // judged as it is when deleted (R-STORE-9).
    let write = crate::durable_write(database)?;
    let mut stale_checkpoints = Vec::new();
    for entry in write.open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)?.iter()? {
        let (key, value) = entry?;
        if !valid_checkpoint_row(key.value(), value.value()) {
            stale_checkpoints.push(key.value().to_vec());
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
    let mut stale_accepted = stale_checkpoints.clone();
    for entry in write
        .open_table(schema::ACCOUNT_VIEW_ACCEPTED_CONTACTS)?
        .iter()?
    {
        let (key, value) = entry?;
        if !valid_accepted_contacts_row(key.value(), value.value()) {
            stale_accepted.push(key.value().to_vec());
        }
    }
    let mut stale_peer_rows = Vec::new();
    for entry in write
        .open_table(schema::ACCOUNT_VIEW_ACCEPTED_PEERS)?
        .iter()?
    {
        let (key, value) = entry?;
        if !crate::account_evidence::valid_accepted_peer_row(key.value(), value.value()) {
            stale_peer_rows.push(key.value().to_vec());
            if key.value().len() >= 32 {
                stale_checkpoints.push(key.value()[..32].to_vec());
                stale_accepted.push(key.value()[..32].to_vec());
            }
        }
    }
    let mut stale_pairs = Vec::new();
    for entry in write
        .open_table(schema::ACCOUNT_VIEW_TOUCHED_PAIRS)?
        .iter()?
    {
        let (key, value) = entry?;
        if !valid_touched_pair_row(key.value(), value.value()) {
            stale_pairs.push(key.value().to_vec());
        }
    }
    if stale_checkpoints.is_empty()
        && stale_revisions.is_empty()
        && stale_accepted.is_empty()
        && stale_pairs.is_empty()
        && stale_peer_rows.is_empty()
    {
        return Ok(());
    }
    {
        let mut checkpoints = write.open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)?;
        for key in &stale_checkpoints {
            checkpoints.remove(key.as_slice())?;
        }
        let mut revisions = write.open_table(schema::ACCOUNT_EVIDENCE_REVISION)?;
        for key in &stale_revisions {
            revisions.remove(key.as_slice())?;
        }
        let mut accepted = write.open_table(schema::ACCOUNT_VIEW_ACCEPTED_CONTACTS)?;
        for key in &stale_accepted {
            accepted.remove(key.as_slice())?;
            write
                .open_table(schema::ACCOUNT_VIEW_ACCEPTED_PEERS)?
                .remove(key.as_slice())?;
        }
        for key in &stale_peer_rows {
            write
                .open_table(schema::ACCOUNT_VIEW_ACCEPTED_PEERS)?
                .remove(key.as_slice())?;
        }
        let mut pairs = write.open_table(schema::ACCOUNT_VIEW_TOUCHED_PAIRS)?;
        for key in &stale_pairs {
            pairs.remove(key.as_slice())?;
        }
    }
    write.commit()?;
    Ok(())
}

impl<'store> AccountViewRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    /// One point read of the durable evidence revision. Derived checkpoint
    /// publication does not move it; source, authority and document writes do.
    pub fn evidence_revision(&self, account_id: AccountId) -> Result<u64, StoreError> {
        let read = self.store.database().begin_read()?;
        crate::account_evidence::revision_in_read(&read, account_id)
    }

    /// AP-5: the account-checkpoint operation this account's last published view applied.
    pub fn applied_checkpoint(
        &self,
        account_id: AccountId,
    ) -> Result<Option<OperationId>, AccountViewCheckpointStoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::ACCOUNT_APPLIED_CHECKPOINTS)?;
        let Some(value) = table.get(account_id.as_bytes().as_slice())? else {
            return Ok(None);
        };
        let bytes: [u8; 32] = value.value().try_into().map_err(|_| {
            AccountViewCheckpointStoreError::Store(StoreError::Corrupt(
                "applied account checkpoint is not an operation id",
            ))
        })?;
        Ok(Some(OperationId::from_bytes(bytes)))
    }

    /// AP-5: records the checkpoint a restored backup applied, so the first rebuild of a new
    /// device keeps the rotation the backup carried before its publication replaces it.
    pub fn seed_applied_checkpoint(
        &self,
        account_id: AccountId,
        applied: Option<OperationId>,
    ) -> Result<(), AccountViewCheckpointStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::ACCOUNT_APPLIED_CHECKPOINTS)?;
            match applied {
                Some(checkpoint_id) => {
                    table.insert(
                        account_id.as_bytes().as_slice(),
                        checkpoint_id.as_bytes().as_slice(),
                    )?;
                }
                None => {
                    table.remove(account_id.as_bytes().as_slice())?;
                }
            }
        }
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
        Ok(read
            .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)?
            .get(receipt.account_id().as_bytes().as_slice())?
            .is_some())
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
                .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)?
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

        load_evidence_in_read(&read, account_id, Some(publication))
    }

    pub fn load_checkpoint_candidate(
        &self,
        account_id: AccountId,
    ) -> Result<UntrustedAccountViewEvidence, AccountViewEvidenceStoreError> {
        let read = self.store.database().begin_read()?;
        load_evidence_in_read(&read, account_id, None)
    }

    /// Complete current evidence for size admission while a staged inbound
    /// publication holds a gate. This candidate cannot publish a checkpoint,
    /// retire a pair, authorize accepted ingress or a revoke ceremony.
    pub fn load_growth_candidate(
        &self,
        account: AccountId,
        sync_peer: Option<AccountId>,
    ) -> Result<UntrustedAccountViewEvidence, AccountViewEvidenceStoreError> {
        let read = self.store.database().begin_read()?;
        note_evidence_load();
        load_evidence_in_read_inner(&read, account, None, sync_peer, true)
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
        load_evidence_in_read_inner(&read, account_id, None, Some(peer_account), false)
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

    pub fn load_current_checkpoint(
        &self,
        account_id: AccountId,
    ) -> Result<
        Option<hub_core::account_view::AccountViewCheckpoint>,
        AccountViewCheckpointStoreError,
    > {
        Ok(self.load_current_projection_source(account_id)?.checkpoint)
    }

    pub fn load_current_projection_source(
        &self,
        account_id: AccountId,
    ) -> Result<CurrentAccountProjectionSource, AccountViewCheckpointStoreError> {
        let read = self.store.database().begin_read()?;
        let checkpoint = read
            .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)?
            .get(account_id.as_bytes().as_slice())?
            .map(|value| {
                #[cfg(any(test, feature = "test-support"))]
                CHECKPOINT_DECODES.with(|count| count.set(count.get() + 1));
                decode_canonical_body::<hub_core::account_view::AccountViewCheckpoint>(
                    value.value(),
                )
            })
            .transpose()
            .map_err(|_| AccountViewCheckpointStoreError::InvalidCheckpoint)?;
        let governance = governance::snapshot_in_read(&read, account_id)?;
        let Some(checkpoint) = checkpoint else {
            return Ok(CurrentAccountProjectionSource {
                checkpoint: None,
                governance_frontier: governance.frontier,
                governance_operations: governance.operations,
            });
        };
        checkpoint
            .validate_integrity()
            .map_err(|_| AccountViewCheckpointStoreError::InvalidCheckpoint)?;
        if checkpoint.account_id != account_id {
            return Err(AccountViewCheckpointStoreError::InvalidCheckpoint);
        }
        // A stored checkpoint is current while its row exists: every evidence write drops it
        // (`account_evidence`), so the evidence is neither loaded nor hashed here.
        #[cfg(test)]
        check_evidence_oracle(self.store, &read, account_id);
        let current = checkpoint.frontier.governance_heads.as_slice() == governance.frontier;
        Ok(CurrentAccountProjectionSource {
            checkpoint: current.then_some(checkpoint),
            governance_frontier: governance.frontier,
            governance_operations: governance.operations,
        })
    }

    pub fn publish_validated_checkpoint(
        &self,
        candidate: &UntrustedAccountViewEvidence,
        validated: &ValidatedAccountViewCheckpoint,
    ) -> Result<(), AccountViewCheckpointStoreError> {
        self.publish_validated_checkpoint_with_receipt(candidate, validated)
            .map(|_| ())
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
        let checkpoint_bytes = encode_canonical_body(checkpoint)
            .map_err(|_| AccountViewCheckpointStoreError::InvalidCheckpoint)?;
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

        let next_quarantine =
            quarantine::advance_frontier(&write, candidate.quarantine_frontier.clone())?;
        if next_quarantine != checkpoint.frontier.quarantine {
            return Err(AccountViewCheckpointStoreError::CandidateMismatch);
        }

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
        // candidate of the account is stale; the checkpoint written after them is current.
        write.open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)?.insert(
            candidate.account_id.as_bytes().as_slice(),
            checkpoint_bytes.as_slice(),
        )?;
        crate::account_blocks::replace_in_write(&write, candidate.account_id, validated.blocks())?;
        crate::account_blocks::record_intervals_in_write(
            &write,
            candidate.account_id,
            validated.block_intervals(),
        )?;
        crate::account_evidence::record_accepted_contacts_in_write(
            &write,
            candidate.account_id,
            checkpoint,
        )?;
        let revision = crate::account_evidence::revision_in_write(&write, candidate.account_id)?;
        let receipt = provenance.prepare(revision, validated)?;
        write.commit()?;
        provenance.committed(receipt.clone());
        drop(provenance);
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
            || checkpoint.frontier.quarantine != candidate.quarantine_frontier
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
        write.open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)?.insert(
            candidate.account_id.as_bytes().as_slice(),
            checkpoint_bytes.as_slice(),
        )?;
        {
            let mut applied = write.open_table(schema::ACCOUNT_APPLIED_CHECKPOINTS)?;
            match validated.applied_checkpoint() {
                Some(checkpoint_id) => {
                    applied.insert(
                        candidate.account_id.as_bytes().as_slice(),
                        checkpoint_id.as_bytes().as_slice(),
                    )?;
                }
                None => {
                    applied.remove(candidate.account_id.as_bytes().as_slice())?;
                }
            }
        }
        crate::account_blocks::replace_in_write(&write, candidate.account_id, validated.blocks())?;
        crate::account_blocks::record_intervals_in_write(
            &write,
            candidate.account_id,
            validated.block_intervals(),
        )?;
        crate::account_evidence::record_accepted_contacts_in_write(
            &write,
            candidate.account_id,
            checkpoint,
        )?;
        let revision = crate::account_evidence::revision_in_write(&write, candidate.account_id)?;
        let receipt = provenance.prepare(revision, validated)?;
        write.commit()?;
        provenance.committed(receipt.clone());
        drop(provenance);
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
            || checkpoint.frontier.quarantine != candidate.quarantine_frontier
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
            checkpoint,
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
        let receipt = provenance.prepare(revision, validated)?;
        write.commit()?;
        provenance.committed(receipt.clone());
        drop(provenance);
        #[cfg(test)]
        record_evidence_oracle(self.store, candidate.account_id);
        Ok(receipt)
    }
}

#[cfg(test)]
pub(crate) fn put_trusted_checkpoint_for_test(store: &Store, checkpoint: &AccountViewCheckpoint) {
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
        .unwrap()
        .insert(
            checkpoint.account_id.as_bytes().as_slice(),
            encode_canonical_body(checkpoint).unwrap().as_slice(),
        )
        .unwrap();
    crate::account_evidence::record_accepted_contacts_in_write(
        &write,
        checkpoint.account_id,
        checkpoint,
    )
    .unwrap();
    write.commit().unwrap();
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
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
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
    let token = load_evidence_in_read_inner(&read, account_id, None, None, false)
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
    let Some(current) = load_evidence_in_read_inner(read, account_id, None, None, false)
        .ok()
        .and_then(|evidence| derive_evidence_token(&evidence).ok())
    else {
        return;
    };
    assert_eq!(
        current, token,
        "account-view evidence changed without an evidence revision bump"
    );
}

fn load_evidence_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    publication: Option<RelationshipPublication>,
) -> Result<UntrustedAccountViewEvidence, AccountViewEvidenceStoreError> {
    note_evidence_load();
    load_evidence_in_read_inner(read, account_id, publication, None, false)
}

/// Loads `account_id`'s complete evidence in one read snapshot, with the revision guard of that
/// snapshot. The candidate token names the snapshot's revision and what the candidate adds.
fn load_evidence_in_read_inner(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    publication: Option<RelationshipPublication>,
    sync_peer: Option<AccountId>,
    growth_only: bool,
) -> Result<UntrustedAccountViewEvidence, AccountViewEvidenceStoreError> {
    let applied_checkpoint = read
        .open_table(schema::ACCOUNT_APPLIED_CHECKPOINTS)?
        .get(account_id.as_bytes().as_slice())?
        .and_then(|value| <[u8; 32]>::try_from(value.value()).ok())
        .map(OperationId::from_bytes);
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
    let documents = documents::account_view_documents_in_read(read, account_id)?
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
    let quarantine = quarantine::account_snapshot_in_read(read, account_id)?;
    let reservations = reservation::account_snapshot_in_read(read, account_id)?
        .into_iter()
        .map(|reservation| AccountViewRelationshipReservation {
            retired: reservation.retired,
            document_id: reservation.document_id,
            descriptor: reservation.descriptor,
            materialized: reservation.materialized,
            publication_gate_count: reservation.publication_gate_count,
            hold: reservation.hold,
        })
        .collect::<Vec<_>>();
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
        applied_checkpoint,
        publication,
        governance_frontier: governance.frontier,
        governance: governance.operations,
        sources,
        manifests,
        documents,
        origin_descriptors,
        quarantine_frontier: quarantine.frontier,
        lane_quarantine: quarantine.lanes,
        selector_quarantine: quarantine.selectors,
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
    let checkpoint = read
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)?
        .get(local_account.as_bytes().as_slice())?
        .ok_or(PreparedCurrentAcceptedContactError::AccountViewUnavailable)?;
    if checkpoint.value().len() > hub_core::limits::ACCOUNT_VIEW_CHECKPOINT_BYTES {
        return Err(PreparedCurrentAcceptedContactError::InvalidAccountView);
    }
    let checkpoint = decode_canonical_body::<AccountViewCheckpoint>(checkpoint.value())
        .map_err(|_| PreparedCurrentAcceptedContactError::InvalidAccountView)?;
    checkpoint
        .validate_integrity()
        .map_err(|_| PreparedCurrentAcceptedContactError::InvalidAccountView)?;
    if checkpoint.account_id != local_account {
        return Err(PreparedCurrentAcceptedContactError::InvalidAccountView);
    }
    // The stored checkpoint is current while its row exists (`account_evidence`); the guard is
    // the evidence revision this read holds.
    let accepted = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .binary_search_by_key(&peer_account, |contact| contact.peer_account)
        .ok()
        .is_some_and(|index| {
            checkpoint.snapshot.id_body.contacts.as_slice()[index].state == ContactState::ACCEPTED
        });
    if !accepted {
        return Err(PreparedCurrentAcceptedContactError::ContactNotAccepted);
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
    let checkpoint_bytes = encode_canonical_body(&projected.checkpoint)
        .map_err(|_| PreparedAcceptedArtifactIngressError::InvalidPrepared)?;
    // Compound ingress does not produce a receipt. Conservative invalidation
    // precedes row replacement and remains safe on a later rollback.
    store
        .account_view_publications
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .invalidate(projected.local_account);
    write.open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)?.insert(
        projected.local_account.as_bytes().as_slice(),
        checkpoint_bytes.as_slice(),
    )?;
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
        PreparedCurrentAcceptedContactError::InvalidAccountView => {
            PreparedAcceptedArtifactIngressError::InvalidAccountView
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
    hash_canonical(&mut hasher, &evidence.quarantine_frontier)?;
    hash_len(&mut hasher, evidence.lane_quarantine.len());
    for lane in &evidence.lane_quarantine {
        hash_canonical(&mut hasher, lane)?;
    }
    hash_len(&mut hasher, evidence.selector_quarantine.len());
    for selector in &evidence.selector_quarantine {
        hash_canonical(&mut hasher, selector)?;
    }
    hash_len(&mut hasher, evidence.peer_governance.len());
    for peer in &evidence.peer_governance {
        hash_peer_governance(&mut hasher, peer)?;
    }
    hash_len(&mut hasher, evidence.reservations.len());
    for reservation in &evidence.reservations {
        hasher.update(reservation.document_id.as_bytes());
        hash_canonical(&mut hasher, &reservation.descriptor)?;
        hasher.update(&[
            u8::from(reservation.materialized),
            u8::from(reservation.retired),
        ]);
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
    // The certificate and its invalidation fences are read in this enqueue's own write.
    match crate::account_evidence::accepted_status_in_write(write, local_account, peer_account)? {
        Some(true) => return Ok(()),
        Some(false) => return Err(AcceptedContactInWriteError::NotAccepted),
        None => {}
    }
    let checkpoints = write.open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)?;
    let Some(checkpoint) = checkpoints.get(local_account.as_bytes().as_slice())? else {
        return if crate::account_evidence::accepted_since_published_in_write(
            write,
            local_account,
            peer_account,
        )? {
            Ok(())
        } else {
            Err(AcceptedContactInWriteError::AccountViewUnavailable)
        };
    };
    #[cfg(any(test, feature = "test-support"))]
    CHECKPOINT_DECODES.with(|count| count.set(count.get() + 1));
    let checkpoint = decode_canonical_body::<AccountViewCheckpoint>(checkpoint.value())
        .map_err(|_| AcceptedContactInWriteError::NotAccepted)?;
    checkpoint
        .validate_integrity()
        .map_err(|_| AcceptedContactInWriteError::NotAccepted)?;
    if checkpoint.account_id != local_account {
        return Err(AcceptedContactInWriteError::NotAccepted);
    }
    let accepted = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .binary_search_by_key(&peer_account, |contact| contact.peer_account)
        .ok()
        .is_some_and(|index| {
            checkpoint.snapshot.id_body.contacts.as_slice()[index].state == ContactState::ACCEPTED
        });
    accepted
        .then_some(())
        .ok_or(AcceptedContactInWriteError::NotAccepted)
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
    #[error("current account-view checkpoint is invalid")]
    InvalidAccountView,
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
    crate::account_evidence::touch_in_write(&write, account_id).unwrap();
    write.commit().unwrap();
}

/// Installs trusted projection fixtures with the same certificate/fences as real publication.
#[cfg(any(test, feature = "test-support"))]
pub fn install_account_checkpoint_for_test(store: &Store, checkpoint: &AccountViewCheckpoint) {
    checkpoint.validate_integrity().unwrap();
    let write = store.database().begin_write().unwrap();
    crate::account_evidence::touch_in_write(&write, checkpoint.account_id).unwrap();
    crate::account_evidence::record_accepted_contacts_in_write(
        &write,
        checkpoint.account_id,
        checkpoint,
    )
    .unwrap();
    write
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
        .unwrap()
        .insert(
            checkpoint.account_id.as_bytes().as_slice(),
            encode_canonical_body(checkpoint).unwrap().as_slice(),
        )
        .unwrap();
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
        relationship_store::RelationshipQuarantineFrontier,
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
                    quarantine: RelationshipQuarantineFrontier::empty(account).unwrap(),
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

    #[test]
    fn account_view_audit_rejects_an_invalid_checkpoint_and_the_repair_drops_only_it() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let fixture = Fixture::install(&store);
        audit(&store.database()).unwrap();

        let other = AccountId::from_bytes([77; 32]);
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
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
                .load_current_checkpoint(fixture.account)
                .unwrap(),
            Some(fixture.checkpoint)
        );
        let read = store.database().begin_read().unwrap();
        assert!(
            read.open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
                .unwrap()
                .get(other.as_bytes().as_slice())
                .unwrap()
                .is_none()
        );
    }
}
