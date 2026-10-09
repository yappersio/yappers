//! Pure account-core target capability from an already verified preparation.
//! Never selects a global maximum generation or authorizes a write by itself.
//! A future transaction must recheck the exact source/document/evidence snapshot.
use super::{
    AccountDocumentDescriptor, DocumentError, rotation_preparation::PreparedRotatingDocument,
};
use crate::account_view_publication::PreparedAccountViewPublication;
use hub_core::{
    ids::{ManifestId, OperationId},
    view::TrustedSourceHeads,
    wire::DocumentKind,
};
use hub_viewbase::{AccountReduction, AppliedAccountCheckpoint, domain::DecodedDomainBody};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AccountCoreTargetBinding {
    AccountViewEvidence {
        token: [u8; 32],
        document_revision: Option<u64>,
        document_heads: Vec<[u8; 32]>,
    },
    /// This is a staged container, not the account's durable current generation.
    StagedContainer { heads: Vec<[u8; 32]> },
}

#[derive(Clone, Debug)]
pub(crate) struct AccountCoreTarget {
    descriptor: AccountDocumentDescriptor,
    checkpoint: Option<OperationId>,
    manifest: ManifestId,
    source_heads: TrustedSourceHeads,
    binding: AccountCoreTargetBinding,
}

impl AccountCoreTarget {
    pub(crate) fn descriptor(&self) -> &AccountDocumentDescriptor {
        &self.descriptor
    }
    pub(crate) fn generation(&self) -> u32 {
        self.descriptor.body.generation
    }
    pub(crate) fn checkpoint(&self) -> Option<OperationId> {
        self.checkpoint
    }
    pub(crate) fn manifest(&self) -> ManifestId {
        self.manifest
    }
    pub(crate) fn source_heads(&self) -> &TrustedSourceHeads {
        &self.source_heads
    }
    pub(crate) fn binding(&self) -> &AccountCoreTargetBinding {
        &self.binding
    }
}

/// Local refusal until higher-generation recovery and durable CAS are complete.
/// This does not advertise AL6 or grant a staged candidate live authority.
#[derive(Debug, thiserror::Error)]
pub enum AccountCoreAuthoringError {
    #[error("verified account-core target is unavailable")]
    InvalidTarget,
    #[error("account-core generation {generation} authoring is not activated")]
    GenerationUnavailable { generation: u32 },
    #[error("staged account-core evidence does not authorize a live write")]
    StagedTarget,
}

impl AccountCoreTarget {
    pub(crate) fn authoring_descriptor(
        &self,
    ) -> Result<AccountDocumentDescriptor, AccountCoreAuthoringError> {
        if !matches!(
            self.binding,
            AccountCoreTargetBinding::AccountViewEvidence { .. }
        ) {
            return Err(AccountCoreAuthoringError::StagedTarget);
        }
        if self.generation() != 1 {
            return Err(AccountCoreAuthoringError::GenerationUnavailable {
                generation: self.generation(),
            });
        }
        Ok(self.descriptor.clone())
    }
}

