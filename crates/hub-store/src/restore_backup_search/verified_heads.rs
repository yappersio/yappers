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
const OPENED_PREFIX: &[u8] = b"verified-recovery-job/3/";
const SEQUENCE_PREFIX: &[u8] = b"verified-recovery-sequence/1/";
const INPUT_PREFIX: &[u8] = b"verified-recovery-input/1/";
const MISSING_PREFIX: &[u8] = b"verified-recovery-parent/1/";
const ORDER_PREFIX: &[u8] = b"verified-recovery-order/2/";
const CURSOR_PREFIX: &[u8] = b"verified-recovery-deferred/1/";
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
/// bound: object -- one verified head's bootstrap proof, bounded by the wire closure.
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

// This index is an optimization only. A hit always retries the entire
// verified union. Neither the marker nor its absence establishes authority.
fn wake_for_parents(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    identity: RestoreDecisionIdentity,
    supplied: &[hub_core::ids::GovernanceOpId],
) -> Result<bool, AccountBackupAdoptionError> {
    let prefix = bound_key(MISSING_PREFIX, identity, &[]);
    let waiting = table
        .range(prefix.as_slice()..)?
        .next()
        .transpose()?
        .is_some_and(|(key, _)| key.value().starts_with(&prefix));
    if !waiting {
        return Ok(true);
    }
    for id in supplied {
        if table
            .get(bound_key(MISSING_PREFIX, identity, id.as_bytes()).as_slice())?
            .is_some()
        {
            for key in super::prefixed_keys(table, &prefix)? {
                if key.len() != prefix.len() + 32
                    || table
                        .get(key.as_slice())?
                        .is_none_or(|row| row.value() != [1])
                {
                    return Err(StoreError::Corrupt("recovery parent index").into());
                }
                table.remove(key.as_slice())?;
            }
            return Ok(true);
        }
    }
    Ok(false)
}

fn decode_position(row: &[u8]) -> Result<u64, StoreError> {
    let n = u64::from_be_bytes(
        row.try_into()
            .map_err(|_| StoreError::Corrupt("recovery job position"))?,
    );
    if n == 0 {
        return Err(StoreError::Corrupt("recovery job position"));
    }
    Ok(n)
}

fn source_position(bytes: &[u8]) -> Result<(StoreId, u64), StoreError> {
    let corrupt = || StoreError::Corrupt("recovery stream position");
    let (store, position) = bytes.split_at_checked(16).ok_or_else(corrupt)?;
    Ok((
        StoreId::from_bytes(store.try_into().map_err(|_| corrupt())?),
        decode_position(position)?,
    ))
}

fn check_position(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    identity: RestoreDecisionIdentity,
    job: &[u8; 16],
    position: &[u8],
) -> Result<Vec<u8>, StoreError> {
    source_position(position)?;
    let key = bound_key(ORDER_PREFIX, identity, position);
    if table
        .get(key.as_slice())?
        .is_none_or(|row| row.value() != job)
    {
        return Err(StoreError::Corrupt("recovery job order"));
    }
    Ok(key)
}

