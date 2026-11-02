//! Independent custody scopes validate all counters before any capacity fallback commits.

use super::*;
use hub_core::mailbox::{ids::GrantId, storage_types::client_ticket::ClientControlJob};

/// One grant cannot consume the account's contact quarantine.
pub const MAX_QUARANTINE_PER_GRANT: u32 = 64;
/// Two destinations and retained epochs share this peer-wide allowance.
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
    // Public request grant zero is shared by unrelated strangers. Their peer
    // scopes isolate them; treating zero as one peer would discard everyone.
    if !(grant.is_zero() && limit.key == storage::CONTROLS.key) {
        scopes.push((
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
        ));
    }
    if let Some(peer) = peer {
        scopes.push((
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
        ));
    }
    scopes
}
fn kind_scope(limit: storage::PoolLimit, kind: u16) -> (storage::PoolLimit, Vec<u8>) {
    (
        storage::PoolLimit {
            rows: 512,
            bytes: 32 * 1024 * 1024,
            ..limit
        },
        [limit.key, b"/kind/", &kind.to_be_bytes()].concat(),
    )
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
    limits.push(kind_scope(
        storage::QUARANTINE,
        row.ext.pool_kind.unwrap_or(row.state.code()),
    ));
    storage::charge_many(tx, &limits, key_bytes, old, new)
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
    limits.push(kind_scope(storage::CONTROLS, row.kind.code()));
    storage::charge_many(tx, &limits, key_bytes, old, new)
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
