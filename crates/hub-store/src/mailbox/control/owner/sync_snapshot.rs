//! One immutable database read constructs current own-account sync/publication material.
//! Large grant ledgers are assembled only for explicit foreground transfer; wake
//! readers keep their existing point lookups. No write or network effect occurs.

use super::*;
use hub_core::{
    codec::CanonicalBody,
    mailbox::{
        grants::{GrantUpdate, MAX_GRANT_DECISIONS},
        ticket::DeviceCertificate,
    },
};

#[cfg(test)]
mod tests;

impl MailboxRepository<'_> {
    /// Reads one coherent current state for an authenticated own-account transfer.
    ///
    /// This includes exact inactive/retired grant decisions and currently retained
    /// secrets. Revoked local tickets grant no forwarding permission. Unsupported
    /// parent/roster/certificate semantics fail locally without changing any rows.
    /// Incomparable discovery components return PendingAuthority until their root
    /// binding is available; this never disables existing delivery or live sync.
    /// The caller must run this bounded foreground work outside an async executor.
    pub fn current_sync_state(
        &self,
        account: AccountId,
    ) -> MailboxResult<Option<MailboxSyncState>> {
        let database = self.store.database();
        let read = database.begin_read()?;
        read_current(&read, account)
    }
}

fn read_current(
    read: &redb::ReadTransaction,
    account: AccountId,
) -> MailboxResult<Option<MailboxSyncState>> {
    let control = read.open_table(schema::MAILBOX_CONTROL)?;
    let Some(owner) = control
        .get(owner_key(account).as_slice())?
        .map(|v| decode_canonical_body::<ClientControlRow>(v.value()))
        .transpose()?
    else {
        return Ok(None);
    };
    if owner.account != account {
        return Err(MailboxError::Integrity("sync owner identity"));
    }
    if !owner.discovery_ready {
        return Err(MailboxError::PendingAuthority);
    }
    let key = super::sync_header::key(account);
    let mut state = control
        .get(key.as_slice())?
        .map(|v| super::sync_header::decode(account, v.value()))
        .transpose()?
        .ok_or(MailboxError::Integrity("missing current sync envelope"))?;
    state.publisher_revision = owner.publisher_revision;
    state.mrs = owner.mrs;
    state.epoch = owner.epoch;
    state.authority_epoch = owner.authority_epoch;
    state.ext.key_epoch = owner.ext.key_epoch;
    state.request_epoch = owner.request_epoch;
    state.own_authority = owner.own_authority;
    state.root_bootstrap = owner.root_bootstrap;
    state.retained = bounded(scan(
        read,
        schema::MAILBOX_RETAINED_SECRETS,
        account.as_bytes(),
        4,
        4096,
        ClientRetainedSecretRow::MAX_BODY_BYTES,
        |key, bytes| {
            let row = decode_canonical_body::<ClientRetainedSecretRow>(bytes)?;
            let secret = row.secret.decode()?;
            if row.account != account || secret_key(account, secret.epoch) != key {
                return Err(MailboxError::Integrity("sync retained secret identity"));
            }
            Ok(row.secret)
        },
    )?)?;
    state.certificates = bounded(scan(
        read,
        schema::MAILBOX_CONTROL,
        &[b"certificate/".as_slice(), account.as_bytes()].concat(),
        32,
        32,
        DeviceCertificate::MAX_BODY_BYTES,
        |key, bytes| {
            let exact = CanonicalBytes::<DeviceCertificate, 262>::from_bytes(bytes.to_vec())?;
            let certificate = exact.decode()?;
            let expected = [
                b"certificate/".as_slice(),
                account.as_bytes(),
                certificate.device_id.as_bytes(),
            ]
            .concat();
            if expected != key {
                return Err(MailboxError::Integrity("sync certificate identity"));
            }
            Ok(exact)
        },
    )?)?;
    let stores = scan(
        read,
        schema::MAILBOX_STORE_CONTROL,
        account.as_bytes(),
        16,
        hub_core::mailbox::sync_types::MAX_OWNED_STORES,
        ClientStoreControlRow::MAX_BODY_BYTES,
        |key, bytes| {
            let row = decode_canonical_body::<ClientStoreControlRow>(bytes)?;
            let roster = row.roster.decode()?;
            if row.account != account
                || row.store != roster.store_id
                || store_key(account, row.store) != key
            {
                return Err(MailboxError::Integrity("sync roster identity"));
            }
            Ok((row.store, row.roster))
        },
    )?;
    let mut rosters = Vec::new();
    let mut grants = Vec::new();
    let ledger_table = read.open_table(schema::MAILBOX_OWN_GRANTS)?;
    for (store, roster) in stores {
        rosters.push(roster);
        let mut ledger = ledger_table
            .get(ledger_key(account, store).as_slice())?
            .map(|v| {
                if v.value().len() > 128 {
                    return Err(MailboxError::Integrity("sync ledger metadata bound"));
                }
                Ok(decode_canonical_body::<StoreGrantState>(v.value())?)
            })
            .transpose()?
            .unwrap_or(StoreGrantState {
                store_id: store,
                updates: bounded(Vec::new())?,
                ext: Default::default(),
            });
        if ledger.store_id != store || !ledger.updates.is_empty() {
            return Err(MailboxError::Integrity("sync ledger metadata identity"));
        }
        let prefix = [
            b"decision/".as_slice(),
            account.as_bytes(),
            store.as_bytes(),
        ]
        .concat();
        ledger.updates = bounded(scan(
            read,
            schema::MAILBOX_OWN_GRANTS,
            &prefix,
            18,
            MAX_GRANT_DECISIONS,
            GrantUpdate::MAX_BODY_BYTES,
            |key, bytes| {
                let exact = CanonicalBytes::<GrantUpdate, 219>::from_bytes_preserving_unknown(
                    bytes.to_vec(),
                )?;
                let (update, _) = exact.decode_preserving_unknown()?;
                if grants::decision_key(account, store, update.kind, update.id) != key {
                    return Err(MailboxError::Integrity("sync grant decision identity"));
                }
                Ok(exact)
            },
        )?)?;
        grants.push(CanonicalBytes::from_value(&ledger)?);
    }
    state.rosters = bounded(rosters)?;
    state.grants = bounded(grants)?;
    state.received = bounded(super::sync_received::read(read, account)?)?;
    // Validate all aggregate caps and uniqueness before returning secret material.
    encode_canonical_body(&state)?;
    Ok(Some(state))
}

