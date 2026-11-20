//! The account-view evidence revision and the two per-account touches (P-2).
//!
//! Every write that changes a row the account-view evidence loader reads calls one of two
//! touches in its own transaction:
//!
//! - [`touch_account_in_write`] for the account's own evidence -- governance, manifests, account
//!   documents, the source log. It bumps the account's revision and its account-wide touch
//!   counter, and removes the header row: the next refresh runs the account part and widens the
//!   dirty set when the local dependency moved.
//! - [`touch_peer_in_write`] for one relationship peer's evidence -- its governance, manifests,
//!   relationship document, reservation, publication markers and request anchors. It bumps the
//!   revision and inserts a dirty mark holding it. The header and every other peer row stay.
//!
//! A peer row is current exactly while the header exists and the peer has no dirty mark. A
//! publication removes the mark it published while the mark still holds the revision it saw, so
//! another peer's write no longer defeats it (P-2).
//!
//! MEDIUM-4's account-wide accepted-contact record and touched-pair marks are gone: the peer row
//! itself answers a contact check, and the dirty mark says whether it is current.

use hub_core::{account_view::AccountViewPeerRow, ids::AccountId, wire::ContactState};
use redb::{ReadTransaction, ReadableTable, WriteTransaction};

use crate::{StoreError, relationship::reservation, schema};

use crate::account_view::rows;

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

/// Records that `account_id`'s own evidence changed in this transaction: bumps its revision and
/// account-wide touch counter, and drops its header, which the next refresh rebuilds. Peer rows
/// stay; the refresh widens the dirty set when the local dependency moved.
pub(crate) fn touch_account_in_write(
    write: &WriteTransaction,
    account_id: AccountId,
) -> Result<(), StoreError> {
    let revision = advance_in_write(write, account_id)?;
    rows::change_state_in_write(write, account_id, |state| {
        state.account_touch = state.account_touch.saturating_add(1);
    })?;
    rows::remove_header(write, account_id)?;
    let _ = revision;
    Ok(())
}

