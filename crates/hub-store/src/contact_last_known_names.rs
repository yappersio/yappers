//! #181/#200: each friend's last known display name, from a request it carried or from the
//! restored backup. Device-local display data, never authority: the friend list shows it until
//! the friend's signed profile card arrives. An adoption adds the copy's names to the ones
//! held (R-M3: a held name wins) and writes the set in one go, at most
//! `MAX_RELATIONSHIP_PEERS` rows.
use std::collections::BTreeMap;

use hub_core::{ids::AccountId, limits::DISPLAY_NAME_BYTES};
use redb::ReadableDatabase;

use crate::{Store, StoreError, schema};

fn key(owner: AccountId, peer: AccountId) -> [u8; 64] {
    let mut key = [0; 64];
    key[..32].copy_from_slice(owner.as_bytes());
    key[32..].copy_from_slice(peer.as_bytes());
    key
}

fn owner_range(owner: AccountId) -> ([u8; 64], [u8; 64]) {
    (
        key(owner, AccountId::from_bytes([0; 32])),
        key(owner, AccountId::from_bytes([255; 32])),
    )
}

/// A name a row may hold: non-empty UTF-8 within the profile display-name bound.
fn valid(name: &str) -> bool {
    !name.is_empty() && name.len() <= DISPLAY_NAME_BYTES
}

impl Store {
    /// The owner's friends' last known names, by friend.
    pub fn contact_last_known_names(
        &self,
        owner: AccountId,
    ) -> Result<BTreeMap<AccountId, String>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::CONTACT_LAST_KNOWN_NAMES)?;
        let (lower, upper) = owner_range(owner);
        let mut names = BTreeMap::new();
        for row in table
            .range::<&[u8]>(lower.as_slice()..=upper.as_slice())?
            .take(hub_core::limits::MAX_RELATIONSHIP_PEERS)
        {
            let (key, value) = row?;
            let peer = key
                .value()
                .get(32..)
                .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
                .map(AccountId::from_bytes)
                .ok_or(StoreError::Corrupt("contact last known name key"))?;
            let name = std::str::from_utf8(value.value())
                .ok()
                .filter(|name| valid(name))
                .ok_or(StoreError::Corrupt("contact last known name"))?;
            names.insert(peer, name.to_owned());
        }
        Ok(names)
    }

    /// Keeps `name` as `owner`'s last known name of `peer`, e.g. the one its accepted request
    /// carried (#200). An empty or past-the-bound name, and the owner itself, writes nothing.
    pub fn remember_contact_last_known_name(
        &self,
        owner: AccountId,
        peer: AccountId,
        name: &str,
    ) -> Result<(), StoreError> {
        if peer == owner || !valid(name) {
            return Ok(());
        }
        let write = crate::durable_write(&self.database())?;
        {
            let mut table = write.open_table(schema::CONTACT_LAST_KNOWN_NAMES)?;
            table.insert(key(owner, peer).as_slice(), name.as_bytes())?;
        }
        write.commit()?;
        Ok(())
    }

    /// Forgets the names of `peers`, friends no longer: one write, none when `peers` is empty.
    pub fn forget_contact_last_known_names(
        &self,
        owner: AccountId,
        peers: &[AccountId],
    ) -> Result<(), StoreError> {
        if peers.is_empty() {
            return Ok(());
        }
        let write = crate::durable_write(&self.database())?;
        {
            let mut table = write.open_table(schema::CONTACT_LAST_KNOWN_NAMES)?;
            for peer in peers {
                table.remove(key(owner, *peer).as_slice())?;
            }
        }
        write.commit()?;
        Ok(())
    }

    /// Replaces the owner's whole set with `names` in one write. Names that are empty or
    /// past the display-name bound, and the owner itself, are left out.
    pub fn replace_contact_last_known_names(
        &self,
        owner: AccountId,
        names: &BTreeMap<AccountId, String>,
    ) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        {
            let mut table = write.open_table(schema::CONTACT_LAST_KNOWN_NAMES)?;
            let (lower, upper) = owner_range(owner);
            table.retain_in(lower.as_slice()..=upper.as_slice(), |_, _| false)?;
            for (peer, name) in names
                .iter()
                .filter(|(peer, name)| **peer != owner && valid(name))
                .take(hub_core::limits::MAX_RELATIONSHIP_PEERS)
            {
                table.insert(key(owner, *peer).as_slice(), name.as_bytes())?;
            }
        }
        write.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; 32])
    }

    #[test]
    fn a_remembered_name_keeps_until_forgotten_and_ignores_unusable_ones() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (owner, peer) = (account(1), account(2));
        store
            .remember_contact_last_known_name(owner, peer, "Alice")
            .unwrap();
        store
            .remember_contact_last_known_name(owner, account(3), "")
            .unwrap();
        store
            .remember_contact_last_known_name(owner, owner, "Me")
            .unwrap();
        assert_eq!(
            store.contact_last_known_names(owner).unwrap(),
            BTreeMap::from([(peer, "Alice".to_owned())])
        );
        store
            .forget_contact_last_known_names(owner, &[peer])
            .unwrap();
        assert!(store.contact_last_known_names(owner).unwrap().is_empty());
    }

    #[test]
    fn a_restore_replaces_the_owner_s_names_and_keeps_others() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (owner, other) = (account(1), account(2));
        store
            .replace_contact_last_known_names(
                other,
                &BTreeMap::from([(account(3), "Kept".to_owned())]),
            )
            .unwrap();
        store
            .replace_contact_last_known_names(
                owner,
                &BTreeMap::from([
                    (account(3), "Julia".to_owned()),
                    (account(4), "Old".to_owned()),
                ]),
            )
            .unwrap();
        store
            .replace_contact_last_known_names(
                owner,
                &BTreeMap::from([
                    (account(3), "Julia".to_owned()),
                    (account(5), String::new()),
                    (owner, "Me".to_owned()),
                    (account(6), "x".repeat(DISPLAY_NAME_BYTES + 1)),
                ]),
            )
            .unwrap();
        assert_eq!(
            store.contact_last_known_names(owner).unwrap(),
            BTreeMap::from([(account(3), "Julia".to_owned())])
        );
        assert_eq!(
            store.contact_last_known_names(other).unwrap(),
            BTreeMap::from([(account(3), "Kept".to_owned())])
        );

        store
            .forget_contact_last_known_names(owner, &[account(3)])
            .unwrap();
        assert!(store.contact_last_known_names(owner).unwrap().is_empty());
        assert_eq!(store.contact_last_known_names(other).unwrap().len(), 1);
    }
}
