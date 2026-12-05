use std::collections::BTreeSet;

use hub_core::{
    codec::encode_canonical_body,
    governance::GovernanceEnvelope,
    ids::{AccountId, GovernanceOpId},
    manifest::DeviceManifest,
    manifest_authority::ManifestAuthorityCommitment,
    peer_governance::{
        MAX_PEER_GOVERNANCE_RECORDS, PeerGovernanceEvidenceEntry,
        PeerGovernanceEvidenceSetHashBody, PeerGovernanceFrontier,
        derive_peer_governance_envelope_digest, derive_peer_governance_evidence_set_hash,
    },
    wire::WireVersion,
};
use hub_viewbase::{GovernanceCasSnapshot, ValidatedGovernanceClosure, ValidatedManifest};
use redb::{ReadableDatabase, ReadableTable, WriteTransaction};

use crate::{ManifestStoreError, StoreError, repository_usage, schema};

use super::{
    MAX_BYTES_PER_ACCOUNT, MAX_BYTES_PER_DIRECTORY, MAX_BYTES_PER_PEER, MAX_RECORDS_PER_ACCOUNT,
    MAX_RECORDS_PER_DIRECTORY, MAX_ROOM_BYTES_PER_PEER, MAX_ROOM_RECORDS_PER_PEER,
    PeerGovernanceRepository, PeerGovernanceStoreError, evict_room_overflow_in_write, evidence_key,
    frontier_in_write, frontier_key, pair_snapshot_in_read, touch_pair_in_write,
};

const PREPARED_DELTA_DIGEST_DOMAIN: &str = "hub.prepared-peer-governance-delta.v1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreparedPeerGovernanceExpected {
    Absent,
    Current(PeerGovernanceFrontier),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedPeerGovernanceOperation {
    operation_id: GovernanceOpId,
    canonical_bytes: Vec<u8>,
}

impl PreparedPeerGovernanceOperation {
    #[must_use]
    pub const fn operation_id(&self) -> GovernanceOpId {
        self.operation_id
    }

