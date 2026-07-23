use std::collections::BTreeSet;

use hub_core::{
    ids::{AccountId, DocumentId, PacketId},
    wire::WireVersion,
};
use redb::{ReadableTable, TableDefinition};

use crate::{StoreError, documents, peer_governance, relationship::keys, schema};

use super::{
    AccountViewCheckpointStoreError, AccountViewEvidenceStoreError, UntrustedAccountViewEvidence,
};

const MAX_GUARDS: usize = 4_096;
const MAX_GUARD_KEY_BYTES: usize = 96;
const MAX_SMALL_VALUE_BYTES: usize = 1024 * 1024;
const MAX_CHECKPOINT_VALUE_BYTES: usize = 64 * 1024 * 1024;
const MAX_GUARDED_VALUE_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
enum GuardTable {
    GovernanceFrontier = 1,
    SourceUsage = 2,
    ManifestState = 4,
    DocumentAccountState = 5,
    Document = 6,
    QuarantineFrontier = 7,
    RelationshipUsage = 8,
    RelationshipReservation = 9,
    PeerGovernanceUsage = 10,
    PeerGovernanceFrontier = 11,
    Publication = 12,
    Staging = 13,
    PreviousCheckpoint = 14,
}

impl GuardTable {
    fn definition(self) -> TableDefinition<'static, &'static [u8], &'static [u8]> {
        match self {
            Self::GovernanceFrontier => schema::GOVERNANCE_FRONTIER,
            Self::SourceUsage => schema::LOCAL_SOURCE_USAGE,
            Self::ManifestState => schema::MANIFEST_STATE,
            Self::DocumentAccountState => schema::DOCUMENT_ACCOUNT_STATE,
            Self::Document => schema::DOCUMENTS,
            Self::QuarantineFrontier => schema::RELATIONSHIP_QUARANTINE_FRONTIER,
            Self::RelationshipUsage => schema::RELATIONSHIP_USAGE,
            Self::RelationshipReservation => schema::RELATIONSHIP_PEER_RESERVATIONS,
            Self::PeerGovernanceUsage => schema::PEER_GOVERNANCE_USAGE,
            Self::PeerGovernanceFrontier => schema::PEER_GOVERNANCE_FRONTIER,
            Self::Publication => schema::RELATIONSHIP_PUBLICATION,
            Self::Staging => schema::RELATIONSHIP_STAGING,
            Self::PreviousCheckpoint => schema::ACCOUNT_VIEW_CHECKPOINTS,
        }
    }

    fn max_value_bytes(self) -> usize {
        match self {
            Self::Document => documents::MAX_DOCUMENT_VALUE_BYTES_FOR_GUARD,
            Self::PreviousCheckpoint => MAX_CHECKPOINT_VALUE_BYTES,
            _ => MAX_SMALL_VALUE_BYTES,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RawValueGuard {
    byte_len: u64,
    digest: [u8; 32],
    bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RawPointGuard {
    table: GuardTable,
    key: Vec<u8>,
    expected: Option<RawValueGuard>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AccountEvidenceMode {
    Checkpoint,
    Publication(PacketId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreparedAccountEvidenceCas {
    account_id: AccountId,
    mode: AccountEvidenceMode,
    evidence_token: [u8; 32],
    semantic_binding: [u8; 32],
    previous_checkpoint: Option<RawValueGuard>,
    guards: Vec<RawPointGuard>,
    digest: [u8; 32],
    _seal: Seal,
}

impl PreparedAccountEvidenceCas {
    pub(crate) const fn account_id(&self) -> AccountId {
        self.account_id
    }

    pub(crate) const fn digest(&self) -> [u8; 32] {
        self.digest
    }

    #[cfg(test)]
    pub(crate) const fn guard_count_for_test(&self) -> usize {
        self.guards.len()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Seal;

pub(super) fn prepare_in_read(
    read: &redb::ReadTransaction,
    evidence: &UntrustedAccountViewEvidence,
) -> Result<PreparedAccountEvidenceCas, AccountViewEvidenceStoreError> {
    let mode = evidence
        .publication
        .as_ref()
        .map_or(AccountEvidenceMode::Checkpoint, |publication| {
            AccountEvidenceMode::Publication(publication.packet_id)
        });
    let mut guards = Vec::new();
    let mut guarded_bytes = 0_u64;

    let document_state = documents::document_account_state_raw_in_read(read, evidence.account_id)?;
    if !evidence.documents.is_empty() && document_state.is_none() {
        return Err(AccountViewEvidenceStoreError::InvalidCrossEvidence);
    }
    push_guard(
        read,
        &mut guards,
        &mut guarded_bytes,
        GuardTable::GovernanceFrontier,
        evidence.account_id.as_bytes().to_vec(),
    )?;
    push_guard(
        read,
        &mut guards,
        &mut guarded_bytes,
        GuardTable::SourceUsage,
        evidence.account_id.as_bytes().to_vec(),
    )?;
    let mut manifest_accounts = BTreeSet::from([evidence.account_id]);
    manifest_accounts.extend(
        evidence
            .peer_governance
            .iter()
            .map(|peer| peer.peer_account),
    );
    for account_id in manifest_accounts {
        push_guard(
            read,
            &mut guards,
            &mut guarded_bytes,
            GuardTable::ManifestState,
            account_id.as_bytes().to_vec(),
        )?;
    }

    push_guard(
        read,
        &mut guards,
        &mut guarded_bytes,
        GuardTable::DocumentAccountState,
        evidence.account_id.as_bytes().to_vec(),
    )?;
    for document in &evidence.documents {
        push_guard(
            read,
            &mut guards,
            &mut guarded_bytes,
            GuardTable::Document,
            document_key(evidence.account_id, document.document_id),
        )?;
    }
    push_guard(
        read,
        &mut guards,
        &mut guarded_bytes,
        GuardTable::QuarantineFrontier,
        evidence.account_id.as_bytes().to_vec(),
    )?;
    push_guard(
        read,
        &mut guards,
        &mut guarded_bytes,
        GuardTable::RelationshipUsage,
        evidence.account_id.as_bytes().to_vec(),
    )?;
    for reservation in &evidence.reservations {
        push_guard(
            read,
            &mut guards,
            &mut guarded_bytes,
            GuardTable::RelationshipReservation,
            keys::reservation_key(evidence.account_id, reservation.document_id).to_vec(),
        )?;
    }
    push_guard(
        read,
        &mut guards,
        &mut guarded_bytes,
        GuardTable::PeerGovernanceUsage,
        evidence.account_id.as_bytes().to_vec(),
    )?;
    for peer in &evidence.peer_governance {
        push_guard(
            read,
            &mut guards,
            &mut guarded_bytes,
            GuardTable::PeerGovernanceFrontier,
            peer_governance::frontier_key(evidence.account_id, peer.peer_account).to_vec(),
        )?;
    }
    if let Some(publication) = evidence.publication.as_ref() {
        let key = keys::publication_key(evidence.account_id, publication.packet_id).to_vec();
        push_guard(
            read,
            &mut guards,
            &mut guarded_bytes,
            GuardTable::Publication,
            key.clone(),
        )?;
        push_guard(
            read,
            &mut guards,
            &mut guarded_bytes,
            GuardTable::Staging,
            key,
        )?;
    }
    push_guard(
        read,
        &mut guards,
        &mut guarded_bytes,
        GuardTable::PreviousCheckpoint,
        evidence.account_id.as_bytes().to_vec(),
    )?;

    guards.sort_by(|left, right| {
        (left.table, left.key.as_slice()).cmp(&(right.table, right.key.as_slice()))
    });
    if guards.len() > MAX_GUARDS
        || guards
            .windows(2)
            .any(|pair| pair[0].table == pair[1].table && pair[0].key == pair[1].key)
    {
        return Err(AccountViewEvidenceStoreError::InvalidCrossEvidence);
    }
    validate_guard_semantics(evidence, &guards)?;
    let previous_checkpoint = guards
        .iter()
        .find(|guard| guard.table == GuardTable::PreviousCheckpoint)
        .and_then(|guard| guard.expected.clone());
    let mut prepared = PreparedAccountEvidenceCas {
        account_id: evidence.account_id,
        mode,
        evidence_token: evidence.evidence_token,
        semantic_binding: super::derive_account_evidence_semantic_binding(evidence)?,
        previous_checkpoint,
        guards,
        digest: [0; 32],
        _seal: Seal,
    };
    prepared.digest = derive_digest(&prepared);
    Ok(prepared)
}

pub(crate) fn check_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedAccountEvidenceCas,
) -> Result<(), AccountViewCheckpointStoreError> {
    verify_prepared(prepared)?;
    check_sealed_in_write(write, prepared)
}

pub(super) fn verify_prepared(
    prepared: &PreparedAccountEvidenceCas,
) -> Result<(), AccountViewCheckpointStoreError> {
    check_prepared_shape(prepared)
}

/// Checks a proof that remains inaccessible outside the account-view boundary.
/// This writer path intentionally performs only bounded point reads.
pub(crate) fn check_sealed_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedAccountEvidenceCas,
) -> Result<(), AccountViewCheckpointStoreError> {
    for guard in &prepared.guards {
        let table = write
            .open_table(guard.table.definition())
            .map_err(StoreError::from)?;
        let current = table.get(guard.key.as_slice()).map_err(StoreError::from)?;
        #[cfg(test)]
        crate::peer_governance::record_prepared_writer_point_read();
        if !guard_matches(current.as_ref().map(|value| value.value()), guard) {
            return Err(AccountViewCheckpointStoreError::CandidateChanged);
        }
    }
    Ok(())
}

pub(crate) fn check_in_read(
    read: &redb::ReadTransaction,
    prepared: &PreparedAccountEvidenceCas,
) -> Result<(), AccountViewCheckpointStoreError> {
    verify_prepared(prepared)?;
    for guard in &prepared.guards {
        let table = read
            .open_table(guard.table.definition())
            .map_err(StoreError::from)?;
        let current = table.get(guard.key.as_slice()).map_err(StoreError::from)?;
        if !guard_matches(current.as_ref().map(|value| value.value()), guard) {
            return Err(AccountViewCheckpointStoreError::CandidateChanged);
        }
    }
    Ok(())
}

fn check_prepared_shape(
    prepared: &PreparedAccountEvidenceCas,
) -> Result<(), AccountViewCheckpointStoreError> {
    if prepared.digest != derive_digest(prepared)
        || prepared.guards.len() > MAX_GUARDS
        || prepared.guards.windows(2).any(|pair| {
            (pair[0].table, pair[0].key.as_slice()) >= (pair[1].table, pair[1].key.as_slice())
        })
        || prepared
            .guards
            .iter()
            .filter(|guard| guard.table == GuardTable::PreviousCheckpoint)
            .count()
            != 1
        || prepared.previous_checkpoint
            != prepared
                .guards
                .iter()
                .find(|guard| guard.table == GuardTable::PreviousCheckpoint)
                .and_then(|guard| guard.expected.clone())
    {
        return Err(AccountViewCheckpointStoreError::CandidateMismatch);
    }
    if prepared
        .guards
        .iter()
        .any(|guard| guard.key.len() > MAX_GUARD_KEY_BYTES)
    {
        return Err(AccountViewCheckpointStoreError::CandidateMismatch);
    }
    Ok(())
}

fn guard_matches(current: Option<&[u8]>, guard: &RawPointGuard) -> bool {
    match (current, guard.expected.as_ref()) {
        (None, None) => true,
        (Some(current), Some(expected)) => {
            current.len() <= guard.table.max_value_bytes() && current == expected.bytes
        }
        _ => false,
    }
}

fn validate_guard_semantics(
    evidence: &UntrustedAccountViewEvidence,
    guards: &[RawPointGuard],
) -> Result<(), AccountViewEvidenceStoreError> {
    require_present_if(
        guards,
        GuardTable::GovernanceFrontier,
        evidence.account_id.as_bytes(),
        !evidence.governance.is_empty(),
    )?;
    require_present_if(
        guards,
        GuardTable::SourceUsage,
        evidence.account_id.as_bytes(),
        !evidence.sources.is_empty(),
    )?;
    require_present_if(
        guards,
        GuardTable::ManifestState,
        evidence.account_id.as_bytes(),
        !evidence.manifests.is_empty(),
    )?;
    for peer in &evidence.peer_governance {
        require_present_if(
            guards,
            GuardTable::ManifestState,
            peer.peer_account.as_bytes(),
            !peer.manifests.is_empty(),
        )?;
    }
    require_present_if(
        guards,
        GuardTable::DocumentAccountState,
        evidence.account_id.as_bytes(),
        !evidence.documents.is_empty(),
    )?;
    for document in &evidence.documents {
        require_presence(
            guards,
            GuardTable::Document,
            &document_key(evidence.account_id, document.document_id),
            true,
        )?;
    }
    require_present_if(
        guards,
        GuardTable::QuarantineFrontier,
        evidence.account_id.as_bytes(),
        !evidence.lane_quarantine.is_empty() || !evidence.selector_quarantine.is_empty(),
    )?;
    require_present_if(
        guards,
        GuardTable::RelationshipUsage,
        evidence.account_id.as_bytes(),
        !evidence.reservations.is_empty() || evidence.publication.is_some(),
    )?;
    for reservation in &evidence.reservations {
        require_presence(
            guards,
            GuardTable::RelationshipReservation,
            &keys::reservation_key(evidence.account_id, reservation.document_id),
            true,
        )?;
    }
    require_present_if(
        guards,
        GuardTable::PeerGovernanceUsage,
        evidence.account_id.as_bytes(),
        evidence
            .peer_governance
            .iter()
            .any(|peer| peer.frontier.is_some()),
    )?;
    for peer in &evidence.peer_governance {
        require_presence(
            guards,
            GuardTable::PeerGovernanceFrontier,
            &peer_governance::frontier_key(evidence.account_id, peer.peer_account),
            peer.frontier.is_some(),
        )?;
    }
    if let Some(publication) = evidence.publication.as_ref() {
        let key = keys::publication_key(evidence.account_id, publication.packet_id);
        require_presence(guards, GuardTable::Publication, &key, true)?;
        require_presence(guards, GuardTable::Staging, &key, false)?;
    }
    require_guard(
        guards,
        GuardTable::PreviousCheckpoint,
        evidence.account_id.as_bytes(),
    )?;
    Ok(())
}

fn require_present_if(
    guards: &[RawPointGuard],
    table: GuardTable,
    key: &[u8],
    required: bool,
) -> Result<(), AccountViewEvidenceStoreError> {
    let present = require_guard(guards, table, key)?;
    if required && !present {
        return Err(AccountViewEvidenceStoreError::InvalidCrossEvidence);
    }
    Ok(())
}

fn require_presence(
    guards: &[RawPointGuard],
    table: GuardTable,
    key: &[u8],
    expected: bool,
) -> Result<(), AccountViewEvidenceStoreError> {
    if require_guard(guards, table, key)? != expected {
        return Err(AccountViewEvidenceStoreError::InvalidCrossEvidence);
    }
    Ok(())
}

fn require_guard(
    guards: &[RawPointGuard],
    table: GuardTable,
    key: &[u8],
) -> Result<bool, AccountViewEvidenceStoreError> {
    guards
        .binary_search_by(|guard| (guard.table, guard.key.as_slice()).cmp(&(table, key)))
        .ok()
        .map(|index| guards[index].expected.is_some())
        .ok_or(AccountViewEvidenceStoreError::InvalidCrossEvidence)
}

fn push_guard(
    read: &redb::ReadTransaction,
    guards: &mut Vec<RawPointGuard>,
    guarded_bytes: &mut u64,
    table: GuardTable,
    key: Vec<u8>,
) -> Result<(), AccountViewEvidenceStoreError> {
    if key.len() > MAX_GUARD_KEY_BYTES || guards.len() >= MAX_GUARDS {
        return Err(AccountViewEvidenceStoreError::InvalidCrossEvidence);
    }
    let opened = read
        .open_table(table.definition())
        .map_err(StoreError::from)?;
    let expected = opened
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| {
            if value.value().len() > table.max_value_bytes() {
                return Err(AccountViewEvidenceStoreError::InvalidCrossEvidence);
            }
            *guarded_bytes = guarded_bytes
                .checked_add(value.value().len() as u64)
                .filter(|bytes| *bytes <= MAX_GUARDED_VALUE_BYTES)
                .ok_or(AccountViewEvidenceStoreError::InvalidCrossEvidence)?;
            Ok(raw_value_guard(value.value()))
        })
        .transpose()?;
    guards.push(RawPointGuard {
        table,
        key,
        expected,
    });
    Ok(())
}

fn raw_value_guard(value: &[u8]) -> RawValueGuard {
    RawValueGuard {
        byte_len: value.len() as u64,
        digest: *blake3::hash(value).as_bytes(),
        bytes: value.to_vec(),
    }
}

fn derive_digest(prepared: &PreparedAccountEvidenceCas) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("hub.account-evidence-cas.v1");
    hasher.update(&WireVersion::new().code().to_be_bytes());
    hasher.update(prepared.account_id.as_bytes());
    match prepared.mode {
        AccountEvidenceMode::Checkpoint => {
            hasher.update(&[0]);
        }
        AccountEvidenceMode::Publication(packet_id) => {
            hasher.update(&[1]);
            hasher.update(packet_id.as_bytes());
        }
    }
    hasher.update(&prepared.evidence_token);
    hasher.update(&prepared.semantic_binding);
    hash_expected(&mut hasher, prepared.previous_checkpoint.as_ref());
    hasher.update(&(prepared.guards.len() as u64).to_be_bytes());
    for guard in &prepared.guards {
        hasher.update(&[guard.table as u8]);
        hasher.update(&(guard.key.len() as u64).to_be_bytes());
        hasher.update(&guard.key);
        hash_expected(&mut hasher, guard.expected.as_ref());
    }
    *hasher.finalize().as_bytes()
}

fn hash_expected(hasher: &mut blake3::Hasher, expected: Option<&RawValueGuard>) {
    match expected {
        Some(expected) => {
            hasher.update(&[1]);
            hasher.update(&expected.byte_len.to_be_bytes());
            hasher.update(&expected.digest);
        }
        None => {
            hasher.update(&[0]);
        }
    }
}

fn document_key(account_id: AccountId, document_id: DocumentId) -> Vec<u8> {
    let mut key = Vec::with_capacity(AccountId::BYTE_LEN + DocumentId::BYTE_LEN);
    key.extend_from_slice(account_id.as_bytes());
    key.extend_from_slice(document_id.as_bytes());
    key
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DocumentDescriptor, Store};
    use hub_core::{
        governance::{DocumentIdBody, ScopeIdBody, derive_scope_id},
        wire::DocumentKind,
    };

    fn prepared() -> PreparedAccountEvidenceCas {
        let mut prepared = PreparedAccountEvidenceCas {
            account_id: AccountId::from_bytes([7; 32]),
            mode: AccountEvidenceMode::Checkpoint,
            evidence_token: [8; 32],
            semantic_binding: [13; 32],
            previous_checkpoint: None,
            guards: vec![
                RawPointGuard {
                    table: GuardTable::GovernanceFrontier,
                    key: vec![9; 32],
                    expected: Some(RawValueGuard {
                        byte_len: 3,
                        digest: *blake3::hash(b"raw").as_bytes(),
                        bytes: b"raw".to_vec(),
                    }),
                },
                RawPointGuard {
                    table: GuardTable::PreviousCheckpoint,
                    key: vec![7; 32],
                    expected: None,
                },
            ],
            digest: [0; 32],
            _seal: Seal,
        };
        prepared.digest = derive_digest(&prepared);
        prepared
    }

    fn note(account_id: AccountId, partition: u32) -> DocumentDescriptor {
        DocumentDescriptor::new(
            account_id,
            DocumentIdBody {
                version: WireVersion::new(),
                scope_id: derive_scope_id(&ScopeIdBody::account(account_id)).unwrap(),
                document_kind: DocumentKind::NOTE,
                partition,
                generation: 1,
            },
        )
        .unwrap()
    }

    fn assert_candidate_changed(store: &Store, candidate: &UntrustedAccountViewEvidence) {
        let write = store.database().begin_write().unwrap();
        assert!(matches!(
            super::super::check_prepared_account_evidence_in_write(
                &write,
                candidate.prepared_account_cas().unwrap(),
            ),
            Err(AccountViewCheckpointStoreError::CandidateChanged)
        ));
    }

    #[test]
    fn prepared_digest_binds_identity_mode_checkpoint_and_guards() {
        let original = prepared();
        let mut changed = original.clone();
        changed.account_id = AccountId::from_bytes([10; 32]);
        assert_ne!(original.digest, derive_digest(&changed));

        let mut changed = original.clone();
        changed.mode = AccountEvidenceMode::Publication(PacketId::from_bytes([11; 32]));
        assert_ne!(original.digest, derive_digest(&changed));

        let mut changed = original.clone();
        changed.previous_checkpoint = Some(RawValueGuard {
            byte_len: 1,
            digest: [12; 32],
            bytes: vec![12],
        });
        assert_ne!(original.digest, derive_digest(&changed));

        let mut changed = original.clone();
        changed.semantic_binding[0] ^= 1;
        assert_ne!(original.digest, derive_digest(&changed));

        let mut changed = original.clone();
        changed.guards[0].expected.as_mut().unwrap().digest[0] ^= 1;
        assert_ne!(original.digest, derive_digest(&changed));
    }

    #[test]
    fn evidence_token_binds_governance_frontier_and_reservation_descriptor() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let account = AccountId::from_bytes([14; 32]);
        let candidate = store
            .account_views()
            .load_checkpoint_candidate(account)
            .unwrap();

        let mut changed = candidate.clone();
        changed
            .governance_frontier
            .push(hub_core::ids::GovernanceOpId::from_bytes([15; 32]));
        assert_ne!(
            candidate.evidence_token,
            super::super::derive_evidence_token(&changed).unwrap()
        );

        let mut changed = candidate;
        changed
            .reservations
            .push(super::super::AccountViewRelationshipReservation {
                document_id: DocumentId::from_bytes([16; 32]),
                descriptor: hub_core::document::RelationshipDocumentIdBody {
                    version: WireVersion::new(),
                    owner_account: account,
                    peer_account: AccountId::from_bytes([17; 32]),
                    generation: 1,
                },
                materialized: false,
                publication_gate_count: 0,
                hold: None,
            });
        let first = super::super::derive_evidence_token(&changed).unwrap();
        changed.reservations[0].descriptor.peer_account = AccountId::from_bytes([18; 32]);
        assert_ne!(
            first,
            super::super::derive_evidence_token(&changed).unwrap()
        );
    }

    #[test]
    fn writer_check_uses_exact_point_guard_and_rejects_digest_tamper() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let original = prepared();

        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::GOVERNANCE_FRONTIER)
            .unwrap()
            .insert(vec![9; 32].as_slice(), b"raw".as_slice())
            .unwrap();
        write.commit().unwrap();

        let write = store.database().begin_write().unwrap();
        check_in_write(&write, &original).unwrap();
        drop(write);

        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::GOVERNANCE_FRONTIER)
            .unwrap()
            .insert(vec![9; 32].as_slice(), b"changed".as_slice())
            .unwrap();
        assert!(matches!(
            check_in_write(&write, &original),
            Err(AccountViewCheckpointStoreError::CandidateChanged)
        ));
        drop(write);

        let mut tampered = original;
        tampered.evidence_token[0] ^= 1;
        let write = store.database().begin_write().unwrap();
        assert!(matches!(
            check_in_write(&write, &tampered),
            Err(AccountViewCheckpointStoreError::CandidateMismatch)
        ));
    }

    #[test]
    fn real_candidate_cas_rejects_document_addition() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let account = AccountId::from_bytes([21; 32]);
        let candidate = store
            .account_views()
            .load_checkpoint_candidate(account)
            .unwrap();

        store
            .documents()
            .compare_and_replace(&note(account, 1), None, &[], b"added")
            .unwrap();
        assert_candidate_changed(&store, &candidate);
    }

    #[test]
    fn real_candidate_cas_rejects_document_deletion() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let account = AccountId::from_bytes([22; 32]);
        let descriptor = note(account, 1);
        store
            .documents()
            .compare_and_replace(&descriptor, None, &[], b"delete")
            .unwrap();
        let candidate = store
            .account_views()
            .load_checkpoint_candidate(account)
            .unwrap();

        store
            .documents()
            .detach(account, descriptor.document_id, 1)
            .unwrap();
        assert_candidate_changed(&store, &candidate);
    }

    #[test]
    fn real_candidate_cas_rejects_same_size_document_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let account = AccountId::from_bytes([23; 32]);
        let descriptor = note(account, 1);
        store
            .documents()
            .compare_and_replace(&descriptor, None, &[], b"aaaa")
            .unwrap();
        let candidate = store
            .account_views()
            .load_checkpoint_candidate(account)
            .unwrap();

        store
            .documents()
            .compare_and_replace(&descriptor, Some(1), &[], b"bbbb")
            .unwrap();
        assert_candidate_changed(&store, &candidate);
    }
}
