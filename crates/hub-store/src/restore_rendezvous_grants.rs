//! Restore rendezvous grants (P-ACCOUNT-BACKUP, "Restore locators"; schema 122). See
//! `hub_core::restore_locator` for what a grant is.
//!
//! - `restore_rendezvous_grants_held`, keyed by the granting friend's account: the grant that
//!   friend's root-holding device sent the local account, written in the commit that receipts
//!   its packet (`crate::InboxRepository::receive_restore_rendezvous_grant_with_prepared_authority`).
//!   A later grant of the same friend replaces it. This device looks a friend's restore locator
//!   up only with the grant held here.
//! - `restore_rendezvous_grants_sent`, keyed by contact account: the locator key of the grant
//!   this device queued for that contact, so a grant goes once per friendship, again only when
//!   the key changes, and again after the contact is forgotten and accepted anew.
//!
//! Each holds one row per contact under [`MAX_RESTORE_RENDEZVOUS_GRANTS`]. A row that does not
//! read back is treated as absent: at worst a grant is sent again or a lookup is skipped.

use std::collections::BTreeMap;

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::AccountId,
    restore_locator::RestoreRendezvousGrant,
};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata, WriteTransaction};

use crate::{Store, StoreError, StoreResult, schema};

/// Per-store cap on each table's rows: one per contact, far below this.
pub const MAX_RESTORE_RENDEZVOUS_GRANTS: usize = 4_096;

impl Store {
    /// The grant `owner` gave the local account `local`, if this store holds one.
    pub fn restore_rendezvous_grant(
        &self,
        local: AccountId,
        owner: AccountId,
    ) -> StoreResult<Option<RestoreRendezvousGrant>> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_HELD)?;
        let Some(value) = table.get(owner.as_bytes().as_slice())? else {
            return Ok(None);
        };
        Ok(
            decode_canonical_body::<RestoreRendezvousGrant>(value.value())
                .ok()
                .filter(|grant| grant.owner == owner && grant.holder == local),
        )
    }

    /// Keeps `grant`, replacing an older one of the same owner. A new owner past
    /// [`MAX_RESTORE_RENDEZVOUS_GRANTS`] is not kept; returns whether it was.
    pub fn keep_restore_rendezvous_grant(
        &self,
        grant: &RestoreRendezvousGrant,
    ) -> StoreResult<bool> {
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let kept = keep_held_grant_in_write(&write, grant)?;
        write.commit()?;
        Ok(kept)
    }

    /// The locator key of the grant last queued for each contact.
    pub fn restore_rendezvous_grants_sent(&self) -> StoreResult<BTreeMap<AccountId, [u8; 32]>> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_SENT)?;
        let mut rows = BTreeMap::new();
        for row in table.iter()? {
            let (key, value) = row?;
            let (Ok(key), Ok(value)) = (
                <[u8; 32]>::try_from(key.value()),
                <[u8; 32]>::try_from(value.value()),
            ) else {
                continue;
            };
            rows.insert(AccountId::from_bytes(key), value);
        }
        Ok(rows)
    }

    /// Records that the grant naming `locator_key` was queued for `peer`. A new row past
    /// [`MAX_RESTORE_RENDEZVOUS_GRANTS`] is refused; returns whether it was recorded.
    pub fn record_restore_rendezvous_grant_sent(
        &self,
        peer: AccountId,
        locator_key: [u8; 32],
    ) -> StoreResult<bool> {
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        {
            let mut table = write.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_SENT)?;
            let exists = table.get(peer.as_bytes().as_slice())?.is_some();
            if !exists && table.len()? >= MAX_RESTORE_RENDEZVOUS_GRANTS as u64 {
                return Ok(false);
            }
            table.insert(peer.as_bytes().as_slice(), locator_key.as_slice())?;
        }
        write.commit()?;
        Ok(true)
    }

    /// Forgets the sent rows of `peers`; returns how many went.
    pub fn forget_restore_rendezvous_grants_sent(&self, peers: &[AccountId]) -> StoreResult<usize> {
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let forgotten = {
            let mut table = write.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_SENT)?;
            let mut forgotten = 0;
            for peer in peers {
                if table.remove(peer.as_bytes().as_slice())?.is_some() {
                    forgotten += 1;
                }
            }
            forgotten
        };
        if forgotten == 0 {
            write.abort()?;
        } else {
            write.commit()?;
        }
        Ok(forgotten)
    }
}

