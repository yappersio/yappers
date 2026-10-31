//! Private frozen send state uses the existing charged control pool and advances only on clean sessions.
use super::*;
use crate::mailbox::control::persistence;
use hub_core::{
    codec::CanonicalBytes,
    mailbox::{storage_types::client_sync::ClientSyncSource, sync_types::MailboxSyncState},
};
use hub_crypto::EntropySource;

impl MailboxRepository<'_> {
    /// Loads the exact captured state; unknown semantics stay retained and cannot become fresh setup.
    pub fn sync_source(
        &self,
        account: AccountId,
        peer: DeviceId,
    ) -> MailboxResult<Option<ClientSyncSource>> {
        let read = self.store.database().begin_read()?;
        let row = read
            .open_table(schema::MAILBOX_CONTROL)?
            .get(source_key(account, peer).as_slice())?
            .map(|value| decode_canonical_body::<ClientSyncSource>(value.value()))
            .transpose()?;
        check_identity(row, account, peer)
    }
    /// Captures once despite newer local publications. A changed chunk size restarts only framing.
    pub fn capture_sync_source(
        &self,
        account: AccountId,
        peer: DeviceId,
        state: MailboxSyncState,
        page_bytes: u32,
        entropy: &mut impl EntropySource,
    ) -> MailboxResult<ClientSyncSource> {
        if state.account != account || page_bytes == 0 || page_bytes > 240000 {
            return Err(MailboxError::InvalidInput("sync source binding"));
        }
        let db = self.store.database();
        let tx = crate::durable_write(&db)?;
        let key = source_key(account, peer);
        let old = tx
            .open_table(schema::MAILBOX_CONTROL)?
            .get(key.as_slice())?
            .map(|value| decode_canonical_body::<ClientSyncSource>(value.value()))
            .transpose()?;
        let old = check_identity(old, account, peer)?;
        let mut row = if let Some(row) = old {
            row
        } else {
            let prefix = [b"sync-source/".as_slice(), account.as_bytes()].concat();
            let count = tx
                .open_table(schema::MAILBOX_CONTROL)?
                .range(prefix.as_slice()..)?
                .take(33)
                .map(|entry| entry.map(|(key, _)| key.value().starts_with(&prefix)))
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .take_while(|same| *same)
                .count();
            if count >= 32 {
                return Err(MailboxError::Capacity(MailboxPool::Control));
            }
            let bytes = CanonicalBytes::from_value(&state)?;
            let mut state_id = [0; 32];
            entropy.fill(&mut state_id)?;
            ClientSyncSource {
                account,
                peer,
                state_id,
                digest: *blake3::hash(bytes.as_bytes()).as_bytes(),
                page_bytes,
                next_page: 0,
                state: bytes,
                ext: Default::default(),
            }
        };
        if row.page_bytes != page_bytes {
            entropy.fill(&mut row.state_id)?;
            row.page_bytes = page_bytes;
            row.next_page = 0;
        }
        persistence::put(
            &tx,
            schema::MAILBOX_CONTROL,
            &key,
            &encode_canonical_body(&row)?,
        )?;
        tx.commit()?;
        Ok(row)
    }
    /// Only a clean final session close advances the contiguous cursor or releases the captured body.
    /// Failed/cancelled sessions resend from the same position without guessing remote installation.
    pub fn finish_sync_source(
        &self,
        account: AccountId,
        peer: DeviceId,
        state_id: [u8; 32],
        start: u32,
        sent: u32,
    ) -> MailboxResult<()> {
        if sent == 0 {
            return Ok(());
        }
        let db = self.store.database();
        let tx = crate::durable_write(&db)?;
        let key = source_key(account, peer);
        let row = tx
            .open_table(schema::MAILBOX_CONTROL)?
            .get(key.as_slice())?
            .map(|value| decode_canonical_body::<ClientSyncSource>(value.value()))
            .transpose()?;
        let Some(mut row) = check_identity(row, account, peer)? else {
            return Ok(());
        };
        if row.state_id != state_id || row.next_page != start {
            return Ok(());
        }
        let count = row.state.as_bytes().len().div_ceil(row.page_bytes as usize) as u32;
        let next = start
            .checked_add(sent)
            .filter(|next| *next <= count)
            .ok_or(MailboxError::InvalidInput("sync source completion"))?;
        if next == count {
            persistence::remove(&tx, schema::MAILBOX_CONTROL, &key)?;
        } else {
            row.next_page = next;
            persistence::put(
                &tx,
                schema::MAILBOX_CONTROL,
                &key,
                &encode_canonical_body(&row)?,
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}
fn source_key(account: AccountId, peer: DeviceId) -> Vec<u8> {
    [
        b"sync-source/".as_slice(),
        account.as_bytes(),
        peer.as_bytes(),
    ]
    .concat()
}
fn check_identity(
    row: Option<ClientSyncSource>,
    account: AccountId,
    peer: DeviceId,
) -> MailboxResult<Option<ClientSyncSource>> {
    if row
        .as_ref()
        .is_some_and(|row| row.account != account || row.peer != peer || row.page_bytes == 0)
    {
        return Err(MailboxError::Integrity("sync source identity"));
    }
    Ok(row)
}

pub(in crate::mailbox) fn release_revoked_in_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
    authority: &hub_viewbase::ValidatedMailboxAuthority,
) -> MailboxResult<()> {
    let mut revoked = authority
        .revocation_floors()
        .collect::<std::collections::BTreeMap<_, _>>();
    if revoked.is_empty() {
        return Ok(());
    }
    // New authorizations, including pending ones, still need the existing sync transfer.
    for operation in authority.operations() {
        if operation.unsigned.id_body.action_kind != hub_core::wire::GovernanceActionKind::AUTHORIZE
        {
            continue;
        }
        let payload: hub_core::governance::DeviceAuthorizedPayload =
            decode_canonical_body(operation.unsigned.id_body.action_payload.as_slice())?;
        if revoked
            .get(&payload.device_id)
            .is_some_and(|floor| payload.device_generation > *floor)
        {
            revoked.remove(&payload.device_id);
        }
    }
    let prefix = [b"sync-source/".as_slice(), account.as_bytes()].concat();
    let table = tx.open_table(schema::MAILBOX_CONTROL)?;
    let mut released = Vec::new();
    for entry in table.range(prefix.as_slice()..)?.take(32) {
        let (key, _) = entry?;
        let Some(suffix) = key.value().strip_prefix(prefix.as_slice()) else {
            break;
        };
        let Ok(peer) = <[u8; 32]>::try_from(suffix) else {
            continue;
        };
        if revoked.contains_key(&DeviceId::from_bytes(peer)) {
            released.push(key.value().to_vec());
        }
    }
    drop(table);
    for key in released {
        persistence::remove(tx, schema::MAILBOX_CONTROL, &key)?;
    }
    Ok(())
}
