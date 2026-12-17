//! Additive, local restore freshness observations, scoped to the J1 binding.
use hub_core::{
    account_backup::AccountBackupVersion, mailbox::ids::StoreId,
    sibling_locator::SiblingLocatorRecoveryHead,
};
use redb::{ReadableDatabase, ReadableTable};

use crate::{AccountBackupAdoptionError, RestoreDecisionIdentity, Store, StoreError, schema};

const PREFIX: &[u8] = b"verified-recovery-head/1/";
const WITNESS_PREFIX: &[u8] = b"verified-recovery-witness/1/";
const PENDING_PREFIX: &[u8] = b"verified-recovery-promotion/1/";
const OPENED_PREFIX: &[u8] = b"verified-recovery-job/1/";
const BACKUP_PREFIX: &[u8] = b"verified-recovery-backup/1/";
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
struct Promotion<'a> {
    expected: Option<&'a [u8]>,
    evidence: &'a [u8],
    backup: Option<AccountBackupVersion>,
}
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

fn bound_key(prefix: &[u8], identity: RestoreDecisionIdentity, suffix: &[u8]) -> Vec<u8> {
    [prefix, identity.anchor_key().as_slice(), suffix].concat()
}

impl Store {
    /// Interrupt a test immediately after persisting a checked promotion intent.
    #[cfg(feature = "test-support")]
    pub fn interrupt_recovery_promotion_for_test(
        &self,
        identity: RestoreDecisionIdentity,
        head: SiblingLocatorRecoveryHead,
    ) -> Result<(), AccountBackupAdoptionError> {
        self.stage_recovery_promotion(identity, head, None)
    }

    fn check_recovery_identity(
        &self,
        identity: RestoreDecisionIdentity,
    ) -> Result<(), AccountBackupAdoptionError> {
        if self
            .account_backup_adoptions()
            .restore_identity(identity.owner)?
            != identity
        {
            return Err(AccountBackupAdoptionError::Changed);
        }
        Ok(())
    }

    fn recovery_write<T>(
        &self,
        identity: RestoreDecisionIdentity,
        edit: impl FnOnce(
            &mut redb::Table<'_, &'static [u8], &'static [u8]>,
        ) -> Result<T, AccountBackupAdoptionError>,
    ) -> Result<T, AccountBackupAdoptionError> {
        let write = crate::durable_write(&self.database())?;
        self.check_recovery_identity(identity)?;
        let result = {
            let mut table = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
            if crate::account_backup_adoption::bind_pending(self, &mut table)?
                .is_some_and(|bound| bound != identity)
            {
                return Err(AccountBackupAdoptionError::Changed);
            }
            edit(&mut table)?
        };
        write.commit()?;
        Ok(result)
    }

    /// Remembers an exact opened staging job before reconciliation can fail or be cancelled.
    pub fn remember_opened_recovery_job(
        &self,
        identity: RestoreDecisionIdentity,
        job: [u8; 16],
    ) -> Result<(), AccountBackupAdoptionError> {
        self.recovery_write(identity, |table| {
            let key = bound_key(OPENED_PREFIX, identity, &job);
            let held = table.get(key.as_slice())?.map(|row| row.value() == b"\x01");
            match held {
                Some(false) => return Err(StoreError::Corrupt("verified recovery job").into()),
                Some(true) => {}
                None => {
                    table.insert(key.as_slice(), b"\x01".as_slice())?;
                }
            }
            Ok(())
        })
    }

    /// Pending staging jobs in the exact restore attempt.
    pub fn opened_recovery_jobs(
        &self,
        identity: RestoreDecisionIdentity,
    ) -> Result<Vec<[u8; 16]>, AccountBackupAdoptionError> {
        self.check_recovery_identity(identity)?;
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        let prefix = bound_key(OPENED_PREFIX, identity, &[]);
        let mut jobs = Vec::new();
        for row in table.range(prefix.as_slice()..)? {
            let (key, value) = row?;
            let Some(job) = key.value().strip_prefix(prefix.as_slice()) else {
                break;
            };
            if value.value() != b"\x01" {
                return Err(StoreError::Corrupt("verified recovery job").into());
            }
            jobs.push(
                job.try_into()
                    .map_err(|_| StoreError::Corrupt("verified recovery job key"))?,
            );
        }
        Ok(jobs)
    }

