//! Independent custody scopes validate all counters before any capacity fallback commits.

use super::*;
use crate::mailbox::inbox_state::skips::DeferredScope;
use hub_core::mailbox::{ids::GrantId, storage_types::client_ticket::ClientControlJob};

/// One grant cannot consume the account's contact quarantine.
///
/// bound: stranger -- per-peer quarantine share; freed when rows are released or expire.
pub const MAX_QUARANTINE_PER_GRANT: u32 = 64;
/// Two destinations and retained epochs share this peer-wide allowance.
///
/// bound: stranger -- per-peer quarantine share; freed when rows are released or expire.
pub const MAX_QUARANTINE_PER_PEER: u32 = 128;
const PEER_BYTES: u64 = 8 * 1024 * 1024;
const GRANT_BYTES: u64 = 4 * 1024 * 1024;

pub(crate) fn charge_fetch(
    tx: &WriteTransaction,
    account: AccountId,
    store: StoreId,
    key_bytes: usize,
    old: Option<usize>,
    new: Option<usize>,
) -> MailboxResult<()> {
    let limit = storage::FETCH_EVIDENCE;
    storage::charge_many(
        tx,
        &[
            (limit, limit.key.to_vec()),
            (
                storage::PoolLimit {
                    rows: 512,
                    bytes: 32 * 1024 * 1024,
                    ..limit
                },
                [limit.key, b"/store/", account.as_bytes(), store.as_bytes()].concat(),
            ),
        ],
        key_bytes,
        old,
        new,
    )
}

fn scopes(
    limit: storage::PoolLimit,
    account: AccountId,
    store: StoreId,
    grant: GrantId,
    peer: Option<AccountId>,
) -> Vec<(storage::PoolLimit, Vec<u8>)> {
    let mut scopes = vec![(limit, limit.key.to_vec())];
    scopes.extend(own_scopes(limit, account, store, grant, peer));
    scopes
}

/// The scopes of one grant and one peer alone: what a sender fills by itself (MC-5).
fn own_scopes(
    limit: storage::PoolLimit,
    account: AccountId,
    store: StoreId,
    grant: GrantId,
    peer: Option<AccountId>,
) -> Vec<(storage::PoolLimit, Vec<u8>)> {
    let mut scopes = Vec::new();
    // Public request grant zero is shared by unrelated strangers. Their peer
    // scopes isolate them; treating zero as one peer would discard everyone.
    if !(grant.is_zero() && limit.key == storage::CONTROLS.key) {
        scopes.push(grant_scope(limit, account, store, grant));
    }
    if let Some(peer) = peer {
        scopes.push(peer_scope(limit, account, peer));
    }
    scopes
}

/// One grant's share of `limit`'s pool.
fn grant_scope(
    limit: storage::PoolLimit,
    account: AccountId,
    store: StoreId,
    grant: GrantId,
) -> (storage::PoolLimit, Vec<u8>) {
    (
        storage::PoolLimit {
            rows: MAX_QUARANTINE_PER_GRANT,
            bytes: GRANT_BYTES,
            ..limit
        },
        [
            limit.key,
            b"/grant/",
            account.as_bytes(),
            store.as_bytes(),
            grant.as_bytes(),
        ]
        .concat(),
    )
}

/// One peer's share of `limit`'s pool.
fn peer_scope(
    limit: storage::PoolLimit,
    account: AccountId,
    peer: AccountId,
) -> (storage::PoolLimit, Vec<u8>) {
    (
        storage::PoolLimit {
            rows: if limit.key == storage::CONTROLS.key {
                MAX_QUARANTINE_PER_GRANT
            } else {
                MAX_QUARANTINE_PER_PEER
            },
            bytes: PEER_BYTES,
            ..limit
        },
        [limit.key, b"/peer/", account.as_bytes(), peer.as_bytes()].concat(),
    )
}

