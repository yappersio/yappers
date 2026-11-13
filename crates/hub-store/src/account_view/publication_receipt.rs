//! Process-local provenance for a successfully committed checkpoint. No row
//! format changes: restart starts empty and requires a fresh trusted publication.

use hub_core::ids::{AccountId, AccountViewCheckpointId};
use hub_viewbase::ValidatedAccountViewCheckpoint;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishedAccountViewReceipt {
    account: AccountId,
    revision: u64,
    generation: u64,
    view: AccountViewCheckpointId,
    token: [u8; 32],
}

impl PublishedAccountViewReceipt {
    pub fn account_id(&self) -> AccountId {
        self.account
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn matches(&self, view: &ValidatedAccountViewCheckpoint) -> bool {
        self.account == view.checkpoint().account_id
            && self.view == view.checkpoint().snapshot.view_id
            && self.token == view.evidence_token()
    }
}

#[derive(Default)]
pub(crate) struct PublicationRegistry {
    generation: u64,
    pub(super) current: BTreeMap<AccountId, PublishedAccountViewReceipt>,
}

impl PublicationRegistry {
    pub(super) fn prepare(
        &mut self,
        revision: u64,
        view: &ValidatedAccountViewCheckpoint,
    ) -> Result<PublishedAccountViewReceipt, crate::StoreError> {
        let generation = self
            .generation
            .checked_add(1)
            .ok_or(crate::StoreError::Corrupt(
                "publication generation exhausted",
            ))?;
        self.generation = generation;
        Ok(PublishedAccountViewReceipt {
            account: view.checkpoint().account_id,
            revision,
            generation,
            view: view.checkpoint().snapshot.view_id,
            token: view.evidence_token(),
        })
    }
    pub(super) fn committed(&mut self, receipt: PublishedAccountViewReceipt) {
        self.current.insert(receipt.account, receipt);
    }
    pub(crate) fn invalidate(&mut self, account: AccountId) {
        self.current.remove(&account);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        account_view::AccountEvidenceFrontier,
        bounded::BoundedVec,
        governance::GovernanceRefs,
        ids::{IrohEndpointId, OperationId},
        relationship_store::RelationshipQuarantineFrontier,
        wire::WireVersion,
    };
    use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
    use hub_viewbase::{
        AccountReducerInput, DocumentCatalog, ManifestCatalog, build_account_view,
        prepare_account_view_checkpoint, reduce_account, validate_complete_governance,
    };

