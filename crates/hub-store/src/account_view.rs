use std::collections::HashSet;

use hub_core::{
    account_view::AccountViewCheckpoint,
    codec::{decode_canonical_body, encode_canonical_body},
    document::{RelationshipDocumentIdBody, SyncDocumentDescriptor},
    governance::{RootGovernanceEnvelope, SignedOp},
    ids::{AccountId, DeviceId, DocumentId, GovernanceOpId, ManifestId, PacketId, RoomId},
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
    room_join::RoomMembershipWitness,
    room_sibling_session::{RoomSiblingAuthorityReference, RoomSiblingAuthorityReferenceKind},
    sender_authority::ArtifactSubject,
    wire::{ContactState, SyncDocumentDescriptorKind},
};
use hub_viewbase::{
    AccountDocumentDescriptor, DocumentLimits, ManifestCatalog, ValidatedAccountViewCheckpoint,
    extract_saved_account_document, reduce_source_generation, validate_complete_governance,
};
use redb::{ReadableDatabase, ReadableTable, WriteTransaction};

use crate::{
    DocumentHead, DocumentStoreError, GovernanceStoreError, ManifestStoreError,
    RelationshipStoreError, SourceHead, SourceSelector, SourceStoreError, Store, StoreError,
    documents, governance, manifest, peer_governance,
    relationship::{keys, quarantine, reservation},
    schema, source_log,
};

mod prepared_cas;
pub(crate) use prepared_cas::PreparedAccountEvidenceCas;

#[derive(Clone, Debug)]
pub struct PreparedActivityRetentionAdmission {
    account_id: AccountId,
    selected: Option<hub_core::view::ActivityRetentionView>,
    account_view_id: hub_core::ids::AccountViewCheckpointId,
    governance_frontier: Option<Vec<u8>>,
    source_usage: Option<Vec<u8>>,
    manifest_state: Option<Vec<u8>>,
    account_core_documents: Vec<(DocumentId, Vec<u8>)>,
    digest: [u8; 32],
}

impl PreparedActivityRetentionAdmission {
    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.account_id
    }

    #[must_use]
    pub fn selected(&self) -> Option<&hub_core::view::ActivityRetentionView> {
        self.selected.as_ref()
    }
}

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
    Current(PreparedCurrentAcceptedContact),
    Projected(PreparedProjectedAcceptedContact),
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
    #[error(transparent)]
    ActivityPublication(#[from] crate::ActivityPublicationStoreError),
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

/// Sealed proof that one exact room-membership view was present in a
/// checkpoint whose complete persisted account evidence was current.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreparedCurrentRoomMembership {
    local_account: AccountId,
    room_id: RoomId,
    membership_witness: RoomMembershipWitness,
    provider_account_id: AccountId,
    evidence: PreparedAccountEvidenceCas,
    digest: [u8; 32],
    _seal: PreparedCurrentRoomMembershipSeal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PreparedCurrentRoomMembershipSeal;

/// Opaque proof that an exact sibling-room authority reference and two
/// distinct device selectors were current in one fully validated local
/// account-view checkpoint when prepared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedCurrentSiblingRoomIntent {
    local_account: AccountId,
    room_id: RoomId,
    authority_reference: RoomSiblingAuthorityReference,
    receiver_device_id: DeviceId,
    receiver_device_generation: u32,
    provider_device_id: DeviceId,
    provider_device_generation: u32,
    manifest_id: ManifestId,
    evidence: PreparedAccountEvidenceCas,
    digest: [u8; 32],
    _seal: PreparedCurrentSiblingRoomIntentSeal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PreparedCurrentSiblingRoomIntentSeal;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrentSiblingRoomIntentInput {
    pub local_account: AccountId,
    pub room_id: RoomId,
    pub authority_reference: RoomSiblingAuthorityReference,
    pub receiver_device_id: DeviceId,
    pub receiver_device_generation: u32,
    pub provider_device_id: DeviceId,
    pub provider_device_generation: u32,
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
    pub operations: Vec<RootGovernanceEnvelope>,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UntrustedAccountViewEvidence {
    evidence_token: [u8; 32],
    prepared_cas: Option<prepared_cas::PreparedAccountEvidenceCas>,
    account_id: AccountId,
    publication: Option<RelationshipPublication>,
    governance_frontier: Vec<GovernanceOpId>,
    governance: Vec<RootGovernanceEnvelope>,
    sources: Vec<AccountViewSourceChainEvidence>,
    manifests: Vec<DeviceManifest>,
    documents: Vec<AccountViewDocumentEvidence>,
    activity_withheld: bool,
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
    pub fn publication(&self) -> Option<&RelationshipPublication> {
        self.publication.as_ref()
    }
    pub fn governance_frontier(&self) -> &[GovernanceOpId] {
        &self.governance_frontier
    }
    pub fn governance(&self) -> &[RootGovernanceEnvelope] {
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
    /// Activity-retention Ready was missing, so this evidence left out the
    /// account's activity documents. Every checkpoint publication writes
    /// Ready, after which a read includes them: a checkpoint built from this
    /// evidence is stale as soon as it is published.
    pub fn activity_withheld(&self) -> bool {
        self.activity_withheld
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
        match self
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
            }
            Err(index) => self.peer_governance.insert(index, projected),
        }
        validate_cross_evidence(
            self.account_id,
            self.publication.as_ref(),
            &self.documents,
            &self.peer_governance,
            &self.reservations,
        )?;
        self.evidence_token = derive_evidence_token(&self)?;
        Ok(self)
    }

    pub(crate) fn into_prepared_projected_accepted_contact(
        mut self,
        validated: &ValidatedAccountViewCheckpoint,
        peer_account: AccountId,
    ) -> Result<PreparedProjectedAcceptedContact, AccountViewEvidenceStoreError> {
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
            || !accepted
            || projected_peer_frontier.local_account != self.account_id
            || projected_peer_frontier.peer_account != peer_account
            || checkpoint.account_id != self.account_id
            || checkpoint.frontier.account_id != self.account_id
            || checkpoint.frontier.quarantine != self.quarantine_frontier
            || validated.evidence_token() != self.evidence_token
            || checkpoint.validate_integrity().is_err()
            || validate_checkpoint_candidate_shape(checkpoint, &self).is_err()
        {
            return Err(AccountViewEvidenceStoreError::InvalidCrossEvidence);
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

    let mut operations = Vec::new();
    let mut canonical = HashSet::new();
    for source in evidence
        .sources()
        .iter()
        .filter(|source| source.selector == selector)
    {
        for operation in &source.operations {
            let bytes = encode_canonical_body(operation)
                .map_err(|_| AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
            if canonical.insert(bytes) {
                operations.push(operation.clone());
            }
        }
    }
    for document in evidence.documents().iter().filter(|document| {
        document.descriptor.descriptor_kind == SyncDocumentDescriptorKind::ACCOUNT
    }) {
        let body = document
            .descriptor
            .account
            .clone()
            .ok_or(AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
        let descriptor = AccountDocumentDescriptor::new(selector.account_id, body)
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
        for operation in extracted.operations.into_iter().filter(|operation| {
            let body = &operation.unsigned.id_body;
            body.author_device_id == selector.device_id
                && body.author_device_generation == selector.device_generation
        }) {
            let bytes = encode_canonical_body(&operation)
                .map_err(|_| AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
            if canonical.insert(bytes) {
                operations.push(operation);
            }
        }
    }
    let reduction = reduce_source_generation(
        selector.account_id,
        selector.device_id,
        selector.device_generation,
        &governance,
        &operations,
        &manifests,
    )
    .map_err(|_| AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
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
    pub governance_operations: Vec<RootGovernanceEnvelope>,
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let table = read
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
        .map_err(StoreError::from)?;
    let mut checkpoint_hashes = std::collections::BTreeMap::new();
    let mut count = 0_usize;
    for entry in table.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        count = count
            .checked_add(1)
            .filter(|count| *count <= 4_096)
            .ok_or(StoreError::Corrupt(
                "account-view checkpoint count exceeds account bound",
            ))?;
        let account_id = AccountId::from_bytes(
            key.value()
                .try_into()
                .map_err(|_| StoreError::Corrupt("account-view checkpoint key is invalid"))?,
        );
        let checkpoint =
            decode_canonical_body::<hub_core::account_view::AccountViewCheckpoint>(value.value())
                .map_err(|_| StoreError::Corrupt("account-view checkpoint is invalid"))?;
        checkpoint
            .validate_integrity()
            .map_err(|_| StoreError::Corrupt("account-view checkpoint integrity is invalid"))?;
        if checkpoint.account_id != account_id {
            return Err(StoreError::Corrupt(
                "account-view checkpoint key mismatches value",
            ));
        }
        let checkpoint_bytes = encode_canonical_body(&checkpoint)
            .map_err(|_| StoreError::Corrupt("account-view checkpoint is invalid"))?;
        checkpoint_hashes.insert(
            account_id,
            blake3::derive_key(
                "hub.account-view-validated-checkpoint.v1",
                &checkpoint_bytes,
            ),
        );
    }

    let validated = read
        .open_table(schema::ACCOUNT_VIEW_VALIDATED_EVIDENCE)
        .map_err(StoreError::from)?;
    let mut validated_count = 0_usize;
    for entry in validated.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        validated_count = validated_count
            .checked_add(1)
            .filter(|count| *count <= 4_096)
            .ok_or(StoreError::Corrupt(
                "validated account-view evidence count exceeds account bound",
            ))?;
        let account_id =
            AccountId::from_bytes(key.value().try_into().map_err(|_| {
                StoreError::Corrupt("validated account-view evidence key is invalid")
            })?);
        let value: [u8; 64] = value
            .value()
            .try_into()
            .map_err(|_| StoreError::Corrupt("validated account-view evidence value is invalid"))?;
        let expected_hash = checkpoint_hashes
            .get(&account_id)
            .ok_or(StoreError::Corrupt(
                "validated account-view evidence has no checkpoint",
            ))?;
        if value[32..] != expected_hash[..] {
            return Err(StoreError::Corrupt(
                "validated account-view evidence checkpoint hash mismatches",
            ));
        }
    }
    if validated_count != checkpoint_hashes.len() {
        return Err(StoreError::Corrupt(
            "account-view checkpoint lacks validated evidence",
        ));
    }
    Ok(())
}

impl<'store> AccountViewRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn load_publication_candidate(
        &self,
        account_id: AccountId,
        packet_id: PacketId,
    ) -> Result<UntrustedAccountViewEvidence, AccountViewEvidenceStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let publication_key = keys::publication_key(account_id, packet_id);
        let publication = read
            .open_table(schema::RELATIONSHIP_PUBLICATION)
            .map_err(StoreError::from)?
            .get(publication_key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_canonical_body::<RelationshipPublication>(value.value()))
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
            .open_table(schema::RELATIONSHIP_STAGING)
            .map_err(StoreError::from)?
            .get(publication_key.as_slice())
            .map_err(StoreError::from)?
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
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        load_evidence_in_read(&read, account_id, None)
    }

    pub fn prepare_activity_retention_admission(
        &self,
        candidate: &UntrustedAccountViewEvidence,
        validated: &ValidatedAccountViewCheckpoint,
    ) -> Result<PreparedActivityRetentionAdmission, AccountViewCheckpointStoreError> {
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
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        check_prepared_account_evidence_in_read(
            &read,
            candidate
                .prepared_account_cas()
                .ok_or(AccountViewCheckpointStoreError::CandidateMismatch)?,
        )?;
        let account_id = candidate.account_id;
        let governance_frontier =
            raw_table_value_in_read(&read, schema::GOVERNANCE_FRONTIER, account_id.as_bytes())?;
        let source_usage =
            raw_table_value_in_read(&read, schema::LOCAL_SOURCE_USAGE, account_id.as_bytes())?;
        let manifest_state =
            raw_table_value_in_read(&read, schema::MANIFEST_STATE, account_id.as_bytes())?;
        let mut account_core_documents = candidate
            .documents()
            .iter()
            .filter(|document| {
                document.descriptor.account.as_ref().is_some_and(|body| {
                    body.document_kind == hub_core::wire::DocumentKind::ACCOUNT_CORE
                })
            })
            .map(|document| {
                let key = account_document_key(account_id, document.document_id);
                let value = raw_table_value_in_read(&read, schema::DOCUMENTS, &key)?
                    .ok_or(AccountViewCheckpointStoreError::CandidateChanged)?;
                Ok((document.document_id, value))
            })
            .collect::<Result<Vec<_>, AccountViewCheckpointStoreError>>()?;
        account_core_documents.sort_by_key(|(document_id, _)| *document_id);
        if account_core_documents.len() != 1 {
            return Err(AccountViewCheckpointStoreError::CandidateMismatch);
        }
        let mut prepared = PreparedActivityRetentionAdmission {
            account_id,
            selected: checkpoint.snapshot.id_body.activity_retention.clone(),
            account_view_id: checkpoint.snapshot.view_id,
            governance_frontier,
            source_usage,
            manifest_state,
            account_core_documents,
            digest: [0; 32],
        };
        prepared.digest = activity_admission_digest(&prepared);
        Ok(prepared)
    }

    pub fn load_checkpoint_candidate_with_activity_admission(
        &self,
        prepared: &PreparedActivityRetentionAdmission,
    ) -> Result<UntrustedAccountViewEvidence, AccountViewEvidenceStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        check_activity_retention_admission_in_read(&read, prepared)
            .map_err(|_| AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
        load_evidence_in_read_with_activity_admission(&read, prepared.account_id, prepared)
    }

    pub fn check_activity_retention_admission(
        &self,
        prepared: &PreparedActivityRetentionAdmission,
    ) -> Result<(), AccountViewCheckpointStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        check_activity_retention_admission_in_read(&read, prepared)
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
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let current = prepare_current_accepted_contact_in_read(&read, local_account, peer_account)
            .map_err(map_prepared_current_accepted_contact_error)?;
        prepare_accepted_artifact_ingress(
            authority,
            PreparedAcceptedArtifactContact::Current(current),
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
            PreparedAcceptedArtifactContact::Projected(projected),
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
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let checkpoint = read
            .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
            .map_err(StoreError::from)?
            .get(account_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|value| {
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
        let evidence = load_evidence_in_read(&read, account_id, None)
            .map_err(map_current_checkpoint_evidence_error)?;
        let stale = checkpoint.frontier.quarantine != evidence.quarantine_frontier
            || validate_checkpoint_candidate_shape(&checkpoint, &evidence).is_err()
            || !validated_checkpoint_matches_current_evidence_in_read(
                &read,
                account_id,
                &checkpoint,
                &evidence,
            )?;
        Ok(CurrentAccountProjectionSource {
            checkpoint: (!stale).then_some(checkpoint),
            governance_frontier: governance.frontier,
            governance_operations: governance.operations,
        })
    }

    /// Prepares a sealed proof for a same-account sibling room session.
    pub fn prepare_current_sibling_room_intent(
        &self,
        input: CurrentSiblingRoomIntentInput,
    ) -> Result<PreparedCurrentSiblingRoomIntent, PreparedCurrentSiblingRoomIntentError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        prepare_current_sibling_room_intent_in_read(&read, input)
    }

    /// Revalidates a sealed sibling-room intent against one current read
    /// snapshot without mutating account-view state.
    pub fn check_current_sibling_room_intent(
        &self,
        prepared: &PreparedCurrentSiblingRoomIntent,
    ) -> Result<(), PreparedCurrentSiblingRoomIntentError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        check_prepared_current_sibling_room_intent_in_read(&read, prepared)
    }

    pub fn publish_validated_checkpoint(
        &self,
        candidate: &UntrustedAccountViewEvidence,
        validated: &ValidatedAccountViewCheckpoint,
    ) -> Result<(), AccountViewCheckpointStoreError> {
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
        let marker_bytes = encode_canonical_body(publication)
            .map_err(|_| AccountViewCheckpointStoreError::InvalidPublication)?;

        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        crate::relationship::durable_write(&mut write)?;
        check_prepared_account_evidence_in_write(
            &write,
            candidate
                .prepared_account_cas()
                .ok_or(AccountViewCheckpointStoreError::CandidateMismatch)?,
        )?;

        let reservation_key = keys::reservation_key(candidate.account_id, publication.document_id);
        let mut target_reservation = write
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)
            .map_err(StoreError::from)?
            .get(reservation_key.as_slice())
            .map_err(StoreError::from)?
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
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)
            .map_err(StoreError::from)?
            .insert(
                reservation_key.as_slice(),
                reservation::encode(&target_reservation)?.as_slice(),
            )
            .map_err(StoreError::from)?;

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

        write
            .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
            .map_err(StoreError::from)?
            .insert(
                candidate.account_id.as_bytes().as_slice(),
                checkpoint_bytes.as_slice(),
            )
            .map_err(StoreError::from)?;
        crate::activity_retention::publish_ready_in_write(&write, checkpoint)?;
        let publication_key = keys::publication_key(candidate.account_id, publication.packet_id);
        {
            let mut publications = write
                .open_table(schema::RELATIONSHIP_PUBLICATION)
                .map_err(StoreError::from)?;
            if publications
                .remove(publication_key.as_slice())
                .map_err(StoreError::from)?
                .is_none()
            {
                return Err(AccountViewCheckpointStoreError::CandidateChanged);
            }
        }
        crate::relationship::persist_usage(&write, &account_usage, &directory_usage)?;
        let post_publish_token =
            derive_post_publish_evidence_token(candidate, &target_reservation, next_quarantine)?;
        persist_validated_evidence_token_in_write(
            &write,
            candidate.account_id,
            post_publish_token,
            checkpoint,
        )?;
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }

    pub fn publish_rebuilt_checkpoint(
        &self,
        candidate: &UntrustedAccountViewEvidence,
        validated: &ValidatedAccountViewCheckpoint,
    ) -> Result<(), AccountViewCheckpointStoreError> {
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
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        crate::relationship::durable_write(&mut write)?;
        check_prepared_account_evidence_in_write(
            &write,
            candidate
                .prepared_account_cas()
                .ok_or(AccountViewCheckpointStoreError::CandidateMismatch)?,
        )?;
        write
            .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
            .map_err(StoreError::from)?
            .insert(
                candidate.account_id.as_bytes().as_slice(),
                checkpoint_bytes.as_slice(),
            )
            .map_err(StoreError::from)?;
        persist_validated_evidence_token_in_write(
            &write,
            candidate.account_id,
            candidate.evidence_token,
            checkpoint,
        )?;
        crate::activity_retention::publish_ready_in_write(&write, checkpoint)?;
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }

    pub fn publish_pairing_ready_checkpoint(
        &self,
        session_id: hub_core::ids::PairingSessionId,
        candidate: &UntrustedAccountViewEvidence,
        validated: &ValidatedAccountViewCheckpoint,
    ) -> Result<(), AccountViewCheckpointStoreError> {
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
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let prepared = crate::pairing_catch_up::prepare_ready_transition_in_read(
            &read,
            candidate,
            checkpoint,
            checkpoint_bytes,
        )?;
        if crate::pairing_bootstrap::bootstrap_snapshot_in_read(&read, candidate.account_id)
            .map_err(|_| StoreError::IdentityInitCorrupt("invalid pairing ready attempt"))?
            .is_none_or(|bootstrap| bootstrap.bundle.session_id != session_id)
        {
            return Err(AccountViewCheckpointStoreError::CandidateMismatch);
        }
        drop(read);
        crate::pairing_catch_up::verify_prepared_ready_transition(&prepared)?;
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        crate::relationship::durable_write(&mut write)?;
        crate::pairing_catch_up::apply_ready_transition_in_write(&write, &prepared)?;
        persist_validated_evidence_token_in_write(
            &write,
            candidate.account_id,
            candidate.evidence_token,
            checkpoint,
        )?;
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }
}