impl PreparedAccountViewPublication {
    pub(crate) fn core_authoring_target(
        &self,
    ) -> Result<AccountCoreTarget, AccountCoreAuthoringError> {
        let target = self
            .core_generation_target()
            .map_err(|_| AccountCoreAuthoringError::InvalidTarget)?;
        target.authoring_descriptor()?;
        Ok(target)
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum AccountCoreTargetError {
    #[error(transparent)]
    Document(#[from] DocumentError),
    #[error("prepared account and manifest identities do not match")]
    AccountMismatch,
    #[error("higher live core evidence has no accepted rotating checkpoint")]
    UnverifiedCoreEvidence,
    #[error("accepted rotating checkpoint is not in its actual selected container")]
    MissingContainer,
    #[error("accepted checkpoint/source/current signer do not bind the selected generation")]
    CheckpointMismatch,
}

fn verify_rotating_target(
    descriptor: &AccountDocumentDescriptor,
    checkpoint: &AppliedAccountCheckpoint,
    reduction: &AccountReduction,
) -> Result<(), AccountCoreTargetError> {
    descriptor.validate()?;
    let snapshot = &reduction.snapshot().id_body;
    if descriptor.account_id != snapshot.account_id
        || checkpoint.account_id() != snapshot.account_id
        || snapshot.manifest.id_body.account_id != snapshot.account_id
    {
        return Err(AccountCoreTargetError::AccountMismatch);
    }
    let selector = checkpoint.selector();
    let current_signer = snapshot
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|device| (device.device_id, device.device_generation) == selector);
    let source = reduction.domain().decoded.iter().find(|op| {
        op.operation().unsigned.operation_id == checkpoint.operation_id()
            && matches!(op.body(), DecodedDomainBody::AccountCheckpoint(_))
    });
    if descriptor.body.document_kind != DocumentKind::ACCOUNT_CORE
        || descriptor.body.partition != 0
        || descriptor.body.generation < 2
        || descriptor.body.generation != checkpoint.core_generation()
        || !current_signer
        || !reduction.accepts_source_operation(checkpoint.operation_id())
        || source.is_none_or(|op| {
            let body = &op.operation().unsigned.id_body;
            body.account_id != snapshot.account_id
                || body.document_id != descriptor.document_id
                || (body.author_device_id, body.author_device_generation) != selector
        })
    {
        return Err(AccountCoreTargetError::CheckpointMismatch);
    }
    Ok(())
}

impl PreparedRotatingDocument {
    /// Target of this exact verified memory preparation only. No Store/global
    /// current-generation claim follows from a Ready candidate.
    pub(crate) fn core_generation_target(
        &self,
    ) -> Result<AccountCoreTarget, AccountCoreTargetError> {
        verify_rotating_target(self.descriptor(), self.checkpoint(), self.reduction())?;
        Ok(AccountCoreTarget {
            descriptor: self.descriptor().clone(),
            checkpoint: Some(self.checkpoint().operation_id()),
            manifest: self.reduction().snapshot().id_body.manifest.manifest_id,
            source_heads: self.reduction().snapshot().id_body.source_heads.clone(),
            binding: AccountCoreTargetBinding::StagedContainer {
                heads: self.heads().to_vec(),
            },
        })
    }
}

impl PreparedAccountViewPublication {
    /// Select h from this publication's accepted checkpoint, never from an
    /// unverified catalog maximum. The sealed evidence CAS remains the write guard.
    pub(crate) fn core_generation_target(
        &self,
    ) -> Result<AccountCoreTarget, AccountCoreTargetError> {
        let account = self.base.snapshot().id_body.account_id;
        if self.evidence.account_id() != account
            || self.base.snapshot().id_body.manifest.id_body.account_id != account
        {
            return Err(AccountCoreTargetError::AccountMismatch);
        }
        let checkpoint = self
            .applied_checkpoint
            .as_ref()
            .filter(|checkpoint| checkpoint.core_generation() >= 2);
        let descriptor = match checkpoint {
            Some(checkpoint) => AccountDocumentDescriptor::account_core_generation(
                account,
                checkpoint.core_generation(),
            )?,
            None => AccountDocumentDescriptor::account_core(account)?,
        };
        let mut selected = None;
        for document in self.evidence.documents() {
            let Some(body) = document.descriptor.account.as_ref() else {
                continue;
            };
            if body.document_kind != DocumentKind::ACCOUNT_CORE {
                continue;
            }
            if checkpoint.is_none()
                && (body.generation != 1
                    || body != &descriptor.body
                    || document.document_id != descriptor.document_id)
            {
                return Err(AccountCoreTargetError::UnverifiedCoreEvidence);
            }
            if document.document_id == descriptor.document_id {
                if body != &descriptor.body || selected.is_some() {
                    return Err(AccountCoreTargetError::CheckpointMismatch);
                }
                selected = Some(document);
            }
        }
        if let Some(checkpoint) = checkpoint {
            if selected.is_none() {
                return Err(AccountCoreTargetError::MissingContainer);
            }
            verify_rotating_target(&descriptor, checkpoint, &self.base)?;
        }
        // A fresh legacy account may not have materialized generation one yet.
        // None binds future creation to an absent document, rather than inventing a revision.
        Ok(AccountCoreTarget {
            descriptor,
            checkpoint: checkpoint.map(AppliedAccountCheckpoint::operation_id),
            manifest: self.base.snapshot().id_body.manifest.manifest_id,
            source_heads: self.base.snapshot().id_body.source_heads.clone(),
            binding: AccountCoreTargetBinding::AccountViewEvidence {
                token: self.evidence.evidence_token(),
                document_revision: selected.map(|document| document.revision),
                document_heads: selected.map_or_else(Vec::new, |document| document.heads.clone()),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HubApp, InitialVaultProtector};

    #[test]
    fn legacy_prepared_target_binds_existing_snapshot_and_remains_generation_one_after_reopen() {
        let temp = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(temp.path())).unwrap();
        let password = hub_crypto::VaultPassword::new("core-target-legacy");
        let crate::AccountInitializationOutcome::Ready(initialized) = app.create_seeded_account_fixture(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            InitialVaultProtector::Password(&password),
        ).unwrap() else { panic!("legacy account must activate"); };
        let account = initialized.identity().account_id();
        let prepared = app.prepare_rebuilt_account_view(account).unwrap();
        let target = prepared.core_generation_target().unwrap();
        assert_eq!(target.generation(), 1);
        assert_eq!(
            prepared
                .core_authoring_target()
                .unwrap()
                .authoring_descriptor()
                .unwrap(),
            *target.descriptor()
        );
        let before = app
            .store()
            .documents()
            .get(account, target.descriptor().document_id)
            .unwrap();
        let mut higher = target.clone();
        higher.descriptor = AccountDocumentDescriptor::account_core_generation(account, 3).unwrap();
        assert!(matches!(
            higher.authoring_descriptor(),
            Err(AccountCoreAuthoringError::GenerationUnavailable { generation: 3 })
        ));
        assert!(matches!(
            app.recover_local_account_core_target(initialized.identity(), &higher),
            Err(crate::AccountCoreRecoveryError::CoreAuthoring(
                AccountCoreAuthoringError::GenerationUnavailable { generation: 3 }
            ))
        ));
        assert_eq!(
            app.store()
                .documents()
                .get(account, target.descriptor().document_id)
                .unwrap(),
            before
        );
        assert!(
            app.store()
                .documents()
                .get(account, higher.descriptor().document_id)
                .unwrap()
                .is_none()
        );
        higher.binding = AccountCoreTargetBinding::StagedContainer { heads: Vec::new() };
        assert!(matches!(
            higher.authoring_descriptor(),
            Err(AccountCoreAuthoringError::StagedTarget)
        ));
        assert_eq!(
            target.descriptor(),
            &AccountDocumentDescriptor::account_core(account).unwrap()
        );
        assert!(target.checkpoint().is_none());
        assert_eq!(
            target.manifest(),
            prepared.base.snapshot().id_body.manifest.manifest_id
        );
        assert_eq!(
            target.source_heads(),
            &prepared.base.snapshot().id_body.source_heads
        );
        assert!(
            matches!(target.binding(), AccountCoreTargetBinding::AccountViewEvidence { token, .. }
            if *token == prepared.evidence.evidence_token())
        );
        let good = app.current_account_view(account).unwrap();
        drop(app);
        let reopened = HubApp::open(Some(temp.path())).unwrap();
        assert_eq!(
            reopened
                .prepare_rebuilt_account_view(account)
                .unwrap()
                .core_generation_target()
                .unwrap()
                .generation(),
            1
        );
        assert_eq!(
            reopened.current_account_view(account).unwrap().snapshot,
            good.snapshot
        );
    }
}
