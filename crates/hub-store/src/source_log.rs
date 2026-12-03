use std::collections::BTreeMap;

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    governance::SignedOp,
    ids::{AccountId, DeviceId, GovernanceOpId, OperationId},
};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{
    DocumentDescriptor, DocumentHead, DocumentSnapshot, DocumentStoreError,
    documents::create_document_in_transaction,
};
use crate::{Store, StoreError, schema};

const VALUE_VERSION: u16 = 1;
/// The value version of a pruned row (P-ACCOUNT-LOG AL5): the link a pruned retired activity
/// operation leaves, its id and its predecessor's, so the chain stays contiguous and checkable.
/// The tag of a pruned link row. It is not a format version: a pruned link lives in the same
/// table as an operation row and must never be mistaken for one, so it uses a tag no version
/// takes.
const PRUNED_ROW_TAG: u16 = u16::MAX;
const PRUNED_VALUE_BYTES: usize = 2 + OperationId::BYTE_LEN + 1 + OperationId::BYTE_LEN;
/// A pruned run of more than one operation also names its first sequence.
const PRUNED_RUN_VALUE_BYTES: usize = PRUNED_VALUE_BYTES + 8;
const HEAD_BYTES: usize = 2 + 8 + OperationId::BYTE_LEN;
const USAGE_BYTES: usize = 2 + 8 + 8 + 8;
/// bound: history-pending:unowned -- L8: source selectors (device, generation) are never removed,
/// so every device and generation ever paired counts; no lane owns it yet.
pub const MAX_SOURCE_SELECTORS_PER_ACCOUNT: u64 = 100_000;
/// bound: live -- the unpruned source operations of one account; pruned operations collapse into
/// runs and leave the count (L7/A5).
pub const MAX_SOURCE_OPERATIONS_PER_ACCOUNT: u64 = 1_000_000;
/// bound: live -- source bytes; covered rows are pruned.
pub const MAX_SOURCE_BYTES_PER_ACCOUNT: u64 = 256 * 1024 * 1024;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
const MAX_CHAIN_LOAD_RECORDS: u64 = 4_096;
/// bound: object -- the size of one item; nothing accumulates.
const MAX_CHAIN_LOAD_BYTES: usize = 64 * 1024 * 1024;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
const MAX_PAGE_RECORDS: usize = 1_024;
/// bound: object -- the size of one item; nothing accumulates.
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

/// Durable journal for locally authored operations; remote admission stays in the ingest path.
pub struct LocalSourceRepository<'store> {
    store: &'store Store,
}

