//! The account-view evidence revision (P-ACCOUNT-LOG AL1).
//!
//! Every write that changes a row the account-view evidence loader reads calls
//! [`touch_in_write`] in its own transaction: the account's revision moves on and its stored
//! checkpoint goes. A stored checkpoint is therefore current exactly while its row exists, which
//! a read checks with one point read instead of loading and hashing the evidence. A publication
//! carries the revision its candidate was loaded at and commits only while that revision is
//! unchanged; it writes its checkpoint after its own evidence writes, so they never make the
//! view it publishes stale.
//!
//! MEDIUM-4: a relationship peer's governance and manifests are the evidence of that one pair's
//! contact alone. Each published view records the peers it shows Accepted
//! ([`record_accepted_contacts_in_write`]); a write of one relationship peer's evidence keeps that
//! record and marks the pair touched ([`touch_for_pair_in_write`]), and every other evidence write
//! drops it ([`touch_in_write`]). A contact the record holds whose pair is untouched is therefore
//! Accepted in the current evidence too, while a burst of other peers' evidence writes leaves no
//! view current and no rebuild able to publish ([`accepted_since_published_in_write`]). A removal,
//! a block or an unblock is a write of the account's own evidence -- its relationship documents
//! or its account core -- and so drops the record.

mod accepted_index;

use hub_core::{account_view::AccountViewCheckpoint, ids::AccountId, wire::ContactState};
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
/// revision and drops its stored checkpoint, which the next read of the view rebuilds, and the
/// Accepted contacts its last published view recorded.
pub(crate) fn touch_in_write(
    write: &WriteTransaction,
    account_id: AccountId,
) -> Result<(), StoreError> {
    advance_in_write(write, account_id)?;
    accepted_index::invalidate(write, account_id)?;
    write
        .open_table(schema::ACCOUNT_VIEW_ACCEPTED_CONTACTS)?
        .remove(account_id.as_bytes().as_slice())?;
    Ok(())
}

