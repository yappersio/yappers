//! Purge only the peer's blocked-time pending changes, keeping both indexes paired.
use super::*;

pub(in crate::message_archive) fn remove_blocked_pending_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    intervals: &[hub_viewbase::BlockInterval],
) -> Result<(), MessageArchiveStoreError> {
    let mut table = write.open_table(schema::MESSAGE_ARCHIVE_PENDING)?;
    let rows = conversation_rows_by_order(&table, account, peer, None)?;
    for row in rows.rows {
        let at = match &row.pending {
            PendingChange::Reaction(r) => r.reacted_at_ms,
            PendingChange::Poll(p) => p.signed_at_ms(),
            PendingChange::Edit(e) => e.edit.edited_at_ms,
            PendingChange::Delete(d) => d.deleted_at_ms,
        };
        if row.pending.author_account_id() == peer
            && intervals
                .iter()
                .any(|i| crate::account_blocks::interval_covers(i, at))
        {
            table.remove(row.target_key.as_slice())?;
            table.remove(row.order_key.as_slice())?;
        }
    }
    Ok(())
}
