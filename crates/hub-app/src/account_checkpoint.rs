//! P-ACCOUNT-LOG AL5-lite: writing the account checkpoint and pruning what it covers.
//!
//! A device whose view holds retired activity operations that no applied checkpoint covers
//! writes one: every selector it holds is covered at its head, and every other operation is
//! current. Once a checkpoint applies, each store replaces its own covered activity rows with
//! their pruned links, behind a cursor per selector, and detaches the activity documents that hold
//! nothing else. Activity is no longer signed (AL2), so an account writes about one checkpoint per
//! device that held activity, and then none.

use hub_core::{
    bounded::LimitError,
    codec::{CanonicalWireError, encode_canonical_body},
    domain::{
        AccountCheckpoint, AccountOperationBody, AccountOperationPayload, OperationCausalParents,
    },
    governance::{
        DocumentIdBody, DomainOperationPayload, OperationIdBody, SignedOp, SignedOpUnsigned,
        derive_operation_id,
    },
    ids::{AccountId, ManifestId, OperationId},
    wire::{AccountOperationKind, DeviceOperationKind, WireVersion},
};
use hub_crypto::{CryptoError, DeviceKeyBundle};
use hub_store::{DocumentStoreError, SourceHead, SourceSelector, SourceStoreError, StoreError};
use hub_viewbase::{
    AppliedAccountCheckpoint, SourceReduction, prepare_account_checkpoint,
    uncovered_activity_operations,
};

use crate::{
    AccountCoreRecoveryError, HubApp, RebuildAccountViewError,
    sync::{
        AccountDocumentDescriptor, DocumentActor, DocumentError, DocumentLimits, PublicationError,
        SignedOpDocument,
    },
};

const MAX_SOURCE_HEAD_RETRIES: usize = 4;
/// Rows one pruning transaction reads: the source log's page bound.
const PRUNE_BATCH_ROWS: usize = 1_024;

/// What one [`AccountCheckpointUseCases::maintain`] pass did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccountCheckpointReport {
    /// The checkpoint this pass wrote, if one was due.
    pub written: Option<OperationId>,
    /// Local source rows replaced with their pruned links.
    pub pruned_rows: u64,
    /// Activity documents detached.
    pub detached_documents: u64,
}

pub struct AccountCheckpointUseCases<'app> {
    app: &'app HubApp,
}

impl<'app> AccountCheckpointUseCases<'app> {
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }

    /// Writes the local account's checkpoint, signed by `device`, when its view holds activity
    /// no applied checkpoint covers; then prunes what the applied checkpoint covers. A store
    /// without activity documents has nothing to do and reads no view; one with them reads it
    /// once or twice, until the pruning detached them.
    pub fn maintain(
        &self,
        device: &DeviceKeyBundle,
        created_at_ms: u64,
    ) -> Result<AccountCheckpointReport, AccountCheckpointError> {
        let identity = self
            .app
            .store()
            .local_identity()?
            .ok_or(AccountCheckpointError::AccountNotInitialized)?;
        if identity.device_id() != device.device_id()
            || identity.device_generation() != device.generation()
        {
            return Err(AccountCheckpointError::LocalDeviceMismatch);
        }
        let account_id = identity.account_id();
        let activity = self
            .app
            .store()
            .documents()
            .activity_descriptors(account_id)?;
        if activity.is_empty() {
            return Ok(AccountCheckpointReport::default());
        }
        let selector = SourceSelector {
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        let written = self.write_if_due(identity, selector, device, created_at_ms)?;
        let prepared = self.app.prepare_rebuilt_account_view(account_id)?;
        let mut report = AccountCheckpointReport {
            written,
            ..AccountCheckpointReport::default()
        };
        if let Some(applied) = prepared.applied_checkpoint.as_ref() {
            report.pruned_rows = self.prune_local_rows(selector, applied)?;
            report.detached_documents =
                self.detach_activity_documents(account_id, applied, activity)?;
        }
        Ok(report)
    }

    fn write_if_due(
        &self,
        identity: hub_store::LocalIdentity,
        selector: SourceSelector,
        device: &DeviceKeyBundle,
        created_at_ms: u64,
    ) -> Result<Option<OperationId>, AccountCheckpointError> {
        let actor = DocumentActor::new(device.device_id(), device.generation())?;
        for _ in 0..MAX_SOURCE_HEAD_RETRIES {
            let prepared = self.app.prepare_rebuilt_account_view(selector.account_id)?;
            let target = prepared.core_authoring_target()?;
            let descriptor = target.authoring_descriptor()?;
            if uncovered_activity_operations(&prepared.sources) == 0 {
                return Ok(None);
            }
            let expected_head = self.app.store().local_sources().head(selector)?;
            if own_head(&prepared.sources, selector) != expected_head {
                continue;
            }
            let applied = prepared.applied_checkpoint.as_ref();
            let Some(checkpoint) = prepare_account_checkpoint(applied, &prepared.sources) else {
                return Ok(None);
            };
            self.app
                .recover_local_account_core_target(identity, &target)?;
            let manifest = &prepared.base.snapshot().id_body.manifest;
            let operation = build_operation(
                device,
                manifest.manifest_id,
                &descriptor,
                expected_head,
                &checkpoint,
                created_at_ms,
            )?;
            let local = device.prove_locally_authored(&operation)?;
            match self.app.local_documents().publish_at_governance_frontier(
                &local,
                expected_head,
                manifest.id_body.governance_heads.as_slice(),
                descriptor.clone(),
                actor.clone(),
                DocumentLimits::production(),
            ) {
                Ok(_) => return Ok(Some(operation.unsigned.operation_id)),
                Err(PublicationError::Source(SourceStoreError::HeadConflict { .. })) => continue,
                Err(error) => return Err(AccountCheckpointError::Publication(Box::new(error))),
            }
        }
        Err(AccountCheckpointError::ConcurrentSourceUpdates)
    }

    /// Replaces this device's covered activity rows with their pruned links, batch by batch.
    fn prune_local_rows(
        &self,
        selector: SourceSelector,
        applied: &AppliedAccountCheckpoint,
    ) -> Result<u64, AccountCheckpointError> {
        let Some(covered) = applied
            .checkpoint()
            .covered_head(selector.device_id, selector.device_generation)
        else {
            return Ok(0);
        };
        let mut pruned = 0_u64;
        loop {
            let progress = self.app.store().local_sources().prune_covered_rows(
                selector,
                applied.operation_id(),
                covered.source_seq,
                PRUNE_BATCH_ROWS,
                |operation| applied.prunes(operation),
            )?;
            pruned = pruned.saturating_add(progress.pruned);
            if progress.complete {
                return Ok(pruned);
            }
        }
    }

    /// Detaches every activity document whose operations the checkpoint all lets prune.
    fn detach_activity_documents(
        &self,
        account_id: AccountId,
        applied: &AppliedAccountCheckpoint,
        activity: Vec<DocumentIdBody>,
    ) -> Result<u64, AccountCheckpointError> {
        let documents = self.app.store().documents();
        let mut detached = 0_u64;
        for body in activity {
            let descriptor = AccountDocumentDescriptor::new(account_id, body)?;
            let document_id = descriptor.document_id;
            let Some(snapshot) = documents.get(account_id, document_id)? else {
                continue;
            };
            let (extracted, _) = SignedOpDocument::extract_saved(
                descriptor,
                &snapshot.bytes,
                DocumentLimits::production(),
            )?;
            if extracted
                .operations
                .iter()
                .all(|operation| applied.prunes(operation))
            {
                documents.detach(account_id, document_id, snapshot.revision)?;
                detached = detached.saturating_add(1);
            }
        }
        Ok(detached)
    }
}