fn map_current_checkpoint_evidence_error(
    error: AccountViewEvidenceStoreError,
) -> AccountViewCheckpointStoreError {
    match error {
        AccountViewEvidenceStoreError::Store(error) => error.into(),
        AccountViewEvidenceStoreError::Governance(error) => error.into(),
        AccountViewEvidenceStoreError::Source(error) => error.into(),
        AccountViewEvidenceStoreError::Manifest(error) => error.into(),
        AccountViewEvidenceStoreError::Document(error) => error.into(),
        AccountViewEvidenceStoreError::Relationship(error) => error.into(),
        AccountViewEvidenceStoreError::InvalidPeerGovernance => {
            AccountViewCheckpointStoreError::PeerGovernance
        }
        AccountViewEvidenceStoreError::MissingPublication
        | AccountViewEvidenceStoreError::InvalidPublication
        | AccountViewEvidenceStoreError::InvalidCrossEvidence => {
            AccountViewCheckpointStoreError::InvalidCheckpoint
        }
    }
}

fn persist_validated_evidence_token_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    evidence_token: [u8; 32],
    checkpoint: &AccountViewCheckpoint,
) -> Result<(), AccountViewCheckpointStoreError> {
    let checkpoint_bytes = encode_canonical_body(checkpoint)
        .map_err(|_| AccountViewCheckpointStoreError::InvalidCheckpoint)?;
    let checkpoint_hash = blake3::derive_key(
        "hub.account-view-validated-checkpoint.v1",
        &checkpoint_bytes,
    );
    let mut value = [0_u8; 64];
    value[..32].copy_from_slice(&evidence_token);
    value[32..].copy_from_slice(&checkpoint_hash);
    write
        .open_table(schema::ACCOUNT_VIEW_VALIDATED_EVIDENCE)
        .map_err(StoreError::from)?
        .insert(account_id.as_bytes().as_slice(), value.as_slice())
        .map_err(StoreError::from)?;
    Ok(())
}

#[cfg(test)]
pub(crate) fn put_trusted_checkpoint_for_test(store: &Store, checkpoint: &AccountViewCheckpoint) {
    let read = store.database().begin_read().unwrap();
    let evidence = load_evidence_in_read(&read, checkpoint.account_id, None).unwrap();
    drop(read);
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
        .unwrap()
        .insert(
            checkpoint.account_id.as_bytes().as_slice(),
            encode_canonical_body(checkpoint).unwrap().as_slice(),
        )
        .unwrap();
    persist_validated_evidence_token_in_write(
        &write,
        checkpoint.account_id,
        evidence.evidence_token,
        checkpoint,
    )
    .unwrap();
    write.commit().unwrap();
}

fn derive_post_publish_evidence_token(
    candidate: &UntrustedAccountViewEvidence,
    target_reservation: &reservation::RelationshipPeerReservation,
    quarantine_frontier: RelationshipQuarantineFrontier,
) -> Result<[u8; 32], AccountViewCheckpointStoreError> {
    let mut evidence = candidate.clone();
    evidence.publication = None;
    evidence.quarantine_frontier = quarantine_frontier;
    let reservation = evidence
        .reservations
        .iter_mut()
        .find(|reservation| reservation.document_id == target_reservation.document_id)
        .ok_or(AccountViewCheckpointStoreError::CandidateMismatch)?;
    reservation.materialized = target_reservation.is_materialized();
    reservation.publication_gate_count = target_reservation.publication_gate_count;
    reservation.hold = target_reservation.hold.clone();
    derive_evidence_token(&evidence).map_err(|_| AccountViewCheckpointStoreError::CandidateMismatch)
}

fn load_evidence_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    publication: Option<RelationshipPublication>,
) -> Result<UntrustedAccountViewEvidence, AccountViewEvidenceStoreError> {
    load_evidence_in_read_inner(read, account_id, publication, None)
}

fn load_evidence_in_read_with_activity_admission(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    admission: &PreparedActivityRetentionAdmission,
) -> Result<UntrustedAccountViewEvidence, AccountViewEvidenceStoreError> {
    load_evidence_in_read_inner(read, account_id, None, Some(admission))
}

