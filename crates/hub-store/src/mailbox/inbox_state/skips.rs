//! Copies a store may list again that this device answers without another body GET.
//!
//! - A2: a confirmed REJECTED or NOT_ADDRESSED ACK frees its row (MC-2). A store that lists the
//!   copy again, out of fault or malice, finds a tombstone instead: the ACK is queued again
//!   from it, with no GET, for [`SKIP_LIFETIME_MS`].
//! - B1: a copy refused because a quarantine scope other friends share is full is deferred:
//!   it is not fetched again until that exact scope has room, or for at most
//!   [`SKIP_LIFETIME_MS`]. So is a copy dated ahead of this device's clock that its own grant's
//!   or peer's share has no room for (CLK-A18): it waits at the store and is never rejected.
//!
//! Each store's tombstones and deferrals are bounded by separate scopes, never by the
//! device-wide receive pool and never by each other (MB-4). A full scope first drops its expired
//! skips, then keeps no new one: the copy is only fetched again, as before. A deferral records
//! the scope that refused it and the rows and bytes it needs, so a per-kind, peer-share or byte
//! refusal is re-checked exactly (MB-1).

use super::super::{MailboxError, MailboxRepository, MailboxResult, schema};
use super::{ack_key, storage};
use hub_core::{
    ids::AccountId,
    mailbox::{
        ids::{CopyId, GrantId, StoreId},
        inbox::AckDisposition,
    },
};
use redb::{ReadableTable, WriteTransaction};

/// How long a skip answers a relisted copy.
pub(crate) const SKIP_LIFETIME_MS: u64 = 24 * 60 * 60 * 1000;
/// One store's skips of one kind, apart from every other store's and from the device-wide pool.
const STORE_SKIPS: storage::PoolLimit = storage::PoolLimit {
    key: b"skip",
    rows: 1024,
    bytes: 1024 * 160,
    ..storage::RECEIVE
};
const TOMBSTONE: u8 = 1;
const DEFERRED: u8 = 2;
/// kind(1) ++ disposition(2) ++ identity-or-scope(32) ++ not_after(8) ++ created_at(8)
/// ++ need_rows(4) ++ need_bytes(8) ++ scope tag(1).
const VALUE_BYTES: usize = 64;

/// The exact scope a deferral waits for (MB-1, MB-2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeferredScope {
    /// The account's shared quarantine rows and bytes.
    Global,
    /// One quarantine pool kind's rows and bytes.
    Kind(u16),
    /// One peer's share of the device's receive metadata.
    ReceivePeer(AccountId),
    /// One grant's quarantine share, full of copies dated ahead of this device's clock
    /// (CLK-A18).
    QuarantineGrant(GrantId),
    /// One peer's quarantine share, full of copies dated ahead of this device's clock
    /// (CLK-A18).
    QuarantinePeer(AccountId),
}

/// What a skip says of a listed copy.
pub(crate) enum Skip {
    /// Queue this ACK again without a GET.
    Tombstone {
        disposition: AckDisposition,
        identity: [u8; 32],
        not_after: u64,
    },
    /// Do not fetch it yet.
    Deferred {
        scope: DeferredScope,
        rows: u32,
        bytes: u64,
    },
}

fn scope(kind: u8, account: AccountId, store: StoreId) -> Vec<u8> {
    [
        b"skip/".as_slice(),
        &[kind],
        b"/",
        account.as_bytes(),
        b"/",
        store.as_bytes(),
    ]
    .concat()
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
        None,
        0,
        0,
    )
}

