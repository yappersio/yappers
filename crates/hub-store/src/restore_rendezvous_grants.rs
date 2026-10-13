//! Restore rendezvous grants (P-ACCOUNT-BACKUP, "Restore locators"; schema 122). See
//! `hub_core::restore_locator` for what a grant is.
//!
//! - `restore_rendezvous_grants_held`, keyed by the granting friend's account: the root-signed
//!   grant that friend sent the local account, verified and sealed to this device's own key
//!   (`hub_crypto::seal_rendezvous_grant`) in the commit that receipts its packet
//!   (`crate::InboxRepository::receive_restore_rendezvous_grant_with_prepared_authority`). A grant
//!   from a blocked contact is not kept, a later grant of the same friend replaces it, and the
//!   grant goes once its owner is no longer an accepted, unblocked contact
//!   ([`Store::prune_restore_rendezvous_grants_held`]). This device looks a friend's restore
//!   locator up only with the grant held here.
//! - `restore_rendezvous_grants_sent`, keyed by contact account: the locator key of the grant
//!   this device queued for that contact, so a grant goes once per friendship, again only when
//!   the key changes, and again after the contact is forgotten and accepted anew.
//!
//! Each holds one row per contact under [`MAX_RESTORE_RENDEZVOUS_GRANTS`]. A row that does not
//! read back is treated as absent: at worst a grant is sent again or a lookup is skipped.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::ids::{AccountId, DeviceId};
use hub_crypto::SealedRendezvousGrant;
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata, WriteTransaction};

use crate::{Store, StoreResult, schema};

/// Per-store cap on each table's rows: one per contact, far below this.
pub const MAX_RESTORE_RENDEZVOUS_GRANTS: usize = 4_096;

const HELD_VALUE_VERSION: u16 = 2;
/// version(2) + holder(32) + device(32) + generation(4) + locator key(32) + two sealed secrets,
/// each an encapsulated key (32) and a ciphertext (48).
const HELD_VALUE_BYTES: usize = 2 + 32 + 32 + 4 + 32 + 2 * (32 + 48);

impl Store {
    /// The sealed grant `owner` gave the local account `local`, if this store holds one.
    pub fn restore_rendezvous_grant(
        &self,
        local: AccountId,
        owner: AccountId,
    ) -> StoreResult<Option<SealedRendezvousGrant>> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_HELD)?;
        let Some(value) = table.get(owner.as_bytes().as_slice())? else {
            return Ok(None);
        };
        Ok(decode_held(owner, value.value()).filter(|sealed| sealed.holder == local))
    }

    /// Keeps `sealed`, replacing an older grant of the same owner. A new owner past
    /// [`MAX_RESTORE_RENDEZVOUS_GRANTS`] is not kept; returns whether it was.
    pub fn keep_restore_rendezvous_grant(
        &self,
        sealed: &SealedRendezvousGrant,
    ) -> StoreResult<bool> {
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let kept = keep_held_grant_in_write(&write, sealed)?;
        write.commit()?;
        Ok(kept)
    }

    /// How many friends' grants this store holds.
    pub fn restore_rendezvous_grants_held_count(&self) -> StoreResult<u64> {
        let read = self.database().begin_read()?;
        Ok(read
            .open_table(schema::RESTORE_RENDEZVOUS_GRANTS_HELD)?
            .len()?)
    }

    /// Forgets every held grant whose owner is not in `accepted` or is blocked by `local`, and
    /// every row that does not read back; returns how many went. A store holding none reads one
    /// table length and writes nothing.
    pub fn prune_restore_rendezvous_grants_held(
        &self,
        local: AccountId,
        accepted: &BTreeSet<AccountId>,
    ) -> StoreResult<usize> {
        let owners = {
            let read = self.database().begin_read()?;
            let table = read.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_HELD)?;
            if table.is_empty()? {
                return Ok(0);
            }
            let mut owners = Vec::new();
            for row in table.iter()? {
                let (key, value) = row?;
                let owner = <[u8; 32]>::try_from(key.value())
                    .ok()
                    .map(AccountId::from_bytes);
                let readable = owner
                    .and_then(|owner| decode_held(owner, value.value()))
                    .is_some_and(|sealed| sealed.holder == local);
                owners.push((key.value().to_vec(), owner, readable));
            }
            owners
        };
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let mut forgotten = 0;
        for (key, owner, readable) in owners {
            let keep = match owner {
                Some(owner) if readable && accepted.contains(&owner) => {
                    !crate::account_blocks::is_blocked_in_write(&write, local, owner)?
                }
                _ => false,
            };
            if !keep
                && write
                    .open_table(schema::RESTORE_RENDEZVOUS_GRANTS_HELD)?
                    .remove(key.as_slice())?
                    .is_some()
            {
                forgotten += 1;
            }
        }
        if forgotten == 0 {
            write.abort()?;
        } else {
            write.commit()?;
        }
        Ok(forgotten)
    }

    /// Forgets the grant `owner` gave, if held; returns whether one went.
    pub fn forget_restore_rendezvous_grant(&self, owner: AccountId) -> StoreResult<bool> {
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let removed = write
            .open_table(schema::RESTORE_RENDEZVOUS_GRANTS_HELD)?
            .remove(owner.as_bytes().as_slice())?
            .is_some();
        if removed {
            write.commit()?;
        } else {
            write.abort()?;
        }
        Ok(removed)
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

/// Keeps `sealed` in `write` (see [`Store::keep_restore_rendezvous_grant`]).
pub(crate) fn keep_held_grant_in_write(
    write: &WriteTransaction,
    sealed: &SealedRendezvousGrant,
) -> StoreResult<bool> {
    let mut table = write.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_HELD)?;
    let exists = table.get(sealed.owner.as_bytes().as_slice())?.is_some();
    if !exists && table.len()? >= MAX_RESTORE_RENDEZVOUS_GRANTS as u64 {
        return Ok(false);
    }
    table.insert(
        sealed.owner.as_bytes().as_slice(),
        encode_held(sealed).as_slice(),
    )?;
    Ok(true)
}