    struct Entropy(u8);
    impl EntropySource for Entropy {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
            bytes.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    #[test]
    fn exact_committed_receipts_distinguish_same_revision_and_fail_closed_after_mutation() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::Store::open(Some(dir.path())).unwrap();
        let root = AccountMnemonic::generate(&mut Entropy(10))
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let account = root.account_id();
        let device = DeviceKeyBundle::generate(1, &mut Entropy(20)).unwrap();
        let authorization = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([30; 32]),
                GovernanceRefs::new(vec![]).unwrap(),
                0,
            )
            .unwrap();
        let governance =
            validate_complete_governance(account, std::slice::from_ref(&authorization)).unwrap();
        store
            .governance()
            .merge_closure(
                std::slice::from_ref(&authorization),
                &[authorization.unsigned.governance_op_id],
            )
            .unwrap();
        let mut manifests = ManifestCatalog::new();
        let manifest = governance.authority_snapshot().unwrap().manifest().clone();
        manifests
            .validate_and_insert(&manifest, std::slice::from_ref(&authorization))
            .unwrap();
        store
            .manifests()
            .put_trusted(&manifests.validated_manifest(manifest.manifest_id).unwrap())
            .unwrap();
        let candidate = store
            .account_views()
            .load_checkpoint_candidate(account)
            .unwrap();
        let documents = DocumentCatalog::new(account, &[]).unwrap();
        let base = reduce_account(AccountReducerInput {
            account_id: account,
            governance: &governance,
            sources: &[],
            documents: &documents,
        })
        .unwrap();
        let built = build_account_view(&base, &[], candidate.evidence_token()).unwrap();
        let view = prepare_account_view_checkpoint(
            &built,
            AccountEvidenceFrontier {
                version: WireVersion::new(),
                account_id: account,
                governance_heads: BoundedVec::new(candidate.governance_frontier().to_vec())
                    .unwrap(),
                source_heads: BoundedVec::new(vec![]).unwrap(),
                quarantine: RelationshipQuarantineFrontier::empty(account).unwrap(),
                documents: BoundedVec::new(vec![]).unwrap(),
                peer_governance: BoundedVec::new(vec![]).unwrap(),
            },
            BTreeMap::new(),
        )
        .unwrap()
        .with_applied_checkpoint(Some(OperationId::from_bytes([91; 32])));
        let first = store
            .account_views()
            .publish_rebuilt_checkpoint_with_receipt(&candidate, &view)
            .unwrap();
        assert_eq!(
            store.account_views().applied_checkpoint(account).unwrap(),
            Some(OperationId::from_bytes([91; 32])),
            "the applied checkpoint is written with the view"
        );
        assert!(first.matches(&view));
        assert!(store.account_views().receipt_is_current(&first).unwrap());
        let second = store
            .account_views()
            .publish_rebuilt_checkpoint_with_receipt(&candidate, &view)
            .unwrap();
        assert_eq!(first.revision(), second.revision());
        assert!(second.generation() > first.generation());
        assert!(
            !store.account_views().receipt_is_current(&first).unwrap(),
            "out-of-order remembering cannot revive the older publication"
        );
        assert!(store.account_views().receipt_is_current(&second).unwrap());
        let mut false_metadata = second.clone();
        false_metadata.token[0] ^= 1;
        assert!(!false_metadata.matches(&view));
        assert!(
            !store
                .account_views()
                .receipt_is_current(&false_metadata)
                .unwrap()
        );
        let write = store.database().begin_write().unwrap();
        write
            .open_table(crate::schema::ACCOUNT_VIEW_CHECKPOINTS)
            .unwrap()
            .remove(account.as_bytes().as_slice())
            .unwrap();
        write.commit().unwrap();
        assert!(
            !store.account_views().receipt_is_current(&second).unwrap(),
            "a raw missing row fails closed even without an evidence revision bump"
        );
        let second = store
            .account_views()
            .publish_rebuilt_checkpoint_with_receipt(&candidate, &view)
            .unwrap();

        // An aborted normal writer does not fabricate a committed receipt or
        // remove the current provenance entry.
        {
            let write = store.database().begin_write().unwrap();
            let mut registry = store.account_view_publications.lock().unwrap();
            let uncommitted = registry.prepare(second.revision(), &view).unwrap();
            write.abort().unwrap();
            drop(registry);
            assert!(
                !store
                    .account_views()
                    .receipt_is_current(&uncommitted)
                    .unwrap()
            );
        }
        assert!(store.account_views().receipt_is_current(&second).unwrap());
        let write = store.database().begin_write().unwrap();
        crate::account_evidence::touch_in_write(&write, account).unwrap();
        write.commit().unwrap();
        assert!(!store.account_views().receipt_is_current(&second).unwrap());
        assert!(
            store
                .account_views()
                .publish_rebuilt_checkpoint_with_receipt(&candidate, &view)
                .is_err(),
            "stale prepared evidence cannot publish a proof"
        );
        drop(store);
        let reopened = crate::Store::open(Some(dir.path())).unwrap();
        assert_eq!(
            reopened
                .account_views()
                .applied_checkpoint(account)
                .unwrap(),
            Some(OperationId::from_bytes([91; 32])),
            "the applied checkpoint survives a restart"
        );
        assert!(
            !reopened
                .account_views()
                .receipt_is_current(&second)
                .unwrap(),
            "restart has no process-local proof"
        );
    }
}
