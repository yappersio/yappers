use hub_core::{
    codec::encode_canonical_body,
    governance::{DocumentIdBody, RootGovernanceEnvelope, SignedOp},
    ids::{AccountId, GovernanceOpId, ManifestId},
};
use hub_store::{
    DocumentStoreError, GovernanceStoreError, MAX_DOCUMENTS_PER_ACCOUNT,
    MAX_GOVERNANCE_BYTES_PER_ACCOUNT, MAX_SOURCE_BYTES_PER_ACCOUNT,
    MAX_SOURCE_OPERATIONS_PER_ACCOUNT, ManifestStoreError, SourceCatalogEntry, SourceHead,
    SourceSelector, SourceStoreError, Store,
};

use crate::sync::{AccountDocumentDescriptor, DocumentError, DocumentLimits, SignedOpDocument};
use hub_viewbase::{
    AccountReduceError, AccountReducerInput, AccountReduction, AccountSourceReductions,
    CompleteGovernance, CompleteGovernanceError, DocumentCatalog, ExternalContactEvidenceCatalog,
    ManifestCatalog, ManifestCatalogError, SourceReduceError, SourceReduction, SourceSelectorKey,
    VerifiedSignatures,
    checkpoint::{RotatingCheckpointDocument, reduce_account_sources_with_rotation},
    reduce_account,
    reducer::reduce_account_with_rotation,
    validate_complete_governance,
};
use std::{collections::BTreeMap, sync::Arc};

const GOVERNANCE_PAGE_RECORDS: usize = 512;
const MANIFEST_PAGE_RECORDS: usize = 256;
const SOURCE_CATALOG_PAGE_RECORDS: usize = 1_024;
const SOURCE_PAGE_RECORDS: usize = 1_024;

/// [`reduce_account_sources_with_rotation`] under the store's verified-signature cache
/// (P-ACCOUNT-LOG AL3): a signature this device checked before is not checked again, and the
/// cache gains what this reduction verified and drops what it no longer met. The cache only saves
/// work, so a store failure on it is logged and the reduction checks every signature.
pub(crate) fn reduce_account_sources_once_verified(
    store: &Store,
    account_id: AccountId,
    governance: &CompleteGovernance,
    chains: &BTreeMap<SourceSelectorKey, Vec<SignedOp>>,
    manifests: &ManifestCatalog,
    documents: &DocumentCatalog,
    rotations: &BTreeMap<u32, RotatingCheckpointDocument>,
) -> AccountSourceReductions {
    let known = store
        .account_verified_signatures(account_id)
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "account view: verified signatures unreadable");
            Vec::new()
        });
    let signatures = VerifiedSignatures::new(known);
    let reductions = reduce_account_sources_with_rotation(
        account_id,
        governance,
        chains,
        manifests,
        &signatures,
        documents,
        rotations,
    );
    let (added, dropped) = signatures.changes();
    if let Err(error) = store.update_account_verified_signatures(account_id, &added, &dropped) {
        tracing::warn!(%error, "account view: verified signatures not kept");
    }
    reductions
}

#[derive(Clone, Copy)]
struct RebuildLimits {
    max_source_operations: u64,
    max_source_bytes: u64,
    max_source_selectors: usize,
}

