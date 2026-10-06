//! The account-view evidence revision (P-ACCOUNT-LOG AL1).
//!
//! Every write that changes a row the account-view evidence loader reads calls
//! [`touch_in_write`] in its own transaction: the account's revision moves on and its stored
//! checkpoint goes. A stored checkpoint is therefore current exactly while its row exists, which
//! a read checks with one point read instead of loading and hashing the evidence. A publication
//! carries the revision its candidate was loaded at and commits only while that revision is
//! unchanged; it writes its checkpoint after its own evidence writes, so they never make the
//! view it publishes stale.

use hub_core::ids::AccountId;
use redb::{ReadTransaction, ReadableTable, WriteTransaction};

use crate::{StoreError, relationship::reservation, schema};

/// `account_id`'s revision. An account no write has touched yet is at zero.
pub(crate) fn revision_in_read(
    read: &ReadTransaction,
    account_id: AccountId,
) -> Result<u64, StoreError> {
    Ok(read
        .open_table(schema::ACCOUNT_EVIDENCE_REVISION)?
        .get(account_id.as_bytes().as_slice())?
        .map_or(0, |revision| revision.value()))
}

/// [`revision_in_read`] inside a write transaction.
pub(crate) fn revision_in_write(
    write: &WriteTransaction,
    account_id: AccountId,
) -> Result<u64, StoreError> {
    Ok(write
        .open_table(schema::ACCOUNT_EVIDENCE_REVISION)?
        .get(account_id.as_bytes().as_slice())?
        .map_or(0, |revision| revision.value()))
}

/// Records that `account_id`'s account-view evidence changed in this transaction: bumps its
/// revision and drops its stored checkpoint, which the next read of the view rebuilds.
pub(crate) fn touch_in_write(
    write: &WriteTransaction,
    account_id: AccountId,
) -> Result<(), StoreError> {
    let key = account_id.as_bytes();
    {
        let mut revisions = write.open_table(schema::ACCOUNT_EVIDENCE_REVISION)?;
        let current = revisions
            .get(key.as_slice())?
            .map_or(0, |revision| revision.value());
        let next = current.checked_add(1).ok_or(StoreError::Corrupt(
            "account evidence revision is exhausted",
        ))?;
        revisions.insert(key.as_slice(), next)?;
    }
    write
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)?
        .remove(key.as_slice())?;
    Ok(())
}

/// [`touch_in_write`] for `local_account` when `peer_account`'s governance and manifests are
/// its evidence: it holds a relationship reservation for the peer. A Space member's or a
/// stranger's write leaves the view current (R-SYNC-4).
pub(crate) fn touch_for_pair_in_write(
    write: &WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<(), StoreError> {
    if local_account != peer_account
        && reservation::peer_reserved_in_write(write, local_account, peer_account)?
    {
        touch_in_write(write, local_account)?;
    }
    Ok(())
}

/// [`touch_for_pair_in_write`] for every local account of the store, for a write keyed by the
/// peer alone, such as its manifests. The reservations are keyed by local account first, so this
/// seeks once per local account and never scans one account's reservations.
pub(crate) fn touch_for_peer_in_write(
    write: &WriteTransaction,
    peer_account: AccountId,
) -> Result<(), StoreError> {
    let mut local_accounts = Vec::new();
    {
        let reservations = write.open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?;
        let mut from = [0_u8; AccountId::BYTE_LEN];
        loop {
            let Some(entry) = reservations.range(from.as_slice()..)?.next() else {
                break;
            };
            let (key, _) = entry?;
            let local: [u8; AccountId::BYTE_LEN] = key
                .value()
                .get(..AccountId::BYTE_LEN)
                .and_then(|account| account.try_into().ok())
                .ok_or(StoreError::Corrupt(
                    "relationship reservation key is invalid",
                ))?;
            local_accounts.push(AccountId::from_bytes(local));
            let Some(next) = next_account_prefix(local) else {
                break;
            };
            from = next;
        }
    }
    for local_account in local_accounts {
        touch_for_pair_in_write(write, local_account, peer_account)?;
    }
    Ok(())
}

/// The smallest account id after `account`, or `None` past the last one.
fn next_account_prefix(
    mut account: [u8; AccountId::BYTE_LEN],
) -> Option<[u8; AccountId::BYTE_LEN]> {
    for byte in account.iter_mut().rev() {
        if *byte == u8::MAX {
            *byte = 0;
        } else {
            *byte += 1;
            return Some(account);
        }
    }
    None
}

/// Whether `account_id` is an account of this store: one with its own governance. A manifest
/// write for any other account is a peer's.
pub(crate) fn is_local_account_in_write(
    write: &WriteTransaction,
    account_id: AccountId,
) -> Result<bool, StoreError> {
    Ok(write
        .open_table(schema::GOVERNANCE_FRONTIER)?
        .get(account_id.as_bytes().as_slice())?
        .is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_account_prefix_carries_and_ends() {
        let mut account = [0_u8; AccountId::BYTE_LEN];
        account[31] = 0xff;
        let mut expected = [0_u8; AccountId::BYTE_LEN];
        expected[30] = 1;
        assert_eq!(next_account_prefix(account), Some(expected));
        assert_eq!(next_account_prefix([u8::MAX; AccountId::BYTE_LEN]), None);
    }
}
