//! Additive, local restore freshness observations, scoped to the J1 binding.
use hub_core::{mailbox::ids::StoreId, sibling_locator::SiblingLocatorRecoveryHead};
use redb::{ReadableDatabase, ReadableTable};

use crate::{AccountBackupAdoptionError, RestoreDecisionIdentity, Store, StoreError, schema};

const PREFIX: &[u8] = b"verified-recovery-head/1/";
const ROW_BYTES: usize = 41;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Floor {
    revision: u64,
    // None is a conflict at this revision. Only a strictly newer head resolves it.
    record_id: Option<[u8; 32]>,
}

impl Floor {
    fn decode(row: &[u8]) -> Result<Self, StoreError> {
        let corrupt = || StoreError::Corrupt("verified recovery head");
        let (revision, flag, record_id) = split_row(row).ok_or_else(corrupt)?;
        let revision = u64::from_be_bytes(revision);
        let record_id = match flag {
            0 => Some(record_id),
            1 if record_id == [0; 32] => None,
            _ => return Err(corrupt()),
        };
        if revision == 0 {
            return Err(corrupt());
        }
        Ok(Self {
            revision,
            record_id,
        })
    }

    fn encode(self) -> [u8; ROW_BYTES] {
        let mut row = [0; ROW_BYTES];
        let (revision, tail) = row.split_at_mut(8);
        let (flag, record_id) = tail.split_at_mut(1);
        revision.copy_from_slice(&self.revision.to_be_bytes());
        flag.copy_from_slice(&[u8::from(self.record_id.is_none())]);
        record_id.copy_from_slice(&self.record_id.unwrap_or_default());
        row
    }

    fn refuses(self, candidate: SiblingLocatorRecoveryHead) -> bool {
        match self.record_id {
            Some(record_id) => SiblingLocatorRecoveryHead {
                store: candidate.store,
                revision: self.revision,
                record_id,
            }
            .refuses(candidate.store, candidate.record_id, candidate.revision),
            None => candidate.revision <= self.revision,
        }
    }

    fn observe(self, incoming: SiblingLocatorRecoveryHead) -> Self {
        if incoming.revision > self.revision {
            Self::from(incoming)
        } else if incoming.revision == self.revision && self.refuses(incoming) {
            Self {
                revision: self.revision,
                record_id: None,
            }
        } else {
            self
        }
    }
}

fn split_row(row: &[u8]) -> Option<([u8; 8], u8, [u8; 32])> {
    let (revision, tail) = row.split_at_checked(8)?;
    let (flag, id) = tail.split_first()?;
    Some((revision.try_into().ok()?, *flag, id.try_into().ok()?))
}

impl From<SiblingLocatorRecoveryHead> for Floor {
    fn from(head: SiblingLocatorRecoveryHead) -> Self {
        Self {
            revision: head.revision,
            record_id: Some(head.record_id),
        }
    }
}

fn prefix(identity: RestoreDecisionIdentity) -> Vec<u8> {
    [PREFIX, &identity.anchor_key()].concat()
}

fn key(identity: RestoreDecisionIdentity, store: StoreId) -> Vec<u8> {
    [prefix(identity).as_slice(), store.as_bytes()].concat()
}

fn read_floor(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: &[u8],
) -> Result<Option<Floor>, StoreError> {
    table
        .get(key)?
        .map(|row| Floor::decode(row.value()))
        .transpose()
}

impl Store {
    /// Records a head from an opened sibling locator or verified recovery record.
    /// Returns whether the head stands after the write, including conflict detection.
    pub fn observe_verified_recovery_head(
        &self,
        identity: RestoreDecisionIdentity,
        head: SiblingLocatorRecoveryHead,
    ) -> Result<bool, AccountBackupAdoptionError> {
        if head.revision == 0 {
            return Err(StoreError::Corrupt("verified recovery revision").into());
        }
        let write = crate::durable_write(&self.database())?;
        if self
            .account_backup_adoptions()
            .restore_identity(identity.owner)?
            != identity
        {
            return Err(AccountBackupAdoptionError::Changed);
        }
        let stands = {
            let mut table = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
            if crate::account_backup_adoption::bind_pending(self, &mut table)?
                .is_some_and(|bound| bound != identity)
            {
                return Err(AccountBackupAdoptionError::Changed);
            }
            let key = key(identity, head.store);
            let held = read_floor(&table, &key)?;
            let next = held.map_or_else(|| Floor::from(head), |floor| floor.observe(head));
            if Some(next) != held {
                table.insert(key.as_slice(), next.encode().as_slice())?;
            }
            !next.refuses(head)
        };
        write.commit()?;
        Ok(stands)
    }

    /// Checks a previously opened record against the durable per-store observation.
    pub fn verified_recovery_head_refuses(
        &self,
        identity: RestoreDecisionIdentity,
        head: SiblingLocatorRecoveryHead,
    ) -> Result<bool, AccountBackupAdoptionError> {
        if self
            .account_backup_adoptions()
            .restore_identity(identity.owner)?
            != identity
        {
            return Err(AccountBackupAdoptionError::Changed);
        }
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        Ok(
            read_floor(&table, &key(identity, head.store))?
                .is_some_and(|floor| floor.refuses(head)),
        )
    }
}