impl RebuildLimits {
    const PRODUCTION: Self = Self {
        max_source_operations: MAX_SOURCE_OPERATIONS_PER_ACCOUNT,
        max_source_bytes: MAX_SOURCE_BYTES_PER_ACCOUNT,
        max_source_selectors: hub_core::limits::TRUSTED_SOURCE_HEADS,
    };
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RejectedPersistedManifest {
    pub manifest_id: ManifestId,
    pub reason: ManifestCatalogError,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeferredPersistedSource {
    pub selector: SourceSelector,
    pub reason: DeferredPersistedSourceReason,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeferredPersistedSourceReason {
    UnknownDeviceGeneration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersistedAccountRebuild {
    pub account: AccountReduction,
    pub governance: Arc<CompleteGovernance>,
    pub governance_operations: Arc<[RootGovernanceEnvelope]>,
    pub durable_governance_frontier: Vec<GovernanceOpId>,
    pub sources: Vec<SourceReduction>,
    pub rejected_manifests: Vec<RejectedPersistedManifest>,
    pub deferred_sources: Vec<DeferredPersistedSource>,
}

pub fn rebuild_account_from_store(
    store: &Store,
    account_id: AccountId,
    document_descriptors: &[DocumentIdBody],
    external_contacts: &ExternalContactEvidenceCatalog,
) -> Result<PersistedAccountRebuild, AccountRebuildError> {
    let (replicated_operations, rotations) =
        load_document_evidence(store, account_id, document_descriptors)?;
    rebuild_account_from_store_with_checkpoint(
        store,
        account_id,
        document_descriptors,
        external_contacts,
        &replicated_operations,
        &rotations,
        RebuildLimits::PRODUCTION,
        |_| {},
    )
}

/// Rebuilds from proof-gated local journals plus untrusted replicated evidence.
///
/// Replicated operations never enter the local journal. They are grouped and
/// passed through the same manifest, signature, source-chain, and freeze
/// validation as local operations.
pub fn rebuild_account_from_store_with_evidence(
    store: &Store,
    account_id: AccountId,
    document_descriptors: &[DocumentIdBody],
    external_contacts: &ExternalContactEvidenceCatalog,
    replicated_operations: &[SignedOp],
) -> Result<PersistedAccountRebuild, AccountRebuildError> {
    let (mut all_replicated, rotations) =
        load_document_evidence(store, account_id, document_descriptors)?;
    all_replicated.extend_from_slice(replicated_operations);
    rebuild_account_from_store_with_checkpoint(
        store,
        account_id,
        document_descriptors,
        external_contacts,
        &all_replicated,
        &rotations,
        RebuildLimits::PRODUCTION,
        |_| {},
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RebuildCheckpoint {
    GovernanceSnapshot,
    SourceCatalogPinned,
    SourceChainsComplete,
    ManifestSnapshot,
}

fn rebuild_account_from_store_with_checkpoint(
    store: &Store,
    account_id: AccountId,
    document_descriptors: &[DocumentIdBody],
    external_contacts: &ExternalContactEvidenceCatalog,
    replicated_operations: &[SignedOp],
    rotations: &BTreeMap<u32, RotatingCheckpointDocument>,
    limits: RebuildLimits,
    mut checkpoint: impl FnMut(RebuildCheckpoint),
) -> Result<PersistedAccountRebuild, AccountRebuildError> {
    let source_usage_before = store.local_sources().usage_snapshot(account_id)?;
    let manifest_usage_before = store.manifests().trusted_usage(account_id)?;
    let loaded_governance = load_governance(store, account_id)?;
    checkpoint(RebuildCheckpoint::GovernanceSnapshot);
    let durable_governance_frontier = loaded_governance.frontier.clone();
    let governance_operations: Arc<[RootGovernanceEnvelope]> = loaded_governance.operations.into();
    let governance = Arc::new(validate_complete_governance(
        account_id,
        &governance_operations,
    )?);
    if governance.reduction().governance_heads != loaded_governance.frontier {
        return Err(AccountRebuildError::Pagination(
            "reduced governance heads do not match persisted frontier",
        ));
    }
    let current_manifest = governance
        .reduction()
        .manifest
        .clone()
        .map_err(AccountReduceError::from)?;

    let source_entries = load_source_catalog(store, account_id, limits.max_source_selectors)?;
    checkpoint(RebuildCheckpoint::SourceCatalogPinned);
    let mut loaded_chains = std::collections::BTreeMap::new();
    let mut deferred_sources = Vec::new();
    let mut loaded_source_operations = 0usize;
    let mut loaded_source_bytes = 0u64;
    for entry in source_entries {
        let selector = entry.selector;
        let known_generation = governance.reduction().devices.iter().any(|device| {
            device.device_id == selector.device_id
                && device
                    .generations
                    .iter()
                    .any(|generation| generation.device_generation == selector.device_generation)
        });
        if !known_generation {
            deferred_sources.push(DeferredPersistedSource {
                selector,
                reason: DeferredPersistedSourceReason::UnknownDeviceGeneration,
            });
            continue;
        }
        let operations = load_source_chain(
            store,
            selector,
            entry.head,
            &mut loaded_source_operations,
            &mut loaded_source_bytes,
            limits,
        )?;
        loaded_chains.insert(selector, operations);
    }
    checkpoint(RebuildCheckpoint::SourceChainsComplete);

    let mut canonical_operations = std::collections::HashSet::new();
    for operation in loaded_chains.values().flatten() {
        canonical_operations.insert(encode_canonical_body(operation).map_err(|_| {
            AccountRebuildError::SourceReduction(SourceReduceError::InvalidCanonicalInput)
        })?);
    }
    for operation in replicated_operations {
        let encoded = encode_canonical_body(operation).map_err(|_| {
            AccountRebuildError::SourceReduction(SourceReduceError::InvalidCanonicalInput)
        })?;
        if !canonical_operations.insert(encoded.clone()) {
            continue;
        }
        let body = &operation.unsigned.id_body;
        let selector = SourceSelector {
            account_id,
            device_id: body.author_device_id,
            device_generation: body.author_device_generation,
        };
        let chain = loaded_chains.entry(selector).or_insert_with(Vec::new);
        loaded_source_operations = loaded_source_operations.saturating_add(1);
        if u64::try_from(loaded_source_operations).unwrap_or(u64::MAX)
            > limits.max_source_operations
        {
            return Err(AccountRebuildError::SourceOperationLimit {
                actual: loaded_source_operations,
                limit: limits.max_source_operations as usize,
            });
        }
        loaded_source_bytes = loaded_source_bytes.saturating_add(encoded.len() as u64);
        if loaded_source_bytes > limits.max_source_bytes {
            return Err(AccountRebuildError::SourceByteLimit {
                limit: limits.max_source_bytes,
            });
        }
        chain.push(operation.clone());
    }
    if loaded_chains.len() > limits.max_source_selectors {
        return Err(AccountRebuildError::SourceSelectorLimit {
            actual: loaded_chains.len(),
            limit: limits.max_source_selectors,
        });
    }

    let needed_manifest_ids: std::collections::BTreeSet<_> = loaded_chains
        .values()
        .flat_map(|operations| {
            operations
                .iter()
                .map(|operation| operation.unsigned.id_body.author_manifest_id)
        })
        .collect();
    let mut manifests = ManifestCatalog::new();
    manifests
        .validate_and_insert(&current_manifest, &governance_operations)
        .map_err(AccountRebuildError::CurrentManifest)?;
    let persisted_manifests = load_manifests(store, account_id)?;
    let mut rejected_manifests = Vec::new();
    for manifest in persisted_manifests {
        if manifest.manifest_id == current_manifest.manifest_id
            || !needed_manifest_ids.contains(&manifest.manifest_id)
        {
            continue;
        }
        if let Err(reason) = manifests.validate_and_insert(&manifest, &governance_operations) {
            rejected_manifests.push(RejectedPersistedManifest {
                manifest_id: manifest.manifest_id,
                reason,
            });
        }
    }
    checkpoint(RebuildCheckpoint::ManifestSnapshot);

    let chains = loaded_chains
        .into_iter()
        .map(|(selector, operations)| {
            ((selector.device_id, selector.device_generation), operations)
        })
        .collect();
    let documents = DocumentCatalog::new(account_id, document_descriptors)
        .map_err(AccountRebuildError::DocumentCatalog)?;
    let (applied, reductions) = reduce_account_sources_once_verified(
        store,
        account_id,
        &governance,
        &chains,
        &manifests,
        &documents,
        rotations,
    )
    .into_parts();
    let mut sources = Vec::new();
    for ((device_id, device_generation), reduction) in reductions {
        match reduction {
            Ok(reduction) => sources.push(reduction),
            Err(SourceReduceError::UnknownDeviceGeneration) => {
                deferred_sources.push(DeferredPersistedSource {
                    selector: SourceSelector {
                        account_id,
                        device_id,
                        device_generation,
                    },
                    reason: DeferredPersistedSourceReason::UnknownDeviceGeneration,
                });
            }
            Err(error) => return Err(AccountRebuildError::SourceReduction(error)),
        }
    }

    let input = AccountReducerInput {
        account_id,
        governance: &governance,
        sources: &sources,
        documents: &documents,
        external_contacts,
    };
    let account = match applied.as_ref() {
        Some(checkpoint) if checkpoint.core_generation() >= 2 => {
            reduce_account_with_rotation(input, checkpoint)?
        }
        _ => reduce_account(input)?,
    };
    if store.local_sources().usage_snapshot(account_id)? != source_usage_before {
        return Err(AccountRebuildError::ConcurrentMutation(
            "source usage changed during rebuild",
        ));
    }
    if store.manifests().trusted_usage(account_id)? != manifest_usage_before {
        return Err(AccountRebuildError::ConcurrentMutation(
            "trusted manifest set changed during rebuild",
        ));
    }
    if store.governance().frontier(account_id)? != durable_governance_frontier {
        return Err(AccountRebuildError::ConcurrentMutation(
            "governance frontier changed after rebuild",
        ));
    }

    Ok(PersistedAccountRebuild {
        account,
        governance,
        governance_operations,
        durable_governance_frontier,
        sources,
        rejected_manifests,
        deferred_sources,
    })
}

/// The operations of the account documents `document_descriptors` names, and the rotated
/// account-core containers among them by generation (P-ACCOUNT-LOG AL6).
fn load_document_evidence(
    store: &Store,
    account_id: AccountId,
    document_descriptors: &[DocumentIdBody],
) -> Result<(Vec<SignedOp>, BTreeMap<u32, RotatingCheckpointDocument>), AccountRebuildError> {
    if document_descriptors.len() > MAX_DOCUMENTS_PER_ACCOUNT {
        return Err(AccountRebuildError::DocumentEvidenceLimit {
            actual: document_descriptors.len(),
            limit: MAX_DOCUMENTS_PER_ACCOUNT,
        });
    }
    let mut operations = Vec::new();
    let mut rotations = BTreeMap::new();
    let mut canonical_bytes = 0_u64;
    for body in document_descriptors {
        let descriptor = AccountDocumentDescriptor::new(account_id, body.clone())?;
        let Some(snapshot) = store.documents().get(account_id, descriptor.document_id)? else {
            continue;
        };
        if snapshot.descriptor.id_body != *body {
            return Err(AccountRebuildError::DocumentDescriptorMismatch);
        }
        let (extracted, heads) = SignedOpDocument::extract_saved(
            descriptor.clone(),
            &snapshot.bytes,
            DocumentLimits::production(),
        )?;
        if heads != snapshot.heads {
            return Err(AccountRebuildError::DocumentHeadsMismatch);
        }
        if let Some(container) = RotatingCheckpointDocument::from_extracted(&descriptor, &extracted)
        {
            rotations.insert(container.generation(), container);
        }
        for operation in extracted.operations {
            if operations.len() >= MAX_SOURCE_OPERATIONS_PER_ACCOUNT as usize {
                return Err(AccountRebuildError::DocumentEvidenceLimit {
                    actual: operations.len().saturating_add(1),
                    limit: MAX_SOURCE_OPERATIONS_PER_ACCOUNT as usize,
                });
            }
            let encoded = encode_canonical_body(&operation).map_err(|_| {
                AccountRebuildError::SourceReduction(SourceReduceError::InvalidCanonicalInput)
            })?;
            canonical_bytes = canonical_bytes
                .checked_add(encoded.len() as u64)
                .filter(|bytes| *bytes <= MAX_SOURCE_BYTES_PER_ACCOUNT)
                .ok_or(AccountRebuildError::SourceByteLimit {
                    limit: MAX_SOURCE_BYTES_PER_ACCOUNT,
                })?;
            operations.push(operation);
        }
    }
    Ok((operations, rotations))
}

pub(crate) struct LoadedGovernance {
    pub(crate) operations: Vec<RootGovernanceEnvelope>,
    pub(crate) frontier: Vec<hub_core::ids::GovernanceOpId>,
}

pub(crate) fn load_governance(
    store: &Store,
    account_id: AccountId,
) -> Result<LoadedGovernance, AccountRebuildError> {
    let mut operations = Vec::new();
    let mut cursor = None;
    let mut expected_frontier = None;
    let mut encoded_bytes = 0usize;
    loop {
        let page = match (cursor, expected_frontier.as_deref()) {
            (Some(after), Some(frontier)) => store.governance().load_continuation_page(
                account_id,
                after,
                frontier,
                GOVERNANCE_PAGE_RECORDS,
            )?,
            (None, _) => store
                .governance()
                .load_page(account_id, None, GOVERNANCE_PAGE_RECORDS)?,
            (Some(_), None) => unreachable!("governance continuation has an initial frontier"),
        };
        match &expected_frontier {
            Some(frontier) if *frontier != page.frontier => {
                return Err(AccountRebuildError::ConcurrentMutation(
                    "governance frontier changed during rebuild",
                ));
            }
            None => expected_frontier = Some(page.frontier.clone()),
            Some(_) => {}
        }
        encoded_bytes = encoded_bytes
            .checked_add(page.encoded_bytes)
            .filter(|bytes| *bytes <= MAX_GOVERNANCE_BYTES_PER_ACCOUNT)
            .ok_or(AccountRebuildError::GovernanceByteLimit {
                limit: MAX_GOVERNANCE_BYTES_PER_ACCOUNT,
            })?;
        validate_cursor_progress(cursor, page.next_operation_id, page.operations.is_empty())?;
        operations.extend(page.operations);
        match page.next_operation_id {
            Some(next) => cursor = Some(next),
            None => {
                return Ok(LoadedGovernance {
                    operations,
                    frontier: expected_frontier.unwrap_or_default(),
                });
            }
        }
    }
}

fn load_manifests(
    store: &Store,
    account_id: AccountId,
) -> Result<Vec<hub_core::manifest::DeviceManifest>, AccountRebuildError> {
    let mut manifests = Vec::new();
    let mut cursor = None;
    loop {
        let page =
            store
                .manifests()
                .list_trusted_page(account_id, cursor, MANIFEST_PAGE_RECORDS)?;
        validate_cursor_progress(cursor, page.next_manifest_id, page.manifests.is_empty())?;
        manifests.extend(page.manifests);
        match page.next_manifest_id {
            Some(next) => cursor = Some(next),
            None => return Ok(manifests),
        }
    }
}

fn load_source_catalog(
    store: &Store,
    account_id: AccountId,
    max_source_selectors: usize,
) -> Result<Vec<SourceCatalogEntry>, AccountRebuildError> {
    let mut entries = Vec::new();
    let mut cursor = None;
    loop {
        let page =
            store
                .local_sources()
                .list_page(account_id, cursor, SOURCE_CATALOG_PAGE_RECORDS)?;
        validate_cursor_progress(cursor, page.next_selector, page.entries.is_empty())?;
        entries.extend(page.entries);
        if entries.len() > max_source_selectors {
            return Err(AccountRebuildError::SourceSelectorLimit {
                actual: entries.len(),
                limit: max_source_selectors,
            });
        }
        match page.next_selector {
            Some(next) => cursor = Some(next),
            None => return Ok(entries),
        }
    }
}

fn load_source_chain(
    store: &Store,
    selector: SourceSelector,
    expected_head: SourceHead,
    total_operations: &mut usize,
    total_bytes: &mut u64,
    limits: RebuildLimits,
) -> Result<Vec<SignedOp>, AccountRebuildError> {
    let mut operations = Vec::new();
    let mut source_seq = 1;
    loop {
        let page = store
            .local_sources()
            .load_page(selector, source_seq, SOURCE_PAGE_RECORDS)?;
        if page.chain_head != Some(expected_head) {
            return Err(AccountRebuildError::ConcurrentMutation(
                "source head changed during rebuild",
            ));
        }
        *total_operations = total_operations.saturating_add(page.operations.len());
        if u64::try_from(*total_operations).unwrap_or(u64::MAX) > limits.max_source_operations {
            return Err(AccountRebuildError::SourceOperationLimit {
                actual: *total_operations,
                limit: limits.max_source_operations as usize,
            });
        }
        *total_bytes = total_bytes
            .checked_add(u64::try_from(page.encoded_bytes).unwrap_or(u64::MAX))
            .filter(|bytes| *bytes <= limits.max_source_bytes)
            .ok_or(AccountRebuildError::SourceByteLimit {
                limit: limits.max_source_bytes,
            })?;
        operations.extend(page.operations);
        match page.next_source_seq {
            Some(next) if next > source_seq => source_seq = next,
            Some(_) => {
                return Err(AccountRebuildError::Pagination(
                    "source page cursor did not advance",
                ));
            }
            None => {
                if operations.last().map(|operation| {
                    (
                        operation.unsigned.id_body.source_seq,
                        operation.unsigned.operation_id,
                    )
                }) != Some((expected_head.source_seq, expected_head.operation_id))
                {
                    return Err(AccountRebuildError::Pagination(
                        "source pages do not end at catalog head",
                    ));
                }
                return Ok(operations);
            }
        }
    }
}

fn validate_cursor_progress<T: Ord + Copy>(
    previous: Option<T>,
    next: Option<T>,
    page_is_empty: bool,
) -> Result<(), AccountRebuildError> {
    if next.is_some_and(|next| previous.is_some_and(|previous| next <= previous)) {
        return Err(AccountRebuildError::Pagination(
            "page cursor did not advance",
        ));
    }
    if page_is_empty && next.is_some() {
        return Err(AccountRebuildError::Pagination(
            "empty page contains a continuation cursor",
        ));
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum AccountRebuildError {
    #[error(transparent)]
    GovernanceStore(#[from] GovernanceStoreError),
    #[error(transparent)]
    ManifestStore(#[from] ManifestStoreError),
    #[error(transparent)]
    SourceStore(#[from] SourceStoreError),
    #[error(transparent)]
    DocumentStore(#[from] DocumentStoreError),
    #[error(transparent)]
    Document(#[from] DocumentError),
    #[error(transparent)]
    Governance(#[from] CompleteGovernanceError),
    #[error("current governance manifest failed catalog validation: {0}")]
    CurrentManifest(ManifestCatalogError),
    #[error("document descriptor catalog failed validation: {0}")]
    DocumentCatalog(hub_viewbase::DocumentCatalogError),
    #[error("source reduction failed: {0}")]
    SourceReduction(SourceReduceError),
    #[error(transparent)]
    Account(#[from] AccountReduceError),
    #[error("persisted rebuild pagination is inconsistent: {0}")]
    Pagination(&'static str),
    #[error("persisted source operation count exceeds limit: {actual} > {limit}")]
    SourceOperationLimit { actual: usize, limit: usize },
    #[error("persisted source selector count exceeds limit: {actual} > {limit}")]
    SourceSelectorLimit { actual: usize, limit: usize },
    #[error("persisted document evidence count exceeds limit: {actual} > {limit}")]
    DocumentEvidenceLimit { actual: usize, limit: usize },
    #[error("persisted document descriptor does not match the requested descriptor")]
    DocumentDescriptorMismatch,
    #[error("persisted document heads do not match saved Automerge bytes")]
    DocumentHeadsMismatch,
    #[error("persisted governance bytes exceed limit: {limit}")]
    GovernanceByteLimit { limit: usize },
    #[error("persisted source bytes exceed limit: {limit}")]
    SourceByteLimit { limit: u64 },
    #[error("persisted state changed during rebuild: {0}")]
    ConcurrentMutation(&'static str),
}

#[cfg(test)]
mod tests;