/// Records that `local_account`'s evidence of `peer_account` changed in this transaction: bumps
/// the account's revision and dirty sequence and marks the peer dirty at that revision. A write
/// of the account itself is not a peer touch.
pub(crate) fn touch_peer_in_write(
    write: &WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<(), StoreError> {
    if local_account == peer_account {
        return Ok(());
    }
    let revision = advance_in_write(write, local_account)?;
    rows::change_state_in_write(write, local_account, |state| {
        state.dirty_sequence = state.dirty_sequence.saturating_add(1);
    })?;
    rows::mark_dirty(write, local_account, peer_account, revision)?;
    Ok(())
}

/// [`touch_peer_in_write`] for a peer-governance write: only a peer the account reserves is
/// account-view evidence at all (R-SYNC-4), so a Space member's or stranger's closure leaves
/// the view current.
pub(crate) fn touch_for_pair_in_write(
    write: &WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<(), StoreError> {
    if local_account != peer_account
        && reservation::peer_reserved_in_write(write, local_account, peer_account)?
    {
        touch_peer_in_write(write, local_account, peer_account)?;
    }
    Ok(())
}

/// Bumps `account_id`'s revision. The row writes that follow decide which rows are stale.
fn advance_in_write(write: &WriteTransaction, account_id: AccountId) -> Result<u64, StoreError> {
    let key = account_id.as_bytes();
    let mut revisions = write.open_table(schema::ACCOUNT_EVIDENCE_REVISION)?;
    let current = revisions
        .get(key.as_slice())?
        .map_or(0, |revision| revision.value());
    let next = current.checked_add(1).ok_or(StoreError::Corrupt(
        "account evidence revision is exhausted",
    ))?;
    revisions.insert(key.as_slice(), next)?;
    Ok(next)
}

/// Whether the last published row for `peer_account` is current and shows it Accepted:
/// `Some(true)` or `Some(false)` is definite, `None` says the row must be rebuilt first.
pub(crate) fn accepted_status_in_read(
    read: &ReadTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<Option<bool>, StoreError> {
    accepted_status(read, local_account, peer_account)
}

/// [`accepted_status_in_read`] inside a write transaction.
pub(crate) fn accepted_status_in_write(
    write: &WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<Option<bool>, StoreError> {
    accepted_status(write, local_account, peer_account)
}

fn accepted_status(
    database: &impl ReadView,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<Option<bool>, StoreError> {
    if local_account == peer_account {
        return Ok(Some(false));
    }
    if database.header(local_account)?.is_none()
        || database.dirty_mark(local_account, peer_account)?.is_some()
        || database.publication_gate(local_account, peer_account)? != 0
    {
        return Ok(None);
    }
    let Some(row) = database.peer_row(local_account, peer_account)? else {
        // The header is current and the peer has no row: no relationship stands.
        return Ok(Some(false));
    };
    Ok(Some(row.contact.as_ref().is_some_and(|contact| {
        contact.state == ContactState::ACCEPTED
    })))
}

/// [`accepted_since_published_in_write`] in a read transaction.
pub(crate) fn accepted_since_published_in_read(
    read: &ReadTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<bool, StoreError> {
    Ok(accepted_status(read, local_account, peer_account)? == Some(true))
}

/// The row reads an accepted-contact check makes, shared by read and write transactions.
trait ReadView {
    fn header(&self, account_id: AccountId) -> Result<Option<()>, StoreError>;
    fn dirty_mark(
        &self,
        account_id: AccountId,
        peer_account: AccountId,
    ) -> Result<Option<u64>, StoreError>;
    fn peer_row(
        &self,
        account_id: AccountId,
        peer_account: AccountId,
    ) -> Result<Option<AccountViewPeerRow>, StoreError>;
    /// The pair's durable relationship publication gate count.
    fn publication_gate(
        &self,
        account_id: AccountId,
        peer_account: AccountId,
    ) -> Result<u32, StoreError>;
}

impl ReadView for ReadTransaction {
    fn header(&self, account_id: AccountId) -> Result<Option<()>, StoreError> {
        Ok(rows::read_header(self, account_id)?.map(|_| ()))
    }

    fn dirty_mark(
        &self,
        account_id: AccountId,
        peer_account: AccountId,
    ) -> Result<Option<u64>, StoreError> {
        rows::read_dirty_mark(self, account_id, peer_account)
    }

    fn peer_row(
        &self,
        account_id: AccountId,
        peer_account: AccountId,
    ) -> Result<Option<AccountViewPeerRow>, StoreError> {
        rows::read_peer_row(self, account_id, peer_account)
    }

    fn publication_gate(
        &self,
        account_id: AccountId,
        peer_account: AccountId,
    ) -> Result<u32, StoreError> {
        reservation::publication_gate_in_read(self, account_id, peer_account).map_err(|error| {
            match error {
                crate::RelationshipStoreError::Store(error) => error,
                _ => StoreError::Corrupt("relationship reservation gate is unreadable"),
            }
        })
    }
}

impl ReadView for WriteTransaction {
    fn header(&self, account_id: AccountId) -> Result<Option<()>, StoreError> {
        let key = account_id.as_bytes();
        Ok(self
            .open_table(schema::ACCOUNT_VIEW_HEADER)?
            .get(key.as_slice())?
            .map(|_| ()))
    }

    fn dirty_mark(
        &self,
        account_id: AccountId,
        peer_account: AccountId,
    ) -> Result<Option<u64>, StoreError> {
        self.open_table(schema::ACCOUNT_VIEW_DIRTY_PEERS)?
            .get(rows::peer_key(account_id, peer_account).as_slice())?
            .map(|value| {
                <[u8; 8]>::try_from(value.value())
                    .map(u64::from_be_bytes)
                    .map_err(|_| StoreError::Corrupt("account-view dirty mark is invalid"))
            })
            .transpose()
    }

    fn peer_row(
        &self,
        account_id: AccountId,
        peer_account: AccountId,
    ) -> Result<Option<AccountViewPeerRow>, StoreError> {
        let value = self
            .open_table(schema::ACCOUNT_VIEW_PEERS)?
            .get(rows::peer_key(account_id, peer_account).as_slice())?
            .map(|value| value.value().to_vec());
        value
            .map(|bytes| {
                hub_core::codec::decode_canonical_body(&bytes)
                    .map_err(|_| StoreError::Corrupt("account-view peer row is invalid"))
            })
            .transpose()
    }

    fn publication_gate(
        &self,
        account_id: AccountId,
        peer_account: AccountId,
    ) -> Result<u32, StoreError> {
        reservation::publication_gate_in_write(self, account_id, peer_account).map_err(|error| {
            match error {
                crate::RelationshipStoreError::Store(error) => error,
                _ => StoreError::Corrupt("relationship reservation gate is unreadable"),
            }
        })
    }
}

/// [`touch_peer_in_write`] for every local account of the store, for a write keyed by the peer
/// alone, such as its manifests. The reservations are keyed by local account first, so this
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
        if reservation::peer_reserved_in_write(write, local_account, peer_account)? {
            touch_peer_in_write(write, local_account, peer_account)?;
        }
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
