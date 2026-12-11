use std::collections::BTreeMap;

#[cfg(test)]
use std::cell::Cell;

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    governance::GovernanceEnvelope,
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
#[cfg(test)]
use redb::ReadableTableMetadata;
use redb::{ReadTransaction, ReadableDatabase, ReadableTable, WriteTransaction};

use crate::{Store, StoreError, repository_usage, schema};

/// Future cached account semantics stay read-only; malformed known bytes remain damage.
fn canonical_peer_error(error: hub_core::codec::CanonicalWireError) -> PeerGovernanceStoreError {
    match error {
        hub_core::codec::CanonicalWireError::Unknown(part) => {
            PeerGovernanceStoreError::Store(StoreError::UnknownBody(part))
        }
        _ => PeerGovernanceStoreError::Corrupt,
    }
}

mod artifact_authority;
#[cfg(test)]
mod future_tests;
mod mailbox;
pub(crate) mod prepared_delta;

pub use artifact_authority::{
    ArtifactAuthorityIngressPrepareError, PreparedArtifactAuthorityIngress,
};

pub use prepared_delta::{
    PeerGovernanceDeltaApplyError, PeerGovernanceDeltaApplyOutcome,
    PeerGovernanceDeltaPrepareError, PreparedPeerGovernanceDelta, PreparedPeerGovernanceExpected,
    PreparedPeerGovernanceOperation,
};

const EVIDENCE_KEY_BYTES: usize = 96;
const FRONTIER_KEY_BYTES: usize = 64;
/// The most canonical bytes one peer's closure may hold, beside its record bound
/// [`MAX_PEER_GOVERNANCE_RECORDS`]: both the reachability ceiling every governance reader shares
/// (never-brick L6), so a legitimate peer, however long-lived, always fits.
///
/// bound: history-pending:gov-checkpoint -- L6: root governance grows with every device add,
/// revoke and rotation for life; a ceiling far past real use only postpones the wall. The
/// governance checkpoint lane removes it.
const MAX_BYTES_PER_PEER: u64 = hub_core::limits::GOVERNANCE_BYTES_CEILING as u64;
/// The room budget (R-SYNC-4, R-SYNC-6): what every peer without a relationship reservation --
/// Space members, peers met in a call -- holds together under one local account. Audit
/// 2026-12-10 MEDIUM-2: one 5,000-member Space at about 16 records a member (~80,000 records)
/// must fit whole, or joining it evicts its own members in a loop; this holds one such Space
/// with room to spare, or about 16 records for each member of sixteen 500-member Spaces. It is
/// a cache: a write past it evicts the least recently used such closures
/// ([`evict_room_overflow_in_write`]), which the next handshake or refresh fetches again.
/// Relationship peers never draw on it.
///
/// bound: stranger -- a cache for peers without a relationship; least recently used closures are
/// evicted.
const MAX_ROOM_RECORDS_PER_ACCOUNT: u64 = 131_072;
/// bound: stranger -- a cache for peers without a relationship; least recently used closures are
/// evicted.
const MAX_ROOM_BYTES_PER_ACCOUNT: u64 = 256 * 1024 * 1024;
/// Audit 2026-12-10 MEDIUM-2: an eviction takes the room budget this fraction below its bound,
/// so a full cache scans its closures once per that many records written, not on every write.
const ROOM_EVICTION_HEADROOM_DIVISOR: u64 = 8;
/// What one peer without a relationship may hold, so that a single hostile Space member cannot
/// take the room budget alone. An ordinary account's closure is a handful of records.
///
/// bound: stranger -- a cache for peers without a relationship; least recently used closures are
/// evicted.
const MAX_ROOM_RECORDS_PER_PEER: u64 = 1_024;
/// bound: stranger -- a cache for peers without a relationship; least recently used closures are
/// evicted.
const MAX_ROOM_BYTES_PER_PEER: u64 = 1024 * 1024;
/// One account's whole budget. Relationship peers are live state (at most
/// `MAX_RELATIONSHIP_ROWS` of them, pending inbound window included, each at most one complete
/// governance at the reachability ceiling), so they share no budget a long-lived friend list
/// could fill; the room budget beside them is a cache. This bound only keeps the usage
/// arithmetic total.
///
/// bound: live -- A1: the closures of live relationship rows; a retired pair is deleted whole
/// (L11), and its peer's closure, no longer held by a reservation, is a cache entry the room
/// budget evicts.
const MAX_RECORDS_PER_ACCOUNT: u64 = (hub_core::limits::MAX_RELATIONSHIP_ROWS as u64 + 2)
    * MAX_PEER_GOVERNANCE_RECORDS as u64
    + MAX_ROOM_RECORDS_PER_ACCOUNT
    + MAX_ROOM_RECORDS_PER_PEER;
/// bound: live -- A1: the closures of live relationship rows; a retired pair is deleted whole
/// (L11), and its peer's closure, no longer held by a reservation, is a cache entry the room
/// budget evicts.
const MAX_BYTES_PER_ACCOUNT: u64 = (hub_core::limits::MAX_RELATIONSHIP_ROWS as u64 + 2)
    * MAX_BYTES_PER_PEER
    + MAX_ROOM_BYTES_PER_ACCOUNT
    + MAX_ROOM_BYTES_PER_PEER;
