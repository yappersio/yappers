use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
use std::cell::Cell;

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    governance::RootGovernanceEnvelope,
    ids::{AccountId, GovernanceOpId},
    manifest::{DeviceManifest, ManifestGovernanceProof},
    peer_governance::{
        MAX_PEER_GOVERNANCE_RECORDS, PeerGovernanceEvidenceEntry,
        PeerGovernanceEvidenceSetHashBody, PeerGovernanceFrontier,
        derive_peer_governance_envelope_digest, derive_peer_governance_evidence_set_hash,
    },
    wire::WireVersion,
};
use hub_crypto::{verify_governance_operation_crypto, verify_manifest_governance_proof};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};
use redb::{
    ReadTransaction, ReadableDatabase, ReadableTable, ReadableTableMetadata, WriteTransaction,
};

use crate::{Store, StoreError, repository_usage, schema};

pub(crate) mod prepared_delta;

pub use prepared_delta::{
    PeerGovernanceDeltaApplyError, PeerGovernanceDeltaApplyOutcome,
    PeerGovernanceDeltaPrepareError, PreparedPeerGovernanceDelta, PreparedPeerGovernanceExpected,
    PreparedPeerGovernanceOperation,
};

const EVIDENCE_KEY_BYTES: usize = 96;
const FRONTIER_KEY_BYTES: usize = 64;
const MAX_RECORDS_PER_DIRECTORY: u64 = 200_000;
const MAX_BYTES_PER_ACCOUNT: u64 = 512 * 1024 * 1024;
const MAX_BYTES_PER_DIRECTORY: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PeerGovernanceReadSnapshot {
    pub(crate) frontier: PeerGovernanceFrontier,
    pub(crate) operations: Vec<RootGovernanceEnvelope>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerGovernanceSnapshot {
    pub frontier: PeerGovernanceFrontier,
    pub operations: Vec<RootGovernanceEnvelope>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerGovernanceFrontierGuard {
    local_account: AccountId,
    peer_account: AccountId,
    expected_frontier: Option<PeerGovernanceFrontier>,
    current_manifest: Option<DeviceManifest>,
}

impl PeerGovernanceFrontierGuard {
    #[must_use]
    pub const fn local_account(&self) -> AccountId {
        self.local_account
    }

    #[must_use]
    pub const fn peer_account(&self) -> AccountId {
        self.peer_account
    }

    pub(crate) fn current_manifest(&self) -> Option<&DeviceManifest> {
        self.current_manifest.as_ref()
    }

    pub(crate) fn refresh_required(&self) -> bool {
        self.expected_frontier
            .as_ref()
            .is_some_and(|frontier| frontier.refresh_required)
    }
}

#[cfg(test)]
thread_local! {
    static PAIR_SNAPSHOT_IN_WRITE_CALLS: Cell<usize> = const { Cell::new(0) };
    static LOAD_PAIR_IN_WRITE_CALLS: Cell<usize> = const { Cell::new(0) };
    static PREPARED_WRITER_ACTIVE: Cell<bool> = const { Cell::new(false) };
    static PREPARED_WRITER_ACTIVITY: Cell<PreparedWriterActivity> =
        const { Cell::new(PreparedWriterActivity::NONE) };
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PreparedWriterActivity {
    pub(crate) point_reads: usize,
    pub(crate) closure_iterations: usize,
    pub(crate) closure_decodes: usize,
    pub(crate) trust_reductions: usize,
}

#[cfg(test)]
impl PreparedWriterActivity {
    const NONE: Self = Self {
        point_reads: 0,
        closure_iterations: 0,
        closure_decodes: 0,
        trust_reductions: 0,
    };
}

#[cfg(test)]
pub(crate) struct PreparedWriterActivityGuard;

#[cfg(test)]
impl Drop for PreparedWriterActivityGuard {
    fn drop(&mut self) {
        PREPARED_WRITER_ACTIVE.set(false);
    }
}

#[cfg(test)]
pub(crate) fn begin_prepared_writer_activity() -> PreparedWriterActivityGuard {
    assert!(!PREPARED_WRITER_ACTIVE.replace(true));
    PreparedWriterActivityGuard
}

#[cfg(test)]
pub(crate) fn reset_prepared_writer_activity() {
    PREPARED_WRITER_ACTIVITY.set(PreparedWriterActivity::NONE);
}

#[cfg(test)]
pub(crate) fn prepared_writer_activity() -> PreparedWriterActivity {
    PREPARED_WRITER_ACTIVITY.get()
}

#[cfg(test)]
pub(crate) fn record_prepared_writer_point_read() {
    record_prepared_writer_activity(|activity| activity.point_reads += 1);
}

#[cfg(test)]
pub(crate) fn record_prepared_writer_trust_reduction() {
    record_prepared_writer_activity(|activity| activity.trust_reductions += 1);
}

#[cfg(test)]
fn record_prepared_writer_closure_iteration() {
    record_prepared_writer_activity(|activity| activity.closure_iterations += 1);
}

#[cfg(test)]
fn record_prepared_writer_closure_decode() {
    record_prepared_writer_activity(|activity| activity.closure_decodes += 1);
}

#[cfg(test)]
fn record_prepared_writer_activity(update: impl FnOnce(&mut PreparedWriterActivity)) {
    if PREPARED_WRITER_ACTIVE.get() {
        let mut activity = PREPARED_WRITER_ACTIVITY.get();
        update(&mut activity);
        PREPARED_WRITER_ACTIVITY.set(activity);
    }
}

#[cfg(test)]
pub(crate) fn reset_write_evidence_load_counters() {
    PAIR_SNAPSHOT_IN_WRITE_CALLS.set(0);
    LOAD_PAIR_IN_WRITE_CALLS.set(0);
}

#[cfg(test)]
pub(crate) fn write_evidence_load_counters() -> (usize, usize) {
    (
        PAIR_SNAPSHOT_IN_WRITE_CALLS.get(),
        LOAD_PAIR_IN_WRITE_CALLS.get(),
    )
}

pub struct PeerGovernanceRepository<'store> {
    store: &'store Store,
}

impl<'store> PeerGovernanceRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn snapshot(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
    ) -> Result<Option<PeerGovernanceSnapshot>, PeerGovernanceStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        pair_snapshot_in_read(&read, local_account, peer_account).map(|snapshot| {
            snapshot.map(|snapshot| PeerGovernanceSnapshot {
                frontier: snapshot.frontier,
                operations: snapshot.operations,
            })
        })
    }

    pub fn snapshot_with_guard(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
    ) -> Result<
        (Option<PeerGovernanceSnapshot>, PeerGovernanceFrontierGuard),
        PeerGovernanceStoreError,
    > {
        if local_account == peer_account {
            return Err(PeerGovernanceStoreError::InvalidGuard);
        }
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let snapshot = pair_snapshot_in_read(&read, local_account, peer_account)?;
        let current_manifest = snapshot
            .as_ref()
            .map(|snapshot| {
                validate_complete_governance(peer_account, &snapshot.operations)
                    .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?
                    .authority_snapshot()
                    .map(|authority| authority.manifest().clone())
                    .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)
            })
            .transpose()?;
        let guard = PeerGovernanceFrontierGuard {
            local_account,
            peer_account,
            expected_frontier: snapshot.as_ref().map(|snapshot| snapshot.frontier.clone()),
            current_manifest,
        };
        Ok((
            snapshot.map(|snapshot| PeerGovernanceSnapshot {
                frontier: snapshot.frontier,
                operations: snapshot.operations,
            }),
            guard,
        ))
    }

    pub fn merge_verified_closure(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        governance: &[RootGovernanceEnvelope],
    ) -> Result<PeerGovernanceFrontier, PeerGovernanceStoreError> {
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);
        if crate::peer_governance_refresh::refresh_exists_in_write(
            &write,
            local_account,
            peer_account,
        )? {
            return Err(PeerGovernanceStoreError::RefreshInProgress);
        }
        let frontier = merge_in_write(&write, local_account, peer_account, governance)?;
        write.commit().map_err(StoreError::from)?;
        Ok(frontier)
    }

    pub fn merge_manifest_proof(
        &self,
        local_account: AccountId,
        proof: &ManifestGovernanceProof,
    ) -> Result<PeerGovernanceFrontier, PeerGovernanceStoreError> {
        verify_manifest_governance_proof(proof)
            .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?;
        let peer_account = proof.manifest.id_body.account_id;
        let governance = proof.governance_operations.as_slice();
        validate_closure(local_account, peer_account, governance)?;
        let complete = validate_complete_governance(peer_account, governance)
            .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?;
        let derived = complete
            .authority_snapshot()
            .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?;
        if derived.manifest() != &proof.manifest {
            return Err(PeerGovernanceStoreError::InvalidEvidence);
        }
        let mut manifests = ManifestCatalog::new();
        if let Some(checkpoint) = &proof.checkpoint {
            manifests
                .validate_and_insert_with_checkpoint(&proof.manifest, governance, checkpoint)
                .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?;
        } else {
            manifests
                .validate_and_insert(&proof.manifest, governance)
                .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?;
        }
        let manifest = manifests
            .validated_manifest(proof.manifest.manifest_id)
            .ok_or(PeerGovernanceStoreError::InvalidEvidence)?;

        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);
        if crate::peer_governance_refresh::refresh_exists_in_write(
            &write,
            local_account,
            peer_account,
        )? {
            return Err(PeerGovernanceStoreError::RefreshInProgress);
        }
        let frontier = merge_in_write(&write, local_account, peer_account, governance)?;
        crate::manifest::put_trusted_in_write(&write, &manifest)?;
        crate::account_view::invalidate_in_write(&write, local_account)?;
        write.commit().map_err(StoreError::from)?;
        Ok(frontier)
    }

    pub fn room_authority_guard(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        operations: &[RootGovernanceEnvelope],
        expected_frontier: &PeerGovernanceFrontier,
    ) -> Result<crate::RoomAccountAuthorityGuard, PeerGovernanceStoreError> {
        let current = self
            .snapshot(local_account, peer_account)?
            .ok_or(PeerGovernanceStoreError::InvalidEvidence)?;
        if current.frontier != *expected_frontier
            || current.operations != operations
            || !frontier_matches_evidence(
                expected_frontier,
                local_account,
                peer_account,
                operations,
            )?
        {
            return Err(PeerGovernanceStoreError::InvalidEvidence);
        }
        let complete = validate_complete_governance(peer_account, operations)
            .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?;
        Ok(crate::RoomAccountAuthorityGuard::peer(
            local_account,
            peer_account,
            complete.reduction().governance_heads.clone(),
            expected_frontier.clone(),
        ))
    }
}

