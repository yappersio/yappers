use hub_core::{
    account_view::AccountViewCheckpoint,
    codec::{decode_canonical_body, encode_canonical_body},
    document::{RelationshipDocumentIdBody, SyncDocumentDescriptor},
    governance::{RootGovernanceEnvelope, SignedOp},
    ids::{AccountId, DocumentId, GovernanceOpId, PacketId},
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
    wire::ContactState,
};
use hub_viewbase::ValidatedAccountViewCheckpoint;
use redb::{ReadableDatabase, ReadableTable, WriteTransaction};

use crate::{
    DocumentHead, DocumentStoreError, GovernanceStoreError, ManifestStoreError,
    RelationshipStoreError, SourceHead, SourceSelector, SourceStoreError, Store, StoreError,
    documents, governance, manifest, peer_governance,
    relationship::{keys, quarantine, reservation},
    schema, source_log,
};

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
    account_id: AccountId,
    publication: Option<RelationshipPublication>,
    governance_frontier: Vec<GovernanceOpId>,
    governance: Vec<RootGovernanceEnvelope>,
    sources: Vec<AccountViewSourceChainEvidence>,
    manifests: Vec<DeviceManifest>,
    documents: Vec<AccountViewDocumentEvidence>,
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
}

pub struct AccountViewRepository<'store> {
    store: &'store Store,
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let table = read
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
        .map_err(StoreError::from)?;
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

    pub fn load_current_checkpoint(
        &self,
        account_id: AccountId,
    ) -> Result<
        Option<hub_core::account_view::AccountViewCheckpoint>,
        AccountViewCheckpointStoreError,
    > {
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
        let Some(checkpoint) = checkpoint else {
            return Ok(None);
        };
        checkpoint
            .validate_integrity()
            .map_err(|_| AccountViewCheckpointStoreError::InvalidCheckpoint)?;
        if checkpoint.account_id != account_id {
            return Err(AccountViewCheckpointStoreError::InvalidCheckpoint);
        }
        let governance = governance::snapshot_in_read(&read, account_id)?;
        let documents = documents::account_view_documents_in_read(&read, account_id)?;
        let quarantine = quarantine::account_snapshot_in_read(&read, account_id)?;
        let reservations = reservation::account_snapshot_in_read(&read, account_id)?;
        let persisted_peers = peer_governance::account_snapshot_in_read(&read, account_id)
            .map_err(|_| AccountViewCheckpointStoreError::PeerGovernance)?;
        let mut persisted_by_peer = persisted_peers
            .into_iter()
            .map(|peer| (peer.frontier.peer_account, peer.frontier))
            .collect::<std::collections::BTreeMap<_, _>>();
        let mut peer_frontiers = reservations
            .iter()
            .map(|reservation| {
                persisted_by_peer
                    .remove(&reservation.descriptor.peer_account)
                    .map_or_else(
                        || empty_peer_frontier(account_id, reservation.descriptor.peer_account),
                        Ok,
                    )
            })
            .collect::<Result<Vec<_>, _>>()?;
        peer_frontiers.sort_by_key(|frontier| frontier.peer_account);
        let current = &checkpoint.frontier;
        let stale = governance.frontier != current.governance_heads.as_slice()
            || documents.len() != current.documents.len()
            || documents
                .iter()
                .zip(current.documents.as_slice())
                .any(|(document, frontier)| {
                    document.document_id != frontier.document_id
                        || document.descriptor != frontier.descriptor
                        || document.revision != frontier.revision
                        || document.heads != frontier.heads.as_slice()
                })
            || quarantine.frontier != current.quarantine
            || !persisted_by_peer.is_empty()
            || peer_frontiers != current.peer_governance.as_slice();
        Ok((!stale).then_some(checkpoint))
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
        compare_candidate_in_write(&write, candidate)?;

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
        compare_candidate_in_write(&write, candidate)?;
        write
            .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
            .map_err(StoreError::from)?
            .insert(
                candidate.account_id.as_bytes().as_slice(),
                checkpoint_bytes.as_slice(),
            )
            .map_err(StoreError::from)?;
        crate::activity_retention::publish_ready_in_write(&write, checkpoint)?;
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }

    pub fn publish_pairing_ready_checkpoint(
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
        compare_candidate_in_write(&write, candidate)?;
        crate::pairing_catch_up::transition_ready_in_write(&write, checkpoint)?;
        write
            .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
            .map_err(StoreError::from)?
            .insert(
                candidate.account_id.as_bytes().as_slice(),
                checkpoint_bytes.as_slice(),
            )
            .map_err(StoreError::from)?;
        crate::activity_retention::publish_ready_in_write(&write, checkpoint)?;
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }
}

