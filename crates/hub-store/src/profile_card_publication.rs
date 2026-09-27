//! Which profile card this device last queued for each accepted contact
//! (plan slice S47a): per contact account, the profile revision and the
//! manifest of the card handed to the outbox, whose retry and mailbox copy
//! deliver it. `hub-app`'s profile publication is the only writer: it queues
//! a card for a contact whose row differs from the current profile, records
//! it here in the same step, and forgets the row of a contact that is no
//! longer accepted, so a later acceptance sends the card again.

use std::collections::BTreeMap;

use hub_core::ids::{AccountId, ManifestId};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

const VALUE_VERSION: u16 = 1;
/// Version, profile revision and manifest id.
const VALUE_BYTES: usize = size_of::<u16>() + size_of::<u64>() + ManifestId::BYTE_LEN;

/// Per-store cap on publication rows: one per accepted contact, far below
/// this, kept as a hard ceiling.
pub const MAX_PROFILE_CARD_PUBLICATIONS: usize = 4_096;

/// The card last queued for one contact: its profile revision and the
/// manifest it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfileCardPublication {
    pub profile_revision: u64,
    pub manifest_id: ManifestId,
}

impl Store {
    /// The card last queued for every contact, by contact account.
    pub fn profile_card_publications(
        &self,
    ) -> Result<BTreeMap<AccountId, ProfileCardPublication>, ProfileCardPublicationError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::PROFILE_CARD_PUBLICATIONS)
            .map_err(StoreError::from)?;
        let mut rows = BTreeMap::new();
        for row in table.iter().map_err(StoreError::from)? {
            let (key, value) = row.map_err(StoreError::from)?;
            let (account_id, publication) = decode_row(key.value(), value.value())?;
            rows.insert(account_id, publication);
        }
        Ok(rows)
    }

    /// Records `publication` as the card last queued for `peer`, waiting for
    /// the disk. Refuses a new row once the table holds
    /// [`MAX_PROFILE_CARD_PUBLICATIONS`].
    pub fn record_profile_card_publication(
        &self,
        peer: AccountId,
        publication: ProfileCardPublication,
    ) -> Result<(), ProfileCardPublicationError> {
        if publication.profile_revision == 0 {
            return Err(ProfileCardPublicationError::InvalidPublication);
        }
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        {
            let mut table = write
                .open_table(schema::PROFILE_CARD_PUBLICATIONS)
                .map_err(StoreError::from)?;
            let exists = table
                .get(peer.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .is_some();
            if !exists
                && table.len().map_err(StoreError::from)? >= MAX_PROFILE_CARD_PUBLICATIONS as u64
            {
                return Err(ProfileCardPublicationError::QuotaExceeded);
            }
            table
                .insert(
                    peer.as_bytes().as_slice(),
                    encode_value(publication).as_slice(),
                )
                .map_err(StoreError::from)?;
        }
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }

    /// Forgets the rows of `peers`, waiting for the disk; returns how many
    /// went.
    pub fn forget_profile_card_publications(
        &self,
        peers: &[AccountId],
    ) -> Result<usize, ProfileCardPublicationError> {
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        let forgotten = {
            let mut table = write
                .open_table(schema::PROFILE_CARD_PUBLICATIONS)
                .map_err(StoreError::from)?;
            let mut forgotten = 0;
            for peer in peers {
                if table
                    .remove(peer.as_bytes().as_slice())
                    .map_err(StoreError::from)?
                    .is_some()
                {
                    forgotten += 1;
                }
            }
            forgotten
        };
        if forgotten == 0 {
            write.abort().map_err(StoreError::from)?;
        } else {
            write.commit().map_err(StoreError::from)?;
        }
        Ok(forgotten)
    }
}

fn encode_value(publication: ProfileCardPublication) -> [u8; VALUE_BYTES] {
    let mut value = [0_u8; VALUE_BYTES];
    value[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    value[2..10].copy_from_slice(&publication.profile_revision.to_be_bytes());
    value[10..].copy_from_slice(publication.manifest_id.as_bytes());
    value
}

fn decode_row(
    key: &[u8],
    value: &[u8],
) -> Result<(AccountId, ProfileCardPublication), ProfileCardPublicationError> {
    let key: [u8; AccountId::BYTE_LEN] = key
        .try_into()
        .map_err(|_| ProfileCardPublicationError::Corrupt)?;
    let value: [u8; VALUE_BYTES] = value
        .try_into()
        .map_err(|_| ProfileCardPublicationError::Corrupt)?;
    let mut version = [0_u8; 2];
    version.copy_from_slice(&value[..2]);
    let mut revision = [0_u8; 8];
    revision.copy_from_slice(&value[2..10]);
    let mut manifest_id = [0_u8; ManifestId::BYTE_LEN];
    manifest_id.copy_from_slice(&value[10..]);
    let profile_revision = u64::from_be_bytes(revision);
    if u16::from_be_bytes(version) != VALUE_VERSION || profile_revision == 0 {
        return Err(ProfileCardPublicationError::Corrupt);
    }
    Ok((
        AccountId::from_bytes(key),
        ProfileCardPublication {
            profile_revision,
            manifest_id: ManifestId::from_bytes(manifest_id),
        },
    ))
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read()?;
    let table = read.open_table(schema::PROFILE_CARD_PUBLICATIONS)?;
    if table.len()? > MAX_PROFILE_CARD_PUBLICATIONS as u64 {
        return Err(StoreError::Corrupt(
            "profile card publication table exceeds its bound",
        ));
    }
    for row in table.iter()? {
        let (key, value) = row?;
        decode_row(key.value(), value.value())
            .map_err(|_| StoreError::Corrupt("profile card publication row is invalid"))?;
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum ProfileCardPublicationError {
    #[error("profile card publication names no profile revision")]
    InvalidPublication,
    #[error("profile card publication table is full")]
    QuotaExceeded,
    #[error("profile card publication table is corrupt")]
    Corrupt,
    #[error(transparent)]
    Store(#[from] StoreError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publications_are_recorded_replaced_and_forgotten() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let (first, second) = (
            AccountId::from_bytes([3; 32]),
            AccountId::from_bytes([4; 32]),
        );
        let publication = |revision, manifest| ProfileCardPublication {
            profile_revision: revision,
            manifest_id: ManifestId::from_bytes([manifest; 32]),
        };

        store
            .record_profile_card_publication(first, publication(1, 7))
            .unwrap();
        store
            .record_profile_card_publication(second, publication(1, 7))
            .unwrap();
        store
            .record_profile_card_publication(first, publication(2, 8))
            .unwrap();
        assert!(matches!(
            store.record_profile_card_publication(first, publication(0, 8)),
            Err(ProfileCardPublicationError::InvalidPublication)
        ));
        drop(store);
        let store = Store::open(Some(temp.path())).unwrap();
        assert_eq!(
            store.profile_card_publications().unwrap(),
            BTreeMap::from([(first, publication(2, 8)), (second, publication(1, 7))])
        );

        assert_eq!(
            store
                .forget_profile_card_publications(&[second, AccountId::from_bytes([9; 32])])
                .unwrap(),
            1
        );
        assert_eq!(
            store.profile_card_publications().unwrap(),
            BTreeMap::from([(first, publication(2, 8))])
        );
    }
}
