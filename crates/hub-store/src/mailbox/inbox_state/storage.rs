//! Exact bounded receive metadata accounting inside the application's transaction.

use super::super::{MailboxError, MailboxPool, MailboxResult, schema};
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    mailbox::storage_types::client_receive::ClientReceiveUsage,
};
use redb::{ReadableTable, WriteTransaction};

#[derive(Clone, Copy)]
pub(crate) struct PoolLimit {
    pub(crate) key: &'static [u8],
    pub(crate) usage: schema::BytesTable,
    pub(crate) pool: MailboxPool,
    pub(crate) rows: u32,
    pub(crate) bytes: u64,
}

pub(crate) const RECEIVE: PoolLimit = PoolLimit {
    key: b"global",
    usage: schema::MAILBOX_RECEIVE_USAGE,
    pool: MailboxPool::Metadata,
    rows: 65536,
    bytes: 16 * 1024 * 1024,
};
pub(crate) const RECEIPTS: PoolLimit = PoolLimit {
    key: b"global",
    usage: schema::MAILBOX_RECEIPT_USAGE,
    pool: MailboxPool::Receipts,
    rows: RECEIVE.rows,
    bytes: 16 * 1024 * 1024,
};
pub(crate) const QUARANTINE: PoolLimit = PoolLimit {
    key: b"contact",
    usage: schema::MAILBOX_QUARANTINE_USAGE,
    pool: MailboxPool::Quarantine,
    rows: 1024,
    bytes: 64 * 1024 * 1024,
};
pub(crate) const CONTROLS: PoolLimit = PoolLimit {
    key: b"controls",
    ..QUARANTINE
};
pub(crate) const FETCH_EVIDENCE: PoolLimit = PoolLimit {
    key: b"fetch",
    ..QUARANTINE
};

pub(crate) fn charge(
    tx: &WriteTransaction,
    limit: PoolLimit,
    key_bytes: usize,
    old: Option<usize>,
    new: Option<usize>,
) -> MailboxResult<()> {
    charge_many(tx, &[(limit, limit.key.to_vec())], key_bytes, old, new)
}

pub(crate) fn can_add(
    tx: &WriteTransaction,
    limit: PoolLimit,
    rows: u32,
    bytes: u64,
) -> MailboxResult<bool> {
    let table = tx.open_table(limit.usage)?;
    let usage = table
        .get(limit.key)?
        .map(|raw| decode_canonical_body::<ClientReceiveUsage>(raw.value()))
        .transpose()?
        .unwrap_or(ClientReceiveUsage {
            rows: 0,
            bytes: 0,
            ext: Default::default(),
        });
    Ok(usage
        .rows
        .checked_add(rows)
        .is_some_and(|n| n <= limit.rows)
        && usage
            .bytes
            .checked_add(bytes)
            .is_some_and(|n| n <= limit.bytes))
}

// All scopes are validated before the first counter write. A caller may safely
// turn a capacity refusal into a durable REJECTED ACK in the same transaction.
pub(crate) fn charge_many(
    tx: &WriteTransaction,
    scopes: &[(PoolLimit, Vec<u8>)],
    key_bytes: usize,
    old: Option<usize>,
    new: Option<usize>,
) -> MailboxResult<()> {
    let mut pending = Vec::new();
    for (limit, key) in scopes {
        pending.push((*limit, key, updated(tx, *limit, key, key_bytes, old, new)?));
    }
    for (limit, key, encoded) in pending {
        let mut table = tx.open_table(limit.usage)?;
        match encoded {
            Some(encoded) => {
                table.insert(key.as_slice(), encoded.as_slice())?;
            }
            None => {
                table.remove(key.as_slice())?;
            }
        }
    }
    Ok(())
}
fn updated(
    tx: &WriteTransaction,
    limit: PoolLimit,
    key: &[u8],
    key_bytes: usize,
    old: Option<usize>,
    new: Option<usize>,
) -> MailboxResult<Option<Vec<u8>>> {
    let table = tx.open_table(limit.usage)?;
    let previous = table
        .get(key)?
        .map(|row| decode_canonical_body::<ClientReceiveUsage>(row.value()))
        .transpose()?;
    let mut usage = previous.unwrap_or(ClientReceiveUsage {
        rows: 0,
        bytes: 0,
        ext: Default::default(),
    });
    let old_bytes = size(key_bytes, old)?;
    let new_bytes = size(key_bytes, new)?;
    usage.rows = usage
        .rows
        .checked_sub(u32::from(old.is_some()))
        .and_then(|n| n.checked_add(u32::from(new.is_some())))
        .ok_or(MailboxError::Integrity("receive pool row count"))?;
    usage.bytes = usage
        .bytes
        .checked_sub(old_bytes)
        .and_then(|n| n.checked_add(new_bytes))
        .ok_or(MailboxError::Integrity("receive pool byte count"))?;
    if (new_bytes > old_bytes || (old.is_none() && new.is_some()))
        && (usage.rows > limit.rows || usage.bytes > limit.bytes)
    {
        return Err(MailboxError::Capacity(limit.pool));
    }
    Ok(if usage.rows == 0 && usage.bytes == 0 {
        None
    } else {
        Some(encode_canonical_body(&usage)?)
    })
}
fn size(key: usize, value: Option<usize>) -> MailboxResult<u64> {
    value
        .map(|len| {
            key.checked_add(len)
                .and_then(|bytes| u64::try_from(bytes).ok())
                .ok_or(MailboxError::Integrity("receive row size"))
        })
        .transpose()
        .map(|n| n.unwrap_or(0))
}

pub(crate) fn prefix_end(prefix: &[u8]) -> Vec<u8> {
    let mut end = prefix.to_vec();
    end.extend_from_slice(&[255; 96]);
    end
}