/// Keeps `grant` in `write` (see [`Store::keep_restore_rendezvous_grant`]).
pub(crate) fn keep_held_grant_in_write(
    write: &WriteTransaction,
    grant: &RestoreRendezvousGrant,
) -> StoreResult<bool> {
    let encoded = encode_canonical_body(grant)
        .map_err(|_| StoreError::Corrupt("restore rendezvous grant does not encode"))?;
    let mut table = write.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_HELD)?;
    let exists = table.get(grant.owner.as_bytes().as_slice())?.is_some();
    if !exists && table.len()? >= MAX_RESTORE_RENDEZVOUS_GRANTS as u64 {
        return Ok(false);
    }
    table.insert(grant.owner.as_bytes().as_slice(), encoded.as_slice())?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{codec::OpaqueExtensions, wire::WireVersion};

    fn grant(owner: u8, holder: u8, key: u8) -> RestoreRendezvousGrant {
        RestoreRendezvousGrant {
            version: WireVersion::new(),
            owner: AccountId::from_bytes([owner; 32]),
            holder: AccountId::from_bytes([holder; 32]),
            locator_key: [key; 32],
            seal_key: [key.wrapping_add(1); 32],
            holder_secret: [key.wrapping_add(2); 32],
            ext: OpaqueExtensions::default(),
        }
    }

    #[test]
    fn held_grants_are_kept_replaced_and_read_only_for_their_holder() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local = AccountId::from_bytes([2; 32]);
        let owner = AccountId::from_bytes([1; 32]);
        assert_eq!(store.restore_rendezvous_grant(local, owner).unwrap(), None);
        assert!(
            store
                .keep_restore_rendezvous_grant(&grant(1, 2, 7))
                .unwrap()
        );
        assert!(
            store
                .keep_restore_rendezvous_grant(&grant(1, 2, 8))
                .unwrap()
        );
        drop(store);
        let store = Store::open(Some(temp.path())).unwrap();
        assert_eq!(
            store.restore_rendezvous_grant(local, owner).unwrap(),
            Some(grant(1, 2, 8))
        );
        assert_eq!(
            store
                .restore_rendezvous_grant(AccountId::from_bytes([3; 32]), owner)
                .unwrap(),
            None,
            "a grant for another holder is not this account's"
        );
    }

    /// Schema 121 to 122 adds the two empty tables in one step: a failed step leaves the store
    /// at 121 with every row it held, the next open retries, and a grant kept afterwards
    /// survives a restart.
    #[test]
    fn schema_121_upgrades_to_122_and_keeps_grants_across_a_restart() {
        let directory = tempfile::tempdir().unwrap();
        let peer = AccountId::from_bytes([4; 32]);
        let store = Store::open(Some(directory.path())).unwrap();
        store
            .record_profile_card_publication(
                peer,
                crate::ProfileCardPublication {
                    profile_revision: 1,
                    manifest_id: hub_core::ids::ManifestId::from_bytes([5; 32]),
                },
            )
            .unwrap();
        {
            let write = store.database().begin_write().unwrap();
            crate::schema_init::rewind_in_write(&write, 121);
            write.commit().unwrap();
        }
        drop(store);
        crate::schema_init::fail_next_migration();
        assert!(Store::open(Some(directory.path())).is_err());

        let store = Store::open(Some(directory.path())).unwrap();
        assert_eq!(store.schema_version().unwrap(), 122);
        assert!(store.restore_rendezvous_grants_sent().unwrap().is_empty());
        assert_eq!(store.profile_card_publications().unwrap().len(), 1);
        assert!(
            store
                .keep_restore_rendezvous_grant(&grant(1, 2, 7))
                .unwrap()
        );
        drop(store);
        let store = Store::open(Some(directory.path())).unwrap();
        assert_eq!(
            store
                .restore_rendezvous_grant(
                    AccountId::from_bytes([2; 32]),
                    AccountId::from_bytes([1; 32])
                )
                .unwrap(),
            Some(grant(1, 2, 7))
        );
    }

    #[test]
    fn sent_grants_are_recorded_and_forgotten() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let (first, second) = (
            AccountId::from_bytes([3; 32]),
            AccountId::from_bytes([4; 32]),
        );
        assert!(
            store
                .record_restore_rendezvous_grant_sent(first, [7; 32])
                .unwrap()
        );
        assert!(
            store
                .record_restore_rendezvous_grant_sent(second, [7; 32])
                .unwrap()
        );
        assert!(
            store
                .record_restore_rendezvous_grant_sent(first, [8; 32])
                .unwrap()
        );
        assert_eq!(
            store.restore_rendezvous_grants_sent().unwrap(),
            BTreeMap::from([(first, [8; 32]), (second, [7; 32])])
        );
        assert_eq!(
            store
                .forget_restore_rendezvous_grants_sent(&[second, AccountId::from_bytes([9; 32])])
                .unwrap(),
            1
        );
        assert_eq!(
            store.restore_rendezvous_grants_sent().unwrap(),
            BTreeMap::from([(first, [8; 32])])
        );
    }
}
