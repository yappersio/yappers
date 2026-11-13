//! Exact bounded receive metadata accounting inside the application's transaction.

use super::super::{MailboxError, MailboxPool, MailboxResult, schema};
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    mailbox::storage_types::client_receive::ClientReceiveUsage,
};
use redb::{ReadableTable, WriteTransaction};

#[derive(Clone, Copy)]
pub(crate) struct PoolLimit {
    pub(crate) key: &'static [u8],
    pub(crate) usage: schema::BytesTable,
    pub(crate) pool: MailboxPool,
    pub(crate) rows: u32,
    pub(crate) bytes: u64,
}

pub(crate) const RECEIVE: PoolLimit = PoolLimit {
    key: b"global",
    usage: schema::MAILBOX_RECEIVE_USAGE,
    pool: MailboxPool::Metadata,
    rows: 65536,
    bytes: 16 * 1024 * 1024,
};
/// MC-2: one peer's share of [`RECEIVE`]'s held identities, an eighth of it, so one friend's
/// flood never pauses receiving from everyone else.
pub(crate) fn peer_share(
    account: hub_core::ids::AccountId,
    peer: hub_core::ids::AccountId,
) -> (PoolLimit, Vec<u8>) {
    (
        PoolLimit {
            key: b"peer",
            pool: MailboxPool::PeerShare,
            rows: RECEIVE.rows / 8,
            bytes: RECEIVE.bytes / 8,
            ..RECEIVE
        },
        [b"peer/".as_slice(), account.as_bytes(), peer.as_bytes()].concat(),
    )
}

/// Whether `key`'s scope of `limit` can take `rows` more rows and `bytes` more bytes.
pub(crate) fn can_add_at(
    tx: &WriteTransaction,
    limit: PoolLimit,
    key: &[u8],
    rows: u32,
    bytes: u64,
) -> MailboxResult<bool> {
    let usage = tx
        .open_table(limit.usage)?
        .get(key)?
        .map(|raw| decode_canonical_body::<ClientReceiveUsage>(raw.value()))
        .transpose()?;
    Ok(usage.is_none_or(|usage| {
        usage
            .rows
            .checked_add(rows)
            .is_some_and(|n| n <= limit.rows)
            && usage
                .bytes
                .checked_add(bytes)
                .is_some_and(|n| n <= limit.bytes)
    }))
}

/// MC-2: gives back the place a held identity flagged `peer_share` took in its peer's share.
/// A row re-encoded at another length since its charge may leave the bytes short, so the
/// counters stop at zero rather than refusing the cleanup.
pub(crate) fn release_peer_share(
    tx: &WriteTransaction,
    account: hub_core::ids::AccountId,
    peer: hub_core::ids::AccountId,
    key_bytes: usize,
    value_bytes: usize,
) -> MailboxResult<()> {
    let (limit, key) = peer_share(account, peer);
    let mut table = tx.open_table(limit.usage)?;
    let Some(mut usage) = table
        .get(key.as_slice())?
        .map(|raw| decode_canonical_body::<ClientReceiveUsage>(raw.value()))
        .transpose()?
    else {
        return Ok(());
    };
    usage.rows = usage.rows.saturating_sub(1);
    usage.bytes = usage
        .bytes
        .saturating_sub(u64::try_from(key_bytes + value_bytes).unwrap_or(u64::MAX));
    if usage.rows == 0 || usage.bytes == 0 {
        table.remove(key.as_slice())?;
    } else {
        table.insert(key.as_slice(), encode_canonical_body(&usage)?.as_slice())?;
    }
    Ok(())
}

pub(crate) const RECEIPTS: PoolLimit = PoolLimit {
    key: b"global",
    usage: schema::MAILBOX_RECEIPT_USAGE,
    pool: MailboxPool::Receipts,
    rows: RECEIVE.rows,
    bytes: 16 * 1024 * 1024,
};
pub(crate) const QUARANTINE: PoolLimit = PoolLimit {
    key: b"contact",
    usage: schema::MAILBOX_QUARANTINE_USAGE,
    pool: MailboxPool::Quarantine,
    rows: 1024,
    bytes: 64 * 1024 * 1024,
};
/// One pool kind's rows and bytes; a deferral names the quarantine one exactly (MB-1).
pub(crate) fn kind_scope(limit: PoolLimit, kind: u16) -> (PoolLimit, Vec<u8>) {
    (
        PoolLimit {
            rows: 512,
            bytes: 32 * 1024 * 1024,
            ..limit
        },
        [limit.key, b"/kind/", &kind.to_be_bytes()].concat(),
    )
}

pub(crate) fn quarantine_kind_scope(kind: u16) -> (PoolLimit, Vec<u8>) {
    kind_scope(QUARANTINE, kind)
}
pub(crate) const CONTROLS: PoolLimit = PoolLimit {
    key: b"controls",
    ..QUARANTINE
};
pub(crate) const FETCH_EVIDENCE: PoolLimit = PoolLimit {
    key: b"fetch",
    ..QUARANTINE
};

pub(crate) fn charge(
    tx: &WriteTransaction,
    limit: PoolLimit,
    key_bytes: usize,
    old: Option<usize>,
    new: Option<usize>,
) -> MailboxResult<()> {
    charge_many(tx, &[(limit, limit.key.to_vec())], key_bytes, old, new)
}