pub(crate) fn merge_in_write(
    write: &WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
    governance: &[RootGovernanceEnvelope],
) -> Result<PeerGovernanceFrontier, PeerGovernanceStoreError> {
    let incoming = governance
        .iter()
        .filter(|envelope| envelope.unsigned.id_body.account_id == peer_account)
        .cloned()
        .collect::<Vec<_>>();
    validate_closure(local_account, peer_account, &incoming)?;
    let mut union = load_pair_in_write(write, local_account, peer_account)?;
    let current = load_frontier_in_write(write, local_account, peer_account)?;
    match (&current, union.is_empty()) {
        (Some(frontier), false)
            if *frontier
                == build_frontier(
                    local_account,
                    peer_account,
                    frontier.revision,
                    frontier.refresh_required,
                    &union,
                )? => {}
        (None, true) => {}
        _ => return Err(PeerGovernanceStoreError::Corrupt),
    }
    let mut new_count = 0_u64;
    let mut new_bytes = 0_u64;
    for envelope in incoming {
        let operation_id = envelope.unsigned.governance_op_id;
        let bytes = encode_canonical_body(&envelope)
            .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?;
        match union.get(&operation_id) {
            Some(existing) if existing == &envelope => {}
            Some(_) => return Err(PeerGovernanceStoreError::ConflictingEvidence),
            None => {
                new_count = new_count
                    .checked_add(1)
                    .ok_or(PeerGovernanceStoreError::QuotaExceeded)?;
                new_bytes = new_bytes
                    .checked_add(
                        u64::try_from(bytes.len())
                            .map_err(|_| PeerGovernanceStoreError::QuotaExceeded)?,
                    )
                    .ok_or(PeerGovernanceStoreError::QuotaExceeded)?;
                union.insert(operation_id, envelope);
            }
        }
    }
    validate_closure(
        local_account,
        peer_account,
        &union.values().cloned().collect::<Vec<_>>(),
    )?;

    let mut account_usage = read_account_usage(write, local_account)?;
    let mut directory_usage = read_directory_usage(write)?;
    account_usage.record_count = account_usage
        .record_count
        .checked_add(new_count)
        .filter(|count| *count <= MAX_PEER_GOVERNANCE_RECORDS as u64)
        .ok_or(PeerGovernanceStoreError::QuotaExceeded)?;
    directory_usage.record_count = directory_usage
        .record_count
        .checked_add(new_count)
        .filter(|count| *count <= MAX_RECORDS_PER_DIRECTORY)
        .ok_or(PeerGovernanceStoreError::QuotaExceeded)?;
    account_usage.canonical_envelope_bytes = account_usage
        .canonical_envelope_bytes
        .checked_add(new_bytes)
        .filter(|bytes| *bytes <= MAX_BYTES_PER_ACCOUNT)
        .ok_or(PeerGovernanceStoreError::QuotaExceeded)?;
    directory_usage.canonical_envelope_bytes = directory_usage
        .canonical_envelope_bytes
        .checked_add(new_bytes)
        .filter(|bytes| *bytes <= MAX_BYTES_PER_DIRECTORY)
        .ok_or(PeerGovernanceStoreError::QuotaExceeded)?;

    if new_count != 0 {
        let mut evidence = write
            .open_table(schema::PEER_GOVERNANCE_EVIDENCE)
            .map_err(StoreError::from)?;
        for (operation_id, envelope) in &union {
            let key = evidence_key(local_account, peer_account, *operation_id);
            if evidence
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .is_none()
            {
                let bytes = encode_canonical_body(envelope)
                    .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?;
                evidence
                    .insert(key.as_slice(), bytes.as_slice())
                    .map_err(StoreError::from)?;
            }
        }
    }
    let state_changed = new_count != 0
        || current
            .as_ref()
            .is_some_and(|frontier| frontier.refresh_required);
    let revision = if !state_changed {
        current
            .as_ref()
            .ok_or(PeerGovernanceStoreError::Corrupt)?
            .revision
    } else {
        current
            .as_ref()
            .map_or(Some(1), |frontier| frontier.revision.checked_add(1))
            .ok_or(PeerGovernanceStoreError::RevisionExhausted)?
    };
    let frontier = build_frontier(local_account, peer_account, revision, false, &union)?;
    write
        .open_table(schema::PEER_GOVERNANCE_FRONTIER)
        .map_err(StoreError::from)?
        .insert(
            frontier_key(local_account, peer_account).as_slice(),
            encode_canonical_body(&frontier)
                .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?
                .as_slice(),
        )
        .map_err(StoreError::from)?;
    persist_usage(write, &account_usage, &directory_usage)?;
    Ok(frontier)
}