/// Records that `id` waits for room in `scope` for `rows` rows and `bytes` bytes (B1).
pub(crate) fn defer(
    tx: &WriteTransaction,
    account: AccountId,
    store: StoreId,
    id: CopyId,
    scope: DeferredScope,
    rows: u32,
    bytes: u64,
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
        Some(scope),
        rows,
        bytes,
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
    deferred: Option<DeferredScope>,
    rows: u32,
    bytes: u64,
) -> MailboxResult<()> {
    let key = ack_key(account, store, id);
    let now = hub_core::time::unix_now_ms_saturating();
    let mut value = [0_u8; VALUE_BYTES];
    value[0] = kind;
    value[1..3].copy_from_slice(&disposition.code().to_be_bytes());
    value[3..35].copy_from_slice(&identity);
    value[35..43].copy_from_slice(&not_after.to_be_bytes());
    value[43..51].copy_from_slice(&now.to_be_bytes());
    if let Some(deferred) = deferred {
        encode_scope(&mut value, deferred);
        value[51..55].copy_from_slice(&rows.to_be_bytes());
        value[55..63].copy_from_slice(&bytes.to_be_bytes());
    }
    let scope_key = scope(kind, account, store);
    let old = tx
        .open_table(schema::MAILBOX_RECEIVE_SKIPS)?
        .get(key.as_slice())?
        .map(|raw| raw.value().len());
    let scopes = [(STORE_SKIPS, scope_key)];
    let charge = |tx: &WriteTransaction| {
        storage::charge_many(tx, &scopes, key.len(), old, Some(VALUE_BYTES))
    };
    match charge(tx) {
        Ok(()) => {}
        Err(MailboxError::Capacity(_)) => {
            drop_expired(tx, account, store, kind, now)?;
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

fn encode_scope(value: &mut [u8; VALUE_BYTES], scope: DeferredScope) {
    value[63] = match scope {
        DeferredScope::Global => 0,
        DeferredScope::Kind(kind) => {
            value[3..5].copy_from_slice(&kind.to_be_bytes());
            1
        }
        DeferredScope::ReceivePeer(peer) => {
            value[3..35].copy_from_slice(peer.as_bytes());
            2
        }
        DeferredScope::QuarantineGrant(grant) => {
            value[3..19].copy_from_slice(grant.as_bytes());
            3
        }
        DeferredScope::QuarantinePeer(peer) => {
            value[3..35].copy_from_slice(peer.as_bytes());
            4
        }
    };
}

fn decode_scope(value: &[u8; VALUE_BYTES]) -> Option<DeferredScope> {
    match value[63] {
        0 => Some(DeferredScope::Global),
        1 => Some(DeferredScope::Kind(u16::from_be_bytes(
            value[3..5].try_into().ok()?,
        ))),
        2 => Some(DeferredScope::ReceivePeer(AccountId::from_bytes(
            value[3..35].try_into().ok()?,
        ))),
        3 => Some(DeferredScope::QuarantineGrant(GrantId::from_bytes(
            value[3..19].try_into().ok()?,
        ))),
        4 => Some(DeferredScope::QuarantinePeer(AccountId::from_bytes(
            value[3..35].try_into().ok()?,
        ))),
        _ => None,
    }
}

/// What the skip of a listed `id` says, if it holds one: a deferral whose refusing scope now
/// has room for it, or any skip past its lifetime, is dropped and reads as none.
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
    let Some(kind) = value.first().copied() else {
        return Ok(None);
    };
    let skip = decode(&value)
        .filter(|(created_at, _)| now.saturating_sub(*created_at) < SKIP_LIFETIME_MS)
        .map(|(_, skip)| skip);
    let skip = match skip {
        Some(Skip::Deferred { scope, rows, bytes })
            if scope_has_room(tx, account, store, scope, rows, bytes)? =>
        {
            None
        }
        other => other,
    };
    if skip.is_none() {
        remove(tx, account, store, kind, &key, value.len())?;
    }
    Ok(skip)
}

fn scope_has_room(
    tx: &WriteTransaction,
    account: AccountId,
    store: StoreId,
    scope: DeferredScope,
    rows: u32,
    bytes: u64,
) -> MailboxResult<bool> {
    match scope {
        DeferredScope::QuarantineGrant(_) | DeferredScope::QuarantinePeer(_) => {
            let (limit, key) =
                crate::mailbox::quarantine::own_quarantine_scope(account, store, scope)
                    .ok_or(MailboxError::Integrity("deferred quarantine scope"))?;
            storage::can_add_at(tx, limit, &key, rows, bytes)
        }
        DeferredScope::Global => storage::can_add(tx, storage::QUARANTINE, rows, bytes),
        DeferredScope::Kind(kind) => {
            let (limit, key) = storage::quarantine_kind_scope(kind);
            storage::can_add_at(tx, limit, &key, rows, bytes)
        }
        DeferredScope::ReceivePeer(peer) => {
            let (limit, key) = storage::peer_share(account, peer);
            storage::can_add_at(tx, limit, &key, rows, bytes)
        }
    }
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
        DEFERRED => Skip::Deferred {
            scope: decode_scope(value)?,
            rows: u32::from_be_bytes(value[51..55].try_into().ok()?),
            bytes: u64::from_be_bytes(value[55..63].try_into().ok()?),
        },
        _ => return None,
    };
    Some((created_at, skip))
}

fn remove(
    tx: &WriteTransaction,
    account: AccountId,
    store: StoreId,
    kind: u8,
    key: &[u8],
    value_len: usize,
) -> MailboxResult<()> {
    tx.open_table(schema::MAILBOX_RECEIVE_SKIPS)?.remove(key)?;
    storage::charge_many(
        tx,
        &[(STORE_SKIPS, scope(kind, account, store))],
        key.len(),
        Some(value_len),
        None,
    )
}

/// Drops `store`'s skips of `kind` past their lifetime, at most one scope's worth.
fn drop_expired(
    tx: &WriteTransaction,
    account: AccountId,
    store: StoreId,
    kind: u8,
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
                && value.value().first() == Some(&kind)
                && decode(value.value()).is_none_or(|(created_at, _)| {
                    now.saturating_sub(created_at) >= SKIP_LIFETIME_MS
                })
        })
        .map(|(key, value)| (key.value().to_vec(), value.value().len()))
        .take(STORE_SKIPS.rows as usize)
        .collect::<Vec<_>>();
    for (key, value_len) in expired {
        remove(tx, account, store, kind, &key, value_len)?;
    }
    Ok(())
}