    /// Retires exact jobs once their signed evidence and admission decision are durable.
    pub fn settle_opened_recovery_jobs(
        &self,
        identity: RestoreDecisionIdentity,
        jobs: &[[u8; 16]],
    ) -> Result<(), AccountBackupAdoptionError> {
        if jobs.is_empty() {
            return Ok(());
        }
        self.recovery_write(identity, |table| {
            for job in jobs {
                let key = bound_key(OPENED_PREFIX, identity, job);
                if table
                    .get(key.as_slice())?
                    .is_some_and(|row| row.value() == b"\x01")
                {
                    table.remove(key.as_slice())?;
                }
            }
            Ok(())
        })
    }

    /// Records a head from an opened sibling locator.
    pub fn observe_verified_recovery_head(
        &self,
        identity: RestoreDecisionIdentity,
        head: SiblingLocatorRecoveryHead,
    ) -> Result<bool, AccountBackupAdoptionError> {
        self.update_verified_recovery_head(identity, head, None)
    }

    #[cfg(test)]
    fn promote_verified_recovery_head(
        &self,
        identity: RestoreDecisionIdentity,
        head: SiblingLocatorRecoveryHead,
        history: &hub_viewbase::ValidatedGovernanceClosure,
    ) -> Result<bool, AccountBackupAdoptionError> {
        let (_, expected) = self.verified_recovery_witness_snapshot(identity, Some(head.store))?;
        let evidence = self.encode_verified_recovery_witness(identity, history)?;
        self.promote_checked_recovery_head(identity, head, expected.as_deref(), &evidence, None)
    }

    /// Promotes the verified head, witness and observed backup version in one write.
    pub fn promote_checked_recovery_head(
        &self,
        identity: RestoreDecisionIdentity,
        head: SiblingLocatorRecoveryHead,
        expected: Option<&[u8]>,
        evidence: &[u8],
        backup: Option<AccountBackupVersion>,
    ) -> Result<bool, AccountBackupAdoptionError> {
        self.stage_recovery_promotion(identity, head, Some(expected))?;
        self.update_verified_recovery_head(
            identity,
            head,
            Some(Promotion {
                expected,
                evidence,
                backup,
            }),
        )
    }

    fn stage_recovery_promotion(
        &self,
        identity: RestoreDecisionIdentity,
        head: SiblingLocatorRecoveryHead,
        expected: Option<Option<&[u8]>>,
    ) -> Result<(), AccountBackupAdoptionError> {
        if head.revision == 0 {
            return Err(StoreError::Corrupt("verified recovery revision").into());
        }
        self.recovery_write(identity, |table| {
            if let Some(expected) = expected
                && table
                    .get(witness_key(identity, Some(head.store)).as_slice())?
                    .as_ref()
                    .map(|row| row.value())
                    != expected
            {
                return Err(AccountBackupAdoptionError::Changed);
            }
            let pending = pending_key(identity, head.store);
            let observed = merge_floors(
                read_floor(table, &key(identity, head.store))?,
                read_floor(table, &pending)?,
            );
            let next = observed.map_or_else(|| Floor::from(head), |floor| floor.observe(head));
            if Some(next) != observed {
                table.insert(pending.as_slice(), next.encode().as_slice())?;
            }
            Ok(())
        })
    }

    fn update_verified_recovery_head(
        &self,
        identity: RestoreDecisionIdentity,
        head: SiblingLocatorRecoveryHead,
        promotion: Option<Promotion<'_>>,
    ) -> Result<bool, AccountBackupAdoptionError> {
        if head.revision == 0 {
            return Err(StoreError::Corrupt("verified recovery revision").into());
        }
        self.recovery_write(identity, |table| {
            let key = key(identity, head.store);
            let pending = pending_key(identity, head.store);
            let held = read_floor(table, &key)?;
            let observed = if promotion.is_some() {
                merge_floors(held, read_floor(table, &pending)?)
            } else {
                held
            };
            if promotion.is_some() && observed.is_some_and(|floor| head.revision < floor.revision) {
                return Ok(false);
            }
            let next = observed.map_or_else(|| Floor::from(head), |floor| floor.observe(head));
            let stands = !next.refuses(head);
            if let Some(Promotion {
                expected,
                evidence,
                backup,
            }) = promotion
            {
                if stands {
                    put_witness(
                        table,
                        &witness_key(identity, Some(head.store)),
                        expected,
                        evidence,
                    )?;
                    if let Some(version) = backup {
                        put_backup(table, identity, version)?;
                    }
                }
                table.remove(pending.as_slice())?;
            }
            if Some(next) != held {
                table.insert(key.as_slice(), next.encode().as_slice())?;
            }
            Ok(stands)
        })
    }