fn load_evidence_in_read_inner(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    publication: Option<RelationshipPublication>,
    admission: Option<&PreparedActivityRetentionAdmission>,
) -> Result<UntrustedAccountViewEvidence, AccountViewEvidenceStoreError> {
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
    let account_documents = match admission {
        Some(admission) => documents::account_view_documents_in_read_with_activity_admission(
            read, account_id, admission,
        )?,
        None => documents::account_view_documents_in_read(read, account_id)?,
    };
    let documents = account_documents
        .snapshots
        .into_iter()
        .map(|document| AccountViewDocumentEvidence {
            document_id: document.document_id,
            descriptor: document.descriptor,
            revision: document.revision,
            heads: document.heads,
            bytes: document.bytes,
        })
        .collect::<Vec<_>>();
    let quarantine = quarantine::account_snapshot_in_read(read, account_id)?;
    let persisted_peer_governance = peer_governance::account_snapshot_in_read(read, account_id)
        .map_err(|_| AccountViewEvidenceStoreError::InvalidPeerGovernance)?
        .into_iter()
        .map(|peer| AccountViewPeerGovernanceEvidence {
            peer_account: peer.frontier.peer_account,
            frontier: Some(peer.frontier),
            operations: peer.operations,
            manifests: Vec::new(),
        })
        .collect::<Vec<_>>();
    let reservations = reservation::account_snapshot_in_read(read, account_id)?
        .into_iter()
        .map(|reservation| AccountViewRelationshipReservation {
            document_id: reservation.document_id,
            descriptor: reservation.descriptor,
            materialized: reservation.materialized,
            publication_gate_count: reservation.publication_gate_count,
            hold: reservation.hold,
        })
        .collect::<Vec<_>>();
    let mut persisted_by_peer = persisted_peer_governance
        .into_iter()
        .map(|peer| (peer.peer_account, peer))
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut peer_governance = Vec::with_capacity(reservations.len());
    for reservation in &reservations {
        let peer_account = reservation.descriptor.peer_account;
        let mut peer =
            persisted_by_peer
                .remove(&peer_account)
                .unwrap_or(AccountViewPeerGovernanceEvidence {
                    peer_account,
                    frontier: None,
                    operations: Vec::new(),
                    manifests: Vec::new(),
                });
        peer.manifests = manifest::trusted_snapshot_in_read(read, peer_account)?;
        peer_governance.push(peer);
    }
    for (peer_account, mut peer) in persisted_by_peer {
        peer.manifests = manifest::trusted_snapshot_in_read(read, peer_account)?;
        peer_governance.push(peer);
    }
    peer_governance.sort_by_key(|peer| peer.peer_account);
    validate_cross_evidence(
        account_id,
        publication.as_ref(),
        &documents,
        &peer_governance,
        &reservations,
    )?;
    let mut evidence = UntrustedAccountViewEvidence {
        evidence_token: [0; 32],
        prepared_cas: None,
        account_id,
        publication,
        governance_frontier: governance.frontier,
        governance: governance.operations,
        sources,
        manifests,
        documents,
        activity_withheld: account_documents.activity_withheld,
        quarantine_frontier: quarantine.frontier,
        lane_quarantine: quarantine.lanes,
        selector_quarantine: quarantine.selectors,
        peer_governance,
        reservations,
    };
    evidence.evidence_token = derive_evidence_token(&evidence)?;
    evidence.prepared_cas = Some(prepared_cas::prepare_in_read(read, &evidence)?);
    Ok(evidence)
}

fn load_evidence_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
) -> Result<UntrustedAccountViewEvidence, AccountViewEvidenceStoreError> {
    let governance = governance::snapshot_in_write(write, account_id)?;
    let sources = source_log::account_snapshot_in_write(write, account_id)?
        .into_iter()
        .map(|source| AccountViewSourceChainEvidence {
            selector: source.selector,
            head: source.head,
            operations: source.operations,
        })
        .collect();
    let manifests = manifest::trusted_snapshot_in_write(write, account_id)?;
    let account_documents = documents::account_view_documents_in_write(write, account_id)?;
    let documents = account_documents
        .snapshots
        .into_iter()
        .map(|document| AccountViewDocumentEvidence {
            document_id: document.document_id,
            descriptor: document.descriptor,
            revision: document.revision,
            heads: document.heads,
            bytes: document.bytes,
        })
        .collect::<Vec<_>>();
    let quarantine = quarantine::account_snapshot_in_write(write, account_id)?;
    let persisted_peer_governance = peer_governance::account_snapshot_in_write(write, account_id)
        .map_err(|_| AccountViewEvidenceStoreError::InvalidPeerGovernance)?
        .into_iter()
        .map(|peer| AccountViewPeerGovernanceEvidence {
            peer_account: peer.frontier.peer_account,
            frontier: Some(peer.frontier),
            operations: peer.operations,
            manifests: Vec::new(),
        })
        .collect::<Vec<_>>();
    let reservations = reservation::account_snapshot_in_write(write, account_id)?
        .into_iter()
        .map(|reservation| AccountViewRelationshipReservation {
            document_id: reservation.document_id,
            descriptor: reservation.descriptor,
            materialized: reservation.materialized,
            publication_gate_count: reservation.publication_gate_count,
            hold: reservation.hold,
        })
        .collect::<Vec<_>>();
    let mut persisted_by_peer = persisted_peer_governance
        .into_iter()
        .map(|peer| (peer.peer_account, peer))
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut peer_governance = Vec::with_capacity(reservations.len());
    for reservation in &reservations {
        let peer_account = reservation.descriptor.peer_account;
        let mut peer =
            persisted_by_peer
                .remove(&peer_account)
                .unwrap_or(AccountViewPeerGovernanceEvidence {
                    peer_account,
                    frontier: None,
                    operations: Vec::new(),
                    manifests: Vec::new(),
                });
        peer.manifests = manifest::trusted_snapshot_in_write(write, peer_account)?;
        peer_governance.push(peer);
    }
    for (peer_account, mut peer) in persisted_by_peer {
        peer.manifests = manifest::trusted_snapshot_in_write(write, peer_account)?;
        peer_governance.push(peer);
    }
    peer_governance.sort_by_key(|peer| peer.peer_account);
    validate_cross_evidence(
        account_id,
        None,
        &documents,
        &peer_governance,
        &reservations,
    )?;
    let mut evidence = UntrustedAccountViewEvidence {
        evidence_token: [0; 32],
        prepared_cas: None,
        account_id,
        publication: None,
        governance_frontier: governance.frontier,
        governance: governance.operations,
        sources,
        manifests,
        documents,
        activity_withheld: account_documents.activity_withheld,
        quarantine_frontier: quarantine.frontier,
        lane_quarantine: quarantine.lanes,
        selector_quarantine: quarantine.selectors,
        peer_governance,
        reservations,
    };
    evidence.evidence_token = derive_evidence_token(&evidence)?;
    Ok(evidence)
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

fn account_document_key(account_id: AccountId, document_id: DocumentId) -> [u8; 64] {
    let mut key = [0_u8; 64];
    key[..32].copy_from_slice(account_id.as_bytes());
    key[32..].copy_from_slice(document_id.as_bytes());
    key
}

fn raw_table_value_in_read(
    read: &redb::ReadTransaction,
    definition: redb::TableDefinition<&[u8], &[u8]>,
    key: &[u8],
) -> Result<Option<Vec<u8>>, AccountViewCheckpointStoreError> {
    Ok(read
        .open_table(definition)
        .map_err(StoreError::from)?
        .get(key)
        .map_err(StoreError::from)?
        .map(|value| value.value().to_vec()))
}

fn raw_table_value_in_write(
    write: &redb::WriteTransaction,
    definition: redb::TableDefinition<&[u8], &[u8]>,
    key: &[u8],
) -> Result<Option<Vec<u8>>, AccountViewCheckpointStoreError> {
    Ok(write
        .open_table(definition)
        .map_err(StoreError::from)?
        .get(key)
        .map_err(StoreError::from)?
        .map(|value| value.value().to_vec()))
}

fn activity_admission_digest(prepared: &PreparedActivityRetentionAdmission) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("hub.activity-retention-admission.v1");
    hasher.update(prepared.account_id.as_bytes());
    hasher.update(prepared.account_view_id.as_bytes());
    hasher.update(&[u8::from(prepared.selected.is_some())]);
    for value in [
        prepared.governance_frontier.as_deref(),
        prepared.source_usage.as_deref(),
        prepared.manifest_state.as_deref(),
    ] {
        let length = value.map_or(0, |value| value.len());
        hasher.update(&u64::try_from(length).unwrap_or(u64::MAX).to_be_bytes());
        if let Some(value) = value {
            hasher.update(value);
        }
    }
    for (document_id, value) in &prepared.account_core_documents {
        hasher.update(document_id.as_bytes());
        hasher.update(&u64::try_from(value.len()).unwrap_or(u64::MAX).to_be_bytes());
        hasher.update(value);
    }
    if let Some(selected) = &prepared.selected {
        hasher.update(selected.checkpoint_operation_id.as_bytes());
        hasher.update(&selected.minimum_partition.to_be_bytes());
        hasher.update(&selected.minimum_generation.to_be_bytes());
    }
    *hasher.finalize().as_bytes()
}

fn check_activity_retention_admission_shape(
    prepared: &PreparedActivityRetentionAdmission,
) -> Result<(), AccountViewCheckpointStoreError> {
    if prepared.digest != activity_admission_digest(prepared)
        || prepared.account_core_documents.len() != 1
        || prepared
            .account_core_documents
            .windows(2)
            .any(|pair| pair[0].0 >= pair[1].0)
        || prepared
            .selected
            .as_ref()
            .is_some_and(|selected| selected.validate_shape().is_err())
    {
        return Err(AccountViewCheckpointStoreError::CandidateMismatch);
    }
    Ok(())
}

fn check_activity_retention_admission_in_read(
    read: &redb::ReadTransaction,
    prepared: &PreparedActivityRetentionAdmission,
) -> Result<(), AccountViewCheckpointStoreError> {
    check_activity_retention_admission_shape(prepared)?;
    if raw_table_value_in_read(
        read,
        schema::GOVERNANCE_FRONTIER,
        prepared.account_id.as_bytes(),
    )? != prepared.governance_frontier
        || raw_table_value_in_read(
            read,
            schema::LOCAL_SOURCE_USAGE,
            prepared.account_id.as_bytes(),
        )? != prepared.source_usage
        || raw_table_value_in_read(read, schema::MANIFEST_STATE, prepared.account_id.as_bytes())?
            != prepared.manifest_state
    {
        return Err(AccountViewCheckpointStoreError::CandidateChanged);
    }
    for (document_id, expected) in &prepared.account_core_documents {
        if raw_table_value_in_read(
            read,
            schema::DOCUMENTS,
            &account_document_key(prepared.account_id, *document_id),
        )? != Some(expected.clone())
        {
            return Err(AccountViewCheckpointStoreError::CandidateChanged);
        }
    }
    Ok(())
}

pub(crate) fn check_activity_retention_admission_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedActivityRetentionAdmission,
) -> Result<(), AccountViewCheckpointStoreError> {
    check_activity_retention_admission_shape(prepared)?;
    if raw_table_value_in_write(
        write,
        schema::GOVERNANCE_FRONTIER,
        prepared.account_id.as_bytes(),
    )? != prepared.governance_frontier
        || raw_table_value_in_write(
            write,
            schema::LOCAL_SOURCE_USAGE,
            prepared.account_id.as_bytes(),
        )? != prepared.source_usage
        || raw_table_value_in_write(
            write,
            schema::MANIFEST_STATE,
            prepared.account_id.as_bytes(),
        )? != prepared.manifest_state
    {
        return Err(AccountViewCheckpointStoreError::CandidateChanged);
    }
    for (document_id, expected) in &prepared.account_core_documents {
        if raw_table_value_in_write(
            write,
            schema::DOCUMENTS,
            &account_document_key(prepared.account_id, *document_id),
        )? != Some(expected.clone())
        {
            return Err(AccountViewCheckpointStoreError::CandidateChanged);
        }
    }
    Ok(())
}

pub(crate) fn activity_retention_admission_allows(
    prepared: &PreparedActivityRetentionAdmission,
    descriptor: &hub_core::governance::DocumentIdBody,
) -> bool {
    descriptor.document_kind != hub_core::wire::DocumentKind::ACTIVITY
        || prepared.selected.as_ref().is_none_or(|floor| {
            (descriptor.partition, descriptor.generation)
                >= (floor.minimum_partition, floor.minimum_generation)
        })
}

