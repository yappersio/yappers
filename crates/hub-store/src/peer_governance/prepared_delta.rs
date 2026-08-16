use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::encode_canonical_body,
    governance::RootGovernanceEnvelope,
    ids::{AccountId, GovernanceOpId, PeerGovernanceEnvelopeDigest},
    manifest::{DeviceManifest, TransportBinding},
    manifest_authority::ManifestAuthorityCommitment,
    peer_governance::{
        MAX_PEER_GOVERNANCE_RECORDS, PeerGovernanceEvidenceEntry,
        PeerGovernanceEvidenceSetHashBody, PeerGovernanceFrontier,
        derive_peer_governance_evidence_set_hash,
    },
    wire::WireVersion,
};
use hub_viewbase::{
    GovernanceCas, GovernanceCasSnapshot, ManifestCatalog, ValidatedManifest,
    validate_complete_governance,
};
use redb::{ReadableDatabase, ReadableTable, WriteTransaction};

use crate::{ManifestStoreError, StoreError, repository_usage, schema};

use super::{
    MAX_BYTES_PER_ACCOUNT, MAX_BYTES_PER_DIRECTORY, MAX_RECORDS_PER_DIRECTORY,
    PeerGovernanceRepository, PeerGovernanceStoreError, evidence_key, frontier_in_write,
    frontier_key, pair_snapshot_in_read,
};

const PREPARED_DELTA_DIGEST_DOMAIN: &str = "hub.prepared-peer-governance-delta.v1";
const GOVERNANCE_CAS_FINGERPRINT_DOMAIN: &str = "hub.sender-authority-governance-cas.v1";
const GOVERNANCE_ENVELOPE_DIGEST_DOMAIN: &str = "hub.peer-governance-envelope-digest.v1";

struct PeerGovernancePreparationInput<'a> {
    local_account: AccountId,
    peer_account: AccountId,
    proposed_governance: &'a [RootGovernanceEnvelope],
    expected_cas: &'a GovernanceCasSnapshot,
    proposed_cas: &'a GovernanceCasSnapshot,
    allow_refresh: bool,
    advertised_responder: Option<&'a TransportBinding>,
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedPeerGovernanceDelta {
    local_account: AccountId,
    peer_account: AccountId,
    expected: PreparedPeerGovernanceExpected,
    expected_cas: GovernanceCasSnapshot,
    proposed_cas: GovernanceCasSnapshot,
    proposed_commitment: ManifestAuthorityCommitment,
    proposed_frontier: PeerGovernanceFrontier,
    proposed_frontier_bytes: Vec<u8>,
    proposed_manifest: ValidatedManifest,
    prepared_manifest: crate::manifest::PreparedTrustedManifestInsert,
    prepared_transport: crate::peer_transport::PreparedPeerTransportReconcile,
    operations: Vec<PreparedPeerGovernanceOperation>,
    operation_bytes: u64,
    account_usage: RawGuard,
    directory_usage: RawGuard,
    refresh: bool,
    digest: [u8; 32],
}

pub(crate) struct AppliedPeerGovernance<'prepared, 'write> {
    prepared: &'prepared PreparedPeerGovernanceDelta,
    write: &'write WriteTransaction,
}

impl AppliedPeerGovernance<'_, '_> {
    pub(crate) const fn local_account(&self) -> AccountId {
        self.prepared.local_account
    }

    pub(crate) const fn peer_account(&self) -> AccountId {
        self.prepared.peer_account
    }

    pub(crate) fn proposed_manifest(&self) -> &DeviceManifest {
        self.prepared.proposed_manifest()
    }
}

