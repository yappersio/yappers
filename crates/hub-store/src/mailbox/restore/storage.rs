//! Separate bounded encrypted staging does not borrow current control-image capacity.
use super::*;
use hub_core::mailbox::storage_types::client_control::ClientControlUsage;
/// bound: live -- pages of restore jobs in flight; undecodable job rows are deleted with their
/// pages (R12).
const MAX_BYTES: u64 = 129 * 1024 * 1024;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub(in crate::mailbox) const MAX_ROWS: u32 = 4096;
pub(super) fn put(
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
    table: schema::BytesTable,
    key: &[u8],
) -> MailboxResult<()> {
    let old = tx.open_table(table)?.get(key)?.map(|v| v.value().len());
    if let Some(old) = old {
        charge(tx, key.len(), Some(old), None)?;
        tx.open_table(table)?.remove(key)?;
    }
    Ok(())
}
fn charge(
    tx: &redb::WriteTransaction,
    key: usize,
    old: Option<usize>,
    new: Option<usize>,
) -> MailboxResult<()> {
    let mut rows = tx.open_table(schema::MAILBOX_RESTORE_JOBS)?;
    let mut usage = rows
        .get(b"usage".as_slice())?
        .map(|v| decode_canonical_body::<ClientControlUsage>(v.value()))
        .transpose()?
        .unwrap_or(ClientControlUsage {
            rows: 0,
            bytes: 0,
            ext: Default::default(),
        });
    let size = |v: Option<usize>| {
        v.map(|v| u64::try_from(key + v).map_err(|_| MailboxError::Capacity(MailboxPool::Control)))
            .transpose()
            .map(|v| v.unwrap_or(0))
    };
    let old_size = size(old)?;
    let new_size = size(new)?;
    usage.rows = usage
        .rows
        .checked_sub(u32::from(old.is_some()))
        .and_then(|n| n.checked_add(u32::from(new.is_some())))
        .ok_or(MailboxError::Integrity("record staging rows"))?;
    usage.bytes = usage
        .bytes
        .checked_sub(old_size)
        .and_then(|n| n.checked_add(new_size))
        .ok_or(MailboxError::Integrity("record staging bytes"))?;
    if new_size > old_size && (usage.rows > MAX_ROWS || usage.bytes > MAX_BYTES) {
        return Err(MailboxError::Capacity(MailboxPool::Control));
    }
    rows.insert(
        b"usage".as_slice(),
        encode_canonical_body(&usage)?.as_slice(),
    )?;
    Ok(())
}