pub(super) fn bounded<T, const N: usize>(values: Vec<T>) -> MailboxResult<BoundedVec<T, N>> {
    BoundedVec::new(values).map_err(|_| MailboxError::Capacity(MailboxPool::Control))
}

pub(super) fn scan<T>(
    read: &redb::ReadTransaction,
    table: schema::BytesTable,
    prefix: &[u8],
    suffix: usize,
    count: usize,
    max_row_bytes: usize,
    mut decode: impl FnMut(&[u8], &[u8]) -> MailboxResult<T>,
) -> MailboxResult<Vec<T>> {
    scan_kept(
        read,
        table,
        prefix,
        suffix,
        count,
        max_row_bytes,
        |key, value| decode(key, value).map(Some),
    )
}

/// Like [`scan`], but rows the decoder drops (`None`) are not kept and do not count toward
/// `count`: the bound covers live rows only, so retained history never fails the read.
pub(super) fn scan_kept<T>(
    read: &redb::ReadTransaction,
    table: schema::BytesTable,
    prefix: &[u8],
    suffix: usize,
    count: usize,
    max_row_bytes: usize,
    mut decode: impl FnMut(&[u8], &[u8]) -> MailboxResult<Option<T>>,
) -> MailboxResult<Vec<T>> {
    let table = read.open_table(table)?;
    let end = [prefix, &vec![255; suffix + 1]].concat();
    let mut values = Vec::new();
    for item in table.range(prefix..end.as_slice())? {
        let (key, value) = item?;
        if !key.value().starts_with(prefix)
            || key.value().len() != prefix.len() + suffix
            || value.value().len() > max_row_bytes
        {
            return Err(MailboxError::Integrity("sync snapshot row bound"));
        }
        let Some(kept) = decode(key.value(), value.value())? else {
            continue;
        };
        if values.len() == count {
            return Err(MailboxError::Capacity(MailboxPool::Control));
        }
        values.push(kept);
    }
    Ok(values)
}
