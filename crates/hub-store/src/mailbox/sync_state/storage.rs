//! Point-read quota and transfer counters keep page staging linear, including out-of-order delivery.
use super::*;
use hub_core::mailbox::storage_types::client_control::ClientControlUsage;
use redb::ReadableTableMetadata;
const USAGE: &[u8] = b"usage";

pub(super) fn put(tx: &redb::WriteTransaction, key: &[u8], bytes: &[u8]) -> MailboxResult<()> {
    if tx.open_table(schema::MAILBOX_SYNC)?.len()? > MAX_ROWS as u64 + 1 {
        return Err(MailboxError::Capacity(MailboxPool::Control));
    }
    let old = replace(tx, key, Some(bytes))?;
    transfer(tx, key, old, Some(bytes.len()))
}
pub(in crate::mailbox) fn remove(tx: &redb::WriteTransaction, key: &[u8]) -> MailboxResult<()> {
    let old = replace(tx, key, None)?;
    transfer(tx, key, old, None)
}
fn usage(tx: &redb::WriteTransaction, key: &[u8]) -> MailboxResult<ClientControlUsage> {
    Ok(tx
        .open_table(schema::MAILBOX_SYNC)?
        .get(key)?
        .map(|value| decode_canonical_body(value.value()))
        .transpose()?
        .unwrap_or(ClientControlUsage {
            rows: 0,
            bytes: 0,
            ext: Default::default(),
        }))
}
fn change(
    mut usage: ClientControlUsage,
    key_len: usize,
    old: Option<usize>,
    new: Option<usize>,
) -> MailboxResult<ClientControlUsage> {
    let size = |len: Option<usize>| {
        len.map_or(Some(0), |len| {
            len.checked_add(key_len)
                .and_then(|len| u64::try_from(len).ok())
        })
        .ok_or(MailboxError::Integrity("sync byte length"))
    };
    usage.rows = usage
        .rows
        .checked_sub(u32::from(old.is_some()))
        .and_then(|rows| rows.checked_add(u32::from(new.is_some())))
        .ok_or(MailboxError::Integrity("sync row accounting"))?;
    let before = size(old)?;
    let after = size(new)?;
    usage.bytes = usage
        .bytes
        .checked_sub(before)
        .and_then(|bytes| bytes.checked_add(after))
        .ok_or(MailboxError::Integrity("sync byte accounting"))?;
    Ok(usage)
}
fn replace(
    tx: &redb::WriteTransaction,
    key: &[u8],
    bytes: Option<&[u8]>,
) -> MailboxResult<Option<usize>> {
    let old = tx
        .open_table(schema::MAILBOX_SYNC)?
        .get(key)?
        .map(|value| value.value().len());
    if old.is_none() && bytes.is_none() {
        return Ok(None);
    }
    let next = change(usage(tx, USAGE)?, key.len(), old, bytes.map(<[u8]>::len))?;
    if bytes.is_some_and(|bytes| old.is_none_or(|old| bytes.len() > old))
        && (next.rows as usize > MAX_ROWS
            || next.bytes > MAX_BYTES as u64
            || old.is_none() && tx.open_table(schema::MAILBOX_SYNC)?.len()? >= MAX_ROWS as u64 + 1)
    {
        return Err(MailboxError::Capacity(MailboxPool::Control));
    }
    let mut table = tx.open_table(schema::MAILBOX_SYNC)?;
    table.insert(USAGE, encode_canonical_body(&next)?.as_slice())?;
    if let Some(bytes) = bytes {
        table.insert(key, bytes)?;
    } else {
        table.remove(key)?;
    }
    Ok(old)
}
fn count_key(key: &[u8]) -> Option<Vec<u8>> {
    let suffix = key.strip_prefix(b"page/")?;
    if suffix.len() != 100 {
        return None;
    }
    Some([b"transfer-count/".as_slice(), suffix.get(..96)?].concat())
}
fn transfer(
    tx: &redb::WriteTransaction,
    key: &[u8],
    old: Option<usize>,
    new: Option<usize>,
) -> MailboxResult<()> {
    let Some(key) = count_key(key) else {
        return Ok(());
    };
    if old.is_none() && new.is_none() {
        return Ok(());
    }
    let next = change(usage(tx, &key)?, 0, old, new)?;
    if next.rows == 0 {
        replace(tx, &key, None)?;
    } else {
        replace(tx, &key, Some(&encode_canonical_body(&next)?))?;
    }
    Ok(())
}
pub(super) fn transfer_complete(
    tx: &redb::WriteTransaction,
    account: AccountId,
    peer: DeviceId,
    page: &MailboxStatePage,
) -> MailboxResult<bool> {
    let key = [
        page_prefix(account, peer, page.state_id),
        page.index.to_be_bytes().to_vec(),
    ]
    .concat();
    let key = count_key(&key).ok_or(MailboxError::Integrity("sync transfer key"))?;
    Ok(usage(tx, &key)?.rows == page.count)
}
