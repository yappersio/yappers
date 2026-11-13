//! Copies a store may list again that this device answers without another body GET.
//!
//! - A2: a confirmed REJECTED or NOT_ADDRESSED ACK frees its row (MC-2). A store that lists the
//!   copy again, out of fault or malice, finds a tombstone instead: the ACK is queued again
//!   from it, with no GET, for [`SKIP_LIFETIME_MS`].
//! - B1: a copy refused because the quarantine pool other friends share is full is deferred:
//!   it is not fetched again until the pool has room, or for at most [`SKIP_LIFETIME_MS`].
//!
//! Each store's skips are bounded by its own scope ([`STORE_SKIPS`]), never by the
//! device-wide receive pool. A full scope first drops its expired skips, then keeps no new one:
//! the copy is only fetched again, as before.

use super::super::{MailboxError, MailboxResult, schema};
use super::{ack_key, storage};
use hub_core::{
    ids::AccountId,
    mailbox::{
        ids::{CopyId, StoreId},
        inbox::AckDisposition,
    },
};
use redb::{ReadableTable, WriteTransaction};

/// How long a skip answers a relisted copy.
pub(crate) const SKIP_LIFETIME_MS: u64 = 24 * 60 * 60 * 1000;
/// One store's skips, apart from every other store's and from the device-wide pool.
const STORE_SKIPS: storage::PoolLimit = storage::PoolLimit {
    key: b"skip",
    rows: 1024,
    bytes: 1024 * 160,
    ..storage::RECEIVE
};
const TOMBSTONE: u8 = 1;
const DEFERRED: u8 = 2;
/// kind(1) ++ disposition(2) ++ identity(32) ++ not_after(8) ++ created_at(8).
const VALUE_BYTES: usize = 51;

/// What a skip says of a listed copy.
pub(crate) enum Skip {
    /// Queue this ACK again without a GET.
    Tombstone {
        disposition: AckDisposition,
        identity: [u8; 32],
        not_after: u64,
    },
    /// Do not fetch it yet.
    Deferred,
}

fn scope(account: AccountId, store: StoreId) -> Vec<u8> {
    [b"skip/".as_slice(), account.as_bytes(), store.as_bytes()].concat()
}

/// Records that a confirmed REJECTED or NOT_ADDRESSED ACK of `id` freed its row (A2).
pub(crate) fn tombstone(
    tx: &WriteTransaction,
    account: AccountId,
    store: StoreId,
    id: CopyId,
    disposition: AckDisposition,
    identity: [u8; 32],
    not_after: u64,
) -> MailboxResult<()> {
    put(
        tx,
        account,
        store,
        id,
        TOMBSTONE,
        disposition,
        identity,
        not_after,
    )
}

/// Records that `id` waits for room in the shared quarantine pool (B1).
pub(crate) fn defer(
    tx: &WriteTransaction,
    account: AccountId,
    store: StoreId,
    id: CopyId,
) -> MailboxResult<()> {
    put(
        tx,
        account,
        store,
        id,
        DEFERRED,
        AckDisposition::STORED,
        [0; 32],
        0,
    )
}

#[allow(clippy::too_many_arguments)]
fn put(
    tx: &WriteTransaction,
    account: AccountId,
    store: StoreId,
    id: CopyId,
    kind: u8,
    disposition: AckDisposition,
    identity: [u8; 32],
    not_after: u64,
) -> MailboxResult<()> {
    let key = ack_key(account, store, id);
    let now = hub_core::time::unix_now_ms_saturating();
    let mut value = [0_u8; VALUE_BYTES];
    value[0] = kind;
    value[1..3].copy_from_slice(&disposition.code().to_be_bytes());
    value[3..35].copy_from_slice(&identity);
    value[35..43].copy_from_slice(&not_after.to_be_bytes());
    value[43..51].copy_from_slice(&now.to_be_bytes());
    let old = tx
        .open_table(schema::MAILBOX_RECEIVE_SKIPS)?
        .get(key.as_slice())?
        .map(|raw| raw.value().len());
    let scopes = [(STORE_SKIPS, scope(account, store))];
    let charge = |tx: &WriteTransaction| {
        storage::charge_many(tx, &scopes, key.len(), old, Some(VALUE_BYTES))
    };
    match charge(tx) {
        Ok(()) => {}
        Err(MailboxError::Capacity(_)) => {
            drop_expired(tx, account, store, now)?;
            match charge(tx) {
                Ok(()) => {}
                // A full scope keeps no new skip; the copy is only fetched again.
                Err(MailboxError::Capacity(_)) => return Ok(()),
                Err(error) => return Err(error),
            }
        }
        Err(error) => return Err(error),
    }
    tx.open_table(schema::MAILBOX_RECEIVE_SKIPS)?
        .insert(key.as_slice(), value.as_slice())?;
    Ok(())
}