/// bound: live -- A1: the closures of live relationship rows; a retired pair is deleted whole
/// (L11), and its peer's closure, no longer held by a reservation, is a cache entry the room
/// budget evicts.
const MAX_RECORDS_PER_DIRECTORY: u64 = 4 * MAX_RECORDS_PER_ACCOUNT;
/// bound: live -- A1: the closures of live relationship rows; a retired pair is deleted whole
/// (L11), and its peer's closure, no longer held by a reservation, is a cache entry the room
/// budget evicts.
const MAX_BYTES_PER_DIRECTORY: u64 = 4 * MAX_BYTES_PER_ACCOUNT;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PeerGovernanceReadSnapshot {
    pub(crate) frontier: PeerGovernanceFrontier,
    pub(crate) operations: Vec<GovernanceEnvelope>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerGovernanceSnapshot {
    pub frontier: PeerGovernanceFrontier,
    pub operations: Vec<GovernanceEnvelope>,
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

    /// Current manifest proven by the exact frontier captured with this guard.
    #[must_use]
    pub fn current_manifest(&self) -> Option<&DeviceManifest> {
        self.current_manifest.as_ref()
    }

    pub(crate) fn expected_frontier(&self) -> Option<&PeerGovernanceFrontier> {
        self.expected_frontier.as_ref()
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
    /// Audit 2026-12-10 MEDIUM-2: the room closures an eviction scan read on this thread.
    static ROOM_EVICTION_SCANNED: Cell<usize> = const { Cell::new(0) };
    static PREPARED_WRITER_DEPTH: Cell<usize> = const { Cell::new(0) };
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
    pub(crate) manifest_scans: usize,
    pub(crate) manifest_decodes: usize,
    pub(crate) manifest_trust_reductions: usize,
    pub(crate) manifest_quota_computations: usize,
    pub(crate) hub_card_scans: usize,
    pub(crate) hub_card_decodes: usize,
    pub(crate) hub_card_trust_reductions: usize,
}

#[cfg(test)]
impl PreparedWriterActivity {
    const NONE: Self = Self {
        point_reads: 0,
        closure_iterations: 0,
        closure_decodes: 0,
        trust_reductions: 0,
        manifest_scans: 0,
        manifest_decodes: 0,
        manifest_trust_reductions: 0,
        manifest_quota_computations: 0,
        hub_card_scans: 0,
        hub_card_decodes: 0,
        hub_card_trust_reductions: 0,
    };
}

#[cfg(test)]
pub(crate) struct PreparedWriterActivityGuard;

#[cfg(test)]
impl Drop for PreparedWriterActivityGuard {
    fn drop(&mut self) {
        PREPARED_WRITER_DEPTH.set(
            PREPARED_WRITER_DEPTH
                .get()
                .checked_sub(1)
                .expect("prepared writer activity scope is balanced"),
        );
    }
}

#[cfg(test)]
pub(crate) fn begin_prepared_writer_activity() -> PreparedWriterActivityGuard {
    PREPARED_WRITER_DEPTH.set(
        PREPARED_WRITER_DEPTH
            .get()
            .checked_add(1)
            .expect("prepared writer activity depth exhausted"),
    );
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
pub(crate) fn record_prepared_writer_manifest_scan() {
    record_prepared_writer_activity(|activity| activity.manifest_scans += 1);
}

#[cfg(test)]
pub(crate) fn record_prepared_writer_manifest_decode() {
    record_prepared_writer_activity(|activity| activity.manifest_decodes += 1);
}

#[cfg(test)]
pub(crate) fn record_prepared_writer_manifest_trust() {
    record_prepared_writer_activity(|activity| activity.manifest_trust_reductions += 1);
}

#[cfg(test)]
pub(crate) fn record_prepared_writer_manifest_quota() {
    record_prepared_writer_activity(|activity| activity.manifest_quota_computations += 1);
}

#[cfg(test)]
pub(crate) fn record_prepared_writer_hub_card_scan() {
    record_prepared_writer_activity(|activity| activity.hub_card_scans += 1);
}

#[cfg(test)]
pub(crate) fn record_prepared_writer_hub_card_decode() {
    record_prepared_writer_activity(|activity| activity.hub_card_decodes += 1);
}

#[cfg(test)]
pub(crate) fn record_prepared_writer_hub_card_trust() {
    record_prepared_writer_activity(|activity| activity.hub_card_trust_reductions += 1);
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
    if PREPARED_WRITER_DEPTH.get() != 0 {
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

    /// Reads only the bounded persisted frontier row for optimistic change detection.
    ///
    /// This token does not validate peer-governance evidence and must never grant authority.
    pub fn persisted_frontier_token(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
    ) -> Result<Option<PeerGovernanceFrontier>, PeerGovernanceStoreError> {
        if local_account == peer_account {
            return Err(PeerGovernanceStoreError::InvalidGuard);
        }
        let read = self.store.database().begin_read()?;
        frontier_in_read(&read, local_account, peer_account)
    }

    pub fn snapshot(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
    ) -> Result<Option<PeerGovernanceSnapshot>, PeerGovernanceStoreError> {
        let read = self.store.database().begin_read()?;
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
        let read = self.store.database().begin_read()?;
        let (snapshot, guard) = snapshot_with_guard_in_read(&read, local_account, peer_account)?;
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
        governance: &[GovernanceEnvelope],
    ) -> Result<PeerGovernanceFrontier, PeerGovernanceStoreError> {
        let prepared = self
            .prepare_merge(local_account, peer_account, governance)
            .map_err(map_delta_prepare_error)?;
        let frontier = prepared.proposed_frontier().clone();
        self.apply_prepared(&prepared)
            .map_err(map_delta_apply_error)?;
        Ok(frontier)
    }

    pub fn merge_manifest_proof(
        &self,
        local_account: AccountId,
        proof: &ManifestGovernanceProof,
    ) -> Result<PeerGovernanceFrontier, PeerGovernanceStoreError> {
        verify_manifest_governance_proof(proof)
            .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?;
        let manifest = proof
            .manifest
            .decode()
            .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?;
        let peer_account = manifest.id_body.account_id;
        let governance = proof.governance_operations.as_slice();
        validate_closure(local_account, peer_account, governance)?;
        let complete = validate_complete_governance(peer_account, governance)
            .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?;
        let derived = complete
            .authority_snapshot()
            .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?;
        if derived.manifest() != &manifest {
            return Err(PeerGovernanceStoreError::InvalidEvidence);
        }
        let mut manifests = ManifestCatalog::new();
        if let Some(checkpoint) = &proof.checkpoint {
            manifests
                .validate_and_insert_with_checkpoint(&manifest, governance, checkpoint)
                .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?;
        } else {
            manifests
                .validate_and_insert(&manifest, governance)
                .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?;
        }
        let _manifest = manifests
            .validated_manifest(manifest.manifest_id)
            .ok_or(PeerGovernanceStoreError::InvalidEvidence)?;

        let prepared = self
            .prepare_merge(local_account, peer_account, governance)
            .map_err(map_delta_prepare_error)?;
        let frontier = prepared.proposed_frontier().clone();
        self.apply_prepared(&prepared)
            .map_err(map_delta_apply_error)?;
        Ok(frontier)
    }
}

pub(crate) fn snapshot_with_guard_in_read(
    read: &ReadTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<
    (
        Option<PeerGovernanceReadSnapshot>,
        PeerGovernanceFrontierGuard,
    ),
    PeerGovernanceStoreError,
> {
    if local_account == peer_account {
        return Err(PeerGovernanceStoreError::InvalidGuard);
    }
    let snapshot = pair_snapshot_in_read(read, local_account, peer_account)?;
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
    Ok((snapshot, guard))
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
    write.open_table(schema::PEER_GOVERNANCE_FRONTIER)?.insert(
        frontier_key(local_account, peer_account).as_slice(),
        encode_canonical_body(&frontier)
            .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?
            .as_slice(),
    )?;
    crate::account_evidence::touch_for_pair_in_write(write, local_account, peer_account)?;
    Ok(Some(frontier))
}

/// Reopens a frontier that an abandoned refresh marked, keeping the stored evidence.
///
/// Returns `false` and changes nothing when the stored evidence no longer validates as complete
/// governance: that frontier stays fail-closed until a refresh replaces it.
pub(crate) fn clear_refresh_required_in_write(
    write: &WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<bool, PeerGovernanceStoreError> {
    let Some(current) = load_frontier_in_write(write, local_account, peer_account)? else {
        if !load_pair_in_write(write, local_account, peer_account)?.is_empty() {
            return Err(PeerGovernanceStoreError::Corrupt);
        }
        return Ok(true);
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
    if !current.refresh_required {
        return Ok(true);
    }
    let operations = union.values().cloned().collect::<Vec<_>>();
    if validate_complete_governance(peer_account, &operations).is_err() {
        return Ok(false);
    }
    let revision = current
        .revision
        .checked_add(1)
        .ok_or(PeerGovernanceStoreError::RevisionExhausted)?;
    let frontier = build_frontier(local_account, peer_account, revision, false, &union)?;
    write.open_table(schema::PEER_GOVERNANCE_FRONTIER)?.insert(
        frontier_key(local_account, peer_account).as_slice(),
        encode_canonical_body(&frontier)
            .map_err(|_| PeerGovernanceStoreError::InvalidEvidence)?
            .as_slice(),
    )?;
    crate::account_evidence::touch_for_pair_in_write(write, local_account, peer_account)?;
    Ok(true)
}

pub(crate) fn pair_snapshot_in_read(
    read: &ReadTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<Option<PeerGovernanceReadSnapshot>, PeerGovernanceStoreError> {
    let frontiers = read.open_table(schema::PEER_GOVERNANCE_FRONTIER)?;
    let evidence = read.open_table(schema::PEER_GOVERNANCE_EVIDENCE)?;
    pair_snapshot_from_tables(&frontiers, &evidence, local_account, peer_account)
}

fn pair_snapshot_from_tables<F, E>(
    frontiers: &F,
    evidence: &E,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<Option<PeerGovernanceReadSnapshot>, PeerGovernanceStoreError>
where
    F: ReadableTable<&'static [u8], &'static [u8]>,
    E: ReadableTable<&'static [u8], &'static [u8]>,
{
    let operations = load_pair(evidence, local_account, peer_account)?;
    let frontier = frontiers
        .get(frontier_key(local_account, peer_account).as_slice())?
        .map(|value| decode_canonical_body::<PeerGovernanceFrontier>(value.value()))
        .transpose()
        .map_err(canonical_peer_error)?;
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

/// R-SYNC-6: marks `peer_account`'s closure under `local_account` as used now, on the local
/// account's logical clock, for [`evict_room_overflow_in_write`].
pub(crate) fn touch_pair_in_write(
    write: &WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<(), StoreError> {
    let mut recency = write.open_table(schema::PEER_GOVERNANCE_ROOM_RECENCY)?;
    let last = recency
        .get(local_account.as_bytes().as_slice())?
        .map_or(0, |tick| tick.value());
    let tick = last.checked_add(1).ok_or(StoreError::Corrupt(
        "peer-governance recency clock is exhausted",
    ))?;
    recency.insert(local_account.as_bytes().as_slice(), tick)?;
    recency.insert(frontier_key(local_account, peer_account).as_slice(), tick)?;
    Ok(())
}

/// R-SYNC-6: keeps the room budget a cache. While the peers without a relationship reservation
/// hold more than it under `local_account`, the least recently used closure other than
/// `keep_peer`'s is dropped with its usage; the peer's next handshake or refresh fetches it
/// again. A pair without a recorded use counts as the oldest, and one with a refresh in flight
/// is kept.
///
/// Audit 2026-12-10 MEDIUM-2: what the room peers hold is the account's running usage total
/// less its reserved peers' closures -- one usage read and one frontier read per relationship
/// reservation, never a scan of the room closures -- so a write under the budget scans nothing.
/// Only a write past it scans, and then evicts down to [`ROOM_EVICTION_HEADROOM_DIVISOR`] below
/// the bound, so joining a large Space costs one scan per that many records, not one per
/// member.
pub(crate) fn evict_room_overflow_in_write(
    write: &WriteTransaction,
    local_account: AccountId,
    keep_peer: AccountId,
) -> Result<(), PeerGovernanceStoreError> {
    evict_room_overflow_within(
        write,
        local_account,
        keep_peer,
        MAX_ROOM_RECORDS_PER_ACCOUNT,
        MAX_ROOM_BYTES_PER_ACCOUNT,
    )
}

/// [`evict_room_overflow_in_write`] under an explicit room budget, which a test makes small.
fn evict_room_overflow_within(
    write: &WriteTransaction,
    local_account: AccountId,
    keep_peer: AccountId,
    max_records: u64,
    max_bytes: u64,
) -> Result<(), PeerGovernanceStoreError> {
    let reserved =
        crate::relationship::reservation::account_snapshot_in_write(write, local_account)
            .map_err(|_| PeerGovernanceStoreError::Corrupt)?
            .into_iter()
            .map(|reservation| reservation.descriptor.peer_account)
            .collect::<std::collections::BTreeSet<_>>();
    let (room_records, room_bytes) = room_usage_in_write(write, local_account, &reserved)?;
    if room_records <= max_records && room_bytes <= max_bytes {
        return Ok(());
    }
    let low_records = max_records - max_records / ROOM_EVICTION_HEADROOM_DIVISOR;
    let low_bytes = max_bytes - max_bytes / ROOM_EVICTION_HEADROOM_DIVISOR;
    let (mut records, mut bytes) = (0_u64, 0_u64);
    let mut candidates = Vec::new();
    {
        let frontiers = write.open_table(schema::PEER_GOVERNANCE_FRONTIER)?;
        let recency = write.open_table(schema::PEER_GOVERNANCE_ROOM_RECENCY)?;
        let start = frontier_key(local_account, AccountId::from_bytes([0; 32]));
        let end = frontier_key(local_account, AccountId::from_bytes([0xff; 32]));
        for entry in frontiers.range(start.as_slice()..=end.as_slice())? {
            let (key, value) = entry?;
            let peer_account = AccountId::from_bytes(
                key.value()
                    .get(AccountId::BYTE_LEN..)
                    .and_then(|peer| peer.try_into().ok())
                    .ok_or(PeerGovernanceStoreError::Corrupt)?,
            );
            if reserved.contains(&peer_account) {
                continue;
            }
            #[cfg(test)]
            ROOM_EVICTION_SCANNED.with(|scanned| scanned.set(scanned.get() + 1));
            let frontier = decode_canonical_body::<PeerGovernanceFrontier>(value.value())
                .map_err(canonical_peer_error)?;
            records = records
                .checked_add(frontier.record_count)
                .ok_or(PeerGovernanceStoreError::Corrupt)?;
            bytes = bytes
                .checked_add(frontier.canonical_bytes)
                .ok_or(PeerGovernanceStoreError::Corrupt)?;
            if peer_account != keep_peer {
                let tick = recency.get(key.value())?.map_or(0, |tick| tick.value());
                candidates.push((tick, peer_account, frontier));
            }
        }
    }
    candidates.sort_unstable_by_key(|(tick, peer_account, _)| (*tick, *peer_account));
    for (_, peer_account, frontier) in candidates {
        if records <= low_records && bytes <= low_bytes {
            break;
        }
        if crate::peer_governance_refresh::refresh_exists_in_write(
            write,
            local_account,
            peer_account,
        )? {
            continue;
        }
        remove_pair_in_write(write, &frontier)?;
        records -= frontier.record_count;
        bytes -= frontier.canonical_bytes;
    }
    Ok(())
}

/// Audit 2026-12-10 MEDIUM-2: the records and bytes the peers without a relationship
/// reservation hold under `local_account`, from the account's running usage total less the
/// closures of `reserved`, its reserved peers: one point read each, never a scan. The usage row
/// counts every stored closure of the account, so this is exact.
fn room_usage_in_write(
    write: &WriteTransaction,
    local_account: AccountId,
    reserved: &std::collections::BTreeSet<AccountId>,
) -> Result<(u64, u64), PeerGovernanceStoreError> {
    let Some(usage) = write
        .open_table(schema::PEER_GOVERNANCE_USAGE)?
        .get(local_account.as_bytes().as_slice())?
        .map(|value| repository_usage::decode_peer_governance_usage(value.value()))
        .transpose()?
    else {
        return Ok((0, 0));
    };
    let (mut records, mut bytes) = (usage.record_count, usage.canonical_envelope_bytes);
    let frontiers = write.open_table(schema::PEER_GOVERNANCE_FRONTIER)?;
    for peer_account in reserved {
        let Some(value) = frontiers.get(frontier_key(local_account, *peer_account).as_slice())?
        else {
            continue;
        };
        let frontier = decode_canonical_body::<PeerGovernanceFrontier>(value.value())
            .map_err(canonical_peer_error)?;
        records = records
            .checked_sub(frontier.record_count)
            .ok_or(PeerGovernanceStoreError::Corrupt)?;
        bytes = bytes
            .checked_sub(frontier.canonical_bytes)
            .ok_or(PeerGovernanceStoreError::Corrupt)?;
    }
    Ok((records, bytes))
}

/// Drops one stored closure, its frontier and its last use, and takes its records and bytes
/// off the account and directory usage. The peer's trusted manifests go with the last thing on
/// this device that holds them ([`release_unheld_peer_manifests_in_write`]).
fn remove_pair_in_write(
    write: &WriteTransaction,
    frontier: &PeerGovernanceFrontier,
) -> Result<(), PeerGovernanceStoreError> {
    let (local_account, peer_account) = (frontier.local_account, frontier.peer_account);
    let union = load_pair_in_write(write, local_account, peer_account)?;
    if *frontier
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
    {
        let mut evidence = write.open_table(schema::PEER_GOVERNANCE_EVIDENCE)?;
        for operation_id in union.keys() {
            evidence.remove(evidence_key(local_account, peer_account, *operation_id).as_slice())?;
        }
    }
    let key = frontier_key(local_account, peer_account);
    write
        .open_table(schema::PEER_GOVERNANCE_FRONTIER)?
        .remove(key.as_slice())?;
    write
        .open_table(schema::PEER_GOVERNANCE_ROOM_RECENCY)?
        .remove(key.as_slice())?;
    let mut usage = write.open_table(schema::PEER_GOVERNANCE_USAGE)?;
    let mut account = usage
        .get(local_account.as_bytes().as_slice())?
        .map(|value| repository_usage::decode_peer_governance_usage(value.value()))
        .transpose()?
        .ok_or(PeerGovernanceStoreError::Corrupt)?;
    account.record_count = account
        .record_count
        .checked_sub(frontier.record_count)
        .ok_or(PeerGovernanceStoreError::Corrupt)?;
    account.canonical_envelope_bytes = account
        .canonical_envelope_bytes
        .checked_sub(frontier.canonical_bytes)
        .ok_or(PeerGovernanceStoreError::Corrupt)?;
    usage.insert(
        local_account.as_bytes().as_slice(),
        repository_usage::encode_peer_governance_usage(&account)?.as_slice(),
    )?;
    drop(usage);
    let mut directory_usage = write.open_table(schema::PEER_GOVERNANCE_DIRECTORY_USAGE)?;
    let mut directory = directory_usage
        .get(repository_usage::DIRECTORY_USAGE_KEY.as_slice())?
        .map(|value| repository_usage::decode_peer_governance_directory_usage(value.value()))
        .transpose()?
        .ok_or(PeerGovernanceStoreError::Corrupt)?;
    directory.record_count = directory
        .record_count
        .checked_sub(frontier.record_count)
        .ok_or(PeerGovernanceStoreError::Corrupt)?;
    directory.canonical_envelope_bytes = directory
        .canonical_envelope_bytes
        .checked_sub(frontier.canonical_bytes)
        .ok_or(PeerGovernanceStoreError::Corrupt)?;
    directory_usage.insert(
        repository_usage::DIRECTORY_USAGE_KEY.as_slice(),
        repository_usage::encode_peer_governance_directory_usage(&directory)?.as_slice(),
    )?;
    drop(directory_usage);
    release_unheld_peer_manifests_in_write(write, peer_account)?;
    Ok(())
}

impl Store {
    /// Drops `peer_account`'s trusted manifests when nothing on this device holds the account
    /// any more ([`release_unheld_peer_manifests_in_write`]): a write that stored a peer's
    /// manifest from a closure snapshot calls it, so a closure evicted in between never leaves
    /// that manifest behind for good. A held peer is left alone. Returns whether they went.
    pub fn release_peer_manifests_if_unheld(
        &self,
        peer_account: AccountId,
    ) -> Result<bool, PeerGovernanceStoreError> {
        let write = crate::durable_write(&self.database())?;
        let released = release_unheld_peer_manifests_in_write(&write, peer_account)?;
        write.commit()?;
        Ok(released)
    }
}

/// Whether `account` is the user's: a local account, or a relationship peer a local account
/// reserves. Its trusted manifests are never refused by the stranger flood bounds
/// (`manifest::state`); a peer cached only in the room budget is a stranger there.
pub(crate) fn account_is_held_in_read(
    read: &ReadTransaction,
    account: AccountId,
) -> Result<bool, crate::ManifestStoreError> {
    account_is_held(
        &read.open_table(schema::GOVERNANCE_FRONTIER)?,
        &read.open_table(schema::PEER_GOVERNANCE_USAGE)?,
        &read.open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?,
        account,
    )
}

/// [`account_is_held_in_read`] inside a write transaction.
pub(crate) fn account_is_held_in_write(
    write: &WriteTransaction,
    account: AccountId,
) -> Result<bool, crate::ManifestStoreError> {
    account_is_held(
        &write.open_table(schema::GOVERNANCE_FRONTIER)?,
        &write.open_table(schema::PEER_GOVERNANCE_USAGE)?,
        &write.open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?,
        account,
    )
}

fn account_is_held<G, U, R>(
    governance: &G,
    usage: &U,
    reservations: &R,
    account: AccountId,
) -> Result<bool, crate::ManifestStoreError>
where
    G: ReadableTable<&'static [u8], &'static [u8]>,
    U: ReadableTable<&'static [u8], &'static [u8]>,
    R: ReadableTable<&'static [u8], &'static [u8]>,
{
    if governance.get(account.as_bytes().as_slice())?.is_some() {
        return Ok(true);
    }
    let mut locals = std::collections::BTreeSet::new();
    for entry in governance.iter()?.chain(usage.iter()?) {
        let (key, _) = entry?;
        if let Ok(local) = <[u8; 32]>::try_from(key.value()) {
            locals.insert(AccountId::from_bytes(local));
        }
    }
    for local in locals {
        if crate::relationship::reservation::peer_reserved_in_table(reservations, local, account)
            .map_err(|_| {
                crate::ManifestStoreError::Corrupt("relationship reservation is unreadable")
            })?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Drops `peer_account`'s trusted manifests once nothing on this device holds the account: it
/// is no local account, no local account keeps its governance closure or a relationship
/// reservation for it, and no HubCard of it is stored. Its manifests derive from the closure
/// just dropped, and the closure the next handshake or refresh fetches stores them again. So
/// the trusted manifests follow the accounts this device holds now, never every Space member
/// it ever met. Returns whether they were dropped.
pub(crate) fn release_unheld_peer_manifests_in_write(
    write: &WriteTransaction,
    peer_account: AccountId,
) -> Result<bool, PeerGovernanceStoreError> {
    if crate::account_evidence::is_local_account_in_write(write, peer_account)
        .map_err(|_| PeerGovernanceStoreError::Corrupt)?
    {
        return Ok(false);
    }
    // The local accounts: those whose own governance this store keeps, and those it keeps
    // peer governance under.
    let mut locals = std::collections::BTreeSet::new();
    for table in [schema::GOVERNANCE_FRONTIER, schema::PEER_GOVERNANCE_USAGE] {
        let table = write.open_table(table)?;
        for entry in table.iter()? {
            let (key, _) = entry?;
            locals.insert(AccountId::from_bytes(
                key.value()
                    .try_into()
                    .map_err(|_| PeerGovernanceStoreError::Corrupt)?,
            ));
        }
    }
    {
        let frontiers = write.open_table(schema::PEER_GOVERNANCE_FRONTIER)?;
        for local in &locals {
            if frontiers
                .get(frontier_key(*local, peer_account).as_slice())?
                .is_some()
                || crate::relationship::reservation::peer_reserved_in_write(
                    write,
                    *local,
                    peer_account,
                )
                .map_err(|_| PeerGovernanceStoreError::Corrupt)?
            {
                return Ok(false);
            }
        }
    }
    {
        let cards = write.open_table(schema::HUB_CARDS)?;
        let start = peer_account.as_bytes().to_vec();
        let mut end = peer_account.as_bytes().to_vec();
        end.extend_from_slice(&[0xff; 128]);
        if cards
            .range(start.as_slice()..=end.as_slice())?
            .next()
            .transpose()?
            .is_some()
        {
            return Ok(false);
        }
    }
    Ok(
        crate::manifest::release_account_trusted_in_write(write, peer_account)
            .map_err(|_| PeerGovernanceStoreError::Corrupt)?
            > 0,
    )
}

pub(crate) fn frontier_in_read(
    read: &ReadTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<Option<PeerGovernanceFrontier>, PeerGovernanceStoreError> {
    read.open_table(schema::PEER_GOVERNANCE_FRONTIER)?
        .get(frontier_key(local_account, peer_account).as_slice())?
        .map(|value| decode_canonical_body::<PeerGovernanceFrontier>(value.value()))
        .transpose()
        .map_err(canonical_peer_error)
}

pub(crate) fn frontier_matches_evidence(
    frontier: &PeerGovernanceFrontier,
    local_account: AccountId,
    peer_account: AccountId,
    governance: &[GovernanceEnvelope],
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
    governance: &[GovernanceEnvelope],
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
    union: &BTreeMap<GovernanceOpId, GovernanceEnvelope>,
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
) -> Result<BTreeMap<GovernanceOpId, GovernanceEnvelope>, PeerGovernanceStoreError> {
    #[cfg(test)]
    LOAD_PAIR_IN_WRITE_CALLS.set(LOAD_PAIR_IN_WRITE_CALLS.get() + 1);
    let table = write.open_table(schema::PEER_GOVERNANCE_EVIDENCE)?;
    load_pair(&table, local_account, peer_account)
}

fn load_pair<T>(
    table: &T,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<BTreeMap<GovernanceOpId, GovernanceEnvelope>, PeerGovernanceStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    #[cfg(test)]
    record_prepared_writer_closure_iteration();
    let (start, end) = evidence_range(local_account, peer_account);
    let mut result = BTreeMap::new();
    for entry in table.range(start.as_slice()..=end.as_slice())? {
        let (key, value) = entry?;
        let (_, _, operation_id) = decode_evidence_key(key.value())?;
        #[cfg(test)]
        record_prepared_writer_closure_decode();
        let envelope = decode_canonical_body::<GovernanceEnvelope>(value.value())
            .map_err(canonical_peer_error)?;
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
        .open_table(schema::PEER_GOVERNANCE_FRONTIER)?
        .get(frontier_key(local_account, peer_account).as_slice())?
        .map(|value| decode_canonical_body::<PeerGovernanceFrontier>(value.value()))
        .transpose()
        .map_err(canonical_peer_error)
}

#[cfg(test)]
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
) -> Result<Option<GovernanceEnvelope>, PeerGovernanceStoreError> {
    let key = evidence_key(local_account, peer_account, operation_id);
    read.open_table(schema::PEER_GOVERNANCE_EVIDENCE)?
        .get(key.as_slice())?
        .map(|value| {
            let envelope = decode_canonical_body::<GovernanceEnvelope>(value.value())
                .map_err(canonical_peer_error)?;
            if envelope.unsigned.governance_op_id != operation_id
                || envelope.unsigned.id_body.account_id != peer_account
            {
                return Err(PeerGovernanceStoreError::Corrupt);
            }
            Ok(envelope)
        })
        .transpose()
}

#[cfg(test)]
fn audit_inner(database: &redb::Database) -> Result<(), PeerGovernanceStoreError> {
    let read = database.begin_read()?;
    let evidence = read.open_table(schema::PEER_GOVERNANCE_EVIDENCE)?;
    let frontiers = read.open_table(schema::PEER_GOVERNANCE_FRONTIER)?;
    let manifests = read.open_table(schema::MANIFESTS)?;
    if evidence.len()? > MAX_RECORDS_PER_DIRECTORY {
        return Err(PeerGovernanceStoreError::QuotaExceeded);
    }
    let mut pairs =
        BTreeMap::<(AccountId, AccountId), BTreeMap<GovernanceOpId, GovernanceEnvelope>>::new();
    for entry in evidence.iter()? {
        let (key, value) = entry?;
        let (local, peer, operation_id) = decode_evidence_key(key.value())?;
        let envelope = decode_canonical_body::<GovernanceEnvelope>(value.value())
            .map_err(canonical_peer_error)?;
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
        let current = validate_complete_governance(*peer, &envelopes)
            .map_err(|_| PeerGovernanceStoreError::Corrupt)?;
        let manifest = current
            .authority_snapshot()
            .map_err(|_| PeerGovernanceStoreError::Corrupt)?
            .manifest()
            .clone();
        let (manifest_key, manifest_value) = crate::manifest::trusted_record(&manifest)
            .map_err(|_| PeerGovernanceStoreError::Corrupt)?;
        let stored_manifest = manifests
            .get(manifest_key.as_slice())?
            .ok_or(PeerGovernanceStoreError::Corrupt)?;
        if stored_manifest.value() != manifest_value.as_slice() {
            return Err(PeerGovernanceStoreError::Corrupt);
        }
        let stored = frontiers
            .get(frontier_key(*local, *peer).as_slice())?
            .ok_or(PeerGovernanceStoreError::Corrupt)?;
        let stored = decode_canonical_body::<PeerGovernanceFrontier>(stored.value())
            .map_err(canonical_peer_error)?;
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
    if frontiers.len()? != pairs.len() as u64 {
        return Err(PeerGovernanceStoreError::Corrupt);
    }
    let usage = read.open_table(schema::PEER_GOVERNANCE_USAGE)?;
    let mut observed = BTreeMap::new();
    for entry in usage.iter()? {
        let (key, value) = entry?;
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
        .open_table(schema::PEER_GOVERNANCE_DIRECTORY_USAGE)?
        .get(repository_usage::DIRECTORY_USAGE_KEY.as_slice())?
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

#[cfg(test)]
fn add_audited_usage(
    account: &mut repository_usage::PeerGovernanceUsage,
    directory: &mut repository_usage::PeerGovernanceDirectoryUsage,
    record_count: u64,
    canonical_bytes: u64,
) -> Result<(), PeerGovernanceStoreError> {
    account.record_count = account
        .record_count
        .checked_add(record_count)
        .filter(|count| *count <= MAX_RECORDS_PER_ACCOUNT)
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
    use hub_core::{governance::GovernanceRefs, ids::IrohEndpointId};
    use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};

    use super::*;

    struct CountingEntropy(u64);

    impl EntropySource for CountingEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            self.0 = self.0.wrapping_add(1);
            let counter = self.0.to_le_bytes();
            for (index, byte) in destination.iter_mut().enumerate() {
                *byte = counter[index % counter.len()] ^ index.to_le_bytes()[0];
            }
            Ok(())
        }
    }

    /// A fresh account's one-record governance closure.
    fn peer_closure(entropy: &mut CountingEntropy) -> (AccountId, Vec<GovernanceEnvelope>) {
        let root = AccountMnemonic::generate(entropy)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, entropy).unwrap();
        let authorization = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([7; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        (root.account_id(), vec![authorization])
    }

    /// A fresh account's linear closure of `length` operations: authorize and remove cycles.
    fn peer_chain(
        entropy: &mut CountingEntropy,
        length: usize,
    ) -> (AccountId, Vec<GovernanceEnvelope>) {
        let root = AccountMnemonic::generate(entropy)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let mut operations: Vec<GovernanceEnvelope> = Vec::with_capacity(length);
        let mut active: Option<DeviceKeyBundle> = None;
        for index in 0..length {
            let parents = GovernanceRefs::new(
                operations
                    .last()
                    .map(|last| last.unsigned.governance_op_id)
                    .into_iter()
                    .collect(),
            )
            .unwrap();
            let height = u64::try_from(index).unwrap();
            let operation = match active.take() {
                None => {
                    let device = DeviceKeyBundle::generate(1, entropy).unwrap();
                    let operation = root
                        .authorize_device(
                            &device,
                            IrohEndpointId::from_bytes(device.device_id().into_bytes()),
                            parents,
                            height,
                        )
                        .unwrap();
                    active = Some(device);
                    operation
                }
                Some(device) => root
                    .revoke_device(
                        device.device_id(),
                        device.generation(),
                        0,
                        None,
                        parents,
                        height,
                    )
                    .unwrap(),
            };
            operations.push(operation);
        }
        (root.account_id(), operations)
    }

    /// A stranger past the room per-peer flood bound is refused alone: the members already
    /// cached, one of them just under that bound, stay.
    /// A peer's stored governance keeps only its base checkpoint and what is above it: a pruned
    /// closure over stored history deletes what the checkpoint covers and releases its usage.
    #[test]
    fn a_peer_checkpoint_prunes_the_stored_peer_governance() {
        use hub_core::governance::GovernanceRefs;
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local = AccountId::from_bytes([92; 32]);
        let root = hub_crypto::AccountMnemonic::import(
            "legal winner thank year wave sausage worth useful legal winner thank yellow",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
        let peer = root.account_id();
        let device = hub_crypto::DeviceKeyBundle::generate(1, &mut CountingEntropy(500)).unwrap();
        let mut ops = vec![
            root.authorize_device(
                &device,
                hub_core::ids::IrohEndpointId::from_bytes([3; 32]),
                GovernanceRefs::new(vec![]).unwrap(),
                0,
            )
            .unwrap(),
        ];
        for height in 1..=5_u64 {
            let parent = ops.last().unwrap().unsigned.governance_op_id;
            ops.push(
                root.revoke_device(
                    hub_core::ids::DeviceId::from_bytes([8; 32]),
                    1,
                    0,
                    None,
                    GovernanceRefs::new(vec![parent]).unwrap(),
                    height,
                )
                .unwrap(),
            );
        }
        store
            .peer_governance()
            .merge_verified_closure(local, peer, &ops)
            .unwrap();
        let complete = validate_complete_governance(peer, &ops).unwrap();
        let payload = hub_viewbase::governance_checkpoint_payloads(&complete)
            .unwrap()
            .remove(0);
        let last = ops.last().unwrap();
        let checkpoint = root
            .sign_governance_checkpoint(
                &payload,
                GovernanceRefs::new(vec![last.unsigned.governance_op_id]).unwrap(),
                last.unsigned.id_body.logical_height + 1,
            )
            .unwrap();
        let seen = device
            .signing_key()
            .sign_checkpoint_seen(
                &hub_core::governance::GovernanceCheckpointSeenPayload {
                    version: hub_core::wire::WireVersion::new(),
                    account_id: peer,
                    device_id: device.device_id(),
                    device_generation: device.generation(),
                    checkpoint_id: checkpoint.unsigned.governance_op_id,
                    ext: Default::default(),
                },
                GovernanceRefs::new(vec![checkpoint.unsigned.governance_op_id]).unwrap(),
                checkpoint.unsigned.id_body.logical_height + 1,
            )
            .unwrap();
        let pruned_closure = vec![checkpoint.clone(), seen.clone()];
        let usage_before = {
            let read = store.database().begin_read().unwrap();
            let table = read.open_table(schema::PEER_GOVERNANCE_USAGE).unwrap();
            repository_usage::decode_peer_governance_usage(
                table
                    .get(local.as_bytes().as_slice())
                    .unwrap()
                    .unwrap()
                    .value(),
            )
            .unwrap()
        };
        let alone =
            hub_viewbase::ValidatedGovernanceClosure::validate(peer, pruned_closure.clone());
        assert!(alone.is_ok(), "{:?}", alone.err());
        let full = hub_viewbase::ValidatedGovernanceClosure::validate(peer, ops.clone()).unwrap();
        let union = full.union(alone.as_ref().unwrap());
        assert!(union.is_ok(), "{:?}", union.err());
        let pruned = union.unwrap().pruned_to_base();
        assert!(pruned.is_ok(), "{:?}", pruned.err());
        let prepared = store
            .peer_governance()
            .prepare_merge(local, peer, &pruned_closure);
        assert!(prepared.is_ok(), "prepare {:?}", prepared.err());
        let applied = store.peer_governance().apply_prepared(&prepared.unwrap());
        assert!(applied.is_ok(), "apply {:?}", applied.err());
        let snapshot = store
            .peer_governance()
            .snapshot(local, peer)
            .unwrap()
            .unwrap();
        let mut expected = pruned_closure.clone();
        expected.sort_by_key(|operation| operation.unsigned.governance_op_id);
        assert_eq!(snapshot.operations, expected);
        assert_eq!(snapshot.frontier.record_count, 2);
        let read = store.database().begin_read().unwrap();
        let table = read.open_table(schema::PEER_GOVERNANCE_USAGE).unwrap();
        let usage = repository_usage::decode_peer_governance_usage(
            table
                .get(local.as_bytes().as_slice())
                .unwrap()
                .unwrap()
                .value(),
        )
        .unwrap();
        assert_eq!(usage.record_count, usage_before.record_count - 4);
        drop((table, read));
        audit(&store.database()).unwrap();
        // The pruned peer authority equals the full one.
        let pruned = validate_complete_governance(peer, &snapshot.operations).unwrap();
        assert_eq!(
            pruned.reduction().manifest,
            validate_complete_governance(peer, &[ops.clone(), pruned_closure].concat())
                .unwrap()
                .reduction()
                .manifest
        );
    }

    #[test]
    fn a_flooding_stranger_is_refused_alone() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local = AccountId::from_bytes([91; 32]);
        let mut entropy = CountingEntropy(1_000);
        // An odd length ends on an authorization, so the member keeps an active device.
        let (member, member_closure) = peer_chain(
            &mut entropy,
            usize::try_from(MAX_ROOM_RECORDS_PER_PEER).unwrap() - 1,
        );
        store
            .peer_governance()
            .merge_verified_closure(local, member, &member_closure)
            .unwrap();
        let (small, small_closure) = peer_closure(&mut entropy);
        store
            .peer_governance()
            .merge_verified_closure(local, small, &small_closure)
            .unwrap();
        let flood_length = usize::try_from(MAX_ROOM_RECORDS_PER_PEER).unwrap() + 1;
        let (stranger, flood) = peer_chain(&mut entropy, flood_length);
        assert!(matches!(
            store
                .peer_governance()
                .merge_verified_closure(local, stranger, &flood),
            Err(PeerGovernanceStoreError::QuotaExceeded)
        ));
        assert!(
            store
                .peer_governance()
                .snapshot(local, stranger)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store
                .peer_governance()
                .snapshot(local, member)
                .unwrap()
                .unwrap()
                .operations
                .len(),
            member_closure.len()
        );
        assert!(
            store
                .peer_governance()
                .snapshot(local, small)
                .unwrap()
                .is_some()
        );
        audit(&store.database()).unwrap();
    }

    /// R-SYNC-6: past the room budget, the least recently used closure of a peer without a
    /// relationship is evicted with its usage, never the one being written, and the store still
    /// audits clean.
    #[test]
    fn full_room_budget_evicts_the_least_recently_used_closure() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local = AccountId::from_bytes([90; 32]);
        let mut entropy = CountingEntropy(0);
        let peers = (0..3)
            .map(|_| peer_closure(&mut entropy))
            .collect::<Vec<_>>();
        for (peer, closure) in &peers {
            store
                .peer_governance()
                .merge_verified_closure(local, *peer, closure)
                .unwrap();
        }
        // The first peer is used again, so the second is now the least recently used.
        store
            .peer_governance()
            .merge_verified_closure(local, peers[0].0, &peers[0].1)
            .unwrap();

        let write = store.database().begin_write().unwrap();
        evict_room_overflow_within(&write, local, peers[2].0, 2, u64::MAX).unwrap();
        write.commit().unwrap();

        let snapshot = |peer: AccountId| store.peer_governance().snapshot(local, peer).unwrap();
        assert!(snapshot(peers[0].0).is_some());
        assert!(snapshot(peers[1].0).is_none());
        assert!(snapshot(peers[2].0).is_some());
        let trusted = |peer: AccountId| store.manifests().trusted_usage(peer).unwrap().records;
        assert_eq!(trusted(peers[0].0), 1);
        assert_eq!(
            trusted(peers[1].0),
            0,
            "the evicted member's manifests go with it"
        );
        assert_eq!(trusted(peers[2].0), 1);
        audit(&store.database()).unwrap();
    }

    /// The room closures eviction scans read on this thread since the last call.
    fn take_room_eviction_scanned() -> usize {
        ROOM_EVICTION_SCANNED.with(|scanned| scanned.replace(0))
    }

    /// The records the room peers hold under `local`, by a full scan.
    fn room_records(store: &Store, local: AccountId) -> u64 {
        let read = store.database().begin_read().unwrap();
        let frontiers = read.open_table(schema::PEER_GOVERNANCE_FRONTIER).unwrap();
        let start = frontier_key(local, AccountId::from_bytes([0; 32]));
        let end = frontier_key(local, AccountId::from_bytes([0xff; 32]));
        frontiers
            .range(start.as_slice()..=end.as_slice())
            .unwrap()
            .map(|entry| {
                decode_canonical_body::<PeerGovernanceFrontier>(entry.unwrap().1.value())
                    .unwrap()
                    .record_count
            })
            .sum()
    }

    /// Audit 2026-12-10 MEDIUM-2: joining a large Space writes one closure per member, and each
    /// write used to scan every room closure the account holds -- quadratic in the Space's size.
    /// A write that leaves the room budget unfilled now reads the running total and scans
    /// nothing.
    #[test]
    fn a_write_under_the_room_budget_scans_no_closure() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local = AccountId::from_bytes([91; 32]);
        let mut entropy = CountingEntropy(0);
        take_room_eviction_scanned();
        for _ in 0..40 {
            let (peer, closure) = peer_closure(&mut entropy);
            store
                .peer_governance()
                .merge_verified_closure(local, peer, &closure)
                .unwrap();
            let write = store.database().begin_write().unwrap();
            evict_room_overflow_within(&write, local, peer, 1_000, u64::MAX).unwrap();
            write.commit().unwrap();
        }
        assert_eq!(
            take_room_eviction_scanned(),
            0,
            "no write scanned a closure"
        );
        assert_eq!(room_records(&store, local), 40, "nothing was evicted");
        audit(&store.database()).unwrap();
    }

    /// Audit 2026-12-10 MEDIUM-2: a full room budget evicts below its bound, so the writes that
    /// follow fit again without a scan: one scan per several writes, not one per write, and the
    /// budget still holds after every write.
    #[test]
    fn a_full_room_budget_scans_once_per_several_writes() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local = AccountId::from_bytes([92; 32]);
        let mut entropy = CountingEntropy(0);
        let budget = 16_u64;
        let (mut past_budget, mut scanning_writes) = (0, 0);
        for written in 1..=64_u64 {
            let (peer, closure) = peer_closure(&mut entropy);
            store
                .peer_governance()
                .merge_verified_closure(local, peer, &closure)
                .unwrap();
            take_room_eviction_scanned();
            let write = store.database().begin_write().unwrap();
            evict_room_overflow_within(&write, local, peer, budget, u64::MAX).unwrap();
            write.commit().unwrap();
            if written > budget {
                past_budget += 1;
                if take_room_eviction_scanned() > 0 {
                    scanning_writes += 1;
                }
            }
            assert!(room_records(&store, local) <= budget, "the budget holds");
        }
        assert!(
            scanning_writes * 2 <= past_budget,
            "{scanning_writes} of {past_budget} writes past the budget scanned"
        );
        audit(&store.database()).unwrap();
    }

    /// Audit 2026-12-10 MEDIUM-2: one 5,000-member Space, at about 16 records and 1 KiB a record
    /// per member (the per-peer bound's own ratio), fits the room budget whole.
    #[test]
    fn one_five_thousand_member_space_fits_the_room_budget() {
        let records = 5_000 * 16;
        assert!(MAX_ROOM_RECORDS_PER_ACCOUNT >= records);
        assert!(MAX_ROOM_BYTES_PER_ACCOUNT >= records * 1024);
    }

    /// L5: every Space member ever met used to keep its trusted manifests after its closure was
    /// evicted, so the store-wide trusted-manifest quota (200,000) filled with history and then
    /// refused every new manifest, a contact's included. Now the trusted manifests follow the
    /// closures held: past many times the room budget's worth of members, the store holds the
    /// manifests of the held members alone, and a member met again is stored again.
    #[test]
    fn evicted_members_release_their_manifests_so_the_store_tracks_held_accounts() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local = AccountId::from_bytes([90; 32]);
        let mut entropy = CountingEntropy(0);
        let budget = 2_u64;
        let total = |store: &Store| {
            let read = store.database().begin_read().unwrap();
            let states = read.open_table(schema::MANIFEST_STATE).unwrap();
            states
                .get(b"global".as_slice())
                .unwrap()
                .map_or(0, |value| {
                    u64::from_be_bytes(value.value()[10..18].try_into().unwrap())
                })
        };
        let mut met = Vec::new();
        for _ in 0..24 {
            let (peer, closure) = peer_closure(&mut entropy);
            store
                .peer_governance()
                .merge_verified_closure(local, peer, &closure)
                .unwrap();
            let write = store.database().begin_write().unwrap();
            evict_room_overflow_within(&write, local, peer, budget, u64::MAX).unwrap();
            write.commit().unwrap();
            assert!(
                total(&store) <= budget,
                "only the held members' manifests stay"
            );
            met.push((peer, closure));
        }
        audit(&store.database()).unwrap();
        let (first, closure) = &met[0];
        assert_eq!(store.manifests().trusted_usage(*first).unwrap().records, 0);
        store
            .peer_governance()
            .merge_verified_closure(local, *first, closure)
            .unwrap();
        assert_eq!(
            store.manifests().trusted_usage(*first).unwrap().records,
            1,
            "a member met again is stored again"
        );
        audit(&store.database()).unwrap();
    }

    #[test]
    fn restart_usage_caps_accept_boundaries_and_reject_each_overflow() {
        let account_id = AccountId::from_bytes([1; 32]);
        let mut account = repository_usage::PeerGovernanceUsage::zero(account_id);
        let mut directory = repository_usage::PeerGovernanceDirectoryUsage::default();
        add_audited_usage(
            &mut account,
            &mut directory,
            MAX_RECORDS_PER_ACCOUNT,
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

pub(crate) fn frontier_key(local: AccountId, peer: AccountId) -> [u8; FRONTIER_KEY_BYTES] {
    let mut key = [0_u8; FRONTIER_KEY_BYTES];
    key[..32].copy_from_slice(local.as_bytes());
    key[32..].copy_from_slice(peer.as_bytes());
    key
}

fn map_delta_prepare_error(error: PeerGovernanceDeltaPrepareError) -> PeerGovernanceStoreError {
    match error {
        PeerGovernanceDeltaPrepareError::Store(error) => PeerGovernanceStoreError::Store(error),
        PeerGovernanceDeltaPrepareError::CurrentRefreshRequired => {
            PeerGovernanceStoreError::RefreshInProgress
        }
        PeerGovernanceDeltaPrepareError::QuotaExceeded => PeerGovernanceStoreError::QuotaExceeded,
        PeerGovernanceDeltaPrepareError::RevisionExhausted => {
            PeerGovernanceStoreError::RevisionExhausted
        }
        PeerGovernanceDeltaPrepareError::Corrupt => PeerGovernanceStoreError::Corrupt,
        PeerGovernanceDeltaPrepareError::InvalidScope
        | PeerGovernanceDeltaPrepareError::InvalidEvidence
        | PeerGovernanceDeltaPrepareError::CurrentConflict => {
            PeerGovernanceStoreError::InvalidEvidence
        }
    }
}

fn map_delta_apply_error(error: PeerGovernanceDeltaApplyError) -> PeerGovernanceStoreError {
    match error {
        PeerGovernanceDeltaApplyError::Store(error) => PeerGovernanceStoreError::Store(error),
        PeerGovernanceDeltaApplyError::Manifest(error) => PeerGovernanceStoreError::Manifest(error),
        PeerGovernanceDeltaApplyError::QuotaExceeded => PeerGovernanceStoreError::QuotaExceeded,
        PeerGovernanceDeltaApplyError::CasChanged
        | PeerGovernanceDeltaApplyError::EvidenceChanged => {
            PeerGovernanceStoreError::FrontierChanged
        }
        PeerGovernanceDeltaApplyError::Corrupt => PeerGovernanceStoreError::Corrupt,
        PeerGovernanceDeltaApplyError::InvalidPrepared => PeerGovernanceStoreError::InvalidEvidence,
        #[cfg(test)]
        PeerGovernanceDeltaApplyError::InjectedWriteFault => {
            PeerGovernanceStoreError::InvalidEvidence
        }
    }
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

store_error_from_redb!(PeerGovernanceStoreError);
