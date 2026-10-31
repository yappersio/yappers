//! Exact bounded staging survives session limits and restart. It grants no rights.
//! Only complete hash-checked state reaches the existing control-image validator.

use super::{MailboxError, MailboxPool, MailboxRepository, MailboxResult, schema};
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeviceId},
    mailbox::{storage_types::client_sync::ClientSyncProgress, sync_types::MailboxStatePage},
};
use redb::{ReadableDatabase, ReadableTable};

const MAX_ROWS: usize = 1024;
const MAX_BYTES: usize = 64 * 1024 * 1024 + MAX_ROWS * 256;

mod proposals;
mod retained;
mod source;
#[cfg(test)]
mod tests;

impl MailboxRepository<'_> {
    /// Retains one exact authenticated sibling page without trusting any embedded policy.
    /// Returns complete canonical bytes only after every page and the full digest match.
    /// Unsupported complete state remains staged for a later reader.
    pub fn stage_sync_page(
        &self,
        account: AccountId,
        peer: DeviceId,
        page: &MailboxStatePage,
    ) -> MailboxResult<Option<Vec<u8>>> {
        let bytes = encode_canonical_body(page)?;
        let _: MailboxStatePage = decode_canonical_body(&bytes)?;
        if page.count > MAX_ROWS as u32 {
            return Err(MailboxError::Capacity(MailboxPool::Control));
        }
        let tx = crate::durable_write(&self.store.database())?;
        let row = progress(&tx, account, peer)?;
        if row.installed_state == page.digest
            || (row.unsupported_state == page.digest && row.format_level == hub_core::FORMAT_LEVEL)
        {
            return Ok(None);
        }
        retained::discard_superseded_layout(&tx, account, peer, page)?;
        let prefix = page_prefix(account, peer, page.state_id);
        let key = [prefix.as_slice(), &page.index.to_be_bytes()].concat();
        let table = tx.open_table(schema::MAILBOX_SYNC)?;
        if let Some(old) = table.get(key.as_slice())?
            && old.value() != bytes
        {
            return Err(MailboxError::ImmutableConflict);
        }
        if let Some(first) = table.range(prefix.as_slice()..)?.next().transpose()?
            && first.0.value().starts_with(&prefix)
        {
            let previous: MailboxStatePage = decode_canonical_body(first.1.value())?;
            if !same_transfer(&previous, page) {
                return Err(MailboxError::ImmutableConflict);
            }
        }
        drop(table);
        put(&tx, &key, &bytes)?;
        let complete = assemble(&tx.open_table(schema::MAILBOX_SYNC)?, account, peer, page)?;
        if complete.is_some() {
            let mut row = progress(&tx, account, peer)?;
            row.ext.completed_transfer = Some(page.state_id);
            put(
                &tx,
                &progress_key(account, peer),
                &encode_canonical_body(&row)?,
            )?;
        }
        tx.commit()?;
        Ok(complete)
    }

    /// Records a no-effect unsupported result once per house reader, retaining all exact pages.
    pub fn retain_unsupported_sync(
        &self,
        account: AccountId,
        peer: DeviceId,
        digest: [u8; 32],
    ) -> MailboxResult<()> {
        let tx = crate::durable_write(&self.store.database())?;
        let mut row = progress(&tx, account, peer)?;
        row.unsupported_state = digest;
        row.format_level = hub_core::FORMAT_LEVEL;
        put(
            &tx,
            &progress_key(account, peer),
            &encode_canonical_body(&row)?,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Remembers a deterministic no-effect rejection at this reader level. The
    /// existing unusable-digest marker suppresses replay; exact pages remain bounded evidence.
    pub fn reject_sync_state(
        &self,
        account: AccountId,
        peer: DeviceId,
        digest: [u8; 32],
    ) -> MailboxResult<()> {
        let tx = crate::durable_write(&self.store.database())?;
        let mut row = progress(&tx, account, peer)?;
        row.unsupported_state = digest;
        row.format_level = hub_core::FORMAT_LEVEL;
        row.ext.completed_transfer = None;
        put(
            &tx,
            &progress_key(account, peer),
            &encode_canonical_body(&row)?,
        )?;
        tx.commit()?;
        Ok(())
    }

    fn assembled_sync_state(
        &self,
        account: AccountId,
        peer: DeviceId,
        head: &MailboxStatePage,
    ) -> MailboxResult<Option<Vec<u8>>> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::MAILBOX_SYNC)?;
        assemble(&table, account, peer, head)
    }

    /// Installs a verified image at the same durable authority frontier that admitted its peer.
    /// Completion and page reclamation share the image transaction; no partial image is visible.
    pub fn install_synced_control(
        &self,
        prepared: super::control::PreparedControlImage,
        authority: &crate::PeerCommitAuthority,
        peer: DeviceId,
        page: &MailboxStatePage,
    ) -> MailboxResult<()> {
        let _identity = self
            .store
            .account_backup_guard
            .lock()
            .map_err(|_| MailboxError::StateChanged)?;
        let database = self.store.database();
        if database.generation() != prepared.database_generation() {
            return Err(MailboxError::StateChanged);
        }
        let account = prepared.account();
        if prepared.state().publisher_revision != page.publisher_revision
            || blake3::hash(&encode_canonical_body(prepared.state())?).as_bytes() != &page.digest
        {
            return Err(MailboxError::InvalidInput("mailbox sync prepared identity"));
        }
        let tx = crate::durable_write(&database)?;
        if !authority.matches_in_write(&tx, account)? {
            return Err(MailboxError::StateChanged);
        }
        super::control::apply_synced_image(&tx, &prepared)?;
        let mut row = progress(&tx, account, peer)?;
        row.installed_state = page.digest;
        row.ext.completed_transfer = None;
        put(
            &tx,
            &progress_key(account, peer),
            &encode_canonical_body(&row)?,
        )?;
        let prefix = page_prefix(account, peer, page.state_id);
        let keys = tx
            .open_table(schema::MAILBOX_SYNC)?
            .range(prefix.as_slice()..)?
            .take(MAX_ROWS + 1)
            .map(|e| e.map(|(k, _)| k.value().to_vec()))
            .collect::<Result<Vec<_>, _>>()?;
        for key in keys.into_iter().take_while(|key| key.starts_with(&prefix)) {
            tx.open_table(schema::MAILBOX_SYNC)?
                .remove(key.as_slice())?;
        }
        tx.commit()?;
        Ok(())
    }
}