/// [`touch_in_write`] for `local_account` when `peer_account`'s governance and manifests are
/// its evidence: it holds a relationship reservation for the peer. A Space member's or a
/// stranger's write leaves the view current (R-SYNC-4). That evidence is the pair's alone, so
/// the Accepted contacts the last published view recorded stand for every other peer: the pair
/// is marked touched instead (MEDIUM-4).
pub(crate) fn touch_for_pair_in_write(
    write: &WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<(), StoreError> {
    if local_account != peer_account
        && reservation::peer_reserved_in_write(write, local_account, peer_account)?
    {
        advance_in_write(write, local_account)?;
        if write
            .open_table(schema::ACCOUNT_VIEW_ACCEPTED_CONTACTS)?
            .get(local_account.as_bytes().as_slice())?
            .is_some()
        {
            write
                .open_table(schema::ACCOUNT_VIEW_TOUCHED_PAIRS)?
                .insert(
                    pair_key(local_account, peer_account).as_slice(),
                    [].as_slice(),
                )?;
        }
    }
    Ok(())
}

/// Bumps `account_id`'s revision and drops its stored checkpoint.
fn advance_in_write(write: &WriteTransaction, account_id: AccountId) -> Result<(), StoreError> {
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

/// MEDIUM-4: `checkpoint` is published in this transaction as `account_id`'s current view, after
/// every evidence write the transaction makes. Records the peers it shows Accepted, sorted, and
/// forgets the pairs touched before it.
pub(crate) fn record_accepted_contacts_in_write(
    write: &WriteTransaction,
    account_id: AccountId,
    checkpoint: &AccountViewCheckpoint,
) -> Result<(), StoreError> {
    let mut accepted = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .filter(|contact| contact.state == ContactState::ACCEPTED)
        .map(|contact| *contact.peer_account.as_bytes())
        .collect::<Vec<_>>();
    accepted.sort_unstable();
    accepted.dedup();
    accepted_index::publish(write, account_id, &accepted)?;
    let accepted_accounts = accepted
        .iter()
        .copied()
        .map(AccountId::from_bytes)
        .collect();
    crate::profile_cache::reclaim_in_write(write, account_id, &accepted_accounts)?;
    // Review H2: a friend blocked or removed loses its waiting mini app updates here.
    crate::webxdc_state::reclaim_pending_in_write(
        write,
        account_id,
        &accepted_accounts,
        hub_core::time::unix_now_ms_saturating(),
    )?;
    write
        .open_table(schema::ACCOUNT_VIEW_ACCEPTED_CONTACTS)?
        .insert(account_id.as_bytes().as_slice(), accepted.as_flattened())?;
    let mut touched = write.open_table(schema::ACCOUNT_VIEW_TOUCHED_PAIRS)?;
    let start = pair_key(account_id, AccountId::from_bytes([0; AccountId::BYTE_LEN]));
    let end = pair_key(
        account_id,
        AccountId::from_bytes([u8::MAX; AccountId::BYTE_LEN]),
    );
    let keys = touched
        .range(start.as_slice()..=end.as_slice())?
        .map(|entry| entry.map(|(key, _)| key.value().to_vec()))
        .collect::<Result<Vec<_>, _>>()?;
    for key in keys {
        touched.remove(key.as_slice())?;
    }
    Ok(())
}

/// MEDIUM-4: whether the last view published for `local_account` shows `peer_account` Accepted
/// and neither the account's own evidence nor the pair's has changed since: then the current
/// evidence, which only other relationship peers' writes moved, shows it Accepted too.
pub(crate) fn accepted_since_published_in_write(
    write: &WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<bool, StoreError> {
    accepted_status(
        &write.open_table(schema::ACCOUNT_VIEW_ACCEPTED_PEERS)?,
        &write.open_table(schema::ACCOUNT_VIEW_TOUCHED_PAIRS)?,
        local_account,
        peer_account,
    )
    .map(|status| status == Some(true))
}

/// [`accepted_since_published_in_write`] in a read transaction.
pub(crate) fn accepted_since_published_in_read(
    read: &ReadTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<bool, StoreError> {
    accepted_status(
        &read.open_table(schema::ACCOUNT_VIEW_ACCEPTED_PEERS)?,
        &read.open_table(schema::ACCOUNT_VIEW_TOUCHED_PAIRS)?,
        local_account,
        peer_account,
    )
    .map(|status| status == Some(true))
}

pub(crate) fn accepted_status_in_read(
    read: &ReadTransaction,
    local: AccountId,
    peer: AccountId,
) -> Result<Option<bool>, StoreError> {
    accepted_status(
        &read.open_table(schema::ACCOUNT_VIEW_ACCEPTED_PEERS)?,
        &read.open_table(schema::ACCOUNT_VIEW_TOUCHED_PAIRS)?,
        local,
        peer,
    )
}
pub(crate) fn accepted_status_in_write(
    write: &WriteTransaction,
    local: AccountId,
    peer: AccountId,
) -> Result<Option<bool>, StoreError> {
    accepted_status(
        &write.open_table(schema::ACCOUNT_VIEW_ACCEPTED_PEERS)?,
        &write.open_table(schema::ACCOUNT_VIEW_TOUCHED_PAIRS)?,
        local,
        peer,
    )
}

fn accepted_status(
    accepted: &impl ReadableTable<&'static [u8], &'static [u8]>,
    touched: &impl ReadableTable<&'static [u8], &'static [u8]>,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<Option<bool>, StoreError> {
    if touched
        .get(pair_key(local_account, peer_account).as_slice())?
        .is_some()
    {
        return Ok(None);
    }
    accepted_index::contains(accepted, local_account, peer_account)
}

pub(crate) fn valid_accepted_peer_row(key: &[u8], value: &[u8]) -> bool {
    (key.len() == 32 && value == [1]) || (key.len() == 64 && value.is_empty())
}

/// Whether `value` is a valid accepted-contact record: whole account ids, strictly ascending.
pub(crate) fn valid_accepted_contacts(value: &[u8]) -> bool {
    let (peers, rest) = value.as_chunks::<{ AccountId::BYTE_LEN }>();
    rest.is_empty() && peers.windows(2).all(|pair| pair[0] < pair[1])
}

/// The touched-pair key: the local account, then the peer.
fn pair_key(local_account: AccountId, peer_account: AccountId) -> [u8; 2 * AccountId::BYTE_LEN] {
    let mut key = [0; 2 * AccountId::BYTE_LEN];
    key[..AccountId::BYTE_LEN].copy_from_slice(local_account.as_bytes());
    key[AccountId::BYTE_LEN..].copy_from_slice(peer_account.as_bytes());
    key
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
