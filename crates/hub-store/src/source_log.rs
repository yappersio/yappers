use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    governance::SignedOpV1,
    ids::{AccountId, DeviceId, OperationId},
};
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

const VALUE_VERSION: u16 = 1;
const HEAD_BYTES: usize = 2 + 8 + OperationId::BYTE_LEN;
const MAX_SOURCE_RECORDS: u64 = 1_000_000;
const MAX_CHAIN_LOAD_RECORDS: u64 = 4_096;
const MAX_CHAIN_LOAD_BYTES: usize = 64 * 1024 * 1024;
const MAX_PAGE_RECORDS: usize = 1_024;
const MAX_PAGE_BYTES: usize = 16 * 1024 * 1024;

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
    pub operations: Vec<SignedOpV1>,
    pub next_source_seq: Option<u64>,
    pub chain_head: Option<SourceHead>,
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

pub struct SourceRepository<'store> {
    store: &'store Store,
}

impl<'store> SourceRepository<'store> {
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
            .open_table(schema::SOURCE_HEADS)
            .map_err(StoreError::from)?;
        let key = selector_key(selector);
        let encoded = table
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        encoded.as_deref().map(decode_head).transpose()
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
            .open_table(schema::SOURCE_HEADS)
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

    pub fn append(
        &self,
        operation: &SignedOpV1,
        expected_head: Option<SourceHead>,
    ) -> Result<SourceHead, SourceStoreError> {
        operation
            .validate_integrity()
            .map_err(|_| SourceStoreError::InvalidOperation)?;
        let body = &operation.unsigned.id_body;
        if body.source_seq > MAX_SOURCE_RECORDS {
            return Err(SourceStoreError::QuotaExceeded);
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
        {
            let mut heads = write
                .open_table(schema::SOURCE_HEADS)
                .map_err(StoreError::from)?;
            let mut log = write
                .open_table(schema::SOURCE_LOG)
                .map_err(StoreError::from)?;
            let current_bytes = heads
                .get(selector_key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec());
            let current = current_bytes.as_deref().map(decode_head).transpose()?;
            if current != expected_head {
                return Err(SourceStoreError::HeadConflict {
                    expected: expected_head,
                    actual: current,
                });
            }
            let required_seq = match current {
                Some(head) => head
                    .source_seq
                    .checked_add(1)
                    .ok_or(SourceStoreError::QuotaExceeded)?,
                None => 1,
            };
            let required_previous = current.map(|head| head.operation_id);
            if body.source_seq != required_seq || body.previous_operation_id != required_previous {
                return Err(SourceStoreError::SourceLinkMismatch);
            }
            if log
                .get(operation_key.as_slice())
                .map_err(StoreError::from)?
                .is_some()
            {
                return Err(SourceStoreError::DuplicateOperation);
            }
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
        }
        write.commit().map_err(StoreError::from)?;
        Ok(SourceHead {
            source_seq: body.source_seq,
            operation_id: operation.unsigned.operation_id,
        })
    }

    pub fn load_chain(
        &self,
        selector: SourceSelector,
    ) -> Result<Vec<SignedOpV1>, SourceStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let heads = read
            .open_table(schema::SOURCE_HEADS)
            .map_err(StoreError::from)?;
        let log = read
            .open_table(schema::SOURCE_LOG)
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
            let operation = decode_value(value.value())?;
            let body = &operation.unsigned.id_body;
            if body.account_id != selector.account_id
                || body.author_device_id != selector.device_id
                || body.author_device_generation != selector.device_generation
                || body.source_seq != source_seq
                || body.previous_operation_id
                    != operations
                        .last()
                        .map(|op: &SignedOpV1| op.unsigned.operation_id)
            {
                return Err(SourceStoreError::Corrupt(
                    "source log selector or link mismatch",
                ));
            }
            operations.push(operation);
        }
        if operations.last().map(|op| op.unsigned.operation_id) != Some(head.operation_id) {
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
            .open_table(schema::SOURCE_HEADS)
            .map_err(StoreError::from)?;
        let log = read
            .open_table(schema::SOURCE_LOG)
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
                next_source_seq: None,
                chain_head: None,
            });
        };
        if from_source_seq > head.source_seq {
            return Ok(SourcePage {
                operations: Vec::new(),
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
            let previous = decode_value(previous.value())?;
            validate_stored_operation(&previous, selector, previous_seq, None)?;
            Some(previous.unsigned.operation_id)
        };
        let max_records =
            u64::try_from(max_records).map_err(|_| SourceStoreError::InvalidPageRequest)?;
        let end = from_source_seq
            .saturating_add(max_records - 1)
            .min(head.source_seq);
        let mut operations = Vec::with_capacity((end - from_source_seq + 1) as usize);
        let mut loaded_bytes = 0_usize;
        for source_seq in from_source_seq..=end {
            let key = operation_key(selector, source_seq);
            let value = log.get(key.as_slice()).map_err(StoreError::from)?.ok_or(
                SourceStoreError::Corrupt("source page has a missing sequence"),
            )?;
            loaded_bytes = loaded_bytes
                .checked_add(value.value().len())
                .ok_or(SourceStoreError::ReadQuotaExceeded)?;
            if loaded_bytes > MAX_PAGE_BYTES {
                return Err(SourceStoreError::ReadQuotaExceeded);
            }
            let operation = decode_value(value.value())?;
            validate_stored_operation(&operation, selector, source_seq, expected_previous)?;
            expected_previous = Some(operation.unsigned.operation_id);
            operations.push(operation);
        }
        if end == head.source_seq
            && operations.last().map(|op| op.unsigned.operation_id) != Some(head.operation_id)
        {
            return Err(SourceStoreError::Corrupt(
                "source head does not match paged log tail",
            ));
        }
        let next_source_seq = end
            .checked_add(1)
            .filter(|next_source_seq| *next_source_seq <= head.source_seq);
        Ok(SourcePage {
            operations,
            next_source_seq,
            chain_head: Some(head),
        })
    }
}

fn validate_stored_operation(
    operation: &SignedOpV1,
    selector: SourceSelector,
    source_seq: u64,
    expected_previous: Option<OperationId>,
) -> Result<(), SourceStoreError> {
    let body = &operation.unsigned.id_body;
    if body.account_id != selector.account_id
        || body.author_device_id != selector.device_id
        || body.author_device_generation != selector.device_generation
        || body.source_seq != source_seq
        || (expected_previous.is_some() && body.previous_operation_id != expected_previous)
    {
        return Err(SourceStoreError::Corrupt(
            "source log selector or link mismatch",
        ));
    }
    Ok(())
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

fn encode_head(head: SourceHead) -> [u8; HEAD_BYTES] {
    let mut encoded = [0_u8; HEAD_BYTES];
    encoded[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded[2..10].copy_from_slice(&head.source_seq.to_be_bytes());
    encoded[10..].copy_from_slice(head.operation_id.as_bytes());
    encoded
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

fn decode_value(encoded: &[u8]) -> Result<SignedOpV1, SourceStoreError> {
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
    #[error("source chain exceeds its local record quota")]
    QuotaExceeded,
    #[error("source chain exceeds one-call read budget; use paged rebuild")]
    ReadQuotaExceeded,
    #[error("source page request is outside its bounded limits")]
    InvalidPageRequest,
    #[error("source storage is corrupt: {0}")]
    Corrupt(&'static str),
    #[error("source canonical value is invalid: {0}")]
    Canonical(#[from] CanonicalWireError),
}