/// What the skip of a listed `id` says, if it holds one: a deferral the shared quarantine pool
/// now has room for, or any skip past its lifetime, is dropped and reads as none.
pub(crate) fn take(
    tx: &WriteTransaction,
    account: AccountId,
    store: StoreId,
    id: CopyId,
) -> MailboxResult<Option<Skip>> {
    let key = ack_key(account, store, id);
    let Some(value) = tx
        .open_table(schema::MAILBOX_RECEIVE_SKIPS)?
        .get(key.as_slice())?
        .map(|raw| raw.value().to_vec())
    else {
        return Ok(None);
    };
    let now = hub_core::time::unix_now_ms_saturating();
    let skip = decode(&value)
        .filter(|(created_at, _)| now.saturating_sub(*created_at) < SKIP_LIFETIME_MS)
        .map(|(_, skip)| skip);
    let skip = match skip {
        Some(Skip::Deferred) if quarantine_has_room(tx)? => None,
        other => other,
    };
    if skip.is_none() {
        remove(tx, account, store, &key, value.len())?;
    }
    Ok(skip)
}

fn quarantine_has_room(tx: &WriteTransaction) -> MailboxResult<bool> {
    storage::can_add(tx, storage::QUARANTINE, 1, 0)
}

fn decode(value: &[u8]) -> Option<(u64, Skip)> {
    let value: &[u8; VALUE_BYTES] = value.try_into().ok()?;
    let created_at = u64::from_be_bytes(value[43..51].try_into().ok()?);
    let skip = match value[0] {
        TOMBSTONE => Skip::Tombstone {
            disposition: AckDisposition::from_code(u16::from_be_bytes(
                value[1..3].try_into().ok()?,
            ))?,
            identity: value[3..35].try_into().ok()?,
            not_after: u64::from_be_bytes(value[35..43].try_into().ok()?),
        },
        DEFERRED => Skip::Deferred,
        _ => return None,
    };
    Some((created_at, skip))
}

fn remove(
    tx: &WriteTransaction,
    account: AccountId,
    store: StoreId,
    key: &[u8],
    value_len: usize,
) -> MailboxResult<()> {
    tx.open_table(schema::MAILBOX_RECEIVE_SKIPS)?.remove(key)?;
    storage::charge_many(
        tx,
        &[(STORE_SKIPS, scope(account, store))],
        key.len(),
        Some(value_len),
        None,
    )
}

/// Drops `store`'s skips past their lifetime, at most one scope's worth.
fn drop_expired(
    tx: &WriteTransaction,
    account: AccountId,
    store: StoreId,
    now: u64,
) -> MailboxResult<()> {
    let prefix = [account.as_bytes().as_slice(), store.as_bytes()].concat();
    let end = storage::prefix_end(&prefix);
    let expired = tx
        .open_table(schema::MAILBOX_RECEIVE_SKIPS)?
        .range(prefix.as_slice()..end.as_slice())?
        .filter_map(Result::ok)
        .filter(|(key, value)| {
            key.value().starts_with(&prefix)
                && decode(value.value()).is_none_or(|(created_at, _)| {
                    now.saturating_sub(created_at) >= SKIP_LIFETIME_MS
                })
        })
        .map(|(key, value)| (key.value().to_vec(), value.value().len()))
        .take(STORE_SKIPS.rows as usize)
        .collect::<Vec<_>>();
    for (key, value_len) in expired {
        remove(tx, account, store, &key, value_len)?;
    }
    Ok(())
}