pub(crate) fn frontier_in_write(
    write: &WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<Option<PeerGovernanceFrontier>, PeerGovernanceStoreError> {
    load_frontier_in_write(write, local_account, peer_account)
}

pub(crate) fn assert_frontier_guard_in_write(
    write: &WriteTransaction,
    guard: &PeerGovernanceFrontierGuard,
) -> Result<(), PeerGovernanceStoreError> {
    if guard.local_account == guard.peer_account
        || guard.expected_frontier.as_ref().is_some_and(|frontier| {
            frontier.local_account != guard.local_account
                || frontier.peer_account != guard.peer_account
        })
        || guard.expected_frontier.is_some() != guard.current_manifest.is_some()
        || guard
            .current_manifest
            .as_ref()
            .is_some_and(|manifest| manifest.id_body.account_id != guard.peer_account)
    {
        return Err(PeerGovernanceStoreError::InvalidGuard);
    }
    if frontier_in_write(write, guard.local_account, guard.peer_account)? != guard.expected_frontier
    {
        return Err(PeerGovernanceStoreError::FrontierChanged);
    }
    Ok(())
}

pub(crate) fn mark_refresh_required_in_write(
    write: &WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<Option<PeerGovernanceFrontier>, PeerGovernanceStoreError> {
    let Some(current) = load_frontier_in_write(write, local_account, peer_account)? else {
        if !load_pair_in_write(write, local_account, peer_account)?.is_empty() {
            return Err(PeerGovernanceStoreError::Corrupt);
        }
        return Ok(None);
    };
    let union = load_pair_in_write(write, local_account, peer_account)?;
    if current
        != build_frontier(
            local_account,
            peer_account,
            current.revision,
            current.refresh_required,
            &union,
        )?
    {
        return Err(PeerGovernanceStoreError::Corrupt);
    }
    if current.refresh_required {
        return Ok(Some(current));
    }
    let revision = current
        .revision
        .checked_add(1)
        .ok_or(PeerGovernanceStoreError::RevisionExhausted)?;
    let frontier = build_frontier(local_account, peer_account, revision, true, &union)?;
    write
        .open_table(schema::PEER_GOVERNANCE_FRONTIER)
        .map_err(StoreError::from)?
        .insert(
            frontier_key(local_account, peer_account).as_slice(),
            encode_canonical_body(&frontier)
                .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?
                .as_slice(),
        )
        .map_err(StoreError::from)?;
    Ok(Some(frontier))
}

pub(crate) fn pair_snapshot_in_write(
    write: &WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<Option<PeerGovernanceReadSnapshot>, PeerGovernanceStoreError> {
    #[cfg(test)]
    PAIR_SNAPSHOT_IN_WRITE_CALLS.set(PAIR_SNAPSHOT_IN_WRITE_CALLS.get() + 1);
    let operations = load_pair_in_write(write, local_account, peer_account)?;
    let frontier = load_frontier_in_write(write, local_account, peer_account)?;
    match (frontier, operations.is_empty()) {
        (None, true) => Ok(None),
        (Some(frontier), false) => {
            if frontier
                != build_frontier(
                    local_account,
                    peer_account,
                    frontier.revision,
                    frontier.refresh_required,
                    &operations,
                )?
            {
                return Err(PeerGovernanceStoreError::Corrupt);
            }
            Ok(Some(PeerGovernanceReadSnapshot {
                frontier,
                operations: operations.into_values().collect(),
            }))
        }
        _ => Err(PeerGovernanceStoreError::Corrupt),
    }
}

pub(crate) fn pair_snapshot_in_read(
    read: &ReadTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<Option<PeerGovernanceReadSnapshot>, PeerGovernanceStoreError> {
    let evidence = read
        .open_table(schema::PEER_GOVERNANCE_EVIDENCE)
        .map_err(StoreError::from)?;
    let operations = load_pair(&evidence, local_account, peer_account)?;
    let frontier = frontier_in_read(read, local_account, peer_account)?;
    match (frontier, operations.is_empty()) {
        (None, true) => Ok(None),
        (Some(frontier), false) => {
            if frontier
                != build_frontier(
                    local_account,
                    peer_account,
                    frontier.revision,
                    frontier.refresh_required,
                    &operations,
                )?
            {
                return Err(PeerGovernanceStoreError::Corrupt);
            }
            Ok(Some(PeerGovernanceReadSnapshot {
                frontier,
                operations: operations.into_values().collect(),
            }))
        }
        _ => Err(PeerGovernanceStoreError::Corrupt),
    }
}

pub(crate) fn frontier_in_read(
    read: &ReadTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<Option<PeerGovernanceFrontier>, PeerGovernanceStoreError> {
    read.open_table(schema::PEER_GOVERNANCE_FRONTIER)
        .map_err(StoreError::from)?
        .get(frontier_key(local_account, peer_account).as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_canonical_body::<PeerGovernanceFrontier>(value.value()))
        .transpose()
        .map_err(|_| PeerGovernanceStoreError::Corrupt)
}

pub(crate) fn frontier_matches_evidence(
    frontier: &PeerGovernanceFrontier,
    local_account: AccountId,
    peer_account: AccountId,
    governance: &[RootGovernanceEnvelope],
) -> Result<bool, PeerGovernanceStoreError> {
    if frontier.refresh_required {
        return Ok(false);
    }
    let mut evidence = BTreeMap::new();
    for envelope in governance {
        if envelope.unsigned.id_body.account_id != peer_account
            || evidence
                .insert(envelope.unsigned.governance_op_id, envelope.clone())
                .is_some()
        {
            return Err(PeerGovernanceStoreError::InvalidEvidence);
        }
    }
    Ok(*frontier
        == build_frontier(
            local_account,
            peer_account,
            frontier.revision,
            frontier.refresh_required,
            &evidence,
        )?)
}

pub(crate) fn validate_closure(
    local_account: AccountId,
    peer_account: AccountId,
    governance: &[RootGovernanceEnvelope],
) -> Result<(), PeerGovernanceStoreError> {
    #[cfg(test)]
    record_prepared_writer_trust_reduction();
    if local_account == peer_account || governance.is_empty() {
        return Err(PeerGovernanceStoreError::InvalidEvidence);
    }
    for envelope in governance {
        if envelope.unsigned.id_body.account_id != peer_account {
            return Err(PeerGovernanceStoreError::InvalidEvidence);
        }
        verify_governance_operation_crypto(peer_account, envelope)
            .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?;
    }
    validate_complete_governance(peer_account, governance)
        .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?;
    Ok(())
}

pub(crate) fn build_frontier(
    local_account: AccountId,
    peer_account: AccountId,
    revision: u64,
    refresh_required: bool,
    union: &BTreeMap<GovernanceOpId, RootGovernanceEnvelope>,
) -> Result<PeerGovernanceFrontier, PeerGovernanceStoreError> {
    let mut bytes = 0_u64;
    let entries = union
        .iter()
        .map(|(operation_id, envelope)| {
            let encoded = encode_canonical_body(envelope)
                .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?;
            bytes = bytes
                .checked_add(
                    u64::try_from(encoded.len())
                        .map_err(|_| PeerGovernanceStoreError::QuotaExceeded)?,
                )
                .ok_or(PeerGovernanceStoreError::QuotaExceeded)?;
            Ok(PeerGovernanceEvidenceEntry {
                governance_op_id: *operation_id,
                envelope_digest: derive_peer_governance_envelope_digest(envelope)
                    .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?,
            })
        })
        .collect::<Result<Vec<_>, PeerGovernanceStoreError>>()?;
    let body = PeerGovernanceEvidenceSetHashBody::new(local_account, peer_account, entries)
        .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?;
    let frontier = PeerGovernanceFrontier {
        version: WireVersion::new(),
        local_account,
        peer_account,
        revision,
        evidence_set_hash: derive_peer_governance_evidence_set_hash(&body)
            .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?,
        record_count: u64::try_from(union.len())
            .map_err(|_| PeerGovernanceStoreError::QuotaExceeded)?,
        canonical_bytes: bytes,
        refresh_required,
    };
    frontier
        .validate_shape()
        .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?;
    Ok(frontier)
}

fn load_pair_in_write(
    write: &WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<BTreeMap<GovernanceOpId, RootGovernanceEnvelope>, PeerGovernanceStoreError> {
    #[cfg(test)]
    LOAD_PAIR_IN_WRITE_CALLS.set(LOAD_PAIR_IN_WRITE_CALLS.get() + 1);
    let table = write
        .open_table(schema::PEER_GOVERNANCE_EVIDENCE)
        .map_err(StoreError::from)?;
    load_pair(&table, local_account, peer_account)
}

fn load_pair<T>(
    table: &T,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<BTreeMap<GovernanceOpId, RootGovernanceEnvelope>, PeerGovernanceStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    #[cfg(test)]
    record_prepared_writer_closure_iteration();
    let (start, end) = evidence_range(local_account, peer_account);
    let mut result = BTreeMap::new();
    for entry in table
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, value) = entry.map_err(StoreError::from)?;
        let (_, _, operation_id) = decode_evidence_key(key.value())?;
        #[cfg(test)]
        record_prepared_writer_closure_decode();
        let envelope = decode_canonical_body::<RootGovernanceEnvelope>(value.value())
            .map_err(|_| PeerGovernanceStoreError::Corrupt)?;
        if envelope.unsigned.governance_op_id != operation_id
            || result.insert(operation_id, envelope).is_some()
        {
            return Err(PeerGovernanceStoreError::Corrupt);
        }
    }
    Ok(result)
}

fn load_frontier_in_write(
    write: &WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<Option<PeerGovernanceFrontier>, PeerGovernanceStoreError> {
    write
        .open_table(schema::PEER_GOVERNANCE_FRONTIER)
        .map_err(StoreError::from)?
        .get(frontier_key(local_account, peer_account).as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_canonical_body::<PeerGovernanceFrontier>(value.value()))
        .transpose()
        .map_err(|_| PeerGovernanceStoreError::Corrupt)
}

fn read_account_usage(
    write: &WriteTransaction,
    local_account: AccountId,
) -> Result<repository_usage::PeerGovernanceUsage, PeerGovernanceStoreError> {
    let usage = write
        .open_table(schema::PEER_GOVERNANCE_USAGE)
        .map_err(StoreError::from)?
        .get(local_account.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|value| repository_usage::decode_peer_governance_usage(value.value()))
        .transpose()?
        .unwrap_or_else(|| repository_usage::PeerGovernanceUsage::zero(local_account));
    if usage.local_account != local_account {
        return Err(PeerGovernanceStoreError::Corrupt);
    }
    Ok(usage)
}

fn read_directory_usage(
    write: &WriteTransaction,
) -> Result<repository_usage::PeerGovernanceDirectoryUsage, PeerGovernanceStoreError> {
    write
        .open_table(schema::PEER_GOVERNANCE_DIRECTORY_USAGE)
        .map_err(StoreError::from)?
        .get(repository_usage::DIRECTORY_USAGE_KEY.as_slice())
        .map_err(StoreError::from)?
        .map(|value| repository_usage::decode_peer_governance_directory_usage(value.value()))
        .transpose()?
        .ok_or(PeerGovernanceStoreError::Corrupt)
}

fn persist_usage(
    write: &WriteTransaction,
    account: &repository_usage::PeerGovernanceUsage,
    directory: &repository_usage::PeerGovernanceDirectoryUsage,
) -> Result<(), PeerGovernanceStoreError> {
    write
        .open_table(schema::PEER_GOVERNANCE_USAGE)
        .map_err(StoreError::from)?
        .insert(
            account.local_account.as_bytes().as_slice(),
            repository_usage::encode_peer_governance_usage(account)?.as_slice(),
        )
        .map_err(StoreError::from)?;
    write
        .open_table(schema::PEER_GOVERNANCE_DIRECTORY_USAGE)
        .map_err(StoreError::from)?
        .insert(
            repository_usage::DIRECTORY_USAGE_KEY.as_slice(),
            repository_usage::encode_peer_governance_directory_usage(directory)?.as_slice(),
        )
        .map_err(StoreError::from)?;
    Ok(())
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    audit_inner(database).map_err(|error| match error {
        PeerGovernanceStoreError::Store(error) => error,
        _ => StoreError::Corrupt("peer-governance repository audit failed"),
    })
}

pub(crate) fn get_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
    peer_account: AccountId,
    operation_id: GovernanceOpId,
) -> Result<Option<RootGovernanceEnvelope>, PeerGovernanceStoreError> {
    let key = evidence_key(local_account, peer_account, operation_id);
    read.open_table(schema::PEER_GOVERNANCE_EVIDENCE)
        .map_err(StoreError::from)?
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| {
            let envelope = decode_canonical_body::<RootGovernanceEnvelope>(value.value())
                .map_err(|_| PeerGovernanceStoreError::Corrupt)?;
            if envelope.unsigned.governance_op_id != operation_id
                || envelope.unsigned.id_body.account_id != peer_account
            {
                return Err(PeerGovernanceStoreError::Corrupt);
            }
            Ok(envelope)
        })
        .transpose()
}

pub(crate) fn account_snapshot_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
) -> Result<Vec<PeerGovernanceReadSnapshot>, PeerGovernanceStoreError> {
    let frontiers = read
        .open_table(schema::PEER_GOVERNANCE_FRONTIER)
        .map_err(StoreError::from)?;
    let evidence = read
        .open_table(schema::PEER_GOVERNANCE_EVIDENCE)
        .map_err(StoreError::from)?;
    let start = frontier_key(local_account, AccountId::from_bytes([0; 32]));
    let end = frontier_key(local_account, AccountId::from_bytes([0xff; 32]));
    let mut snapshots = Vec::new();
    let mut frontier_peers = BTreeSet::new();
    let mut nonempty_frontier_peers = BTreeSet::new();
    let mut account_records = 0_u64;
    let mut account_bytes = 0_u64;
    for entry in frontiers
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, value) = entry.map_err(StoreError::from)?;
        if key.value().len() != FRONTIER_KEY_BYTES
            || &key.value()[..AccountId::BYTE_LEN] != local_account.as_bytes()
        {
            return Err(PeerGovernanceStoreError::Corrupt);
        }
        let peer_account = AccountId::from_bytes(
            key.value()[AccountId::BYTE_LEN..]
                .try_into()
                .expect("fixed peer account"),
        );
        let frontier = decode_canonical_body::<PeerGovernanceFrontier>(value.value())
            .map_err(|_| PeerGovernanceStoreError::Corrupt)?;
        if !frontier_peers.insert(peer_account) {
            return Err(PeerGovernanceStoreError::Corrupt);
        }
        if frontier.record_count != 0 {
            nonempty_frontier_peers.insert(peer_account);
        }
        let union = load_pair(&evidence, local_account, peer_account)?;
        if frontier
            != build_frontier(
                local_account,
                peer_account,
                frontier.revision,
                frontier.refresh_required,
                &union,
            )?
        {
            return Err(PeerGovernanceStoreError::Corrupt);
        }
        account_records = account_records
            .checked_add(frontier.record_count)
            .filter(|count| *count <= MAX_PEER_GOVERNANCE_RECORDS as u64)
            .ok_or(PeerGovernanceStoreError::QuotaExceeded)?;
        account_bytes = account_bytes
            .checked_add(frontier.canonical_bytes)
            .filter(|bytes| *bytes <= MAX_BYTES_PER_ACCOUNT)
            .ok_or(PeerGovernanceStoreError::QuotaExceeded)?;
        snapshots.push(PeerGovernanceReadSnapshot {
            frontier,
            operations: union.into_values().collect(),
        });
        if snapshots.len() > hub_core::limits::ACCOUNT_PEER_GOVERNANCE_FRONTIERS_ {
            return Err(PeerGovernanceStoreError::QuotaExceeded);
        }
    }
    let evidence_start = evidence_key(
        local_account,
        AccountId::from_bytes([0; 32]),
        GovernanceOpId::from_bytes([0; 32]),
    );
    let evidence_end = evidence_key(
        local_account,
        AccountId::from_bytes([0xff; 32]),
        GovernanceOpId::from_bytes([0xff; 32]),
    );
    let mut evidence_peers = BTreeSet::new();
    for entry in evidence
        .range(evidence_start.as_slice()..=evidence_end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, _) = entry.map_err(StoreError::from)?;
        let (stored_local, peer, _) = decode_evidence_key(key.value())?;
        if stored_local != local_account {
            return Err(PeerGovernanceStoreError::Corrupt);
        }
        evidence_peers.insert(peer);
    }
    if evidence_peers != nonempty_frontier_peers || !evidence_peers.is_subset(&frontier_peers) {
        return Err(PeerGovernanceStoreError::Corrupt);
    }
    Ok(snapshots)
}