/// Called by the restore journal's existing abandonment transaction for its exact binding.
pub(crate) fn abandon_in_write(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    identity: RestoreDecisionIdentity,
) -> Result<(), StoreError> {
    let prefix = prefix(identity);
    for key in super::prefixed_keys(table, &prefix)? {
        if key.len() == prefix.len() + 16 {
            match read_floor(table, &key) {
                Ok(Some(_)) => {
                    table.remove(key.as_slice())?;
                }
                Ok(None) | Err(StoreError::Corrupt(_)) => {}
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mailbox::test_support::{Entropy, TestAccount};
    use hub_crypto::{VaultPassword, VaultRecord};

    fn stage_pending(store: &Store, test: &TestAccount, nonce: u8) -> RestoreDecisionIdentity {
        let password = VaultPassword::new("test-verified-recovery-heads");
        let mut entropy = Entropy(nonce);
        let root =
            VaultRecord::seal_root_password(&test.mnemonic, &password, &mut entropy).unwrap();
        let device = VaultRecord::seal_device_password(
            test.account(),
            &test.device,
            &test.endpoint,
            &password,
            &mut entropy,
        )
        .unwrap();
        let pending = crate::PendingAccountRestore::new(
            root,
            device,
            test.account(),
            test.device.device_id(),
            test.device.generation(),
            test.endpoint.endpoint_id(),
            [nonce; 32],
        )
        .unwrap();
        store.stage_account_restore(&pending).unwrap();
        store
            .account_backup_adoptions()
            .restore_identity(test.account())
            .unwrap()
    }

    #[test]
    fn verified_heads_pending_reopen_keeps_s12_and_the_equal_revision_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let app = Store::open(Some(dir.path())).unwrap();
        let account = TestAccount::new(39);
        let binding = stage_pending(&app, &account, 17);
        let s12 = SiblingLocatorRecoveryHead {
            store: StoreId::from_bytes([1; 16]),
            revision: 12,
            record_id: [12; 32],
        };
        let s11 = SiblingLocatorRecoveryHead {
            revision: 11,
            record_id: [11; 32],
            ..s12
        };
        let fork = SiblingLocatorRecoveryHead {
            record_id: [31; 32],
            ..s12
        };
        let other = SiblingLocatorRecoveryHead {
            store: StoreId::from_bytes([2; 16]),
            ..s11
        };
        assert!(!app.verified_recovery_head_refuses(binding, s11).unwrap());
        assert!(app.observe_verified_recovery_head(binding, s12).unwrap());
        drop(app);

        let app = Store::open(Some(dir.path())).unwrap();
        let current = app
            .account_backup_adoptions()
            .restore_identity(account.account())
            .unwrap();
        assert_eq!(binding, current);
        assert!(!app.observe_verified_recovery_head(binding, s11).unwrap());
        assert!(app.observe_verified_recovery_head(binding, other).unwrap());
        {
            let interrupted = crate::durable_write(&app.database()).unwrap();
            let mut table = interrupted
                .open_table(schema::RESTORE_BACKUP_SEARCH)
                .unwrap();
            table
                .insert(
                    key(binding, s12.store).as_slice(),
                    Floor::from(s11).encode().as_slice(),
                )
                .unwrap();
        }
        assert!(app.verified_recovery_head_refuses(binding, s11).unwrap());
        assert!(!app.observe_verified_recovery_head(binding, fork).unwrap());
        drop(app);
        let app = Store::open(Some(dir.path())).unwrap();
        assert!(app.verified_recovery_head_refuses(binding, s12).unwrap());
        assert!(app.verified_recovery_head_refuses(binding, fork).unwrap());
        assert!(!app.verified_recovery_head_refuses(binding, other).unwrap());

        app.abandon_account_restore().unwrap();
        let next = stage_pending(&app, &account, 19);
        assert_ne!(next, binding);
        assert!(app.observe_verified_recovery_head(binding, s12).is_err());
        assert!(!app.verified_recovery_head_refuses(next, s11).unwrap());
        let read = app.database().begin_read().unwrap();
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH).unwrap();
        assert!(
            table
                .get(key(binding, s12.store).as_slice())
                .unwrap()
                .is_none()
        );
        assert!(
            table
                .get(key(binding, other.store).as_slice())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn verified_heads_preserve_malformed_row_and_keep_other_sources_usable() {
        let dir = tempfile::tempdir().unwrap();
        let app = Store::open(Some(dir.path())).unwrap();
        let binding = stage_pending(&app, &TestAccount::new(40), 21);
        let head = SiblingLocatorRecoveryHead {
            store: StoreId::from_bytes([1; 16]),
            revision: 12,
            record_id: [12; 32],
        };
        let damaged = b"torn test row".as_slice();
        let key = key(binding, head.store);
        let write = crate::durable_write(&app.database()).unwrap();
        {
            let mut table = write.open_table(schema::RESTORE_BACKUP_SEARCH).unwrap();
            table.insert(key.as_slice(), damaged).unwrap();
        }
        write.commit().unwrap();
        drop(app);
        let app = Store::open(Some(dir.path())).unwrap();
        assert!(app.verified_recovery_head_refuses(binding, head).is_err());
        assert!(app.observe_verified_recovery_head(binding, head).is_err());
        let other = SiblingLocatorRecoveryHead {
            store: StoreId::from_bytes([2; 16]),
            ..head
        };
        assert!(app.observe_verified_recovery_head(binding, other).unwrap());
        let read = app.database().begin_read().unwrap();
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH).unwrap();
        assert_eq!(table.get(key.as_slice()).unwrap().unwrap().value(), damaged);
    }
}
