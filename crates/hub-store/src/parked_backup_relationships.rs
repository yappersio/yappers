//! R-H1: a friend's relationship document a backup adoption could not merge. Nothing of that
//! pair reached the account's documents, so this device's next backup would hold nothing of
//! it, and a buddy would trade the richer copy for it. The copy's original signed records are
//! parked here instead, and every export carries them until a later adoption merges the pair.
//!
//! One row per owner and peer: a format byte, then the relationship as the copy held it. A row
//! this build cannot read is dropped on read; it was a copy of signed records, never authority.
use std::collections::BTreeSet;

use hub_core::{account_state_export::ExportRelationship, ids::AccountId};
use redb::ReadableDatabase;

use crate::{Store, StoreError, schema};

const ROW_FORMAT: u8 = 1;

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

fn decode(bytes: &[u8]) -> Option<ExportRelationship> {
    let (format, body) = bytes.split_first()?;
    (*format == ROW_FORMAT)
        .then(|| postcard::from_bytes(body).ok())
        .flatten()
}

impl Store {
    /// The relationships parked for `owner`, by peer.
    pub fn parked_backup_relationships(
        &self,
        owner: AccountId,
    ) -> Result<Vec<ExportRelationship>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::PARKED_BACKUP_RELATIONSHIPS)?;
        let (lower, upper) = owner_range(owner);
        let mut parked = Vec::new();
        for row in table.range::<&[u8]>(lower.as_slice()..=upper.as_slice())? {
            let (_, value) = row?;
            if let Some(relationship) = decode(value.value()) {
                parked.push(relationship);
            }
        }
        Ok(parked)
    }

    /// Parks `relationships` for `owner`, each replacing what was parked for its peer.
    pub fn park_backup_relationships(
        &self,
        owner: AccountId,
        relationships: &[ExportRelationship],
    ) -> Result<(), StoreError> {
        if relationships.is_empty() {
            return Ok(());
        }
        let write = crate::durable_write(&self.database())?;
        {
            let mut table = write.open_table(schema::PARKED_BACKUP_RELATIONSHIPS)?;
            for relationship in relationships {
                let mut row = vec![ROW_FORMAT];
                row.extend(
                    postcard::to_allocvec(relationship)
                        .map_err(|_| StoreError::Corrupt("parked backup relationship"))?,
                );
                table.insert(
                    key(owner, relationship.descriptor.peer_account).as_slice(),
                    row.as_slice(),
                )?;
            }
        }
        write.commit()?;
        Ok(())
    }

    /// Forgets what was parked for `peers`, whose pairs merged since.
    pub fn unpark_backup_relationships(
        &self,
        owner: AccountId,
        peers: &BTreeSet<AccountId>,
    ) -> Result<(), StoreError> {
        if peers.is_empty() {
            return Ok(());
        }
        let write = crate::durable_write(&self.database())?;
        {
            let mut table = write.open_table(schema::PARKED_BACKUP_RELATIONSHIPS)?;
            for peer in peers {
                table.remove(key(owner, *peer).as_slice())?;
            }
        }
        write.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use hub_core::{bounded::BoundedVec, document::RelationshipDocumentIdBody, wire::WireVersion};

    use super::*;

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; 32])
    }

    fn relationship(owner: AccountId, peer: AccountId, generation: u32) -> ExportRelationship {
        ExportRelationship {
            descriptor: RelationshipDocumentIdBody {
                version: WireVersion::new(),
                owner_account: owner,
                peer_account: peer,
                generation,
            },
            records: BoundedVec::new(Vec::new()).unwrap(),
            peer_governance: BoundedVec::new(Vec::new()).unwrap(),
            peer_manifests: BoundedVec::new(Vec::new()).unwrap(),
        }
    }

    #[test]
    fn a_parked_pair_reads_back_until_it_merges_and_a_newer_copy_replaces_it() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (owner, first, second) = (account(1), account(2), account(3));
        store
            .park_backup_relationships(
                owner,
                &[
                    relationship(owner, first, 1),
                    relationship(owner, second, 1),
                ],
            )
            .unwrap();
        store
            .park_backup_relationships(owner, &[relationship(owner, first, 2)])
            .unwrap();
        let parked = store.parked_backup_relationships(owner).unwrap();
        assert_eq!(parked.len(), 2);
        assert_eq!(
            parked[0].descriptor.generation, 2,
            "the newer copy's pair replaces it"
        );
        assert!(
            store
                .parked_backup_relationships(account(9))
                .unwrap()
                .is_empty()
        );
        store
            .unpark_backup_relationships(owner, &BTreeSet::from([first]))
            .unwrap();
        let parked = store.parked_backup_relationships(owner).unwrap();
        assert_eq!(parked.len(), 1);
        assert_eq!(parked[0].descriptor.peer_account, second);
    }
}