impl PreparedPeerGovernanceDelta {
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
        self.proposed_manifest.manifest()
    }

    #[must_use]
    pub fn operations(&self) -> &[PreparedPeerGovernanceOperation] {
        &self.operations
    }

    pub(crate) fn proposed_frontier_bytes(&self) -> &[u8] {
        &self.proposed_frontier_bytes
    }

    #[must_use]
    pub const fn digest(&self) -> &[u8; 32] {
        &self.digest
    }

    pub(crate) fn transport_reconcile_is_noop(&self) -> bool {
        self.prepared_transport.is_noop()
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
        incoming: &[RootGovernanceEnvelope],
    ) -> Result<PreparedPeerGovernanceDelta, PeerGovernanceDeltaPrepareError> {
        self.prepare_merge_inner(local_account, peer_account, incoming, None)
    }

    pub(crate) fn prepare_merge_with_responder(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        incoming: &[RootGovernanceEnvelope],
        advertised_responder: &TransportBinding,
    ) -> Result<PreparedPeerGovernanceDelta, PeerGovernanceDeltaPrepareError> {
        self.prepare_merge_inner(
            local_account,
            peer_account,
            incoming,
            Some(advertised_responder),
        )
    }

    fn prepare_merge_inner(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        incoming: &[RootGovernanceEnvelope],
        advertised_responder: Option<&TransportBinding>,
    ) -> Result<PreparedPeerGovernanceDelta, PeerGovernanceDeltaPrepareError> {
        if local_account == peer_account || incoming.is_empty() {
            return Err(PeerGovernanceDeltaPrepareError::InvalidScope);
        }
        super::validate_closure(local_account, peer_account, incoming)
            .map_err(map_prepare_repository_error)?;
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let current = pair_snapshot_in_read(&read, local_account, peer_account)
            .map_err(map_prepare_repository_error)?;
        if crate::peer_governance_refresh::refresh_exists_in_read(
            &read,
            local_account,
            peer_account,
        )
        .map_err(map_prepare_repository_error)?
        {
            return Err(PeerGovernanceDeltaPrepareError::CurrentRefreshRequired);
        }
        let mut union = current
            .as_ref()
            .map(|snapshot| {
                snapshot
                    .operations
                    .iter()
                    .cloned()
                    .map(|operation| (operation.unsigned.governance_op_id, operation))
                    .collect::<BTreeMap<_, _>>()
            })
            .unwrap_or_default();
        for operation in incoming {
            match union.get(&operation.unsigned.governance_op_id) {
                Some(existing) if existing == operation => {}
                Some(_) => return Err(PeerGovernanceDeltaPrepareError::CurrentConflict),
                None => {
                    union.insert(operation.unsigned.governance_op_id, operation.clone());
                }
            }
        }
        let proposed = union.into_values().collect::<Vec<_>>();
        let proposed_governance = validate_complete_governance(peer_account, &proposed)
            .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?;
        let proposed_manifest = proposed_governance
            .authority_snapshot()
            .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?
            .manifest()
            .clone();
        let proposed_commitment =
            ManifestAuthorityCommitment::from_manifest_and_envelopes(&proposed_manifest, &proposed)
                .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?;
        let expected_cas = current
            .as_ref()
            .map(|snapshot| {
                validate_complete_governance(peer_account, &snapshot.operations)
                    .map_err(|_| PeerGovernanceDeltaPrepareError::Corrupt)?
                    .authority_snapshot()
                    .map_err(|_| PeerGovernanceDeltaPrepareError::Corrupt)
                    .and_then(|authority| manifest_snapshot(authority.manifest()))
            })
            .transpose()?
            .unwrap_or(GovernanceCasSnapshot::Absent);
        let proposed_cas = commitment_snapshot(&proposed_commitment)?;
        drop(read);
        self.prepare_delta_from_snapshots_inner(PeerGovernancePreparationInput {
            local_account,
            peer_account,
            proposed_governance: &proposed,
            expected_cas: &expected_cas,
            proposed_cas: &proposed_cas,
            allow_refresh: false,
            advertised_responder,
        })
    }

    pub(crate) fn prepare_refresh(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        proposed_governance: &[RootGovernanceEnvelope],
    ) -> Result<PreparedPeerGovernanceDelta, PeerGovernanceDeltaPrepareError> {
        if local_account == peer_account {
            return Err(PeerGovernanceDeltaPrepareError::InvalidScope);
        }
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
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
        let expected_cas = current
            .as_ref()
            .map(|snapshot| {
                validate_complete_governance(peer_account, &snapshot.operations)
                    .map_err(|_| PeerGovernanceDeltaPrepareError::Corrupt)?
                    .authority_snapshot()
                    .map_err(|_| PeerGovernanceDeltaPrepareError::Corrupt)
                    .and_then(|authority| manifest_snapshot(authority.manifest()))
            })
            .transpose()?
            .unwrap_or(GovernanceCasSnapshot::Absent);
        let proposed = validate_complete_governance(peer_account, proposed_governance)
            .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?;
        let proposed_manifest = proposed
            .authority_snapshot()
            .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?
            .manifest()
            .clone();
        let proposed_commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
            &proposed_manifest,
            proposed_governance,
        )
        .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?;
        let proposed_cas = commitment_snapshot(&proposed_commitment)?;
        drop(read);
        self.prepare_delta_from_snapshots(
            local_account,
            peer_account,
            proposed_governance,
            &expected_cas,
            &proposed_cas,
            true,
        )
    }

    pub fn prepare_delta(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        proposed_governance: &[RootGovernanceEnvelope],
        governance_cas: &GovernanceCas,
    ) -> Result<PreparedPeerGovernanceDelta, PeerGovernanceDeltaPrepareError> {
        self.prepare_delta_from_snapshots(
            local_account,
            peer_account,
            proposed_governance,
            governance_cas.expected(),
            governance_cas.proposed(),
            false,
        )
    }

    pub(crate) fn prepare_delta_from_snapshots(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        proposed_governance: &[RootGovernanceEnvelope],
        expected_cas: &GovernanceCasSnapshot,
        proposed_cas: &GovernanceCasSnapshot,
        allow_refresh: bool,
    ) -> Result<PreparedPeerGovernanceDelta, PeerGovernanceDeltaPrepareError> {
        self.prepare_delta_from_snapshots_inner(PeerGovernancePreparationInput {
            local_account,
            peer_account,
            proposed_governance,
            expected_cas,
            proposed_cas,
            allow_refresh,
            advertised_responder: None,
        })
    }

    fn prepare_delta_from_snapshots_inner(
        &self,
        input: PeerGovernancePreparationInput<'_>,
    ) -> Result<PreparedPeerGovernanceDelta, PeerGovernanceDeltaPrepareError> {
        let PeerGovernancePreparationInput {
            local_account,
            peer_account,
            proposed_governance,
            expected_cas,
            proposed_cas,
            allow_refresh,
            advertised_responder,
        } = input;
        if local_account == peer_account {
            return Err(PeerGovernanceDeltaPrepareError::InvalidScope);
        }

        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let snapshot = pair_snapshot_in_read(&read, local_account, peer_account)
            .map_err(map_prepare_repository_error)?;
        let refresh_exists = crate::peer_governance_refresh::refresh_exists_in_read(
            &read,
            local_account,
            peer_account,
        )
        .map_err(map_prepare_repository_error)?;
        if refresh_exists != allow_refresh {
            return Err(PeerGovernanceDeltaPrepareError::CurrentRefreshRequired);
        }

        let mut proposed_by_id = BTreeMap::new();
        for envelope in proposed_governance {
            if envelope.unsigned.id_body.account_id != peer_account
                || proposed_by_id
                    .insert(envelope.unsigned.governance_op_id, envelope.clone())
                    .is_some()
            {
                return Err(PeerGovernanceDeltaPrepareError::InvalidEvidence);
            }
        }
        let proposed = proposed_by_id.values().cloned().collect::<Vec<_>>();
        super::validate_closure(local_account, peer_account, &proposed)
            .map_err(map_prepare_repository_error)?;
        #[cfg(test)]
        super::record_prepared_writer_trust_reduction();
        let complete = validate_complete_governance(peer_account, &proposed)
            .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?;
        let proposed_manifest = complete
            .authority_snapshot()
            .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?
            .manifest()
            .clone();
        let proposed_commitment =
            ManifestAuthorityCommitment::from_manifest_and_envelopes(&proposed_manifest, &proposed)
                .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?;
        if commitment_snapshot(&proposed_commitment)? != *proposed_cas {
            return Err(PeerGovernanceDeltaPrepareError::CurrentConflict);
        }
        let expected_anchor = snapshot
            .as_ref()
            .map(|snapshot| {
                let current = validate_complete_governance(peer_account, &snapshot.operations)
                    .map_err(|_| PeerGovernanceDeltaPrepareError::Corrupt)?;
                let manifest = current
                    .authority_snapshot()
                    .map_err(|_| PeerGovernanceDeltaPrepareError::Corrupt)?
                    .manifest()
                    .clone();
                let mut catalog = ManifestCatalog::new();
                catalog
                    .validate_and_insert(&manifest, &snapshot.operations)
                    .map_err(|_| PeerGovernanceDeltaPrepareError::Corrupt)?;
                catalog
                    .trusted_manifest_anchor(manifest.manifest_id)
                    .map_err(|_| PeerGovernanceDeltaPrepareError::Corrupt)
            })
            .transpose()?;

        let (expected, expected_ids) = match snapshot {
            None => {
                if *expected_cas != GovernanceCasSnapshot::Absent {
                    return Err(PeerGovernanceDeltaPrepareError::CurrentConflict);
                }
                (PreparedPeerGovernanceExpected::Absent, BTreeSet::new())
            }
            Some(snapshot) => {
                if snapshot.frontier.refresh_required && !allow_refresh {
                    return Err(PeerGovernanceDeltaPrepareError::CurrentRefreshRequired);
                }
                #[cfg(test)]
                super::record_prepared_writer_trust_reduction();
                let current = validate_complete_governance(peer_account, &snapshot.operations)
                    .map_err(|_| PeerGovernanceDeltaPrepareError::Corrupt)?;
                let current_manifest = current
                    .authority_snapshot()
                    .map_err(|_| PeerGovernanceDeltaPrepareError::Corrupt)?;
                if manifest_snapshot(current_manifest.manifest())? != *expected_cas {
                    return Err(PeerGovernanceDeltaPrepareError::CurrentConflict);
                }
                let mut expected_ids = BTreeSet::new();
                for envelope in &snapshot.operations {
                    match proposed_by_id.get(&envelope.unsigned.governance_op_id) {
                        Some(proposed) if proposed == envelope => {
                            expected_ids.insert(envelope.unsigned.governance_op_id);
                        }
                        _ => return Err(PeerGovernanceDeltaPrepareError::CurrentConflict),
                    }
                }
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
        for envelope in &proposed {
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
                envelope_digest: PeerGovernanceEnvelopeDigest::from_bytes(blake3::derive_key(
                    GOVERNANCE_ENVELOPE_DIGEST_DOMAIN,
                    &canonical_bytes,
                )),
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

        let revision =
            match &expected {
                PreparedPeerGovernanceExpected::Absent => 1,
                PreparedPeerGovernanceExpected::Current(frontier)
                    if operations.is_empty() && !frontier.refresh_required =>
                {
                    frontier.revision
                }
                PreparedPeerGovernanceExpected::Current(frontier) => frontier
                    .revision
                    .checked_add(1)
                    .ok_or(PeerGovernanceDeltaPrepareError::RevisionExhausted)?,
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
            || proposed_frontier.canonical_bytes > MAX_BYTES_PER_ACCOUNT
        {
            return Err(PeerGovernanceDeltaPrepareError::QuotaExceeded);
        }
        let proposed_frontier_bytes = encode_canonical_body(&proposed_frontier)
            .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?;

        let mut manifests = ManifestCatalog::new();
        #[cfg(test)]
        super::record_prepared_writer_trust_reduction();
        manifests
            .validate_and_insert(&proposed_manifest, &proposed)
            .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?;
        let proposed_anchor = manifests
            .trusted_manifest_anchor(proposed_manifest.manifest_id)
            .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?;
        let proposed_manifest = manifests
            .validated_manifest(proposed_manifest.manifest_id)
            .ok_or(PeerGovernanceDeltaPrepareError::InvalidEvidence)?;
        let prepared_manifest = crate::manifest::prepare_trusted_in_read(&read, &proposed_manifest)
            .map_err(map_manifest_prepare_error)?;
        let prepared_transport = match advertised_responder {
            Some(responder) => {
                crate::peer_transport::prepare_governance_reconcile_with_responder_in_read(
                    &read,
                    local_account,
                    peer_account,
                    expected_anchor.as_ref(),
                    &proposed_anchor,
                    responder,
                )
            }
            None => crate::peer_transport::prepare_governance_reconcile_in_read(
                &read,
                local_account,
                peer_account,
                expected_anchor.as_ref(),
                &proposed_anchor,
            ),
        }
        .map_err(map_transport_prepare_error)?;
        let (account_usage, directory_usage) = prepare_usage_guards(
            &read,
            local_account,
            u64::try_from(operations.len())
                .map_err(|_| PeerGovernanceDeltaPrepareError::QuotaExceeded)?,
            operation_bytes,
        )?;

        let mut prepared = PreparedPeerGovernanceDelta {
            local_account,
            peer_account,
            expected,
            expected_cas: expected_cas.clone(),
            proposed_cas: proposed_cas.clone(),
            proposed_commitment,
            proposed_frontier,
            proposed_frontier_bytes,
            proposed_manifest,
            prepared_manifest,
            prepared_transport,
            operations,
            operation_bytes,
            account_usage,
            directory_usage,
            refresh: allow_refresh,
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
        let outcome = apply_prepared_in_write(&write, prepared)?;
        write.commit().map_err(StoreError::from)?;
        Ok(outcome)
    }

    #[cfg(test)]
    fn apply_prepared_with_injected_fault(
        &self,
        prepared: &PreparedPeerGovernanceDelta,
    ) -> Result<PeerGovernanceDeltaApplyOutcome, PeerGovernanceDeltaApplyError> {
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
        apply_prepared_in_write(&write, prepared)?;
        Err(PeerGovernanceDeltaApplyError::InjectedWriteFault)
    }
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
    let checked_transport = crate::peer_transport::check_governance_reconcile_in_write(
        write,
        &prepared.prepared_transport,
    )
    .map_err(map_transport_apply_error)?;
    let checked_manifest =
        crate::manifest::check_prepared_trusted_in_write(write, &prepared.prepared_manifest)?;
    let (outcome, applied) =
        persist_prepared_governance_in_write(write, prepared, checked_manifest)?;
    persist_transport_after_governance(applied, checked_transport)?;
    Ok(outcome)
}

fn persist_prepared_governance_in_write<'prepared, 'write>(
    write: &'write WriteTransaction,
    prepared: &'prepared PreparedPeerGovernanceDelta,
    checked_manifest: crate::manifest::CheckedTrustedManifestInsert<'_, 'write>,
) -> Result<
    (
        PeerGovernanceDeltaApplyOutcome,
        AppliedPeerGovernance<'prepared, 'write>,
    ),
    PeerGovernanceDeltaApplyError,
> {
    if !prepared.operations.is_empty() {
        let mut evidence = write
            .open_table(schema::PEER_GOVERNANCE_EVIDENCE)
            .map_err(StoreError::from)?;
        for operation in &prepared.operations {
            evidence
                .insert(
                    evidence_key(
                        prepared.local_account,
                        prepared.peer_account,
                        operation.operation_id,
                    )
                    .as_slice(),
                    operation.canonical_bytes.as_slice(),
                )
                .map_err(StoreError::from)?;
        }
    }
    write
        .open_table(schema::PEER_GOVERNANCE_FRONTIER)
        .map_err(StoreError::from)?
        .insert(
            frontier_key(prepared.local_account, prepared.peer_account).as_slice(),
            prepared.proposed_frontier_bytes.as_slice(),
        )
        .map_err(StoreError::from)?;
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
        && manifest_outcome == crate::ManifestPutOutcome::AlreadyPresent
        && prepared.prepared_transport.is_noop()
    {
        PeerGovernanceDeltaApplyOutcome::AlreadyCurrent
    } else {
        PeerGovernanceDeltaApplyOutcome::Applied
    };
    if outcome == PeerGovernanceDeltaApplyOutcome::Applied {
        crate::account_view::invalidate_in_write(write, prepared.local_account)
            .map_err(PeerGovernanceDeltaApplyError::Store)?;
    }
    Ok((outcome, AppliedPeerGovernance { prepared, write }))
}

fn persist_transport_after_governance(
    applied: AppliedPeerGovernance<'_, '_>,
    checked: crate::peer_transport::CheckedPeerTransportReconcile<'_, '_>,
) -> Result<(), PeerGovernanceDeltaApplyError> {
    if applied.local_account() == applied.peer_account()
        || applied.proposed_manifest().id_body.account_id != applied.peer_account()
    {
        return Err(PeerGovernanceDeltaApplyError::InvalidPrepared);
    }
    crate::peer_transport::persist_governance_reconcile_in_write(applied.write, checked)
        .map(|_| ())
        .map_err(map_transport_apply_error)
}

fn assert_prepared_operation_keys_absent(
    write: &WriteTransaction,
    prepared: &PreparedPeerGovernanceDelta,
) -> Result<(), PeerGovernanceDeltaApplyError> {
    if prepared.operations.is_empty() {
        return Ok(());
    }
    let evidence = write
        .open_table(schema::PEER_GOVERNANCE_EVIDENCE)
        .map_err(StoreError::from)?;
    let mut changed = false;
    for operation in &prepared.operations {
        let key = evidence_key(
            prepared.local_account,
            prepared.peer_account,
            operation.operation_id,
        );
        #[cfg(test)]
        super::record_prepared_writer_point_read();
        changed |= evidence
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .is_some();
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
) -> Result<(RawGuard, RawGuard), PeerGovernanceDeltaPrepareError> {
    let account_key = local_account.as_bytes().to_vec();
    let account_table = read
        .open_table(schema::PEER_GOVERNANCE_USAGE)
        .map_err(StoreError::from)?;
    let account_value = account_table
        .get(account_key.as_slice())
        .map_err(StoreError::from)?;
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
        .checked_add(inserted_records)
        .filter(|count| *count <= MAX_PEER_GOVERNANCE_RECORDS as u64)
        .ok_or(PeerGovernanceDeltaPrepareError::QuotaExceeded)?;
    account.canonical_envelope_bytes = account
        .canonical_envelope_bytes
        .checked_add(inserted_bytes)
        .filter(|bytes| *bytes <= MAX_BYTES_PER_ACCOUNT)
        .ok_or(PeerGovernanceDeltaPrepareError::QuotaExceeded)?;

    let directory_key = repository_usage::DIRECTORY_USAGE_KEY.to_vec();
    let directory_table = read
        .open_table(schema::PEER_GOVERNANCE_DIRECTORY_USAGE)
        .map_err(StoreError::from)?;
    let directory_value = directory_table
        .get(directory_key.as_slice())
        .map_err(StoreError::from)?
        .ok_or(PeerGovernanceDeltaPrepareError::Corrupt)?;
    let directory_expected = directory_value.value().to_vec();
    let mut directory =
        repository_usage::decode_peer_governance_directory_usage(directory_value.value())
            .map_err(PeerGovernanceDeltaPrepareError::Store)?;
    directory.record_count = directory
        .record_count
        .checked_add(inserted_records)
        .filter(|count| *count <= MAX_RECORDS_PER_DIRECTORY)
        .ok_or(PeerGovernanceDeltaPrepareError::QuotaExceeded)?;
    directory.canonical_envelope_bytes = directory
        .canonical_envelope_bytes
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
    let table = write.open_table(definition).map_err(StoreError::from)?;
    #[cfg(test)]
    super::record_prepared_writer_point_read();
    let current = table.get(guard.key.as_slice()).map_err(StoreError::from)?;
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
        .open_table(definition)
        .map_err(StoreError::from)?
        .insert(guard.key.as_slice(), proposed)
        .map_err(StoreError::from)?;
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
        || commitment_snapshot(&prepared.proposed_commitment)
            .map_err(|_| PeerGovernanceDeltaApplyError::InvalidPrepared)?
            != prepared.proposed_cas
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
    if expected_records.checked_add(operation_count)
        != Some(prepared.proposed_frontier.record_count)
        || expected_bytes.checked_add(prepared.operation_bytes)
            != Some(prepared.proposed_frontier.canonical_bytes)
        || prepared.proposed_frontier.revision
            != if operation_count != 0 || prepared.refresh {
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

fn manifest_snapshot(
    manifest: &DeviceManifest,
) -> Result<GovernanceCasSnapshot, PeerGovernanceDeltaPrepareError> {
    let bytes = encode_canonical_body(manifest)
        .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?;
    Ok(GovernanceCasSnapshot::Current {
        manifest_id: manifest.manifest_id,
        manifest_generation: manifest.id_body.generation,
        governance_heads: manifest.id_body.governance_heads.clone(),
        commitment_fingerprint: blake3::derive_key(GOVERNANCE_CAS_FINGERPRINT_DOMAIN, &bytes),
    })
}

pub(crate) fn commitment_snapshot(
    commitment: &ManifestAuthorityCommitment,
) -> Result<GovernanceCasSnapshot, PeerGovernanceDeltaPrepareError> {
    let bytes = encode_canonical_body(commitment)
        .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?;
    Ok(GovernanceCasSnapshot::Current {
        manifest_id: commitment.target_manifest_id,
        manifest_generation: commitment.target_manifest_generation,
        governance_heads: commitment.target_governance_heads.clone(),
        commitment_fingerprint: blake3::derive_key(GOVERNANCE_CAS_FINGERPRINT_DOMAIN, &bytes),
    })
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
    digest_part(&mut hasher, prepared.prepared_transport.digest())?;
    digest_part(&mut hasher, &prepared.operation_bytes.to_le_bytes())?;
    digest_raw_guard(&mut hasher, &prepared.account_usage)?;
    digest_raw_guard(&mut hasher, &prepared.directory_usage)?;
    digest_part(&mut hasher, &[u8::from(prepared.refresh)])?;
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

fn map_transport_prepare_error(
    error: crate::PeerTransportPrepareError,
) -> PeerGovernanceDeltaPrepareError {
    match error {
        crate::PeerTransportPrepareError::Store(error) => {
            PeerGovernanceDeltaPrepareError::Store(error)
        }
        crate::PeerTransportPrepareError::QuotaExceeded => {
            PeerGovernanceDeltaPrepareError::QuotaExceeded
        }
        crate::PeerTransportPrepareError::CurrentConflict => {
            PeerGovernanceDeltaPrepareError::CurrentConflict
        }
        crate::PeerTransportPrepareError::Corrupt => PeerGovernanceDeltaPrepareError::Corrupt,
        crate::PeerTransportPrepareError::InvalidScope
        | crate::PeerTransportPrepareError::InvalidAuthority
        | crate::PeerTransportPrepareError::InvalidCurrentCard
        | crate::PeerTransportPrepareError::CurrentCardConflict
        | crate::PeerTransportPrepareError::GovernanceRequired => {
            PeerGovernanceDeltaPrepareError::InvalidEvidence
        }
    }
}

fn map_transport_apply_error(
    error: crate::PeerTransportApplyError,
) -> PeerGovernanceDeltaApplyError {
    match error {
        crate::PeerTransportApplyError::Store(error) => PeerGovernanceDeltaApplyError::Store(error),
        crate::PeerTransportApplyError::QuotaExceeded => {
            PeerGovernanceDeltaApplyError::QuotaExceeded
        }
        crate::PeerTransportApplyError::CasChanged => PeerGovernanceDeltaApplyError::CasChanged,
        crate::PeerTransportApplyError::InvalidPrepared
        | crate::PeerTransportApplyError::WrongTransaction
        | crate::PeerTransportApplyError::RequiresCompositeGovernance
        | crate::PeerTransportApplyError::GovernanceMismatch => {
            PeerGovernanceDeltaApplyError::InvalidPrepared
        }
        #[cfg(test)]
        crate::PeerTransportApplyError::InjectedWriteFault => {
            PeerGovernanceDeltaApplyError::InvalidPrepared
        }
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

#[cfg(test)]
mod tests;