/// This device's head as its source reduction holds it: its newest accepted operation, or the
/// covered head when that is newer.
fn own_head(sources: &[SourceReduction], selector: SourceSelector) -> Option<SourceHead> {
    let reduction = sources.iter().find(|reduction| {
        reduction.device_id() == selector.device_id
            && reduction.device_generation() == selector.device_generation
    })?;
    let accepted = reduction
        .accepted()
        .iter()
        .map(|accepted| {
            let unsigned = &accepted.operation().unsigned;
            (unsigned.id_body.source_seq, unsigned.operation_id)
        })
        .max();
    let covered = reduction
        .covered()
        .map(|head| (head.source_seq, head.operation_id));
    accepted
        .max(covered)
        .map(|(source_seq, operation_id)| SourceHead {
            source_seq,
            operation_id,
        })
}

fn build_operation(
    device: &DeviceKeyBundle,
    manifest_id: ManifestId,
    descriptor: &AccountDocumentDescriptor,
    expected_head: Option<SourceHead>,
    checkpoint: &AccountCheckpoint,
    created_at_ms: u64,
) -> Result<SignedOp, AccountCheckpointError> {
    let payload = AccountOperationPayload {
        version: WireVersion::new(),
        operation_kind: AccountOperationKind::ACCOUNT_CHECKPOINT,
        causal_parents: OperationCausalParents::new(Vec::new())?,
        operation_body: AccountOperationBody::new(encode_canonical_body(checkpoint)?)?,
    };
    let source_seq = expected_head
        .map_or(Some(1), |head| head.source_seq.checked_add(1))
        .ok_or(AccountCheckpointError::SourceSequenceExhausted)?;
    let id_body = OperationIdBody {
        version: WireVersion::new(),
        account_id: descriptor.account_id,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        source_seq,
        previous_operation_id: expected_head.map(|head| head.operation_id),
        created_at_ms,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: DomainOperationPayload::new(encode_canonical_body(&payload)?)?,
    };
    Ok(device.sign_operation(SignedOpUnsigned {
        version: WireVersion::new(),
        operation_id: derive_operation_id(&id_body)?,
        id_body,
    })?)
}

#[derive(Debug, thiserror::Error)]
pub enum AccountCheckpointError {
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("unlocked local device does not match the durable identity")]
    LocalDeviceMismatch,
    #[error("local source sequence is exhausted")]
    SourceSequenceExhausted,
    #[error("local source changed too often while writing the account checkpoint")]
    ConcurrentSourceUpdates,
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Source(#[from] SourceStoreError),
    #[error(transparent)]
    Documents(#[from] DocumentStoreError),
    #[error(transparent)]
    Document(#[from] DocumentError),
    #[error(transparent)]
    CoreAuthoring(#[from] crate::sync::AccountCoreAuthoringError),
    #[error(transparent)]
    Publication(Box<PublicationError>),
    #[error(transparent)]
    Rebuild(#[from] RebuildAccountViewError),
    #[error("account-core recovery failed")]
    Recovery(#[source] Box<AccountCoreRecoveryError>),
}

impl From<AccountCoreRecoveryError> for AccountCheckpointError {
    fn from(error: AccountCoreRecoveryError) -> Self {
        Self::Recovery(Box::new(error))
    }
}
