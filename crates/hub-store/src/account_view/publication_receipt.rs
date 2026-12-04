//! Process-local provenance for a successfully committed checkpoint. No row
//! format changes: restart starts empty and requires a fresh trusted publication.

use hub_core::ids::AccountId;
use hub_viewbase::ValidatedAccountViewCheckpoint;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishedAccountViewReceipt {
    account: AccountId,
    revision: u64,
    generation: u64,
    view_root: [u8; 32],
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
    /// P-2: the row-set root this publication committed, device-local like the old view id.
    pub fn view_root(&self) -> [u8; 32] {
        self.view_root
    }
    pub fn matches(&self, view: &ValidatedAccountViewCheckpoint) -> bool {
        self.account == view.checkpoint().account_id && self.token == view.evidence_token()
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
        view_root: [u8; 32],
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
            view_root,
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
        account_view::AccountEvidenceFrontier, bounded::BoundedVec, governance::GovernanceRefs,
        ids::IrohEndpointId, wire::WireVersion,
    };
    use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
    use hub_viewbase::{
        AccountReducerInput, DocumentCatalog, ManifestCatalog, build_account_view,
        prepare_account_view_checkpoint, reduce_account, validate_complete_governance,
    };
    use redb::ReadableDatabase as _;

    struct Entropy(u8);
    impl EntropySource for Entropy {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
            bytes.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    /// Hostile audit of land/c2 (H22): the catch-up allowance counts the store's elapsed queue
    /// clock, never the raw wall clock: a wall clock pushed a month forward raises the reduction
    /// anchor by at most one day's catch-up.
    #[test]
    fn pushing_the_clock_forward_does_not_raise_the_catch_up_allowance() {
        let temp = tempfile::tempdir().unwrap();
        let store = crate::Store::open(Some(temp.path())).unwrap();
        let account = AccountId::from_bytes([7; 32]);
        let write = store.database().begin_write().unwrap();
        crate::account_view::raise_core_anchor_at_in_write(
            &write,
            account,
            5,
            store.queue_clock().total_ms(),
        )
        .unwrap();
        write.commit().unwrap();
        let month = 30 * 24 * 60 * 60 * 1000;
        let _ = store
            .queue_clock()
            .advance(hub_core::time::elapsed::Sample {
                wall_ms: hub_core::time::unix_now_ms_saturating() + month,
                monotonic: None,
            });
        assert!(
            store.account_views().reduction_anchor(account).unwrap()
                <= 5 + hub_core::limits::CORE_GENERATION_CATCH_UP_PER_DAY
        );
    }

    #[test]
    fn the_anchor_is_written_with_the_view_and_never_lowered() {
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
                documents: BoundedVec::new(vec![]).unwrap(),
                peer_governance: BoundedVec::new(vec![]).unwrap(),
            },
            BTreeMap::new(),
        )
        .unwrap()
        .with_anchor_generation(Some(5));
        let first = store
            .account_views()
            .publish_rebuilt_checkpoint_with_receipt(&candidate, &view)
            .unwrap();
        assert_eq!(
            store.account_views().anchor_generation(account).unwrap(),
            5,
            "the anchor is written with the view"
        );
        // WF-28: the persisted applied checkpoint is this four-byte anchor generation, never an
        // account-view body, so no store-only body needs a wire region for it.
        {
            let read = store.database().begin_read().unwrap();
            let value = read
                .open_table(crate::schema::ACCOUNT_CORE_ANCHORS)
                .unwrap()
                .get(account.as_bytes().as_slice())
                .unwrap()
                .unwrap();
            assert_eq!(&value.value()[..4], &5_u32.to_be_bytes());
            assert_eq!(value.value().len(), 12, "the anchor records when it rose");
            let raised_at = u64::from_be_bytes(value.value()[4..].try_into().unwrap());
            assert!(raised_at <= store.queue_clock().total_ms());
        }
        // L17: the instant a raise records feeds the anchor every reduction uses: two days of
        // the store's elapsed clock after the raise, the evidence a publication or a rebuild
        // loads carries the caught-up anchor.
        {
            let write = store.database().begin_write().unwrap();
            write
                .open_table(crate::schema::ACCOUNT_CORE_ANCHORS)
                .unwrap()
                .remove(account.as_bytes().as_slice())
                .unwrap();
            crate::account_view::raise_core_anchor_at_in_write(
                &write,
                account,
                5,
                store.queue_clock().total_ms(),
            )
            .unwrap();
            write.commit().unwrap();
            // Each restart-like sample credits at most one day: two of them, two days.
            for day in 1..=2 {
                let _ = store
                    .queue_clock()
                    .advance(hub_core::time::elapsed::Sample {
                        wall_ms: hub_core::time::unix_now_ms_saturating()
                            + day * 24 * 60 * 60 * 1000,
                        monotonic: None,
                    });
            }
            let caught_up = 5 + 2 * hub_core::limits::CORE_GENERATION_CATCH_UP_PER_DAY;
            assert_eq!(store.account_views().anchor_generation(account).unwrap(), 5);
            assert_eq!(
                store.account_views().reduction_anchor(account).unwrap(),
                caught_up,
                "the rebuild path reduces under the caught-up anchor"
            );
            let evidence = store
                .account_views()
                .load_checkpoint_candidate(account)
                .unwrap();
            assert_eq!(evidence.anchor_generation(), 5);
            assert_eq!(
                evidence.reduction_anchor(),
                caught_up,
                "the publication path reduces under the caught-up anchor"
            );
        }
        assert!(first.matches(&view));
        assert!(store.account_views().receipt_is_current(&first).unwrap());
        let no_rotation = view.clone().with_anchor_generation(None);
        let second = store
            .account_views()
            .publish_rebuilt_checkpoint_with_receipt(&candidate, &no_rotation)
            .unwrap();
        assert_eq!(
            store.account_views().anchor_generation(account).unwrap(),
            5,
            "a publication that applied nothing never lowers the anchor"
        );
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
            .open_table(crate::schema::ACCOUNT_VIEW_HEADER)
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
            let uncommitted = registry
                .prepare(second.revision(), second.view_root(), &view)
                .unwrap();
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
        crate::account_evidence::touch_account_in_write(&write, account).unwrap();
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
            reopened.account_views().anchor_generation(account).unwrap(),
            5,
            "the anchor survives a restart"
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
