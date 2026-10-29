//! A complete receive can resume after local pins arrive, independently of the sender's next snapshot.
use super::*;
impl MailboxRepository<'_> {
    /// Returns at most one exact complete staged state for this authenticated sibling.
    /// This reads no partial state as authority and does not discard unsupported bytes.
    pub fn retained_sync_state(
        &self,
        account: AccountId,
        peer: DeviceId,
    ) -> MailboxResult<Option<(MailboxStatePage, Vec<u8>)>> {
        let read = self.store.database().begin_read()?;
        let row = read
            .open_table(schema::MAILBOX_SYNC)?
            .get(progress_key(account, peer).as_slice())?
            .map(|value| decode_canonical_body::<ClientSyncProgress>(value.value()))
            .transpose()?;
        let Some(row) = row else {
            return Ok(None);
        };
        if row.account != account || row.peer != peer {
            return Err(MailboxError::Integrity("sync completion identity"));
        }
        let Some(state_id) = row.ext.completed_transfer else {
            return Ok(None);
        };
        let prefix = page_prefix(account, peer, state_id);
        let table = read.open_table(schema::MAILBOX_SYNC)?;
        let Some(entry) = table.range(prefix.as_slice()..)?.next().transpose()? else {
            return Ok(None);
        };
        if !entry.0.value().starts_with(&prefix) {
            return Ok(None);
        }
        let page: MailboxStatePage = decode_canonical_body(entry.1.value())?;
        if row.installed_state == page.digest
            || (row.unsupported_state == page.digest && row.format_level == hub_core::FORMAT_LEVEL)
        {
            return Ok(None);
        }
        drop(table);
        drop(read);
        Ok(self
            .assembled_sync_state(account, peer, &page)?
            .map(|bytes| (page, bytes)))
    }
}

/// Rechunking the same authenticated bytes supersedes its incomplete layout, never its policy.
pub(super) fn discard_superseded_layout(
    tx: &redb::WriteTransaction,
    account: AccountId,
    peer: DeviceId,
    page: &MailboxStatePage,
) -> MailboxResult<()> {
    if page.index != 0 {
        return Ok(());
    }
    let prefix = [b"page/".as_slice(), account.as_bytes(), peer.as_bytes()].concat();
    let table = tx.open_table(schema::MAILBOX_SYNC)?;
    let mut remove = Vec::new();
    for entry in table.range(prefix.as_slice()..)?.take(MAX_ROWS + 1) {
        let (key, value) = entry?;
        if !key.value().starts_with(&prefix) {
            break;
        }
        let old: MailboxStatePage = match decode_canonical_body(value.value()) {
            Ok(old) => old,
            Err(hub_core::codec::CanonicalWireError::Unknown(_)) => continue,
            Err(error) => return Err(error.into()),
        };
        if old.digest == page.digest && old.state_id != page.state_id {
            remove.push(key.value().to_vec());
        }
    }
    drop(table);
    for key in remove {
        tx.open_table(schema::MAILBOX_SYNC)?
            .remove(key.as_slice())?;
    }
    Ok(())
}
