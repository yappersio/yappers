//! Exact bounded control accounting is shared by authority, tickets and restore state.

use super::*;
use hub_core::mailbox::storage_types::client_control::ClientControlUsage;

/// bound: live -- bounded by live state; rows of finished or removed items are deleted.
const MAX_CONTROL_BYTES: u64 = 128 * 1024 * 1024;
/// bound: live -- the control rows held now (authority, tickets, restore state), counted with
/// [`MAX_CONTROL_BYTES`]; rows of finished or removed items are deleted.
pub(in crate::mailbox) const MAX_CONTROL_ROWS: u32 = 400_000;

pub(in crate::mailbox) fn put(
    tx: &redb::WriteTransaction,
    table: schema::BytesTable,
    key: &[u8],
    bytes: &[u8],
) -> MailboxResult<()> {
    let old = tx.open_table(table)?.get(key)?.map(|v| v.value().len());
    charge(tx, key.len(), old, Some(bytes.len()))?;
    tx.open_table(table)?.insert(key, bytes)?;
    Ok(())
}
pub(in crate::mailbox) fn remove(
    tx: &redb::WriteTransaction,
    definition: schema::BytesTable,
    key: &[u8],
) -> MailboxResult<()> {
    let previous = {
        let table = tx.open_table(definition)?;
        table.get(key)?.map(|v| v.value().len())
    };
    if let Some(size) = previous {
        charge(tx, key.len(), Some(size), None)?;
        tx.open_table(definition)?.remove(key)?;
    }
    Ok(())
}
fn charge(
    tx: &redb::WriteTransaction,
    key: usize,
    old: Option<usize>,
    new: Option<usize>,
) -> MailboxResult<()> {
    let mut table = tx.open_table(schema::MAILBOX_CONTROL)?;
    let mut usage = table
        .get(b"usage".as_slice())?
        .map(|v| decode_canonical_body::<ClientControlUsage>(v.value()))
        .transpose()?
        .unwrap_or(ClientControlUsage {
            rows: 0,
            bytes: 0,
            ext: Default::default(),
        });
    let size = |value: Option<usize>| {
        value
            .map(|n| {
                n.checked_add(key)
                    .and_then(|n| u64::try_from(n).ok())
                    .ok_or(MailboxError::Capacity(MailboxPool::Control))
            })
            .transpose()
            .map(|v| v.unwrap_or(0))
    };
    let before = size(old)?;
    let after = size(new)?;
    usage.rows = usage
        .rows
        .checked_sub(u32::from(old.is_some()))
        .and_then(|n| n.checked_add(u32::from(new.is_some())))
        .ok_or(MailboxError::Integrity("control row count"))?;
    usage.bytes = usage
        .bytes
        .checked_sub(before)
        .and_then(|n| n.checked_add(after))
        .ok_or(MailboxError::Integrity("control byte count"))?;
    if (after > before || (old.is_none() && new.is_some()))
        && (usage.bytes > MAX_CONTROL_BYTES || usage.rows > MAX_CONTROL_ROWS)
    {
        return Err(MailboxError::Capacity(MailboxPool::Control));
    }
    table.insert(
        b"usage".as_slice(),
        encode_canonical_body(&usage)?.as_slice(),
    )?;
    Ok(())
}