pub(crate) fn current_checkpoint_excludes_documents_in_write(
    write: &redb::WriteTransaction,
    ready: &crate::ActivityRetentionReady,
    removed: &[DocumentId],
) -> Result<bool, StoreError> {
    let Some(checkpoint) = write
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)?
        .get(ready.account_id.as_bytes().as_slice())?
        .map(|value| value.value().to_vec())
    else {
        return Ok(false);
    };
    let Ok(checkpoint) = decode_canonical_body::<AccountViewCheckpoint>(&checkpoint) else {
        return Ok(false);
    };
    if checkpoint.validate_integrity().is_err()
        || checkpoint.account_id != ready.account_id
        || checkpoint.snapshot.view_id != ready.account_view_id
        || checkpoint.snapshot.id_body.activity_retention != ready.selected
        || checkpoint
            .frontier
            .documents
            .as_slice()
            .iter()
            .any(|document| removed.contains(&document.document_id))
    {
        return Ok(false);
    }
    let evidence = load_evidence_in_write(write, ready.account_id)
        .map_err(|_| StoreError::Corrupt("account-view evidence is invalid"))?;
    if checkpoint.frontier.quarantine != evidence.quarantine_frontier
        || validate_checkpoint_candidate_shape(&checkpoint, &evidence).is_err()
    {
        return Ok(false);
    }
    validated_checkpoint_matches_current_evidence_in_write(
        write,
        ready.account_id,
        &checkpoint,
        &evidence,
    )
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
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
        .map_err(StoreError::from)?
        .get(local_account.as_bytes().as_slice())
        .map_err(StoreError::from)?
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

    let evidence = load_evidence_in_read(read, local_account, None)
        .map_err(map_current_accepted_contact_evidence_error)?;
    if checkpoint.frontier.quarantine != evidence.quarantine_frontier
        || validate_checkpoint_candidate_shape(&checkpoint, &evidence).is_err()
        || !validated_checkpoint_matches_current_evidence_in_read(
            read,
            local_account,
            &checkpoint,
            &evidence,
        )
        .map_err(PreparedCurrentAcceptedContactError::Store)?
    {
        return Err(PreparedCurrentAcceptedContactError::AccountViewUnavailable);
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
    if !accepted {
        return Err(PreparedCurrentAcceptedContactError::ContactNotAccepted);
    }
    let evidence = evidence
        .prepared_account_cas()
        .cloned()
        .ok_or(PreparedCurrentAcceptedContactError::InvalidPrepared)?;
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

pub(crate) fn prepare_current_accepted_contact_manifest_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
    peer_account: AccountId,
    expected_manifest_id: ManifestId,
) -> Result<PreparedCurrentAcceptedContact, PreparedCurrentAcceptedContactError> {
    let prepared = prepare_current_accepted_contact_in_read(read, local_account, peer_account)?;
    let checkpoint = read
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
        .map_err(StoreError::from)?
        .get(local_account.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .ok_or(PreparedCurrentAcceptedContactError::AccountViewUnavailable)?;
    if checkpoint.value().len() > hub_core::limits::ACCOUNT_VIEW_CHECKPOINT_BYTES {
        return Err(PreparedCurrentAcceptedContactError::InvalidAccountView);
    }
    let checkpoint = decode_canonical_body::<AccountViewCheckpoint>(checkpoint.value())
        .map_err(|_| PreparedCurrentAcceptedContactError::InvalidAccountView)?;
    if checkpoint.snapshot.id_body.manifest.manifest_id != expected_manifest_id {
        return Err(PreparedCurrentAcceptedContactError::PreparedStateChanged);
    }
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

pub(crate) fn prepare_current_room_membership_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
    room_id: RoomId,
    membership_witness: RoomMembershipWitness,
    provider_account_id: AccountId,
) -> Result<PreparedCurrentRoomMembership, PreparedCurrentRoomMembershipError> {
    let checkpoint = current_checkpoint_for_membership_in_read(read, local_account)?;
    let evidence = load_evidence_in_read(read, local_account, None)
        .map_err(map_current_room_membership_evidence_error)?;
    if checkpoint.frontier.quarantine != evidence.quarantine_frontier
        || validate_checkpoint_candidate_shape(&checkpoint, &evidence).is_err()
        || !has_exact_room_membership(
            &checkpoint,
            room_id,
            membership_witness,
            provider_account_id,
        )
    {
        return Err(PreparedCurrentRoomMembershipError::MembershipUnavailable);
    }
    let evidence = evidence
        .prepared_account_cas()
        .cloned()
        .ok_or(PreparedCurrentRoomMembershipError::InvalidPrepared)?;
    let mut prepared = PreparedCurrentRoomMembership {
        local_account,
        room_id,
        membership_witness,
        provider_account_id,
        evidence,
        digest: [0; 32],
        _seal: PreparedCurrentRoomMembershipSeal,
    };
    prepared.digest = derive_prepared_current_room_membership_digest(&prepared)?;
    Ok(prepared)
}

pub(crate) fn check_prepared_current_room_membership_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedCurrentRoomMembership,
) -> Result<(), PreparedCurrentRoomMembershipError> {
    if prepared.local_account == prepared.provider_account_id
        || prepared.evidence.account_id() != prepared.local_account
        || prepared.digest != derive_prepared_current_room_membership_digest(prepared)?
    {
        return Err(PreparedCurrentRoomMembershipError::InvalidPrepared);
    }
    prepared_cas::check_sealed_in_write(write, &prepared.evidence).map_err(
        |error| match error {
            AccountViewCheckpointStoreError::Store(error) => {
                PreparedCurrentRoomMembershipError::Store(error)
            }
            AccountViewCheckpointStoreError::CandidateChanged => {
                PreparedCurrentRoomMembershipError::PreparedStateChanged
            }
            _ => PreparedCurrentRoomMembershipError::InvalidPrepared,
        },
    )?;
    let checkpoints = write
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
        .map_err(StoreError::from)?;
    let checkpoint = checkpoints
        .get(prepared.local_account.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .ok_or(PreparedCurrentRoomMembershipError::MembershipUnavailable)?;
    let checkpoint = decode_canonical_body::<AccountViewCheckpoint>(checkpoint.value())
        .map_err(|_| PreparedCurrentRoomMembershipError::InvalidAccountView)?;
    checkpoint
        .validate_integrity()
        .map_err(|_| PreparedCurrentRoomMembershipError::InvalidAccountView)?;
    if checkpoint.account_id != prepared.local_account
        || !has_exact_room_membership(
            &checkpoint,
            prepared.room_id,
            prepared.membership_witness,
            prepared.provider_account_id,
        )
    {
        return Err(PreparedCurrentRoomMembershipError::MembershipUnavailable);
    }
    Ok(())
}

fn current_checkpoint_for_membership_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
) -> Result<AccountViewCheckpoint, PreparedCurrentRoomMembershipError> {
    let checkpoint = read
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
        .map_err(StoreError::from)?
        .get(local_account.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .ok_or(PreparedCurrentRoomMembershipError::AccountViewUnavailable)?;
    if checkpoint.value().len() > hub_core::limits::ACCOUNT_VIEW_CHECKPOINT_BYTES {
        return Err(PreparedCurrentRoomMembershipError::InvalidAccountView);
    }
    let checkpoint = decode_canonical_body::<AccountViewCheckpoint>(checkpoint.value())
        .map_err(|_| PreparedCurrentRoomMembershipError::InvalidAccountView)?;
    checkpoint
        .validate_integrity()
        .map_err(|_| PreparedCurrentRoomMembershipError::InvalidAccountView)?;
    if checkpoint.account_id != local_account {
        return Err(PreparedCurrentRoomMembershipError::InvalidAccountView);
    }
    Ok(checkpoint)
}

fn has_exact_room_membership(
    checkpoint: &AccountViewCheckpoint,
    room_id: RoomId,
    membership_witness: RoomMembershipWitness,
    provider_account_id: AccountId,
) -> bool {
    checkpoint
        .snapshot
        .id_body
        .room_memberships
        .as_slice()
        .iter()
        .any(|membership| {
            membership.room_id == room_id
                && membership.membership_witness == membership_witness
                && membership.provider_account_id == provider_account_id
        })
}

fn derive_prepared_current_room_membership_digest(
    prepared: &PreparedCurrentRoomMembership,
) -> Result<[u8; 32], PreparedCurrentRoomMembershipError> {
    let witness = encode_canonical_body(&prepared.membership_witness)
        .map_err(|_| PreparedCurrentRoomMembershipError::InvalidPrepared)?;
    let mut hasher = blake3::Hasher::new_derive_key("hub.current-room-membership.v1");
    hasher.update(prepared.local_account.as_bytes());
    hasher.update(prepared.room_id.as_bytes());
    hasher.update(&witness);
    hasher.update(prepared.provider_account_id.as_bytes());
    hasher.update(&prepared.evidence.digest());
    Ok(*hasher.finalize().as_bytes())
}

fn prepare_current_sibling_room_intent_in_read(
    read: &redb::ReadTransaction,
    input: CurrentSiblingRoomIntentInput,
) -> Result<PreparedCurrentSiblingRoomIntent, PreparedCurrentSiblingRoomIntentError> {
    validate_sibling_room_intent_shape(
        input.local_account,
        &input.authority_reference,
        input.receiver_device_id,
        input.receiver_device_generation,
        input.provider_device_id,
        input.provider_device_generation,
    )?;
    let checkpoint = current_checkpoint_for_sibling_intent_in_read(read, input.local_account)?;
    let evidence = load_evidence_in_read(read, input.local_account, None)
        .map_err(map_current_sibling_room_intent_evidence_error)?;
    if !validated_checkpoint_matches_current_evidence_in_read(
        read,
        input.local_account,
        &checkpoint,
        &evidence,
    )? || checkpoint.frontier.quarantine != evidence.quarantine_frontier
        || validate_checkpoint_candidate_shape(&checkpoint, &evidence).is_err()
        || !checkpoint_matches_sibling_room_intent(
            &checkpoint,
            input.local_account,
            input.room_id,
            &input.authority_reference,
            input.receiver_device_id,
            input.receiver_device_generation,
            input.provider_device_id,
            input.provider_device_generation,
            None,
        )
    {
        return Err(PreparedCurrentSiblingRoomIntentError::IntentUnavailable);
    }
    let manifest_id = checkpoint.snapshot.id_body.manifest.manifest_id;
    let evidence = evidence
        .prepared_account_cas()
        .cloned()
        .ok_or(PreparedCurrentSiblingRoomIntentError::InvalidPrepared)?;
    let mut prepared = PreparedCurrentSiblingRoomIntent {
        local_account: input.local_account,
        room_id: input.room_id,
        authority_reference: input.authority_reference,
        receiver_device_id: input.receiver_device_id,
        receiver_device_generation: input.receiver_device_generation,
        provider_device_id: input.provider_device_id,
        provider_device_generation: input.provider_device_generation,
        manifest_id,
        evidence,
        digest: [0; 32],
        _seal: PreparedCurrentSiblingRoomIntentSeal,
    };
    prepared.digest = derive_prepared_current_sibling_room_intent_digest(&prepared)?;
    Ok(prepared)
}

fn check_prepared_current_sibling_room_intent_in_read(
    read: &redb::ReadTransaction,
    prepared: &PreparedCurrentSiblingRoomIntent,
) -> Result<(), PreparedCurrentSiblingRoomIntentError> {
    validate_sibling_room_intent_shape(
        prepared.local_account,
        &prepared.authority_reference,
        prepared.receiver_device_id,
        prepared.receiver_device_generation,
        prepared.provider_device_id,
        prepared.provider_device_generation,
    )?;
    if prepared.evidence.account_id() != prepared.local_account
        || prepared.digest != derive_prepared_current_sibling_room_intent_digest(prepared)?
    {
        return Err(PreparedCurrentSiblingRoomIntentError::InvalidPrepared);
    }
    let checkpoint = current_checkpoint_for_sibling_intent_in_read(read, prepared.local_account)?;
    let evidence = load_evidence_in_read(read, prepared.local_account, None)
        .map_err(map_current_sibling_room_intent_evidence_error)?;
    if !validated_checkpoint_matches_current_evidence_in_read(
        read,
        prepared.local_account,
        &checkpoint,
        &evidence,
    )? || !current_evidence_matches_sibling_room_intent(&checkpoint, &evidence, prepared)
    {
        return Err(PreparedCurrentSiblingRoomIntentError::IntentUnavailable);
    }
    Ok(())
}

pub(crate) fn check_prepared_current_sibling_room_intent_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedCurrentSiblingRoomIntent,
) -> Result<(), PreparedCurrentSiblingRoomIntentError> {
    validate_sibling_room_intent_shape(
        prepared.local_account,
        &prepared.authority_reference,
        prepared.receiver_device_id,
        prepared.receiver_device_generation,
        prepared.provider_device_id,
        prepared.provider_device_generation,
    )?;
    if prepared.evidence.account_id() != prepared.local_account
        || prepared.digest != derive_prepared_current_sibling_room_intent_digest(prepared)?
    {
        return Err(PreparedCurrentSiblingRoomIntentError::InvalidPrepared);
    }
    let checkpoint = current_checkpoint_for_sibling_intent_in_write(write, prepared.local_account)?;
    let evidence = load_evidence_in_write(write, prepared.local_account)
        .map_err(map_current_sibling_room_intent_evidence_error)?;
    if !validated_checkpoint_matches_current_evidence_in_write(
        write,
        prepared.local_account,
        &checkpoint,
        &evidence,
    )? || !current_evidence_matches_sibling_room_intent(&checkpoint, &evidence, prepared)
    {
        return Err(PreparedCurrentSiblingRoomIntentError::IntentUnavailable);
    }
    Ok(())
}

