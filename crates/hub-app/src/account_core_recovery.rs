use hub_store::{
    DocumentRecoveryCursor, DocumentRecoveryStoreError, LocalIdentity, SourceSelector,
    SourceStoreError, StoreError,
};

use crate::{
    HubApp,
    sync::{
        AccountDocumentDescriptor, DocumentActor, DocumentError, DocumentLimits, PublicationError,
    },
};

impl HubApp {
    pub(crate) fn recover_local_account_core_document(
        &self,
        identity: LocalIdentity,
    ) -> Result<(), AccountCoreRecoveryError> {
        if self.store().local_identity()? != Some(identity) {
            return Err(AccountCoreRecoveryError::LocalIdentityMismatch);
        }
        // Startup preserves its generation-one contract and does not scan history again.
        let descriptor = AccountDocumentDescriptor::account_core(identity.account_id())?;
        self.recover_local_account_core_descriptor(identity, descriptor)
    }

    pub(crate) fn recover_local_account_core_target(
        &self,
        identity: LocalIdentity,
        target: &crate::sync::account_core_target::AccountCoreTarget,
    ) -> Result<(), AccountCoreRecoveryError> {
        let descriptor = target.authoring_descriptor()?;
        if descriptor.account_id != identity.account_id() {
            return Err(AccountCoreRecoveryError::LocalIdentityMismatch);
        }
        self.recover_local_account_core_descriptor(identity, descriptor)
    }

    fn recover_local_account_core_descriptor(
        &self,
        identity: LocalIdentity,
        descriptor: AccountDocumentDescriptor,
    ) -> Result<(), AccountCoreRecoveryError> {
        if self.store().local_identity()? != Some(identity) {
            return Err(AccountCoreRecoveryError::LocalIdentityMismatch);
        }
        let selector = SourceSelector {
            account_id: identity.account_id(),
            device_id: identity.device_id(),
            device_generation: identity.device_generation(),
        };
        let Some(target_head) = self.store().local_sources().head(selector)? else {
            return Ok(());
        };
        let actor = DocumentActor::new(identity.device_id(), identity.device_generation())?;
        let cursor = DocumentRecoveryCursor {
            selector,
            document_id: descriptor.document_id,
        };
        let watermark = self.store().document_recovery().watermark(cursor)?;
        if watermark.is_some_and(|watermark| watermark > target_head.source_seq) {
            return Err(AccountCoreRecoveryError::WatermarkAheadOfSource);
        }
        if let Some(watermark) = watermark
            && !self.document_recovery_is_validated(cursor, watermark)?
        {
            self.recover_account_core_range(selector, &descriptor, &actor, cursor, 1, watermark)?;
        }
        if watermark == Some(target_head.source_seq) {
            return Ok(());
        }
        let from_source_seq = watermark.map_or(Ok(1), |watermark| {
            watermark
                .checked_add(1)
                .ok_or(AccountCoreRecoveryError::SourceSequenceExhausted)
        })?;
        self.recover_account_core_range(
            selector,
            &descriptor,
            &actor,
            cursor,
            from_source_seq,
            target_head.source_seq,
        )
    }

    fn recover_account_core_range(
        &self,
        selector: SourceSelector,
        descriptor: &AccountDocumentDescriptor,
        actor: &DocumentActor,
        cursor: DocumentRecoveryCursor,
        mut from_source_seq: u64,
        through_source_seq: u64,
    ) -> Result<(), AccountCoreRecoveryError> {
        while from_source_seq <= through_source_seq {
            let remaining = through_source_seq - from_source_seq + 1;
            let max_records =
                usize::try_from(remaining.min(crate::sync::MAX_RECOVERY_BATCH_RECORDS as u64))
                    .expect("bounded recovery batch fits usize");
            let report = self.local_documents().recover_document_batch(
                selector,
                from_source_seq,
                max_records,
                descriptor.clone(),
                actor.clone(),
                DocumentLimits::production(),
            )?;
            if report.next_source_seq <= from_source_seq {
                return Err(AccountCoreRecoveryError::RecoveryDidNotAdvance);
            }
            let through_source_seq = report.next_source_seq - 1;
            self.store()
                .document_recovery()
                .advance(cursor, through_source_seq)?;
            self.mark_document_recovery_validated(cursor, through_source_seq)?;
            from_source_seq = report.next_source_seq;
        }
        Ok(())
    }

    fn document_recovery_is_validated(
        &self,
        cursor: DocumentRecoveryCursor,
        through_source_seq: u64,
    ) -> Result<bool, AccountCoreRecoveryError> {
        let validations = self
            .document_recovery_validations
            .lock()
            .map_err(|_| AccountCoreRecoveryError::ValidationStateUnavailable)?;
        Ok(validations
            .get(&cursor)
            .is_some_and(|validated| *validated >= through_source_seq))
    }

    fn mark_document_recovery_validated(
        &self,
        cursor: DocumentRecoveryCursor,
        through_source_seq: u64,
    ) -> Result<(), AccountCoreRecoveryError> {
        let mut validations = self
            .document_recovery_validations
            .lock()
            .map_err(|_| AccountCoreRecoveryError::ValidationStateUnavailable)?;
        validations
            .entry(cursor)
            .and_modify(|validated| *validated = (*validated).max(through_source_seq))
            .or_insert(through_source_seq);
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AccountCoreRecoveryError {
    #[error("local identity changed during account-core recovery")]
    LocalIdentityMismatch,
    #[error("local source sequence is exhausted")]
    SourceSequenceExhausted,
    #[error("account-core recovery did not advance")]
    RecoveryDidNotAdvance,
    #[error("document recovery watermark is ahead of the local source")]
    WatermarkAheadOfSource,
    #[error("document recovery validation state is unavailable")]
    ValidationStateUnavailable,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Source(#[from] SourceStoreError),
    #[error(transparent)]
    Document(#[from] DocumentError),
    #[error(transparent)]
    CoreAuthoring(#[from] crate::sync::AccountCoreAuthoringError),
    #[error(transparent)]
    Cursor(#[from] DocumentRecoveryStoreError),
    #[error("account-core publication recovery failed")]
    Publication(#[source] Box<PublicationError>),
}

impl From<PublicationError> for AccountCoreRecoveryError {
    fn from(error: PublicationError) -> Self {
        Self::Publication(Box::new(error))
    }
}