    /// Identifies strict replays early, leaving equal-revision conflicts for the publisher check.
    pub fn verified_recovery_head_is_older(
        &self,
        identity: RestoreDecisionIdentity,
        head: SiblingLocatorRecoveryHead,
    ) -> Result<bool, AccountBackupAdoptionError> {
        Ok(self
            .read_recovery_floor(identity, head.store)?
            .is_some_and(|floor| head.revision < floor.revision))
    }

    /// Checks an opened record against its durable observations.
    pub fn verified_recovery_head_refuses(
        &self,
        identity: RestoreDecisionIdentity,
        head: SiblingLocatorRecoveryHead,
    ) -> Result<bool, AccountBackupAdoptionError> {
        Ok(self
            .read_recovery_floor(identity, head.store)?
            .is_some_and(|floor| floor.refuses(head)))
    }

    fn read_recovery_floor(
        &self,
        identity: RestoreDecisionIdentity,
        store: StoreId,
    ) -> Result<Option<Floor>, AccountBackupAdoptionError> {
        self.check_recovery_identity(identity)?;
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        Ok(merge_floors(
            read_floor(&table, &key(identity, store))?,
            read_floor(&table, &pending_key(identity, store))?,
        ))
    }

    /// Reports still-conflicting observations, including stores that were unreachable this pass.
    pub fn verified_locator_conflicts(
        &self,
        identity: RestoreDecisionIdentity,
    ) -> Result<bool, AccountBackupAdoptionError> {
        self.check_recovery_identity(identity)?;
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        for prefix in [prefix(identity), pending_prefix(identity)] {
            for row in table.range(prefix.as_slice()..)? {
                let (row_key, _) = row?;
                let Some(suffix) = row_key.value().strip_prefix(prefix.as_slice()) else {
                    break;
                };
                let store = StoreId::from_bytes(
                    suffix
                        .try_into()
                        .map_err(|_| StoreError::Corrupt("verified recovery head key"))?,
                );
                if merge_floors(
                    read_floor(&table, &key(identity, store))?,
                    read_floor(&table, &pending_key(identity, store))?,
                )
                .is_some_and(|floor| floor.record_id.is_none())
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Reads signed evidence for the attempt or its last accepted store record.
    pub fn verified_recovery_witness(
        &self,
        identity: RestoreDecisionIdentity,
        source: Option<StoreId>,
    ) -> Result<Option<Operations>, AccountBackupAdoptionError> {
        self.verified_recovery_witness_snapshot(identity, source)
            .map(|(operations, _)| operations)
    }

    /// Reads signed evidence and its exact compare-and-swap bytes outside the writer.
    pub fn verified_recovery_witness_snapshot(
        &self,
        identity: RestoreDecisionIdentity,
        source: Option<StoreId>,
    ) -> Result<(Option<Operations>, Option<Vec<u8>>), AccountBackupAdoptionError> {
        self.check_recovery_identity(identity)?;
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        let bytes = table
            .get(witness_key(identity, source).as_slice())?
            .map(|row| row.value().to_vec());
        Ok((bytes.as_deref().map(decode_witness).transpose()?, bytes))
    }

    /// Prepares signed history before taking the owner fence or Store writer.
    pub fn encode_verified_recovery_witness(
        &self,
        identity: RestoreDecisionIdentity,
        history: &hub_viewbase::ValidatedGovernanceClosure,
    ) -> Result<Vec<u8>, AccountBackupAdoptionError> {
        if history.account_id() != identity.owner {
            return Err(AccountBackupAdoptionError::Changed);
        }
        Ok(encode_witness(history)?)
    }

    /// Saves the merged witness only if its previous bytes are still current.
    pub fn retain_checked_recovery_witness(
        &self,
        identity: RestoreDecisionIdentity,
        expected: Option<&[u8]>,
        bytes: &[u8],
    ) -> Result<(), AccountBackupAdoptionError> {
        self.recovery_write(identity, |table| {
            put_witness(table, &witness_key(identity, None), expected, bytes)
        })
    }

    #[cfg(test)]
    fn recovery_backup_observation(
        &self,
        identity: RestoreDecisionIdentity,
    ) -> Result<Option<AccountBackupVersion>, AccountBackupAdoptionError> {
        self.check_recovery_identity(identity)?;
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        Ok(mailbox_anchor(&table, identity)?)
    }
}

pub(crate) fn mailbox_anchor(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    identity: RestoreDecisionIdentity,
) -> Result<Option<AccountBackupVersion>, StoreError> {
    table
        .get(bound_key(BACKUP_PREFIX, identity, &[]).as_slice())?
        .map(|row| decode_backup(row.value()))
        .transpose()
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
    expected: Option<&[u8]>,
    evidence: &[u8],
) -> Result<(), AccountBackupAdoptionError> {
    if table.get(key)?.as_ref().map(|row| row.value()) != expected {
        return Err(AccountBackupAdoptionError::Changed);
    }
    if expected != Some(evidence) {
        table.insert(key, evidence)?;
    }
    Ok(())
}

fn decode_backup(row: &[u8]) -> Result<AccountBackupVersion, StoreError> {
    let (version, rest) = postcard::take_from_bytes(row)
        .map_err(|_| StoreError::Corrupt("verified recovery backup"))?;
    if !rest.is_empty() {
        return Err(StoreError::Corrupt("verified recovery backup"));
    }
    Ok(version)
}

fn put_backup(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    identity: RestoreDecisionIdentity,
    version: AccountBackupVersion,
) -> Result<(), StoreError> {
    let key = bound_key(BACKUP_PREFIX, identity, &[]);
    let old = mailbox_anchor(table, identity)?;
    if old.is_none_or(|old| version > old) {
        let row = postcard::to_allocvec(&version)
            .map_err(|_| StoreError::Corrupt("verified recovery backup"))?;
        table.insert(key.as_slice(), row.as_slice())?;
    }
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
    let opened = bound_key(OPENED_PREFIX, identity, &[]);
    for key in super::prefixed_keys(table, &opened)? {
        if key.len() == opened.len() + 16
            && table
                .get(key.as_slice())?
                .is_some_and(|row| row.value() == b"\x01")
        {
            table.remove(key.as_slice())?;
        }
    }
    let backup = bound_key(BACKUP_PREFIX, identity, &[]);
    if table
        .get(backup.as_slice())?
        .is_some_and(|row| decode_backup(row.value()).is_ok())
    {
        table.remove(backup.as_slice())?;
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
        assert!(app.verified_locator_conflicts(binding).unwrap());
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
        app.stage_recovery_promotion(binding, s13, None).unwrap();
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

    #[test]
    fn verified_heads_stale_witness_cannot_overwrite_a_new_removal() {
        use hub_core::{governance::GovernanceRefs, wire::SparseMerkleRoot};
        let fixture = crate::mailbox::test_support::Fixture::new();
        let store = &fixture.store;
        let account = fixture.local.account();
        let identity = store
            .account_backup_adoptions()
            .restore_identity(account)
            .unwrap();
        let prior = hub_viewbase::ValidatedGovernanceClosure::validate(
            account,
            fixture.local.authority.operations().iter().cloned(),
        )
        .unwrap();
        let prior_bytes = store
            .encode_verified_recovery_witness(identity, &prior)
            .unwrap();
        store
            .retain_checked_recovery_witness(identity, None, &prior_bytes)
            .unwrap();
        let (_, stale) = store
            .verified_recovery_witness_snapshot(identity, None)
            .unwrap();
        let removal = fixture
            .local
            .root
            .revoke_device_with_lanes(
                fixture.sibling.device_id(),
                1,
                0,
                None,
                SparseMerkleRoot::from_bytes([0; 32]),
                None,
                GovernanceRefs::new(fixture.local.authority.governance_heads().to_vec()).unwrap(),
                2,
                1,
            )
            .unwrap();
        let updated = hub_viewbase::ValidatedGovernanceClosure::validate(
            account,
            prior.operations().iter().cloned().chain([removal]),
        )
        .unwrap();
        let updated_bytes = store
            .encode_verified_recovery_witness(identity, &updated)
            .unwrap();
        store
            .retain_checked_recovery_witness(identity, stale.as_deref(), &updated_bytes)
            .unwrap();
        assert!(matches!(
            store.retain_checked_recovery_witness(identity, stale.as_deref(), &prior_bytes),
            Err(AccountBackupAdoptionError::Changed)
        ));
        assert_eq!(
            store
                .verified_recovery_witness(identity, None)
                .unwrap()
                .unwrap(),
            updated.operations()
        );
    }

    #[test]
    fn verified_heads_promotion_fences_a_live_review_and_admission_after_reopen() {
        use crate::account_backup_test_vectors::{BASE, hex_blob};
        use crate::{BackupDecisionIntent, BackupDecisionMode, BackupSettingsDisposition,
            RestoreAttemptSource, RestoreBackupSearchWindow};
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let mut owner = TestAccount::new(43);
        owner.mnemonic = hub_crypto::AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about"
        ).unwrap();
        owner.root = owner.mnemonic.derive_root_signing_key().unwrap();
        let authorization = owner.root.authorize_device(&owner.device, owner.endpoint.endpoint_id(),
            hub_core::governance::GovernanceRefs::new(vec![]).unwrap(), 0).unwrap();
        let identity = stage_pending(&store, &owner, 24);
        store.write_restore_backup_search_window(RestoreBackupSearchWindow {
            opened_ms: 1, until_ms: 100, skipped: false, started_empty: false,
        }).unwrap();
        let blob = hex_blob(BASE);
        let review = |store: &Store| store.account_backup_adoptions().review_decision(
            owner.account(), &blob, &[], BackupDecisionMode::Restore {
                source: RestoreAttemptSource::Friend, defer: false,
            }, BackupDecisionIntent::Current, BackupSettingsDisposition::KeepLocal
        ).unwrap();
        let before = review(&store);
        let history = hub_viewbase::ValidatedGovernanceClosure::validate(
            owner.account(),
            [authorization],
        )
        .unwrap();
        let bytes = store
            .encode_verified_recovery_witness(identity, &history)
            .unwrap();
        let mut head = SiblingLocatorRecoveryHead {
            store: StoreId::from_bytes([1; 16]),
            revision: 12,
            record_id: [12; 32],
        };
        let high = AccountBackupVersion {
            counter: 100,
            author_device_id: owner.device.device_id(),
        };
        assert!(
            store
                .promote_checked_recovery_head(identity, head, None, &bytes, Some(high))
                .unwrap()
        );
        assert!(store.account_backup_adoptions().begin_reviewed(&before, &blob, &[], 2).is_err());
        head.revision = 13;
        head.record_id = [13; 32];
        assert!(
            store
                .promote_checked_recovery_head(
                    identity,
                    head,
                    Some(&bytes),
                    &bytes,
                    Some(AccountBackupVersion { counter: 8, ..high }),
                )
                .unwrap()
        );
        drop(store);
        let store = Store::open(Some(dir.path())).unwrap();
        assert_eq!(
            store.recovery_backup_observation(identity).unwrap(),
            Some(high)
        );
        let after = review(&store);
        assert_eq!(after.newest_known(), Some(high));
        assert!(store.account_backup_adoptions().begin_reviewed(&after, &blob, &[], 2).is_err());
        assert!(store.account_backup_adoptions().pending(owner.account()).unwrap().is_none());
    }

    #[test]
    fn verified_heads_process_stop_reopens_pending_evidence() {
        const CHILD_DIR: &str = "J9_VERIFIED_HEADS_CHILD_DIR";
        const TEST: &str = "restore_backup_search::verified_heads::tests::verified_heads_process_stop_reopens_pending_evidence";
        let owner = TestAccount::new(44);
        let s12 = SiblingLocatorRecoveryHead {
            store: StoreId::from_bytes([1; 16]),
            revision: 12,
            record_id: [12; 32],
        };
        let backup = AccountBackupVersion {
            counter: 100,
            author_device_id: owner.device.device_id(),
        };
        // Store tests normally create a process-local key. Give both processes
        // the same disposable fixture key and still open the encrypted Store.
        let fixture_key =
            hub_crypto::data_at_rest::DataAtRestKey::generate(&mut Entropy(95)).unwrap();
        if let Some(directory) = std::env::var_os(CHILD_DIR) {
            let directory = std::path::PathBuf::from(directory);
            crate::data_key::use_key_for_test(&directory, &fixture_key);
            let store = Store::open(Some(&directory)).unwrap();
            let identity = stage_pending(&store, &owner, 25);
            assert!(
                store
                    .verified_recovery_witness(identity, None)
                    .unwrap()
                    .is_none()
            );
            let history = hub_viewbase::ValidatedGovernanceClosure::validate(
                owner.account(),
                owner.authority.operations().iter().cloned(),
            )
            .unwrap();
            let bytes = store
                .encode_verified_recovery_witness(identity, &history)
                .unwrap();
            assert!(
                store
                    .promote_checked_recovery_head(identity, s12, None, &bytes, Some(backup))
                    .unwrap()
            );
            store
                .remember_opened_recovery_job(identity, [13; 16])
                .unwrap();
            store
                .stage_recovery_promotion(
                    identity,
                    SiblingLocatorRecoveryHead {
                        revision: 13,
                        record_id: [13; 32],
                        ..s12
                    },
                    Some(Some(&bytes)),
                )
                .unwrap();
            std::fs::write(directory.join("promotion-staged"), b"ready").unwrap();
            loop {
                std::thread::park();
            }
        }

        let dir = tempfile::tempdir().unwrap();
        crate::data_key::use_key_for_test(dir.path(), &fixture_key);
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST])
            .env(CHILD_DIR, dir.path())
            .spawn()
            .unwrap();
        let checkpoint = dir.path().join("promotion-staged");
        let end = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while !checkpoint.exists() && std::time::Instant::now() < end {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let ready = checkpoint.exists();
        let _ = child.kill();
        let status = child.wait().unwrap();
        assert!(ready);
        assert!(!status.success());
        for _ in 0..2 {
            let store = Store::open(Some(dir.path())).unwrap();
            let identity = store
                .account_backup_adoptions()
                .restore_identity(owner.account())
                .unwrap();
            assert!(store.verified_recovery_head_refuses(identity, s12).unwrap());
            assert_eq!(store.opened_recovery_jobs(identity).unwrap(), [[13; 16]]);
            assert_eq!(
                store.recovery_backup_observation(identity).unwrap(),
                Some(backup)
            );
            assert_eq!(store.account_backup_adoptions().restore_anchor(identity).unwrap(), Some(backup));
        }
    }

    #[test]
    fn verified_heads_failed_first_promotion_write_keeps_the_opened_job() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        let dir = tempfile::tempdir().unwrap();
        let full = Arc::new(AtomicBool::new(false));
        let store = Store::open_with_write_fault(dir.path(), Arc::clone(&full)).unwrap();
        let test = TestAccount::new(45);
        let identity = stage_pending(&store, &test, 26);
        let history = hub_viewbase::ValidatedGovernanceClosure::validate(
            test.account(),
            test.authority.operations().iter().cloned(),
        )
        .unwrap();
        let witness = store
            .encode_verified_recovery_witness(identity, &history)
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
        assert!(
            store
                .promote_checked_recovery_head(identity, s12, None, &witness, None)
                .unwrap()
        );
        store
            .remember_opened_recovery_job(identity, [13; 16])
            .unwrap();
        full.store(true, Ordering::Release);
        assert!(
            store
                .promote_checked_recovery_head(identity, s13, Some(&witness), &witness, None)
                .is_err()
        );
        full.store(false, Ordering::Release);
        drop(store);
        let store = Store::open(Some(dir.path())).unwrap();
        assert_eq!(store.opened_recovery_jobs(identity).unwrap(), [[13; 16]]);
        let read = store.database().begin_read().unwrap();
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH).unwrap();
        assert!(
            table
                .get(pending_key(identity, s13.store).as_slice())
                .unwrap()
                .is_none()
        );
    }
}