pub(crate) fn check_prepared_current_sibling_room_intent_for_install_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedCurrentSiblingRoomIntent,
    expected_local_account: AccountId,
    expected_room_id: RoomId,
    expected_authority_reference: &RoomSiblingAuthorityReference,
) -> Result<(), PreparedCurrentSiblingRoomIntentError> {
    if prepared.local_account != expected_local_account
        || prepared.room_id != expected_room_id
        || prepared.authority_reference != *expected_authority_reference
    {
        return Err(PreparedCurrentSiblingRoomIntentError::InvalidPrepared);
    }
    check_prepared_current_sibling_room_intent_in_write(write, prepared)
}

fn current_checkpoint_for_sibling_intent_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
) -> Result<AccountViewCheckpoint, PreparedCurrentSiblingRoomIntentError> {
    let checkpoint = read
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
        .map_err(StoreError::from)?
        .get(local_account.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .ok_or(PreparedCurrentSiblingRoomIntentError::AccountViewUnavailable)?;
    if checkpoint.value().len() > hub_core::limits::ACCOUNT_VIEW_CHECKPOINT_BYTES {
        return Err(PreparedCurrentSiblingRoomIntentError::InvalidAccountView);
    }
    let checkpoint = decode_canonical_body::<AccountViewCheckpoint>(checkpoint.value())
        .map_err(|_| PreparedCurrentSiblingRoomIntentError::InvalidAccountView)?;
    checkpoint
        .validate_integrity()
        .map_err(|_| PreparedCurrentSiblingRoomIntentError::InvalidAccountView)?;
    if checkpoint.account_id != local_account {
        return Err(PreparedCurrentSiblingRoomIntentError::InvalidAccountView);
    }
    Ok(checkpoint)
}

fn current_checkpoint_for_sibling_intent_in_write(
    write: &redb::WriteTransaction,
    local_account: AccountId,
) -> Result<AccountViewCheckpoint, PreparedCurrentSiblingRoomIntentError> {
    let checkpoints = write
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
        .map_err(StoreError::from)?;
    let checkpoint = checkpoints
        .get(local_account.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .ok_or(PreparedCurrentSiblingRoomIntentError::AccountViewUnavailable)?;
    if checkpoint.value().len() > hub_core::limits::ACCOUNT_VIEW_CHECKPOINT_BYTES {
        return Err(PreparedCurrentSiblingRoomIntentError::InvalidAccountView);
    }
    let checkpoint = decode_canonical_body::<AccountViewCheckpoint>(checkpoint.value())
        .map_err(|_| PreparedCurrentSiblingRoomIntentError::InvalidAccountView)?;
    checkpoint
        .validate_integrity()
        .map_err(|_| PreparedCurrentSiblingRoomIntentError::InvalidAccountView)?;
    if checkpoint.account_id != local_account {
        return Err(PreparedCurrentSiblingRoomIntentError::InvalidAccountView);
    }
    Ok(checkpoint)
}

/// Audits only the durable account-view authority reference retained by a
/// sibling completion marker. Device selectors are intentionally excluded:
/// they authorize the live install, not the durable completion identity.
pub(crate) fn audit_current_sibling_authority_reference_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
    room_id: RoomId,
    authority_reference: &RoomSiblingAuthorityReference,
) -> Result<(), StoreError> {
    authority_reference
        .validate_shape()
        .map_err(|_| StoreError::Corrupt("room sibling completion authority is invalid"))?;
    let checkpoint = current_checkpoint_for_sibling_intent_in_read(read, local_account)
        .map_err(|_| StoreError::Corrupt("room sibling completion account view is invalid"))?;
    let evidence = load_evidence_in_read(read, local_account, None)
        .map_err(|_| StoreError::Corrupt("room sibling completion account evidence is invalid"))?;
    if !validated_checkpoint_matches_current_evidence_in_read(
        read,
        local_account,
        &checkpoint,
        &evidence,
    )? || checkpoint.frontier.quarantine != evidence.quarantine_frontier
        || validate_checkpoint_candidate_shape(&checkpoint, &evidence).is_err()
        || checkpoint.account_id != local_account
        || checkpoint.snapshot.id_body.account_id != local_account
    {
        return Err(StoreError::Corrupt(
            "room sibling completion account view is not current",
        ));
    }
    let matches = match authority_reference.kind {
        RoomSiblingAuthorityReferenceKind::CREATED => authority_reference
            .creator_genesis_operation_id
            .is_some_and(|genesis| {
                checkpoint
                    .snapshot
                    .id_body
                    .created_rooms
                    .as_slice()
                    .iter()
                    .any(|created| {
                        created.room_id == room_id
                            && created.creator_genesis_operation_id == genesis
                    })
            }),
        RoomSiblingAuthorityReferenceKind::JOINED => authority_reference
            .member_grant_operation_id
            .zip(authority_reference.original_provider_account_id)
            .is_some_and(|(grant, provider)| {
                provider != local_account
                    && checkpoint
                        .snapshot
                        .id_body
                        .room_memberships
                        .as_slice()
                        .iter()
                        .any(|membership| {
                            membership.room_id == room_id
                                && membership.membership_witness
                                    == RoomMembershipWitness::admin_grant(grant)
                                && membership.provider_account_id == provider
                        })
            }),
        _ => false,
    };
    if !matches {
        return Err(StoreError::Corrupt(
            "room sibling completion authority is not current",
        ));
    }
    Ok(())
}

fn validated_checkpoint_matches_current_evidence_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    checkpoint: &AccountViewCheckpoint,
    evidence: &UntrustedAccountViewEvidence,
) -> Result<bool, StoreError> {
    let table = read.open_table(schema::ACCOUNT_VIEW_VALIDATED_EVIDENCE)?;
    validated_checkpoint_matches_current_evidence_from_table(
        &table, account_id, checkpoint, evidence,
    )
}

fn validated_checkpoint_matches_current_evidence_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    checkpoint: &AccountViewCheckpoint,
    evidence: &UntrustedAccountViewEvidence,
) -> Result<bool, StoreError> {
    let table = write.open_table(schema::ACCOUNT_VIEW_VALIDATED_EVIDENCE)?;
    validated_checkpoint_matches_current_evidence_from_table(
        &table, account_id, checkpoint, evidence,
    )
}

fn validated_checkpoint_matches_current_evidence_from_table<T>(
    table: &T,
    account_id: AccountId,
    checkpoint: &AccountViewCheckpoint,
    evidence: &UntrustedAccountViewEvidence,
) -> Result<bool, StoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let Some(stored) = table.get(account_id.as_bytes().as_slice())? else {
        return Ok(false);
    };
    let stored: [u8; 64] = stored
        .value()
        .try_into()
        .map_err(|_| StoreError::Corrupt("validated account-view evidence is invalid"))?;
    let checkpoint_bytes = encode_canonical_body(checkpoint)
        .map_err(|_| StoreError::Corrupt("validated account-view checkpoint is invalid"))?;
    let checkpoint_hash = blake3::derive_key(
        "hub.account-view-validated-checkpoint.v1",
        &checkpoint_bytes,
    );
    Ok(stored[..32] == evidence.evidence_token && stored[32..] == checkpoint_hash)
}

fn current_evidence_matches_sibling_room_intent(
    checkpoint: &AccountViewCheckpoint,
    evidence: &UntrustedAccountViewEvidence,
    prepared: &PreparedCurrentSiblingRoomIntent,
) -> bool {
    checkpoint.frontier.quarantine == evidence.quarantine_frontier
        && validate_checkpoint_candidate_shape(checkpoint, evidence).is_ok()
        && checkpoint_matches_sibling_room_intent(
            checkpoint,
            prepared.local_account,
            prepared.room_id,
            &prepared.authority_reference,
            prepared.receiver_device_id,
            prepared.receiver_device_generation,
            prepared.provider_device_id,
            prepared.provider_device_generation,
            Some(prepared.manifest_id),
        )
}

#[allow(clippy::too_many_arguments)]
fn checkpoint_matches_sibling_room_intent(
    checkpoint: &AccountViewCheckpoint,
    local_account: AccountId,
    room_id: RoomId,
    authority_reference: &RoomSiblingAuthorityReference,
    receiver_device_id: DeviceId,
    receiver_device_generation: u32,
    provider_device_id: DeviceId,
    provider_device_generation: u32,
    expected_manifest_id: Option<ManifestId>,
) -> bool {
    let manifest = &checkpoint.snapshot.id_body.manifest;
    if checkpoint.account_id != local_account
        || checkpoint.snapshot.id_body.account_id != local_account
        || manifest.id_body.account_id != local_account
        || expected_manifest_id.is_some_and(|manifest_id| manifest.manifest_id != manifest_id)
    {
        return false;
    }
    let selector_is_active = |device_id, device_generation| {
        manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|device| {
                device.device_id == device_id && device.device_generation == device_generation
            })
    };
    if !selector_is_active(receiver_device_id, receiver_device_generation)
        || !selector_is_active(provider_device_id, provider_device_generation)
    {
        return false;
    }
    match authority_reference.kind {
        RoomSiblingAuthorityReferenceKind::CREATED => authority_reference
            .creator_genesis_operation_id
            .is_some_and(|genesis| {
                checkpoint
                    .snapshot
                    .id_body
                    .created_rooms
                    .as_slice()
                    .iter()
                    .any(|created| {
                        created.room_id == room_id
                            && created.creator_genesis_operation_id == genesis
                    })
            }),
        RoomSiblingAuthorityReferenceKind::JOINED => authority_reference
            .member_grant_operation_id
            .zip(authority_reference.original_provider_account_id)
            .is_some_and(|(grant, provider)| {
                checkpoint
                    .snapshot
                    .id_body
                    .room_memberships
                    .as_slice()
                    .iter()
                    .any(|membership| {
                        membership.room_id == room_id
                            && membership.membership_witness
                                == RoomMembershipWitness::admin_grant(grant)
                            && membership.provider_account_id == provider
                    })
            }),
        _ => false,
    }
}

fn validate_sibling_room_intent_shape(
    local_account: AccountId,
    authority_reference: &RoomSiblingAuthorityReference,
    receiver_device_id: DeviceId,
    receiver_device_generation: u32,
    provider_device_id: DeviceId,
    provider_device_generation: u32,
) -> Result<(), PreparedCurrentSiblingRoomIntentError> {
    if authority_reference.validate_shape().is_err()
        || (receiver_device_id == provider_device_id
            && receiver_device_generation == provider_device_generation)
        || (authority_reference.kind == RoomSiblingAuthorityReferenceKind::JOINED
            && authority_reference.original_provider_account_id == Some(local_account))
    {
        return Err(PreparedCurrentSiblingRoomIntentError::InvalidPrepared);
    }
    Ok(())
}

fn derive_prepared_current_sibling_room_intent_digest(
    prepared: &PreparedCurrentSiblingRoomIntent,
) -> Result<[u8; 32], PreparedCurrentSiblingRoomIntentError> {
    let authority_reference = encode_canonical_body(&prepared.authority_reference)
        .map_err(|_| PreparedCurrentSiblingRoomIntentError::InvalidPrepared)?;
    let authority_reference_len = u32::try_from(authority_reference.len())
        .map_err(|_| PreparedCurrentSiblingRoomIntentError::InvalidPrepared)?;
    let mut hasher = blake3::Hasher::new_derive_key("hub.current-sibling-room-intent.v1");
    hasher.update(prepared.local_account.as_bytes());
    hasher.update(prepared.room_id.as_bytes());
    hasher.update(&authority_reference_len.to_be_bytes());
    hasher.update(&authority_reference);
    hasher.update(prepared.receiver_device_id.as_bytes());
    hasher.update(&prepared.receiver_device_generation.to_be_bytes());
    hasher.update(prepared.provider_device_id.as_bytes());
    hasher.update(&prepared.provider_device_generation.to_be_bytes());
    hasher.update(prepared.manifest_id.as_bytes());
    hasher.update(&prepared.evidence.digest());
    Ok(*hasher.finalize().as_bytes())
}