impl MailboxRepository<'_> {
    /// Defers a copy whose peer's receive-metadata share is full until that share has room
    /// (MB-2). The skip is keyed by the copy, so a relisted copy costs no body GET.
    pub fn defer_received_copy(
        &self,
        account: AccountId,
        store: StoreId,
        id: CopyId,
        scope: DeferredScope,
        rows: u32,
        bytes: u64,
    ) -> MailboxResult<()> {
        let tx = crate::durable_write(&self.store.database())?;
        defer(&tx, account, store, id, scope, rows, bytes)?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// MB-4: a sender that fills the tombstone scope cannot also fill the deferral scope.
    #[test]
    fn tombstones_and_deferrals_keep_separate_store_scopes() {
        let directory = tempfile::tempdir().unwrap();
        let store = crate::Store::open(Some(directory.path())).unwrap();
        let account = AccountId::from_bytes([1; 32]);
        let server = StoreId::from_bytes([2; 16]);
        let tx = crate::durable_write(&store.database()).unwrap();
        for index in 0..STORE_SKIPS.rows {
            let mut raw = [0; 32];
            raw[..4].copy_from_slice(&index.to_be_bytes());
            tombstone(
                &tx,
                account,
                server,
                CopyId::from_bytes(raw),
                AckDisposition::REJECTED,
                [3; 32],
                500_000,
            )
            .unwrap();
        }
        let mut raw = [0; 32];
        raw[..4].copy_from_slice(&u32::MAX.to_be_bytes());
        let deferred = CopyId::from_bytes(raw);
        defer(&tx, account, server, deferred, DeferredScope::Global, 1, 1).unwrap();
        tx.commit().unwrap();
        let tx = crate::durable_write(&store.database()).unwrap();
        let value = tx
            .open_table(schema::MAILBOX_RECEIVE_SKIPS)
            .unwrap()
            .get(ack_key(account, server, deferred).as_slice())
            .unwrap()
            .unwrap()
            .value()
            .to_vec();
        assert!(matches!(
            decode(&value).map(|(_, skip)| skip),
            Some(Skip::Deferred {
                scope: DeferredScope::Global,
                ..
            })
        ));
    }
}
