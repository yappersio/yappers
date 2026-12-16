//! Additive, local restore freshness observations, scoped to the J1 binding.
use hub_core::{mailbox::ids::StoreId, sibling_locator::SiblingLocatorRecoveryHead};
use redb::{ReadableDatabase, ReadableTable};

use crate::{AccountBackupAdoptionError, RestoreDecisionIdentity, Store, StoreError, schema};

const PREFIX: &[u8] = b"verified-recovery-head/1/";
const WITNESS_PREFIX: &[u8] = b"verified-recovery-witness/1/";
const PENDING_PREFIX: &[u8] = b"verified-recovery-promotion/1/";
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
        self.merge(Self::from(incoming))
    }

    fn merge(self, incoming: Self) -> Self {
        if incoming.revision > self.revision {
            incoming
        } else if incoming.revision == self.revision && self.record_id != incoming.record_id {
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

fn pending_prefix(identity: RestoreDecisionIdentity) -> Vec<u8> {
    [PENDING_PREFIX, &identity.anchor_key()].concat()
}

fn pending_key(identity: RestoreDecisionIdentity, store: StoreId) -> Vec<u8> {
    [pending_prefix(identity).as_slice(), store.as_bytes()].concat()
}

fn key(identity: RestoreDecisionIdentity, store: StoreId) -> Vec<u8> {
    [prefix(identity).as_slice(), store.as_bytes()].concat()
}

fn witness_prefix(identity: RestoreDecisionIdentity) -> Vec<u8> {
    [WITNESS_PREFIX, &identity.anchor_key()].concat()
}

fn witness_key(identity: RestoreDecisionIdentity, source: Option<StoreId>) -> Vec<u8> {
    let mut key = witness_prefix(identity);
    if let Some(store) = source {
        key.extend_from_slice(store.as_bytes());
    }
    key
}

type Operations = Vec<hub_core::governance::GovernanceEnvelope>;
const MAX_WITNESS_BYTES: usize =
    hub_core::hub_card_governance_bootstrap::MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES;

fn decode_witness(bytes: &[u8]) -> Result<Operations, StoreError> {
    if bytes.len() > MAX_WITNESS_BYTES {
        return Err(StoreError::Corrupt("verified recovery witness size"));
    }
    let (operations, rest) = postcard::take_from_bytes::<Operations>(bytes)
        .map_err(|_| StoreError::Corrupt("verified recovery witness"))?;
    if !rest.is_empty() || operations.is_empty() {
        return Err(StoreError::Corrupt("verified recovery witness"));
    }
    Ok(operations)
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
    /// Records a head from an opened sibling locator.
    /// Returns whether the head stands after the write, including conflict detection.
    pub fn observe_verified_recovery_head(
        &self,
        identity: RestoreDecisionIdentity,
        head: SiblingLocatorRecoveryHead,
    ) -> Result<bool, AccountBackupAdoptionError> {
        self.update_verified_recovery_head(identity, head, None)
    }

    /// Records an eligible record head and its exact signed history atomically.
    /// The caller verifies descent and publisher eligibility under all gathered evidence.
    pub fn promote_verified_recovery_head(
        &self,
        identity: RestoreDecisionIdentity,
        head: SiblingLocatorRecoveryHead,
        history: &hub_viewbase::ValidatedGovernanceClosure,
    ) -> Result<bool, AccountBackupAdoptionError> {
        if history.account_id() != identity.owner {
            return Err(AccountBackupAdoptionError::Changed);
        }
        // Keep the rejected prefix ineligible even if the following writer fails.
        self.stage_recovery_promotion(identity, head)?;
        self.update_verified_recovery_head(identity, head, Some(history))
    }

    fn stage_recovery_promotion(
        &self,
        identity: RestoreDecisionIdentity,
        head: SiblingLocatorRecoveryHead,
    ) -> Result<(), AccountBackupAdoptionError> {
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
        {
            let mut table = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
            if crate::account_backup_adoption::bind_pending(self, &mut table)?
                .is_some_and(|bound| bound != identity)
            {
                return Err(AccountBackupAdoptionError::Changed);
            }
            let pending = pending_key(identity, head.store);
            let saved = read_floor(&table, &key(identity, head.store))?;
            let held = read_floor(&table, &pending)?;
            let observed = merge_floors(saved, held);
            let next = observed.map_or_else(|| Floor::from(head), |floor| floor.observe(head));
            if Some(next) != observed {
                table.insert(pending.as_slice(), next.encode().as_slice())?;
            }
        }
        write.commit()?;
        Ok(())
    }

    fn update_verified_recovery_head(
        &self,
        identity: RestoreDecisionIdentity,
        head: SiblingLocatorRecoveryHead,
        history: Option<&hub_viewbase::ValidatedGovernanceClosure>,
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
        let evidence_key = witness_key(identity, Some(head.store));
        let evidence = history.map(encode_witness).transpose()?;
        let stands = {
            let mut table = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
            if crate::account_backup_adoption::bind_pending(self, &mut table)?
                .is_some_and(|bound| bound != identity)
            {
                return Err(AccountBackupAdoptionError::Changed);
            }
            let key = key(identity, head.store);
            let held = read_floor(&table, &key)?;
            let pending = pending_key(identity, head.store);
            let observed = if evidence.is_some() {
                merge_floors(held, read_floor(&table, &pending)?)
            } else {
                held
            };
            if evidence.is_some() && observed.is_some_and(|floor| head.revision < floor.revision) {
                return Ok(false);
            }
            let next = observed.map_or_else(|| Floor::from(head), |floor| floor.observe(head));
            let stands = !next.refuses(head);
            if let Some(evidence) = evidence {
                if stands {
                    put_witness(&mut table, &evidence_key, &evidence)?;
                }
                if head.revision >= next.revision {
                    table.remove(pending.as_slice())?;
                }
            }
            if Some(next) != held {
                table.insert(key.as_slice(), next.encode().as_slice())?;
            }
            stands
        };
        write.commit()?;
        Ok(stands)
    }

    /// Identifies strict replays early while allowing equal-revision records to
    /// contribute an authenticated conflict after publisher verification.
    pub fn verified_recovery_head_is_older(
        &self,
        identity: RestoreDecisionIdentity,
        head: SiblingLocatorRecoveryHead,
    ) -> Result<bool, AccountBackupAdoptionError> {
        self.with_verified_recovery_floor(identity, head, |floor| head.revision < floor.revision)
    }

    /// Checks a previously opened record against the durable per-store observation.
    pub fn verified_recovery_head_refuses(
        &self,
        identity: RestoreDecisionIdentity,
        head: SiblingLocatorRecoveryHead,
    ) -> Result<bool, AccountBackupAdoptionError> {
        self.with_verified_recovery_floor(identity, head, |floor| floor.refuses(head))
    }

    fn with_verified_recovery_floor(
        &self,
        identity: RestoreDecisionIdentity,
        head: SiblingLocatorRecoveryHead,
        refuses: impl FnOnce(Floor) -> bool,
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
        let observed = read_floor(&table, &key(identity, head.store))?;
        let pending = read_floor(&table, &pending_key(identity, head.store))?;
        Ok(merge_floors(observed, pending).is_some_and(refuses))
    }

    /// Reads signed evidence for the exact attempt or its last accepted store record.
    pub fn verified_recovery_witness(
        &self,
        identity: RestoreDecisionIdentity,
        source: Option<StoreId>,
    ) -> Result<Option<Operations>, AccountBackupAdoptionError> {
        if self
            .account_backup_adoptions()
            .restore_identity(identity.owner)?
            != identity
        {
            return Err(AccountBackupAdoptionError::Changed);
        }
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        Ok(table
            .get(witness_key(identity, source).as_slice())?
            .map(|row| decode_witness(row.value()))
            .transpose()?)
    }

    /// Retains fully verified governance even if no reached publisher can install control.
    pub fn retain_verified_recovery_witness(
        &self,
        identity: RestoreDecisionIdentity,
        history: &hub_viewbase::ValidatedGovernanceClosure,
    ) -> Result<(), AccountBackupAdoptionError> {
        if history.account_id() != identity.owner {
            return Err(AccountBackupAdoptionError::Changed);
        }
        let bytes = encode_witness(history)?;
        let write = crate::durable_write(&self.database())?;
        if self
            .account_backup_adoptions()
            .restore_identity(identity.owner)?
            != identity
        {
            return Err(AccountBackupAdoptionError::Changed);
        }
        {
            let mut table = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
            if crate::account_backup_adoption::bind_pending(self, &mut table)?
                .is_some_and(|bound| bound != identity)
            {
                return Err(AccountBackupAdoptionError::Changed);
            }
            put_witness(&mut table, &witness_key(identity, None), &bytes)?;
        }
        write.commit()?;
        Ok(())
    }
}

fn encode_witness(
    history: &hub_viewbase::ValidatedGovernanceClosure,
) -> Result<Vec<u8>, StoreError> {
    let bytes = postcard::to_allocvec(&history.operations())
        .map_err(|_| StoreError::Corrupt("verified recovery witness"))?;
    if bytes.len() > MAX_WITNESS_BYTES {
        return Err(StoreError::Corrupt("verified recovery witness size"));
    }
    Ok(bytes)
}

fn merge_floors(saved: Option<Floor>, pending: Option<Floor>) -> Option<Floor> {
    match (saved, pending) {
        (Some(saved), Some(pending)) => Some(saved.merge(pending)),
        (saved, pending) => saved.or(pending),
    }
}

fn put_witness(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    key: &[u8],
    evidence: &[u8],
) -> Result<(), StoreError> {
    if let Some(old) = table.get(key)? {
        if old.value() == evidence {
            return Ok(());
        }
        // A present row that does not decode stays available for repair.
        decode_witness(old.value())?;
    }
    table.insert(key, evidence)?;
    Ok(())
}

/// Called by the restore journal's existing abandonment transaction for its exact binding.
pub(crate) fn abandon_in_write(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    identity: RestoreDecisionIdentity,
) -> Result<(), StoreError> {
    for prefix in [prefix(identity), pending_prefix(identity)] {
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
    }
    let witnesses = witness_prefix(identity);
    for key in super::prefixed_keys(table, &witnesses)? {
        if (key.len() == witnesses.len() || key.len() == witnesses.len() + 16)
            && table
                .get(key.as_slice())?
                .is_some_and(|row| decode_witness(row.value()).is_ok())
        {
            table.remove(key.as_slice())?;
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

    #[test]
    fn verified_heads_interrupted_promotion_blocks_only_its_store_after_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let app = Store::open(Some(dir.path())).unwrap();
        let owner = TestAccount::new(41);
        let binding = stage_pending(&app, &owner, 22);
        let current = hub_viewbase::ValidatedGovernanceClosure::validate(
            owner.account(),
            owner.authority.operations().iter().cloned(),
        )
        .unwrap();
        let s12 = SiblingLocatorRecoveryHead {
            store: StoreId::from_bytes([1; 16]),
            revision: 12,
            record_id: [12; 32],
        };
        let s13 = SiblingLocatorRecoveryHead {
            revision: 13,
            record_id: [13; 32],
            ..s12
        };
        let other = SiblingLocatorRecoveryHead {
            store: StoreId::from_bytes([2; 16]),
            ..s12
        };
        assert!(
            app.promote_verified_recovery_head(binding, s12, &current)
                .unwrap()
        );
        app.stage_recovery_promotion(binding, s13).unwrap();
        // A committed intent followed by a failed write is indistinguishable
        // from a process stopping at this boundary.
        {
            let interrupted = crate::durable_write(&app.database()).unwrap();
            let mut table = interrupted
                .open_table(schema::RESTORE_BACKUP_SEARCH)
                .unwrap();
            table
                .insert(
                    key(binding, s12.store).as_slice(),
                    Floor::from(s13).encode().as_slice(),
                )
                .unwrap();
        }
        drop(app);
        for _ in 0..2 {
            let app = Store::open(Some(dir.path())).unwrap();
            assert!(app.verified_recovery_head_refuses(binding, s12).unwrap());
            assert!(!app.verified_recovery_head_refuses(binding, other).unwrap());
            assert_eq!(
                app.verified_recovery_witness(binding, Some(s12.store))
                    .unwrap()
                    .unwrap(),
                current.operations(),
            );
        }
        let app = Store::open(Some(dir.path())).unwrap();
        assert!(
            app.promote_verified_recovery_head(binding, s13, &current)
                .unwrap()
        );
        assert!(!app.verified_recovery_head_refuses(binding, s13).unwrap());
        let read = app.database().begin_read().unwrap();
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH).unwrap();
        assert!(
            table
                .get(pending_key(binding, s12.store).as_slice())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn verified_heads_damaged_window_leaves_normal_account_open() {
        let crate::mailbox::test_support::Fixture {
            directory,
            store,
            local,
            ..
        } = crate::mailbox::test_support::Fixture::new();
        let owner = local.account();
        store
            .write_raw_restore_backup_search_window(b"damaged test window")
            .unwrap();
        drop(store);
        let store = Store::open(Some(directory.path())).unwrap();
        assert_eq!(store.local_identity().unwrap().unwrap().account_id(), owner);
        let identity = store
            .account_backup_adoptions()
            .restore_identity(owner)
            .unwrap();
        let head = SiblingLocatorRecoveryHead {
            store: StoreId::from_bytes([1; 16]),
            revision: 1,
            record_id: [1; 32],
        };
        assert!(
            store
                .observe_verified_recovery_head(identity, head)
                .unwrap()
        );
        assert!(store.restore_backup_search_window().is_err());
    }
}