fn map_current_sibling_room_intent_evidence_error(
    error: AccountViewEvidenceStoreError,
) -> PreparedCurrentSiblingRoomIntentError {
    match error {
        AccountViewEvidenceStoreError::Store(error) => {
            PreparedCurrentSiblingRoomIntentError::Store(error)
        }
        _ => PreparedCurrentSiblingRoomIntentError::InvalidAccountView,
    }
}

fn map_current_room_membership_evidence_error(
    error: AccountViewEvidenceStoreError,
) -> PreparedCurrentRoomMembershipError {
    match error {
        AccountViewEvidenceStoreError::Store(error) => {
            PreparedCurrentRoomMembershipError::Store(error)
        }
        _ => PreparedCurrentRoomMembershipError::InvalidAccountView,
    }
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
    write
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
        .map_err(StoreError::from)?
        .insert(
            projected.local_account.as_bytes().as_slice(),
            checkpoint_bytes.as_slice(),
        )
        .map_err(StoreError::from)?;
    persist_validated_evidence_token_in_write(
        write,
        projected.local_account,
        projected.evidence_token,
        &projected.checkpoint,
    )?;
    crate::activity_retention::publish_ready_in_write(write, &projected.checkpoint)?;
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

fn map_current_accepted_contact_evidence_error(
    error: AccountViewEvidenceStoreError,
) -> PreparedCurrentAcceptedContactError {
    match error {
        AccountViewEvidenceStoreError::Store(error) => {
            PreparedCurrentAcceptedContactError::Store(error)
        }
        _ => PreparedCurrentAcceptedContactError::InvalidAccountView,
    }
}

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
        hasher.update(peer.peer_account.as_bytes());
        match &peer.frontier {
            Some(frontier) => {
                hasher.update(&[1]);
                hash_canonical(&mut hasher, frontier)?;
            }
            None => {
                hasher.update(&[0]);
            }
        };
        hash_len(&mut hasher, peer.operations.len());
        for operation in &peer.operations {
            hash_canonical(&mut hasher, operation)?;
        }
        hash_len(&mut hasher, peer.manifests.len());
        for manifest in &peer.manifests {
            hash_canonical(&mut hasher, manifest)?;
        }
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

fn derive_account_evidence_semantic_binding(
    evidence: &UntrustedAccountViewEvidence,
) -> Result<[u8; 32], AccountViewEvidenceStoreError> {
    let mut hasher = blake3::Hasher::new_derive_key("hub.account-evidence-cas-semantic-binding.v1");
    hasher.update(evidence.account_id.as_bytes());
    hash_len(&mut hasher, evidence.governance_frontier.len());
    for operation_id in &evidence.governance_frontier {
        hasher.update(operation_id.as_bytes());
    }
    hash_len(&mut hasher, evidence.reservations.len());
    for reservation in &evidence.reservations {
        hasher.update(reservation.document_id.as_bytes());
        hash_canonical(&mut hasher, &reservation.descriptor)?;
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

pub(crate) fn invalidate_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
) -> Result<(), StoreError> {
    write
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)?
        .remove(account_id.as_bytes().as_slice())?;
    write
        .open_table(schema::ACCOUNT_VIEW_VALIDATED_EVIDENCE)?
        .remove(account_id.as_bytes().as_slice())?;
    Ok(())
}

/// Checks the currently materialized relationship view inside the caller's
/// write transaction. Missing or invalid checkpoints fail closed.
pub(crate) fn require_accepted_contact_in_write(
    write: &WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<(), AcceptedContactInWriteError> {
    if local_account == peer_account {
        return Err(AcceptedContactInWriteError::NotAccepted);
    }
    let checkpoints = write
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
        .map_err(StoreError::from)?;
    let checkpoint = checkpoints
        .get(local_account.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .ok_or(AcceptedContactInWriteError::NotAccepted)?;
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
    #[error("peer is not an accepted contact in the current account view")]
    NotAccepted,
}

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

#[derive(Debug, thiserror::Error)]
pub(crate) enum PreparedCurrentRoomMembershipError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("current account-view checkpoint is unavailable")]
    AccountViewUnavailable,
    #[error("current account-view checkpoint is invalid")]
    InvalidAccountView,
    #[error("exact current room membership is unavailable")]
    MembershipUnavailable,
    #[error("room-membership prepared state changed before commit")]
    PreparedStateChanged,
    #[error("room-membership prepared transition is invalid")]
    InvalidPrepared,
}

#[derive(Debug, thiserror::Error)]
pub enum PreparedCurrentSiblingRoomIntentError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("current account-view checkpoint is unavailable")]
    AccountViewUnavailable,
    #[error("current account-view checkpoint is invalid")]
    InvalidAccountView,
    #[error("exact current sibling-room intent is unavailable")]
    IntentUnavailable,
    #[error("sibling-room prepared state changed before commit")]
    PreparedStateChanged,
    #[error("sibling-room prepared transition is invalid")]
    InvalidPrepared,
}

pub(crate) fn validate_checkpoint_candidate_shape(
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
    } else if reservations.iter().any(|reservation| {
        reservation.descriptor.owner_account != account_id
            || reservation.publication_gate_count != 0
    }) {
        return Err(AccountViewEvidenceStoreError::InvalidCrossEvidence);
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
}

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

#[cfg(test)]
mod activity_admission_tests {
    use super::*;
    use crate::{DocumentDescriptor, PeerCommitAuthority, PeerSyncKey, PeerSyncStateUpdate, Store};
    use hub_core::{
        governance::{DocumentIdBody, ScopeIdBody, derive_scope_id},
        ids::{AccountViewCheckpointId, DeviceId, OperationId},
        view::ActivityRetentionView,
        wire::{DocumentKind, WireVersion},
    };

    fn descriptor(account: AccountId, kind: DocumentKind, partition: u32) -> DocumentDescriptor {
        DocumentDescriptor::new(
            account,
            DocumentIdBody {
                version: WireVersion::new(),
                scope_id: derive_scope_id(&ScopeIdBody::account(account)).unwrap(),
                document_kind: kind,
                partition,
                generation: 1,
            },
        )
        .unwrap()
    }

    fn fixture() -> (tempfile::TempDir, Store, PreparedActivityRetentionAdmission) {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let account = AccountId::from_bytes([41; 32]);
        let core = descriptor(account, DocumentKind::ACCOUNT_CORE, 0);
        store
            .documents()
            .compare_and_replace(&core, None, &[], b"core")
            .unwrap();
        let read = store.database().begin_read().unwrap();
        let mut prepared = PreparedActivityRetentionAdmission {
            account_id: account,
            selected: Some(ActivityRetentionView {
                checkpoint_operation_id: OperationId::from_bytes([42; 32]),
                minimum_partition: 202_607,
                minimum_generation: 1,
            }),
            account_view_id: AccountViewCheckpointId::from_bytes([43; 32]),
            governance_frontier: raw_table_value_in_read(
                &read,
                schema::GOVERNANCE_FRONTIER,
                account.as_bytes(),
            )
            .unwrap(),
            source_usage: raw_table_value_in_read(
                &read,
                schema::LOCAL_SOURCE_USAGE,
                account.as_bytes(),
            )
            .unwrap(),
            manifest_state: raw_table_value_in_read(
                &read,
                schema::MANIFEST_STATE,
                account.as_bytes(),
            )
            .unwrap(),
            account_core_documents: vec![(
                core.document_id,
                raw_table_value_in_read(
                    &read,
                    schema::DOCUMENTS,
                    &account_document_key(account, core.document_id),
                )
                .unwrap()
                .unwrap(),
            )],
            digest: [0; 32],
        };
        drop(read);
        prepared.digest = activity_admission_digest(&prepared);
        (directory, store, prepared)
    }

    fn admitted_commit(
        store: &Store,
        prepared: &PreparedActivityRetentionAdmission,
        account: AccountId,
        partition: u32,
        marker: u8,
    ) -> Result<(), crate::DocumentStoreError> {
        let descriptor = descriptor(account, DocumentKind::ACTIVITY, partition);
        let peer_key = PeerSyncKey::new(
            account,
            descriptor.document_id,
            DeviceId::from_bytes([marker; 32]),
            1,
        )?;
        store
            .documents()
            .compare_and_replace_with_peer_state_admitted(
                &descriptor,
                None,
                &PeerCommitAuthority::new(Vec::new())?,
                &[],
                &[marker],
                &PeerSyncStateUpdate {
                    key: peer_key,
                    expected_revision: None,
                    bytes: vec![marker],
                },
                prepared,
            )?;
        Ok(())
    }

    #[test]
    fn admission_is_multi_use_scope_bounded_and_ready_is_stricter() {
        let (_directory, store, prepared) = fixture();
        assert!(
            store
                .account_views()
                .check_activity_retention_admission(&prepared)
                .is_ok()
        );
        admitted_commit(&store, &prepared, prepared.account_id, 202_607, 51).unwrap();
        admitted_commit(&store, &prepared, prepared.account_id, 202_608, 52).unwrap();
        assert!(admitted_commit(&store, &prepared, prepared.account_id, 202_606, 53).is_err());
        assert!(
            admitted_commit(
                &store,
                &prepared,
                AccountId::from_bytes([54; 32]),
                202_607,
                55,
            )
            .is_err()
        );
        crate::activity_retention::put_ready_for_test(
            &store,
            &crate::ActivityRetentionReady {
                account_id: prepared.account_id,
                selected: Some(ActivityRetentionView {
                    checkpoint_operation_id: OperationId::from_bytes([56; 32]),
                    minimum_partition: 202_609,
                    minimum_generation: 1,
                }),
                account_view_id: AccountViewCheckpointId::from_bytes([57; 32]),
            },
        );
        assert!(admitted_commit(&store, &prepared, prepared.account_id, 202_608, 58).is_err());
    }

    #[test]
    fn admission_rejects_tamper_and_each_guard_mutation() {
        for (table, is_document) in [
            (schema::GOVERNANCE_FRONTIER, false),
            (schema::LOCAL_SOURCE_USAGE, false),
            (schema::MANIFEST_STATE, false),
            (schema::DOCUMENTS, true),
        ] {
            let (_directory, store, prepared) = fixture();
            let mut tampered = prepared.clone();
            tampered.digest[0] ^= 1;
            assert!(
                store
                    .account_views()
                    .check_activity_retention_admission(&tampered)
                    .is_err()
            );
            let key = if is_document {
                account_document_key(prepared.account_id, prepared.account_core_documents[0].0)
                    .to_vec()
            } else {
                prepared.account_id.as_bytes().to_vec()
            };
            let write = store.database().begin_write().unwrap();
            write
                .open_table(table)
                .unwrap()
                .insert(key.as_slice(), b"changed".as_slice())
                .unwrap();
            write.commit().unwrap();
            assert!(
                store
                    .account_views()
                    .check_activity_retention_admission(&prepared)
                    .is_err()
            );
            assert!(admitted_commit(&store, &prepared, prepared.account_id, 202_607, 61).is_err());
        }
    }
}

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

