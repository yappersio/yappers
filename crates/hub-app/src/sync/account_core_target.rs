//! The account-core document a local author writes to (P-ACCOUNT-LOG AL6): the container of the
//! applied rotating checkpoint, or generation one while no rotation applies. It is chosen from a
//! verified account-view preparation, never from the newest generation a catalog lists, so a
//! container whose checkpoint does not apply (yet) receives no new operation.
use super::{AccountDocumentDescriptor, DocumentError};
use crate::{RebuildAccountViewError, account_view_publication::PreparedAccountViewPublication};
use hub_core::ids::AccountId;
use hub_store::{AccountViewCheckpointStoreError, SourceSelector};
use hub_viewbase::SourceSelectorKey;
use std::{collections::BTreeMap, sync::PoisonError};

#[derive(Clone, Debug)]
pub(crate) struct AccountCoreTarget {
    descriptor: AccountDocumentDescriptor,
    /// The applied rotating checkpoint's covered head per selector: a device's operations that
    /// name this generation all lie above its covered head.
    covered: BTreeMap<SourceSelectorKey, u64>,
}

impl AccountCoreTarget {
    pub(crate) fn generation_one(account: AccountId) -> Result<Self, AccountCoreAuthoringError> {
        Ok(Self {
            descriptor: AccountDocumentDescriptor::account_core(account)?,
            covered: BTreeMap::new(),
        })
    }

    pub(crate) fn from_checkpoint(
        descriptor: AccountDocumentDescriptor,
        checkpoint: &hub_core::domain::AccountCheckpoint,
    ) -> Self {
        Self {
            descriptor,
            covered: checkpoint
                .covered
                .as_slice()
                .iter()
                .map(|head| ((head.device_id, head.device_generation), head.source_seq))
                .collect(),
        }
    }

    pub(crate) fn descriptor(&self) -> &AccountDocumentDescriptor {
        &self.descriptor
    }

    /// The source sequence below which `selector` wrote nothing into this generation.
    pub(crate) fn recovery_floor(&self, selector: SourceSelector) -> u64 {
        self.covered
            .get(&(selector.device_id, selector.device_generation))
            .copied()
            .unwrap_or(0)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AccountCoreAuthoringError {
    #[error("the applied rotating checkpoint's account-core container is not in the evidence")]
    MissingContainer,
    #[error(transparent)]
    Document(#[from] DocumentError),
}

impl crate::HubApp {
    /// The account-core generation this device applies and writes to, as a full preparation
    /// finds it, kept per evidence revision so a sibling's catalog request does not rebuild the
    /// view each time.
    pub(crate) fn account_core_target_generation(
        &self,
        account_id: AccountId,
    ) -> Result<u32, RebuildAccountViewError> {
        let revision = self
            .store()
            .account_views()
            .evidence_revision(account_id)
            .map_err(AccountViewCheckpointStoreError::from)?;
        if let Some((cached, generation)) = self
            .account_core_targets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&account_id)
            && *cached == revision
        {
            return Ok(*generation);
        }
        let generation = self
            .prepare_account_authoring(account_id)?
            .core_target_generation();
        self.account_core_targets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(account_id, (revision, generation));
        Ok(generation)
    }
}

impl PreparedAccountViewPublication {
    /// The generation [`Self::core_authoring_target`] names: the applied rotating checkpoint's,
    /// or one.
    pub(crate) fn core_target_generation(&self) -> u32 {
        self.applied_checkpoint
            .as_ref()
            .map_or(1, |checkpoint| checkpoint.core_generation())
    }

    /// The generation of this publication's applied rotating checkpoint; its container is part
    /// of the evidence the publication was prepared from.
    pub(crate) fn core_authoring_target(
        &self,
    ) -> Result<AccountCoreTarget, AccountCoreAuthoringError> {
        let account = self.base.snapshot().id_body.account_id;
        let Some(checkpoint) = self.applied_checkpoint.as_ref() else {
            return Ok(AccountCoreTarget {
                descriptor: AccountDocumentDescriptor::account_core(account)?,
                covered: BTreeMap::new(),
            });
        };
        let descriptor = AccountDocumentDescriptor::account_core_generation(
            account,
            checkpoint.core_generation(),
        )?;
        if !self
            .evidence
            .documents()
            .iter()
            .any(|document| document.document_id == descriptor.document_id)
        {
            return Err(AccountCoreAuthoringError::MissingContainer);
        }
        Ok(AccountCoreTarget {
            descriptor,
            covered: checkpoint
                .checkpoint()
                .covered
                .as_slice()
                .iter()
                .map(|head| ((head.device_id, head.device_generation), head.source_seq))
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HubApp, InitialVaultProtector};

    #[test]
    fn generation_one_target_survives_an_unapplied_higher_container_and_reopen() {
        let temp = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(temp.path())).unwrap();
        let password = hub_crypto::VaultPassword::new("core-target-legacy");
        let crate::AccountInitializationOutcome::Ready(initialized) = app
            .create_seeded_account_fixture(
                "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
                InitialVaultProtector::Password(&password),
            )
            .unwrap()
        else {
            panic!("legacy account must activate");
        };
        let account = initialized.identity().account_id();
        let target = app
            .prepare_rebuilt_account_view(account)
            .unwrap()
            .core_authoring_target()
            .unwrap();
        assert_eq!(
            target.descriptor(),
            &AccountDocumentDescriptor::account_core(account).unwrap()
        );
        let selector = SourceSelector {
            account_id: account,
            device_id: initialized.identity().device_id(),
            device_generation: initialized.identity().device_generation(),
        };
        assert_eq!(target.recovery_floor(selector), 0);
        // A higher container whose checkpoint does not apply is synced evidence, not a target.
        let higher = AccountDocumentDescriptor::account_core_generation(account, 3).unwrap();
        let mut document = crate::sync::SignedOpDocument::create(
            higher.clone(),
            crate::sync::DocumentActor::new(selector.device_id, selector.device_generation)
                .unwrap(),
            crate::sync::DocumentLimits::production(),
        )
        .unwrap();
        let bytes = document.save().unwrap();
        app.store()
            .documents()
            .compare_and_replace(
                &crate::sync::registry::to_store_descriptor(&higher).unwrap(),
                None,
                &[],
                &bytes,
            )
            .unwrap();
        let good = app.rebuild_account_view(account).unwrap().snapshot;
        assert_eq!(
            app.prepare_rebuilt_account_view(account)
                .unwrap()
                .core_authoring_target()
                .unwrap()
                .descriptor(),
            target.descriptor()
        );
        drop(app);
        let reopened = HubApp::open(Some(temp.path())).unwrap();
        assert_eq!(reopened.current_checkpoint(account).unwrap().snapshot, good);
        assert_eq!(
            reopened
                .prepare_rebuilt_account_view(account)
                .unwrap()
                .core_authoring_target()
                .unwrap()
                .descriptor()
                .body
                .generation,
            1
        );
    }
}