fn audit_inner(database: &redb::Database) -> Result<(), PeerGovernanceStoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let evidence = read
        .open_table(schema::PEER_GOVERNANCE_EVIDENCE)
        .map_err(StoreError::from)?;
    let frontiers = read
        .open_table(schema::PEER_GOVERNANCE_FRONTIER)
        .map_err(StoreError::from)?;
    if evidence.len().map_err(StoreError::from)? > MAX_RECORDS_PER_DIRECTORY {
        return Err(PeerGovernanceStoreError::QuotaExceeded);
    }
    let mut pairs =
        BTreeMap::<(AccountId, AccountId), BTreeMap<GovernanceOpId, RootGovernanceEnvelope>>::new();
    for entry in evidence.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let (local, peer, operation_id) = decode_evidence_key(key.value())?;
        let envelope = decode_canonical_body::<RootGovernanceEnvelope>(value.value())
            .map_err(|_| PeerGovernanceStoreError::Corrupt)?;
        if envelope.unsigned.governance_op_id != operation_id
            || envelope.unsigned.id_body.account_id != peer
            || pairs
                .entry((local, peer))
                .or_default()
                .insert(operation_id, envelope)
                .is_some()
        {
            return Err(PeerGovernanceStoreError::Corrupt);
        }
    }
    let mut expected_accounts = BTreeMap::new();
    let mut expected_directory = repository_usage::PeerGovernanceDirectoryUsage::default();
    for ((local, peer), union) in &pairs {
        let envelopes = union.values().cloned().collect::<Vec<_>>();
        validate_closure(*local, *peer, &envelopes)?;
        let stored = frontiers
            .get(frontier_key(*local, *peer).as_slice())
            .map_err(StoreError::from)?
            .ok_or(PeerGovernanceStoreError::Corrupt)?;
        let stored = decode_canonical_body::<PeerGovernanceFrontier>(stored.value())
            .map_err(|_| PeerGovernanceStoreError::Corrupt)?;
        if stored
            != build_frontier(
                *local,
                *peer,
                stored.revision,
                stored.refresh_required,
                union,
            )?
        {
            return Err(PeerGovernanceStoreError::Corrupt);
        }
        let account = expected_accounts
            .entry(*local)
            .or_insert_with(|| repository_usage::PeerGovernanceUsage::zero(*local));
        add_audited_usage(
            account,
            &mut expected_directory,
            stored.record_count,
            stored.canonical_bytes,
        )?;
    }
    if frontiers.len().map_err(StoreError::from)? != pairs.len() as u64 {
        return Err(PeerGovernanceStoreError::Corrupt);
    }
    let usage = read
        .open_table(schema::PEER_GOVERNANCE_USAGE)
        .map_err(StoreError::from)?;
    let mut observed = BTreeMap::new();
    for entry in usage.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        if key.value().len() != 32 {
            return Err(PeerGovernanceStoreError::Corrupt);
        }
        let account = AccountId::from_bytes(key.value().try_into().expect("account"));
        let value = repository_usage::decode_peer_governance_usage(value.value())?;
        observed.insert(account, value);
    }
    for (account_id, usage) in observed {
        let expected = expected_accounts
            .remove(&account_id)
            .unwrap_or_else(|| repository_usage::PeerGovernanceUsage::zero(account_id));
        if usage.record_count != expected.record_count
            || usage.canonical_envelope_bytes != expected.canonical_envelope_bytes
        {
            return Err(PeerGovernanceStoreError::Corrupt);
        }
    }
    if !expected_accounts.is_empty() {
        return Err(PeerGovernanceStoreError::Corrupt);
    }
    let directory = read
        .open_table(schema::PEER_GOVERNANCE_DIRECTORY_USAGE)
        .map_err(StoreError::from)?
        .get(repository_usage::DIRECTORY_USAGE_KEY.as_slice())
        .map_err(StoreError::from)?
        .map(|value| repository_usage::decode_peer_governance_directory_usage(value.value()))
        .transpose()?
        .ok_or(PeerGovernanceStoreError::Corrupt)?;
    if directory.record_count != expected_directory.record_count
        || directory.canonical_envelope_bytes != expected_directory.canonical_envelope_bytes
    {
        return Err(PeerGovernanceStoreError::Corrupt);
    }
    Ok(())
}