#[cfg(test)]
pub(crate) mod sibling_room_intent_tests {
    use super::*;
    use hub_core::{
        account_view::{
            AccountEvidenceFrontier, AccountGovernanceHeads, AccountPeerGovernanceFrontiers,
            AccountViewCheckpoint, AccountViewIdBody, AccountViewSnapshot,
            TrustedRelationshipLaneHeads, derive_account_view_id,
        },
        bounded::{BoundedBytes, BoundedVec},
        codec::encode_canonical_body,
        device_catalog::CatalogEntry,
        document::RelationshipDocumentIdBody,
        governance::{
            DocumentIdBody, GovernanceRefs, OperationIdBody, RootGovernanceEnvelope, ScopeIdBody,
            SignedOpUnsigned, derive_document_id, derive_operation_id, derive_scope_id,
        },
        ids::{
            AccountId, DeviceId, IrohEndpointId, MailboxInboxId, ManifestId, OperationId, RoomId,
            RoomOperationId,
        },
        relationship_store::RelationshipQuarantineFrontier,
        room::{
            RoomGenesis, RoomGenesisIntent, RoomLimitProfile, RoomName, RoomVisibility,
            derive_room_id,
        },
        room_sibling_session::RoomSiblingAuthorityReference,
        view::{CreatedRoomView, CreatedRoomViews, RoomMembershipView, RoomMembershipViews},
        wire::{DeviceOperationKind, DocumentKind, WireVersion},
    };
    use hub_crypto::{
        AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey,
    };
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
        root: RootSigningKey,
        governance: Vec<RootGovernanceEnvelope>,
        account: AccountId,
        receiver: DeviceId,
        provider_device: DeviceId,
        created_room: RoomId,
        created_genesis: OperationId,
        joined_room: RoomId,
        joined_grant: RoomOperationId,
        original_provider: AccountId,
        checkpoint: AccountViewCheckpoint,
    }

    pub(crate) struct CreatedRoomCompletionFixture {
        pub account: AccountId,
        pub device: DeviceKeyBundle,
        pub provider_device: DeviceKeyBundle,
        pub sibling_selectors: [(DeviceId, u32); 2],
        pub operations: Vec<RootGovernanceEnvelope>,
        pub manifest_id: ManifestId,
        pub genesis: RoomGenesis,
        pub governance: hub_viewbase::CompleteGovernance,
        pub manifests: ManifestCatalog,
    }

    pub(crate) fn install_created_room_completion_fixture(
        store: &Store,
    ) -> CreatedRoomCompletionFixture {
        let root = AccountMnemonic::generate(&mut PatternEntropy(1))
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let authorization = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([53; 32]),
                MailboxInboxId::from_bytes([54; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let provider_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
        let provider_authorization = root
            .authorize_device(
                &provider_device,
                IrohEndpointId::from_bytes([55; 32]),
                MailboxInboxId::from_bytes([54; 32]),
                GovernanceRefs::new(vec![authorization.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let operations = vec![authorization, provider_authorization];
        let validated = validated_manifest(&operations);
        let manifest = validated.manifest().clone();
        let active_devices = manifest.id_body.active_devices.as_slice();
        let sibling_selectors = [
            (
                active_devices[0].device_id,
                active_devices[0].device_generation,
            ),
            (
                active_devices[1].device_id,
                active_devices[1].device_generation,
            ),
        ];
        store
            .governance()
            .merge_closure(&operations, manifest.id_body.governance_heads.as_slice())
            .unwrap();
        store.manifests().put_trusted(&validated).unwrap();

        let scope_id = derive_scope_id(&ScopeIdBody::account(root.account_id())).unwrap();
        let document_id = derive_document_id(&DocumentIdBody {
            version: WireVersion::new(),
            scope_id,
            document_kind: DocumentKind::ACCOUNT_CORE,
            partition: 0,
            generation: 1,
        })
        .unwrap();
        let intent = RoomGenesisIntent {
            version: WireVersion::new(),
            nonce: [0x61; 32],
            visibility: RoomVisibility::UNLISTED,
            join_policy: hub_core::room::RoomJoinPolicy::APPROVAL_REQUIRED,
            name: RoomName::new("Completion fixture".to_owned()).unwrap(),
            limits: RoomLimitProfile {
                max_channels: 4,
                max_categories: 4,
                segment_max_operations: 64,
                segment_max_bytes: 65_536,
            },
        };
        let genesis_body = OperationIdBody {
            version: WireVersion::new(),
            account_id: root.account_id(),
            scope_id,
            document_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: manifest.manifest_id,
            source_seq: 1,
            previous_operation_id: None,
            created_at_ms: 1,
            carrier_kind: DeviceOperationKind::ROOM_GENESIS,
            schema_version: 1,
            payload: BoundedBytes::new(encode_canonical_body(&intent).unwrap()).unwrap(),
        };
        let genesis = RoomGenesis {
            version: WireVersion::new(),
            source_operation: device
                .sign_operation(SignedOpUnsigned {
                    version: WireVersion::new(),
                    operation_id: derive_operation_id(&genesis_body).unwrap(),
                    id_body: genesis_body,
                })
                .unwrap(),
        };
        let room_id = derive_room_id(&genesis).unwrap();
        let account = root.account_id();
        let id_body = AccountViewIdBody {
            version: WireVersion::new(),
            account_id: account,
            manifest: manifest.clone(),
            source_heads: BoundedVec::new(Vec::new()).unwrap(),
            relationship_heads: TrustedRelationshipLaneHeads::new(Vec::new()).unwrap(),
            profile: None,
            contacts: BoundedVec::new(Vec::new()).unwrap(),
            created_rooms: CreatedRoomViews::new(vec![CreatedRoomView {
                room_id,
                creator_genesis_operation_id: genesis.source_operation.unsigned.operation_id,
                created_operation_id: OperationId::from_bytes([0x62; 32]),
                created_at_ms: 1,
            }])
            .unwrap(),
            room_memberships: RoomMembershipViews::new(Vec::new()).unwrap(),
            activity_retention: None,
            activity: BoundedVec::new(Vec::new()).unwrap(),
        };
        let checkpoint = AccountViewCheckpoint {
            version: WireVersion::new(),
            account_id: account,
            frontier: AccountEvidenceFrontier {
                version: WireVersion::new(),
                account_id: account,
                governance_heads: AccountGovernanceHeads::new(
                    manifest.id_body.governance_heads.as_slice().to_vec(),
                )
                .unwrap(),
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
        let governance = validate_complete_governance(account, &operations).unwrap();
        let mut manifests = ManifestCatalog::new();
        manifests
            .validate_and_insert(&manifest, &operations)
            .unwrap();
        CreatedRoomCompletionFixture {
            account,
            device,
            provider_device,
            sibling_selectors,
            operations,
            manifest_id: manifest.manifest_id,
            genesis,
            governance,
            manifests,
        }
    }

    pub(crate) fn install_joined_room_membership(
        store: &Store,
        account: AccountId,
        room_id: RoomId,
        member_grant_operation_id: RoomOperationId,
        provider_account_id: AccountId,
    ) {
        let mut checkpoint = current_checkpoint_for_sibling_intent_in_read(
            &store.database().begin_read().unwrap(),
            account,
        )
        .unwrap();
        checkpoint.snapshot.id_body.room_memberships =
            RoomMembershipViews::new(vec![RoomMembershipView {
                room_id,
                membership_epoch: 1,
                membership_witness: RoomMembershipWitness::admin_grant(member_grant_operation_id),
                provider_account_id,
                membership_operation_id: OperationId::from_bytes([0x79; 32]),
                authored_at_ms: 3,
            }])
            .unwrap();
        checkpoint.snapshot.view_id = derive_account_view_id(&checkpoint.snapshot.id_body).unwrap();
        checkpoint.validate_integrity().unwrap();
        put_trusted_checkpoint_for_test(store, &checkpoint);
    }

    impl Fixture {
        fn install(store: &Store) -> Self {
            let root = AccountMnemonic::generate(&mut PatternEntropy(1))
                .unwrap()
                .derive_root_signing_key()
                .unwrap();
            let receiver = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
            let provider_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
            let mailbox = MailboxInboxId::from_bytes([30; 32]);
            let receiver_op = root
                .authorize_device(
                    &receiver,
                    IrohEndpointId::from_bytes([31; 32]),
                    mailbox,
                    GovernanceRefs::new(Vec::new()).unwrap(),
                    0,
                )
                .unwrap();
            let provider_op = root
                .authorize_device(
                    &provider_device,
                    IrohEndpointId::from_bytes([32; 32]),
                    mailbox,
                    GovernanceRefs::new(vec![receiver_op.unsigned.governance_op_id]).unwrap(),
                    1,
                )
                .unwrap();
            let operations = vec![receiver_op, provider_op];
            let validated = validated_manifest(&operations);
            let manifest = validated.manifest().clone();
            store
                .governance()
                .merge_closure(&operations, manifest.id_body.governance_heads.as_slice())
                .unwrap();
            store.manifests().put_trusted(&validated).unwrap();

            let account = root.account_id();
            let created_room = RoomId::from_bytes([41; 32]);
            let joined_room = RoomId::from_bytes([42; 32]);
            let created_genesis = OperationId::from_bytes([43; 32]);
            let joined_grant = RoomOperationId::from_bytes([44; 32]);
            let original_provider = AccountId::from_bytes([45; 32]);
            let id_body = AccountViewIdBody {
                version: WireVersion::new(),
                account_id: account,
                manifest,
                source_heads: BoundedVec::new(Vec::new()).unwrap(),
                relationship_heads: TrustedRelationshipLaneHeads::new(Vec::new()).unwrap(),
                profile: None,
                contacts: BoundedVec::new(Vec::new()).unwrap(),
                created_rooms: CreatedRoomViews::new(vec![CreatedRoomView {
                    room_id: created_room,
                    creator_genesis_operation_id: created_genesis,
                    created_operation_id: OperationId::from_bytes([46; 32]),
                    created_at_ms: 1,
                }])
                .unwrap(),
                room_memberships: RoomMembershipViews::new(vec![RoomMembershipView {
                    room_id: joined_room,
                    membership_epoch: 1,
                    membership_witness: RoomMembershipWitness::admin_grant(joined_grant),
                    provider_account_id: original_provider,
                    membership_operation_id: OperationId::from_bytes([47; 32]),
                    authored_at_ms: 2,
                }])
                .unwrap(),
                activity_retention: None,
                activity: BoundedVec::new(Vec::new()).unwrap(),
            };
            let checkpoint = AccountViewCheckpoint {
                version: WireVersion::new(),
                account_id: account,
                frontier: AccountEvidenceFrontier {
                    version: WireVersion::new(),
                    account_id: account,
                    governance_heads: AccountGovernanceHeads::new(
                        id_body
                            .manifest
                            .id_body
                            .governance_heads
                            .as_slice()
                            .to_vec(),
                    )
                    .unwrap(),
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
                root,
                governance: operations,
                account,
                receiver: receiver.device_id(),
                provider_device: provider_device.device_id(),
                created_room,
                created_genesis,
                joined_room,
                joined_grant,
                original_provider,
                checkpoint,
            }
        }

        fn prepare_created(
            &self,
            store: &Store,
        ) -> Result<PreparedCurrentSiblingRoomIntent, PreparedCurrentSiblingRoomIntentError>
        {
            store.account_views().prepare_current_sibling_room_intent(
                CurrentSiblingRoomIntentInput {
                    local_account: self.account,
                    room_id: self.created_room,
                    authority_reference: RoomSiblingAuthorityReference::created(
                        self.created_genesis,
                    ),
                    receiver_device_id: self.receiver,
                    receiver_device_generation: 1,
                    provider_device_id: self.provider_device,
                    provider_device_generation: 1,
                },
            )
        }

        fn install_provider_revoked_manifest(&self, store: &Store) {
            let parent = self.governance.last().unwrap().unsigned.governance_op_id;
            let revoked = self
                .root
                .revoke_device(
                    self.provider_device,
                    1,
                    0,
                    None,
                    GovernanceRefs::new(vec![parent]).unwrap(),
                    2,
                )
                .unwrap();
            let mut governance = self.governance.clone();
            governance.push(revoked);
            let validated = validated_manifest(&governance);
            let manifest = validated.manifest().clone();
            store
                .governance()
                .merge_closure(&governance, manifest.id_body.governance_heads.as_slice())
                .unwrap();
            store.manifests().put_trusted(&validated).unwrap();

            let mut checkpoint = self.checkpoint.clone();
            checkpoint.frontier.governance_heads =
                AccountGovernanceHeads::new(manifest.id_body.governance_heads.as_slice().to_vec())
                    .unwrap();
            checkpoint.snapshot.id_body.manifest = manifest;
            checkpoint.snapshot.view_id =
                derive_account_view_id(&checkpoint.snapshot.id_body).unwrap();
            checkpoint.validate_integrity().unwrap();
            put_trusted_checkpoint_for_test(store, &checkpoint);
        }
    }

    fn validated_manifest(operations: &[RootGovernanceEnvelope]) -> ValidatedManifest {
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

    fn put_checkpoint(store: &Store, checkpoint: &AccountViewCheckpoint) {
        let write = store.database().begin_write().unwrap();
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

    #[test]
    fn account_view_audit_requires_exact_checkpoint_companion_binding() {
        let missing_temp = tempfile::tempdir().unwrap();
        let missing = Store::open(Some(missing_temp.path())).unwrap();
        let missing_fixture = Fixture::install(&missing);
        let write = missing.database().begin_write().unwrap();
        write
            .open_table(schema::ACCOUNT_VIEW_VALIDATED_EVIDENCE)
            .unwrap()
            .remove(missing_fixture.account.as_bytes().as_slice())
            .unwrap();
        write.commit().unwrap();
        assert!(audit(missing.database()).is_err());

        let orphan_temp = tempfile::tempdir().unwrap();
        let orphan = Store::open(Some(orphan_temp.path())).unwrap();
        let orphan_fixture = Fixture::install(&orphan);
        let write = orphan.database().begin_write().unwrap();
        write
            .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
            .unwrap()
            .remove(orphan_fixture.account.as_bytes().as_slice())
            .unwrap();
        write.commit().unwrap();
        assert!(audit(orphan.database()).is_err());

        let hash_temp = tempfile::tempdir().unwrap();
        let hash = Store::open(Some(hash_temp.path())).unwrap();
        let hash_fixture = Fixture::install(&hash);
        let write = hash.database().begin_write().unwrap();
        let mut invalid = [0_u8; 64];
        invalid[..32].copy_from_slice(&hash_fixture.checkpoint.account_id.as_bytes()[..]);
        write
            .open_table(schema::ACCOUNT_VIEW_VALIDATED_EVIDENCE)
            .unwrap()
            .insert(
                hash_fixture.account.as_bytes().as_slice(),
                invalid.as_slice(),
            )
            .unwrap();
        write.commit().unwrap();
        assert!(audit(hash.database()).is_err());
    }

    fn assert_prepared_in_write(
        store: &Store,
        prepared: &PreparedCurrentSiblingRoomIntent,
    ) -> Result<(), PreparedCurrentSiblingRoomIntentError> {
        let write = store.database().begin_write().unwrap();
        let result = check_prepared_current_sibling_room_intent_in_write(&write, prepared);
        drop(write);
        result
    }

    fn install_unrelated_relationship_reservation(
        store: &Store,
        local_account: AccountId,
    ) -> AccountId {
        let peer_account = AccountId::from_bytes([0x81; 32]);
        let relationship = RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account: local_account,
            peer_account,
            generation: 1,
        };
        let descriptor = SyncDocumentDescriptor::relationship(relationship);
        let entry = CatalogEntry {
            version: WireVersion::new(),
            document_id: descriptor.derive_document_id().unwrap(),
            descriptor,
            heads: BoundedVec::new(Vec::new()).unwrap(),
        };
        let write = store.database().begin_write().unwrap();
        crate::relationship::reserve_pairing_catalog_in_write(&write, local_account, &[entry])
            .unwrap();
        write.commit().unwrap();
        peer_account
    }

    fn install_checkpoint_for_unrelated_relationship(
        store: &Store,
        fixture: &Fixture,
        peer_account: AccountId,
    ) {
        let mut checkpoint = fixture.checkpoint.clone();
        checkpoint.frontier.peer_governance = AccountPeerGovernanceFrontiers::new(vec![
            empty_peer_frontier(fixture.account, peer_account).unwrap(),
        ])
        .unwrap();
        checkpoint.validate_integrity().unwrap();
        put_trusted_checkpoint_for_test(store, &checkpoint);
    }

    #[test]
    fn prepares_and_rechecks_created_and_joined_sibling_intents() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let fixture = Fixture::install(&store);

        let created = fixture.prepare_created(&store).unwrap();
        store
            .account_views()
            .check_current_sibling_room_intent(&created)
            .unwrap();
        assert_prepared_in_write(&store, &created).unwrap();
        let joined = store
            .account_views()
            .prepare_current_sibling_room_intent(CurrentSiblingRoomIntentInput {
                local_account: fixture.account,
                room_id: fixture.joined_room,
                authority_reference: RoomSiblingAuthorityReference::joined(
                    fixture.joined_grant,
                    fixture.original_provider,
                ),
                receiver_device_id: fixture.receiver,
                receiver_device_generation: 1,
                provider_device_id: fixture.provider_device,
                provider_device_generation: 1,
            })
            .unwrap();
        store
            .account_views()
            .check_current_sibling_room_intent(&joined)
            .unwrap();
        assert_prepared_in_write(&store, &joined).unwrap();
    }

    #[test]
    fn rechecks_sibling_intent_after_unrelated_current_evidence_rebuild() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let fixture = Fixture::install(&store);
        let prepared = fixture.prepare_created(&store).unwrap();

        let peer_account = install_unrelated_relationship_reservation(&store, fixture.account);
        install_checkpoint_for_unrelated_relationship(&store, &fixture, peer_account);

        store
            .account_views()
            .check_current_sibling_room_intent(&prepared)
            .unwrap();
        assert_prepared_in_write(&store, &prepared).unwrap();
    }

    #[test]
    fn rejects_sibling_intent_when_evidence_advances_without_checkpoint() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let fixture = Fixture::install(&store);
        let prepared = fixture.prepare_created(&store).unwrap();

        install_unrelated_relationship_reservation(&store, fixture.account);

        assert!(matches!(
            store
                .account_views()
                .check_current_sibling_room_intent(&prepared),
            Err(PreparedCurrentSiblingRoomIntentError::IntentUnavailable)
        ));
        assert!(matches!(
            assert_prepared_in_write(&store, &prepared),
            Err(PreparedCurrentSiblingRoomIntentError::IntentUnavailable)
        ));
    }

    #[test]
    fn sibling_completion_audit_rejects_forged_created_and_joined_checkpoints() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let fixture = Fixture::install(&store);

        audit_current_sibling_authority_reference_in_read(
            &store.database().begin_read().unwrap(),
            fixture.account,
            fixture.created_room,
            &RoomSiblingAuthorityReference::created(fixture.created_genesis),
        )
        .unwrap();
        audit_current_sibling_authority_reference_in_read(
            &store.database().begin_read().unwrap(),
            fixture.account,
            fixture.joined_room,
            &RoomSiblingAuthorityReference::joined(fixture.joined_grant, fixture.original_provider),
        )
        .unwrap();

        let mut forged_created = fixture.checkpoint.clone();
        forged_created.snapshot.id_body.created_rooms =
            CreatedRoomViews::new(vec![CreatedRoomView {
                room_id: fixture.created_room,
                creator_genesis_operation_id: OperationId::from_bytes([0x71; 32]),
                created_operation_id: OperationId::from_bytes([0x72; 32]),
                created_at_ms: 3,
            }])
            .unwrap();
        forged_created.snapshot.view_id =
            derive_account_view_id(&forged_created.snapshot.id_body).unwrap();
        put_checkpoint(&store, &forged_created);
        assert!(
            audit_current_sibling_authority_reference_in_read(
                &store.database().begin_read().unwrap(),
                fixture.account,
                fixture.created_room,
                &RoomSiblingAuthorityReference::created(OperationId::from_bytes([0x71; 32])),
            )
            .is_err()
        );

        let mut forged_joined = fixture.checkpoint.clone();
        forged_joined.snapshot.id_body.room_memberships =
            RoomMembershipViews::new(vec![RoomMembershipView {
                room_id: fixture.joined_room,
                membership_epoch: 2,
                membership_witness: RoomMembershipWitness::admin_grant(
                    RoomOperationId::from_bytes([0x73; 32]),
                ),
                provider_account_id: fixture.original_provider,
                membership_operation_id: OperationId::from_bytes([0x74; 32]),
                authored_at_ms: 4,
            }])
            .unwrap();
        forged_joined.snapshot.view_id =
            derive_account_view_id(&forged_joined.snapshot.id_body).unwrap();
        put_checkpoint(&store, &forged_joined);
        assert!(
            audit_current_sibling_authority_reference_in_read(
                &store.database().begin_read().unwrap(),
                fixture.account,
                fixture.joined_room,
                &RoomSiblingAuthorityReference::joined(
                    RoomOperationId::from_bytes([0x73; 32]),
                    fixture.original_provider,
                ),
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_wrong_authority_selectors_and_changed_prepared_state() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let fixture = Fixture::install(&store);

        let prepare =
            |room_id, reference, receiver, receiver_generation, provider, provider_generation| {
                store.account_views().prepare_current_sibling_room_intent(
                    CurrentSiblingRoomIntentInput {
                        local_account: fixture.account,
                        room_id,
                        authority_reference: reference,
                        receiver_device_id: receiver,
                        receiver_device_generation: receiver_generation,
                        provider_device_id: provider,
                        provider_device_generation: provider_generation,
                    },
                )
            };
        assert!(matches!(
            prepare(
                fixture.created_room,
                RoomSiblingAuthorityReference::created(OperationId::from_bytes([60; 32])),
                fixture.receiver,
                1,
                fixture.provider_device,
                1,
            ),
            Err(PreparedCurrentSiblingRoomIntentError::IntentUnavailable)
        ));
        assert!(matches!(
            prepare(
                fixture.joined_room,
                RoomSiblingAuthorityReference::joined(
                    fixture.joined_grant,
                    AccountId::from_bytes([61; 32]),
                ),
                fixture.receiver,
                1,
                fixture.provider_device,
                1,
            ),
            Err(PreparedCurrentSiblingRoomIntentError::IntentUnavailable)
        ));
        assert!(matches!(
            prepare(
                RoomId::from_bytes([62; 32]),
                RoomSiblingAuthorityReference::created(fixture.created_genesis),
                fixture.receiver,
                1,
                fixture.provider_device,
                1,
            ),
            Err(PreparedCurrentSiblingRoomIntentError::IntentUnavailable)
        ));
        assert!(matches!(
            prepare(
                fixture.created_room,
                RoomSiblingAuthorityReference::created(fixture.created_genesis),
                fixture.receiver,
                2,
                fixture.provider_device,
                1,
            ),
            Err(PreparedCurrentSiblingRoomIntentError::IntentUnavailable)
        ));
        assert!(matches!(
            prepare(
                fixture.created_room,
                RoomSiblingAuthorityReference::created(fixture.created_genesis),
                fixture.receiver,
                1,
                fixture.receiver,
                1,
            ),
            Err(PreparedCurrentSiblingRoomIntentError::InvalidPrepared)
        ));

        let prepared = fixture.prepare_created(&store).unwrap();
        let mut changed = prepared.clone();
        changed.digest[0] ^= 1;
        assert!(matches!(
            assert_prepared_in_write(&store, &changed),
            Err(PreparedCurrentSiblingRoomIntentError::InvalidPrepared)
        ));
        let mut changed = prepared.clone();
        changed.manifest_id = ManifestId::from_bytes([63; 32]);
        changed.digest = derive_prepared_current_sibling_room_intent_digest(&changed).unwrap();
        assert!(matches!(
            assert_prepared_in_write(&store, &changed),
            Err(PreparedCurrentSiblingRoomIntentError::IntentUnavailable)
        ));
        let mut changed = prepared.clone();
        changed.provider_device_id = DeviceId::from_bytes([64; 32]);
        changed.digest = derive_prepared_current_sibling_room_intent_digest(&changed).unwrap();
        assert!(matches!(
            assert_prepared_in_write(&store, &changed),
            Err(PreparedCurrentSiblingRoomIntentError::IntentUnavailable)
        ));

        let mut replacement = fixture.checkpoint.clone();
        let mut created = replacement.snapshot.id_body.created_rooms.as_slice()[0].clone();
        created.creator_genesis_operation_id = OperationId::from_bytes([0x82; 32]);
        replacement.snapshot.id_body.created_rooms = CreatedRoomViews::new(vec![created]).unwrap();
        replacement.snapshot.view_id =
            derive_account_view_id(&replacement.snapshot.id_body).unwrap();
        replacement.validate_integrity().unwrap();
        put_trusted_checkpoint_for_test(&store, &replacement);
        assert!(
            matches!(
                store
                    .account_views()
                    .check_current_sibling_room_intent(&prepared),
                Err(PreparedCurrentSiblingRoomIntentError::IntentUnavailable)
            ),
            "changed room intent must be semantically unavailable"
        );
        assert!(
            matches!(
                assert_prepared_in_write(&store, &prepared),
                Err(PreparedCurrentSiblingRoomIntentError::IntentUnavailable)
            ),
            "changed room intent must be unavailable in write snapshot"
        );

        put_trusted_checkpoint_for_test(&store, &fixture.checkpoint);
        let prepared = fixture.prepare_created(&store).unwrap();
        fixture.install_provider_revoked_manifest(&store);
        assert!(
            matches!(
                store
                    .account_views()
                    .check_current_sibling_room_intent(&prepared),
                Err(PreparedCurrentSiblingRoomIntentError::IntentUnavailable)
            ),
            "revoked provider must be semantically unavailable"
        );
        assert!(
            matches!(
                assert_prepared_in_write(&store, &prepared),
                Err(PreparedCurrentSiblingRoomIntentError::IntentUnavailable)
            ),
            "revoked provider must be unavailable in write snapshot"
        );
    }
}