fn load_evidence_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    publication: Option<RelationshipPublication>,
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
        account_id,
        publication,
        governance_frontier: governance.frontier,
        governance: governance.operations,
        sources,
        manifests,
        documents,
        quarantine_frontier: quarantine.frontier,
        lane_quarantine: quarantine.lanes,
        selector_quarantine: quarantine.selectors,
        peer_governance,
        reservations,
    };
    evidence.evidence_token = derive_evidence_token(&evidence)?;
    Ok(evidence)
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

pub(crate) fn invalidate_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
) -> Result<(), StoreError> {
    write
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)?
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

fn validate_checkpoint_candidate_shape(
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    candidate: &UntrustedAccountViewEvidence,
) -> Result<(), AccountViewCheckpointStoreError> {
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

fn compare_candidate_in_write(
    write: &redb::WriteTransaction,
    candidate: &UntrustedAccountViewEvidence,
) -> Result<(), AccountViewCheckpointStoreError> {
    if let Some(expected) = candidate.publication.as_ref() {
        let publication_key = keys::publication_key(candidate.account_id, expected.packet_id);
        let publication = write
            .open_table(schema::RELATIONSHIP_PUBLICATION)
            .map_err(StoreError::from)?
            .get(publication_key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_canonical_body::<RelationshipPublication>(value.value()))
            .transpose()
            .map_err(|_| AccountViewCheckpointStoreError::InvalidPublication)?;
        if publication.as_ref() != Some(expected)
            || write
                .open_table(schema::RELATIONSHIP_STAGING)
                .map_err(StoreError::from)?
                .get(publication_key.as_slice())
                .map_err(StoreError::from)?
                .is_some()
        {
            return Err(AccountViewCheckpointStoreError::CandidateChanged);
        }
    }

    let governance = governance::snapshot_in_write(write, candidate.account_id)?;
    if governance.frontier != candidate.governance_frontier
        || governance.operations != candidate.governance
    {
        return Err(AccountViewCheckpointStoreError::CandidateChanged);
    }
    let sources = source_log::account_snapshot_in_write(write, candidate.account_id)?;
    if sources.len() != candidate.sources.len()
        || sources
            .iter()
            .zip(&candidate.sources)
            .any(|(current, expected)| {
                current.selector != expected.selector
                    || current.head != expected.head
                    || current.operations != expected.operations
            })
        || manifest::trusted_snapshot_in_write(write, candidate.account_id)? != candidate.manifests
    {
        return Err(AccountViewCheckpointStoreError::CandidateChanged);
    }
    let documents = documents::account_view_documents_in_write(write, candidate.account_id)?;
    if documents.len() != candidate.documents.len()
        || documents
            .iter()
            .zip(&candidate.documents)
            .any(|(current, expected)| {
                current.document_id != expected.document_id
                    || current.descriptor != expected.descriptor
                    || current.revision != expected.revision
                    || current.heads != expected.heads
                    || current.bytes != expected.bytes
            })
    {
        return Err(AccountViewCheckpointStoreError::CandidateChanged);
    }
    if quarantine::current_frontier_in_write(write, candidate.account_id)?
        != candidate.quarantine_frontier
    {
        return Err(AccountViewCheckpointStoreError::CandidateChanged);
    }
    let reservations = reservation::account_snapshot_in_write(write, candidate.account_id)?;
    if reservations.len() != candidate.reservations.len()
        || reservations
            .iter()
            .zip(&candidate.reservations)
            .any(|(current, expected)| {
                current.local_account != candidate.account_id
                    || current.document_id != expected.document_id
                    || current.descriptor != expected.descriptor
                    || current.materialized != expected.materialized
                    || current.publication_gate_count != expected.publication_gate_count
                    || current.hold != expected.hold
            })
    {
        return Err(AccountViewCheckpointStoreError::CandidateChanged);
    }
    for peer in &candidate.peer_governance {
        let current = peer_governance::pair_snapshot_in_write(
            write,
            candidate.account_id,
            peer.peer_account,
        )?;
        if current.as_ref().map(|snapshot| &snapshot.frontier) != peer.frontier.as_ref()
            || current
                .as_ref()
                .map_or(!peer.operations.is_empty(), |snapshot| {
                    snapshot.operations != peer.operations
                })
            || manifest::trusted_snapshot_in_write(write, peer.peer_account)? != peer.manifests
        {
            return Err(AccountViewCheckpointStoreError::CandidateChanged);
        }
    }
    Ok(())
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
