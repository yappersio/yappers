//! The publication guard of an account-view candidate (P-ACCOUNT-LOG AL1, D7): the evidence
//! revision it was loaded at. A publication commits only while that revision is unchanged, with
//! one point read and no copy of the evidence.

use hub_core::{
    ids::{AccountId, PacketId},
    relationship_publication::RelationshipPublication,
    wire::WireVersion,
};

use crate::{StoreError, account_evidence};

use super::AccountViewCheckpointStoreError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AccountEvidenceMode {
    Checkpoint,
    Publication(PacketId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreparedAccountEvidenceCas {
    account_id: AccountId,
    mode: AccountEvidenceMode,
    revision: u64,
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

    pub(crate) const fn revision(&self) -> u64 {
        self.revision
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Seal;

/// The guard of a candidate of `account_id` loaded in `read`, for `publication` or for a plain
/// checkpoint.
pub(super) fn prepare_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    publication: Option<&RelationshipPublication>,
) -> Result<PreparedAccountEvidenceCas, StoreError> {
    let mode = publication.map_or(AccountEvidenceMode::Checkpoint, |publication| {
        AccountEvidenceMode::Publication(publication.packet_id)
    });
    Ok(prepared(
        account_id,
        mode,
        account_evidence::revision_in_read(read, account_id)?,
    ))
}

fn prepared(
    account_id: AccountId,
    mode: AccountEvidenceMode,
    revision: u64,
) -> PreparedAccountEvidenceCas {
    let mut prepared = PreparedAccountEvidenceCas {
        account_id,
        mode,
        revision,
        digest: [0; 32],
        _seal: Seal,
    };
    prepared.digest = derive_digest(&prepared);
    prepared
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
    if prepared.digest != derive_digest(prepared) {
        return Err(AccountViewCheckpointStoreError::CandidateMismatch);
    }
    Ok(())
}

/// Checks a proof that remains inaccessible outside the account-view boundary: one point read.
pub(crate) fn check_sealed_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedAccountEvidenceCas,
) -> Result<(), AccountViewCheckpointStoreError> {
    let current = account_evidence::revision_in_write(write, prepared.account_id)?;
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_point_read();
    if current != prepared.revision {
        return Err(AccountViewCheckpointStoreError::CandidateChanged);
    }
    Ok(())
}

pub(crate) fn check_in_read(
    read: &redb::ReadTransaction,
    prepared: &PreparedAccountEvidenceCas,
) -> Result<(), AccountViewCheckpointStoreError> {
    verify_prepared(prepared)?;
    if account_evidence::revision_in_read(read, prepared.account_id)? != prepared.revision {
        return Err(AccountViewCheckpointStoreError::CandidateChanged);
    }
    Ok(())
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
    hasher.update(&prepared.revision.to_be_bytes());
    *hasher.finalize().as_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DocumentDescriptor, Store, UntrustedAccountViewEvidence};
    use hub_core::{
        governance::{DocumentIdBody, ScopeIdBody, derive_scope_id},
        ids::DocumentId,
        wire::DocumentKind,
    };
    use redb::ReadableDatabase;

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
    fn prepared_digest_binds_identity_mode_and_revision() {
        let original = prepared(
            AccountId::from_bytes([7; 32]),
            AccountEvidenceMode::Checkpoint,
            3,
        );
        let mut changed = original.clone();
        changed.account_id = AccountId::from_bytes([10; 32]);
        assert_ne!(original.digest, derive_digest(&changed));

        let mut changed = original.clone();
        changed.mode = AccountEvidenceMode::Publication(PacketId::from_bytes([11; 32]));
        assert_ne!(original.digest, derive_digest(&changed));

        let mut changed = original.clone();
        changed.revision = 4;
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
        let token = super::super::derive_evidence_token(&candidate).unwrap();

        let mut changed = candidate.clone();
        changed
            .governance_frontier
            .push(hub_core::ids::GovernanceOpId::from_bytes([15; 32]));
        assert_ne!(
            token,
            super::super::derive_evidence_token(&changed).unwrap()
        );

        let mut changed = candidate;
        changed
            .reservations
            .push(super::super::AccountViewRelationshipReservation {
                retired: false,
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
    fn writer_check_reads_the_revision_and_rejects_digest_tamper() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let account = AccountId::from_bytes([9; 32]);
        let read = store.database().begin_read().unwrap();
        let original = prepare_in_read(&read, account, None).unwrap();
        drop(read);

        let write = store.database().begin_write().unwrap();
        check_in_write(&write, &original).unwrap();
        account_evidence::touch_account_in_write(&write, account).unwrap();
        assert!(matches!(
            check_in_write(&write, &original),
            Err(AccountViewCheckpointStoreError::CandidateChanged)
        ));
        drop(write);

        let mut tampered = original;
        tampered.revision += 1;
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
