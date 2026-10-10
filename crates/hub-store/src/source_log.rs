use std::collections::BTreeMap;

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    governance::SignedOp,
    ids::{AccountId, DeviceId, GovernanceOpId, OperationId},
};
use hub_crypto::LocallyAuthoredSourceOperation;
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{
    DocumentDescriptor, DocumentHead, DocumentSnapshot, DocumentStoreError,
    documents::create_document_in_transaction,
};
use crate::{Store, StoreError, schema};

const VALUE_VERSION: u16 = 1;
/// The value version of a pruned row (P-ACCOUNT-LOG AL5): the link a pruned retired activity
/// operation leaves, its id and its predecessor's, so the chain stays contiguous and checkable.
const PRUNED_VALUE_VERSION: u16 = 2;
const PRUNED_VALUE_BYTES: usize = 2 + OperationId::BYTE_LEN + 1 + OperationId::BYTE_LEN;
const HEAD_BYTES: usize = 2 + 8 + OperationId::BYTE_LEN;
const MAX_SOURCE_RECORDS: u64 = 1_000_000;
const USAGE_BYTES: usize = 2 + 8 + 8 + 8;
pub const MAX_SOURCE_SELECTORS_PER_ACCOUNT: u64 = 100_000;
pub const MAX_SOURCE_OPERATIONS_PER_ACCOUNT: u64 = 1_000_000;
pub const MAX_SOURCE_BYTES_PER_ACCOUNT: u64 = 256 * 1024 * 1024;
const MAX_CHAIN_LOAD_RECORDS: u64 = 4_096;
const MAX_CHAIN_LOAD_BYTES: usize = 64 * 1024 * 1024;
const MAX_PAGE_RECORDS: usize = 1_024;
pub const MAX_SOURCE_PAGE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SourceSelector {
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceHead {
    pub source_seq: u64,
    pub operation_id: OperationId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourcePage {
    pub operations: Vec<SignedOp>,
    pub encoded_bytes: usize,
    pub next_source_seq: Option<u64>,
    pub chain_head: Option<SourceHead>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SourceUsageSnapshot {
    pub selector_count: u64,
    pub operation_count: u64,
    pub encoded_bytes: u64,
}

/// How far one pruning batch of a selector got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourcePruneProgress {
    /// The rows this batch replaced with their pruned links.
    pub pruned: u64,
    /// Whether the selector holds no prunable row at or below the covered sequence any more.
    pub complete: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceCatalogEntry {
    pub selector: SourceSelector,
    pub head: SourceHead,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceCatalogPage {
    pub entries: Vec<SourceCatalogEntry>,
    pub next_selector: Option<SourceSelector>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SourceChainReadSnapshot {
    pub(crate) selector: SourceSelector,
    pub(crate) head: SourceHead,
    pub(crate) operations: Vec<SignedOp>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceAppendOutcome {
    Inserted(SourceHead),
    AlreadyPresent(SourceHead),
}

impl SourceAppendOutcome {
    #[must_use]
    pub const fn head(self) -> SourceHead {
        match self {
            Self::Inserted(head) | Self::AlreadyPresent(head) => head,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceDocumentAppend {
    pub source: SourceAppendOutcome,
    pub document: DocumentSnapshot,
}

struct NewDocument<'value> {
    descriptor: &'value DocumentDescriptor,
    heads: &'value [DocumentHead],
    bytes: &'value [u8],
}

/// Durable journal containing only operations proven to be authored by this process's device key.
pub struct LocalSourceRepository<'store> {
    store: &'store Store,
}

impl<'store> LocalSourceRepository<'store> {
    /// CF2-lite local authoring: source, account-core document and retirement
    /// flag are one durable write. Capacity/CAS failure publishes nothing.
    #[allow(clippy::too_many_arguments)]
    pub fn append_with_retirement_document(
        &self,
        operation: &LocallyAuthoredSourceOperation,
        expected_head: Option<SourceHead>,
        expected_frontier: &[GovernanceOpId],
        descriptor: &DocumentDescriptor,
        expected_revision: Option<u64>,
        heads: &[DocumentHead],
        bytes: &[u8],
        retirement: &crate::relationship::PreparedRelationshipRetirement,
    ) -> Result<SourceDocumentAppend, SourceStoreError> {
        let body = &operation.operation().unsigned.id_body;
        if body.account_id != descriptor.account_id
            || body.scope_id != descriptor.id_body.scope_id
            || body.document_id != descriptor.document_id
            || descriptor.id_body.document_kind != hub_core::wire::DocumentKind::ACCOUNT_CORE
            || descriptor.id_body.partition != 0
        {
            return Err(SourceStoreError::DocumentOperationMismatch);
        }
        let document = NewDocument {
            descriptor,
            heads,
            bytes,
        };
        let (source, document) = self.append_local_operation_inner(
            operation.operation(),
            expected_head,
            true,
            Some(document),
            Some(expected_frontier),
            Some((retirement, expected_revision)),
        )?;
        Ok(SourceDocumentAppend {
            source,
            document: document.expect("requested document"),
        })
    }
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn head(&self, selector: SourceSelector) -> Result<Option<SourceHead>, SourceStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let table = read
            .open_table(schema::LOCAL_SOURCE_HEADS)
            .map_err(StoreError::from)?;
        let key = selector_key(selector);
        let encoded = table
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        encoded.as_deref().map(decode_head).transpose()
    }

    pub fn usage_snapshot(
        &self,
        account_id: AccountId,
    ) -> Result<SourceUsageSnapshot, SourceStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let usage = read
            .open_table(schema::LOCAL_SOURCE_USAGE)
            .map_err(StoreError::from)?;
        let heads = read
            .open_table(schema::LOCAL_SOURCE_HEADS)
            .map_err(StoreError::from)?;
        let log = read
            .open_table(schema::LOCAL_SOURCE_LOG)
            .map_err(StoreError::from)?;
        let encoded = usage
            .get(account_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        let snapshot = encoded.as_deref().map(decode_usage).transpose()?;
        match snapshot {
            Some(snapshot) => Ok(snapshot),
            None if account_has_source_rows(&heads, &log, account_id)? => Err(
                SourceStoreError::Corrupt("source usage row is missing for non-empty account"),
            ),
            None => Ok(SourceUsageSnapshot::default()),
        }
    }

    pub fn usage(&self, account_id: AccountId) -> Result<SourceUsageSnapshot, SourceStoreError> {
        self.usage_snapshot(account_id)
    }

    #[cfg(test)]
    fn remove_usage_for_test(&self, account_id: AccountId) {
        let write = self.store.database().begin_write().unwrap();
        write
            .open_table(schema::LOCAL_SOURCE_USAGE)
            .unwrap()
            .remove(account_id.as_bytes().as_slice())
            .unwrap();
        write.commit().unwrap();
    }

    pub fn list_page(
        &self,
        account_id: AccountId,
        after_selector: Option<SourceSelector>,
        max_records: usize,
    ) -> Result<SourceCatalogPage, SourceStoreError> {
        if max_records == 0
            || max_records > MAX_PAGE_RECORDS
            || after_selector.is_some_and(|selector| selector.account_id != account_id)
        {
            return Err(SourceStoreError::InvalidPageRequest);
        }

        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let heads = read
            .open_table(schema::LOCAL_SOURCE_HEADS)
            .map_err(StoreError::from)?;
        let range_start = after_selector
            .map_or_else(|| selector_prefix_key(account_id, [0; 32], 0), selector_key);
        let range_end = selector_prefix_key(account_id, [0xff; 32], u32::MAX);
        let range = heads
            .range(range_start.as_slice()..=range_end.as_slice())
            .map_err(StoreError::from)?;
        let mut entries = Vec::with_capacity(max_records);
        let mut has_more = false;

        for entry in range {
            let (key, value) = entry.map_err(StoreError::from)?;
            let selector = decode_selector_key(key.value(), account_id)?;
            if after_selector == Some(selector) {
                continue;
            }
            if entries.len() == max_records {
                has_more = true;
                break;
            }
            entries.push(SourceCatalogEntry {
                selector,
                head: decode_head(value.value())?,
            });
        }

        Ok(SourceCatalogPage {
            next_selector: has_more.then(|| {
                entries
                    .last()
                    .expect("non-empty bounded source catalog page")
                    .selector
            }),
            entries,
        })
    }

    /// Appends one cryptographically proven locally-authored operation.
    ///
    /// Raw synchronized or network operations cannot cross this API boundary:
    ///
    /// ```compile_fail
    /// use hub_core::governance::SignedOp;
    /// use hub_store::{LocalSourceRepository, SourceHead};
    ///
    /// fn ingest_remote(
    ///     journal: &LocalSourceRepository<'_>,
    ///     remote: &SignedOp,
    ///     expected: Option<SourceHead>,
    /// ) {
    ///     let _ = journal.append(remote, expected);
    /// }
    /// ```
    pub fn append(
        &self,
        local_operation: &LocallyAuthoredSourceOperation,
        expected_head: Option<SourceHead>,
    ) -> Result<SourceHead, SourceStoreError> {
        let (outcome, _) = self.append_local_operation_inner(
            local_operation.operation(),
            expected_head,
            false,
            None,
            None,
            None,
        )?;
        match outcome {
            SourceAppendOutcome::Inserted(head) => Ok(head),
            SourceAppendOutcome::AlreadyPresent(_) => {
                unreachable!("strict local source append cannot accept an existing slot")
            }
        }
    }

    pub fn append_idempotent(
        &self,
        local_operation: &LocallyAuthoredSourceOperation,
        expected_head: Option<SourceHead>,
    ) -> Result<SourceAppendOutcome, SourceStoreError> {
        self.append_local_operation_inner(
            local_operation.operation(),
            expected_head,
            true,
            None,
            None,
            None,
        )
        .map(|(outcome, _)| outcome)
    }

    pub fn append_idempotent_at_governance_frontier(
        &self,
        local_operation: &LocallyAuthoredSourceOperation,
        expected_head: Option<SourceHead>,
        expected_frontier: &[GovernanceOpId],
    ) -> Result<SourceAppendOutcome, SourceStoreError> {
        self.append_local_operation_inner(
            local_operation.operation(),
            expected_head,
            true,
            None,
            Some(expected_frontier),
            None,
        )
        .map(|(outcome, _)| outcome)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn append_with_new_document(
        &self,
        local_operation: &LocallyAuthoredSourceOperation,
        expected_head: Option<SourceHead>,
        descriptor: &DocumentDescriptor,
        heads: &[DocumentHead],
        bytes: &[u8],
    ) -> Result<SourceDocumentAppend, SourceStoreError> {
        let body = &local_operation.operation().unsigned.id_body;
        if body.account_id != descriptor.account_id
            || body.scope_id != descriptor.id_body.scope_id
            || body.document_id != descriptor.document_id
        {
            return Err(SourceStoreError::DocumentOperationMismatch);
        }
        let document = NewDocument {
            descriptor,
            heads,
            bytes,
        };
        let (source, document) = self.append_local_operation_inner(
            local_operation.operation(),
            expected_head,
            true,
            Some(document),
            None,
            None,
        )?;
        Ok(SourceDocumentAppend {
            source,
            document: document.expect("new document request returns its snapshot"),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn append_with_new_document_at_governance_frontier(
        &self,
        local_operation: &LocallyAuthoredSourceOperation,
        expected_head: Option<SourceHead>,
        expected_frontier: &[GovernanceOpId],
        descriptor: &DocumentDescriptor,
        heads: &[DocumentHead],
        bytes: &[u8],
    ) -> Result<SourceDocumentAppend, SourceStoreError> {
        let body = &local_operation.operation().unsigned.id_body;
        if body.account_id != descriptor.account_id
            || body.scope_id != descriptor.id_body.scope_id
            || body.document_id != descriptor.document_id
        {
            return Err(SourceStoreError::DocumentOperationMismatch);
        }
        let document = NewDocument {
            descriptor,
            heads,
            bytes,
        };
        let (source, document) = self.append_local_operation_inner(
            local_operation.operation(),
            expected_head,
            true,
            Some(document),
            Some(expected_frontier),
            None,
        )?;
        Ok(SourceDocumentAppend {
            source,
            document: document.expect("new document request returns its snapshot"),
        })
    }

    #[cfg(test)]
    pub(crate) fn append_local_operation(
        &self,
        operation: &SignedOp,
        expected_head: Option<SourceHead>,
    ) -> Result<SourceHead, SourceStoreError> {
        let (outcome, _) =
            self.append_local_operation_inner(operation, expected_head, false, None, None, None)?;
        match outcome {
            SourceAppendOutcome::Inserted(head) => Ok(head),
            SourceAppendOutcome::AlreadyPresent(_) => {
                unreachable!("strict local source append cannot accept an existing slot")
            }
        }
    }

    fn append_local_operation_inner(
        &self,
        operation: &SignedOp,
        expected_head: Option<SourceHead>,
        idempotent: bool,
        new_document: Option<NewDocument<'_>>,
        expected_governance_frontier: Option<&[GovernanceOpId]>,
        retirement: Option<(
            &crate::relationship::PreparedRelationshipRetirement,
            Option<u64>,
        )>,
    ) -> Result<(SourceAppendOutcome, Option<DocumentSnapshot>), SourceStoreError> {
        operation
            .validate_integrity()
            .map_err(|_| SourceStoreError::InvalidOperation)?;
        let body = &operation.unsigned.id_body;
        if body.source_seq == 0 || body.source_seq > MAX_SOURCE_RECORDS {
            return Err(SourceStoreError::QuotaExceeded);
        }
        let linked_head = match (body.source_seq, body.previous_operation_id) {
            (1, None) => None,
            (source_seq, Some(operation_id)) if source_seq > 1 => Some(SourceHead {
                source_seq: source_seq - 1,
                operation_id,
            }),
            _ => return Err(SourceStoreError::SourceLinkMismatch),
        };
        if expected_head != linked_head {
            return Err(SourceStoreError::SourceLinkMismatch);
        }
        let selector = SourceSelector {
            account_id: body.account_id,
            device_id: body.author_device_id,
            device_generation: body.author_device_generation,
        };
        let canonical = encode_canonical_body(operation)?;
        let encoded_value = encode_value(&canonical)?;
        let selector_key = selector_key(selector);
        let operation_key = operation_key(selector, body.source_seq);

        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);
        crate::pairing_bootstrap::enforce_writer_in_write(
            &write,
            crate::pairing_bootstrap::PairingWriterSelector {
                account_id: body.account_id,
                device_id: body.author_device_id,
                device_generation: body.author_device_generation,
            },
            body.author_manifest_id,
        )?;
        if let Some(expected_frontier) = expected_governance_frontier {
            crate::governance::assert_frontier_in_write(
                &write,
                body.account_id,
                expected_frontier,
            )?;
        }
        if let Some((prepared, _)) = retirement {
            crate::relationship::retirement::check_authored_in_write(&write, prepared, operation)
                .map_err(|_| SourceStoreError::RetirementConflict)?;
            match crate::relationship::retirement::apply_retirement_in_write(&write, prepared)
                .map_err(|_| SourceStoreError::RetirementConflict)?
            {
                crate::relationship::RelationshipRetirementOutcome::Applied
                | crate::relationship::RelationshipRetirementOutcome::AlreadyRetired => {}
                _ => return Err(SourceStoreError::RetirementConflict),
            }
        }
        let outcome = {
            let mut heads = write
                .open_table(schema::LOCAL_SOURCE_HEADS)
                .map_err(StoreError::from)?;
            let mut log = write
                .open_table(schema::LOCAL_SOURCE_LOG)
                .map_err(StoreError::from)?;
            let mut usage_table = write
                .open_table(schema::LOCAL_SOURCE_USAGE)
                .map_err(StoreError::from)?;
            let current_bytes = heads
                .get(selector_key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec());
            let current = current_bytes.as_deref().map(decode_head).transpose()?;
            let existing = log
                .get(operation_key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec());
            if !idempotent && current != expected_head {
                return Err(SourceStoreError::HeadConflict {
                    expected: expected_head,
                    actual: current,
                });
            }
            if let Some(existing) = existing {
                if !idempotent || decode_value(&existing)? != *operation {
                    return Err(SourceStoreError::DuplicateOperation);
                }
                if current.is_none_or(|head| {
                    head.source_seq < body.source_seq
                        || (head.source_seq == body.source_seq
                            && head.operation_id != operation.unsigned.operation_id)
                }) {
                    return Err(SourceStoreError::Corrupt(
                        "existing source slot is not covered by its head",
                    ));
                }
                SourceAppendOutcome::AlreadyPresent(SourceHead {
                    source_seq: body.source_seq,
                    operation_id: operation.unsigned.operation_id,
                })
            } else {
                if current != expected_head {
                    return Err(SourceStoreError::HeadConflict {
                        expected: expected_head,
                        actual: current,
                    });
                }
                let account_key = body.account_id.as_bytes();
                let usage_bytes = usage_table
                    .get(account_key.as_slice())
                    .map_err(StoreError::from)?
                    .map(|value| value.value().to_vec());
                let usage = match usage_bytes.as_deref().map(decode_usage).transpose()? {
                    Some(usage) => usage,
                    None if account_has_source_rows(&heads, &log, body.account_id)? => {
                        return Err(SourceStoreError::Corrupt(
                            "source usage row is missing for non-empty account",
                        ));
                    }
                    None => SourceUsageSnapshot::default(),
                };
                let next_usage = usage.checked_append(current.is_none(), encoded_value.len())?;
                let next = SourceHead {
                    source_seq: body.source_seq,
                    operation_id: operation.unsigned.operation_id,
                };
                let encoded_head = encode_head(next);
                log.insert(operation_key.as_slice(), encoded_value.as_slice())
                    .map_err(StoreError::from)?;
                heads
                    .insert(selector_key.as_slice(), encoded_head.as_slice())
                    .map_err(StoreError::from)?;
                let encoded_usage = encode_usage(next_usage);
                usage_table
                    .insert(account_key.as_slice(), encoded_usage.as_slice())
                    .map_err(StoreError::from)?;
                SourceAppendOutcome::Inserted(next)
            }
        };
        let document = new_document
            .map(|document| {
                if let Some((_, expected_revision)) = retirement {
                    return crate::documents::replace_document_in_transaction(
                        &write,
                        document.descriptor,
                        expected_revision,
                        document.heads,
                        document.bytes,
                    );
                }
                create_document_in_transaction(
                    &write,
                    document.descriptor,
                    document.heads,
                    document.bytes,
                )
            })
            .transpose()?;
        if matches!(outcome, SourceAppendOutcome::Inserted(_)) {
            crate::account_evidence::touch_in_write(&write, body.account_id)?;
        }
        write.commit().map_err(StoreError::from)?;
        Ok((outcome, document))
    }

    pub fn load_chain(&self, selector: SourceSelector) -> Result<Vec<SignedOp>, SourceStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let heads = read
            .open_table(schema::LOCAL_SOURCE_HEADS)
            .map_err(StoreError::from)?;
        let log = read
            .open_table(schema::LOCAL_SOURCE_LOG)
            .map_err(StoreError::from)?;
        let selector_key = selector_key(selector);
        let head_bytes = heads
            .get(selector_key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        let Some(head) = head_bytes.as_deref().map(decode_head).transpose()? else {
            return Ok(Vec::new());
        };
        if head.source_seq > MAX_SOURCE_RECORDS {
            return Err(SourceStoreError::Corrupt("source sequence exceeds quota"));
        }
        if head.source_seq > MAX_CHAIN_LOAD_RECORDS {
            return Err(SourceStoreError::ReadQuotaExceeded);
        }
        let capacity = head.source_seq.min(1_024) as usize;
        let mut operations = Vec::with_capacity(capacity);
        let mut loaded_bytes = 0_usize;
        let mut last_operation_id = None;
        for source_seq in 1..=head.source_seq {
            let key = operation_key(selector, source_seq);
            let value = log.get(key.as_slice()).map_err(StoreError::from)?.ok_or(
                SourceStoreError::Corrupt("source log has a missing sequence"),
            )?;
            loaded_bytes = loaded_bytes
                .checked_add(value.value().len())
                .ok_or(SourceStoreError::ReadQuotaExceeded)?;
            if loaded_bytes > MAX_CHAIN_LOAD_BYTES {
                return Err(SourceStoreError::ReadQuotaExceeded);
            }
            let row = decode_row(value.value())?;
            validate_stored_row(&row, selector, source_seq, last_operation_id, true)?;
            last_operation_id = Some(row.operation_id());
            if let StoredRow::Operation(operation) = row {
                operations.push(*operation);
            }
        }
        if last_operation_id != Some(head.operation_id) {
            return Err(SourceStoreError::Corrupt(
                "source head does not match log tail",
            ));
        }
        Ok(operations)
    }

    pub fn load_page(
        &self,
        selector: SourceSelector,
        from_source_seq: u64,
        max_records: usize,
    ) -> Result<SourcePage, SourceStoreError> {
        if from_source_seq == 0 || max_records == 0 || max_records > MAX_PAGE_RECORDS {
            return Err(SourceStoreError::InvalidPageRequest);
        }
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let heads = read
            .open_table(schema::LOCAL_SOURCE_HEADS)
            .map_err(StoreError::from)?;
        let log = read
            .open_table(schema::LOCAL_SOURCE_LOG)
            .map_err(StoreError::from)?;
        let selector_key = selector_key(selector);
        let head_bytes = heads
            .get(selector_key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        let chain_head = head_bytes.as_deref().map(decode_head).transpose()?;
        let Some(head) = chain_head else {
            return Ok(SourcePage {
                operations: Vec::new(),
                encoded_bytes: 0,
                next_source_seq: None,
                chain_head: None,
            });
        };
        if from_source_seq > head.source_seq {
            return Ok(SourcePage {
                operations: Vec::new(),
                encoded_bytes: 0,
                next_source_seq: None,
                chain_head: Some(head),
            });
        }

        let mut expected_previous = if from_source_seq == 1 {
            None
        } else {
            let previous_seq = from_source_seq - 1;
            let previous_key = operation_key(selector, previous_seq);
            let previous = log
                .get(previous_key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(SourceStoreError::Corrupt(
                    "source page predecessor is missing",
                ))?;
            let previous = decode_row(previous.value())?;
            validate_stored_row(&previous, selector, previous_seq, None, false)?;
            Some(previous.operation_id())
        };
        let max_records =
            u64::try_from(max_records).map_err(|_| SourceStoreError::InvalidPageRequest)?;
        let requested_end = from_source_seq
            .saturating_add(max_records - 1)
            .min(head.source_seq);
        let mut operations = Vec::with_capacity((requested_end - from_source_seq + 1) as usize);
        let mut loaded_bytes = 0_usize;
        let mut last_source_seq = None;
        let mut last_operation_id = None;
        for source_seq in from_source_seq..=requested_end {
            let key = operation_key(selector, source_seq);
            let value = log.get(key.as_slice()).map_err(StoreError::from)?.ok_or(
                SourceStoreError::Corrupt("source page has a missing sequence"),
            )?;
            let next_bytes = match next_page_bytes(loaded_bytes, value.value().len()) {
                Ok(Some(next_bytes)) => next_bytes,
                Ok(None) | Err(SourceStoreError::SingleRecordOversize { .. })
                    if last_source_seq.is_some() =>
                {
                    break;
                }
                Ok(None) => {
                    return Err(SourceStoreError::Corrupt(
                        "source page could not include a bounded record",
                    ));
                }
                Err(error) => return Err(error),
            };
            let row = decode_row(value.value())?;
            validate_stored_row(&row, selector, source_seq, expected_previous, true)?;
            expected_previous = Some(row.operation_id());
            last_operation_id = Some(row.operation_id());
            if let StoredRow::Operation(operation) = row {
                operations.push(*operation);
            }
            loaded_bytes = next_bytes;
            last_source_seq = Some(source_seq);
        }
        let last_source_seq = last_source_seq.ok_or(SourceStoreError::Corrupt(
            "source page could not include a bounded record",
        ))?;
        if last_source_seq == head.source_seq && last_operation_id != Some(head.operation_id) {
            return Err(SourceStoreError::Corrupt(
                "source head does not match paged log tail",
            ));
        }
        let next_source_seq = last_source_seq
            .checked_add(1)
            .filter(|next_source_seq| *next_source_seq <= head.source_seq);
        Ok(SourcePage {
            operations,
            encoded_bytes: loaded_bytes,
            next_source_seq,
            chain_head: Some(head),
        })
    }

    /// One pruning batch of `selector` under the account checkpoint `checkpoint_id`: from the
    /// selector's cursor, replaces each stored operation above `floor_seq` and at or below
    /// `covered_seq` that `prunes` selects with its pruned link, scanning at most `max_rows`
    /// rows. The head row always stays an operation. The cursor restarts above `floor_seq` when
    /// the checkpoint changes, so a pass after a rotation reads only what the rotation covered.
    pub fn prune_covered_rows(
        &self,
        selector: SourceSelector,
        checkpoint_id: OperationId,
        floor_seq: u64,
        covered_seq: u64,
        max_rows: usize,
        prunes: impl Fn(&SignedOp) -> bool,
    ) -> Result<SourcePruneProgress, SourceStoreError> {
        if max_rows == 0 || max_rows > MAX_PAGE_RECORDS {
            return Err(SourceStoreError::InvalidPageRequest);
        }
        let selector_key = selector_key(selector);
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);
        let progress = {
            let heads = write
                .open_table(schema::LOCAL_SOURCE_HEADS)
                .map_err(StoreError::from)?;
            let Some(head) = heads
                .get(selector_key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_head(value.value()))
                .transpose()?
            else {
                return Ok(SourcePruneProgress {
                    pruned: 0,
                    complete: true,
                });
            };
            drop(heads);
            let mut cursors = write
                .open_table(schema::LOCAL_SOURCE_PRUNE_CURSORS)
                .map_err(StoreError::from)?;
            let from_source_seq = cursors
                .get(selector_key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_prune_cursor(value.value()))
                .transpose()?
                .filter(|(cursor_checkpoint, _)| *cursor_checkpoint == checkpoint_id)
                .map_or(floor_seq.saturating_add(1), |(_, next_source_seq)| {
                    next_source_seq
                });
            // The head row keeps its operation, so the chain always ends at a stored operation.
            let last_prunable = covered_seq.min(head.source_seq.saturating_sub(1));
            let max_rows =
                u64::try_from(max_rows).map_err(|_| SourceStoreError::InvalidPageRequest)?;
            let end = from_source_seq
                .saturating_add(max_rows - 1)
                .min(last_prunable);
            let mut log = write
                .open_table(schema::LOCAL_SOURCE_LOG)
                .map_err(StoreError::from)?;
            let mut pruned = 0_u64;
            let mut released_bytes = 0_u64;
            for source_seq in from_source_seq..=end {
                let key = operation_key(selector, source_seq);
                let value = log
                    .get(key.as_slice())
                    .map_err(StoreError::from)?
                    .map(|value| value.value().to_vec())
                    .ok_or(SourceStoreError::Corrupt(
                        "source log has a missing sequence",
                    ))?;
                let StoredRow::Operation(operation) = decode_row(&value)? else {
                    continue;
                };
                if !prunes(&operation) {
                    continue;
                }
                let link = encode_pruned_row(
                    operation.unsigned.operation_id,
                    operation.unsigned.id_body.previous_operation_id,
                );
                log.insert(key.as_slice(), link.as_slice())
                    .map_err(StoreError::from)?;
                let released =
                    value
                        .len()
                        .checked_sub(link.len())
                        .ok_or(SourceStoreError::Corrupt(
                            "pruned source link outgrows its operation",
                        ))?;
                released_bytes =
                    released_bytes.saturating_add(u64::try_from(released).unwrap_or(u64::MAX));
                pruned += 1;
            }
            let next_source_seq = end.saturating_add(1).max(from_source_seq);
            let complete = next_source_seq > last_prunable;
            cursors
                .insert(
                    selector_key.as_slice(),
                    encode_prune_cursor(checkpoint_id, next_source_seq).as_slice(),
                )
                .map_err(StoreError::from)?;
            drop((log, cursors));
            if pruned > 0 {
                let mut usage_table = write
                    .open_table(schema::LOCAL_SOURCE_USAGE)
                    .map_err(StoreError::from)?;
                let account_key = selector.account_id.as_bytes();
                let mut usage = usage_table
                    .get(account_key.as_slice())
                    .map_err(StoreError::from)?
                    .map(|value| decode_usage(value.value()))
                    .transpose()?
                    .ok_or(SourceStoreError::Corrupt(
                        "source usage row is missing for non-empty account",
                    ))?;
                usage.encoded_bytes = usage.encoded_bytes.checked_sub(released_bytes).ok_or(
                    SourceStoreError::Corrupt("source usage is below its pruned rows"),
                )?;
                usage_table
                    .insert(account_key.as_slice(), encode_usage(usage).as_slice())
                    .map_err(StoreError::from)?;
            }
            SourcePruneProgress { pruned, complete }
        };
        if progress.pruned > 0 {
            crate::account_evidence::touch_in_write(&write, selector.account_id)?;
        }
        write.commit().map_err(StoreError::from)?;
        Ok(progress)
    }
}

pub(crate) fn account_snapshot_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<Vec<SourceChainReadSnapshot>, SourceStoreError> {
    let heads = read
        .open_table(schema::LOCAL_SOURCE_HEADS)
        .map_err(StoreError::from)?;
    let log = read
        .open_table(schema::LOCAL_SOURCE_LOG)
        .map_err(StoreError::from)?;
    account_snapshot_from_tables(account_id, &heads, &log)
}

fn account_snapshot_from_tables<H, L>(
    account_id: AccountId,
    heads: &H,
    log: &L,
) -> Result<Vec<SourceChainReadSnapshot>, SourceStoreError>
where
    H: ReadableTable<&'static [u8], &'static [u8]>,
    L: ReadableTable<&'static [u8], &'static [u8]>,
{
    let start = selector_prefix_key(account_id, [0; 32], 0);
    let end = selector_prefix_key(account_id, [0xff; 32], u32::MAX);
    let mut snapshots = Vec::new();
    let mut total_operations = 0_u64;
    let mut total_bytes = 0_u64;
    for entry in heads
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, value) = entry.map_err(StoreError::from)?;
        let selector = decode_selector_key(key.value(), account_id)?;
        let head = decode_head(value.value())?;
        let mut operations = Vec::new();
        let mut expected_previous: Option<OperationId> = None;
        for source_seq in 1..=head.source_seq {
            let operation_key = operation_key(selector, source_seq);
            let stored = log
                .get(operation_key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(SourceStoreError::Corrupt(
                    "source snapshot has a missing sequence",
                ))?;
            total_operations = total_operations
                .checked_add(1)
                .filter(|count| *count <= MAX_SOURCE_OPERATIONS_PER_ACCOUNT)
                .ok_or(SourceStoreError::AccountOperationQuotaExceeded)?;
            total_bytes = total_bytes
                .checked_add(
                    u64::try_from(stored.value().len())
                        .map_err(|_| SourceStoreError::AccountByteQuotaExceeded)?,
                )
                .filter(|bytes| *bytes <= MAX_SOURCE_BYTES_PER_ACCOUNT)
                .ok_or(SourceStoreError::AccountByteQuotaExceeded)?;
            let row = decode_row(stored.value())?;
            validate_stored_row(&row, selector, source_seq, expected_previous, true)?;
            expected_previous = Some(row.operation_id());
            if let StoredRow::Operation(operation) = row {
                operations.push(*operation);
            }
        }
        if expected_previous != Some(head.operation_id) {
            return Err(SourceStoreError::Corrupt(
                "source snapshot head does not match log tail",
            ));
        }
        snapshots.push(SourceChainReadSnapshot {
            selector,
            head,
            operations,
        });
        if snapshots.len() as u64 > MAX_SOURCE_SELECTORS_PER_ACCOUNT {
            return Err(SourceStoreError::AccountSelectorQuotaExceeded);
        }
    }
    let expected_heads = snapshots
        .iter()
        .map(|snapshot| (snapshot.selector, snapshot.head))
        .collect::<BTreeMap<_, _>>();
    let range_start = operation_key(
        SourceSelector {
            account_id,
            device_id: DeviceId::from_bytes([0; 32]),
            device_generation: 0,
        },
        0,
    );
    let range_end = operation_key(
        SourceSelector {
            account_id,
            device_id: DeviceId::from_bytes([0xff; 32]),
            device_generation: u32::MAX,
        },
        u64::MAX,
    );
    let mut observed_rows = 0_u64;
    for entry in log
        .range(range_start.as_slice()..=range_end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, _) = entry.map_err(StoreError::from)?;
        let (selector, source_seq) = decode_operation_key(key.value())?;
        if expected_heads
            .get(&selector)
            .is_none_or(|head| source_seq > head.source_seq)
        {
            return Err(SourceStoreError::Corrupt(
                "source snapshot contains an orphan log row",
            ));
        }
        observed_rows = observed_rows
            .checked_add(1)
            .ok_or(SourceStoreError::AccountOperationQuotaExceeded)?;
    }
    if observed_rows != total_operations {
        return Err(SourceStoreError::Corrupt(
            "source snapshot row count mismatches loaded chains",
        ));
    }
    Ok(snapshots)
}

fn next_page_bytes(
    current_bytes: usize,
    record_bytes: usize,
) -> Result<Option<usize>, SourceStoreError> {
    if record_bytes > MAX_SOURCE_PAGE_BYTES {
        return Err(SourceStoreError::SingleRecordOversize {
            encoded_bytes: record_bytes,
            maximum: MAX_SOURCE_PAGE_BYTES,
        });
    }
    Ok(current_bytes
        .checked_add(record_bytes)
        .filter(|bytes| *bytes <= MAX_SOURCE_PAGE_BYTES))
}

impl SourceUsageSnapshot {
    fn checked_append(
        self,
        adds_selector: bool,
        encoded_bytes: usize,
    ) -> Result<Self, SourceStoreError> {
        let selector_count = self
            .selector_count
            .checked_add(u64::from(adds_selector))
            .filter(|count| *count <= MAX_SOURCE_SELECTORS_PER_ACCOUNT)
            .ok_or(SourceStoreError::AccountSelectorQuotaExceeded)?;
        let operation_count = self
            .operation_count
            .checked_add(1)
            .filter(|count| *count <= MAX_SOURCE_OPERATIONS_PER_ACCOUNT)
            .ok_or(SourceStoreError::AccountOperationQuotaExceeded)?;
        let encoded_bytes = u64::try_from(encoded_bytes)
            .ok()
            .and_then(|bytes| self.encoded_bytes.checked_add(bytes))
            .filter(|bytes| *bytes <= MAX_SOURCE_BYTES_PER_ACCOUNT)
            .ok_or(SourceStoreError::AccountByteQuotaExceeded)?;
        Ok(Self {
            selector_count,
            operation_count,
            encoded_bytes,
        })
    }
}

/// Checks the local source usage rows against the log and heads they count, in a read
/// transaction: the deferred audit after the open, which never holds the writer (R-STORE-3).
pub(crate) fn audit_local_usage(database: &redb::Database) -> Result<(), SourceStoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let heads = read
        .open_table(schema::LOCAL_SOURCE_HEADS)
        .map_err(StoreError::from)?;
    let log = read
        .open_table(schema::LOCAL_SOURCE_LOG)
        .map_err(StoreError::from)?;
    let usage_table = read
        .open_table(schema::LOCAL_SOURCE_USAGE)
        .map_err(StoreError::from)?;
    let derived = derive_usage(&heads, &log)?;
    if usage_table.len().map_err(StoreError::from)?
        != u64::try_from(derived.len()).unwrap_or(u64::MAX)
    {
        return Err(SourceStoreError::Corrupt(
            "source usage contains an orphan account",
        ));
    }
    for (account_id, usage) in derived {
        let stored = usage_table
            .get(account_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .ok_or(SourceStoreError::Corrupt("source usage row is missing"))?;
        if decode_usage(stored.value())? != usage {
            return Err(SourceStoreError::Corrupt(
                "source usage row does not match source log",
            ));
        }
    }
    Ok(())
}

/// Rewrites the local source usage rows from the log and heads; a chain that does not check
/// out fails the rebuild and leaves the rows as they were.
pub(crate) fn rebuild_local_usage(database: &redb::Database) -> Result<(), SourceStoreError> {
    let mut write = database.begin_write().map_err(StoreError::from)?;
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    let derived = {
        let heads = write
            .open_table(schema::LOCAL_SOURCE_HEADS)
            .map_err(StoreError::from)?;
        let log = write
            .open_table(schema::LOCAL_SOURCE_LOG)
            .map_err(StoreError::from)?;
        derive_usage(&heads, &log)?
    };
    {
        let mut usage_table = write
            .open_table(schema::LOCAL_SOURCE_USAGE)
            .map_err(StoreError::from)?;
        usage_table.retain(|_, _| false).map_err(StoreError::from)?;
        for (account_id, usage) in derived {
            usage_table
                .insert(
                    account_id.as_bytes().as_slice(),
                    encode_usage(usage).as_slice(),
                )
                .map_err(StoreError::from)?;
        }
    }
    write.commit().map_err(StoreError::from)?;
    Ok(())
}

/// Each account's usage as the log holds it, every chain checked from its first row to its head.
fn derive_usage<H, L>(
    heads: &H,
    log: &L,
) -> Result<BTreeMap<AccountId, SourceUsageSnapshot>, SourceStoreError>
where
    H: ReadableTable<&'static [u8], &'static [u8]> + ReadableTableMetadata,
    L: ReadableTable<&'static [u8], &'static [u8]>,
{
    let mut usage = BTreeMap::<AccountId, SourceUsageSnapshot>::new();
    let mut current_selector: Option<SourceSelector> = None;
    let mut expected_seq = 1_u64;
    let mut previous_operation_id = None;
    let mut total_selectors = 0_u64;

    let finish_selector = |selector: SourceSelector,
                           source_seq: u64,
                           operation_id: Option<OperationId>|
     -> Result<(), SourceStoreError> {
        let key = selector_key(selector);
        let stored = heads
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .ok_or(SourceStoreError::Corrupt("source log selector has no head"))?;
        let head = decode_head(stored.value())?;
        if head.source_seq != source_seq || Some(head.operation_id) != operation_id {
            return Err(SourceStoreError::Corrupt(
                "source head does not match source log tail",
            ));
        }
        Ok(())
    };

    for entry in log.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let (selector, source_seq) = decode_operation_key(key.value())?;
        let starts_selector = current_selector != Some(selector);
        if starts_selector {
            if let Some(previous_selector) = current_selector {
                finish_selector(previous_selector, expected_seq - 1, previous_operation_id)?;
            }
            current_selector = Some(selector);
            expected_seq = 1;
            previous_operation_id = None;
            total_selectors = total_selectors
                .checked_add(1)
                .ok_or(SourceStoreError::Corrupt("source selector count overflow"))?;
        }
        if source_seq != expected_seq {
            return Err(SourceStoreError::Corrupt(
                "source log sequence is missing or duplicated",
            ));
        }
        let row = decode_row(value.value())?;
        if let StoredRow::Operation(operation) = &row {
            operation
                .validate_integrity()
                .map_err(|_| SourceStoreError::Corrupt("source operation integrity is invalid"))?;
        }
        validate_stored_row(&row, selector, source_seq, previous_operation_id, true)?;
        let account = usage.entry(selector.account_id).or_default();
        *account = account.checked_append(starts_selector, value.value().len())?;
        previous_operation_id = Some(row.operation_id());
        expected_seq = expected_seq
            .checked_add(1)
            .ok_or(SourceStoreError::Corrupt("source sequence overflow"))?;
    }
    if let Some(selector) = current_selector {
        finish_selector(selector, expected_seq - 1, previous_operation_id)?;
    }
    if heads.len().map_err(StoreError::from)? != total_selectors {
        return Err(SourceStoreError::Corrupt(
            "source heads contain an orphan selector",
        ));
    }
    Ok(usage)
}

/// One source-log row: a stored operation, or the link a pruned retired activity operation
/// left (P-ACCOUNT-LOG AL5).
enum StoredRow {
    Operation(Box<SignedOp>),
    Pruned {
        operation_id: OperationId,
        previous_operation_id: Option<OperationId>,
    },
}

impl StoredRow {
    fn operation_id(&self) -> OperationId {
        match self {
            Self::Operation(operation) => operation.unsigned.operation_id,
            Self::Pruned { operation_id, .. } => *operation_id,
        }
    }
}

/// Checks `row` against its slot. A pruned link carries only its id and predecessor, so its
/// selector and sequence are the slot's; `require_link` also holds the predecessor to
/// `expected_previous` when the caller knows it.
fn validate_stored_row(
    row: &StoredRow,
    selector: SourceSelector,
    source_seq: u64,
    expected_previous: Option<OperationId>,
    require_link: bool,
) -> Result<(), SourceStoreError> {
    match row {
        StoredRow::Operation(operation) => {
            validate_stored_operation(operation, selector, source_seq, expected_previous)?;
            if require_link && operation.unsigned.id_body.previous_operation_id != expected_previous
            {
                return Err(SourceStoreError::Corrupt(
                    "source log selector or link mismatch",
                ));
            }
        }
        StoredRow::Pruned {
            previous_operation_id,
            ..
        } => {
            if (source_seq == 1) != previous_operation_id.is_none()
                || (require_link && *previous_operation_id != expected_previous)
            {
                return Err(SourceStoreError::Corrupt(
                    "pruned source link does not match its chain",
                ));
            }
        }
    }
    Ok(())
}

fn validate_stored_operation(
    operation: &SignedOp,
    selector: SourceSelector,
    source_seq: u64,
    expected_previous: Option<OperationId>,
) -> Result<(), SourceStoreError> {
    let body = &operation.unsigned.id_body;
    if body.account_id != selector.account_id
        || body.author_device_id != selector.device_id
        || body.author_device_generation != selector.device_generation
        || body.source_seq != source_seq
        || (source_seq == 1 && body.previous_operation_id.is_some())
        || (expected_previous.is_some() && body.previous_operation_id != expected_previous)
    {
        return Err(SourceStoreError::Corrupt(
            "source log selector or link mismatch",
        ));
    }
    Ok(())
}

fn account_has_source_rows<H, L>(
    heads: &H,
    log: &L,
    account_id: AccountId,
) -> Result<bool, SourceStoreError>
where
    H: ReadableTable<&'static [u8], &'static [u8]>,
    L: ReadableTable<&'static [u8], &'static [u8]>,
{
    let head_start = selector_prefix_key(account_id, [0; DeviceId::BYTE_LEN], 0);
    let head_end = selector_prefix_key(account_id, [0xff; DeviceId::BYTE_LEN], u32::MAX);
    if heads
        .range(head_start.as_slice()..=head_end.as_slice())
        .map_err(StoreError::from)?
        .next()
        .transpose()
        .map_err(StoreError::from)?
        .is_some()
    {
        return Ok(true);
    }
    let mut log_start = head_start;
    log_start.extend_from_slice(&0_u64.to_be_bytes());
    let mut log_end = head_end;
    log_end.extend_from_slice(&u64::MAX.to_be_bytes());
    Ok(log
        .range(log_start.as_slice()..=log_end.as_slice())
        .map_err(StoreError::from)?
        .next()
        .transpose()
        .map_err(StoreError::from)?
        .is_some())
}

fn selector_key(selector: SourceSelector) -> Vec<u8> {
    selector_prefix_key(
        selector.account_id,
        *selector.device_id.as_bytes(),
        selector.device_generation,
    )
}

fn selector_prefix_key(
    account_id: AccountId,
    device_id: [u8; DeviceId::BYTE_LEN],
    device_generation: u32,
) -> Vec<u8> {
    let mut key = Vec::with_capacity(AccountId::BYTE_LEN + DeviceId::BYTE_LEN + 4);
    key.extend_from_slice(account_id.as_bytes());
    key.extend_from_slice(&device_id);
    key.extend_from_slice(&device_generation.to_be_bytes());
    key
}

fn decode_selector_key(
    key: &[u8],
    account_id: AccountId,
) -> Result<SourceSelector, SourceStoreError> {
    const GENERATION_BYTES: usize = 4;
    if key.len() != AccountId::BYTE_LEN + DeviceId::BYTE_LEN + GENERATION_BYTES
        || &key[..AccountId::BYTE_LEN] != account_id.as_bytes()
    {
        return Err(SourceStoreError::Corrupt(
            "source selector key length or account prefix is invalid",
        ));
    }
    let device_start = AccountId::BYTE_LEN;
    let generation_start = device_start + DeviceId::BYTE_LEN;
    let device_id = DeviceId::from_bytes(
        key[device_start..generation_start]
            .try_into()
            .expect("fixed device id"),
    );
    let device_generation = u32::from_be_bytes(
        key[generation_start..]
            .try_into()
            .expect("fixed device generation"),
    );
    if device_generation == 0 {
        return Err(SourceStoreError::Corrupt(
            "source selector has zero device generation",
        ));
    }
    Ok(SourceSelector {
        account_id,
        device_id,
        device_generation,
    })
}

fn operation_key(selector: SourceSelector, source_seq: u64) -> Vec<u8> {
    let mut key = selector_key(selector);
    key.extend_from_slice(&source_seq.to_be_bytes());
    key
}

fn decode_operation_key(key: &[u8]) -> Result<(SourceSelector, u64), SourceStoreError> {
    const SELECTOR_BYTES: usize = AccountId::BYTE_LEN + DeviceId::BYTE_LEN + 4;
    if key.len() != SELECTOR_BYTES + 8 {
        return Err(SourceStoreError::Corrupt(
            "source operation key length is invalid",
        ));
    }
    let account_id = AccountId::from_bytes(
        key[..AccountId::BYTE_LEN]
            .try_into()
            .expect("fixed account id"),
    );
    let selector = decode_selector_key(&key[..SELECTOR_BYTES], account_id)?;
    let source_seq = u64::from_be_bytes(key[SELECTOR_BYTES..].try_into().expect("source seq"));
    if source_seq == 0 || source_seq > MAX_SOURCE_RECORDS {
        return Err(SourceStoreError::Corrupt(
            "source operation key sequence exceeds bounds",
        ));
    }
    Ok((selector, source_seq))
}

fn encode_head(head: SourceHead) -> [u8; HEAD_BYTES] {
    let mut encoded = [0_u8; HEAD_BYTES];
    encoded[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded[2..10].copy_from_slice(&head.source_seq.to_be_bytes());
    encoded[10..].copy_from_slice(head.operation_id.as_bytes());
    encoded
}

fn encode_usage(usage: SourceUsageSnapshot) -> [u8; USAGE_BYTES] {
    let mut encoded = [0_u8; USAGE_BYTES];
    encoded[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded[2..10].copy_from_slice(&usage.selector_count.to_be_bytes());
    encoded[10..18].copy_from_slice(&usage.operation_count.to_be_bytes());
    encoded[18..26].copy_from_slice(&usage.encoded_bytes.to_be_bytes());
    encoded
}

fn decode_usage(encoded: &[u8]) -> Result<SourceUsageSnapshot, SourceStoreError> {
    if encoded.len() != USAGE_BYTES
        || u16::from_be_bytes(encoded[..2].try_into().expect("fixed usage version"))
            != VALUE_VERSION
    {
        return Err(SourceStoreError::Corrupt(
            "source usage encoding is invalid",
        ));
    }
    let usage = SourceUsageSnapshot {
        selector_count: u64::from_be_bytes(encoded[2..10].try_into().expect("selector count")),
        operation_count: u64::from_be_bytes(encoded[10..18].try_into().expect("operation count")),
        encoded_bytes: u64::from_be_bytes(encoded[18..26].try_into().expect("encoded bytes")),
    };
    if usage.selector_count == 0
        || usage.selector_count > MAX_SOURCE_SELECTORS_PER_ACCOUNT
        || usage.operation_count < usage.selector_count
        || usage.operation_count > MAX_SOURCE_OPERATIONS_PER_ACCOUNT
        || usage.encoded_bytes > MAX_SOURCE_BYTES_PER_ACCOUNT
    {
        return Err(SourceStoreError::Corrupt(
            "source usage value exceeds bounds",
        ));
    }
    Ok(usage)
}

fn decode_head(encoded: &[u8]) -> Result<SourceHead, SourceStoreError> {
    if encoded.len() != HEAD_BYTES {
        return Err(SourceStoreError::Corrupt("source head length mismatch"));
    }
    if u16::from_be_bytes(encoded[..2].try_into().expect("fixed slice")) != VALUE_VERSION {
        return Err(SourceStoreError::Corrupt("unsupported source head version"));
    }
    let source_seq = u64::from_be_bytes(encoded[2..10].try_into().expect("fixed slice"));
    if source_seq == 0 {
        return Err(SourceStoreError::Corrupt("source head has zero sequence"));
    }
    if source_seq > MAX_SOURCE_RECORDS {
        return Err(SourceStoreError::Corrupt("source head exceeds quota"));
    }
    let operation_id = OperationId::from_bytes(encoded[10..].try_into().expect("fixed slice"));
    Ok(SourceHead {
        source_seq,
        operation_id,
    })
}

fn encode_value(canonical: &[u8]) -> Result<Vec<u8>, SourceStoreError> {
    let length = u32::try_from(canonical.len())
        .map_err(|_| SourceStoreError::Corrupt("source value length overflow"))?;
    let mut encoded = Vec::with_capacity(2 + 4 + canonical.len());
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&length.to_be_bytes());
    encoded.extend_from_slice(canonical);
    Ok(encoded)
}

fn encode_pruned_row(
    operation_id: OperationId,
    previous_operation_id: Option<OperationId>,
) -> [u8; PRUNED_VALUE_BYTES] {
    let mut encoded = [0_u8; PRUNED_VALUE_BYTES];
    encoded[..2].copy_from_slice(&PRUNED_VALUE_VERSION.to_be_bytes());
    encoded[2..34].copy_from_slice(operation_id.as_bytes());
    if let Some(previous) = previous_operation_id {
        encoded[34] = 1;
        encoded[35..].copy_from_slice(previous.as_bytes());
    }
    encoded
}

fn decode_row(encoded: &[u8]) -> Result<StoredRow, SourceStoreError> {
    if encoded.len() < 2
        || u16::from_be_bytes(encoded[..2].try_into().expect("fixed slice")) != PRUNED_VALUE_VERSION
    {
        return decode_value(encoded).map(|operation| StoredRow::Operation(Box::new(operation)));
    }
    if encoded.len() != PRUNED_VALUE_BYTES {
        return Err(SourceStoreError::Corrupt(
            "pruned source link length mismatch",
        ));
    }
    let operation_id = OperationId::from_bytes(encoded[2..34].try_into().expect("fixed slice"));
    let previous = OperationId::from_bytes(encoded[35..].try_into().expect("fixed slice"));
    let previous_operation_id = match encoded[34] {
        0 if previous.as_bytes() == &[0; 32] => None,
        1 => Some(previous),
        _ => return Err(SourceStoreError::Corrupt("pruned source link is malformed")),
    };
    Ok(StoredRow::Pruned {
        operation_id,
        previous_operation_id,
    })
}

const PRUNE_CURSOR_BYTES: usize = 2 + OperationId::BYTE_LEN + 8;

fn encode_prune_cursor(
    checkpoint_id: OperationId,
    next_source_seq: u64,
) -> [u8; PRUNE_CURSOR_BYTES] {
    let mut encoded = [0_u8; PRUNE_CURSOR_BYTES];
    encoded[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded[2..34].copy_from_slice(checkpoint_id.as_bytes());
    encoded[34..].copy_from_slice(&next_source_seq.to_be_bytes());
    encoded
}

fn decode_prune_cursor(encoded: &[u8]) -> Result<(OperationId, u64), SourceStoreError> {
    if encoded.len() != PRUNE_CURSOR_BYTES
        || u16::from_be_bytes(encoded[..2].try_into().expect("fixed slice")) != VALUE_VERSION
    {
        return Err(SourceStoreError::Corrupt(
            "source prune cursor is malformed",
        ));
    }
    Ok((
        OperationId::from_bytes(encoded[2..34].try_into().expect("fixed slice")),
        u64::from_be_bytes(encoded[34..].try_into().expect("fixed slice")),
    ))
}

fn decode_value(encoded: &[u8]) -> Result<SignedOp, SourceStoreError> {
    if encoded.len() < 6 {
        return Err(SourceStoreError::Corrupt(
            "source value header is truncated",
        ));
    }
    if u16::from_be_bytes(encoded[..2].try_into().expect("fixed slice")) != VALUE_VERSION {
        return Err(SourceStoreError::Corrupt(
            "unsupported source value version",
        ));
    }
    let declared = u32::from_be_bytes(encoded[2..6].try_into().expect("fixed slice")) as usize;
    if declared != encoded.len() - 6 {
        return Err(SourceStoreError::Corrupt("source value length mismatch"));
    }
    decode_canonical_body(&encoded[6..]).map_err(SourceStoreError::Canonical)
}

#[derive(Debug, thiserror::Error)]
pub enum SourceStoreError {
    #[error("relationship retirement capacity or current evidence changed")]
    RetirementConflict,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("source operation is structurally invalid")]
    InvalidOperation,
    #[error("source head changed: expected {expected:?}, actual {actual:?}")]
    HeadConflict {
        expected: Option<SourceHead>,
        actual: Option<SourceHead>,
    },
    #[error("source operation does not extend the current head")]
    SourceLinkMismatch,
    #[error("source operation already exists")]
    DuplicateOperation,
    #[error("source operation does not match the new document descriptor")]
    DocumentOperationMismatch,
    #[error(transparent)]
    Document(#[from] DocumentStoreError),
    #[error(transparent)]
    PairingBootstrap(#[from] crate::PairingBootstrapStoreError),
    #[error(transparent)]
    Governance(#[from] crate::GovernanceStoreError),
    #[error("source chain exceeds its local record quota")]
    QuotaExceeded,
    #[error("account source selector quota exceeded")]
    AccountSelectorQuotaExceeded,
    #[error("account source operation quota exceeded")]
    AccountOperationQuotaExceeded,
    #[error("account source encoded-byte quota exceeded")]
    AccountByteQuotaExceeded,
    #[error("source chain exceeds one-call read budget; use paged rebuild")]
    ReadQuotaExceeded,
    #[error("source page request is outside its bounded limits")]
    InvalidPageRequest,
    #[error("single source record is {encoded_bytes} bytes; page maximum is {maximum}")]
    SingleRecordOversize {
        encoded_bytes: usize,
        maximum: usize,
    },
    #[error("source storage is corrupt: {0}")]
    Corrupt(&'static str),
    #[error("source canonical value is invalid: {0}")]
    Canonical(#[from] CanonicalWireError),
}

#[cfg(test)]
mod tests {
    use hub_core::{
        bounded::BoundedBytes,
        governance::{OperationIdBody, SignedOpUnsigned, derive_operation_id},
        ids::{DocumentId, ManifestId, ScopeId},
        wire::{DeviceOperationKind, Ed25519Signature, WireVersion},
    };

    use super::*;

    fn operation(seq: u64, previous: Option<OperationId>) -> SignedOp {
        operation_for_device(4, seq, previous)
    }

    fn operation_for_device(device: u8, seq: u64, previous: Option<OperationId>) -> SignedOp {
        operation_for_device_id(DeviceId::from_bytes([device; 32]), seq, previous)
    }

    fn operation_for_device_id(
        device_id: DeviceId,
        seq: u64,
        previous: Option<OperationId>,
    ) -> SignedOp {
        let id_body = OperationIdBody {
            version: WireVersion::new(),
            account_id: AccountId::from_bytes([1; 32]),
            scope_id: ScopeId::from_bytes([2; 32]),
            document_id: DocumentId::from_bytes([3; 32]),
            author_device_id: device_id,
            author_device_generation: 1,
            author_manifest_id: ManifestId::from_bytes([5; 32]),
            source_seq: seq,
            previous_operation_id: previous,
            created_at_ms: seq,
            carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
            schema_version: 1,
            payload: BoundedBytes::new(vec![1]).unwrap(),
        };
        SignedOp {
            version: WireVersion::new(),
            unsigned: SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id: derive_operation_id(&id_body).unwrap(),
                id_body,
            },
            device_signature: Ed25519Signature::from_bytes([7; 64]),
        }
    }

    #[test]
    fn account_usage_accepts_exact_limits() {
        let selector = SourceUsageSnapshot {
            selector_count: MAX_SOURCE_SELECTORS_PER_ACCOUNT - 1,
            operation_count: MAX_SOURCE_SELECTORS_PER_ACCOUNT - 1,
            encoded_bytes: 0,
        }
        .checked_append(true, 1)
        .unwrap();
        assert_eq!(selector.selector_count, MAX_SOURCE_SELECTORS_PER_ACCOUNT);

        let operation = SourceUsageSnapshot {
            selector_count: 1,
            operation_count: MAX_SOURCE_OPERATIONS_PER_ACCOUNT - 1,
            encoded_bytes: 0,
        }
        .checked_append(false, 1)
        .unwrap();
        assert_eq!(operation.operation_count, MAX_SOURCE_OPERATIONS_PER_ACCOUNT);

        let bytes = SourceUsageSnapshot {
            selector_count: 1,
            operation_count: 1,
            encoded_bytes: MAX_SOURCE_BYTES_PER_ACCOUNT - 1,
        }
        .checked_append(false, 1)
        .unwrap();
        assert_eq!(bytes.encoded_bytes, MAX_SOURCE_BYTES_PER_ACCOUNT);
    }

    #[test]
    fn account_usage_rejects_each_limit_plus_one() {
        assert!(matches!(
            SourceUsageSnapshot {
                selector_count: MAX_SOURCE_SELECTORS_PER_ACCOUNT,
                operation_count: MAX_SOURCE_SELECTORS_PER_ACCOUNT,
                encoded_bytes: 0,
            }
            .checked_append(true, 1),
            Err(SourceStoreError::AccountSelectorQuotaExceeded)
        ));
        assert!(matches!(
            SourceUsageSnapshot {
                selector_count: 1,
                operation_count: MAX_SOURCE_OPERATIONS_PER_ACCOUNT,
                encoded_bytes: 0,
            }
            .checked_append(false, 1),
            Err(SourceStoreError::AccountOperationQuotaExceeded)
        ));
        assert!(matches!(
            SourceUsageSnapshot {
                selector_count: 1,
                operation_count: 1,
                encoded_bytes: MAX_SOURCE_BYTES_PER_ACCOUNT,
            }
            .checked_append(false, 1),
            Err(SourceStoreError::AccountByteQuotaExceeded)
        ));
    }

    /// P-ACCOUNT-LOG AL5: pruned rows leave links that keep the chain loadable, page by page and
    /// across a reopen, and the usage row counts the bytes the links released.
    #[test]
    fn pruned_rows_keep_the_chain_loadable_and_the_usage_exact() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let mut head = None;
        let mut operations: Vec<SignedOp> = Vec::new();
        for seq in 1..=5 {
            let next = operation(
                seq,
                operations.last().map(|last| last.unsigned.operation_id),
            );
            head = Some(
                store
                    .local_sources()
                    .append_local_operation(&next, head)
                    .unwrap(),
            );
            operations.push(next);
        }
        let selector = SourceSelector {
            account_id: AccountId::from_bytes([1; 32]),
            device_id: DeviceId::from_bytes([4; 32]),
            device_generation: 1,
        };
        let before = store.local_sources().usage(selector.account_id).unwrap();
        let checkpoint = OperationId::from_bytes([9; 32]);
        // Rows 2, 3 and the head 5 are prunable; the head always keeps its operation.
        let prunes =
            |operation: &SignedOp| matches!(operation.unsigned.id_body.source_seq, 2 | 3 | 5);
        let prune = |store: &Store| {
            store
                .local_sources()
                .prune_covered_rows(selector, checkpoint, 0, 5, 2, prunes)
                .unwrap()
        };
        assert_eq!(
            prune(&store),
            SourcePruneProgress {
                pruned: 1,
                complete: false,
            }
        );
        assert_eq!(
            prune(&store),
            SourcePruneProgress {
                pruned: 1,
                complete: true,
            }
        );
        assert_eq!(
            prune(&store),
            SourcePruneProgress {
                pruned: 0,
                complete: true,
            }
        );

        let kept = |chain: Vec<SignedOp>| {
            chain
                .iter()
                .map(|operation| operation.unsigned.id_body.source_seq)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            kept(store.local_sources().load_chain(selector).unwrap()),
            vec![1, 4, 5]
        );
        let page = store.local_sources().load_page(selector, 2, 2).unwrap();
        assert!(page.operations.is_empty());
        assert_eq!(page.next_source_seq, Some(4));
        let page = store.local_sources().load_page(selector, 4, 2).unwrap();
        assert_eq!(kept(page.operations), vec![4, 5]);
        assert_eq!(page.next_source_seq, None);

        let after = store.local_sources().usage(selector.account_id).unwrap();
        assert_eq!(after.operation_count, before.operation_count);
        assert!(after.encoded_bytes < before.encoded_bytes);
        drop(store);
        let store = Store::open(Some(temp.path())).unwrap();
        assert_eq!(
            store.local_sources().usage(selector.account_id).unwrap(),
            after
        );
        assert_eq!(
            kept(store.local_sources().load_chain(selector).unwrap()),
            vec![1, 4, 5]
        );
        // P-ACCOUNT-LOG AL6: a later checkpoint reads only above its floor, which the previous
        // pass already judged, so a pass costs what the rotation covered, not the history.
        let visited = std::cell::RefCell::new(Vec::new());
        let progress = store
            .local_sources()
            .prune_covered_rows(
                selector,
                OperationId::from_bytes([10; 32]),
                3,
                5,
                8,
                |operation| {
                    visited
                        .borrow_mut()
                        .push(operation.unsigned.id_body.source_seq);
                    false
                },
            )
            .unwrap();
        assert_eq!(
            progress,
            SourcePruneProgress {
                pruned: 0,
                complete: true,
            }
        );
        assert_eq!(visited.into_inner(), vec![4]);
    }

    #[test]
    fn append_fails_closed_when_non_empty_account_loses_usage_row() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let first = operation(1, None);
        let head = store
            .local_sources()
            .append_local_operation(&first, None)
            .unwrap();
        store
            .local_sources()
            .remove_usage_for_test(first.unsigned.id_body.account_id);

        let second = operation(2, Some(head.operation_id));
        assert!(matches!(
            store
                .local_sources()
                .append_local_operation(&second, Some(head)),
            Err(SourceStoreError::Corrupt(
                "source usage row is missing for non-empty account"
            ))
        ));
        assert!(matches!(
            store
                .local_sources()
                .append_local_operation(&operation_for_device(6, 1, None), None),
            Err(SourceStoreError::Corrupt(
                "source usage row is missing for non-empty account"
            ))
        ));
        assert!(matches!(
            store
                .local_sources()
                .usage_snapshot(first.unsigned.id_body.account_id),
            Err(SourceStoreError::Corrupt(
                "source usage row is missing for non-empty account"
            ))
        ));
        assert_eq!(
            store
                .local_sources()
                .head(SourceSelector {
                    account_id: first.unsigned.id_body.account_id,
                    device_id: first.unsigned.id_body.author_device_id,
                    device_generation: 1,
                })
                .unwrap(),
            Some(head)
        );
    }

    #[test]
    fn aggregate_usage_guard_covers_more_than_max_prepared_source_heads() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let account_id = AccountId::from_bytes([1; 32]);
        let mut first = None;
        for index in 0..=4_096_u32 {
            let mut bytes = [0_u8; 32];
            bytes[..4].copy_from_slice(&index.to_be_bytes());
            let operation = operation_for_device_id(DeviceId::from_bytes(bytes), 1, None);
            let head = store
                .local_sources()
                .append_local_operation(&operation, None)
                .unwrap();
            if index == 0 {
                first = Some((operation, head));
            }
        }
        let candidate = store
            .account_views()
            .load_checkpoint_candidate(account_id)
            .unwrap();
        let prepared = candidate.prepared_account_cas().unwrap().clone();

        let (first, head) = first.unwrap();
        let next = operation_for_device_id(
            first.unsigned.id_body.author_device_id,
            2,
            Some(head.operation_id),
        );
        store
            .local_sources()
            .append_local_operation(&next, Some(head))
            .unwrap();
        let write = store.database().begin_write().unwrap();
        assert!(matches!(
            crate::account_view::check_prepared_account_evidence_in_write(&write, &prepared),
            Err(crate::account_view::AccountViewCheckpointStoreError::CandidateChanged)
        ));
    }

    #[test]
    fn page_budget_stops_before_cap_and_types_single_record_oversize() {
        assert_eq!(
            next_page_bytes(MAX_SOURCE_PAGE_BYTES - 1, 1).unwrap(),
            Some(MAX_SOURCE_PAGE_BYTES)
        );
        assert_eq!(next_page_bytes(MAX_SOURCE_PAGE_BYTES, 1).unwrap(), None);
        assert!(matches!(
            next_page_bytes(0, MAX_SOURCE_PAGE_BYTES + 1),
            Err(SourceStoreError::SingleRecordOversize {
                encoded_bytes,
                maximum,
            }) if encoded_bytes == MAX_SOURCE_PAGE_BYTES + 1
                && maximum == MAX_SOURCE_PAGE_BYTES
        ));
    }
}