fn release_job(
    tx: &redb::WriteTransaction,
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    identity: RestoreDecisionIdentity,
    job: [u8; 16],
) -> Result<(), StoreError> {
    let reverse = bound_key(OPENED_PREFIX, identity, &job);
    let Some(row) = table.get(reverse.as_slice())? else {
        return Ok(());
    };
    let key = check_position(table, identity, &job, row.value())?;
    drop(row);
    crate::mailbox::restore::recovery_reference(tx, identity.owner, job, false)?;
    table.remove(reverse.as_slice())?;
    table.remove(key.as_slice())?;
    Ok(())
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
            &redb::WriteTransaction,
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
            edit(&write, &mut table)?
        };
        write.commit()?;
        Ok(result)
    }

    /// Pin an exact, complete staged stream and remember its first observation
    /// order in one commit. Re-reading the same job does not move it.
    pub fn remember_opened_recovery_job(
        &self,
        identity: RestoreDecisionIdentity,
        job: [u8; 16],
    ) -> Result<(), AccountBackupAdoptionError> {
        self.remember_recovery_stream(identity, job, &[])
    }

    /// Pin the opened stream and wake a blocked union in the same write.
    pub fn remember_recovery_stream(
        &self,
        identity: RestoreDecisionIdentity,
        job: [u8; 16],
        supplied: &[hub_core::ids::GovernanceOpId],
    ) -> Result<(), AccountBackupAdoptionError> {
        self.recovery_write(identity, |tx, table| {
            wake_for_parents(table, identity, supplied)?;
            let reverse = bound_key(OPENED_PREFIX, identity, &job);
            if let Some(row) = table.get(reverse.as_slice())? {
                check_position(table, identity, &job, row.value())?;
                return Ok(());
            }
            let counter = bound_key(SEQUENCE_PREFIX, identity, &[]);
            let position = table
                .get(counter.as_slice())?
                .map(|row| decode_position(row.value()))
                .transpose()?
                .unwrap_or_default()
                .checked_add(1)
                .ok_or(StoreError::Corrupt("recovery job sequence"))?
                .to_be_bytes();
            let source =
                crate::mailbox::restore::recovery_reference(tx, identity.owner, job, true)?;
            let suffix = [source.as_bytes().as_slice(), &position].concat();
            let key = bound_key(ORDER_PREFIX, identity, &suffix);
            if table.get(key.as_slice())?.is_some() {
                return Err(StoreError::Corrupt("duplicate recovery job position").into());
            }
            table.insert(counter.as_slice(), position.as_slice())?;
            table.insert(reverse.as_slice(), suffix.as_slice())?;
            table.insert(key.as_slice(), job.as_slice())?;
            Ok(())
        })
    }

    /// Pending staging jobs in first-observed order within each source.
    pub fn opened_recovery_jobs(
        &self,
        identity: RestoreDecisionIdentity,
    ) -> Result<Vec<[u8; 16]>, AccountBackupAdoptionError> {
        self.ready_recovery_jobs(identity, &[])
    }

    /// Once a store's governance is in the attempt witness, an unavailable
    /// floor needs only new inputs. Seek past its old streams until it recovers.
    pub fn ready_recovery_jobs(
        &self,
        identity: RestoreDecisionIdentity,
        unavailable: &[StoreId],
    ) -> Result<Vec<[u8; 16]>, AccountBackupAdoptionError> {
        self.check_recovery_identity(identity)?;
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        let prefix = bound_key(ORDER_PREFIX, identity, &[]);
        let mut jobs = Vec::new();
        let mut start = prefix.clone();
        while let Some((row, _)) = table.range(start.as_slice()..)?.next().transpose()? {
            let Some(suffix) = row.value().strip_prefix(prefix.as_slice()) else {
                break;
            };
            let (source, _) = source_position(suffix)?;
            let floor_damaged = [key(identity, source), pending_key(identity, source)]
                .iter()
                .any(|key| matches!(read_floor(&table, key), Err(StoreError::Corrupt(_))));
            let after = if unavailable.contains(&source) || floor_damaged {
                table
                    .get(bound_key(CURSOR_PREFIX, identity, source.as_bytes()).as_slice())?
                    .map(|row| decode_position(row.value()))
                    .transpose()?
                    .unwrap_or_default()
            } else {
                0
            };
            let group = bound_key(ORDER_PREFIX, identity, source.as_bytes());
            let next = after
                .checked_add(1)
                .ok_or(StoreError::Corrupt("recovery cursor"))?;
            let lower = [group.as_slice(), &next.to_be_bytes()].concat();
            let upper = [group.as_slice(), &u64::MAX.to_be_bytes()].concat();
            for entry in table.range(lower.as_slice()..=upper.as_slice())? {
                let (index, value) = entry?;
                let position = index
                    .value()
                    .strip_prefix(prefix.as_slice())
                    .ok_or(StoreError::Corrupt("verified recovery prefix"))?;
                source_position(position)?;
                let job: [u8; 16] = value
                    .value()
                    .try_into()
                    .map_err(|_| StoreError::Corrupt("verified recovery job"))?;
                if table
                    .get(bound_key(OPENED_PREFIX, identity, &job).as_slice())?
                    .is_none_or(|row| row.value() != position)
                {
                    return Err(StoreError::Corrupt("verified recovery job position").into());
                }
                jobs.push(job);
            }
            start = upper;
            start.push(0);
        }
        Ok(jobs)
    }

    /// Advance each deferred source only through observations included in
    /// the saved attempt witness. Its exact pages stay pinned for promotion.
    pub fn defer_recovery_jobs(
        &self,
        identity: RestoreDecisionIdentity,
        last: &[[u8; 16]],
    ) -> Result<(), AccountBackupAdoptionError> {
        if last.is_empty() {
            return Ok(());
        }
        self.recovery_write(identity, |_, table| {
            for job in last {
                let (source, position) = {
                    let row = table
                        .get(bound_key(OPENED_PREFIX, identity, job).as_slice())?
                        .ok_or(AccountBackupAdoptionError::Changed)?;
                    source_position(row.value())?
                };
                let key = bound_key(CURSOR_PREFIX, identity, source.as_bytes());
                let previous = table
                    .get(key.as_slice())?
                    .map(|row| decode_position(row.value()))
                    .transpose()?;
                if previous.is_none_or(|old| position > old) {
                    table.insert(key.as_slice(), position.to_be_bytes().as_slice())?;
                }
            }
            Ok(())
        })
    }

    /// Release the staging reference only when its evidence is durable.
    pub fn settle_opened_recovery_jobs(
        &self,
        identity: RestoreDecisionIdentity,
        jobs: &[[u8; 16]],
    ) -> Result<(), AccountBackupAdoptionError> {
        if jobs.is_empty() {
            return Ok(());
        }
        self.recovery_write(identity, |tx, table| {
            for &job in jobs {
                release_job(tx, table, identity, job)?;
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
        self.recovery_write(identity, |_, table| {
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
        self.recovery_write(identity, |_, table| {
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

    /// Record an excluded revision together with the signed evidence a
    /// successor must retain. A strictly newer record can still resolve it.
    pub fn record_recovery_conflict(
        &self,
        identity: RestoreDecisionIdentity,
        head: SiblingLocatorRecoveryHead,
        expected: Option<&[u8]>,
        evidence: &[u8],
    ) -> Result<(), AccountBackupAdoptionError> {
        self.recovery_write(identity, |_, table| {
            let floor = key(identity, head.store);
            let pending = pending_key(identity, head.store);
            let held = merge_floors(read_floor(table, &floor)?, read_floor(table, &pending)?);
            if head.revision == 0 || held.is_some_and(|row| row.revision > head.revision) {
                return Err(AccountBackupAdoptionError::Changed);
            }
            put_witness(
                table,
                &witness_key(identity, Some(head.store)),
                expected,
                evidence,
            )?;
            let conflict = Floor {
                revision: head.revision,
                record_id: None,
            };
            table.insert(floor.as_slice(), conflict.encode().as_slice())?;
            table.remove(pending.as_slice())?;
            Ok(())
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

    /// Save independently validated histories before a union is attempted.
    /// A pending branch is consumed only by a successful witness CAS.
    pub fn remember_recovery_histories(
        &self,
        identity: RestoreDecisionIdentity,
        histories: &[Vec<u8>],
        supplied: &[hub_core::ids::GovernanceOpId],
    ) -> Result<bool, AccountBackupAdoptionError> {
        let entries: Vec<_> = histories
            .iter()
            .map(|bytes| {
                (
                    bound_key(INPUT_PREFIX, identity, blake3::hash(bytes).as_bytes()),
                    bytes,
                )
            })
            .collect();
        self.recovery_write(identity, |_, table| {
            for (key, bytes) in entries {
                let same = table
                    .get(key.as_slice())?
                    .map(|row| row.value() == bytes.as_slice());
                match same {
                    Some(false) => {
                        return Err(StoreError::Corrupt("recovery history digest").into());
                    }
                    Some(true) => {}
                    None => {
                        table.insert(key.as_slice(), bytes.as_slice())?;
                    }
                }
            }
            wake_for_parents(table, identity, supplied)
        })
    }

    /// Read the unmerged independent inputs with their exact content keys.
    pub fn pending_recovery_histories(
        &self,
        identity: RestoreDecisionIdentity,
    ) -> Result<Vec<([u8; 32], Operations)>, AccountBackupAdoptionError> {
        self.check_recovery_identity(identity)?;
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        let prefix = bound_key(INPUT_PREFIX, identity, &[]);
        let mut inputs = Vec::new();
        for entry in table.range(prefix.as_slice()..)? {
            let (key, value) = entry?;
            let Some(digest) = key.value().strip_prefix(prefix.as_slice()) else {
                break;
            };
            let hash = *blake3::hash(value.value()).as_bytes();
            if digest != hash {
                return Err(StoreError::Corrupt("pending recovery history").into());
            }
            inputs.push((hash, decode_witness(value.value())?));
        }
        Ok(inputs)
    }

    /// A pruned union needs one of these absent parents before reopening
    /// encrypted streams can help. Point lookups keep unrelated retries cheap.
    pub fn wait_for_recovery_parents(
        &self,
        identity: RestoreDecisionIdentity,
        missing: &[hub_core::ids::GovernanceOpId],
    ) -> Result<(), AccountBackupAdoptionError> {
        self.recovery_write(identity, |_, table| {
            for id in missing {
                table.insert(
                    bound_key(MISSING_PREFIX, identity, id.as_bytes()).as_slice(),
                    &[1u8][..],
                )?;
            }
            Ok(())
        })
    }

    /// Commit the merged authority and retire just the exact inputs it covers.
    pub fn commit_recovery_union(
        &self,
        identity: RestoreDecisionIdentity,
        expected: Option<&[u8]>,
        bytes: &[u8],
        inputs: &[[u8; 32]],
    ) -> Result<(), AccountBackupAdoptionError> {
        self.recovery_write(identity, |_, table| {
            put_witness(table, &witness_key(identity, None), expected, bytes)?;
            for hash in inputs {
                let key = bound_key(INPUT_PREFIX, identity, hash);
                if table
                    .get(key.as_slice())?
                    .is_none_or(|row| blake3::hash(row.value()).as_bytes() != hash)
                {
                    return Err(AccountBackupAdoptionError::Changed);
                }
                table.remove(key.as_slice())?;
            }
            Ok(())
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
    for domain in [INPUT_PREFIX, MISSING_PREFIX] {
        let prefix = bound_key(domain, identity, &[]);
        for key in super::prefixed_keys(table, &prefix)? {
            if key.len() == prefix.len() + 32
                && table.get(key.as_slice())?.is_some_and(|row| {
                    if domain == INPUT_PREFIX {
                        key.ends_with(blake3::hash(row.value()).as_bytes())
                            && decode_witness(row.value()).is_ok()
                    } else {
                        row.value() == [1]
                    }
                })
            {
                table.remove(key.as_slice())?;
            }
        }
    }
    // The mailbox abandonment in this same transaction already released
    // this uninstalled account's staging rows, including their references.
    let opened = bound_key(OPENED_PREFIX, identity, &[]);
    for key in super::prefixed_keys(table, &opened)? {
        let Some(job) = key
            .strip_prefix(opened.as_slice())
            .and_then(|id| id.try_into().ok())
        else {
            continue;
        };
        let Some(row) = table.get(key.as_slice())? else {
            continue;
        };
        let position = check_position(table, identity, &job, row.value());
        drop(row);
        match position {
            Ok(position) => {
                table.remove(position.as_slice())?;
                table.remove(key.as_slice())?;
            }
            Err(StoreError::Corrupt(_)) => {}
            Err(error) => return Err(error),
        }
    }
    let cursors = bound_key(CURSOR_PREFIX, identity, &[]);
    for cursor in super::prefixed_keys(table, &cursors)? {
        if cursor.len() == cursors.len() + 16
            && table
                .get(cursor.as_slice())?
                .is_some_and(|row| decode_position(row.value()).is_ok())
        {
            table.remove(cursor.as_slice())?;
        }
    }
    let sequence = bound_key(SEQUENCE_PREFIX, identity, &[]);
    if table
        .get(sequence.as_slice())?
        .is_some_and(|row| decode_position(row.value()).is_ok())
    {
        table.remove(sequence.as_slice())?;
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
            .commit_recovery_union(identity, None, &prior_bytes, &[])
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
            .commit_recovery_union(identity, stale.as_deref(), &updated_bytes, &[])
            .unwrap();
        assert!(matches!(
            store.commit_recovery_union(identity, stale.as_deref(), &prior_bytes, &[]),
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
        use crate::{
            BackupDecisionIntent, BackupDecisionMode, BackupSettingsDisposition,
            RestoreAttemptSource, RestoreBackupSearchWindow,
        };
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let mut owner = TestAccount::new(43);
        owner.mnemonic = hub_crypto::AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about"
        ).unwrap();
        owner.root = owner.mnemonic.derive_root_signing_key().unwrap();
        let authorization = owner
            .root
            .authorize_device(
                &owner.device,
                owner.endpoint.endpoint_id(),
                hub_core::governance::GovernanceRefs::new(vec![]).unwrap(),
                0,
            )
            .unwrap();
        let identity = stage_pending(&store, &owner, 24);
        store
            .write_restore_backup_search_window(RestoreBackupSearchWindow {
                opened_ms: 1,
                until_ms: 100,
                skipped: false,
                started_empty: false,
            })
            .unwrap();
        let blob = hex_blob(BASE);
        let review = |store: &Store| {
            store
                .account_backup_adoptions()
                .review_decision(
                    owner.account(),
                    &blob,
                    &[],
                    BackupDecisionMode::Restore {
                        source: RestoreAttemptSource::Friend,
                        defer: false,
                    },
                    BackupDecisionIntent::Current,
                    BackupSettingsDisposition::KeepLocal,
                )
                .unwrap()
        };
        let before = review(&store);
        let history =
            hub_viewbase::ValidatedGovernanceClosure::validate(owner.account(), [authorization])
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
        assert!(
            store
                .account_backup_adoptions()
                .begin_reviewed(&before, &blob, &[], 2)
                .is_err()
        );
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
        assert!(
            store
                .account_backup_adoptions()
                .begin_reviewed(&after, &blob, &[], 2)
                .is_err()
        );
        assert!(
            store
                .account_backup_adoptions()
                .pending(owner.account())
                .unwrap()
                .is_none()
        );
    }

    fn stage_complete_job(store: &Store, id: RestoreDecisionIdentity) {
        use hub_core::{
            codec::CanonicalBytes,
            mailbox::records::{RecordHead, RecordKind},
            wire::Ed25519Signature,
        };
        let source = StoreId::from_bytes([1; 16]);
        let slot = hub_crypto::mailbox::MailboxSigningKey::from_seed([60; 32].into());
        let page = [9; 100];
        let head = CanonicalBytes::from_value(&RecordHead {
            kind: RecordKind::RECOVERY,
            revision: 13,
            record_id: [13; 32],
            page_count: 1,
            total_bytes: 100,
            digest: hub_crypto::mailbox::record_digest([page.as_slice()]).unwrap(),
            plaintext_hash: [5; 32],
            publisher_slot: hub_crypto::mailbox::slot_id(slot.public_key(), source).unwrap(),
            expected_current: None,
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        })
        .unwrap();
        let repo = store.mailbox();
        repo.begin_record_download(id.owner, id.owner, source, [13; 16], head, true, 1)
            .unwrap();
        repo.stage_record_page(id.owner, [13; 16], 0, &page, 1)
            .unwrap();
        repo.complete_record_download(id.owner, [13; 16]).unwrap();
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
            stage_complete_job(&store, identity);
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
            assert_eq!(
                store
                    .account_backup_adoptions()
                    .restore_anchor(identity)
                    .unwrap(),
                Some(backup)
            );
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
        stage_complete_job(&store, identity);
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
        store.abandon_account_restore().unwrap();
        assert!(
            store
                .mailbox()
                .record_progress(identity.owner, [13; 16])
                .unwrap()
                .is_none()
        );
        let read = store.database().begin_read().unwrap();
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH).unwrap();
        for domain in [OPENED_PREFIX, ORDER_PREFIX, SEQUENCE_PREFIX] {
            assert!(
                super::super::prefixed_keys(&table, &bound_key(domain, identity, &[]))
                    .unwrap()
                    .is_empty()
            );
        }
        assert!(
            table
                .get(pending_key(identity, s13.store).as_slice())
                .unwrap()
                .is_none()
        );
    }
}
