use hub_store::{
    DocumentRecoveryCursor, DocumentRecoveryStoreError, LocalIdentity, SourceSelector,
    SourceStoreError, StoreError,
};

use hub_core::{
    codec::decode_canonical_body,
    domain::{AccountCheckpoint, AccountOperationPayload},
    wire::{AccountOperationKind, DocumentKind},
};

use crate::{
    HubApp,
    sync::{
        AccountDocumentDescriptor, DocumentActor, DocumentError, DocumentLimits, PublicationError,
        SignedOpDocument,
    },
};

fn local_selector(identity: LocalIdentity) -> SourceSelector {
    SourceSelector {
        account_id: identity.account_id(),
        device_id: identity.device_id(),
        device_generation: identity.device_generation(),
    }
}

impl HubApp {
    /// Recovers this device's operations into every account-core generation the store holds:
    /// generation one before any rotation, and afterwards the live rotated containers
    /// (P-ACCOUNT-LOG AL6). A detached generation is never recreated, and a rotated one is read
    /// from this device's head as its checkpoint covered it. Startup needs no account view, so a
    /// staged relationship publication's gate never holds it back.
    pub(crate) fn recover_local_account_core_document(
        &self,
        identity: LocalIdentity,
    ) -> Result<(), AccountCoreRecoveryError> {
        if self.store().local_identity()? != Some(identity) {
            return Err(AccountCoreRecoveryError::LocalIdentityMismatch);
        }
        let account_id = identity.account_id();
        let selector = local_selector(identity);
        let mut cores: Vec<_> = self
            .store()
            .documents()
            .catalog_entries(account_id)?
            .into_iter()
            .filter_map(|entry| entry.descriptor.account)
            .filter(|body| body.document_kind == DocumentKind::ACCOUNT_CORE)
            .collect();
        if cores.is_empty() {
            cores.push(AccountDocumentDescriptor::account_core(account_id)?.body);
        }
        for body in cores {
            let descriptor = AccountDocumentDescriptor::new(account_id, body)?;
            let floor = self.rotated_core_floor(&descriptor, selector)?;
            self.recover_local_account_core_descriptor(identity, descriptor, floor)?;
        }
        Ok(())
    }

    pub(crate) fn recover_local_account_core_target(
        &self,
        identity: LocalIdentity,
        target: &crate::sync::account_core_target::AccountCoreTarget,
    ) -> Result<(), AccountCoreRecoveryError> {
        let floor = target.recovery_floor(local_selector(identity));
        self.recover_local_account_core_descriptor(identity, target.descriptor().clone(), floor)
    }

    /// Recovers this device's operations into the held account core `descriptor` before it is
    /// detached, so an own operation whose document write failed after its source row committed
    /// is carried with the rest (P-ACCOUNT-LOG AL6).
    pub(crate) fn recover_local_account_core_generation(
        &self,
        identity: LocalIdentity,
        descriptor: &AccountDocumentDescriptor,
    ) -> Result<(), AccountCoreRecoveryError> {
        let floor = self.rotated_core_floor(descriptor, local_selector(identity))?;
        self.recover_local_account_core_descriptor(identity, descriptor.clone(), floor)
    }

    /// For a rotated container, the lowest head its checkpoints covered of `selector`, below
    /// which the device wrote nothing into it; zero for generation one.
    fn rotated_core_floor(
        &self,
        descriptor: &AccountDocumentDescriptor,
        selector: SourceSelector,
    ) -> Result<u64, AccountCoreRecoveryError> {
        if descriptor.body.generation < 2 {
            return Ok(0);
        }
        let Some(snapshot) = self
            .store()
            .documents()
            .get(descriptor.account_id, descriptor.document_id)?
        else {
            return Ok(0);
        };
        let (extracted, _) = SignedOpDocument::extract_saved(
            descriptor.clone(),
            &snapshot.bytes,
            DocumentLimits::production(),
        )?;
        Ok(extracted
            .operations
            .iter()
            .filter(|operation| operation.unsigned.id_body.document_id == descriptor.document_id)
            .filter_map(|operation| {
                let payload = decode_canonical_body::<AccountOperationPayload>(
                    operation.unsigned.id_body.payload.as_slice(),
                )
                .ok()?;
                (payload.operation_kind == AccountOperationKind::ACCOUNT_CHECKPOINT)
                    .then(|| {
                        decode_canonical_body::<AccountCheckpoint>(
                            payload.operation_body.as_slice(),
                        )
                        .ok()
                    })
                    .flatten()
            })
            .map(|checkpoint| {
                checkpoint
                    .covered_head(selector.device_id, selector.device_generation)
                    .map_or(0, |head| head.source_seq)
            })
            .min()
            .unwrap_or(0))
    }

    fn recover_local_account_core_descriptor(
        &self,
        identity: LocalIdentity,
        descriptor: AccountDocumentDescriptor,
        floor: u64,
    ) -> Result<(), AccountCoreRecoveryError> {
        if descriptor.account_id != identity.account_id()
            || self.store().local_identity()? != Some(identity)
        {
            return Err(AccountCoreRecoveryError::LocalIdentityMismatch);
        }
        let selector = local_selector(identity);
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
        let first = floor
            .checked_add(1)
            .ok_or(AccountCoreRecoveryError::SourceSequenceExhausted)?;
        if let Some(watermark) = watermark
            && watermark >= first
            && !self.document_recovery_is_validated(cursor, watermark)?
        {
            self.recover_account_core_range(
                selector,
                &descriptor,
                &actor,
                cursor,
                first,
                watermark,
            )?;
        }
        if watermark.is_some_and(|watermark| watermark >= target_head.source_seq)
            || target_head.source_seq < first
        {
            return Ok(());
        }
        let from_source_seq = watermark.map_or(Ok(first), |watermark| {
            watermark
                .checked_add(1)
                .map(|next| next.max(first))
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
    Cursor(#[from] DocumentRecoveryStoreError),
    #[error("account-core publication recovery failed")]
    Publication(#[source] Box<PublicationError>),
    #[error(transparent)]
    Documents(#[from] hub_store::DocumentStoreError),
}

impl From<PublicationError> for AccountCoreRecoveryError {
    fn from(error: PublicationError) -> Self {
        Self::Publication(Box::new(error))
    }
}