fn same_transfer(a: &MailboxStatePage, b: &MailboxStatePage) -> bool {
    a.state_id == b.state_id
        && a.publisher_revision == b.publisher_revision
        && a.count == b.count
        && a.total_bytes == b.total_bytes
        && a.digest == b.digest
}
fn progress_key(account: AccountId, peer: DeviceId) -> Vec<u8> {
    [b"cursor/".as_slice(), account.as_bytes(), peer.as_bytes()].concat()
}
fn page_prefix(account: AccountId, peer: DeviceId, state: [u8; 32]) -> Vec<u8> {
    [
        b"page/".as_slice(),
        account.as_bytes(),
        peer.as_bytes(),
        &state,
    ]
    .concat()
}
fn progress(
    tx: &redb::WriteTransaction,
    account: AccountId,
    peer: DeviceId,
) -> MailboxResult<ClientSyncProgress> {
    let row = tx
        .open_table(schema::MAILBOX_SYNC)?
        .get(progress_key(account, peer).as_slice())?
        .map(|v| decode_canonical_body::<ClientSyncProgress>(v.value()))
        .transpose()?;
    if row
        .as_ref()
        .is_some_and(|row| row.account != account || row.peer != peer)
    {
        return Err(MailboxError::Integrity("mailbox sync progress identity"));
    }
    Ok(row.unwrap_or(ClientSyncProgress {
        account,
        peer,
        installed_state: [0; 32],
        ext: Default::default(),
        unsupported_state: [0; 32],
        format_level: 0,
    }))
}
fn put(tx: &redb::WriteTransaction, key: &[u8], bytes: &[u8]) -> MailboxResult<()> {
    let mut table = tx.open_table(schema::MAILBOX_SYNC)?;
    let old = table.get(key)?.map(|v| v.value().len());
    let mut rows = 0;
    let mut size = 0_usize;
    // This independent pool includes progress rows and at most 1,024 bounded pages.
    for entry in table.iter()?.take(MAX_ROWS + 1) {
        let (key, value) = entry?;
        rows += 1;
        size = size
            .checked_add(key.value().len())
            .and_then(|n| n.checked_add(value.value().len()))
            .ok_or(MailboxError::Capacity(MailboxPool::Control))?;
    }
    if rows + usize::from(old.is_none()) > MAX_ROWS {
        return Err(MailboxError::Capacity(MailboxPool::Control));
    }
    let next = size
        .checked_sub(old.map_or(0, |n| n + key.len()))
        .and_then(|n| n.checked_add(bytes.len()))
        .and_then(|n| n.checked_add(key.len()))
        .ok_or(MailboxError::Capacity(MailboxPool::Control))?;
    if next > MAX_BYTES {
        return Err(MailboxError::Capacity(MailboxPool::Control));
    }
    table.insert(key, bytes)?;
    Ok(())
}

fn assemble(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account: AccountId,
    peer: DeviceId,
    head: &MailboxStatePage,
) -> MailboxResult<Option<Vec<u8>>> {
    let prefix = page_prefix(account, peer, head.state_id);
    let mut bytes = Vec::new();
    let mut index = 0;
    for entry in table.range(prefix.as_slice()..)?.take(MAX_ROWS + 1) {
        let (key, value) = entry?;
        if !key.value().starts_with(&prefix) {
            break;
        }
        let page: MailboxStatePage = decode_canonical_body(value.value())?;
        if page.index != index {
            return Ok(None);
        }
        if !same_transfer(&page, head)
            || bytes.len() + page.payload.len() > head.total_bytes as usize
        {
            return Err(MailboxError::ImmutableConflict);
        }
        bytes.extend_from_slice(page.payload.as_slice());
        index += 1;
    }
    if index != head.count {
        return Ok(None);
    }
    if bytes.len() != head.total_bytes as usize || blake3::hash(&bytes).as_bytes() != &head.digest {
        return Err(MailboxError::InvalidInput("mailbox sync state digest"));
    }
    Ok(Some(bytes))
}