/// The quarantine share of one grant or one peer a deferral waits for (CLK-A18).
pub(crate) fn own_quarantine_scope(
    account: AccountId,
    store: StoreId,
    scope: DeferredScope,
) -> Option<(storage::PoolLimit, Vec<u8>)> {
    match scope {
        DeferredScope::QuarantineGrant(grant) => {
            Some(grant_scope(storage::QUARANTINE, account, store, grant))
        }
        DeferredScope::QuarantinePeer(peer) => Some(peer_scope(storage::QUARANTINE, account, peer)),
        _ => None,
    }
}
pub(super) fn charge_row(
    tx: &WriteTransaction,
    row: &ClientQuarantineRow,
    key_bytes: usize,
    old: Option<usize>,
    new: Option<usize>,
) -> MailboxResult<()> {
    let grant = row.copy.decode()?.header.decode()?.grant_id;
    let mut limits = scopes(
        storage::QUARANTINE,
        row.account,
        row.store,
        grant,
        row.ext.peer,
    );
    limits.push(storage::quarantine_kind_scope(
        row.ext.pool_kind.unwrap_or(row.state.code()),
    ));
    storage::charge_many(tx, &limits, key_bytes, old, new)
}

/// MB-1: the shared scope that refused `row`, so its deferral re-checks exactly that scope.
/// A refusal of the row's own grant or peer share is not a deferral (MC-5).
pub(super) fn shared_scope_full(
    tx: &WriteTransaction,
    row: &ClientQuarantineRow,
    key_bytes: usize,
    old: Option<usize>,
    new: Option<usize>,
) -> MailboxResult<Option<DeferredScope>> {
    if matches!(
        storage::updated(
            tx,
            storage::QUARANTINE,
            storage::QUARANTINE.key,
            key_bytes,
            old,
            new
        ),
        Err(MailboxError::Capacity(_))
    ) {
        return Ok(Some(DeferredScope::Global));
    }
    let kind = row.ext.pool_kind.unwrap_or(row.state.code());
    let (limit, key) = storage::quarantine_kind_scope(kind);
    match storage::updated(tx, limit, &key, key_bytes, old, new) {
        Err(MailboxError::Capacity(_)) => Ok(Some(DeferredScope::Kind(kind))),
        other => {
            other?;
            Ok(None)
        }
    }
}
pub(crate) fn charge_control(
    tx: &WriteTransaction,
    row: &ClientControlJob,
    key_bytes: usize,
    old: Option<usize>,
    new: Option<usize>,
) -> MailboxResult<()> {
    let grant = row.copy.decode()?.header.decode()?.grant_id;
    let mut limits = scopes(
        storage::CONTROLS,
        row.account,
        row.store,
        grant,
        Some(row.peer),
    );
    limits.push(storage::kind_scope(storage::CONTROLS, row.kind.code()));
    storage::charge_many(tx, &limits, key_bytes, old, new)
}
/// MC-5: the share of `row`'s own grant or peer it overflows, if it does, rather than a pool
/// its peer shares with others. Only an own-share overflow may turn into a REJECTED ACK; a
/// shared pool that is full leaves the copy at the store to be fetched again later, and so does
/// a full own share for a copy only dated ahead of this device's clock (CLK-A18).
pub(super) fn own_scope_full(
    tx: &WriteTransaction,
    row: &ClientQuarantineRow,
    key_bytes: usize,
    old: Option<usize>,
    new: Option<usize>,
) -> MailboxResult<Option<DeferredScope>> {
    let grant = row.copy.decode()?.header.decode()?.grant_id;
    let mut scopes = vec![(
        grant_scope(storage::QUARANTINE, row.account, row.store, grant),
        DeferredScope::QuarantineGrant(grant),
    )];
    if let Some(peer) = row.ext.peer {
        scopes.push((
            peer_scope(storage::QUARANTINE, row.account, peer),
            DeferredScope::QuarantinePeer(peer),
        ));
    }
    for ((limit, key), scope) in scopes {
        match storage::updated(tx, limit, &key, key_bytes, old, new) {
            Err(MailboxError::Capacity(_)) => return Ok(Some(scope)),
            other => {
                other?;
            }
        }
    }
    Ok(None)
}
pub(super) fn retry(row: &mut ClientQuarantineRow, now: u64) -> MailboxResult<()> {
    let deadline = row.copy.decode()?.header.decode()?.not_after;
    let attempts = row.ext.attempts.unwrap_or(0).saturating_add(1).min(10);
    row.ext.attempts = Some(attempts);
    let backoff = 30_000_u64.saturating_mul(1_u64 << attempts.min(10));
    row.next_retry_ms = now
        .saturating_add(backoff.min(6 * 60 * 60 * 1000))
        .min(deadline);
    Ok(())
}