impl<'store> LocalSourceRepository<'store> {
    /// CF2-lite local authoring: source, account-core document and retirement
    /// flag are one durable write. Capacity/CAS failure publishes nothing.
    #[allow(clippy::too_many_arguments)]
    pub fn append_with_retirement_document(
        &self,
        operation: &SignedOp,
        expected_head: Option<SourceHead>,
        expected_frontier: &[GovernanceOpId],
        descriptor: &DocumentDescriptor,
        expected_revision: Option<u64>,
        heads: &[DocumentHead],
        bytes: &[u8],
        retirement: &crate::relationship::PreparedRelationshipRetirement,
    ) -> Result<SourceDocumentAppend, SourceStoreError> {
        let body = &operation.unsigned.id_body;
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
            operation,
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
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::LOCAL_SOURCE_HEADS)?;
        let key = selector_key(selector);
        let encoded = table
            .get(key.as_slice())?
            .map(|value| value.value().to_vec());
        encoded.as_deref().map(decode_head).transpose()
    }

    pub fn usage_snapshot(
        &self,
        account_id: AccountId,
    ) -> Result<SourceUsageSnapshot, SourceStoreError> {
        let read = self.store.database().begin_read()?;
        let usage = read.open_table(schema::LOCAL_SOURCE_USAGE)?;
        let heads = read.open_table(schema::LOCAL_SOURCE_HEADS)?;
        let log = read.open_table(schema::LOCAL_SOURCE_LOG)?;
        let encoded = usage
            .get(account_id.as_bytes().as_slice())?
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

        let read = self.store.database().begin_read()?;
        let heads = read.open_table(schema::LOCAL_SOURCE_HEADS)?;
        let range_start = after_selector
            .map_or_else(|| selector_prefix_key(account_id, [0; 32], 0), selector_key);
        let range_end = selector_prefix_key(account_id, [0xff; 32], u32::MAX);
        let range = heads.range(range_start.as_slice()..=range_end.as_slice())?;
        let mut entries = Vec::with_capacity(max_records);
        let mut has_more = false;

        for entry in range {
            let (key, value) = entry?;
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

    /// Appends a signed operation from the local authoring flow.
    /// Remote operations must pass verified ingestion instead. Source-chain,
    /// document, governance and writer checks remain enforced by this repository.
    pub fn append(
        &self,
        local_operation: &SignedOp,
        expected_head: Option<SourceHead>,
    ) -> Result<SourceHead, SourceStoreError> {
        let (outcome, _) = self.append_local_operation_inner(
            local_operation,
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
        local_operation: &SignedOp,
        expected_head: Option<SourceHead>,
    ) -> Result<SourceAppendOutcome, SourceStoreError> {
        self.append_local_operation_inner(local_operation, expected_head, true, None, None, None)
            .map(|(outcome, _)| outcome)
    }

    pub fn append_idempotent_at_governance_frontier(
        &self,
        local_operation: &SignedOp,
        expected_head: Option<SourceHead>,
        expected_frontier: &[GovernanceOpId],
    ) -> Result<SourceAppendOutcome, SourceStoreError> {
        self.append_local_operation_inner(
            local_operation,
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
        local_operation: &SignedOp,
        expected_head: Option<SourceHead>,
        descriptor: &DocumentDescriptor,
        heads: &[DocumentHead],
        bytes: &[u8],
    ) -> Result<SourceDocumentAppend, SourceStoreError> {
        let body = &local_operation.unsigned.id_body;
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
            local_operation,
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
        local_operation: &SignedOp,
        expected_head: Option<SourceHead>,
        expected_frontier: &[GovernanceOpId],
        descriptor: &DocumentDescriptor,
        heads: &[DocumentHead],
        bytes: &[u8],
    ) -> Result<SourceDocumentAppend, SourceStoreError> {
        let body = &local_operation.unsigned.id_body;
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
            local_operation,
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
        if body.source_seq == 0 {
            return Err(SourceStoreError::InvalidOperation);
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

        let write = crate::durable_write(&self.store.database())?;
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
            let mut heads = write.open_table(schema::LOCAL_SOURCE_HEADS)?;
            let mut log = write.open_table(schema::LOCAL_SOURCE_LOG)?;
            let mut usage_table = write.open_table(schema::LOCAL_SOURCE_USAGE)?;
            let current_bytes = heads
                .get(selector_key.as_slice())?
                .map(|value| value.value().to_vec());
            let current = current_bytes.as_deref().map(decode_head).transpose()?;
            let existing = log
                .get(operation_key.as_slice())?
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
                    .get(account_key.as_slice())?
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
                log.insert(operation_key.as_slice(), encoded_value.as_slice())?;
                heads.insert(selector_key.as_slice(), encoded_head.as_slice())?;
                let encoded_usage = encode_usage(next_usage);
                usage_table.insert(account_key.as_slice(), encoded_usage.as_slice())?;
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
            crate::account_evidence::touch_account_in_write(&write, body.account_id)?;
        }
        write.commit()?;
        Ok((outcome, document))
    }

    pub fn load_chain(&self, selector: SourceSelector) -> Result<Vec<SignedOp>, SourceStoreError> {
        let read = self.store.database().begin_read()?;
        let heads = read.open_table(schema::LOCAL_SOURCE_HEADS)?;
        let log = read.open_table(schema::LOCAL_SOURCE_LOG)?;
        let selector_key = selector_key(selector);
        let head_bytes = heads
            .get(selector_key.as_slice())?
            .map(|value| value.value().to_vec());
        let Some(head) = head_bytes.as_deref().map(decode_head).transpose()? else {
            return Ok(Vec::new());
        };
        let mut operations = Vec::new();
        let mut loaded_bytes = 0_usize;
        let mut walk = ChainWalk::from_first(selector);
        for_each_row(&log, selector, 1, head.source_seq, |source_seq, value| {
            if walk.rows >= MAX_CHAIN_LOAD_RECORDS {
                return Err(SourceStoreError::ReadQuotaExceeded);
            }
            loaded_bytes = loaded_bytes
                .checked_add(value.len())
                .filter(|bytes| *bytes <= MAX_CHAIN_LOAD_BYTES)
                .ok_or(SourceStoreError::ReadQuotaExceeded)?;
            if let StoredRow::Operation(operation) =
                walk.step(source_seq, decode_row(value)?, true)?
            {
                operations.push(*operation);
            }
            Ok(true)
        })?;
        walk.finish(head)?;
        Ok(operations)
    }

    /// Up to `max_records` rows of `selector` from the row holding `from_source_seq`, a pruned
    /// run counting as one row; the page carries the stored operations among them.
    pub fn load_page(
        &self,
        selector: SourceSelector,
        from_source_seq: u64,
        max_records: usize,
    ) -> Result<SourcePage, SourceStoreError> {
        if from_source_seq == 0 || max_records == 0 || max_records > MAX_PAGE_RECORDS {
            return Err(SourceStoreError::InvalidPageRequest);
        }
        let read = self.store.database().begin_read()?;
        let heads = read.open_table(schema::LOCAL_SOURCE_HEADS)?;
        let log = read.open_table(schema::LOCAL_SOURCE_LOG)?;
        let selector_key = selector_key(selector);
        let head_bytes = heads
            .get(selector_key.as_slice())?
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

        // The row holding `from_source_seq`: an operation at it, or a pruned run through it.
        let mut first_start = None;
        for_each_row(
            &log,
            selector,
            from_source_seq,
            head.source_seq,
            |source_seq, value| {
                first_start = Some(decode_row(value)?.first_seq(source_seq));
                Ok(false)
            },
        )?;
        let first_start = first_start
            .filter(|start| *start <= from_source_seq)
            .ok_or(SourceStoreError::Corrupt(
                "source page has a missing sequence",
            ))?;
        let previous = if first_start == 1 {
            None
        } else {
            let previous_seq = first_start - 1;
            let previous_key = operation_key(selector, previous_seq);
            let previous = log
                .get(previous_key.as_slice())?
                .ok_or(SourceStoreError::Corrupt(
                    "source page predecessor is missing",
                ))?;
            let previous = decode_row(previous.value())?;
            validate_stored_row(&previous, selector, previous_seq, None, false)?;
            Some(previous.operation_id())
        };
        let max_records =
            u64::try_from(max_records).map_err(|_| SourceStoreError::InvalidPageRequest)?;
        let mut walk = ChainWalk {
            selector,
            next_seq: first_start,
            previous,
            rows: 0,
        };
        let mut operations = Vec::new();
        let mut loaded_bytes = 0_usize;
        let mut last_source_seq = None;
        for_each_row(
            &log,
            selector,
            from_source_seq,
            head.source_seq,
            |source_seq, value| {
                if walk.rows == max_records {
                    return Ok(false);
                }
                let next_bytes = match next_page_bytes(loaded_bytes, value.len()) {
                    Ok(Some(next_bytes)) => next_bytes,
                    Ok(None) | Err(SourceStoreError::SingleRecordOversize { .. })
                        if last_source_seq.is_some() =>
                    {
                        return Ok(false);
                    }
                    Ok(None) => {
                        return Err(SourceStoreError::Corrupt(
                            "source page could not include a bounded record",
                        ));
                    }
                    Err(error) => return Err(error),
                };
                if let StoredRow::Operation(operation) =
                    walk.step(source_seq, decode_row(value)?, true)?
                {
                    operations.push(*operation);
                }
                loaded_bytes = next_bytes;
                last_source_seq = Some(source_seq);
                Ok(true)
            },
        )?;
        let last_source_seq = last_source_seq.ok_or(SourceStoreError::Corrupt(
            "source page could not include a bounded record",
        ))?;
        if last_source_seq == head.source_seq {
            walk.finish(head)?;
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
    /// selector's cursor, replaces each stored operation at or below `covered_seq` that `prunes`
    /// selects with a pruned run, reading at most `max_rows` rows. A pruned operation joins the
    /// pruned runs beside it, so the selector keeps one row per kept operation and at most one
    /// between two of them: its rows, and the usage that counts them, follow what is kept, never
    /// how long the device has written. The head row always stays an operation. The cursor
    /// restarts at the first row when the checkpoint changes, so every row a previous pass kept
    /// is judged again; pruned runs cost only their read.
    pub fn prune_covered_rows(
        &self,
        selector: SourceSelector,
        checkpoint_id: OperationId,
        covered_seq: u64,
        max_rows: usize,
        prunes: impl Fn(&SignedOp) -> bool,
    ) -> Result<SourcePruneProgress, SourceStoreError> {
        if max_rows == 0 || max_rows > MAX_PAGE_RECORDS {
            return Err(SourceStoreError::InvalidPageRequest);
        }
        let selector_key = selector_key(selector);
        let write = crate::durable_write(&self.store.database())?;
        let progress = {
            let heads = write.open_table(schema::LOCAL_SOURCE_HEADS)?;
            let Some(head) = heads
                .get(selector_key.as_slice())?
                .map(|value| decode_head(value.value()))
                .transpose()?
            else {
                return Ok(SourcePruneProgress {
                    pruned: 0,
                    complete: true,
                });
            };
            drop(heads);
            let mut cursors = write.open_table(schema::LOCAL_SOURCE_PRUNE_CURSORS)?;
            let from_source_seq = cursors
                .get(selector_key.as_slice())?
                .map(|value| decode_prune_cursor(value.value()))
                .transpose()?
                .filter(|(cursor_checkpoint, _)| *cursor_checkpoint == checkpoint_id)
                .map_or(1, |(_, next_source_seq)| next_source_seq);
            // The head row keeps its operation, so the chain always ends at a stored operation.
            let last_prunable = covered_seq.min(head.source_seq.saturating_sub(1));
            let mut log = write.open_table(schema::LOCAL_SOURCE_LOG)?;
            let mut batch = Vec::new();
            let mut scanned = 0_usize;
            let mut last_scanned = None;
            if from_source_seq <= last_prunable {
                for_each_row(
                    &log,
                    selector,
                    from_source_seq,
                    last_prunable,
                    |source_seq, value| {
                        scanned += 1;
                        last_scanned = Some(source_seq);
                        if let StoredRow::Operation(operation) = decode_row(value)? {
                            batch.push((source_seq, operation, value.len()));
                        }
                        Ok(scanned < max_rows)
                    },
                )?;
            }
            let mut pruned = 0_u64;
            let mut removed_rows = 0_u64;
            let mut released_bytes = 0_u64;
            let mut added_bytes = 0_u64;
            for (source_seq, operation, stored_bytes) in batch {
                if !prunes(&operation) {
                    continue;
                }
                let merged = prune_into_run(&mut log, selector, source_seq, &operation)?;
                released_bytes = released_bytes
                    .saturating_add(u64::try_from(stored_bytes).unwrap_or(u64::MAX))
                    .saturating_add(merged.released_bytes);
                added_bytes = added_bytes.saturating_add(merged.run_bytes);
                removed_rows = removed_rows.saturating_add(merged.removed_rows);
                pruned += 1;
            }
            let next_source_seq = if scanned < max_rows {
                last_prunable.saturating_add(1).max(from_source_seq)
            } else {
                last_scanned.map_or(from_source_seq, |seq| seq.saturating_add(1))
            };
            let complete = next_source_seq > last_prunable;
            cursors.insert(
                selector_key.as_slice(),
                encode_prune_cursor(checkpoint_id, next_source_seq).as_slice(),
            )?;
            drop((log, cursors));
            if pruned > 0 {
                let mut usage_table = write.open_table(schema::LOCAL_SOURCE_USAGE)?;
                let account_key = selector.account_id.as_bytes();
                let mut usage = usage_table
                    .get(account_key.as_slice())?
                    .map(|value| decode_usage(value.value()))
                    .transpose()?
                    .ok_or(SourceStoreError::Corrupt(
                        "source usage row is missing for non-empty account",
                    ))?;
                usage.encoded_bytes = usage
                    .encoded_bytes
                    .checked_add(added_bytes)
                    .and_then(|bytes| bytes.checked_sub(released_bytes))
                    .ok_or(SourceStoreError::Corrupt(
                        "source usage is below its pruned rows",
                    ))?;
                usage.operation_count = usage
                    .operation_count
                    .checked_sub(removed_rows)
                    .filter(|count| *count >= usage.selector_count)
                    .ok_or(SourceStoreError::Corrupt(
                        "source usage is below its pruned rows",
                    ))?;
                usage_table.insert(account_key.as_slice(), encode_usage(usage).as_slice())?;
            }
            SourcePruneProgress { pruned, complete }
        };
        if progress.pruned > 0 {
            crate::account_evidence::touch_account_in_write(&write, selector.account_id)?;
        }
        write.commit()?;
        Ok(progress)
    }
}

pub(crate) fn account_snapshot_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<Vec<SourceChainReadSnapshot>, SourceStoreError> {
    let heads = read.open_table(schema::LOCAL_SOURCE_HEADS)?;
    let log = read.open_table(schema::LOCAL_SOURCE_LOG)?;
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
    for entry in heads.range(start.as_slice()..=end.as_slice())? {
        let (key, value) = entry?;
        let selector = decode_selector_key(key.value(), account_id)?;
        let head = decode_head(value.value())?;
        let mut operations = Vec::new();
        let mut walk = ChainWalk::from_first(selector);
        for_each_row(log, selector, 1, head.source_seq, |source_seq, stored| {
            total_operations = total_operations
                .checked_add(1)
                .filter(|count| *count <= MAX_SOURCE_OPERATIONS_PER_ACCOUNT)
                .ok_or(SourceStoreError::AccountOperationQuotaExceeded)?;
            total_bytes = total_bytes
                .checked_add(
                    u64::try_from(stored.len())
                        .map_err(|_| SourceStoreError::AccountByteQuotaExceeded)?,
                )
                .filter(|bytes| *bytes <= MAX_SOURCE_BYTES_PER_ACCOUNT)
                .ok_or(SourceStoreError::AccountByteQuotaExceeded)?;
            if let StoredRow::Operation(operation) =
                walk.step(source_seq, decode_row(stored)?, true)?
            {
                operations.push(*operation);
            }
            Ok(true)
        })?;
        walk.finish(head).map_err(|_| {
            SourceStoreError::Corrupt("source snapshot head does not match log tail")
        })?;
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
    for entry in log.range(range_start.as_slice()..=range_end.as_slice())? {
        let (key, _) = entry?;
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
    let read = database.begin_read()?;
    let heads = read.open_table(schema::LOCAL_SOURCE_HEADS)?;
    let log = read.open_table(schema::LOCAL_SOURCE_LOG)?;
    let usage_table = read.open_table(schema::LOCAL_SOURCE_USAGE)?;
    let derived = derive_usage(&heads, &log)?;
    if usage_table.len()? != u64::try_from(derived.len()).unwrap_or(u64::MAX) {
        return Err(SourceStoreError::Corrupt(
            "source usage contains an orphan account",
        ));
    }
    for (account_id, usage) in derived {
        let stored = usage_table
            .get(account_id.as_bytes().as_slice())?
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
    let write = crate::durable_write(database)?;
    let derived = {
        let heads = write.open_table(schema::LOCAL_SOURCE_HEADS)?;
        let log = write.open_table(schema::LOCAL_SOURCE_LOG)?;
        derive_usage(&heads, &log)?
    };
    {
        let mut usage_table = write.open_table(schema::LOCAL_SOURCE_USAGE)?;
        usage_table.retain(|_, _| false)?;
        for (account_id, usage) in derived {
            usage_table.insert(
                account_id.as_bytes().as_slice(),
                encode_usage(usage).as_slice(),
            )?;
        }
    }
    write.commit()?;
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
            .get(key.as_slice())?
            .ok_or(SourceStoreError::Corrupt("source log selector has no head"))?;
        let head = decode_head(stored.value())?;
        if head.source_seq != source_seq || Some(head.operation_id) != operation_id {
            return Err(SourceStoreError::Corrupt(
                "source head does not match source log tail",
            ));
        }
        Ok(())
    };

    for entry in log.iter()? {
        let (key, value) = entry?;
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
        let row = decode_row(value.value())?;
        if row.first_seq(source_seq) != expected_seq {
            return Err(SourceStoreError::Corrupt(
                "source log sequence is missing or duplicated",
            ));
        }
        if let StoredRow::Operation(operation) = &row {
            operation
                .validate_integrity()
                .map_err(|_| SourceStoreError::Corrupt("source operation integrity is invalid"))?;
        }
        validate_stored_row(&row, selector, source_seq, previous_operation_id, true)?;
        let account = usage.entry(selector.account_id).or_default();
        *account = account.checked_append(starts_selector, value.value().len())?;
        previous_operation_id = Some(row.operation_id());
        expected_seq = source_seq
            .checked_add(1)
            .ok_or(SourceStoreError::Corrupt("source sequence overflow"))?;
    }
    if let Some(selector) = current_selector {
        finish_selector(selector, expected_seq - 1, previous_operation_id)?;
    }
    if heads.len()? != total_selectors {
        return Err(SourceStoreError::Corrupt(
            "source heads contain an orphan selector",
        ));
    }
    Ok(usage)
}

/// One source-log row: a stored operation, or the pruned run that operations a checkpoint
/// superseded left (P-ACCOUNT-LOG AL5). A run is keyed by its last sequence and covers
/// `first_seq..=` that key, carrying its last operation's id and its first one's predecessor, so
/// the chain stays contiguous and checkable without a row per pruned operation.
enum StoredRow {
    Operation(Box<SignedOp>),
    Pruned {
        operation_id: OperationId,
        previous_operation_id: Option<OperationId>,
        /// The run's first sequence when it covers more than its own key.
        first_seq: Option<u64>,
    },
}

impl StoredRow {
    fn operation_id(&self) -> OperationId {
        match self {
            Self::Operation(operation) => operation.unsigned.operation_id,
            Self::Pruned { operation_id, .. } => *operation_id,
        }
    }

    /// The first sequence this row covers when it is keyed at `source_seq`.
    fn first_seq(&self, source_seq: u64) -> u64 {
        match self {
            Self::Operation(_) => source_seq,
            Self::Pruned { first_seq, .. } => first_seq.unwrap_or(source_seq),
        }
    }
}

/// Walks one selector's rows in key order, holding each to the slot after the previous row: an
/// operation sits at its own sequence, a pruned run covers `first_seq..=` its key.
struct ChainWalk {
    selector: SourceSelector,
    next_seq: u64,
    previous: Option<OperationId>,
    rows: u64,
}

impl ChainWalk {
    const fn from_first(selector: SourceSelector) -> Self {
        Self {
            selector,
            next_seq: 1,
            previous: None,
            rows: 0,
        }
    }

    fn step(
        &mut self,
        source_seq: u64,
        row: StoredRow,
        require_link: bool,
    ) -> Result<StoredRow, SourceStoreError> {
        if row.first_seq(source_seq) != self.next_seq {
            return Err(SourceStoreError::Corrupt(
                "source log has a missing sequence",
            ));
        }
        validate_stored_row(&row, self.selector, source_seq, self.previous, require_link)?;
        self.previous = Some(row.operation_id());
        self.next_seq = source_seq
            .checked_add(1)
            .ok_or(SourceStoreError::Corrupt("source sequence overflow"))?;
        self.rows += 1;
        Ok(row)
    }

    fn finish(&self, head: SourceHead) -> Result<(), SourceStoreError> {
        if self.next_seq.checked_sub(1) != Some(head.source_seq)
            || self.previous != Some(head.operation_id)
        {
            return Err(SourceStoreError::Corrupt(
                "source head does not match log tail",
            ));
        }
        Ok(())
    }
}

/// Visits `selector`'s rows keyed `from_seq..=to_seq` in order until `visit` returns false. A
/// pruned run holding `from_seq` is keyed at or after it, so it is the first row visited.
fn for_each_row<L>(
    log: &L,
    selector: SourceSelector,
    from_seq: u64,
    to_seq: u64,
    mut visit: impl FnMut(u64, &[u8]) -> Result<bool, SourceStoreError>,
) -> Result<(), SourceStoreError>
where
    L: ReadableTable<&'static [u8], &'static [u8]>,
{
    let start = operation_key(selector, from_seq);
    let end = operation_key(selector, to_seq);
    for entry in log.range(start.as_slice()..=end.as_slice())? {
        let (key, value) = entry?;
        let (key_selector, source_seq) = decode_operation_key(key.value())?;
        if key_selector != selector {
            return Err(SourceStoreError::Corrupt(
                "source log row is outside its selector",
            ));
        }
        if !visit(source_seq, value.value())? {
            break;
        }
    }
    Ok(())
}

/// What turning one operation into a pruned run changed beside its own row.
struct MergedRun {
    /// Rows the run absorbed besides the operation's own: the runs right before and after it.
    removed_rows: u64,
    /// The stored bytes of those absorbed runs.
    released_bytes: u64,
    /// The stored bytes of the run written.
    run_bytes: u64,
}

/// Replaces `operation`, stored at `source_seq`, with a pruned run joined to the pruned runs
/// directly before and after it, so two pruned rows are never adjacent.
fn prune_into_run(
    log: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    selector: SourceSelector,
    source_seq: u64,
    operation: &SignedOp,
) -> Result<MergedRun, SourceStoreError> {
    let mut merged = MergedRun {
        removed_rows: 0,
        released_bytes: 0,
        run_bytes: 0,
    };
    let mut first_seq = source_seq;
    let mut previous = operation.unsigned.id_body.previous_operation_id;
    if source_seq > 1 {
        // Rows are contiguous, so the row before this one ends exactly at `source_seq - 1`.
        let before_key = operation_key(selector, source_seq - 1);
        let before = log
            .get(before_key.as_slice())?
            .map(|value| value.value().to_vec())
            .ok_or(SourceStoreError::Corrupt(
                "source log has a missing sequence",
            ))?;
        if let StoredRow::Pruned {
            previous_operation_id,
            first_seq: run_first,
            ..
        } = decode_row(&before)?
        {
            first_seq = run_first.unwrap_or(source_seq - 1);
            previous = previous_operation_id;
            log.remove(before_key.as_slice())?;
            merged.removed_rows += 1;
            merged.released_bytes += u64::try_from(before.len()).unwrap_or(u64::MAX);
        }
    }
    let mut last = (source_seq, operation.unsigned.operation_id);
    let after = {
        let start = operation_key(selector, source_seq.saturating_add(1));
        let end = operation_key(selector, u64::MAX);
        log.range(start.as_slice()..=end.as_slice())?
            .next()
            .transpose()?
            .map(|(key, value)| (key.value().to_vec(), value.value().to_vec()))
    };
    if let Some((after_key, after)) = after {
        let (after_selector, after_seq) = decode_operation_key(&after_key)?;
        if after_selector == selector
            && let StoredRow::Pruned {
                operation_id,
                first_seq: run_first,
                ..
            } = decode_row(&after)?
        {
            if run_first.unwrap_or(after_seq) != source_seq.saturating_add(1) {
                return Err(SourceStoreError::Corrupt(
                    "source log has a missing sequence",
                ));
            }
            last = (after_seq, operation_id);
            merged.removed_rows += 1;
            merged.released_bytes += u64::try_from(after.len()).unwrap_or(u64::MAX);
        }
    }
    let run = encode_pruned_row(last.1, previous, (first_seq < last.0).then_some(first_seq));
    log.remove(operation_key(selector, source_seq).as_slice())?;
    log.insert(operation_key(selector, last.0).as_slice(), run.as_slice())?;
    merged.run_bytes = u64::try_from(run.len()).unwrap_or(u64::MAX);
    Ok(merged)
}

/// Checks `row` against its slot. A pruned run carries only its last id, its first
/// predecessor and its first sequence, so its selector and last sequence are the slot's;
/// `require_link` also holds the predecessor to `expected_previous` when the caller knows it.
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
            first_seq,
            ..
        } => {
            let start = first_seq.unwrap_or(source_seq);
            if start == 0
                || first_seq.is_some_and(|first| first >= source_seq)
                || (start == 1) != previous_operation_id.is_none()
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
        .range(head_start.as_slice()..=head_end.as_slice())?
        .next()
        .transpose()?
        .is_some()
    {
        return Ok(true);
    }
    let mut log_start = head_start;
    log_start.extend_from_slice(&0_u64.to_be_bytes());
    let mut log_end = head_end;
    log_end.extend_from_slice(&u64::MAX.to_be_bytes());
    Ok(log
        .range(log_start.as_slice()..=log_end.as_slice())?
        .next()
        .transpose()?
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
    if source_seq == 0 {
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

/// A pruned run: the tag, its last operation's id, its first operation's predecessor and, for a
/// run of more than one operation, its first sequence.
fn encode_pruned_row(
    operation_id: OperationId,
    previous_operation_id: Option<OperationId>,
    first_seq: Option<u64>,
) -> Vec<u8> {
    let mut encoded = vec![0_u8; PRUNED_VALUE_BYTES];
    encoded[..2].copy_from_slice(&PRUNED_ROW_TAG.to_be_bytes());
    encoded[2..34].copy_from_slice(operation_id.as_bytes());
    if let Some(previous) = previous_operation_id {
        encoded[34] = 1;
        encoded[35..].copy_from_slice(previous.as_bytes());
    }
    if let Some(first_seq) = first_seq {
        encoded.extend_from_slice(&first_seq.to_be_bytes());
    }
    encoded
}

fn decode_row(encoded: &[u8]) -> Result<StoredRow, SourceStoreError> {
    if encoded.len() < 2
        || u16::from_be_bytes(encoded[..2].try_into().expect("fixed slice")) != PRUNED_ROW_TAG
    {
        return decode_value(encoded).map(|operation| StoredRow::Operation(Box::new(operation)));
    }
    let first_seq = match encoded.len() {
        PRUNED_VALUE_BYTES => None,
        PRUNED_RUN_VALUE_BYTES => Some(u64::from_be_bytes(
            encoded[PRUNED_VALUE_BYTES..]
                .try_into()
                .expect("fixed slice"),
        )),
        _ => {
            return Err(SourceStoreError::Corrupt(
                "pruned source link length mismatch",
            ));
        }
    };
    let operation_id = OperationId::from_bytes(encoded[2..34].try_into().expect("fixed slice"));
    let previous = OperationId::from_bytes(
        encoded[35..PRUNED_VALUE_BYTES]
            .try_into()
            .expect("fixed slice"),
    );
    let previous_operation_id = match encoded[34] {
        0 if previous.as_bytes() == &[0; 32] => None,
        1 => Some(previous),
        _ => return Err(SourceStoreError::Corrupt("pruned source link is malformed")),
    };
    Ok(StoredRow::Pruned {
        operation_id,
        previous_operation_id,
        first_seq,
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

pub(crate) fn decode_value(encoded: &[u8]) -> Result<SignedOp, SourceStoreError> {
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

store_error_from_redb!(SourceStoreError);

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
            ext: Default::default(),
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

    fn selector_of_test_operations() -> SourceSelector {
        SourceSelector {
            account_id: AccountId::from_bytes([1; 32]),
            device_id: DeviceId::from_bytes([4; 32]),
            device_generation: 1,
        }
    }

    /// L7: pruning used to leave one link row per operation and never take it off the usage,
    /// so a device's millionth account operation was refused for life. Now pruned operations
    /// join one run: thousands of operations written and pruned leave the selector at two rows
    /// (the run and the head) and the usage counts those two.
    #[test]
    fn pruned_operations_collapse_into_one_run_and_leave_the_usage() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let selector = selector_of_test_operations();
        let mut head: Option<SourceHead> = None;
        for round in 1..=6_u8 {
            for _ in 0..300 {
                let seq = head.map_or(1, |head| head.source_seq + 1);
                let next = operation(seq, head.map(|head| head.operation_id));
                head = Some(
                    store
                        .local_sources()
                        .append_local_operation(&next, head)
                        .unwrap(),
                );
            }
            let covered = head.unwrap().source_seq;
            loop {
                let progress = store
                    .local_sources()
                    .prune_covered_rows(
                        selector,
                        OperationId::from_bytes([round; 32]),
                        covered,
                        MAX_PAGE_RECORDS,
                        |_| true,
                    )
                    .unwrap();
                if progress.complete {
                    break;
                }
            }
            let usage = store.local_sources().usage(selector.account_id).unwrap();
            assert_eq!(
                usage.operation_count, 2,
                "round {round}: the run and the head"
            );
            let chain = store.local_sources().load_chain(selector).unwrap();
            assert_eq!(chain.len(), 1);
            assert_eq!(chain[0].unsigned.id_body.source_seq, covered);
        }
        audit_local_usage(&store.database()).unwrap();
        drop(store);
        let store = Store::open(Some(temp.path())).unwrap();
        assert_eq!(
            store
                .local_sources()
                .usage(selector.account_id)
                .unwrap()
                .operation_count,
            2
        );
    }

    /// L7: a device's source sequence had a lifetime ceiling of 1,000,000. A chain already past
    /// it (its first 999,999 operations one pruned run) takes the next operation, reads back,
    /// audits clean, and prunes on.
    #[test]
    fn a_chain_runs_past_the_old_million_operation_ceiling() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let selector = selector_of_test_operations();
        let pruned_last = OperationId::from_bytes([8; 32]);
        let millionth = operation(1_000_000, Some(pruned_last));
        let head = SourceHead {
            source_seq: 1_000_000,
            operation_id: millionth.unsigned.operation_id,
        };
        {
            let write = store.database().begin_write().unwrap();
            let mut log = write.open_table(schema::LOCAL_SOURCE_LOG).unwrap();
            log.insert(
                operation_key(selector, 999_999).as_slice(),
                encode_pruned_row(pruned_last, None, Some(1)).as_slice(),
            )
            .unwrap();
            log.insert(
                operation_key(selector, 1_000_000).as_slice(),
                encode_value(&encode_canonical_body(&millionth).unwrap())
                    .unwrap()
                    .as_slice(),
            )
            .unwrap();
            drop(log);
            write
                .open_table(schema::LOCAL_SOURCE_HEADS)
                .unwrap()
                .insert(
                    selector_key(selector).as_slice(),
                    encode_head(head).as_slice(),
                )
                .unwrap();
            write.commit().unwrap();
        }
        rebuild_local_usage(&store.database()).unwrap();

        let next = operation(1_000_001, Some(head.operation_id));
        let head = store
            .local_sources()
            .append_local_operation(&next, Some(head))
            .unwrap();
        assert_eq!(head.source_seq, 1_000_001);
        assert_eq!(
            store.local_sources().load_chain(selector).unwrap(),
            vec![millionth.clone(), next.clone()]
        );
        audit_local_usage(&store.database()).unwrap();
        assert_eq!(
            store
                .local_sources()
                .usage(selector.account_id)
                .unwrap()
                .operation_count,
            3
        );

        let progress = store
            .local_sources()
            .prune_covered_rows(
                selector,
                OperationId::from_bytes([9; 32]),
                1_000_001,
                MAX_PAGE_RECORDS,
                |_| true,
            )
            .unwrap();
        assert_eq!(
            progress,
            SourcePruneProgress {
                pruned: 1,
                complete: true,
            }
        );
        assert_eq!(
            store.local_sources().load_chain(selector).unwrap(),
            vec![next]
        );
        assert_eq!(
            store
                .local_sources()
                .usage(selector.account_id)
                .unwrap()
                .operation_count,
            2,
            "the millionth operation joined the run before it"
        );
        audit_local_usage(&store.database()).unwrap();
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
                .prune_covered_rows(selector, checkpoint, 5, 2, prunes)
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
        // A page counts rows: the run 2..=3 holding sequence 2 is one, operation 4 the next.
        let page = store.local_sources().load_page(selector, 2, 2).unwrap();
        assert_eq!(kept(page.operations), vec![4]);
        assert_eq!(page.next_source_seq, Some(5));
        let page = store.local_sources().load_page(selector, 4, 2).unwrap();
        assert_eq!(kept(page.operations), vec![4, 5]);
        assert_eq!(page.next_source_seq, None);

        let after = store.local_sources().usage(selector.account_id).unwrap();
        assert_eq!(
            after.operation_count,
            before.operation_count - 1,
            "rows 2 and 3 joined one pruned run"
        );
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
        // P-ACCOUNT-LOG AL6: a later checkpoint judges again every row a previous pass kept,
        // so an operation superseded only later is pruned too; pruned links are skipped.
        let visited = std::cell::RefCell::new(Vec::new());
        let progress = store
            .local_sources()
            .prune_covered_rows(
                selector,
                OperationId::from_bytes([10; 32]),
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
        assert_eq!(visited.into_inner(), vec![1, 4]);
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