pub(crate) fn can_add(
    tx: &WriteTransaction,
    limit: PoolLimit,
    rows: u32,
    bytes: u64,
) -> MailboxResult<bool> {
    let table = tx.open_table(limit.usage)?;
    let usage = table
        .get(limit.key)?
        .map(|raw| decode_canonical_body::<ClientReceiveUsage>(raw.value()))
        .transpose()?
        .unwrap_or(ClientReceiveUsage {
            rows: 0,
            bytes: 0,
            ext: Default::default(),
        });
    Ok(usage
        .rows
        .checked_add(rows)
        .is_some_and(|n| n <= limit.rows)
        && usage
            .bytes
            .checked_add(bytes)
            .is_some_and(|n| n <= limit.bytes))
}

// All scopes are validated before the first counter write. A caller may safely
// turn a capacity refusal into a durable REJECTED ACK in the same transaction.
pub(crate) fn charge_many(
    tx: &WriteTransaction,
    scopes: &[(PoolLimit, Vec<u8>)],
    key_bytes: usize,
    old: Option<usize>,
    new: Option<usize>,
) -> MailboxResult<()> {
    let mut pending = Vec::new();
    for (limit, key) in scopes {
        pending.push((*limit, key, updated(tx, *limit, key, key_bytes, old, new)?));
    }
    for (limit, key, encoded) in pending {
        let mut table = tx.open_table(limit.usage)?;
        match encoded {
            Some(encoded) => {
                table.insert(key.as_slice(), encoded.as_slice())?;
            }
            None => {
                table.remove(key.as_slice())?;
            }
        }
    }
    Ok(())
}
pub(crate) fn updated(
    tx: &WriteTransaction,
    limit: PoolLimit,
    key: &[u8],
    key_bytes: usize,
    old: Option<usize>,
    new: Option<usize>,
) -> MailboxResult<Option<Vec<u8>>> {
    let table = tx.open_table(limit.usage)?;
    let previous = table
        .get(key)?
        .map(|row| decode_canonical_body::<ClientReceiveUsage>(row.value()))
        .transpose()?;
    let mut usage = previous.unwrap_or(ClientReceiveUsage {
        rows: 0,
        bytes: 0,
        ext: Default::default(),
    });
    let old_bytes = size(key_bytes, old)?;
    let new_bytes = size(key_bytes, new)?;
    usage.rows = usage
        .rows
        .checked_sub(u32::from(old.is_some()))
        .and_then(|n| n.checked_add(u32::from(new.is_some())))
        .ok_or(MailboxError::Integrity("receive pool row count"))?;
    usage.bytes = usage
        .bytes
        .checked_sub(old_bytes)
        .and_then(|n| n.checked_add(new_bytes))
        .ok_or(MailboxError::Integrity("receive pool byte count"))?;
    if (new_bytes > old_bytes || (old.is_none() && new.is_some()))
        && (usage.rows > limit.rows || usage.bytes > limit.bytes)
    {
        return Err(MailboxError::Capacity(limit.pool));
    }
    Ok(if usage.rows == 0 && usage.bytes == 0 {
        None
    } else {
        Some(encode_canonical_body(&usage)?)
    })
}
fn size(key: usize, value: Option<usize>) -> MailboxResult<u64> {
    value
        .map(|len| {
            key.checked_add(len)
                .and_then(|bytes| u64::try_from(bytes).ok())
                .ok_or(MailboxError::Integrity("receive row size"))
        })
        .transpose()
        .map(|n| n.unwrap_or(0))
}

pub(crate) fn prefix_end(prefix: &[u8]) -> Vec<u8> {
    let mut end = prefix.to_vec();
    end.extend_from_slice(&[255; 96]);
    end
}

#[cfg(any(test, feature = "test-support"))]
impl super::super::MailboxRepository<'_> {
    #[allow(clippy::expect_used)]
    /// Test fixtures: marks `peer`'s share of the receive metadata full, as a peer that filled
    /// it would leave it.
    pub fn fill_peer_share_for_test(
        &self,
        account: hub_core::ids::AccountId,
        peer: hub_core::ids::AccountId,
    ) {
        let (limit, _) = peer_share(account, peer);
        self.set_peer_share_for_test(account, peer, limit.rows, limit.bytes);
    }

    #[allow(clippy::expect_used)]
    /// Test fixtures: sets `peer`'s share of the receive metadata to exact counters.
    pub fn set_peer_share_for_test(
        &self,
        account: hub_core::ids::AccountId,
        peer: hub_core::ids::AccountId,
        rows: u32,
        bytes: u64,
    ) {
        let (limit, key) = peer_share(account, peer);
        let tx = crate::durable_write(&self.store.database()).expect("write");
        let usage = ClientReceiveUsage {
            rows,
            bytes,
            ext: Default::default(),
        };
        tx.open_table(limit.usage)
            .expect("usage table")
            .insert(
                key.as_slice(),
                encode_canonical_body(&usage).expect("usage").as_slice(),
            )
            .expect("insert");
        tx.commit().expect("commit");
    }
}