fn encode_held(sealed: &SealedRendezvousGrant) -> [u8; HELD_VALUE_BYTES] {
    let mut value = [0_u8; HELD_VALUE_BYTES];
    let mut offset = 0;
    let mut put = |bytes: &[u8]| {
        value[offset..offset + bytes.len()].copy_from_slice(bytes);
        offset += bytes.len();
    };
    put(&HELD_VALUE_VERSION.to_be_bytes());
    put(sealed.holder.as_bytes());
    put(sealed.device_id.as_bytes());
    put(&sealed.device_generation.to_be_bytes());
    put(&sealed.locator_key);
    put(&sealed.seal_key.0);
    put(&sealed.seal_key.1);
    put(&sealed.holder_secret.0);
    put(&sealed.holder_secret.1);
    value
}

/// The row of `owner`'s grant; `None` for any other layout, such as an unsealed row an
/// unreleased build wrote.
fn decode_held(owner: AccountId, value: &[u8]) -> Option<SealedRendezvousGrant> {
    let value: &[u8; HELD_VALUE_BYTES] = value.try_into().ok()?;
    let mut offset = 0;
    let mut take = |len: usize| {
        let bytes = &value[offset..offset + len];
        offset += len;
        bytes
    };
    if u16::from_be_bytes(take(2).try_into().ok()?) != HELD_VALUE_VERSION {
        return None;
    }
    let holder = AccountId::from_bytes(take(32).try_into().ok()?);
    let device_id = DeviceId::from_bytes(take(32).try_into().ok()?);
    let device_generation = u32::from_be_bytes(take(4).try_into().ok()?);
    let locator_key = take(32).try_into().ok()?;
    let seal_key = (take(32).try_into().ok()?, take(48).try_into().ok()?);
    let holder_secret = (take(32).try_into().ok()?, take(48).try_into().ok()?);
    Some(SealedRendezvousGrant {
        owner,
        holder,
        locator_key,
        device_id,
        device_generation,
        seal_key,
        holder_secret,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        codec::OpaqueExtensions, restore_locator::RestoreRendezvousGrant, wire::WireVersion,
    };
    use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};

    struct Counter(u8);
    impl EntropySource for Counter {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            for byte in destination {
                self.0 = self.0.wrapping_add(1);
                *byte = self.0;
            }
            Ok(())
        }
    }

    fn grant(owner: u8, holder: u8, key: u8) -> RestoreRendezvousGrant {
        RestoreRendezvousGrant {
            version: WireVersion::new(),
            owner: AccountId::from_bytes([owner; 32]),
            holder: AccountId::from_bytes([holder; 32]),
            locator_key: [key; 32],
            seal_key: [key.wrapping_add(0x40); 32],
            holder_secret: [key.wrapping_add(0x80); 32],
            ext: OpaqueExtensions::default(),
        }
    }

    fn device() -> DeviceKeyBundle {
        DeviceKeyBundle::generate(1, &mut Counter(3)).unwrap()
    }

    fn sealed(device: &DeviceKeyBundle, grant: &RestoreRendezvousGrant) -> SealedRendezvousGrant {
        hub_crypto::seal_rendezvous_grant(device, grant, &mut Counter(70)).unwrap()
    }

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack
            .windows(needle.len())
            .any(|window| window == needle)
    }

    /// A held grant is kept sealed to this device: the stored row holds neither secret, and only
    /// this device opens it.
    #[test]
    fn held_grants_are_sealed_kept_replaced_and_read_only_for_their_holder() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let device = device();
        let local = AccountId::from_bytes([2; 32]);
        let owner = AccountId::from_bytes([1; 32]);
        assert_eq!(store.restore_rendezvous_grant(local, owner).unwrap(), None);
        assert!(
            store
                .keep_restore_rendezvous_grant(&sealed(&device, &grant(1, 2, 7)))
                .unwrap()
        );
        assert!(
            store
                .keep_restore_rendezvous_grant(&sealed(&device, &grant(1, 2, 8)))
                .unwrap()
        );
        drop(store);
        let store = Store::open(Some(temp.path())).unwrap();
        let held = store
            .restore_rendezvous_grant(local, owner)
            .unwrap()
            .unwrap();
        assert_eq!(
            hub_crypto::open_rendezvous_grant(&device, &held).unwrap(),
            grant(1, 2, 8)
        );
        let read = store.database().begin_read().unwrap();
        let table = read
            .open_table(schema::RESTORE_RENDEZVOUS_GRANTS_HELD)
            .unwrap();
        let row = table.get(owner.as_bytes().as_slice()).unwrap().unwrap();
        assert!(!contains(row.value(), &grant(1, 2, 8).seal_key));
        assert!(!contains(row.value(), &grant(1, 2, 8).holder_secret));
        drop((row, table, read));
        assert_eq!(
            store
                .restore_rendezvous_grant(AccountId::from_bytes([3; 32]), owner)
                .unwrap(),
            None,
            "a grant for another holder is not this account's"
        );
    }

    /// A held grant goes once its owner is no longer an accepted contact, or is blocked.
    #[test]
    fn held_grants_of_former_or_blocked_friends_are_pruned() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let device = device();
        let local = AccountId::from_bytes([2; 32]);
        for owner in [1, 4, 5] {
            store
                .keep_restore_rendezvous_grant(&sealed(&device, &grant(owner, 2, owner)))
                .unwrap();
        }
        let blocked = AccountId::from_bytes([5; 32]);
        {
            let write = store.database().begin_write().unwrap();
            crate::account_blocks::replace_in_write(
                &write,
                local,
                &BTreeMap::from([(blocked, hub_core::ids::OperationId::from_bytes([9; 32]))]),
            )
            .unwrap();
            write.commit().unwrap();
        }
        let accepted = BTreeSet::from([AccountId::from_bytes([1; 32]), blocked]);
        assert_eq!(
            store
                .prune_restore_rendezvous_grants_held(local, &accepted)
                .unwrap(),
            2
        );
        assert_eq!(store.restore_rendezvous_grants_held_count().unwrap(), 1);
        assert!(
            store
                .restore_rendezvous_grant(local, AccountId::from_bytes([1; 32]))
                .unwrap()
                .is_some()
        );
        assert_eq!(
            store
                .prune_restore_rendezvous_grants_held(local, &accepted)
                .unwrap(),
            0
        );
        assert!(
            store
                .forget_restore_rendezvous_grant(AccountId::from_bytes([1; 32]))
                .unwrap()
        );
        assert_eq!(store.restore_rendezvous_grants_held_count().unwrap(), 0);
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
        assert_eq!(store.schema_version().unwrap(), 126);
        assert!(store.restore_rendezvous_grants_sent().unwrap().is_empty());
        assert_eq!(store.profile_card_publications().unwrap().len(), 1);
        let device = device();
        assert!(
            store
                .keep_restore_rendezvous_grant(&sealed(&device, &grant(1, 2, 7)))
                .unwrap()
        );
        drop(store);
        let store = Store::open(Some(directory.path())).unwrap();
        assert!(
            store
                .restore_rendezvous_grant(
                    AccountId::from_bytes([2; 32]),
                    AccountId::from_bytes([1; 32])
                )
                .unwrap()
                .is_some()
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