fn add_audited_usage(
    account: &mut repository_usage::PeerGovernanceUsage,
    directory: &mut repository_usage::PeerGovernanceDirectoryUsage,
    record_count: u64,
    canonical_bytes: u64,
) -> Result<(), PeerGovernanceStoreError> {
    account.record_count = account
        .record_count
        .checked_add(record_count)
        .filter(|count| *count <= MAX_PEER_GOVERNANCE_RECORDS as u64)
        .ok_or(PeerGovernanceStoreError::QuotaExceeded)?;
    account.canonical_envelope_bytes = account
        .canonical_envelope_bytes
        .checked_add(canonical_bytes)
        .filter(|bytes| *bytes <= MAX_BYTES_PER_ACCOUNT)
        .ok_or(PeerGovernanceStoreError::QuotaExceeded)?;
    directory.record_count = directory
        .record_count
        .checked_add(record_count)
        .filter(|count| *count <= MAX_RECORDS_PER_DIRECTORY)
        .ok_or(PeerGovernanceStoreError::QuotaExceeded)?;
    directory.canonical_envelope_bytes = directory
        .canonical_envelope_bytes
        .checked_add(canonical_bytes)
        .filter(|bytes| *bytes <= MAX_BYTES_PER_DIRECTORY)
        .ok_or(PeerGovernanceStoreError::QuotaExceeded)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_usage_caps_accept_boundaries_and_reject_each_overflow() {
        let account_id = AccountId::from_bytes([1; 32]);
        let mut account = repository_usage::PeerGovernanceUsage::zero(account_id);
        let mut directory = repository_usage::PeerGovernanceDirectoryUsage::default();
        add_audited_usage(
            &mut account,
            &mut directory,
            MAX_PEER_GOVERNANCE_RECORDS as u64,
            MAX_BYTES_PER_ACCOUNT,
        )
        .unwrap();
        assert!(matches!(
            add_audited_usage(&mut account, &mut directory, 1, 0),
            Err(PeerGovernanceStoreError::QuotaExceeded)
        ));

        let mut account = repository_usage::PeerGovernanceUsage::zero(account_id);
        let mut directory = repository_usage::PeerGovernanceDirectoryUsage::default();
        assert!(matches!(
            add_audited_usage(&mut account, &mut directory, 0, MAX_BYTES_PER_ACCOUNT + 1,),
            Err(PeerGovernanceStoreError::QuotaExceeded)
        ));

        let mut account = repository_usage::PeerGovernanceUsage::zero(account_id);
        let mut directory = repository_usage::PeerGovernanceDirectoryUsage {
            record_count: MAX_RECORDS_PER_DIRECTORY,
            ..Default::default()
        };
        assert!(matches!(
            add_audited_usage(&mut account, &mut directory, 1, 0),
            Err(PeerGovernanceStoreError::QuotaExceeded)
        ));

        let mut account = repository_usage::PeerGovernanceUsage::zero(account_id);
        let mut directory = repository_usage::PeerGovernanceDirectoryUsage {
            canonical_envelope_bytes: MAX_BYTES_PER_DIRECTORY,
            ..Default::default()
        };
        assert!(matches!(
            add_audited_usage(&mut account, &mut directory, 0, 1),
            Err(PeerGovernanceStoreError::QuotaExceeded)
        ));
    }
}