    #[must_use]
    pub fn canonical_bytes(&self) -> &[u8] {
        &self.canonical_bytes
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RawGuard {
    key: Vec<u8>,
    expected: Option<Vec<u8>>,
    proposed: Option<Vec<u8>>,
}

#[derive(Clone, Debug)]
pub struct PreparedPeerGovernanceDelta {
    local_account: AccountId,
    peer_account: AccountId,
    expected: PreparedPeerGovernanceExpected,
    expected_governance: Option<ValidatedGovernanceClosure>,
    proposed_governance: ValidatedGovernanceClosure,
    expected_cas: GovernanceCasSnapshot,
    proposed_cas: GovernanceCasSnapshot,
    proposed_commitment: ManifestAuthorityCommitment,
    proposed_frontier: PeerGovernanceFrontier,
    proposed_frontier_bytes: Vec<u8>,
    proposed_manifest: ValidatedManifest,
    prepared_manifest: crate::manifest::PreparedTrustedManifestInsert,
    operations: Vec<PreparedPeerGovernanceOperation>,
    operation_bytes: u64,
    /// Stored operations below the proposed base checkpoint, deleted when applied.
    removed: Vec<(GovernanceOpId, u64)>,
    account_usage: RawGuard,
    directory_usage: RawGuard,
    refresh: bool,
    /// R-SYNC-6: prepared for a peer that holds a relationship reservation by the time it is
    /// applied, so it skips the room budget; applying it without that reservation is refused.
    relationship: bool,
    mailbox: Option<crate::mailbox::control::PreparedAuthority>,
    digest: [u8; 32],
}

impl PartialEq for PreparedPeerGovernanceDelta {
    fn eq(&self, other: &Self) -> bool {
        self.digest == other.digest
    }
}

impl Eq for PreparedPeerGovernanceDelta {}

impl PreparedPeerGovernanceDelta {
    /// Whether applying this stores nothing new: no operation, no refresh, the frontier, the
    /// manifest and the usage rows as they stand. Only the room-budget recency moves.
    fn changes_no_evidence(&self) -> bool {
        !self.refresh
            && super::mailbox::unchanged(self.mailbox.as_ref())
            && self.operations.is_empty()
            && matches!(
                &self.expected,
                PreparedPeerGovernanceExpected::Current(frontier)
                    if *frontier == self.proposed_frontier
            )
            && self.prepared_manifest.changes_nothing()
            && self.account_usage.expected == self.account_usage.proposed
            && self.directory_usage.expected == self.directory_usage.proposed
    }

    #[must_use]
    pub const fn local_account(&self) -> AccountId {
        self.local_account
    }

    #[must_use]
    pub const fn peer_account(&self) -> AccountId {
        self.peer_account
    }

    #[must_use]
    pub const fn expected(&self) -> &PreparedPeerGovernanceExpected {
        &self.expected
    }

    #[must_use]
    pub const fn expected_cas(&self) -> &GovernanceCasSnapshot {
        &self.expected_cas
    }

    #[must_use]
    pub const fn proposed_cas(&self) -> &GovernanceCasSnapshot {
        &self.proposed_cas
    }

    #[must_use]
    pub const fn proposed_commitment(&self) -> &ManifestAuthorityCommitment {
        &self.proposed_commitment
    }

    #[must_use]
    pub const fn proposed_frontier(&self) -> &PeerGovernanceFrontier {
        &self.proposed_frontier
    }

    #[must_use]
    pub fn proposed_manifest(&self) -> &DeviceManifest {
        self.proposed_governance.manifest()
    }

    #[must_use]
    pub fn operations(&self) -> &[PreparedPeerGovernanceOperation] {
        &self.operations
    }

    #[must_use]
    pub const fn digest(&self) -> &[u8; 32] {
        &self.digest
    }

    #[must_use]
    pub(crate) fn expected_governance(&self) -> Option<&ValidatedGovernanceClosure> {
        self.expected_governance.as_ref()
    }

    #[must_use]
    pub(crate) fn proposed_governance(&self) -> &ValidatedGovernanceClosure {
        &self.proposed_governance
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerGovernanceDeltaApplyOutcome {
    Applied,
    AlreadyCurrent,
}

impl PeerGovernanceRepository<'_> {
    pub fn prepare_merge(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        incoming: &[GovernanceEnvelope],
    ) -> Result<PreparedPeerGovernanceDelta, PeerGovernanceDeltaPrepareError> {
        let incoming = validate_governance_closure(peer_account, incoming)?;
        self.prepare_merge_validated(local_account, peer_account, &incoming)
    }

    pub fn prepare_merge_validated(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        incoming: &ValidatedGovernanceClosure,
    ) -> Result<PreparedPeerGovernanceDelta, PeerGovernanceDeltaPrepareError> {
        self.prepare_merge_validated_for(local_account, peer_account, incoming, false)
    }

    /// [`Self::prepare_merge_validated`] for a peer that will hold a relationship reservation
    /// when the delta is applied -- a friend packet's sender, persisted only beside one -- so the
    /// room budget does not apply (R-SYNC-6).
    pub(crate) fn prepare_relationship_merge_validated(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        incoming: &ValidatedGovernanceClosure,
    ) -> Result<PreparedPeerGovernanceDelta, PeerGovernanceDeltaPrepareError> {
        self.prepare_merge_validated_for(local_account, peer_account, incoming, true)
    }

    fn prepare_merge_validated_for(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        incoming: &ValidatedGovernanceClosure,
        relationship: bool,
    ) -> Result<PreparedPeerGovernanceDelta, PeerGovernanceDeltaPrepareError> {
        if local_account == peer_account
            || incoming.account_id() != peer_account
            || incoming.operations().is_empty()
        {
            return Err(PeerGovernanceDeltaPrepareError::InvalidScope);
        }
        let read = self.store.database().begin_read()?;
        self.prepare_merge_validated_with_refresh_in_read(
            &read,
            local_account,
            peer_account,
            incoming,
            false,
            relationship,
        )
    }

    pub(crate) fn prepare_contact_refresh_merge_in_read(
        &self,
        read: &redb::ReadTransaction,
        local_account: AccountId,
        peer_account: AccountId,
        incoming: &[GovernanceEnvelope],
    ) -> Result<PreparedPeerGovernanceDelta, PeerGovernanceDeltaPrepareError> {
        let incoming = validate_governance_closure(peer_account, incoming)?;
        self.prepare_contact_refresh_merge_validated_in_read(
            read,
            local_account,
            peer_account,
            &incoming,
        )
    }

    pub(crate) fn prepare_contact_refresh_merge_validated_in_read(
        &self,
        read: &redb::ReadTransaction,
        local_account: AccountId,
        peer_account: AccountId,
        incoming: &ValidatedGovernanceClosure,
    ) -> Result<PreparedPeerGovernanceDelta, PeerGovernanceDeltaPrepareError> {
        self.prepare_merge_validated_with_refresh_in_read(
            read,
            local_account,
            peer_account,
            incoming,
            true,
            false,
        )
    }

    fn prepare_merge_validated_with_refresh_in_read(
        &self,
        read: &redb::ReadTransaction,
        local_account: AccountId,
        peer_account: AccountId,
        incoming: &ValidatedGovernanceClosure,
        allow_refresh: bool,
        relationship: bool,
    ) -> Result<PreparedPeerGovernanceDelta, PeerGovernanceDeltaPrepareError> {
        if local_account == peer_account
            || incoming.account_id() != peer_account
            || incoming.operations().is_empty()
        {
            return Err(PeerGovernanceDeltaPrepareError::InvalidScope);
        }
        let current = pair_snapshot_in_read(read, local_account, peer_account)
            .map_err(map_prepare_repository_error)?;
        let refresh_exists = crate::peer_governance_refresh::refresh_exists_in_read(
            read,
            local_account,
            peer_account,
        )
        .map_err(map_prepare_repository_error)?;
        if refresh_exists && !allow_refresh {
            return Err(PeerGovernanceDeltaPrepareError::CurrentRefreshRequired);
        }
        let expected_governance = current
            .as_ref()
            .map(|snapshot| validate_durable_governance(peer_account, &snapshot.operations))
            .transpose()?;
        let proposed_governance = expected_governance
            .as_ref()
            .map_or_else(
                || Ok(incoming.clone()),
                |current| union_or_adopt_pruned(current, incoming),
            )?
            // A peer's stored governance keeps only its base checkpoint and what is above it.
            .pruned_to_base()
            .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?;
        self.prepare_delta_from_capabilities_in_read(
            read,
            local_account,
            peer_account,
            current,
            expected_governance,
            proposed_governance,
            refresh_exists,
            relationship,
        )
    }

    /// Prepares a refresh completion that installs the union of the stored closure and the
    /// fetched one. A sibling may serve an older target, or hold valid operations this side
    /// lacks; the union must still validate as complete governance.
    pub(crate) fn prepare_refresh(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        incoming: &[GovernanceEnvelope],
    ) -> Result<PreparedPeerGovernanceDelta, PeerGovernanceDeltaPrepareError> {
        if local_account == peer_account {
            return Err(PeerGovernanceDeltaPrepareError::InvalidScope);
        }
        let read = self.store.database().begin_read()?;
        let current = pair_snapshot_in_read(&read, local_account, peer_account)
            .map_err(map_prepare_repository_error)?;
        if !crate::peer_governance_refresh::refresh_exists_in_read(
            &read,
            local_account,
            peer_account,
        )
        .map_err(map_prepare_repository_error)?
        {
            return Err(PeerGovernanceDeltaPrepareError::CurrentRefreshRequired);
        }
        let expected_governance = current
            .as_ref()
            .map(|snapshot| validate_durable_governance(peer_account, &snapshot.operations))
            .transpose()?;
        let incoming = validate_governance_closure(peer_account, incoming)?;
        let proposed_governance = match expected_governance.as_ref() {
            Some(current) => union_or_adopt_pruned(current, &incoming)?,
            None => incoming,
        };
        self.prepare_delta_from_capabilities_in_read(
            &read,
            local_account,
            peer_account,
            current,
            expected_governance,
            proposed_governance,
            true,
            false,
        )
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "explicit peer scope and expected/proposed authority"
    )]
    fn prepare_delta_from_capabilities_in_read(
        &self,
        read: &redb::ReadTransaction,
        local_account: AccountId,
        peer_account: AccountId,
        snapshot: Option<super::PeerGovernanceReadSnapshot>,
        expected_governance: Option<ValidatedGovernanceClosure>,
        proposed_governance: ValidatedGovernanceClosure,
        allow_refresh: bool,
        relationship: bool,
    ) -> Result<PreparedPeerGovernanceDelta, PeerGovernanceDeltaPrepareError> {
        if local_account == peer_account || proposed_governance.account_id() != peer_account {
            return Err(PeerGovernanceDeltaPrepareError::InvalidScope);
        }
        let refresh_exists = crate::peer_governance_refresh::refresh_exists_in_read(
            read,
            local_account,
            peer_account,
        )
        .map_err(map_prepare_repository_error)?;
        if refresh_exists != allow_refresh {
            return Err(PeerGovernanceDeltaPrepareError::CurrentRefreshRequired);
        }

        let proposed = proposed_governance.operations();
        let proposed_manifest = proposed_governance.validated_manifest().clone();
        let proposed_commitment = proposed_governance.manifest_authority_commitment().clone();
        let expected_cas = expected_governance
            .as_ref()
            .map_or(GovernanceCasSnapshot::Absent, |closure| {
                closure.governance_cas_snapshot().clone()
            });
        let proposed_cas = proposed_governance.governance_cas_snapshot().clone();

        let mut removed = Vec::new();
        let (expected, expected_ids) = match snapshot {
            None => {
                if expected_governance.is_some() {
                    return Err(PeerGovernanceDeltaPrepareError::CurrentConflict);
                }
                (PreparedPeerGovernanceExpected::Absent, BTreeSet::new())
            }
            Some(snapshot) => {
                let Some(current_governance) = expected_governance.as_ref() else {
                    return Err(PeerGovernanceDeltaPrepareError::CurrentConflict);
                };
                if snapshot.frontier.refresh_required && !allow_refresh {
                    return Err(PeerGovernanceDeltaPrepareError::CurrentRefreshRequired);
                }
                if snapshot.operations != current_governance.operations()
                    || expected_cas != *current_governance.governance_cas_snapshot()
                {
                    return Err(PeerGovernanceDeltaPrepareError::CurrentConflict);
                }
                let (expected_ids, pruned) = contained_operation_ids(
                    current_governance.operations(),
                    proposed,
                    proposed_governance
                        .complete_governance()
                        .reduction()
                        .prunable_base
                        .is_some(),
                )?;
                removed = pruned;
                (
                    PreparedPeerGovernanceExpected::Current(snapshot.frontier),
                    expected_ids,
                )
            }
        };

        let mut all_entries = Vec::with_capacity(proposed.len());
        let mut all_bytes = 0_u64;
        let mut operations = Vec::new();
        let mut operation_bytes = 0_u64;
        for envelope in proposed {
            let canonical_bytes = encode_canonical_body(envelope)
                .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?;
            let canonical_len = u64::try_from(canonical_bytes.len())
                .map_err(|_| PeerGovernanceDeltaPrepareError::QuotaExceeded)?;
            all_bytes = all_bytes
                .checked_add(canonical_len)
                .ok_or(PeerGovernanceDeltaPrepareError::QuotaExceeded)?;
            let operation_id = envelope.unsigned.governance_op_id;
            all_entries.push(PeerGovernanceEvidenceEntry {
                governance_op_id: operation_id,
                envelope_digest: derive_peer_governance_envelope_digest(envelope)
                    .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?,
            });
            if !expected_ids.contains(&operation_id) {
                operation_bytes = operation_bytes
                    .checked_add(canonical_len)
                    .ok_or(PeerGovernanceDeltaPrepareError::QuotaExceeded)?;
                operations.push(PreparedPeerGovernanceOperation {
                    operation_id,
                    canonical_bytes,
                });
            }
        }

        let revision = match &expected {
            PreparedPeerGovernanceExpected::Absent => 1,
            PreparedPeerGovernanceExpected::Current(frontier)
                if operations.is_empty() && removed.is_empty() && !frontier.refresh_required =>
            {
                frontier.revision
            }
            PreparedPeerGovernanceExpected::Current(frontier) => {
                frontier
                    .revision
                    .checked_add(1)
                    .ok_or(PeerGovernanceDeltaPrepareError::RevisionExhausted)?
            }
        };
        let evidence_body =
            PeerGovernanceEvidenceSetHashBody::new(local_account, peer_account, all_entries)
                .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?;
        let proposed_frontier = PeerGovernanceFrontier {
            version: WireVersion::new(),
            local_account,
            peer_account,
            revision,
            evidence_set_hash: derive_peer_governance_evidence_set_hash(&evidence_body)
                .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?,
            record_count: u64::try_from(proposed.len())
                .map_err(|_| PeerGovernanceDeltaPrepareError::QuotaExceeded)?,
            canonical_bytes: all_bytes,
            refresh_required: false,
        };
        proposed_frontier
            .validate_shape()
            .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?;
        if proposed_frontier.record_count > MAX_PEER_GOVERNANCE_RECORDS as u64
            || proposed_frontier.canonical_bytes > MAX_BYTES_PER_PEER
        {
            return Err(PeerGovernanceDeltaPrepareError::QuotaExceeded);
        }
        if !relationship
            && !operations.is_empty()
            && !crate::relationship::reservation::peer_reserved_in_read(
                read,
                local_account,
                peer_account,
            )?
            && (proposed_frontier.record_count > MAX_ROOM_RECORDS_PER_PEER
                || proposed_frontier.canonical_bytes > MAX_ROOM_BYTES_PER_PEER)
        {
            // R-SYNC-6: no one peer without a relationship takes the room budget alone; past
            // the room budget itself, applying evicts (`evict_room_overflow_in_write`).
            return Err(PeerGovernanceDeltaPrepareError::QuotaExceeded);
        }
        let proposed_frontier_bytes = encode_canonical_body(&proposed_frontier)
            .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?;

        let prepared_manifest = crate::manifest::prepare_trusted_in_read(read, &proposed_manifest)
            .map_err(map_manifest_prepare_error)?;
        let removed_bytes = removed.iter().map(|(_, bytes)| *bytes).sum::<u64>();
        let (account_usage, directory_usage) = prepare_usage_guards(
            read,
            local_account,
            u64::try_from(operations.len())
                .map_err(|_| PeerGovernanceDeltaPrepareError::QuotaExceeded)?,
            operation_bytes,
            u64::try_from(removed.len())
                .map_err(|_| PeerGovernanceDeltaPrepareError::QuotaExceeded)?,
            removed_bytes,
        )?;

        let mailbox = super::mailbox::prepare(
            self,
            read,
            local_account,
            &proposed_governance,
            relationship,
        )?;
        let mut prepared = PreparedPeerGovernanceDelta {
            local_account,
            peer_account,
            expected,
            expected_governance,
            proposed_governance,
            expected_cas,
            proposed_cas,
            proposed_commitment,
            proposed_frontier,
            proposed_frontier_bytes,
            proposed_manifest,
            prepared_manifest,
            operations,
            operation_bytes,
            removed,
            account_usage,
            directory_usage,
            refresh: allow_refresh,
            relationship,
            mailbox,
            digest: [0; 32],
        };
        prepared.digest = prepared_digest(&prepared)
            .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?;
        Ok(prepared)
    }

    pub fn apply_prepared(
        &self,
        prepared: &PreparedPeerGovernanceDelta,
    ) -> Result<PeerGovernanceDeltaApplyOutcome, PeerGovernanceDeltaApplyError> {
        let mut write = self.store.database().begin_write()?;
        if prepared.changes_no_evidence() {
            // A handshake that brings nothing new rewrites equal rows and the room-budget
            // recency, a cache: it rides the next durable commit instead of its own (A-16).
            write.set_durability(redb::Durability::None)?;
        } else {
            write.set_durability(redb::Durability::Immediate)?;
            write.set_two_phase_commit(true);
            write.set_quick_repair(true);
        }
        let outcome = apply_prepared_in_write(&write, prepared)?;
        // R-SYNC-6: a peer without a relationship is room-budget cache: its use is recorded,
        // and a write that grew the room budget past its bound evicts the least recently used.
        if !crate::relationship::reservation::peer_reserved_in_write(
            &write,
            prepared.local_account,
            prepared.peer_account,
        )? {
            touch_pair_in_write(&write, prepared.local_account, prepared.peer_account)?;
            if outcome == PeerGovernanceDeltaApplyOutcome::Applied {
                evict_room_overflow_in_write(&write, prepared.local_account, prepared.peer_account)
                    .map_err(map_apply_repository_error)?;
            }
        }
        write.commit()?;
        Ok(outcome)
    }

    #[cfg(test)]
    fn apply_prepared_with_injected_fault(
        &self,
        prepared: &PreparedPeerGovernanceDelta,
    ) -> Result<PeerGovernanceDeltaApplyOutcome, PeerGovernanceDeltaApplyError> {
        let write = crate::durable_write(&self.store.database())?;
        apply_prepared_in_write(&write, prepared)?;
        Err(PeerGovernanceDeltaApplyError::InjectedWriteFault)
    }
}

/// The union of the stored closure and an incoming one; when they cannot union because the
/// holder misses part of the covered history (F1: it holds an older checkpoint but missed an
/// operation concurrent with it, so the union has two roots and no base to prune to), an incoming
/// closure whose base is
/// prunable is adopted together with every stored operation that descends from that base. That
/// is sound: once every live device saw the base, every operation a live device held is either
/// covered by it or above it, so nothing the stored side keeps below it can still arrive.
fn union_or_adopt_pruned(
    current: &ValidatedGovernanceClosure,
    incoming: &ValidatedGovernanceClosure,
) -> Result<ValidatedGovernanceClosure, PeerGovernanceDeltaPrepareError> {
    // A union that validates can still have no single base to prune to: the stored side's older
    // checkpoint roots part of it while the incoming one roots the rest (the incoming base's
    // parents are the operations this side missed). Such a union is not kept either.
    let proposed = match current
        .union(incoming)
        .map_err(|_| ())
        .and_then(|union| union.pruned_to_base().map_err(|_| ()))
    {
        Ok(union) => union,
        // GOV-04: a holder that has every parent of the incoming base missed nothing it covers,
        // so the union's refusal is final: the incoming checkpoint contradicts the history the
        // holder can check it against (G2), and adopting it would take that history back.
        Err(()) if holds_base_parents(current, incoming) => {
            return Err(PeerGovernanceDeltaPrepareError::CurrentConflict);
        }
        // The stored and the incoming closures were both verified: adopting reduces once more,
        // without checking signatures again.
        Err(()) => current
            .adopt_pruned(incoming)
            .ok_or(PeerGovernanceDeltaPrepareError::CurrentConflict)?
            .map_err(|_| PeerGovernanceDeltaPrepareError::CurrentConflict)?,
    };
    if !keeps_root_floor(current, &proposed) {
        return Err(PeerGovernanceDeltaPrepareError::CurrentConflict);
    }
    Ok(proposed)
}

/// G3, the monotone floor: the checkpoint a stored closure stands on without its pruned
/// parents is never given up for a lower or equal one. A closure rooted at an older checkpoint
/// (a stale sibling, a replayed page) cannot union with the stored one, and adopting it would
/// drop the stored checkpoint and everything above it: the peer's governance would roll back
/// to a device set a later removal closed. `proposed` keeps the floor when it still holds the
/// stored root or stands on a strictly higher one.
fn keeps_root_floor(
    current: &ValidatedGovernanceClosure,
    proposed: &ValidatedGovernanceClosure,
) -> bool {
    let Some((height, root)) = pruned_root(current) else {
        return true;
    };
    proposed.operation_ids().contains(&root)
        || pruned_root(proposed).is_some_and(|(proposed_height, _)| proposed_height > height)
}

/// GOV-04: whether `current` holds every parent of the operation `incoming` stands on
/// without its parents (its pruned base). Only a holder missing one of them may adopt the
/// incoming closure over a failed union (F1).
fn holds_base_parents(
    current: &ValidatedGovernanceClosure,
    incoming: &ValidatedGovernanceClosure,
) -> bool {
    let held = incoming
        .operation_ids()
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    let stored = current
        .operation_ids()
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    incoming
        .operations()
        .iter()
        .find(|operation| {
            let parents = operation.unsigned.id_body.parents.as_slice();
            !parents.is_empty() && parents.iter().all(|parent| !held.contains(parent))
        })
        .is_some_and(|base| {
            base.unsigned
                .id_body
                .parents
                .as_slice()
                .iter()
                .all(|parent| stored.contains(parent))
        })
}

/// The height and id of the checkpoint `closure` stands on without its parents, if it was
/// pruned.
fn pruned_root(closure: &ValidatedGovernanceClosure) -> Option<(u64, GovernanceOpId)> {
    let held = closure
        .operation_ids()
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    closure
        .operations()
        .iter()
        .find(|operation| {
            let parents = operation.unsigned.id_body.parents.as_slice();
            !parents.is_empty() && parents.iter().all(|parent| !held.contains(parent))
        })
        .map(|operation| {
            (
                operation.unsigned.id_body.logical_height,
                operation.unsigned.governance_op_id,
            )
        })
}

fn validate_governance_closure(
    peer_account: AccountId,
    governance: &[GovernanceEnvelope],
) -> Result<ValidatedGovernanceClosure, PeerGovernanceDeltaPrepareError> {
    if governance.is_empty() {
        return Err(PeerGovernanceDeltaPrepareError::InvalidScope);
    }
    let closure = ValidatedGovernanceClosure::validate(peer_account, governance.iter().cloned());
    #[cfg(test)]
    record_prepared_validation(governance.len(), closure.is_ok());
    closure.map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)
}

fn validate_durable_governance(
    peer_account: AccountId,
    governance: &[GovernanceEnvelope],
) -> Result<ValidatedGovernanceClosure, PeerGovernanceDeltaPrepareError> {
    let closure = ValidatedGovernanceClosure::validate(peer_account, governance.iter().cloned());
    #[cfg(test)]
    record_prepared_validation(governance.len(), closure.is_ok());
    closure.map_err(|_| PeerGovernanceDeltaPrepareError::Corrupt)
}

/// The stored operations `proposed` keeps, and those it drops below its base checkpoint (only
/// when it has one: otherwise every stored operation must be kept).
#[allow(clippy::type_complexity)]
fn contained_operation_ids(
    current: &[GovernanceEnvelope],
    proposed: &[GovernanceEnvelope],
    pruned: bool,
) -> Result<(BTreeSet<GovernanceOpId>, Vec<(GovernanceOpId, u64)>), PeerGovernanceDeltaPrepareError>
{
    let mut current_index = 0;
    let mut proposed_index = 0;
    let mut contained = BTreeSet::new();
    let mut removed = Vec::new();
    while let Some(current_envelope) = current.get(current_index) {
        let current_id = current_envelope.unsigned.governance_op_id;
        while let Some(proposed_envelope) = proposed.get(proposed_index) {
            #[cfg(test)]
            record_prepared_containment_comparison();
            if proposed_envelope.unsigned.governance_op_id >= current_id {
                break;
            }
            proposed_index += 1;
        }
        let kept = proposed.get(proposed_index);
        if pruned && kept.is_none_or(|kept| kept.unsigned.governance_op_id != current_id) {
            let bytes = encode_canonical_body(current_envelope)
                .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?
                .len();
            removed.push((
                current_id,
                u64::try_from(bytes).map_err(|_| PeerGovernanceDeltaPrepareError::QuotaExceeded)?,
            ));
            current_index += 1;
            continue;
        }
        let Some(proposed_envelope) = kept else {
            return Err(PeerGovernanceDeltaPrepareError::CurrentConflict);
        };
        #[cfg(test)]
        record_prepared_containment_comparison();
        if proposed_envelope.unsigned.governance_op_id != current_id
            || proposed_envelope != current_envelope
        {
            return Err(PeerGovernanceDeltaPrepareError::CurrentConflict);
        }
        contained.insert(current_id);
        current_index += 1;
        proposed_index += 1;
    }
    Ok((contained, removed))
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PreparedValidationActivity {
    pub(crate) calls: u64,
    pub(crate) signature_checks: u64,
    pub(crate) reductions: u64,
    pub(crate) containment_comparisons: u64,
}

#[cfg(test)]
thread_local! {
    static PREPARED_VALIDATION_ACTIVITY: std::cell::RefCell<PreparedValidationActivity> =
        std::cell::RefCell::new(PreparedValidationActivity::default());
}

#[cfg(test)]
fn record_prepared_validation(signature_checks: usize, reduced: bool) {
    PREPARED_VALIDATION_ACTIVITY.with(|activity| {
        let mut activity = activity.borrow_mut();
        activity.calls += 1;
        activity.signature_checks += u64::try_from(signature_checks).unwrap();
        activity.reductions += if reduced { 1 } else { 0 };
    });
}

#[cfg(test)]
fn record_prepared_containment_comparison() {
    PREPARED_VALIDATION_ACTIVITY.with(|activity| {
        activity.borrow_mut().containment_comparisons += 1;
    });
}

#[cfg(test)]
pub(crate) fn reset_prepared_validation_activity() {
    PREPARED_VALIDATION_ACTIVITY.with(|activity| {
        *activity.borrow_mut() = PreparedValidationActivity::default();
    });
}

#[cfg(test)]
pub(crate) fn prepared_validation_activity() -> PreparedValidationActivity {
    PREPARED_VALIDATION_ACTIVITY.with(|activity| *activity.borrow())
}

pub(crate) fn apply_prepared_in_write(
    write: &WriteTransaction,
    prepared: &PreparedPeerGovernanceDelta,
) -> Result<PeerGovernanceDeltaApplyOutcome, PeerGovernanceDeltaApplyError> {
    #[cfg(test)]
    let _writer_activity = super::begin_prepared_writer_activity();
    verify_prepared(prepared)?;

    let current = frontier_in_write(write, prepared.local_account, prepared.peer_account)
        .map_err(map_apply_repository_error)?;
    let expected = match &prepared.expected {
        PreparedPeerGovernanceExpected::Absent => None,
        PreparedPeerGovernanceExpected::Current(frontier) => Some(frontier),
    };
    if current.as_ref() != expected {
        return Err(PeerGovernanceDeltaApplyError::CasChanged);
    }
    let refresh_exists = crate::peer_governance_refresh::refresh_exists_in_write(
        write,
        prepared.local_account,
        prepared.peer_account,
    )
    .map_err(map_apply_repository_error)?;
    if refresh_exists != prepared.refresh {
        return Err(PeerGovernanceDeltaApplyError::CasChanged);
    }
    if prepared.relationship
        && !crate::relationship::reservation::peer_reserved_in_write(
            write,
            prepared.local_account,
            prepared.peer_account,
        )?
    {
        return Err(PeerGovernanceDeltaApplyError::CasChanged);
    }
    assert_prepared_operation_keys_absent(write, prepared)?;

    check_usage_guard(
        write,
        schema::PEER_GOVERNANCE_USAGE,
        &prepared.account_usage,
    )?;
    check_usage_guard(
        write,
        schema::PEER_GOVERNANCE_DIRECTORY_USAGE,
        &prepared.directory_usage,
    )?;
    let checked_manifest =
        crate::manifest::check_prepared_trusted_in_write(write, &prepared.prepared_manifest)?;
    let outcome = persist_prepared_governance_in_write(write, prepared, checked_manifest)?;
    super::mailbox::apply(write, prepared.mailbox.as_ref())?;
    Ok(outcome)
}

fn persist_prepared_governance_in_write<'write>(
    write: &'write WriteTransaction,
    prepared: &PreparedPeerGovernanceDelta,
    checked_manifest: crate::manifest::CheckedTrustedManifestInsert<'_, 'write>,
) -> Result<PeerGovernanceDeltaApplyOutcome, PeerGovernanceDeltaApplyError> {
    if !prepared.removed.is_empty() {
        let mut evidence = write.open_table(schema::PEER_GOVERNANCE_EVIDENCE)?;
        for (operation_id, _) in &prepared.removed {
            evidence.remove(
                evidence_key(prepared.local_account, prepared.peer_account, *operation_id)
                    .as_slice(),
            )?;
        }
    }
    if !prepared.operations.is_empty() {
        let mut evidence = write.open_table(schema::PEER_GOVERNANCE_EVIDENCE)?;
        for operation in &prepared.operations {
            evidence.insert(
                evidence_key(
                    prepared.local_account,
                    prepared.peer_account,
                    operation.operation_id,
                )
                .as_slice(),
                operation.canonical_bytes.as_slice(),
            )?;
        }
    }
    let frontier_changed = write
        .open_table(schema::PEER_GOVERNANCE_FRONTIER)?
        .insert(
            frontier_key(prepared.local_account, prepared.peer_account).as_slice(),
            prepared.proposed_frontier_bytes.as_slice(),
        )?
        .is_none_or(|previous| previous.value() != prepared.proposed_frontier_bytes.as_slice());
    let manifest_outcome = crate::manifest::apply_checked_trusted_in_write(checked_manifest)?;
    apply_usage_guard(
        write,
        schema::PEER_GOVERNANCE_USAGE,
        &prepared.account_usage,
    )?;
    apply_usage_guard(
        write,
        schema::PEER_GOVERNANCE_DIRECTORY_USAGE,
        &prepared.directory_usage,
    )?;
    let outcome = if !prepared.refresh
        && prepared.operations.is_empty()
        && prepared.removed.is_empty()
        && manifest_outcome == crate::ManifestPutOutcome::AlreadyPresent
    {
        PeerGovernanceDeltaApplyOutcome::AlreadyCurrent
    } else {
        PeerGovernanceDeltaApplyOutcome::Applied
    };
    // R-SYNC-5: only a relationship peer's governance is account-view evidence; a Space
    // member's or a stranger's write leaves the checkpoint current.
    if outcome == PeerGovernanceDeltaApplyOutcome::Applied || frontier_changed {
        crate::account_evidence::touch_for_pair_in_write(
            write,
            prepared.local_account,
            prepared.peer_account,
        )
        .map_err(PeerGovernanceDeltaApplyError::Store)?;
    }
    Ok(outcome)
}

fn assert_prepared_operation_keys_absent(
    write: &WriteTransaction,
    prepared: &PreparedPeerGovernanceDelta,
) -> Result<(), PeerGovernanceDeltaApplyError> {
    if prepared.operations.is_empty() {
        return Ok(());
    }
    let evidence = write.open_table(schema::PEER_GOVERNANCE_EVIDENCE)?;
    let mut changed = false;
    for operation in &prepared.operations {
        let key = evidence_key(
            prepared.local_account,
            prepared.peer_account,
            operation.operation_id,
        );
        #[cfg(test)]
        super::record_prepared_writer_point_read();
        changed |= evidence.get(key.as_slice())?.is_some();
    }
    if changed {
        return Err(PeerGovernanceDeltaApplyError::EvidenceChanged);
    }
    Ok(())
}

fn prepare_usage_guards(
    read: &redb::ReadTransaction,
    local_account: AccountId,
    inserted_records: u64,
    inserted_bytes: u64,
    removed_records: u64,
    removed_bytes: u64,
) -> Result<(RawGuard, RawGuard), PeerGovernanceDeltaPrepareError> {
    let account_key = local_account.as_bytes().to_vec();
    let account_table = read.open_table(schema::PEER_GOVERNANCE_USAGE)?;
    let account_value = account_table.get(account_key.as_slice())?;
    let account_expected = account_value.as_ref().map(|value| value.value().to_vec());
    let mut account = account_value
        .as_ref()
        .map(|value| repository_usage::decode_peer_governance_usage(value.value()))
        .transpose()
        .map_err(PeerGovernanceDeltaPrepareError::Store)?
        .unwrap_or_else(|| repository_usage::PeerGovernanceUsage::zero(local_account));
    if account.local_account != local_account {
        return Err(PeerGovernanceDeltaPrepareError::Corrupt);
    }
    account.record_count = account
        .record_count
        .checked_sub(removed_records)
        .ok_or(PeerGovernanceDeltaPrepareError::Corrupt)?
        .checked_add(inserted_records)
        .filter(|count| *count <= MAX_RECORDS_PER_ACCOUNT)
        .ok_or(PeerGovernanceDeltaPrepareError::QuotaExceeded)?;
    account.canonical_envelope_bytes = account
        .canonical_envelope_bytes
        .checked_sub(removed_bytes)
        .ok_or(PeerGovernanceDeltaPrepareError::Corrupt)?
        .checked_add(inserted_bytes)
        .filter(|bytes| *bytes <= MAX_BYTES_PER_ACCOUNT)
        .ok_or(PeerGovernanceDeltaPrepareError::QuotaExceeded)?;

    let directory_key = repository_usage::DIRECTORY_USAGE_KEY.to_vec();
    let directory_table = read.open_table(schema::PEER_GOVERNANCE_DIRECTORY_USAGE)?;
    let directory_value = directory_table
        .get(directory_key.as_slice())?
        .ok_or(PeerGovernanceDeltaPrepareError::Corrupt)?;
    let directory_expected = directory_value.value().to_vec();
    let mut directory =
        repository_usage::decode_peer_governance_directory_usage(directory_value.value())
            .map_err(PeerGovernanceDeltaPrepareError::Store)?;
    directory.record_count = directory
        .record_count
        .checked_sub(removed_records)
        .ok_or(PeerGovernanceDeltaPrepareError::Corrupt)?
        .checked_add(inserted_records)
        .filter(|count| *count <= MAX_RECORDS_PER_DIRECTORY)
        .ok_or(PeerGovernanceDeltaPrepareError::QuotaExceeded)?;
    directory.canonical_envelope_bytes = directory
        .canonical_envelope_bytes
        .checked_sub(removed_bytes)
        .ok_or(PeerGovernanceDeltaPrepareError::Corrupt)?
        .checked_add(inserted_bytes)
        .filter(|bytes| *bytes <= MAX_BYTES_PER_DIRECTORY)
        .ok_or(PeerGovernanceDeltaPrepareError::QuotaExceeded)?;

    Ok((
        RawGuard {
            key: account_key,
            expected: account_expected,
            proposed: Some(
                repository_usage::encode_peer_governance_usage(&account)
                    .map_err(PeerGovernanceDeltaPrepareError::Store)?,
            ),
        },
        RawGuard {
            key: directory_key,
            expected: Some(directory_expected),
            proposed: Some(
                repository_usage::encode_peer_governance_directory_usage(&directory)
                    .map_err(PeerGovernanceDeltaPrepareError::Store)?,
            ),
        },
    ))
}

fn check_usage_guard(
    write: &WriteTransaction,
    definition: redb::TableDefinition<&'static [u8], &'static [u8]>,
    guard: &RawGuard,
) -> Result<(), PeerGovernanceDeltaApplyError> {
    let table = write.open_table(definition)?;
    #[cfg(test)]
    super::record_prepared_writer_point_read();
    let current = table.get(guard.key.as_slice())?;
    if current.as_ref().map(|value| value.value()) != guard.expected.as_deref() {
        return Err(PeerGovernanceDeltaApplyError::CasChanged);
    }
    Ok(())
}

fn apply_usage_guard(
    write: &WriteTransaction,
    definition: redb::TableDefinition<&'static [u8], &'static [u8]>,
    guard: &RawGuard,
) -> Result<(), PeerGovernanceDeltaApplyError> {
    let proposed = guard
        .proposed
        .as_deref()
        .ok_or(PeerGovernanceDeltaApplyError::InvalidPrepared)?;
    write
        .open_table(definition)?
        .insert(guard.key.as_slice(), proposed)?;
    Ok(())
}

fn verify_prepared(
    prepared: &PreparedPeerGovernanceDelta,
) -> Result<(), PeerGovernanceDeltaApplyError> {
    if prepared_digest(prepared).map_err(|_| PeerGovernanceDeltaApplyError::InvalidPrepared)?
        != prepared.digest
        || prepared.local_account == prepared.peer_account
        || prepared.proposed_frontier.local_account != prepared.local_account
        || prepared.proposed_frontier.peer_account != prepared.peer_account
        || prepared.proposed_frontier.refresh_required
        || prepared.proposed_manifest.manifest().id_body.account_id != prepared.peer_account
        || prepared.proposed_commitment.account_id != prepared.peer_account
        || prepared.proposed_commitment.target_manifest_id
            != prepared.proposed_manifest.manifest_id()
        || prepared.proposed_commitment.target_manifest_generation
            != prepared.proposed_manifest.manifest().id_body.generation
        || prepared.proposed_commitment.target_governance_heads
            != prepared
                .proposed_manifest
                .manifest()
                .id_body
                .governance_heads
        || prepared.proposed_commitment
            != *prepared.proposed_governance.manifest_authority_commitment()
        || prepared.proposed_cas != *prepared.proposed_governance.governance_cas_snapshot()
        || !governance_cas_matches(
            prepared.expected_governance.as_ref(),
            &prepared.expected_cas,
        )
    {
        return Err(PeerGovernanceDeltaApplyError::InvalidPrepared);
    }

    let (expected_records, expected_bytes, expected_revision) = match &prepared.expected {
        PreparedPeerGovernanceExpected::Absent
            if prepared.expected_cas == GovernanceCasSnapshot::Absent =>
        {
            (0, 0, 0)
        }
        PreparedPeerGovernanceExpected::Current(frontier)
            if frontier.local_account == prepared.local_account
                && frontier.peer_account == prepared.peer_account
                && frontier.refresh_required == prepared.refresh
                && matches!(prepared.expected_cas, GovernanceCasSnapshot::Current { .. }) =>
        {
            (
                frontier.record_count,
                frontier.canonical_bytes,
                frontier.revision,
            )
        }
        PreparedPeerGovernanceExpected::Absent | PreparedPeerGovernanceExpected::Current(_) => {
            return Err(PeerGovernanceDeltaApplyError::InvalidPrepared);
        }
    };
    let operation_count = u64::try_from(prepared.operations.len())
        .map_err(|_| PeerGovernanceDeltaApplyError::InvalidPrepared)?;
    let removed_count = u64::try_from(prepared.removed.len())
        .map_err(|_| PeerGovernanceDeltaApplyError::InvalidPrepared)?;
    let removed_bytes = prepared
        .removed
        .iter()
        .try_fold(0_u64, |total, (_, bytes)| total.checked_add(*bytes))
        .ok_or(PeerGovernanceDeltaApplyError::InvalidPrepared)?;
    if expected_records
        .checked_sub(removed_count)
        .and_then(|records| records.checked_add(operation_count))
        != Some(prepared.proposed_frontier.record_count)
        || expected_bytes
            .checked_sub(removed_bytes)
            .and_then(|bytes| bytes.checked_add(prepared.operation_bytes))
            != Some(prepared.proposed_frontier.canonical_bytes)
        || prepared.proposed_frontier.revision
            != if operation_count != 0 || removed_count != 0 || prepared.refresh {
                expected_revision
                    .checked_add(1)
                    .ok_or(PeerGovernanceDeltaApplyError::InvalidPrepared)?
            } else {
                expected_revision
            }
        || !prepared
            .operations
            .windows(2)
            .all(|pair| pair[0].operation_id < pair[1].operation_id)
    {
        return Err(PeerGovernanceDeltaApplyError::InvalidPrepared);
    }
    let mut bytes = 0_u64;
    for operation in &prepared.operations {
        if operation
            .operation_id
            .as_bytes()
            .iter()
            .all(|byte| *byte == 0)
            || operation.canonical_bytes.is_empty()
        {
            return Err(PeerGovernanceDeltaApplyError::InvalidPrepared);
        }
        bytes = bytes
            .checked_add(
                u64::try_from(operation.canonical_bytes.len())
                    .map_err(|_| PeerGovernanceDeltaApplyError::InvalidPrepared)?,
            )
            .ok_or(PeerGovernanceDeltaApplyError::InvalidPrepared)?;
    }
    if bytes != prepared.operation_bytes
        || encode_canonical_body(&prepared.proposed_frontier)
            .map_err(|_| PeerGovernanceDeltaApplyError::InvalidPrepared)?
            != prepared.proposed_frontier_bytes
    {
        return Err(PeerGovernanceDeltaApplyError::InvalidPrepared);
    }
    Ok(())
}

fn governance_cas_matches(
    governance: Option<&ValidatedGovernanceClosure>,
    snapshot: &GovernanceCasSnapshot,
) -> bool {
    match governance {
        None => *snapshot == GovernanceCasSnapshot::Absent,
        Some(governance) => snapshot == governance.governance_cas_snapshot(),
    }
}

fn prepared_digest(prepared: &PreparedPeerGovernanceDelta) -> Result<[u8; 32], ()> {
    let mut hasher = blake3::Hasher::new_derive_key(PREPARED_DELTA_DIGEST_DOMAIN);
    digest_part(&mut hasher, prepared.local_account.as_bytes())?;
    digest_part(&mut hasher, prepared.peer_account.as_bytes())?;
    match &prepared.expected {
        PreparedPeerGovernanceExpected::Absent => digest_part(&mut hasher, &[0])?,
        PreparedPeerGovernanceExpected::Current(frontier) => {
            digest_part(&mut hasher, &[1])?;
            digest_part(
                &mut hasher,
                &encode_canonical_body(frontier).map_err(|_| ())?,
            )?;
        }
    }
    digest_cas(&mut hasher, &prepared.expected_cas)?;
    digest_cas(&mut hasher, &prepared.proposed_cas)?;
    digest_part(
        &mut hasher,
        &encode_canonical_body(&prepared.proposed_commitment).map_err(|_| ())?,
    )?;
    digest_part(&mut hasher, &prepared.proposed_frontier_bytes)?;
    digest_part(
        &mut hasher,
        &encode_canonical_body(prepared.proposed_manifest.manifest()).map_err(|_| ())?,
    )?;
    digest_part(&mut hasher, prepared.prepared_manifest.digest())?;
    digest_part(&mut hasher, &prepared.operation_bytes.to_le_bytes())?;
    for (operation_id, bytes) in &prepared.removed {
        digest_part(&mut hasher, operation_id.as_bytes())?;
        digest_part(&mut hasher, &bytes.to_le_bytes())?;
    }
    digest_raw_guard(&mut hasher, &prepared.account_usage)?;
    digest_raw_guard(&mut hasher, &prepared.directory_usage)?;
    super::mailbox::digest(&mut hasher, prepared.mailbox.as_ref());
    digest_part(&mut hasher, &[u8::from(prepared.refresh)])?;
    digest_part(&mut hasher, &[u8::from(prepared.relationship)])?;
    for operation in &prepared.operations {
        digest_part(&mut hasher, operation.operation_id.as_bytes())?;
        digest_part(&mut hasher, &operation.canonical_bytes)?;
    }
    Ok(*hasher.finalize().as_bytes())
}

fn digest_raw_guard(hasher: &mut blake3::Hasher, guard: &RawGuard) -> Result<(), ()> {
    digest_part(hasher, &guard.key)?;
    digest_optional(hasher, guard.expected.as_deref())?;
    digest_optional(hasher, guard.proposed.as_deref())
}

fn digest_optional(hasher: &mut blake3::Hasher, value: Option<&[u8]>) -> Result<(), ()> {
    match value {
        Some(value) => {
            digest_part(hasher, &[1])?;
            digest_part(hasher, value)
        }
        None => digest_part(hasher, &[0]),
    }
}

fn digest_cas(hasher: &mut blake3::Hasher, snapshot: &GovernanceCasSnapshot) -> Result<(), ()> {
    match snapshot {
        GovernanceCasSnapshot::Absent => digest_part(hasher, &[0]),
        GovernanceCasSnapshot::Current {
            manifest_id,
            manifest_generation,
            governance_heads,
            commitment_fingerprint,
        } => {
            digest_part(hasher, &[1])?;
            digest_part(hasher, manifest_id.as_bytes())?;
            digest_part(hasher, &manifest_generation.to_le_bytes())?;
            digest_part(
                hasher,
                &u64::try_from(governance_heads.len())
                    .map_err(|_| ())?
                    .to_le_bytes(),
            )?;
            for head in governance_heads.as_slice() {
                digest_part(hasher, head.as_bytes())?;
            }
            digest_part(hasher, commitment_fingerprint)
        }
    }
}

fn digest_part(hasher: &mut blake3::Hasher, bytes: &[u8]) -> Result<(), ()> {
    hasher.update(&u64::try_from(bytes.len()).map_err(|_| ())?.to_le_bytes());
    hasher.update(bytes);
    Ok(())
}

fn map_prepare_repository_error(
    error: PeerGovernanceStoreError,
) -> PeerGovernanceDeltaPrepareError {
    match error {
        PeerGovernanceStoreError::Store(error) => PeerGovernanceDeltaPrepareError::Store(error),
        PeerGovernanceStoreError::RefreshInProgress => {
            PeerGovernanceDeltaPrepareError::CurrentRefreshRequired
        }
        PeerGovernanceStoreError::QuotaExceeded => PeerGovernanceDeltaPrepareError::QuotaExceeded,
        PeerGovernanceStoreError::RevisionExhausted => {
            PeerGovernanceDeltaPrepareError::RevisionExhausted
        }
        PeerGovernanceStoreError::Corrupt => PeerGovernanceDeltaPrepareError::Corrupt,
        PeerGovernanceStoreError::InvalidEvidence
        | PeerGovernanceStoreError::ConflictingEvidence
        | PeerGovernanceStoreError::InvalidGuard
        | PeerGovernanceStoreError::FrontierChanged
        | PeerGovernanceStoreError::Manifest(_) => PeerGovernanceDeltaPrepareError::InvalidEvidence,
    }
}

fn map_manifest_prepare_error(error: ManifestStoreError) -> PeerGovernanceDeltaPrepareError {
    match error {
        ManifestStoreError::Store(error) => PeerGovernanceDeltaPrepareError::Store(error),
        ManifestStoreError::ManifestQuotaExceeded
        | ManifestStoreError::ManifestByteQuotaExceeded => {
            PeerGovernanceDeltaPrepareError::QuotaExceeded
        }
        ManifestStoreError::PreparedStateChanged => {
            PeerGovernanceDeltaPrepareError::CurrentConflict
        }
        _ => PeerGovernanceDeltaPrepareError::Corrupt,
    }
}

fn map_apply_repository_error(error: PeerGovernanceStoreError) -> PeerGovernanceDeltaApplyError {
    match error {
        PeerGovernanceStoreError::Store(error) => PeerGovernanceDeltaApplyError::Store(error),
        PeerGovernanceStoreError::QuotaExceeded => PeerGovernanceDeltaApplyError::QuotaExceeded,
        PeerGovernanceStoreError::Corrupt => PeerGovernanceDeltaApplyError::Corrupt,
        PeerGovernanceStoreError::RefreshInProgress | PeerGovernanceStoreError::FrontierChanged => {
            PeerGovernanceDeltaApplyError::CasChanged
        }
        PeerGovernanceStoreError::Manifest(error) => PeerGovernanceDeltaApplyError::Manifest(error),
        PeerGovernanceStoreError::InvalidEvidence
        | PeerGovernanceStoreError::ConflictingEvidence
        | PeerGovernanceStoreError::RevisionExhausted
        | PeerGovernanceStoreError::InvalidGuard => PeerGovernanceDeltaApplyError::InvalidPrepared,
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PeerGovernanceDeltaPrepareError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("prepared peer-governance scope is invalid")]
    InvalidScope,
    #[error("proposed peer-governance closure is invalid")]
    InvalidEvidence,
    #[error("current peer-governance authority requires refresh")]
    CurrentRefreshRequired,
    #[error("current or proposed governance facts conflict with durable authority")]
    CurrentConflict,
    #[error("peer-governance preparation exceeds storage bounds")]
    QuotaExceeded,
    #[error("peer-governance frontier revision is exhausted")]
    RevisionExhausted,
    #[error("peer-governance repository is corrupt during preparation")]
    Corrupt,
}

store_error_from_redb!(PeerGovernanceDeltaPrepareError);

#[derive(Debug, thiserror::Error)]
pub enum PeerGovernanceDeltaApplyError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Manifest(#[from] ManifestStoreError),
    #[error("prepared peer-governance delta is malformed or has a bad digest")]
    InvalidPrepared,
    #[error("peer-governance frontier changed before prepared commit")]
    CasChanged,
    #[error("prepared peer-governance operation key changed before commit")]
    EvidenceChanged,
    #[error("peer-governance repository is corrupt during prepared commit")]
    Corrupt,
    #[error("prepared peer-governance delta exceeds current storage quota")]
    QuotaExceeded,
    #[cfg(test)]
    #[error("injected peer-governance write fault")]
    InjectedWriteFault,
}

store_error_from_redb!(PeerGovernanceDeltaApplyError);

#[cfg(test)]
mod tests;