fn evidence_key(
    local: AccountId,
    peer: AccountId,
    operation: GovernanceOpId,
) -> [u8; EVIDENCE_KEY_BYTES] {
    let mut key = [0_u8; EVIDENCE_KEY_BYTES];
    key[..32].copy_from_slice(local.as_bytes());
    key[32..64].copy_from_slice(peer.as_bytes());
    key[64..].copy_from_slice(operation.as_bytes());
    key
}

fn evidence_range(
    local: AccountId,
    peer: AccountId,
) -> ([u8; EVIDENCE_KEY_BYTES], [u8; EVIDENCE_KEY_BYTES]) {
    let mut start = [0_u8; EVIDENCE_KEY_BYTES];
    let mut end = [0xff_u8; EVIDENCE_KEY_BYTES];
    start[..32].copy_from_slice(local.as_bytes());
    start[32..64].copy_from_slice(peer.as_bytes());
    end[..64].copy_from_slice(&start[..64]);
    (start, end)
}

fn decode_evidence_key(
    key: &[u8],
) -> Result<(AccountId, AccountId, GovernanceOpId), PeerGovernanceStoreError> {
    if key.len() != EVIDENCE_KEY_BYTES {
        return Err(PeerGovernanceStoreError::Corrupt);
    }
    let local = AccountId::from_bytes(key[..32].try_into().expect("local"));
    let peer = AccountId::from_bytes(key[32..64].try_into().expect("peer"));
    if local == peer {
        return Err(PeerGovernanceStoreError::Corrupt);
    }
    Ok((
        local,
        peer,
        GovernanceOpId::from_bytes(key[64..].try_into().expect("operation")),
    ))
}

fn frontier_key(local: AccountId, peer: AccountId) -> [u8; FRONTIER_KEY_BYTES] {
    let mut key = [0_u8; FRONTIER_KEY_BYTES];
    key[..32].copy_from_slice(local.as_bytes());
    key[32..].copy_from_slice(peer.as_bytes());
    key
}

#[derive(Debug, thiserror::Error)]
pub enum PeerGovernanceStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Manifest(#[from] crate::ManifestStoreError),
    #[error("peer-governance evidence is invalid")]
    InvalidEvidence,
    #[error("peer-governance evidence conflicts with persisted bytes")]
    ConflictingEvidence,
    #[error("peer-governance cache quota exceeded")]
    QuotaExceeded,
    #[error("peer-governance frontier revision exhausted")]
    RevisionExhausted,
    #[error("peer-governance refresh is in progress")]
    RefreshInProgress,
    #[error("peer-governance frontier guard is invalid")]
    InvalidGuard,
    #[error("peer-governance frontier changed before guarded commit")]
    FrontierChanged,
    #[error("peer-governance repository is corrupt")]
    Corrupt,
}
